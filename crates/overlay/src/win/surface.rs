//! One click-through window over a monitor, and the pixels behind it.

use std::ffi::c_void;
use std::mem::size_of;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
    UpdateLayeredWindowIndirect, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSENDCHANGING, SWP_NOSIZE, SW_SHOWNOACTIVATE, ULW_ALPHA, UPDATELAYEREDWINDOWINFO,
    WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::wide;
use crate::layout::Rect;
use crate::paint::Canvas;

/// Ask the system to leave a window out of screen capture. False when the
/// system refuses (before Windows 10 version 2004 it does not know how).
pub fn exclude_from_capture(hwnd: HWND) -> bool {
    // SAFETY: plain call on a window of this thread.
    unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok()
}

/// A layered window and the 32-bit bitmap it shows. The window takes no
/// mouse input, is never activated, stays on top, and is in neither the
/// taskbar nor Alt+Tab.
pub struct Surface {
    /// The monitor this surface is on.
    pub monitor: isize,
    /// The screen area the window covers.
    pub rect: Rect,
    /// The window is left out of screen capture.
    pub excluded: bool,
    hwnd: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    stock: HGDIOBJ,
    bits: *mut u32,
    presented: bool,
}

impl Surface {
    /// Make the window, hidden, with a transparent bitmap. `None` when the
    /// system will not make one; nothing is left behind in that case.
    pub fn create(
        monitor: isize,
        rect: Rect,
        instance: HINSTANCE,
        exclude: bool,
    ) -> Option<Surface> {
        if rect.is_empty() {
            return None;
        }
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: rect.w,
            // Negative: the first row in memory is the top row.
            biHeight: -rect.h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: `info` describes a 32-bit bitmap with no colour table, and
        // `bits` receives the address of its pixels.
        let bitmap =
            unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
        // SAFETY: no arguments to get wrong; a null result is checked below.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() || bits.is_null() {
            // SAFETY: both were just made here and nothing else holds them.
            unsafe {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
            }
            return None;
        }
        // SAFETY: `dc` and `bitmap` are live and ours.
        let stock = unsafe { SelectObject(dc, bitmap.into()) };

        let class = wide(crate::WINDOW_CLASS);
        let title = wide("DeskHawk Overlay");
        // SAFETY: the class name and title are NUL-terminated and outlive the call.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                None,
                None,
                Some(instance),
                None,
            )
        };
        let mut surface = Surface {
            monitor,
            rect,
            excluded: false,
            hwnd: window.unwrap_or_default(),
            dc,
            bitmap,
            stock,
            bits: bits.cast(),
            presented: false,
        };
        if surface.hwnd.is_invalid() {
            // Dropping `surface` frees the bitmap.
            return None;
        }
        surface.excluded = exclude && exclude_from_capture(surface.hwnd);
        Some(surface)
    }

    /// True until the first [`present`](Self::present): the bitmap is still
    /// all transparent and the window is hidden.
    pub fn is_new(&self) -> bool {
        !self.presented
    }

    /// The bitmap to draw into, in the window's own coordinates.
    pub fn canvas(&mut self) -> Option<Canvas<'_>> {
        let len = self.rect.w as usize * self.rect.h as usize;
        // SAFETY: `bits` is the bitmap's `w * h` 32-bit pixels, which live
        // until `self` is dropped. Only this crate writes to them, and the
        // mutable borrow of `self` makes this the only view.
        let px = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        Canvas::new(px, self.rect.w, self.rect.h)
    }

    /// Put the bitmap on screen: `dirty` (window coordinates) or, with
    /// `None`, all of it. The first call also shows the window, without
    /// activating it. False when the system refused.
    pub fn present(&mut self, dirty: Option<Rect>) -> bool {
        let position = POINT {
            x: self.rect.x,
            y: self.rect.y,
        };
        let size = SIZE {
            cx: self.rect.w,
            cy: self.rect.h,
        };
        let origin = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dirty = dirty.map(|d| RECT {
            left: d.x,
            top: d.y,
            right: d.right(),
            bottom: d.bottom(),
        });
        let update = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: HDC::default(),
            pptDst: &position,
            psize: &size,
            hdcSrc: self.dc,
            pptSrc: &origin,
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: dirty
                .as_ref()
                .map_or(std::ptr::null(), |d| d as *const RECT),
        };
        // SAFETY: every pointer in `update` is to a local that outlives the
        // call, and `dc` holds a bitmap of exactly `size`.
        if !unsafe { UpdateLayeredWindowIndirect(self.hwnd, &update) }.as_bool() {
            return false;
        }
        if !self.presented {
            self.presented = true;
            // SAFETY: plain call on our own window.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        }
        true
    }

    /// Put the window above the other always-on-top windows, such as a menu
    /// that opened after it.
    pub fn raise(&self) {
        // SAFETY: plain call on our own window; no pointers.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING,
            )
        };
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: these handles were made by `create` on this thread, are
        // not shared, and are released here once.
        unsafe {
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
            SelectObject(self.dc, self.stock);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
