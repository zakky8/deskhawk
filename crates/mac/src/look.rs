//! `look`: capture a part of the screen as a PNG, with its main colours.
//! `look_window_only`: the same from a capture of one window alone, for the
//! app limit, which allows no pixel of another app's window.
//!
//! The capture itself is behind [`crate::sys::Sys`]; this file decides the
//! rectangle, checks the permission, and turns pixels into the PNG through
//! the shared `pixels` module. It also holds the pure conversion from the
//! pixel layouts a `CGImage` can have to plain RGB.

use deskhawk_capture::pixels;
use deskhawk_core::place::numbered;
use deskhawk_core::{Error, ErrorCode, Look, LookTarget, Rect, Result, WindowSel};

use crate::engine::{Engine, NO_SCREEN_RECORDING};
use crate::sys::Shot;

/// Longest side of the PNG when the caller passes 0.
const DEFAULT_MAX_PX: u32 = 1024;
/// Largest `max_px` honoured.
const MAX_MAX_PX: u32 = 4096;
/// Largest capture, in pixels, so one call cannot ask for unbounded memory.
/// A Retina display has four pixels per point, so the rectangle is checked
/// in points against a quarter of this.
pub(crate) const MAX_CAPTURE_PIXELS: i64 = 64_000_000;

pub(crate) fn intersect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x as i64 + a.w as i64).min(b.x as i64 + b.w as i64);
    let y1 = (a.y as i64 + a.h as i64).min(b.y as i64 + b.h as i64);
    Rect::new(
        x0,
        y0,
        (x1 - x0 as i64).clamp(0, i32::MAX as i64) as i32,
        (y1 - y0 as i64).clamp(0, i32::MAX as i64) as i32,
    )
}

/// The smallest rectangle that holds every display.
pub(crate) fn union(screens: &[Rect]) -> Rect {
    let mut it = screens.iter().filter(|r| !r.is_empty());
    let Some(first) = it.next() else {
        return Rect::new(0, 0, 0, 0);
    };
    let (mut x0, mut y0) = (first.x as i64, first.y as i64);
    let (mut x1, mut y1) = (
        first.x as i64 + first.w as i64,
        first.y as i64 + first.h as i64,
    );
    for r in it {
        x0 = x0.min(r.x as i64);
        y0 = y0.min(r.y as i64);
        x1 = x1.max(r.x as i64 + r.w as i64);
        y1 = y1.max(r.y as i64 + r.h as i64);
    }
    Rect::new(
        x0 as i32,
        y0 as i32,
        (x1 - x0).clamp(0, i32::MAX as i64) as i32,
        (y1 - y0).clamp(0, i32::MAX as i64) as i32,
    )
}

/// The order of the four bytes of one pixel in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PixelLayout {
    Bgra,
    Rgba,
    Argb,
    Abgr,
}

/// The layout a 32-bit `CGImage` has, from its bitmap info: whether alpha
/// (or the unused byte) comes first in the pixel value, and whether the
/// pixel value is stored little-endian.
pub(crate) fn layout_for(alpha_first: bool, little_endian: bool) -> PixelLayout {
    match (alpha_first, little_endian) {
        // ARGB as a number, low byte first in memory: B G R A.
        (true, true) => PixelLayout::Bgra,
        (true, false) => PixelLayout::Argb,
        // RGBA as a number, low byte first in memory: A B G R.
        (false, true) => PixelLayout::Abgr,
        (false, false) => PixelLayout::Rgba,
    }
}

/// Copy 32-bit pixels into RGB bytes (3 per pixel, top row first). A row may
/// be longer than `width * 4` bytes (`bytes_per_row` says how long).
pub(crate) fn to_rgb(
    data: &[u8],
    width: usize,
    height: usize,
    bytes_per_row: usize,
    layout: PixelLayout,
) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(Error::os("the captured picture is empty"));
    }
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| Error::os("the captured picture is too wide"))?;
    let needed = bytes_per_row
        .checked_mul(height - 1)
        .and_then(|n| n.checked_add(row_bytes));
    if bytes_per_row < row_bytes || needed.is_none_or(|n| data.len() < n) {
        return Err(Error::os(
            "the captured picture is shorter than its size says",
        ));
    }
    let (r, g, b) = match layout {
        PixelLayout::Bgra => (2, 1, 0),
        PixelLayout::Rgba => (0, 1, 2),
        PixelLayout::Argb => (1, 2, 3),
        PixelLayout::Abgr => (3, 2, 1),
    };
    let mut rgb = Vec::with_capacity(width * height * 3);
    for row in 0..height {
        let line = &data[row * bytes_per_row..row * bytes_per_row + row_bytes];
        for px in line.chunks_exact(4) {
            rgb.extend_from_slice(&[px[r], px[g], px[b]]);
        }
    }
    Ok(rgb)
}

