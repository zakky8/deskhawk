//! `act`: run steps in order. `invoke`, `set`, `toggle`, `select` and
//! `expand` use the element's accessibility action. `click`, `type`, `key`
//! and `scroll` are real input, as from a person; only a `scroll` on a ref
//! uses the scroll bar where there is one. Then the engine waits for the
//! scene to settle and reports what changed.
//!
//! The same rules as the Windows backend's `actions.rs`. What differs is
//! where real input is possible: on X11 it goes out through XTEST; on
//! Wayland a step that needs it is refused as `Unsupported`, and the
//! accessibility routes (invoke, set, toggle, select, expand, scroll bar)
//! keep working. One left click on a ref takes such a route there.

use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::{
    Change, ChangeKind, Effect, Element, Error, ErrorCode, MouseButton, Rect, Result, Step,
    StepResult, Target, WaitUntil, WindowSel, MAX_STEPS, MAX_TYPE_CHARS, MAX_WAIT_MS,
};
use deskhawk_scene::keys;
use deskhawk_scene::scene::RefState;
use deskhawk_scene::set::SetCheck;

use crate::engine::{lock, Engine, RefTarget};
use crate::system::ElementOp;

/// An accessibility call gets this long. An invoke that opens a modal
/// dialog may not return until the dialog closes, so a call that runs out
/// of time is treated as done and left to the settle step.
const PATTERN_DEADLINE: Duration = Duration::from_millis(1000);
/// How long a step waits for the person to stop using mouse and keyboard.
const GUARD_WAIT_MS: u64 = 3000;
/// `open` may need a while before a window shows.
const OPEN_SETTLE: Duration = Duration::from_secs(5);
/// Longest text shown in a step echo.
const ECHO_TEXT: usize = 60;

/// A step that ran and now needs to settle.
struct Ran {
    route: &'static str,
    /// The window the step touched, when there is one.
    touched: Option<u64>,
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

    /// An error from an accessibility call or from the input layer: the
    /// engine declining is `Refused`, anything that was tried and went
    /// wrong is `Failed`. `Unsupported` is the engine declining too:
    /// nothing was sent.
    fn from_error(route: &'static str, e: Error) -> Stop {
        match e.code {
            ErrorCode::Refused
            | ErrorCode::Invalid
            | ErrorCode::NoAccess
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
            s
        }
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
    }
}

