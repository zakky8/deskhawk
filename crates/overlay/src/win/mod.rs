//! The Windows side: one thread that owns every window of the overlay.
//!
//! Calls from other threads arrive as [`Command`]s on a channel, with a
//! posted message to wake the thread. The thread draws a frame when a command
//! or the passing of time changed the picture, and otherwise sleeps in the
//! system's message wait. Nothing runs while everything is still.

mod bar;
mod surface;
mod text;

use std::cell::Cell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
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
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    LoadCursorW, PeekMessageW, PostMessageW, RegisterClassExW, TranslateMessage, WaitMessage,
    HCURSOR, HTTRANSPARENT, IDC_ARROW, MA_NOACTIVATE, MONITORINFOF_PRIMARY, MSG, PM_REMOVE,
    SPI_SETWORKAREA, WM_APP, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_HOTKEY,
    WM_MOUSEACTIVATE, WM_NCHITTEST, WM_QUIT, WM_SETTINGCHANGE, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

use self::bar::Bar;
use self::surface::Surface;
use self::text::Font;
use crate::layout::{
    self, dpf, opacity_byte, Frame, Monitor, PillItem, PointerItem, PulseItem, Rect,
};
use crate::motion::{self, Pointer, Presence};
use crate::paint::{Canvas, Color};
use crate::sprite::{self, Sprite};
use crate::{style, Capabilities, Command, Error, Options, Result, State};

/// Posted to the host window to wake the thread for a command.
const WM_WAKE: u32 = WM_APP + 1;
/// The id of the bar's hotkey, Ctrl+Alt+Shift+Space.
const HOTKEY_BAR: i32 = 1;
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How long dropping the overlay waits for its thread to clear the screen.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

// Window procedures cannot reach the thread's state, so they leave a note
// here and the thread's loop picks it up.
const SIGNAL_DISPLAY: u32 = 1;
const SIGNAL_BAR_ENTER: u32 = 2;
const SIGNAL_BAR_CLOSE: u32 = 4;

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

/// What the caller's threads and the overlay's thread both see.
#[derive(Default)]
struct Shared {
    /// The host window's handle as a number, 0 when there is none.
    host: AtomicIsize,
    /// A wake message is already on its way.
    wake_posted: AtomicBool,
    capture_exclusion: AtomicBool,
    per_monitor_dpi: AtomicBool,
    bar_hotkey: AtomicBool,
    /// True once the thread has removed everything and is about to end.
    finished: Mutex<bool>,
    finished_signal: Condvar,
}

/// The caller's end of the overlay's thread.
pub struct Handle {
    commands: Sender<Command>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    pub fn start(options: Options) -> Result<Handle> {
        let shared = Arc::new(Shared::default());
        let (commands, inbox) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let for_thread = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("deskhawk-overlay".into())
            .spawn(move || run(options, inbox, for_thread, ready))
            .map_err(|e| Error::Os(format!("could not start a thread: {e}")))?;
        match started.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok(Handle {
                commands,
                shared,
                thread: Some(thread),
            }),
            Ok(Err(error)) => Err(error),
            // Dropping `commands` here tells a slow thread to stop.
            Err(_) => Err(Error::Os("the overlay's thread did not start".into())),
        }
    }

    /// Hand a command to the thread. Never blocks.
    pub fn send(&self, command: Command) {
        if self.commands.send(command).is_err()
            || self.shared.wake_posted.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let host = HWND(self.shared.host.load(Ordering::Acquire) as *mut _);
        // SAFETY: PostMessageW takes any handle value and fails for a dead one.
        if host.is_invalid()
            || unsafe { PostMessageW(Some(host), WM_WAKE, WPARAM(0), LPARAM(0)) }.is_err()
        {
            self.shared.wake_posted.store(false, Ordering::Release);
        }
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

/// Register the three window classes, once for the process, and return the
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
            let body = unsafe { CreateSolidBrush(colorref(style::BAR_BODY)) };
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
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_CLOSE => LRESULT(0),
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            signal(SIGNAL_DISPLAY);
            LRESULT(0)
        }
        // SAFETY: forwarding the message we were given, unchanged.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The hidden host window. It is a top-level window so that it hears about
/// display and work-area changes.
extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => LRESULT(0),
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            signal(SIGNAL_DISPLAY);
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
            signal(SIGNAL_DISPLAY);
            LRESULT(0)
        }
        // SAFETY: forwarding the message we were given, unchanged.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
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
        unsafe { &mut *(found.0 as *mut Vec<HMONITOR>) }.push(monitor);
        true.into()
    }
    let mut found: Vec<HMONITOR> = Vec::new();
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

