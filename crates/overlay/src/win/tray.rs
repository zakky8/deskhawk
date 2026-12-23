//! The icon in the notification area.
//!
//! It has a thread and a hidden window of its own. While its menu is open the
//! system runs a message loop inside the call that opened it, and on the
//! overlay's thread that would stop the pointer in its tracks. The calls that
//! talk to the taskbar can also take a while when Explorer is busy.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::size_of;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::UI::HiDpi::{
    GetSystemMetricsForDpi, SetThreadDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
    NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreateIconIndirect, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, EndMenu,
    GetCursorPos, GetForegroundWindow, GetMessageW, IsWindow, KillTimer, PeekMessageW,
    PostMessageW, RegisterWindowMessageW, SetForegroundWindow, SetTimer, TrackPopupMenuEx,
    TranslateMessage, HICON, ICONINFO, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MSGFLT_ALLOW,
    PM_REMOVE, SM_CXSMICON, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_CLOSE, WM_CONTEXTMENU, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONUP, WM_NULL, WM_QUIT,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_SYSCOMMAND, WM_TIMER, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::{guarded, monitors, settings, wait_for_message, wide, BROKEN};
use crate::paint::pixels;
use crate::sprite::{self, Sprite};
use crate::Tray;

/// Posted to the window when there is a new icon to show.
const WM_NEWS: u32 = WM_APP + 1;
/// Posted to end the thread, which also looks at [`LinkState::end`]: other
/// programs can send any message, and none of them ends it.
const WM_END: u32 = WM_APP + 3;
/// What the shell sends for the mouse and the keyboard on the icon.
const WM_ICON: u32 = WM_APP + 2;
/// `NIN_SELECT` with the key flag: the icon was chosen with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const ICON_ID: u32 = 1;
const ITEM_STOP: usize = 1;
/// The most UTF-16 units of a tip, without the NUL at its end.
const TIP_UNITS: usize = 127;

/// How long to wait before the icon is offered to the taskbar again, after
/// each time it was not taken. The overlay's thread waits the same way when
/// the icon's own thread could not be started.
pub const RETRIES_MS: [u32; 10] = [
    250, 500, 1000, 2000, 4000, 8000, 10_000, 10_000, 10_000, 15_000,
];
/// The wait after those, for as long as it takes: the icon has the way to
/// stop, so it is never given up.
pub const RETRY_ON_MS: u32 = 20_000;

/// How often the taskbar is asked whether it still has the icon. Another
/// program can take it away, and nobody says so.
const LOOK_AGAIN_MS: u32 = RETRY_ON_MS;

/// The wait after something was refused `refused` times in a row before.
pub fn retry_wait(refused: usize) -> u32 {
    RETRIES_MS.get(refused).copied().unwrap_or(RETRY_ON_MS)
}

/// What the overlay's thread and the icon's thread share.
#[derive(Default)]
struct Link(Mutex<LinkState>);

#[derive(Default)]
struct LinkState {
    /// The icon's window as a number, 0 while there is none. A handle whose
    /// window is gone can be given to a window of any program, so it is
    /// cleared first, under the same lock that a post is made under.
    window: isize,
    /// What should be shown now. Only the last word counts.
    news: Option<Option<Tray>>,
    /// The window was told of the news.
    told: bool,
    /// The overlay is going.
    end: bool,
    /// The thread has ended, or is about to and shows nothing any more.
    gone: bool,
}

impl LinkState {
    fn post(&self, message: u32) -> bool {
        // SAFETY: a plain message with no pointers, to a window that lives
        // for as long as the lock is held.
        self.window != 0
            && unsafe {
                let window = HWND(self.window as *mut c_void);
                PostMessageW(Some(window), message, WPARAM(0), LPARAM(0))
            }
            .is_ok()
    }
}

impl Link {
    fn state(&self) -> MutexGuard<'_, LinkState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, tray: Option<Tray>) {
        let mut state = self.state();
        state.news = Some(tray);
        if !state.told {
            state.told = state.post(WM_NEWS);
        }
    }

    /// The window is there. False when it is not wanted any more.
    fn open(&self, window: HWND) -> bool {
        let mut state = self.state();
        if !state.end {
            state.window = window.0 as isize;
            state.told = false;
        }
        !state.end
    }

    fn is_ending(&self) -> bool {
        self.state().end
    }

    /// The window is about to go.
    fn close(&self) {
        self.state().window = 0;
    }

    fn take_news(&self) -> Option<Option<Tray>> {
        let mut state = self.state();
        state.told = false;
        state.news.take()
    }
}

/// The overlay's end of the icon's thread.
pub struct TrayIcon {
    link: Arc<Link>,
    thread: Option<JoinHandle<()>>,
}

#[cfg(test)]
impl TrayIcon {
    /// One with no thread and no icon, for tests of its other end.
    pub fn without_a_thread() -> TrayIcon {
        TrayIcon {
            link: Arc::default(),
            thread: None,
        }
    }

    pub fn told(&self) -> Option<Option<Tray>> {
        self.link.take_news()
    }

    pub fn end(&self) {
        self.link.state().gone = true;
    }
}

impl TrayIcon {
    /// `None` when the system will not make the thread or its window. `broken`
    /// is set when the window's procedure panics. `ended` is called on the
    /// icon's thread when that ends, for whatever reason.
    pub fn start(
        instance: HINSTANCE,
        on_stop: Option<Sender<()>>,
        broken: Arc<AtomicBool>,
        ended: Box<dyn Fn() + Send>,
    ) -> Option<TrayIcon> {
        let link = Arc::new(Link::default());
        let (ready, started) = mpsc::channel();
        let instance = instance.0 as isize;
        let for_thread = Arc::clone(&link);
        let thread = std::thread::Builder::new()
            .name("deskhawk-tray".into())
            .spawn(move || {
                let _ = BROKEN.try_with(|own| own.set(broken));
                // However the thread ends, nobody posts to it afterwards.
                let _closed = Closed(Arc::clone(&for_thread), ended);
                run(instance, on_stop, &for_thread, ready);
            })
            .ok()?;
        // The thread answers at once, or ends and drops its end.
        started.recv().ok()?;
        Some(TrayIcon {
            link,
            thread: Some(thread),
        })
    }

    /// Show, change or (with `None`) remove the icon.
    pub fn set(&self, tray: Option<Tray>) {
        self.link.set(tray);
    }

