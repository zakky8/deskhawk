//! The look of the overlay in one place: colours, sizes, shapes and times.
//! Nothing else in the crate decides how anything looks, so a new look is a
//! change to this file alone.
//!
//! * Sizes are device-independent pixels (dp): 1 dp is one pixel at 96 DPI.
//! * Times are milliseconds.
//! * The mark, the pointer, the result marks and the grounds under text are
//!   sprites, whose own numbers are in `assets/sprites/sprites.json`. The
//!   drawings here stand in for them in high contrast.
//! * Shapes are [`Icon`]s: a view box and layers of path data with absolute
//!   `M`, `L`, `C` and `Z` commands only. A layer is filled or drawn as a
//!   line, in one [`Tone`] or a linear gradient between tones.

use crate::motion::Ease;
use crate::pack::TextColors;
use crate::paint::Color;
use crate::shape::{Draw, Icon, Layer, Paint, Rule, Tone};
use crate::{Outcome, State};

// ----------------------------------------------------------------- colours

/// Which kind of ground the panels have: the one of the system's app theme,
/// or for the tray icon the one of the taskbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    /// The end of a sprite's name.
    pub const fn name(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Light => "light",
        }
    }
}

/// The colours by their role. In high contrast the system's own take over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Behind every line of text.
    pub body: Color,
    /// The hairline around a body, which keeps its shape on a dark backdrop.
    pub edge: Color,
    pub text: Color,
    pub quiet: Color,
    /// The tool's own colour: pointer, outline, drag line, caret.
    pub accent: Color,
    /// Refused or failed.
    pub alert: Color,
    /// The two edges that keep a line readable on any backdrop.
    pub light: Color,
    pub dark: Color,
    /// The body of a key cap and the thicker edge under it.
    pub cap: Color,
    pub cap_side: Color,
    /// The input bar, whose window is opaque.
    pub bar_body: Color,
    pub bar_edge: Color,
    /// States and outcomes have no colours of their own, only their shapes.
    pub plain: bool,
}

/// The system's colours in high-contrast mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemColors {
    pub window: Color,
    pub window_text: Color,
    pub highlight: Color,
}

impl Palette {
    pub const STANDARD: Palette = Palette {
        body: Color::rgba(0x14, 0x17, 0x1D, 0xF5),
        edge: Color::rgb(0x66, 0x70, 0x81),
        text: Color::rgb(0xF2, 0xF4, 0xF7),
        quiet: Color::rgb(0xB3, 0xBA, 0xC5),
        accent: Color::rgb(0xFF, 0xB0, 0x00),
        alert: Color::rgb(0xFF, 0x6A, 0x4D),
        light: Color::rgb(0xFF, 0xFF, 0xFF),
        dark: Color::rgb(0x0B, 0x0D, 0x12),
        cap: Color::rgb(0x2A, 0x30, 0x3A),
        cap_side: Color::rgb(0x0B, 0x0D, 0x12),
        bar_body: Color::rgb(0x14, 0x17, 0x1D),
        bar_edge: Color::rgb(0x66, 0x70, 0x81),
        plain: false,
    };

    pub const fn high_contrast(system: SystemColors) -> Palette {
        Palette {
            body: system.window,
            edge: system.window_text,
            text: system.window_text,
            quiet: system.window_text,
            accent: system.highlight,
            alert: system.window_text,
            // As without it: `dark` is what lines in `text` stand out from.
            light: system.window_text,
            dark: system.window,
            cap: system.window,
            cap_side: system.window_text,
            bar_body: system.window,
            bar_edge: system.window_text,
            plain: true,
        }
    }

    pub fn state(&self, state: State) -> Color {
        if self.plain {
            self.text
        } else {
            state_color(state)
        }
    }

    pub fn outcome(&self, outcome: Outcome) -> Color {
        if self.plain {
            self.text
        } else {
            outcome_color(outcome)
        }
    }

    /// The colours of text on a ground that has none of its own.
    pub fn on_body(&self) -> TextColors {
        TextColors {
            main: self.text,
            quiet: self.quiet,
        }
    }

    /// The colour of a layer's tone; `given` is the caller's own.
    pub fn tone(&self, tone: Tone, given: Color) -> Color {
        match tone {
            Tone::Fixed(_) if self.plain => self.accent,
            Tone::Fixed(color) => color,
            Tone::Text => self.text,
            Tone::Quiet => self.quiet,
            Tone::Body => self.body,
            Tone::Accent => self.accent,
            Tone::Light => self.light,
            Tone::Dark => self.dark,
            Tone::Given => given,
        }
    }
}

/// Every state, for code and tests that go through them all.
pub const STATES: [State; 9] = [
    State::Idle,
    State::Listening,
    State::Thinking,
    State::Acting,
    State::Waiting,
    State::Paused,
    State::Stopped,
    State::Error,
    State::Refused,
];

pub const OUTCOMES: [Outcome; 5] = [
    Outcome::Confirmed,
    Outcome::NoChange,
    Outcome::Unverified,
    Outcome::Refused,
    Outcome::Failed,
];

