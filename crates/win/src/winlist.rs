//! The window list and the rules for which windows count.
//!
//! Nothing here sends a message to another window, so a hung app cannot
//! block these calls.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use deskhawk_core::{
    Error, ErrorCode, Rect, Result, WindowInfo, WindowSel, OWN_WINDOW_CLASS_PREFIX,
};
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    InternalGetWindowText, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, WindowFromPoint,
    GA_ROOT, GA_ROOTOWNER, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, WINDOWPLACEMENT, WS_CAPTION,
    WS_DISABLED, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

pub(crate) fn hwnd_of(id: u64) -> HWND {
    HWND(id as usize as *mut core::ffi::c_void)
}

pub(crate) fn id_of(hwnd: HWND) -> u64 {
    hwnd.0 as usize as u64
}

pub(crate) fn exists(id: u64) -> bool {
    // SAFETY: IsWindow accepts any handle value.
    id != 0 && unsafe { IsWindow(Some(hwnd_of(id))) }.as_bool()
}

/// Does the system take the app of this window for not responding? It says so
/// of every ghost window too, which it shows in the place of a hung one:
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-ishungappwindow>
pub(crate) fn hangs(id: u64) -> bool {
    // SAFETY: the window exists or did a moment ago; the call only asks the
    // system and does not wait for the app.
    exists(id) && unsafe { IsHungAppWindow(hwnd_of(id)) }.as_bool()
}

/// The window that has the keyboard, also when it is one of the tool's own:
/// for the checks right before keys go out.
pub(crate) fn keyboard_window() -> u64 {
    // SAFETY: no arguments.
    id_of(unsafe { GetForegroundWindow() })
}

/// The foreground window. One of the tool's own counts as none.
pub(crate) fn foreground() -> u64 {
    let id = keyboard_window();
    if is_own_window(id) {
        0
    } else {
        id
    }
}

/// Did the tool itself put this top-level window on screen? No list, read or
/// change names such a window.
///
/// Its class says so, which any program can choose, and so must the process
/// it belongs to: this one, a `deskhawk.exe` or `deskhawk-pilot.exe` from the
/// folder this program runs from, or one named with [`add_own_process`]. A
/// window with such a class from any other process is an ordinary window.
///
/// The menu of the tray icon is a menu of the system, with the system's class.
/// One of this very process is the tool's too: the program that runs the
/// engine shows no other menu.
pub fn is_own_window(id: u64) -> bool {
    let pid = || pid_of(hwnd_of(id));
    // SAFETY: no arguments.
    let here = || pid() == unsafe { GetCurrentProcessId() };
    id != 0 && is_own(&class_name(hwnd_of(id)), here, || is_own_process(pid()))
}

/// The class of every menu that the system draws.
const MENU_CLASS: &str = "#32768";

/// The rule of [`is_own_window`], for a window of this class. `here` says
/// whether it belongs to this process, `trusted` whether to one of the tool's.
fn is_own(class: &str, here: impl Fn() -> bool, trusted: impl Fn() -> bool) -> bool {
    if class == MENU_CLASS {
        here()
    } else {
        class.starts_with(OWN_WINDOW_CLASS_PREFIX) && trusted()
    }
}

/// The programs that show windows of the tool.
const OWN_PROGRAMS: [&str; 2] = ["deskhawk.exe", "deskhawk-pilot.exe"];

/// Processes named with [`add_own_process`], each with a handle that is never
/// closed: while it is open the system gives the id to no other process.
static ADDED: Mutex<Vec<(u32, OwnedHandle)>> = Mutex::new(Vec::new());

/// Count the windows of this process with a class of the overlay as the
/// tool's own, for as long as this program runs. For a program that uses this
/// crate and shows the overlay from another process, and for tests. Returns
/// false when there is no such process or it cannot be opened.
pub fn add_own_process(pid: u32) -> bool {
    // SAFETY: the handle is owned by the list from here on.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let mut added = ADDED.lock().unwrap_or_else(|e| e.into_inner());
    added.push((pid, OwnedHandle(handle)));
    true
}