    /// The thread is gone, and the icon with it.
    pub fn has_ended(&self) -> bool {
        self.link.state().gone
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let told = {
            let mut state = self.link.state();
            state.end = true;
            // With no window the thread has ended, or is about to.
            state.window == 0 || state.post(WM_END)
        };
        if let (true, Some(thread)) = (told, self.thread.take()) {
            let _ = thread.join();
        }
    }
}

struct Closed(Arc<Link>, Box<dyn Fn() + Send>);

impl Drop for Closed {
    fn drop(&mut self) {
        {
            let mut state = self.0.state();
            state.window = 0;
            state.gone = true;
        }
        (self.1)();
    }
}

/// The calls to the system that keep the icon.
trait Shell {
    fn notify(&mut self, what: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool;
    /// Send [`WM_TIMER`] once after this many milliseconds, or not at all.
    /// False when the system has no timer.
    fn wake_in(&mut self, window: HWND, wait: Option<u32>) -> bool;
    /// `None` when the system will not make the icon.
    fn icon(&mut self, picture: &Sprite) -> Option<Icon> {
        Icon::new(picture)
    }
}

struct Taskbar;

impl Shell for Taskbar {
    fn notify(&mut self, what: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        // SAFETY: `data` is complete, and its icon lives through the call.
        unsafe { Shell_NotifyIconW(what, data) }.as_bool()
    }

    fn wake_in(&mut self, window: HWND, wait: Option<u32>) -> bool {
        // SAFETY: plain calls on our own window, with no callback.
        unsafe {
            match wait {
                Some(wait) => SetTimer(Some(window), TIMER_RETRY, wait, None) != 0,
                None => KillTimer(Some(window), TIMER_RETRY).is_ok(),
            }
        }
    }
}

const TIMER_RETRY: usize = 1;

/// The calls to the system that show the icon's menu.
trait Menus {
    /// Where the person's mouse is.
    fn mouse(&self) -> (i32, i32);
    fn front(&self) -> HWND;
    fn exists(&self, window: HWND) -> bool;
    fn bring_to_front(&self, window: HWND);
    /// Show a menu for `window` with a heading and, with `stop`, the entry
    /// that stops. It returns when the menu is closed: true when that entry
    /// was chosen.
    fn ask(&self, window: HWND, heading: &str, stop: bool, at: (i32, i32)) -> bool;
    /// Close the menu that is open on this thread, if any.
    fn close(&self);
}

struct System;

impl Menus for System {
    fn mouse(&self) -> (i32, i32) {
        let mut mouse = POINT::default();
        // SAFETY: `mouse` is a valid POINT for the call to fill.
        let _ = unsafe { GetCursorPos(&mut mouse) };
        (mouse.x, mouse.y)
    }

    fn front(&self) -> HWND {
        // SAFETY: no arguments; the result may be null.
        unsafe { GetForegroundWindow() }
    }

    fn exists(&self, window: HWND) -> bool {
        // SAFETY: takes any window handle.
        unsafe { IsWindow(Some(window)) }.as_bool()
    }

    fn bring_to_front(&self, window: HWND) {
        // SAFETY: takes any window handle. The system may refuse.
        let _ = unsafe { SetForegroundWindow(window) };
    }

    fn ask(&self, window: HWND, heading: &str, stop: bool, (x, y): (i32, i32)) -> bool {
        let heading = wide(heading);
        // SAFETY: the menu is made, shown and destroyed here; the texts are
        // NUL-terminated and outlive the calls. The empty message after it is
        // what the documentation asks for.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return false;
            };
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(heading.as_ptr()));
            if stop {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                let _ = AppendMenuW(menu, MF_STRING, ITEM_STOP, w!("Stop"));
            }
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
            let chosen = TrackPopupMenuEx(menu, flags.0, x, y, window, None);
            let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            chosen.0 as usize == ITEM_STOP
        }
    }

    fn close(&self) {
        // SAFETY: no arguments; it acts on this thread alone.
        let _ = unsafe { EndMenu() };
    }
}

/// What the icon's window works with. Its window procedure reaches it through
/// a thread-local.
struct Desk {
    window: HWND,
    link: Arc<Link>,
    shell: Box<dyn Shell>,
    on_stop: Option<Sender<()>>,
    /// What should be there, whether or not the taskbar has it.
    wanted: Option<Tray>,
    /// The taskbar said that it has our icon, maybe an earlier one.
    added: bool,
    /// The taskbar has what is wanted.
    shown: bool,
    /// The icon was offered since it was last removed, so the taskbar can
    /// have it whatever it said: it also says no when it is only slow.
    offered: bool,
    /// This taskbar took it at least once since then, so it surely has it.
    taken: bool,
    /// How often in a row it was not made, or the taskbar did not take it or
    /// let it go.
    refused: usize,
    /// The timer for another try, or for another look at an icon that is
    /// there, runs.
    waits: bool,
    /// When to try again though the system had no timer for it. The loop of
    /// the thread waits for that.
    untimed: Option<Instant>,
    /// The picture of what is wanted. `None` when the system did not make it.
    icon: Option<Icon>,
}

// What there is to do for the desk. Calls to the shell let messages in, so a
// message can arrive while the desk is in use. It then leaves a note here,
// which is acted on as soon as the desk is free.
const NOTE_NEWS: u32 = 1;
/// The icon's size or colours may be others.
const NOTE_LOOK: u32 = 2;
/// Explorer made a new taskbar, which knows nothing of the icon.
const NOTE_TASKBAR: u32 = 4;
const NOTE_RETRY: u32 = 8;

