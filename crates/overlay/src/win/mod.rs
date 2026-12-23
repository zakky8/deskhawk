//! The Windows side: one thread that owns every window of the overlay.
//!
//! Calls from other threads arrive as [`Command`]s on a channel, with a
//! posted message to wake the thread. The thread draws a frame when a command
//! or the passing of time changed the picture, and otherwise sleeps in the
//! system's message wait. Nothing runs while everything is still.

mod bar;
mod layers;
pub(crate) mod rehearsal;
mod settings;
mod surface;
pub(crate) mod text;
mod tray;

use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::mem::size_of;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_FAILED, WPARAM,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HBRUSH, HDC,
    HMONITOR, MONITORINFO, MONITOR_DEFAULTTONULL,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetForegroundWindow, LoadCursorW, MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW,
    RegisterClassExW, TranslateMessage, HCURSOR, HTTRANSPARENT, IDC_ARROW, MA_NOACTIVATE,
    MONITORINFOF_PRIMARY, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, WM_APP, WM_CLOSE,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_HOTKEY, WM_MOUSEACTIVATE, WM_NCHITTEST,
    WM_QUIT, WM_SETREDRAW, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_SYSCOMMAND, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use self::bar::Bar;
use self::layers::{Id, Item, Layers, Picture, Pose, Window};
use self::surface::Surface;
use self::text::Fonts;
use self::tray::{retry_wait, TrayIcon};
use crate::layout::{self, opacity_byte, Monitor, Rect};
use crate::mail::Mail;
use crate::motion::{self, AliveRun, Blend, Outline, Pointer, Presence, Tempo};
use crate::pack::{self, Pack};
use crate::paint::{pixels, Color};
use crate::sprite::{self, Ink, Side, Sprite};
use crate::style::{self, Palette, Theme};
use crate::{Badge, Capabilities, Command, Error, Options, Outcome, Result, State, Tray};

/// `INFINITE`: a wait with no end but a message.
const INFINITE: u32 = u32::MAX;
/// Posted to the host window to wake the thread for a command.
const WM_WAKE: u32 = WM_APP + 1;
/// The id of the bar's hotkey, Ctrl+Alt+Shift+Space.
const HOTKEY_BAR: i32 = 1;
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How long dropping the overlay waits for its thread to clear the screen.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// The most window messages handled before the commands and the screen get
/// their turn. Other programs can post without end.
const MOST_MESSAGES: usize = 64;

// Window procedures cannot reach the thread's state, so they leave a note
// here and the thread's loop picks it up.
const SIGNAL_DISPLAY: u32 = 1;
const SIGNAL_BAR_ENTER: u32 = 2;
const SIGNAL_BAR_CLOSE: u32 = 4;
const SIGNAL_SETTINGS: u32 = 8;

thread_local! {
    static SIGNALS: Cell<u32> = const { Cell::new(0) };
}

fn signal(bits: u32) {
    let _ = SIGNALS.try_with(|signals| signals.set(signals.get() | bits));
}

fn take_signals(bits: u32) -> u32 {
    SIGNALS
        .try_with(|signals| {
            let all = signals.get();
            signals.set(all & !bits);
            all & bits
        })
        .unwrap_or(0)
}

fn there_are_signals() -> bool {
    SIGNALS.try_with(|signals| signals.get() != 0) == Ok(true)
}

thread_local! {
    /// Set on the overlay's threads: where to say that something failed.
    static BROKEN: OnceCell<Arc<AtomicBool>> = const { OnceCell::new() };
}

/// The body of a window procedure. The system calls those, so a panic must
/// not leave one: it would end the whole process, and with it the person's
/// stop key. It is noted for [`Handle::alive`] instead.
fn guarded(msg: u32, body: impl FnOnce() -> LRESULT) -> LRESULT {
    let answer = catch_unwind(AssertUnwindSafe(|| {
        #[cfg(test)]
        assert!(msg != tests::WM_FAIL, "a failure for a test");
        body()
    }));
    let _ = msg;
    answer.unwrap_or_else(|payload| {
        // Dropping what a panic carries can panic again.
        std::mem::forget(payload);
        let _ = BROKEN.try_with(|broken| {
            if let Some(broken) = broken.get() {
                broken.store(true, Ordering::Release);
            }
        });
        LRESULT(0)
    })
}

/// A string for the system: UTF-16 with a NUL at the end.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn colorref(color: Color) -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF(
        color.r as u32 | (color.g as u32) << 8 | (color.b as u32) << 16,
    )
}

fn os(what: &str, error: windows::core::Error) -> Error {
    Error::Os(format!("{what}: {error}"))
}

// ------------------------------------------------------------ other threads

/// The handle of a window as other threads may use it. A handle whose window
/// is gone can be given to a window of any program, so posting and clearing
/// exclude each other. Neither waits for anything else.
#[derive(Default)]
struct Address(Mutex<isize>);

impl Address {
    fn set(&self, window: HWND) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = window.0 as isize;
    }

    /// To be called before the window is destroyed.
    fn clear(&self) {
        self.set(HWND::default());
    }

    /// False when there is no window, or its thread's queue is full.
    fn post(&self, message: u32) -> bool {
        let window = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: a plain message with no pointers, to a window that lives
        // for as long as the lock is held.
        *window != 0
            && unsafe { PostMessageW(Some(HWND(*window as *mut _)), message, WPARAM(0), LPARAM(0)) }
                .is_ok()
    }
}

/// What the caller's threads and the overlay's thread both see.
struct Shared {
    /// The zero of every time in the overlay.
    started: Instant,
    /// The time in a test or a rehearsal, which moves it itself.
    held: Mutex<Option<f64>>,
    /// The caller's thread sends the pointer off itself, so that its time of
    /// arrival is known at once and does not depend on when the overlay's
    /// thread gets to it.
    pointer: Mutex<Pointer>,
    /// The pointer has its writing form.
    writing: AtomicBool,
    /// The middle of the mark while there is a badge: where the pointer goes
    /// when the person takes over.
    mark: Mutex<Option<(f64, f64)>>,
    /// What the callers asked for.
    mail: Mail,
    monitors: Mutex<Vec<Monitor>>,
    pace: f32,
    /// Animation effects are off in the system.
    still: AtomicBool,
    /// The host window.
    host: Address,
    /// A wake message is already on its way.
    wake_posted: AtomicBool,
    capture_exclusion: AtomicBool,
    per_monitor_dpi: AtomicBool,
    bar_hotkey: AtomicBool,
    /// A window procedure panicked.
    broken: Arc<AtomicBool>,
    /// True once the thread has removed everything and is about to end.
    finished: Mutex<bool>,
    finished_signal: Condvar,
}

impl Shared {
    fn new(pace: f32) -> Shared {
        Shared {
            started: Instant::now(),
            held: Mutex::default(),
            pointer: Mutex::default(),
            writing: AtomicBool::default(),
            mark: Mutex::default(),
            mail: Mail::default(),
            monitors: Mutex::default(),
            pace,
            still: AtomicBool::default(),
            host: Address::default(),
            wake_posted: AtomicBool::default(),
            capture_exclusion: AtomicBool::default(),
            per_monitor_dpi: AtomicBool::default(),
            bar_hotkey: AtomicBool::default(),
            broken: Arc::default(),
            finished: Mutex::default(),
            finished_signal: Condvar::default(),
        }
    }

    fn now(&self) -> f64 {
        if let Some(now) = *self.held.lock().unwrap_or_else(PoisonError::into_inner) {
            return now;
        }
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    fn tempo(&self) -> Tempo {
        Tempo::new(self.pace, self.still.load(Ordering::Acquire))
    }

    /// The pointer as it is now.
    fn pointer(&self) -> Pointer {
        *self.pointer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Do the part of a command that is about the pointer.
    fn steer(&self, command: &Command) {
        let go = |x: i32, y: i32, drag: bool| {
            let dpi = {
                let monitors = self.monitors.lock().unwrap_or_else(PoisonError::into_inner);
                layout::monitor_at(&monitors, x, y).map_or(96, |monitor| monitor.dpi)
            };
            let mut pointer = self.pointer.lock().unwrap_or_else(PoisonError::into_inner);
            let (x, y, now, tempo) = (x as f64, y as f64, self.now(), self.tempo());
            if drag {
                pointer.drag_to(x, y, now, dpi, tempo);
            } else {
                pointer.move_to(x, y, now, dpi, tempo);
            }
        };
        let act = |f: &dyn Fn(&mut Pointer, f64, Tempo)| {
            let mut pointer = self.pointer.lock().unwrap_or_else(PoisonError::into_inner);
            f(&mut pointer, self.now(), self.tempo());
        };
        match command {
            Command::PointerTo(x, y) => go(*x, *y, false),
            Command::PointerDragTo(x, y) => go(*x, *y, true),
            Command::PointerClick(count, right) => {
                act(&|p, now, tempo| p.click(*count, *right, now, tempo));
            }
            Command::PointerScroll(dx, dy) => {
                act(&|p, now, tempo| p.scroll(*dx, *dy, now, tempo));
            }
            Command::PointerHide | Command::Clear => {
                self.writing.store(false, Ordering::Release);
                act(&|p, now, tempo| p.hide(now, tempo));
            }
            Command::PointerWriting(on) => self.writing.store(*on, Ordering::Release),
            Command::PointerLabel(_) => act(&|p, _, _| p.rename()),
            Command::Outline(rect) if self.writing.load(Ordering::Acquire) => self.write_at(*rect),
            Command::OutlineEnd(_) => act(&|p, now, _| p.step_ended(now)),
            // The person has the computer again.
            Command::Badge(badge) if matches!(badge.state, State::Paused | State::Stopped) => {
                let mark = *self.mark.lock().unwrap_or_else(PoisonError::into_inner);
                act(&|p, now, tempo| p.hand_back(mark, now, tempo));
            }
            _ => {}
        }
    }

    /// Take a pointer that was sent into this control to write in it to a place
    /// where it covers none of the text.
    fn write_at(&self, control: Rect) {
        let place = {
            let monitors = self.monitors.lock().unwrap_or_else(PoisonError::into_inner);
            layout::outline_place(control, &monitors)
        };
        let Some((outline, dpi)) = place else {
            return;
        };
        let mut pointer = self.pointer.lock().unwrap_or_else(PoisonError::into_inner);
        let is_in = pointer.target().is_some_and(|target| {
            let (x, y) = whole(target);
            Rect::new(x, y, 1, 1).intersect(&control).is_some()
        });
        if is_in {
            let (x, y) = layout::writing_place(outline, dpi);
            pointer.aim(x.into(), y.into(), self.now(), dpi, self.tempo());
        }
    }
}

/// The caller's end of the overlay's thread.
pub struct Handle {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    /// One without a thread: what it is sent waits in `mail`.
    #[cfg(test)]
    pub fn idle() -> Handle {
        let shared = Arc::new(Shared::new(1.0));
        *shared.finished.lock().expect("a flag") = true;
        Handle {
            shared,
            thread: None,
        }
    }

    /// What it was sent and nobody has read.
    #[cfg(test)]
    pub fn waiting(&self) -> Vec<Command> {
        self.shared.mail.take()
    }

    pub fn start(options: Options) -> Result<Handle> {
        let shared = Arc::new(Shared::new(options.pace));
        let (ready, started) = mpsc::channel();
        let for_thread = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("deskhawk-overlay".into())
            .spawn(move || run(options, for_thread, ready))
            .map_err(|e| Error::Os(format!("could not start a thread: {e}")))?;
        match started.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok(Handle {
                shared,
                thread: Some(thread),
            }),
            Ok(Err(error)) => Err(error),
            Err(_) => {
                // Should it start after all, it stops at once.
                shared.mail.put(Command::Quit);
                Err(Error::Os("the overlay's thread did not start".into()))
            }
        }
    }

    /// Hand a command to the thread. Never blocks.
    pub fn send(&self, command: Command) {
        self.shared.steer(&command);
        self.shared.mail.put(command);
        if self.shared.wake_posted.swap(true, Ordering::AcqRel) {
            return;
        }
        if !self.shared.host.post(WM_WAKE) {
            self.shared.wake_posted.store(false, Ordering::Release);
        }
    }

    pub fn pointer_eta_ms(&self) -> u64 {
        self.shared.pointer().eta(self.shared.now()).ceil() as u64
    }

    pub fn alive(&self) -> bool {
        let finished = self
            .shared
            .finished
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        !*finished && !self.shared.broken.load(Ordering::Acquire)
    }

    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            capture_exclusion: self.shared.capture_exclusion.load(Ordering::Acquire),
            per_monitor_dpi: self.shared.per_monitor_dpi.load(Ordering::Acquire),
            bar_hotkey: self.shared.bar_hotkey.load(Ordering::Acquire),
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.send(Command::Quit);
        let finished = self
            .shared
            .finished
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (finished, _) = self
            .shared
            .finished_signal
            .wait_timeout_while(finished, STOP_TIMEOUT, |finished| !*finished)
            .unwrap_or_else(PoisonError::into_inner);
        let ended = *finished;
        drop(finished);
        // A thread that did not answer in time is left to end by itself, so
        // that dropping the overlay cannot hang the caller.
        if let (true, Some(thread)) = (ended, self.thread.take()) {
            let _ = thread.join();
        }
    }
}

/// Tells [`Handle::drop`] that the thread is done, however it ended.
struct Finished(Arc<Shared>);

impl Drop for Finished {
    fn drop(&mut self) {
        *self
            .0
            .finished
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
        self.0.finished_signal.notify_all();
    }
}

// ----------------------------------------------------------------- classes

/// Register the window classes, once for the process, and return the
/// module they belong to.
fn classes() -> Result<HINSTANCE> {
    // SAFETY: a null name asks for the handle of this executable.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map_err(|e| os("GetModuleHandleW", e))?
        .into();
    static REGISTERED: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            // SAFETY: loading a stock system cursor by its id.
            let arrow = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
            // SAFETY: a plain colour value; the brush lives as long as the class.
            let body = unsafe { CreateSolidBrush(colorref(Palette::STANDARD.bar_body)) };
            register(
                instance,
                crate::HOST_CLASS,
                host_proc,
                HBRUSH::default(),
                HCURSOR::default(),
            )?;
            register(
                instance,
                crate::WINDOW_CLASS,
                surface_proc,
                HBRUSH::default(),
                HCURSOR::default(),
            )?;
            register(
                instance,
                crate::TRAY_CLASS,
                tray::tray_proc,
                HBRUSH::default(),
                HCURSOR::default(),
            )?;
            register(instance, crate::BAR_CLASS, bar::bar_proc, body, arrow)
        })
        .clone()
        .map_err(Error::Os)?;
    Ok(instance)
}

