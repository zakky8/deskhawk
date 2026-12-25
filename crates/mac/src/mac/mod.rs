//! macOS behind the `Sys` trait: accessibility elements, the Quartz window
//! list and events, the workspace, and ScreenCaptureKit.
//!
//! **Run in CI only, and not all of it.** Everything in this folder compiles
//! for `aarch64-apple-darwin` and `x86_64-apple-darwin`. On a hosted macOS
//! runner the window list, reading, `invoke`, a key press, a click, `look`, the
//! pause and the stop key have worked. `board`, `desk`, `menus` and `open` have
//! not run on a Mac, and no person has reported using any of this on a Mac of
//! their own. `TESTING.md` says what the job covers and lists the checks a
//! tester has to make.

mod ax;
mod board;
mod capture;
mod desk;
mod events;
mod input;
mod menus;
mod open;
mod read;
mod tap;
mod winlist;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, ErrorCode, Program, Rect, Result, WindowInfo};
use deskhawk_scene::paste::Clipboard;
use deskhawk_scene::scene::RawNode;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use objc2_application_services::AXIsProcessTrusted;
use objc2_core_graphics::{CGPreflightListenEventAccess, CGPreflightScreenCaptureAccess};

use crate::desk::KeptFree;
use crate::engine::lock;
use crate::guard::{Guard, Watch};
use crate::keycodes::MacKey;
use crate::open::OpenTarget;
use crate::permission::no_accessibility;
use crate::plan::InputEvent;
use crate::sys::{
    EventSink, Handle, HeldWindows, Keys, PatternOp, Permissions, ReadOut, Shot, Sys,
};
use crate::sys::{MenuNode, MenuOp, Put};
use crate::MacConfig;

/// The permissions are asked for at most this often.
const PERMISSIONS_TTL: Duration = Duration::from_millis(500);

pub(crate) struct MacSys {
    windows: Mutex<winlist::WindowCache>,
    /// The windows whose live element a step holds on to.
    held: Mutex<HeldWindows>,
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
            held: Mutex::new(HeldWindows::default()),
            stale: Arc::new(AtomicBool::new(false)),
            permissions: Mutex::new(None),
            events: Mutex::new(None),
            tap: Mutex::new(None),
        }))
    }

    /// The windows, and the apps that did not say what the list needs from
    /// them.
    fn list(&self) -> Result<(Vec<WindowInfo>, HashSet<u32>)> {
        let accessible = self.permissions().accessibility;
        let mut cache = lock(&self.windows);
        if self.stale.swap(false, Ordering::SeqCst) {
            cache.invalidate();
        }
        let list = cache.windows(accessible)?;
        Ok((list, cache.untold().clone()))
    }

    fn held(&self, info: &WindowInfo) -> Option<Handle> {
        lock(&self.held).get(info.id)
    }

    fn accessible(&self) -> Result<()> {
        if self.permissions().accessibility {
            Ok(())
        } else {
            Err(Error::new(ErrorCode::NoAccess, no_accessibility()))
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
        self.list().map(|(list, _)| list)
    }

    fn windows_told_by(&self, pid: u32) -> Option<Vec<WindowInfo>> {
        let (list, untold) = self.list().ok()?;
        (!untold.contains(&pid)).then_some(list)
    }

    fn still_there(&self, window: u64) -> bool {
        lock(&self.windows).still_has(window)
    }

    fn hold_window(&self, window: u64, element: Option<Handle>) {
        lock(&self.held).set(window, element);
    }

    fn read_window(&self, info: &WindowInfo, deadline: Duration) -> Result<ReadOut> {
        self.accessible()?;
        read::read_window(info, self.held(info).as_ref(), deadline)
    }

    fn running_app(&self, pid: u32) -> Option<Handle> {
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)?;
        Some(Arc::new(app))
    }

    fn same_app(&self, one: &Handle, other: &Handle) -> bool {
        type App = Retained<NSRunningApplication>;
        // Apple's page on `processIdentifier` says to compare two apps with
        // `isEqual:` and not by that number.
        match (one.downcast_ref::<App>(), other.downcast_ref::<App>()) {
            (Some(one), Some(other)) => one.isEqual(Some(other)),
            _ => false,
        }
    }

    fn full_tree(&self, pid: u32) -> Result<Option<bool>> {
        read::full_tree(pid)
    }

    fn set_full_tree(&self, pid: u32, on: bool) -> Result<bool> {
        read::set_full_tree(pid, on)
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

    fn key_window(&self, info: &WindowInfo) -> Keys {
        read::key_window(info, self.held(info).as_ref())
    }

    fn keys_to_a_sheet(&self, info: &WindowInfo) -> Option<bool> {
        read::keys_to_a_sheet(info, self.held(info).as_ref())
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

    fn bring_to_front(&self, info: &WindowInfo, now: &dyn Fn() -> Result<()>) -> Result<()> {
        self.accessible()?;
        self.stale.store(true, Ordering::SeqCst);
        let taken = read::raise(info, self.held(info).as_ref(), now)?;
        if !taken {
            // The accessibility way did not take: ask the app itself to come
            // forward. The system may decline; the caller checks the result.
            now()?;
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

    fn displays(&self) -> Vec<(Rect, f64, bool)> {
        desk::displays()
    }

    fn window_handle(&self, info: &WindowInfo, list: &[WindowInfo]) -> Result<Handle> {
        self.accessible()?;
        desk::window_handle(info, list)
    }

    fn window_place(&self, window: &Handle) -> Result<(Rect, bool)> {
        desk::window_place(window)
    }

    fn put(&self, window: &Handle, to: &Put, now: &dyn Fn() -> Result<()>) -> Result<bool> {
        self.accessible()?;
        let done = desk::put(window, to, now);
        self.stale.store(true, Ordering::SeqCst);
        done
    }

    fn kept_free(&self, window: &Handle) -> KeptFree {
        desk::kept_free(window)
    }

    fn menu_bar(&self, info: &WindowInfo, deadline: Duration) -> Result<Vec<MenuNode>> {
        self.accessible()?;
        menus::bar(info.pid, deadline)
    }

    fn menu_shows(&self, item: &Handle) -> Result<bool> {
        menus::shows(item)
    }

    fn menu_below(&self, item: &Handle, deadline: Duration) -> Result<Option<Vec<MenuNode>>> {
        menus::below(item, deadline)
    }

    fn menu_item(&self, item: &Handle) -> Result<RawNode> {
        menus::again(item)
    }

    fn menu_op(&self, item: &Handle, op: MenuOp, now: &dyn Fn() -> Result<()>) -> Result<bool> {
        self.accessible()?;
        let done = menus::act(item, op, now);
        self.stale.store(true, Ordering::SeqCst);
        done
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