fn is_own_process(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let added = || {
        let added = ADDED.lock().unwrap_or_else(|e| e.into_inner());
        added.iter().any(|(own, _)| *own == pid)
    };
    // SAFETY: plain calls; the process handle is closed by OwnedHandle.
    let image = || unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        image_path(&OwnedHandle(handle))
    };
    static HERE: OnceLock<Option<String>> = OnceLock::new();
    // SAFETY: no arguments.
    let me = unsafe { GetCurrentProcessId() };
    // SAFETY: a pseudo handle, which closing does nothing to.
    let here = || HERE.get_or_init(|| image_path(&OwnedHandle(unsafe { GetCurrentProcess() })));
    pid == me
        || added()
        || here()
            .as_deref()
            .zip(image())
            .is_some_and(|(here, image)| is_own_program(&image, here))
}

/// Is the program at the path `image` one of the tool's, next to the running
/// program, which is at the path `here`?
fn is_own_program(image: &str, here: &str) -> bool {
    let parts = |path: &str| {
        let path = path.to_lowercase();
        path.rsplit_once('\\')
            .map(|(folder, file)| (folder.to_string(), file.to_string()))
    };
    let (Some((folder, file)), Some((own, _))) = (parts(image), parts(here)) else {
        return false;
    };
    folder == own && OWN_PROGRAMS.contains(&file.as_str())
}

/// Does the mouse go through a window with these extended styles, to what is
/// under it? The system asks for both.
fn lets_clicks_through(ex_style: u32) -> bool {
    let both = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
    ex_style & both == both
}

fn ex_style(hwnd: HWND) -> u32 {
    // SAFETY: GetWindowLongPtrW accepts any handle value for this index.
    unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 }
}

pub(crate) fn is_minimized(id: u64) -> bool {
    // SAFETY: IsIconic accepts any handle value.
    unsafe { IsIconic(hwnd_of(id)) }.as_bool()
}

/// The top-level window an inner window belongs to (itself when top-level).
pub(crate) fn root_of(hwnd: HWND) -> u64 {
    // SAFETY: GetAncestor accepts any handle value.
    id_of(unsafe { GetAncestor(hwnd, GA_ROOT) })
}

/// The top of the owner chain: a dialog's or a menu's main window.
pub(crate) fn root_owner_of(hwnd: HWND) -> u64 {
    // SAFETY: GetAncestor accepts any handle value.
    id_of(unsafe { GetAncestor(hwnd, GA_ROOTOWNER) })
}

/// `owner`, when it is a window other than `window` itself.
fn other_owner(window: u64, owner: u64) -> Option<u64> {
    (owner != 0 && owner != window).then_some(owner)
}

/// The window that owns this one directly, when that is another window and
/// it still exists.
pub(crate) fn owner_of(id: u64) -> Option<u64> {
    // SAFETY: GetWindow accepts any handle value.
    let owner = unsafe { GetWindow(hwnd_of(id), GW_OWNER) }.map_or(0, id_of);
    other_owner(id, owner).filter(|owner| exists(*owner) && !is_own_window(*owner))
}

/// The top-level window that a click at a screen point goes to (0 when none).
///
/// The tool's own click-through windows are never it. The system passes over
/// them by itself (measured), but its documentation says so of the mouse only
/// and not of `WindowFromPoint`, so an answer that names one is not taken. A
/// window of the tool that does take clicks is named: a click would land in it.
pub(crate) fn window_at(x: i32, y: i32) -> u64 {
    // SAFETY: WindowFromPoint takes a plain point.
    let hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    if hwnd.is_invalid() {
        return 0;
    }
    looked_through(root_of(hwnd), x, y)
}

/// `named`, the window the system names at a point, or the one beneath when
/// that is a click-through window of the tool.
fn looked_through(named: u64, x: i32, y: i32) -> u64 {
    if is_own_window(named) && lets_clicks_through(ex_style(hwnd_of(named))) {
        window_beneath(x, y)
    } else {
        named
    }
}

/// The top-level window that a click at a screen point goes to and the top
/// of its owner chain (a menu's or a dialog's main window), for the app limit.
/// 0 when there is none, and when a window of the tool itself would take the
/// click: it belongs to no app, so the limit refuses it.
pub fn limited_window_at(x: i32, y: i32) -> (u64, u64) {
    let window = window_at(x, y);
    not_own((window, root_owner_of(hwnd_of(window))), is_own_window)
}

