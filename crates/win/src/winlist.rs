//! The window list and the rules for which windows count.
//!
//! Nothing here sends a message to another window, so a hung app cannot
//! block these calls.

use std::collections::HashMap;

use deskhawk_core::{Error, ErrorCode, Rect, Result, WindowInfo, WindowSel};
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
    GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    InternalGetWindowText, IsIconic, IsWindow, IsWindowVisible, WindowFromPoint, GA_ROOT,
    GA_ROOTOWNER, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, WINDOWPLACEMENT, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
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

pub(crate) fn foreground() -> u64 {
    // SAFETY: no arguments.
    id_of(unsafe { GetForegroundWindow() })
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
    other_owner(id, owner).filter(|owner| exists(*owner))
}

/// The top-level window under a screen point (0 when none).
pub(crate) fn window_at(x: i32, y: i32) -> u64 {
    // SAFETY: WindowFromPoint takes a plain point.
    let hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    if hwnd.is_invalid() {
        0
    } else {
        root_of(hwnd)
    }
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

/// Which windows are listed: visible, not cloaked, titled, not a tool window;
/// top-level windows with no owner, plus owned windows that look like
/// dialogs (they have a caption) or ask for a taskbar button.
pub(crate) fn passes_filter(hwnd: HWND) -> bool {
    // SAFETY: these calls accept any handle value and only read window data.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        if GetAncestor(hwnd, GA_ROOT) != hwnd {
            return false;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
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
    !is_cloaked(hwnd)
}

struct OwnedHandle(HANDLE);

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
    use std::sync::OnceLock;
    static OWN: OnceLock<u32> = OnceLock::new();
    // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
    *OWN.get_or_init(|| integrity_of(unsafe { GetCurrentProcess() }).unwrap_or(0x2000))
}

/// The executable name (lower case, no extension) and whether DeskHawk may
/// read and drive the process: it can be opened for query and does not run
/// at a higher integrity level.
pub(crate) fn process_info(pid: u32) -> (String, bool) {
    if pid == 0 {
        return (String::new(), false);
    }
    // SAFETY: the process handle is closed by OwnedHandle; the name buffer
    // is valid for the length passed.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), false);
        };
        let handle = OwnedHandle(handle);
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let app = if QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
        {
            let path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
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
            // had it exits. The window in front is the one a person would mean.
            top_level()
                .into_iter()
                .find(|hwnd| passes_filter(*hwnd) && !is_minimized(id_of(*hwnd)))
                .map(window_info_one)
                .ok_or_else(|| Error::not_found("no window is open"))
        }
        WindowSel::Id(id) => {
            if !exists(*id) {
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
mod tests {
    use super::*;

    #[test]
    fn only_another_window_counts_as_the_owner() {
        assert_eq!(other_owner(0x20, 0x10), Some(0x10));
        assert_eq!(other_owner(0x20, 0x20), None);
        // 0 stands for no owner, and for a window that is gone.
        assert_eq!(other_owner(0x20, 0), None);
    }
}