thread_local! {
    static DESK: RefCell<Option<Desk>> = const { RefCell::new(None) };
    static NOTES: Cell<u32> = const { Cell::new(0) };
    /// The message that says Explorer made a new taskbar.
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    // What a message needs at once, because the desk can be in use.
    static LINK: RefCell<Option<Arc<Link>>> = const { RefCell::new(None) };
    static MENUS: RefCell<Option<Rc<dyn Menus>>> = const { RefCell::new(None) };
    /// The taskbar sends the messages of [`NOTIFYICON_VERSION_4`].
    static MODERN: Cell<bool> = const { Cell::new(false) };
    /// Where the person asked for the menu, until it opens.
    static CLICK: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

fn menus() -> Option<Rc<dyn Menus>> {
    let menus = MENUS.try_with(|menus| menus.try_borrow().ok()?.clone());
    menus.ok().flatten()
}

/// The overlay asked for the end of this thread.
fn is_ending() -> bool {
    let ending = LINK.try_with(|link| {
        let link = link.try_borrow().ok()?;
        link.as_ref().map(|link| link.is_ending())
    });
    ending.ok().flatten() == Some(true)
}

/// Do something outside the window's procedure with the same shelter: a panic
/// is told and does not end the thread.
fn sheltered(call: impl FnOnce()) {
    guarded(WM_NULL, || {
        call();
        LRESULT(0)
    });
}

fn note(bits: u32) {
    let _ = NOTES.try_with(|notes| notes.set(notes.get() | bits));
    loop {
        let bits = NOTES.try_with(Cell::take).unwrap_or(0);
        if bits == 0 {
            break;
        }
        if with_desk(|desk| desk.act(bits)).is_none() {
            // In use further up, where this same loop goes on with it.
            let _ = NOTES.try_with(|notes| notes.set(notes.get() | bits));
            return;
        }
    }
    answer_click();
}

/// Open the menu if the person asked for it. While the desk is in use the
/// wish stays, and [`note`] comes back to it when the desk is free.
fn answer_click() {
    if is_ending() || with_desk(|_| ()).is_none() {
        return;
    }
    let click = CLICK.try_with(Cell::take).ok().flatten();
    if let (Some(at), Some(menus)) = (click, menus()) {
        open_menu(&*menus, at);
    }
}

fn run(instance: isize, on_stop: Option<Sender<()>>, link: &Arc<Link>, ready: Sender<()>) {
    // SAFETY: changes how this thread alone sees sizes and coordinates.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let Some(window) = make_window(instance) else {
        return;
    };
    if link.open(window) {
        LINK.set(Some(Arc::clone(link)));
        MENUS.set(Some(Rc::new(System)));
        DESK.set(Some(Desk::new(
            window,
            Arc::clone(link),
            Box::new(Taskbar),
            on_stop,
        )));
        let _ = ready.send(());
        sheltered(|| note(NOTE_NEWS));
        listen(link);
        link.close();
        if let Some(mut desk) = DESK.take() {
            desk.wanted = None;
            sheltered(move || desk.apply());
        }
    }
    // SAFETY: our own window, on the thread that made it, destroyed once.
    let _ = unsafe { DestroyWindow(window) };
}

/// Handle the window's messages until the overlay asks for the end.
fn listen(link: &Link) {
    let mut msg = MSG::default();
    while !link.is_ending() {
        if let Some(at) = with_desk(|desk| desk.untimed).flatten() {
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                sheltered(|| note(NOTE_RETRY));
                continue;
            }
            // SAFETY: `msg` is valid to fill; this thread owns the window.
            if !unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                wait_for_message(Some(left.as_secs_f64() * 1000.0));
                continue;
            }
        } else {
            // SAFETY: as above.
            if unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 < 0 {
                // No more messages can be had. The overlay's thread starts
                // another thread for the icon after a while.
                return;
            }
        }
        // Only the overlay ends this thread, and it says so in the link: a
        // quit message is from another program.
        if msg.message != WM_QUIT {
            // SAFETY: passing on a message this thread just received.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

fn make_window(instance: isize) -> Option<HWND> {
    let class = wide(crate::TRAY_CLASS);
    // It is a top-level window, because those hear about a new taskbar.
    // SAFETY: the class name is NUL-terminated and outlives the call.
    let window = unsafe {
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
            Some(HINSTANCE(instance as *mut c_void)),
            None,
        )
    }
    .ok()?;
    // SAFETY: a constant name; our own window. The filter lets Explorer's
    // message through when this program runs elevated and Explorer does not.
    unsafe {
        let message = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None);
        TASKBAR_CREATED.set(message);
    }
    Some(window)
}

/// Call `f` with the thread's desk, unless it is in use further up.
fn with_desk<T>(f: impl FnOnce(&mut Desk) -> T) -> Option<T> {
    DESK.try_with(|desk| desk.try_borrow_mut().ok()?.as_mut().map(f))
        .ok()
        .flatten()
}

pub(super) extern "system" fn tray_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    guarded(msg, || on_message(window, msg, wparam, lparam))
}

fn on_message(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NEWS => note(NOTE_NEWS),
        WM_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            let modern = MODERN.try_with(Cell::get).unwrap_or(false);
            if let Some(menus) = menus().filter(|_| opens_menu(event, modern)) {
                let x = (wparam.0 & 0xFFFF) as u16 as i16 as i32;
                let y = (wparam.0 >> 16 & 0xFFFF) as u16 as i16 as i32;
                // The older messages do not say where.
                let at = if modern { (x, y) } else { menus.mouse() };
                let _ = CLICK.try_with(|click| click.set(Some(at)));
                answer_click();
            }
        }
        // From the overlay, when it is dropped. An open menu goes, and then
        // the loop sees that it has to end.
        WM_END => {
            if let Some(menus) = menus().filter(|_| is_ending()) {
                menus.close();
            }
        }
        // From outside, as when a tool closes all windows. The way to stop
        // has to stay for as long as the overlay does. The system commands
        // close, move and hide windows too, or open a menu.
        WM_CLOSE | WM_SYSCOMMAND => {}
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => {
            note(NOTE_LOOK);
        }
        WM_TIMER if wparam.0 == TIMER_RETRY => note(NOTE_RETRY),
        _ if msg != 0 && msg == TASKBAR_CREATED.get() => note(NOTE_TASKBAR),
        // SAFETY: forwarding the message we were given, unchanged.
        _ => return unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
    LRESULT(0)
}

impl Desk {
    fn new(
        window: HWND,
        link: Arc<Link>,
        shell: Box<dyn Shell>,
        on_stop: Option<Sender<()>>,
    ) -> Desk {
        Desk {
            window,
            link,
            shell,
            on_stop,
            wanted: None,
            added: false,
            shown: false,
            offered: false,
            taken: false,
            refused: 0,
            waits: false,
            untimed: None,
            icon: None,
        }
    }