impl Engine {
    pub fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        if !self.sys.permissions().screen_recording {
            return Err(Error::new(ErrorCode::NoAccess, NO_SCREEN_RECORDING));
        }
        let screens = self.sys.screens();
        let everything = union(&screens);
        let wanted = match target {
            LookTarget::Element(r) => {
                let found = self.resolve_ref(r)?;
                let rect = found.element.rect;
                if rect.is_empty() {
                    return Err(Error::refused(format!("{r} has no rectangle on screen")));
                }
                rect
            }
            LookTarget::Window(WindowSel::All) => everything,
            LookTarget::Window(sel) => {
                let info = self.resolve(sel)?;
                if info.minimized {
                    return Err(Error::refused(
                        "the window is minimized; nothing of it is on screen",
                    ));
                }
                info.rect
            }
            LookTarget::Region(rect) => *rect,
            LookTarget::Screen => screens.first().copied().unwrap_or(everything),
            LookTarget::Display(number) => numbered(&self.displays()?, *number)?.rect,
        };
        let rect = intersect(wanted, everything);
        if rect.is_empty() {
            return Err(Error::invalid("the rectangle is not on any screen"));
        }
        if rect.w as i64 * rect.h as i64 > MAX_CAPTURE_PIXELS / 4 {
            return Err(Error::invalid("the rectangle is too large to capture"));
        }
        let shot = self.sys.capture(rect)?;
        if !whole(&shot) {
            return Err(Error::os("the screen could not be captured"));
        }
        // The rectangle the pixels really show: one capture may hold only
        // the part of the request that is on one display.
        let rect = if shot.rect.is_empty() {
            rect
        } else {
            shot.rect
        };
        encoded(&shot.rgb, shot.width, shot.height, rect, max_px)
    }

    /// Like [`Engine::look`], from a capture of the one window `window`
    /// alone, so no pixel of another window is in it, even of one lying over
    /// it. `target` is that window, an element of it, or a region, which
    /// cuts the picture to the part of the region inside the window.
    pub fn look_window_only(&self, window: u64, target: &LookTarget, max_px: u32) -> Result<Look> {
        if !self.sys.permissions().screen_recording {
            return Err(Error::new(ErrorCode::NoAccess, NO_SCREEN_RECORDING));
        }
        let info = self.resolve(&WindowSel::Id(window))?;
        if info.minimized {
            return Err(Error::refused(
                "the window is minimized; nothing of it is on screen",
            ));
        }
        let part = match target {
            LookTarget::Window(WindowSel::Id(id)) if *id == window => None,
            LookTarget::Element(r) => {
                let found = self.resolve_ref(r)?;
                if found.window != window {
                    return Err(Error::refused(format!("{r} is not in that window")));
                }
                if found.element.rect.is_empty() {
                    return Err(Error::refused(format!("{r} has no rectangle on screen")));
                }
                Some(found.element.rect)
            }
            LookTarget::Region(rect) => Some(*rect),
            _ => {
                return Err(Error::invalid(
                    "a picture of one window takes that window, an element of it or a region",
                ))
            }
        };
        if part.is_some_and(|p| intersect(p, info.rect).is_empty()) {
            return Err(Error::invalid("the rectangle is not inside that window"));
        }
        if intersect(info.rect, union(&self.sys.screens())).is_empty() {
            return Err(Error::invalid("the window is not on any screen"));
        }
        if info.rect.w as i64 * info.rect.h as i64 > MAX_CAPTURE_PIXELS / 4 {
            return Err(Error::invalid("the window is too large to capture"));
        }
        let mut shot = self.sys.capture_window(window)?;
        if !whole(&shot) {
            return Err(Error::os(
                "the window could not be captured: the picture came back empty",
            ));
        }
        if shot.rect.is_empty() {
            shot.rect = info.rect;
        }
        match part {
            None => encoded(&shot.rgb, shot.width, shot.height, shot.rect, max_px),
            Some(part) => {
                let (rgb, width, height, rect) = cut(&shot, part)?;
                encoded(&rgb, width, height, rect, max_px)
            }
        }
    }
}

/// Whether a capture has pixels, as many as its size says.
fn whole(shot: &Shot) -> bool {
    shot.width != 0
        && shot.height != 0
        && shot.rgb.len() == shot.width as usize * shot.height as usize * 3
}

/// The PNG of RGB pixels that show `rect`, no larger than `max_px` on its
/// longest side, with the main colours of the pixels before scaling.
fn encoded(rgb: &[u8], w: u32, h: u32, rect: Rect, max_px: u32) -> Result<Look> {
    let max_px = if max_px == 0 {
        DEFAULT_MAX_PX
    } else {
        max_px.min(MAX_MAX_PX)
    };
    let (width, height) = pixels::scaled_size(w, h, max_px);
    let colors = pixels::main_colors(rgb, 5);
    let scaled = pixels::downscale(rgb, w, h, width, height);
    let png = pixels::encode_png(&scaled, width, height)?;
    Ok(Look {
        png,
        rect,
        width,
        height,
        colors,
    })
}

