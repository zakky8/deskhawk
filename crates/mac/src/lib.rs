//! DeskHawk for macOS: the [`Desktop`] backed by the accessibility API
//! (`AXUIElement`), Quartz window lists and events, and ScreenCaptureKit.
//!
//! **Run in CI only, and not all of it.** Jobs on hosted macOS machines run the
//! unit tests. On 2026-12-18 and 2026-12-20 they used it on the system
//! Calculator: the window list, reading, `invoke`, a key press, a click,
//! `look`, the app limit, the pause and the stop key. Placing windows, menus,
//! `paste`, the clipboard and `apps` have not run on a Mac, and no person has
//! reported using any of it on a Mac of their own. `TESTING.md` says what the
//! jobs cover and lists what a tester has to run.
//!
//! `MacDesktop::start`, `MacConfig` and the `Desktop` implementation are the
//! public surface. On any other system `start` returns `Unsupported` and the
//! crate is its pure modules.
//!
//! How it fits together:
//!
//! - `deskhawk_scene` holds the scene model with its refs, the timeline,
//!   search ranking and the chord parser, shared with the other backends.
//!   `pixels` is the same code as the capture crate's.
//! - `roles` maps macOS roles, states and actions to the shared words;
//!   `axnames` holds the accessibility API's own names.
//! - `keycodes` and `plan` turn a chord, a click, a scroll or a text into
//!   the events to post.
//! - `windows` joins the Quartz window list with what apps say about their
//!   windows and turns two lists into timeline entries.
//! - `board` lends the pasteboard to `paste` and reads it for `clipboard`.
//! - `desk` holds what a maximized window fills, whether a menu shows, and
//!   the chord of a menu item.
//! - `signals` holds the dirty marks; `guard` tells the person's input from
//!   the engine's and knows the stop key; `open` decides what a target is.
//! - `engine`, `actions` and `look` are the behaviour, written against the
//!   `sys::Sys` trait and tested with a pretend desktop.
//! - `mac` implements `sys::Sys` with the macOS APIs.
//!
//! Coordinates are screen points with the origin at the top left of the
//! main display: the unit the accessibility API, Quartz window bounds and
//! Quartz events share. On a Retina display one point is two pixels, so the
//! PNG from `look` can be larger than its rectangle.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod actions;
mod axnames;
mod board;
mod desk;
mod down;
mod engine;
mod find;
mod guard;
mod keycodes;
mod look;
mod open;
mod permission;
mod plan;
mod roles;
mod signals;
mod sys;
mod wake;
mod windows;

#[cfg(target_os = "macos")]
mod mac;

#[cfg(test)]
mod engine_tests;
#[cfg(test)]
mod fake;
#[cfg(test)]
mod wake_tests;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use deskhawk_core::place::Display;
use deskhawk_core::{
    Bounds, Change, Desktop, FindHit, Found, Look, LookTarget, Program, Query, SeeOptions,
    Snapshot, Status, Step, StepResult, WaitResult, WaitUntil, WindowInfo, WindowSel,
};
pub use deskhawk_core::{Error, ErrorCode, Result};
pub use deskhawk_scene::keys::Key;

/// Marks input events this process posts ("PERG"), the same value the
/// Windows input crate uses. It travels in the event's user data, so the
/// guard can tell the engine's input from the person's.
pub const INPUT_TAG: i64 = 0x5045_5247;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardConfig {
    /// Chord that stops everything. The default, "ctrl+alt+shift+x", is
    /// Control+Option+Shift+X on a Mac keyboard. Empty disables it.
    pub stop_hotkey: String,
    /// How long physical input keeps actions paused, in milliseconds.
    pub pause_ms: u64,
    /// Watch for the person's own mouse and keyboard input.
    pub watch_input: bool,
}