/// The same for the window in front, which has the keyboard. Keys do not go
/// through a window, so one of the tool's own is never looked through.
pub fn limited_window_in_front() -> (u64, u64) {
    let window = root_of(hwnd_of(keyboard_window()));
    not_own((window, root_owner_of(hwnd_of(window))), is_own_window)
}

/// A window and its owner without the tool's own windows: none at all for a
/// window of the tool, and no owner for a window that one of them owns.
fn not_own((window, owner): (u64, u64), own: impl Fn(u64) -> bool) -> (u64, u64) {
    if own(window) {
        (0, 0)
    } else if own(owner) {
        (window, 0)
    } else {
        (window, owner)
    }
}

/// The front-most window at a point that takes clicks, by its rectangle.
fn window_beneath(x: i32, y: i32) -> u64 {
    let takes_clicks = |hwnd: HWND| {
        let mut r = RECT::default();
        // SAFETY: these calls accept any handle value; `r` outlives them.
        let shown = unsafe {
            IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_DISABLED.0 == 0
                && GetWindowRect(hwnd, &mut r).is_ok()
        };
        shown
            && to_rect(r).contains(x, y)
            && !lets_clicks_through(ex_style(hwnd))
            && !is_cloaked(hwnd)
    };
    top_level()
        .into_iter()
        .find(|hwnd| takes_clicks(*hwnd))
        .map_or(0, id_of)
}

pub(crate) fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: the buffer is valid for its length; this call reads the title
    // kept by the system and never sends a message to the window.
    let len = unsafe { InternalGetWindowText(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.clamp(0, buf.len() as i32) as usize])
}

pub(crate) fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer is valid for its length.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.clamp(0, buf.len() as i32) as usize])
}

pub(crate) fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: the out pointer is valid for the call.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

pub(crate) fn thread_of(hwnd: HWND) -> u32 {
    // SAFETY: no out pointer is passed.
    unsafe { GetWindowThreadProcessId(hwnd, None) }
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: the out pointer is a u32 and the size passed matches it.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            4,
        )
    };
    ok.is_ok() && cloaked != 0
}

fn to_rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// The visible rectangle of a window in physical pixels: the frame the
/// compositor draws, without the invisible resize border. A minimized
/// window reports the place it will be restored to.
pub(crate) fn window_rect(hwnd: HWND) -> Rect {
    // SAFETY: every out pointer below is a local of the right type and size.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let mut placement = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(hwnd, &mut placement).is_ok() {
                return to_rect(placement.rcNormalPosition);
            }
        }
        let mut r = RECT::default();
        let size = std::mem::size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut core::ffi::c_void,
            size,
        )
        .is_ok()
            && r.right > r.left
            && r.bottom > r.top
        {
            return to_rect(r);
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_ok() {
            return to_rect(r);
        }
    }
    Rect::default()
}

/// The scale of the screen that shows this window, in dots per inch: 96 is
/// the normal one. The window's own answer would be 96 for an old program,
/// also where the system enlarges it.
pub(crate) fn screen_dpi(hwnd: HWND) -> u32 {
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: both calls only ask; the pointers are to locals that outlive them.
    let asked = unsafe {
        let screen = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y)
    };
    if asked.is_ok() {
        dpi.max(96)
    } else {
        96
    }
}

/// Which windows are listed: visible, not cloaked, titled, not a tool window
/// and not one of the tool's own; top-level windows with no owner, plus owned
/// windows that look like dialogs (they have a caption) or ask for a taskbar
/// button.
pub(crate) fn passes_filter(hwnd: HWND) -> bool {
    // SAFETY: these calls accept any handle value and only read window data.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        if GetAncestor(hwnd, GA_ROOT) != hwnd {
            return false;
        }
        let ex = ex_style(hwnd);
        if ex & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        let owned = GetWindow(hwnd, GW_OWNER)
            .map(|o| !o.is_invalid())
            .unwrap_or(false);
        if owned {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let dialog_like = style & WS_CAPTION.0 == WS_CAPTION.0;
            if !dialog_like && ex & WS_EX_APPWINDOW.0 == 0 {
                return false;
            }
        }
    }
    if title(hwnd).is_empty() {
        return false;
    }
    !is_cloaked(hwnd) && !is_own_window(id_of(hwnd))
}

