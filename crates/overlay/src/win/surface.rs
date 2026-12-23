//! One click-through window, and the pixels behind it.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::OnceLock;

use windows::core::{w, PCWSTR};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{COLORREF, HANDLE, HINSTANCE, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, IsWindowVisible, RemovePropW, SetPropW,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, UpdateLayeredWindowIndirect, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, ULW_ALPHA, UPDATELAYEREDWINDOWINFO, WDA_EXCLUDEFROMCAPTURE,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::layers::Window;
use super::wide;
use crate::layout::Rect;
use crate::paint::pixels;

/// The window property that the documentation of
/// `ITaskbarList2::MarkFullscreenWindow` gives for a window the shell should
/// never treat as full-screen.
const NOT_FULL_SCREEN: PCWSTR = w!("NonRudeHWND");

/// The first build that can leave a window out of screen capture: Windows 10
/// version 2004. The documentation of `SetWindowDisplayAffinity` says that an
/// earlier one takes the flag, reports success, and shows the window as a
/// block with no content instead.
const FIRST_EXCLUDING_BUILD: u32 = 19041;

fn can_exclude(build: u32) -> bool {
    build >= FIRST_EXCLUDING_BUILD
}

/// The build of the running system, or 0 when it does not say. This call
/// tells the truth also to a program without a compatibility manifest.
fn running_build() -> u32 {
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: `version` is an OSVERSIONINFOW with its size set, for the
        // call to fill.
        let known = unsafe { RtlGetVersion(&mut version) }.is_ok();
        if known {
            version.dwBuildNumber
        } else {
            0
        }
    })
}

/// Ask the system to leave a window out of screen capture. False when it
/// cannot or will not. One that cannot is not asked, because a black block in
/// a picture of the screen is worse than the overlay in it.
pub fn exclude_from_capture(hwnd: HWND) -> bool {
    // SAFETY: plain call on a window of this thread.
    can_exclude(running_build())
        && unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok()
}

/// The 32-bit bitmap a window shows.
struct Bitmap {
    w: i32,
    h: i32,
    dc: HDC,
    bitmap: HBITMAP,
    stock: HGDIOBJ,
    bits: *mut u32,
}

impl Bitmap {
    /// `None` when the system will not make one, or for a size that no
    /// picture has.
    fn new(w: i32, h: i32) -> Option<Bitmap> {
        pixels(w, h)?;
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negative: the first row in memory is the top row.
            biHeight: -h,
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
        Some(Bitmap {
            w,
            h,
            dc,
            bitmap,
            stock,
            bits: bits.cast(),
        })
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: `bits` is the bitmap's `w * h` 32-bit pixels, which live
        // until `self` is dropped. Only this crate writes to them, and the
        // mutable borrow of `self` makes this the only view.
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.w as usize * self.h as usize) }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: these handles were made by `new` on this thread, are not
        // shared, and are released here once.
        unsafe {
            SelectObject(self.dc, self.stock);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// A small layered window that shows one picture. It takes no mouse input, is
/// never activated, stays on top, and is in neither the taskbar nor Alt+Tab.
///
/// Every element has a window of its own instead of a share in one window over
/// the whole monitor. Moving or fading a picture is then one call with no
/// drawing, the memory in use is that of the pictures, and no window lies over
/// the rest of the screen.
pub struct Surface {
    excluded: bool,
    hwnd: HWND,
    bitmap: Option<Bitmap>,
    presented: bool,
}

impl Surface {
    #[cfg(test)]
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Make the window, hidden and empty. `None` when the system will not.
    pub fn create(instance: HINSTANCE, exclude: bool) -> Option<Surface> {
        let class = wide(crate::WINDOW_CLASS);
        let title = wide("DeskHawk Overlay");
        // SAFETY: the class name and title are NUL-terminated and outlive the call.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .ok()?;
        // Tell the shell never to take this window for a full-screen app,
        // whatever its size. It has to be said before the window is shown.
        // SAFETY: our own window and a constant name; the value is a flag.
        let _ = unsafe {
            SetPropW(
                hwnd,
                NOT_FULL_SCREEN,
                Some(HANDLE(std::ptr::without_provenance_mut(1))),
            )
        };
        Some(Surface {
            excluded: exclude && exclude_from_capture(hwnd),
            hwnd,
            bitmap: None,
            presented: false,
        })
    }

    fn update(&self, area: Rect, opacity: u8, picture: bool) -> bool {
        let position = POINT {
            x: area.x,
            y: area.y,
        };
        let size = SIZE {
            cx: area.w,
            cy: area.h,
        };
        let origin = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let source = self.bitmap.as_ref().filter(|_| picture);
        let update = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: HDC::default(),
            pptDst: &position,
            psize: source.map_or(std::ptr::null(), |_| &size),
            hdcSrc: source.map_or(HDC::default(), |bitmap| bitmap.dc),
            pptSrc: source.map_or(std::ptr::null(), |_| &origin),
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: std::ptr::null(),
        };
        // SAFETY: every pointer in `update` is null or to a local that
        // outlives the call, and the DC holds a bitmap of exactly `size`.
        unsafe { UpdateLayeredWindowIndirect(self.hwnd, &update) }.as_bool()
    }
}

impl Window for Surface {
    fn excluded(&self) -> bool {
        self.excluded
    }