fn register(
    instance: HINSTANCE,
    name: &str,
    procedure: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    background: HBRUSH,
    cursor: HCURSOR,
) -> std::result::Result<(), String> {
    let name_wide = wide(name);
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(procedure),
        hInstance: instance,
        hCursor: cursor,
        hbrBackground: background,
        lpszClassName: PCWSTR(name_wide.as_ptr()),
        ..Default::default()
    };
    // SAFETY: `class` is fully initialised; the system copies the name.
    if unsafe { RegisterClassExW(&class) } != 0 {
        return Ok(());
    }
    let error = windows::core::Error::from_thread();
    if error.code() == ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
        return Ok(());
    }
    Err(format!("RegisterClassExW({name}): {error}"))
}

/// The click-through windows: no mouse input, no activation, no closing from
/// outside, and a note to the thread when the display under them changes.
extern "system" fn surface_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    guarded(msg, || match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        // The system commands move, hide and close windows too.
        // The system would hide a window that is not to be redrawn.
        WM_CLOSE | WM_SYSCOMMAND | WM_SETREDRAW => LRESULT(0),
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            signal(SIGNAL_DISPLAY);
            LRESULT(0)
        }
        // SAFETY: forwarding the message we were given, unchanged.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    })
}

/// The hidden host window. It is a top-level window so that it hears about
/// display and work-area changes.
extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    guarded(msg, || match msg {
        WM_CLOSE | WM_SYSCOMMAND => LRESULT(0),
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            signal(SIGNAL_DISPLAY);
            LRESULT(0)
        }
        // Animation effects, high contrast, the text size, the work area:
        // the message does not always say which, and it is rare.
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => {
            signal(SIGNAL_SETTINGS);
            LRESULT(0)
        }
        // SAFETY: forwarding the message we were given, unchanged.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    })
}

/// The hidden window that receives wake messages and the hotkey.
struct Host {
    hwnd: HWND,
    hotkey: bool,
}

impl Host {
    fn create(instance: HINSTANCE) -> Result<Host> {
        let class = wide(crate::HOST_CLASS);
        // SAFETY: the class name is NUL-terminated and outlives the call.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| os("CreateWindowExW", e))?;
        Ok(Host {
            hwnd,
            hotkey: false,
        })
    }

    /// Register Ctrl+Alt+Shift+Space. False when another program holds it.
    fn register_hotkey(&mut self) -> bool {
        let keys = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
        // SAFETY: plain call on our own window.
        self.hotkey =
            unsafe { RegisterHotKey(Some(self.hwnd), HOTKEY_BAR, keys, VK_SPACE.0 as u32) }.is_ok();
        self.hotkey
    }

    /// True for the message of the hotkey this overlay registered. Without
    /// one it is from another program, which must not open the bar.
    fn is_hotkey(&self, msg: &MSG) -> bool {
        self.hotkey
            && msg.message == WM_HOTKEY
            && msg.hwnd == self.hwnd
            && msg.wParam.0 == HOTKEY_BAR as usize
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: our own window, on the thread that made it, released once.
        unsafe {
            if self.hotkey {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_BAR);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

// ---------------------------------------------------------------- monitors

fn monitors() -> Vec<Monitor> {
    extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the address of the Vec in `monitors`, which
        // outlives the enumeration and is touched by nothing else during it.
        let found = unsafe { &mut *(found.0 as *mut Vec<HMONITOR>) };
        // No system has this many. Pushing past it could ask for memory.
        if found.len() < found.capacity() {
            found.push(monitor);
        }
        true.into()
    }
    let mut found: Vec<HMONITOR> = Vec::with_capacity(64);
    // SAFETY: the callback runs only during this call, on this thread.
    let _ =
        unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut found as isize)) };
    found.into_iter().filter_map(monitor).collect()
}

