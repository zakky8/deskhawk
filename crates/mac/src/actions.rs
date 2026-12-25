//! `act`: run steps in order. `invoke`, `set`, `toggle`, `select` and
//! `expand` use the element's accessibility action. `click`, `hover`,
//! `drag`, `type`, `key`, `hold` and `scroll` are real input, as from a
//! person. Then the engine waits for the scene to settle and reports what
//! changed.
//!
//! The Windows backend's `actions.rs` with the operating system behind
//! [`crate::sys::Sys`]: the same echoes, the same guard checks before real
//! input, the same settle (quiet time and deadline from the configuration)
//! and the same effect verdicts.

use std::cell::Cell;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use deskhawk_core::place::{fits_in_call, on_a_monitor};
use deskhawk_core::{
    Anywhere, Bounds, Change, ChangeKind, Effect, Element, Error, ErrorCode, MouseButton, Rect,
    Result, Step, StepResult, Target, WaitUntil, WindowInfo, WindowSel, MAX_STEPS, MAX_TYPE_CHARS,
    MAX_WAIT_MS,
};
use deskhawk_scene::held::{self, Cut, Point, RealTime, Way};
use deskhawk_scene::scene::{self, RefState};
use deskhawk_scene::set::SetCheck;

use crate::down::{Board, Button};
use crate::engine::{lock, Engine, RefTarget};
use crate::guard::Watch;
use crate::keycodes::MacKey;
use crate::permission::no_accessibility;
use crate::plan::{self, InputEvent};
use crate::sys::{Keys, PatternOp};
use crate::{keycodes, open, windows};

mod menu;
mod paste;
mod programs;
mod window;

/// How long a step waits for the person to stop using mouse and keyboard.
const GUARD_WAIT_MS: u64 = 3000;
/// The system's own keys for closing a window. In an app with tabs cmd+w
/// closes only the tab.
const CLOSE_CHORD: &str = "cmd+w (cmd+shift+w in an app with tabs)";
/// `open` may need a while before a window shows.
const OPEN_SETTLE: Duration = Duration::from_secs(5);
/// How long a `hover` waits for something to show: a tooltip comes only
/// after the pointer has rested for a while.
const HOVER_WAIT: Duration = Duration::from_millis(1800);
/// How long a window gets to come to the front after it was asked to.
const FRONT_WAIT: Duration = Duration::from_millis(600);
/// How often it is looked at whether it is there.
const FRONT_POLL: Duration = Duration::from_millis(20);
const CAME_TO_FRONT: &str = "another window came to the front";
/// Longest text shown in a step echo.
const ECHO_TEXT: usize = 60;

/// A step that ran and now needs to settle.
struct Ran {
    route: &'static str,
    /// The window the step touched, when there is one.
    touched: Option<u64>,
    /// The window a drag began in, when that is another one.
    also: Option<u64>,
    /// Timeline position just before the step acted.
    seq0: u64,
    detail: String,
    settle: Duration,
    /// Wait for a window to open or take focus before judging (for `open`).
    await_window: bool,
    /// The effect cannot show in what the engine reads (a password value).
    blind: bool,
    /// For `set`: judged by the value of its control.
    set: Option<SetCheck>,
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

