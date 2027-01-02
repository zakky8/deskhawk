//! DeskHawk for Windows: the [`Desktop`] backed by UI Automation, WinEvents
//! and `deskhawk-input`.
//!
//! `WinDesktop::start`, `WinConfig` and the `Desktop` implementation are the
//! public surface the `deskhawk` binary is written against.
//!
//! How it fits together:
//!
//! - `pool` runs every UI Automation call on a few worker threads, each
//!   call under a deadline.
//! - `winlist` lists windows and resolves a `WindowSel`.
//! - `uia` reads a whole window in one request and makes the pattern calls.
//! - `deskhawk_scene::scene` turns a read into elements with stable refs,
//!   filters them and diffs two reads; `deskhawk_scene::timeline` is the
//!   numbered ring buffer of changes.
//! - `events` feeds the timeline from WinEvents and marks tracked windows
//!   dirty; `engine` re-reads dirty windows and pushes the diff.
//! - `surface` reads the picture of a window whose tree says nothing and
//!   turns what it shows into elements with refs `pN`.
//! - `place` asks whether a control really is where its app says.
//! - `actions`, `find` and `look` implement the rest of the trait.
//! - `desk` lists the monitors and moves windows on them; `frame` and
//!   `menus` hold the rules for window and menu steps that need no system.

#[cfg(windows)]
mod actions;
#[cfg(windows)]
mod desk;
#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod events;
#[cfg(windows)]
mod find;
#[cfg(any(windows, test))]
mod frame;
#[cfg(windows)]
mod look;
#[cfg(any(windows, test))]
mod menus;
#[cfg(windows)]
mod place;
#[cfg(windows)]
mod pool;
#[cfg(windows)]
mod surface;
#[cfg(windows)]
mod uia;
#[cfg(windows)]
mod winlist;

use std::sync::Arc;
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use deskhawk_core::{Bounds, ElementColors, MarkedLook, Program, StepWatcher};
use deskhawk_core::{
    Change, Desktop, FindHit, Found, Look, LookTarget, Query, Result, SeeOptions, Snapshot, Status,
    Step, StepResult, WaitResult, WaitUntil, WindowInfo, WindowSel,
};
pub use deskhawk_input::GuardConfig;
#[cfg(windows)]
pub use look::virtual_screen;
#[cfg(windows)]
pub use winlist::{add_own_process, is_own_window, limited_window_at, limited_window_in_front};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WinConfig {
    pub guard: GuardConfig,
    /// Deadline for one read of one window, in milliseconds.
    pub read_deadline_ms: u64,
    /// After a step: how long with no events counts as settled.
    pub settle_quiet_ms: u64,
    /// After a step: the longest to wait for it to settle.
    pub settle_deadline_ms: u64,
    /// Listen for UI Automation events on tracked windows.
    pub track_events: bool,
    /// Size of the timeline ring buffer.
    pub timeline_capacity: usize,
}

impl Default for WinConfig {
    fn default() -> Self {
        Self {
            guard: GuardConfig::default(),
            read_deadline_ms: 1500,
            settle_quiet_ms: 120,
            settle_deadline_ms: 2000,
            track_events: true,
            timeline_capacity: 4096,
        }
    }
}

/// Debug output: to stderr, and only when `DESKHAWK_DEBUG` is set. Callers
/// pass counts and timings, never text read from the screen.
#[allow(dead_code)]
pub(crate) fn debug(message: impl FnOnce() -> String) {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("DESKHAWK_DEBUG").is_some()) {
        eprintln!("[deskhawk-win] {}", message());
    }
}

pub struct WinDesktop {
    #[cfg(windows)]
    engine: Arc<engine::Engine>,
    #[cfg(windows)]
    threads: std::sync::Mutex<Option<engine::Threads>>,
}

impl WinDesktop {
    /// Start the engine: its worker threads, the WinEvent thread and the guard.
    #[cfg(windows)]
    pub fn start(config: WinConfig) -> Result<Arc<WinDesktop>> {
        let (engine, threads) = engine::Engine::start(config)?;
        Ok(Arc::new(WinDesktop {
            engine,
            threads: std::sync::Mutex::new(Some(threads)),
        }))
    }

    /// Start the engine. Only Windows is built so far.
    #[cfg(not(windows))]
    pub fn start(_config: WinConfig) -> Result<Arc<WinDesktop>> {
        Err(deskhawk_core::Error::unsupported(
            "WinDesktop runs on Windows only",
        ))
    }
}