/// The ref a step names, when it names one.
fn step_ref(step: &Step) -> Option<&str> {
    match step {
        Step::Click {
            target: Target::Ref(r),
            ..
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

// ------------------------------------------------------------------ engine

impl Engine {
    pub fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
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
            } else {
                self.run_step(index, step)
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

    fn run_step(&self, index: usize, step: &Step) -> StepResult {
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
                        result.detail = format!("the condition was not met within {total} ms");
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
                    result.step = echo(step, self.mask_without_asking(step));
                    result.effect = if e.code == ErrorCode::Invalid {
                        Effect::Refused
                    } else {
                        Effect::Failed
                    };
                    result.error = Some(e.code);
                    result.detail = e.message;
                    return result;
                }
            },
            None => None,
        };
        let mut masked = match step {
            Step::Set { .. } | Step::Type { into: Some(_), .. } => {
                target.as_ref().is_none_or(|t| t.element.password)
            }
            Step::Type { into: None, .. } => self.focus_is_password(),
            _ => false,
        };
        // Typing with no target field reads the focus again just before the
        // keys go out and may set `masked`, so the echo is built afterwards.
        let outcome = self.execute(step, target, &mut masked);
        result.step = echo(step, masked);

        match outcome {
            Err(stop) => {
                result.effect = stop.effect;
                result.error = Some(stop.code);
                result.detail = stop.detail;
                result.route = stop.route.to_string();
            }
            Ok(ran) => {
                let (changes, observed) = self.settle(&ran);
                let relevant = changes.iter().any(|c| concerns(ran.touched, c));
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
                        set.judge(now.as_deref(), relevant, &result.detail, |v| {
                            shown(v, false)
                        });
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

    /// Wait for the person to stop using mouse and keyboard.
    fn clear_for_input(&self) -> std::result::Result<(), Stop> {
        self.hub.guard.wait_clear(GUARD_WAIT_MS).map_err(|e| {
            let code = if e.code == ErrorCode::Stopped {
                ErrorCode::Stopped
            } else {
                ErrorCode::Paused
            };
            Stop::refused(code, e.message)
        })
    }

    fn front(&self, window: u64) -> std::result::Result<(), Stop> {
        if !self.exists(window) {
            return Err(Stop::from_error(
                "input",
                Error::not_found("the window closed"),
            ));
        }
        self.sys
            .activate(window)
            .map_err(|e| Stop::from_error("input", e))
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
        let (tx, rx) = mpsc::sync_channel::<Result<()>>(1);
        let sys = Arc::clone(&self.sys);
        let handle = target.handle.clone();
        std::thread::Builder::new()
            .name("deskhawk-action".into())
            .spawn(move || {
                let _ = tx.send(sys.element_op(&handle, &op));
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
            let waited = started.elapsed();
            if waited >= PATTERN_DEADLINE {
                return Ok(true);
            }
            // Once a window has appeared, the call is most likely held up
            // by a modal dialog it opened; waiting longer gains nothing.
            if waited >= Duration::from_millis(150) && self.window_appeared_since(seq0) {
                return Ok(true);
            }
        }
    }

    fn pattern_step(&self, target: RefTarget, action: &str, op: ElementOp, blind: bool) -> Outcome {
        if !has_action(&target, action) {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no {action} action", target.element.r),
            ));
        }
        self.baseline(target.window);
        let set = match &op {
            ElementOp::Set(text) => {
                let before = self.value_of(&target.element.r);
                Some(SetCheck::new(&target.element, text, before))
            }
            _ => None,
        };
        let seq0 = self.timeline.seq();
        let started = Instant::now();
        match self.pattern(&target, op, seq0) {
            Ok(still_running) => Ok(Ran {
                route: "pattern",
                touched: Some(target.window),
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
            }),
            // An app that did not answer in time is like one that is still
            // running the call: the settle step looks for the effect.
            Err(e) if e.code == ErrorCode::Timeout => Ok(Ran {
                route: "pattern",
                touched: Some(target.window),
                seq0,
                detail: "the app did not answer the call in time (a dialog may be open)"
                    .to_string(),
                settle: Duration::from_millis(self.cfg.settle_deadline_ms),
                await_window: false,
                blind: true,
                set,
            }),
            Err(e) => Err(Stop::from_error("pattern", e)),
        }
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
        let (x, y) = rect.center();
        if self.window_at(x, y) != target.window {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("another window covers {}", target.element.r),
            ));
        }
        Ok((x, y))
    }

    fn input_ran(&self, touched: Option<u64>, seq0: u64, blind: bool) -> Ran {
        Ran {
            route: "input",
            touched,
            seq0,
            detail: String::new(),
            settle: Duration::from_millis(self.cfg.settle_deadline_ms),
            await_window: false,
            blind,
            set: None,
        }
    }

    fn execute(&self, step: &Step, target: Option<RefTarget>, masked: &mut bool) -> Outcome {
        let missing = || Stop::refused(ErrorCode::Invalid, "the step names no element");
        let input_error = |e: Error| Stop::from_error("input", e);
        match step {
            Step::Invoke { .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "invoke",
                ElementOp::Invoke,
                false,
            ),
            Step::Set { text, .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "set",
                ElementOp::Set(text.clone()),
                *masked,
            ),
            Step::Toggle { to, .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "toggle",
                ElementOp::Toggle(*to),
                false,
            ),
            Step::Select { .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "select",
                ElementOp::Select,
                false,
            ),
            Step::Expand { open, .. } => self.pattern_step(
                target.ok_or_else(missing)?,
                "expand",
                ElementOp::Expand(*open),
                false,
            ),

            Step::Click {
                target: Target::Ref(_),
                button,
                count,
            } => {
                // The mouse, as a person would: a page can tell a click from
                // an accessibility action (which moves the keyboard focus to
                // the control). `invoke` and `select` are the steps for a
                // control's own action.
                let target = target.ok_or_else(missing)?;
                if self.need_input().is_err() && *button == MouseButton::Left && *count == 1 {
                    // No mouse to use (Wayland), so the own action stands in
                    // for one click. Select comes before invoke, which is
                    // what a double click does: it would open a file in a
                    // file list.
                    if has_action(&target, "select") {
                        return self.pattern_step(target, "select", ElementOp::Select, false);
                    }
                    if has_action(&target, "invoke") {
                        return self.pattern_step(target, "invoke", ElementOp::Invoke, false);
                    }
                }
                if !(1..=3).contains(count) {
                    return Err(Stop::refused(ErrorCode::Invalid, "count must be 1, 2 or 3"));
                }
                self.need_input()?;
                self.clear_for_input()?;
                let (x, y) = self.aim(&target)?;
                let window = target.window;
                self.baseline_after_focus(window);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.sys.click(x, y, *button, *count).map_err(input_error)?;
                Ok(self.input_ran(Some(window), seq0, false))
            }
            Step::Click {
                target: Target::Point { x, y },
                button,
                count,
            } => {
                if !(1..=3).contains(count) {
                    return Err(Stop::refused(ErrorCode::Invalid, "count must be 1, 2 or 3"));
                }
                self.need_input()?;
                self.clear_for_input()?;
                let window = self.window_at(*x, *y);
                self.baseline(window);
                self.still_clear()?;
                same_window_at_point(window, self.window_at(*x, *y))?;
                let seq0 = self.timeline.seq();
                self.sys
                    .click(*x, *y, *button, *count)
                    .map_err(input_error)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Scroll {
                target: Target::Ref(_),
                dx,
                dy,
            } => {
                let target = target.ok_or_else(missing)?;
                if has_action(&target, "scroll") {
                    return self.pattern_step(target, "scroll", ElementOp::Scroll(*dx, *dy), false);
                }
                self.need_input()?;
                self.clear_for_input()?;
                let (x, y) = self.aim(&target)?;
                let window = target.window;
                self.baseline_after_focus(window);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.sys.scroll(x, y, *dx, *dy).map_err(input_error)?;
                Ok(self.input_ran(Some(window), seq0, false))
            }
            Step::Scroll {
                target: Target::Point { x, y },
                dx,
                dy,
            } => {
                self.need_input()?;
                self.clear_for_input()?;
                let window = self.window_at(*x, *y);
                self.baseline(window);
                self.still_clear()?;
                same_window_at_point(window, self.window_at(*x, *y))?;
                let seq0 = self.timeline.seq();
                self.sys.scroll(*x, *y, *dx, *dy).map_err(input_error)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Type {
                text,
                into: Some(_),
            } => {
                let target = target.ok_or_else(missing)?;
                let window = target.window;
                self.need_input()?;
                self.clear_for_input()?;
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
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.sys.type_text(text).map_err(input_error)?;
                Ok(self.input_ran(Some(window), seq0, *masked))
            }
            Step::Type { text, into: None } => {
                self.need_input()?;
                self.clear_for_input()?;
                let window = self.foreground();
                self.baseline(window);
                self.still_clear()?;
                // The focus may have moved to a password field while the
                // engine waited for the person; read it again before the keys.
                *masked = mask_typed(*masked, self.focus_is_password());
                let seq0 = self.timeline.seq();
                self.sys.type_text(text).map_err(input_error)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, *masked))
            }
            Step::Key { chord } => {
                // A chord that does not parse is refused before any waiting.
                let parsed = keys::parse_chord(chord).map_err(input_error)?;
                self.need_input()?;
                self.clear_for_input()?;
                let window = self.foreground();
                self.baseline(window);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.sys.press(&parsed).map_err(input_error)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Focus { window } => {
                let info = self.resolve(window).map_err(input_error)?;
                // Taking the foreground interrupts a person as much as a key press does.
                self.clear_for_input()?;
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
                self.clear_for_input()?;
                let seq0 = self.timeline.seq();
                self.sys
                    .open(target)
                    .map_err(|e| Stop::from_error("shell", e))?;
                Ok(Ran {
                    route: "shell",
                    touched: None,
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
            if fresh.iter().any(|c| concerns(ran.touched, c)) {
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
                },
                "click e12",
            ),
            (
                Step::Click {
                    target: Target::Point { x: 10, y: 20 },
                    button: MouseButton::Right,
                    count: 2,
                },
                "click 10,20 right x2",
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
