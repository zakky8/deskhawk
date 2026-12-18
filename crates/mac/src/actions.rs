//! `act`: run steps in order. Each step takes the first route that applies
//! (an accessibility action, then real input at the element, then real
//! input at a point), then the engine waits for the scene to settle and
//! reports what changed.
//!
//! The Windows backend's `actions.rs` with the operating system behind
//! [`crate::sys::Sys`]: the same echoes, the same guard checks before real
//! input, the same settle (quiet time and deadline from the configuration)
//! and the same effect verdicts.

use std::time::{Duration, Instant};

use deskhawk_core::{
    Change, ChangeKind, Effect, Error, ErrorCode, MouseButton, Rect, Result, Step, StepResult,
    Target, WaitUntil, WindowSel, MAX_STEPS, MAX_TYPE_CHARS, MAX_WAIT_MS,
};

use crate::engine::{lock, Engine, RefTarget, NO_ACCESSIBILITY};
use crate::guard::Watch;
use crate::plan::{self, InputEvent};
use crate::sys::PatternOp;
use crate::{keycodes, open, windows};

/// How long a step waits for the person to stop using mouse and keyboard.
const GUARD_WAIT_MS: u64 = 3000;
/// `open` may need a while before a window shows.
const OPEN_SETTLE: Duration = Duration::from_secs(5);
/// How long a window gets to come to the front after it was asked to.
const FRONT_WAIT: Duration = Duration::from_millis(600);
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

// ------------------------------------------------------------------ engine

