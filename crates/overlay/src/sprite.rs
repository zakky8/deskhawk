//! The two pictures the overlay shows, drawn once and then blended into
//! place: the pointer and the pill. No operating-system calls; the pill's
//! text arrives as a coverage mask made elsewhere.

use crate::layout::{dp, dpf, pill_width, pointer_reach, Rect};
use crate::paint::Canvas;
use crate::{style, State};

/// A finished picture: `w * h` premultiplied pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

/// One line of text as coverage, 0 (none) to 255 (full), `w * h` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextMask {
    pub w: i32,
    pub h: i32,
    /// Empty columns on each side of the text, kept for glyphs that overhang.
    pub pad: i32,
    pub coverage: Vec<u8>,
}

impl TextMask {
    /// The width of the text itself.
    pub fn text_width(&self) -> i32 {
        self.w - 2 * self.pad
    }
}

/// The pointer at `dpi`. Its centre pixel is the middle of the picture.
pub fn pointer(dpi: u32) -> Sprite {
    let reach = pointer_reach(dpi);
    let side = 2 * reach + 1;
    let mut px = vec![0u32; (side * side) as usize];
    if let Some(mut canvas) = Canvas::new(&mut px, side, side) {
        let centre = reach as f32 + 0.5;
        let fill = dpf(style::POINTER_FILL_RADIUS, dpi);
        let ring = fill + dpf(style::POINTER_RING_WIDTH, dpi);
        let edge = ring + dpf(style::POINTER_EDGE_WIDTH, dpi);
        canvas.disc(centre, centre, edge, style::POINTER_EDGE);
        canvas.disc(centre, centre, ring, style::POINTER_RING);
        canvas.disc(centre, centre, fill, style::POINTER_FILL);
    }
    Sprite {
        w: side,
        h: side,
        px,
    }
}

/// The pill at `dpi`: body, edge, state dot and the text, if there is any.
pub fn pill(state: State, dpi: u32, text: Option<&TextMask>) -> Sprite {
    let w = pill_width(text.map_or(0, TextMask::text_width), dpi).max(1);
    let h = dp(style::PILL_HEIGHT, dpi).max(1);
    let mut px = vec![0u32; (w * h) as usize];
    if let Some(mut canvas) = Canvas::new(&mut px, w, h) {
        let body = Rect::new(0, 0, w, h);
        let radius = h as f32 / 2.0;
        canvas.round_rect(body, radius, style::PILL_BODY);
        canvas.round_rect_edge(
            body,
            radius,
            dpf(style::PILL_EDGE_WIDTH, dpi).max(1.0),
            style::PILL_EDGE,
        );
        let dot = dpf(style::PILL_DOT, dpi) / 2.0;
        canvas.disc(
            dpf(style::PILL_PAD_LEFT, dpi) + dot,
            radius,
            dot,
            style::state_color(state),
        );
        if let Some(mask) = text {
            let x = dp(
                style::PILL_PAD_LEFT + style::PILL_DOT + style::PILL_GAP,
                dpi,
            ) - mask.pad;
            canvas.mask(
                Rect::new(x, (h - mask.h) / 2, mask.w, mask.h),
                &mask.coverage,
                style::PILL_TEXT,
            );
        }
    }
    Sprite { w, h, px }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(sprite: &Sprite, x: i32, y: i32) -> u32 {
        sprite.px[(y * sprite.w + x) as usize]
    }

    #[test]
    fn the_pointer_is_a_solid_disc_in_a_white_ring_with_a_dark_edge() {
        for dpi in [96, 144, 192] {
            let p = pointer(dpi);
            let c = p.w / 2;
            assert_eq!(
                (p.w, p.h),
                (2 * pointer_reach(dpi) + 1, 2 * pointer_reach(dpi) + 1)
            );
            assert_eq!(at(&p, c, c), 0xFFFF_5F1F, "centre at {dpi} dpi");
            let ring = c
                + (dpf(
                    style::POINTER_FILL_RADIUS + style::POINTER_RING_WIDTH / 2.0,
                    dpi,
                )) as i32;
            assert_eq!(at(&p, ring, c), 0xFFFF_FFFF, "ring at {dpi} dpi");
            let edge = c + dpf(8.5, dpi).round() as i32 + dpf(1.0, dpi).round() as i32;
            let outer = at(&p, edge.min(p.w - 1), c);
            assert!(
                outer >> 24 > 0 && outer >> 24 < 255 && outer & 0x00FF_FFFF == 0,
                "edge at {dpi} dpi: {outer:#x}"
            );
            assert_eq!(at(&p, 0, 0), 0, "corner at {dpi} dpi");
        }
    }

    #[test]
    fn the_pointer_is_flat_colour_around_its_centre() {
        // The capture test reads a patch this size and expects one colour.
        let p = pointer(144);
        let c = p.w / 2;
        for y in c - 4..=c + 4 {
            for x in c - 4..=c + 4 {
                assert_eq!(at(&p, x, y), 0xFFFF_5F1F, "{x},{y}");
            }
        }
    }

    #[test]
    fn the_pill_is_a_translucent_capsule_with_a_state_dot() {
        let p = pill(State::Listening, 144, None);
        assert_eq!(p.h, 48);
        assert_eq!(at(&p, 0, 0), 0, "outside the round end");
        let middle = at(&p, p.w - 20, p.h / 2);
        assert_eq!(
            middle >> 24,
            0xE0,
            "the body lets a little of the desktop through"
        );
        let dot = at(
            &p,
            dp(style::PILL_PAD_LEFT + style::PILL_DOT / 2.0, 144),
            p.h / 2,
        );
        assert_eq!(dot, 0xFF3D_D68C, "the dot is the state's colour, opaque");
        let top = at(&p, p.w / 2, 0);
        assert!(
            top > middle,
            "the edge line is lighter than the body: {top:#x} {middle:#x}"
        );
    }

    #[test]
    fn the_pill_grows_with_its_text_and_shows_it() {
        let mask = TextMask {
            w: 104,
            h: 20,
            pad: 2,
            coverage: vec![255; 104 * 20],
        };
        let bare = pill(State::Acting, 96, None);
        let p = pill(State::Acting, 96, Some(&mask));
        assert_eq!(p.w, bare.w + 100);
        let text_x = dp(style::PILL_PAD_LEFT + style::PILL_DOT + style::PILL_GAP, 96);
        assert_eq!(
            at(&p, text_x + 50, p.h / 2),
            0xFFF4_F4F5,
            "text colour where the mask is full"
        );
        assert_eq!(
            at(&p, text_x + 50, 2) >> 24,
            0xE0,
            "body above the line of text"
        );
    }

    #[test]
    fn each_state_gives_a_different_pill() {
        assert_ne!(pill(State::Paused, 96, None), pill(State::Error, 96, None));
    }
}
