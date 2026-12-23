//! Steps on a busy window, at the moments that matter: while the step runs,
//! when its result is known, and one and three seconds later. The window is
//! drawn here, with the sizes of real ones; what lies over it is what the
//! overlay's thread shows when it gets the calls that the host makes.

use std::cell::RefCell;

use super::{dp, layout, placed, style, Color, Fonts, Ink, Look, Outcome, Picture, Rect, Theme};
use crate::layout::Monitor;
use crate::paint::Canvas;
use crate::sprite::{Sprite, Typesetter};
use crate::win::rehearsal::Rehearsal;
use crate::{Badge, Command, Result, State};

/// The screen that a step is on, in dp.
pub const SCREEN: (f64, f64) = (560.0, 440.0);
/// The host says how a good step ended so long after its end, unless another
/// step has begun by then.
const GRACE_MS: i32 = 150;
/// The host waits so long for a step after the pointer has landed.
const WORK_MS: i32 = 120;
/// From the end of the last step until the host takes everything away.
const QUIET_MS: i32 = 2500;
/// How often it is looked at.
const FRAME_MS: usize = 20;

/// What the window shows of itself.
#[derive(Clone, Copy, PartialEq)]
struct Content {
    count: bool,
    saved: &'static str,
    field: &'static str,
    checked: bool,
    row: Option<usize>,
    display: &'static str,
    amount: &'static str,
}

const BEFORE: Content = Content {
    count: false,
    saved: "Not saved",
    field: "draft",
    checked: false,
    row: Some(0),
    display: "0",
    amount: "1,204",
};

/// Which window of another program a step is done in.
#[derive(Clone, Copy, PartialEq)]
enum View {
    Form,
    Keys,
    /// Things with text right at their edges: rows with letters that reach
    /// down, numbers at the right end, and a link.
    Files,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Real input at the middle of the control.
    Click,
    /// Something done to the control without the mouse.
    Act,
    Write,
}

/// A step: what is done to which rectangle, and what is said of it.
struct Step {
    kind: Kind,
    on: [f64; 4],
    says: &'static str,
    ends: &'static str,
    outcome: Outcome,
    after: Content,
}

const ADD: [f64; 4] = [48.0, 140.0, 100.0, 28.0];
const SAVE: [f64; 4] = [48.0, 176.0, 100.0, 28.0];
const CANCEL: [f64; 4] = [156.0, 176.0, 100.0, 28.0];
const FIELD: [f64; 4] = [100.0, 214.0, 240.0, 24.0];
const SET: [f64; 4] = [348.0, 212.0, 60.0, 28.0];
const CHECK: [f64; 4] = [48.0, 250.0, 160.0, 24.0];
const EXTRA: [f64; 4] = [48.0, 282.0, 100.0, 28.0];
const LIST: [f64; 4] = [270.0, 256.0, 237.0, 17.0];
const ROWS: [&str; 7] = [
    "Alpha",
    "Beta",
    "Gamma",
    "Delta",
    "Epsilon",
    "Zeta",
    "Eta, the longest of the names in the list",
];
const KEYS: [&str; 16] = [
    "7", "8", "9", "\u{00D7}", "4", "5", "6", "-", "1", "2", "3", "+", "\u{00B1}", "0", ".", "=",
];

/// The rows of a file list, higher than those of the plain one.
const FILES: [f64; 4] = [48.0, 140.0, 260.0, 24.0];
const NAMES: [&str; 5] = [
    "Invoices",
    "Budget page.pdf",
    "notes.txt",
    "Gallery.jpg",
    "projects.py",
];
/// Low rows with a number at the right end.
const SUMS: [f64; 4] = [330.0, 140.0, 180.0, 20.0];
const PARTS: [&str; 3] = ["Paid", "Total", "Pages"];
const AMOUNT: [f64; 4] = [390.0, 226.0, 120.0, 22.0];
/// A field that is just high enough for a sign, with its text at the right end.
const SHORTCUT: [f64; 4] = [390.0, 260.0, 120.0, 24.0];
const CHORD: &str = "Ctrl+Shift+Q";
/// As wide and as high as its text.
const LINK: [f64; 4] = [48.0, 290.0, 58.0, 16.0];
const LINK_TEXT: &str = "Hello page";
/// The same inside a line of text.
const TERMS: [f64; 4] = [89.0, 346.0, 66.0, 16.0];
const TERMS_TEXT: [&str; 3] = ["see the ", "terms of use", " and more"];

fn key(i: usize) -> [f64; 4] {
    let (x, y) = ((i % 4) as f64, (i / 4) as f64);
    [140.0 + 71.0 * x, 176.0 + 51.0 * y, 68.0, 48.0]
}

/// A row of the list that has this first row.
fn row([x, y, w, h]: [f64; 4], i: usize) -> [f64; 4] {
    [x, y + h * i as f64, w, h]
}

