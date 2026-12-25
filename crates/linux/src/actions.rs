//! `act`: run steps in order. `invoke`, `set`, `toggle`, `select` and
//! `expand` use the element's accessibility action. `click`, `hover`,
//! `drag`, `type`, `key`, `hold` and `scroll` are real input, as from a
//! person; only a `scroll` on a ref uses the scroll bar where there is one.
//! Then the engine waits for the scene to settle and reports what changed.
//!
//! The same rules as the Windows backend's `actions.rs`. What differs is
//! where real input is possible: on X11 it goes out through XTEST; on
//! Wayland a step that needs it is refused as `Unsupported`, and the
//! accessibility routes (invoke, set, toggle, select, expand, scroll bar)
//! keep working. One left click on a ref takes such a route there.

mod menu;
mod window;

use std::sync::mpsc;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::gate::Gate;
use deskhawk_core::place::{fits_in_call, on_a_monitor};
use deskhawk_core::{
    Anywhere, Bounds, Change, ChangeKind, Effect, Element, Error, ErrorCode, MouseButton, Rect,
    Result, Step, StepResult, Target, WaitUntil, WindowSel, MAX_STEPS, MAX_TYPE_CHARS, MAX_WAIT_MS,
};
use deskhawk_scene::held::{self, Cut, Point, Way};
use deskhawk_scene::keys;
use deskhawk_scene::scene::RefState;
use deskhawk_scene::set::SetCheck;

use crate::engine::{lock, Engine, RefTarget};
use crate::system::{ElementOp, Unsent};
use crate::under::{self, Under, OWN_POPUP};
use crate::Key;

mod paste;
mod programs;

/// Said when a program that hears nothing during a press tells nothing after
/// one. With GTK 3.24.41 the first key in the dialog of such a button hung the
/// program for as long as it was watched, on X11 and on Wayland, and a click
/// that closed the dialog left it well (2026-12-24).
const HANGS_AT_A_KEY: &str = "the program tells nothing since then, as one made with GTK 2 or 3 does while a dialog of that control is open; a key pressed in the dialog can hang the program, so it is to be closed with the mouse";

/// An accessibility call gets this long. An invoke that opens a modal
/// dialog may not return until the dialog closes, so a call that runs out
/// of time is treated as done and left to the settle step.
const PATTERN_DEADLINE: Duration = Duration::from_millis(1000);
/// How long a press waits for a control that is disabled to be enabled. A
/// program often enables a button a moment after what the button depends
/// on was filled in: the Save button of a GTK 3 file chooser came on a
/// fraction of a second after the file name was set (seen 2026-12-24 with
/// Mousepad 0.6.1).
pub(crate) const ENABLE_WAIT: Duration = Duration::from_millis(1000);
/// How long a step waits for the person to stop using mouse and keyboard.
const GUARD_WAIT_MS: u64 = 3000;
/// `open` may need a while before a window shows.
const OPEN_SETTLE: Duration = Duration::from_secs(5);
/// How long a `hover` waits for something to show: a tooltip comes only
/// after the pointer has rested for a while.
const HOVER_WAIT: Duration = Duration::from_millis(1800);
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
    /// The app does what the step is for while it answers the request, and
    /// hears nothing else until that is done.
    held: bool,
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

    /// An error from an accessibility call or from the input layer: the
    /// engine declining is `Refused`, anything that was tried and went
    /// wrong is `Failed`. `Unsupported` is the engine declining too:
    /// nothing was sent.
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

    /// Input that did not go out to its end. Once some of it is out the step
    /// is not refused, which would say that it did not run.
    /// The code must not say so either, and `Refused` would.
    fn from_unsent(Unsent { mut why, partly }: Unsent) -> Stop {
        if !partly {
            return Stop::from_error("input", why);
        }
        if why.code == ErrorCode::Refused {
            why.code = ErrorCode::Os;
        }
        Stop::failed("input", why)
    }

    /// A drag or a hold that ended early. With nothing pressed it is
    /// refused like any other step; after that it is a failure, and `said`
    /// tells how far it got.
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

/// A short echo of a step that is safe to log. With `masked`, text that is
/// typed or set appears as its length only.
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