/// The colour of a state's shape. Hues that stay apart on a dark body.
pub const fn state_color(state: State) -> Color {
    match state {
        State::Idle => Color::rgb(0xD4, 0xD4, 0xD8),
        State::Listening => Color::rgb(0x3D, 0xD6, 0x8C),
        State::Thinking => Color::rgb(0xA7, 0x8B, 0xFA),
        State::Acting => Color::rgb(0x4D, 0xA3, 0xFF),
        State::Waiting => Color::rgb(0x5E, 0xD4, 0xE6),
        State::Paused => Color::rgb(0xF5, 0xC0, 0x43),
        State::Stopped => Color::rgb(0xA1, 0xA1, 0xAA),
        State::Error => Color::rgb(0xF2, 0x6D, 0x6D),
        State::Refused => Color::rgb(0xE8, 0x48, 0x2A),
    }
}

pub const fn outcome_color(outcome: Outcome) -> Color {
    let palette = Palette::STANDARD;
    match outcome {
        Outcome::Confirmed => palette.accent,
        Outcome::NoChange | Outcome::Unverified => palette.text,
        Outcome::Refused | Outcome::Failed => palette.alert,
    }
}

// -------------------------------------------------------------------- text

/// A size and a weight of the system's UI font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f64,
    /// 400 is normal, 600 is semibold.
    pub weight: i32,
}

/// How tall a capital letter is, as a share of the text's size. Lines are
/// centred on their capitals.
pub const CAP_HEIGHT: f64 = 0.7;

// ----------------------------------------------------------------- shadows

/// A soft shadow under a shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    /// How far it is moved down.
    pub drop: f64,
    /// Its softness as CSS counts it: twice the standard deviation.
    pub blur: f64,
    /// How much larger than the shape it is on each side, before it is soft.
    pub spread: f64,
    pub color: Color,
}

// ----------------------------------------------------------------- grounds

/// What text stands on: a sprite whose corners keep their size and whose
/// middle is stretched. What is here is used when there is no sprite, and in
/// high contrast.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ground {
    /// The sprite's name without the theme at its end.
    pub name: &'static str,
    /// Of the body, also when a sprite draws it: its shadow has it too.
    pub radius: f64,
    /// From the edge to what is in it: top, right, bottom, left. Text is
    /// in the middle between top and bottom.
    pub padding: [f64; 4],
    /// The first one is on top.
    pub shadows: &'static [Shadow],
    /// The thicker edge under a key cap.
    pub side: f64,
}

const fn shadow(drop: f64, blur: f64, spread: f64, alpha: u8) -> Shadow {
    Shadow {
        drop,
        blur,
        spread,
        color: Color::rgba(0x04, 0x06, 0x0A, alpha),
    }
}

pub const PANEL: Ground = Ground {
    name: "panel",
    radius: 12.0,
    padding: [0.0, 15.0, 0.0, 15.0],
    shadows: &[shadow(1.0, 2.0, 0.0, 51), shadow(8.0, 24.0, -4.0, 82)],
    side: 0.0,
};

pub const TAG: Ground = Ground {
    name: "tag",
    radius: 6.0,
    padding: [0.0, 10.0, 0.0, 10.0],
    shadows: &[shadow(1.0, 2.0, 0.0, 56), shadow(3.0, 10.0, -2.0, 66)],
    side: 0.0,
};

pub const KEYCAP: Ground = Ground {
    name: "keycap",
    radius: 7.0,
    padding: [0.0, 12.0, 5.0, 12.0],
    shadows: &[shadow(1.0, 1.0, 0.0, 51), shadow(4.0, 10.0, -2.0, 66)],
    side: 3.0,
};

/// A ground drawn at run time is lit from above: its body from top to
/// bottom, and a light line inside its top edge that runs out on the way
/// down. High contrast has neither.
pub const LIT_BODY: [(f32, Color); 3] = [
    (0.0, Color::rgba(0x2A, 0x30, 0x3A, 0xF5)),
    (0.4, Color::rgba(0x19, 0x1D, 0x24, 0xF5)),
    (1.0, Color::rgba(0x10, 0x13, 0x18, 0xF5)),
];
pub const LIT_INNER: [(f32, Color); 2] = [
    (0.0, Color::rgba(0xFF, 0xFF, 0xFF, 0x3C)),
    (0.5, Color::rgba(0xFF, 0xFF, 0xFF, 0x00)),
];

// ---------------------------------------------------------------- the mark

/// The mark is drawn in a box of this size, which is not seen.
pub const MARK_BOX: f64 = 56.0;
/// The disc in it. The disc, not the box, is centred on the capsule: the tip
/// of the brow hangs over to the right.
pub const MARK_DISC: f64 = 42.0;
pub const MARK_CENTRE: [f64; 2] = [25.0, 26.0];
/// From the upper edge of the work area to the box.
pub const MARK_TOP: f64 = 6.0;
/// Drawn flat, the mark is on a disc and has this share of its size.
pub const MARK_FLAT: f64 = 0.84;

/// The light of the lens on the capsule, with the dark theme alone: an oval
/// around the point where the capsule's upper edge is under the middle of the
/// disc, as wide and as high as this, of which only so much of the lower half
/// is drawn.
pub const LIGHT: [f64; 2] = [76.0, 24.0];
pub const LIGHT_HEIGHT: f64 = 14.0;
/// From the capsule's upper edge to the first row with light.
pub const LIGHT_BELOW: f64 = 1.0;