    /// Do what the notes say.
    fn act(&mut self, notes: u32) {
        let mut apply = false;
        let mut redraw = false;
        if notes & NOTE_TASKBAR != 0 {
            self.added = false;
            self.taken = false;
            self.refused = 0;
            (apply, redraw) = (true, true);
        }
        if notes & NOTE_LOOK != 0 && self.wanted.is_some() {
            self.refused = 0;
            (apply, redraw) = (true, true);
        }
        if notes & NOTE_RETRY != 0 {
            // A timer of the system goes on until it is told to stop.
            self.wait(None);
            // Also when it is shown: to change it is how to find out that it is
            // still there, and one that is gone is added.
            if self.wanted.is_some() {
                apply = true;
                redraw |= self.icon.is_none();
            }
            apply |= self.wanted.is_none() && self.offered;
        }
        if notes & NOTE_NEWS != 0 {
            if let Some(tray) = self.link.take_news() {
                if tray != self.wanted || !self.shown {
                    self.wanted = tray;
                    self.refused = 0;
                    (apply, redraw) = (true, true);
                }
            }
        }
        if redraw {
            self.redraw();
        }
        if apply {
            self.apply();
        }
    }

    fn redraw(&mut self) {
        let Some(tray) = &self.wanted else {
            return;
        };
        // The taskbar with the icons is on the primary monitor.
        let dpi = monitors()
            .iter()
            .find(|monitor| monitor.primary)
            .map_or(96, |monitor| monitor.dpi);
        // SAFETY: plain query.
        let side = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.clamp(8, 256);
        let picture = sprite::tray(
            tray.state,
            side,
            &settings::read_palette(),
            settings::taskbar_theme(),
        );
        // The taskbar copies an icon, so the one before can go now. It also goes
        // when there is no new one: it is the picture of something else.
        self.icon = self.shell.icon(&picture);
    }

    /// Bring the taskbar to what is wanted. What it refuses is tried again
    /// after a while, for as long as it takes. When there is no picture for the
    /// icon, one that is there keeps its picture and gets the new tip at once:
    /// the words are true, and the way to stop stays.
    fn apply(&mut self) {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            ..Default::default()
        };
        let Some(tray) = &self.wanted else {
            self.added = false;
            self.shown = false;
            self.icon = None;
            let gone = !self.offered || self.shell.notify(NIM_DELETE, &data);
            // A taskbar that never had the icon says no each time. It is not
            // asked for ever, only for as long as one can be slow.
            if gone || (!self.taken && self.refused >= RETRIES_MS.len()) {
                self.offered = false;
                self.taken = false;
                self.refused = 0;
                self.wait(None);
            } else {
                self.try_later();
            }
            return;
        };
        self.shown = false;
        data.uFlags = NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = WM_ICON;
        for (slot, unit) in data.szTip.iter_mut().zip(cut(&words(tray), TIP_UNITS)) {
            *slot = unit;
        }
        if let Some(icon) = &self.icon {
            data.uFlags |= NIF_ICON;
            data.hIcon = icon.0;
            self.shown = self.added && self.shell.notify(NIM_MODIFY, &data);
            if !self.shown {
                self.offered = true;
                // Adding fails for an icon the taskbar still has, for example
                // when it said that it is new and was not.
                self.added =
                    self.shell.notify(NIM_ADD, &data) || self.shell.notify(NIM_MODIFY, &data);
                self.shown = self.added;
                self.taken |= self.added;
                if self.added {
                    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                    let modern = self.shell.notify(NIM_SETVERSION, &data);
                    let _ = MODERN.try_with(|own| own.set(modern));
                }
            }
        } else if self.added {
            self.shell.notify(NIM_MODIFY, &data);
        }
        if self.shown {
            self.refused = 0;
            self.wait(Some(LOOK_AGAIN_MS));
        } else {
            self.try_later();
        }
    }

    fn try_later(&mut self) {
        let wait = retry_wait(self.refused);
        self.refused = self.refused.saturating_add(1);
        self.wait(Some(wait));
    }

    /// Try again after this many milliseconds, or not at all.
    fn wait(&mut self, wait: Option<u32>) {
        self.untimed = None;
        match wait {
            Some(wait) => {
                self.waits = self.shell.wake_in(self.window, Some(wait));
                if !self.waits {
                    self.untimed = Some(Instant::now() + Duration::from_millis(wait.into()));
                }
            }
            None if std::mem::take(&mut self.waits) => {
                self.shell.wake_in(self.window, None);
            }
            None => {}
        }
    }
}

/// What the icon says: the caller's words, or else those of the capsule.
fn words(tray: &Tray) -> String {
    if tray.tip.trim().is_empty() {
        format!("DeskHawk: {}", sprite::state_word(tray.state))
    } else {
        tray.tip.clone()
    }
}

/// The same as the text of a menu entry, where one "&" underlines the letter
/// after it and two are drawn as one.
fn heading(tray: &Tray) -> String {
    let words = String::from_utf16_lossy(&cut(&words(tray), TIP_UNITS));
    words.replace('&', "&&")
}

/// `text` as at most `most` UTF-16 units, with no character cut in half.
fn cut(text: &str, most: usize) -> Vec<u16> {
    let mut units = Vec::new();
    for c in text.chars() {
        let mut pair = [0; 2];
        let c = c.encode_utf16(&mut pair);
        if units.len() + c.len() > most {
            break;
        }
        units.extend_from_slice(c);
    }
    units
}

/// True when the menu's window `ours` is still in front after the menu, or
/// nothing is, and another window was there `before`.
fn gives_back(front: HWND, ours: HWND, before: HWND) -> bool {
    (front == ours || front.is_invalid()) && before != ours && !before.is_invalid()
}

/// True for a message of the shell that asks for the menu. In the older form,
/// which the taskbar keeps to when it refused the newer one, that is letting
/// go of a mouse button. Newer taskbars send that too, right before the message
/// that counts there, so each form has its own and the menu opens once.
fn opens_menu(event: u32, modern: bool) -> bool {
    match event {
        NIN_KEYSELECT => true,
        NIN_SELECT | WM_CONTEXTMENU => modern,
        WM_LBUTTONUP | WM_RBUTTONUP => !modern,
        _ => false,
    }
}

