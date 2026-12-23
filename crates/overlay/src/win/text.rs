//! Text in the system's UI font: measuring a line, and turning it into a
//! coverage mask.
//!
//! GDI does not write alpha, so a line is drawn white on black into a bitmap
//! of its own and the brightness of each pixel is taken as its coverage. The
//! line is drawn with ClearType, whose letter shapes and spacing are better
//! than GDI's greyscale mode at these sizes, and the three sub-pixel values
//! are averaged, because colour fringes only work on a known background.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, DeleteDC, DeleteObject, GdiFlush,
    GetTextExtentPoint32W, GetTextFaceW, GetTextMetricsW, SelectObject, SetBkMode, SetTextColor,
    TextOutW, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, DEFAULT_CHARSET,
    DIB_RGB_COLORS, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT, HGDIOBJ, LF_FACESIZE, LOGFONTW,
    TEXTMETRICW, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::SystemParametersInfoForDpi;
use windows::Win32::UI::WindowsAndMessaging::{NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS};

use crate::layout::dp;
use crate::paint::pixels;
use crate::sprite::{TextMask, Typesetter};
use crate::style::TextStyle;

/// The usual face of the system's UI font, and the face with its weight 600.
/// The system knows them as two families. Asked for that weight of the first,
/// it smears the letters of the regular face, which makes them wide and soft.
const REGULAR: &str = "Segoe UI";
const SEMIBOLD: &str = "Segoe UI Semibold";

/// The name of a face without the NUL after it.
fn face_name(units: &[u16]) -> String {
    let end = units.iter().position(|unit| *unit == 0);
    String::from_utf16_lossy(&units[..end.unwrap_or(units.len())])
}

fn with_face(face: &LOGFONTW, name: &str) -> LOGFONTW {
    let mut face = *face;
    face.lfFaceName = Default::default();
    // The last unit stays the NUL.
    let most = face.lfFaceName.len() - 1;
    for (slot, unit) in face.lfFaceName[..most].iter_mut().zip(name.encode_utf16()) {
        *slot = unit;
    }
    face
}

/// The system's UI font (the one message boxes use) in a style for a monitor
/// at `dpi`.
fn ui_face(dpi: u32, style: TextStyle) -> LOGFONTW {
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
        let fallback = LOGFONTW {
            lfWeight: FW_NORMAL.0 as i32,
            lfCharSet: DEFAULT_CHARSET,
            ..Default::default()
        };
        with_face(&fallback, REGULAR)
    };
    face.lfHeight = -dp(style.size, dpi).max(1);
    face.lfWeight = style.weight;
    face.lfWidth = 0;
    face.lfQuality = CLEARTYPE_QUALITY;
    face
}

/// The system would not do it. Another time it may.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

/// A font ready to measure and draw with.
pub struct Font {
    dc: HDC,
    font: HFONT,
    stock: HGDIOBJ,
    line_height: i32,
    ascent: i32,
}

impl Font {
    /// The system's UI font in a style for a monitor at `dpi`.
    pub fn ui(dpi: u32, style: TextStyle) -> Option<Font> {
        let face = ui_face(dpi, style);
        if style.weight == FW_SEMIBOLD.0 as i32 && face_name(&face.lfFaceName) == REGULAR {
            if let Some(font) = Font::named(&face, SEMIBOLD) {
                return Some(font);
            }
        }
        Font::made_of(&face)
    }

    /// `face` with another name. `None` when the system has none of that name:
    /// it then gives some other one.
    fn named(face: &LOGFONTW, name: &str) -> Option<Font> {
        Font::made_of(&with_face(face, name)).filter(|font| font.face() == name)
    }

    /// The name of the face the system gave.
    fn face(&self) -> String {
        let mut name = [0; LF_FACESIZE as usize];
        // SAFETY: the call writes at most the length of `name`.
        unsafe { GetTextFaceW(self.dc, Some(&mut name)) };
        face_name(&name)
    }