fn scenes() -> Vec<(&'static str, View, Vec<Step>)> {
    let step = |kind, on, says, ends, after| Step {
        kind,
        on,
        says,
        ends,
        outcome: Outcome::Confirmed,
        after,
    };
    let count = Content {
        count: true,
        ..BEFORE
    };
    let saved = Content {
        saved: "Saved",
        ..BEFORE
    };
    let checked = Content {
        checked: true,
        ..BEFORE
    };
    let written = Content {
        field: "notes.md",
        ..BEFORE
    };
    let chosen = Content {
        row: Some(2),
        ..BEFORE
    };
    let shows = |display| Content { display, ..BEFORE };
    let read = "Confirmed: \"Name\" is \"notes.md\"";
    let keys = [(8, "1", "1"), (9, "2", "12"), (10, "3", "123")];
    let saying = [
        ("Clicking \"1\"", "Confirmed: clicked \"1\""),
        ("Clicking \"2\"", "Confirmed: clicked \"2\""),
        ("Clicking \"3\"", "Confirmed: clicked \"3\""),
    ];
    vec![
        (
            "press",
            View::Form,
            vec![step(
                Kind::Act,
                ADD,
                "Pressing \"Add\"",
                "Confirmed: pressed \"Add\"",
                count,
            )],
        ),
        (
            "click",
            View::Form,
            vec![step(
                Kind::Click,
                SAVE,
                "Clicking \"Save\"",
                "Confirmed: clicked \"Save\"",
                saved,
            )],
        ),
        (
            "toggle",
            View::Form,
            vec![step(
                Kind::Act,
                CHECK,
                "Switching \"Show extras\"",
                "Confirmed: switched \"Show extras\"",
                checked,
            )],
        ),
        (
            "set",
            View::Form,
            vec![step(Kind::Write, FIELD, "Setting \"Name\"", read, written)],
        ),
        (
            "type",
            View::Form,
            vec![step(
                Kind::Write,
                FIELD,
                "Typing in \"Name\"",
                read,
                written,
            )],
        ),
        (
            "row",
            View::Form,
            vec![step(
                Kind::Act,
                row(LIST, 2),
                "Selecting \"Gamma\"",
                "Confirmed: selected \"Gamma\"",
                chosen,
            )],
        ),
        (
            "keys",
            View::Keys,
            (0..3)
                .map(|i| {
                    step(
                        Kind::Click,
                        key(keys[i].0),
                        saying[i].0,
                        saying[i].1,
                        shows(keys[i].2),
                    )
                })
                .collect(),
        ),
        (
            "refused",
            View::Form,
            vec![Step {
                outcome: Outcome::Refused,
                ..step(
                    Kind::Click,
                    SAVE,
                    "Clicking \"Save\"",
                    "Refused: outside the app limit",
                    BEFORE,
                )
            }],
        ),
        (
            "failed",
            View::Form,
            vec![Step {
                outcome: Outcome::Failed,
                ..step(
                    Kind::Click,
                    SAVE,
                    "Clicking \"Save\"",
                    "Failed: \"Save\" is not there",
                    BEFORE,
                )
            }],
        ),
        (
            "file",
            View::Files,
            vec![Step {
                outcome: Outcome::Failed,
                ..step(
                    Kind::Act,
                    row(FILES, 2),
                    "Selecting \"notes.txt\"",
                    "Failed: \"notes.txt\" is not there",
                    BEFORE,
                )
            }],
        ),
        (
            "sum",
            View::Files,
            vec![step(
                Kind::Act,
                row(SUMS, 1),
                "Selecting \"Total\"",
                "Confirmed: selected \"Total\"",
                BEFORE,
            )],
        ),
        (
            "amount",
            View::Files,
            vec![step(
                Kind::Write,
                AMOUNT,
                "Setting \"Amount\"",
                "Confirmed: \"Amount\" is \"9,317\"",
                Content {
                    amount: "9,317",
                    ..BEFORE
                },
            )],
        ),
        (
            "link",
            View::Files,
            vec![step(
                Kind::Click,
                LINK,
                "Clicking \"Hello page\"",
                "Confirmed: clicked \"Hello page\"",
                BEFORE,
            )],
        ),
        (
            "terms",
            View::Files,
            vec![step(
                Kind::Click,
                TERMS,
                "Clicking \"terms of use\"",
                "Confirmed: clicked \"terms of use\"",
                BEFORE,
            )],
        ),
        (
            "shortcut",
            View::Files,
            vec![step(
                Kind::Write,
                SHORTCUT,
                "Setting \"Shortcut\"",
                "Confirmed: \"Shortcut\" is \"Ctrl+Shift+Q\"",
                BEFORE,
            )],
        ),
    ]
}

/// One step at a moment: what the moment is, and the pictures back to front.
pub type Moment = (String, Vec<Picture>);