/// Open the menu at a point and act on what is chosen. It returns when the
/// menu is closed.
fn open_menu(menus: &dyn Menus, at: (i32, i32)) {
    let Some((window, heading, on_stop)) = with_desk(|desk| {
        let heading = desk.wanted.as_ref().map(heading);
        (desk.window, heading, desk.on_stop.clone())
    }) else {
        return;
    };
    let Some(heading) = heading else {
        return;
    };
    // The window has to be in front for the menu to close when the person
    // clicks elsewhere.
    let before = menus.front();
    menus.bring_to_front(window);
    let stops = menus.ask(window, &heading, on_stop.is_some(), at);
    // First of all, so that nothing can hold up a stop.
    if let (true, Some(on_stop)) = (stops, on_stop) {
        let _ = on_stop.send(());
    }
    // The window that was in front before gets its place back, unless the
    // person already went to another one.
    if gives_back(menus.front(), window, before) && menus.exists(before) {
        menus.bring_to_front(before);
    }
}

/// An icon of the system made from a picture.
struct Icon(HICON);

impl Icon {
    fn new(picture: &Sprite) -> Option<Icon> {
        let (w, h) = (picture.w, picture.h);
        let count = pixels(w, h)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // The mask is all zeros: the picture's own alpha decides.
        let mask = vec![0u8; ((w + 15) / 16 * 2 * h) as usize];
        // SAFETY: `info` describes a 32-bit bitmap of `w * h` pixels, which
        // is how many are copied into `bits`; the mask has a full row of
        // 16-bit words for each line. The system copies both bitmaps into the
        // icon, so they are deleted here.
        unsafe {
            let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if bits.is_null() || picture.px.len() != count {
                let _ = DeleteObject(color.into());
                return None;
            }
            let mask = CreateBitmap(w, h, 1, 1, Some(mask.as_ptr().cast()));
            let to = std::slice::from_raw_parts_mut(bits.cast::<u32>(), count);
            for (to, from) in to.iter_mut().zip(&picture.px) {
                *to = straight(*from);
            }
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            });
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
            icon.ok().map(Icon)
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: made by `new`, not shared, destroyed once.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

/// A premultiplied pixel with straight alpha, which is what icons hold.
fn straight(pixel: u32) -> u32 {
    let a = pixel >> 24;
    if a == 0 {
        return 0;
    }
    let channel = |shift: u32| ((((pixel >> shift) & 0xFF) * 255 + a / 2) / a).min(255) << shift;
    a << 24 | channel(16) | channel(8) | channel(0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows::Win32::UI::WindowsAndMessaging::PM_NOREMOVE;

    use super::*;
    use crate::style::{Palette, Theme, STATES};
    use crate::State;

    #[test]
    fn alpha_is_taken_out_of_the_colours() {
        assert_eq!(straight(0), 0);
        assert_eq!(straight(0xFF12_3456), 0xFF12_3456);
        assert_eq!(straight(0x8080_4000), 0x80FF_8000);
    }

    #[test]
    fn the_system_takes_every_icon() {
        for side in [16, 20, 24, 32] {
            for state in STATES {
                let picture = sprite::tray(state, side, &Palette::STANDARD, Theme::Light);
                assert!(Icon::new(&picture).is_some(), "{state:?} at {side}");
            }
        }
    }

    #[test]
    fn a_long_tip_is_cut_between_characters() {
        assert_eq!(cut("abc", 5).len(), 3);
        assert_eq!(cut("abcdef", 5).len(), 5);
        assert_eq!(cut("abcd\u{1F600}", 5).len(), 4, "no half of a pair");
    }

    /// What the desk asked of the shell, and what the shell does.
    #[derive(Default)]
    struct Log {
        said: Vec<&'static str>,
        /// The tip and the picture that the taskbar has.
        has: Option<(String, isize)>,
        waits: Vec<Option<u32>>,
        refuses: bool,
        refuses_icons: bool,
        refuses_timers: bool,
        /// It keeps to the older messages.
        old: bool,
        fails: bool,
        /// A message that comes in during the next call that adds.
        meanwhile: u32,
        /// The person clicks the icon during the next call that changes it.
        clicked: bool,
    }

    struct Fake(Rc<RefCell<Log>>);

    impl Shell for Fake {
        fn notify(&mut self, what: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
            let mut log = self.0.borrow_mut();
            log.said.push(match what {
                NIM_ADD => "add",
                NIM_MODIFY => "modify",
                NIM_DELETE => "delete",
                _ => "version",
            });
            let can = what == NIM_ADD || (what == NIM_MODIFY && log.has.is_some());
            if can && !log.refuses {
                let tip = String::from_utf16_lossy(&{ data.szTip });
                let tip = tip.trim_end_matches('\0').to_string();
                let picture = if data.uFlags.contains(NIF_ICON) {
                    { data.hIcon }.0 as isize
                } else {
                    log.has.as_ref().map_or(0, |(_, picture)| *picture)
                };
                log.has = Some((tip, picture));
            }
            let clicked = what == NIM_MODIFY && std::mem::take(&mut log.clicked);
            let refuses = log.refuses || (what == NIM_SETVERSION && log.old);
            let fails = log.fails;
            let message = if what == NIM_ADD {
                std::mem::take(&mut log.meanwhile)
            } else {
                0
            };
            // It has no icon to change, or has one no longer.
            let refuses = refuses || (what == NIM_MODIFY && log.has.is_none());
            if what == NIM_DELETE && !refuses {
                log.has = None;
            }
            drop(log);
            assert!(!fails, "a failure for a test");
            if message != 0 {
                send(message);
            }
            if clicked {
                click_at(WM_CONTEXTMENU, (3, 4));
            }
            !refuses
        }

        fn wake_in(&mut self, _: HWND, wait: Option<u32>) -> bool {
            let mut log = self.0.borrow_mut();
            log.waits.push(wait);
            wait.is_none() || !log.refuses_timers
        }

        fn icon(&mut self, picture: &Sprite) -> Option<Icon> {
            let refuses = self.0.borrow().refuses_icons;
            (!refuses).then(|| Icon::new(picture)).flatten()
        }
    }

    const OURS: HWND = HWND(0x10 as *mut c_void);
    const APP: HWND = HWND(0x20 as *mut c_void);
    const OTHER: HWND = HWND(0x30 as *mut c_void);

    /// A screen with a menu on which the person chooses "Stop" when there is
    /// such an entry.
    struct Person {
        front: Cell<HWND>,
        /// Where they go while the menu is open.
        goes_to: Option<HWND>,
        app_closes: bool,
        asked: RefCell<Vec<(i32, i32)>>,
        headings: RefCell<Vec<String>>,
        /// How often an open menu was closed.
        closed: Cell<u32>,
        /// The windows brought to the front, and whether "Stop" had come
        /// through by then.
        brought: RefCell<Vec<(HWND, bool)>>,
        stopped: Option<mpsc::Receiver<()>>,
    }

    impl Default for Person {
        fn default() -> Self {
            Person {
                front: Cell::new(APP),
                goes_to: None,
                app_closes: false,
                asked: RefCell::default(),
                headings: RefCell::default(),
                closed: Cell::default(),
                brought: RefCell::default(),
                stopped: None,
            }
        }
    }

    impl Menus for Person {
        fn mouse(&self) -> (i32, i32) {
            (7, 8)
        }
        fn front(&self) -> HWND {
            self.front.get()
        }
        fn exists(&self, window: HWND) -> bool {
            !(self.app_closes && window == APP)
        }
        fn bring_to_front(&self, window: HWND) {
            let stopped = self.stopped.as_ref().is_some_and(|s| s.try_recv().is_ok());
            self.brought.borrow_mut().push((window, stopped));
            self.front.set(window);
        }
        fn ask(&self, window: HWND, heading: &str, stop: bool, at: (i32, i32)) -> bool {
            self.headings.borrow_mut().push(heading.into());
            assert_eq!(self.front.get(), window, "or it does not close");
            self.asked.borrow_mut().push(at);
            if let Some(other) = self.goes_to {
                self.front.set(other);
            }
            stop
        }
        fn close(&self) {
            self.closed.set(self.closed.get() + 1);
        }
    }

    fn click_at(event: u32, (x, y): (usize, usize)) {
        let event = LPARAM((ICON_ID << 16 | event) as isize);
        tray_proc(HWND::default(), WM_ICON, WPARAM(y << 16 | x), event);
    }

    fn send(message: u32) {
        let wparam = if message == WM_TIMER { TIMER_RETRY } else { 0 };
        tray_proc(HWND::default(), message, WPARAM(wparam), LPARAM(0));
    }

    /// The thread's desk, with no window and no taskbar.
    fn desk() -> (Arc<Link>, Rc<RefCell<Log>>) {
        let (link, log) = (Arc::new(Link::default()), Rc::default());
        LINK.set(Some(Arc::clone(&link)));
        MENUS.set(Some(Rc::new(Person::default())));
        MODERN.set(false);
        let shell = Box::new(Fake(Rc::clone(&log)));
        DESK.set(Some(Desk::new(OURS, Arc::clone(&link), shell, None)));
        (link, log)
    }

    /// The message for a new taskbar, as making the window finds it out.
    fn created() -> u32 {
        let instance = super::super::classes().expect("window classes");
        let window = make_window(instance.0 as isize).expect("a hidden window");
        // SAFETY: our own window, on the thread that made it.
        let _ = unsafe { DestroyWindow(window) };
        // SAFETY: a constant name.
        let message = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        assert_ne!(message, 0);
        message
    }

    fn show(link: &Link, tip: &str) {
        link.set(Some(Tray {
            state: State::Acting,
            tip: tip.into(),
        }));
        send(WM_NEWS);
    }

    fn said(log: &RefCell<Log>) -> Vec<&'static str> {
        std::mem::take(&mut log.borrow_mut().said)
    }

    fn has(log: &RefCell<Log>) -> String {
        let log = log.borrow();
        let (tip, icon) = log.has.as_ref().expect("an icon");
        assert_ne!(*icon, 0, "a tip comes with its picture");
        tip.clone()
    }

    #[test]
    fn a_new_taskbar_gets_the_icon_and_a_request_to_close_is_ignored() {
        let created = created();
        let (link, log) = desk();
        show(&link, "one");
        assert_eq!(said(&log), ["add", "version"]);
        show(&link, "two");
        assert_eq!(said(&log), ["modify"]);
        send(created);
        assert_eq!(said(&log), ["add", "version"]);
        // Neither is what the overlay ends the thread with.
        for foreign in [WM_CLOSE, WM_END, WM_SYSCOMMAND] {
            send(foreign);
            assert!(!is_ending());
        }
        let mut msg = Default::default();
        // SAFETY: `msg` is valid to fill; this looks for a quit message on
        // this thread and takes nothing.
        let quits = unsafe { PeekMessageW(&mut msg, None, WM_QUIT, WM_QUIT, PM_NOREMOVE) };
        assert!(!quits.as_bool(), "the loop goes on");
        show(&link, "three");
        assert_eq!(said(&log), ["modify"]);
        link.state().end = true;
        assert!(is_ending());
    }

    #[test]
    fn no_message_from_another_program_ends_the_thread() {
        let instance = super::super::classes().expect("window classes");
        let ends = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&ends);
        let ended = Box::new(move || {
            count.fetch_add(1, Ordering::AcqRel);
        });
        // No icon is asked for, so the taskbar hears nothing of this.
        let icon = TrayIcon::start(instance, None, Arc::default(), ended).expect("a thread");
        for _ in 0..20 {
            for foreign in [WM_QUIT, WM_END, WM_CLOSE] {
                assert!(icon.link.state().post(foreign));
            }
        }
        icon.set(None);
        let asked = Instant::now();
        while icon.link.state().news.is_some() {
            assert!(!icon.has_ended(), "the thread is there");
            assert!(asked.elapsed() < Duration::from_secs(10), "it answers");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!icon.has_ended());
        assert_eq!(ends.load(Ordering::Acquire), 0);

        // The overlay ends it, and then nobody posts to its window.
        let link = Arc::clone(&icon.link);
        drop(icon);
        assert_eq!(ends.load(Ordering::Acquire), 1);
        assert!(link.state().gone && !link.state().post(WM_NEWS));
    }