#[cfg(windows)]
impl Drop for WinDesktop {
    fn drop(&mut self) {
        let threads = self
            .threads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        self.engine.shutdown(threads);
    }
}

#[cfg(windows)]
impl Desktop for WinDesktop {
    fn status(&self) -> Status {
        self.engine.status()
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(winlist::list_windows())
    }

    fn owner_of(&self, window: u64) -> Option<u64> {
        winlist::owner_of(window)
    }

    fn hangs(&self, window: u64) -> bool {
        winlist::hangs(window)
    }

    fn front(&self) -> Option<u64> {
        Some(winlist::foreground()).filter(|id| *id != 0)
    }

    fn displays(&self) -> Result<Vec<deskhawk_core::place::Display>> {
        desk::displays()
    }

    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        self.engine.see(window, opts)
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

    fn colors(&self, window: &WindowSel, refs: &[String]) -> Result<Vec<ElementColors>> {
        self.engine.colors(window, refs)
    }

    fn look_marked(&self, target: &LookTarget, max_px: u32) -> Result<MarkedLook> {
        self.engine.look_marked(target, max_px)
    }

    fn look_window_only(&self, window: u64, target: &LookTarget, max_px: u32) -> Result<Look> {
        self.engine.look_window_only(window, target, max_px)
    }

    fn look_marked_window_only(
        &self,
        window: u64,
        target: &LookTarget,
        max_px: u32,
    ) -> Result<MarkedLook> {
        self.engine.look_marked_window_only(window, target, max_px)
    }

    fn colors_window_only(&self, window: u64, refs: &[String]) -> Result<Vec<ElementColors>> {
        self.engine.colors_window_only(window, refs)
    }

    fn stop(&self, reason: &str) {
        self.engine.stop(reason)
    }

    fn stop_key_presses(&self) -> u64 {
        self.engine.stop_key_presses()
    }

    fn end_input(&self, most: Duration) {
        self.engine.turn.end(most)
    }

    fn watch_steps(&self, watcher: Option<Arc<dyn StepWatcher>>) -> bool {
        self.engine.watcher.set(watcher);
        true
    }

    fn programs(&self) -> Result<Vec<Program>> {
        deskhawk_input::programs()
    }

    fn open_program(&self, program: &Program, bounds: &dyn Bounds) -> Result<StepResult> {
        Ok(self.engine.open_program(program, bounds))
    }

    fn clipboard_mark(&self) -> Result<u64> {
        deskhawk_input::clipboard_mark()
    }

    fn clipboard_text(&self, mark: u64) -> Result<String> {
        deskhawk_input::clipboard_text_if(mark)
    }
}

#[cfg(not(windows))]
impl Desktop for WinDesktop {
    fn status(&self) -> Status {
        Status {
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: "windows".to_string(),
            state: deskhawk_core::RunState::Stopped,
            reason: Some("WinDesktop runs on Windows only".to_string()),
            capabilities: Vec::new(),
            seq: 0,
            tracked_windows: 0,
        }
    }
    fn windows(&self) -> Result<Vec<WindowInfo>> {
        Err(deskhawk_core::Error::unsupported("Windows only"))
    }
    fn see(&self, _window: &WindowSel, _opts: &SeeOptions) -> Result<Snapshot> {
        Err(deskhawk_core::Error::unsupported("Windows only"))
    }
    fn find(&self, _query: &Query, _max: usize) -> Result<Vec<FindHit>> {
        Err(deskhawk_core::Error::unsupported("Windows only"))
    }
    fn act(&self, steps: &[Step], _stop_on_error: bool) -> Vec<StepResult> {
        steps
            .iter()
            .enumerate()
            .map(|(index, _)| StepResult {
                index,
                step: String::new(),
                effect: deskhawk_core::Effect::Refused,
                route: "none".to_string(),
                detail: "Windows only".to_string(),
                error: Some(deskhawk_core::ErrorCode::Unsupported),
                changes: Vec::new(),
                ms: 0.0,
                window: None,
            })
            .collect()
    }
    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        (Vec::new(), since)
    }
    fn wait(&self, _since: u64, _until: &WaitUntil, _timeout_ms: u64) -> Result<WaitResult> {
        Err(deskhawk_core::Error::unsupported("Windows only"))
    }
    fn look(&self, _target: &LookTarget, _max_px: u32) -> Result<Look> {
        Err(deskhawk_core::Error::unsupported("Windows only"))
    }
    fn stop(&self, _reason: &str) {}
}