impl Engine {
    pub fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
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
            } => {
                let scene = lock(&self.scene);
                match scene.refs.lookup(target) {
                    deskhawk_scene::scene::RefState::Live { window, number } => scene
                        .models
                        .get(&window)
                        .and_then(|m| m.index.get(&number).map(|i| m.elements[*i].password))
                        .unwrap_or(true),
                    _ => true,
                }
            }
            Step::Type { into: None, .. } => true,
            _ => false,
        }
    }

    /// Does the element with keyboard focus hide its text? Unknown counts as yes.
    fn focus_is_password(&self) -> bool {
        self.sys.focused_is_password().unwrap_or(true)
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
        let _ = self.force_read(window);
        self.track(window, pid);
    }

    /// Real input needs two things from the person: Accessibility, which
    /// lets this process post events, and, when the guard is asked for, the
    /// event tap that lets it see the person's own input.
    fn input_allowed(&self) -> std::result::Result<(), Stop> {
        if !self.sys.permissions().accessibility {
            return Err(Stop::refused(ErrorCode::NoAccess, NO_ACCESSIBILITY));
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

    /// Wait for the person to stop using mouse and keyboard.
    fn clear_for_input(&self) -> std::result::Result<(), Stop> {
        self.input_allowed()?;
        self.person_clear()
    }

    /// The guard's part of [`Self::clear_for_input`], without the
    /// Accessibility permission that only posting events needs: the guard
    /// must be able to watch when it is asked to, and the person must have
    /// left mouse and keyboard alone.
    fn person_clear(&self) -> std::result::Result<(), Stop> {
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
        })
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

    /// Is the window in front, so that key presses reach it? Its app must
    /// be the one in front. Then the app's own word decides, where it gives
    /// one: this window takes its key presses, or another ordinary window
    /// does. Where the app cannot say (a sheet or a dialog holds the keys),
    /// the window list decides: the window is the app's front-most one, or
    /// a window of the same app lies over its middle, as an owned window
    /// does on Windows.
    fn in_front(&self, window: u64, pid: u32) -> bool {
        let Ok(list) = self.windows() else {
            return false;
        };
        let Some(front) = list.iter().find(|w| w.focused) else {
            return false;
        };
        let Some(ours) = list.iter().find(|w| w.id == window) else {
            return false;
        };
        if front.pid != pid || ours.minimized {
            return false;
        }
        self.sys.key_window(ours).unwrap_or_else(|| {
            let (cx, cy) = front.rect.center();
            front.id == window || ours.rect.contains(cx, cy)
        })
    }

    /// Restore a window if it is minimized and bring it to the front.
    fn front(&self, window: u64) -> std::result::Result<(), Stop> {
        let Some(info) = self.window(window) else {
            return Err(Stop::failed("input", Error::not_found("the window closed")));
        };
        if self.in_front(window, info.pid) {
            return Ok(());
        }
        self.sys
            .bring_to_front(&info)
            .map_err(|e| Stop::from_error("input", e))?;
        let until = Instant::now() + FRONT_WAIT;
        loop {
            if self.in_front(window, info.pid) {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err(Stop::refused(
                    ErrorCode::Refused,
                    "the system did not let the window come to the front",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Is the window under a point the given window, or another window of
    /// the same app (a sheet or a menu it opened)?
    fn point_belongs_to(&self, x: i32, y: i32, window: u64, pid: u32) -> bool {
        let Ok(list) = self.windows() else {
            return false;
        };
        windows::window_at(&list, x, y).is_some_and(|under| under.id == window || under.pid == pid)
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

    fn pattern_ran(
        &self,
        window: u64,
        seq0: u64,
        started: Instant,
        still_running: bool,
        blind: bool,
    ) -> Ran {
        Ran {
            route: "pattern",
            touched: Some(window),
            seq0,
            detail: if still_running {
                format!("the app had not finished the call after {} ms (a menu or a dialog may be open)", started.elapsed().as_millis())
            } else {
                String::new()
            },
            settle: Duration::from_millis(self.cfg.settle_deadline_ms),
            await_window: false,
            blind: blind || still_running,
        }
    }

    fn pattern_step(&self, target: RefTarget, action: &str, op: PatternOp, blind: bool) -> Outcome {
        if !has_action(&target, action) {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no {action} action", target.element.r),
            ));
        }
        self.baseline(target.window);
        let seq0 = self.timeline.seq();
        let started = Instant::now();
        // The call returns within the accessibility messaging timeout. A
        // press that opens a menu or a modal dialog does not answer until
        // it closes; that comes back as "still running" and is left to the
        // settle step.
        match self.sys.pattern(&target.handle, &op) {
            Ok(still_running) => {
                Ok(self.pattern_ran(target.window, seq0, started, still_running, blind))
            }
            Err(e) => Err(Stop::from_error("pattern", e)),
        }
    }

    /// The centre of an element, after scrolling it into view and bringing
    /// its window to the front. Refuses when there is nothing to aim at or
    /// another app's window covers the point.
    fn aim(&self, target: &RefTarget) -> std::result::Result<(i32, i32), Stop> {
        self.sys.scroll_into_view(&target.handle);
        self.front(target.window)?;
        let rect = place_after_front(&target.element.r, self.sys.current_rect(&target.handle))?;
        if rect.is_empty() {
            return Err(Stop::refused(
                ErrorCode::Refused,
                format!("{} has no rectangle on screen", target.element.r),
            ));
        }
        let (x, y) = rect.center();
        // Two checks. The window list: the front-most window at the point
        // is this one or another of its app (a sheet lies over its window).
        // The app's own hit test, where it answers: what is at the point
        // sits in the element's own window, not in a palette or a menu.
        if !self.point_belongs_to(x, y, target.window, target.pid)
            || self.sys.covered(&target.handle, x, y) == Some(true)
        {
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
        }
    }

    fn send(&self, events: &[InputEvent]) -> std::result::Result<(), Stop> {
        self.sys
            .send(events)
            .map_err(|e| Stop::from_error("input", e))
    }

    fn execute(&self, step: &Step, target: Option<RefTarget>, masked: &mut bool) -> Outcome {
        let missing = || Stop::refused(ErrorCode::Invalid, "the step names no element");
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
            } => {
                let target = target.ok_or_else(missing)?;
                if *button == MouseButton::Left && *count == 1 {
                    // One click on something selectable (a row, a tab, a
                    // radio button) selects it. Its press action is what a
                    // double click does: it would open a file in a file
                    // list. So select comes before invoke.
                    if has_action(&target, "select") {
                        return self.pattern_step(target, "select", PatternOp::Select, false);
                    }
                    if has_action(&target, "invoke") {
                        return self.pattern_step(target, "invoke", PatternOp::Invoke, false);
                    }
                }
                if !(1..=3).contains(count) {
                    return Err(Stop::refused(ErrorCode::Invalid, "count must be 1, 2 or 3"));
                }
                if *button == MouseButton::Right && *count == 1 {
                    // The accessibility way to a context menu, where the
                    // element offers it; real input otherwise.
                    self.baseline(target.window);
                    let seq0 = self.timeline.seq();
                    let started = Instant::now();
                    match self.sys.pattern(&target.handle, &PatternOp::ShowMenu) {
                        Ok(still_running) => {
                            return Ok(self.pattern_ran(
                                target.window,
                                seq0,
                                started,
                                still_running,
                                false,
                            ))
                        }
                        Err(e) if matches!(e.code, ErrorCode::Refused | ErrorCode::Unsupported) => {
                        }
                        Err(e) => return Err(Stop::from_error("pattern", e)),
                    }
                }
                self.clear_for_input()?;
                let (x, y) = self.aim(&target)?;
                self.baseline_after_focus(target.window, target.pid);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.send(&plan::click_plan(x, y, *button, *count))?;
                Ok(self.input_ran(Some(target.window), seq0, false))
            }
            Step::Click {
                target: Target::Point { x, y },
                button,
                count,
            } => {
                if !(1..=3).contains(count) {
                    return Err(Stop::refused(ErrorCode::Invalid, "count must be 1, 2 or 3"));
                }
                self.clear_for_input()?;
                let window = self.window_at(*x, *y);
                self.baseline(window);
                self.still_clear()?;
                same_window_at_point(window, self.window_at(*x, *y))?;
                let seq0 = self.timeline.seq();
                self.send(&plan::click_plan(*x, *y, *button, *count))?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Scroll {
                target: Target::Ref(_),
                dx,
                dy,
            } => {
                // macOS has no accessibility scroll action: the wheel turns
                // over the element.
                let target = target.ok_or_else(missing)?;
                self.clear_for_input()?;
                let (x, y) = self.aim(&target)?;
                self.baseline_after_focus(target.window, target.pid);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.send(&plan::scroll_plan(x, y, *dx, *dy))?;
                Ok(self.input_ran(Some(target.window), seq0, false))
            }
            Step::Scroll {
                target: Target::Point { x, y },
                dx,
                dy,
            } => {
                self.clear_for_input()?;
                let window = self.window_at(*x, *y);
                self.baseline(window);
                self.still_clear()?;
                same_window_at_point(window, self.window_at(*x, *y))?;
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
                self.clear_for_input()?;
                self.front(window)?;
                self.sys
                    .set_focus(&target.handle)
                    .map_err(|e| Stop::from_error("input", e))?;
                // Typing goes to whatever has focus, so the window must
                // really be in front before the first key.
                if !self.in_front(window, target.pid) {
                    return Err(Stop::refused(
                        ErrorCode::Refused,
                        "the element's window is not in front",
                    ));
                }
                self.baseline_after_focus(window, target.pid);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.type_text(text)?;
                Ok(self.input_ran(Some(window), seq0, *masked))
            }
            Step::Type { text, into: None } => {
                self.clear_for_input()?;
                let window = self.foreground();
                self.baseline(window);
                self.still_clear()?;
                // The focus may have moved to a password field while the
                // engine waited for the person; read it again before the keys.
                *masked = mask_typed(*masked, self.focus_is_password());
                let seq0 = self.timeline.seq();
                self.type_text(text)?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, *masked))
            }
            Step::Key { chord } => {
                // A chord that does not parse is refused before any waiting.
                let keys =
                    keycodes::parse_chord(chord).map_err(|e| Stop::from_error("input", e))?;
                self.clear_for_input()?;
                let window = self.foreground();
                self.baseline(window);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.send(&plan::chord_plan(&keys))?;
                Ok(self.input_ran((window != 0).then_some(window), seq0, false))
            }

            Step::Focus { window } => {
                let info = self
                    .resolve(window)
                    .map_err(|e| Stop::from_error("input", e))?;
                // Taking the foreground interrupts a person as much as a key press does.
                self.clear_for_input()?;
                self.baseline(info.id);
                self.still_clear()?;
                let seq0 = self.timeline.seq();
                self.front(info.id)?;
                Ok(self.input_ran(Some(info.id), seq0, false))
            }
            Step::Open { target } => {
                let what = open::classify(target).map_err(|e| Stop::from_error("shell", e))?;
                // Opening an app takes the keyboard focus from the person.
                self.person_clear()?;
                let seq0 = self.timeline.seq();
                self.sys
                    .open(&what)
                    .map_err(|e| Stop::from_error("shell", e))?;
                // The route keeps the name the shared contract gives it; on
                // macOS it is the workspace, and no shell is involved.
                Ok(Ran {
                    route: "shell",
                    touched: None,
                    seq0,
                    detail: String::new(),
                    settle: OPEN_SETTLE,
                    await_window: true,
                    blind: false,
                })
            }
            Step::Wait { .. } | Step::WaitFor { .. } => Err(Stop::refused(
                ErrorCode::Invalid,
                "waits are handled before this point",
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
            if fresh.iter().any(|c| concerns(ran.touched, c)) {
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