    /// The first call also shows the window, without activating it.
    fn show(&mut self, picture: &[u32], area: Rect, opacity: u8) -> bool {
        if self
            .bitmap
            .as_ref()
            .is_none_or(|bitmap| (bitmap.w, bitmap.h) != (area.w, area.h))
        {
            self.bitmap = Bitmap::new(area.w, area.h);
        }
        let Some(bitmap) = &mut self.bitmap else {
            return false;
        };
        let pixels = bitmap.pixels();
        if pixels.len() != picture.len() {
            return false;
        }
        pixels.copy_from_slice(picture);
        if !self.update(area, opacity, true) {
            return false;
        }
        if !self.presented {
            self.presented = true;
            // `ShowWindow` would also put it in front of the others.
            // SAFETY: plain call on our own window; no pointers.
            let _ = unsafe {
                SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_SHOWWINDOW
                        | SWP_NOZORDER
                        | SWP_NOMOVE
                        | SWP_NOSIZE
                        | SWP_NOACTIVATE
                        | SWP_NOOWNERZORDER,
                )
            };
        }
        true
    }

    /// No pixel is drawn or copied.
    fn shift(&mut self, area: Rect, opacity: u8) -> bool {
        self.update(area, opacity, false)
    }

    fn handle(&self) -> isize {
        self.hwnd.0 as isize
    }

    /// One that was shown and that another program hid since is shown again.
    fn put(&self, under: Option<isize>) {
        // SAFETY: plain calls on our own window.
        unsafe {
            if self.presented && !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        // SAFETY: plain call on our own window; no pointers.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(under.map_or(HWND_TOPMOST, |over| HWND(over as *mut c_void))),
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
        // SAFETY: our own window, on the thread that made it, destroyed once.
        unsafe {
            let _ = RemovePropW(self.hwnd, NOT_FULL_SCREEN);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, GetWindowLongPtrW, SendMessageW, GWL_EXSTYLE, GWL_STYLE, SW_HIDE,
        WM_SETREDRAW, WS_CHILD, WS_VISIBLE,
    };

    use super::*;
    use crate::layout::COORD_LIMIT;

    fn has_style(hwnd: HWND, bit: u32) -> bool {
        // SAFETY: plain query on a window of this thread.
        unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & bit != 0 }
    }

    // The windows here are never shown, or are in one that is never shown.

    #[test]
    fn a_window_takes_no_focus_and_no_click_and_is_left_out_of_capture() {
        let instance = super::super::classes().expect("window classes");
        for exclude in [true, false] {
            let surface = Surface::create(instance, exclude).expect("a hidden window");
            // SAFETY: plain query on a window of this thread.
            let style = unsafe { GetWindowLongPtrW(surface.hwnd, GWL_EXSTYLE) } as u32;
            for (bit, what) in [
                (WS_EX_LAYERED, "layered"),
                (WS_EX_TRANSPARENT, "click-through"),
                (WS_EX_NOACTIVATE, "never activated"),
                (WS_EX_TOOLWINDOW, "out of the taskbar and Alt+Tab"),
                (WS_EX_TOPMOST, "always on top"),
            ] {
                assert!(style & bit.0 != 0, "it is {what}");
            }
            if !can_exclude(running_build()) {
                assert!(!surface.excluded());
                continue;
            }
            let mut affinity = 0;
            // SAFETY: as above; `affinity` is a valid place for the answer.
            unsafe { GetWindowDisplayAffinity(surface.hwnd, &mut affinity) }.expect("an answer");
            let want = if exclude { WDA_EXCLUDEFROMCAPTURE.0 } else { 0 };
            assert_eq!((affinity, surface.excluded()), (want, exclude));
        }
    }

    #[test]
    fn a_window_that_another_program_hides_is_shown_again() {
        let instance = super::super::classes().expect("window classes");
        let class = wide(crate::WINDOW_CLASS);
        let hidden = Surface::create(instance, false).expect("a hidden window");
        // SAFETY: the class name is NUL-terminated and outlives the call. The
        // parent is never shown, so this window is not seen either.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                PCWSTR(class.as_ptr()),
                PCWSTR::null(),
                WS_CHILD,
                0,
                0,
                1,
                1,
                Some(hidden.hwnd),
                None,
                Some(instance),
                None,
            )
        }
        .expect("a window in a hidden one");
        let mut surface = Surface {
            excluded: false,
            hwnd,
            bitmap: None,
            presented: false,
        };
        surface.put(None);
        assert!(!has_style(hwnd, WS_VISIBLE.0), "nothing to show yet");
        surface.presented = true;
        surface.put(None);
        assert!(has_style(hwnd, WS_VISIBLE.0));
        // SAFETY: a plain message with no pointers, to a window of this thread.
        let answer = unsafe { SendMessageW(hwnd, WM_SETREDRAW, Some(WPARAM(0)), Some(LPARAM(0))) };
        assert_eq!(answer.0, 0);
        assert!(has_style(hwnd, WS_VISIBLE.0), "the message hides nothing");
        // SAFETY: plain call on our own window.
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        assert!(!has_style(hwnd, WS_VISIBLE.0));
        surface.put(None);
        assert!(has_style(hwnd, WS_VISIBLE.0));
    }

    #[test]
    fn windows_before_version_2004_cannot_leave_a_window_out() {
        assert!(!can_exclude(18_363), "version 1909");
        assert!(can_exclude(19_041), "version 2004");
        assert!(can_exclude(22_000) && !can_exclude(0));
        assert!(running_build() >= 10_240, "{}", running_build());
    }

    #[test]
    fn a_bitmap_has_a_sane_size_or_is_not_made() {
        assert!(Bitmap::new(COORD_LIMIT, COORD_LIMIT).is_none());
        assert!(Bitmap::new(i32::MAX, 1).is_none());
        assert!(Bitmap::new(0, 9).is_none());
        let mut small = Bitmap::new(3, 2).expect("a bitmap");
        assert_eq!(small.pixels().len(), 6);
    }
}
