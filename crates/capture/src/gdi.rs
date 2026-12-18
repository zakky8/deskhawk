//! A single read of a screen rectangle through GDI, with no session.

use deskhawk_core::{Error, Rect, Result};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, HGDIOBJ,
    SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SYSTEM_METRICS_INDEX,
};

use crate::frame::{Frame, MAX_PIXELS};
use crate::win::PhysicalPixels;

fn metric(index: SYSTEM_METRICS_INDEX) -> i32 {
    // SAFETY: GetSystemMetrics takes a constant and has no other inputs.
    unsafe { GetSystemMetrics(index) }
}

/// Copy one screen rectangle, as it is on screen right now, into a frame.
/// The rectangle is cut to the screens; whatever window shows there is what
/// the frame holds.
pub fn grab(rect: Rect) -> Result<Frame> {
    let _physical = PhysicalPixels::enter();
    let screens = Rect::new(
        metric(SM_XVIRTUALSCREEN),
        metric(SM_YVIRTUALSCREEN),
        metric(SM_CXVIRTUALSCREEN),
        metric(SM_CYVIRTUALSCREEN),
    );
    let x0 = rect.x.max(screens.x) as i64;
    let y0 = rect.y.max(screens.y) as i64;
    let x1 = (rect.x as i64 + rect.w as i64).min(screens.x as i64 + screens.w as i64);
    let y1 = (rect.y as i64 + rect.h as i64).min(screens.y as i64 + screens.h as i64);
    if rect.is_empty() || x1 <= x0 || y1 <= y0 {
        return Err(Error::invalid(
            "nothing to capture: the rectangle is empty or not on any screen",
        ));
    }
    let (x, y, w, h) = (x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32);
    if w as u64 * h as u64 > MAX_PIXELS {
        return Err(Error::invalid("the rectangle is too large to capture"));
    }
    let mut bgra = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: every GDI object created here is released before returning;
    // the pixel buffer is exactly width * height * 4 bytes, which is what
    // GetDIBits writes for a 32-bit top-down bitmap of that size.
    let lines = unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(Error::os("cannot open the screen for capture"));
        }
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        if memory.is_invalid() || bitmap.is_invalid() {
            if !bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            if !memory.is_invalid() {
                let _ = DeleteDC(memory);
            }
            ReleaseDC(None, screen);
            return Err(Error::os("cannot create a bitmap for capture"));
        }
        let previous = SelectObject(memory, HGDIOBJ(bitmap.0));
        let copied = BitBlt(memory, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        // The bitmap must not be selected into a device context while its bits are read.
        SelectObject(memory, previous);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = if copied.is_ok() {
            GetDIBits(
                memory,
                bitmap,
                0,
                h as u32,
                Some(bgra.as_mut_ptr() as *mut core::ffi::c_void),
                &mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        lines
    };
    if lines != h {
        return Err(Error::os("the screen could not be captured"));
    }
    // GDI leaves the fourth byte of each pixel at zero; frames are opaque.
    for px in bgra.chunks_exact_mut(4) {
        px[3] = 255;
    }
    Frame::new(x, y, w as u32, h as u32, bgra)
}