/// The colour of that light. `None` while the lamp under the lens is off.
pub const fn light_color(state: State) -> Option<Color> {
    match state {
        State::Acting | State::Waiting | State::Listening | State::Thinking => {
            Some(Color::rgb(255, 158, 30))
        }
        State::Error | State::Refused => Some(Color::rgb(235, 84, 50)),
        State::Idle | State::Paused | State::Stopped => None,
    }
}
/// How strong it is in its middle, half way out and at its rim.
pub const LIGHT_STOPS: [(f32, f32); 3] = [(0.0, 0.42), (0.5, 0.13), (1.0, 0.0)];

/// The word in a sprite's name for a state. The pack has seven.
pub const fn mark_name(state: State) -> &'static str {
    match state {
        State::Idle => "idle",
        State::Acting => "acting",
        State::Waiting | State::Listening | State::Thinking => "waiting",
        State::Paused => "paused",
        State::Stopped => "stopped",
        State::Error => "error",
        State::Refused => "refused",
    }
}

/// The colour of the eye of the flat mark on a taskbar of a theme, and that of
/// the brow.
pub const fn glyph_colors(state: State, taskbar: Theme) -> [Color; 2] {
    let dark = matches!(taskbar, Theme::Dark);
    let brow = if dark {
        Color::rgb(0xF2, 0xF4, 0xF7)
    } else {
        Color::rgb(0x0B, 0x0D, 0x12)
    };
    let eye = match (state, dark) {
        (State::Idle, true) => Color::rgb(0xA9, 0xB1, 0xBD),
        (State::Idle, false) => Color::rgb(0x5F, 0x69, 0x76),
        (State::Paused | State::Stopped, _) => brow,
        (State::Error | State::Refused, true) => Color::rgb(0xFF, 0x6A, 0x4D),
        (State::Error | State::Refused, false) => Color::rgb(0xC8, 0x32, 0x1A),
        (_, true) => Color::rgb(0xFF, 0xA5, 0x1C),
        (_, false) => Color::rgb(0xCC, 0x6A, 0x00),
    };
    [eye, brow]
}

/// The brow, which never changes, and the eye under it, which is the state.
macro_rules! mark {
    ($eye:literal) => {
        Icon {
            view: [0.0, 0.0, 256.0, 256.0],
            layers: &[
                Layer {
                    path: "M 35.872 68.171 C 48.314 51.507 65.642 39.137 85.444 32.783 C 105.246 26.428 \
                           126.537 26.405 146.352 32.718 C 166.168 39.03 183.522 51.363 196 68 L 241 128 \
                           Z",
                    draw: Draw::Fill(Rule::NonZero),
                    paint: Paint::Flat(Tone::Text),
                },
                Layer {
                    path: $eye,
                    draw: Draw::Fill(Rule::EvenOdd),
                    paint: Paint::Flat(Tone::Given),
                },
            ],
        }
    };
}

