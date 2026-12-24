//! `act`: run steps in order. `invoke`, `set`, `toggle`, `select` and
//! `expand` use the element's accessibility pattern. `click`, `hover`,
//! `drag`, `type`, `key`, `hold` and `scroll` are real input, as from a
//! person; only a `scroll` on a ref uses the pattern where the element has
//! one. Then the engine waits for the scene to settle and reports what
//! changed.

use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::gate::{Gate, Question};
use deskhawk_core::place::fits_in_call;
use deskhawk_core::{
    Anywhere, Bounds, Change, ChangeKind, Effect, Element, Error, ErrorCode, MouseButton, Rect,
    Result, Step, StepNotice, StepResult, Target, WaitUntil, WindowSel, MAX_STEPS, MAX_TYPE_CHARS,
    MAX_WAIT_MS,
};
use deskhawk_scene::held::{self, Cut, Point, Way};
use deskhawk_scene::keys::{self, Key};
use deskhawk_scene::open::{clean_target, Platform};
use deskhawk_scene::scene::{self, RefState};
use deskhawk_scene::set::SetCheck;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::IUIAutomationElement;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, PeekMessageW, SetForegroundWindow, ShowWindowAsync, HTCLOSE, MSG,
    PM_NOREMOVE, SW_RESTORE,
};

use crate::engine::{lock, Engine, RefTarget};
use crate::place::{self, Moved, Nudge, Place};
use crate::pool::{Mta, Pending};
use crate::surface::{self, Spot};
use crate::uia;
use crate::winlist;

mod menu;
mod paste;
mod programs;
mod window;

/// A pattern call gets this long. An invoke that opens a modal dialog does
/// not return until the dialog closes, so a call that runs out of time is
/// treated as done and left to the settle step.
const PATTERN_DEADLINE: Duration = Duration::from_millis(1000);
/// How long reading the place of a button may take before it is pressed.
const PLACE_DEADLINE: Duration = Duration::from_millis(250);
/// How long an app may take to answer the questions asked only for the word
/// to the watcher. Without an answer the watcher is told less.
const NOTICE_DEADLINE: Duration = Duration::from_millis(40);
/// How long a window gets to say whether a button about to be pressed is its
/// close button. Longer than during a read, which it would hold up.
const CLOSE_ANSWER_MS: u32 = 250;
/// The width and height a button of a title bar is taken to have where only
/// a point is known, in pixels on a screen at the normal scale. A close
/// button is 46 by 32 there.
const TITLE_BUTTON: i32 = 64;
/// How long a step waits for the person to stop using mouse and keyboard.
const GUARD_WAIT_MS: u64 = 3000;
/// The system's own keys for closing a window.
const CLOSE_CHORD: &str = "alt+f4";
/// `open` may need a while before a window shows.
const OPEN_SETTLE: Duration = Duration::from_secs(5);
/// How long a `hover` waits for something to show: a tooltip comes only
/// after the pointer has rested for a while.
const HOVER_WAIT: Duration = Duration::from_millis(1200);
/// The most reads of popups that one `hover` makes.
const POPUP_READS: usize = 10;
/// Longest text shown in a step echo.
const ECHO_TEXT: usize = 60;
/// After a step in a window read by its picture: how long with no change
/// counts as settled. A change reaches the timeline only after the picture
/// has stood still and its changed parts have been read.
const PICTURE_QUIET: Duration = Duration::from_millis(600);

enum PatternOp {
    Invoke,
    Set(String),
    Toggle(Option<bool>),
    Select,
    Expand(bool),
    Scroll(i32, i32),
}

/// A step that ran and now needs to settle.
struct Ran {
    route: &'static str,
    /// The window the step touched, when there is one.
    touched: Option<u64>,
    /// The window a drag began in, when that is another one.
    also: Option<u64>,
    /// Timeline position just before the step acted.
    seq0: u64,
    /// For a click that moved the keyboard focus first.
    focused: Option<Focused>,
    detail: String,
    settle: Duration,
    /// Wait for a window to open or take focus before judging (for `open`).
    await_window: bool,
    /// The effect cannot show in what the engine reads (a password value).
    blind: bool,
    /// For `set`: judged by the value of its control.
    set: Option<SetCheck>,
}

/// A click that moved the keyboard focus before its input went out.
struct Focused {
    /// Timeline position before the first move. What the app did from there on
    /// is listed, but is no effect of the click.
    from: u64,
    /// The control, when it got the focus that it did not have: the click
    /// would have given it that, so this one change does count.
    gave: Option<String>,
    /// The window could not be read between the move and the click. What the
    /// app did in between then looks as if it came after the click.
    unread: bool,
}

impl Focused {
    /// Is this the change of focus that the step made itself?
    fn made(&self, window: Option<u64>, change: &Change) -> bool {
        let got = matches!(&change.kind, ChangeKind::FocusMoved { r, .. } if Some(r) == self.gave.as_ref());
        got && Some(change.window) == window
    }
}

/// A step that did not run to the end.
struct Stop {
    effect: Effect,
    code: ErrorCode,
    detail: String,
    route: &'static str,
}

impl Stop {
    fn refused(code: ErrorCode, detail: impl Into<String>) -> Stop {
        Stop {
            effect: Effect::Refused,
            code,
            detail: detail.into(),
            route: "none",
        }
    }

    fn failed(route: &'static str, e: Error) -> Stop {
        Stop {
            effect: Effect::Failed,
            code: e.code,
            detail: e.message,
            route,
        }
    }

    /// An error from a pattern call or from `deskhawk-input`: the engine
    /// declining is `Refused`, anything that was tried and went wrong is `Failed`.
    fn from_error(route: &'static str, e: Error) -> Stop {
        match e.code {
            ErrorCode::Refused
            | ErrorCode::Invalid
            | ErrorCode::NoAccess
            | ErrorCode::OutOfScope
            | ErrorCode::Stopped
            | ErrorCode::Paused => Stop {
                effect: Effect::Refused,
                code: e.code,
                detail: e.message,
                route: "none",
            },
            _ => Stop::failed(route, e),
        }
    }

    /// A drag or a hold that ended early. With nothing pressed it is
    /// refused like any other step; after that it is a failure, as typing
    /// that was cut short is, and `said` tells how far it got.
    fn from_cut(cut: Cut, said: String) -> Stop {
        if cut.after.is_none() {
            return Stop::from_error("input", cut.why);
        }
        Stop {
            effect: Effect::Failed,
            code: cut.why.code,
            detail: said,
            route: "input",
        }
    }

    /// The same after the step had done this with the keyboard focus: the step
    /// did not run, but it is not true that nothing was touched.
    fn after(mut self, moved: Moved) -> Stop {
        if let Some(clause) = moved.clause() {
            self.detail = format!("{}; {clause}", self.detail);
        }
        self
    }

    /// A ref that names nothing (any more).
    fn lost(e: Error) -> Stop {
        Stop {
            effect: if e.code == ErrorCode::Invalid {
                Effect::Refused
            } else {
                Effect::Failed
            },
            code: e.code,
            detail: e.message,
            route: "none",
        }
    }

    fn into_error(self) -> Error {
        Error::new(self.code, self.detail)
    }
}

type Outcome = std::result::Result<Ran, Stop>;

// ------------------------------------------------------------------- echoes

fn clip(text: &str) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i == ECHO_TEXT {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            '"' => out.push('\''),
            c => out.push(c),
        }
    }
    out
}

fn shown(text: &str, masked: bool) -> String {
    if masked {
        format!("<{} chars>", text.chars().count())
    } else {
        format!("\"{}\"", clip(text))
    }
}

fn selector(sel: &WindowSel) -> String {
    match sel {
        WindowSel::Focused => "focused".to_string(),
        WindowSel::Id(id) => format!("0x{id:x}"),
        WindowSel::Title(t) => format!("\"{}\"", clip(t)),
        WindowSel::All => "*".to_string(),
    }
}

fn target_text(t: &Target) -> String {
    match t {
        Target::Ref(r) => clip(r),
        Target::Point { x, y } => format!("{x},{y}"),
    }
}

fn until_text(until: &WaitUntil) -> String {
    match until {
        WaitUntil::AnyChange => "change".to_string(),
        WaitUntil::Quiet { ms } => format!("quiet {ms}ms"),
        WaitUntil::Element { query, present } => {
            let role = query
                .role
                .as_deref()
                .map(|r| format!("{} ", clip(r)))
                .unwrap_or_default();
            format!(
                "element {role}\"{}\" {}",
                clip(&query.text),
                if *present { "present" } else { "gone" }
            )
        }
        WaitUntil::Text { contains, .. } => format!("text \"{}\"", clip(contains)),
        WaitUntil::Window {
            title_contains,
            present,
        } => {
            format!(
                "window \"{}\" {}",
                clip(title_contains),
                if *present { "present" } else { "gone" }
            )
        }
    }
}

/// A short echo of a step for the reply. With `masked`, text that is typed or
/// set appears as its length only. It is not for a log: it can quote what is
/// typed, set or waited for, and it names every key.
pub(crate) fn echo(step: &Step, masked: bool) -> String {
    match step {
        Step::Click {
            target,
            button,
            count,
            with,
        } => {
            let mut s = format!("click {}", target_text(target));
            match button {
                MouseButton::Left => {}
                MouseButton::Right => s.push_str(" right"),
                MouseButton::Middle => s.push_str(" middle"),
            }
            if *count != 1 {
                s.push_str(&format!(" x{count}"));
            }
            if !with.is_empty() {
                s.push_str(&format!(" with {}", clip(with)));
            }
            s
        }
        Step::Hover { target } => format!("hover {}", target_text(target)),
        Step::Drag {
            from,
            to,
            via,
            button,
        } => deskhawk_core::drag_echo(&target_text(from), &target_text(to), via, *button),
        Step::Hold { chord, ms } => format!("hold {} {ms}ms", clip(chord)),
        Step::Invoke { target } => format!("invoke {}", clip(target)),
        Step::Set { target, text } => format!("set {} {}", clip(target), shown(text, masked)),
        Step::Type { text, into } => match into {
            Some(r) => format!("type {} into {}", shown(text, masked), clip(r)),
            None => format!("type {}", shown(text, masked)),
        },
        Step::Key { chord } => format!("key {}", clip(chord)),
        Step::Scroll { target, dx, dy } => {
            let mut s = format!("scroll {} dy={dy}", target_text(target));
            if *dx != 0 {
                s.push_str(&format!(" dx={dx}"));
            }
            s
        }
        Step::Toggle { target, to } => match to {
            Some(true) => format!("toggle {} to on", clip(target)),
            Some(false) => format!("toggle {} to off", clip(target)),
            None => format!("toggle {}", clip(target)),
        },
        Step::Select { target } => format!("select {}", clip(target)),
        Step::Expand { target, open } => format!(
            "{} {}",
            if *open { "expand" } else { "collapse" },
            clip(target)
        ),
        Step::Focus { window } => format!("focus {}", selector(window)),
        Step::Open { target } => format!("open {}", clip(target)),
        Step::Wait { ms } => format!("wait {ms}ms"),
        Step::WaitFor { until, timeout_ms } => {
            format!("wait_for {} {timeout_ms}ms", until_text(until))
        }
        // The text can be long and is never shown.
        Step::Paste { text, into } => match into {
            Some(r) => format!("paste {} into {}", shown(text, true), clip(r)),
            None => format!("paste {}", shown(text, true)),
        },
        Step::Arrange { window, to } => to.echo(&selector(window)),
        Step::Menu { window, path } => {
            deskhawk_core::menu::echo(&selector(window), path, |name| shown(name, false))
        }
    }
}

/// The ref a step names, when it names one. The two ends of a `drag` are
/// looked up where it runs.
fn step_ref(step: &Step) -> Option<&str> {
    match step {
        Step::Click {
            target: Target::Ref(r),
            ..
        }
        | Step::Hover {
            target: Target::Ref(r),
        }
        | Step::Scroll {
            target: Target::Ref(r),
            ..
        } => Some(r),
        Step::Invoke { target }
        | Step::Set { target, .. }
        | Step::Toggle { target, .. }
        | Step::Select { target }
        | Step::Expand { target, .. } => Some(target),
        Step::Type { into: Some(r), .. } => Some(r),
        _ => None,
    }
}

fn has_action(target: &RefTarget, action: &str) -> bool {
    target.element.actions.iter().any(|a| a == action)
}

// ------------------------------------------------------------ window focus