fn monitor(handle: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a MONITORINFO with its size set, for the call to fill.
    if !unsafe { GetMonitorInfoW(handle, &mut info) }.as_bool() {
        return None;
    }
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: both pointers are to locals that outlive the call.
    if unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) }.is_err()
        || dpi == 0
    {
        dpi = 96;
    }
    let rect = |r: RECT| Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
    Some(Monitor {
        id: handle.0 as isize,
        rect: rect(info.rcMonitor),
        work: rect(info.rcWork),
        dpi,
        primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

// -------------------------------------------------------------- the thread

/// How often the mouse is looked at while the badge is shown. The badge is
/// click-through, so nothing tells it that the mouse is over it.
const HOVER_LOOK_MS: f64 = 100.0;

/// The mark as it is shown.
struct Mark {
    /// The word for its state: see [`style::mark_name`].
    name: &'static str,
    dpi: u32,
    look: u64,
    /// The picture of the state, and those of its loop after it.
    pictures: Vec<Rc<Sprite>>,
    /// Counts the changes. The eye changes in the same frame as the words.
    change: u64,
    alive: Option<AliveRun>,
    /// Where its hot pixel is on screen.
    at: (i32, i32),
}

impl Mark {
    fn pose(&self, now: f64) -> Pose {
        self.alive.map_or(Pose::default(), |run| {
            let (first, second, share) = run.pose(now, self.pictures.len());
            Pose {
                first: first as u8,
                second: second as u8,
                share: (share * 32.0).round() as u8,
            }
        })
    }

    fn picture(&self, now: f64) -> Picture {
        Picture::Mark {
            change: self.change,
            pose: self.pose(now),
        }
    }

    fn draw(&self, pose: Pose) -> Option<Cow<'_, Sprite>> {
        let first = self.pictures.get(pose.first as usize)?;
        let mut now = Cow::Borrowed(&**first);
        if let (Some(second), 1..) = (self.pictures.get(pose.second as usize), pose.share) {
            now = Cow::Owned(pack::mixed(first, second, pose.share as f64 / 32.0));
        }
        Some(now)
    }

    /// When it is drawn next.
    fn next(&self, now: f64) -> Option<f64> {
        self.alive.map(|run| run.next(now))
    }
}

/// A picture that is drawn once and shown until its content changes.
struct Kept {
    number: u64,
    dpi: u32,
    sprite: Sprite,
}

/// Where the mouse is, if the system says.
fn mouse() -> Option<(i32, i32)> {
    let mut at = POINT::default();
    // SAFETY: `at` is a valid POINT for the call to fill.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    Some((at.x, at.y))
}

/// Something is seen, or about to be.
fn is_there(presence: &Presence, now: f64) -> bool {
    presence.wanted() || presence.opacity(now) > 0.0 || presence.next(now).is_some()
}

/// Everything the overlay's thread owns. Fields are dropped top to bottom,
/// so the windows go before the host.
struct Stage {
    shared: Arc<Shared>,
    instance: HINSTANCE,
    exclude: bool,
    /// Exclusion was asked for, and the system does it.
    excludes: bool,
    lines: Option<Sender<String>>,
    monitors: Vec<Monitor>,
    /// Asks the system for them, and for the mouse.
    read_monitors: Box<dyn Fn() -> Vec<Monitor>>,
    mouse: Box<dyn Fn() -> Option<(i32, i32)>>,
    palette: Palette,
    theme: Theme,
    fonts: Fonts,
    pack: Pack,
    /// Counts the pictures drawn, to tell them apart.
    drawn: u64,
    /// Goes up when everything has to be drawn anew.
    look: u64,

    label: String,
    /// How far the pointer is on the way to its writing form.
    writing: Blend,
    /// It has written, and turns back when it is sent on or is gone.
    has_written: bool,
    /// The pointer with its name, for a side, a step of that way and how much
    /// of the name is there.
    pointer: Option<(Side, [u8; 2], Kept)>,
    /// The same with the name where it is by itself, to find the side.
    pointer_usual: Option<Kept>,

    pill_presence: Presence,
    status: Option<(State, String)>,
    pill: Option<(Kept, Rect)>,
    pill_changed: bool,
    /// The system refused to draw its text.
    pill_refused: bool,

    badge_presence: Presence,
    badge_says: Option<Badge>,
    /// The capsule, and the mark over it.
    badge: Option<(Kept, Rect)>,
    mark: Option<Mark>,
    /// The work area and the DPI of the monitor it is on.
    badge_on: Option<(Rect, u32)>,
    /// It is at the bottom, because the step is at its usual place.
    badge_low: bool,
    /// Until when the word "Stop" is there in a new session.
    word_until: Option<f64>,
    badge_changed: bool,
    badge_refused: bool,
    /// How much of the badge is out of the way of the mouse.
    aside: Presence,
    next_look: f64,

    outline: Outline,
    /// The rectangle the outline follows and the DPI it is drawn at.
    outline_at: Option<(Rect, u32)>,
    /// The control in it, if that is large enough for a sign.
    signed: Option<Rect>,
    /// The sign for how the step ended.
    sign: Option<Kept>,

    keys_presence: Presence,
    /// The names on the key caps.
    keys_say: Vec<String>,
    keys: Option<Kept>,

    /// Where the last step was: the pointer's target or the middle of the
    /// outline. The badge is on the monitor of that point.
    last_step: Option<(i32, i32)>,

    /// Something changed since the last frame.
    stale: bool,
    /// Put the windows back above other always-on-top windows.
    raise: bool,
    bar: Option<Bar>,
    layers: Layers,
    /// When the picture on screen is out of date, as far as time goes.
    due: Option<f64>,
    /// After the windows, because removing the icon can take a moment.
    tray: Option<TrayIcon>,
    make_tray: Box<dyn FnMut() -> Option<TrayIcon>>,
    /// What the icon should say. It is kept here because the icon's thread may
    /// not start, or end.
    tray_says: Option<Tray>,
    /// When to start that thread again, and how often that was planned since
    /// the last word on the icon.
    tray_retry: Option<f64>,
    tray_tries: usize,
    host: Host,
}

/// What the thread does next.
#[derive(Debug, PartialEq)]
enum Step {
    Quit,
    /// Another round at once.
    Again,
    /// Wait until the display has shown the frame just drawn.
    Frame,
    /// Wait for a message, at most until a moment.
    Wait(Option<f64>),
}

fn run(options: Options, shared: Arc<Shared>, ready: Sender<Result<()>>) {
    let _finished = Finished(Arc::clone(&shared));
    let mut stage = match Stage::new(options, shared) {
        Ok(stage) => stage,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    drop(ready);
    stage.run();
}

impl Stage {
    fn new(options: Options, shared: Arc<Shared>) -> Result<Stage> {
        let _ = BROKEN.try_with(|broken| broken.set(Arc::clone(&shared.broken)));
        // SAFETY: changes how this thread alone sees sizes and coordinates;
        // null means the system does not know this context.
        let before =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        shared
            .per_monitor_dpi
            .store(!before.0.is_null(), Ordering::Release);

        let instance = classes()?;
        let mut host = Host::create(instance)?;
        let exclude = options.exclude_from_capture;
        let excludes = exclude && surface::exclude_from_capture(host.hwnd);
        shared.capture_exclusion.store(excludes, Ordering::Release);
        let (lines, hotkey) = options
            .bar
            .map_or((None, false), |bar| (Some(bar.lines), bar.hotkey));
        shared
            .bar_hotkey
            .store(hotkey && host.register_hotkey(), Ordering::Release);
        shared
            .still
            .store(settings::animation_is_off(), Ordering::Release);
        shared.host.set(host.hwnd);

        let for_tray = Arc::clone(&shared);
        let on_stop = options.on_stop;
        let make_tray = Box::new(move || {
            let shared = Arc::clone(&for_tray);
            // So that the icon is not missing until the next command.
            let ended = Box::new(move || {
                shared.host.post(WM_WAKE);
            });
            let broken = Arc::clone(&for_tray.broken);
            TrayIcon::start(instance, on_stop.clone(), broken, ended)
        });

        let mut stage = Stage {
            shared,
            instance,
            exclude,
            excludes,
            lines,
            monitors: Vec::new(),
            read_monitors: Box::new(monitors),
            mouse: Box::new(mouse),
            palette: settings::read_palette(),
            theme: settings::app_theme(),
            fonts: Fonts::default(),
            pack: Pack::default(),
            drawn: 0,
            look: 0,
            label: String::new(),
            writing: Blend::default(),
            has_written: false,
            pointer: None,
            pointer_usual: None,
            pill_presence: Presence::default(),
            status: None,
            pill: None,
            pill_changed: false,
            pill_refused: false,
            badge_presence: Presence::badge(),
            badge_says: None,
            badge: None,
            mark: None,
            badge_on: None,
            badge_low: false,
            word_until: None,
            badge_changed: false,
            badge_refused: false,
            aside: Presence::default(),
            next_look: 0.0,
            outline: Outline::default(),
            outline_at: None,
            signed: None,
            sign: None,
            keys_presence: Presence::keys(),
            keys_say: Vec::new(),
            keys: None,
            last_step: None,
            stale: false,
            raise: false,
            bar: None,
            tray: None,
            make_tray,
            tray_says: None,
            tray_retry: None,
            tray_tries: 0,
            layers: Layers::new(Box::new(move || {
                Surface::create(instance, exclude).map(|new| Box::new(new) as Box<dyn Window>)
            })),
            due: None,
            host,
        };
        stage.refresh_monitors();
        Ok(stage)
    }

    fn run(&mut self) {
        loop {
            self.pump();
            match self.step() {
                Step::Quit => return,
                Step::Again => {}
                Step::Frame => wait_for_frame(),
                Step::Wait(until) => {
                    wait_for_message(until.map(|at| (at - self.shared.now()).max(0.0)));
                }
            }
        }
    }

    /// Do everything there is to do now, and say what to wait for.
    fn step(&mut self) -> Step {
        self.heed_signals();
        self.shared.wake_posted.store(false, Ordering::Release);
        let now = self.shared.now();
        for command in self.shared.mail.take() {
            if matches!(command, Command::Quit) {
                return Step::Quit;
            }
            self.apply(command, now);
        }
        self.keep_tray(now);
        let is_due = |at: Option<f64>| at.is_some_and(|at| at <= now);
        if is_due(self.layers.retry()) {
            self.pill_changed |= self.pill_refused;
            self.badge_changed |= self.badge_refused;
        }
        if is_due(self.word_until) {
            self.word_until = None;
            self.badge_changed = true;
        }
        if self.has_written && self.shared.pointer().opacity(now) <= 0.0 {
            self.write(false, now);
        }
        self.lay_out(now);
        self.put_badge(now);
        self.look_for_the_mouse(now);
        if self.stale || is_due(self.due) || is_due(self.layers.retry()) {
            self.render(now);
        }
        self.due = self.next(now);
        // A call to the system can bring a message right to a window, past the
        // queue. What it left has been seen by nobody, and no wait ends for it.
        if self.has_news() {
            return Step::Again;
        }
        match self.due {
            Some(due) if due <= now => Step::Frame,
            due => {
                // The mark's loop wakes often enough to look at the mouse.
                let look = self.badge_is_shown(now) && !self.is_alive(now);
                let look = look.then_some(self.next_look);
                let retry = motion::sooner(self.layers.retry(), self.tray_retry);
                Step::Wait(motion::sooner(motion::sooner(due, look), retry))
            }
        }
    }

    /// Something changed that no frame has shown yet.
    fn has_news(&self) -> bool {
        there_are_signals() || self.stale || self.pill_changed || self.badge_changed
    }

    /// Lay out the pill and the badge if they changed. Once for all commands
    /// that came together: only the last text is ever seen.
    fn lay_out(&mut self, now: f64) {
        if !self.pill_changed && !self.badge_changed {
            return;
        }
        // First, because another set of monitors changes both of them.
        self.refresh_monitors();
        if std::mem::take(&mut self.pill_changed) {
            self.lay_out_pill();
        }
        if std::mem::take(&mut self.badge_changed) {
            self.lay_out_badge(now);
        }
    }

    /// When anything on screen changes by the passing of time.
    fn next(&self, now: f64) -> Option<f64> {
        let badge = self.badge_is_shown(now);
        [
            self.pill_presence.next(now),
            self.badge_presence.next(now),
            self.aside.next(now),
            self.outline.next(now),
            self.keys_presence.next(now),
            self.writing.next(now),
            self.word_until.filter(|_| badge),
            self.mark
                .as_ref()
                .filter(|_| badge)
                .and_then(|mark| mark.next(now)),
        ]
        .into_iter()
        .fold(self.shared.pointer().next(now), motion::sooner)
    }

    /// Handle the window messages that are waiting, up to [`MOST_MESSAGES`].
    /// The next wait returns at once when there are more.
    fn pump(&mut self) {
        let mut msg = MSG::default();
        for _ in 0..MOST_MESSAGES {
            // SAFETY: `msg` is a valid MSG to fill and read; this is the
            // thread that owns the windows.
            if !unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                return;
            }
            match msg.message {
                // The overlay ends by a command. This is from another program,
                // which must not take the badge and the way to stop away.
                WM_QUIT => {}
                // The hotkey opens the bar, and closes it when it is open.
                _ if self.host.is_hotkey(&msg) => match self.bar {
                    Some(_) => self.close_bar(),
                    None => self.open_bar(),
                },
                // SAFETY: passing on a message this thread just received.
                _ => unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
        }
    }

    /// Act on the notes the window procedures left.
    fn heed_signals(&mut self) {
        let signals =
            take_signals(SIGNAL_DISPLAY | SIGNAL_SETTINGS | SIGNAL_BAR_ENTER | SIGNAL_BAR_CLOSE);
        if signals & SIGNAL_SETTINGS != 0 {
            let still = settings::animation_is_off();
            self.shared.still.store(still, Ordering::Release);
            // The system's font can be another one now, or larger.
            self.fonts.forget();
            self.palette = settings::read_palette();
            self.theme = settings::app_theme();
            self.forget_pictures();
        }
        if signals & (SIGNAL_DISPLAY | SIGNAL_SETTINGS) != 0 {
            self.refresh_monitors();
            self.pill_changed = true;
            self.badge_changed = true;
        }
        if signals & SIGNAL_BAR_ENTER != 0 {
            let line = self.bar.as_ref().map(Bar::line).unwrap_or_default();
            self.close_bar();
            if let (false, Some(lines)) = (line.is_empty(), &self.lines) {
                let _ = lines.send(line);
            }
        } else if signals & SIGNAL_BAR_CLOSE != 0 {
            self.close_bar();
        }
    }

    fn apply(&mut self, command: Command, now: f64) {
        let tempo = self.shared.tempo();
        self.stale = true;
        match command {
            // The pointer itself was sent off by the caller's thread: see
            // `Shared::steer`.
            Command::PointerTo(x, y) | Command::PointerDragTo(x, y) => {
                if !self.layers.has(Id::Pointer) {
                    self.refresh_monitors();
                }
                self.step_at((x, y));
                if self.has_written {
                    self.write(false, now);
                }
                self.raise = true;
            }
            Command::PointerClick(..) | Command::PointerScroll(..) => self.raise = true,
            Command::PointerHide => self.write(false, now),
            Command::PointerWriting(true) => self.write(true, now),
            // The other form is larger and would cover what was written.
            Command::PointerWriting(false) => self.has_written = true,
            Command::PointerLabel(label) => {
                if self.label != label {
                    self.label = label;
                    self.pointer = None;
                    self.pointer_usual = None;
                }
            }
            Command::Status(state, text) => {
                self.status = Some((state, text));
                self.pill_changed = true;
                self.pill_presence.show(now, tempo);
                self.raise = true;
            }
            Command::StatusHide => self.pill_presence.hide(now, tempo),
            Command::Badge(badge) => {
                self.badge_says = Some(badge);
                self.badge_changed = true;
                if !self.badge_presence.wanted() {
                    self.next_look = now;
                    self.word_until = Some(now + style::STOP_WORD_MS);
                }
                self.badge_presence.show(now, tempo);
                self.raise = true;
            }
            Command::BadgeHide => self.badge_presence.hide(now, tempo),
            Command::Outline(rect) => {
                self.refresh_monitors();
                let middle = (rect.x + rect.w / 2, rect.y + rect.h / 2);
                let place = layout::outline_place(rect, &self.monitors);
                self.sign = None;
                match place {
                    Some(place) => {
                        self.signed = Some(rect).filter(|_| layout::has_sign(rect, place.1));
                        let same = self.outline_at.replace(place) == Some(place);
                        self.outline.show(same, now, tempo);
                        self.step_at(middle);
                        self.raise = true;
                    }
                    None => self.outline.presence.hide(now, tempo),
                }
            }
            Command::OutlineEnd(outcome) => {
                if self.outline.presence.wanted() {
                    self.sign = None;
                    self.outline.end(outcome, now, tempo);
                }
            }
            Command::OutlineHide => self.outline.presence.hide(now, tempo),
            Command::Keys(chord) => {
                let names = layout::key_names(&chord);
                if names.is_empty() {
                    self.keys_presence.hide(now, tempo);
                } else {
                    if self.keys_say != names {
                        self.keys_say = names;
                        self.keys = None;
                    }
                    self.keys_presence.show(now, tempo);
                    self.keys_presence
                        .hide_at(now + style::KEYS_ENTER_MS + style::KEYS_HOLD_MS);
                    self.raise = true;
                }
            }
            Command::KeysHide => self.keys_presence.hide(now, tempo),
            Command::Tray(tray) => {
                if let Some(icon) = &self.tray {
                    icon.set(tray.clone());
                }
                self.tray_says = tray;
                // `keep_tray` does the rest, and starts at once.
                self.tray_tries = 0;
                self.tray_retry = Some(now);
            }
            Command::Clear => {
                self.pill_presence.hide(now, tempo);
                self.badge_presence.hide(now, tempo);
                self.outline.presence.hide(now, tempo);
                self.keys_presence.hide(now, tempo);
                self.write(false, now);
                self.last_step = None;
            }
            Command::BarOpen => self.open_bar(),
            Command::BarClose => self.close_bar(),
            Command::Quit => {}
        }
    }

    /// See to it that there is a thread for the icon while one is wanted. When
    /// it does not start, or has ended, that is tried again after a while, for
    /// as long as it takes.
    fn keep_tray(&mut self, now: f64) {
        if self.tray.as_ref().is_some_and(TrayIcon::has_ended) {
            self.tray = None;
            if self.tray_retry.is_none() {
                self.plan_tray(now);
            }
        }
        if self.tray.is_some() || self.tray_says.is_none() {
            self.tray_retry = None;
        }
        if self.tray_retry.is_none_or(|at| at > now) {
            return;
        }
        self.tray = (self.make_tray)();
        match &self.tray {
            Some(icon) => {
                icon.set(self.tray_says.clone());
                self.tray_retry = None;
            }
            None => self.plan_tray(now),
        }
    }

    fn plan_tray(&mut self, now: f64) {
        self.tray_retry = Some(now + f64::from(retry_wait(self.tray_tries)));
        self.tray_tries = self.tray_tries.saturating_add(1);
    }

    /// Send the pointer on the way to its writing form or back. One that is
    /// not on screen changes at once.
    fn write(&mut self, on: bool, now: f64) {
        self.has_written = false;
        let pointer = self.shared.pointer();
        let seen = pointer.opacity(now) > 0.0;
        let length = if seen && !self.shared.tempo().still {
            style::WRITING_MS
        } else {
            0.0
        };
        self.writing.head_for(f64::from(on), now, length);
    }

    /// A step is at this point. The badge and the pill go with it to another
    /// monitor.
    fn step_at(&mut self, point: (i32, i32)) {
        let monitor = |stage: &Stage, at: Option<(i32, i32)>| {
            at.and_then(|(x, y)| layout::monitor_at(&stage.monitors, x, y))
                .map(|monitor| monitor.id)
        };
        let before = monitor(self, self.last_step);
        self.last_step = Some(point);
        if before != monitor(self, self.last_step) {
            self.badge_changed = true;
            self.pill_changed = true;
        }
    }

    fn open_bar(&mut self) {
        if let Some(bar) = &self.bar {
            bar.focus();
            return;
        }
        if self.lines.is_none() {
            return;
        }
        self.refresh_monitors();
        if let Some(monitor) = self.active_monitor() {
            let area = layout::bar_rect(monitor.work, monitor.dpi);
            let shared = &self.shared;
            let made = |excluded: bool| {
                if !excluded {
                    shared.capture_exclusion.store(false, Ordering::Release);
                }
            };
            self.bar = Bar::open(area, monitor.dpi, self.instance, self.exclude, &made);
            self.note_exclusion();
        }
    }

    fn close_bar(&mut self) {
        self.bar = None;
        self.note_exclusion();
        // Closing the window makes it say it lost the keyboard: not news.
        take_signals(SIGNAL_BAR_ENTER | SIGNAL_BAR_CLOSE);
    }

    /// Read the monitors again and lay everything out anew if any changed.
    fn refresh_monitors(&mut self) {
        let monitors = (self.read_monitors)();
        if monitors != self.monitors {
            *self
                .shared
                .monitors
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = monitors.clone();
            if !layout::same_screens(&self.monitors, &monitors) {
                // The control an outline is around can be anywhere now, and
                // has another size at another scale.
                self.outline = Outline::default();
                self.outline_at = None;
            }
            self.monitors = monitors;
            let mut dpis: Vec<u32> = self.monitors.iter().map(|m| m.dpi).collect();
            dpis.sort_unstable();
            dpis.dedup();
            self.pack.prepare(&dpis);
            // They are kept by DPI, and nothing else lets one go.
            self.fonts.forget();
            self.forget_pictures();
        }
    }

    /// Draw everything again: sizes, places or colours are others now.
    fn forget_pictures(&mut self) {
        self.look += 1;
        self.pointer = None;
        self.pointer_usual = None;
        self.sign = None;
        self.keys = None;
        self.pill = None;
        self.badge = None;
        self.pill_changed = true;
        self.badge_changed = true;
        self.stale = true;
    }

    fn dpi_at(&self, x: i32, y: i32) -> u32 {
        layout::monitor_at(&self.monitors, x, y).map_or(96, |m| m.dpi)
    }

    /// The monitor the pill and the bar belong on: the one the tool's
    /// pointer is on, or else the one with the window the person is using.
    fn active_monitor(&self) -> Option<Monitor> {
        match self.shared.pointer().target() {
            Some((x, y)) => {
                layout::monitor_at(&self.monitors, x.round() as i32, y.round() as i32).copied()
            }
            None => self.front_monitor(),
        }
    }

    /// The monitor with the window the person is using, or else the primary
    /// one.
    fn front_monitor(&self) -> Option<Monitor> {
        // SAFETY: no arguments; the result may be null and is only compared.
        let front = unsafe { GetForegroundWindow() };
        // SAFETY: takes any window handle; gives null for none or a dead one.
        let under = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONULL) }.0 as isize;
        let by_window = self.monitors.iter().find(|m| under != 0 && m.id == under);
        by_window
            .or_else(|| self.monitors.iter().find(|m| m.primary))
            .or(self.monitors.first())
            .copied()
    }

    /// The monitor the badge belongs on: the one of the last step, or else
    /// the one the person is using.
    fn badge_monitor(&self) -> Option<Monitor> {
        match self.last_step {
            Some((x, y)) => layout::monitor_at(&self.monitors, x, y).copied(),
            None => self.front_monitor(),
        }
    }

    /// Draw a picture and give it its number. `None` when the system refused
    /// some of its text: without its words it is not kept.
    fn keep(&mut self, dpi: u32, draw: impl FnOnce(&Ink<'_>) -> Sprite) -> Option<Kept> {
        self.fonts.take_refused();
        let sprite = draw(&self.ink(dpi));
        if self.fonts.take_refused() {
            return None;
        }
        self.drawn += 1;
        Some(Kept {
            number: self.drawn,
            dpi,
            sprite,
        })
    }

    /// Something that should be seen now has no picture, because the system
    /// refused it.
    fn misses(&self, now: f64) -> bool {
        let shown = |presence: &Presence| presence.wanted() || presence.opacity(now) > 0.0;
        let pointer = self.pointer.is_none() || self.pointer_usual.is_none();
        let sign =
            self.signed.is_some() && self.outline_at.is_some() && self.outline.outcome.is_some();
        (self.pill_refused && shown(&self.pill_presence))
            || (self.badge_refused && shown(&self.badge_presence))
            || (pointer && self.shared.pointer().opacity(now) > 0.0)
            || (sign && self.sign.is_none() && self.outline.presence.opacity(now) > 0.0)
            || (self.keys.is_none() && shown(&self.keys_presence))
    }

    fn ink(&self, dpi: u32) -> Ink<'_> {
        Ink {
            dpi,
            palette: &self.palette,
            text: &self.fonts,
            theme: self.theme,
            pack: Some(&self.pack),
        }
    }

    /// Draw the pill's picture for the current status and decide its place.
    fn lay_out_pill(&mut self) {
        let Some((state, text)) = self.status.clone() else {
            return;
        };
        self.stale = true;
        self.pill_refused = false;
        let Some(monitor) = self.active_monitor() else {
            // There can be none for a moment, while monitors change.
            self.pill = None;
            self.pill_refused = true;
            return;
        };
        let line = if text.is_empty() {
            state.label()
        } else {
            text.as_str()
        };
        let room = layout::pill_text_room(monitor.work.w, monitor.dpi);
        let kept = self.keep(monitor.dpi, |ink| sprite::pill(state, line, room, ink));
        let Some(kept) = kept else {
            // The one before says something else.
            self.pill = None;
            self.pill_refused = true;
            return;
        };
        let place = layout::pill_rect(monitor.work, kept.sprite.body.w, monitor.dpi);
        let same = |(before, at): &(Kept, Rect)| *at == place && before.sprite == kept.sprite;
        if !self.pill.as_ref().is_some_and(same) {
            self.pill = Some((kept, place));
        }
    }

    /// Draw the capsule for what the badge says, and set the mark's state.
    fn lay_out_badge(&mut self, now: f64) {
        let Some(says) = self.badge_says.clone() else {
            return;
        };
        self.stale = true;
        self.badge_refused = false;
        let Some(monitor) = self.badge_monitor() else {
            self.badge = None;
            self.mark = None;
            self.badge_refused = true;
            return;
        };
        let (work, dpi) = (monitor.work, monitor.dpi);
        let room = layout::badge_room(work.w, dpi);
        let new = self.word_until.is_some_and(|until| now < until);
        let says = sprite::says(&says, new);
        let least = layout::dp(style::CAPSULE_LEAST, dpi);
        let mut kept = self.keep(dpi, |ink| sprite::capsule(&says, least, room, ink));
        // One that needs a little less room each time would only fidget.
        let before = match &self.badge {
            Some((before, _)) if before.dpi == dpi && self.badge_is_shown(now) => {
                before.sprite.body.w.min(room)
            }
            _ => 0,
        };
        let spare = kept.as_ref().map_or(0, |kept| before - kept.sprite.body.w);
        if spare > 0 && spare < layout::dp(style::CAPSULE_SLACK, dpi) {
            kept = self.keep(dpi, |ink| sprite::capsule(&says, before, room, ink));
        }
        let Some(kept) = kept else {
            self.badge = None;
            self.badge_refused = true;
            return;
        };
        self.badge_on = Some((work, dpi));
        let at = layout::badge_at(work, self.badge_low, dpi);
        let place = layout::capsule_rect(at, kept.sprite.body.w, dpi);
        let same = |(before, at): &(Kept, Rect)| *at == place && before.sprite == kept.sprite;
        if !self.badge.as_ref().is_some_and(same) {
            self.badge = Some((kept, place));
        }
        self.set_mark(says.state, at, dpi, now);
    }

    /// Put the badge at the bottom while a step is at its usual place, and back
    /// when it is not. It comes in anew there. While the pointer goes back to
    /// the mark both stay where they are, so that it gets there.
    fn put_badge(&mut self, now: f64) {
        if !self.badge_presence.wanted() {
            return;
        }
        let (Some((kept, _)), Some((work, dpi))) = (&self.badge, self.badge_on) else {
            return;
        };
        let w = kept.sprite.body.w;
        let keys = is_there(&self.keys_presence, now).then(|| match &self.keys {
            Some(kept) => (kept.sprite.body.w, kept.sprite.body.h),
            None => (
                layout::dp(3.0 * style::KEY_LEAST, dpi),
                layout::dp(style::KEY_HEIGHT, dpi),
            ),
        });
        let area = |low: bool| {
            let at = layout::badge_at(work, low, dpi);
            let badge = layout::mark_rect(at, dpi).union(&layout::capsule_rect(at, w, dpi));
            keys.map_or(badge, |size| {
                badge.union(&layout::keys_rect(at, low, size, dpi))
            })
        };
        let low = if self.shared.pointer().is_going_back(now) {
            self.badge_low
        } else {
            layout::badge_is_low(
                self.badge_low,
                area(false),
                area(true),
                &self.in_the_way(now),
            )
        };
        let at = layout::badge_at(work, low, dpi);
        if low != self.badge_low {
            self.badge_low = low;
            let place = layout::capsule_rect(at, w, dpi);
            if let Some((_, there)) = &mut self.badge {
                *there = place;
            }
            if let Some(mark) = &mut self.mark {
                mark.at = at;
            }
            self.badge_presence = Presence::badge();
            self.badge_presence.show(now, self.shared.tempo());
            self.stale = true;
        }
        let middle = at.1 + layout::dp(style::MARK_CENTRE[1], dpi);
        *self
            .shared
            .mark
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((f64::from(at.0), f64::from(middle)));
    }

    /// What of a step the badge should not lie over, and how much it matters:
    /// most of all what the pointer is on.
    fn in_the_way(&self, now: f64) -> Vec<(Rect, u32)> {
        let mut all = Vec::new();
        if let Some(target) = self.shared.pointer().target() {
            let (x, y) = whole(target);
            let dpi = self.dpi_at(x, y);
            let pointer = match &self.pointer_usual {
                Some(kept) if kept.dpi == dpi => kept.sprite.body_at_point(x, y),
                _ => {
                    let [up, across] = [style::POINTER_UP, 2.0 * style::POINTER_ACROSS]
                        .map(|v| layout::dp(v, dpi));
                    Rect::new(x, y - up, across, 2 * up)
                }
            };
            all.push((pointer.union(&Rect::new(x, y, 1, 1)), 4));
        }
        if let Some((rect, dpi)) = self
            .outline_at
            .filter(|_| is_there(&self.outline.presence, now))
        {
            all.push((rect.grown(layout::outline_reach(dpi)), 1));
            // Room for the sign is kept from the start.
            let side = layout::dp(style::OUTCOME_MARK, dpi);
            all.extend(self.sign_at((side, side)).map(|sign| (sign, 2)));
        }
        if let Some((_, at)) = &self.pill {
            if is_there(&self.pill_presence, now) {
                all.push((*at, 2));
            }
        }
        all
    }

    fn set_mark(&mut self, state: State, at: (i32, i32), dpi: u32, now: f64) {
        let name = style::mark_name(state);
        let key = (name, dpi, self.look);
        if let Some(mark) = &mut self.mark {
            mark.at = at;
            if (mark.name, mark.dpi, mark.look) == key {
                return;
            }
        }
        let shown = self.badge_presence.opacity(now) > 0.0;
        let still = self.shared.tempo().still;
        let old = self.mark.take();
        let pictures = sprite::mark(state, &self.ink(dpi));
        let mut mark = Mark {
            name,
            dpi,
            look: self.look,
            change: old.as_ref().map_or(0, |old| old.change + 1),
            alive: (state == State::Acting && pictures.len() > 1 && !still)
                .then_some(AliveRun { start: now }),
            pictures,
            at,
        };
        // When only the look changed, a loop goes on where it was.
        if let Some(old) = old.filter(|old| shown && old.dpi == dpi && old.name == name) {
            mark.alive = mark.alive.and(old.alive).or(mark.alive);
        }
        self.mark = Some(mark);
    }

    /// The mark's loop is running on screen.
    fn is_alive(&self, now: f64) -> bool {
        self.badge_is_shown(now) && self.mark.as_ref().is_some_and(|mark| mark.alive.is_some())
    }

    /// The areas of the mark and of the capsule.
    fn badge_areas(&self) -> Option<[Rect; 2]> {
        let (_, capsule) = self.badge.as_ref()?;
        let mark = self.mark.as_ref()?;
        Some([layout::mark_rect(mark.at, mark.dpi), *capsule])
    }

    fn badge_is_shown(&self, now: f64) -> bool {
        self.badge.is_some() && self.badge_presence.opacity(now) > 0.0
    }

    /// Let the badge fade when the person's mouse is over it.
    fn look_for_the_mouse(&mut self, now: f64) {
        if now < self.next_look || !self.badge_is_shown(now) {
            return;
        }
        self.next_look = now + HOVER_LOOK_MS;
        let over = (self.mouse)().zip(self.badge_areas());
        let over = over.is_some_and(|((x, y), areas)| {
            let mouse = Rect::new(x, y, 1, 1);
            areas.iter().any(|area| area.intersect(&mouse).is_some())
        });
        if over != self.aside.wanted() {
            let tempo = self.shared.tempo();
            if over {
                self.aside.show(now, tempo);
            } else {
                self.aside.hide(now, tempo);
            }
            self.stale = true;
        }
    }

    /// Draw the pictures that are kept and not there yet.
    fn prepare(&mut self, now: f64) {
        let pointer = self.shared.pointer();
        if pointer.opacity(now) > 0.0 {
            let (x, y) = whole(pointer.position(now));
            let monitor = layout::monitor_at(&self.monitors, x, y).copied();
            let dpi = monitor.map_or(96, |monitor| monitor.dpi);
            let label = self.label.clone();
            if self.pointer_usual.as_ref().is_none_or(|p| p.dpi != dpi) {
                let side = Side::default();
                self.pointer_usual =
                    self.keep(dpi, |ink| sprite::pointer(&label, side, 0.0, 1.0, ink));
                self.pointer = None;
            }
            let side = match (&self.pointer_usual, monitor) {
                (Some(usual), Some(monitor)) => {
                    sprite::side_at(x, y, &usual.sprite, monitor.rect, dpi)
                }
                _ => Side::default(),
            };
            // A dozen steps are enough for so short a way, also for the name.
            let step = |share: f64| (share * 12.0).round() as u8;
            let steps = [step(self.writing.at(now)), step(pointer.name(now))];
            let same = |(at, there, _): &(Side, [u8; 2], Kept)| (*at, *there) == (side, steps);
            if !self.pointer.as_ref().is_some_and(same) {
                let [writing, named] = steps.map(|step| step as f64 / 12.0);
                let kept = self.keep(dpi, |ink| {
                    sprite::pointer(&label, side, writing, named, ink)
                });
                self.pointer = kept.map(|kept| (side, steps, kept));
            }
        }
        if let (Some((_, dpi)), Some(outcome), None) =
            (self.outline_at, self.outline.outcome, &self.sign)
        {
            if self.signed.is_some() {
                self.sign = self.keep(dpi, |ink| sprite::sign(outcome, ink));
            }
        }
        // Key caps go with the badge.
        let dpi = self.badge_monitor().map_or(96, |monitor| monitor.dpi);
        let has = !self.keys_say.is_empty();
        if has && self.keys.as_ref().is_none_or(|kept| kept.dpi != dpi) {
            let names = self.keys_say.clone();
            self.keys = self.keep(dpi, |ink| sprite::keys(&names, ink));
        }
    }

    /// Where the sign for how the step ended is, at this size. `None` for a
    /// control that is too small for one.
    fn sign_at(&self, size: (i32, i32)) -> Option<Rect> {
        let ((rect, dpi), control) = (self.outline_at?, self.signed?);
        let (x, y) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
        let screen = layout::monitor_at(&self.monitors, x, y)?.rect;
        Some(layout::sign_rect(control, size, screen, dpi))
    }

    /// What should be on screen at `now`, back to front.
    fn compose(&self, now: f64) -> Vec<Item> {
        let mut items = Vec::new();
        let screen = layout::whole_screen(&self.monitors);
        // What is off every monitor needs no window, and what is larger than
        // any picture can be is not drawn.
        let seen =
            |area: &Rect| area.intersect(&screen).is_some() && pixels(area.w, area.h).is_some();
        let mut add = |id: Id, area: Rect, opacity: f64, picture: Picture, dpi: u32| {
            let opacity = opacity_byte(opacity);
            if opacity > 0 && seen(&area) {
                items.push(Item {
                    id,
                    area,
                    opacity,
                    picture,
                    dpi,
                    look: self.look,
                });
            }
        };
        let pointer = self.shared.pointer();

        if let Some((rect, dpi)) = self.outline_at {
            let opacity = self.outline.presence.opacity(now);
            let end = self.outline.outcome;
            // Nothing else closes, so nothing else is drawn again for it.
            let closed = match end {
                Some(Outcome::Confirmed) => (self.outline.closed(now) * 32.0).round() as u8,
                _ => 0,
            };
            for (i, piece) in layout::outline_pieces(rect, dpi).into_iter().enumerate() {
                let piece = layout::short_of_a_monitor(piece, &self.monitors);
                add(
                    Id::Outline(i as u8),
                    piece,
                    opacity,
                    Picture::Outline(rect, end, closed),
                    dpi,
                );
            }
        }

        for (place, trail) in pointer.trails(now).into_iter().enumerate() {
            let Some(trail) = trail else {
                continue;
            };
            let (x, y) = whole(trail.to);
            let dpi = self.dpi_at(x, y);
            let line = layout::trail_on(screen, trail.from, trail.head, trail.to, dpi);
            let Some(line) = line else {
                continue;
            };
            let opacity = trail.opacity * pointer.opacity(now);
            for (i, piece) in line.pieces.into_iter().enumerate() {
                // A piece shows the line as far as the pointer has come, but
                // no further than its own far end, so that a finished piece is
                // not drawn again for each frame.
                let Some(head) = head_in(piece, line.from, line.head) else {
                    continue;
                };
                let picture = Picture::Trail {
                    id: trail.id,
                    from: line.from,
                    head,
                    to: trail.to,
                };
                let piece = layout::short_of_a_monitor(piece, &self.monitors);
                let id = Id::Trail(place as u8, i as u8);
                add(id, piece, opacity, picture, dpi);
            }
        }

        if let Some(kept) = &self.sign {
            if let Some(at) = self.sign_at((kept.sprite.body.w, kept.sprite.body.h)) {
                let area = kept.sprite.at_body(at.x, at.y);
                let opacity = self.outline.presence.opacity(now) * self.outline.sign(now);
                let picture = Picture::Kept(kept.number);
                add(Id::Sign, area, opacity, picture, kept.dpi);
            }
        }

        for (i, pulse) in pointer.pulses(now).into_iter().enumerate() {
            let Some(pulse) = pulse else {
                continue;
            };
            let (x, y) = whole((pulse.x, pulse.y));
            let dpi = self.dpi_at(x, y);
            let reach = sprite::pulse_reach(dpi);
            let area = Rect::new(x - reach, y - reach, 2 * reach + 1, 2 * reach + 1);
            let (progress, opacity) = if pulse.still {
                (1.0, 1.0)
            } else {
                (pulse.progress, 1.0 - pulse.progress)
            };
            let picture = Picture::Pulse {
                progress,
                right: pulse.right,
            };
            let opacity = pointer.opacity(now) * opacity;
            add(Id::Pulse(i as u8), area, opacity, picture, dpi);
        }
        if let Some(scroll) = pointer.scrolling(now) {
            let (x, y) = whole((scroll.x, scroll.y));
            let dpi = self.dpi_at(x, y);
            let reach = sprite::scroll_reach(dpi);
            let area = Rect::new(x - reach, y - reach, 2 * reach + 1, 2 * reach + 1);
            let picture = Picture::Scroll {
                turns: scroll.turns,
                progress: scroll.progress,
                still: scroll.still,
            };
            add(Id::Scroll, area, pointer.opacity(now), picture, dpi);
        }

        if let Some((_, _, kept)) = &self.pointer {
            let (x, y) = whole(pointer.position(now));
            let dip = layout::dp(style::PULSE_DIP * pointer.dip(now), kept.dpi);
            let area = kept.sprite.at_point(x, y + dip);
            let picture = Picture::Kept(kept.number);
            add(Id::Pointer, area, pointer.opacity(now), picture, kept.dpi);
        }

        if let Some((kept, at)) = &self.pill {
            let area = kept.sprite.at_body(at.x, at.y);
            let opacity = self.pill_presence.opacity(now);
            add(
                Id::Pill,
                area,
                opacity,
                Picture::Kept(kept.number),
                kept.dpi,
            );
        }

        if let (Some(kept), Some(monitor)) = (&self.keys, self.badge_monitor()) {
            let size = (kept.sprite.body.w, kept.sprite.body.h);
            let at = layout::badge_at(monitor.work, self.badge_low, kept.dpi);
            let at = layout::keys_rect(at, self.badge_low, size, kept.dpi);
            let picture = Picture::Kept(kept.number);
            let opacity = self.keys_presence.opacity(now);
            let area = kept.sprite.at_body(at.x, at.y);
            add(Id::Keys, area, opacity, picture, kept.dpi);
        }

        if let Some((kept, at)) = &self.badge {
            let aside = self.aside.opacity(now) * (1.0 - style::BADGE_HOVER_OPACITY);
            let opacity = self.badge_presence.opacity(now) * (1.0 - aside);
            // It comes a little small and from outside.
            let entered = self.badge_presence.entered(now);
            let share = style::BADGE_SMALLEST + (1.0 - style::BADGE_SMALLEST) * entered;
            let slide = layout::dp(style::BADGE_SLIDE * (1.0 - entered), kept.dpi);
            let slide = if self.badge_low { slide } else { -slide };
            let all = match self.badge_areas() {
                Some([mark, capsule]) => mark.union(&capsule),
                None => *at,
            };
            let middle = (all.x + all.w / 2, all.y + all.h / 2);
            let coming = |area: Rect| layout::shrunk(area, middle, share).moved(0, slide);
            let area = coming(kept.sprite.at_body(at.x, at.y));
            add(
                Id::Badge,
                area,
                opacity,
                Picture::Kept(kept.number),
                kept.dpi,
            );
            if let Some(mark) = &self.mark {
                let area = mark.pictures.first().map_or(Rect::default(), |first| {
                    coming(first.at_point(mark.at.0, mark.at.1))
                });
                add(Id::Mark, area, opacity, mark.picture(now), mark.dpi);
            }
        }
        items
    }

    /// The pixels of an item. `None` when there is nothing to show after all.
    fn draw(&self, item: &Item) -> Option<Cow<'_, Sprite>> {
        let ink = self.ink(item.dpi);
        let sprite = match item.picture {
            Picture::Kept(_) => {
                let kept = match item.id {
                    Id::Pointer => self.pointer.as_ref().map(|(_, _, kept)| kept),
                    Id::Badge => self.badge.as_ref().map(|(kept, _)| kept),
                    Id::Pill => self.pill.as_ref().map(|(kept, _)| kept),
                    Id::Keys => self.keys.as_ref(),
                    Id::Sign => self.sign.as_ref(),
                    _ => None,
                };
                return kept.map(|kept| at_size(Cow::Borrowed(&kept.sprite), item.area));
            }
            Picture::Mark { pose, .. } => {
                let mark = self.mark.as_ref().and_then(|mark| mark.draw(pose));
                return mark.map(|mark| at_size(mark, item.area));
            }
            Picture::Outline(rect, end, closed) => {
                sprite::outline(item.area, rect, end, f64::from(closed) / 32.0, &ink)
            }
            Picture::Trail { from, head, to, .. } => sprite::trail(item.area, from, head, to, &ink),
            Picture::Pulse { progress, right } => sprite::pulse(progress, right, &ink),
            Picture::Scroll {
                turns,
                progress,
                still,
            } => sprite::scroll(turns, progress, still, &ink),
        };
        Some(Cow::Owned(sprite))
    }

    /// Bring the screen up to date.
    fn render(&mut self, now: f64) {
        self.stale = false;
        self.prepare(now);
        let items = self.compose(now);
        let missing = self.misses(now);
        let raise = std::mem::take(&mut self.raise);
        let mut layers = std::mem::take(&mut self.layers);
        let draw = |item: &Item| self.draw(item);
        layers.render(items, now, raise, missing, &draw, &|window| {
            // Said before the window is seen, not after.
            if !window.excluded() {
                self.shared
                    .capture_exclusion
                    .store(false, Ordering::Release);
            }
        });
        self.layers = layers;
        self.note_exclusion();
    }

    /// Tell the callers whether every window is left out of screen capture.
    fn note_exclusion(&self) {
        let bar = self.bar.as_ref().map(|bar| bar.excluded);
        let all = self.excludes && all_excluded(self.layers.excluded(), bar);
        self.shared.capture_exclusion.store(all, Ordering::Release);
    }
}