/// Every step at its four moments, by name.
pub fn steps(dpi: u32, look: Look) -> Result<Vec<(&'static str, Vec<Moment>)>> {
    let scenes = scenes().into_iter();
    scenes
        .map(|(name, view, steps)| Ok((name, moments(dpi, look, view, &steps)?)))
        .collect()
}

/// When a picture is looked at, in ms.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    /// After the pointer has landed for the step of this number.
    Runs(usize, i32),
    /// After the result of it.
    Ended(usize, i32),
}

fn moments(dpi: u32, look: Look, view: View, steps: &[Step]) -> Result<Vec<Moment>> {
    let last = steps.len() - 1;
    let mut all = Vec::new();
    play(dpi, look, steps, |stage, content, when| {
        let label = match when {
            When::Runs(0, 60) => format!("while it runs: {}", steps[0].says),
            When::Ended(i, 40) if i > 0 || last == 0 => "40 ms after the result".into(),
            When::Ended(_, 1000) => "1 second after the result".into(),
            When::Ended(_, 3000) if last == 0 => "3 seconds after the result".into(),
            _ => return,
        };
        let mut pictures = vec![window(dpi, look, view, content).0];
        let seen = stage.seen().into_iter();
        pictures.extend(seen.map(|(_, area, sprite)| placed(sprite, area.x, area.y)));
        all.push((label, pictures));
    })?;
    Ok(all)
}

/// Make the calls of the host for these steps, and look at each frame.
fn play(
    dpi: u32,
    look: Look,
    steps: &[Step],
    mut look_at: impl FnMut(&Rehearsal, Content, When),
) -> Result<()> {
    let palette = look.palette();
    let screen = Rect::new(0, 0, dp(SCREEN.0, dpi), dp(SCREEN.1, dpi));
    let monitor = Monitor {
        id: 1,
        rect: screen,
        work: screen,
        dpi,
        primary: true,
    };
    let mut stage = Rehearsal::new(monitor, palette, look.theme(), false)?;
    let badge = |state: State, text: &str| {
        Command::Badge(Badge {
            state,
            who: "claude".into(),
            text: text.into(),
            stop_hint: "Stop: Ctrl+Alt+Shift+X".into(),
            ..Badge::default()
        })
    };
    let at = |(x, y): (f64, f64)| Command::PointerTo(dp(x, dpi), dp(y, dpi));
    stage.go_to(1000.0);
    stage.ask([
        Command::PointerLabel("claude".into()),
        at((480.0, 400.0)),
        badge(State::Acting, "Reading the window"),
    ]);
    stage.go_to(11_000.0);

    let mut content = BEFORE;
    let last = steps.len() - 1;
    for (i, step) in steps.iter().enumerate() {
        let [x, y, w, h] = step.on;
        let rect = Rect::new(dp(x, dpi), dp(y, dpi), dp(w, dpi), dp(h, dpi));
        let writes = step.kind == Kind::Write;
        let mut calls = vec![at(match step.kind {
            Kind::Click => (x + w / 2.0, y + h / 2.0),
            Kind::Act => (x + w - 8.0, y + h / 2.0),
            Kind::Write => (x + 6.0, y + h / 2.0),
        })];
        if writes {
            calls.push(Command::PointerWriting(true));
        }
        calls.push(Command::Outline(rect));
        if step.kind == Kind::Click {
            calls.push(Command::PointerClick(1, false));
        }
        calls.push(badge(State::Acting, step.says));
        stage.ask(calls);
        stage.go_to(stage.now() + stage.eta());
        let lands = stage.now();
        for after in (0..WORK_MS).step_by(FRAME_MS) {
            stage.go_to(lands + f64::from(after));
            look_at(&stage, content, When::Runs(i, after));
        }
        stage.go_to(lands + f64::from(WORK_MS));
        let mut calls = Vec::new();
        if writes {
            calls.push(Command::PointerWriting(false));
        }
        calls.push(Command::OutlineEnd(step.outcome));
        // What went wrong is said at once. What went well is said a little
        // later, when no other step has begun, and as something at rest.
        let wrong = match step.outcome {
            Outcome::Refused => Some(State::Refused),
            Outcome::Failed => Some(State::Error),
            _ => None,
        };
        calls.extend(wrong.map(|state| badge(state, step.ends)));
        stage.ask(calls);
        content = step.after;
        let end = stage.now();
        // The next step begins soon; after the last one all is let go.
        let until = if i < last { 100 } else { 3000 };
        let mut said = wrong.is_some();
        for after in (0..=until).step_by(FRAME_MS) {
            if after >= GRACE_MS && !said {
                said = true;
                stage.go_to(end + f64::from(GRACE_MS));
                stage.ask([badge(State::Idle, step.ends)]);
            }
            if after == QUIET_MS {
                stage.ask([
                    Command::PointerHide,
                    Command::OutlineHide,
                    Command::KeysHide,
                    badge(State::Idle, "Ready"),
                ]);
            }
            stage.go_to(end + f64::from(after));
            look_at(&stage, content, When::Ended(i, after));
        }
    }
    Ok(())
}