/// The pill as last laid out.
struct Pill {
    rect: Rect,
    version: u64,
    sprite: Sprite,
}

/// Everything the overlay's thread owns. Fields are dropped top to bottom,
/// so the windows go before the host.
struct Stage {
    shared: Arc<Shared>,
    instance: HINSTANCE,
    exclude: bool,
    lines: Option<Sender<String>>,
    started: Instant,
    monitors: Vec<Monitor>,
    pointer: Pointer,
    pill_presence: Presence,
    status: Option<(State, String)>,
    /// `status` changed and the pill has not been drawn for it yet.
    status_changed: bool,
    pill: Option<Pill>,
    versions: u64,
    /// The pointer's picture and the DPI it was drawn for.
    pointer_sprite: Option<(u32, Sprite)>,
    /// What is on screen now.
    shown: Frame,
    /// Something changed since `shown` was drawn.
    stale: bool,
    /// Put the windows back above other always-on-top windows.
    raise: bool,
    bar: Option<Bar>,
    surfaces: Vec<Surface>,
    host: Host,
}

fn run(options: Options, inbox: Receiver<Command>, shared: Arc<Shared>, ready: Sender<Result<()>>) {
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
    stage.run(&inbox);
    stage.shared.host.store(0, Ordering::Release);
}

impl Stage {
    fn new(options: Options, shared: Arc<Shared>) -> Result<Stage> {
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
        shared.capture_exclusion.store(
            exclude && surface::exclude_from_capture(host.hwnd),
            Ordering::Release,
        );
        let (lines, hotkey) = options
            .bar
            .map_or((None, false), |bar| (Some(bar.lines), bar.hotkey));
        shared
            .bar_hotkey
            .store(hotkey && host.register_hotkey(), Ordering::Release);
        shared.host.store(host.hwnd.0 as isize, Ordering::Release);

        Ok(Stage {
            shared,
            instance,
            exclude,
            lines,
            started: Instant::now(),
            monitors: monitors(),
            pointer: Pointer::default(),
            pill_presence: Presence::default(),
            status: None,
            status_changed: false,
            pill: None,
            versions: 0,
            pointer_sprite: None,
            shown: Frame::default(),
            stale: false,
            raise: false,
            bar: None,
            surfaces: Vec::new(),
            host,
        })
    }

    fn run(&mut self, inbox: &Receiver<Command>) {
        let mut animating = false;
        loop {
            if !self.pump() {
                return;
            }
            self.heed_signals();
            self.shared.wake_posted.store(false, Ordering::Release);
            let now = self.started.elapsed().as_secs_f64() * 1000.0;
            loop {
                match inbox.try_recv() {
                    Ok(Command::Quit) | Err(TryRecvError::Disconnected) => return,
                    Ok(command) => self.apply(command, now),
                    Err(TryRecvError::Empty) => break,
                }
            }
            // Once for the whole batch: only the last status is ever seen.
            if std::mem::take(&mut self.status_changed) {
                self.refresh_monitors();
                self.lay_out_pill();
            }
            if self.stale || animating {
                self.render(now);
            }
            animating = self.pointer.animating(now) || self.pill_presence.fading(now);
            if animating {
                wait_for_frame();
            } else {
                wait_for_message();
            }
        }
    }