/// The mark in a state as a flat drawing: in high contrast, and where the
/// pack has no sprite.
pub const fn mark_icon(state: State) -> &'static Icon {
    match state {
        // A hollow ring.
        State::Idle => {
            const ICON: Icon = mark!(
                "M 29.526 77.778 L 51.473 84.18 C 40.336 100.579 35.861 120.605 38.958 \
                 140.185 C 42.055 159.766 52.491 177.433 68.146 189.595 C 83.8 201.758 \
                 103.499 207.503 123.237 205.664 C 142.976 203.824 161.273 194.538 174.411 \
                 179.693 C 187.549 164.847 194.542 145.556 193.967 125.74 L 215.914 132.142 C \
                 214.902 156.565 204.979 179.771 188.021 197.376 C 171.063 214.98 148.244 \
                 225.764 123.876 227.689 C 99.508 229.615 75.278 222.548 55.766 207.824 C \
                 36.254 193.101 22.81 171.74 17.976 147.779 C 13.141 123.818 17.25 98.916 \
                 29.526 77.778 Z"
            );
            &ICON
        }
        // A round pupil.
        State::Acting => {
            const ICON: Icon = mark!(
                "M 29.526 77.778 L 93.209 96.353 C 85.262 102.075 79.76 110.578 77.794 \
                 120.171 C 75.828 129.764 77.543 139.746 82.598 148.133 C 87.654 156.52 \
                 95.679 162.698 105.08 165.44 C 114.481 168.182 124.569 167.287 133.341 \
                 162.933 C 142.112 158.579 148.924 151.084 152.424 141.938 C 155.924 132.793 \
                 155.855 122.665 152.231 113.567 L 215.914 132.142 C 214.902 156.565 204.979 \
                 179.771 188.021 197.376 C 171.063 214.98 148.244 225.764 123.876 227.689 C \
                 99.508 229.615 75.278 222.548 55.766 207.824 C 36.254 193.101 22.81 171.74 \
                 17.976 147.779 C 13.141 123.818 17.25 98.916 29.526 77.778 Z"
            );
            &ICON
        }
        // Three dots.
        State::Waiting | State::Listening | State::Thinking => {
            const ICON: Icon = mark!(
                "M 29.526 77.778 L 215.914 132.142 C 214.902 156.565 204.979 179.771 188.021 \
                 197.376 C 171.063 214.98 148.244 225.764 123.876 227.689 C 99.508 229.615 \
                 75.278 222.548 55.766 207.824 C 36.254 193.101 22.81 171.74 17.976 147.779 C \
                 13.141 123.818 17.25 98.916 29.526 77.778 Z M 53 164 C 53 168.509 54.791 \
                 172.833 57.979 176.021 C 61.167 179.209 65.491 181 70 181 C 74.509 181 \
                 78.833 179.209 82.021 176.021 C 85.209 172.833 87 168.509 87 164 C 87 \
                 159.491 85.209 155.167 82.021 151.979 C 78.833 148.791 74.509 147 70 147 C \
                 65.491 147 61.167 148.791 57.979 151.979 C 54.791 155.167 53 159.491 53 164 \
                 Z M 99 164 C 99 168.509 100.791 172.833 103.979 176.021 C 107.167 179.209 \
                 111.491 181 116 181 C 120.509 181 124.833 179.209 128.021 176.021 C 131.209 \
                 172.833 133 168.509 133 164 C 133 159.491 131.209 155.167 128.021 151.979 C \
                 124.833 148.791 120.509 147 116 147 C 111.491 147 107.167 148.791 103.979 \
                 151.979 C 100.791 155.167 99 159.491 99 164 Z M 145 164 C 145 168.509 \
                 146.791 172.833 149.979 176.021 C 153.167 179.209 157.491 181 162 181 C \
                 166.509 181 170.833 179.209 174.021 176.021 C 177.209 172.833 179 168.509 \
                 179 164 C 179 159.491 177.209 155.167 174.021 151.979 C 170.833 148.791 \
                 166.509 147 162 147 C 157.491 147 153.167 148.791 149.979 151.979 C 146.791 \
                 155.167 145 159.491 145 164 Z"
            );
            &ICON
        }
        // Two slots.
        State::Paused => {
            const ICON: Icon = mark!(
                "M 29.526 77.778 L 75 91.042 L 75 185 L 103 185 L 103 99.208 L 129 106.792 L \
                 129 185 L 157 185 L 157 114.958 L 215.914 132.142 C 214.902 156.565 204.979 \
                 179.771 188.021 197.376 C 171.063 214.98 148.244 225.764 123.876 227.689 C \
                 99.508 229.615 75.278 222.548 55.766 207.824 C 36.254 193.101 22.81 171.74 \
                 17.976 147.779 C 13.141 123.818 17.25 98.916 29.526 77.778 Z"
            );
            &ICON
        }
        // No pupil.
        State::Stopped => {
            const ICON: Icon = mark!(
                "M 29.526 77.778 L 215.914 132.142 C 214.902 156.565 204.979 179.771 188.021 \
                 197.376 C 171.063 214.98 148.244 225.764 123.876 227.689 C 99.508 229.615 \
                 75.278 222.548 55.766 207.824 C 36.254 193.101 22.81 171.74 17.976 147.779 C \
                 13.141 123.818 17.25 98.916 29.526 77.778 Z"
            );
            &ICON
        }
        // A cross.
        State::Error => {
            const ICON: Icon = mark!(
                "M 29.526 77.778 L 215.914 132.142 C 214.902 156.565 204.979 179.771 188.021 \
                 197.376 C 171.063 214.98 148.244 225.764 123.876 227.689 C 99.508 229.615 \
                 75.278 222.548 55.766 207.824 C 36.254 193.101 22.81 171.74 17.976 147.779 C \
                 13.141 123.818 17.25 98.916 29.526 77.778 Z M 78 145 L 99 166 L 78 187 L 95 \
                 204 L 116 183 L 137 204 L 154 187 L 133 166 L 154 145 L 137 128 L 116 149 L \
                 95 128 Z"
            );
            &ICON
        }
        // One stroke of it.
        State::Refused => {
            const ICON: Icon = mark!(
                "M 29.526 77.778 L 215.914 132.142 C 214.902 156.565 204.979 179.771 188.021 \
                 197.376 C 171.063 214.98 148.244 225.764 123.876 227.689 C 99.508 229.615 \
                 75.278 222.548 55.766 207.824 C 36.254 193.101 22.81 171.74 17.976 147.779 C \
                 13.141 123.818 17.25 98.916 29.526 77.778 Z M 137 128 L 154 145 L 95 204 L \
                 78 187 Z"
            );
            &ICON
        }
    }
}

// ------------------------------------------------------------- the pointer