/// The pixels of a capture that show `part` (in screen points), with their
/// size and the screen rectangle they show: the part of `part` inside the
/// capture's rectangle. A pixel at the edge that `part` only partly covers
/// is kept.
pub(crate) fn cut(shot: &Shot, part: Rect) -> Result<(Vec<u8>, u32, u32, Rect)> {
    let inside = intersect(part, shot.rect);
    if inside.is_empty() || !whole(shot) {
        return Err(Error::invalid("the rectangle is not inside that window"));
    }
    let sx = shot.width as f64 / shot.rect.w as f64;
    let sy = shot.height as f64 / shot.rect.h as f64;
    let span = |from: i32, len: i32, origin: i32, scale: f64, limit: u32| {
        let start = (from as f64 - origin as f64) * scale;
        let end = (from as f64 + len as f64 - origin as f64) * scale;
        let start = start.floor().clamp(0.0, limit as f64) as usize;
        let end = end.ceil().clamp(0.0, limit as f64) as usize;
        (start, end)
    };
    let (x0, x1) = span(inside.x, inside.w, shot.rect.x, sx, shot.width);
    let (y0, y1) = span(inside.y, inside.h, shot.rect.y, sy, shot.height);
    if x1 <= x0 || y1 <= y0 {
        return Err(Error::invalid("the rectangle is not inside that window"));
    }
    let stride = shot.width as usize * 3;
    let mut rgb = Vec::with_capacity((x1 - x0) * (y1 - y0) * 3);
    for row in y0..y1 {
        rgb.extend_from_slice(&shot.rgb[row * stride + x0 * 3..row * stride + x1 * 3]);
    }
    Ok((rgb, (x1 - x0) as u32, (y1 - y0) as u32, inside))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_intersect_and_unite() {
        let screen = Rect::new(0, 0, 1440, 900);
        assert_eq!(
            intersect(Rect::new(-10, -10, 100, 100), screen),
            Rect::new(0, 0, 90, 90)
        );
        assert!(intersect(Rect::new(2000, 0, 10, 10), screen).is_empty());
        let second = Rect::new(-1920, -180, 1920, 1080);
        assert_eq!(union(&[screen, second]), Rect::new(-1920, -180, 3360, 1080));
        assert_eq!(union(&[]), Rect::new(0, 0, 0, 0));
        assert_eq!(union(&[screen]), screen);
    }

    #[test]
    fn the_four_layouts_come_out_as_rgb() {
        // One pixel: red 10, green 20, blue 30, alpha 255.
        let cases = [
            (PixelLayout::Bgra, [30, 20, 10, 255]),
            (PixelLayout::Rgba, [10, 20, 30, 255]),
            (PixelLayout::Argb, [255, 10, 20, 30]),
            (PixelLayout::Abgr, [255, 30, 20, 10]),
        ];
        for (layout, bytes) in cases {
            assert_eq!(
                to_rgb(&bytes, 1, 1, 4, layout).unwrap(),
                vec![10, 20, 30],
                "{layout:?}"
            );
        }
        assert_eq!(layout_for(true, true), PixelLayout::Bgra);
        assert_eq!(layout_for(false, false), PixelLayout::Rgba);
        assert_eq!(layout_for(true, false), PixelLayout::Argb);
        assert_eq!(layout_for(false, true), PixelLayout::Abgr);
    }

    #[test]
    fn padding_at_the_end_of_a_row_is_skipped() {
        // Two rows of one pixel, each row padded to 8 bytes.
        let data = [1, 2, 3, 0, 99, 99, 99, 99, 4, 5, 6, 0];
        assert_eq!(
            to_rgb(&data, 1, 2, 8, PixelLayout::Rgba).unwrap(),
            vec![1, 2, 3, 4, 5, 6]
        );
    }

    #[test]
    fn a_cut_keeps_the_pixels_of_the_part_inside_the_capture() {
        // 4 by 2 points at (10, 10), two pixels per point; each pixel's red
        // is its column, its green its row.
        let mut rgb = Vec::new();
        for y in 0..4u8 {
            for x in 0..8u8 {
                rgb.extend_from_slice(&[x, y, 0]);
            }
        }
        let shot = Shot {
            rgb,
            width: 8,
            height: 4,
            rect: Rect::new(10, 10, 4, 2),
        };
        let (cut_rgb, w, h, rect) = cut(&shot, Rect::new(12, 9, 10, 2)).unwrap();
        assert_eq!(rect, Rect::new(12, 10, 2, 1));
        assert_eq!((w, h), (4, 2));
        assert_eq!(&cut_rgb[..3], &[4, 0, 0]);
        assert_eq!(&cut_rgb[cut_rgb.len() - 3..], &[7, 1, 0]);
        assert!(cut(&shot, Rect::new(0, 0, 5, 5)).is_err());
    }

    #[test]
    fn a_buffer_that_is_too_short_is_an_error_and_not_a_panic() {
        assert!(to_rgb(&[0; 7], 2, 1, 8, PixelLayout::Bgra).is_err());
        assert!(
            to_rgb(&[0; 8], 2, 1, 4, PixelLayout::Bgra).is_err(),
            "a row shorter than its pixels"
        );
        assert!(to_rgb(&[], 0, 0, 0, PixelLayout::Bgra).is_err());
        assert!(to_rgb(&[0; 8], 1, 2, usize::MAX, PixelLayout::Bgra).is_err());
    }
}