struct OwnedHandle(HANDLE);

// SAFETY: a process or token handle may be used and closed on any thread.
unsafe impl Send for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this module and is closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The integrity level of a process token (0x2000 medium, 0x3000 high).
fn integrity_of(process: HANDLE) -> Option<u32> {
    // SAFETY: the token handle is closed by OwnedHandle; the buffer is large
    // enough for a mandatory label with its SID and is aligned for it.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let token = OwnedHandle(token);
        let mut buf = [0u64; 16];
        let mut len = 0u32;
        GetTokenInformation(
            token.0,
            TokenIntegrityLevel,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            (buf.len() * 8) as u32,
            &mut len,
        )
        .ok()?;
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 {
            return None;
        }
        Some(*GetSidSubAuthority(sid, (count - 1) as u32))
    }
}

fn own_integrity() -> u32 {
    static OWN: OnceLock<u32> = OnceLock::new();
    // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
    *OWN.get_or_init(|| integrity_of(unsafe { GetCurrentProcess() }).unwrap_or(0x2000))
}

/// The full path of the program a process runs.
fn image_path(process: &OwnedHandle) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let name = PWSTR(buf.as_mut_ptr());
    // SAFETY: the name buffer is valid for the length passed.
    unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, name, &mut len) }.ok()?;
    let path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
    (!path.is_empty()).then_some(path)
}

/// The executable name (lower case, no extension) and whether DeskHawk may
/// read and drive the process: it can be opened for query and does not run
/// at a higher integrity level.
pub(crate) fn process_info(pid: u32) -> (String, bool) {
    if pid == 0 {
        return (String::new(), false);
    }
    // SAFETY: the process handle is closed by OwnedHandle.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), false);
        };
        let handle = OwnedHandle(handle);
        let app = if let Some(path) = image_path(&handle) {
            let file = path.rsplit(['\\', '/']).next().unwrap_or("");
            let stem = match file.rfind('.') {
                Some(dot) if dot > 0 => &file[..dot],
                _ => file,
            };
            stem.to_lowercase()
        } else {
            String::new()
        };
        let accessible = match integrity_of(handle.0) {
            Some(level) => level <= own_integrity(),
            None => false,
        };
        (app, accessible)
    }
}

/// For a packaged app the frame window belongs to a host process; the app
/// itself owns the core window inside it.
fn hosted_pid(hwnd: HWND) -> Option<u32> {
    if class_name(hwnd) != "ApplicationFrameWindow" {
        return None;
    }
    // SAFETY: valid handle and a constant class name.
    let child = unsafe {
        FindWindowExW(
            Some(hwnd),
            None,
            windows::core::w!("Windows.UI.Core.CoreWindow"),
            windows::core::PCWSTR::null(),
        )
    }
    .ok()?;
    let pid = pid_of(child);
    (pid != 0).then_some(pid)
}

/// Everything known about one window, without applying the filter.
pub(crate) fn window_info(hwnd: HWND, cache: &mut HashMap<u32, (String, bool)>) -> WindowInfo {
    let pid = pid_of(hwnd);
    let (_, accessible) = cache
        .entry(pid)
        .or_insert_with(|| process_info(pid))
        .clone();
    let app_pid = hosted_pid(hwnd).unwrap_or(pid);
    let (app, _) = cache
        .entry(app_pid)
        .or_insert_with(|| process_info(app_pid))
        .clone();
    WindowInfo {
        id: id_of(hwnd),
        title: title(hwnd),
        app,
        pid,
        rect: window_rect(hwnd),
        focused: id_of(hwnd) == foreground(),
        // SAFETY: IsIconic accepts any handle value.
        minimized: unsafe { IsIconic(hwnd) }.as_bool(),
        accessible,
    }
}

pub(crate) fn window_info_one(hwnd: HWND) -> WindowInfo {
    window_info(hwnd, &mut HashMap::new())
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the pointer to the Vec that `top_level` passes
    // and that outlives the EnumWindows call.
    let list = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
    list.push(hwnd);
    BOOL(1)
}