/// The pointer is a sprite whose anchor is the point on the target. This is
/// its flat drawing: the brow of the mark, whose tip is the hot spot. It lies
/// above and to the right of the target, a side the system's arrow never
/// comes from. The two edges keep it readable on any background.
pub const POINTER: Icon = Icon {
    view: [-4.0, -24.0, 48.0, 28.0],
    layers: &[
        Layer {
            path: "M 41.026 -11.966 C 38.537 -15.299 35.072 -17.773 31.111 -19.043 C 27.151 \
                   -20.314 22.893 -20.319 18.93 -19.056 C 14.966 -17.794 11.496 -15.327 9 -12 L 0 \
                   0 Z",
            draw: Draw::Stroke(4.4),
            paint: Paint::Flat(Tone::Light),
        },
        Layer {
            path: "M 41.026 -11.966 C 38.537 -15.299 35.072 -17.773 31.111 -19.043 C 27.151 \
                   -20.314 22.893 -20.319 18.93 -19.056 C 14.966 -17.794 11.496 -15.327 9 -12 L 0 \
                   0 Z",
            draw: Draw::Stroke(2.6),
            paint: Paint::Flat(Tone::Dark),
        },
        Layer {
            path: "M 41.026 -11.966 C 38.537 -15.299 35.072 -17.773 31.111 -19.043 C 27.151 \
                   -20.314 22.893 -20.319 18.93 -19.056 C 14.966 -17.794 11.496 -15.327 9 -12 L 0 \
                   0 Z",
            draw: Draw::Fill(Rule::NonZero),
            paint: Paint::Flat(Tone::Accent),
        },
    ],
};
/// The form it takes while text is typed: a nib on the same spot.
pub const POINTER_WRITING: Icon = Icon {
    view: [-4.0, -20.0, 22.0, 24.0],
    layers: &[
        Layer {
            path: "M 0 0 L 2.6 -7.5 C 4.6 -12 8.4 -15 13.5 -16 C 13.2 -10.8 10.8 -6.4 6.6 -3.6 Z",
            draw: Draw::Stroke(4.4),
            paint: Paint::Flat(Tone::Light),
        },
        Layer {
            path: "M 0 0 L 2.6 -7.5 C 4.6 -12 8.4 -15 13.5 -16 C 13.2 -10.8 10.8 -6.4 6.6 -3.6 Z",
            draw: Draw::Stroke(2.6),
            paint: Paint::Flat(Tone::Dark),
        },
        Layer {
            path: "M 0 0 L 2.6 -7.5 C 4.6 -12 8.4 -15 13.5 -16 C 13.2 -10.8 10.8 -6.4 6.6 -3.6 Z",
            draw: Draw::Fill(Rule::NonZero),
            paint: Paint::Flat(Tone::Accent),
        },
    ],
};
/// The point of both view boxes that sits on the target.
pub const POINTER_HOT: [f64; 2] = [0.0, 0.0];
/// One form grows out of, or shrinks to, this share of its size on the way
/// to the other.
pub const WRITING_SMALLEST: f64 = 0.5;

/// How far the pointer reaches from the hot spot: up, and to its own side.
pub const POINTER_UP: f64 = 22.0;
pub const POINTER_ACROSS: f64 = 46.0;

// The name that travels with the pointer: a tag whose top left corner is this
// far from the hot spot. Near the right edge of the screen the pointer and
// its tag are mirrored, and near the top the pointer is upside down.
pub const LABEL_DX: f64 = 22.0;
pub const LABEL_DY: f64 = -4.0;
/// The same up or down when the tag has to be further away: the pointer lies
/// between it and the hot spot.
pub const LABEL_FAR: f64 = 24.0;
pub const LABEL_HEIGHT: f64 = 22.0;
pub const LABEL_TEXT: TextStyle = TextStyle {
    size: 12.0,
    weight: 600,
};
/// The widest line of text in the tag.
pub const LABEL_ROOM: f64 = 140.0;

// A click sends one ring outwards from the pointer.
pub const PULSE_START_RADIUS: f64 = 4.0;
pub const PULSE_END_RADIUS: f64 = 10.0;
pub const PULSE_WIDTH: f64 = 2.0;
/// The dark edge on both sides of the ring.
pub const PULSE_EDGE: f64 = 1.0;
/// From the first ring of a double click to the second.
pub const PULSE_APART_MS: f64 = 90.0;
/// How far the pointer dips when it clicks.
pub const PULSE_DIP: f64 = 1.5;

// A drag leaves a line: the accent colour inside a dark edge.
pub const TRAIL_WIDTH: f64 = 2.0;
pub const TRAIL_EDGE: f64 = 1.0;
/// It begins with a disc that has a hole in it.
pub const TRAIL_START: f64 = 4.0;
pub const TRAIL_HOLE: f64 = 1.5;

// A scroll shows a few chevrons beside the pointer, in the direction the
// content is asked to move.
pub const CHEVRON: Icon = Icon {
    // Pointing down; it is turned for the other directions.
    view: [0.0, 0.0, 16.0, 16.0],
    layers: &[
        Layer {
            path: "M 2 5 L 8 11 L 14 5",
            draw: Draw::Stroke(4.0),
            paint: Paint::Flat(Tone::Dark),
        },
        Layer {
            path: "M 2 5 L 8 11 L 14 5",
            draw: Draw::Stroke(2.0),
            paint: Paint::Flat(Tone::Given),
        },
    ],
};
pub const CHEVRONS: usize = 2;
pub const CHEVRON_SIZE: f64 = 16.0;
/// From one chevron to the next, and from the hot spot to the middle of the
/// first, whose near edge is then 12 away.
pub const CHEVRON_STEP: f64 = 8.0;
pub const CHEVRON_START: f64 = 16.0;
/// How far they travel.
pub const CHEVRON_TRAVEL: f64 = 6.0;

