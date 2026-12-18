//! A small software rasteriser with no operating-system calls.
//!
//! Pixels are premultiplied `0xAARRGGBB`, which is what a 32-bit bitmap for
//! `UpdateLayeredWindow` holds. A shape is anti-aliased from its signed
//! distance to each pixel centre: half a pixel inside the edge is fully
//! covered, half a pixel outside is empty.

use crate::layout::Rect;

/// A colour with straight (not premultiplied) alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// The same colour at `opacity` (0 to 1) of its alpha.
    pub fn faded(self, opacity: f32) -> Self {
        Self {
            a: (self.a as f32 * opacity.clamp(0.0, 1.0)).round() as u8,
            ..self
        }
    }

    fn premultiplied(self, coverage: f32) -> u32 {
        let a = (self.a as f32 * coverage.clamp(0.0, 1.0)).round() as u32;
        (a << 24)
            | (mul8(self.r as u32, a) << 16)
            | (mul8(self.g as u32, a) << 8)
            | mul8(self.b as u32, a)
    }
}

/// `v * a / 255`, rounded, for values in 0..=255.
fn mul8(v: u32, a: u32) -> u32 {
    let t = v * a + 128;
    (t + (t >> 8)) >> 8
}

/// All four channels of a premultiplied pixel scaled by `a / 255`.
fn scale(pixel: u32, a: u32) -> u32 {
    (mul8(pixel >> 24, a) << 24)
        | (mul8((pixel >> 16) & 0xFF, a) << 16)
        | (mul8((pixel >> 8) & 0xFF, a) << 8)
        | mul8(pixel & 0xFF, a)
}

/// Premultiplied `src` over premultiplied `dst`.
fn over(dst: u32, src: u32) -> u32 {
    let alpha = src >> 24;
    match alpha {
        0 => dst,
        255 => src,
        _ => {
            let rest = scale(dst, 255 - alpha);
            // A premultiplied channel never exceeds its alpha, so no sum passes 255.
            src + rest
        }
    }
}

/// A view of a pixel buffer to draw into. Nothing is drawn outside the clip.
pub struct Canvas<'a> {
    px: &'a mut [u32],
    width: i32,
    clip: Rect,
}

impl<'a> Canvas<'a> {
    /// `None` when `px` is not exactly `width * height` pixels.
    pub fn new(px: &'a mut [u32], width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        if (width as usize).checked_mul(height as usize) != Some(px.len()) {
            return None;
        }
        Some(Self {
            px,
            width,
            clip: Rect::new(0, 0, width, height),
        })
    }

    /// Narrow the clip to `area`. The clip never grows.
    pub fn clip(&mut self, area: Rect) {
        self.clip = self.clip.intersect(&area).unwrap_or_default();
    }

    /// Make every pixel in the clip fully transparent.
    pub fn clear(&mut self) {
        let clip = self.clip;
        for y in clip.y..clip.bottom() {
            let row = (y * self.width) as usize;
            self.px[row + clip.x as usize..row + clip.right() as usize].fill(0);
        }
    }

    /// Blend `color` over each pixel of `area`, weighted by `coverage` at the
    /// pixel's centre.
    fn shade(&mut self, area: Rect, color: Color, coverage: impl Fn(f32, f32) -> f32) {
        let Some(area) = self.clip.intersect(&area) else {
            return;
        };
        for y in area.y..area.bottom() {
            let row = (y * self.width) as usize;
            for x in area.x..area.right() {
                let c = coverage(x as f32 + 0.5, y as f32 + 0.5);
                if c > 0.0 {
                    let at = row + x as usize;
                    self.px[at] = over(self.px[at], color.premultiplied(c));
                }
            }
        }
    }

    /// A filled circle.
    pub fn disc(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        self.shade(square(cx, cy, radius), color, |x, y| {
            0.5 - ((x - cx).hypot(y - cy) - radius)
        });
    }

    /// A circle outline `width` thick, centred on `radius`.
    pub fn ring(&mut self, cx: f32, cy: f32, radius: f32, width: f32, color: Color) {
        let half = width / 2.0;
        self.shade(square(cx, cy, radius + half), color, |x, y| {
            0.5 - (((x - cx).hypot(y - cy) - radius).abs() - half)
        });
    }

    /// A filled rectangle with rounded corners. A radius of half the height
    /// gives a capsule.
    pub fn round_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        self.shade(rect, color, |x, y| {
            0.5 - round_rect_distance(rect, radius, x, y)
        });
    }

    /// A line `width` thick just inside the edge of a rounded rectangle.
    pub fn round_rect_edge(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        self.shade(rect, color, |x, y| {
            let d = round_rect_distance(rect, radius, x, y);
            (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + width)).clamp(0.0, 1.0)
        });
    }

    /// Blend `color` through a coverage mask of `area.w * area.h` bytes.
    pub fn mask(&mut self, area: Rect, coverage: &[u8], color: Color) {
        if area.is_empty() || coverage.len() != area.w as usize * area.h as usize {
            return;
        }
        let Some(part) = self.clip.intersect(&area) else {
            return;
        };
        for y in part.y..part.bottom() {
            let row = (y * self.width) as usize;
            let from = ((y - area.y) * area.w - area.x) as isize;
            for x in part.x..part.right() {
                let c = coverage[(from + x as isize) as usize];
                if c > 0 {
                    let at = row + x as usize;
                    self.px[at] = over(self.px[at], color.premultiplied(c as f32 / 255.0));
                }
            }
        }
    }

    /// Blend a premultiplied image of `area.w * area.h` pixels, as one layer
    /// at `opacity` (0 to 255).
    pub fn image(&mut self, area: Rect, pixels: &[u32], opacity: u8) {
        if area.is_empty() || pixels.len() != area.w as usize * area.h as usize || opacity == 0 {
            return;
        }
        let Some(part) = self.clip.intersect(&area) else {
            return;
        };
        for y in part.y..part.bottom() {
            let row = (y * self.width) as usize;
            let from = ((y - area.y) * area.w - area.x) as isize;
            for x in part.x..part.right() {
                let mut src = pixels[(from + x as isize) as usize];
                if opacity < 255 {
                    src = scale(src, opacity as u32);
                }
                let at = row + x as usize;
                self.px[at] = over(self.px[at], src);
            }
        }
    }
}