    fn made_of(face: &LOGFONTW) -> Option<Font> {
        // SAFETY: `face` is a complete LOGFONTW with a NUL-terminated name.
        let font = unsafe { CreateFontIndirectW(face) };
        if font.is_invalid() {
            return None;
        }
        // SAFETY: no arguments to get wrong; a null result is checked below.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            // SAFETY: the font was just made here and nothing else holds it.
            let _ = unsafe { DeleteObject(font.into()) };
            return None;
        }
        // SAFETY: `dc` and `font` are live and ours.
        let stock = unsafe { SelectObject(dc, font.into()) };
        // From here on, dropping it removes what was made.
        let mut made = Font {
            dc,
            font,
            stock,
            line_height: 1,
            ascent: 0,
        };
        let mut metrics = TEXTMETRICW::default();
        // SAFETY: `metrics` is a valid TEXTMETRICW for the call to fill.
        let measured = unsafe { GetTextMetricsW(dc, &mut metrics) }.as_bool();
        if stock.is_invalid() || !measured {
            return None;
        }
        made.line_height = metrics.tmHeight.max(1);
        made.ascent = metrics.tmAscent;
        Some(made)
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
    pub fn width(&self, text: &str) -> Result<i32, Refused> {
        let units: Vec<u16> = text.encode_utf16().collect();
        self.width_of(&units)
    }

    fn width_of(&self, units: &[u16]) -> Result<i32, Refused> {
        if units.is_empty() {
            return Ok(0);
        }
        let mut size = SIZE::default();
        // SAFETY: `units` is a valid slice and `size` a valid SIZE to fill.
        if unsafe { GetTextExtentPoint32W(self.dc, units, &mut size) }.as_bool() {
            Ok(size.cx)
        } else {
            Err(Refused)
        }
    }

    /// `text` as coverage. `None` for a line with nothing to see.
    pub fn mask(&self, text: &str) -> Result<Option<TextMask>, Refused> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let width = self.width_of(&units)?;
        if width <= 0 {
            return Ok(None);
        }
        let pad = self.line_height / 4 + 1;
        let (w, h) = (width.saturating_add(2 * pad), self.line_height);
        let len = pixels(w, h).ok_or(Refused)?;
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
        let bitmap = unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }
            .map_err(|_| Refused)?;
        let mut coverage = Vec::new();
        if !bits.is_null() {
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
                if drawn && !before.is_invalid() {
                    let pixels = std::slice::from_raw_parts(bits.cast::<u32>(), len);
                    coverage = pixels.iter().map(|p| brightness(*p)).collect();
                }
                SelectObject(self.dc, before);
            }
        }
        // SAFETY: the bitmap is ours and no longer selected into the DC.
        let _ = unsafe { DeleteObject(bitmap.into()) };
        if coverage.is_empty() {
            return Err(Refused);
        }
        Ok(Some(TextMask {
            w,
            h,
            pad,
            ascent: self.ascent,
            coverage,
        }))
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

/// The fonts used so far, each made once.
#[derive(Default)]
pub struct Fonts {
    made: RefCell<Vec<(u32, TextStyle, Font)>>,
    /// Something was refused since this was last asked for.
    refused: Cell<bool>,
    #[cfg(test)]
    refuses: Cell<bool>,
}

impl Fonts {
    /// Forget all of them, for when the system's font or text size changed.
    pub fn forget(&self) {
        self.made.borrow_mut().clear();
    }

    /// True when some text since the last call was not measured or not drawn,
    /// because the system refused it. A picture made meanwhile is not whole.
    pub fn take_refused(&self) -> bool {
        self.refused.take()
    }

    fn with<T>(
        &self,
        style: TextStyle,
        dpi: u32,
        call: impl FnOnce(&Font) -> Result<T, Refused>,
    ) -> Option<T> {
        let answer = self.try_with(style, dpi, call);
        if answer.is_err() {
            self.refused.set(true);
        }
        answer.ok()
    }

    fn try_with<T>(
        &self,
        style: TextStyle,
        dpi: u32,
        call: impl FnOnce(&Font) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        #[cfg(test)]
        if self.refuses.get() {
            return Err(Refused);
        }
        let mut made = self.made.borrow_mut();
        let known = made
            .iter()
            .position(|(at, of, _)| (*at, *of) == (dpi, style));
        let place = match known {
            Some(place) => place,
            None => {
                made.push((dpi, style, Font::ui(dpi, style).ok_or(Refused)?));
                made.len() - 1
            }
        };
        call(&made[place].2)
    }
}

impl Typesetter for Fonts {
    fn width(&self, text: &str, style: TextStyle, dpi: u32) -> i32 {
        self.with(style, dpi, |font| font.width(text)).unwrap_or(0)
    }

    fn mask(&self, text: &str, style: TextStyle, dpi: u32) -> Option<TextMask> {
        self.with(style, dpi, |font| font.mask(text)).flatten()
    }
}

#[cfg(test)]
impl Fonts {
    /// Refuse everything, as a system with no room for more objects does.
    pub fn refuse(&self, refuses: bool) {
        self.refuses.set(refuses);
    }

