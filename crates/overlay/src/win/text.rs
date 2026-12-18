//! Text in the system's UI font: measuring a line, and turning it into a
//! coverage mask.
//!
//! GDI does not write alpha, so a line is drawn white on black into a bitmap
//! of its own and the brightness of each pixel is taken as its coverage. The
//! line is drawn with ClearType, whose letter shapes and spacing are better
//! than GDI's greyscale mode at these sizes, and the three sub-pixel values
//! are averaged, because colour fringes only work on a known background.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, DeleteDC, DeleteObject, GdiFlush,
    GetTextExtentPoint32W, GetTextMetricsW, SelectObject, SetBkMode, SetTextColor, TextOutW,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DIB_RGB_COLORS,
    FW_NORMAL, HDC, HFONT, HGDIOBJ, LOGFONTW, TEXTMETRICW, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::SystemParametersInfoForDpi;
use windows::Win32::UI::WindowsAndMessaging::{NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS};

use crate::layout::dp;
use crate::sprite::TextMask;

/// The system's UI font (the one message boxes use) at `size` dp for a
/// monitor at `dpi`. The caller owns the font and deletes it.
fn ui_font(dpi: u32, size: f64) -> Option<HFONT> {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: `metrics` is a NONCLIENTMETRICSW with its size set, which is
    // what this query fills.
    let found = unsafe {
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some((&mut metrics as *mut NONCLIENTMETRICSW).cast::<c_void>()),
            0,
            dpi,
        )
    }
    .is_ok();
    let mut face = if found {
        metrics.lfMessageFont
    } else {
        let mut fallback = LOGFONTW {
            lfWeight: FW_NORMAL.0 as i32,
            lfCharSet: DEFAULT_CHARSET,
            ..Default::default()
        };
        for (slot, unit) in fallback
            .lfFaceName
            .iter_mut()
            .zip("Segoe UI".encode_utf16())
        {
            *slot = unit;
        }
        fallback
    };
    face.lfHeight = -dp(size, dpi).max(1);
    face.lfWidth = 0;
    face.lfQuality = CLEARTYPE_QUALITY;
    // SAFETY: `face` is a complete LOGFONTW with a NUL-terminated name.
    let font = unsafe { CreateFontIndirectW(&face) };
    (!font.is_invalid()).then_some(font)
}

/// A font ready to measure and draw with.
pub struct Font {
    dc: HDC,
    font: HFONT,
    stock: HGDIOBJ,
    line_height: i32,
}