/// The pixels a circle of `radius` around a point can touch.
fn square(cx: f32, cy: f32, radius: f32) -> Rect {
    let reach = radius.max(0.0) + 1.0;
    let (left, top) = ((cx - reach).floor() as i32, (cy - reach).floor() as i32);
    let (right, bottom) = ((cx + reach).ceil() as i32, (cy + reach).ceil() as i32);
    Rect::new(left, top, right - left, bottom - top)
}

/// Signed distance from a point to the edge of a rounded rectangle: negative
/// inside, positive outside.
fn round_rect_distance(rect: Rect, radius: f32, x: f32, y: f32) -> f32 {
    let (half_w, half_h) = (rect.w as f32 / 2.0, rect.h as f32 / 2.0);
    let radius = radius.clamp(0.0, half_w.min(half_h));
    let qx = (x - (rect.x as f32 + half_w)).abs() - (half_w - radius);
    let qy = (y - (rect.y as f32 + half_h)).abs() - (half_h - radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = Color::rgb(255, 0, 0);

    fn alpha(p: u32) -> u32 {
        p >> 24
    }

    /// No channel of a premultiplied pixel is above its alpha.
    fn is_premultiplied(p: u32) -> bool {
        let a = alpha(p);
        ((p >> 16) & 0xFF) <= a && ((p >> 8) & 0xFF) <= a && (p & 0xFF) <= a
    }

    #[test]
    fn a_canvas_needs_a_buffer_of_the_right_size() {
        let mut px = vec![0u32; 12];
        assert!(Canvas::new(&mut px, 4, 3).is_some());
        assert!(Canvas::new(&mut px, 4, 4).is_none());
        assert!(Canvas::new(&mut px, 0, 3).is_none());
        assert!(Canvas::new(&mut px, -4, -3).is_none());
    }

    #[test]
    fn a_disc_is_solid_inside_soft_at_the_edge_and_empty_outside() {
        let mut px = vec![0u32; 21 * 21];
        let mut c = Canvas::new(&mut px, 21, 21).unwrap();
        c.disc(10.5, 10.5, 6.0, RED);
        assert_eq!(px[10 * 21 + 10], 0xFFFF_0000, "centre");
        assert_eq!(px[0], 0, "corner");
        assert_eq!(px[10 * 21 + 18], 0, "two pixels past the edge");
        let edge = px[10 * 21 + 16];
        assert!(
            alpha(edge) > 0 && alpha(edge) < 255,
            "edge pixel is partly covered: {edge:#x}"
        );
        assert!(px.iter().all(|p| is_premultiplied(*p)));
    }

    #[test]
    fn a_ring_is_hollow() {
        let mut px = vec![0u32; 41 * 41];
        let mut c = Canvas::new(&mut px, 41, 41).unwrap();
        c.ring(20.5, 20.5, 12.0, 2.0, RED);
        assert_eq!(px[20 * 41 + 20], 0, "centre");
        assert_eq!(px[20 * 41 + 32], 0xFFFF_0000, "on the ring");
        assert_eq!(px[20 * 41 + 36], 0, "outside");
    }

    #[test]
    fn a_capsule_has_round_ends() {
        let (w, h) = (60, 20);
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut px, w, h).unwrap();
        c.round_rect(Rect::new(0, 0, w, h), 10.0, RED);
        assert_eq!(px[0], 0, "the corner is outside the round end");
        assert_eq!(px[(10 * w + 30) as usize], 0xFFFF_0000, "middle");
        assert!(
            px[(10 * w) as usize] >> 24 > 240,
            "left tip, on the centre line"
        );
        assert_eq!(px[30] >> 24, 255, "top edge, in the straight part");
    }

    #[test]
    fn an_edge_line_stays_inside_the_shape_and_leaves_the_middle_alone() {
        let (w, h) = (60, 20);
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut px, w, h).unwrap();
        c.round_rect_edge(Rect::new(0, 0, w, h), 10.0, 1.0, RED);
        assert_eq!(px[30] >> 24, 255, "top row");
        assert_eq!(px[(w + 30) as usize], 0, "second row");
        assert_eq!(px[(10 * w + 30) as usize], 0, "middle");
        assert_eq!(px[0], 0, "corner");
    }

    #[test]
    fn nothing_is_drawn_outside_the_clip() {
        let mut px = vec![0u32; 20 * 20];
        let mut c = Canvas::new(&mut px, 20, 20).unwrap();
        c.clip(Rect::new(10, 0, 10, 20));
        c.round_rect(Rect::new(0, 0, 20, 20), 0.0, RED);
        for y in 0..20 {
            for x in 0..20 {
                assert_eq!(px[y * 20 + x] != 0, x >= 10, "x={x} y={y}");
            }
        }
    }

    #[test]
    fn a_shape_partly_off_the_canvas_is_cut_not_wrapped() {
        let mut px = vec![0u32; 10 * 10];
        let mut c = Canvas::new(&mut px, 10, 10).unwrap();
        c.disc(-2.0, 5.0, 6.0, RED);
        c.disc(500.0, 500.0, 6.0, RED);
        assert_ne!(px[5 * 10], 0);
        assert_eq!(px[5 * 10 + 9], 0, "the far side of the row is untouched");
    }

    #[test]
    fn clear_empties_the_clip_only() {
        let mut px = vec![0xFFFF_FFFFu32; 6 * 6];
        let mut c = Canvas::new(&mut px, 6, 6).unwrap();
        c.clip(Rect::new(1, 1, 2, 2));
        c.clear();
        assert_eq!(px.iter().filter(|p| **p == 0).count(), 4);
        assert_eq!(px[6 + 1], 0);
        assert_eq!(px[0], 0xFFFF_FFFF);
    }

    #[test]
    fn opaque_covers_and_translucent_mixes() {
        assert_eq!(over(0xFF12_3456, 0xFFAB_CDEF), 0xFFAB_CDEF);
        assert_eq!(over(0xFF12_3456, 0), 0xFF12_3456);
        // Half-transparent white over opaque black is mid grey, still opaque.
        let mixed = over(0xFF00_0000, 0x8080_8080);
        assert_eq!(mixed >> 24, 255);
        assert_eq!(mixed & 0xFF, 0x80);
    }

    #[test]
    fn an_image_is_blended_as_one_layer() {
        let image = vec![0xFFFF_0000u32; 4];
        let mut px = vec![0u32; 16];
        let mut c = Canvas::new(&mut px, 4, 4).unwrap();
        c.image(Rect::new(1, 1, 2, 2), &image, 128);
        assert_eq!(px[4 + 1], 0x8080_0000);
        assert_eq!(px[0], 0);
        // A wrong pixel count is ignored instead of read out of bounds.
        let mut c = Canvas::new(&mut px, 4, 4).unwrap();
        c.image(Rect::new(0, 0, 3, 3), &image, 255);
        assert_eq!(px[0], 0);
    }

    #[test]
    fn a_mask_carries_its_coverage() {
        let coverage = [0u8, 255, 128, 0];
        let mut px = vec![0u32; 16];
        let mut c = Canvas::new(&mut px, 4, 4).unwrap();
        c.mask(Rect::new(2, 2, 2, 2), &coverage, Color::rgb(255, 255, 255));
        assert_eq!(px[2 * 4 + 2], 0);
        assert_eq!(px[2 * 4 + 3], 0xFFFF_FFFF);
        assert_eq!(px[3 * 4 + 2] >> 24, 128);
        assert!(px.iter().all(|p| is_premultiplied(*p)));
    }

    #[test]
    fn fading_scales_alpha() {
        assert_eq!(Color::rgba(1, 2, 3, 200).faded(0.5).a, 100);
        assert_eq!(RED.faded(7.0).a, 255);
        assert_eq!(RED.faded(-1.0).a, 0);
    }
}