    /// There is a font for this DPI.
    pub fn knows(&self, dpi: u32) -> bool {
        self.made.borrow().iter().any(|(at, ..)| *at == dpi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: TextStyle = TextStyle {
        size: 13.0,
        weight: 400,
    };

    // These draw into memory only. Nothing is shown on screen.

    #[test]
    fn the_system_font_measures_and_draws_a_line() {
        let font = Font::ui(144, NORMAL).expect("the system UI font");
        assert_eq!(font.width(""), Ok(0));
        let short = font.width("Listening").expect("a width");
        let long = font.width("Listening to the room").expect("a width");
        assert!(short > 0 && long > short, "{short} {long}");

        let mask = font.mask("Listening").expect("drawn").expect("a mask");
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
        assert_eq!(font.mask(""), Ok(None));
    }

    #[test]
    fn semibold_text_has_its_own_letters() {
        const BOLD: TextStyle = TextStyle {
            weight: 600,
            ..NORMAL
        };
        for dpi in [96, 144, 192] {
            let asked = ui_face(dpi, BOLD);
            let font = Font::ui(dpi, BOLD).expect("a font");
            if face_name(&asked.lfFaceName) != REGULAR {
                assert_ne!(font.face(), SEMIBOLD, "the person chose another font");
                continue;
            }
            // Where the system lacks a face, the request is the one before.
            assert!(Font::named(&asked, "No Such Face 7").is_none());
            if Font::named(&asked, SEMIBOLD).is_none() {
                assert_eq!(font.face(), REGULAR);
                continue;
            }
            assert_eq!(font.face(), SEMIBOLD);
            let width = |font: Font| font.width("Clicking Save").expect("a width");
            let smeared = width(Font::made_of(&asked).expect("a font"));
            let normal = width(Font::ui(dpi, NORMAL).expect("a font"));
            let own = width(font);
            assert!(normal < own && own < smeared, "{normal} {own} {smeared}");
        }
    }

    #[test]
    fn text_is_larger_on_a_denser_monitor() {
        let small = Font::ui(96, NORMAL).expect("font at 96 dpi");
        let large = Font::ui(192, NORMAL).expect("font at 192 dpi");
        let width = |font: &Font| font.width("Opening Settings").expect("a width") as f64;
        let ratio = width(&large) / width(&small);
        assert!((1.7..2.3).contains(&ratio), "about twice as wide: {ratio}");
    }

    #[test]
    fn a_line_that_was_refused_is_not_an_empty_one() {
        let fonts = Fonts::default();
        assert!(fonts.mask("", NORMAL, 96).is_none());
        assert!(!fonts.take_refused(), "there was nothing to draw");
        fonts.refuse(true);
        assert!(fonts.mask("Save", NORMAL, 96).is_none());
        assert!(fonts.take_refused() && !fonts.take_refused());
        assert_eq!(fonts.width("Save", NORMAL, 96), 0);
        assert!(fonts.take_refused());
        fonts.refuse(false);
        assert!(fonts.mask("Save", NORMAL, 96).is_some());
        assert!(!fonts.take_refused());
        // A line too long for any picture is not taken for an empty one.
        let font = Font::ui(96, NORMAL).expect("a font");
        assert_eq!(font.mask(&"W".repeat(1_000_000)), Err(Refused));
    }

    #[test]
    fn a_font_is_made_once_and_capitals_stand_on_the_line() {
        let fonts = Fonts::default();
        let bold = TextStyle {
            weight: 600,
            ..NORMAL
        };
        assert!(fonts.width("Save", bold, 96) >= fonts.width("Save", NORMAL, 96));
        fonts.width("Again", NORMAL, 96);
        assert_eq!(fonts.made.borrow().len(), 2);
        // The capitals of the system's font are about as tall as the style
        // says, and end at the baseline. Everything is centred on that.
        let big = TextStyle {
            size: 40.0,
            weight: 400,
        };
        let mask = fonts.mask("H", big, 96).expect("a letter");
        let rows: Vec<i32> = (0..mask.h)
            .filter(|y| (0..mask.w).any(|x| mask.coverage[(y * mask.w + x) as usize] > 128))
            .collect();
        assert_eq!(rows[rows.len() - 1], mask.ascent - 1);
        let tall = rows.len() as f64 / 40.0;
        assert!((tall - crate::style::CAP_HEIGHT).abs() < 0.05, "{tall}");
        fonts.forget();
        assert!(fonts.made.borrow().is_empty());
    }
}