    /// An error from an accessibility action or from sending input: the
    /// engine declining is `Refused`, anything that was tried and went wrong
    /// is `Failed`.
    fn from_error(route: &'static str, e: Error) -> Stop {
        match e.code {
            ErrorCode::Refused
            | ErrorCode::Invalid
            | ErrorCode::NoAccess
            | ErrorCode::OutOfScope
            | ErrorCode::Stopped
            | ErrorCode::Paused
            | ErrorCode::Unsupported => Stop {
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

/// Why a window is not the one that keys or a command of the menu bar go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Behind {
    /// Another window is in front, or this one is in the Dock or gone.
    Covered,
    /// Its app gives the keys to another of its windows. That can be a panel
    /// or an alert, which are in no list.
    Keyless,
    /// The app did not say which of its windows has the keys.
    Unsaid,
}

impl Behind {
    /// `covered` is what to say of a window that is not in front.
    fn error(self, covered: &str) -> Error {
        match self {
            Behind::Covered => Error::refused(covered),
            Behind::Keyless => Error::refused("another window of the app has the keyboard"),
            Behind::Unsaid => {
                Error::timeout("the app did not say in time which of its windows has the keyboard")
            }
        }
    }
}

/// Look where the keys go, and look again when the app does not say it, for
/// as long as `now` lets the step go on. It is `Unsaid` still once the step
/// has no time left.
fn told_where(
    look: impl Fn() -> std::result::Result<(), Behind>,
    now: &dyn Fn() -> Result<()>,
) -> Result<std::result::Result<(), Behind>> {
    loop {
        let told = look();
        if told != Err(Behind::Unsaid) {
            return Ok(told);
        }
        match now() {
            Err(e) if e.code == ErrorCode::Timeout => return Ok(told),
            other => other?,
        }
        std::thread::sleep(FRONT_POLL);
    }
}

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

fn refused_result(
    index: usize,
    step: String,
    effect: Effect,
    detail: String,
    error: Option<ErrorCode>,
) -> StepResult {
    StepResult {
        index,
        step,
        effect,
        route: "none".to_string(),
        detail,
        error,
        changes: Vec::new(),
        ms: 0.0,
        window: None,
    }
}

/// The place of a target as read again once its window is in front. When
/// that read fails nothing is sent: whatever is at the earlier place now is
/// not what the agent named. The step fails with the read's own code.
fn place_after_front(r: &str, reread: Result<Rect>) -> std::result::Result<Rect, Stop> {
    reread.map_err(|e| Stop {
        effect: Effect::Failed,
        code: e.code,
        detail: format!(
            "{r} could not be found again after its window came to the front: {}",
            e.message
        ),
        route: "none",
    })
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
        Err(Stop::refused(ErrorCode::Refused, CAME_TO_FRONT))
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

/// Typing that ended early because the person came back or the engine was
/// stopped. Keys that already went out make it a failure rather than a
/// refusal, and the detail says how far it got.
fn typing_interrupted(stop: Stop, typed: usize, total: usize) -> Stop {
    if typed == 0 {
        return stop;
    }
    Stop {
        effect: Effect::Failed,
        code: stop.code,
        detail: format!(
            "{}; {typed} of {total} characters had been typed",
            stop.detail
        ),
        route: "input",
    }
}

/// The modifiers of a click, when it has any.
fn click_modifiers(with: &str) -> std::result::Result<Vec<MacKey>, Stop> {
    if with.is_empty() {
        return Ok(Vec::new());
    }
    keycodes::parse_modifiers(with).map_err(|e| Stop::from_error("input", e))
}

/// One end of a drag, found.
enum End {
    Control(Box<RefTarget>),
    Point(i32, i32),
}

impl End {
    fn name(&self) -> String {
        match self {
            End::Control(t) => t.element.r.clone(),
            End::Point(x, y) => format!("{x},{y}"),
        }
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
        result
    }

    pub fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.act_since(Instant::now(), steps, stop_on_error)
    }

    /// Run the steps of a call that began at `called`.
    pub(crate) fn act_since(
        &self,
        called: Instant,
        steps: &[Step],
        stop_on_error: bool,
    ) -> Vec<StepResult> {
        if steps.len() > MAX_STEPS {
            let detail = format!("{} steps in one call; the most is {MAX_STEPS}", steps.len());
            return steps
                .iter()
                .enumerate()
                .map(|(index, step)| {
                    refused_result(
                        index,
                        echo(step, self.mask_without_asking(step)),
                        Effect::Refused,
                        detail.clone(),
                        Some(ErrorCode::Invalid),
                    )
                })
                .collect();
        }
        let mut out = Vec::with_capacity(steps.len());
        let mut failed = false;
        for (index, step) in steps.iter().enumerate() {
            let started = Instant::now();
            let mut result = if let Some(reason) = self.stopped() {
                let step = echo(step, self.mask_without_asking(step));
                refused_result(
                    index,
                    step,
                    Effect::Refused,
                    format!("stopped: {reason}"),
                    Some(ErrorCode::Stopped),
                )
            } else if failed && stop_on_error {
                let step = echo(step, self.mask_without_asking(step));
                refused_result(
                    index,
                    step,
                    Effect::Skipped,
                    "an earlier step did not succeed".to_string(),
                    None,
                )
            } else if let Err(e) = fits_in_call(steps, index, called.elapsed()) {
                let step = echo(step, self.mask_without_asking(step));
                refused_result(index, step, Effect::Refused, e.message, Some(e.code))
            } else {
                self.run_step(index, step, &Anywhere)
            };
            result.ms = started.elapsed().as_secs_f64() * 1000.0;
            if matches!(result.effect, Effect::Refused | Effect::Failed) {
                failed = true;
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
            } => self.in_model(target, |e| e.password).unwrap_or(true),
            Step::Type { into: None, .. } => true,
            _ => false,
        }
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

    /// Does the element with keyboard focus hide its text? Unknown counts as yes.
    fn focus_is_password(&self) -> bool {
        self.sys.focused_is_password().unwrap_or(true)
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
        let outcome = self.execute(step, target, &mut masked, &mut result.window, bounds);
        result.step = echo(step, masked);
        self.finish(result, outcome)
    }

    /// Let the scene settle after a step that ran, and say what came of it.
    fn finish(&self, mut result: StepResult, outcome: Outcome) -> StepResult {
        match outcome {
            Err(stop) => {
                result.effect = stop.effect;
                result.error = Some(stop.code);
                result.detail = stop.detail;
                result.route = stop.route.to_string();
            }
            Ok(ran) => {
                let (changes, observed) = self.settle(&ran);
                let relevant = changes
                    .iter()
                    .any(|c| concerns(ran.touched, c) || concerns(ran.also, c));
                result.effect = if relevant {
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
    /// A window that is already tracked is kept current by its signals and
    /// is read here only when one is waiting. A window that is not tracked
    /// yet is read first and tracked second, so that the difference from
    /// whatever old picture the engine had of it stays out of the timeline.
    fn baseline(&self, window: u64) -> bool {
        let Some(info) = (window != 0).then(|| self.window(window)).flatten() else {
            return false;
        };
        let tracked = {
            let scene = lock(&self.scene);
            scene.tracked.contains(&window) && scene.models.contains_key(&window)
        };
        if tracked {
            self.track(window, info.pid);
            return !self.signals.is_due(window) || self.refresh(&info).is_ok();
        }
        let read = self.refresh(&info).is_ok();
        self.track(window, info.pid);
        read
    }

    /// The "before" picture for a step that has just brought its window to
    /// the front or moved the keyboard focus: read now, whatever the
    /// signals say, so that what the preparation changed is not counted as
    /// the effect of the input that follows.
    fn baseline_after_focus(&self, window: u64, pid: u32) {
        if window == 0 {
            return;
        }
        let _ = self.force_read(window);
        self.track(window, pid);
    }

    /// Real input needs two things from the person: Accessibility, which
    /// lets this process post events, and, when the guard is asked for, the
    /// event tap that lets it see the person's own input.
    fn input_allowed(&self) -> std::result::Result<(), Stop> {
        if !self.sys.permissions().accessibility {
            return Err(Stop::refused(ErrorCode::NoAccess, no_accessibility()));
        }
        match self.guard.watch() {
            Watch::Missing(why) => Err(Stop::refused(ErrorCode::NoAccess, why)),
            _ => Ok(()),
        }
    }

    /// The last look before input goes out, for steps that did slow work
    /// (aiming, focusing, reading) after the guard cleared them.
    fn still_clear(&self) -> std::result::Result<(), Stop> {
        if let Some(reason) = self.stopped() {
            return Err(Stop::refused(
                ErrorCode::Stopped,
                format!("stopped: {reason}"),
            ));
        }
        if self.guard.pause_active() && self.guard.user_active_within(self.cfg.guard.pause_ms) {
            return Err(Stop::refused(
                ErrorCode::Paused,
                "the person started using the mouse or keyboard",
            ));
        }
        Ok(())
    }

    /// The last look of a step whose place could change during its waits.
    /// `asked` is what the app limit says about it now, and `still`, looked
    /// up after that, whether its window is the one it began with. Both can
    /// take a while, so stop and person come last.
    fn still_allowed(
        &self,
        asked: Result<()>,
        still: std::result::Result<(), Stop>,
    ) -> std::result::Result<(), Stop> {
        asked.map_err(|e| Stop::from_error("input", e))?;
        still?;
        self.still_clear()
    }

    /// The same for a step that moves the pointer.
    fn mouse_allowed(
        &self,
        asked: Result<()>,
        still: std::result::Result<(), Stop>,
    ) -> std::result::Result<(), Stop> {
        self.no_button_down()?;
        self.still_allowed(asked, still)
    }

    /// Is the window at this point still the `checked` one?
    fn still_at(&self, checked: u64, (x, y): Point) -> std::result::Result<(), Stop> {
        self.on_a_monitor((x, y), None)?;
        same_window_at_point(checked, self.window_at(x, y))
    }

    /// For a point beyond the edge of every monitor the system would put
    /// the pointer at the nearest edge, where something else is.
    fn on_a_monitor(&self, at: Point, r: Option<&str>) -> std::result::Result<(), Stop> {
        self.displays()
            .and_then(|list| on_a_monitor(&list, at, r))
            .map_err(|e| Stop::from_error("input", e))
    }

    /// The same for the window in front, which gets the keys.
    fn still_in_front(&self, checked: u64) -> std::result::Result<(), Stop> {
        same_window_in_front(checked, self.foreground())
    }

    /// The same for a control that was free when the step took aim. Another
    /// window of its app, such as a dialog it opened meanwhile, is not the
    /// one that was `checked` either.
    fn still_uncovered(
        &self,
        t: &RefTarget,
        at: Point,
        checked: u64,
    ) -> std::result::Result<(), Stop> {
        same_window_at_point(checked, self.uncovered(t, at)?)
    }

    /// A button that is down before we press one is the person's, even when
    /// they hold it still: a move would pull along what they drag, a click
    /// drop it.
    fn no_button_down(&self) -> std::result::Result<(), Stop> {
        if self.sys.button_down() {
            return Err(Stop::refused(
                ErrorCode::Refused,
                "a mouse button is already down",
            ));
        }
        Ok(())
    }

    /// Wait for the person to stop using mouse and keyboard, then for the
    /// turn to send input, which the step keeps until its input is out. The
    /// second wait can be long too, so person and stop are asked about again.
    fn clear_for_input(&self) -> std::result::Result<MutexGuard<'_, ()>, Stop> {
        self.input_allowed()?;
        self.person_clear()
    }

    /// [`Self::clear_for_input`] without the Accessibility permission that
    /// only posting events needs: the guard must be able to watch when it is
    /// asked to, and the person must have left mouse and keyboard alone.
    fn person_clear(&self) -> std::result::Result<MutexGuard<'_, ()>, Stop> {
        if let Watch::Missing(why) = self.guard.watch() {
            return Err(Stop::refused(ErrorCode::NoAccess, why));
        }
        self.guard.wait_clear(GUARD_WAIT_MS).map_err(|e| {
            let code = if e.code == ErrorCode::Stopped {
                ErrorCode::Stopped
            } else {
                ErrorCode::Paused
            };
            Stop::refused(code, e.message)
        })?;
        self.turn
            .take(Duration::from_millis(GUARD_WAIT_MS), &|| {
                self.still_clear().map_err(Stop::into_error)
            })
            .map_err(|e| Stop::refused(e.code, e.message))
    }

    /// Type a text in batches, looking again before every batch after the
    /// first whether the engine was stopped or the person came back. When
    /// either happened the rest is not sent; no key is left held.
    fn type_text(&self, text: &str) -> std::result::Result<(), Stop> {
        let total = text.chars().count();
        let mut typed = 0usize;
        for (i, (events, covers)) in plan::text_batches(text).iter().enumerate() {
            if i > 0 {
                self.still_clear()
                    .map_err(|stop| typing_interrupted(stop, typed, total))?;
            }
            if !events.is_empty() {
                self.send(events)
                    .map_err(|stop| typing_interrupted(stop, typed, total))?;
            }
            typed += covers;
        }
        Ok(())
    }

    /// Is the window in front, so that key presses reach it? Then this is
    /// the window that takes them. Its app must be the one in front. Then
    /// the app's own word decides, where it gives one: this window takes its
    /// key presses, or another ordinary window does. Where the app cannot
    /// say (a sheet or a dialog holds the keys), the window list decides:
    /// the window is the app's front-most one, or a window of the same app
    /// lies over its middle, as an owned window does on Windows.
    ///
    /// The app can take two seconds to answer, and another window can come
    /// to the front in that time. So the list is read again after the
    /// answer, which counts only when the same window is still in front.
    fn in_front(&self, window: u64, pid: u32) -> Option<u64> {
        let told = self.front_and_keys(window, pid).ok();
        told.map(|(front, _)| front)
    }

    /// The same, with what the app said.
    fn front_and_keys(&self, window: u64, pid: u32) -> std::result::Result<(u64, Keys), Behind> {
        let pair = || {
            let list = self.windows().ok()?;
            let front = list.iter().find(|w| w.focused)?.clone();
            let ours = list.into_iter().find(|w| w.id == window)?;
            (front.pid == pid && !ours.minimized).then_some((front, ours))
        };
        let (asked, ours) = pair().ok_or(Behind::Covered)?;
        let keys = self.sys.key_window(&ours);
        let (front, ours) = pair().ok_or(Behind::Covered)?;
        if front.id != asked.id {
            return Err(Behind::Covered);
        }
        let front = match keys {
            Keys::Here => window,
            Keys::Elsewhere => return Err(Behind::Keyless),
            Keys::Other | Keys::Unsure | Keys::Untold => {
                let (cx, cy) = front.rect.center();
                if front.id != window && !ours.rect.contains(cx, cy) {
                    return Err(Behind::Covered);
                }
                front.id
            }
        };
        Ok((front, keys))
    }

    /// Does the app give the keys to a sheet of the window? `None` when it
    /// did not say. It takes its time to answer this one too, and `front` has
    /// to be in front still.
    fn keys_to_its_sheet(
        &self,
        window: u64,
        front: u64,
    ) -> std::result::Result<Option<bool>, Behind> {
        let ours = self.window(window).ok_or(Behind::Covered)?;
        let told = self.sys.keys_to_a_sheet(&ours);
        if self.foreground() != front {
            return Err(Behind::Covered);
        }
        Ok(told)
    }

    /// [`Self::in_front`] for text that is meant for a control of the window.
    /// It is not for a panel, a dialog or an alert to which the app says that
    /// it gives the keys. When the app does not say, the list decides here
    /// too: else nobody could type into an app that is slow to answer.
    fn in_front_for_text(&self, window: u64, pid: u32) -> std::result::Result<u64, Behind> {
        let (front, keys) = self.front_and_keys(window, pid)?;
        if keys == Keys::Other && self.keys_to_its_sheet(window, front)? == Some(false) {
            return Err(Behind::Keyless);
        }
        Ok(front)
    }

    /// The same for a command of the menu bar, which goes to the window with
    /// the keys: a dialog or a panel of the app that lies over this one is
    /// another window. A sheet of it is not.
    ///
    /// The window list alone decides only for an app that names no window. It
    /// does not hold a floating panel or an alert, which are in a layer above
    /// the windows, so with the keys there this window is still first in it.
    fn in_front_itself(&self, window: u64, pid: u32) -> std::result::Result<(), Behind> {
        match self.front_and_keys(window, pid)? {
            (_, Keys::Here) => Ok(()),
            (_, Keys::Unsure) => Err(Behind::Unsaid),
            (front, Keys::Untold) if front == window => Ok(()),
            (front, keys) => match self.keys_to_its_sheet(window, front)? {
                Some(true) => Ok(()),
                None => Err(Behind::Unsaid),
                Some(false) if keys == Keys::Untold => Err(Behind::Covered),
                Some(false) => Err(Behind::Keyless),
            },
        }
    }

    /// Restore a window if it is minimized and bring it to the front.
    fn front(&self, window: u64) -> std::result::Result<(), Stop> {
        self.front_when(window, |pid| {
            let front = self.in_front(window, pid);
            front.map(drop).ok_or(Behind::Covered)
        })
    }

    /// The same, until it `is_there` for this app.
    fn front_when(
        &self,
        window: u64,
        is_there: impl Fn(u32) -> std::result::Result<(), Behind>,
    ) -> std::result::Result<(), Stop> {
        let Some(info) = self.window(window) else {
            return Err(Stop::failed("input", Error::not_found("the window closed")));
        };
        let clear = || self.still_clear().map_err(Stop::into_error);
        self.front_until(&info, || is_there(info.pid), &clear)
    }

    /// Bring a window to the front unless it `is_there`, and wait for that.
    /// `now` is asked before each request goes out: to find the window takes
    /// its time. It also says how long an app is asked again that does not
    /// say which of its windows has the keys.
    fn front_until(
        &self,
        info: &WindowInfo,
        is_there: impl Fn() -> std::result::Result<(), Behind>,
        now: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Stop> {
        let asked = Cell::new(false);
        let stop = |e: Error| {
            if !asked.get() {
                return Stop::from_error("input", e);
            }
            // The first requests went out, so the step did not leave
            // everything as it was.
            let mut stop = Stop::failed("input", e);
            stop.detail
                .push_str("; by then the window had been asked to come to the front");
            stop
        };
        let look = || told_where(&is_there, now).map_err(stop);
        let declined =
            |why: Behind| why.error("the system did not let the window come to the front");
        match look()? {
            Ok(()) => return Ok(()),
            Err(Behind::Unsaid) => return Err(stop(declined(Behind::Unsaid))),
            Err(_) => {}
        }
        let request = || {
            now()?;
            asked.set(true);
            Ok(())
        };
        let before = self.foreground();
        self.sys.bring_to_front(info, &request).map_err(stop)?;
        let until = Instant::now() + FRONT_WAIT;
        loop {
            let told = look()?;
            // The window takes its time to come. A person who goes on, or a
            // stop, ends the step also when it is there by now. While the app
            // did not say, `look` asked for that itself.
            if told != Err(Behind::Unsaid) {
                now().map_err(stop)?;
            }
            let Err(why) = told else { return Ok(()) };
            if why == Behind::Unsaid || Instant::now() >= until {
                let e = declined(why);
                // With the same window in front as before, all is as it was,
                // so the step did not run. Else the app came to the front,
                // though a panel of it has the keys, or something else did.
                // And one that was in the Dock is out of it by now.
                let moved = info.minimized || self.foreground() != before;
                let ran = why == Behind::Unsaid || moved;
                return Err(if ran {
                    stop(e)
                } else {
                    Stop::from_error("input", e)
                });
            }
            std::thread::sleep(FRONT_POLL);
        }
    }

    /// The window under a point, when it is the given window or another
    /// window of the same app (a sheet or a menu it opened).
    fn own_window_at(&self, x: i32, y: i32, window: u64, pid: u32) -> Option<u64> {
        let list = self.windows().ok()?;
        let under = windows::window_at(&list, x, y)?;
        (under.id == window || under.pid == pid).then_some(under.id)
    }

    /// The window at this point of a control. Refuses when something lies
    /// over the control there. Two checks. The window list: the front-most
    /// window at the point is this one or another of its app (a sheet lies
    /// over its window). The app's own hit test, where it answers: what is
    /// at the point sits in the element's own window, not in a palette or a
    /// menu. That one is asked first: its answer can take a second, and the
    /// list, read last, has a window that came in that time.
    fn uncovered(&self, t: &RefTarget, (x, y): Point) -> std::result::Result<u64, Stop> {
        let covered = self.sys.covered(&t.handle, x, y) == Some(true);
        self.on_a_monitor((x, y), Some(&t.element.r))?;
        self.own_window_at(x, y, t.window, t.pid)
            .filter(|_| !covered)
            .ok_or_else(|| {
                Stop::refused(
                    ErrorCode::Refused,
                    format!("another window covers {}", t.element.r),
                )
            })
    }

    /// The window under a point, as (id, or 0 when there is none).
    fn window_at(&self, x: i32, y: i32) -> u64 {
        self.windows()
            .ok()
            .and_then(|list| windows::window_at(&list, x, y).map(|w| w.id))
            .unwrap_or(0)
    }

    fn window_appeared_since(&self, seq0: u64) -> bool {
        self.timeline.changes_since(seq0).0.iter().any(|c| {
            matches!(
                c.kind,
                ChangeKind::WindowOpened { .. } | ChangeKind::WindowFocused { .. }
            )
        })
    }

    fn pattern_step(&self, target: RefTarget, action: &str, op: PatternOp, blind: bool) -> Outcome {
        if !has_action(&target, action) {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no {action} action", target.element.r),
            ));
        }
        self.baseline(target.window);
        let set = match &op {
            PatternOp::Set(text) => {
                let before = self.value_of(&target.element.r);
                Some(SetCheck::new(&target.element, text, before))
            }
            _ => None,
        };
        let seq0 = self.timeline.seq();
        let started = Instant::now();
        // The call returns within the accessibility messaging timeout. A
        // press that opens a menu or a modal dialog does not answer until
        // it closes; that comes back as "still running" and is left to the
        // settle step.
        match self.sys.pattern(&target.handle, &op) {
            Ok(still_running) => Ok(Ran {
                route: "pattern",
                touched: Some(target.window),
                also: None,
                seq0,
                detail: if still_running {
                    format!("the app had not finished the call after {} ms (a menu or a dialog may be open)", started.elapsed().as_millis())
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

    /// The centre of an element, after scrolling it into view and bringing
    /// its window to the front, and the window that is there. Refuses when
    /// there is nothing to aim at or another app's window covers the point.
    fn aim(&self, target: &RefTarget) -> std::result::Result<(Point, u64), Stop> {
        self.sys.scroll_into_view(&target.handle);
        self.front(target.window)?;
        let rect = place_after_front(&target.element.r, self.sys.current_rect(&target.handle))?;
        if rect.is_empty() {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no rectangle on screen", target.element.r),
            ));
        }
        let at = rect.center();
        Ok((at, self.uncovered(target, at)?))
    }

    /// `blind` as in [`Ran`]. With no window to look at the effect cannot
    /// show either.
    fn input_ran(&self, touched: Option<u64>, seq0: u64, blind: bool) -> Ran {
        Ran {
            route: "input",
            touched,
            also: None,
            seq0,
            detail: String::new(),
            settle: Duration::from_millis(self.cfg.settle_deadline_ms),
            await_window: false,
            blind: blind || touched.is_none(),
            set: None,
        }
    }

    fn send(&self, events: &[InputEvent]) -> std::result::Result<(), Stop> {
        self.sys
            .send(events)
            .map_err(|e| Stop::from_error("input", e))
    }

    /// Click with these modifiers down, where they are not down already.
    fn click(
        &self,
        (x, y): Point,
        button: MouseButton,
        count: u8,
        with: &[MacKey],
    ) -> std::result::Result<(), Stop> {
        let flags = with.iter().fold(0, |all, k| all | k.flag);
        let clicks = plan::click_plan(x, y, button, count, flags);
        let board = Board::new(&*self.sys, &self.guard, with);
        held::with_modifiers(&board, with, &RealTime::new(), || self.sys.send(&clicks))
            .map_err(|e| Stop::from_error("input", e))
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
        let list = self.windows().unwrap_or_default();
        let on = |p: Point| windows::window_at(&list, p.0, p.1).map(|w| w.id);
        let beside = held::beside(at, |p| on(p) == on(at));
        self.mouse_allowed(bounds.points(&[beside, at]), still())?;
        let seq0 = self.timeline.seq();
        self.send(&plan::hover_plan(at, beside))?;

        let most = HOVER_WAIT.min(Duration::from_millis(self.cfg.settle_deadline_ms));
        let until = Instant::now() + most;
        loop {
            let (changes, seen) = self.timeline.changes_since(seq0);
            let now = Instant::now();
            if now >= until
                || changes.iter().any(|c| concerns(Some(window), c))
                || self.still_clear().is_err()
            {
                break;
            }
            self.timeline
                .wait_newer(seen, (until - now).min(Duration::from_millis(50)));
        }
        Ok(self.input_ran((window != 0).then_some(window), seq0, false))
    }

    /// A point on the close button of `window`, the one the step is meant
    /// for, is turned down like the button itself.
    fn not_on_close(&self, window: u64, (x, y): Point) -> std::result::Result<(), Stop> {
        // The refusal tells how to close the window: never another one.
        self.still_at(window, (x, y))?;
        let closes = lock(&self.scene)
            .models
            .get(&window)
            .is_some_and(|m| scene::close_at(&m.elements, x, y).is_some());
        if closes {
            let why = scene::close_note(&format!("{x},{y}"), window, CLOSE_CHORD);
            return Err(Stop::refused(ErrorCode::Refused, why));
        }
        Ok(())
    }

    /// Find one end of a drag.
    fn find_end(&self, step: &Step, target: &Target) -> std::result::Result<End, Stop> {
        let r = match target {
            Target::Point { x, y } => return Ok(End::Point(*x, *y)),
            Target::Ref(r) => r,
        };
        let t = self.resolve_ref(r).map_err(Stop::lost)?;
        match scene::close_refusal(step, &t.element, t.window, CLOSE_CHORD) {
            Some(why) => Err(Stop::refused(ErrorCode::Refused, why)),
            None => Ok(End::Control(Box::new(t))),
        }
    }

    /// Where an end is, scrolled into view and with its window in front.
    fn aim_end(&self, end: &End) -> std::result::Result<Point, Stop> {
        match end {
            End::Control(t) => self.aim(t).map(|(at, _)| at),
            End::Point(x, y) => Ok((*x, *y)),
        }
    }

    /// Where both ends of a drag are when both of them show.
    fn aim_both(&self, start: &End, end: &End) -> std::result::Result<(Point, Point), Stop> {
        // Bringing one into view can scroll the other away. The second time
        // both stay where they are, if they fit.
        for _ in 0..2 {
            let was = self.aim_end(end)?;
            // The start comes last, so that its window is the one in front.
            let from = self.aim_end(start)?;
            let to = match end {
                End::Point(x, y) => (*x, *y),
                End::Control(t) => {
                    let rect = place_after_front(&t.element.r, self.sys.current_rect(&t.handle))?;
                    let at = rect.center();
                    if rect.is_empty() || self.uncovered(t, at).is_err() {
                        break;
                    }
                    at
                }
            };
            if held::same_place(was, to) {
                return Ok((from, to));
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
    fn drag(&self, step: &Step, bounds: &dyn Bounds) -> Outcome {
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
        let end = self.find_end(step, to)?;

        let window = |p: Point| self.window_at(p.0, p.1);
        // A point is what the agent saw there: neither the wait nor bringing
        // the other end to the front must put another window on it.
        let seen = [&start, &end].map(|end| match end {
            End::Point(x, y) => window((*x, *y)),
            End::Control(t) => t.window,
        });
        let _turn = self.clear_for_input()?;
        let (from, to) = self.aim_both(&start, &end)?;
        let way = Way::new(from, via, to).map_err(|e| Stop::from_error("input", e))?;
        for at in via.iter().chain([&from, &to]) {
            self.on_a_monitor(*at, None)?;
        }

        // Every later look is compared with these two, so they have to be
        // the right ones: aiming takes a while, and in that time a window
        // can come over a control that was free.
        let (began, ends) = (window(from), window(to));
        for (end, at, before, now) in [(&start, from, seen[0], began), (&end, to, seen[1], ends)] {
            match end {
                End::Point(..) => same_window_at_point(before, now)?,
                End::Control(t) => drop(self.uncovered(t, at)?),
            }
        }
        let program = |window: u64| self.window(window).map_or(0, |w| w.pid);
        let mine = program(began);
        self.baseline_after_focus(began, mine);
        if ends != began {
            self.baseline(ends);
        }
        self.not_on_close(began, from)?;
        self.not_on_close(ends, to)?;
        same_window_at_point(began, window(from))?;
        same_window_at_point(ends, window(to))?;
        self.no_button_down()?;

        // The last look before the button goes down.
        let begins = || self.still_at(began, from).map_err(Stop::into_error);
        // And the one before it comes up. The program the drag began in may
        // show what is dragged in a window of its own.
        let there = self.windows().map_err(|e| Stop::from_error("input", e))?;
        let there: Vec<u64> = there.iter().map(|w| w.id).collect();
        let lands = || {
            self.on_a_monitor(to, None).map_err(Stop::into_error)?;
            let on = window(to);
            let own = mine != 0 && program(on) == mine;
            if held::may_land(on, began, ends, &there, own) {
                Ok(())
            } else {
                Err(Error::refused("another window came over its end"))
            }
        };
        let clear = || self.still_clear().map_err(Stop::into_error);
        let mouse = Button {
            sys: &*self.sys,
            button: *button,
        };
        let time = RealTime::new();
        let seq0 = self.timeline.seq();
        held::drag(&mouse, &way, &time, &clear, bounds, &begins, &lands).map_err(|cut| {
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
        masked: &mut bool,
        used: &mut Option<u64>,
        bounds: &dyn Bounds,
    ) -> Outcome {
        let missing = || Stop::refused(ErrorCode::Invalid, "the step names no element");
        if let Some(t) = &target {
            if let Some(why) = scene::close_refusal(step, &t.element, t.window, CLOSE_CHORD) {
                return Err(Stop::refused(ErrorCode::Refused, why));
            }
        }
        match step {
            Step::Invoke { .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "invoke",
                PatternOp::Invoke,
                false,
            ),
            Step::Set { text, .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "set",
                PatternOp::Set(text.clone()),
                *masked,
            ),
            Step::Toggle { to, .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "toggle",
                PatternOp::Toggle(*to),
                false,
            ),
            Step::Select { .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "select",
                PatternOp::Select,
                false,
            ),
            Step::Expand { open, .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "expand",
                PatternOp::Expand(*open),
                false,
            ),

            Step::Click {
                target: Target::Ref(_),
                button,
                count,
                with,
            } => {
                // Always the mouse, as a person would: a page can tell a
                // click from an accessibility action (which moves the
                // keyboard focus to the control). `invoke` and `select` are
                // the steps for a control's own action.
                let target = target.ok_or_else(missing)?;
                if !(1..=3).contains(count) {
                    return Err(Stop::refused(ErrorCode::Invalid, "count must be 1, 2 or 3"));
                }
                let with = click_modifiers(with)?;
                let _turn = self.clear_for_input()?;
                let (at, under) = self.aim(&target)?;
                self.baseline_after_focus(target.window, target.pid);
                self.mouse_allowed(
                    held::may_click(bounds, at, &with),
                    self.still_uncovered(&target, at, under),
                )?;
                let seq0 = self.timeline.seq();
                self.click(at, *button, *count, &with)?;
                Ok(self.input_ran(Some(target.window), seq0, false))
            }
            Step::Click {
                target: Target::Point { x, y },
                button,
                count,
                with,
            } => {
                if !(1..=3).contains(count) {
                    return Err(Stop::refused(ErrorCode::Invalid, "count must be 1, 2 or 3"));
                }
                let with = click_modifiers(with)?;
                // The click is meant for what is there now, not for what
                // comes there while the step waits.
                let window = self.window_at(*x, *y);
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                self.not_on_close(window, (*x, *y))?;
                self.mouse_allowed(
                    held::may_click(bounds, (*x, *y), &with),
                    self.still_at(window, (*x, *y)),
                )?;
                let seq0 = self.timeline.seq();
                self.click((*x, *y), *button, *count, &with)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Hover {
                target: Target::Ref(_),
            } => {
                let target = target.ok_or_else(missing)?;
                let _turn = self.clear_for_input()?;
                let (at, under) = self.aim(&target)?;
                self.baseline_after_focus(target.window, target.pid);
                let still = || self.still_uncovered(&target, at, under);
                self.hover_at(at, target.window, bounds, &still)
            }
            Step::Hover {
                target: Target::Point { x, y },
            } => {
                let window = self.window_at(*x, *y);
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                let still = || self.still_at(window, (*x, *y));
                self.hover_at((*x, *y), window, bounds, &still)
            }
            Step::Drag { .. } => self.drag(step, bounds),

            Step::Scroll {
                target: Target::Ref(_),
                dx,
                dy,
            } => {
                // macOS has no accessibility scroll action: the wheel turns
                // over the element.
                let target = target.ok_or_else(missing)?;
                let _turn = self.clear_for_input()?;
                let ((x, y), under) = self.aim(&target)?;
                self.baseline_after_focus(target.window, target.pid);
                self.mouse_allowed(
                    bounds.points(&[(x, y)]),
                    self.still_uncovered(&target, (x, y), under),
                )?;
                let seq0 = self.timeline.seq();
                self.send(&plan::scroll_plan(x, y, *dx, *dy))?;
                Ok(self.input_ran(Some(target.window), seq0, false))
            }
            Step::Scroll {
                target: Target::Point { x, y },
                dx,
                dy,
            } => {
                let window = self.window_at(*x, *y);
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                self.mouse_allowed(bounds.points(&[(*x, *y)]), self.still_at(window, (*x, *y)))?;
                let seq0 = self.timeline.seq();
                self.send(&plan::scroll_plan(*x, *y, *dx, *dy))?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Type {
                text,
                into: Some(_),
            } => {
                let target = target.ok_or_else(missing)?;
                let window = target.window;
                let _turn = self.clear_for_input()?;
                // Typing goes to whatever has focus, so the window must
                // really be in front before the first key, and no panel of
                // the app may have the keys.
                let there = |covered: &str| {
                    let front = self.in_front_for_text(window, target.pid);
                    front.map_err(|why| Stop::from_error("input", why.error(covered)))
                };
                self.front_when(window, |pid| self.in_front_for_text(window, pid).map(drop))?;
                self.sys
                    .set_focus(&target.handle)
                    .map_err(|e| Stop::from_error("input", e))?;
                let front = there("the element's window is not in front")?;
                self.baseline_after_focus(window, target.pid);
                self.still_allowed(
                    bounds.keyboard(),
                    there(CAME_TO_FRONT).and_then(|now| same_window_in_front(front, now)),
                )?;
                let seq0 = self.timeline.seq();
                self.type_text(text)?;
                Ok(self.input_ran(Some(window), seq0, *masked))
            }
            Step::Type { text, into: None } => {
                // The keys are meant for the window that has them now, not
                // for one that comes to the front while the step reads or
                // waits.
                let window = self.foreground();
                *masked = self.focus_is_password();
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                // The focus may have moved to a password field while the
                // engine waited for the person; read it again before the keys.
                *masked = mask_typed(*masked, self.focus_is_password());
                self.still_allowed(bounds.keyboard(), self.still_in_front(window))?;
                let seq0 = self.timeline.seq();
                self.type_text(text)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, *masked))
            }
            Step::Key { chord } => {
                // A chord that does not parse is refused before any waiting.
                let keys =
                    keycodes::parse_chord(chord).map_err(|e| Stop::from_error("input", e))?;
                let window = self.foreground();
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                // What a key does in a password field does not show.
                let blind = self.focus_is_password();
                self.still_allowed(bounds.keyboard(), self.still_in_front(window))?;
                let seq0 = self.timeline.seq();
                self.send(&plan::chord_plan(&keys))?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, blind))
            }
            Step::Hold { chord, ms } => {
                let refused = |e| Stop::from_error("input", e);
                let keys = keycodes::parse_chord(chord).map_err(refused)?;
                let time = held::hold_time(*ms).map_err(refused)?;
                let window = self.foreground();
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                let blind = self.focus_is_password();
                let seq0 = self.timeline.seq();
                let clear = || self.still_clear().map_err(Stop::into_error);
                let begins = || self.still_in_front(window).map_err(Stop::into_error);
                let board = Board::new(&*self.sys, &self.guard, &keys);
                let clock = RealTime::new();
                held::hold(&board, &keys, time, &clock, &clear, bounds, &begins).map_err(
                    |cut| {
                        let said = cut.of_hold(time);
                        Stop::from_cut(cut, said)
                    },
                )?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, blind))
            }

            Step::Focus { window } => {
                let info = self
                    .resolve(window)
                    .map_err(|e| Stop::from_error("input", e))?;
                // Taking the foreground interrupts a person as much as a key press does.
                let _turn = self.clear_for_input()?;
                *used = Some(info.id);
                self.baseline(info.id);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.front(info.id)?;
                Ok(self.input_ran(Some(info.id), seq0, false))
            }
            Step::Open { target } => {
                let what = open::classify(target).map_err(|e| Stop::from_error("shell", e))?;
                // Opening an app takes the keyboard focus from the person.
                let _turn = self.person_clear()?;
                let seq0 = self.timeline.seq();
                self.sys
                    .open(&what)
                    .map_err(|e| Stop::from_error("shell", e))?;
                // The route keeps the name the shared contract gives it; on
                // macOS it is the workspace, and no shell is involved.
                Ok(Ran {
                    route: "shell",
                    touched: None,
                    also: None,
                    seq0,
                    detail: String::new(),
                    settle: OPEN_SETTLE,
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
    /// variable can come back late; a sleep does not, so the last stretch
    /// is slept in slices.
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
    /// and once at the end so an effect is seen even when no notification
    /// fired. Returns the changes since the step began and whether the
    /// effect could have been observed at all.
    fn settle(&self, ran: &Ran) -> (Vec<Change>, bool) {
        let end = Instant::now();
        let deadline = end + ran.settle;
        let quiet = Duration::from_millis(self.cfg.settle_quiet_ms);
        // Window-level effects (a window opening) are always observable;
        // effects inside a window only when it can be read and has a tree.
        let mut observed = ran.touched.is_none();

        if let Some(window) = ran.touched {
            if let Ok(read) = self.force_read(window) {
                observed = read.has_tree;
            }
        } else {
            // Look at the window list now, so a window that already opened
            // is in the timeline before the quiet clock starts.
            let _ = self.windows();
        }
        let read_also = || {
            ran.also.is_none_or(|w| {
                self.window(w).is_none() || self.force_read(w).is_ok_and(|read| read.has_tree)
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
                // Ask for a look at the window list now instead of waiting
                // for the watcher's next turn.
                self.poke();
                self.timeline
                    .wait_newer(seen, (deadline - now).min(Duration::from_millis(100)));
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
        // This also looks at the window list one last time.
        match ran.touched.and_then(|window| self.window(window)) {
            Some(info) => {
                if let Ok(read) = self.refresh(&info) {
                    observed = read.has_tree;
                }
            }
            None => {
                // The step had no window of its own, or it closed: look at
                // the window in front when the engine already follows it.
                let front = self.foreground();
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
    use deskhawk_core::Query;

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
                    with: "cmd+shift".into(),
                },
                "click 10,20 right x2 with cmd+shift",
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
                    chord: "cmd+space".into(),
                    ms: 800,
                },
                "hold cmd+space 800ms",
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
                    chord: "cmd+s".into(),
                },
                "key cmd+s",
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
                    window: WindowSel::Id(0x2a0f),
                },
                "focus 0x2a0f",
            ),
            (
                Step::Focus {
                    window: WindowSel::Title("Save As".into()),
                },
                "focus \"Save As\"",
            ),
            (
                Step::Open {
                    target: "TextEdit".into(),
                },
                "open TextEdit",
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

    #[test]
    fn a_target_that_cannot_be_read_again_sends_nothing_and_keeps_the_read_error() {
        let rect = Rect::new(10, 20, 30, 40);
        assert_eq!(place_after_front("e3", Ok(rect)).ok(), Some(rect));
        for (e, code) in [
            (Error::stale("the element is gone"), ErrorCode::StaleRef),
            (Error::timeout("the app did not answer"), ErrorCode::Timeout),
        ] {
            let Err(stop) = place_after_front("e3", Err(e)) else {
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
            into: Some("e2".into()),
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
    fn interrupted_typing_fails_and_counts_what_went_out() {
        let untouched = typing_interrupted(
            Stop::refused(
                ErrorCode::Paused,
                "the person started using the mouse or keyboard",
            ),
            0,
            40,
        );
        assert_eq!(
            (untouched.effect, untouched.code, untouched.route),
            (Effect::Refused, ErrorCode::Paused, "none")
        );
        let part = typing_interrupted(
            Stop::refused(ErrorCode::Stopped, "stopped: the stop key was pressed"),
            16,
            40,
        );
        assert_eq!(
            (part.effect, part.code, part.route),
            (Effect::Failed, ErrorCode::Stopped, "input")
        );
        assert_eq!(
            part.detail,
            "stopped: the stop key was pressed; 16 of 40 characters had been typed"
        );
    }
}
