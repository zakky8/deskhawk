//! macOS behind the `Sys` trait: accessibility elements, the Quartz window
//! list and events, the workspace, and ScreenCaptureKit.
//!
//! **Not run on macOS.** Everything in this folder compiles for
//! `aarch64-apple-darwin` and `x86_64-apple-darwin` and has never executed.
//! `TESTING.md` lists the checks a tester has to make on a real Mac.

mod ax;
mod board;
mod capture;
mod events;
mod input;
mod open;
mod read;
mod tap;
mod winlist;

#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, ErrorCode, Program, Rect, Result, WindowInfo};
use deskhawk_scene::paste::Clipboard;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use objc2_application_services::AXIsProcessTrusted;
use objc2_core_graphics::{CGPreflightListenEventAccess, CGPreflightScreenCaptureAccess};

use crate::engine::{lock, NO_ACCESSIBILITY};
use crate::guard::{Guard, Watch};
use crate::keycodes::MacKey;
use crate::open::OpenTarget;
use crate::plan::InputEvent;
use crate::sys::{EventSink, Handle, PatternOp, Permissions, ReadOut, Shot, Sys};
use crate::MacConfig;

/// The permissions are asked for at most this often.
const PERMISSIONS_TTL: Duration = Duration::from_millis(500);

pub(crate) struct MacSys {
    windows: Mutex<winlist::WindowCache>,
    /// Set when the last window list is known to be out of date.
    stale: Arc<AtomicBool>,
    permissions: Mutex<Option<(Instant, Permissions)>>,
    events: Mutex<Option<events::Events>>,
    tap: Mutex<Option<tap::Tap>>,
}

/// Passes notifications on to the engine. A window notification also marks
/// the last window list as out of date, so the look it asks for is a new
/// one. Only a flag is set here: this runs inside system callbacks, some of
/// them on the host's main thread, and must not wait for anything.
struct Relay {
    inner: Arc<dyn EventSink>,
    stale: Arc<AtomicBool>,
}

impl EventSink for Relay {
    fn app_changed(&self, pid: u32) {
        self.inner.app_changed(pid);
    }

    fn windows_changed(&self) {
        self.stale.store(true, Ordering::SeqCst);
        self.inner.windows_changed();
    }
}

impl MacSys {
    pub fn start(config: &MacConfig) -> Result<Arc<MacSys>> {
        // The longest any one accessibility call waits for an app: half the
        // read deadline, so a frozen app costs a read one call, not all of it.
        let seconds = (config.read_deadline_ms as f32 / 2000.0).clamp(0.2, 2.0);
        let set = ax::AxEl::system().set_timeout(seconds);
        crate::debug(|| format!("accessibility: messaging timeout {seconds} s, set: {set}"));
        Ok(Arc::new(MacSys {
            windows: Mutex::new(winlist::WindowCache::default()),
            stale: Arc::new(AtomicBool::new(false)),
            permissions: Mutex::new(None),
            events: Mutex::new(None),
            tap: Mutex::new(None),
        }))
    }

    fn accessible(&self) -> Result<()> {
        if self.permissions().accessibility {
            Ok(())
        } else {
            Err(Error::new(ErrorCode::NoAccess, NO_ACCESSIBILITY))
        }
    }
}

impl Sys for MacSys {
    fn permissions(&self) -> Permissions {
        let mut cached = lock(&self.permissions);
        if let Some((at, value)) = *cached {
            if at.elapsed() < PERMISSIONS_TTL {
                return value;
            }
        }
        // These three only ask; none of them makes the system show a prompt.
        let value = Permissions {
            // SAFETY: the call has no arguments and only reads this process's own status.
            accessibility: unsafe { AXIsProcessTrusted() },
            screen_recording: CGPreflightScreenCaptureAccess(),
            input_monitoring: CGPreflightListenEventAccess(),
        };
        *cached = Some((Instant::now(), value));
        value
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        let accessible = self.permissions().accessibility;
        let mut cache = lock(&self.windows);
        if self.stale.swap(false, Ordering::SeqCst) {
            cache.invalidate();
        }
        cache.windows(accessible)
    }