/// Restore a window if it is minimized and make it the foreground window.
/// Runs on a pool worker so a hung app cannot block the caller. `now` is
/// asked before each request goes out: each of them is waited for.
fn bring_to_front(id: u64, now: &dyn Fn() -> Result<()>) -> Result<()> {
    let hwnd = winlist::hwnd_of(id);
    if !winlist::exists(id) {
        return Err(Error::not_found("the window closed"));
    }
    let in_front = || {
        let front = winlist::foreground();
        front == id || (front != 0 && winlist::root_owner_of(winlist::hwnd_of(front)) == id)
    };
    let wait_front = |ms: u64| {
        let until = Instant::now() + Duration::from_millis(ms);
        loop {
            if in_front() {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    if winlist::is_minimized(id) {
        now()?;
        // SAFETY: asks the window to restore itself without waiting for it.
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let until = Instant::now() + Duration::from_millis(500);
        while winlist::is_minimized(id) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if in_front() {
        return Ok(());
    }
    now()?;
    // SAFETY: a plain request; the system may decline it.
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
    if wait_front(150) {
        return Ok(());
    }
    now()?;
    // The system only lets the foreground thread hand the foreground on.
    // Sharing input state with that thread for a moment makes this thread
    // count as it. Nothing is typed or clicked.
    // SAFETY: attach and detach are paired; the message peek only makes
    // sure this thread has a message queue, which attaching needs.
    let go = unsafe {
        let front = winlist::keyboard_window();
        let front_thread = if front != 0 {
            winlist::thread_of(winlist::hwnd_of(front))
        } else {
            0
        };
        let me = GetCurrentThreadId();
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let attached = front_thread != 0
            && front_thread != me
            && AttachThreadInput(me, front_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        // That one waited for the app, so this is asked once more.
        let go = now();
        if go.is_ok() {
            let _ = SetForegroundWindow(hwnd);
        }
        if attached {
            let _ = AttachThreadInput(me, front_thread, false);
        }
        go
    };
    go?;
    if wait_front(400) {
        Ok(())
    } else {
        Err(Error::refused(
            "the system did not let the window come to the front",
        ))
    }
}

/// This top-level window, when it is the given window or one it owns.
fn if_own(found: u64, window: u64) -> Option<u64> {
    let own = found != 0
        && (found == window || winlist::root_owner_of(winlist::hwnd_of(found)) == window);
    own.then_some(found)
}

/// The same for the one under a point.
fn own_window_at(x: i32, y: i32, window: u64) -> Option<u64> {
    if_own(winlist::window_at(x, y), window)
}

/// Is the top-level window under a point the given window, or one it owns?
pub(crate) fn point_belongs_to(x: i32, y: i32, window: u64) -> bool {
    own_window_at(x, y, window).is_some()
}

/// The place of a target as read again once its window is in front. When
/// that read fails nothing is sent: whatever is at the earlier place now is
/// not what the agent named. The step fails with the read's own code.
fn place_after_front<T>(r: &str, reread: Result<T>) -> std::result::Result<T, Stop> {
    let when = " again after its window came to the front";
    reread.map_err(|e| not_found(r, when, e))
}

/// The same for a read later on in a step, which did more than that by then.
/// Why the control was lost is not known.
fn place_again<T>(r: &str, reread: Result<T>) -> std::result::Result<T, Stop> {
    reread.map_err(|e| not_found(r, " when its place was read again", e))
}

fn not_found(r: &str, when: &str, e: Error) -> Stop {
    Stop {
        effect: Effect::Failed,
        code: e.code,
        detail: format!("{r} could not be found{when}: {}", e.message),
        route: "none",
    }
}

/// What a click holds down, when nothing is wrong with how it is written.
fn click_keys(count: u8, with: &str) -> std::result::Result<Vec<Key>, Stop> {
    if !(1..=3).contains(&count) {
        return Err(Stop::refused(ErrorCode::Invalid, "count must be 1, 2 or 3"));
    }
    click_modifiers(with)
}

/// A mistake in how a step is written, found without looking at anything.
/// The step finds the same one where it runs.
fn mistake(step: &Step) -> std::result::Result<(), Stop> {
    let input = |e| Stop::from_error("input", e);
    match step {
        Step::Click { count, with, .. } => click_keys(*count, with).map(|_| ()),
        Step::Drag { via, .. } => held::check_via(via).map_err(input),
        Step::Key { chord } => deskhawk_input::parse_chord(chord)
            .map(|_| ())
            .map_err(input),
        Step::Hold { chord, ms } => deskhawk_input::parse_chord(chord)
            .and_then(|_| held::hold_time(*ms))
            .map(|_| ())
            .map_err(input),
        Step::Open { target } => clean_target(target, Platform::Windows)
            .map(|_| ())
            .map_err(|e| Stop::from_error("shell", e)),
        _ => Ok(()),
    }
}

/// A picture item takes no other step than these.
fn not_on_a_picture(r: &str) -> Stop {
    Stop::refused(
        ErrorCode::Unsupported,
        format!("{r} is read from the picture: it takes click, hover, drag, scroll and type, nothing else"),
    )
}

/// Does the step only ever run a control's own action?
fn own_action_only(step: &Step) -> bool {
    matches!(
        step,
        Step::Invoke { .. }
            | Step::Set { .. }
            | Step::Toggle { .. }
            | Step::Select { .. }
            | Step::Expand { .. }
    )
}

/// The control's own action that a step on it runs, when it is not done with
/// the mouse or the keyboard.
fn own_action(step: &Step, target: &RefTarget) -> Option<&'static str> {
    match step {
        Step::Invoke { .. } => Some("invoke"),
        Step::Set { .. } => Some("set"),
        Step::Toggle { .. } => Some("toggle"),
        Step::Select { .. } => Some("select"),
        Step::Expand { .. } => Some("expand"),
        Step::Scroll { .. } if has_action(target, "scroll") => Some("scroll"),
        _ => None,
    }
}

fn needs_action(target: &RefTarget, action: &str) -> std::result::Result<(), Stop> {
    if has_action(target, action) {
        return Ok(());
    }
    Err(Stop::refused(
        ErrorCode::Refused,
        format!("{} has no {action} action", target.element.r),
    ))
}

/// The modifiers of a click, when it has any.
fn click_modifiers(with: &str) -> std::result::Result<Vec<Key>, Stop> {
    if with.is_empty() {
        return Ok(Vec::new());
    }
    keys::parse_modifiers(with).map_err(|e| Stop::from_error("input", e))
}

/// For a step aimed at a screen point: the window under the point just
/// before input goes out must be the one that was checked earlier.
fn same_window_at_point(checked: u64, now: u64) -> std::result::Result<(), Stop> {
    if checked == now {
        Ok(())
    } else {
        Err(Stop::refused(
            ErrorCode::Refused,
            "another window came to that point",
        ))
    }
}

/// The same for a step that presses keys and the window in front.
fn same_window_in_front(checked: u64, now: u64) -> std::result::Result<(), Stop> {
    if checked == now {
        Ok(())
    } else {
        Err(Stop::refused(
            ErrorCode::Refused,
            "another window came to the front",
        ))
    }
}

/// For a step aimed at a ref: just before input goes out, the window under
/// the point must be the one that was there when the step took aim. Another
/// window of the same app, such as a dialog it opened meanwhile, is not.
fn still_uncovered(r: &str, aimed_at: u64, now: u64) -> std::result::Result<(), Stop> {
    if aimed_at == now {
        Ok(())
    } else {
        Err(Stop::refused(
            ErrorCode::Refused,
            format!("another window came over {r}"),
        ))
    }
}

/// What a watcher is told of a step in `window` (0 for none) on a control or
/// a picture item with this role and name, at this place.
fn notice(
    step: &Step,
    window: u64,
    (role, name): (&str, &str),
    place: Option<Rect>,
    secret: bool,
) -> StepNotice {
    StepNotice {
        window: (window != 0).then_some(window),
        place: place.filter(|rect| !rect.is_empty()),
        role: role.to_string(),
        name: name.to_string(),
        ..StepNotice::new(step, secret, true)
    }
}

/// The same for a step at a bare point.
fn notice_at(step: &Step, window: u64, (x, y): Point) -> StepNotice {
    notice(step, window, ("", ""), Some(Rect::new(x, y, 1, 1)), false)
}

/// The same for a step on a control.
fn notice_on(
    step: &Step,
    window: u64,
    e: &Element,
    place: Option<Rect>,
    secret: bool,
) -> StepNotice {
    notice(step, window, (&e.role, &e.name), place, secret)
}

/// The same for a step on a picture item, which is at `center` now. Whether
/// it is a password field cannot be known.
fn notice_on_spot(step: &Step, spot: &Spot, center: Point) -> StepNotice {
    let (w, h) = (spot.rect.w, spot.rect.h);
    let place = Rect::new(center.0 - w / 2, center.1 - h / 2, w, h);
    let secret = matches!(step, Step::Type { .. });
    let what = (spot.role.as_str(), spot.name.as_str());
    notice(step, spot.window, what, Some(place), secret)
}

/// The window at a point that a step names. A window of the tool itself is
/// neither pressed nor reported.
fn window_at_point((x, y): Point) -> std::result::Result<u64, Stop> {
    let window = winlist::window_at(x, y);
    if winlist::is_own_window(window) {
        return Err(Stop::refused(
            ErrorCode::Refused,
            "a window of DeskHawk itself is at that point",
        ));
    }
    Ok(window)
}

/// The window that keys go to now. Those of a step are never for a window of
/// the tool itself.
fn window_with_keyboard() -> std::result::Result<u64, Stop> {
    let window = winlist::keyboard_window();
    if winlist::is_own_window(window) {
        return Err(Stop::refused(
            ErrorCode::Refused,
            "a window of DeskHawk itself has the keyboard; focus the window that is meant",
        ));
    }
    Ok(window)
}

/// What to do with a press on an element that may close its window.
#[derive(Debug, PartialEq, Eq)]
enum Press {
    Go,
    /// It is the window's close button.
    Closes,
    /// It may be: the window did not say.
    Unknown,
}

/// `at` is the window's answer to a hit test at the element's centre.
fn press(button: bool, marked: bool, in_corner: bool, at: Option<usize>) -> Press {
    if marked {
        return Press::Closes;
    }
    if !button || !in_corner {
        return Press::Go;
    }
    match at {
        Some(at) if at == HTCLOSE as usize => Press::Closes,
        Some(_) => Press::Go,
        None => Press::Unknown,
    }
}

/// [`press`] for a point or a picture item, which do not tell what is there.
/// The window's `answer` counts at every place, its silence only near a top
/// corner of its rectangle, on a screen of this scale.
fn press_at(marked: bool, at: Point, window: &Rect, dpi: u32, answer: Option<usize>) -> Press {
    let asked = answer.is_some() || near_top_corner(at, window, dpi);
    press(true, marked, asked, answer)
}

/// Can this point be on a button in a top corner of the window?
fn near_top_corner((x, y): Point, window: &Rect, dpi: u32) -> bool {
    let side = TITLE_BUTTON * dpi as i32 / 96;
    let half = side / 2;
    let (left, top) = (x.saturating_sub(half), y.saturating_sub(half));
    uia::in_top_corner(&Rect::new(left, top, side, side), window)
}

impl Press {
    /// `what` is the element or the point that would be pressed in `window`.
    fn allowed(self, what: &str, window: u64) -> std::result::Result<(), Stop> {
        let why = match self {
            Press::Go => return Ok(()),
            Press::Closes => scene::close_note(what, window, CLOSE_CHORD),
            Press::Unknown => {
                format!("the window did not say whether {what} is its close button; try again")
            }
        };
        Err(Stop::refused(ErrorCode::Refused, why))
    }
}

/// Typed text is masked when either reading of the focused element, the one
/// before waiting for the person and the one just before the keys go out,
/// says it is a password field.
fn mask_typed(before_wait: bool, before_keys: bool) -> bool {
    before_wait || before_keys
}

/// A `type` step whose text is longer than [`MAX_TYPE_CHARS`] characters is
/// refused before anything else happens.
fn too_long_to_type(step: &Step) -> Option<Stop> {
    let Step::Type { text, .. } = step else {
        return None;
    };
    let n = text.chars().count();
    (n > MAX_TYPE_CHARS).then(|| {
        Stop::refused(
            ErrorCode::Invalid,
            format!(
                "the text is {n} characters long; one type step takes at most {MAX_TYPE_CHARS}"
            ),
        )
    })
}

/// Input that ended early because the engine was stopped or the person came
/// back. `stop` says which; without it the stop is counted as the engine's.
/// Input that already went out makes the step a failure rather than a
/// refusal, and the detail says how far it got, for example "16 of 40
/// characters had been typed".
fn cut_short(stop: Option<Stop>, done: usize, total: usize, what: &str) -> Stop {
    let stop = stop.unwrap_or_else(|| Stop::refused(ErrorCode::Stopped, "stopped"));
    if done == 0 {
        return Stop {
            detail: format!("{}; nothing had been sent", stop.detail),
            ..stop
        };
    }
    Stop {
        effect: Effect::Failed,
        code: stop.code,
        detail: format!("{}; {done} of {total} {what}", stop.detail),
        route: "input",
    }
}

/// Does a timeline entry count as an effect of a step that touched this
/// window? Anything in the window itself does, and so does any window
/// opening, closing or coming to the front (all that a step with no window
/// of its own, such as `open`, can show).
fn concerns(touched: Option<u64>, change: &Change) -> bool {
    touched.is_some_and(|window| change.window == window)
        || matches!(
            change.kind,
            ChangeKind::WindowOpened { .. }
                | ChangeKind::WindowClosed { .. }
                | ChangeKind::WindowFocused { .. }
        )
}

/// What the look ahead at a step found and the step itself goes on with. Empty
/// when nobody watches; the step then finds it where it begins.
#[derive(Default)]
struct Meant<'a> {
    /// For a step that names no control: the window at its point, the one
    /// with the keyboard, or the one a `focus` names, as the step began.
    /// Right before the input it is compared with the one there by then, so
    /// a window that comes while the watcher or the step waits gets nothing.
    window: Option<u64>,
    /// The same for the end of a drag.
    end: Option<u64>,
    /// The turn to send input.
    turn: Option<MutexGuard<'a, ()>>,
    /// How long the look ahead waited for the person already. The step itself
    /// waits only for what is left of [`GUARD_WAIT_MS`].
    waited: Duration,
    /// What the watcher was told, when there is one.
    told: Option<StepNotice>,
}

/// Where a click on a control goes.
struct Aimed {
    /// The place of the control. The click goes to its centre.
    place: Rect,
    /// The window that is there.
    under: u64,
    /// What was done because another part of the window was at the control's
    /// place, for the detail of the step. Empty for nothing.
    detail: String,
    focused: Option<Focused>,
}

/// A place where a control says it is and something else was found.
struct Doubt {
    place: Rect,
    /// Its centre, or `None` when that is outside the control's window.
    at: Option<Point>,
    /// The window that is there.
    under: Option<u64>,
    /// What can correct it.
    nudge: Nudge,
}

impl Doubt {
    /// The app can answer a move of the keyboard focus by opening a window of
    /// its own. So what is at the control after it must be the window that was
    /// there at the first look, or the control's own `window`, as when a list
    /// that hung over it has closed. A window that came meanwhile gets nothing.
    fn allows(&self, window: u64, now: u64) -> bool {
        now == window || Some(now) == self.under
    }
}

/// What a step has done between its first look at a control and the last one.
enum Since<'a> {
    /// It moved the keyboard focus, because of this doubt: see
    /// [`Doubt::allows`].
    Moved(&'a Doubt),
    /// It only asked, which takes time too. The window at the control must be
    /// the one that was there at first, given here, and no other. Where no
    /// window of the app was there it must be the control's own.
    Asked(Option<u64>),
}

/// May this step correct the place of its control? Only a click with the left
/// button does what giving the focus does, and with a key held down it can
/// act on a selection, whose start a moving focus can change.
fn corrects(step: &Step) -> bool {
    matches!(step, Step::Click { button: MouseButton::Left, with, .. } if with.is_empty())
}

/// A notice without the places that lie outside `screen`, the area of all
/// monitors: an app can say that a control is anywhere.
fn within(screen: Rect, mut notice: StepNotice) -> StepNotice {
    for place in [&mut notice.place, &mut notice.to] {
        *place = place.filter(|rect| screen.meets(rect));
    }
    notice
}

/// One end of a drag, found.
enum End {
    Control(RefTarget),
    Picture(Spot),
    Point(i32, i32),
}

impl End {
    /// The role and name of what is there.
    fn what(&self) -> (&str, &str) {
        match self {
            End::Control(t) => (&t.element.role, &t.element.name),
            End::Picture(spot) => (&spot.role, &spot.name),
            End::Point(..) => ("", ""),
        }
    }

    fn name(&self) -> String {
        match self {
            End::Control(t) => t.element.r.clone(),
            End::Picture(spot) => spot.r.clone(),
            End::Point(x, y) => format!("{x},{y}"),
        }
    }

    /// Is `now`, the window at its place, still its `own` one? For a ref a
    /// window that belongs to the own one will do as well.
    fn still_in(&self, own: u64, now: u64) -> std::result::Result<(), Stop> {
        if let End::Point(..) = self {
            return same_window_at_point(own, now);
        }
        if now == own || winlist::root_owner_of(winlist::hwnd_of(now)) == own {
            return Ok(());
        }
        Err(Stop::refused(
            ErrorCode::Refused,
            format!("another window covers {}", self.name()),
        ))
    }
}

// ------------------------------------------------------------------ engine

impl Engine {
    /// One step that is kept inside `bounds` while it is under way.
    pub fn act_within(&self, step: &Step, bounds: &dyn Bounds) -> StepResult {
        if self.stopped().is_some() {
            // Refused there like every step, and nothing is asked.
            return self.act(std::slice::from_ref(step), true).swap_remove(0);
        }
        let started = Instant::now();
        let mut result = self.run_step(0, step, bounds);
        result.ms = started.elapsed().as_secs_f64() * 1000.0;
        self.watcher.ends(&result);
        result
    }

    pub fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        let called = Instant::now();
        if steps.len() > MAX_STEPS {
            let refused: Vec<StepResult> = steps
                .iter()
                .enumerate()
                .map(|(index, step)| StepResult {
                    index,
                    step: echo(step, self.mask_without_asking(step)),
                    effect: Effect::Refused,
                    route: "none".to_string(),
                    detail: format!("{} steps in one call; the most is {MAX_STEPS}", steps.len()),
                    error: Some(ErrorCode::Invalid),
                    changes: Vec::new(),
                    ms: 0.0,
                    window: None,
                })
                .collect();
            refused.iter().for_each(|r| self.watcher.ends(r));
            return refused;
        }
        let mut out = Vec::with_capacity(steps.len());
        let mut failed = false;
        for (index, step) in steps.iter().enumerate() {
            let started = Instant::now();
            let mut result = if let Some(reason) = self.stopped() {
                StepResult {
                    index,
                    step: echo(step, self.mask_without_asking(step)),
                    effect: Effect::Refused,
                    route: "none".to_string(),
                    detail: reason.clone(),
                    error: Some(ErrorCode::Stopped),
                    changes: Vec::new(),
                    ms: 0.0,
                    window: None,
                }
            } else if failed && stop_on_error {
                StepResult {
                    index,
                    step: echo(step, self.mask_without_asking(step)),
                    effect: Effect::Skipped,
                    route: "none".to_string(),
                    detail: "an earlier step did not succeed".to_string(),
                    error: None,
                    changes: Vec::new(),
                    ms: 0.0,
                    window: None,
                }
            } else if let Err(e) = fits_in_call(steps, index, called.elapsed()) {
                StepResult {
                    index,
                    step: echo(step, self.mask_without_asking(step)),
                    effect: Effect::Refused,
                    route: "none".to_string(),
                    detail: e.message,
                    error: Some(e.code),
                    changes: Vec::new(),
                    ms: 0.0,
                    window: None,
                }
            } else {
                self.run_step(index, step, &Anywhere)
            };
            result.ms = started.elapsed().as_secs_f64() * 1000.0;
            if matches!(result.effect, Effect::Refused | Effect::Failed) {
                failed = true;
            }
            if result.effect != Effect::Skipped {
                self.watcher.ends(&result);
            }
            out.push(result);
        }
        out
    }

    /// Whether to hide a step's text when the step is not going to run:
    /// decided from the model alone, and hidden whenever that cannot tell.
    fn mask_without_asking(&self, step: &Step) -> bool {
        match step {
            Step::Set { target, .. }
            | Step::Type {
                into: Some(target), ..
            } => self.hides_text(target),
            Step::Type { into: None, .. } => true,
            _ => false,
        }
    }

    /// Is the element of a ref a password field, as far as the model knows?
    /// Unknown counts as yes.
    fn hides_text(&self, r: &str) -> bool {
        self.in_model(r, |e| e.password).unwrap_or(true)
    }

    /// The control that has the keyboard in a window, as the model has it.
    fn focused_in(&self, window: u64) -> Option<Element> {
        let scene = lock(&self.scene);
        let elements = &scene.models.get(&window)?.elements;
        // The first one is the window itself.
        elements.iter().skip(1).find(|e| e.focused).cloned()
    }

    /// Something about the element of a ref, as the model has it now.
    fn in_model<T>(&self, r: &str, get: impl Fn(&Element) -> T) -> Option<T> {
        let scene = lock(&self.scene);
        let RefState::Live { window, number } = scene.refs.lookup(r) else {
            return None;
        };
        let model = scene.models.get(&window)?;
        model.index.get(&number).map(|i| get(&model.elements[*i]))
    }

    /// The value the last read of its window found for the element of a ref.
    fn value_of(&self, r: &str) -> Option<String> {
        self.in_model(r, |e| e.value.clone()).flatten()
    }

    /// Does the element with keyboard focus hide its text? Unknown counts as
    /// yes, and so does no answer in this time.
    fn focus_hides_text(&self, most: Duration) -> bool {
        #[cfg(test)]
        if let Some(hides) = self.stand_in.focus_hides {
            return hides;
        }
        self.pool
            .run(most, uia::focused_is_password)
            .unwrap_or(true)
    }

    /// The last look before a text is typed into `window`, into the control
    /// `r` when the step names one. `masked` is set when the text turns out to
    /// be for a password field: the control may have become one or have passed
    /// the keyboard on to one inside it, and without a control the focus may
    /// have moved to one while the step waited.
    fn ready_to_type(
        &self,
        window: u64,
        r: Option<&str>,
        masked: &mut bool,
        bounds: &dyn Bounds,
    ) -> std::result::Result<(), Stop> {
        *masked |= r.is_some_and(|r| self.hides_text(r));
        *masked = mask_typed(*masked, self.focus_is_password());
        self.still_allowed(bounds.keyboard())?;
        same_window_in_front(window, winlist::keyboard_window())
    }

    fn focus_is_password(&self) -> bool {
        self.focus_hides_text(Duration::from_millis(300))
    }

    /// Does this control hide its text, as it says itself now? A window that
    /// is tracked is not always read again before a step, so the model can be
    /// behind. Unknown counts as yes.
    fn is_password_now(&self, target: &RefTarget) -> bool {
        let handle = target.handle.clone();
        self.pool
            .run(Duration::from_millis(300), move |uia| {
                let element = handle;
                Ok(uia::is_password(uia, &element.0))
            })
            .unwrap_or(true)
    }

    /// Nothing goes on after a stop.
    fn not_stopped(&self) -> std::result::Result<(), Stop> {
        match self.stopped() {
            Some(reason) => Err(Stop::refused(ErrorCode::Stopped, reason)),
            None => Ok(()),
        }
    }

    /// Where a control is now, for the watcher only. `None` when it does not
    /// show, as one that is scrolled away, and when there is no answer before
    /// `until`.
    fn place_now(&self, target: &RefTarget, until: Instant) -> Option<Rect> {
        if winlist::is_minimized(target.window) {
            return None;
        }
        let handle = target.handle.clone();
        let left = until.saturating_duration_since(Instant::now());
        let read = self.pool.run(left, move |_| {
            let element = handle;
            uia::current_rect(&element.0)
        });
        let rect = read.ok().filter(|rect| !rect.is_empty())?;
        let (x, y) = rect.center();
        let window = winlist::window_rect(winlist::hwnd_of(target.window));
        // A list that is open can reach out of the window it belongs to.
        (window.contains(x, y) || point_belongs_to(x, y, target.window)).then_some(rect)
    }

    /// Look ahead at a step, for the watcher: what it is about to do, where,
    /// and whether it would be turned down as things are now. It waits for
    /// the person and for the turn as the step does, and beyond that asks
    /// apps for [`NOTICE_DEADLINE`] at most. Nothing is scrolled or brought
    /// to the front.
    ///
    /// Nothing found here lets the step do anything. The watcher can take its
    /// time, so the step asks all of it again, from finding its control on.
    fn look_ahead(
        &self,
        step: &Step,
        bounds: &dyn Bounds,
    ) -> std::result::Result<(StepNotice, Meant<'_>), Stop> {
        let input = |e| Stop::from_error("input", e);
        let mut meant = Meant::default();
        if let Some(r) = step_ref(step) {
            let notice = if surface::is_ref(r) {
                self.surfaces.resolve(r).map_err(Stop::lost)?;
                if own_action_only(step) {
                    return Err(not_on_a_picture(r));
                }
                mistake(step)?;
                self.take_turn_for(&mut meant)?;
                let spot = self.surfaces.resolve(r).map_err(Stop::lost)?;
                notice_on_spot(step, &spot, spot.rect.center())
            } else {
                let target = self.resolve_ref(r).map_err(Stop::lost)?;
                let notice = self.look_at_control(step, &target, &mut meant);
                self.pool.dispose(target.handle);
                notice?
            };
            return Ok((notice, meant));
        }

        mistake(step)?;
        let notice = match step {
            Step::Drag { from, to, via, .. } => {
                let start = self.find_end(step, from)?;
                let end = match self.find_end(step, to) {
                    Ok(end) => end,
                    Err(stop) => {
                        self.done_with(start);
                        return Err(stop);
                    }
                };
                let notice = self.look_at_drag(step, [&start, &end], via, bounds, &mut meant);
                self.done_with(start);
                self.done_with(end);
                notice?
            }
            Step::Click { target, .. } | Step::Hover { target } | Step::Scroll { target, .. } => {
                let Target::Point { x, y } = target else {
                    return Err(Stop::refused(ErrorCode::Invalid, "the step names no point"));
                };
                let at = (*x, *y);
                let window = window_at_point(at)?;
                meant.window = Some(window);
                self.take_turn_for(&mut meant)?;
                same_window_at_point(window, winlist::window_at(*x, *y))?;
                if let Step::Click { count, with, .. } = step {
                    let with = click_keys(*count, with)?;
                    held::may_click(bounds, at, &with).map_err(input)?;
                    // A window that does not answer in time is given longer
                    // by the step itself.
                    let most = NOTICE_DEADLINE.as_millis() as u32;
                    let press = self.press_at_point(window, at, most);
                    if press == Press::Closes {
                        press.allowed(&format!("{x},{y}"), window)?;
                    }
                } else {
                    bounds.points(&[at]).map_err(input)?;
                }
                self.on_a_screen(&[at])?;
                notice_at(step, window, at)
            }
            Step::Type { .. } | Step::Key { .. } | Step::Hold { .. } => {
                let window = window_with_keyboard()?;
                meant.window = Some(window);
                self.take_turn_for(&mut meant)?;
                same_window_in_front(window, winlist::keyboard_window())?;
                bounds.keyboard().map_err(input)?;
                let secret = self.focus_hides_text(NOTICE_DEADLINE);
                let typed = matches!(step, Step::Type { .. });
                // The model may name another control when a signal waits.
                let current = typed && !self.signals.is_due(window);
                match current.then(|| self.focused_in(window)).flatten() {
                    Some(e) => notice_on(step, window, &e, Some(e.rect), secret),
                    None => notice(step, window, ("", ""), None, secret),
                }
            }
            Step::Focus { window } => {
                let info = winlist::resolve(window).map_err(input)?;
                meant.window = Some(info.id);
                self.take_turn_for(&mut meant)?;
                StepNotice {
                    real_input: false,
                    ..notice(step, info.id, ("", ""), Some(info.rect), false)
                }
            }
            Step::Open { .. } => {
                self.take_turn_for(&mut meant)?;
                StepNotice::new(step, false, false)
            }
            _ => StepNotice::new(step, false, false),
        };
        Ok((notice, meant))
    }

    /// Every one of these points has to be on a monitor. The input layer
    /// refuses the others with the same words, but only once the step has
    /// begun, and one that cannot run must not be shown as if it did.
    fn on_a_screen(&self, points: &[Point]) -> std::result::Result<(), Stop> {
        #[cfg(test)]
        if self.stand_in.any_point {
            return Ok(());
        }
        points
            .iter()
            .try_for_each(|&(x, y)| deskhawk_input::on_screen(x, y))
            .map_err(|e| Stop::from_error("input", e))
    }

    /// The part of [`Self::look_ahead`] for a step on a control.
    fn look_at_control<'a>(
        &'a self,
        step: &Step,
        target: &RefTarget,
        meant: &mut Meant<'a>,
    ) -> std::result::Result<StepNotice, Stop> {
        let e = &target.element;
        if let Some(why) = scene::close_refusal(step, e, target.window, CLOSE_CHORD) {
            return Err(Stop::refused(ErrorCode::Refused, why));
        }
        let action = own_action(step, target);
        if let Some(action) = action {
            needs_action(target, action)?;
        }
        // Every scroll waits for the person, also one that the control does.
        if action.is_none() || matches!(step, Step::Scroll { .. }) {
            mistake(step)?;
            self.take_turn_for(meant)?;
        }
        let writes = matches!(step, Step::Set { .. } | Step::Type { .. });
        let secret = writes && self.hides_text(&e.r);
        let place = self.place_now(target, Instant::now() + NOTICE_DEADLINE);
        Ok(StepNotice {
            real_input: action.is_none(),
            ..notice_on(step, target.window, e, place, secret)
        })
    }

    /// The part of [`Self::look_ahead`] for a drag.
    fn look_at_drag<'a>(
        &'a self,
        step: &Step,
        [start, end]: [&End; 2],
        via: &[Point],
        bounds: &dyn Bounds,
        meant: &mut Meant<'a>,
    ) -> std::result::Result<StepNotice, Stop> {
        let point = |end: &End| match end {
            End::Point(x, y) => Some((*x, *y)),
            _ => None,
        };
        meant.window = point(start).map(window_at_point).transpose()?;
        meant.end = point(end).map(window_at_point).transpose()?;
        self.take_turn_for(meant)?;
        for (at, was) in [(point(start), meant.window), (point(end), meant.end)] {
            if let (Some((x, y)), Some(was)) = (at, was) {
                same_window_at_point(was, winlist::window_at(x, y))?;
            }
        }
        // With a control at an end its window comes to the front first, so
        // what lies at the points now does not count.
        if let (Some(from), Some(to)) = (point(start), point(end)) {
            let way = [&[from], via, &[to]].concat();
            bounds
                .points(&way)
                .map_err(|e| Stop::from_error("input", e))?;
        }
        let ends = point(start).into_iter().chain(point(end));
        self.on_a_screen(&ends.chain(via.iter().copied()).collect::<Vec<_>>())?;
        let until = Instant::now() + NOTICE_DEADLINE;
        let place = |end: &End| match end {
            End::Control(t) => self.place_now(t, until),
            End::Picture(spot) => Some(spot.rect),
            End::Point(x, y) => Some(Rect::new(*x, *y, 1, 1)),
        };
        let window = match start {
            End::Control(t) => t.window,
            End::Picture(spot) => spot.window,
            End::Point(..) => meant.window.unwrap_or(0),
        };
        let (to_role, to_name) = end.what();
        Ok(StepNotice {
            to: place(end),
            to_role: to_role.into(),
            to_name: to_name.into(),
            ..notice(step, window, start.what(), place(start), false)
        })
    }

    fn run_step(&self, index: usize, step: &Step, bounds: &dyn Bounds) -> StepResult {
        let mut result = StepResult {
            index,
            step: String::new(),
            effect: Effect::Failed,
            route: "none".to_string(),
            detail: String::new(),
            error: None,
            changes: Vec::new(),
            ms: 0.0,
            window: None,
        };

        match step {
            Step::Wait { ms } => {
                result.step = echo(step, false);
                result.route = "wait".to_string();
                let since = self.timeline.seq();
                let until = Instant::now() + Duration::from_millis((*ms).min(MAX_WAIT_MS));
                let mut stopped = false;
                // The time the watcher takes is part of the wait, and what
                // changes meanwhile counts.
                self.watcher.begins(&StepNotice::new(step, false, false));
                loop {
                    let now = Instant::now();
                    if now >= until {
                        break;
                    }
                    if self.stopped().is_some() {
                        stopped = true;
                        break;
                    }
                    std::thread::sleep((until - now).min(Duration::from_millis(50)));
                }
                result.changes = self.timeline.changes_since(since).0;
                if stopped {
                    result.effect = Effect::Refused;
                    result.error = Some(ErrorCode::Stopped);
                    result.detail = "stopped while waiting".to_string();
                } else {
                    result.effect = if result.changes.is_empty() {
                        Effect::NoChange
                    } else {
                        Effect::Confirmed
                    };
                }
                return result;
            }
            Step::WaitFor { until, timeout_ms } => {
                result.step = echo(step, false);
                result.route = "wait".to_string();
                let since = self.timeline.seq();
                let total = (*timeout_ms).min(MAX_WAIT_MS);
                let started = Instant::now();
                if until.check().is_ok() {
                    self.watcher.begins(&StepNotice::new(step, false, false));
                }
                // Waited in slices so a stop ends it early.
                let verdict = loop {
                    if self.stopped().is_some() {
                        break Err(Error::new(ErrorCode::Stopped, "stopped while waiting"));
                    }
                    let left = total.saturating_sub(started.elapsed().as_millis() as u64);
                    match self.wait(since, until, left.min(500)) {
                        Ok(w) if w.met => break Ok(true),
                        Ok(_) if left <= 500 => break Ok(false),
                        Ok(_) => {}
                        Err(e) => break Err(e),
                    }
                };
                result.changes = self.timeline.changes_since(since).0;
                match verdict {
                    Ok(true) => result.effect = Effect::Confirmed,
                    Ok(false) => {
                        result.effect = Effect::Failed;
                        result.error = Some(ErrorCode::Timeout);
                        result.detail = until.unmet("the condition was not met within", total);
                    }
                    Err(e) => {
                        result.effect =
                            if e.code == ErrorCode::Stopped || e.code == ErrorCode::Invalid {
                                Effect::Refused
                            } else {
                                Effect::Failed
                            };
                        result.error = Some(e.code);
                        result.detail = e.message;
                    }
                }
                return result;
            }
            Step::Paste { text, into } => {
                result.step = echo(step, true);
                return self.paste(result, text, into.as_deref(), bounds);
            }
            Step::Arrange { window, to } => {
                result.step = echo(step, false);
                return self.arrange_step(Instant::now(), window, to, bounds, result);
            }
            Step::Menu { window, path } => {
                result.step = echo(step, false);
                return self.menu_step(Instant::now(), window, path, bounds, result);
            }
            _ => {}
        }

        if let Some(stop) = too_long_to_type(step) {
            result.step = echo(step, self.mask_without_asking(step));
            result.effect = stop.effect;
            result.error = Some(stop.code);
            result.detail = stop.detail;
            return result;
        }

        // The watcher is told here. It may take its time, so all that the
        // step relies on is read after this: which control it is and where,
        // what covers it, whether it hides its text, the app limit, and the
        // baselines its effect is judged by. Only a click whose place turns
        // out to be wrong tells it once more (see [`Self::correct`]) and reads
        // the place and what covers it again after that.
        let meant = if self.watcher.is_set() {
            match self.look_ahead(step, bounds) {
                Ok((notice, meant)) => {
                    let notice = within(crate::look::virtual_screen(), notice);
                    self.watcher.begins(&notice);
                    Meant {
                        told: Some(notice),
                        ..meant
                    }
                }
                Err(stop) => {
                    result.step = echo(step, self.mask_without_asking(step));
                    return self.finish(result, Err(stop));
                }
            }
        } else {
            Meant::default()
        };
        if let Err(stop) = self.not_stopped() {
            result.step = echo(step, self.mask_without_asking(step));
            return self.finish(result, Err(stop));
        }

        // A picture item has no control behind it: it is acted on by its
        // place on screen. Whether that place is a password field cannot be
        // known, so text for it is never echoed.
        if let Some(r) = step_ref(step).filter(|r| surface::is_ref(r)) {
            let masked = matches!(step, Step::Type { .. } | Step::Set { .. });
            result.step = echo(step, masked);
            return match self.surfaces.resolve(r) {
                Ok(spot) => self.finish(result, self.execute_on_picture(step, spot, meant, bounds)),
                Err(e) => {
                    result.effect = if e.code == ErrorCode::Invalid {
                        Effect::Refused
                    } else {
                        Effect::Failed
                    };
                    result.error = Some(e.code);
                    result.detail = e.message;
                    result
                }
            };
        }

        // Find the element first: the echo must know whether it is a
        // password field before any text is put into a result.
        let target = match step_ref(step) {
            Some(r) => match self.resolve_ref(r) {
                Ok(t) => Some(t),
                Err(e) => {
                    let stop = Stop::lost(e);
                    result.step = echo(step, self.mask_without_asking(step));
                    result.effect = stop.effect;
                    result.error = Some(stop.code);
                    result.detail = stop.detail;
                    return result;
                }
            },
            None => None,
        };
        let mut masked = match step {
            Step::Set { .. } | Step::Type { into: Some(_), .. } => {
                target.as_ref().is_none_or(|t| t.element.password)
            }
            Step::Type { into: None, .. } => true,
            _ => false,
        };
        // Typing with no target field reads the focus itself, before its wait
        // and just before the keys go out, and sets `masked`, so the echo is
        // built afterwards.
        let outcome = self.execute(step, target, meant, &mut masked, &mut result.window, bounds);
        result.step = echo(step, masked);
        self.finish(result, outcome)
    }

    /// Turn what a step did into its result: let it settle, then judge it
    /// by what entered the timeline.
    fn finish(&self, mut result: StepResult, outcome: Outcome) -> StepResult {
        match outcome {
            Err(stop) => {
                result.effect = stop.effect;
                result.error = Some(stop.code);
                result.detail = stop.detail;
                result.route = stop.route.to_string();
            }
            Ok(ran) => {
                let (mut changes, observed) = self.settle(&ran);
                let mut relevant = changes
                    .iter()
                    .any(|c| concerns(ran.touched, c) || concerns(ran.also, c));
                if let Some(focused) = &ran.focused {
                    changes = self.timeline.changes_since(focused.from).0;
                    relevant |= changes.iter().any(|c| focused.made(ran.touched, c));
                }
                let unread = ran.focused.as_ref().is_some_and(|focused| focused.unread);
                result.effect = if unread {
                    Effect::Unverified
                } else if relevant {
                    Effect::Confirmed
                } else if ran.blind || !observed {
                    Effect::Unverified
                } else {
                    Effect::NoChange
                };
                result.route = ran.route.to_string();
                result.detail = ran.detail;
                if let Some(set) = &ran.set {
                    let now = observed.then(|| self.value_of(&set.r)).flatten();
                    (result.effect, result.detail) =
                        set.judge(now.as_deref(), relevant, &result.detail, shown);
                }
                result.changes = changes;
            }
        }
        result
    }

    /// Make sure there is a "before" picture of a window and that its
    /// changes will enter the timeline. Returns whether it could be read.
    ///
    /// A window that is already tracked is kept current by its events and is
    /// read here only when a signal is waiting. A window that is not tracked
    /// yet is read first and tracked second, so that the difference from
    /// whatever old picture the engine had of it stays out of the timeline.
    fn baseline(&self, window: u64) -> bool {
        if window == 0 || !winlist::exists(window) {
            return false;
        }
        let tracked = {
            let scene = lock(&self.scene);
            scene.tracked.contains(&window) && scene.models.contains_key(&window)
        };
        if tracked {
            self.track(window);
            return !self.signals.is_due(window) || self.force_read(window).is_ok();
        }
        let read = self.force_read(window).is_ok();
        self.track(window);
        read
    }

    /// The "before" picture for a step that has just brought its window to
    /// the front or moved the keyboard focus: read now, whatever the
    /// signals say, so that what the preparation changed is not counted as
    /// the effect of the input that follows. Returns whether it was read.
    fn baseline_after_focus(&self, window: u64) -> bool {
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            return stage.reads();
        }
        if window == 0 {
            return false;
        }
        let read = self.force_read(window).is_ok();
        self.track(window);
        read
    }

    /// The last look before input goes out, for steps that did slow work
    /// (aiming, focusing, reading) after the guard cleared them.
    fn still_clear(&self) -> std::result::Result<(), Stop> {
        if let Some(reason) = self.stopped() {
            return Err(Stop::refused(ErrorCode::Stopped, reason.clone()));
        }
        #[cfg(test)]
        if self
            .stand_in
            .active
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(Stop::refused(ErrorCode::Paused, "a stand-in"));
        }
        match &self.guard {
            Some(guard) if guard.user_active_within(self.cfg.guard.pause_ms) => Err(Stop::refused(
                ErrorCode::Paused,
                "the person started using the mouse or keyboard",
            )),
            _ => Ok(()),
        }
    }

    /// The last look of a step whose place could change during its waits:
    /// `asked` is what the app limit says about it now.
    fn still_allowed(&self, asked: Result<()>) -> std::result::Result<(), Stop> {
        asked.map_err(|e| Stop::from_error("input", e))?;
        self.still_clear()
    }

    /// Type a text, looking again between batches of keys whether the engine
    /// was stopped or the person started using mouse or keyboard. When
    /// either happened the rest is not sent and no key is left held.
    fn type_text(&self, text: &str) -> std::result::Result<(), Stop> {
        let mut why = None;
        let typed = deskhawk_input::type_text_while(text, &mut || match self.still_clear() {
            Ok(()) => true,
            Err(stop) => {
                why = Some(stop);
                false
            }
        })
        .map_err(|e| Stop::from_error("input", e))?;
        if typed.interrupted {
            return Err(cut_short(
                why,
                typed.sent,
                text.chars().count(),
                "characters had been typed",
            ));
        }
        Ok(())
    }

    /// Turn the wheel at a point under the same watch as [`Self::type_text`].
    fn scroll_at(&self, x: i32, y: i32, dx: i32, dy: i32) -> std::result::Result<(), Stop> {
        let mut why = None;
        let scrolled =
            deskhawk_input::scroll_at_while(x, y, dx, dy, &mut || match self.still_clear() {
                Ok(()) => true,
                Err(stop) => {
                    why = Some(stop);
                    false
                }
            })
            .map_err(|e| Stop::from_error("input", e))?;
        if scrolled.interrupted {
            let total = (dx.unsigned_abs() + dy.unsigned_abs()) as usize;
            return Err(cut_short(
                why,
                scrolled.notches,
                total,
                "wheel notches had been sent",
            ));
        }
        Ok(())
    }

    /// Wait for the person to stop using mouse and keyboard, then for the
    /// turn to send input, which the step keeps until its input is out. The
    /// second wait can be long too, so person and stop are asked about again.
    /// `held` is the turn when the step has it already, and `waited` how long
    /// it waited for the person before that: both waits together last
    /// [`GUARD_WAIT_MS`] at most.
    fn clear_for_input<'a>(
        &'a self,
        held: Option<MutexGuard<'a, ()>>,
        waited: Duration,
    ) -> std::result::Result<MutexGuard<'a, ()>, Stop> {
        self.wait_for_person(waited)?;
        match held {
            Some(turn) => self.still_clear().map(|()| turn),
            None => self.take_turn(),
        }
    }

    /// The same for the look ahead, which hands on to the step what it has
    /// and how long it waited for the person.
    fn take_turn_for<'a>(&'a self, meant: &mut Meant<'a>) -> std::result::Result<(), Stop> {
        let begun = Instant::now();
        self.wait_for_person(Duration::ZERO)?;
        meant.waited = begun.elapsed();
        meant.turn = Some(self.take_turn()?);
        Ok(())
    }

    /// Wait for the person for what is left of [`GUARD_WAIT_MS`]. With nothing
    /// left it is asked once.
    fn wait_for_person(&self, waited: Duration) -> std::result::Result<(), Stop> {
        let left = GUARD_WAIT_MS.saturating_sub(waited.as_millis() as u64);
        #[cfg(test)]
        let stand_in = self.stand_in.person.as_ref().map(|person| person(left));
        #[cfg(not(test))]
        let stand_in: Option<Result<()>> = None;
        let guard = || self.guard.as_ref().map(|guard| guard.wait_clear(left));
        stand_in.or_else(guard).unwrap_or(Ok(())).map_err(|e| {
            let code = if e.code == ErrorCode::Stopped {
                ErrorCode::Stopped
            } else {
                ErrorCode::Paused
            };
            Stop::refused(code, e.message)
        })
    }

    /// Take the turn to send input. The step that has it can be held up by the
    /// watcher, a click even twice, which is no reason to turn this one down,
    /// so the wait is that much longer.
    fn take_turn(&self) -> std::result::Result<MutexGuard<'_, ()>, Stop> {
        let holds = self.watcher.holds_at_most().saturating_mul(2);
        let most = Duration::from_millis(GUARD_WAIT_MS).saturating_add(holds);
        self.turn
            .take(most, &|| self.still_clear().map_err(Stop::into_error))
            .map_err(|e| Stop::refused(e.code, e.message))
    }

    fn front(&self, window: u64) -> std::result::Result<(), Stop> {
        self.front_once(window, self.last_look(), &|| {})
    }

    /// The same for a step that waited since the app limit was asked: it is
    /// asked about the window again, before each request.
    fn front_within(&self, window: u64, bounds: &dyn Bounds) -> std::result::Result<(), Stop> {
        let last_look = self.last_look();
        let (limit, ask_limit) = Question::new();
        let look = move || {
            ask_limit()?;
            last_look()
        };
        self.front_once(window, look, &|| limit.answer(|| bounds.window(window)))
    }

    /// The same when `look` allows it, which is asked before each request.
    /// While this waits it does what `meanwhile` says, again and again.
    fn front_once(
        &self,
        window: u64,
        look: impl Fn() -> Result<()> + Send + 'static,
        meanwhile: &dyn Fn(),
    ) -> std::result::Result<(), Stop> {
        #[cfg(test)]
        if let Some(brings) = self.stand_in.brings.clone() {
            return self.front_by(move |now| brings(now), look, meanwhile);
        }
        self.front_by(move |now| bring_to_front(window, now), look, meanwhile)
    }

    /// The same, where `bring` does it. It asks the question it is given
    /// right before each request.
    fn front_by(
        &self,
        bring: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<()> + Send + 'static,
        look: impl Fn() -> Result<()> + Send + 'static,
        meanwhile: &dyn Fn(),
    ) -> std::result::Result<(), Stop> {
        let wait = Duration::from_millis(1500);
        let until = Instant::now() + wait;
        // A request goes out right after a look that allows it.
        let asked = Arc::new(Gate::default());
        let asks = Arc::clone(&asked);
        // After that time nobody waits for it, and the reply is out.
        let now = move || {
            if Instant::now() >= until {
                return Err(Error::timeout("nobody waits for this any more"));
            }
            look()?;
            asks.pass();
            Ok(())
        };
        let late = || {
            Error::timeout(
                "the program did not answer within 1500 ms; its window may still come to the front when it does",
            )
        };
        let sent = Arc::clone(&asked);
        let pending = self.pool.begin(None, move |_| {
            bring(&now)?;
            // A window that was asked takes its time to come. A person who
            // goes on, or a stop, ends the step also when it is there by now.
            match sent.passed() {
                true => now(),
                false => Ok(()),
            }
        });
        let done = loop {
            match pending.wait(Duration::from_millis(15)) {
                Some(done) => break done.flatten(),
                None if Instant::now() >= until => {
                    pending.abandon();
                    break Err(late());
                }
                None => meanwhile(),
            }
        };
        done.map_err(|e| {
            // Not the one of a `look` that says that its time is up.
            let e = match e.code {
                ErrorCode::Timeout if Instant::now() >= until => late(),
                _ => e,
            };
            if !asked.passed() {
                return Stop::from_error("input", e);
            }
            // The step did not leave everything as it was.
            let mut stop = Stop::failed("input", e);
            stop.detail
                .push_str("; by then the window had been asked to come to the front");
            stop
        })
    }

    fn window_appeared_since(&self, seq0: u64) -> bool {
        self.timeline.changes_since(seq0).0.iter().any(|c| {
            matches!(
                c.kind,
                ChangeKind::WindowOpened { .. } | ChangeKind::WindowFocused { .. }
            )
        })
    }

    /// Run a pattern call under its deadline. `Ok(true)` means the call was
    /// still running when the engine stopped waiting for it.
    fn pattern(&self, target: &RefTarget, op: PatternOp, seq0: u64) -> Result<bool> {
        let handle = target.handle.clone();
        let pending = self.pool.begin(None, move |_| {
            let element = handle;
            match op {
                PatternOp::Invoke => uia::invoke(&element.0),
                PatternOp::Set(text) => uia::set_value(&element.0, &text),
                PatternOp::Toggle(to) => uia::toggle(&element.0, to),
                PatternOp::Select => uia::select(&element.0),
                PatternOp::Expand(open) => uia::expand(&element.0, open),
                PatternOp::Scroll(dx, dy) => uia::scroll(&element.0, dx, dy),
            }
        });
        // This call is as good as out once a worker has it.
        let gate = Gate::default();
        gate.pass();
        self.await_action(pending, &gate, seq0, &|| {})
    }

    /// Wait for a call that goes through `gate` right before it asks the app
    /// to do something. One that has not got that far when the engine stops
    /// waiting is called off, and that is a `Timeout`. While it waits it does
    /// what `meanwhile` says, again and again.
    fn await_action(
        &self,
        pending: Pending<Result<()>>,
        gate: &Gate,
        seq0: u64,
        meanwhile: &dyn Fn(),
    ) -> Result<bool> {
        let started = Instant::now();
        loop {
            match pending.wait(Duration::from_millis(15)) {
                Some(Ok(done)) => return done.map(|_| false),
                Some(Err(e)) => return Err(e),
                None => meanwhile(),
            }
            let waited = started.elapsed();
            if waited >= PATTERN_DEADLINE {
                if gate.shut() {
                    pending.abandon();
                    return Err(Error::timeout("the app did not answer in time"));
                }
                return Ok(true);
            }
            // Once a window has appeared, the call is most likely held up
            // by a modal dialog it opened; waiting longer gains nothing.
            if waited >= Duration::from_millis(150)
                && gate.passed()
                && self.window_appeared_since(seq0)
            {
                return Ok(true);
            }
        }
    }

    /// Run a control's own action. `masked` says that the text of a `set` is
    /// for a password field, and is set when the read just before says so.
    fn pattern_step(
        &self,
        step: &Step,
        target: RefTarget,
        action: &str,
        op: PatternOp,
        masked: &mut bool,
        bounds: &dyn Bounds,
    ) -> Outcome {
        if let Err(stop) = needs_action(&target, action) {
            self.pool.dispose(target.handle);
            return Err(stop);
        }
        self.baseline(target.window);
        let set = match &op {
            PatternOp::Set(text) => {
                *masked |= self.hides_text(&target.element.r) || self.is_password_now(&target);
                let before = self.value_of(&target.element.r);
                let element = Element {
                    password: *masked,
                    ..target.element.clone()
                };
                Some(SetCheck::new(&element, text, before))
            }
            _ => None,
        };
        let blind = *masked;
        // The app limit was asked before the engine got the step. Scrolling
        // waited for the person, who can be back after the reads above.
        let last = bounds
            .step(step)
            .map_err(|e| Stop::from_error("none", e))
            .and_then(|()| match op {
                PatternOp::Scroll(..) => self.still_clear(),
                _ => self.not_stopped(),
            });
        if let Err(stop) = last {
            self.pool.dispose(target.handle);
            return Err(stop);
        }
        let seq0 = self.timeline.seq();
        let started = Instant::now();
        let outcome = self.pattern(&target, op, seq0);
        let window = target.window;
        self.pool.dispose(target.handle);
        match outcome {
            Ok(still_running) => Ok(Ran {
                route: "pattern",
                touched: Some(window),
                also: None,
                seq0,
                focused: None,
                detail: if still_running {
                    format!(
                        "the app had not finished the call after {} ms (a dialog may be open)",
                        started.elapsed().as_millis()
                    )
                } else {
                    String::new()
                },
                settle: Duration::from_millis(self.cfg.settle_deadline_ms),
                await_window: false,
                blind: blind || still_running,
                set,
            }),
            Err(e) => Err(Stop::from_error("pattern", e)),
        }
    }

    /// Asks the window again, just before a button in a top corner is
    /// pressed, whether that is its close button: it may have been too busy
    /// to answer when it was read. `place` is where the button is now.
    /// `own_action` says that the step runs the button's own action and
    /// sends nothing to its place. Then a button of the standard title bar
    /// is not asked about: it is known by its id, and where it says it is
    /// can be another button's place.
    fn check_press(
        &self,
        window: u64,
        e: &Element,
        place: Result<Rect>,
        own_action: bool,
    ) -> std::result::Result<(), Stop> {
        let button = e.role == "button";
        let standard = own_action && button && {
            let held = lock(&self.scene);
            let model = held.models.get(&window);
            model.is_some_and(|m| scene::in_standard_bar(&m.elements, &e.r))
        };
        let (in_corner, at) = match place {
            _ if !button || standard => (false, None),
            Ok(rect) => {
                let hwnd = winlist::hwnd_of(window);
                let in_corner = uia::in_top_corner(&rect, &winlist::window_rect(hwnd));
                let (x, y) = rect.center();
                let ask = || uia::hit_test(hwnd, x, y, CLOSE_ANSWER_MS);
                (in_corner, in_corner.then(ask).flatten())
            }
            // The step itself reports a control that is gone.
            Err(e) if e.code == ErrorCode::StaleRef => (false, None),
            // Too busy to say where the button is: judged by its last known
            // place, and there is no point to ask about.
            Err(_) => {
                let scene = lock(&self.scene);
                let model = scene.models.get(&window);
                let root = model.and_then(|m| m.elements.first());
                let in_corner = root.is_none_or(|w| uia::in_top_corner(&e.rect, &w.rect));
                (in_corner, None)
            }
        };
        press(button, scene::closes_window(e), in_corner, at).allowed(&e.r, window)
    }

    /// The place of an element, after scrolling it into view and bringing
    /// its window to the front, and the window that is at its centre, the
    /// point to aim at. Refuses when there is nothing to aim at or another
    /// window covers the point.
    fn aim(&self, target: &RefTarget) -> std::result::Result<(Rect, u64), Stop> {
        let rect = self.place_in_front(target)?;
        self.uncovered(target, rect).map(|under| (rect, under))
    }

    /// The first half of [`Self::aim`]: the place of an element, scrolled into
    /// view and with its window in front.
    fn place_in_front(&self, target: &RefTarget) -> std::result::Result<Rect, Stop> {
        let read = |element: &IUIAutomationElement| uia::current_rect(element);
        self.read_in_front(target, read)
    }

    /// Scroll an element into view, bring its window to the front and then
    /// `read` its place, and what else is asked of the app with it.
    fn read_in_front<T: Send + 'static>(
        &self,
        target: &RefTarget,
        read: impl FnOnce(&IUIAutomationElement) -> Result<T> + Send + 'static,
    ) -> std::result::Result<T, Stop> {
        let handle = target.handle.clone();
        let _ = self.pool.run(PATTERN_DEADLINE, move |_| {
            // Bound whole, so the closure owns the `Mta` wrapper and not the bare interface.
            let element = handle;
            uia::scroll_into_view(&element.0);
            Ok(())
        });
        self.front(target.window)?;
        let handle = target.handle.clone();
        let reread = self.pool.run(PATTERN_DEADLINE, move |_| {
            let element = handle;
            read(&element.0)
        });
        place_after_front(&target.element.r, reread)
    }

    /// The other half: the window at the centre of this place.
    fn uncovered(&self, target: &RefTarget, rect: Rect) -> std::result::Result<u64, Stop> {
        if rect.is_empty() {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no rectangle on screen", target.element.r),
            ));
        }
        let there = self.window_at(rect.center());
        self.if_own(there, target.window).ok_or_else(|| {
            Stop::refused(
                ErrorCode::Refused,
                format!("another window covers {}", target.element.r),
            )
        })
    }

    /// [`Self::uncovered`] for a step that has moved the keyboard focus: see
    /// [`Doubt::allows`].
    fn uncovered_since(
        &self,
        target: &RefTarget,
        wrong: &Doubt,
        rect: Rect,
    ) -> std::result::Result<u64, Stop> {
        let under = self.uncovered(target, rect)?;
        if wrong.allows(target.window, under) {
            return Ok(under);
        }
        let came = format!("another window of the app came over {}", target.element.r);
        Err(Stop::refused(ErrorCode::Refused, came))
    }

    /// The top-level window at a point now.
    fn window_at(&self, at: Point) -> u64 {
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            return stage.window_at(at);
        }
        winlist::window_at(at.0, at.1)
    }

    /// [`if_own`], which a unit test can answer.
    fn if_own(&self, found: u64, window: u64) -> Option<u64> {
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            return stage.owned(found).then_some(found);
        }
        if_own(found, window)
    }

    /// [`Self::aim`] for a click. Chromium can report a control at a place
    /// where it is not, so for a control of its the window is asked what is
    /// there, and when that is something else, the place is corrected where
    /// that can be done (see [`Self::correct`]). Every other control is aimed
    /// at as it says.
    ///
    /// All of this waits for the app. The place is read last, and the click
    /// takes its last looks after that: the button that closes the window, the
    /// app limit, the stop, the person and the window at the point. `moved` is
    /// kept true to what was done with the keyboard focus, also when the step
    /// ends here.
    fn aim_click(
        &self,
        step: &Step,
        target: &RefTarget,
        told: Option<StepNotice>,
        bounds: &dyn Bounds,
        moved: &mut Moved,
    ) -> std::result::Result<Aimed, Stop> {
        let as_reported = |(place, under)| Aimed {
            place,
            under,
            detail: String::new(),
            focused: None,
        };
        let corrects = corrects(step) && !winlist::is_own_window(target.window);
        let (chromium, place) = self.first_look(target, corrects)?;
        let under = self.uncovered(target, place);
        let window = winlist::window_rect(winlist::hwnd_of(target.window));
        let asks = place::to_ask(under.is_ok(), place, window).filter(|_| chromium);
        let Some(at) = asks else {
            return under.map(|under| as_reported((place, under)));
        };
        let under = under.ok();
        let corrected = match self.nudge_for(target, at) {
            Some(nudge) => {
                let wrong = Doubt {
                    place,
                    at,
                    under,
                    nudge,
                };
                self.correct(step, target, wrong, told, bounds, moved)?
            }
            None => None,
        };
        // The questions took their time.
        let asked = || self.aim_again(target, Since::Asked(under));
        corrected.map_or_else(|| asked().map(as_reported), Ok)
    }

    /// Scroll the control into view, bring its window to the front and read
    /// where it is. Also, when `asks`, whether it is one of Chromium.
    fn first_look(
        &self,
        target: &RefTarget,
        asks: bool,
    ) -> std::result::Result<(bool, Rect), Stop> {
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            let place = place_after_front(&target.element.r, stage.place())?;
            return Ok((asks && stage.chromium(), place));
        }
        // The place is asked last, so that it is no older than without this.
        self.read_in_front(target, move |element| {
            let chromium = asks && place::is_chromium(element);
            uia::current_rect(element).map(|place| (chromium, place))
        })
    }

    /// Something else is at the place of a control. When its app moves the
    /// keyboard focus, a browser reports the right place. So the control gets
    /// the focus, as the click itself would give it; one that has it already
    /// loses it to its page and gets it back. Then its place is read until it
    /// stands still and what is there is asked once more. `None` when the
    /// focus was not touched: the click then goes where it would have gone
    /// without all this.
    ///
    /// The app can do anything when the focus moves, such as open a dialog. So
    /// the looks of [`Self::may_focus`] come right before each of these calls,
    /// and a window that was not there before the first gets no click.
    fn correct(
        &self,
        step: &Step,
        target: &RefTarget,
        wrong: Doubt,
        told: Option<StepNotice>,
        bounds: &dyn Bounds,
        moved: &mut Moved,
    ) -> std::result::Result<Option<Aimed>, Stop> {
        // The picture before the first move, for the list of changes.
        self.baseline_after_focus(target.window);
        let mut focused = Focused {
            from: self.timeline.seq(),
            gave: None,
            unread: false,
        };
        // The app limit is asked about the control's window, not about the
        // point, which is in doubt. Where it says no, the click is left to
        // its own last look.
        if bounds.step(step).is_err() {
            return Ok(None);
        }
        let front = self.may_focus(target, &wrong, None, false)?;
        if wrong.nudge == Nudge::RoundTrip {
            let Some(page) = self.page_of(target)? else {
                return Ok(None);
            };
            // Finding it took the app its time.
            let still = self
                .still_allowed(bounds.step(step))
                .and_then(|()| self.may_focus(target, &wrong, Some(front), false));
            if let Err(stop) = still {
                self.pool.dispose(page);
                return Err(stop);
            }
            self.focus_page(page, moved)?;
            // The browser corrects the place while the focus is away.
            let read = || self.place_of(target, PLACE_DEADLINE);
            let _ = place::wait_for_place(wrong.place, read);
            self.still_allowed(bounds.step(step))?;
            self.may_focus(target, &wrong, Some(front), true)?;
        }
        self.focus_control(target, moved)?;
        if *moved == Moved::Given {
            focused.gave = Some(target.element.r.clone());
        }

        let read = || self.place_of(target, PATTERN_DEADLINE);
        let settled = match moved {
            Moved::Given | Moved::Back => place::wait_for_place(wrong.place, read),
            _ => read().map(|now| (now, false)),
        };
        let (now, moving) = place_again(&target.element.r, settled)?;
        self.uncovered_since(target, &wrong, now)?;
        let mut found = if now == wrong.place {
            Place::Unchanged
        } else if moving {
            Place::Moving
        } else {
            match self.found_at(target, now) {
                place::Found::Itself => Place::Changed,
                place::Found::Other => Place::Covered,
                place::Found::Unknown => Place::Unasked,
            }
        };
        let told = told.filter(|told| now != wrong.place && told.place != Some(now));
        if let Some(told) = told {
            // The watcher shows the wrong place. A step that is stopped by now
            // is not shown to move on. The watcher can take its time again.
            self.still_clear()?;
            let notice = StepNotice {
                place: Some(now),
                ..told
            };
            self.watcher
                .begins(&within(crate::look::virtual_screen(), notice));
            self.still_in_front(target.window)?;
        }
        let (place, under) = self.aim_again(target, Since::Moved(&wrong))?;
        if place != now {
            found = Place::Moving;
        }
        Ok(Some(Aimed {
            place,
            under,
            detail: place::outcome(*moved, found),
            focused: Some(focused),
        }))
    }

    /// The place of a control now, asked from its app.
    fn place_of(&self, target: &RefTarget, deadline: Duration) -> Result<Rect> {
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            return stage.place();
        }
        let handle = target.handle.clone();
        self.pool.run(deadline, move |_| {
            let element = handle;
            uia::current_rect(&element.0)
        })
    }

    /// The place a click goes to, read once everything that takes time is
    /// over, and the window there. Without an answer nothing is sent. The app
    /// gets as long for it as for the first read, because a question that went
    /// unanswered can still keep it busy. Which windows may be there by then
    /// depends on what happened `since` the first look.
    fn aim_again(
        &self,
        target: &RefTarget,
        since: Since<'_>,
    ) -> std::result::Result<(Rect, u64), Stop> {
        let r = &target.element.r;
        let place = place_again(r, self.place_of(target, PATTERN_DEADLINE))?;
        let under = match since {
            Since::Moved(wrong) => self.uncovered_since(target, wrong, place)?,
            Since::Asked(first) => {
                let under = self.uncovered(target, place)?;
                still_uncovered(r, first.unwrap_or(target.window), under)?;
                under
            }
        };
        Ok((place, under))
    }

    /// The window in front, which must be this one or one that it owns.
    fn still_in_front(&self, window: u64) -> std::result::Result<u64, Stop> {
        #[cfg(not(test))]
        let front = winlist::foreground();
        #[cfg(test)]
        let front = {
            let stage = self.stand_in.stage.as_ref();
            stage.map_or_else(winlist::foreground, |stage| stage.front())
        };
        self.if_own(front, window).ok_or_else(|| {
            Stop::refused(ErrorCode::Refused, "the element's window is not in front")
        })
    }

    /// The last looks before the keyboard focus is moved, which acts on the
    /// app: the stop, the person, a mouse button that is held down, and that the
    /// control's window is in front and at the place. Returns the window in front, which is the control's
    /// or one that it owns. The later looks of a step get it as `first`: a
    /// window of the app that came to the front since then ends the step,
    /// because nobody has looked at what the app does now. On the way `back`
    /// the control's own window may be at the place instead of the one that
    /// was there: a list that hung over it can have closed when the focus went
    /// away.
    fn may_focus(
        &self,
        target: &RefTarget,
        wrong: &Doubt,
        first: Option<u64>,
        back: bool,
    ) -> std::result::Result<u64, Stop> {
        let window = target.window;
        self.still_clear()?;
        self.no_button_down()?;
        let front = self.still_in_front(window)?;
        if first.is_some_and(|first| front != first && front != window) {
            let came = "another window of the app came to the front";
            return Err(Stop::refused(ErrorCode::Refused, came));
        }
        if let (Some(at), Some(under)) = (wrong.at, wrong.under) {
            let now = self.window_at(at);
            if !(back && wrong.allows(window, now)) {
                still_uncovered(&target.element.r, under, now)?;
            }
        }
        Ok(front)
    }

    /// A button that the person holds still is no recent input, so
    /// [`Self::still_clear`] does not see it. The input layer would refuse the
    /// click for it, but only after the focus had moved.
    fn no_button_down(&self) -> std::result::Result<(), Stop> {
        #[cfg(not(test))]
        let up = deskhawk_input::no_button_down();
        #[cfg(test)]
        let up = {
            let stage = self.stand_in.stage.as_ref();
            stage.map_or_else(deskhawk_input::no_button_down, |s| s.no_button_down())
        };
        up.map_err(|e| Stop::from_error("input", e))
    }

    /// Find the page of a control, to give it the keyboard focus. `None` when
    /// there is none that takes it. Nothing is moved here.
    fn page_of(
        &self,
        target: &RefTarget,
    ) -> std::result::Result<Option<Mta<IUIAutomationElement>>, Stop> {
        let (handle, window) = (target.handle.clone(), target.window);
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            let page = stage.page().map(|page| page.then_some(handle));
            return page.map_err(|e| Stop::failed("none", e));
        }
        let until = Instant::now() + place::PAGE_DEADLINE;
        let page = self.pool.run(place::FOCUS_DEADLINE, move |uia| {
            let element = handle;
            Ok(place::page_of(uia, &element.0, window, until).map(Mta))
        });
        page.map_err(|e| Stop::failed("none", e))
    }

    /// Give the keyboard focus to the page of a control that has it. When it
    /// cannot be told whether the focus left, the step ends here: a way back
    /// would be a guess.
    fn focus_page(
        &self,
        page: Mta<IUIAutomationElement>,
        moved: &mut Moved,
    ) -> std::result::Result<(), Stop> {
        let left = self.give_focus(page, true);
        *moved = match left {
            Ok(()) => Moved::ToPage,
            Err(_) => Moved::Unsure,
        };
        left.map_err(|e| Stop::failed("none", e))
    }

    /// The one call that moves the keyboard focus, to a control or (`_page`,
    /// for a unit test to tell) to the page of one. A call that waits for a
    /// worker until the step has given up on it is never made. One that the app
    /// is slow to answer can still move the focus after the step has ended, as
    /// for `type --into`.
    fn give_focus(&self, to: Mta<IUIAutomationElement>, _page: bool) -> Result<()> {
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            return stage.focus(_page);
        }
        self.pool.run(place::FOCUS_DEADLINE, move |_| {
            let element = to;
            uia::set_focus(&element.0)
        })
    }

    /// Give the keyboard focus to a control, or back to it. An app that
    /// answers with an error does not end the step, which goes on to the click
    /// at the place read after it. One that does not answer does, because the
    /// focus can then still move.
    fn focus_control(
        &self,
        target: &RefTarget,
        moved: &mut Moved,
    ) -> std::result::Result<(), Stop> {
        let given = self.give_focus(target.handle.clone(), false);
        let back = *moved == Moved::ToPage;
        let late = matches!(&given, Err(e) if e.code == ErrorCode::Timeout);
        *moved = match (&given, back) {
            (Err(_), false) if late => Moved::Unsure,
            (Err(_), true) if late => Moved::MaybeBack,
            (Ok(()), false) => Moved::Given,
            (Ok(()), true) => Moved::Back,
            (Err(_), false) => Moved::GivenError,
            (Err(_), true) => Moved::BackError,
        };
        match given {
            // Gone: what is at its old place is not it.
            Err(e) if late || e.code == ErrorCode::StaleRef => Err(Stop::failed("none", e)),
            _ => Ok(()),
        }
    }

    /// What the app says is at `at`, the place of the control (`None` when
    /// that is outside its window).
    fn ask_about(&self, target: &RefTarget, at: Option<Point>) -> Result<place::Answer> {
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            return stage.answer(at);
        }
        let (handle, window) = (target.handle.clone(), target.window);
        self.pool.run(place::ANSWER_DEADLINE, move |uia| {
            let element = handle;
            Ok(place::ask(uia, &element.0, window, at))
        })
    }

    /// What is at this new place of the control?
    fn found_at(&self, target: &RefTarget, place: Rect) -> place::Found {
        let answer = self.ask_about(target, Some(place.center()));
        answer.map_or(place::Found::Unknown, |answer| answer.found)
    }

    /// What the window says is at a point, as for a title bar button.
    fn hit_test(&self, window: u64, (x, y): Point) -> Option<usize> {
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            return stage.hit_test();
        }
        uia::hit_test(winlist::hwnd_of(window), x, y, CLOSE_ANSWER_MS)
    }

    /// Is something else at `at`, and what can this step do about it? Without
    /// an answer in time, nothing.
    fn nudge_for(&self, target: &RefTarget, at: Option<Point>) -> Option<Nudge> {
        let answer = self.ask_about(target, at).ok()?;
        let nudge = place::nudge(answer)?;
        if let Some(at) = at.filter(|_| target.element.role == "button") {
            let hit = self.hit_test(target.window, at);
            if place::is_window_button(answer.shows, hit) {
                return None;
            }
        }
        Some(nudge)
    }

    /// The input of a click on a control, and all that comes before it once
    /// the step has its turn. `moved` as in [`Self::aim_click`].
    fn click_on(
        &self,
        step: &Step,
        target: &RefTarget,
        told: Option<StepNotice>,
        bounds: &dyn Bounds,
        moved: &mut Moved,
    ) -> Outcome {
        let Step::Click {
            button,
            count,
            with,
            ..
        } = step
        else {
            return Err(Stop::refused(ErrorCode::Invalid, "the step is no click"));
        };
        let with = click_keys(*count, with)?;
        let window = target.window;
        let mut aimed = self.aim_click(step, target, told, bounds, moved)?;
        let (x, y) = aimed.place.center();
        let read = self.baseline_after_focus(window);
        if let Some(focused) = &mut aimed.focused {
            focused.unread = !read;
        }
        self.check_press(window, &target.element, Ok(aimed.place), false)?;
        self.still_allowed(held::may_click(bounds, (x, y), &with))?;
        still_uncovered(&target.element.r, aimed.under, self.window_at((x, y)))?;
        let seq0 = self.timeline.seq();
        self.press_mouse((x, y), *button, *count, &with)?;
        Ok(Ran {
            detail: aimed.detail,
            focused: aimed.focused,
            ..self.input_ran(Some(window), seq0, false)
        })
    }

    /// The input of a click, after all the last looks. The watcher hears of it
    /// from the input layer, which has checks of its own.
    fn press_mouse(
        &self,
        (x, y): Point,
        button: MouseButton,
        count: u8,
        with: &[Key],
    ) -> std::result::Result<(), Stop> {
        let goes_out = || self.watcher.clicks((x, y));
        #[cfg(test)]
        if let Some(stage) = &self.stand_in.stage {
            let done = stage.press((x, y), &goes_out);
            return done.map_err(|e| Stop::from_error("input", e));
        }
        deskhawk_input::click_telling(x, y, button, count, with, &goes_out)
            .map_err(|e| Stop::from_error("input", e))
    }

    /// Where to send input for a picture item: the centre of its place
    /// now, with its window in front and nothing covering it. Also the
    /// window that is at that point.
    fn aim_spot(&self, spot: &Spot) -> std::result::Result<(i32, i32, u64), Stop> {
        self.front(spot.window)?;
        // Its place is read again: coming to the front can move a window.
        let rect = place_after_front(&spot.r, self.surfaces.resolve(&spot.r).map(|s| s.rect))?;
        if rect.is_empty() {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no rectangle on screen", spot.r),
            ));
        }
        let (x, y) = rect.center();
        let Some(under) = own_window_at(x, y, spot.window) else {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("another window covers {}", spot.r),
            ));
        };
        Ok((x, y, under))
    }

    /// A step on a picture item. Real input at its place is all there is.
    fn execute_on_picture(
        &self,
        step: &Step,
        spot: Spot,
        meant: Meant<'_>,
        bounds: &dyn Bounds,
    ) -> Outcome {
        let window = spot.window;
        let input = |e| Stop::from_error("input", e);
        match step {
            Step::Click {
                button,
                count,
                with,
                ..
            } => {
                let with = click_keys(*count, with)?;
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                let (x, y, under) = self.aim_spot(&spot)?;
                self.baseline_after_focus(window);
                self.not_on_close(under, (x, y))?;
                self.still_allowed(held::may_click(bounds, (x, y), &with))?;
                still_uncovered(&spot.r, under, winlist::window_at(x, y))?;
                let seq0 = self.timeline.seq();
                self.press_mouse((x, y), *button, *count, &with)?;
                Ok(self.input_ran(Some(window), seq0, false))
            }
            Step::Hover { .. } => {
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                let (x, y, under) = self.aim_spot(&spot)?;
                self.baseline_after_focus(window);
                let still = || still_uncovered(&spot.r, under, winlist::window_at(x, y));
                self.hover_at((x, y), window, bounds, &still)
            }
            Step::Scroll { dx, dy, .. } => {
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                let (x, y, under) = self.aim_spot(&spot)?;
                self.baseline_after_focus(window);
                self.still_allowed(bounds.points(&[(x, y)]))?;
                still_uncovered(&spot.r, under, winlist::window_at(x, y))?;
                let seq0 = self.timeline.seq();
                self.scroll_at(x, y, *dx, *dy)?;
                Ok(self.input_ran(Some(window), seq0, false))
            }
            Step::Type { text, .. } => {
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                let (x, y, under) = self.aim_spot(&spot)?;
                self.baseline_after_focus(window);
                self.not_on_close(under, (x, y))?;
                self.still_allowed(bounds.points(&[(x, y)]))?;
                still_uncovered(&spot.r, under, winlist::window_at(x, y))?;
                let seq0 = self.timeline.seq();
                deskhawk_input::click_at(x, y, MouseButton::Left, 1).map_err(input)?;
                // Typing goes to whatever has focus, so the window must
                // still be in front after the click.
                let front = if_own(winlist::foreground(), window).ok_or_else(|| {
                    Stop::refused(ErrorCode::Refused, "the item's window is not in front")
                })?;
                self.still_allowed(bounds.keyboard())?;
                same_window_in_front(front, winlist::keyboard_window())?;
                self.type_text(text)?;
                Ok(self.input_ran(Some(window), seq0, false))
            }
            _ => Err(not_on_a_picture(&spot.r)),
        }
    }

    /// `blind` as in [`Ran`]. With no window to look at the effect cannot
    /// show either.
    fn input_ran(&self, touched: Option<u64>, seq0: u64, blind: bool) -> Ran {
        Ran {
            route: "input",
            touched,
            also: None,
            seq0,
            focused: None,
            detail: String::new(),
            settle: Duration::from_millis(self.cfg.settle_deadline_ms),
            await_window: false,
            blind: blind || touched.is_none(),
            set: None,
        }
    }

    /// Rest the pointer on a point of `window`, whose baseline is taken, and
    /// give what that brings up the time to show. `still` is the last look at
    /// what is at the point.
    fn hover_at(
        &self,
        at: Point,
        window: u64,
        bounds: &dyn Bounds,
        still: &dyn Fn() -> std::result::Result<(), Stop>,
    ) -> Outcome {
        let before = winlist::popups_of(window);
        // The point can be in a popup that `window` owns.
        let under = |p: Point| winlist::window_at(p.0, p.1);
        let here = under(at);
        let beside = held::beside(at, |p| under(p) == here);
        self.still_allowed(bounds.points(&[beside, at]))?;
        still()?;
        let seq0 = self.timeline.seq();
        deskhawk_input::hover(at, beside).map_err(|e| Stop::from_error("input", e))?;
        self.wait_for_popup(window, &before, seq0);
        Ok(self.input_ran((window != 0).then_some(window), seq0, false))
    }

    /// Wait until something in this window changed or a popup came up. A
    /// popup that is a window of its own is in no list and often in no tree,
    /// so it is read here, and what it shows goes into the timeline as a
    /// note.
    fn wait_for_popup(&self, window: u64, before: &[(u64, Rect)], seq0: u64) {
        let most = HOVER_WAIT.min(Duration::from_millis(self.cfg.settle_deadline_ms));
        let until = Instant::now() + most;
        // A popup may show before its text does, so it is read more than
        // once, but not for as long as the wait lasts.
        let mut reads = 0;
        loop {
            let mut noted = false;
            for popup in winlist::popups_of(window) {
                // One that is used again for the next control has moved.
                if before.contains(&popup) || reads == POPUP_READS || Instant::now() >= until {
                    continue;
                }
                reads += 1;
                let read = self.pool.run(Duration::from_millis(500), move |uia| {
                    let read = uia::read_window(uia, winlist::hwnd_of(popup.0))?;
                    Ok(uia::popup_line(&read.nodes))
                });
                if let Ok(Some(text)) = read {
                    self.timeline.push(window, ChangeKind::Note { text });
                    noted = true;
                }
            }
            let (changes, _) = self.timeline.changes_since(seq0);
            if noted
                || changes.iter().any(|c| concerns(Some(window), c))
                || Instant::now() >= until
                || self.still_clear().is_err()
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// A point on the close button of `window`, the one the step is meant
    /// for, is turned down like the button itself, and so is one near a top
    /// corner when the window does not say in time what is there. The window
    /// is asked now, because it may have been too busy to answer when it was
    /// read.
    fn not_on_close(&self, window: u64, (x, y): Point) -> std::result::Result<(), Stop> {
        // The refusal tells how to close the window: never another one.
        same_window_at_point(window, winlist::window_at(x, y))?;
        if window == 0 {
            return Ok(());
        }
        let hwnd = winlist::hwnd_of(window);
        let press = self.press_at_point(window, (x, y), CLOSE_ANSWER_MS);
        // A program with higher rights never answers, however often it is
        // asked, and no input of ours arrives there. A window that has just
        // closed has no process.
        let pid = winlist::pid_of(hwnd);
        if press == Press::Unknown && pid != 0 && !winlist::process_info(pid).1 {
            return Err(Stop::refused(
                ErrorCode::NoAccess,
                "the window belongs to a more privileged process",
            ));
        }
        press.allowed(&format!("{x},{y}"), window)
    }

    /// What a press at a point of `window` would do, when the window says so
    /// within `most` milliseconds.
    fn press_at_point(&self, window: u64, (x, y): Point, most: u32) -> Press {
        if window == 0 {
            return Press::Go;
        }
        let hwnd = winlist::hwnd_of(window);
        let marked = lock(&self.scene)
            .models
            .get(&window)
            .is_some_and(|m| scene::close_at(&m.elements, x, y).is_some());
        let ask = || uia::hit_test(hwnd, x, y, most);
        let answer = (!marked).then(ask).flatten();
        let (rect, dpi) = (winlist::window_rect(hwnd), winlist::screen_dpi(hwnd));
        press_at(marked, (x, y), &rect, dpi, answer)
    }

    /// Find one end of a drag. The caller gives a control back with
    /// [`Self::done_with`].
    fn find_end(&self, step: &Step, target: &Target) -> std::result::Result<End, Stop> {
        let r = match target {
            Target::Point { x, y } => return Ok(End::Point(*x, *y)),
            Target::Ref(r) => r,
        };
        if surface::is_ref(r) {
            let spot = self.surfaces.resolve(r).map_err(Stop::lost)?;
            return Ok(End::Picture(spot));
        }
        let t = self.resolve_ref(r).map_err(Stop::lost)?;
        if let Some(why) = scene::close_refusal(step, &t.element, t.window, CLOSE_CHORD) {
            self.pool.dispose(t.handle);
            return Err(Stop::refused(ErrorCode::Refused, why));
        }
        Ok(End::Control(t))
    }

    fn done_with(&self, end: End) {
        if let End::Control(t) = end {
            self.pool.dispose(t.handle);
        }
    }

    /// The place of an end, scrolled into view and with its window in front,
    /// and the window that is at its centre. A picture item and a point have
    /// a place of one pixel.
    fn aim_end(&self, end: &End) -> std::result::Result<(Rect, u64), Stop> {
        let (x, y, under) = match end {
            End::Control(t) => return self.aim(t),
            End::Picture(spot) => self.aim_spot(spot)?,
            End::Point(x, y) => (*x, *y, window_at_point((*x, *y))?),
        };
        Ok((Rect::new(x, y, 1, 1), under))
    }

    /// The same as it is now, when the end shows. Nothing is scrolled or
    /// raised.
    fn look_at_end(&self, end: &End) -> std::result::Result<Option<(Rect, u64)>, Stop> {
        let (rect, window) = match end {
            End::Point(..) => return self.aim_end(end).map(Some),
            End::Picture(spot) => {
                let now = self.surfaces.resolve(&spot.r).map_err(Stop::lost)?;
                (now.rect, spot.window)
            }
            End::Control(t) => {
                let handle = t.handle.clone();
                let read = self.pool.run(PATTERN_DEADLINE, move |_| {
                    let element = handle;
                    uia::current_rect(&element.0)
                });
                (place_after_front(&t.element.r, read)?, t.window)
            }
        };
        if rect.is_empty() {
            return Ok(None);
        }
        let (x, y) = rect.center();
        Ok(own_window_at(x, y, window).map(|under| (rect, under)))
    }

    /// The places of both ends of a drag when both of them show, each with
    /// the window that is at its centre.
    fn aim_both(&self, start: &End, end: &End) -> std::result::Result<[(Rect, u64); 2], Stop> {
        // Bringing one into view can scroll the other away. The second time
        // both stay where they are, if they fit.
        for _ in 0..2 {
            let was = self.aim_end(end)?.0.center();
            // The start comes last, so that its window is the one in front.
            let from = self.aim_end(start)?;
            match self.look_at_end(end)? {
                Some(to) if held::same_place(was, to.0.center()) => return Ok([from, to]),
                Some(_) => {}
                None => break,
            }
        }
        Err(Stop::refused(
            ErrorCode::Refused,
            format!(
                "{} and {} do not show at the same time, as a drag needs",
                start.name(),
                end.name()
            ),
        ))
    }

    /// Drag from one place to another.
    fn drag(&self, step: &Step, meant: Meant<'_>, bounds: &dyn Bounds) -> Outcome {
        let Step::Drag {
            from,
            to,
            via,
            button,
        } = step
        else {
            return Err(Stop::refused(ErrorCode::Invalid, "not a drag"));
        };
        held::check_via(via).map_err(|e| Stop::from_error("input", e))?;
        let start = self.find_end(step, from)?;
        let end = match self.find_end(step, to) {
            Ok(end) => end,
            Err(stop) => {
                self.done_with(start);
                return Err(stop);
            }
        };
        let done = self.drag_between([&start, &end], meant, via, *button, bounds);
        self.done_with(start);
        self.done_with(end);
        done
    }

    fn drag_between(
        &self,
        [start, end]: [&End; 2],
        meant: Meant<'_>,
        via: &[Point],
        button: MouseButton,
        bounds: &dyn Bounds,
    ) -> Outcome {
        let window = |p: Point| winlist::window_at(p.0, p.1);
        // A point is what the agent saw there: neither the wait nor bringing
        // the other end to the front must put another window on it.
        let own = |end: &End, meant: Option<u64>| match end {
            End::Control(t) => Ok(t.window),
            End::Picture(spot) => Ok(spot.window),
            End::Point(x, y) => meant.map_or_else(|| window_at_point((*x, *y)), Ok),
        };
        let own = [own(start, meant.window)?, own(end, meant.end)?];
        let _turn = self.clear_for_input(meant.turn, meant.waited)?;
        // Every later look is compared with `began` and `ends`, the windows
        // that were there when the step took aim, so they have to be the
        // right ones.
        let [(start_place, began), (end_place, ends)] = self.aim_both(start, end)?;
        let (from, to) = (start_place.center(), end_place.center());
        let way = Way::new(from, via, to).map_err(|e| Stop::from_error("input", e))?;
        start.still_in(own[0], began)?;
        end.still_in(own[1], ends)?;
        self.baseline_after_focus(began);
        if ends != began {
            self.baseline(ends);
        }
        for (end, place, on) in [(start, start_place, began), (end, end_place, ends)] {
            if let End::Control(t) = end {
                self.check_press(t.window, &t.element, Ok(place), false)?;
            }
            self.not_on_close(on, place.center())?;
        }
        same_window_at_point(began, window(from))?;
        same_window_at_point(ends, window(to))?;

        // The last look before the button goes down.
        let begins = || same_window_at_point(began, window(from)).map_err(Stop::into_error);
        // And the one before it comes up. The program the drag began in may
        // show what is dragged in a window of its own.
        let program = |window: u64| winlist::pid_of(winlist::hwnd_of(window));
        let (mine, before) = (program(began), winlist::shown_handles());
        let lands = || {
            let on = window(to);
            let own = mine != 0 && program(on) == mine;
            if held::may_land(on, began, ends, &before, own) {
                Ok(())
            } else {
                Err(Error::refused("another window came over its end"))
            }
        };
        let clear = || self.still_clear().map_err(Stop::into_error);
        let seq0 = self.timeline.seq();
        deskhawk_input::drag(&way, button, &clear, bounds, &begins, &lands).map_err(|cut| {
            let said = cut.of_drag(&way);
            Stop::from_cut(cut, said)
        })?;
        Ok(Ran {
            also: (began != ends && began != 0).then_some(began),
            ..self.input_ran((ends != 0).then_some(ends), seq0, began == 0)
        })
    }

    fn execute(
        &self,
        step: &Step,
        target: Option<RefTarget>,
        meant: Meant<'_>,
        masked: &mut bool,
        used: &mut Option<u64>,
        bounds: &dyn Bounds,
    ) -> Outcome {
        let missing = || Stop::refused(ErrorCode::Invalid, "the step names no element");
        let target = match target {
            Some(t) => match scene::close_refusal(step, &t.element, t.window, CLOSE_CHORD) {
                Some(why) => {
                    self.pool.dispose(t.handle);
                    return Err(Stop::refused(ErrorCode::Refused, why));
                }
                None => Some(t),
            },
            None => None,
        };
        match step {
            Step::Invoke { .. } => {
                let target = target.ok_or_else(missing)?;
                let handle = target.handle.clone();
                let place = self.pool.run(PLACE_DEADLINE, move |_| {
                    let element = handle;
                    uia::current_rect(&element.0)
                });
                let checked = self.check_press(target.window, &target.element, place, true);
                if let Err(stop) = checked {
                    self.pool.dispose(target.handle);
                    return Err(stop);
                }
                self.pattern_step(
                    step,
                    target,
                    "invoke",
                    PatternOp::Invoke,
                    &mut false,
                    bounds,
                )
            }
            Step::Set { text, .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "set",
                PatternOp::Set(text.clone()),
                masked,
                bounds,
            ),
            Step::Toggle { to, .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "toggle",
                PatternOp::Toggle(*to),
                &mut false,
                bounds,
            ),
            Step::Select { .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "select",
                PatternOp::Select,
                &mut false,
                bounds,
            ),
            Step::Expand { open, .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "expand",
                PatternOp::Expand(*open),
                &mut false,
                bounds,
            ),

            Step::Click {
                target: Target::Ref(_),
                count,
                with,
                ..
            } => {
                // Always the mouse, as a person would: a page can tell a
                // click from an accessibility action (which moves the
                // keyboard focus to the control). `invoke` and `select` are
                // the steps for a control's own action.
                let target = target.ok_or_else(missing)?;
                if let Err(stop) = click_keys(*count, with) {
                    self.pool.dispose(target.handle);
                    return Err(stop);
                }
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                let mut moved = Moved::No;
                let outcome = self.click_on(step, &target, meant.told, bounds, &mut moved);
                self.pool.dispose(target.handle);
                outcome.map_err(|stop| stop.after(moved))
            }
            Step::Click {
                target: Target::Point { x, y },
                button,
                count,
                with,
            } => {
                let with = click_keys(*count, with)?;
                // The click is meant for what is there now, not for what
                // comes there while the step waits.
                let window = meant.window.map_or_else(|| window_at_point((*x, *y)), Ok)?;
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                self.baseline(window);
                self.not_on_close(window, (*x, *y))?;
                self.still_allowed(held::may_click(bounds, (*x, *y), &with))?;
                same_window_at_point(window, winlist::window_at(*x, *y))?;
                let seq0 = self.timeline.seq();
                self.press_mouse((*x, *y), *button, *count, &with)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Hover {
                target: Target::Ref(_),
            } => {
                let target = target.ok_or_else(missing)?;
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                let aimed = self.aim(&target);
                let window = target.window;
                self.pool.dispose(target.handle);
                let (place, under) = aimed?;
                let (x, y) = place.center();
                self.baseline_after_focus(window);
                let still = || still_uncovered(&target.element.r, under, winlist::window_at(x, y));
                self.hover_at((x, y), window, bounds, &still)
            }
            Step::Hover {
                target: Target::Point { x, y },
            } => {
                let window = meant.window.map_or_else(|| window_at_point((*x, *y)), Ok)?;
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                self.baseline(window);
                let still = || same_window_at_point(window, winlist::window_at(*x, *y));
                self.hover_at((*x, *y), window, bounds, &still)
            }
            Step::Drag { .. } => self.drag(step, meant, bounds),

            Step::Scroll {
                target: Target::Ref(_),
                dx,
                dy,
            } => {
                let target = target.ok_or_else(missing)?;
                // A person who uses the PC can be reading what it scrolls, so
                // the control's own scrolling waits for them as the wheel does.
                let _turn = match self.clear_for_input(meant.turn, meant.waited) {
                    Ok(turn) => turn,
                    Err(stop) => {
                        self.pool.dispose(target.handle);
                        return Err(stop);
                    }
                };
                if has_action(&target, "scroll") {
                    return self.pattern_step(
                        step,
                        target,
                        "scroll",
                        PatternOp::Scroll(*dx, *dy),
                        &mut false,
                        bounds,
                    );
                }
                let aimed = self.aim(&target);
                let window = target.window;
                self.pool.dispose(target.handle);
                let (place, under) = aimed?;
                let (x, y) = place.center();
                self.baseline_after_focus(window);
                self.still_allowed(bounds.points(&[(x, y)]))?;
                still_uncovered(&target.element.r, under, winlist::window_at(x, y))?;
                let seq0 = self.timeline.seq();
                self.scroll_at(x, y, *dx, *dy)?;
                Ok(self.input_ran(Some(window), seq0, false))
            }
            Step::Scroll {
                target: Target::Point { x, y },
                dx,
                dy,
            } => {
                let window = meant.window.map_or_else(|| window_at_point((*x, *y)), Ok)?;
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                self.baseline(window);
                self.still_allowed(bounds.points(&[(*x, *y)]))?;
                same_window_at_point(window, winlist::window_at(*x, *y))?;
                let seq0 = self.timeline.seq();
                self.scroll_at(*x, *y, *dx, *dy)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Type {
                text,
                into: Some(_),
            } => {
                let target = target.ok_or_else(missing)?;
                let window = target.window;
                let ready = self
                    .clear_for_input(meant.turn, meant.waited)
                    .and_then(|turn| self.front_within(window, bounds).map(|()| turn));
                let _turn = match ready {
                    Ok(turn) => turn,
                    Err(stop) => {
                        self.pool.dispose(target.handle);
                        return Err(stop);
                    }
                };
                let handle = target.handle.clone();
                let focused = self
                    .pool
                    .run(PATTERN_DEADLINE, move |_| {
                        let element = handle;
                        uia::set_focus(&element.0)
                    })
                    .map_err(|e| Stop::from_error("input", e));
                self.pool.dispose(target.handle);
                focused?;
                // Typing goes to whatever has focus, so the window must
                // really be in front before the first key.
                let front = if_own(winlist::foreground(), window).ok_or_else(|| {
                    Stop::refused(ErrorCode::Refused, "the element's window is not in front")
                })?;
                self.baseline_after_focus(window);
                self.ready_to_type(front, Some(&target.element.r), masked, bounds)?;
                let seq0 = self.timeline.seq();
                self.type_text(text)?;
                Ok(self.input_ran(Some(window), seq0, *masked))
            }
            Step::Type { text, into: None } => {
                // The keys are meant for the window that has them now, not
                // for one that comes to the front while the step reads or
                // waits.
                let window = meant.window.map_or_else(window_with_keyboard, Ok)?;
                *masked = self.focus_is_password();
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                self.baseline(window);
                self.ready_to_type(window, None, masked, bounds)?;
                let seq0 = self.timeline.seq();
                self.type_text(text)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, *masked))
            }
            Step::Key { chord } => {
                // A chord that does not parse is refused before any waiting.
                deskhawk_input::parse_chord(chord).map_err(|e| Stop::from_error("input", e))?;
                let window = meant.window.map_or_else(window_with_keyboard, Ok)?;
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                self.baseline(window);
                // What a key does in a password field does not show.
                let blind = self.focus_is_password();
                self.still_allowed(bounds.keyboard())?;
                same_window_in_front(window, winlist::keyboard_window())?;
                let seq0 = self.timeline.seq();
                deskhawk_input::press(chord).map_err(|e| Stop::from_error("input", e))?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, blind))
            }
            Step::Hold { chord, ms } => {
                let refused = |e| Stop::from_error("input", e);
                let chord = deskhawk_input::parse_chord(chord).map_err(refused)?;
                let time = held::hold_time(*ms).map_err(refused)?;
                let window = meant.window.map_or_else(window_with_keyboard, Ok)?;
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                self.baseline(window);
                let blind = self.focus_is_password();
                let seq0 = self.timeline.seq();
                let clear = || self.still_clear().map_err(Stop::into_error);
                let begins = || {
                    same_window_in_front(window, winlist::keyboard_window())
                        .map_err(Stop::into_error)
                };
                deskhawk_input::hold(&chord, time, &clear, bounds, &begins).map_err(|cut| {
                    let said = cut.of_hold(time);
                    Stop::from_cut(cut, said)
                })?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, blind))
            }

            Step::Focus { window } => {
                // The window picked when the step began, also when another
                // one would be picked by now.
                let picked = meant.window.map(WindowSel::Id);
                let info = winlist::resolve(picked.as_ref().unwrap_or(window))
                    .map_err(|e| Stop::from_error("input", e))?;
                // Taking the foreground interrupts a person as much as a key press does.
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                *used = Some(info.id);
                self.baseline(info.id);
                // The limit is asked about this very window. The words of the
                // step could mean another one by now, one inside the limit.
                self.still_allowed(bounds.step(&Step::Focus {
                    window: WindowSel::Id(info.id),
                }))?;
                let seq0 = self.timeline.seq();
                self.front(info.id)?;
                Ok(self.input_ran(Some(info.id), seq0, false))
            }
            Step::Open { target } => {
                // Opening a program takes the keyboard focus from the person.
                let _turn = self.clear_for_input(meant.turn, meant.waited)?;
                self.still_allowed(bounds.step(step))?;
                let seq0 = self.timeline.seq();
                deskhawk_input::open(target).map_err(|e| Stop::from_error("shell", e))?;
                Ok(Ran {
                    route: "shell",
                    touched: None,
                    also: None,
                    seq0,
                    detail: String::new(),
                    settle: OPEN_SETTLE,
                    focused: None,
                    await_window: true,
                    blind: false,
                    set: None,
                })
            }
            Step::Wait { .. } | Step::WaitFor { .. } => Err(Stop::refused(
                ErrorCode::Invalid,
                "waits are handled before this point",
            )),
            Step::Paste { .. } => Err(Stop::refused(
                ErrorCode::Invalid,
                "a paste is handled before this point",
            )),
            Step::Arrange { .. } | Step::Menu { .. } => Err(Stop::refused(
                ErrorCode::Invalid,
                "window and menu steps are handled before this point",
            )),
        }
    }

    /// Block until the timeline has an entry newer than `cursor` or the
    /// clock reaches `at`, whichever is first. A timed wait on a condition
    /// variable can come back a scheduler tick (about 16 ms) late on
    /// Windows; a sleep does not, so the last stretch is slept in slices.
    fn wait_for_news(&self, cursor: u64, at: Instant) {
        const COARSE: Duration = Duration::from_millis(20);
        loop {
            let now = Instant::now();
            if now >= at || self.timeline.seq() > cursor {
                return;
            }
            let left = at - now;
            if left > COARSE {
                self.timeline.wait_newer(cursor, left - COARSE);
            } else {
                std::thread::sleep(left.min(Duration::from_millis(2)));
            }
        }
    }

    /// Wait until the timeline has been quiet for `settle_quiet_ms` (or the
    /// step's settle deadline), reading the touched window once at the start
    /// and once at the end so an effect is seen even when no event fired.
    /// Returns the changes since the step began and whether the effect
    /// could have been observed at all.
    fn settle(&self, ran: &Ran) -> (Vec<Change>, bool) {
        let end = Instant::now();
        let deadline = end + ran.settle;
        // A window read by its picture reports later than one with a tree.
        let pictured = ran.touched.is_some_and(|w| self.surfaces.watching(w));
        let also_pictured = ran.also.is_some_and(|w| self.surfaces.watching(w));
        let quiet =
            Duration::from_millis(self.cfg.settle_quiet_ms).max(if pictured || also_pictured {
                PICTURE_QUIET
            } else {
                Duration::ZERO
            });
        // Window-level effects (a window opening) are always observable;
        // effects inside a window only when it can be read: it has a tree,
        // or its picture is being read.
        let mut observed = ran.touched.is_none();

        if let Some(window) = ran.touched {
            if let Ok(read) = self.force_read(window) {
                observed = read.has_tree || pictured;
            }
        }
        let read_also = || {
            ran.also.is_none_or(|w| {
                also_pictured
                    || !winlist::exists(w)
                    || self.force_read(w).is_ok_and(|read| read.has_tree)
            })
        };
        read_also();
        // What the first read reported is what the step had already done
        // when it ended, so those entries do not restart the quiet clock;
        // what enters the timeline from here on does, when it concerns
        // the step. Other windows changing on their own do not hold it up.
        let mut cursor = self.timeline.seq();
        let mut last = end;
        if ran.await_window {
            loop {
                let seen = self.timeline.seq();
                let now = Instant::now();
                if now >= deadline
                    || self.window_appeared_since(ran.seq0)
                    || self.stopped().is_some()
                {
                    break;
                }
                self.timeline
                    .wait_newer(seen, (deadline - now).min(Duration::from_millis(250)));
            }
        }
        loop {
            let (fresh, seq) = self.timeline.changes_since(cursor);
            cursor = seq;
            if fresh
                .iter()
                .any(|c| concerns(ran.touched, c) || concerns(ran.also, c))
            {
                last = Instant::now();
            }
            let quiet_at = last + quiet;
            if Instant::now() >= quiet_at.min(deadline) {
                break;
            }
            self.wait_for_news(cursor, quiet_at.min(deadline));
        }
        match ran.touched {
            Some(window) if winlist::exists(window) => {
                if let Ok(read) = self.force_read(window) {
                    observed = read.has_tree || pictured;
                }
            }
            _ => {
                // The step had no window of its own, or it closed: look at
                // the window in front when the engine already follows it.
                let front = winlist::foreground();
                if front != 0 && lock(&self.scene).tracked.contains(&front) {
                    let _ = self.force_read(front);
                }
            }
        }
        // "Nothing changed" can be said only when both windows can be read.
        let observed = read_also() && observed;
        (self.timeline.changes_since(ran.seq0).0, observed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_capture::Colors;
    use deskhawk_core::{ColorShare, Query};
    use std::sync::atomic::Ordering;

    #[test]
    fn echoes_are_short_and_plain() {
        let cases: Vec<(Step, &str)> = vec![
            (
                Step::Click {
                    target: Target::Ref("e12".into()),
                    button: MouseButton::Left,
                    count: 1,
                    with: String::new(),
                },
                "click e12",
            ),
            (
                Step::Click {
                    target: Target::Point { x: 10, y: 20 },
                    button: MouseButton::Right,
                    count: 2,
                    with: "ctrl+shift".into(),
                },
                "click 10,20 right x2 with ctrl+shift",
            ),
            (
                Step::Hover {
                    target: Target::Ref("e12".into()),
                },
                "hover e12",
            ),
            (
                Step::Drag {
                    from: Target::Ref("e3".into()),
                    to: Target::Point { x: 5, y: 6 },
                    via: vec![(10, 20)],
                    button: MouseButton::Right,
                },
                "drag e3 to 5,6 via 10,20 right",
            ),
            (
                Step::Hold {
                    chord: "ctrl+space".into(),
                    ms: 800,
                },
                "hold ctrl+space 800ms",
            ),
            (
                Step::Invoke {
                    target: "e3".into(),
                },
                "invoke e3",
            ),
            (
                Step::Set {
                    target: "e5".into(),
                    text: "hello".into(),
                },
                "set e5 \"hello\"",
            ),
            (
                Step::Type {
                    text: "hi\nthere".into(),
                    into: Some("e5".into()),
                },
                "type \"hi\\nthere\" into e5",
            ),
            (
                Step::Type {
                    text: "hi".into(),
                    into: None,
                },
                "type \"hi\"",
            ),
            (
                Step::Key {
                    chord: "ctrl+s".into(),
                },
                "key ctrl+s",
            ),
            (
                Step::Scroll {
                    target: Target::Ref("e9".into()),
                    dx: 0,
                    dy: 3,
                },
                "scroll e9 dy=3",
            ),
            (
                Step::Scroll {
                    target: Target::Point { x: 1, y: 2 },
                    dx: -1,
                    dy: 0,
                },
                "scroll 1,2 dy=0 dx=-1",
            ),
            (
                Step::Toggle {
                    target: "e4".into(),
                    to: Some(true),
                },
                "toggle e4 to on",
            ),
            (
                Step::Toggle {
                    target: "e4".into(),
                    to: None,
                },
                "toggle e4",
            ),
            (
                Step::Select {
                    target: "e7".into(),
                },
                "select e7",
            ),
            (
                Step::Expand {
                    target: "e8".into(),
                    open: true,
                },
                "expand e8",
            ),
            (
                Step::Expand {
                    target: "e8".into(),
                    open: false,
                },
                "collapse e8",
            ),
            (
                Step::Focus {
                    window: WindowSel::Focused,
                },
                "focus focused",
            ),
            (
                Step::Focus {
                    window: WindowSel::Id(0x2a0f1c),
                },
                "focus 0x2a0f1c",
            ),
            (
                Step::Focus {
                    window: WindowSel::Title("Save As".into()),
                },
                "focus \"Save As\"",
            ),
            (
                Step::Open {
                    target: "notepad".into(),
                },
                "open notepad",
            ),
            (Step::Wait { ms: 500 }, "wait 500ms"),
            (
                Step::WaitFor {
                    until: WaitUntil::AnyChange,
                    timeout_ms: 5000,
                },
                "wait_for change 5000ms",
            ),
            (
                Step::WaitFor {
                    until: WaitUntil::Quiet { ms: 300 },
                    timeout_ms: 1000,
                },
                "wait_for quiet 300ms 1000ms",
            ),
            (
                Step::WaitFor {
                    until: WaitUntil::Element {
                        query: Query {
                            text: "Save".into(),
                            role: Some("button".into()),
                            window: WindowSel::Focused,
                        },
                        present: true,
                    },
                    timeout_ms: 5000,
                },
                "wait_for element button \"Save\" present 5000ms",
            ),
            (
                Step::WaitFor {
                    until: WaitUntil::Window {
                        title_contains: "Save As".into(),
                        present: false,
                    },
                    timeout_ms: 100,
                },
                "wait_for window \"Save As\" gone 100ms",
            ),
        ];
        for (step, want) in cases {
            assert_eq!(echo(&step, false), want);
        }
    }

    #[test]
    fn masked_text_shows_only_its_length() {
        let secret = "hunter2-é😀";
        let set = echo(
            &Step::Set {
                target: "e5".into(),
                text: secret.into(),
            },
            true,
        );
        assert_eq!(set, "set e5 <10 chars>");
        let typed = echo(
            &Step::Type {
                text: secret.into(),
                into: Some("e5".into()),
            },
            true,
        );
        assert_eq!(typed, "type <10 chars> into e5");
        let loose = echo(
            &Step::Type {
                text: secret.into(),
                into: None,
            },
            true,
        );
        assert_eq!(loose, "type <10 chars>");
        for s in [set, typed, loose] {
            assert!(!s.contains("hunter"));
        }
    }

    #[test]
    fn a_target_that_cannot_be_read_again_sends_nothing_and_keeps_the_read_error() {
        let rect = Rect::new(10, 20, 30, 40);
        assert_eq!(place_after_front("e3", Ok(rect)).ok(), Some(rect));
        for (e, code) in [
            (
                Error::stale("rectangle: the element is gone"),
                ErrorCode::StaleRef,
            ),
            (
                Error::not_found("p4 was never handed out"),
                ErrorCode::NotFound,
            ),
            (
                Error::timeout("no answer within 1000 ms"),
                ErrorCode::Timeout,
            ),
        ] {
            let Err(stop) = place_after_front::<Rect>("e3", Err(e)) else {
                panic!("a failed read must not give a place to aim at");
            };
            assert_eq!(stop.code, code);
            assert_eq!(stop.effect, Effect::Failed);
            assert_eq!(stop.route, "none");
            assert!(
                stop.detail
                    .starts_with("e3 could not be found again after its window came to the front"),
                "{}",
                stop.detail
            );
        }
    }

    #[test]
    fn input_at_a_point_is_refused_when_another_window_came_there() {
        assert!(same_window_at_point(0x10, 0x10).is_ok());
        assert!(same_window_at_point(0, 0).is_ok());
        for (checked, now) in [(0x10, 0x20), (0x10, 0), (0, 0x20)] {
            let Err(stop) = same_window_at_point(checked, now) else {
                panic!("{checked:x} then {now:x} must be refused");
            };
            assert_eq!(
                (stop.effect, stop.code),
                (Effect::Refused, ErrorCode::Refused)
            );
            assert!(stop.detail.contains("another window came to that point"));
        }
    }

    #[test]
    fn keys_are_refused_when_another_window_came_to_the_front() {
        assert!(same_window_in_front(0x10, 0x10).is_ok());
        assert!(same_window_in_front(0, 0).is_ok());
        for (checked, now) in [(0x10, 0x20), (0x10, 0), (0, 0x20)] {
            let Err(stop) = same_window_in_front(checked, now) else {
                panic!("{checked:x} then {now:x} must be refused");
            };
            assert_eq!(
                (stop.effect, stop.code, stop.detail.as_str()),
                (
                    Effect::Refused,
                    ErrorCode::Refused,
                    "another window came to the front"
                )
            );
        }
    }

    #[test]
    fn input_at_a_ref_is_refused_when_another_window_came_over_it() {
        assert!(still_uncovered("e5", 0x10, 0x10).is_ok());
        // Any other window, also one the target owns, and no window at all.
        for now in [0x20, 0] {
            let Err(stop) = still_uncovered("e5", 0x10, now) else {
                panic!("a covered point must be refused");
            };
            assert_eq!(
                (stop.effect, stop.code, stop.detail.as_str()),
                (
                    Effect::Refused,
                    ErrorCode::Refused,
                    "another window came over e5"
                )
            );
        }
    }

    #[test]
    fn a_corner_button_is_pressed_only_when_the_window_says_it_does_not_close_it() {
        let close = Some(HTCLOSE as usize);
        for (button, marked, in_corner, at, want) in [
            (true, false, true, close, Press::Closes),
            (true, false, true, Some(1), Press::Go),
            (true, false, true, Some(0), Press::Go),
            // Busy or hung.
            (true, false, true, None, Press::Unknown),
            // Not asked about.
            (true, false, false, None, Press::Go),
            (false, false, true, None, Press::Go),
            // Known since the read.
            (true, true, true, None, Press::Closes),
            (true, true, false, Some(1), Press::Closes),
        ] {
            assert_eq!(
                press(button, marked, in_corner, at),
                want,
                "{button} {marked} {in_corner} {at:?}"
            );
        }
    }

    #[test]
    fn a_point_near_a_top_corner_is_pressed_only_when_the_window_says_what_is_there() {
        let close = Some(HTCLOSE as usize);
        let window = Rect::new(100, 50, 800, 600);
        let (corner, middle) = ((877, 66), (500, 300));
        for (marked, at, answer, want) in [
            (false, corner, close, Press::Closes),
            (false, corner, Some(1), Press::Go),
            // Busy or hung.
            (false, corner, None, Press::Unknown),
            (false, middle, None, Press::Go),
            // A close button in another place than usual.
            (false, middle, close, Press::Closes),
            // Known since the read.
            (true, middle, None, Press::Closes),
        ] {
            assert_eq!(
                press_at(marked, at, &window, 96, answer),
                want,
                "{marked} {at:?} {answer:?}"
            );
        }

        for (at, near) in [
            // The middle of a close button of 46 by 32, and at four times
            // the normal scale.
            ((877, 66), true),
            ((808, 114), true),
            // The same on the left.
            ((123, 66), true),
            ((500, 66), false),
            ((877, 300), false),
            ((i32::MAX, i32::MIN), false),
        ] {
            assert_eq!(near_top_corner(at, &window, 96), near, "{at:?}");
        }
        // The far edge of a close button on a screen at three times the
        // normal scale, 138 by 96.
        let large = Rect::new(0, 0, 3000, 2000);
        let edge = |dpi| press_at(false, (2863, 95), &large, dpi, None);
        assert_eq!(edge(3 * 96), Press::Unknown);
        assert_eq!(edge(96), Press::Go);
        // A real screen has a scale, whatever window is asked about.
        assert!(winlist::screen_dpi(winlist::hwnd_of(0)) >= 96);
    }

    #[test]
    fn a_press_that_is_turned_down_says_on_what_and_why() {
        assert!(Press::Go.allowed("e5", 0x10).is_ok());
        for (press, said) in [
            (
                Press::Closes,
                "e5 closes the whole window; to do that on purpose: focus 0x10, then key alt+f4",
            ),
            (
                Press::Unknown,
                "the window did not say whether e5 is its close button; try again",
            ),
        ] {
            let Err(stop) = press.allowed("e5", 0x10) else {
                panic!("must be refused: {said}");
            };
            assert_eq!(
                (stop.effect, stop.code, stop.detail.as_str()),
                (Effect::Refused, ErrorCode::Refused, said)
            );
        }
    }

    #[test]
    fn an_end_of_a_drag_stays_in_the_window_the_agent_named() {
        // None of these ids is a window, so none belongs to another.
        let (own, other) = (0x10, 0x20);
        let color = ColorShare {
            hex: "#000000".into(),
            name: "black".into(),
            share: 1.0,
        };
        let item = End::Picture(Spot {
            window: own,
            r: "p3".into(),
            role: "text".into(),
            name: "Start".into(),
            rect: Rect::new(0, 0, 9, 9),
            colors: Colors {
                fill: color,
                ink: None,
            },
        });
        for (end, said) in [
            (item, "another window covers p3"),
            (End::Point(5, 6), "another window came to that point"),
        ] {
            assert!(end.still_in(own, own).is_ok());
            for now in [other, 0] {
                let Err(stop) = end.still_in(own, now) else {
                    panic!("{} is covered", end.name());
                };
                assert_eq!(
                    (stop.effect, stop.code, stop.detail.as_str()),
                    (Effect::Refused, ErrorCode::Refused, said)
                );
            }
        }
    }

    #[test]
    fn typing_is_masked_when_either_reading_says_password() {
        assert!(!mask_typed(false, false));
        assert!(mask_typed(true, false));
        assert!(mask_typed(false, true));
        assert!(mask_typed(true, true));
    }

    #[test]
    fn a_text_longer_than_the_limit_is_refused() {
        let at_limit = Step::Type {
            text: "é".repeat(MAX_TYPE_CHARS),
            into: None,
        };
        assert!(too_long_to_type(&at_limit).is_none());
        let over = Step::Type {
            text: "x".repeat(MAX_TYPE_CHARS + 1),
            into: Some("p2".into()),
        };
        let Some(stop) = too_long_to_type(&over) else {
            panic!("one character too many must be refused")
        };
        assert_eq!(
            (stop.effect, stop.code),
            (Effect::Refused, ErrorCode::Invalid)
        );
        assert!(too_long_to_type(&Step::Set {
            target: "e2".into(),
            text: "x".repeat(MAX_TYPE_CHARS + 1)
        })
        .is_none());
    }

    #[test]
    fn input_cut_short_fails_with_the_reason_and_says_how_far_it_got() {
        let paused = Stop::refused(
            ErrorCode::Paused,
            "the person started using the mouse or keyboard",
        );
        let part = cut_short(Some(paused), 16, 40, "characters had been typed");
        assert_eq!(
            (part.effect, part.code, part.route),
            (Effect::Failed, ErrorCode::Paused, "input")
        );
        assert_eq!(
            part.detail,
            "the person started using the mouse or keyboard; 16 of 40 characters had been typed"
        );

        let stopped = cut_short(
            Some(Stop::refused(ErrorCode::Stopped, "stop key")),
            3,
            9,
            "wheel notches had been sent",
        );
        assert_eq!(
            (stopped.effect, stopped.code),
            (Effect::Failed, ErrorCode::Stopped)
        );
        assert!(stopped
            .detail
            .ends_with("3 of 9 wheel notches had been sent"));

        let unknown = cut_short(None, 0, 5, "characters had been typed");
        assert_eq!(
            (unknown.effect, unknown.code, unknown.route),
            (Effect::Refused, ErrorCode::Stopped, "none")
        );
    }

    #[test]
    fn a_hold_or_drag_cut_short_fails_and_one_that_never_began_is_refused() {
        let paused = || Error::new(ErrorCode::Paused, "the person is back");
        let stop = Stop::from_cut(Cut::before(paused()), "unused".into());
        assert_eq!(
            (stop.effect, stop.code, stop.route),
            (Effect::Refused, ErrorCode::Paused, "none")
        );
        assert_eq!(stop.detail, "the person is back");
        let cut = Cut {
            after: Some(Duration::from_millis(90)),
            ..Cut::before(paused())
        };
        let stop = Stop::from_cut(cut, "how far it got".into());
        assert_eq!(
            (stop.effect, stop.code, stop.route),
            (Effect::Failed, ErrorCode::Paused, "input")
        );
        assert_eq!(stop.detail, "how far it got");
        // The app limit's own code is a refusal, not a failure.
        let outside = Error::new(ErrorCode::OutOfScope, "outside");
        let stop = Stop::from_cut(Cut::before(outside), String::new());
        assert_eq!(
            (stop.effect, stop.code),
            (Effect::Refused, ErrorCode::OutOfScope)
        );
    }

    #[test]
    fn a_step_that_waited_for_its_turn_asks_the_stop_again() {
        let engine = Engine::bare();
        // An empty target is never opened, should the step get that far.
        let open = [Step::Open {
            target: String::new(),
        }];
        let first = engine.turn.take(Duration::ZERO, &|| Ok(())).unwrap();
        let r = std::thread::scope(|steps| {
            let waits = steps.spawn(|| engine.act(&open, true).remove(0));
            std::thread::sleep(Duration::from_millis(100));
            engine.stop("the person said stop");
            drop(first);
            waits.join().unwrap()
        });
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Stopped))
        );
    }

    pub(super) struct Nowhere;

    impl Bounds for Nowhere {
        fn points(&self, _: &[Point]) -> Result<()> {
            self.keyboard()
        }
        fn keyboard(&self) -> Result<()> {
            Err(Error::new(ErrorCode::OutOfScope, "outside"))
        }
    }

    /// Writes down what it is told, and then panics if it should.
    #[derive(Default)]
    struct Recorder {
        heard: std::sync::Mutex<Vec<String>>,
        breaks: bool,
    }

    impl Recorder {
        fn note(&self, line: String) {
            lock(&self.heard).push(line);
            if self.breaks {
                std::panic::resume_unwind(Box::new("a test panic"));
            }
        }
    }

    impl deskhawk_core::StepWatcher for Recorder {
        fn begins(&self, n: &StepNotice) {
            self.note(format!("begins {}", echo(&n.step, false)));
        }
        fn ends(&self, r: &StepResult) {
            self.note(format!("ends {} {:?}", r.step, r.effect));
        }
    }

    #[test]
    fn a_window_that_was_asked_to_the_front_when_the_step_ended_is_told_of() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let engine = Engine::bare();
        // The look with this number says no. When none does, the system does
        // not let the window come.
        let ends = |no_at: usize, code: ErrorCode| {
            let looks = AtomicUsize::new(1);
            let look = move || match looks.fetch_add(1, Ordering::SeqCst) {
                at if at == no_at => Err(Error::new(code, "no more")),
                _ => Ok(()),
            };
            let bring = |now: &dyn Fn() -> Result<()>| {
                now()?;
                now()?;
                Err(Error::refused("it stays behind"))
            };
            let stop = engine.front_by(bring, look, &|| {}).unwrap_err();
            (stop.effect, stop.code, stop.route, stop.detail)
        };
        let asked = |why| format!("{why}; by then the window had been asked to come to the front");
        for code in [ErrorCode::Paused, ErrorCode::Stopped, ErrorCode::OutOfScope] {
            let before = (Effect::Refused, code, "none", "no more".to_string());
            assert_eq!(ends(1, code), before);
            let after = (Effect::Failed, code, "input", asked("no more"));
            assert_eq!(ends(2, code), after);
        }
        let declined = (
            Effect::Failed,
            ErrorCode::Refused,
            "input",
            asked("it stays behind"),
        );
        assert_eq!(ends(3, ErrorCode::Paused), declined);
        let comes = |now: &dyn Fn() -> Result<()>| now();
        assert!(engine.front_by(comes, || Ok(()), &|| {}).is_ok());
        // It came, but not before the step had ended.
        let looks = AtomicUsize::new(1);
        let look = move || match looks.fetch_add(1, Ordering::SeqCst) {
            1 => Ok(()),
            _ => Err(Error::new(ErrorCode::Stopped, "no more")),
        };
        let stop = engine.front_by(comes, look, &|| {}).unwrap_err();
        assert_eq!(
            (stop.effect, stop.code),
            (Effect::Failed, ErrorCode::Stopped)
        );
        assert_eq!(stop.detail, asked("no more"));
        // It was in front already, so nothing went out to it.
        let there = |_: &dyn Fn() -> Result<()>| Ok(());
        let no = || Err(Error::new(ErrorCode::Stopped, "no more"));
        assert!(engine.front_by(there, no, &|| {}).is_ok());
    }

    #[test]
    fn a_watcher_hears_of_steps_that_act_and_of_the_end_of_those_that_do_not() {
        let gone = Step::Invoke {
            target: "e9".into(),
        };
        let bad_open = Step::Open {
            target: "  ".into(),
        };
        let bad_wait = Step::WaitFor {
            until: WaitUntil::Text {
                contains: String::new(),
                window: WindowSel::Focused,
            },
            timeout_ms: 5,
        };
        let far = Step::Hover {
            target: Target::Point {
                x: 1_000_000,
                y: 1_000_000,
            },
        };
        let wait = Step::Wait { ms: 1 };
        for breaks in [false, true] {
            let engine = Engine::bare();
            let watcher = std::sync::Arc::new(Recorder {
                breaks,
                ..Recorder::default()
            });
            engine.watcher.set(Some(watcher.clone()));
            let heard = || std::mem::take(&mut *lock(&watcher.heard));

            let results = engine.act(&[wait.clone(), gone.clone(), wait.clone()], true);
            let effects: Vec<Effect> = results.iter().map(|r| r.effect).collect();
            assert_eq!(effects, [Effect::NoChange, Effect::Failed, Effect::Skipped]);
            assert_eq!(
                heard(),
                [
                    "begins wait 1ms",
                    "ends wait 1ms NoChange",
                    "ends invoke e9 Failed"
                ]
            );
            engine.act(&[bad_open.clone(), bad_wait.clone()], false);
            engine.act_within(&far, &Nowhere);
            engine.act(&vec![wait.clone(); MAX_STEPS + 1], false);
            engine.stop("enough");
            engine.act(std::slice::from_ref(&wait), false);
            engine.act_within(&far, &Anywhere);
            let heard_then = heard();
            assert_eq!(heard_then.len(), 3 + MAX_STEPS + 1 + 2);
            assert!(
                heard_then
                    .iter()
                    .all(|line| line.starts_with("ends") && line.ends_with("Refused")),
                "{heard_then:?}"
            );
            engine.watcher.set(None);
            engine.act(std::slice::from_ref(&wait), false);
            assert!(heard().is_empty());
        }
    }

    /// Lets something happen while a step is held up, and writes down when.
    /// It is the app limit too, which writes down when it is asked.
    struct During<'a> {
        what: Box<dyn Fn() + Send + Sync + 'a>,
        log: std::sync::Mutex<Vec<&'static str>>,
        /// The app limit gets narrower while the step is held up.
        narrows: bool,
    }

    impl<'a> During<'a> {
        fn new(what: impl Fn() + Send + Sync + 'a) -> std::sync::Arc<Self> {
            std::sync::Arc::new(During {
                what: Box::new(what),
                log: Default::default(),
                narrows: false,
            })
        }
        fn asked(&self) -> Result<()> {
            lock(&self.log).push("asked");
            if self.narrows && lock(&self.log).contains(&"begins") {
                return Err(Error::new(ErrorCode::OutOfScope, "narrower by now"));
            }
            Ok(())
        }
    }

    impl deskhawk_core::StepWatcher for During<'_> {
        fn begins(&self, _: &StepNotice) {
            (self.what)();
            lock(&self.log).push("begins");
        }
        fn ends(&self, _: &StepResult) {
            lock(&self.log).push("ends");
        }
    }

    impl Bounds for During<'_> {
        fn points(&self, _: &[Point]) -> Result<()> {
            self.asked()
        }
        fn keyboard(&self) -> Result<()> {
            self.asked()
        }
        fn step(&self, _: &Step) -> Result<()> {
            self.asked()
        }
    }

    /// The three steps that take a point, each at this one.
    fn steps_at((x, y): Point) -> [Step; 3] {
        let target = || Target::Point { x, y };
        [
            Step::Click {
                target: target(),
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            },
            Step::Hover { target: target() },
            Step::Scroll {
                target: target(),
                dx: 0,
                dy: 1,
            },
        ]
    }

    /// Names no program, should a step get as far as opening it.
    fn open_nothing() -> Step {
        Step::Open {
            target: "deskhawk-test-no-such-program".into(),
        }
    }

    /// An engine whose look ahead passes a point on no screen, so that a step
    /// there gets as far as the input layer, which never sends it.
    fn far_sighted() -> Engine {
        let mut engine = Engine::bare();
        engine.stand_in.any_point = true;
        engine
    }

    #[test]
    fn a_step_at_a_point_on_no_screen_never_begins() {
        let point = |x, y| Target::Point { x, y };
        let drag = |from, to, via: &[Point]| Step::Drag {
            from,
            to,
            via: via.to_vec(),
            button: MouseButton::Left,
        };
        let (far, far_too) = (point(1_000_000, 1_000_000), point(27_000, 27_000));
        let mut steps = steps_at((1_000_000, 1_000_000)).to_vec();
        steps.push(drag(far.clone(), far_too.clone(), &[]));
        steps.push(drag(far_too, far, &[(26_990, 27_000)]));
        for step in steps {
            let engine = Engine::bare();
            let watcher = std::sync::Arc::new(Recorder::default());
            engine.watcher.set(Some(watcher.clone()));
            let r = engine.act_within(&step, &Anywhere);
            assert_eq!(
                (r.effect, r.error, r.route.as_str()),
                (Effect::Refused, Some(ErrorCode::Invalid), "none"),
                "{step:?}"
            );
            assert!(r.detail.ends_with("is not on any screen"), "{}", r.detail);
            let heard = lock(&watcher.heard);
            assert_eq!(heard.len(), 1, "{heard:?}");
            assert!(heard[0].starts_with("ends"), "{heard:?}");
        }
        // A point on the way counts too. The first screen has its corner here.
        let engine = Engine::bare();
        let on = End::Point(0, 0);
        let mut meant = Meant::default();
        let step = drag(point(0, 0), point(0, 0), &[(1_000_000, 0)]);
        let via = [(1_000_000, 0)];
        let looked = engine.look_at_drag(&step, [&on, &on], &via, &Anywhere, &mut meant);
        let Err(stop) = looked else {
            panic!("a way over no screen must be refused");
        };
        assert_eq!(stop.code, ErrorCode::Invalid);
        assert!(stop.detail.contains("1000000,0"), "{}", stop.detail);
    }

    #[test]
    fn a_notice_names_no_place_outside_the_screens() {
        let screen = Rect::new(-1920, 0, 3840, 1080);
        let step = open_nothing();
        let of = |place, to| {
            let notice = StepNotice {
                place: Some(place),
                to: Some(to),
                ..StepNotice::new(&step, false, true)
            };
            let kept = within(screen, notice);
            (kept.place.is_some(), kept.to.is_some())
        };
        let (here, left) = (Rect::new(5, 5, 80, 30), Rect::new(-1900, 5, 80, 30));
        let edge = Rect::new(1900, 1070, 80, 30);
        assert_eq!(of(here, left), (true, true));
        assert_eq!(of(edge, edge), (true, true), "partly on it");
        for far in [
            Rect::new(1_000_000, 1_000_000, 80, 30),
            Rect::new(5, 4_000, 80, 30),
            Rect::new(1920, 0, 80, 30),
            Rect::new(i32::MIN, i32::MIN, 80, 30),
            Rect::new(i32::MAX, i32::MAX, i32::MAX, i32::MAX),
            Rect::new(5, 5, 0, 30),
        ] {
            assert_eq!(of(far, here), (false, true), "{far:?}");
            assert_eq!(of(here, far), (true, false), "{far:?}");
        }
    }

    /// The window is far from every screen and is not brought to the front:
    /// the bounds let nothing act.
    #[test]
    fn the_watcher_hears_of_no_place_outside_the_screens() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        #[derive(Default)]
        struct Places(std::sync::Mutex<Vec<(Option<u64>, Option<Rect>)>>);
        impl deskhawk_core::StepWatcher for Places {
            fn begins(&self, n: &StepNotice) {
                lock(&self.0).push((n.window, n.place));
            }
            fn ends(&self, _: &StepResult) {}
        }
        let made = winlist::tests::far_window(w!("DhFarPlaceTest"), WINDOW_EX_STYLE(0), 28_000);
        let id = made.0 .0 as usize as u64;
        let engine = Engine::bare();
        let watcher = std::sync::Arc::new(Places::default());
        engine.watcher.set(Some(watcher.clone()));
        let focus = Step::Focus {
            window: WindowSel::Id(id),
        };
        let r = engine.act_within(&focus, &Nowhere);
        assert_eq!(r.error, Some(ErrorCode::OutOfScope), "{}", r.detail);
        assert_eq!(*lock(&watcher.0), [(Some(id), None)]);
    }

    /// The bounds let nothing act: the window far from every screen stays as
    /// it is, and no program is looked for once the engine is stopped.
    #[test]
    fn a_watcher_hears_once_of_a_window_step_and_of_a_program_that_opens() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        let made = winlist::tests::far_window(w!("DhWindowTest"), WINDOW_EX_STYLE(0), 28_200);
        let window = || WindowSel::Id(made.0 .0 as usize as u64);
        let engine = Engine::bare();
        let watcher = std::sync::Arc::new(Recorder::default());
        engine.watcher.set(Some(watcher.clone()));
        let heard = || std::mem::take(&mut *lock(&watcher.heard));
        let arrange = Step::Arrange {
            window: window(),
            to: deskhawk_core::place::Arrange::Minimize,
        };
        let menu = Step::Menu {
            window: window(),
            path: vec!["File".into()],
        };
        for step in [arrange, menu] {
            let r = engine.act_within(&step, &Nowhere);
            assert_eq!(r.effect, Effect::Refused, "{}", r.detail);
            assert_ne!(r.error, Some(ErrorCode::Stopped), "{}", r.detail);
            let heard = heard();
            assert_eq!(heard.len(), 2, "{heard:?}");
            assert!(heard[0].starts_with("begins "), "{heard:?}");
            assert!(heard[1].starts_with("ends "), "{heard:?}");
        }
        engine.stop("enough");
        let program = deskhawk_core::Program {
            name: "No Such Program".into(),
            app: "no-such-program".into(),
            id: "no-such-program".into(),
        };
        let r = engine.open_program(&program, &Nowhere);
        assert_eq!(r.error, Some(ErrorCode::Stopped));
        assert_eq!(heard(), ["ends open No Such Program Refused"]);
        engine.watcher.set(None);
    }

    /// Keeps what it is told of steps that begin.
    #[derive(Default)]
    struct Notices(std::sync::Mutex<Vec<StepNotice>>);

    impl deskhawk_core::StepWatcher for Notices {
        fn begins(&self, n: &StepNotice) {
            lock(&self.0).push(n.clone());
        }
        fn ends(&self, _: &StepResult) {}
    }

    fn maximize(id: u64) -> Step {
        Step::Arrange {
            window: WindowSel::Id(id),
            to: deskhawk_core::place::Arrange::Maximize,
        }
    }

    /// The bounds let nothing act, and the window is far from every screen.
    #[test]
    fn a_step_for_a_window_names_it_by_its_title() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        let at = 28_300;
        let made = winlist::tests::far_window(w!("DhTitleTest"), WINDOW_EX_STYLE(0), at);
        let id = made.0 .0 as usize as u64;
        let engine = Engine::bare();
        let menu = Step::Menu {
            window: WindowSel::Id(id),
            path: vec!["File".into()],
        };
        // Only a step that places the window is about where it is.
        let place = winlist::window_rect(made.0);
        for (step, place) in [(maximize(id), Some(place)), (menu, None)] {
            let told = engine.window_notice(&step, id);
            assert_eq!((told.window, told.place), (Some(id), place));
            assert_eq!(told.name, winlist::tests::far_title(at));
            assert!(!told.real_input && told.role.is_empty());

            let watcher = std::sync::Arc::new(Notices::default());
            engine.watcher.set(Some(watcher.clone()));
            let r = engine.act_within(&step, &Nowhere);
            engine.watcher.set(None);
            assert_eq!(r.effect, Effect::Refused, "{}", r.detail);
            // The same, without a place where no screen is.
            let told = StepNotice {
                place: None,
                ..told
            };
            assert_eq!(*lock(&watcher.0), [told]);
        }
    }

    #[test]
    fn the_item_of_a_menu_step_is_told_with_its_place() {
        let engine = Engine::bare();
        with_control(&engine, false);
        let mut item = lock(&engine.scene).models[&7].elements[0].clone();
        let step = Step::Menu {
            window: WindowSel::Id(7),
            path: vec!["File".into()],
        };
        let tell = |item: &Element| {
            let watcher = std::sync::Arc::new(Notices::default());
            engine.watcher.set(Some(watcher.clone()));
            engine.tell_of_item(&step, 7, item);
            engine.watcher.set(None);
            let told = std::mem::take(&mut *lock(&watcher.0));
            told.iter().map(|n| (n.window, n.place)).collect::<Vec<_>>()
        };
        assert_eq!(tell(&item), [(Some(7), Some(Rect::new(1, 1, 9, 9)))]);
        // Nothing new is known of one without a place on a screen.
        for rect in [Rect::default(), Rect::new(1_000_000, 1_000_000, 9, 9)] {
            item.rect = rect;
            assert!(tell(&item).is_empty(), "{rect:?}");
        }
    }

    /// The field is the desktop itself here, which is only asked where it is.
    #[test]
    fn a_paste_is_told_with_the_place_of_its_field() {
        use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
        let engine = Engine::bare();
        with_control(&engine, false);
        let step = |into: Option<&str>| Step::Paste {
            text: "hunter2".into(),
            into: into.map(Into::into),
        };
        let place = Rect::new(1, 1, 9, 9);
        // Without a ref it goes to the control that has the keyboard. The
        // first element of a window is the window itself.
        {
            let mut scene = lock(&engine.scene);
            let all = &mut scene.models.get_mut(&7).expect("a model").elements;
            all.push(all[0].clone());
        }
        let told = engine.paste_notice(&step(None), None, 7);
        assert_eq!((told.window, told.place), (Some(7), Some(place)));
        assert_eq!((told.role.as_str(), told.name.as_str()), ("edit", "Name:"));
        assert!(told.real_input);

        // One outside of every screen has no place to show.
        let far = Rect::new(1_000_000, 1_000_000, 9, 9);
        let set_place = |rect| {
            lock(&engine.scene).models.get_mut(&7).unwrap().elements[1].rect = rect;
        };
        set_place(far);
        let told = engine.paste_notice(&step(None), None, 7);
        assert_eq!((told.name.as_str(), told.place), ("Name:", None));
        set_place(place);
        // A window that has changed can have the keyboard somewhere else.
        engine.signals.set_tracked(&[7]);
        engine.signals.mark(7);
        let told = engine.paste_notice(&step(None), None, 7);
        assert_eq!((told.name.as_str(), told.place), ("", None));
        // The keyboard is in a password field.
        for hides in [false, true] {
            let mut engine = Engine::bare();
            engine.stand_in.focus_hides = Some(hides);
            assert_eq!(engine.paste_notice(&step(None), None, 7).secret, hides);
        }

        // SAFETY: a plain question.
        let desktop = unsafe { GetDesktopWindow() };
        let window = desktop.0 as usize as u64;
        let element = lock(&engine.scene).models[&7].elements[0].clone();
        let tell = || {
            let handle = engine.pool.run(Duration::from_secs(5), |uia| {
                // SAFETY: a plain question.
                let root = unsafe { uia.automation.GetRootElement() };
                root.map(Mta).map_err(|e| Error::os(e.message()))
            });
            let field = RefTarget {
                window,
                element: element.clone(),
                handle: handle.unwrap(),
            };
            engine.paste_notice(&step(Some("e1")), Some(field), 9)
        };
        // A busy machine can take longer to answer than the notice waits.
        let until = Instant::now() + Duration::from_secs(20);
        let mut told = tell();
        while told.place.is_none() && Instant::now() < until {
            told = tell();
        }
        assert_eq!(told.window, Some(window));
        assert!(told.place.is_some_and(|r| r.w > 9), "{told:?}");
        assert_eq!((told.name.as_str(), told.secret), ("Name:", false));
        assert_eq!(
            told.step,
            Step::Paste {
                text: String::new(),
                into: Some("e1".into())
            }
        );
        // It has become a password field.
        lock(&engine.scene).models.get_mut(&7).unwrap().elements[0].password = true;
        assert!(tell().secret);
    }

    /// The bounds let nothing act, so the window is not brought to the front.
    #[test]
    fn the_limit_is_asked_about_the_window_that_would_come_to_the_front() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        #[derive(Default)]
        struct Seen {
            window: std::sync::Mutex<Option<u64>>,
            asked: std::sync::Mutex<Vec<Step>>,
        }
        impl deskhawk_core::StepWatcher for Seen {
            fn begins(&self, n: &StepNotice) {
                *lock(&self.window) = n.window;
            }
            fn ends(&self, _: &StepResult) {}
        }
        impl Bounds for Seen {
            fn points(&self, _: &[Point]) -> Result<()> {
                self.keyboard()
            }
            fn keyboard(&self) -> Result<()> {
                Err(Error::new(ErrorCode::OutOfScope, "outside"))
            }
            fn step(&self, step: &Step) -> Result<()> {
                lock(&self.asked).push(step.clone());
                self.keyboard()
            }
        }
        let _made = winlist::tests::far_window(w!("DhFocusTest"), WINDOW_EX_STYLE(0), 28_100);
        let engine = Engine::bare();
        let seen = std::sync::Arc::new(Seen::default());
        engine.watcher.set(Some(seen.clone()));
        let step = Step::Focus {
            window: WindowSel::Title(winlist::tests::far_title(28_100)),
        };
        let r = engine.act_within(&step, &*seen);
        engine.watcher.set(None);
        assert_eq!(r.error, Some(ErrorCode::OutOfScope), "{}", r.detail);
        let window = lock(&seen.window).expect("a window");
        assert_eq!(r.window, Some(window), "for the log");
        let window = WindowSel::Id(window);
        assert_eq!(*lock(&seen.asked), [Step::Focus { window }]);
    }

    /// Bounds that note what they are asked, and answer as they are told.
    struct Answers<'a> {
        asked: std::sync::Mutex<Vec<&'static str>>,
        answer: &'a (dyn Fn() -> Result<()> + Sync),
    }

    impl<'a> Answers<'a> {
        fn new(answer: &'a (dyn Fn() -> Result<()> + Sync)) -> Self {
            Answers {
                asked: Default::default(),
                answer,
            }
        }
        fn note(&self, what: &'static str) -> Result<()> {
            lock(&self.asked).push(what);
            (self.answer)()
        }
    }

    impl Bounds for Answers<'_> {
        fn points(&self, _: &[Point]) -> Result<()> {
            self.note("points")
        }
        fn keyboard(&self) -> Result<()> {
            self.note("keyboard")
        }
        fn step(&self, _: &Step) -> Result<()> {
            self.note("step")
        }
    }

    /// The control is the desktop itself, which has none of these actions:
    /// a step that got past the limit would fail on it and change nothing.
    #[test]
    fn a_controls_own_action_asks_the_limit_and_the_stop_last() {
        let target = || String::from("e1");
        let steps = [
            ("invoke", Step::Invoke { target: target() }),
            (
                "set",
                Step::Set {
                    target: target(),
                    text: "x".into(),
                },
            ),
            (
                "toggle",
                Step::Toggle {
                    target: target(),
                    to: None,
                },
            ),
            ("select", Step::Select { target: target() }),
            (
                "expand",
                Step::Expand {
                    target: target(),
                    open: true,
                },
            ),
        ];
        for (action, step) in steps {
            let engine = Engine::bare();
            with_control(&engine, false);
            let run = |bounds: &dyn Bounds| {
                let handle = engine.pool.run(Duration::from_secs(5), |uia| {
                    // SAFETY: a plain call on a live automation object.
                    let root = unsafe { uia.automation.GetRootElement() };
                    root.map(crate::pool::Mta)
                        .map_err(|e| Error::os(e.to_string()))
                });
                let mut element = lock(&engine.scene).models[&7].elements[0].clone();
                element.actions = vec![action.into()];
                let target = RefTarget {
                    window: 7,
                    element,
                    handle: handle.expect("the desktop"),
                };
                let ran = engine.execute(
                    &step,
                    Some(target),
                    Meant::default(),
                    &mut false,
                    &mut None,
                    bounds,
                );
                let Err(stop) = ran else {
                    panic!("{action}: the desktop has no such action");
                };
                stop.code
            };
            let outside = || Err(Error::new(ErrorCode::OutOfScope, "outside"));
            let limit = Answers::new(&outside);
            assert_eq!(run(&limit), ErrorCode::OutOfScope, "{action}");
            assert_eq!(*lock(&limit.asked), ["step"], "{action}");
            let stops = || {
                engine.stop("the person said stop");
                Ok(())
            };
            assert_eq!(run(&Answers::new(&stops)), ErrorCode::Stopped, "{action}");
        }
    }

    /// The keys are meant for window 7, which there is not, so nothing can
    /// get as far as a press.
    #[test]
    fn a_key_and_a_hold_ask_the_limit_and_the_window_before_the_press() {
        let mut engine = Engine::bare();
        engine.stand_in.focus_hides = Some(false);
        let meant = || Meant {
            window: Some(7),
            ..Meant::default()
        };
        let code = |step: &Step, bounds: &dyn Bounds| {
            let ran = engine.execute(step, None, meant(), &mut false, &mut None, bounds);
            let Err(stop) = ran else {
                panic!("no such window");
            };
            stop.code
        };
        let key = Step::Key {
            chord: "f24".into(),
        };
        let hold = Step::Hold {
            chord: "f24".into(),
            ms: 10,
        };
        for step in [&key, &hold] {
            let outside = || Err(Error::new(ErrorCode::OutOfScope, "outside"));
            let limit = Answers::new(&outside);
            assert_eq!(code(step, &limit), ErrorCode::OutOfScope, "{step:?}");
            assert_eq!(*lock(&limit.asked), ["keyboard"], "{step:?}");
        }
        // The limit has let it pass: the window is asked about, and before
        // the stop that has come by then.
        let stops = || {
            engine.stop("the person said stop");
            Ok(())
        };
        assert_eq!(code(&hold, &Answers::new(&stops)), ErrorCode::Refused);
    }

    #[test]
    fn both_waits_for_the_person_last_three_seconds_together() {
        for watched in [false, true] {
            let mut engine = Engine::bare();
            let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let waits = asked.clone();
            engine.stand_in.person = Some(Box::new(move |most| {
                lock(&waits).push(most);
                std::thread::sleep(Duration::from_millis(most.min(120)));
                Ok(())
            }));
            if watched {
                engine.watcher.set(Some(During::new(|| {})));
            }
            let r = engine.act_within(&open_nothing(), &Nowhere);
            assert_eq!(r.error, Some(ErrorCode::OutOfScope));
            let asked = lock(&asked);
            assert_eq!(asked[0], GUARD_WAIT_MS);
            assert_eq!(asked.len(), if watched { 2 } else { 1 });
            if let Some(left) = asked.get(1) {
                assert!(*left <= GUARD_WAIT_MS - 120, "{left} ms more");
            }
        }
        // With no time left the person is asked about once more, and no more
        // than that.
        let mut engine = Engine::bare();
        engine.stand_in.person = Some(Box::new(|most| {
            assert_eq!(most, 0);
            Err(Error::new(ErrorCode::Paused, "still there"))
        }));
        let Err(stop) = engine.clear_for_input(None, Duration::from_secs(4)) else {
            panic!("the person is still there");
        };
        assert_eq!(stop.code, ErrorCode::Paused);
    }

    /// Holds steps up for as long as the slow pace does, or says so.
    struct Slow;

    impl deskhawk_core::StepWatcher for Slow {
        fn begins(&self, _: &StepNotice) {}
        fn ends(&self, _: &StepResult) {}
        fn holds_at_most(&self) -> Duration {
            Duration::from_millis(1_200)
        }
    }

    #[test]
    fn a_step_waits_for_its_turn_longer_when_the_watcher_holds_steps_up() {
        let engine = Engine::bare();
        engine.watcher.set(Some(std::sync::Arc::new(Slow)));
        let first = engine.turn.take(Duration::ZERO, &|| Ok(())).unwrap();
        let r = std::thread::scope(|steps| {
            let waits = steps.spawn(|| engine.act_within(&open_nothing(), &Nowhere));
            // The slow pace, twice: a click can be shown a second time.
            std::thread::sleep(Duration::from_millis(GUARD_WAIT_MS + 2 * 1_200 - 300));
            drop(first);
            waits.join().unwrap()
        });
        // It got its turn and was refused only by the bounds.
        assert_eq!(r.error, Some(ErrorCode::OutOfScope), "{}", r.detail);
    }

    // ------------------------------------------ a click on a stand-in control

    /// Where the stand-in control is said to be, where it is once the focus
    /// has moved, and a third place.
    const WRONG: Rect = Rect {
        x: 100,
        y: 100,
        w: 40,
        h: 20,
    };
    const RIGHT: Rect = Rect {
        x: 100,
        y: 350,
        w: 40,
        h: 20,
    };
    const THIRD: Rect = Rect {
        x: 100,
        y: 600,
        w: 40,
        h: 20,
    };

    /// How the desktop and the app of the control stand. The control is in
    /// window 7 ([`play_in`]: in another), which owns window 8. Window 9 is of
    /// another app.
    struct Now {
        front: u64,
        at: u64,
        /// The person holds a mouse button.
        held: bool,
        /// The app limit allows the point of the click.
        point_allowed: bool,
        /// How often the control is still said to be at its old place after it
        /// got the focus.
        slow: u8,
        /// It got the focus, and is to be told at its new place.
        coming: bool,
        reads: bool,
        allowed: bool,
        chromium: bool,
        button: bool,
        hit: Option<usize>,
        has_focus: bool,
        /// `None` when the control is gone.
        place: Option<Rect>,
        /// What is at the place, when that is not told by the place itself.
        found: Option<Result<place::Found>>,
        page: Result<bool>,
        page_takes: Result<()>,
        takes: Result<()>,
        presses: Result<()>,
    }

    /// Something that happens at one of the [`Play`]'s moments.
    type Happens = dyn Fn(&str, &mut Now, &Engine) + Send + Sync;

    /// The stand-in: it writes down what the engine asks and does, and lets
    /// something happen right before it answers.
    struct Play {
        window: u64,
        now: std::sync::Mutex<Now>,
        log: std::sync::Mutex<Vec<String>>,
        happens: Box<Happens>,
        engine: std::sync::OnceLock<std::sync::Weak<Engine>>,
    }

    impl Play {
        fn at<T>(&self, moment: &str, then: impl FnOnce(&mut Now) -> T) -> T {
            lock(&self.log).push(moment.to_string());
            self.unlogged(moment, then)
        }

        fn unlogged<T>(&self, moment: &str, then: impl FnOnce(&mut Now) -> T) -> T {
            let engine = self.engine.get().and_then(std::sync::Weak::upgrade);
            let mut now = lock(&self.now);
            (self.happens)(moment, &mut now, &engine.expect("the engine"));
            then(&mut now)
        }
    }

    impl crate::engine::Stage for Play {
        fn front(&self) -> u64 {
            lock(&self.now).front
        }
        fn window_at(&self, _: Point) -> u64 {
            lock(&self.now).at
        }
        fn owned(&self, window: u64) -> bool {
            [self.window, 8].contains(&window)
        }
        fn no_button_down(&self) -> Result<()> {
            let held = lock(&self.now).held;
            (!held).then_some(()).ok_or_else(|| Error::refused(HELD))
        }
        fn reads(&self) -> bool {
            self.unlogged("window read", |now| now.reads)
        }
        fn chromium(&self) -> bool {
            lock(&self.now).chromium
        }
        fn place(&self) -> Result<Rect> {
            let mut now = lock(&self.now);
            if now.coming && now.slow == 0 {
                (now.coming, now.place) = (false, Some(RIGHT));
            }
            now.slow = now.slow.saturating_sub(u8::from(now.coming));
            now.place
                .ok_or_else(|| Error::new(ErrorCode::StaleRef, "gone"))
        }
        fn answer(&self, _: Option<Point>) -> Result<place::Answer> {
            self.at("asked", |now| {
                let itself = now.place != Some(WRONG);
                let told = [place::Found::Other, place::Found::Itself][usize::from(itself)];
                Ok(place::Answer {
                    found: now.found.clone().unwrap_or(Ok(told))?,
                    takes_focus: true,
                    has_focus: now.has_focus,
                    shows: true,
                })
            })
        }
        fn hit_test(&self) -> Option<usize> {
            lock(&self.now).hit
        }
        fn page(&self) -> Result<bool> {
            self.at("page looked for", |now| now.page.clone())
        }
        fn focus(&self, page: bool) -> Result<()> {
            if page {
                return self.at("page focused", |now| now.page_takes.clone());
            }
            self.at("control focused", |now| {
                now.coming = now.takes.is_ok() && now.place == Some(WRONG);
                now.takes.clone()
            })
        }
        fn press(&self, at: Point, goes_out: &dyn Fn()) -> Result<()> {
            self.at(&format!("pressed at {at:?}"), |now| now.presses.clone())?;
            goes_out();
            Ok(())
        }
    }

    impl deskhawk_core::StepWatcher for Play {
        fn begins(&self, notice: &StepNotice) {
            let place = notice.place.expect("a place");
            self.at(&format!("shown at {:?}", place.center()), |_| ());
        }
        fn clicks(&self, at: Point) {
            lock(&self.log).push(format!("told {at:?}"));
        }
        fn ends(&self, _: &StepResult) {}
    }

    impl Bounds for Play {
        fn points(&self, _: &[Point]) -> Result<()> {
            let outside = || Error::new(ErrorCode::OutOfScope, "outside");
            let allowed = lock(&self.now).point_allowed;
            allowed.then_some(()).ok_or_else(outside)
        }
        fn keyboard(&self) -> Result<()> {
            Ok(())
        }
        fn step(&self, _: &Step) -> Result<()> {
            let outside = || Error::new(ErrorCode::OutOfScope, "outside");
            let allowed = self.at("limit asked", |now| now.allowed);
            allowed.then_some(()).ok_or_else(outside)
        }
    }

    /// Click the stand-in control. `first` changes how things stand at first.
    /// Returns the result and what was written down.
    fn play(
        first: impl FnOnce(&mut Now),
        happens: impl Fn(&str, &mut Now, &Engine) + Send + Sync + 'static,
    ) -> (StepResult, Vec<String>) {
        play_in(7, first, happens)
    }

    /// [`play`] with the control in this window.
    fn play_in(
        window: u64,
        first: impl FnOnce(&mut Now),
        happens: impl Fn(&str, &mut Now, &Engine) + Send + Sync + 'static,
    ) -> (StepResult, Vec<String>) {
        let mut now = Now {
            front: window,
            at: window,
            held: false,
            point_allowed: true,
            slow: 0,
            coming: false,
            reads: true,
            allowed: true,
            chromium: true,
            button: false,
            hit: None,
            has_focus: false,
            place: Some(WRONG),
            found: None,
            page: Ok(true),
            page_takes: Ok(()),
            takes: Ok(()),
            presses: Ok(()),
        };
        first(&mut now);
        let button = now.button;
        let play = std::sync::Arc::new(Play {
            window,
            now: now.into(),
            log: Default::default(),
            happens: Box::new(happens),
            engine: Default::default(),
        });
        let mut engine = Engine::bare();
        engine.stand_in.stage = Some(play.clone());
        engine.watcher.set(Some(play.clone()));
        let engine = std::sync::Arc::new(engine);
        assert!(play.engine.set(std::sync::Arc::downgrade(&engine)).is_ok());
        with_control(&engine, false);
        let mut element = lock(&engine.scene).models[&7].elements[0].clone();
        element.role = if button { "button" } else { "link" }.into();
        // Any element will do: the stand-in answers for it.
        let root = engine.pool.run(Duration::from_secs(5), |uia| {
            // SAFETY: a plain question.
            let root = unsafe { uia.automation.GetRootElement() };
            root.map(Mta).map_err(|e| Error::os(e.message()))
        });
        let target = RefTarget {
            window,
            element,
            handle: root.unwrap(),
        };
        let step = click_e1();
        let meant = Meant {
            told: Some(StepNotice {
                place: Some(WRONG),
                ..StepNotice::new(&step, false, true)
            }),
            ..Meant::default()
        };
        let outcome = engine.execute(&step, Some(target), meant, &mut false, &mut None, &*play);
        let result = StepResult {
            index: 0,
            step: String::new(),
            effect: Effect::Failed,
            route: String::new(),
            detail: String::new(),
            error: None,
            changes: Vec::new(),
            ms: 0.0,
            window: None,
        };
        let result = engine.finish(result, outcome);
        engine.watcher.set(None);
        let log = std::mem::take(&mut *lock(&play.log));
        (result, log)
    }

    fn click_e1() -> Step {
        Step::Click {
            target: Target::Ref("e1".into()),
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        }
    }

    fn nothing_happens(_: &str, _: &mut Now, _: &Engine) {}

    /// The step was refused or failed with this, after these focus calls, and
    /// sent no input.
    #[track_caller]
    fn ended((r, log): &(StepResult, Vec<String>), code: ErrorCode, detail: &str, calls: &[&str]) {
        assert_eq!(
            (r.error, r.detail.as_str()),
            (Some(code), detail),
            "{log:?}"
        );
        let made: Vec<&str> = log
            .iter()
            .map(String::as_str)
            .filter(|line| line.ends_with("focused"))
            .collect();
        assert_eq!(made, calls, "{log:?}");
        assert!(!log.iter().any(|line| line.contains("pressed")), "{log:?}");
        assert!(!log.iter().any(|line| line.contains("told")), "{log:?}");
    }

    /// The click went to this place, and nowhere else.
    #[track_caller]
    fn went_to((r, log): &(StepResult, Vec<String>), place: Rect) {
        assert_eq!(r.error, None, "{}, {log:?}", r.detail);
        let at = place.center();
        let last = [format!("pressed at {at:?}"), format!("told {at:?}")];
        assert_eq!(log[log.len() - 2..], last, "{log:?}");
        let pressed = |line: &&String| line.starts_with("pressed");
        assert_eq!(log.iter().filter(pressed).count(), 1, "{log:?}");
    }

    const TO_CONTROL: &str = "the keyboard focus had been moved to the control";
    const TO_PAGE: &str =
        "the keyboard focus had been moved to the control's page and was not put back";
    const NEW_WINDOW: &str = "another window of the app came over e1";
    const NEW_FRONT: &str = "another window of the app came to the front";
    const OTHER_WINDOW: &str = "another window came over e1";
    const NOT_IN_FRONT: &str = "the element's window is not in front";
    const PERSON_STOP: &str = "a test stop";
    /// As the input layer says it.
    const HELD: &str = "a mouse button is already down";

    #[test]
    fn a_control_that_is_elsewhere_gets_the_focus_and_the_click_goes_to_its_place() {
        let done = play(|_| (), nothing_happens);
        went_to(&done, RIGHT);
        assert!(
            done.0.detail.ends_with("the click went to the new one"),
            "{}",
            done.0.detail
        );
        assert_eq!(
            done.1[..5],
            [
                "asked",
                "limit asked",
                "control focused",
                "asked",
                "shown at (120, 360)"
            ]
        );
        // One that has it already: away, and back.
        let done = play(|now| now.has_focus = true, nothing_happens);
        went_to(&done, RIGHT);
        assert!(
            done.0.detail.contains("its page and back"),
            "{}",
            done.0.detail
        );
        assert_eq!(
            done.1[..7],
            [
                "asked",
                "limit asked",
                "page looked for",
                "limit asked",
                "page focused",
                "limit asked",
                "control focused"
            ]
        );
    }

    #[test]
    fn only_chromium_controls_that_are_no_title_bar_buttons_are_corrected() {
        let native = play(|now| now.chromium = false, nothing_happens);
        went_to(&native, WRONG);
        assert_eq!(native.1.len(), 2, "nothing is asked: {:?}", native.1);

        let bar = |hit| {
            move |now: &mut Now| {
                (now.button, now.hit) = (true, Some(hit));
                now.place = Some(WRONG);
            }
        };
        use windows::Win32::UI::WindowsAndMessaging::HTMINBUTTON;
        let button = play(bar(HTMINBUTTON as usize), nothing_happens);
        went_to(&button, WRONG);
        assert_eq!((button.1.len(), button.0.detail.as_str()), (3, ""));
        went_to(&play(bar(1), nothing_happens), RIGHT);
    }

    /// The rule that a window which the app opened when the focus moved gets
    /// no click.
    #[test]
    fn a_window_that_came_after_the_focus_moved_gets_no_click() {
        let after_control = format!("{NEW_WINDOW}; {TO_CONTROL}");
        let after_both = format!("{NEW_WINDOW}; {TO_CONTROL}'s page and back");
        // It opens as the control gets the focus, or while the watcher waits.
        for moment in ["control focused", "shown at (120, 360)"] {
            let opens = move |at: &str, now: &mut Now, _: &Engine| {
                if at == moment {
                    now.at = 8;
                }
            };
            let done = play(|_| (), opens);
            ended(
                &done,
                ErrorCode::Refused,
                &after_control,
                &["control focused"],
            );
            // Nor is the step shown to move on once the window is there.
            let shown = done.1.iter().any(|line| line.starts_with("shown"));
            assert_eq!(shown, moment != "control focused", "{:?}", done.1);
            ended(
                &play(|now| now.has_focus = true, opens),
                ErrorCode::Refused,
                &after_both,
                &["page focused", "control focused"],
            );
            // At first there was no window of the app at the place.
            let outside = move |at: &str, now: &mut Now, engine: &Engine| {
                if at == "control focused" {
                    now.at = 7;
                }
                opens(at, now, engine);
            };
            ended(
                &play(|now| now.at = 9, outside),
                ErrorCode::Refused,
                &after_control,
                &["control focused"],
            );
        }
        // The app answers with an error and opens it all the same.
        let fails = |at: &str, now: &mut Now, _: &Engine| {
            if at == "control focused" {
                now.at = 8;
            }
        };
        let done = play(|now| now.takes = Err(Error::os("no")), fails);
        let clause =
            "the app had answered the call that gives the control the keyboard focus with an error";
        let detail = format!("{NEW_WINDOW}; {clause}");
        ended(&done, ErrorCode::Refused, &detail, &["control focused"]);
    }

    #[test]
    fn the_window_that_was_there_and_the_controls_own_still_get_the_click() {
        // The control is in a list that hangs over the window.
        let done = play(|now| now.at = 8, nothing_happens);
        went_to(&done, RIGHT);
        // The list closes as the focus goes, on either way.
        let closes = |at: &str, now: &mut Now, _: &Engine| {
            if at.ends_with("focused") {
                (now.at, now.front) = (7, 7);
            }
        };
        for has_focus in [false, true] {
            let first = move |now: &mut Now| {
                (now.at, now.front, now.has_focus) = (8, 8, has_focus);
            };
            went_to(&play(first, closes), RIGHT);
        }
        // It was outside the window at first.
        let comes = |at: &str, now: &mut Now, _: &Engine| {
            if at == "control focused" {
                now.at = 7;
            }
        };
        went_to(&play(|now| now.at = 9, comes), RIGHT);
    }

    /// Where the step moves no focus, a window that opens while it asks gets no
    /// click either, not even the control's own when another was there first.
    #[test]
    fn a_window_that_came_while_the_step_only_asked_gets_no_click() {
        type Way = (&'static str, fn(&mut Now));
        let ways: [Way; 5] = [
            ("asked", |now| now.found = Some(Ok(place::Found::Itself))),
            ("asked", |now| now.found = Some(Ok(place::Found::Unknown))),
            ("asked", |now| now.found = Some(Err(Error::timeout("no")))),
            ("limit asked", |now| now.allowed = false),
            ("page looked for", |now| {
                (now.has_focus, now.page) = (true, Ok(false));
            }),
        ];
        // What is there at first and at last, and how the step ends.
        const COVERS: &str = "another window covers e1";
        let cases = [
            (7, 7, None),
            (7, 8, Some(OTHER_WINDOW)),
            (7, 9, Some(COVERS)),
            (8, 8, None),
            (8, 7, Some(OTHER_WINDOW)),
            // Covered at first, and its place outside the window.
            (9, 7, None),
            (9, 8, Some(OTHER_WINDOW)),
            (9, 9, Some(COVERS)),
        ];
        for (moment, how) in ways {
            for (first, last, says) in cases {
                let changes = move |at: &str, now: &mut Now, _: &Engine| {
                    if at == moment {
                        now.at = last;
                    }
                };
                let start = |now: &mut Now| {
                    now.at = first;
                    how(now);
                };
                let done = play(start, changes);
                match says {
                    Some(says) => ended(&done, ErrorCode::Refused, says, &[]),
                    None => {
                        went_to(&done, WRONG);
                        assert_eq!(done.0.detail, "");
                    }
                }
            }
        }
    }

    /// Something that speaks against moving the focus, what the step then says
    /// and with which code.
    type Objection = (fn(&mut Now, &Engine), ErrorCode, &'static str);

    const STOPS: Objection = (|_, e| e.stop(PERSON_STOP), ErrorCode::Stopped, PERSON_STOP);
    const PERSON: Objection = (
        |_, e| e.stand_in.active.store(true, Ordering::SeqCst),
        ErrorCode::Paused,
        "a stand-in",
    );
    const NARROWS: Objection = (
        |now, _| now.allowed = false,
        ErrorCode::OutOfScope,
        "outside",
    );
    const HOLDS: Objection = (|now, _| now.held = true, ErrorCode::Refused, HELD);
    const GOES_BACK: Objection = (|now, _| now.front = 9, ErrorCode::Refused, NOT_IN_FRONT);
    const IS_COVERED: Objection = (|now, _| now.at = 9, ErrorCode::Refused, OTHER_WINDOW);
    const OPENS_OVER_IT: Objection = (|now, _| now.at = 8, ErrorCode::Refused, OTHER_WINDOW);
    const OPENS_IN_FRONT: Objection = (|now, _| now.front = 8, ErrorCode::Refused, NEW_FRONT);

    #[track_caller]
    fn objected(moment: &'static str, has_focus: bool, objection: Objection, calls: &[&str]) {
        let (change, code, says) = objection;
        let done = play(
            |now| now.has_focus = has_focus,
            move |at, now, engine| {
                if at == moment {
                    change(now, engine);
                }
            },
        );
        let detail = match calls {
            [] => says.to_string(),
            _ => format!("{says}; {TO_PAGE}"),
        };
        ended(&done, code, &detail, calls);
    }

    #[test]
    fn the_looks_come_before_the_first_focus_call() {
        for has_focus in [false, true] {
            for objection in [STOPS, PERSON, HOLDS, GOES_BACK, IS_COVERED, OPENS_OVER_IT] {
                objected("asked", has_focus, objection, &[]);
            }
        }
        // Where the app limit says no, the focus stays and the click is left to
        // its own last look.
        let done = play(|now| now.allowed = false, nothing_happens);
        went_to(&done, WRONG);
        assert_eq!(done.1.len(), 4, "{:?}", done.1);
    }

    #[test]
    fn the_looks_come_again_after_the_way_to_the_page() {
        for objection in [
            STOPS,
            PERSON,
            NARROWS,
            HOLDS,
            GOES_BACK,
            IS_COVERED,
            OPENS_OVER_IT,
            OPENS_IN_FRONT,
        ] {
            objected("page looked for", true, objection, &[]);
        }
    }

    #[test]
    fn the_looks_come_before_the_way_back() {
        for objection in [
            STOPS,
            PERSON,
            NARROWS,
            HOLDS,
            GOES_BACK,
            IS_COVERED,
            OPENS_OVER_IT,
            OPENS_IN_FRONT,
        ] {
            objected("page focused", true, objection, &["page focused"]);
        }
    }

    /// The last looks of a click come after the last read of its window, which
    /// takes the app its time.
    #[test]
    fn what_changes_during_the_last_read_of_the_window_ends_the_click() {
        const POINT_OUT: Objection = (
            |now, _| now.point_allowed = false,
            ErrorCode::OutOfScope,
            "outside",
        );
        type Way<'a> = (fn(&mut Now), &'a str, &'a [&'static str]);
        let back = format!("; {TO_CONTROL}'s page and back");
        let given = format!("; {TO_CONTROL}");
        let ways: [Way; 4] = [
            // Not asked about, asked about, and corrected on either way.
            (
                |now| (now.chromium, now.place) = (false, Some(RIGHT)),
                "",
                &[],
            ),
            (|now| now.place = Some(RIGHT), "", &[]),
            (|_| (), &given, &["control focused"]),
            (
                |now| now.has_focus = true,
                &back,
                &["page focused", "control focused"],
            ),
        ];
        for (first, clause, calls) in ways {
            went_to(&play(first, nothing_happens), RIGHT);
            for (change, code, says) in [OPENS_OVER_IT, IS_COVERED, POINT_OUT, STOPS, PERSON] {
                let changes = move |at: &str, now: &mut Now, engine: &Engine| {
                    // There is a read before the focus moves as well.
                    if at == "window read" && now.place == Some(RIGHT) {
                        change(now, engine);
                    }
                };
                ended(
                    &play(first, changes),
                    code,
                    &format!("{says}{clause}"),
                    calls,
                );
            }
        }
    }

    /// The window is far from every screen, and its answer to a hit test is
    /// that of a close button.
    #[test]
    fn a_button_that_the_window_says_closes_it_is_not_clicked() {
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            DefWindowProcW, SetWindowLongPtrW, GWLP_WNDPROC, HTCLIENT, HTCLOSE, WINDOW_EX_STYLE,
            WM_NCHITTEST,
        };
        unsafe extern "system" fn answers<const HIT: u32>(
            h: HWND,
            m: u32,
            w: WPARAM,
            l: LPARAM,
        ) -> LRESULT {
            if m == WM_NCHITTEST {
                return LRESULT(HIT as isize);
            }
            // SAFETY: forwarded as received.
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        // Another test can make this process aware of the scale at any moment,
        // which changes the rectangles that are read.
        deskhawk_input::ensure_dpi_aware();
        let class = windows::core::w!("DhCloseTest");
        let made = winlist::tests::far_window(class, WINDOW_EX_STYLE(0), 28_200);
        let window = winlist::id_of(made.0);
        let all = winlist::window_rect(made.0);
        let corner = Rect::new(all.x + all.w - 20, all.y, 20, 20);
        let click = |answer: usize| {
            // SAFETY: a window of this thread, and a procedure as it needs one.
            unsafe { SetWindowLongPtrW(made.0, GWLP_WNDPROC, answer as isize) };
            let first = |now: &mut Now| {
                (now.chromium, now.button, now.place) = (false, true, Some(corner));
            };
            play_in(window, first, nothing_happens)
        };
        let says = scene::close_note("e1", window, CLOSE_CHORD);
        let done = click(answers::<{ HTCLOSE }> as *const () as usize);
        ended(&done, ErrorCode::Refused, &says, &[]);
        went_to(
            &click(answers::<{ HTCLIENT }> as *const () as usize),
            corner,
        );
    }

    /// DeskHawk's own windows answer for themselves. Nothing is asked and no
    /// focus moved there.
    #[test]
    fn no_place_is_corrected_in_a_window_of_the_tool() {
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        let (plain, own) = (
            windows::core::w!("DhAimTest"),
            windows::core::w!("DeskHawkOverlayAimTest"),
        );
        for (class, at, place) in [(plain, 28_300, RIGHT), (own, 28_400, WRONG)] {
            let made = winlist::tests::far_window(class, WINDOW_EX_STYLE(0), at);
            let done = play_in(winlist::id_of(made.0), |_| (), nothing_happens);
            went_to(&done, place);
            assert_eq!(done.1.len() == 2, place == WRONG, "{:?}", done.1);
        }
    }

    /// A browser needs a moment to correct a place after the focus came.
    #[test]
    fn a_place_that_changes_a_moment_after_the_focus_came_is_waited_for() {
        for has_focus in [false, true] {
            let first = |now: &mut Now| (now.has_focus, now.slow) = (has_focus, 3);
            let done = play(first, nothing_happens);
            went_to(&done, RIGHT);
            let new = "its place changed, and the click went to the new one";
            assert!(done.0.detail.ends_with(new), "{}", done.0.detail);
        }
    }

    #[test]
    fn a_focus_call_that_is_late_ends_the_step() {
        let late = || Err(Error::timeout("no answer"));
        let done = play(|now| now.takes = late(), nothing_happens);
        let detail = "no answer; the keyboard focus may have moved";
        ended(&done, ErrorCode::Timeout, detail, &["control focused"]);

        let back = |now: &mut Now| (now.has_focus, now.takes) = (true, late());
        let detail =
            "no answer; the keyboard focus had been moved to the control's page and may be back";
        let calls = ["page focused", "control focused"];
        ended(
            &play(back, nothing_happens),
            ErrorCode::Timeout,
            detail,
            &calls,
        );
    }

    #[test]
    fn a_page_that_does_not_take_the_focus_ends_the_step() {
        let detail = "no; the keyboard focus may have moved";
        for (e, code) in [
            (Error::timeout("no"), ErrorCode::Timeout),
            (Error::os("no"), ErrorCode::Os),
        ] {
            let first = |now: &mut Now| (now.has_focus, now.page_takes) = (true, Err(e));
            ended(
                &play(first, nothing_happens),
                code,
                detail,
                &["page focused"],
            );
        }
        // An app that does not answer on the way to its page. Nothing moved.
        let first = |now: &mut Now| (now.has_focus, now.page) = (true, Err(Error::timeout("no")));
        ended(&play(first, nothing_happens), ErrorCode::Timeout, "no", &[]);
        // Without a page the click goes where it would have gone.
        let done = play(
            |now| (now.has_focus, now.page) = (true, Ok(false)),
            nothing_happens,
        );
        went_to(&done, WRONG);
        assert_eq!(done.0.detail, "");
    }

    #[test]
    fn an_app_that_answers_a_focus_call_with_an_error_is_told_as_that() {
        for has_focus in [false, true] {
            let fails = move |now: &mut Now| {
                (now.has_focus, now.takes) = (has_focus, Err(Error::os("no")));
            };
            // It moved the control all the same. The place is read after it.
            let moves = |at: &str, now: &mut Now, _: &Engine| {
                if at == "control focused" {
                    now.place = Some(THIRD);
                }
            };
            let done = play(fails, moves);
            went_to(&done, THIRD);
            assert!(done.0.detail.contains("with an error"), "{}", done.0.detail);
        }
        // Gone: what is at its old place is not it.
        let gone = Error::new(ErrorCode::StaleRef, "gone");
        let (r, log) = play(|now| now.takes = Err(gone), nothing_happens);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Failed, Some(ErrorCode::StaleRef))
        );
        assert!(!log.iter().any(|line| line.contains("pressed")), "{log:?}");
    }

    #[test]
    fn a_control_that_is_lost_after_the_focus_moved_is_told_without_a_cause() {
        for moment in ["control focused", "shown at (120, 360)"] {
            let goes = move |at: &str, now: &mut Now, _: &Engine| {
                if at == moment {
                    now.place = None;
                }
            };
            let detail =
                format!("e1 could not be found when its place was read again: gone; {TO_CONTROL}");
            let done = play(|_| (), goes);
            ended(&done, ErrorCode::StaleRef, &detail, &["control focused"]);
        }
    }

    #[test]
    fn what_is_at_the_new_place_is_told_as_the_app_said_it() {
        for (found, ends) in [
            (Ok(place::Found::Itself), "the click went to the new one"),
            (Ok(place::Found::Other), "which may have got it"),
            (
                Ok(place::Found::Unknown),
                "what is there now could not be asked",
            ),
            (
                Err(Error::timeout("no")),
                "what is there now could not be asked",
            ),
        ] {
            let answers = move |at: &str, now: &mut Now, _: &Engine| {
                if at == "control focused" {
                    now.found = Some(found.clone());
                }
            };
            let done = play(|_| (), answers);
            went_to(&done, RIGHT);
            assert!(done.0.detail.ends_with(ends), "{}", done.0.detail);
        }
    }

    #[test]
    fn the_click_goes_to_the_place_that_was_read_last() {
        let moves = |at: &str, now: &mut Now, _: &Engine| {
            if at.starts_with("shown") {
                now.place = Some(THIRD);
            }
        };
        let done = play(|_| (), moves);
        went_to(&done, THIRD);
        assert!(
            done.0.detail.contains("still changing"),
            "{}",
            done.0.detail
        );
        // Also when only the question took its time.
        let moves = |at: &str, now: &mut Now, _: &Engine| {
            if at == "asked" {
                (now.place, now.found) = (Some(THIRD), Some(Ok(place::Found::Itself)));
            }
        };
        went_to(&play(|_| (), moves), THIRD);
    }

    #[test]
    fn a_stopped_step_is_not_shown_again_and_the_front_is_looked_at_after_it() {
        let stops = |at: &str, _: &mut Now, engine: &Engine| {
            if at == "control focused" {
                engine.stop(PERSON_STOP);
            }
        };
        let done = play(|_| (), stops);
        let detail = format!("{PERSON_STOP}; {TO_CONTROL}");
        ended(&done, ErrorCode::Stopped, &detail, &["control focused"]);
        assert!(
            !done.1.iter().any(|line| line.contains("shown")),
            "{:?}",
            done.1
        );

        let leaves = |at: &str, now: &mut Now, _: &Engine| {
            if at.starts_with("shown") {
                now.front = 9;
            }
        };
        let done = play(|_| (), leaves);
        let detail = format!("{NOT_IN_FRONT}; {TO_CONTROL}");
        ended(&done, ErrorCode::Refused, &detail, &["control focused"]);
    }

    #[test]
    fn a_click_that_the_input_layer_refuses_is_not_told() {
        let refuses = |now: &mut Now| now.presses = Err(Error::refused("a button is down"));
        let (r, log) = play(refuses, nothing_happens);
        assert_eq!(r.effect, Effect::Refused);
        assert_eq!(r.detail, format!("a button is down; {TO_CONTROL}"));
        assert!(!log.iter().any(|line| line.contains("told")), "{log:?}");
    }

    fn focus_on(r: &str) -> ChangeKind {
        ChangeKind::FocusMoved {
            r: r.into(),
            role: "edit".into(),
            name: String::new(),
        }
    }

    #[test]
    fn only_the_focus_that_the_step_gave_was_made_by_it() {
        let focused = |gave: Option<&str>| Focused {
            from: 0,
            gave: gave.map(Into::into),
            unread: false,
        };
        let change = |window, kind| Change {
            seq: 1,
            t_ms: 0,
            window,
            kind,
        };
        let gave = focused(Some("e1"));
        assert!(gave.made(Some(7), &change(7, focus_on("e1"))));
        assert!(!gave.made(Some(7), &change(7, focus_on("e2"))));
        assert!(!gave.made(Some(8), &change(7, focus_on("e1"))));
        assert!(!gave.made(None, &change(7, focus_on("e1"))));
        assert!(!gave.made(Some(7), &change(7, ChangeKind::WindowMinimized)));
        // It went away and came back: nothing that the click would have done.
        assert!(!focused(None).made(Some(7), &change(7, focus_on("e1"))));
    }

    /// What the app does before the click is no effect of the click.
    #[test]
    fn a_change_before_the_click_does_not_confirm_it() {
        let effect = |has_focus, reads, moment: &'static str, kind: ChangeKind| {
            let changes = move |at: &str, now: &mut Now, engine: &Engine| {
                if at == "control focused" {
                    now.reads = reads;
                }
                if at.starts_with(moment) {
                    engine.timeline.push(7, kind.clone());
                }
            };
            let done = play(|now| now.has_focus = has_focus, changes);
            went_to(&done, RIGHT);
            assert_eq!(done.0.changes.len(), 1, "it is listed all the same");
            done.0.effect
        };
        let other = || ChangeKind::WindowMinimized;
        // The focus it was given counts, and no other.
        let given = effect(false, true, "control focused", focus_on("e1"));
        assert_eq!(given, Effect::Confirmed);
        for (has_focus, moment, kind) in [
            (false, "control focused", focus_on("e2")),
            (false, "control focused", other()),
            (true, "page focused", focus_on("e2")),
            (true, "control focused", focus_on("e1")),
        ] {
            let effect = effect(has_focus, true, moment, kind.clone());
            assert_eq!(effect, Effect::Unverified, "{kind:?}");
        }
        // After the click it does count, unless the window could not be read in
        // between: then nobody knows which it was.
        assert_eq!(effect(false, true, "pressed", other()), Effect::Confirmed);
        for (moment, kind) in [("pressed", other()), ("control focused", focus_on("e1"))] {
            assert_eq!(effect(false, false, moment, kind), Effect::Unverified);
        }
    }

    #[test]
    fn a_place_is_corrected_only_for_a_plain_left_click() {
        let click = |button, count, with: &str| Step::Click {
            target: Target::Ref("e1".into()),
            button,
            count,
            with: with.into(),
        };
        assert!(corrects(&click(MouseButton::Left, 1, "")));
        assert!(corrects(&click(MouseButton::Left, 2, "")));
        assert!(!corrects(&click(MouseButton::Left, 1, "shift")));
        assert!(!corrects(&click(MouseButton::Left, 1, "ctrl")));
        assert!(!corrects(&click(MouseButton::Right, 1, "")));
        assert!(!corrects(&click(MouseButton::Middle, 1, "")));
    }

    #[test]
    fn a_step_that_ends_after_a_move_of_the_focus_says_so() {
        let refused = || Stop::refused(ErrorCode::Refused, "another window covers e1");
        assert_eq!(
            refused().after(Moved::No).detail,
            "another window covers e1"
        );
        let stop = refused().after(Moved::ToPage);
        assert_eq!(
            stop.detail,
            "another window covers e1; the keyboard focus had been moved to the control's page and was not put back"
        );
        assert_eq!(
            (stop.effect, stop.code),
            (Effect::Refused, ErrorCode::Refused)
        );
    }

    /// A model of window 7 with one control, `e1`.
    fn with_control(engine: &Engine, password: bool) {
        put_control(engine, 7, password, Vec::new());
    }

    /// An element that is always there. Nothing is asked of it but its place.
    pub(super) fn the_desktop(engine: &Engine) -> Mta<IUIAutomationElement> {
        let root = engine.pool.run(Duration::from_secs(5), |uia| {
            // SAFETY: a plain question.
            let root = unsafe { uia.automation.GetRootElement() };
            root.map(Mta).map_err(|e| Error::os(e.message()))
        });
        root.expect("the desktop")
    }

    /// Put a field into the model of a window, and tell its ref.
    pub(super) fn put_control(
        engine: &Engine,
        window: u64,
        password: bool,
        handles: Vec<Mta<IUIAutomationElement>>,
    ) -> String {
        let mut scene = lock(&engine.scene);
        let numbers = scene.refs.assign(window, &[vec![1]], &[0]);
        let control = Element {
            r: format!("e{}", numbers[0]),
            role: "edit".into(),
            name: "Name:".into(),
            value: None,
            rect: Rect::new(1, 1, 9, 9),
            depth: 1,
            enabled: true,
            focused: true,
            offscreen: false,
            password,
            states: Vec::new(),
            actions: Vec::new(),
            aid: String::new(),
        };
        let model = crate::engine::WindowModel {
            generation: 1,
            elements: vec![control],
            handles,
            index: [(numbers[0], 0)].into(),
            truncated: false,
            has_tree: true,
            read_ms: 0.0,
            read_at: Instant::now(),
            last_used: 0,
            woke_chromium: false,
        };
        scene.models.insert(window, model);
        format!("e{}", numbers[0])
    }

    /// The control is the desktop, which does not scroll, and nothing is let
    /// through: the limit would be the next to say no.
    #[test]
    fn a_control_that_scrolls_itself_waits_for_the_person_and_the_turn() {
        let scroll = Step::Scroll {
            target: Target::Ref("e1".into()),
            dx: 0,
            dy: 1,
        };
        let run = |engine: &Engine, meant: Meant<'_>| {
            with_control(engine, false);
            let mut element = lock(&engine.scene).models[&7].elements[0].clone();
            element.actions = vec!["scroll".into()];
            let target = RefTarget {
                window: 7,
                element,
                handle: the_desktop(engine),
            };
            match engine.execute(
                &scroll,
                Some(target),
                meant,
                &mut false,
                &mut None,
                &Nowhere,
            ) {
                Err(stop) => (stop.effect, stop.code),
                Ok(_) => panic!("nothing may scroll"),
            }
        };
        let outside = (Effect::Refused, ErrorCode::OutOfScope);
        assert_eq!(run(&Engine::bare(), Meant::default()), outside);
        let mut engine = Engine::bare();
        engine.stand_in.person = Some(Box::new(|_| {
            Err(Error::new(ErrorCode::Paused, "the person is there"))
        }));
        let paused = (Effect::Refused, ErrorCode::Paused);
        assert_eq!(run(&engine, Meant::default()), paused);

        // The watcher is not told of one that is refused so.
        let mut element = lock(&engine.scene).models[&7].elements[0].clone();
        element.actions = vec!["scroll".into()];
        let target = RefTarget {
            window: 7,
            element,
            handle: the_desktop(&engine),
        };
        let mut meant = Meant::default();
        let looked = engine.look_at_control(&scroll, &target, &mut meant);
        assert_eq!(
            looked.map(drop).map_err(|stop| stop.code),
            Err(ErrorCode::Paused)
        );
        drop(meant);
        // Without anyone there it has the turn, and keeps it for the step.
        engine.stand_in.person = None;
        let mut meant = Meant::default();
        let notice = engine.look_at_control(&scroll, &target, &mut meant);
        assert!(notice.is_ok_and(|told| !told.real_input));
        assert!(meant.turn.is_some());
        assert_eq!(run(&engine, meant), outside);
    }

    /// Lets every step through, and the person is back when it is asked.
    struct BackMeanwhile<'a>(&'a Engine);

    impl Bounds for BackMeanwhile<'_> {
        fn points(&self, _: &[Point]) -> Result<()> {
            self.keyboard()
        }
        fn keyboard(&self) -> Result<()> {
            Err(Error::new(ErrorCode::OutOfScope, "outside"))
        }
        fn step(&self, _: &Step) -> Result<()> {
            self.0.stand_in.active.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    /// The control is the desktop, which does not scroll in any case.
    #[test]
    fn a_control_does_not_scroll_itself_when_the_person_is_back_at_the_last_look() {
        let engine = Engine::bare();
        with_control(&engine, false);
        let mut element = lock(&engine.scene).models[&7].elements[0].clone();
        element.actions = vec!["scroll".into()];
        let target = RefTarget {
            window: 7,
            element,
            handle: the_desktop(&engine),
        };
        let scroll = Step::Scroll {
            target: Target::Ref("e1".into()),
            dx: 0,
            dy: 1,
        };
        let bounds = BackMeanwhile(&engine);
        let ran = engine.execute(
            &scroll,
            Some(target),
            Meant::default(),
            &mut false,
            &mut None,
            &bounds,
        );
        let Err(stop) = ran else {
            panic!("nothing may scroll");
        };
        assert_eq!(
            (stop.effect, stop.code),
            (Effect::Refused, ErrorCode::Paused)
        );
    }

    /// An engine that brings no window to the front, and whether it was let
    /// do so. The step ends there in any case.
    pub(super) fn never_in_front() -> (Engine, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let let_through = asked.clone();
        let mut engine = Engine::bare();
        engine.stand_in.brings = Some(std::sync::Arc::new(move |now| {
            now()?;
            let_through.store(true, Ordering::SeqCst);
            Err(Error::refused("a test brings nothing to the front"))
        }));
        (engine, asked)
    }

    #[test]
    fn typing_into_a_field_asks_the_limit_before_its_window_comes_to_the_front() {
        use super::window::tests::Only;
        let step = Step::Type {
            text: "x".into(),
            into: Some("e1".into()),
        };
        for (allowed, code) in [(7, ErrorCode::Refused), (8, ErrorCode::OutOfScope)] {
            let (engine, came) = never_in_front();
            with_control(&engine, false);
            let element = lock(&engine.scene).models[&7].elements[0].clone();
            let target = RefTarget {
                window: 7,
                element,
                handle: the_desktop(&engine),
            };
            let bounds = Only(allowed);
            let ran = engine.execute(
                &step,
                Some(target),
                Meant::default(),
                &mut false,
                &mut None,
                &bounds,
            );
            let Err(stop) = ran else {
                panic!("nothing may be typed");
            };
            assert_eq!(stop.code, code, "{}", stop.detail);
            assert_eq!(came.load(Ordering::SeqCst), allowed == 7);
        }
    }

    /// The bounds let nothing be typed.
    #[test]
    fn typing_is_hidden_when_the_last_look_finds_a_password_field() {
        for (r, model, focus, hidden) in [
            (Some("e1"), false, false, false),
            // The keyboard is in a password field, whatever the ref names.
            (Some("e1"), false, true, true),
            // The control has become one.
            (Some("e1"), true, false, true),
            (None, false, false, false),
            (None, false, true, true),
        ] {
            let mut engine = Engine::bare();
            engine.stand_in.focus_hides = Some(focus);
            with_control(&engine, model);
            let mut masked = false;
            let Err(stop) = engine.ready_to_type(7, r, &mut masked, &Nowhere) else {
                panic!("the bounds allow nothing");
            };
            assert_eq!(stop.code, ErrorCode::OutOfScope);
            assert_eq!(masked, hidden, "{r:?} {model} {focus}");
        }
    }

    #[test]
    fn a_stop_that_comes_while_the_watcher_holds_a_step_up_ends_it() {
        let [click, hover, scroll] = steps_at((1_000_000, 1_000_000));
        let wait = Step::Wait { ms: 5_000 };
        for step in [click, hover, scroll, open_nothing(), wait] {
            let engine = std::sync::Arc::new(far_sighted());
            let stopped = engine.clone();
            let during = During::new(move || stopped.stop("the person said stop"));
            engine.watcher.set(Some(during.clone()));
            let r = engine.act_within(&step, &*during);
            assert_eq!(
                (r.effect, r.error),
                (Effect::Refused, Some(ErrorCode::Stopped)),
                "{step:?}"
            );
            let log = lock(&during.log);
            assert_eq!(log[log.len() - 2..], ["begins", "ends"], "{step:?}");
            drop(log);
            engine.watcher.set(None);
        }
    }

    #[test]
    fn the_app_limit_is_asked_again_after_the_watcher() {
        let [click, hover, scroll] = steps_at((1_000_000, 1_000_000));
        let engine = far_sighted();
        for step in [click, hover, scroll, open_nothing()] {
            let mut during = During::new(|| {});
            engine.watcher.set(Some(during.clone()));
            engine.act_within(&step, &*during);
            let last = lock(&during.log).split_off(1);
            assert_eq!(last.last(), Some(&"ends"), "{step:?}");
            assert_eq!(last[last.len() - 2], "asked", "{step:?}: {last:?}");
            engine.watcher.set(None);

            let narrow = std::sync::Arc::get_mut(&mut during).unwrap();
            narrow.narrows = true;
            lock(&narrow.log).clear();
            engine.watcher.set(Some(during.clone()));
            let r = engine.act_within(&step, &*during);
            assert_eq!(
                (r.effect, r.error),
                (Effect::Refused, Some(ErrorCode::OutOfScope)),
                "{step:?}"
            );
            engine.watcher.set(None);
        }
    }

    /// The windows are far from every screen, so nothing could be sent there.
    #[test]
    fn a_window_that_covers_the_point_while_the_watcher_waits_gets_nothing() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        let place = 26_000;
        let show = move || winlist::tests::far_window(w!("DhCoverTest"), WINDOW_EX_STYLE(0), place);
        let _below = show();
        let engine = far_sighted();
        for step in steps_at(winlist::tests::far_point(place)) {
            // Nothing in the way: it gets as far as the input, which has no
            // such place.
            let calm = During::new(|| {});
            engine.watcher.set(Some(calm.clone()));
            let r = engine.act_within(&step, &*calm);
            assert_eq!(r.error, Some(ErrorCode::Invalid), "{}", r.detail);

            // The watcher is called on this thread, which the window needs.
            thread_local! {
                static OVER: std::cell::RefCell<Option<winlist::tests::Made>> =
                    const { std::cell::RefCell::new(None) };
            }
            let covers = During::new(move || OVER.set(Some(show())));
            engine.watcher.set(Some(covers.clone()));
            let r = engine.act_within(&step, &*covers);
            OVER.set(None);
            assert_eq!(
                (r.effect, r.error, r.detail.as_str()),
                (
                    Effect::Refused,
                    Some(ErrorCode::Refused),
                    "another window came to that point"
                ),
                "{step:?}"
            );
            assert!(lock(&covers.log).contains(&"begins"));
            engine.watcher.set(None);
        }
    }

    #[test]
    fn the_turn_is_kept_while_the_watcher_waits_and_given_back() {
        let engine = std::sync::Arc::new(Engine::bare());
        let other = engine.clone();
        let taken = std::sync::Arc::new(std::sync::Mutex::new(None));
        let found = taken.clone();
        let during = During::new(move || {
            let turn = other.turn.take(Duration::ZERO, &|| Ok(()));
            *lock(&found) = Some(turn.is_err());
        });
        engine.watcher.set(Some(during.clone()));
        engine.act_within(&open_nothing(), &Nowhere);
        engine.watcher.set(None);
        assert_eq!(*lock(&taken), Some(true));
        assert!(engine.turn.take(Duration::ZERO, &|| Ok(())).is_ok());
    }

    #[test]
    fn a_step_on_a_picture_item_hides_its_text() {
        let color = ColorShare {
            hex: "#000000".into(),
            name: "black".into(),
            share: 1.0,
        };
        let spot = Spot {
            window: 7,
            r: "p3".into(),
            role: "text".into(),
            name: "Start".into(),
            rect: Rect::new(10, 20, 31, 9),
            colors: Colors {
                fill: color,
                ink: None,
            },
        };
        let step = Step::Type {
            text: "pw".into(),
            into: Some("p3".into()),
        };
        let n = notice_on_spot(&step, &spot, spot.rect.center());
        assert_eq!((n.place, n.window), (Some(spot.rect), Some(7)));
        assert_eq!((n.role.as_str(), n.name.as_str()), ("text", "Start"));
        assert!(n.secret && !format!("{n:?}").contains("pw"));
    }

    #[test]
    fn a_step_at_a_point_asks_the_limit_right_before_its_input() {
        // On no screen: no window is there, and nothing is ever sent to it.
        let far = || Target::Point {
            x: 1_000_000,
            y: 1_000_000,
        };
        let engine = Engine::bare();
        let steps = [
            Step::Click {
                target: far(),
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            },
            Step::Hover { target: far() },
            Step::Scroll {
                target: far(),
                dx: 0,
                dy: 1,
            },
        ];
        for step in steps {
            let code = |bounds: &dyn Bounds| engine.act_within(&step, bounds).error;
            assert_eq!(code(&Nowhere), Some(ErrorCode::OutOfScope), "{step:?}");
            assert_eq!(code(&Anywhere), Some(ErrorCode::Invalid), "{step:?}");
        }
    }

    #[test]
    fn where_no_window_is_nothing_is_seen() {
        let engine = Engine::bare();
        assert!(engine.input_ran(None, 0, false).blind);
        assert!(!engine.input_ran(Some(7), 0, false).blind);
        assert!(engine.input_ran(Some(7), 0, true).blind);
        // Nor does it take the place of a window that is followed.
        engine.baseline_after_focus(0);
        assert!(lock(&engine.scene).tracked.is_empty());
    }

    #[test]
    fn a_click_takes_modifiers_and_nothing_else() {
        assert!(click_modifiers("").is_ok_and(|k| k.is_empty()));
        assert!(click_modifiers("ctrl+shift").is_ok_and(|k| k.len() == 2));
        let Err(stop) = click_modifiers("ctrl+a") else {
            panic!("a letter is not a modifier");
        };
        assert_eq!(
            (stop.effect, stop.code),
            (Effect::Refused, ErrorCode::Invalid)
        );
    }

    #[test]
    fn long_text_is_cut_in_an_echo() {
        let long = "x".repeat(500);
        let s = echo(
            &Step::Set {
                target: "e1".into(),
                text: long,
            },
            false,
        );
        assert!(s.chars().count() < 80);
        assert!(s.ends_with("…\""));
    }
}