    /// Handle every window message that is waiting. False on a quit message.
    fn pump(&mut self) -> bool {
        let mut msg = MSG::default();
        // SAFETY: `msg` is a valid MSG to fill and read; this is the thread
        // that owns the windows.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            match msg.message {
                WM_QUIT => return false,
                // The hotkey opens the bar, and closes it when it is open.
                WM_HOTKEY if msg.hwnd == self.host.hwnd && msg.wParam.0 == HOTKEY_BAR as usize => {
                    match self.bar {
                        Some(_) => self.close_bar(),
                        None => self.open_bar(),
                    }
                }
                // SAFETY: passing on a message this thread just received.
                _ => unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
        }
        true
    }

    /// Act on the notes the window procedures left.
    fn heed_signals(&mut self) {
        let signals = take_signals(SIGNAL_DISPLAY | SIGNAL_BAR_ENTER | SIGNAL_BAR_CLOSE);
        if signals & SIGNAL_DISPLAY != 0 {
            self.refresh_monitors();
            self.lay_out_pill();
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
        match command {
            Command::PointerTo(x, y) => {
                if self.pointer.target().is_none() {
                    self.refresh_monitors();
                }
                let before = self.active_monitor().map(|monitor| monitor.id);
                self.pointer
                    .move_to(x as f64, y as f64, now, self.dpi_at(x, y));
                // The pill goes with the pointer to another monitor.
                if self.status.is_some()
                    && self.active_monitor().map(|monitor| monitor.id) != before
                {
                    self.status_changed = true;
                }
                self.raise = true;
            }
            Command::PointerClick => {
                self.pointer.click(now);
                self.raise = true;
            }
            Command::PointerHide => self.pointer.hide(now),
            Command::Status(state, text) => {
                self.status = Some((state, text));
                self.status_changed = true;
                self.pill_presence.show(now);
                self.raise = true;
            }
            Command::StatusHide => self.pill_presence.hide(now),
            Command::BarOpen => self.open_bar(),
            Command::BarClose => self.close_bar(),
            Command::Quit => {}
        }
        self.stale = true;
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
            self.bar = Bar::open(area, monitor.dpi, self.instance, self.exclude);
        }
    }

    fn close_bar(&mut self) {
        self.bar = None;
        // Closing the window makes it say it lost the keyboard: not news.
        take_signals(SIGNAL_BAR_ENTER | SIGNAL_BAR_CLOSE);
    }

    /// Read the monitors again and start afresh if any moved or changed size.
    fn refresh_monitors(&mut self) {
        let monitors = monitors();
        if monitors != self.monitors {
            self.monitors = monitors;
            self.forget_surfaces();
        }
    }

    /// Drop every window and picture that depends on a monitor's place or DPI.
    fn forget_surfaces(&mut self) {
        self.surfaces.clear();
        self.pointer_sprite = None;
        self.shown = Frame::default();
        self.stale = true;
    }

    fn dpi_at(&self, x: i32, y: i32) -> u32 {
        layout::monitor_at(&self.monitors, x, y).map_or(96, |m| m.dpi)
    }

    /// The monitor the pill and the bar belong on: the one the tool's
    /// pointer is on, or else the one with the window the person is using,
    /// or else the primary one.
    fn active_monitor(&self) -> Option<Monitor> {
        if let Some((x, y)) = self.pointer.target() {
            return layout::monitor_at(&self.monitors, x.round() as i32, y.round() as i32).copied();
        }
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

    /// Draw the pill's picture for the current status and decide its place.
    /// Nothing is repainted when both come out as they were.
    fn lay_out_pill(&mut self) {
        let Some((state, text)) = &self.status else {
            return;
        };
        let Some(monitor) = self.active_monitor() else {
            self.pill = None;
            self.stale = true;
            return;
        };
        let line = if text.is_empty() {
            state.label()
        } else {
            text.as_str()
        };
        let mask = Font::ui(monitor.dpi, style::PILL_FONT).and_then(|font| {
            let room = layout::pill_text_room(monitor.work.w, monitor.dpi);
            font.mask(&layout::fit_text(line, room, &|s| font.width(s)))
        });
        let sprite = sprite::pill(*state, monitor.dpi, mask.as_ref());
        let rect = layout::pill_rect(monitor.work, sprite.w, monitor.dpi);
        if self
            .pill
            .as_ref()
            .is_some_and(|pill| pill.rect == rect && pill.sprite == sprite)
        {
            return;
        }
        self.versions += 1;
        self.pill = Some(Pill {
            rect,
            version: self.versions,
            sprite,
        });
        self.stale = true;
    }

    /// What should be on screen at `now`.
    fn compose(&self, now: f64) -> Frame {
        let pill = self.pill.as_ref().and_then(|pill| {
            let opacity = opacity_byte(self.pill_presence.opacity(now));
            (opacity > 0).then_some(PillItem {
                rect: pill.rect,
                opacity,
                version: pill.version,
            })
        });
        let presence = self.pointer.opacity(now);
        let pointer = (opacity_byte(presence) > 0).then(|| {
            let (x, y) = self.pointer.position(now);
            let (x, y) = (x.round() as i32, y.round() as i32);
            PointerItem {
                x,
                y,
                opacity: opacity_byte(presence),
                dpi: self.dpi_at(x, y),
            }
        });
        let pulse = self.pointer.pulse(now).and_then(|pulse| {
            let (x, y) = (pulse.x.round() as i32, pulse.y.round() as i32);
            let dpi = self.dpi_at(x, y);
            let opacity = opacity_byte(presence * style::PULSE_OPACITY * (1.0 - pulse.progress));
            let radius = layout::pulse_radius(motion::ease_out(pulse.progress), dpi);
            (opacity > 0).then_some(PulseItem {
                x,
                y,
                radius,
                opacity,
                dpi,
            })
        });
        Frame {
            pill,
            pulse,
            pointer,
        }
    }

    /// Keep one surface for each monitor the frame touches, and no others.
    fn match_surfaces(&mut self, frame: &Frame) {
        let areas = frame.areas();
        let in_use = |rect: &Rect| {
            areas
                .iter()
                .flatten()
                .any(|area| area.intersect(rect).is_some())
        };
        self.surfaces.retain(|surface| in_use(&surface.rect));
        for monitor in &self.monitors {
            let rect = layout::surface_rect(monitor.rect);
            if !in_use(&rect)
                || self
                    .surfaces
                    .iter()
                    .any(|surface| surface.monitor == monitor.id)
            {
                continue;
            }
            if let Some(surface) = Surface::create(monitor.id, rect, self.instance, self.exclude) {
                if self.exclude {
                    self.shared
                        .capture_exclusion
                        .store(surface.excluded, Ordering::Release);
                }
                self.surfaces.push(surface);
            }
        }
    }

    /// Bring the screen up to date: repaint only what changed since the
    /// last frame, on the monitors it touches.
    fn render(&mut self, now: f64) {
        let frame = self.compose(now);
        self.match_surfaces(&frame);
        if let Some(item) = frame.pointer {
            if self.pointer_sprite.as_ref().map(|(dpi, _)| *dpi) != Some(item.dpi) {
                self.pointer_sprite = Some((item.dpi, sprite::pointer(item.dpi)));
            }
        }
        let damage = frame.damage(&self.shown);
        let pill = self.pill.as_ref();
        let pointer = self.pointer_sprite.as_ref().map(|(_, sprite)| sprite);
        for surface in &mut self.surfaces {
            let (ox, oy) = (surface.rect.x, surface.rect.y);
            let whole = surface.is_new();
            let regions: Vec<Rect> = if whole {
                vec![surface.rect]
            } else {
                damage
                    .iter()
                    .filter_map(|area| area.intersect(&surface.rect))
                    .collect()
            };
            for region in regions {
                let local = region.moved(-ox, -oy);
                if let Some(mut canvas) = surface.canvas() {
                    canvas.clip(local);
                    canvas.clear();
                    draw(&mut canvas, (ox, oy), &frame, pill, pointer);
                }
                surface.present((!whole).then_some(local));
            }
            if self.raise {
                surface.raise();
            }
        }
        self.shown = frame;
        self.stale = false;
        self.raise = false;
    }
}