    fn last_wait(log: &RefCell<Log>) -> Option<u32> {
        log.borrow().waits.last().copied().flatten()
    }

    #[test]
    fn a_taskbar_that_does_not_take_the_icon_is_asked_for_as_long_as_it_takes() {
        let created = created();
        let (link, log) = desk();
        log.borrow_mut().refuses = true;
        show(&link, "one");
        for i in 0..200 {
            let wait = last_wait(&log).expect("another try is planned");
            match RETRIES_MS.get(i) {
                Some(first) => assert_eq!(wait, *first),
                None => assert!((15_000..=30_000).contains(&wait)),
            }
            said(&log);
            send(WM_TIMER);
            assert_eq!(said(&log), ["add", "modify"]);
        }
        log.borrow_mut().refuses = false;
        send(WM_TIMER);
        assert_eq!(said(&log), ["add", "version"]);
        assert_eq!(last_wait(&log), Some(LOOK_AGAIN_MS));

        // The same for another state of an icon that is there.
        log.borrow_mut().refuses = true;
        show(&link, "two");
        for _ in 0..50 {
            assert!(last_wait(&log).is_some());
            send(WM_TIMER);
        }
        assert_eq!(has(&log), "one");
        log.borrow_mut().refuses = false;
        send(created);
        assert_eq!(
            (has(&log).as_str(), last_wait(&log)),
            ("two", Some(LOOK_AGAIN_MS))
        );
    }

