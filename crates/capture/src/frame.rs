//! One captured picture, and the rectangle arithmetic every module shares.
//!
//! Public rectangles are physical screen pixels, as everywhere in DeskHawk.
//! Inside a frame the modules work with an [`Area`]: a rectangle counted from
//! the frame's own top-left pixel and already cut to the frame.

use std::sync::Arc;
use std::time::Duration;

use deskhawk_core::{Error, Rect, Result};

/// Largest picture, in pixels, one call may ask for.
pub(crate) const MAX_PIXELS: u64 = 64_000_000;

/// One picture of a window, a monitor or a screen rectangle.
#[derive(Clone, Debug)]
pub struct Frame {
    /// Position in its session. Starts at 1 and only grows. 0 for a static grab.
    pub seq: u64,
    /// When the system composed the frame, counted from system start. Zero
    /// for a static grab.
    pub time: Duration,
    /// Screen position of the frame's top-left pixel.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes: blue, green, red, alpha. Top row first.
    pub bgra: Arc<[u8]>,
    /// Screen rectangles that changed since the previous frame of the
    /// session. A hint only: see [`crate::tiles::ChangeDetector`].
    pub dirty: Vec<Rect>,
    /// True when `dirty` is the system's own list. False when the system
    /// offered none and `dirty` is the whole frame.
    pub dirty_from_system: bool,
}

/// A rectangle inside a frame, counted from the frame's top-left pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Area {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
    pub fn right(&self) -> u32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> u32 {
        self.y + self.h
    }
    pub fn pixels(&self) -> u64 {
        self.w as u64 * self.h as u64
    }
    pub fn intersects(&self, other: &Area) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
    /// The smallest area that holds both.
    pub fn union(&self, other: &Area) -> Area {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Area::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }
    /// The part both share; empty when they do not meet.
    pub fn intersection(&self, other: &Area) -> Area {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        if r <= x || b <= y {
            Area::default()
        } else {
            Area::new(x, y, r - x, b - y)
        }
    }
    /// Grown by `by` pixels on every side, cut to a picture of the given size.
    pub fn grown(&self, by: u32, width: u32, height: u32) -> Area {
        let x = self.x.saturating_sub(by);
        let y = self.y.saturating_sub(by);
        let r = self.right().saturating_add(by).min(width);
        let b = self.bottom().saturating_add(by).min(height);
        if r <= x || b <= y {
            Area::default()
        } else {
            Area::new(x, y, r - x, b - y)
        }
    }
}

impl Frame {
    /// A frame from pixels the caller already has, for tests and for callers
    /// that bring their own picture.
    pub fn new(x: i32, y: i32, width: u32, height: u32, bgra: Vec<u8>) -> Result<Frame> {
        check_size(width, height, bgra.len())?;
        Ok(Frame {
            seq: 0,
            time: Duration::ZERO,
            x,
            y,
            width,
            height,
            bgra: bgra.into(),
            dirty: vec![Rect::new(x, y, width as i32, height as i32)],
            dirty_from_system: false,
        })
    }