/// Every top-level window handle, front to back.
fn top_level() -> Vec<HWND> {
    let mut list: Vec<HWND> = Vec::with_capacity(256);
    // SAFETY: the callback only uses the Vec passed through `lparam`, which
    // lives until EnumWindows returns.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut Vec<HWND> as isize));
    }
    list
}

/// Visible top-level windows that pass the filter, front to back.
pub(crate) fn list_windows() -> Vec<WindowInfo> {
    let mut cache = HashMap::new();
    top_level()
        .into_iter()
        .filter(|h| passes_filter(*h))
        .map(|h| window_info(h, &mut cache))
        .collect()
}

/// Is a window visible, and not hidden by the compositor?
pub(crate) fn is_shown(id: u64) -> bool {
    let hwnd = hwnd_of(id);
    // SAFETY: IsWindowVisible accepts any handle value.
    exists(id) && unsafe { IsWindowVisible(hwnd) }.as_bool() && !is_cloaked(hwnd)
}

/// What the app of a window shows besides the windows that are listed: its
/// open menus, when they have a window of their own, its tips and the like.
/// The process that holds the frames of all packaged apps is not one of
/// them: what it shows can be another app's.
pub(crate) fn menu_windows(id: u64) -> Vec<u64> {
    let app = hosted_pid(hwnd_of(id)).unwrap_or_else(|| pid_of(hwnd_of(id)));
    let of_the_app = |hwnd: HWND| pid_of(hwnd) == app || root_owner_of(hwnd) == id;
    top_level()
        .into_iter()
        .filter(|h| id_of(*h) != id && is_shown(id_of(*h)) && of_the_app(*h) && !passes_filter(*h))
        .map(id_of)
        .collect()
}

/// Handles of the windows that pass the filter, front to back.
pub(crate) fn list_handles() -> Vec<u64> {
    top_level()
        .into_iter()
        .filter(|h| passes_filter(*h))
        .map(id_of)
        .collect()
}

/// Is a window whose title contains `needle` (case-insensitive) on screen?
pub(crate) fn any_title_contains(needle: &str) -> bool {
    let needle = needle.to_lowercase();
    top_level()
        .into_iter()
        .any(|h| passes_filter(h) && title(h).to_lowercase().contains(&needle))
}

/// Every top-level window that is shown, in the list or not. A minimized one
/// and one on another virtual desktop count too: they can come back at once.
pub(crate) fn shown_handles() -> Vec<u64> {
    top_level()
        .into_iter()
        // SAFETY: IsWindowVisible accepts any handle value.
        .filter(|h| unsafe { IsWindowVisible(*h) }.as_bool())
        .map(id_of)
        .collect()
}

/// The small windows an app shows over one of its own, and where: tooltips,
/// menus, the lists of combo boxes. They pass no filter, so no list names
/// them.
pub(crate) fn popups_of(window: u64) -> Vec<(u64, Rect)> {
    let pid = pid_of(hwnd_of(window));
    top_level()
        .into_iter()
        .filter(|h| id_of(*h) != window && pid_of(*h) == pid && !passes_filter(*h))
        .filter(|h| !is_own_window(id_of(*h)))
        // SAFETY: IsWindowVisible accepts any handle value.
        .filter(|h| unsafe { IsWindowVisible(*h) }.as_bool() && !is_cloaked(*h))
        .map(|h| (id_of(h), window_rect(h)))
        .filter(|(_, rect)| !rect.is_empty())
        .collect()
}