    fn read_window(&self, info: &WindowInfo, deadline: Duration) -> Result<ReadOut> {
        self.accessible()?;
        read::read_window(info, deadline)
    }

    fn pattern(&self, handle: &Handle, op: &PatternOp) -> Result<bool> {
        self.accessible()?;
        read::pattern(handle, op)
    }

    fn scroll_into_view(&self, handle: &Handle) {
        read::scroll_into_view(handle)
    }

    fn covered(&self, handle: &Handle, x: i32, y: i32) -> Option<bool> {
        read::covered(handle, x, y)
    }

    fn key_window(&self, info: &WindowInfo) -> Option<bool> {
        read::key_window(info)
    }

    fn current_rect(&self, handle: &Handle) -> Result<Rect> {
        read::current_rect(handle)
    }

    fn set_focus(&self, handle: &Handle) -> Result<()> {
        self.accessible()?;
        read::set_focus(handle)
    }

    fn focused_is_password(&self) -> Option<bool> {
        read::focused_is_password()
    }

    fn bring_to_front(&self, info: &WindowInfo) -> Result<()> {
        self.accessible()?;
        let taken = read::raise(info)?;
        if !taken {
            // The accessibility way did not take: ask the app itself to come
            // forward. The system may decline; the caller checks the result.
            if let Some(app) =
                NSRunningApplication::runningApplicationWithProcessIdentifier(info.pid as i32)
            {
                let _ = app.activateWithOptions(NSApplicationActivationOptions::empty());
            }
        }
        self.stale.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn send(&self, events: &[InputEvent]) -> Result<()> {
        let sent = input::send(events);
        self.stale.store(true, Ordering::SeqCst);
        sent
    }

    fn key_down(&self, key: MacKey) -> bool {
        input::key_down(key)
    }

    fn button_down(&self) -> bool {
        input::button_down()
    }

    fn open(&self, target: &OpenTarget) -> Result<()> {
        let opened = open::open(target);
        self.stale.store(true, Ordering::SeqCst);
        opened
    }

    fn screens(&self) -> Vec<Rect> {
        capture::screens()
    }

    fn capture(&self, rect: Rect) -> Result<Shot> {
        capture::capture(rect)
    }

    fn capture_window(&self, window: u64) -> Result<Shot> {
        capture::capture_window(window)
    }

    fn start_events(&self, sink: Arc<dyn EventSink>) -> bool {
        let mut slot = lock(&self.events);
        if slot.is_none() {
            let relay: Arc<dyn EventSink> = Arc::new(Relay {
                inner: sink,
                stale: Arc::clone(&self.stale),
            });
            *slot = events::Events::start(relay);
        }
        slot.is_some()
    }

    fn start_guard(&self, guard: Arc<Guard>) -> Watch {
        let (tap, watch) = tap::Tap::start(guard);
        *lock(&self.tap) = tap;
        watch
    }

    fn watch_apps(&self, pids: &[u32]) {
        if let Some(events) = lock(&self.events).as_ref() {
            events.watch_apps(pids);
        }
    }

    fn shutdown(&self) {
        if let Some(tap) = lock(&self.tap).take() {
            tap.stop();
        }
        if let Some(events) = lock(&self.events).take() {
            events.stop();
        }
    }

    fn focused(&self) -> Option<Handle> {
        read::focused()
    }

    fn holds_focus(&self, handle: &Handle) -> bool {
        read::holds_focus(handle)
    }

    fn field_text(&self, handle: &Handle) -> Option<String> {
        read::field_text(handle)
    }

    fn answers(&self, pid: u32) -> bool {
        read::answers(pid)
    }

    fn clipboard(&self) -> &dyn Clipboard {
        &board::General
    }

    fn clipboard_mark(&self) -> Result<u64> {
        board::mark()
    }

    fn clipboard_text(&self, mark: u64) -> Result<String> {
        board::text(mark)
    }

    fn programs(&self) -> Result<Vec<Program>> {
        open::programs()
    }
}
