//! Every picture the overlay can show, for the gallery example: no window and
//! no input. This is for looking at the drawing, not an interface to build on.

pub mod steps;

use crate::layout::{self, dp, Rect};
use crate::pack::{self, Pack};
use crate::sprite::{self, Ink, Side, Sprite};
use crate::style::{self, Palette, SystemColors, Theme};
use crate::win::text::Fonts;
use crate::{paint::Color, Badge, Outcome, State};

/// Which look the pictures have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Dark panels, as with the dark theme for apps.
    Dark,
    Light,
    /// An example of a high-contrast theme.
    Contrast,
}

impl Look {
    fn palette(self) -> Palette {
        match self {
            Look::Contrast => Palette::high_contrast(SystemColors {
                window: Color::rgb(0, 0, 0),
                window_text: Color::rgb(255, 255, 255),
                highlight: Color::rgb(0x1A, 0xEB, 0xFF),
            }),
            _ => Palette::STANDARD,
        }
    }

    fn theme(self) -> Theme {
        match self {
            Look::Light => Theme::Light,
            _ => Theme::Dark,
        }
    }
}

/// A picture with premultiplied `0xAARRGGBB` pixels, and where it goes.
#[derive(Clone, Debug)]
pub struct Picture {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

fn picture(sprite: Sprite) -> Picture {
    placed(sprite, 0, 0)
}

fn placed(sprite: Sprite, x: i32, y: i32) -> Picture {
    Picture {
        x,
        y,
        w: sprite.w,
        h: sprite.h,
        px: sprite.px,
    }
}

const KEY: &str = "Stop: Ctrl+Alt+Shift+X";

fn says(state: State, who: &str, text: &str, note: &str) -> Badge {
    Badge {
        state,
        who: who.into(),
        text: text.into(),
        note: note.into(),
        stop_hint: KEY.into(),
    }
}

/// The badge in each state.
fn states() -> Vec<Badge> {
    vec![
        says(State::Acting, "claude", "Typing in File name", ""),
        says(State::Waiting, "claude", "Waiting for Save As", ""),
        says(
            State::Paused,
            "claude",
            "Paused: you are using the mouse",
            "",
        ),
        says(State::Stopped, "claude", "Stopped", ""),
        says(State::Error, "claude", "Failed: Save is not there", ""),
        says(State::Idle, "claude", "Idle", ""),
        says(
            State::Refused,
            "codex",
            "Refused: outside the app limit",
            "",
        ),
    ]
}

/// The badge with a limit, with less, with nothing and with too much to say.
fn badges() -> Vec<Badge> {
    let mut all = states();
    let long = "Opening a document with a very long name that cannot fit on one line of the badge";
    let paused = "Paused: you are using the mouse or keyboard";
    all.extend([
        says(State::Acting, "codex", "Clicking Save", "Chrome only"),
        says(State::Paused, "claude", paused, "Chrome only"),
        says(
            State::Acting,
            "claude",
            "Pressing Ctrl+S",
            "Chrome and Notepad only",
        ),
        says(State::Acting, "claude", long, "Chrome only"),
        Badge {
            stop_hint: "Stop: tray icon".into(),
            ..says(State::Acting, "claude", "Clicking Save", "")
        },
        Badge {
            state: State::Acting,
            ..Badge::default()
        },
    ]);
    all
}

/// The capsule and the mark of a badge at a place, back to front.
fn badge(says: &Badge, new: bool, at: (i32, i32), room: i32, ink: &Ink<'_>) -> [Picture; 2] {
    let says = sprite::says(says, new);
    let capsule = sprite::capsule(&says, dp(style::CAPSULE_LEAST, ink.dpi), room, ink);
    let place = layout::capsule_rect(at, capsule.body.w, ink.dpi);
    let mark = &sprite::mark(says.state, ink)[0];
    [
        placed_at(&capsule, capsule.at_body(place.x, place.y)),
        placed_at(mark, mark.at_point(at.0, at.1)),
    ]
}

/// Pictures as one.
fn together(all: &[Picture]) -> Picture {
    let area = |p: &Picture| Rect::new(p.x, p.y, p.w, p.h);
    let whole = all
        .iter()
        .fold(Rect::default(), |whole, p| whole.union(&area(p)));
    let mut px = vec![0; (whole.w * whole.h) as usize];
    if let Some(mut canvas) = crate::paint::Canvas::new(&mut px, whole.w, whole.h) {
        for one in all {
            canvas.image(area(one).moved(-whole.x, -whole.y), &one.px, 255);
        }
    }
    Picture {
        x: 0,
        y: 0,
        w: whole.w,
        h: whole.h,
        px,
    }
}

/// All pictures at a DPI, in groups by element.
pub fn pictures(dpi: u32, high_contrast: bool) -> Vec<(&'static str, Vec<Picture>)> {
    pictures_in(
        dpi,
        if high_contrast {
            Look::Contrast
        } else {
            Look::Dark
        },
    )
}

/// The same in a look.
pub fn pictures_in(dpi: u32, look: Look) -> Vec<(&'static str, Vec<Picture>)> {
    let (fonts, pack, palette) = (Fonts::default(), Pack::default(), look.palette());
    let ink = Ink {
        dpi,
        palette: &palette,
        text: &fonts,
        theme: look.theme(),
        pack: Some(&pack),
    };
    let room = layout::badge_room(dp(1920.0, dpi), dpi);
    let mut badge_all: Vec<Picture> = badges()
        .iter()
        .map(|says| together(&badge(says, false, (0, 0), room, &ink)))
        .collect();
    let acting = &badges()[7];
    badge_all.push(together(&badge(acting, true, (0, 0), room, &ink)));
    badge_all.push(together(&badge(
        acting,
        false,
        (0, 0),
        dp(330.0, dpi),
        &ink,
    )));

    // Each state, the pictures of the loop with a mix of two, and a change
    // of state half way.
    let mut marks: Vec<Picture> = style::STATES
        .into_iter()
        .map(|state| picture((*sprite::mark(state, &ink)[0]).clone()))
        .collect();
    let round = sprite::mark(State::Acting, &ink);
    for (i, frame) in round.iter().enumerate() {
        marks.push(picture((**frame).clone()));
        let next = &round[(i + 1) % round.len()];
        marks.push(picture(pack::mixed(frame, next, 0.5)));
    }
    let paused = &sprite::mark(State::Paused, &ink)[0];
    marks.push(picture(pack::mixed(&round[0], paused, 0.5)));

    let sides = [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (false, false, true),
        (true, false, true),
    ];
    let mut pointer = vec![picture(sprite::pointer(
        "",
        Side::default(),
        0.0,
        0.0,
        &ink,
    ))];
    for (left, down, above) in sides {
        let side = Side { left, down, above };
        for (writing, named) in [(0.0, 1.0), (0.0, 0.5), (1.0, 0.0)] {
            let shape = sprite::pointer("claude", side, writing, named, &ink);
            pointer.push(picture(shape));
        }
    }
    for writing in [0.25, 0.5, 0.75] {
        let side = Side::default();
        pointer.push(picture(sprite::pointer("claude", side, writing, 1.0, &ink)));
    }

    let frames = [0.0, 0.2, 0.4, 0.6, 0.8];
    let bare = sprite::pointer("", Side::default(), 0.0, 0.0, &ink);
    let mut pulse = Vec::new();
    for progress in frames {
        for right in [false, true] {
            let ring = sprite::faded(&sprite::pulse(progress, right, &ink), 1.0 - progress);
            pulse.push(joined(ring, &bare));
        }
    }

    let mut scroll = Vec::new();
    for turns in 0..4 {
        scroll.push(picture(sprite::scroll(turns, 0.0, true, &ink)));
    }
    for progress in frames {
        scroll.push(picture(sprite::scroll(0, progress, false, &ink)));
    }

    let (from, to) = ((20.0, 30.0), (dp(220.0, dpi) as f64, dp(90.0, dpi) as f64));
    let area = Rect::new(0, 0, dp(280.0, dpi), dp(110.0, dpi));
    let mut drag = Vec::new();
    for share in [0.4, 1.0] {
        let head = (
            from.0 + (to.0 - from.0) * share,
            from.1 + (to.1 - from.1) * share,
        );
        let mut line = sprite::trail(area, from, head, to, &ink);
        line.hot = (head.0.round() as i32, head.1.round() as i32);
        drag.push(joined(line, &bare));
    }

    let control = Rect::new(dp(16.0, dpi), dp(14.0, dpi), dp(130.0, dpi), dp(34.0, dpi));
    let screen = Rect::new(0, 0, dp(170.0, dpi), dp(100.0, dpi));
    let mut outline = Vec::new();
    for end in [None].into_iter().chain(style::OUTCOMES.map(Some)) {
        outline.push(together(&around(control, end, 1.0, screen, &ink)));
    }
    for closed in [0.25, 0.5, 0.75] {
        let end = Some(Outcome::Confirmed);
        outline.push(together(&around(control, end, closed, screen, &ink)));
    }

    let chords = [
        "ctrl+s",
        "ctrl+shift+esc",
        "alt+f4",
        "enter",
        "tab",
        "ctrl+page up",
        "left",
        "win+up",
        "ctrl++",
    ];
    let keys = chords
        .iter()
        .map(|chord| picture(sprite::keys(&layout::key_names(chord), &ink)))
        .collect();

    let mut tray = Vec::new();
    for side in [16, 20, 24, 28, 32, 48] {
        for state in style::STATES {
            let theme = look.theme();
            tray.push(picture(sprite::tray(state, side, &palette, theme)));
        }
    }
    let pill = style::STATES
        .into_iter()
        .map(|state| picture(sprite::pill(state, state.label(), room, &ink)))
        .collect();
    vec![
        ("badge", badge_all),
        ("mark", marks),
        ("pointer", pointer),
        ("click", pulse),
        ("scroll", scroll),
        ("drag", drag),
        ("outline", outline),
        ("keys", keys),
        ("tray", tray),
        ("pill", pill),
    ]
}

/// The outline around a control and, once the step has ended, its sign.
fn around(
    control: Rect,
    end: Option<Outcome>,
    closed: f64,
    screen: Rect,
    ink: &Ink<'_>,
) -> Vec<Picture> {
    let Some(rect) = layout::outline_rect(control, screen, ink.dpi) else {
        return Vec::new();
    };
    let piece = rect.grown(layout::outline_reach(ink.dpi));
    let line = sprite::outline(piece, rect, end, closed, ink);
    let mut all = vec![placed_at(&line, piece)];
    if let Some(end) = end.filter(|_| layout::has_sign(control, ink.dpi)) {
        let sign = sprite::sign(end, ink);
        let at = layout::sign_rect(control, (sign.body.w, sign.body.h), screen, ink.dpi);
        all.push(placed_at(&sign, sign.at_body(at.x, at.y)));
    }
    all
}

/// A plain control of another program, for the overlay to be around.
fn control(area: Rect, label: &str, ink: &Ink<'_>) -> Picture {
    let light = ink.theme == Theme::Light;
    let grey = |dark: u8, bright: u8| {
        let v = if light { bright } else { dark };
        Color::rgb(v, v, v.saturating_add(6))
    };
    let mut px = vec![0; (area.w * area.h) as usize];
    if let Some(mut canvas) = crate::paint::Canvas::new(&mut px, area.w, area.h) {
        let all = Rect::new(0, 0, area.w, area.h);
        canvas.round_rect(all, layout::dpf(5.0, ink.dpi), grey(0x3A, 0xD0));
        canvas.round_rect(
            all.grown(-dp(1.0, ink.dpi)),
            layout::dpf(4.0, ink.dpi),
            grey(0x2A, 0xF8),
        );
        let text = style::TextStyle {
            size: 13.0,
            weight: 400,
        };
        if let Some(mask) = sprite::Typesetter::mask(ink.text, label, text, ink.dpi) {
            let at = Rect::new((area.w - mask.w) / 2, (area.h - mask.h) / 2, mask.w, mask.h);
            canvas.mask(at, &mask.coverage, grey(0xE4, 0x20));
        }
    }
    Picture {
        x: area.x,
        y: area.y,
        w: area.w,
        h: area.h,
        px,
    }
}

/// The badge in each state, one under the other, in an area 450 by 702 dp.
pub fn all_states(dpi: u32, look: Look) -> Vec<Picture> {
    let (fonts, pack, palette) = (Fonts::default(), Pack::default(), look.palette());
    let ink = Ink {
        dpi,
        palette: &palette,
        text: &fonts,
        theme: look.theme(),
        pack: Some(&pack),
    };
    let mut all = Vec::new();
    for (i, says) in states().iter().enumerate() {
        let at = (dp(225.0, dpi), dp(8.0 + 98.0 * i as f64, dpi));
        all.extend(badge(says, false, at, dp(560.0, dpi), &ink));
    }
    all
}

/// Everything at once around the controls of a window, in an area 900 by 540
/// dp: a step on a control, writing in a field, each result and keys. With `low` a step is
/// at the top, so the badge is at the bottom.
pub fn all_elements(dpi: u32, look: Look, low: bool) -> Vec<Picture> {
    let (fonts, pack, palette) = (Fonts::default(), Pack::default(), look.palette());
    let ink = Ink {
        dpi,
        palette: &palette,
        text: &fonts,
        theme: look.theme(),
        pack: Some(&pack),
    };
    let d = |v: f64| dp(v, dpi);
    let rect = |x: f64, y: f64, w: f64, h: f64| Rect::new(d(x), d(y), d(w), d(h));
    let screen = rect(0.0, 0.0, 900.0, 540.0);
    let (who, side) = ("codex", Side::default());
    let mut all = Vec::new();

    let step = if low {
        rect(420.0, 20.0, 130.0, 34.0)
    } else {
        rect(480.0, 242.0, 130.0, 34.0)
    };
    all.push(control(step, "Save", &ink));
    all.extend(around(step, None, 0.0, screen, &ink));
    let inside = d(8.0);
    let tip = (step.right() - inside, step.y + step.h / 2);
    let shape = sprite::pointer(who, side, 0.0, 1.0, &ink);
    all.push(placed_at(&shape, shape.at_point(tip.0, tip.1)));

    let field = rect(72.0, 242.0, 330.0, 34.0);
    all.push(control(field, "", &ink));
    all.extend(around(field, None, 0.0, screen, &ink));
    if let Some(outline) = layout::outline_rect(field, screen, dpi) {
        let (x, y) = layout::writing_place(outline, dpi);
        let shape = sprite::pointer(who, side, 1.0, 0.0, &ink);
        all.push(placed_at(&shape, shape.at_point(x, y)));
    }
    let ends = [
        (716.0, 242.0, 112.0, Outcome::Unverified, "Report"),
        (72.0, 356.0, 178.0, Outcome::Confirmed, "notes.md"),
        (308.0, 356.0, 112.0, Outcome::NoChange, "Refresh"),
        (480.0, 356.0, 130.0, Outcome::Refused, "Delete"),
        (698.0, 356.0, 130.0, Outcome::Failed, "Upload"),
    ];
    for (x, y, w, end, label) in ends {
        let area = rect(x, y, w, 34.0);
        all.push(control(area, label, &ink));
        all.extend(around(area, Some(end), 1.0, screen, &ink));
    }
    let mut x = 190.0;
    for state in style::STATES {
        for side in [d(16.0), d(24.0)] {
            let icon = sprite::tray(state, side, &palette, look.theme());
            all.push(placed(icon, d(x), d(470.0) - side / 2));
            x += 30.0;
        }
        x += 14.0;
    }

    let at = layout::badge_at(screen, low, dpi);
    let keys = sprite::keys(&layout::key_names("ctrl+s"), &ink);
    let size = (keys.body.w, keys.body.h);
    let place = layout::keys_rect(at, low, size, dpi);
    all.push(placed_at(&keys, keys.at_body(place.x, place.y)));
    let says = says(State::Acting, who, "Clicking Save", "Chrome only");
    all.extend(badge(
        &says,
        false,
        at,
        layout::badge_room(screen.w, dpi),
        &ink,
    ));
    all
}

fn placed_at(sprite: &Sprite, area: Rect) -> Picture {
    placed(sprite.clone(), area.x, area.y)
}

/// One picture on another, their hot pixels in one place.
fn joined(back: Sprite, front: &Sprite) -> Picture {
    let (under, over) = (back.at_point(0, 0), front.at_point(0, 0));
    let all = under.union(&over);
    let mut px = vec![0; (all.w * all.h) as usize];
    if let Some(mut canvas) = crate::paint::Canvas::new(&mut px, all.w, all.h) {
        canvas.image(under.moved(-all.x, -all.y), &back.px, 255);
        canvas.image(over.moved(-all.x, -all.y), &front.px, 255);
    }
    Picture {
        x: 0,
        y: 0,
        w: all.w,
        h: all.h,
        px,
    }
}