impl Default for GuardConfig {
    fn default() -> Self {
        Self {
            stop_hotkey: "ctrl+alt+shift+x".into(),
            pause_ms: 1500,
            watch_input: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacConfig {
    pub guard: GuardConfig,
    /// Deadline for one read of one window, in milliseconds. Half of it
    /// (between 0.2 s and 2 s) is the longest any single accessibility call
    /// waits for an app, so a frozen app cannot block a read.
    pub read_deadline_ms: u64,
    /// After a step: how long with no events counts as settled.
    pub settle_quiet_ms: u64,
    /// After a step: the longest to wait for it to settle.
    pub settle_deadline_ms: u64,
    /// Listen for accessibility and workspace notifications.
    pub track_events: bool,
    /// Size of the timeline ring buffer.
    pub timeline_capacity: usize,
    /// How often the window list is looked at for windows that opened,
    /// closed, moved or took focus, in milliseconds.
    pub window_poll_ms: u64,
    /// Ask an app whose window is read for its full accessibility tree, when
    /// it has the switch that Electron documents (`AXManualAccessibility`),
    /// and take that back at the end. Off by default: it changes something in
    /// another app and has not run on a Mac yet.
    pub full_tree: bool,
    /// An app that does not say that its switch is on is given this long
    /// before its tree is looked at, in milliseconds. Electron's current code
    /// waits for two seconds before it turns the full tree on.
    pub full_tree_delay_ms: u64,
    /// The longest that a read waits for the tree of an app that was just
    /// switched, in milliseconds.
    pub full_tree_wait_ms: u64,
}

impl Default for MacConfig {
    fn default() -> Self {
        Self {
            guard: GuardConfig::default(),
            read_deadline_ms: 2000,
            settle_quiet_ms: 120,
            settle_deadline_ms: 2000,
            track_events: true,
            timeline_capacity: 4096,
            window_poll_ms: 250,
            full_tree: false,
            full_tree_delay_ms: 2200,
            full_tree_wait_ms: 4000,
        }
    }
}

/// Debug output: to stderr, and only when `DESKHAWK_DEBUG` is set. Callers
/// pass counts and timings, never text read from the screen.
pub(crate) fn debug(message: impl FnOnce() -> String) {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("DESKHAWK_DEBUG").is_some()) {
        eprintln!("[deskhawk-mac] {}", message());
    }
}

pub struct MacDesktop {
    engine: Arc<engine::Engine>,
    threads: Mutex<Option<engine::Threads>>,
}

impl MacDesktop {
    /// Start the engine: the event thread, the guard's event tap, the
    /// refresher and the window watcher.
    ///
    /// Starting never fails for a missing permission and never asks for
    /// one: `status()` says what is granted, and each operation that needs
    /// a missing permission returns `NoAccess` with the name of the setting.
    #[cfg(target_os = "macos")]
    pub fn start(config: MacConfig) -> Result<Arc<MacDesktop>> {
        let sys = mac::MacSys::start(&config)?;
        Self::with_sys(config, sys)
    }

    /// Start the engine. This build is not for macOS, so there is nothing to start.
    #[cfg(not(target_os = "macos"))]
    pub fn start(_config: MacConfig) -> Result<Arc<MacDesktop>> {
        Err(Error::unsupported(
            "MacDesktop runs on macOS only; this build is for another system",
        ))
    }

    /// The engine over any operating-system layer; tests pass a pretend one.
    pub(crate) fn with_sys(config: MacConfig, sys: Arc<dyn sys::Sys>) -> Result<Arc<MacDesktop>> {
        let (engine, threads) = engine::Engine::start(config, sys)?;
        Ok(Arc::new(MacDesktop {
            engine,
            threads: Mutex::new(Some(threads)),
        }))
    }
}

impl Drop for MacDesktop {
    fn drop(&mut self) {
        let threads = self
            .threads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        self.engine.shutdown(threads);
    }
}

impl Desktop for MacDesktop {
    fn status(&self) -> Status {
        self.engine.status()
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        self.engine.windows()
    }

    fn displays(&self) -> Result<Vec<Display>> {
        self.engine.displays()
    }

    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        self.engine.see(window, opts)
    }

    fn see_as_it_is(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        self.engine.see_as_it_is(window, opts)
    }

    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        self.search(query, max).map(|found| found.hits)
    }

    fn search(&self, query: &Query, max: usize) -> Result<Found> {
        self.engine.search(query, max)
    }

    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.engine.act(steps, stop_on_error)
    }

    fn act_within(&self, step: &Step, bounds: &dyn Bounds) -> Result<StepResult> {
        Ok(self.engine.act_within(step, bounds))
    }

    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        self.engine.timeline.changes_since(since)
    }

    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        self.engine.wait(since, until, timeout_ms)
    }

    fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        self.engine.look(target, max_px)
    }

    fn look_window_only(&self, window: u64, target: &LookTarget, max_px: u32) -> Result<Look> {
        self.engine.look_window_only(window, target, max_px)
    }

    fn stop(&self, reason: &str) {
        self.engine.stop(reason)
    }

    fn stop_key_presses(&self) -> u64 {
        self.engine.guard.stop_key_presses()
    }

    fn end_input(&self, most: Duration) {
        self.engine.turn.end(most);
        // The engine host ends with this call; it drops no engine that another
        // thread still holds.
        self.engine.waker.restore(&*self.engine.sys);
    }

    fn programs(&self) -> Result<Vec<Program>> {
        self.engine.programs()
    }

    fn open_program(&self, program: &Program, bounds: &dyn Bounds) -> Result<StepResult> {
        Ok(self.engine.open_program(program, bounds))
    }

    fn clipboard_mark(&self) -> Result<u64> {
        self.engine.sys.clipboard_mark()
    }

    fn clipboard_text(&self, mark: u64) -> Result<String> {
        self.engine.sys.clipboard_text(mark)
    }
}

#[cfg(all(test, not(target_os = "macos")))]
mod start_tests {
    use super::*;

    #[test]
    fn start_is_unsupported_off_macos() {
        let err = MacDesktop::start(MacConfig::default())
            .err()
            .map(|e| e.code);
        assert_eq!(err, Some(ErrorCode::Unsupported));
    }
}