// --------------------------------------------------------------- the badge

// The mark, and one capsule under it with one line: who is acting, what the
// step does, the limit, and how to stop it.

/// From the top of the mark's box to the capsule. The lens lies over it.
pub const CAPSULE_TOP: f64 = 42.0;
pub const CAPSULE_HEIGHT: f64 = 36.0;
pub const CAPSULE_MAX_WIDTH: f64 = 560.0;
/// So that the light of the lens is on it, between its round corners.
pub const CAPSULE_LEAST: f64 = 100.0;
/// Free space kept at the sides of the work area.
pub const CAPSULE_MARGIN: f64 = 16.0;
/// Between the name and what happens, and from there to the limit.
pub const CAPSULE_WHO_GAP: f64 = 7.0;
pub const CAPSULE_NOTE_GAP: f64 = 10.0;
pub const CAPSULE_TEXT: TextStyle = TextStyle {
    size: 13.0,
    weight: 600,
};
pub const CAPSULE_QUIET: TextStyle = TextStyle {
    size: 13.0,
    weight: 400,
};
/// The most room for the parts that are meant to be short.
pub const CAPSULE_WHO_ROOM: f64 = 170.0;
pub const CAPSULE_NOTE_ROOM: f64 = 200.0;
/// What happens is not cut to less than this while something else can go.
pub const CAPSULE_TEXT_LEAST: f64 = 90.0;
/// A capsule that needs less room than the one before keeps the width of that
/// one while the difference is smaller than this. It takes any other width in
/// the same frame as its words.
pub const CAPSULE_SLACK: f64 = 24.0;

// The way to stop: a small flat cap at the right end of the capsule.
pub const STOP_HEIGHT: f64 = 22.0;
pub const STOP_RADIUS: f64 = 6.0;
pub const STOP_PAD: f64 = 8.0;
/// From it to the end of the capsule, and to what is before it.
pub const STOP_RIGHT: f64 = 7.0;
pub const STOP_BEFORE: f64 = 14.0;
/// The filled square that stands for "stop", and its corners.
pub const STOP_SIGN: f64 = 7.0;
pub const STOP_SIGN_RADIUS: f64 = 1.0;
/// From the sign or the word to the key.
pub const STOP_GAP: f64 = 6.0;
/// The word takes the place of the sign when a person looks for it: while
/// paused, and for the first while of a session.
pub const STOP_WORD: &str = "Stop";
pub const STOP_WORD_MS: f64 = 8000.0;
pub const STOP_WORD_TEXT: TextStyle = TextStyle {
    size: 12.0,
    weight: 600,
};
pub const STOP_KEY_TEXT: TextStyle = TextStyle {
    size: 12.0,
    weight: 500,
};

/// The ground of that cap and the colour of the key on it.
pub const fn stop_colors(theme: Theme) -> [Color; 2] {
    match theme {
        Theme::Dark => [Color::rgb(0x2C, 0x31, 0x39), Color::rgb(0xC3, 0xCA, 0xD4)],
        Theme::Light => [Color::rgb(0xED, 0xEF, 0xF2), Color::rgb(0x3F, 0x48, 0x53)],
    }
}

/// From the badge to the lower edge of the work area when it is down there
/// because the step is at its usual place.
pub const BADGE_BOTTOM: f64 = 12.0;
/// What is left of the mark and the capsule while the mouse is over them.
pub const BADGE_HOVER_OPACITY: f64 = 0.12;

// ------------------------------------------------------------- the outline

/// From the control's rectangle to the inner edge of the outline. The middle
/// of its line is then 4 away.
pub const OUTLINE_GAP: f64 = 2.0;
/// Something lower than this can be a row of a list, an entry of a menu or a
/// word in a text, with more text right around it. The middle of the line is
/// then on its own upper and lower edge, where there is the least text, and at
/// its sides the outline begins right at the edge.
pub const OUTLINE_ROW: f64 = 30.0;
/// Of the middle of the line.
pub const OUTLINE_RADIUS: f64 = 7.0;
/// The lines from the inside out: a dark edge, the line, a dark edge.
pub const OUTLINE_EDGE: f64 = 1.0;
pub const OUTLINE_LINE: f64 = 2.0;
pub const OUTLINE_EDGE_OPACITY: f32 = 0.9;
/// While a step runs the outline is open where the pointer comes in: from so
/// far before the upper right corner to so far below the middle of the right
/// side.
pub const OUTLINE_OPEN: [f64; 2] = [14.0, 5.0];
/// Refused: only the corners are left, so far up or down and across.
pub const OUTLINE_CORNER: [f64; 2] = [12.0, 16.0];
/// No change: dashes this long, and the gap between them.
pub const OUTLINE_DASH: f64 = 6.0;
pub const OUTLINE_DASH_GAP: f64 = 4.0;
/// Failed: a break in the middle of the upper side.
pub const OUTLINE_BREAK: f64 = 16.0;