    #[test]
    fn an_icon_that_another_program_takes_away_comes_back() {
        let (link, log) = desk();
        show(&link, "one");
        said(&log);
        for _ in 0..3 {
            assert_eq!(last_wait(&log), Some(LOOK_AGAIN_MS));
            send(WM_TIMER);
            assert_eq!(said(&log), ["modify"], "it is there");
            log.borrow_mut().has = None;
            send(WM_TIMER);
            assert_eq!(said(&log), ["modify", "add", "version"]);
            assert_eq!(has(&log), "one");
        }
        // The same when the system has no timer: the loop of the thread waits.
        log.borrow_mut().refuses_timers = true;
        send(WM_TIMER);
        assert!(with_desk(|desk| desk.untimed).flatten().is_some());
        log.borrow_mut().refuses_timers = false;
        send(WM_TIMER);

        // Without a wish for an icon nothing is asked and nothing wakes up.
        link.set(None);
        send(WM_NEWS);
        said(&log);
        assert_eq!(last_wait(&log), None);
        assert_eq!(
            with_desk(|desk| (desk.waits, desk.untimed)),
            Some((false, None))
        );
        send(WM_TIMER);
        assert!(said(&log).is_empty() && log.borrow().has.is_none());
        let (_link, log) = desk();
        send(WM_TIMER);
        assert!(said(&log).is_empty() && log.borrow().waits.is_empty());
    }

    #[test]
    fn the_menu_and_the_tip_say_what_the_capsule_says() {
        let tray = |state: State, tip: &str| Tray {
            state,
            tip: tip.into(),
        };
        for (state, word) in [
            (State::Idle, "Ready"),
            (State::Acting, "Acting"),
            (State::Waiting, "Waiting"),
            (State::Paused, "Paused"),
            (State::Stopped, "Stopped"),
            (State::Refused, "Refused"),
            (State::Error, "Failed"),
        ] {
            assert_eq!(heading(&tray(state, " ")), format!("DeskHawk: {word}"));
            assert_eq!(heading(&tray(state, "In other words")), "In other words");
        }
        assert_eq!(heading(&tray(State::Idle, "A & B")), "A && B");
        let person = click(Person::default(), false, &[WM_CONTEXTMENU]);
        assert_eq!(*person.headings.borrow(), ["one"]);
    }

    #[test]
    fn an_icon_that_is_not_wanted_goes_as_soon_as_the_taskbar_lets_it() {
        let (link, log) = desk();
        show(&link, "one");
        log.borrow_mut().refuses = true;
        link.set(None);
        send(WM_NEWS);
        said(&log);
        for _ in 0..50 {
            assert!(last_wait(&log).is_some());
            send(WM_TIMER);
            assert_eq!(said(&log), ["delete"]);
        }
        log.borrow_mut().refuses = false;
        send(WM_TIMER);
        assert_eq!((said(&log), last_wait(&log)), (vec!["delete"], None));
        send(WM_TIMER);
        assert!(said(&log).is_empty(), "once is enough");

        // It is taken away also when the taskbar said that it has none. That
        // can be so, and then it is not asked for ever.
        let (link, log) = desk();
        log.borrow_mut().refuses = true;
        show(&link, "one");
        said(&log);
        link.set(None);
        send(WM_NEWS);
        let mut tries = 1;
        while last_wait(&log).is_some() {
            send(WM_TIMER);
            tries += 1;
        }
        assert_eq!(said(&log), vec!["delete"; tries]);
        assert_eq!(tries, RETRIES_MS.len() + 1);
    }