/// The place of a target as read again once its window is in front. When
/// that read fails nothing is sent: whatever is at the earlier place now is
/// not what the agent named. The step fails with the read's own code.
fn place_after_front(r: &str, reread: Result<Rect>) -> std::result::Result<Rect, Stop> {
    if let Err(e) = &reread {
        // Its app was asked and has no answer, so there is nothing to aim at.
        if e.code == ErrorCode::Refused {
            return Err(Stop::from_error("none", cannot_aim(r, e.clone())));
        }
    }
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

/// Why nothing is sent to an element, for the reply.
fn cannot_aim(r: &str, e: Error) -> Error {
    Error::new(e.code, format!("{r} cannot be aimed at: {}", e.message))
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

/// The modifiers of a click, when it has any.
fn click_modifiers(with: &str) -> std::result::Result<Vec<Key>, Stop> {
    if with.is_empty() {
        return Ok(Vec::new());
    }
    keys::parse_modifiers(with).map_err(|e| Stop::from_error("input", e))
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
            return steps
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
                })
                .collect();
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
                    detail: format!("stopped: {reason}"),
                    error: Some(ErrorCode::Stopped),
                    changes: Vec::new(),
                    ms: 0.0,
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
                }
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
        self.sys.focus_is_password().unwrap_or(true)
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
        let outcome = self.execute(step, target, &mut masked, bounds);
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
                if ran.held && ran.touched.is_some_and(|w| self.sys.is_silent(w)) {
                    let mut said = vec![result.detail.as_str(), HANGS_AT_A_KEY];
                    said.retain(|part| !part.is_empty());
                    result.detail = said.join("; ");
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
        if !self.exists(window) {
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
    /// the effect of the input that follows.
    fn baseline_after_focus(&self, window: u64) {
        if !self.exists(window) {
            return;
        }
        let _ = self.force_read(window);
        self.track(window);
    }

    /// A step that needs real input is refused, before anything else
    /// happens, in a session that has none.
    fn need_input(&self) -> std::result::Result<(), Stop> {
        if self.sys.caps().input {
            Ok(())
        } else {
            Err(Stop::refused(
                ErrorCode::Unsupported,
                self.sys.why_no_input(),
            ))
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
        if self.paused() {
            return Err(Stop::refused(
                ErrorCode::Paused,
                "the person started using the mouse or keyboard",
            ));
        }
        Ok(())
    }

    /// The last look before a control's own action. Nothing goes on after a
    /// stop, and scrolling waits for the person, so it asks about them too.
    fn may_still_act(&self, op: &ElementOp) -> std::result::Result<(), Stop> {
        match self.still_clear() {
            Err(stop) if stop.code == ErrorCode::Paused && !matches!(op, ElementOp::Scroll(..)) => {
                Ok(())
            }
            looked => looked,
        }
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

    /// Input sent to a point that is on no monitor would land at the nearest
    /// edge of one, on whatever is there.
    fn on_a_monitor(&self, at: Point, r: Option<&str>) -> std::result::Result<(), Stop> {
        self.sys
            .displays()
            .and_then(|list| on_a_monitor(&list, at, r))
            .map_err(|e| Stop::from_error("input", e))
    }

    /// Is the window at this point still the `checked` one, by a new list?
    fn still_at(&self, checked: u64, (x, y): Point) -> std::result::Result<(), Stop> {
        self.on_a_monitor((x, y), None)?;
        let _ = self.windows(Duration::ZERO);
        same_window_at_point(checked, self.window_at(x, y))
    }

    /// The same for the window in front, which gets the keys.
    fn still_in_front(&self, checked: u64) -> std::result::Result<(), Stop> {
        let _ = self.windows(Duration::ZERO);
        same_window_in_front(checked, self.foreground())
    }

    /// The same for a step that names no window. The one in front can be in
    /// no list, as a terminal is. Then the number that the window manager has
    /// for it tells it from another one like that.
    fn still_has_keys(&self, checked: u64, front: u32) -> std::result::Result<(), Stop> {
        self.still_in_front(checked)?;
        same_window_in_front(front.into(), self.sys.in_front().into())
    }

    /// Does the app say that this control is what is at the point, where it
    /// has to be asked? It can take a while to answer, so this comes before
    /// the look at the app limit.
    fn reaches(&self, t: &RefTarget, (x, y): Point) -> std::result::Result<(), Stop> {
        self.sys
            .reaches(t.window, &t.handle, x, y)
            .map_err(|e| Stop::from_error("input", cannot_aim(&t.element.r, e)))
    }

    /// The same for a control: nothing lies over it at this point.
    fn still_uncovered(&self, t: &RefTarget, at: Point) -> std::result::Result<(), Stop> {
        self.on_a_monitor(at, Some(&t.element.r))?;
        let _ = self.windows(Duration::ZERO);
        self.on_top(t, at)
    }

    /// Does a click at this point go to the window of this control, and to
    /// no menu or other popup of the program that lies over the control?
    ///
    /// Only a popup that is a window of its own is seen. One that the program
    /// draws inside its own window still gets the click. GTK 3 is known to do
    /// that with popovers; it was not tried here.
    fn on_top(&self, t: &RefTarget, (x, y): Point) -> std::result::Result<(), Stop> {
        let r = &t.element.r;
        match self.under(x, y) {
            Ok(Under::Listed(window)) if window == t.window => Ok(()),
            // It is counted for the window of the program that lies below it
            // there, which need not be the one of the control.
            Ok(Under::Popup { of, place }) if self.one_program(of, t.window) => {
                if self.is_shown_by(r, place) {
                    return Ok(());
                }
                let why = Error::refused(OWN_POPUP);
                Err(Stop::from_error("input", cannot_aim(r, why)))
            }
            _ => Err(Stop::refused(
                ErrorCode::Refused,
                format!("another window covers {r}"),
            )),
        }
    }

    /// Are these two windows of one program?
    fn one_program(&self, a: u64, b: u64) -> bool {
        let program = |id| self.window_info(id).map(|w| w.pid).filter(|pid| *pid != 0);
        a == b || program(a).is_some_and(|pid| program(b) == Some(pid))
    }

    /// Is the element of this ref in the popup at this place, by the last
    /// read of its window?
    fn is_shown_by(&self, r: &str, popup: Rect) -> bool {
        let scene = lock(&self.scene);
        let RefState::Live { window, number } = scene.refs.lookup(r) else {
            return false;
        };
        let model = scene.models.get(&window);
        model.is_some_and(|model| {
            let at = model.index.get(&number);
            at.is_some_and(|at| under::shows(popup, &model.elements, *at))
        })
    }

    /// Is what is at this end of a drag still the window `own`, where the end
    /// is a point, or still the control?
    fn still_in(&self, end: &End, own: u64, at: Point) -> std::result::Result<(), Stop> {
        match end {
            End::Point(..) => same_window_at_point(own, self.window_at(at.0, at.1)),
            End::Control(t) => self.on_top(t, at),
        }
    }

    /// A button that is down before we press one is the person's, even when
    /// they hold it still: a move would pull along what they drag, a click
    /// drop it.
    fn no_button_down(&self) -> std::result::Result<(), Stop> {
        match self.sys.button_down() {
            Ok(false) => Ok(()),
            Ok(true) => Err(Stop::refused(
                ErrorCode::Refused,
                "a mouse button is already down",
            )),
            Err(e) => Err(Stop::from_error("input", e)),
        }
    }

    /// Wait for the person to stop using mouse and keyboard, then for the
    /// turn to send input, which the step keeps until its input is out. The
    /// second wait can be long too, so person and stop are asked about again.
    fn clear_for_input(&self) -> std::result::Result<MutexGuard<'_, ()>, Stop> {
        self.hub.guard.wait_clear(GUARD_WAIT_MS).map_err(|e| {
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

    fn front(&self, window: u64) -> std::result::Result<(), Stop> {
        self.front_once(window, &|| self.still_clear().map_err(Stop::into_error))
    }

    /// The same when `now` allows it. Looking for the window takes its time,
    /// so that is asked last.
    fn front_once(
        &self,
        window: u64,
        now: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Stop> {
        let failed = |e: Error| Stop::from_error("input", e);
        if !self.exists(window) {
            return Err(failed(Error::not_found("the window closed")));
        }
        now().map_err(failed)?;
        self.sys.activate(window).map_err(failed)
    }

    fn window_appeared_since(&self, seq0: u64) -> bool {
        self.timeline.changes_since(seq0).0.iter().any(|c| {
            matches!(
                c.kind,
                ChangeKind::WindowOpened { .. } | ChangeKind::WindowFocused { .. }
            )
        })
    }

    /// Run an accessibility call under its deadline, on a thread of its
    /// own so a call the app holds on to cannot hold the caller. `Ok(true)`
    /// means the call was still running when the engine stopped waiting.
    fn pattern(&self, target: &RefTarget, op: ElementOp, seq0: u64) -> Result<bool> {
        let sys = Arc::clone(&self.sys);
        let handle = target.handle.clone();
        // This call is as good as out once its thread runs.
        let gate = Gate::default();
        gate.pass();
        self.aside(&gate, seq0, &|| {}, move || sys.element_op(&handle, &op))
    }

    /// The same for any call that goes through `gate` right before it asks
    /// the app to do something. One that has not got that far when the
    /// engine stops waiting is called off, and that is a `Timeout`. While it
    /// waits it does what `meanwhile` says, again and again.
    fn aside(
        &self,
        gate: &Gate,
        seq0: u64,
        meanwhile: &dyn Fn(),
        call: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Result<bool> {
        let (tx, rx) = mpsc::sync_channel::<Result<()>>(1);
        std::thread::Builder::new()
            .name("deskhawk-action".into())
            .spawn(move || {
                let _ = tx.send(call());
            })
            .map_err(|e| Error::os(format!("cannot start an action thread: {e}")))?;
        let started = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(15)) {
                Ok(done) => return done.map(|_| false),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Error::os("the action ended before it answered"))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            meanwhile();
            let waited = started.elapsed();
            if waited >= PATTERN_DEADLINE {
                if gate.shut() {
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

    fn pattern_step(
        &self,
        step: &Step,
        target: RefTarget,
        action: &str,
        op: ElementOp,
        blind: bool,
        bounds: &dyn Bounds,
    ) -> Outcome {
        if !has_action(&target, action) {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no {action} action", target.element.r),
            ));
        }
        self.baseline(target.window);
        let target = match op {
            ElementOp::Invoke => self.once_enabled(target)?,
            _ => target,
        };
        let set = match &op {
            ElementOp::Set(text) => {
                let before = self.value_of(&target.element.r);
                Some(SetCheck::new(&target.element, text, before))
            }
            _ => None,
        };
        let presses = matches!(op, ElementOp::Invoke | ElementOp::Toggle(_));
        let held = presses && self.sys.pressed_by_key(&target.handle).unwrap_or(false);
        // The app limit was asked before the engine got the step. It can be
        // narrower since: a wait and the reads above take their time.
        bounds.step(step).map_err(|e| Stop::from_error("none", e))?;
        self.may_still_act(&op)?;
        let seq0 = self.timeline.seq();
        let started = Instant::now();
        match self.pattern(&target, op, seq0) {
            Ok(still_running) => Ok(Ran {
                route: "pattern",
                touched: Some(target.window),
                also: None,
                seq0,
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
                held,
            }),
            // An app that did not answer in time is like one that is still
            // running the call: the settle step looks for the effect.
            Err(e) if e.code == ErrorCode::Timeout => Ok(Ran {
                route: "pattern",
                touched: Some(target.window),
                also: None,
                seq0,
                detail: "the app did not answer the call in time (a dialog may be open)"
                    .to_string(),
                settle: Duration::from_millis(self.cfg.settle_deadline_ms),
                await_window: false,
                blind: true,
                set,
                held,
            }),
            Err(e) => Err(Stop::from_error("pattern", e)),
        }
    }

    /// Read a window again and again while this holds, for up to
    /// [`ENABLE_WAIT`] and no longer than until a stop.
    fn read_while(&self, window: u64, holds: impl Fn() -> bool) {
        const LOOK_EVERY: Duration = Duration::from_millis(50);
        let until = Instant::now() + ENABLE_WAIT;
        while holds() && Instant::now() < until && self.stopped().is_none() {
            let seen = self.timeline.seq();
            self.wait_for_news(seen, (Instant::now() + LOOK_EVERY).min(until));
            let _ = self.force_read(window);
        }
    }

    /// Give a control that the last read found disabled up to
    /// [`ENABLE_WAIT`] to be enabled, reading its window again and again.
    /// One that stays disabled is still pressed: some programs do what a
    /// control is for although they show it as disabled.
    ///
    /// This comes before the last looks at what may be pressed, at the app
    /// limit and at the stop, because the window can change meanwhile. The
    /// agent named the control as it was before the wait, so one that has
    /// another name, role or place in its window by then, or that is gone, is
    /// not pressed.
    fn once_enabled(&self, target: RefTarget) -> std::result::Result<RefTarget, Stop> {
        let r = &target.element.r;
        let disabled = || self.in_model(r, |e| !e.enabled).unwrap_or(false);
        if !disabled() {
            return Ok(target);
        }
        let place = self.place_in_window(r);
        self.read_while(target.window, disabled);
        let now = self.resolve_ref(r).map_err(Stop::lost)?;
        let looks = |t: &RefTarget| (t.element.role.clone(), t.element.name.clone());
        if looks(&now) != looks(&target) || self.place_in_window(r) != place {
            return Err(Stop::refused(
                ErrorCode::StaleRef,
                format!("{r} changed while the step waited for it to be enabled; look again before another try"),
            ));
        }
        Ok(now)
    }

    /// Where the last read of its window found the element of a ref, from the
    /// corner of the window: one that moves as a whole moves nothing in it.
    fn place_in_window(&self, r: &str) -> Option<Rect> {
        let window = self.resolve_ref(r).ok()?.window;
        let corner = {
            let scene = lock(&self.scene);
            scene.models.get(&window)?.elements.first()?.rect
        };
        self.in_model(r, |e| Rect {
            x: e.rect.x.saturating_sub(corner.x),
            y: e.rect.y.saturating_sub(corner.y),
            ..e.rect
        })
    }

    /// Before Enter goes to a window whose default button is disabled, give
    /// that button up to [`ENABLE_WAIT`] to be enabled. Enter does nothing
    /// before that in a dialog that fills in what was typed a moment later,
    /// as the file chooser of GTK 3 does (seen on 2026-12-24). The last looks
    /// at the app limit, the window, the person and the stop come after this.
    fn once_enter_counts(&self, window: u64) {
        let off = || {
            let scene = lock(&self.scene);
            scene.models.get(&window).is_some_and(|m| m.default_off)
        };
        self.read_while(window, || off() && !self.paused());
    }

    /// The centre of an element, after scrolling it into view and bringing
    /// its window to the front. Refuses when there is nothing to aim at or
    /// another window covers the point.
    fn aim(&self, target: &RefTarget) -> std::result::Result<(i32, i32), Stop> {
        let _ = self.sys.element_op(&target.handle, &ElementOp::IntoView);
        self.front(target.window)?;
        let rect = place_after_front(
            &target.element.r,
            self.sys.element_rect(target.window, &target.handle),
        )?;
        if rect.is_empty() {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no rectangle on screen", target.element.r),
            ));
        }
        let at = rect.center();
        self.reaches(target, at)?;
        let free = self.still_uncovered(target, at);
        if free.is_err() && target.element.rect.is_empty() {
            // An item of an open list that did not show had no place when the
            // window was last read, so it did not count as in that popup.
            let _ = self.force_read(target.window);
            self.still_uncovered(target, at)?;
        } else {
            free?;
        }
        Ok(at)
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
            held: false,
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
        let beside = held::beside(at, |(x, y)| self.window_at(x, y) == window);
        self.mouse_allowed(bounds.points(&[beside, at]), still())?;
        let seq0 = self.timeline.seq();
        self.sys.hover(at, beside).map_err(Stop::from_unsent)?;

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

    /// Find one end of a drag.
    fn find_end(&self, target: &Target) -> std::result::Result<End, Stop> {
        match target {
            Target::Point { x, y } => Ok(End::Point(*x, *y)),
            Target::Ref(r) => self
                .resolve_ref(r)
                .map(|t| End::Control(Box::new(t)))
                .map_err(Stop::lost),
        }
    }

    /// Where an end is, scrolled into view and with its window in front.
    fn aim_end(&self, end: &End) -> std::result::Result<Point, Stop> {
        match end {
            End::Control(t) => self.aim(t),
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
                    let read = self.sys.element_rect(t.window, &t.handle);
                    let rect = place_after_front(&t.element.r, read)?;
                    let (x, y) = rect.center();
                    if rect.is_empty() || self.on_top(t, (x, y)).is_err() {
                        break;
                    }
                    (x, y)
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
        self.need_input()?;
        let start = self.find_end(from)?;
        let end = self.find_end(to)?;

        let window = |p: Point| self.window_at(p.0, p.1);
        // A point is what the agent saw there: neither the wait nor bringing
        // the other end to the front must put another window on it.
        let own = [&start, &end].map(|end| match end {
            End::Point(x, y) => window((*x, *y)),
            End::Control(t) => t.window,
        });
        let _turn = self.clear_for_input()?;
        let (from, to) = self.aim_both(&start, &end)?;
        let way = Way::new(from, via, to).map_err(|e| Stop::from_error("input", e))?;
        for at in via.iter().chain([&from, &to]) {
            self.on_a_monitor(*at, None)?;
        }

        // Aiming takes a while, and in that time a window can come over a
        // control that was free.
        self.still_in(&start, own[0], from)?;
        self.still_in(&end, own[1], to)?;
        let [began, ends] = own;
        self.baseline_after_focus(began);
        if ends != began {
            self.baseline(ends);
        }
        self.no_button_down()?;

        // The last looks, each at a new list of the windows. The program
        // the drag began in may show what is dragged in a window of its own.
        let there = self
            .windows(Duration::ZERO)
            .map_err(|e| Stop::from_error("input", e))?;
        self.still_in(&start, began, from)?;
        self.still_in(&end, ends, to)?;
        let begins = || {
            let still = match &start {
                End::Point(..) => self.still_at(began, from),
                End::Control(t) => self.still_uncovered(t, from),
            };
            still.map_err(Stop::into_error)
        };
        let there: Vec<u64> = there.iter().map(|w| w.id).collect();
        let program = |window: u64| self.window_info(window).map_or(0, |w| w.pid);
        let mine = program(began);
        let lands = || {
            self.on_a_monitor(to, None).map_err(Stop::into_error)?;
            let _ = self.windows(Duration::ZERO);
            let on = window(to);
            let own = mine != 0 && program(on) == mine;
            // A control in a popup that lies over another window.
            let control = || matches!(&end, End::Control(t) if self.on_top(t, to).is_ok());
            if held::may_land(on, began, ends, &there, own) || control() {
                Ok(())
            } else {
                Err(Error::refused("another window came over its end"))
            }
        };
        let clear = || self.still_clear().map_err(Stop::into_error);
        let seq0 = self.timeline.seq();
        self.sys
            .drag(&way, *button, &clear, bounds, &begins, &lands)
            .map_err(|cut| {
                let said = cut.of_drag(&way);
                Stop::from_cut(cut, said)
            })?;
        Ok(Ran {
            also: (began != ends && began != 0).then_some(began),
            ..self.input_ran((ends != 0).then_some(ends), seq0, !self.exists(began))
        })
    }

    fn execute(
        &self,
        step: &Step,
        target: Option<RefTarget>,
        masked: &mut bool,
        bounds: &dyn Bounds,
    ) -> Outcome {
        let missing = || Stop::refused(ErrorCode::Invalid, "the step names no element");
        let input_error = |e: Error| Stop::from_error("input", e);
        match step {
            Step::Invoke { .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "invoke",
                ElementOp::Invoke,
                false,
                bounds,
            ),
            Step::Set { text, .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "set",
                ElementOp::Set(text.clone()),
                *masked,
                bounds,
            ),
            Step::Toggle { to, .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "toggle",
                ElementOp::Toggle(*to),
                false,
                bounds,
            ),
            Step::Select { .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "select",
                ElementOp::Select,
                false,
                bounds,
            ),
            Step::Expand { open, .. } => self.pattern_step(
                step,
                target.ok_or_else(missing)?,
                "expand",
                ElementOp::Expand(*open),
                false,
                bounds,
            ),

            Step::Click {
                target: Target::Ref(r),
                button,
                count,
                with,
            } => {
                // The mouse, as a person would: a page can tell a click from
                // an accessibility action (which moves the keyboard focus to
                // the control). `invoke` and `select` are the steps for a
                // control's own action.
                let target = target.ok_or_else(missing)?;
                let plain = *button == MouseButton::Left && *count == 1 && with.is_empty();
                if plain && self.need_input().is_err() {
                    // No mouse to use (Wayland), so the own action stands in
                    // for one click. Select comes before invoke, which is
                    // what a double click does: it would open a file in a
                    // file list. The bounds are asked about what is done.
                    if has_action(&target, "select") {
                        return self.pattern_step(
                            &Step::Select { target: r.clone() },
                            target,
                            "select",
                            ElementOp::Select,
                            false,
                            bounds,
                        );
                    }
                    // Nor does it stand in for a cell that cannot be selected,
                    // as those of a GTK 3 list: a click only chooses its row.
                    if has_action(&target, "invoke") && target.element.role != "dataitem" {
                        return self.pattern_step(
                            &Step::Invoke { target: r.clone() },
                            target,
                            "invoke",
                            ElementOp::Invoke,
                            false,
                            bounds,
                        );
                    }
                }
                if !(1..=3).contains(count) {
                    return Err(Stop::refused(ErrorCode::Invalid, "count must be 1, 2 or 3"));
                }
                let with = click_modifiers(with)?;
                self.need_input()?;
                let _turn = self.clear_for_input()?;
                let at = self.aim(&target)?;
                let window = target.window;
                self.baseline_after_focus(window);
                self.reaches(&target, at)?;
                self.mouse_allowed(
                    held::may_click(bounds, at, &with),
                    self.still_uncovered(&target, at),
                )?;
                let seq0 = self.timeline.seq();
                self.sys
                    .click(at, *button, *count, &with)
                    .map_err(Stop::from_unsent)?;
                Ok(self.input_ran(Some(window), seq0, false))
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
                self.need_input()?;
                // The click is meant for what is there now, not for what
                // comes there while the step waits.
                let window = self.window_at(*x, *y);
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                self.mouse_allowed(
                    held::may_click(bounds, (*x, *y), &with),
                    self.still_at(window, (*x, *y)),
                )?;
                let seq0 = self.timeline.seq();
                self.sys
                    .click((*x, *y), *button, *count, &with)
                    .map_err(Stop::from_unsent)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Hover {
                target: Target::Ref(_),
            } => {
                let target = target.ok_or_else(missing)?;
                self.need_input()?;
                let _turn = self.clear_for_input()?;
                let at = self.aim(&target)?;
                self.baseline_after_focus(target.window);
                self.reaches(&target, at)?;
                let still = || self.still_uncovered(&target, at);
                self.hover_at(at, target.window, bounds, &still)
            }
            Step::Hover {
                target: Target::Point { x, y },
            } => {
                self.need_input()?;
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
                let target = target.ok_or_else(missing)?;
                // The control's own scrolling needs no mouse, but it waits for
                // the person as the wheel does: they can be reading there.
                let own = has_action(&target, "scroll");
                if !own {
                    self.need_input()?;
                }
                let _turn = self.clear_for_input()?;
                if own {
                    return self.pattern_step(
                        step,
                        target,
                        "scroll",
                        ElementOp::Scroll(*dx, *dy),
                        false,
                        bounds,
                    );
                }
                let (x, y) = self.aim(&target)?;
                let window = target.window;
                self.baseline_after_focus(window);
                self.reaches(&target, (x, y))?;
                self.mouse_allowed(
                    bounds.points(&[(x, y)]),
                    self.still_uncovered(&target, (x, y)),
                )?;
                let seq0 = self.timeline.seq();
                self.sys.scroll(x, y, *dx, *dy).map_err(Stop::from_unsent)?;
                Ok(self.input_ran(Some(window), seq0, false))
            }
            Step::Scroll {
                target: Target::Point { x, y },
                dx,
                dy,
            } => {
                self.need_input()?;
                let window = self.window_at(*x, *y);
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                self.mouse_allowed(bounds.points(&[(*x, *y)]), self.still_at(window, (*x, *y)))?;
                let seq0 = self.timeline.seq();
                self.sys
                    .scroll(*x, *y, *dx, *dy)
                    .map_err(Stop::from_unsent)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Type {
                text,
                into: Some(_),
            } => {
                let target = target.ok_or_else(missing)?;
                let window = target.window;
                self.need_input()?;
                let _turn = self.clear_for_input()?;
                self.front(window)?;
                self.sys
                    .element_op(&target.handle, &ElementOp::Focus)
                    .map_err(input_error)?;
                // Typing goes to whatever has focus, so the window must
                // really be in front before the first key.
                if self.foreground() != window {
                    return Err(Stop::refused(
                        ErrorCode::Refused,
                        "the element's window is not in front",
                    ));
                }
                self.baseline_after_focus(window);
                self.still_allowed(bounds.keyboard(), self.still_in_front(window))?;
                let seq0 = self.timeline.seq();
                self.sys.type_text(text).map_err(Stop::from_unsent)?;
                Ok(self.input_ran(Some(window), seq0, *masked))
            }
            Step::Type { text, into: None } => {
                // The keys are meant for the window that has them now, not
                // for one that comes to the front while the step reads or
                // waits.
                let window = self.foreground();
                let front = self.sys.in_front();
                *masked = self.focus_is_password();
                self.need_input()?;
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                // The focus may have moved to a password field while the
                // engine waited for the person; read it again before the keys.
                *masked = mask_typed(*masked, self.focus_is_password());
                self.still_allowed(bounds.keyboard(), self.still_has_keys(window, front))?;
                let seq0 = self.timeline.seq();
                self.sys.type_text(text).map_err(Stop::from_unsent)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, *masked))
            }
            Step::Key { chord } => {
                // A chord that does not parse is refused before any waiting.
                let parsed = keys::parse_chord(chord).map_err(input_error)?;
                self.need_input()?;
                let window = self.foreground();
                let front = self.sys.in_front();
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                if matches!(parsed[..], [key] if key.vk == keys::VK_RETURN) {
                    self.once_enter_counts(window);
                }
                // What a key does in a password field does not show.
                let blind = self.focus_is_password();
                self.still_allowed(bounds.keyboard(), self.still_has_keys(window, front))?;
                let seq0 = self.timeline.seq();
                self.sys.press(&parsed).map_err(Stop::from_unsent)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, blind))
            }
            Step::Hold { chord, ms } => {
                let keys = keys::parse_chord(chord).map_err(input_error)?;
                let time = held::hold_time(*ms).map_err(input_error)?;
                self.need_input()?;
                let window = self.foreground();
                let front = self.sys.in_front();
                let _turn = self.clear_for_input()?;
                self.baseline(window);
                let blind = self.focus_is_password();
                let seq0 = self.timeline.seq();
                let clear = || self.still_clear().map_err(Stop::into_error);
                let begins = || {
                    let still = self.still_has_keys(window, front);
                    still.map_err(Stop::into_error)
                };
                self.sys
                    .hold(&keys, time, &clear, bounds, &begins)
                    .map_err(|cut| {
                        let said = cut.of_hold(time);
                        Stop::from_cut(cut, said)
                    })?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, blind))
            }

            Step::Focus { window } => {
                let info = self.resolve(window).map_err(input_error)?;
                // Taking the foreground interrupts a person as much as a key press does.
                let _turn = self.clear_for_input()?;
                self.baseline(info.id);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.front(info.id)?;
                Ok(self.input_ran(Some(info.id), seq0, false))
            }
            Step::Open { target } => {
                // A target the rules refuse is refused before anything waits
                // for the person or reaches the system.
                crate::session::clean_target(target).map_err(|e| Stop::from_error("shell", e))?;
                // Opening a program takes the keyboard focus from the person.
                let _turn = self.clear_for_input()?;
                let seq0 = self.timeline.seq();
                self.sys
                    .open(target)
                    .map_err(|e| Stop::from_error("shell", e))?;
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
                    held: false,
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
    /// clock reaches `at`, whichever is first. The last stretch is slept in
    /// slices, because a timed wait on a condition variable can come back
    /// late.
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
        let quiet = Duration::from_millis(self.cfg.settle_quiet_ms);
        // Window-level effects (a window opening) are always observable;
        // effects inside a window only when it can be read and has a tree.
        let mut observed = ran.touched.is_none();

        if let Some(window) = ran.touched {
            if let Ok(read) = self.force_read(window) {
                observed = read.has_tree;
            }
        }
        let read_also = || {
            ran.also.is_none_or(|w| {
                !self.exists(w) || self.force_read(w).is_ok_and(|read| read.has_tree)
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
                if self
                    .timeline
                    .wait_newer(seen, (deadline - now).min(Duration::from_millis(250)))
                    == seen
                {
                    // No event said so: list the windows, in case one opened quietly.
                    let _ = self.windows(Duration::from_millis(200));
                }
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
        // The window list first, so a window the step opened or closed is
        // in the timeline before the verdict.
        let _ = self.windows(Duration::ZERO);
        match ran.touched {
            Some(window) if self.exists(window) => {
                if let Ok(read) = self.force_read(window) {
                    observed = read.has_tree;
                }
            }
            _ => {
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
}