/// The colours of a line, from its upper left end to its lower right one.
pub const AMBER: [Color; 2] = [Color::rgb(0xFF, 0xC4, 0x4D), Color::rgb(0xF0, 0x8C, 0x00)];
const WHITE: [Color; 2] = [Color::rgb(0xFF, 0xFF, 0xFF), Color::rgb(0xD5, 0xDA, 0xE1)];
const RED: [Color; 2] = [Color::rgb(0xFF, 0x8A, 0x66), Color::rgb(0xE8, 0x48, 0x2A)];

/// Those of an outline. `None` is a step that is running.
pub const fn outline_colors(end: Option<Outcome>) -> [Color; 2] {
    match end {
        None | Some(Outcome::Confirmed) => AMBER,
        Some(Outcome::NoChange | Outcome::Unverified) => WHITE,
        Some(Outcome::Refused | Outcome::Failed) => RED,
    }
}

// How a step ended: a sign on the lower right corner of the outline. It has no
// words, those are in the capsule.
/// It is a sprite of this size.
pub const OUTCOME_MARK: f64 = 20.0;
/// The least width and height of a control that has a sign. In something
/// smaller, such as a link, a word or a tight row, text can reach into the
/// corner, and the sign would cover the end of it.
pub const OUTCOME_LEAST: [f64; 2] = [24.0, 23.0];
/// Drawn flat it is a disc and a shape on it.
pub const OUTCOME_DISC: f64 = 16.0;
pub const OUTCOME_ICON: f64 = 10.0;
/// The edge around that disc.
pub const OUTCOME_EDGE: f64 = 1.0;

/// The word in the name of a result's sprite.
pub const fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Confirmed => "result-confirmed",
        Outcome::NoChange => "result-nochange",
        Outcome::Unverified => "result-unverified",
        Outcome::Refused => "result-refused",
        Outcome::Failed => "result-failed",
    }
}

// ---------------------------------------------------------------- captions

/// Free space kept to the badge.
pub const CAPTION_MARGIN: f64 = 8.0;

/// From the top of the mark's box to the key caps, which are centred under
/// the capsule.
pub const KEY_TOP: f64 = 104.0;
pub const KEY_HEIGHT: f64 = 34.0;
pub const KEY_LEAST: f64 = 34.0;
pub const KEY_GAP: f64 = 4.0;
pub const KEY_TEXT: TextStyle = TextStyle {
    size: 13.0,
    weight: 600,
};

// ----------------------------------------------------- the pilot's pill, bar

// The pill: a dark translucent capsule, one state dot and one line of text.
pub const PILL_BODY: Color = Color::rgba(0x14, 0x17, 0x1D, 0xE6);
pub const PILL_EDGE: Color = Color::rgba(0xFF, 0xFF, 0xFF, 0x26);
pub const PILL_HEIGHT: f64 = 32.0;
pub const PILL_PAD_LEFT: f64 = 12.0;
pub const PILL_PAD_RIGHT: f64 = 14.0;
pub const PILL_DOT: f64 = 8.0;
pub const PILL_GAP: f64 = 8.0;
pub const PILL_EDGE_WIDTH: f64 = 1.0;
pub const PILL_TEXT: TextStyle = TextStyle {
    size: 13.0,
    weight: 400,
};
pub const PILL_MAX_WIDTH: f64 = 420.0;
/// Free space kept between the pill and the edges of the work area.
pub const PILL_MARGIN: f64 = 16.0;

// The bar: an opaque strip in the pill's colours, just above the pill.
pub const BAR_WIDTH: f64 = 520.0;
pub const BAR_HEIGHT: f64 = 44.0;
pub const BAR_PAD: f64 = 14.0;
pub const BAR_GAP: f64 = 10.0;
pub const BAR_TEXT: TextStyle = TextStyle {
    size: 15.0,
    weight: 400,
};

// ------------------------------------------------------------------ motion

/// For what comes in.
pub const ENTER: Ease = Ease::new(0.2, 0.8, 0.2, 1.0);

/// The longest a glide takes at the normal pace, however far it goes.
pub const GLIDE_MAX_MS: f64 = 300.0;
/// The shortest glide, so a small hop is still seen as a move.
pub const GLIDE_MIN_MS: f64 = 120.0;
/// What each dp of distance adds to the shortest glide.
pub const GLIDE_MS_PER_DP: f64 = 0.12;
pub const GLIDE_EASE: Ease = Ease::new(0.3, 0.0, 0.1, 1.0);

// A drag is slower than a glide, so that the line can be followed.
pub const DRAG_MIN_MS: f64 = 160.0;
pub const DRAG_MAX_MS: f64 = 420.0;
pub const DRAG_MS_PER_DP: f64 = 0.35;
pub const DRAG_EASE: Ease = Ease::new(0.45, 0.0, 0.25, 1.0);
/// How long the line of a drag stays once the pointer is there, and how long
/// it then takes to go.
pub const TRAIL_HOLD_MS: f64 = 250.0;
pub const TRAIL_FADE_MS: f64 = 350.0;

