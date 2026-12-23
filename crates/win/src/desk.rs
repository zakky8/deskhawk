//! The monitors, where a window stands on them, and the requests that
//! change that.
//!
//! No request here waits for the window it is about, so a hung app cannot
//! block these calls: what is asked for goes to the message queue of the
//! app, and whether it happened is read afterwards. An app that hangs would
//! do it when it wakes up, so it is asked first whether it answers.
//!
//! Written from the reference of the functions it calls. Not run on Windows.

use deskhawk_core::place::{number_displays, Arrange, Display, Place, WindowState};
use deskhawk_core::{Error, Rect, Result};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, SendMessageTimeoutW,
    SetWindowPos, ShowWindowAsync, GWL_STYLE, MONITORINFOF_PRIMARY, SHOW_WINDOW_CMD,
    SMTO_ABORTIFHUNG, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWMINNOACTIVE, WM_NULL,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_THICKFRAME,
};

use crate::frame::{allowed, with_borders, Lets};
use crate::uia::map_err;
use crate::winlist;

/// Dots per inch of a monitor at 100%.
const FULL_SIZE_DPI: u32 = 96;
/// How long a window gets to show that its app handles messages.
const ANSWER_MS: u32 = 250;

unsafe extern "system" fn collect(
    monitor: HMONITOR,
    _dc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: `lparam` is the pointer to the Vec that `displays` passes and
    // that outlives the EnumDisplayMonitors call.
    let list = unsafe { &mut *(lparam.0 as *mut Vec<HMONITOR>) };
    list.push(monitor);
    BOOL(1)
}

/// The rectangle and the scale of a monitor, and whether it is the main
/// one. `None` when it was unplugged since it was listed.
fn describe(monitor: HMONITOR) -> Option<(Rect, f64, bool)> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the out pointer is a local whose size is set as asked for.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let (mut dpi, mut same) = (FULL_SIZE_DPI, FULL_SIZE_DPI);
    // SAFETY: both out pointers are locals.
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) }.is_err() {
        dpi = FULL_SIZE_DPI;
    }
    let r = info.rcMonitor;
    Some((
        Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
        f64::from(dpi) / f64::from(FULL_SIZE_DPI),
        info.dwFlags & MONITORINFOF_PRIMARY != 0,
    ))
}

/// The monitors there are now, in physical pixels.
pub(crate) fn displays() -> Result<Vec<Display>> {
    let mut found: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only uses the Vec passed through the last
    // argument, which lives until EnumDisplayMonitors returns.
    let listed = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut found as *mut Vec<HMONITOR> as isize),
        )
    };
    let list = number_displays(found.into_iter().filter_map(describe));
    if !listed.as_bool() || list.is_empty() {
        return Err(Error::os("the system lists no monitor"));
    }
    Ok(list)
}

/// Where a window is now and how it is shown.
pub(crate) fn place(id: u64) -> Result<Place> {
    let hwnd = winlist::hwnd_of(id);
    // SAFETY: both accept any handle value.
    let (iconic, zoomed) = unsafe { (IsIconic(hwnd).as_bool(), IsZoomed(hwnd).as_bool()) };
    let state = if iconic {
        WindowState::Minimized
    } else if zoomed {
        WindowState::Maximized
    } else {
        WindowState::Normal
    };
    let rect = winlist::window_rect(hwnd);
    // Asked last: the answers for a window that is gone say nothing. One
    // that its app hid, for example because it lives in the tray, has no
    // place either, and none of these steps would show it again.
    if !winlist::exists(id) {
        return Err(Error::not_found("the window closed"));
    }
    // SAFETY: IsWindowVisible accepts any handle value.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return Err(Error::not_found("the window is hidden"));
    }
    // The rectangle of a window holds its title bar.
    Ok(Place::new(state, rect))
}

fn lets(hwnd: HWND) -> Lets {
    // SAFETY: GetWindowLongPtrW accepts any handle value; 0 when it is gone.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    Lets {
        resize: style & WS_THICKFRAME.0 != 0,
        maximize: style & WS_MAXIMIZEBOX.0 != 0,
        minimize: style & WS_MINIMIZEBOX.0 != 0,
    }
}

/// Is the app of a window seen to hang? It is asked with a message that
/// means nothing. What is asked of a window waits behind it in the queue.
pub(crate) fn hangs(id: u64) -> bool {
    // SAFETY: a message that changes nothing in the window and carries no
    // pointer; the call ends after `ANSWER_MS`.
    let answered = unsafe {
        SendMessageTimeoutW(
            winlist::hwnd_of(id),
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            ANSWER_MS,
            None,
        )
    };
    // A window that is gone does not answer either.
    answered.0 == 0 && winlist::exists(id)
}

fn show(hwnd: HWND, how: SHOW_WINDOW_CMD) -> Result<()> {
    // SAFETY: a handle value and a constant; the request is posted.
    if unsafe { ShowWindowAsync(hwnd, how) }.as_bool() {
        Ok(())
    } else {
        Err(Error::os("the system did not pass the request on"))
    }
}

/// Ask for the change. It goes to the window's own thread and may be done
/// after this returns. An error means that nothing was asked.
pub(crate) fn ask(id: u64, to: &Arrange) -> Result<()> {
    let hwnd = winlist::hwnd_of(id);
    allowed(to, &lets(hwnd))?;
    let keep = match to {
        Arrange::Move { .. } => SWP_NOSIZE,
        Arrange::Resize { .. } => SWP_NOMOVE,
        Arrange::Maximize => return show(hwnd, SW_MAXIMIZE),
        // From the front the next window comes up, as when a person does
        // it. A window behind others goes without disturbing the front one.
        Arrange::Minimize if winlist::foreground() == id => return show(hwnd, SW_MINIMIZE),
        Arrange::Minimize => return show(hwnd, SW_SHOWMINNOACTIVE),
        Arrange::Restore => return show(hwnd, SW_RESTORE),
    };
    let shown = winlist::window_rect(hwnd);
    let mut r = RECT::default();
    // SAFETY: the out pointer is a local.
    let whole = match unsafe { GetWindowRect(hwnd, &mut r) } {
        Ok(()) => Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
        Err(_) => shown,
    };
    let at = with_borders(to, &whole, &shown);
    let quietly = SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    // SAFETY: a handle value and plain numbers; the request is posted.
    unsafe { SetWindowPos(hwnd, None, at.x, at.y, at.w, at.h, quietly | keep) }
        .map_err(|e| map_err("move or resize", &e))
}
