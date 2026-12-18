//! Window handles and screen coordinates: the few system calls the capture
//! modules share.
//!
//! Every rectangle that leaves this module is in physical pixels, whatever
//! the host process told the system about scaling.

use deskhawk_core::Rect;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindow};

/// While this lives, the calling thread sees physical pixels. The thread's
/// earlier setting comes back when it is dropped.
pub(crate) struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

impl PhysicalPixels {
    pub(crate) fn enter() -> Self {
        // SAFETY: the call takes a constant and returns the previous setting,
        // or null when it changed nothing.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: restores the value the system returned in `enter`.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

pub(crate) fn hwnd(id: u64) -> HWND {
    HWND(id as usize as *mut core::ffi::c_void)
}

pub(crate) fn hmonitor(id: u64) -> HMONITOR {
    HMONITOR(id as usize as *mut core::ffi::c_void)
}

pub(crate) fn is_window(id: u64) -> bool {
    // SAFETY: IsWindow takes any value and answers false for a bad handle.
    unsafe { IsWindow(Some(hwnd(id))) }.as_bool()
}

fn rect_of(rc: RECT) -> Rect {
    Rect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
}

/// The window as the compositor draws it, without the invisible resize
/// margins. Always physical pixels.
pub(crate) fn frame_bounds(id: u64) -> Option<Rect> {
    let mut rc = RECT::default();
    // SAFETY: `rc` is a RECT, which is what this attribute writes, and the
    // size passed is its size.
    unsafe {
        DwmGetWindowAttribute(
            hwnd(id),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rc as *mut RECT as *mut core::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .ok()
    .map(|_| rect_of(rc))
}

/// The window rectangle, invisible margins included.
pub(crate) fn window_rect(id: u64) -> Option<Rect> {
    let _physical = PhysicalPixels::enter();
    let mut rc = RECT::default();
    // SAFETY: `rc` is a valid RECT for the call to fill.
    unsafe { GetWindowRect(hwnd(id), &mut rc) }
        .ok()
        .map(|_| rect_of(rc))
}

pub(crate) fn monitor_rect(id: u64) -> Option<Rect> {
    let _physical = PhysicalPixels::enter();
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a MONITORINFO with its size set, as the call requires.
    unsafe { GetMonitorInfoW(hmonitor(id), &mut info) }
        .as_bool()
        .then(|| rect_of(info.rcMonitor))
}

/// Where a captured picture of a window sits on screen. The system captures
/// the window as the compositor draws it on current builds and with its
/// invisible margins on older ones; the picture's size tells which.
pub(crate) fn window_origin(id: u64, width: u32, height: u32) -> (i32, i32) {
    let bounds = frame_bounds(id);
    if let Some(b) = bounds {
        if b.w == width as i32 && b.h == height as i32 {
            return (b.x, b.y);
        }
    }
    let outer = window_rect(id);
    if let Some(o) = outer {
        if o.w == width as i32 && o.h == height as i32 {
            return (o.x, o.y);
        }
    }
    bounds.or(outer).map(|r| (r.x, r.y)).unwrap_or((0, 0))
}