/// How long each thing takes to come, and all of them to go.
pub const LEAVE_MS: f64 = 160.0;
pub const BADGE_ENTER_MS: f64 = 180.0;
pub const POINTER_ENTER_MS: f64 = 100.0;
pub const OUTLINE_ENTER_MS: f64 = 100.0;
pub const OUTCOME_ENTER_MS: f64 = 100.0;
pub const KEYS_ENTER_MS: f64 = 60.0;
/// The badge slides so far down as it comes, and grows from this share of its
/// size.
pub const BADGE_SLIDE: f64 = 8.0;
pub const BADGE_SMALLEST: f64 = 0.92;
/// While something acts the mark goes through its pictures in this order.
/// Each takes so long to become the next.
pub const ALIVE_ORDER: [usize; 4] = [0, 1, 2, 1];
pub const ALIVE_STEP_MS: f64 = 900.0;
/// How often it is drawn: about 14 times a second.
pub const ALIVE_FRAME_MS: f64 = 70.0;
/// How long the pointer takes to its writing form and back.
pub const WRITING_MS: f64 = 140.0;
/// How long the ring of a click runs.
pub const PULSE_MS: f64 = 200.0;
/// How long the chevrons of a scroll run.
pub const SCROLL_MS: f64 = 240.0;
/// How long the outline of a confirmed step takes to close.
pub const OUTLINE_CLOSE_MS: f64 = 120.0;
/// How long key caps stay once they are there.
pub const KEYS_HOLD_MS: f64 = 700.0;
/// How long the pointer stays at a place, from its arrival or its click, and
/// from the end of the step when that is sooner. It then fades: a person wants
/// to see what the step did.
pub const POINTER_STAY_MS: f64 = 400.0;
pub const POINTER_AFTER_MS: f64 = 150.0;
/// How long the pointer takes back to the mark when the person takes over.
pub const HAND_BACK_MS: f64 = 240.0;

/// How long the sign for a step's end stays before the outline goes.
pub const fn outcome_hold_ms(outcome: Outcome) -> f64 {
    match outcome {
        Outcome::Refused | Outcome::Failed => 1400.0,
        _ => 700.0,
    }
}

// ---------------------------------------------- shapes for how a step ended

/// One layer in the caller's colour.
macro_rules! drawn {
    ($($draw:expr => $path:literal),+ $(,)?) => {
        Icon {
            view: [0.0, 0.0, 16.0, 16.0],
            layers: &[$(Layer {
                path: $path,
                draw: $draw,
                paint: Paint::Flat(Tone::Given),
            }),+],
        }
    };
}

const LINE: Draw = Draw::Stroke(2.4);

/// The shape for how a step ended. Each can be told apart without colour.
pub const fn outcome_icon(outcome: Outcome) -> &'static Icon {
    match outcome {
        // A tick.
        Outcome::Confirmed => {
            const ICON: Icon = drawn!(LINE => "M 2.8 8.6 L 6.4 12.2 L 13.2 4.4");
            &ICON
        }
        // Two bars: all is as it was.
        Outcome::NoChange => {
            const ICON: Icon = drawn!(LINE => "M 3 5.2 L 13 5.2 M 3 10.8 L 13 10.8");
            &ICON
        }
        // A ring.
        Outcome::Unverified => {
            const ICON: Icon = drawn!(LINE =>
                "M 13 8 C 13 10.7614 10.7614 13 8 13 C 5.2386 13 3 10.7614 3 8 \
                 C 3 5.2386 5.2386 3 8 3 C 10.7614 3 13 5.2386 13 8 Z");
            &ICON
        }
        // One stroke of the cross.
        Outcome::Refused => {
            const ICON: Icon = drawn!(LINE => "M 12.4 3.6 L 3.6 12.4");
            &ICON
        }
        // A cross.
        Outcome::Failed => {
            const ICON: Icon = drawn!(LINE => "M 3.8 3.8 L 12.2 12.2 M 12.2 3.8 L 3.8 12.2");
            &ICON
        }
    }
}

/// Every icon with a name, for the tests that check the path data.
#[cfg(test)]
pub fn icons() -> Vec<(String, &'static Icon)> {
    let mut all = vec![
        ("the pointer".to_string(), &POINTER),
        ("the writing form".to_string(), &POINTER_WRITING),
        ("the chevron".to_string(), &CHEVRON),
    ];
    all.extend(STATES.map(|state| (format!("{state:?}"), mark_icon(state))));
    all.extend(OUTCOMES.map(|outcome| (format!("{outcome:?}"), outcome_icon(outcome))));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_has_its_own_colour() {
        for (i, a) in STATES.iter().enumerate() {
            for b in &STATES[i + 1..] {
                assert_ne!(state_color(*a), state_color(*b), "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn high_contrast_uses_the_systems_colours_only() {
        let system = SystemColors {
            window: Color::rgb(0, 0, 0),
            window_text: Color::rgb(255, 255, 0),
            highlight: Color::rgb(0, 255, 255),
        };
        let palette = Palette::high_contrast(system);
        for state in STATES {
            assert_eq!(palette.state(state), system.window_text);
        }
        for outcome in OUTCOMES {
            assert_eq!(palette.outcome(outcome), system.window_text);
        }
        let own = Tone::Fixed(Color::rgb(1, 2, 3));
        assert_eq!(palette.tone(own, system.window), system.highlight);
        assert_eq!(palette.body.a, 255, "nothing shows through behind text");
    }
}