    #[test]
    fn a_timer_the_system_did_not_give_is_no_reason_to_wait_for_it() {
        let (link, log) = desk();
        log.borrow_mut().refuses = true;
        log.borrow_mut().refuses_timers = true;
        show(&link, "one");
        let wait = Duration::from_millis(RETRIES_MS[0].into());
        let state = |desk: &mut Desk| (desk.waits, desk.untimed);
        let (waits, at) = with_desk(state).expect("the desk");
        let at = at.expect("the loop waits instead");
        assert!(!waits && at > Instant::now() && at <= Instant::now() + wait);
        // What the loop of the thread does then.
        let ends = Arc::clone(&link);
        said(&log);
        with_desk(|desk| desk.untimed = Some(Instant::now()));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            ends.state().end = true;
        });
        listen(&link);
        assert_eq!(said(&log)[..2], ["add", "modify"]);
        assert!(is_ending());
    }

    #[test]
    fn a_picture_that_was_refused_comes_later_and_its_words_at_once() {
        let (link, log) = desk();
        show(&link, "one");
        assert_eq!((has(&log).as_str(), said(&log).len()), ("one", 2));
        let picture = |log: &RefCell<Log>| log.borrow().has.as_ref().map(|has| has.1);
        let before = picture(&log);
        log.borrow_mut().refuses_icons = true;
        show(&link, "two");
        assert_eq!(has(&log), "two", "the tip is true");
        assert_eq!(said(&log), ["modify"]);
        assert_eq!(picture(&log), before);
        for i in 0..50 {
            assert_eq!(last_wait(&log), Some(retry_wait(i)));
            send(WM_TIMER);
        }
        said(&log);
        log.borrow_mut().refuses_icons = false;
        send(WM_TIMER);
        assert_eq!((has(&log).as_str(), said(&log)), ("two", vec!["modify"]));
        assert_ne!(picture(&log), Some(0));
        assert!(with_desk(|desk| desk.shown) == Some(true));
        assert_eq!(last_wait(&log), Some(LOOK_AGAIN_MS));

        // The same for the first one.
        let (link, log) = desk();
        log.borrow_mut().refuses_icons = true;
        show(&link, "one");
        assert!(said(&log).is_empty() && log.borrow().has.is_none());
        log.borrow_mut().refuses_icons = false;
        send(WM_TIMER);
        assert_eq!((has(&log).as_str(), said(&log).len()), ("one", 2));
    }

    #[test]
    fn a_message_that_comes_during_a_call_to_the_shell_is_not_lost() {
        for (message, then) in [
            (created(), &["add", "version"][..]),
            (WM_SETTINGCHANGE, &["modify"][..]),
        ] {
            let (link, log) = desk();
            log.borrow_mut().meanwhile = message;
            show(&link, "one");
            let all = said(&log);
            assert_eq!(all[..2], ["add", "version"]);
            assert_eq!(&all[2..], then, "{message:#x}");
        }
    }

    #[test]
    fn nothing_is_posted_to_a_window_that_is_gone() {
        let link = Arc::new(Link::default());
        assert!(link.open(HWND(0x1234 as *mut c_void)));
        // The thread's end, whatever ends it.
        drop(Closed(Arc::clone(&link), Box::new(|| {})));
        assert!(link.state().gone);
        assert!(!link.state().post(WM_NEWS));
        link.set(None);
        assert!(!link.state().told, "nobody was told");
        link.state().end = true;
        assert!(!link.open(HWND(0x1234 as *mut c_void)));
        assert_eq!(link.state().window, 0);
    }

    #[test]
    fn a_panic_outside_the_window_procedure_is_told_too() {
        let broken = Arc::new(AtomicBool::new(false));
        BROKEN.with(|own| own.set(Arc::clone(&broken)).expect("a fresh thread"));
        let (link, log) = desk();
        log.borrow_mut().fails = true;
        link.set(Some(Tray {
            state: State::Acting,
            tip: "one".into(),
        }));
        sheltered(|| note(NOTE_NEWS));
        assert!(broken.load(Ordering::Acquire));
        assert!(with_desk(|_| ()).is_some(), "the desk is free again");
    }

    /// Open the menu with a message of the shell on a desk with an icon.
    fn click(person: Person, old: bool, events: &[u32]) -> Rc<Person> {
        let (link, log) = desk();
        log.borrow_mut().old = old;
        show(&link, "one");
        let (stop, stopped) = mpsc::channel();
        let person = Rc::new(Person {
            stopped: Some(stopped),
            ..person
        });
        with_desk(|desk| desk.on_stop = Some(stop));
        MENUS.set(Some(person.clone()));
        for event in events {
            click_at(*event, (3, 4));
        }
        person
    }

    #[test]
    fn a_click_while_the_taskbar_is_spoken_to_opens_the_menu_afterwards() {
        let person = click(Person::default(), false, &[]);
        let link = LINK.with_borrow(|link| link.clone()).expect("a link");
        let log = Rc::new(RefCell::new(Log {
            clicked: true,
            has: Some(("one".into(), 1)),
            ..Log::default()
        }));
        with_desk(|desk| desk.shell = Box::new(Fake(Rc::clone(&log))));
        show(&link, "two");
        assert_eq!(said(&log), ["modify"]);
        assert_eq!(*person.asked.borrow(), [(3, 4)], "where the click was");
        show(&link, "three");
        assert_eq!(person.asked.borrow().len(), 1, "and once");
    }

    #[test]
    fn the_end_of_the_overlay_closes_an_open_menu() {
        let person = click(Person::default(), false, &[]);
        send(WM_END);
        assert_eq!(person.closed.get(), 0, "from another program");
        let link = LINK.with_borrow(|link| link.clone()).expect("a link");
        link.state().end = true;
        send(WM_END);
        assert_eq!(person.closed.get(), 1);
        click_at(WM_CONTEXTMENU, (3, 4));
        assert!(person.asked.borrow().is_empty(), "no new one either");
    }

    #[test]
    fn a_failure_on_the_thread_of_the_icon_is_told() {
        let instance = super::super::classes().expect("window classes");
        let broken = Arc::new(AtomicBool::new(false));
        let icon = TrayIcon::start(instance, None, Arc::clone(&broken), Box::new(|| {}))
            .expect("a thread");
        assert!(icon.link.state().post(super::super::tests::WM_FAIL));
        let asked = Instant::now();
        while !broken.load(Ordering::Acquire) {
            assert!(asked.elapsed() < Duration::from_secs(10), "it is told");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_menu_opens_once_with_the_older_and_the_newer_messages() {
        // What a taskbar sends for the right button in each form.
        for (old, events, at) in [
            (false, &[WM_RBUTTONUP, WM_CONTEXTMENU][..], (3, 4)),
            (false, &[WM_LBUTTONUP, NIN_SELECT][..], (3, 4)),
            (false, &[NIN_KEYSELECT][..], (3, 4)),
            (true, &[WM_RBUTTONUP][..], (7, 8)),
            (true, &[WM_LBUTTONUP][..], (7, 8)),
            // It refused the newer form and uses it all the same.
            (true, &[WM_RBUTTONUP, WM_CONTEXTMENU][..], (7, 8)),
        ] {
            let person = click(Person::default(), old, events);
            assert_eq!(*person.asked.borrow(), [at], "{old} {events:x?}");
        }
    }

    #[test]
    fn the_window_in_front_gets_its_place_back_after_the_menu() {
        let brought = |person: Person| {
            let person = click(person, false, &[WM_CONTEXTMENU]);
            person.brought.take()
        };
        assert_eq!(
            brought(Person::default()),
            [(OURS, false), (APP, true)],
            "after the stop was sent"
        );
        let elsewhere = Person {
            goes_to: Some(OTHER),
            ..Person::default()
        };
        assert_eq!(brought(elsewhere), [(OURS, false)]);
        let closed = Person {
            app_closes: true,
            ..Person::default()
        };
        assert_eq!(brought(closed), [(OURS, false)]);
        assert!(gives_back(HWND::default(), OURS, APP));
        assert!(!gives_back(OURS, OURS, HWND::default()) && !gives_back(OURS, OURS, OURS));
    }
}