/// Resolve a selector to one window. `All` is not one window.
pub(crate) fn resolve(sel: &WindowSel) -> Result<WindowInfo> {
    match sel {
        WindowSel::Focused => {
            let id = foreground();
            if id != 0 {
                return Ok(window_info_one(hwnd_of(id)));
            }
            // Nothing holds the foreground, which happens after the app that
            // had it exits, or a window of the tool itself does. The window in
            // front is the one a person would mean.
            top_level()
                .into_iter()
                .find(|hwnd| passes_filter(*hwnd) && !is_minimized(id_of(*hwnd)))
                .map(window_info_one)
                .ok_or_else(|| Error::not_found("no window is open"))
        }
        WindowSel::Id(id) => {
            if !exists(*id) || is_own_window(*id) {
                return Err(Error::not_found(format!("no window with id 0x{id:x}")));
            }
            Ok(window_info_one(hwnd_of(*id)))
        }
        WindowSel::Title(text) => {
            let needle = text.to_lowercase();
            for hwnd in top_level() {
                if passes_filter(hwnd) && title(hwnd).to_lowercase().contains(&needle) {
                    return Ok(window_info_one(hwnd));
                }
            }
            Err(Error::not_found(
                "no visible window has that text in its title",
            ))
        }
        WindowSel::All => Err(Error::new(
            ErrorCode::Invalid,
            "this needs one window, not all of them",
        )),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::Foundation::{COLORREF, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn only_another_window_counts_as_the_owner() {
        assert_eq!(other_owner(0x20, 0x10), Some(0x10));
        assert_eq!(other_owner(0x20, 0x20), None);
        // 0 stands for no owner, and for a window that is gone.
        assert_eq!(other_owner(0x20, 0), None);
    }

    #[test]
    fn a_window_lets_clicks_through_only_with_both_styles() {
        let (layered, transparent) = (WS_EX_LAYERED.0, WS_EX_TRANSPARENT.0);
        assert!(lets_clicks_through(
            layered | transparent | WS_EX_TOOLWINDOW.0
        ));
        for ex in [0, layered, transparent] {
            assert!(!lets_clicks_through(ex));
        }
    }

    #[test]
    fn a_window_of_the_tool_is_never_the_one_the_limit_judges() {
        // 7 is a window of the tool, 1 and 2 are not.
        let judged = |hit| not_own(hit, |id| id == 7);
        assert_eq!(judged((1, 2)), (1, 2));
        assert_eq!(judged((1, 1)), (1, 1));
        // The limit finds no app for it and refuses.
        assert_eq!(judged((7, 7)), (0, 0));
        assert_eq!(judged((7, 1)), (0, 0));
        assert_eq!(judged((1, 7)), (1, 0));
        assert_eq!(judged((0, 0)), (0, 0));
    }

    #[test]
    fn a_menu_is_the_tools_own_only_in_this_process() {
        let own = |class: &str, here, trusted| is_own(class, || here, || trusted);
        // A process of the tool is trusted; this one always is.
        assert!(own("#32768", true, true));
        assert!(!own("#32768", false, true), "the menu of another process");
        assert!(!own("#32768", false, false));
        let overlay = format!("{OWN_WINDOW_CLASS_PREFIX}Badge");
        assert!(own(&overlay, false, true));
        assert!(!own(&overlay, false, false));
        for other in ["Notepad", "#32770", "#327680", ""] {
            assert!(!own(other, true, true), "{other}");
        }
    }

    /// A menu window of this process, made without showing a menu.
    #[test]
    fn a_menu_window_of_this_process_is_known_as_the_tools_own() {
        // SAFETY: a window of this thread with a class of the system, never
        // shown and destroyed below.
        let menu = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("#32768"),
                None,
                WS_POPUP,
                25_100,
                25_100,
                10,
                10,
                None,
                None,
                None,
                None,
            )
        };
        let menu = Made(menu.expect("a menu window"));
        assert_eq!(class_name(menu.0), MENU_CLASS);
        assert!(is_own_window(id_of(menu.0)));
        assert!(!passes_filter(menu.0));
    }

    #[test]
    fn only_the_tools_programs_next_to_this_one_are_trusted() {
        let here = r"C:\Tools\DeskHawk\deskhawk.exe";
        for own in [
            here,
            r"C:\Tools\DeskHawk\deskhawk-pilot.exe",
            r"c:\tools\deskhawk\DESKHAWK.EXE",
        ] {
            assert!(is_own_program(own, here), "{own}");
        }
        for other in [
            r"C:\Tools\DeskHawk\notepad.exe",
            r"C:\Tools\DeskHawk\sub\deskhawk.exe",
            r"C:\Tools\deskhawk.exe",
            r"D:\Tools\DeskHawk\deskhawk.exe",
            r"C:\Tools\DeskHawk2\deskhawk.exe",
            "deskhawk.exe",
            "",
        ] {
            assert!(!is_own_program(other, here), "{other}");
        }
        // SAFETY: no arguments.
        assert!(is_own_process(unsafe { GetCurrentProcessId() }));
        assert!(!is_own_process(0));
        assert!(!add_own_process(0));
    }

    /// A window of this thread, gone at the end of the test.
    pub(crate) struct Made(pub HWND);

    impl Drop for Made {
        fn drop(&mut self) {
            // SAFETY: made by this thread, which ends it once.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    /// How far down the windows of this process are. Two test runs on one
    /// desktop at the same time (each is a process) would otherwise put theirs
    /// at the same place, where only one of them is ever hit.
    fn far_down() -> i32 {
        20_000 + (std::process::id() / 4 % 200) as i32 * 50
    }

    /// A point in the window that [`far_window`] shows at `at`.
    pub(crate) fn far_point(at: i32) -> (i32, i32) {
        (at + 12, far_down() + 12)
    }

    /// The title of that window, in this process and no other.
    pub(crate) fn far_title(at: i32) -> String {
        format!("DeskHawk unit test {} {at}", std::process::id())
    }

    /// Show a window of 40 by 40 pixels at `at` from the left, in front of
    /// those there. The tests give places from 25,000 on, each its own: far
    /// from every screen there is no other window, nobody sees them and no
    /// input can be sent.
    pub(crate) fn far_window(class: windows::core::PCWSTR, more: WINDOW_EX_STYLE, at: i32) -> Made {
        unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // SAFETY: forwarded as received.
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        // SAFETY: constant names; the window belongs to this thread.
        unsafe {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let made = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | more,
                class,
                &windows::core::HSTRING::from(far_title(at)),
                WS_POPUP,
                at,
                far_down(),
                40,
                40,
                None,
                None,
                None,
                None,
            );
            let made = Made(made.expect("a window"));
            if more.contains(WS_EX_LAYERED) {
                SetLayeredWindowAttributes(made.0, COLORREF(0), 40, LWA_ALPHA).expect("alpha");
            }
            let _ = ShowWindow(made.0, SW_SHOWNOACTIVATE);
            // The hit test knows of a new window only a moment later.
            if !more.contains(WS_EX_TRANSPARENT) {
                wait_until_hit(id_of(made.0), far_point(at));
            }
            made
        }
    }

    /// Wait until the system names this window at a point of the test's.
    fn wait_until_hit(window: u64, (x, y): (i32, i32)) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let point = POINT { x, y };
        // SAFETY: WindowFromPoint takes a plain point.
        while id_of(unsafe { WindowFromPoint(point) }) != window {
            assert!(std::time::Instant::now() < until, "it is never hit");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// One window of the tool over a plain one.
    #[test]
    fn a_window_of_the_tool_is_reported_nowhere() {
        let (plain, own) = (w!("DhPlainTest"), w!("DeskHawkOverlayUnitTest"));
        let place = 25_000;
        let (x, y) = far_point(place);
        let lower = far_window(plain, WINDOW_EX_STYLE(0), place);
        let upper = far_window(own, WS_EX_LAYERED | WS_EX_TRANSPARENT, place);
        let (below, through) = (id_of(lower.0), id_of(upper.0));
        wait_until_hit(below, (x, y));
        assert_eq!(window_at(x, y), below);
        assert_eq!(window_beneath(x, y), below);
        assert_eq!(limited_window_at(x, y).0, below);
        // The system passes over it by itself. Should it name it, it is
        // looked through.
        assert_eq!(looked_through(through, x, y), below);
        assert_eq!(looked_through(below, x, y), below);
        assert_eq!(
            [below, through].map(|id| passes_filter(hwnd_of(id))),
            [true, false]
        );
        assert_eq!([below, through].map(is_own_window), [false, true]);
        assert!(!is_own_window(0));
        let named = resolve(&WindowSel::Id(through)).map(|_| ());
        assert_eq!(named.unwrap_err().code, ErrorCode::NotFound);
        assert!(popups_of(below).iter().all(|(id, _)| *id != through));
        // One that takes clicks would get them, so it is not passed over, and
        // under a limit the step is refused.
        let top = far_window(own, WINDOW_EX_STYLE(0), place);
        let solid = id_of(top.0);
        assert_eq!(window_at(x, y), solid);
        assert_eq!(looked_through(solid, x, y), solid);
        assert_eq!(limited_window_at(x, y), (0, 0));
    }
}