/// A line of text in the window: where it is, and how much of each pixel it
/// covers.
type Line = (Rect, Vec<u8>);

/// The window of another program that the steps are done in, and its text.
fn window(dpi: u32, look: Look, view: View, content: Content) -> (Picture, Vec<Line>) {
    let light = look.theme() == Theme::Light;
    let grey = |dark: u8, bright: u8| {
        let v = if light { bright } else { dark };
        Color::rgb(v, v, v.saturating_add(3))
    };
    let d = |v: f64| dp(v, dpi);
    let rect = |[x, y, w, h]: [f64; 4]| Rect::new(d(x), d(y), d(w), d(h));
    let (fonts, palette) = (Fonts::default(), look.palette());
    let ink = Ink {
        dpi,
        palette: &palette,
        text: &fonts,
        theme: look.theme(),
        pack: None,
    };
    let all = Rect::new(0, 0, d(SCREEN.0), d(SCREEN.1));
    let mut px = vec![0; (all.w * all.h) as usize];
    let Some(mut canvas) = Canvas::new(&mut px, all.w, all.h) else {
        return (
            Picture {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
                px: Vec::new(),
            },
            Vec::new(),
        );
    };
    let text = grey(0xEC, 0x1A);
    let lines = RefCell::new(Vec::new());
    let write = |canvas: &mut Canvas<'_>,
                 line: &str,
                 size: f64,
                 x: Option<i32>,
                 area: Rect,
                 color: Color| {
        let style = style::TextStyle { size, weight: 400 };
        if let Some(mask) = ink.text.mask(line, style, dpi) {
            let x = x.map_or(area.x + (area.w - mask.w) / 2, |x| x - mask.pad);
            let at = Rect::new(x, area.y + (area.h - mask.h) / 2, mask.w, mask.h);
            canvas.mask(at, &mask.coverage, color);
            lines.borrow_mut().push((at, mask.coverage));
        }
    };
    let boxed = |canvas: &mut Canvas<'_>, area: Rect, radius: f64, line: Color, ground: Color| {
        canvas.round_rect(area, layout::dpf(radius, dpi), line);
        canvas.round_rect(area.grown(-1), layout::dpf(radius, dpi) - 1.0, ground);
    };
    canvas.round_rect(all, 0.0, grey(0x46, 0xB4));
    let frame = rect(match view {
        View::Keys => [128.0, 100.0, 308.0, 288.0],
        View::Form | View::Files => [30.0, 100.0, 500.0, 296.0],
    });
    boxed(&mut canvas, frame, 6.0, grey(0x5A, 0x90), grey(0x20, 0xF6));
    let (edge, ground) = (grey(0x60, 0xAC), grey(0x33, 0xFD));
    let paper = grey(0x16, 0xFF);
    let chosen = if light {
        Color::rgb(0xCC, 0xE4, 0xF7)
    } else {
        Color::rgb(0x26, 0x4F, 0x78)
    };
    // A line of text that ends so far before the right edge of its area.
    let write_last = |canvas: &mut Canvas<'_>, line: &str, size: f64, before: f64, area: Rect| {
        let style = style::TextStyle { size, weight: 400 };
        let x = area.right() - d(before) - ink.text.width(line, style, dpi);
        write(canvas, line, size, Some(x), area, text);
    };
    if view == View::Files {
        let title = rect([30.0, 104.0, 500.0, 26.0]);
        write(
            &mut canvas,
            "Files",
            12.0,
            Some(title.x + d(12.0)),
            title,
            text,
        );
        let list = |canvas: &mut Canvas<'_>, [x, y, w, h]: [f64; 4], rows: usize| {
            let all = rect([x, y, w, h * rows as f64]);
            boxed(canvas, all.grown(1), 0.0, edge, paper);
        };
        list(&mut canvas, FILES, NAMES.len());
        for (i, name) in NAMES.iter().enumerate() {
            let at = rect(row(FILES, i));
            if content.row == Some(i) {
                canvas.round_rect(at, 0.0, chosen);
            }
            write(&mut canvas, name, 13.0, Some(at.x + d(6.0)), at, text);
        }
        list(&mut canvas, SUMS, PARTS.len());
        for (name, sum, i) in [
            (PARTS[0], "887", 0),
            (PARTS[1], "1,204", 1),
            (PARTS[2], "17", 2),
        ] {
            let at = rect(row(SUMS, i));
            write(&mut canvas, name, 12.0, Some(at.x + d(4.0)), at, text);
            write_last(&mut canvas, sum, 12.0, 2.0, at);
        }
        let field = rect(AMOUNT);
        write(&mut canvas, "Amount:", 13.0, Some(d(SUMS[0])), field, text);
        boxed(&mut canvas, field, 2.0, edge, paper);
        write_last(&mut canvas, content.amount, 13.0, 4.0, field);
        let link = rect(LINK);
        write(&mut canvas, LINK_TEXT, 12.0, Some(link.x), link, text);
        let field = rect(SHORTCUT);
        let label = Some(d(SUMS[0]));
        write(&mut canvas, "Shortcut:", 13.0, label, field, text);
        boxed(&mut canvas, field, 2.0, edge, paper);
        write_last(&mut canvas, CHORD, 13.0, 2.0, field);
        // One line of text, with the link where its rectangle is.
        let [before, link, after] = TERMS_TEXT;
        let style = style::TextStyle {
            size: 12.0,
            weight: 400,
        };
        let width = |line: &str| ink.text.width(line, style, dpi);
        let at = rect(TERMS);
        let start = at.x - (width(&format!("{before}{link}")) - width(link));
        let line = format!("{before}{link}{after}");
        write(&mut canvas, &line, 12.0, Some(start), at, text);
        let below = rect([LINK[0], LINK[1] + LINK[3], 200.0, LINK[3]]);
        write(
            &mut canvas,
            "Text below the link",
            12.0,
            Some(below.x),
            below,
            text,
        );
    } else if view == View::Keys {
        let shown = rect([140.0, 116.0, 281.0, 48.0]);
        write(
            &mut canvas,
            content.display,
            26.0,
            Some(shown.x + d(8.0)),
            shown,
            text,
        );
        for (i, name) in KEYS.iter().enumerate() {
            boxed(&mut canvas, rect(key(i)), 4.0, grey(0x3C, 0xD8), ground);
            write(&mut canvas, name, 17.0, None, rect(key(i)), text);
        }
    } else {
        let title = rect([30.0, 104.0, 500.0, 26.0]);
        write(
            &mut canvas,
            "Fixture",
            12.0,
            Some(title.x + d(12.0)),
            title,
            text,
        );
        for (at, name) in [
            (ADD, "Add"),
            (SAVE, "Save"),
            (CANCEL, "Cancel"),
            (SET, "Set"),
            (EXTRA, "Extra"),
        ] {
            boxed(&mut canvas, rect(at), 4.0, edge, ground);
            write(&mut canvas, name, 13.0, None, rect(at), text);
        }
        let label = |canvas: &mut Canvas<'_>, line: &str, beside: [f64; 4], gap: f64| {
            let at = rect(beside);
            write(canvas, line, 13.0, Some(at.right() + d(gap)), at, text);
        };
        label(
            &mut canvas,
            if content.count {
                "Count: 1"
            } else {
                "Count: 0"
            },
            ADD,
            16.0,
        );
        label(&mut canvas, content.saved, CANCEL, 16.0);
        label(&mut canvas, "Extra: not clicked", EXTRA, 16.0);
        write(&mut canvas, "Name:", 13.0, Some(d(48.0)), rect(FIELD), text);
        boxed(&mut canvas, rect(FIELD), 2.0, edge, paper);
        write(
            &mut canvas,
            content.field,
            13.0,
            Some(d(FIELD[0] + 5.0)),
            rect(FIELD),
            text,
        );
        let [x, y, _, h] = CHECK;
        boxed(
            &mut canvas,
            rect([x, y + 5.0, 14.0, 14.0]),
            2.0,
            edge,
            if content.checked {
                grey(0xC8, 0x40)
            } else {
                ground
            },
        );
        write(
            &mut canvas,
            "Show extras",
            13.0,
            Some(d(x + 20.0)),
            rect([x, y, 160.0, h]),
            text,
        );
        let list = rect([LIST[0], LIST[1], LIST[2], LIST[3] * ROWS.len() as f64]);
        boxed(&mut canvas, list.grown(1), 0.0, edge, paper);
        for (i, name) in ROWS.iter().enumerate() {
            if content.row == Some(i) {
                canvas.round_rect(rect(row(LIST, i)), 0.0, chosen);
            }
            write(
                &mut canvas,
                name,
                12.0,
                Some(list.x + d(4.0)),
                rect(row(LIST, i)),
                text,
            );
        }
    }
    let picture = placed(
        Sprite {
            w: all.w,
            h: all.h,
            px,
            body: all,
            hot: (0, 0),
        },
        0,
        0,
    );
    (picture, lines.into_inner())
}