impl Font {
    /// The system's UI font at `size` dp for a monitor at `dpi`.
    pub fn ui(dpi: u32, size: f64) -> Option<Font> {
        let font = ui_font(dpi, size)?;
        // SAFETY: no arguments to get wrong; a null result is checked below.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            // SAFETY: the font was just made here and nothing else holds it.
            let _ = unsafe { DeleteObject(font.into()) };
            return None;
        }
        // SAFETY: `dc` and `font` are live and ours.
        let stock = unsafe { SelectObject(dc, font.into()) };
        let mut metrics = TEXTMETRICW::default();
        // SAFETY: `metrics` is a valid TEXTMETRICW for the call to fill.
        let measured = unsafe { GetTextMetricsW(dc, &mut metrics) }.as_bool();
        let line_height = if measured {
            metrics.tmHeight
        } else {
            dp(size * 1.35, dpi)
        };
        Some(Font {
            dc,
            font,
            stock,
            line_height: line_height.max(1),
        })
    }

    /// The font itself, for a control to draw with. It lives as long as `self`.
    pub fn handle(&self) -> HFONT {
        self.font
    }

    /// The height of one line of text in pixels.
    pub fn line_height(&self) -> i32 {
        self.line_height
    }

    /// The width of `text` in pixels.
    pub fn width(&self, text: &str) -> i32 {
        let units: Vec<u16> = text.encode_utf16().collect();
        self.width_of(&units)
    }

    fn width_of(&self, units: &[u16]) -> i32 {
        if units.is_empty() {
            return 0;
        }
        let mut size = SIZE::default();
        // SAFETY: `units` is a valid slice and `size` a valid SIZE to fill.
        if unsafe { GetTextExtentPoint32W(self.dc, units, &mut size) }.as_bool() {
            size.cx
        } else {
            0
        }
    }

    /// `text` as coverage. `None` for an empty line or when GDI fails.
    pub fn mask(&self, text: &str) -> Option<TextMask> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let width = self.width_of(&units);
        if width <= 0 {
            return None;
        }
        let pad = self.line_height / 4 + 1;
        let (w, h) = (width + 2 * pad, self.line_height);
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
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
        let mut coverage = Vec::new();
        if !bits.is_null() {
            let len = w as usize * h as usize;
            // SAFETY: `bits` is the bitmap's `w * h` 32-bit pixels, alive
            // until the bitmap is deleted below; GdiFlush makes sure GDI has
            // finished writing before they are read.
            unsafe {
                std::ptr::write_bytes(bits.cast::<u32>(), 0, len);
                let before = SelectObject(self.dc, bitmap.into());
                SetBkMode(self.dc, TRANSPARENT);
                SetTextColor(self.dc, COLORREF(0x00FF_FFFF));
                let drawn = TextOutW(self.dc, pad, 0, &units).as_bool();
                let _ = GdiFlush();
                if drawn {
                    let pixels = std::slice::from_raw_parts(bits.cast::<u32>(), len);
                    coverage = pixels.iter().map(|p| brightness(*p)).collect();
                }
                SelectObject(self.dc, before);
            }
        }
        // SAFETY: the bitmap is ours and no longer selected into the DC.
        let _ = unsafe { DeleteObject(bitmap.into()) };
        (!coverage.is_empty()).then_some(TextMask {
            w,
            h,
            pad,
            coverage,
        })
    }
}

/// The mean of a pixel's red, green and blue.
fn brightness(pixel: u32) -> u8 {
    (((pixel >> 16 & 0xFF) + (pixel >> 8 & 0xFF) + (pixel & 0xFF)) / 3) as u8
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: `dc` and `font` were made by `ui`, are not shared, and are
        // released here once, the font after it is out of the DC.
        unsafe {
            SelectObject(self.dc, self.stock);
            let _ = DeleteObject(self.font.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These draw into memory only. Nothing is shown on screen.

    #[test]
    fn the_system_font_measures_and_draws_a_line() {
        let font = Font::ui(144, 13.0).expect("the system UI font");
        assert_eq!(font.width(""), 0);
        let short = font.width("Listening");
        let long = font.width("Listening to the room");
        assert!(short > 0 && long > short, "{short} {long}");

        let mask = font.mask("Listening").expect("a mask");
        assert_eq!(mask.text_width(), short);
        assert_eq!(mask.coverage.len(), (mask.w * mask.h) as usize);
        let inked = mask.coverage.iter().filter(|c| **c > 128).count();
        let soft = mask
            .coverage
            .iter()
            .filter(|c| **c > 0 && **c < 255)
            .count();
        assert!(inked > 50, "letters are there: {inked}");
        assert!(soft > 0, "edges are smoothed");
        assert!(
            mask.coverage.iter().filter(|c| **c == 0).count() > inked,
            "most of the line is empty"
        );
        assert!(font.mask("").is_none());
    }

    #[test]
    fn text_is_larger_on_a_denser_monitor() {
        let small = Font::ui(96, 13.0).expect("font at 96 dpi");
        let large = Font::ui(192, 13.0).expect("font at 192 dpi");
        let ratio = large.width("Opening Settings") as f64 / small.width("Opening Settings") as f64;
        assert!((1.7..2.3).contains(&ratio), "about twice as wide: {ratio}");
    }
}
