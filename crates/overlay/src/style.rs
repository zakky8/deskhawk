//! The look of the overlay in one place: colours, and sizes in
//! device-independent pixels (1 dp is one pixel at 96 DPI).

use crate::paint::Color;
use crate::State;

// The pointer is a solid disc with a white ring and a thin dark edge. The
// ring and the edge keep it readable on any background, and a disc cannot be
// taken for the system's arrow.
pub const POINTER_FILL: Color = Color::rgb(0xFF, 0x5F, 0x1F);
pub const POINTER_RING: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub const POINTER_EDGE: Color = Color::rgba(0x00, 0x00, 0x00, 0x66);
pub const POINTER_FILL_RADIUS: f64 = 7.0;
pub const POINTER_RING_WIDTH: f64 = 2.0;
pub const POINTER_EDGE_WIDTH: f64 = 1.0;

// A click sends one ring outwards from the pointer.
pub const PULSE_END_RADIUS: f64 = 24.0;
pub const PULSE_WIDTH: f64 = 2.0;
pub const PULSE_OPACITY: f64 = 0.9;

// The pill: a dark translucent capsule with a hairline edge (so it keeps its
// shape on a dark background), one state dot and one line of text.
pub const PILL_BODY: Color = Color::rgba(0x1B, 0x1B, 0x1F, 0xE0);
pub const PILL_EDGE: Color = Color::rgba(0xFF, 0xFF, 0xFF, 0x26);
pub const PILL_TEXT: Color = Color::rgb(0xF4, 0xF4, 0xF5);
pub const PILL_HEIGHT: f64 = 32.0;
pub const PILL_PAD_LEFT: f64 = 12.0;
pub const PILL_PAD_RIGHT: f64 = 14.0;
pub const PILL_DOT: f64 = 8.0;
pub const PILL_GAP: f64 = 8.0;
pub const PILL_EDGE_WIDTH: f64 = 1.0;
pub const PILL_FONT: f64 = 13.0;
pub const PILL_MAX_WIDTH: f64 = 420.0;
/// Free space kept between the pill and the edges of the work area.
pub const PILL_MARGIN: f64 = 16.0;

// The bar: an opaque strip in the pill's colours, just above the pill.
pub const BAR_BODY: Color = Color::rgb(0x1B, 0x1B, 0x1F);
pub const BAR_EDGE: Color = Color::rgb(0x46, 0x46, 0x4E);
pub const BAR_WIDTH: f64 = 520.0;
pub const BAR_HEIGHT: f64 = 44.0;
pub const BAR_PAD: f64 = 14.0;
pub const BAR_GAP: f64 = 10.0;
pub const BAR_FONT: f64 = 15.0;

/// The colour of the pill's dot. Six hues that stay apart on a dark body.
pub const fn state_color(state: State) -> Color {
    match state {
        State::Listening => Color::rgb(0x3D, 0xD6, 0x8C),
        State::Thinking => Color::rgb(0xA7, 0x8B, 0xFA),
        State::Acting => Color::rgb(0x4D, 0xA3, 0xFF),
        State::Paused => Color::rgb(0xF5, 0xC0, 0x43),
        State::Stopped => Color::rgb(0xA1, 0xA1, 0xAA),
        State::Error => Color::rgb(0xF2, 0x6D, 0x6D),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_has_its_own_colour() {
        let states = [
            State::Listening,
            State::Thinking,
            State::Acting,
            State::Paused,
            State::Stopped,
            State::Error,
        ];
        for (i, a) in states.iter().enumerate() {
            for b in &states[i + 1..] {
                assert_ne!(state_color(*a), state_color(*b), "{a:?} and {b:?}");
            }
        }
    }
}