/// `bar` says it of the bar while that is open.
fn all_excluded(layers: bool, bar: Option<bool>) -> bool {
    layers && bar != Some(false)
}

impl Drop for Stage {
    fn drop(&mut self) {
        // Before the host window goes, so that nobody posts to a handle that
        // the system may give to another window.
        self.shared.host.clear();
    }
}

/// A picture at the size of its window. They differ while the badge comes in.
fn at_size(sprite: Cow<'_, Sprite>, area: Rect) -> Cow<'_, Sprite> {
    if (sprite.w, sprite.h) == (area.w, area.h) {
        sprite
    } else {
        Cow::Owned(pack::resized(&sprite, area.w, area.h))
    }
}

/// A point as whole pixels.
fn whole((x, y): (f64, f64)) -> (i32, i32) {
    (x.round() as i32, y.round() as i32)
}

/// The end of the line from `from` to `head` as `piece` sees it: `head`, or
/// where the line has left the piece for good. `None` before it gets there.
fn head_in(piece: Rect, from: (f64, f64), head: (f64, f64)) -> Option<(f64, f64)> {
    let (dx, dy) = (head.0 - from.0, head.1 - from.1);
    // The line's round end reaches this far ahead of its head.
    let spare = 16.0;
    let (start, way, low, high) = if dx.abs() >= dy.abs() {
        (from.0, dx, piece.x as f64, piece.right() as f64)
    } else {
        (from.1, dy, piece.y as f64, piece.bottom() as f64)
    };
    if way == 0.0 {
        return Some(head);
    }
    let end = start + way;
    let (enters, leaves) = if way > 0.0 {
        (low - spare, high + spare)
    } else {
        (high + spare, low - spare)
    };
    if (end - enters) * way.signum() < 0.0 {
        return None;
    }
    let share = ((leaves - start) / way).min(1.0);
    Some((from.0 + dx * share, from.1 + dy * share))
}

/// Sleep until a message arrives for this thread, or for at most this many
/// milliseconds.
fn wait_for_message(most: Option<f64>) {
    let most = most.map_or(INFINITE, |ms| ms.ceil().min(1e9) as u32);
    // SAFETY: no handles to wait for. The flag makes it also return for a
    // message that is already in the queue.
    let answer =
        unsafe { MsgWaitForMultipleObjectsEx(None, most, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    if answer == WAIT_FAILED {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Sleep until the compositor has shown the frame just drawn, so the next
/// one is drawn once per refresh of the display.
fn wait_for_frame() {
    let asked = Instant::now();
    // SAFETY: no arguments.
    let flushed = unsafe { DwmFlush() }.is_ok();
    if !flushed || asked.elapsed() < Duration::from_millis(1) {
        // No compositor clock to follow (or it did not wait): keep our own.
        std::thread::sleep(Duration::from_millis(4));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindow, IsWindowVisible, SendMessageW, PM_NOREMOVE, SC_CLOSE, SC_MAXIMIZE, SC_RESTORE,
    };

    use super::layers::tests::{paper, Script};
    use super::*;

    // Nothing here is shown on screen: the host window is never visible, and
    // all other windows are made of paper.

    /// A message that makes a window procedure panic.
    pub const WM_FAIL: u32 = WM_APP + 0x3FFF;

    /// The overlay's thread, with windows that are not on screen. Its time
    /// stands still until [`pass`] moves it, however slow the computer is.
    fn stage(script: &Rc<Script>) -> Stage {
        let mut stage = Stage::new(Options::default(), Arc::new(Shared::new(1.0))).expect("start");
        stage.shared.still.store(false, Ordering::Release);
        *stage.shared.held.lock().expect("a clock") = Some(1000.0);
        stage.layers = Layers::new(paper(script));
        stage.make_tray = Box::new(|| None);
        // Whatever system the tests run on.
        stage.excludes = true;
        take_signals(u32::MAX);
        stage
    }

    fn ask(stage: &mut Stage, command: Command) -> Step {
        stage.shared.steer(&command);
        stage.shared.mail.put(command);
        stage.step()
    }

    fn end(outcome: Outcome) -> Command {
        Command::OutlineEnd(outcome)
    }

    fn acting() -> Command {
        Command::Badge(Badge {
            state: State::Acting,
            text: "Clicking Save".into(),
            ..Badge::default()
        })
    }

    /// Longer than anything takes to come or to go.
    const SETTLED_MS: f64 = 240.0;

    fn pass(stage: &Stage, ms: f64) {
        let mut held = stage.shared.held.lock().expect("a clock");
        *held = held.map(|now| now + ms);
    }

    /// Go on until all is there and nothing is on its way.
    fn settle(stage: &mut Stage) {
        pass(stage, SETTLED_MS);
        assert_ne!(stage.step(), Step::Quit);
    }

    #[test]
    fn a_panic_in_a_window_procedure_stays_there_and_is_told() {
        let broken = Arc::new(AtomicBool::new(false));
        BROKEN.with(|own| own.set(Arc::clone(&broken)).expect("a fresh thread"));
        for procedure in [
            surface_proc,
            host_proc,
            tray::tray_proc,
            bar::bar_proc,
            bar::edit_proc,
        ] {
            broken.store(false, Ordering::Release);
            let answer = procedure(HWND::default(), WM_FAIL, WPARAM(0), LPARAM(0));
            assert_eq!(answer, LRESULT(0));
            assert!(broken.load(Ordering::Acquire));
        }
        let handle = Handle {
            shared: Arc::new(Shared::new(1.0)),
            thread: None,
        };
        assert!(handle.alive());
        handle.shared.broken.store(true, Ordering::Release);
        assert!(!handle.alive());
        handle.shared.broken.store(false, Ordering::Release);
        drop(Finished(Arc::clone(&handle.shared)));
        assert!(!handle.alive(), "its thread has ended");
    }

    /// What a window procedure answers to a message that is sent to it.
    fn answer(window: HWND, message: u32, wparam: usize) -> isize {
        // SAFETY: plain messages to our own window on this thread.
        unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(0))) }.0
    }

    #[test]
    fn no_message_from_another_program_moves_or_closes_a_window() {
        let instance = classes().expect("window classes");
        let host = Host::create(instance).expect("a hidden window");
        let surface = Surface::create(instance, false).expect("a hidden window");
        let class = wide(crate::BAR_CLASS);
        // SAFETY: the class is registered and its name NUL-terminated. The
        // window is never shown.
        let bar = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .expect("a hidden window");
        for window in [host.hwnd, surface.hwnd(), bar] {
            for (message, wparam) in [
                (WM_CLOSE, 0),
                (WM_SYSCOMMAND, SC_CLOSE as usize),
                (WM_SYSCOMMAND, SC_MAXIMIZE as usize),
                (WM_SYSCOMMAND, SC_RESTORE as usize),
            ] {
                assert_eq!(answer(window, message, wparam), 0);
                // SAFETY: plain queries on a window handle.
                let (there, seen) = unsafe {
                    let there = IsWindow(Some(window)).as_bool();
                    (there, IsWindowVisible(window).as_bool())
                };
                assert!(there && !seen, "{message:#x} {wparam:#x}");
            }
        }
        // SAFETY: our own window on this thread.
        unsafe { DestroyWindow(bar) }.expect("it goes");
        take_signals(u32::MAX);
        let click = answer(surface.hwnd(), WM_MOUSEACTIVATE, 0);
        assert_eq!(click, MA_NOACTIVATE as isize, "a click takes no focus");
        assert_eq!(
            answer(surface.hwnd(), WM_NCHITTEST, 0),
            HTTRANSPARENT as isize
        );
    }

    #[test]
    fn a_change_of_the_system_is_noted() {
        let none = HWND::default();
        take_signals(u32::MAX);
        for (procedure, message, note) in [
            (host_proc as Procedure, WM_DISPLAYCHANGE, SIGNAL_DISPLAY),
            (host_proc, WM_DPICHANGED, SIGNAL_DISPLAY),
            (host_proc, WM_SETTINGCHANGE, SIGNAL_SETTINGS),
            (host_proc, WM_SYSCOLORCHANGE, SIGNAL_SETTINGS),
            (surface_proc, WM_DISPLAYCHANGE, SIGNAL_DISPLAY),
            (surface_proc, WM_DPICHANGED, SIGNAL_DISPLAY),
        ] {
            procedure(none, message, WPARAM(0), LPARAM(0));
            assert_eq!(take_signals(u32::MAX), note, "{message:#x}");
        }
    }

    type Procedure = extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

    #[test]
    fn only_a_registered_hotkey_opens_the_bar() {
        let mut host = Host::create(classes().expect("window classes")).expect("a hidden window");
        let pressed = |host: &Host| MSG {
            hwnd: host.hwnd,
            message: WM_HOTKEY,
            wParam: WPARAM(HOTKEY_BAR as usize),
            ..Default::default()
        };
        assert!(
            !host.is_hotkey(&pressed(&host)),
            "it is from another program"
        );
        // As after a key was registered. Nothing is registered here.
        host.hotkey = true;
        assert!(host.is_hotkey(&pressed(&host)));
        let other = MSG {
            wParam: WPARAM(77),
            ..pressed(&host)
        };
        assert!(!host.is_hotkey(&other));
        host.hotkey = false;
    }

    #[test]
    fn a_flood_of_messages_does_not_keep_the_screen_waiting() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        for _ in 0..500 {
            assert!(stage.shared.host.post(WM_WAKE));
        }
        let waiting = || {
            let mut msg = MSG::default();
            // SAFETY: `msg` is valid to fill; nothing is taken.
            unsafe { PeekMessageW(&mut msg, None, WM_WAKE, WM_WAKE, PM_NOREMOVE) }.as_bool()
        };
        stage.pump();
        assert!(waiting(), "the rest comes after a frame");
        for _ in 0..500 / MOST_MESSAGES {
            stage.pump();
        }
        assert!(!waiting(), "and all of it comes");
    }

    #[test]
    fn a_moment_without_a_monitor_is_tried_again() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        stage.status = Some((State::Acting, "Test".into()));
        stage.badge_says = Some(Badge::default());
        let now = stage.shared.now();
        stage.pill_presence.show(now, stage.shared.tempo());
        stage.badge_presence.show(now, stage.shared.tempo());
        let monitors = std::mem::take(&mut stage.monitors);
        stage.lay_out_pill();
        stage.lay_out_badge(now);
        assert!(stage.pill.is_none() && stage.badge.is_none());
        assert!(stage.pill_refused && stage.badge_refused);
        stage.monitors = monitors;
        stage.pill_changed = false;
        stage.badge_changed = false;
        stage.render(now);
        let retry = stage.layers.retry().expect("another try");
        pass(&stage, (retry - now).ceil() + 5.0);
        stage.step();
        assert!(stage.pill.is_some() && stage.badge.is_some());
    }

    #[test]
    fn the_thread_of_the_overlay_says_when_it_fails_and_when_it_ends() {
        // A whole overlay that shows nothing.
        let overlay = Handle::start(Options::default()).expect("start");
        assert!(overlay.alive());
        assert!(overlay.shared.host.post(WM_FAIL));
        let asked = Instant::now();
        while overlay.alive() {
            assert!(asked.elapsed() < Duration::from_secs(5), "it is told");
            std::thread::sleep(Duration::from_millis(1));
        }
        let shared = Arc::clone(&overlay.shared);
        assert!(!*shared.finished.lock().expect("a flag"));
        drop(overlay);
        assert!(*shared.finished.lock().expect("a flag"));
    }

    #[test]
    fn nobody_posts_to_the_host_window_once_it_is_gone() {
        let script = Rc::new(Script::default());
        let stage = stage(&script);
        let handle = Handle {
            shared: Arc::clone(&stage.shared),
            thread: None,
        };
        let address = || *handle.shared.host.0.lock().expect("an address");
        assert_ne!(address(), 0);
        drop(stage);
        assert_eq!(address(), 0);
        // The next call tries to wake the thread again.
        handle.send(Command::PointerHide);
        assert!(!handle.shared.wake_posted.load(Ordering::Acquire));
        drop(Finished(Arc::clone(&handle.shared)));
    }

    #[test]
    fn the_end_of_the_icons_thread_wakes_the_overlay() {
        let shared = Arc::new(Shared::new(1.0));
        let mut stage = Stage::new(Options::default(), shared).expect("start");
        // No icon is asked for, so the taskbar hears nothing of this.
        let icon = (stage.make_tray)().expect("a thread");
        let woken = || {
            let mut msg = MSG::default();
            // SAFETY: `msg` is valid to fill; the message is ours.
            unsafe { PeekMessageW(&mut msg, None, WM_WAKE, WM_WAKE, PM_REMOVE) }.as_bool()
        };
        assert!(!woken());
        drop(icon);
        assert!(woken());
    }

    #[test]
    fn an_open_bar_counts_for_what_can_be_captured() {
        assert!(all_excluded(true, None) && all_excluded(true, Some(true)));
        assert!(!all_excluded(true, Some(false)) && !all_excluded(false, Some(true)));
    }

    #[test]
    fn a_window_that_can_be_captured_is_told_at_once_and_until_it_goes() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        let told = |stage: &Stage| stage.shared.capture_exclusion.load(Ordering::Acquire);
        script.capturable.set(true);
        let shared = Arc::clone(&stage.shared);
        *script.on_show.borrow_mut() = Some(Box::new(move || {
            assert!(!shared.capture_exclusion.load(Ordering::Acquire));
        }));
        ask(&mut stage, Command::Status(State::Acting, "Test".into()));
        settle(&mut stage);
        assert!(script.open.get() > 0 && !told(&stage));
        *script.on_show.borrow_mut() = None;
        script.capturable.set(false);
        ask(&mut stage, acting());
        settle(&mut stage);
        assert!(!told(&stage), "later windows do not make up for it");
        ask(&mut stage, Command::StatusHide);
        settle(&mut stage);
        assert!(script.open.get() > 0 && told(&stage));
    }

    #[test]
    fn a_refused_picture_is_waited_for_and_not_forgotten() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        script.refuse_making.set(true);
        ask(
            &mut stage,
            Command::Status(State::Stopped, "Stopped".into()),
        );
        settle(&mut stage);
        let now = stage.shared.now();
        assert!(
            matches!(stage.step(), Step::Wait(Some(at)) if at < now + 2100.0),
            "it wakes by itself"
        );
        script.refuse_making.set(false);
        pass(&stage, 500.0);
        stage.step();
        assert_eq!(script.open.get(), 1);
        settle(&mut stage);
        assert_eq!(stage.step(), Step::Wait(None), "and then it sleeps");
    }

    #[test]
    fn a_badge_whose_new_text_is_refused_goes() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        ask(&mut stage, badge_of(State::Acting, "Clicking Save"));
        settle(&mut stage);
        assert!(stage.badge.is_some() && stage.layers.has(Id::Badge));
        stage.fonts.refuse(true);
        ask(&mut stage, badge_of(State::Stopped, "Stopped"));
        assert!(stage.badge.is_none(), "it said that something acts");
        assert!(!stage.layers.has(Id::Badge));
        stage.fonts.refuse(false);
        let now = stage.shared.now();
        let retry = stage.layers.retry().expect("another try");
        pass(&stage, (retry - now).ceil() + 5.0);
        stage.step();
        assert!(stage.badge.is_some());
        settle(&mut stage);
        assert!(stage.layers.has(Id::Badge));
    }

    #[test]
    fn text_that_was_refused_comes_later_and_no_picture_is_without_its_words() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        ask(&mut stage, Command::PointerLabel("claude".into()));
        ask(&mut stage, Command::PointerTo(500, 400));
        // Large enough for a sign at any scale of the monitor.
        ask(&mut stage, Command::Outline(Rect::new(400, 300, 200, 90)));
        settle(&mut stage);
        let without = script.open.get();
        assert!(without > 1, "the pointer and the outline");
        stage.fonts.refuse(true);
        stage.pointer = None;
        stage.pointer_usual = None;
        ask(&mut stage, end(Outcome::Failed));
        ask(&mut stage, Command::PointerTo(520, 400));
        ask(
            &mut stage,
            Command::Status(State::Stopped, "Stopped".into()),
        );
        ask(&mut stage, Command::Keys("ctrl+s".into()));
        ask(&mut stage, acting());
        settle(&mut stage);
        assert!(stage.pill.is_none() && stage.badge.is_none() && stage.keys.is_none());
        pass(&stage, 60.0);
        stage.step();
        assert!(stage.pointer.is_none());
        assert_eq!(script.open.get(), without, "the outline and its sign");
        let now = stage.shared.now();
        assert!(
            matches!(stage.step(), Step::Wait(Some(at)) if at < now + 2100.0),
            "it wakes by itself and does not spin"
        );

        // No command comes in between.
        stage.fonts.refuse(false);
        pass(&stage, 100.0);
        stage.step();
        assert!(stage.pointer.is_some());
        pass(&stage, 1000.0);
        stage.step();
        settle(&mut stage);
        assert!(stage.pill.is_some() && stage.badge.is_some() && stage.keys.is_some());
        assert_eq!(stage.layers.retry(), None);

        // What is hidden is not tried again.
        stage.fonts.refuse(true);
        ask(&mut stage, Command::Status(State::Stopped, "Other".into()));
        assert!(stage.layers.retry().is_some());
        ask(&mut stage, Command::Clear);
        settle(&mut stage);
        pass(&stage, 1500.0);
        settle(&mut stage);
        assert_eq!(stage.step(), Step::Wait(None));
    }

    #[test]
    fn an_icon_whose_thread_does_not_start_or_ends_comes_later() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        let tray = |tip: &str| {
            Some(Tray {
                state: State::Acting,
                tip: tip.into(),
            })
        };
        let (works, tries) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
        let (may, count) = (Rc::clone(&works), Rc::clone(&tries));
        stage.make_tray = Box::new(move || {
            count.set(count.get() + 1);
            may.get().then(TrayIcon::without_a_thread)
        });
        let wait = f64::from(retry_wait(0));
        let step = ask(&mut stage, Command::Tray(tray("one")));
        let now = stage.shared.now();
        assert!(matches!(step, Step::Wait(Some(at)) if at > now && at <= now + wait));
        assert_eq!((tries.get(), &stage.tray_says), (1, &tray("one")));
        works.set(true);
        let later = now + wait + 1.0;
        stage.keep_tray(later);
        assert_eq!(tries.get(), 2);
        assert_eq!(
            stage.tray.as_ref().and_then(TrayIcon::told),
            Some(tray("one"))
        );
        assert_eq!(stage.tray_retry, None);

        // The thread ends by itself.
        stage.tray.as_ref().expect("a thread").end();
        stage.keep_tray(later);
        assert!(stage.tray.is_none() && stage.tray_retry.is_some());
        stage.keep_tray(later + f64::from(retry_wait(9)));
        assert_eq!(
            stage.tray.as_ref().and_then(TrayIcon::told),
            Some(tray("one"))
        );

        // It is tried for as long as it takes, and not at all when no icon is
        // wanted.
        works.set(false);
        stage.tray = None;
        tries.set(0);
        stage.apply(Command::Tray(tray("two")), later);
        let mut now = later;
        for i in 0..200 {
            stage.keep_tray(now);
            assert_eq!(tries.get(), i + 1);
            let next = stage.tray_retry.expect("another try");
            assert!(next > now && next <= now + 30_000.0);
            now = next;
        }
        works.set(true);
        stage.keep_tray(now);
        assert_eq!(
            stage.tray.as_ref().and_then(TrayIcon::told),
            Some(tray("two"))
        );
        works.set(false);
        stage.tray = None;
        stage.apply(Command::Tray(tray("three")), now);
        stage.keep_tray(now);
        stage.apply(Command::Tray(None), now);
        stage.keep_tray(now);
        assert_eq!(stage.tray_retry, None);
    }

    #[test]
    fn a_quit_message_from_another_program_ends_nothing() {
        // A whole overlay that shows nothing.
        let overlay = Handle::start(Options::default()).expect("start");
        for _ in 0..3 {
            assert!(overlay.shared.host.post(WM_QUIT));
            overlay.send(Command::PointerHide);
            let asked = Instant::now();
            // The thread takes the messages in turn, and this comes after them.
            while overlay.shared.wake_posted.load(Ordering::Acquire) {
                assert!(overlay.alive());
                assert!(asked.elapsed() < Duration::from_secs(5), "it answers");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(overlay.alive());
    }

    #[test]
    fn fonts_go_when_the_monitors_change() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        crate::sprite::Typesetter::width(&stage.fonts, "a", style::LABEL_TEXT, 333);
        stage.refresh_monitors();
        assert!(stage.fonts.knows(333), "nothing changed");
        stage.monitors[0].dpi = 333;
        stage.refresh_monitors();
        assert!(!stage.fonts.knows(333));
    }

    #[test]
    fn two_ends_of_an_outline_say_the_same_together_and_one_by_one() {
        use Outcome::{Confirmed, Failed};
        let script = Rc::new(Script::default());
        for together in [true, false] {
            let mut stage = stage(&script);
            ask(&mut stage, Command::Outline(Rect::new(200, 200, 90, 30)));
            for how in [Confirmed, Failed] {
                stage.shared.mail.put(end(how));
                if !together {
                    stage.step();
                }
            }
            stage.step();
            assert_eq!(stage.outline.outcome, Some(Confirmed), "{together}");
        }
    }

    #[test]
    fn other_monitors_leave_no_part_missing() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        ask(&mut stage, acting());
        ask(&mut stage, Command::Status(State::Acting, "Test".into()));
        settle(&mut stage);
        assert_eq!(script.open.get(), 3, "the pill, the capsule and the mark");
        // Only the badge changes, and just then the monitors are seen to be
        // others than before.
        stage.monitors[0].rect.w += 100;
        ask(&mut stage, acting());
        assert!(stage.badge.is_some() && stage.pill.is_some());
        assert!(!stage.has_news());
        assert_eq!(script.open.get(), 3);
    }

    #[test]
    fn a_message_that_comes_while_drawing_is_not_slept_over() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        stage.shared.still.store(true, Ordering::Release);
        *script.on_show.borrow_mut() = Some(Box::new(|| signal(SIGNAL_DISPLAY)));
        let step = ask(&mut stage, Command::Status(State::Acting, "Test".into()));
        assert_eq!(step, Step::Again);
        *script.on_show.borrow_mut() = None;
        assert_eq!(stage.step(), Step::Wait(None));
    }

    #[test]
    fn an_outline_goes_when_the_monitors_change() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        ask(&mut stage, Command::Outline(Rect::new(200, 200, 90, 30)));
        settle(&mut stage);
        assert_eq!(script.open.get(), 1);
        // The taskbar takes other room: the control is where it was.
        stage.monitors[0].work.h -= 7;
        signal(SIGNAL_DISPLAY);
        stage.step();
        assert_eq!(script.open.get(), 1);
        stage.monitors[0].dpi += 24;
        signal(SIGNAL_DISPLAY);
        stage.step();
        assert_eq!((script.open.get(), stage.outline_at), (0, None));
    }

    #[test]
    fn a_drag_to_nowhere_takes_little_memory() {
        let script = Rc::new(Script::default());
        let mut stage = stage(&script);
        let far = layout::COORD_LIMIT;
        for (x, y) in [(30_000, 30_000), (far, far), (-far, far), (-far, -far)] {
            ask(&mut stage, Command::PointerTo(500, 400));
            ask(&mut stage, Command::PointerDragTo(x, y));
            let end = stage.shared.now() + stage.shared.pointer().eta(stage.shared.now());
            let mut lines = 0;
            for back in [1.0, 100.0, 300.0, 0.0] {
                let items = stage.compose(end - back);
                let total: usize = items
                    .iter()
                    .map(|item| pixels(item.area.w, item.area.h).expect("a sane size"))
                    .sum();
                let screen = layout::whole_screen(&stage.monitors);
                assert!(total < pixels(screen.w, screen.h).expect("a screen") / 2);
                let is_line = |item: &&Item| matches!(item.id, Id::Trail(..));
                lines += items.iter().filter(is_line).count();
            }
            assert!(lines > 0, "the part on the screen is seen");
            stage.step();
        }
    }

    #[test]
    fn monitors_are_read_in_physical_pixels_with_their_own_dpi() {
        // SAFETY: changes how this test's thread alone sees sizes.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let found = monitors();
        assert!(!found.is_empty());
        assert_eq!(found.iter().filter(|m| m.primary).count(), 1);
        for monitor in &found {
            assert!(monitor.dpi >= 96, "{}", monitor.dpi);
            assert!(
                !monitor.rect.is_empty()
                    && monitor.rect.intersect(&monitor.work) == Some(monitor.work)
            );
        }
        // A window made on this thread sits on the primary monitor, at
        // (0, 0), and the system knows that window's true DPI.
        let host = Host::create(classes().expect("window classes")).expect("a hidden window");
        // SAFETY: plain query on our own window.
        let dpi = unsafe { GetDpiForWindow(host.hwnd) };
        let primary = found.iter().find(|m| m.primary).expect("a primary monitor");
        assert_eq!((primary.rect.x, primary.rect.y), (0, 0));
        assert_eq!(
            primary.dpi, dpi,
            "the DPI read for the monitor is the one its windows have"
        );
    }

    #[test]
    fn a_line_in_pieces_is_the_whole_line() {
        let (dpi, fonts) = (192, Fonts::default());
        let ink = Ink {
            dpi,
            palette: &Palette::STANDARD,
            text: &fonts,
            theme: Theme::Dark,
            pack: None,
        };
        let (from, to) = ((60.0, 40.0), (1700.0, 900.0));
        let all = Rect::new(0, 0, 1800, 1000);
        for (from, to) in [(from, to), (to, from), ((900.0, 30.0), (300.0, 960.0))] {
            for share in [0.0, 0.1, 0.45, 0.5, 1.0] {
                let head = (
                    from.0 + (to.0 - from.0) * share,
                    from.1 + (to.1 - from.1) * share,
                );
                let want = sprite::trail(all, from, head, to, &ink);
                let mut px = vec![0u32; want.px.len()];
                let mut canvas = crate::paint::Canvas::new(&mut px, all.w, all.h).unwrap();
                for piece in layout::trail_pieces(from, to, dpi) {
                    if let Some(head) = head_in(piece, from, head) {
                        canvas.image(piece, &sprite::trail(piece, from, head, to, &ink).px, 255);
                    }
                }
                // Rounding may differ by a shade, no more.
                let near = |a: u32, b: u32| {
                    (0..4).all(|i| (a >> (8 * i) & 0xFF).abs_diff(b >> (8 * i) & 0xFF) <= 2)
                };
                let off = px.iter().zip(&want.px).filter(|(a, b)| !near(**a, **b));
                assert_eq!(off.count(), 0, "{from:?} to {to:?} at {share}");
            }
        }
    }

    fn a_monitor(id: isize, x: i32, w: i32, h: i32, dpi: u32) -> Monitor {
        Monitor {
            id,
            rect: Rect::new(x, 0, w, h),
            work: Rect::new(x, 0, w, h - layout::dp(48.0, dpi)),
            dpi,
            primary: id == 1,
        }
    }

    /// The overlay's thread on a computer with these monitors.
    fn stage_on(script: &Rc<Script>, monitors: &[Monitor]) -> Stage {
        let mut stage = stage(script);
        let monitors = monitors.to_vec();
        stage.read_monitors = Box::new(move || monitors.clone());
        stage.mouse = Box::new(|| None);
        stage.refresh_monitors();
        stage
    }

    fn badge_of(state: State, text: &str) -> Command {
        Command::Badge(Badge {
            state,
            who: "claude".into(),
            text: text.into(),
            stop_hint: "Stop: Ctrl+Alt+Esc".into(),
            ..Badge::default()
        })
    }

    #[test]
    fn the_badge_is_never_over_what_a_step_is_on() {
        for monitor in [
            a_monitor(1, 0, 1920, 1080, 96),
            a_monitor(1, 0, 2880, 1800, 144),
            a_monitor(1, 0, 2880, 1800, 192),
            a_monitor(1, -1920, 1920, 1080, 120),
        ] {
            let script = Rc::new(Script::default());
            let mut stage = stage_on(&script, &[monitor]);
            let d = |v: f64| layout::dp(v, monitor.dpi);
            let (work, middle) = (monitor.work, monitor.work.x + monitor.work.w / 2);
            let button = |x: i32, y: f64| Rect::new(x, d(y), d(130.0), d(34.0));
            let far = button(work.x + d(200.0), 500.0);
            let bottom = work.bottom() * 96 / monitor.dpi as i32;
            ask(&mut stage, badge_of(State::Acting, "Clicking Save"));
            let mut moves = 0;
            for (control, low) in [
                (far, false),
                (button(middle - d(60.0), 20.0), true),
                (far, false),
                // Only the result's sign, the pointer or the outline's edge
                // would be under it.
                (button(middle - d(60.0), 86.0), true),
                (far, false),
                (button(middle - d(220.0), 45.0), true),
                (button(middle - d(60.0), f64::from(bottom) - 70.0), false),
            ] {
                let was = stage.badge_low;
                let tip = (control.right() - d(8.0), control.y + control.h / 2);
                ask(&mut stage, Command::PointerTo(tip.0, tip.1));
                ask(&mut stage, Command::Outline(control));
                let now = stage.shared.now();
                assert_eq!(stage.badge_low, low, "{control:?} on {monitor:?}");
                if was != low {
                    moves += 1;
                    assert!(stage.badge_presence.entered(now) < 0.9, "it comes anew");
                }
                settle(&mut stage);
                ask(&mut stage, end(Outcome::Confirmed));
                settle(&mut stage);
                let badge = stage.badge_areas().expect("a badge");
                let (at, _) = stage.outline_at.expect("an outline");
                let side = d(style::OUTCOME_MARK);
                let tag = stage.sign_at((side, side)).expect("a sign");
                let (_, _, shape) = stage.pointer.as_ref().expect("a pointer");
                let shape = shape.sprite.body_at_point(tip.0, tip.1);
                for area in badge {
                    assert_eq!(area.intersect(&work), Some(area));
                    for other in [at.grown(layout::outline_reach(monitor.dpi)), tag, shape] {
                        assert_eq!(area.intersect(&other), None, "{control:?} {monitor:?}");
                    }
                }
                if low {
                    assert_eq!(work.bottom() - badge[1].bottom(), d(12.0));
                } else {
                    assert_eq!(badge[0].y - work.y, d(6.0));
                }
            }
            assert_eq!(moves, 6);
        }
    }

    #[test]
    fn the_badge_comes_back_when_the_step_is_over_and_stays_for_a_whole_window() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        ask(&mut stage, badge_of(State::Acting, "Clicking Save"));
        // It would be over this one at either place.
        ask(&mut stage, Command::Outline(Rect::new(0, 0, 1920, 1032)));
        ask(&mut stage, Command::PointerTo(900, 500));
        assert!(!stage.badge_low);
        ask(&mut stage, Command::PointerTo(960, 30));
        assert!(stage.badge_low, "what the pointer is on counts for more");
        ask(&mut stage, Command::OutlineHide);
        ask(&mut stage, Command::PointerTo(900, 500));
        settle(&mut stage);
        assert!(!stage.badge_low);
        // The pointer alone is enough, and so is the row of key caps.
        for y in [30, 125] {
            ask(&mut stage, Command::Keys("ctrl+s".into()));
            ask(&mut stage, Command::PointerTo(960, y));
            assert!(stage.badge_low, "{y}");
            settle(&mut stage);
            let keys = stage.compose(stage.shared.now());
            let keys = keys.iter().find(|item| item.id == Id::Keys);
            let [mark, _] = stage.badge_areas().expect("a badge");
            assert!(keys.is_some_and(|keys| keys.area.y > 800 && keys.area.y < mark.y));
            ask(&mut stage, Command::PointerTo(900, 500));
            assert!(!stage.badge_low);
            settle(&mut stage);
        }
        ask(&mut stage, Command::PointerTo(960, 30));
        assert!(stage.badge_low);
        ask(&mut stage, Command::PointerHide);
        settle(&mut stage);
        assert!(!stage.badge_low);
        // A control beside it, of which only the sign would reach under it:
        // the outline ends 2 before it. Without a sign it is not in the way.
        let [_, capsule] = stage.badge_areas().expect("a badge");
        for (h, low) in [(20, false), (30, true)] {
            let control = Rect::new(capsule.x - 68, capsule.y, 60, h);
            ask(&mut stage, Command::Outline(control));
            assert_eq!(stage.badge_low, low, "room for the result is kept");
        }
    }

    #[test]
    fn the_badge_goes_with_a_step_to_another_monitor() {
        let script = Rc::new(Script::default());
        let monitors = [
            a_monitor(1, 0, 1920, 1080, 96),
            a_monitor(2, 1920, 2880, 1800, 192),
        ];
        let mut stage = stage_on(&script, &monitors);
        ask(&mut stage, badge_of(State::Acting, "Clicking Save"));
        for (command, on) in [
            (Command::Outline(Rect::new(2500, 900, 90, 30)), 1),
            (Command::PointerTo(300, 700), 0),
            (Command::PointerDragTo(2300, 700), 1),
        ] {
            ask(&mut stage, command);
            assert_eq!(stage.badge_on, Some((monitors[on].work, monitors[on].dpi)));
            for area in stage.badge_areas().expect("a badge") {
                assert_eq!(area.intersect(&monitors[on].work), Some(area));
            }
        }
    }

    #[test]
    fn the_mark_moves_only_while_something_acts() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        for state in style::STATES {
            ask(&mut stage, badge_of(state, "x"));
            let now = stage.shared.now();
            let alive = stage.mark.as_ref().is_some_and(|mark| mark.alive.is_some());
            assert_eq!(alive, state == State::Acting, "{state:?}");
            let later = now + 60_000.0;
            stage.word_until = None;
            assert_eq!(stage.next(later).is_some(), alive, "{state:?}");
        }
        stage.shared.still.store(true, Ordering::Release);
        ask(&mut stage, badge_of(State::Acting, "x"));
        assert!(stage.mark.as_ref().is_some_and(|mark| mark.alive.is_none()));
    }

    #[test]
    fn the_badge_fades_while_the_mouse_is_over_it() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        let at = Rc::new(Cell::new(None));
        let mouse = Rc::clone(&at);
        stage.mouse = Box::new(move || mouse.get());
        ask(&mut stage, badge_of(State::Acting, "Clicking Save"));
        let opacity = |stage: &mut Stage| {
            // Once to look, and once to go there.
            settle(stage);
            settle(stage);
            let items = stage.compose(stage.shared.now());
            let of = |id| {
                items
                    .iter()
                    .find(|item| item.id == id)
                    .map(|item| item.opacity)
            };
            assert_eq!(of(Id::Badge), of(Id::Mark));
            of(Id::Badge)
        };
        assert_eq!(opacity(&mut stage), Some(255));
        let faded = opacity_byte(style::BADGE_HOVER_OPACITY);
        for (over, seen) in [
            (Some((960, 70)), faded),
            (Some((960, 200)), 255),
            (Some((960, 12)), faded),
            (None, 255),
        ] {
            at.set(over);
            assert_eq!(opacity(&mut stage), Some(seen), "{over:?}");
        }
    }

    #[test]
    fn nothing_of_a_step_is_left_when_it_is_cleared() {
        let script = Rc::new(Script::default());
        for last in [Command::PointerHide, Command::Clear] {
            let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
            ask(&mut stage, Command::PointerTo(500, 400));
            ask(&mut stage, Command::Outline(Rect::new(400, 300, 90, 30)));
            ask(&mut stage, Command::PointerWriting(true));
            ask(&mut stage, Command::Keys("ctrl+s".into()));
            settle(&mut stage);
            assert_eq!(stage.writing.at(stage.shared.now()), 1.0);
            assert!(stage.layers.has(Id::Keys));
            let clears = matches!(last, Command::Clear);
            ask(&mut stage, last);
            settle(&mut stage);
            assert_eq!(stage.writing.at(stage.shared.now()), 0.0);
            assert_eq!(stage.layers.has(Id::Keys), !clears);
            assert!(!stage.layers.has(Id::Pointer));
            assert_eq!(stage.layers.has(Id::Outline(0)), !clears);
        }
        assert_eq!(script.open.get(), 0);
    }

    #[test]
    fn what_is_off_every_screen_has_no_window() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        let far = layout::COORD_LIMIT;
        for (x, y) in [(5000, 400), (-900, -900), (far, far), (-far, 400)] {
            ask(&mut stage, Command::PointerTo(x, y));
            ask(&mut stage, Command::PointerClick(2, false));
            ask(&mut stage, Command::Outline(Rect::new(x, y, 90, 30)));
            settle(&mut stage);
            assert!(stage.shared.pointer().opacity(stage.shared.now()) > 0.0);
            assert_eq!(stage.compose(stage.shared.now()).len(), 0, "{x}, {y}");
        }
        assert_eq!(script.open.get(), 0);
    }

    #[test]
    fn a_small_control_has_an_outline_and_no_sign() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        // The last one comes after a larger one, whose sign must not stay.
        for (w, h, has) in [(90, 22, false), (90, 23, true), (23, 40, false)] {
            ask(&mut stage, Command::Outline(Rect::new(400, 300, w, h)));
            settle(&mut stage);
            ask(&mut stage, end(Outcome::Confirmed));
            settle(&mut stage);
            assert!(stage.layers.has(Id::Outline(0)));
            assert_eq!(stage.layers.has(Id::Sign), has, "{w} by {h}");
            assert!(!stage.misses(stage.shared.now()), "nothing to wait for");
        }
    }

    #[test]
    fn a_pointer_near_the_top_hangs_down_from_its_point() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 144)]);
        for label in ["", "claude"] {
            ask(&mut stage, Command::PointerLabel(label.into()));
            for (y, down) in [(500, false), (4, true), (400, false)] {
                ask(&mut stage, Command::PointerTo(600, y));
                settle(&mut stage);
                settle(&mut stage);
                let (side, _, kept) = stage.pointer.as_ref().expect("a pointer");
                assert_eq!(side.down, down, "{label} at {y}");
                let body = kept.sprite.body_at_point(600, y);
                assert!(!down || body.bottom() > y + 30);
                assert!(down || body.y < y - 30);
            }
        }
    }

    #[test]
    fn the_windows_are_in_their_order_with_everything_shown() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        ask(&mut stage, badge_of(State::Acting, "Clicking Save"));
        ask(&mut stage, Command::Status(State::Acting, "Test".into()));
        ask(&mut stage, Command::PointerTo(300, 300));
        ask(&mut stage, Command::PointerDragTo(700, 500));
        ask(&mut stage, Command::PointerClick(2, false));
        ask(&mut stage, Command::PointerScroll(0, 3));
        ask(&mut stage, Command::Outline(Rect::new(400, 300, 390, 230)));
        ask(&mut stage, end(Outcome::Confirmed));
        ask(&mut stage, Command::Keys("ctrl+s".into()));
        pass(&stage, 1.0);
        stage.step();
        let start = stage.shared.now();
        let mut most = BTreeSet::new();
        for after in 0..80 {
            let items = stage.compose(start + f64::from(after) * 10.0);
            assert!(items.windows(2).all(|two| two[0].id < two[1].id));
            most.extend(items.iter().map(|item| match item.id {
                Id::Outline(_) => 0,
                Id::Trail(..) => 1,
                Id::Sign => 2,
                Id::Pulse(i) => 3 + i32::from(i),
                Id::Scroll => 5,
                Id::Pointer => 6,
                Id::Pill => 7,
                Id::Keys => 8,
                Id::Badge => 9,
                Id::Mark => 10,
            }));
        }
        assert_eq!(most, (0..11).collect());
    }

    #[test]
    fn a_capsule_has_the_width_of_its_words_at_once() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        let width = |stage: &Stage| stage.badge.as_ref().map_or(0, |(_, at)| at.w);
        let long = "Opening a document with a long name";
        ask(&mut stage, badge_of(State::Acting, long));
        settle(&mut stage);
        let wide = width(&stage);
        ask(&mut stage, badge_of(State::Acting, "Clicking \"Save\""));
        let narrow = width(&stage);
        assert!(narrow < wide - 50, "{narrow} after {wide}");
        // A letter less is no reason to move.
        ask(&mut stage, badge_of(State::Acting, "Clicking \"Sav\""));
        assert_eq!(width(&stage), narrow);
        ask(&mut stage, badge_of(State::Acting, "x"));
        assert!(width(&stage) < narrow - 24);
        ask(&mut stage, badge_of(State::Acting, long));
        assert_eq!(width(&stage), wide);
    }

    #[test]
    fn the_eye_changes_in_the_same_frame_as_the_words() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        ask(&mut stage, badge_of(State::Acting, "Clicking Save"));
        settle(&mut stage);
        ask(&mut stage, badge_of(State::Refused, "Refused: app limit"));
        let eye = |stage: &Stage| {
            let items = stage.compose(stage.shared.now());
            let item = items.into_iter().find(|item| item.id == Id::Mark);
            let drawn = stage.draw(&item.expect("a mark")).expect("a picture");
            drawn.into_owned()
        };
        let first = eye(&stage);
        settle(&mut stage);
        assert_eq!(first, eye(&stage));
        assert_eq!(first, *sprite::mark(State::Refused, &stage.ink(96))[0]);
    }

    #[test]
    fn a_new_session_says_the_word_stop_for_a_while() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        ask(&mut stage, badge_of(State::Acting, "x"));
        let until = stage.word_until.expect("a while");
        let now = stage.shared.now();
        assert!(until > now + 7900.0 && until <= now + 8000.0);
        settle(&mut stage);
        ask(&mut stage, badge_of(State::Acting, "y"));
        assert_eq!(stage.word_until, Some(until), "it is the same session");
        let with = stage.badge.as_ref().expect("a badge").0.sprite.clone();
        stage.word_until = Some(stage.shared.now());
        stage.step();
        assert_eq!(stage.word_until, None);
        assert_ne!(stage.badge.as_ref().expect("a badge").0.sprite, with);
        ask(&mut stage, Command::BadgeHide);
        settle(&mut stage);
        ask(&mut stage, badge_of(State::Acting, "x"));
        assert!(stage.word_until.is_some());
    }

    #[test]
    fn a_badge_grows_into_its_place() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        ask(&mut stage, badge_of(State::Acting, "Clicking Save"));
        let start = stage.shared.now();
        let area = |stage: &Stage, at: f64, id: Id| {
            let items = stage.compose(at);
            items.into_iter().find(|item| item.id == id)
        };
        for id in [Id::Badge, Id::Mark] {
            let first = area(&stage, start + 5.0, id).expect("it is coming");
            let last = area(&stage, start + 500.0, id).expect("it is there");
            assert!(first.area.w < last.area.w && first.opacity < last.opacity);
            assert!(first.area.w * 100 >= last.area.w * 91);
            assert!(first.area.y + first.area.h / 2 < last.area.y + last.area.h / 2);
            // The pixels are those of the window.
            let drawn = stage.draw(&first).expect("a picture");
            assert_eq!((drawn.w, drawn.h), (first.area.w, first.area.h));
            assert_eq!(
                area(&stage, start + 900.0, id).map(|i| i.area),
                Some(last.area)
            );
        }
    }

    #[test]
    fn the_pointer_goes_back_to_the_mark_when_the_person_takes_over() {
        for state in [State::Paused, State::Stopped, State::Acting, State::Error] {
            let script = Rc::new(Script::default());
            let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
            ask(&mut stage, badge_of(State::Acting, "x"));
            ask(&mut stage, Command::PointerTo(300, 700));
            settle(&mut stage);
            ask(&mut stage, badge_of(state, "x"));
            settle(&mut stage);
            let pointer = stage.shared.pointer();
            let now = stage.shared.now();
            let back = matches!(state, State::Paused | State::Stopped);
            let want = if back { (960.0, 32.0) } else { (300.0, 700.0) };
            assert_eq!(pointer.position(now), want, "{state:?}");
            assert_eq!(pointer.opacity(now) > 0.0, !back);
        }
    }

    #[test]
    fn the_badge_waits_for_the_pointer_that_goes_back_to_it() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        ask(&mut stage, badge_of(State::Acting, "x"));
        ask(&mut stage, Command::PointerTo(960, 60));
        pass(&stage, 300.0);
        stage.step();
        assert!(stage.badge_low);
        let mark = |stage: &Stage| *stage.shared.mark.lock().expect("a mark");
        let low = mark(&stage);
        let seen = |stage: &Stage| stage.shared.pointer().opacity(stage.shared.now());
        ask(&mut stage, badge_of(State::Paused, "x"));
        assert!(seen(&stage) > 0.0 && stage.badge_low);
        let mut before = seen(&stage);
        for i in 0..100 {
            // Being told again changes nothing.
            if i % 10 == 5 {
                ask(&mut stage, badge_of(State::Paused, "x"));
            }
            // Only as often as it asks to be woken.
            let Some(due) = stage.due else {
                break;
            };
            let now = stage.shared.now();
            pass(&stage, (due - now).max(10.0));
            stage.step();
            assert!(seen(&stage) <= before);
            before = seen(&stage);
            if before > 0.0 {
                assert!(stage.badge_low);
                assert_eq!(mark(&stage), low);
            } else {
                // It was at the mark when it went, and then the badge goes up.
                let now = stage.shared.now();
                assert_eq!(Some(stage.shared.pointer().position(now)), low);
                assert!(!stage.badge_low);
                assert_ne!(mark(&stage), low);
                return;
            }
        }
        panic!("the pointer is still there");
    }

    #[test]
    fn key_caps_are_under_the_badge_and_go_by_themselves() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        ask(&mut stage, badge_of(State::Acting, "x"));
        ask(&mut stage, Command::PointerTo(900, 700));
        let place = |stage: &Stage| {
            let items = stage.compose(stage.shared.now());
            let item = items.into_iter().find(|item| item.id == Id::Keys)?;
            let body = stage.keys.as_ref()?.sprite.body;
            Some(body.moved(item.area.x, item.area.y))
        };
        for hides in [false, true] {
            ask(&mut stage, Command::Keys("ctrl+s".into()));
            settle(&mut stage);
            let keys = place(&stage).expect("key caps");
            assert_eq!((keys.x + keys.w / 2, keys.y, keys.h), (960, 110, 34));
            if hides {
                ask(&mut stage, Command::KeysHide);
                settle(&mut stage);
            } else {
                pass(&stage, 700.0);
                stage.step();
            }
            assert_eq!(place(&stage), None);
        }
    }

    #[test]
    fn a_pen_is_on_the_corner_of_the_field_and_not_on_its_text() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        let field = Rect::new(400, 300, 240, 24);
        // As the host calls it: into the field, then the form and the outline.
        ask(&mut stage, Command::PointerTo(406, 312));
        ask(&mut stage, Command::PointerWriting(true));
        ask(&mut stage, Command::Outline(field));
        settle(&mut stage);
        let shape = |stage: &Stage| {
            let items = stage.compose(stage.shared.now());
            let item = items.into_iter().find(|item| item.id == Id::Pointer)?;
            let (_, _, kept) = stage.pointer.as_ref()?;
            Some(kept.sprite.body.moved(item.area.x, item.area.y))
        };
        let pen = shape(&stage).expect("a pen");
        let text = Rect::new(403, 303, 228, 18);
        assert_eq!(pen.intersect(&text), None, "{pen:?}");
        assert!(
            pen.x > 630 && pen.right() < 662 && pen.bottom() <= 312,
            "{pen:?}"
        );
        // It keeps its small form until it is gone.
        ask(&mut stage, Command::PointerWriting(false));
        ask(&mut stage, end(Outcome::Confirmed));
        for _ in 0..40 {
            pass(&stage, 10.0);
            stage.step();
            if let Some(later) = shape(&stage) {
                assert_eq!(later, pen);
            }
        }
        assert_eq!(shape(&stage), None);
        assert_eq!(stage.writing.at(stage.shared.now()), 0.0);
        // Another control than the one the pointer is in changes nothing.
        ask(&mut stage, Command::PointerTo(900, 700));
        ask(&mut stage, Command::PointerWriting(true));
        ask(&mut stage, Command::Outline(field));
        assert_eq!(stage.shared.pointer().target(), Some((900.0, 700.0)));
        // Nor does an outline while it does not write.
        ask(&mut stage, Command::PointerWriting(false));
        ask(&mut stage, Command::PointerTo(406, 312));
        ask(&mut stage, Command::Outline(field));
        assert_eq!(stage.shared.pointer().target(), Some((406.0, 312.0)));
    }

    #[test]
    fn the_name_of_a_new_caller_stays_with_the_pointer() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        let mut landed = |who: Option<&str>, x: i32| {
            if let Some(who) = who {
                ask(&mut stage, Command::PointerLabel(who.into()));
            }
            ask(&mut stage, Command::PointerTo(x, 400));
            let eta = stage.shared.pointer().eta(stage.shared.now());
            pass(&stage, eta + style::LEAVE_MS);
            stage.step();
            let pointer = stage.shared.pointer();
            let now = stage.shared.now();
            assert_eq!(pointer.opacity(now), 1.0);
            pointer.name(now)
        };
        assert_eq!(landed(Some("claude"), 300), 1.0);
        assert_eq!(landed(None, 700), 0.0);
        assert_eq!(landed(Some("codex"), 300), 1.0);
        assert_eq!(landed(None, 700), 0.0);
    }

    #[test]
    fn a_quick_row_of_steps_on_one_control_does_not_flicker() {
        let script = Rc::new(Script::default());
        let mut stage = stage_on(&script, &[a_monitor(1, 0, 1920, 1080, 96)]);
        let field = Rect::new(400, 300, 240, 24);
        for i in 0..12 {
            for command in [
                Command::PointerTo(406, 312),
                Command::PointerWriting(true),
                Command::Outline(field),
            ] {
                ask(&mut stage, command);
            }
            for frame in 0..16 {
                if frame == 8 {
                    ask(&mut stage, Command::PointerWriting(false));
                    ask(&mut stage, end(Outcome::Confirmed));
                }
                pass(&stage, 10.0);
                stage.step();
                let items = stage.compose(stage.shared.now());
                let of = |id| items.iter().find(|item| item.id == id);
                if i > 0 {
                    for id in [Id::Outline(0), Id::Pointer] {
                        assert_eq!(of(id).map(|item| item.opacity), Some(255), "{i} {id:?}");
                    }
                    let pen = of(Id::Pointer).expect("a pen").area;
                    assert!(pen.w < 40, "it stays a pen: {pen:?}");
                }
            }
        }
        // Another control has another outline.
        ask(&mut stage, Command::Outline(field.moved(0, 60)));
        assert_eq!(stage.outline.presence.opacity(stage.shared.now()), 0.0);
    }

    #[test]
    fn notes_from_window_procedures_are_taken_once() {
        signal(SIGNAL_BAR_ENTER | SIGNAL_DISPLAY);
        assert_eq!(
            take_signals(SIGNAL_BAR_ENTER | SIGNAL_BAR_CLOSE),
            SIGNAL_BAR_ENTER
        );
        assert_eq!(take_signals(SIGNAL_BAR_ENTER | SIGNAL_BAR_CLOSE), 0);
        assert_eq!(take_signals(SIGNAL_DISPLAY), SIGNAL_DISPLAY);
    }
}