    /// The screen rectangle the frame covers.
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.width as i32, self.height as i32)
    }

    /// The whole frame as an area.
    pub fn full(&self) -> Area {
        Area::new(0, 0, self.width, self.height)
    }

    /// The part of a screen rectangle that lies in the frame, or `None` when
    /// they do not meet.
    pub fn area(&self, rect: Rect) -> Option<Area> {
        to_area(rect, self.x, self.y, self.width, self.height)
    }

    /// An area of this frame as a screen rectangle.
    pub fn screen(&self, area: Area) -> Rect {
        Rect::new(
            self.x.saturating_add(area.x as i32),
            self.y.saturating_add(area.y as i32),
            area.w as i32,
            area.h as i32,
        )
    }

    /// The red, green and blue of one screen point, or `None` outside the frame.
    pub fn rgb_at(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        let lx = x as i64 - self.x as i64;
        let ly = y as i64 - self.y as i64;
        if lx < 0 || ly < 0 || lx >= self.width as i64 || ly >= self.height as i64 {
            return None;
        }
        let at = (ly as usize * self.width as usize + lx as usize) * 4;
        let px = self.bgra.get(at..at + 4)?;
        Some([px[2], px[1], px[0]])
    }

    /// A screen rectangle of the frame as RGB bytes (3 per pixel, top row
    /// first) with its width and height: what [`crate::pixels`] and
    /// [`crate::marks`] work on.
    pub fn rgb(&self, rect: Rect) -> Result<(Vec<u8>, u32, u32)> {
        let area = self
            .area(rect)
            .ok_or_else(|| Error::invalid("the rectangle is outside the frame"))?;
        let stride = self.width as usize * 4;
        let mut out = Vec::with_capacity(area.pixels() as usize * 3);
        for row in area.y..area.bottom() {
            let start = row as usize * stride + area.x as usize * 4;
            let line = self
                .bgra
                .get(start..start + area.w as usize * 4)
                .ok_or_else(|| Error::invalid("the frame is shorter than its size"))?;
            for px in line.chunks_exact(4) {
                out.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        Ok((out, area.w, area.h))
    }

    /// The part of the frame inside a screen rectangle, as a frame of its
    /// own. Fails when none of the rectangle is in the frame.
    pub fn crop(&self, rect: Rect) -> Result<Frame> {
        let area = self
            .area(rect)
            .ok_or_else(|| Error::invalid("the rectangle is outside the frame"))?;
        let stride = self.width as usize * 4;
        let mut bgra = Vec::with_capacity(area.pixels() as usize * 4);
        for row in area.y..area.bottom() {
            let start = row as usize * stride + area.x as usize * 4;
            let line = self
                .bgra
                .get(start..start + area.w as usize * 4)
                .ok_or_else(|| Error::invalid("the frame is shorter than its size"))?;
            bgra.extend_from_slice(line);
        }
        let at = self.screen(area);
        Frame::new(at.x, at.y, area.w, area.h, bgra)
    }
}

/// Fails unless `len` is exactly the bytes of a `width` by `height` BGRA picture.
pub(crate) fn check_size(width: u32, height: u32, len: usize) -> Result<()> {
    let pixels = width as u64 * height as u64;
    if width == 0 || height == 0 {
        return Err(Error::invalid("the picture is empty"));
    }
    if pixels > MAX_PIXELS {
        return Err(Error::invalid("the picture is too large"));
    }
    if len as u64 != pixels * 4 {
        return Err(Error::invalid(
            "the picture's size does not match its pixels",
        ));
    }
    Ok(())
}

/// Cut a screen rectangle to a picture at `x`,`y` of the given size.
pub(crate) fn to_area(rect: Rect, x: i32, y: i32, width: u32, height: u32) -> Option<Area> {
    let x0 = (rect.x as i64 - x as i64).max(0);
    let y0 = (rect.y as i64 - y as i64).max(0);
    let x1 = (rect.x as i64 + rect.w as i64 - x as i64).min(width as i64);
    let y1 = (rect.y as i64 + rect.h as i64 - y as i64).min(height as i64);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Area::new(
        x0 as u32,
        y0 as u32,
        (x1 - x0) as u32,
        (y1 - y0) as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32) -> Frame {
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for (i, px) in bgra.chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[(i % 251) as u8, (i % 241) as u8, (i % 239) as u8, 255]);
        }
        Frame::new(100, 50, w, h, bgra).unwrap()
    }

    #[test]
    fn a_frame_checks_its_size() {
        assert!(Frame::new(0, 0, 4, 4, vec![0; 64]).is_ok());
        assert!(Frame::new(0, 0, 4, 4, vec![0; 63]).is_err());
        assert!(Frame::new(0, 0, 0, 4, vec![]).is_err());
    }

    #[test]
    fn screen_rectangles_are_cut_to_the_frame() {
        let f = frame(40, 30);
        assert_eq!(f.rect(), Rect::new(100, 50, 40, 30));
        assert_eq!(
            f.area(Rect::new(100, 50, 40, 30)),
            Some(Area::new(0, 0, 40, 30))
        );
        assert_eq!(
            f.area(Rect::new(90, 40, 20, 20)),
            Some(Area::new(0, 0, 10, 10))
        );
        assert_eq!(
            f.area(Rect::new(130, 70, 100, 100)),
            Some(Area::new(30, 20, 10, 10))
        );
        assert_eq!(f.area(Rect::new(140, 50, 5, 5)), None);
        assert_eq!(f.area(Rect::new(0, 0, 0, 0)), None);
        assert_eq!(f.screen(Area::new(3, 4, 5, 6)), Rect::new(103, 54, 5, 6));
    }

    #[test]
    fn pixels_come_back_as_red_green_blue() {
        let f = frame(8, 8);
        let i = 3 * 8 + 2;
        assert_eq!(
            f.rgb_at(102, 53),
            Some([(i % 239) as u8, (i % 241) as u8, (i % 251) as u8])
        );
        assert_eq!(f.rgb_at(99, 53), None);
        assert_eq!(f.rgb_at(108, 53), None);
        let (rgb, w, h) = f.rgb(Rect::new(102, 53, 2, 1)).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(
            &rgb[..3],
            &[(i % 239) as u8, (i % 241) as u8, (i % 251) as u8]
        );
        assert!(f.rgb(Rect::new(0, 0, 5, 5)).is_err());
    }

    #[test]
    fn a_crop_keeps_only_the_part_inside_the_frame() {
        let f = frame(8, 8);
        let c = f.crop(Rect::new(102, 53, 3, 2)).unwrap();
        assert_eq!(c.rect(), Rect::new(102, 53, 3, 2));
        for (x, y) in [(102, 53), (104, 54), (103, 53)] {
            assert_eq!(c.rgb_at(x, y), f.rgb_at(x, y), "{x},{y}");
        }
        assert_eq!(c.rgb_at(105, 53), None);
        // A rectangle reaching past the frame is cut to it.
        let c = f.crop(Rect::new(90, 40, 15, 12)).unwrap();
        assert_eq!(c.rect(), Rect::new(100, 50, 5, 2));
        assert_eq!(c.rgb_at(100, 50), f.rgb_at(100, 50));
        assert_eq!(c.bgra.len(), 5 * 2 * 4);
        // None of it in the frame, or nothing at all.
        assert!(f.crop(Rect::new(0, 0, 5, 5)).is_err());
        assert!(f.crop(Rect::new(102, 53, 0, 4)).is_err());
    }

    #[test]
    fn areas_join_meet_and_grow() {
        let a = Area::new(10, 10, 10, 10);
        let b = Area::new(15, 5, 10, 10);
        assert!(a.intersects(&b));
        assert_eq!(a.union(&b), Area::new(10, 5, 15, 15));
        assert_eq!(a.intersection(&b), Area::new(15, 10, 5, 5));
        assert!(a.intersection(&Area::new(20, 10, 5, 5)).is_empty());
        assert!(!a.intersects(&Area::new(20, 10, 5, 5)));
        assert_eq!(a.grown(4, 22, 100), Area::new(6, 6, 16, 18));
        assert_eq!(Area::default().union(&a), a);
    }
}