/// Draw a frame, back to front, into a surface whose top-left corner is at
/// `origin` on screen.
fn draw(
    canvas: &mut Canvas<'_>,
    origin: (i32, i32),
    frame: &Frame,
    pill: Option<&Pill>,
    pointer: Option<&Sprite>,
) {
    let (ox, oy) = origin;
    if let (Some(item), Some(pill)) = (frame.pill, pill) {
        canvas.image(item.rect.moved(-ox, -oy), &pill.sprite.px, item.opacity);
    }
    if let Some(item) = frame.pulse {
        let (cx, cy) = ((item.x - ox) as f32 + 0.5, (item.y - oy) as f32 + 0.5);
        let color = style::POINTER_FILL.faded(item.opacity as f32 / 255.0);
        canvas.ring(
            cx,
            cy,
            item.radius,
            dpf(style::PULSE_WIDTH, item.dpi),
            color,
        );
    }
    if let (Some(item), Some(sprite)) = (frame.pointer, pointer) {
        let reach = sprite.w / 2;
        let area = Rect::new(item.x - ox - reach, item.y - oy - reach, sprite.w, sprite.h);
        canvas.image(area, &sprite.px, item.opacity);
    }
}

/// Sleep until a message arrives for this thread.
fn wait_for_message() {
    // SAFETY: no arguments.
    if unsafe { WaitMessage() }.is_err() {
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
    use windows::Win32::UI::HiDpi::GetDpiForWindow;

    use super::*;

    // Nothing here is shown on screen: the host window is never visible.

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
