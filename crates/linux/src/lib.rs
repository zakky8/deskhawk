//! DeskHawk for Linux: the [`Desktop`] backed by AT-SPI over D-Bus, with
//! real input, the guard and `look` on X11.
//!
//! **Run on Linux only in CI and on a virtual display.** Jobs on hosted Ubuntu
//! machines run the unit tests and drive one GTK calculator, on a virtual X11
//! desktop and in a headless Wayland session. More of `os/` has talked to a
//! real accessibility bus and X server on a virtual display: `docs/status.md`
//! and section 12 of `TESTING.md` name those parts. No person has reported
//! using it on their own desktop. The rest of `TESTING.md` is the list of what
//! a tester has to try.
//!
//! How it fits together:
//!
//! - `system` is the one trait the engine needs from the operating system.
//! - `engine`, `actions`, `find` and `look` are the engine, written against
//!   that trait: the same rules as the Windows backend (refs, one read at a
//!   time per window, events only as dirty marks, re-read and diff after a
//!   40 ms debounce, accessibility actions first and real input second,
//!   settle and effect verdicts).
//! - `deskhawk_scene` holds the scene model with its refs, the timeline,
//!   search ranking and the chord parser, shared with the other backends.
//!   `pixels` is the same code as `deskhawk-capture`'s.
//! - `roles` maps AT-SPI roles, states and interfaces to the shared words;
//!   `tree` walks a window's tree; `winlog` turns window lists into
//!   timeline entries; `signals` holds the dirty marks; `guard` is the stop
//!   latch and the person's-input clock; `keysyms` and `plan` work out X11
//!   input events; `session` tells X11 from Wayland.
//! - `selection` lends the clipboard to `paste` and reads it for
//!   `clipboard`; `entries` reads the desktop entries of installed programs.
//! - `pairs` finds the window manager's window for one that AT-SPI lists,
//!   and `under` the one that a click at a point goes to. `places` works out
//!   where on the screen a control is whose program tells its place inside
//!   its window only.
//! - `os` (Linux only) implements `System`: `bus` and `reader` speak AT-SPI
//!   through `zbus`, `x11` and `xwatch` speak X11 through `x11rb`.
//!
//! X11 and Wayland differ in what a client may do. On X11 everything is
//! built. On Wayland a client cannot send input to other apps, see the
//! person's input, grab a key or read the screen without a portal, and the
//! portal routes are not built: those operations return `Unsupported` and
//! their capabilities are left out of `Status`. Element positions on
//! Wayland are relative to their window, not to the screen.

pub mod guard;
pub mod keysyms;
pub mod pairs;
pub mod places;
pub mod plan;
pub mod roles;
pub mod session;
pub mod signals;
pub mod system;
pub mod tree;
pub mod under;
pub mod winlog;

mod actions;
mod engine;
#[cfg(any(target_os = "linux", test))]
mod entries;
mod find;
mod look;
#[cfg(any(target_os = "linux", test))]
mod selection;

#[cfg(target_os = "linux")]
mod os;

#[cfg(test)]
mod fake;

use std::sync::Arc;
use std::time::Duration;

use deskhawk_core::place::Display;
use deskhawk_core::{
    Bounds, Change, Desktop, FindHit, Found, Look, LookTarget, Program, Query, SeeOptions,
    Snapshot, Status, Step, StepResult, WaitResult, WaitUntil, WindowInfo, WindowSel,
};

pub use deskhawk_core::{Error, ErrorCode, Result};
use deskhawk_scene::keys;
pub use deskhawk_scene::keys::Key;
pub use engine::Hub;
pub use guard::GuardConfig;

/// Parse a chord such as "ctrl+shift+s", "alt+f4", "enter". The same names
/// as on Windows.
pub fn parse_chord(chord: &str) -> Result<Vec<Key>> {
    keys::parse_chord(chord)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinuxConfig {
    pub guard: GuardConfig,
    /// Deadline for one read of one window, in milliseconds. Also the
    /// longest any single call to an app may take.
    pub read_deadline_ms: u64,
    /// After a step: how long with no events counts as settled.
    pub settle_quiet_ms: u64,
    /// After a step: the longest to wait for it to settle.
    pub settle_deadline_ms: u64,
    /// Listen for accessibility events on tracked windows.
    pub track_events: bool,
    /// Size of the timeline ring buffer.
    pub timeline_capacity: usize,
}

impl Default for LinuxConfig {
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
pub(crate) fn debug(message: impl FnOnce() -> String) {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("DESKHAWK_DEBUG").is_some()) {
        eprintln!("[deskhawk-linux] {}", message());
    }
}

pub struct LinuxDesktop {
    engine: Arc<engine::Engine>,
    threads: std::sync::Mutex<Option<engine::Threads>>,
}

impl LinuxDesktop {
    /// Start the engine: the accessibility bus connection, the event
    /// threads and, on X11, the guard.
    ///
    /// Fails with `Unsupported` when there is no accessibility bus. When
    /// the desktop's accessibility flag is off the engine still starts, and
    /// `windows`, `see`, `find` and `act` answer `NoAccess` with the command
    /// that turns the flag on; the engine never turns it on itself.
    #[cfg(target_os = "linux")]
    pub fn start(config: LinuxConfig) -> Result<Arc<LinuxDesktop>> {
        let hub = Hub::new(config.guard.pause_ms, config.timeline_capacity);
        let system = os::LinuxSystem::start(&config, Arc::clone(&hub))?;
        Self::with_system(config, hub, system)
    }

    /// Start the engine. This crate's system code is for Linux only.
    #[cfg(not(target_os = "linux"))]
    pub fn start(_config: LinuxConfig) -> Result<Arc<LinuxDesktop>> {
        Err(Error::unsupported("LinuxDesktop runs on Linux only"))
    }

    /// The engine over any [`system::System`]. `start` passes the real one;
    /// the tests pass a scripted one.
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    pub(crate) fn with_system(
        config: LinuxConfig,
        hub: Arc<Hub>,
        system: Arc<dyn system::System>,
    ) -> Result<Arc<LinuxDesktop>> {
        let (engine, threads) = engine::Engine::start(config, hub, system)?;
        Ok(Arc::new(LinuxDesktop {
            engine,
            threads: std::sync::Mutex::new(Some(threads)),
        }))
    }
}

/// Start the Linux desktop as a `Desktop`. On any other system this returns
/// `Unsupported`.
pub fn start(config: LinuxConfig) -> Result<Arc<dyn Desktop>> {
    let desktop: Arc<dyn Desktop> = LinuxDesktop::start(config)?;
    Ok(desktop)
}

impl Drop for LinuxDesktop {
    fn drop(&mut self) {
        let threads = self
            .threads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        self.engine.shutdown(threads);
    }
}

impl Desktop for LinuxDesktop {
    fn status(&self) -> Status {
        self.engine.status()
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        self.engine.windows(engine::LIST_FRESH)
    }

    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<u64>> {
        Ok(self.engine.under(x, y)?.listed())
    }

    fn displays(&self) -> Result<Vec<Display>> {
        self.engine.displays()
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

    // `colors` and `look_marked` keep the trait's defaults (`Unsupported`):
    // they are not built for Linux.

    fn stop(&self, reason: &str) {
        self.engine.stop(reason)
    }

    fn stop_key_presses(&self) -> u64 {
        self.engine.hub.guard.stop_key_presses()
    }

    fn end_input(&self, most: Duration) {
        self.engine.turn.end(most)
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

    fn keeps_clipboard(&self) -> bool {
        self.engine.sys.keeps_clipboard()
    }
}