/// What a moment is, as a picture under the screen.
pub fn heading(line: &str, dpi: u32, look: Look) -> Option<Picture> {
    let style = style::TextStyle {
        size: 13.0,
        weight: 600,
    };
    let mask = Fonts::default().mask(line, style, dpi)?;
    let mut px = vec![0; (mask.w * mask.h) as usize];
    let v = if look.theme() == Theme::Light {
        0x20
    } else {
        0xE8
    };
    let area = Rect::new(0, 0, mask.w, mask.h);
    Canvas::new(&mut px, mask.w, mask.h)?.mask(area, &mask.coverage, Color::rgb(v, v, v));
    Some(Picture {
        x: 0,
        y: 0,
        w: mask.w,
        h: mask.h,
        px,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sprite;
    use crate::win::rehearsal::Id;
    use std::io::Write as _;

    /// The scales at which the letters were counted, and what
    /// [`letters_drawn_at`] gave there.
    const COUNTED_WITH: [(u32, u64); 4] = [
        (96, 0x09CB_C974_A81D_DF12),
        (120, 0xF03C_B152_A0E8_3774),
        (144, 0x6C4A_9635_259D_B781),
        (192, 0xD9BE_58B2_8B42_1C96),
    ];

    /// A number for how the system draws every plain letter and sign at this
    /// scale, in the sizes that the windows here have.
    fn letters_drawn_at(dpi: u32, weight: i32) -> u64 {
        let (fonts, line) = (Fonts::default(), (' '..='~').collect::<String>());
        let mut number = 0xCBF2_9CE4_8422_2325_u64;
        for size in [12.0, 13.0] {
            let style = style::TextStyle { size, weight };
            let mask = fonts.mask(&line, style, dpi).expect("a text");
            let measures = [mask.w, mask.h, mask.pad].map(i32::to_le_bytes);
            for byte in measures.as_flattened().iter().chain(&mask.coverage) {
                number = (number ^ u64::from(*byte)).wrapping_mul(0x100_0000_01B3);
            }
        }
        number
    }

    /// Whether text is drawn here as it was where the limits of these tests
    /// were counted. With another UI font, another version of it or another
    /// smoothing the same overlay covers other letters, so a count says nothing
    /// then and is left out. That is told past the test runner, which keeps
    /// the output of a test that passes to itself.
    fn letters_are_as_counted(dpi: u32, test: &str) -> bool {
        let known = COUNTED_WITH.iter().find(|(of, _)| *of == dpi);
        let (_, known) = known.expect("a scale that was counted");
        let here = letters_drawn_at(dpi, 400);
        if here != *known {
            let told = writeln!(
                std::io::stderr(),
                "SKIPPED: the letter counts of {test} at {dpi} DPI. This system draws its UI \
                 font in another way than the one they were counted on ({here:#018X}, not \
                 {known:#018X}), so they say nothing about the overlay here."
            );
            told.expect("a place for it");
        }
        here == *known
    }

    #[test]
    fn letters_of_another_font_are_told_apart() {
        for (dpi, _) in COUNTED_WITH {
            assert_eq!(letters_drawn_at(dpi, 400), letters_drawn_at(dpi, 400));
            assert_ne!(letters_drawn_at(dpi, 400), letters_drawn_at(dpi, 700));
        }
    }

    /// How many pixels of the letters of `lines` are not seen well because of
    /// a picture over them.
    fn hidden(lines: &[Line], area: Rect, sprite: &Sprite) -> usize {
        let of_line = |(at, coverage): &Line| {
            let Some(both) = at.intersect(&area) else {
                return 0;
            };
            let pixels =
                (both.y..both.bottom()).flat_map(|y| (both.x..both.right()).map(move |x| (x, y)));
            pixels
                .filter(|(x, y)| {
                    let letter = coverage[((y - at.y) * at.w + x - at.x) as usize];
                    let over = sprite.px[((y - area.y) * sprite.w + x - area.x) as usize] >> 24;
                    letter > 64 && over > 32
                })
                .count()
        };
        lines.iter().map(of_line).sum()
    }

    #[test]
    fn nothing_lies_on_the_text_of_a_window_for_longer_than_a_moment() {
        for (dpi, look) in [(96, Look::Light), (144, Look::Dark)] {
            let counts = letters_are_as_counted(dpi, "nothing_lies_on_the_text_of_a_window");
            for (name, view, steps) in scenes() {
                let last = steps.len() - 1;
                let writes = steps[0].kind == Kind::Write;
                let mut seen = Vec::new();
                let mut drawn = None;
                play(dpi, look, &steps, |stage, content, when| {
                    if drawn.as_ref().is_none_or(|(of, _)| *of != content) {
                        drawn = Some((content, window(dpi, look, view, content).1));
                    }
                    let lines = drawn.as_ref().map_or(&[][..], |(_, lines)| lines);
                    for (id, area, sprite) in stage.seen() {
                        // The badge is where there is no control.
                        if matches!(id, Id::Badge | Id::Mark) {
                            continue;
                        }
                        let count = hidden(lines, area, &sprite);
                        // The pointer, its name and the ring point at a place.
                        let points = matches!(id, Id::Pointer | Id::Pulse(_)) && !writes;
                        // How much of these it covers is a test of its own.
                        let known =
                            matches!(id, Id::Outline(_)) && ["link", "terms"].contains(&name);
                        assert!(
                            count == 0 || points || known || !counts,
                            "{name} {dpi}: {count} {id:?} {when:?}"
                        );
                        assert!(!matches!(id, Id::Keys), "no words");
                        seen.push((when, id));
                    }
                })
                .expect("a rehearsal");
                let latest = |what: fn(&Id) -> bool| {
                    let after = seen.iter().filter_map(|(when, id)| match when {
                        When::Ended(i, after) if *i == last && what(id) => Some(*after),
                        _ => None,
                    });
                    after.max().unwrap_or(0)
                };
                // 150 ms, or the rest of the ring, and the way out.
                let pointer = latest(|id| matches!(id, Id::Pointer | Id::Pulse(_)));
                assert!((160..=310).contains(&pointer), "{name}: {pointer}");
                let outline = latest(|id| matches!(id, Id::Outline(_) | Id::Sign));
                let long = matches!(steps[last].outcome, Outcome::Refused | Outcome::Failed);
                let most = if long { 1680 } else { 980 };
                assert!((most - 40..=most).contains(&outline), "{name}: {outline}");
                // A small control has the outline alone.
                let small = ["row", "sum", "amount", "link", "terms"].contains(&name);
                let signed = seen.iter().any(|(_, id)| matches!(id, Id::Sign));
                assert_eq!(signed, !small, "{name} at {dpi}");
            }
        }
    }

    #[test]
    fn a_link_is_as_tight_as_its_text() {
        for dpi in [96, 120, 144, 192] {
            if !letters_are_as_counted(dpi, "a_link_is_as_tight_as_its_text") {
                continue;
            }
            let style = style::TextStyle {
                size: 12.0,
                weight: 400,
            };
            for (at, line) in [(LINK, LINK_TEXT), (TERMS, TERMS_TEXT[1])] {
                let width = Fonts::default().width(line, style, dpi);
                assert!((width - dp(at[2], dpi)).abs() <= 2, "{width} at {dpi}");
            }
        }
    }

    /// A known limit: the lines of the outline are as wide as the room around
    /// tight text or wider, so they cover part of the letters that reach down,
    /// and of those at both ends of a link in a line of text.
    #[test]
    fn the_outline_of_tight_text_covers_little_of_the_letters() {
        // The most pixels of the letters: 2 more than are counted. Two units
        // farther out it is 24, 44, 41 and 46 for "terms".
        for (dpi, link, terms) in [
            (96, 7 + 2, 10 + 2),
            (120, 13 + 2, 16 + 2),
            (144, 25 + 2, 20 + 2),
            (192, 39 + 2, 10 + 2),
        ] {
            if !letters_are_as_counted(dpi, "the_outline_of_tight_text") {
                continue;
            }
            for (name, most) in [("link", link), ("terms", terms)] {
                let (_, view, steps) = scenes().into_iter().find(|s| s.0 == name).expect(name);
                let [x, y, w, h] = steps[0].on.map(|v| dp(v, dpi));
                let lines = window(dpi, Look::Light, view, BEFORE).1;
                let on = Rect::new(x, y, w, h);
                let own: Vec<Line> = lines
                    .into_iter()
                    .filter(|(at, _)| at.intersect(&on).is_some_and(|both| both.h > h / 2))
                    .collect();
                assert_eq!(own.len(), 1, "{name} is one line of text");
                let mut covered = 0;
                play(dpi, Look::Light, &steps, |stage, _, when| {
                    if when == When::Ended(0, 400) {
                        let seen = stage.seen().into_iter();
                        let outline = seen.filter(|(id, ..)| matches!(id, Id::Outline(_)));
                        covered = outline.map(|(_, at, line)| hidden(&own, at, &line)).sum();
                    }
                })
                .expect("a rehearsal");
                assert!(covered > 0 && covered <= most, "{name} {dpi}: {covered}");
            }
        }
    }

    /// The number that the words at the top of the crate give for a tight row.
    #[test]
    fn the_outline_of_a_tight_row_covers_a_tenth_of_the_letters_above() {
        let dpi = 144;
        if !letters_are_as_counted(dpi, "the_outline_of_a_tight_row") {
            return;
        }
        let (fonts, palette) = (Fonts::default(), style::Palette::STANDARD);
        let ink = Ink {
            dpi,
            palette: &palette,
            text: &fonts,
            theme: Theme::Light,
            pack: None,
        };
        let style = style::TextStyle {
            size: 12.0,
            weight: 400,
        };
        let row = Rect::new(400, 400, dp(200.0, dpi), dp(16.0, dpi));
        let mask = fonts.mask("Budget page.pdf (gjpqy)", style, dpi);
        let mask = mask.expect("a text");
        let x = row.x + dp(4.0, dpi) - mask.pad;
        let y = row.y - row.h + (row.h - mask.h) / 2;
        let all = mask.coverage.iter().filter(|letter| **letter > 64).count();
        let above = [(Rect::new(x, y, mask.w, mask.h), mask.coverage)];
        let screen = Rect::new(0, 0, 3000, 2000);
        let line = layout::outline_rect(row, screen, dpi).expect("an outline");
        let area = line.grown(layout::outline_reach(dpi));
        let outline = sprite::outline(area, line, Some(Outcome::Confirmed), 1.0, &ink);
        assert_eq!((hidden(&above, area, &outline), all), (115, 1001));
    }

    /// For text of 13 units. Larger text and a low sign at its end, such as an
    /// underscore, can lose a few pixels. So can any text in a high-contrast
    /// theme, where the sign is a flat disc and a little wider.
    #[test]
    fn a_sign_is_not_on_the_text_of_its_control() {
        let pack = crate::pack::Pack::default();
        let fonts = Fonts::default();
        let screen = Rect::new(0, 0, 3000, 2000);
        // The most pixels of its own text that the flat sign covers.
        for (dpi, flat) in [(96, 2), (120, 0), (144, 4), (192, 3)] {
            if !letters_are_as_counted(dpi, "a_sign_is_not_on_the_text_of_its_control") {
                continue;
            }
            for (palette, most) in [
                (style::Palette::STANDARD, 0),
                (Look::Contrast.palette(), flat),
            ] {
                let ink = Ink {
                    dpi,
                    palette: &palette,
                    text: &fonts,
                    theme: Theme::Light,
                    pack: Some(&pack),
                };
                // Text that ends 2 units before the right edge of its row.
                let line = |line: &str, row: Rect| {
                    let style = style::TextStyle {
                        size: 13.0,
                        weight: 400,
                    };
                    let mask = fonts.mask(line, style, dpi).expect("a text");
                    let x = row.right() - dp(2.0, dpi) - fonts.width(line, style, dpi) - mask.pad;
                    let y = row.y + (row.h - mask.h) / 2;
                    vec![(Rect::new(x, y, mask.w, mask.h), mask.coverage)]
                };
                for h in 23..=30 {
                    let row = Rect::new(400, 400, dp(200.0, dpi), dp(f64::from(h), dpi));
                    let next = Rect {
                        y: row.bottom(),
                        ..row
                    };
                    for end in [Outcome::Confirmed, Outcome::Unverified, Outcome::Failed] {
                        let sign = sprite::sign(end, &ink);
                        let size = (sign.body.w, sign.body.h);
                        let at = layout::sign_rect(row, size, screen, dpi);
                        let area = sign.at_body(at.x, at.y);
                        let own = hidden(&line(CHORD, row), area, &sign);
                        let below = hidden(&line(CHORD, next), area, &sign);
                        let what = format!("{h} at {dpi}, {end:?}, flat: {}", palette.plain);
                        assert!(own <= most, "{own} of {what}");
                        assert!(below <= 2, "{below} on the row below {what}");
                    }
                }
            }
        }
    }

    /// This holds the calls that [`play`] makes. That the host makes the same
    /// ones is held by the tests of its presence, in the crate of the program.
    #[test]
    fn a_step_that_ended_well_is_told_when_no_other_begins() {
        // What the badge is asked to say at a moment of a scene.
        let said = |of: &str, moment: When| {
            let (_, _, steps) = scenes().into_iter().find(|s| s.0 == of).expect(of);
            let mut says = None;
            play(96, Look::Light, &steps, |stage, _, when| {
                if when == moment {
                    let (state, text) = stage.says().expect("a badge");
                    says = Some((state, text.to_owned()));
                }
            })
            .expect("a rehearsal");
            says.expect("a moment of the scene")
        };
        let runs = (State::Acting, "Clicking \"Save\"".to_owned());
        let ready = (State::Idle, "Ready".to_owned());
        let good = (State::Idle, "Confirmed: clicked \"Save\"".to_owned());
        assert_eq!(said("click", When::Runs(0, 60)), runs);
        assert_eq!(said("click", When::Ended(0, 140)), runs);
        assert_eq!(said("click", When::Ended(0, 160)), good);
        assert_eq!(said("click", When::Ended(0, 2480)), good);
        assert_eq!(said("click", When::Ended(0, 2500)), ready);
        for (of, state, says) in [
            ("refused", State::Refused, "Refused: outside the app limit"),
            ("failed", State::Error, "Failed: \"Save\" is not there"),
        ] {
            let bad = (state, says.to_owned());
            assert_eq!(said(of, When::Runs(0, 60)), runs);
            assert_eq!(said(of, When::Ended(0, 0)), bad);
            assert_eq!(said(of, When::Ended(0, 2480)), bad);
            assert_eq!(said(of, When::Ended(0, 2500)), ready);
        }
        // The end of a step is not told when the next one begins at once.
        let first = said("keys", When::Ended(0, 100));
        assert_eq!(first, (State::Acting, "Clicking \"1\"".to_owned()));
    }
}
