//! The pictures the overlay shows, each drawn into pixels of its own and then
//! put on screen as a window: the mark, the capsule, the pointer with its
//! name, key caps and so on. No operating-system calls; text arrives as a
//! coverage mask from a [`Typesetter`], and the lit parts come from the
//! [`Pack`].

use std::rc::Rc;

use crate::layout::{self, dp, dpf, CapsuleWidths, Rect};
use crate::pack::{self, Entry, Pack, TextColors};
use crate::paint::{gradient, pixels, Canvas, Color, Fill};
use crate::shape::{self, Icon, Place};
use crate::style::{self, Ground, Palette, Shadow, TextStyle, Theme};
use crate::{Badge, Outcome, State};

/// A finished picture: `w * h` premultiplied pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
    /// The part that is the thing itself, without the shadow around it.
    pub body: Rect,
    /// The pixel that belongs on the point the picture is for.
    pub hot: (i32, i32),
}

impl Sprite {
    /// Its body on screen when its hot pixel is at a point.
    pub fn body_at_point(&self, x: i32, y: i32) -> Rect {
        let area = self.at_point(x, y);
        self.body.moved(area.x, area.y)
    }

    /// The picture's area on screen with the hot pixel at a point.
    pub fn at_point(&self, x: i32, y: i32) -> Rect {
        Rect::new(x - self.hot.0, y - self.hot.1, self.w, self.h)
    }

    /// The picture's area on screen with its body at a place.
    pub fn at_body(&self, x: i32, y: i32) -> Rect {
        Rect::new(x - self.body.x, y - self.body.y, self.w, self.h)
    }
}

/// One line of text as coverage, 0 (none) to 255 (full), `w * h` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextMask {
    pub w: i32,
    pub h: i32,
    /// Empty columns on each side of the text, kept for glyphs that overhang.
    pub pad: i32,
    /// From the top of the mask to the line the letters stand on.
    pub ascent: i32,
    pub coverage: Vec<u8>,
}

impl TextMask {
    /// The width of the text itself.
    pub fn text_width(&self) -> i32 {
        self.w - 2 * self.pad
    }
}

/// Something that can measure and draw a line of text.
pub trait Typesetter {
    fn width(&self, text: &str, style: TextStyle, dpi: u32) -> i32;
    /// `None` for a line with nothing to see, or when the system refused to
    /// draw it. A typesetter that can be refused keeps note of that, so that a
    /// picture without its words is not taken for a finished one.
    fn mask(&self, text: &str, style: TextStyle, dpi: u32) -> Option<TextMask>;
}

/// What every picture is drawn with.
#[derive(Clone, Copy)]
pub struct Ink<'a> {
    pub dpi: u32,
    pub palette: &'a Palette,
    pub text: &'a dyn Typesetter,
    /// Which kind of ground the panels have.
    pub theme: Theme,
    /// Without one, and in high contrast, everything is drawn flat.
    pub pack: Option<&'a Pack>,
}

impl Ink<'_> {
    fn dp(&self, length: f64) -> i32 {
        dp(length, self.dpi)
    }

    fn dpf(&self, length: f64) -> f32 {
        dpf(length, self.dpi)
    }

    /// `text` cut at its end to fit `room` pixels.
    fn line(&self, text: &str, style: TextStyle, room: i32) -> Option<TextMask> {
        let measure = |s: &str| self.text.width(s, style, self.dpi);
        let fitted = layout::fit_text(text, room, &measure);
        self.text.mask(&fitted, style, self.dpi)
    }

    /// The line letters stand on when their capitals are in the middle of
    /// `h` pixels.
    fn baseline(&self, h: i32, style: TextStyle) -> i32 {
        ((h as f32 + self.dpf(style.size * style::CAP_HEIGHT)) / 2.0).round() as i32
    }

    /// A sprite of the pack, unless everything is to be drawn flat.
    fn art(&self, name: &str) -> Option<Rc<Sprite>> {
        let pack = self.pack.filter(|_| !self.palette.plain)?;
        pack.sprite(name, self.dpi)
    }

    /// What text of this kind stands on.
    fn skin(&self, ground: &'static Ground) -> Skin {
        let name = format!("{}-{}", ground.name, self.theme.name());
        let art = self.art(&name).zip(pack::entry(&name));
        let entry = art.as_ref().map(|(_, entry)| *entry);
        let padding = entry
            .and_then(|entry| entry.padding)
            .unwrap_or(ground.padding);
        Skin {
            text: entry
                .and_then(|entry| entry.text)
                .unwrap_or(self.palette.on_body()),
            padding: padding.map(|v| self.dp(v)),
            shadows: entry.map_or(ground.shadows, |entry| entry.shadows),
            ground,
            art,
        }
    }

    fn icon(
        &self,
        canvas: &mut Canvas<'_>,
        icon: &Icon,
        x: f32,
        y: f32,
        height: f32,
        given: Color,
    ) {
        shape::draw(
            canvas,
            icon,
            Place {
                x,
                y,
                height,
                turns: 0,
                palette: self.palette,
                given,
                opacity: 1.0,
            },
        );
    }
}

fn width_of(mask: &Option<TextMask>) -> i32 {
    mask.as_ref().map_or(0, TextMask::text_width)
}

/// Draw a line of text with its first letter at `x` on a baseline.
fn write(canvas: &mut Canvas<'_>, mask: &Option<TextMask>, x: i32, baseline: i32, color: Color) {
    if let Some(mask) = mask {
        let area = Rect::new(x - mask.pad, baseline - mask.ascent, mask.w, mask.h);
        canvas.mask(area, &mask.coverage, color);
    }
}

/// What text stands on: a sprite that is stretched, or a drawing.
struct Skin {
    art: Option<(Rc<Sprite>, &'static Entry)>,
    text: TextColors,
    /// In pixels: top, right, bottom, left.
    padding: [i32; 4],
    shadows: &'static [Shadow],
    ground: &'static Ground,
}

impl Skin {
    /// The padding on the left and on the right together.
    fn sides(&self) -> i32 {
        self.padding[1] + self.padding[3]
    }

    /// The line text stands on when it is in the middle of a body `h` tall.
    fn baseline(&self, h: i32, style: TextStyle, ink: &Ink<'_>) -> i32 {
        let [top, _, bottom, _] = self.padding;
        top + ink.baseline(h - top - bottom, style)
    }

    /// How far the sprite reaches out of the body, in pixels.
    fn margin(&self, ink: &Ink<'_>) -> [i32; 4] {
        self.art
            .as_ref()
            .map_or([0; 4], |(_, entry)| entry.margin.map(|v| ink.dp(v)))
    }

    /// Draw the ground of one body.
    fn paint(&self, canvas: &mut Canvas<'_>, body: Rect, ink: &Ink<'_>) {
        if let Some((art, entry)) = &self.art {
            let [top, right, bottom, left] = self.margin(ink);
            let area = Rect::new(
                body.x - left,
                body.y - top,
                body.w + left + right,
                body.h + top + bottom,
            );
            let slice = entry.slice.unwrap_or_default().map(|v| ink.dp(v));
            pack::nine_slice(canvas, area, art, slice);
            return;
        }
        let palette = ink.palette;
        let radius = ink.dpf(self.ground.radius);
        let line = ink.dpf(1.0).round().max(1.0);
        let side = ink.dp(self.ground.side);
        let top = Rect::new(body.x, body.y, body.w, body.h - side);
        if side > 0 {
            canvas.round_rect(body, radius, palette.cap_side);
        }
        if palette.plain {
            canvas.round_rect(top, radius, palette.body);
        } else {
            let (from, to) = ((0.0, top.y as f32), (0.0, top.bottom() as f32));
            let down = |stops| Fill::Linear { from, to, stops };
            canvas.round_rect_fill(top, radius, down(&style::LIT_BODY));
            let inside = top.grown(-(line as i32));
            let radius = radius - line;
            canvas.round_rect_edge_fill(inside, radius, line, down(&style::LIT_INNER));
        }
        canvas.round_rect_edge(top, radius, line, palette.edge);
    }

    /// A picture of `w` by `h` with bodies in it and what `content` draws on
    /// them. It comes out larger by what the ground and the shadows need.
    fn picture(
        &self,
        (w, h): (i32, i32),
        bodies: &[Rect],
        ink: &Ink<'_>,
        content: impl FnOnce(&mut Canvas<'_>),
    ) -> Sprite {
        let (w, h) = (w.max(1), h.max(1));
        let shadows = if ink.palette.plain { &[] } else { self.shadows };
        let reach = |shadow: &Shadow| {
            let spread = ink.dp(shadow.spread) + ink.dp(shadow.drop.abs());
            shape::blur_reach(softness(shadow, ink)) + spread + 1
        };
        let soft = shadows.iter().map(reach).max().unwrap_or(0).max(0);
        let [top, right, bottom, left] = self.margin(ink).map(|v| v.max(soft));
        let all = (w + left + right, h + top + bottom);
        if pixels(all.0, all.1).is_none() {
            return flat(all, |_| {});
        }
        let bodies: Vec<Rect> = bodies.iter().map(|body| body.moved(left, top)).collect();
        let front = flat((w, h), content);
        let area = Rect::new(left, top, w, h);
        let radius = ink.dpf(self.ground.radius);
        let whole = flat(all, |canvas| {
            for shadow in shadows.iter().rev() {
                self.cast(canvas, all, &bodies, shadow, radius, ink);
            }
            for body in &bodies {
                self.paint(canvas, *body, ink);
            }
            canvas.image(area, &front.px, 255);
        });
        Sprite {
            body: area,
            ..whole
        }
    }

    /// Draw the shadow of the bodies, as CSS has it.
    fn cast(
        &self,
        canvas: &mut Canvas<'_>,
        all: (i32, i32),
        bodies: &[Rect],
        shadow: &Shadow,
        radius: f32,
        ink: &Ink<'_>,
    ) {
        let (spread, drop) = (ink.dp(shadow.spread), ink.dp(shadow.drop));
        let shape = flat(all, |canvas| {
            for body in bodies {
                let radius = (radius + spread as f32).max(0.0);
                canvas.round_rect(body.grown(spread).moved(0, drop), radius, OPAQUE);
            }
        });
        let mut soft: Vec<u8> = shape.px.iter().map(|p| (p >> 24) as u8).collect();
        let (w, h) = (shape.w as usize, shape.h as usize);
        shape::blur(&mut soft, w, h, softness(shadow, ink));
        canvas.mask(Rect::new(0, 0, shape.w, shape.h), &soft, shadow.color);
    }
}

const OPAQUE: Color = Color::rgb(0, 0, 0);

/// How far the three passes of [`shape::blur`] have to reach for the softness
/// of a shadow, which is twice its standard deviation.
fn softness(shadow: &Shadow, ink: &Ink<'_>) -> f32 {
    3.0 * (ink.dpf(shadow.blur) / 2.0 - 0.5).max(0.0)
}

/// A picture of `w` by `h` with nothing around it. A size past the limit for
/// a picture gives one empty pixel.
fn flat((w, h): (i32, i32), draw: impl FnOnce(&mut Canvas<'_>)) -> Sprite {
    let (w, h) = (w.max(1), h.max(1));
    let Some(count) = pixels(w, h) else {
        return plain(Rect::new(0, 0, 1, 1), vec![0]);
    };
    let mut px = vec![0u32; count];
    if let Some(mut canvas) = Canvas::new(&mut px, w, h) {
        draw(&mut canvas);
    }
    plain(Rect::new(0, 0, w, h), px)
}

/// The same picture at `opacity`, 0 to 1.
pub fn faded(from: &Sprite, opacity: f64) -> Sprite {
    let seen = flat((from.w, from.h), |canvas| {
        let area = Rect::new(0, 0, from.w, from.h);
        canvas.image(area, &from.px, layout::opacity_byte(opacity));
    });
    Sprite {
        px: seen.px,
        ..*from
    }
}

// ---------------------------------------------------------------- the mark

/// The mark in a state, and after it the further pictures of its slow loop,
/// if there are any: the light it throws on the capsule, its shadow, the eye
/// and the brow. All have one size, and a hot pixel level with the top of the
/// mark's box under the middle of its disc.
pub fn mark(state: State, ink: &Ink<'_>) -> Vec<Rc<Sprite>> {
    let half = ink.dp(style::LIGHT[0] / 2.0);
    let light_top = ink.dp(style::CAPSULE_TOP) + ink.dp(style::LIGHT_BELOW);
    let light = Rect::new(0, light_top, 2 * half, ink.dp(style::LIGHT_HEIGHT));
    let size = (2 * half, ink.dp(style::MARK_BOX).max(light.bottom()));
    let hot = (half, 0);
    let name = format!("mark-{}", style::mark_name(state));
    let brow = match ink.theme {
        Theme::Dark => "brow-steel",
        Theme::Light => "brow-black",
    };
    let shadow = format!("shadow-{}", ink.theme.name());
    let parts = [&shadow, name.as_str(), brow].map(|part| ink.art(part));
    let [Some(shadow), Some(eye), Some(brow)] = parts else {
        let disc = ink.dp(style::MARK_DISC);
        let [_, middle] = style::MARK_CENTRE.map(|v| ink.dp(v));
        let at = (half - disc / 2, middle - disc / 2);
        let mark = flat(size, |canvas| {
            flat_mark(canvas, state, at, disc, ink.palette);
        });
        return vec![Rc::new(Sprite { hot, ..mark })];
    };
    let glow = style::light_color(state).filter(|_| ink.theme == Theme::Dark);
    let stops = style::LIGHT_STOPS.map(|(at, share)| {
        let color = glow.unwrap_or(OPAQUE);
        (at, color.faded(share))
    });
    let whole = |eye: &Sprite| {
        let all = flat(size, |canvas| {
            if glow.is_some() {
                let [wide, tall] = style::LIGHT.map(|v| ink.dpf(v) / 2.0);
                canvas.shade_with(
                    light,
                    |x, y| {
                        let (x, y) = (x - half as f32, y - light.y as f32);
                        gradient(&stops, (x / wide).hypot(y / tall))
                    },
                    |_, _| 1.0,
                );
            }
            for part in [&shadow, eye, &brow] {
                canvas.image(part.at_point(half, 0), &part.px, 255);
            }
        });
        Rc::new(Sprite { hot, ..all })
    };
    let more = pack::entry(&name).map_or(&[][..], |entry| entry.frames);
    let more = more.iter().filter_map(|frame| ink.art(frame));
    let mut all = vec![whole(&eye)];
    all.extend(more.map(|frame| whole(&frame)));
    all
}

/// The mark as a flat drawing `size` pixels square, on a disc that keeps it
/// readable on any backdrop.
fn flat_mark(
    canvas: &mut Canvas<'_>,
    state: State,
    (x, y): (i32, i32),
    size: i32,
    palette: &Palette,
) {
    let (x, y, size) = (x as f32, y as f32, size as f32);
    let middle = size / 2.0;
    let ground = Color {
        a: 255,
        ..palette.body
    };
    let line = (size / 40.0).max(1.0);
    let edge = middle - 0.5;
    canvas.disc(x + middle, y + middle, edge, ground);
    canvas.ring(
        x + middle,
        y + middle,
        edge - line / 2.0,
        line,
        palette.edge,
    );
    let eye = match state {
        State::Idle => palette.quiet,
        State::Paused | State::Stopped => palette.text,
        State::Error | State::Refused => palette.alert,
        _ => palette.accent,
    };
    let height = size * style::MARK_FLAT as f32;
    // The middle of the drawing is a little left of its view box's.
    let nudge = height * 0.02;
    let place = Place {
        x: x + middle - height / 2.0 + nudge,
        y: y + middle - height / 2.0,
        height,
        turns: 0,
        palette,
        given: eye,
        opacity: 1.0,
    };
    shape::draw(canvas, style::mark_icon(state), place);
}

// ------------------------------------------------------------- the pointer

/// How the pointer and its name lie around the hot spot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Side {
    /// Both are mirrored: they lie to the left.
    pub left: bool,
    /// The pointer hangs down from the hot spot, and its name is below it.
    pub down: bool,
    /// The name is above the pointer.
    pub above: bool,
}

/// One form of the pointer by itself.
fn pointer_form(writing: bool, side: Side, ink: &Ink<'_>) -> Sprite {
    let (name, icon) = if writing {
        ("pointer-write", &style::POINTER_WRITING)
    } else {
        ("pointer", &style::POINTER)
    };
    let art = ink.art(&format!("{name}-{}", ink.theme.name()));
    let form = art.map_or_else(
        || {
            let [left, top, w, h] = icon.view.map(|v| ink.dpf(v as f64));
            let [x, y] = style::POINTER_HOT.map(|v| ink.dpf(v));
            // The hot spot is in the middle of its pixel.
            let hot = ((x - left).ceil() as i32, (y - top).ceil() as i32);
            let size = (hot.0 + (w + left - x).ceil() as i32 + 1, {
                hot.1 + (h + top - y).ceil() as i32 + 1
            });
            let form = flat(size, |canvas| {
                let x = hot.0 as f32 + 0.5 - (x - left);
                let y = hot.1 as f32 + 0.5 - (y - top);
                ink.icon(canvas, icon, x, y, h, ink.palette.accent);
            });
            Sprite { hot, ..form }
        },
        |art| (*art).clone(),
    );
    let form = if side.left {
        pack::mirrored(&form)
    } else {
        form
    };
    if side.down {
        pack::flipped(&form)
    } else {
        form
    }
}

/// Where the name's tag is, counted from the hot pixel, when it is `w` pixels
/// wide.
fn tag_area(w: i32, side: Side, dpi: u32) -> Rect {
    let (top, bottom) = tag_rows(side, dpi);
    let dx = dp(style::LABEL_DX, dpi);
    // The hot pixel itself is between the two sides.
    let x = if side.left { 1 - dx - w } else { dx };
    Rect::new(x, top, w, bottom - top)
}

/// The top and the bottom of the tag, counted from the hot pixel.
fn tag_rows(side: Side, dpi: u32) -> (i32, i32) {
    let (h, far) = (dp(style::LABEL_HEIGHT, dpi), dp(style::LABEL_FAR, dpi));
    let top = if side.down {
        far
    } else if side.above {
        1 - far - h
    } else {
        dp(style::LABEL_DY, dpi)
    };
    (top, top + h)
}

/// The pointer, with the name of who is acting when there is one and `named`,
/// how much of it is there, is not nought. The hot pixel is the one on the
/// target. `writing` is how far it is on the way to its writing form, 0 to 1.
/// That form has no name.
pub fn pointer(label: &str, side: Side, writing: f64, named: f64, ink: &Ink<'_>) -> Sprite {
    let writing = writing.clamp(0.0, 1.0);
    // Both forms are there on the way, one growing and one shrinking.
    let mut forms: Vec<(Sprite, u8)> = Vec::new();
    for (is_writing, share) in [(false, 1.0 - writing), (true, writing)] {
        if share <= 0.0 {
            continue;
        }
        let mut form = pointer_form(is_writing, side, ink);
        if share < 1.0 {
            let size = style::WRITING_SMALLEST + (1.0 - style::WRITING_SMALLEST) * share;
            let scaled = |v: i32| (v as f64 * size).round() as i32;
            form = pack::resized(&form, scaled(form.w), scaled(form.h));
        }
        forms.push((form, layout::opacity_byte(share)));
    }
    let shape_area = forms.iter().fold(Rect::default(), |all, (form, _)| {
        all.union(&form.at_point(0, 0))
    });

    let named = named.min(1.0 - writing);
    let skin = ink.skin(&style::TAG);
    let room = ink.dp(style::LABEL_ROOM);
    let mask = ink
        .line(&by_line(label), style::LABEL_TEXT, room)
        .filter(|_| named > 0.0);
    let chip = mask
        .is_some()
        .then(|| tag_area(width_of(&mask) + skin.sides(), side, ink.dpi));
    let all = shape_area.union(&chip.unwrap_or_default());
    let shape = flat((all.w, all.h), |canvas| {
        for (form, opacity) in &forms {
            canvas.image(form.at_point(-all.x, -all.y), &form.px, *opacity);
        }
    });
    let Some(chip) = chip.map(|chip| chip.moved(-all.x, -all.y)) else {
        return hot_at(shape, all);
    };
    let name = skin.picture((all.w, all.h), &[chip], ink, |canvas| {
        let x = chip.x + skin.padding[3];
        let baseline = chip.y + skin.baseline(chip.h, style::LABEL_TEXT, ink);
        write(canvas, &mask, x, baseline, skin.text.main);
    });
    hot_at(stacked(faded(&name, named), &shape), all)
}

/// Name the pixel that `all`, counted from the hot spot, puts at nought.
fn hot_at(sprite: Sprite, all: Rect) -> Sprite {
    Sprite {
        hot: (sprite.body.x - all.x, sprite.body.y - all.y),
        ..sprite
    }
}

/// A picture with another one, of its body's size, in front of its body.
fn stacked(mut back: Sprite, front: &Sprite) -> Sprite {
    let (w, h, body) = (back.w, back.h, back.body);
    if let Some(mut canvas) = Canvas::new(&mut back.px, w, h) {
        canvas.image(body, &front.px, 255);
    }
    back
}

/// How the pointer lies at a point: as it does by itself, or away from an edge
/// of the screen that it or its name would reach over. `usual` is its picture
/// as it is by itself. The pointer turns round its hot spot, so that this is on
/// the target in any case.
pub fn side_at(x: i32, y: i32, usual: &Sprite, screen: Rect, dpi: u32) -> Side {
    let body = usual.body_at_point(x, y);
    let down = y - dp(style::POINTER_UP, dpi) < screen.y;
    let (_, bottom) = tag_rows(Side::default(), dpi);
    Side {
        left: body.right() > screen.right(),
        down,
        above: !down && y + bottom > screen.bottom(),
    }
}

/// How far the picture of a click's ring reaches from its hot pixel.
pub fn pulse_reach(dpi: u32) -> i32 {
    let widest =
        layout::pulse_radius(1.0, dpi) + dpf(style::PULSE_WIDTH / 2.0 + style::PULSE_EDGE, dpi);
    widest.ceil() as i32 + 1
}

/// The same for the chevrons of a scroll.
pub fn scroll_reach(dpi: u32) -> i32 {
    let far = style::CHEVRON_START
        + style::CHEVRON_STEP * (style::CHEVRONS - 1) as f64
        + style::CHEVRON_TRAVEL
        + style::CHEVRON_SIZE / 2.0;
    dp(far, dpi) + 2
}

/// The two colours of a line that shows what the tool does.
fn amber(palette: &Palette) -> [Color; 2] {
    if palette.plain {
        [palette.accent; 2]
    } else {
        style::AMBER
    }
}

/// `colors` from one point to another.
fn between(colors: &[Color; 2], from: (f32, f32), to: (f32, f32), at: (f32, f32)) -> Color {
    let stops = [(0.0, colors[0]), (1.0, colors[1])];
    Fill::Linear {
        from,
        to,
        stops: &stops,
    }
    .at(at.0, at.1)
}

/// The dark edge of a line.
fn line_edge(palette: &Palette) -> Color {
    if palette.plain {
        palette.dark
    } else {
        palette.dark.faded(style::OUTLINE_EDGE_OPACITY)
    }
}

/// The ring of a click at `progress` of its run, or only its right half. Every
/// frame has one size.
pub fn pulse(progress: f64, right: bool, ink: &Ink<'_>) -> Sprite {
    let width = ink.dpf(style::PULSE_WIDTH);
    let radius = layout::pulse_radius(style::ENTER.at(progress), ink.dpi);
    let colors = amber(ink.palette);
    around_hot(pulse_reach(ink.dpi), |canvas, centre| {
        let all = Rect::new(0, 0, 2 * centre as i32 + 1, 2 * centre as i32 + 1);
        let edge = width + 2.0 * ink.dpf(style::PULSE_EDGE);
        let (near, far) = (centre - radius, centre + radius);
        for (width, line) in [(edge, false), (width, true)] {
            canvas.shade_with(
                all,
                |x, y| {
                    if line {
                        between(&colors, (near, near), (far, far), (x, y))
                    } else {
                        line_edge(ink.palette)
                    }
                },
                |x, y| {
                    let away = ((x - centre).hypot(y - centre) - radius).abs();
                    let half = if right { x - centre + 0.5 } else { 1.0 };
                    (0.5 + width / 2.0 - away).clamp(0.0, 1.0) * half.clamp(0.0, 1.0)
                },
            );
        }
    })
}

/// A square picture that reaches equally far from its hot pixel on all sides.
fn around_hot(reach: i32, draw: impl FnOnce(&mut Canvas<'_>, f32)) -> Sprite {
    let side = 2 * reach + 1;
    let square = flat((side, side), |canvas| draw(canvas, reach as f32 + 0.5));
    Sprite {
        hot: (reach, reach),
        ..square
    }
}

/// The chevrons of a scroll: they travel away from the pointer. Standing
/// still, they are where they start.
pub fn scroll(turns: u8, progress: f64, still: bool, ink: &Ink<'_>) -> Sprite {
    around_hot(scroll_reach(ink.dpi), |canvas, centre| {
        let size = ink.dpf(style::CHEVRON_SIZE);
        let (ux, uy) = match turns % 4 {
            0 => (0.0, 1.0),
            1 => (-1.0, 0.0),
            2 => (0.0, -1.0),
            _ => (1.0, 0.0),
        };
        let travel = if still {
            0.0
        } else {
            style::CHEVRON_TRAVEL * style::ENTER.at(progress)
        };
        let colors = amber(ink.palette);
        for i in 0..style::CHEVRONS {
            let along = style::CHEVRON_START + style::CHEVRON_STEP * i as f64 + travel;
            let along = ink.dpf(along);
            let share = i as f32 / (style::CHEVRONS - 1).max(1) as f32;
            shape::draw(
                canvas,
                &style::CHEVRON,
                Place {
                    x: centre + ux * along - size / 2.0,
                    y: centre + uy * along - size / 2.0,
                    height: size,
                    turns,
                    palette: ink.palette,
                    given: colors[0].mixed(colors[1], share),
                    opacity: 1.0,
                },
            );
        }
    })
}

/// The part of a drag's line that falls into `piece` of the screen. The line
/// has come to `head` on its way to `to`.
pub fn trail(
    piece: Rect,
    from: (f64, f64),
    head: (f64, f64),
    to: (f64, f64),
    ink: &Ink<'_>,
) -> Sprite {
    flat((piece.w, piece.h), |canvas| {
        let local = |p: (f64, f64)| {
            (
                (p.0 - piece.x as f64) as f32 + 0.5,
                (p.1 - piece.y as f64) as f32 + 0.5,
            )
        };
        let (a, b, end) = (local(from), local(head), local(to));
        let low = (a.0.min(end.0), a.1.min(end.1));
        let high = (a.0.max(end.0), a.1.max(end.1));
        let colors = amber(ink.palette);
        let dark = line_edge(ink.palette);
        let line = ink.dpf(style::TRAIL_WIDTH) / 2.0;
        let edge = ink.dpf(style::TRAIL_EDGE);
        let start = ink.dpf(style::TRAIL_START);
        let hole = ink.dpf(style::TRAIL_HOLE);
        let all = Rect::new(0, 0, piece.w, piece.h);
        // How far a point is inside the line, or the disc it starts with.
        let inside = |x: f32, y: f32, more: f32| {
            let line = line + more - shape::segment_distance(a, b, x, y);
            let disc = start + more - (x - a.0).hypot(y - a.1);
            line.max(disc)
        };
        canvas.shade_with(all, |_, _| dark, |x, y| 0.5 + inside(x, y, edge));
        canvas.shade_with(
            all,
            |x, y| between(&colors, low, high, (x, y)),
            |x, y| {
                let solid = (0.5 + inside(x, y, 0.0)).clamp(0.0, 1.0);
                let clear = (0.5 + (x - a.0).hypot(y - a.1) - hole).clamp(0.0, 1.0);
                solid * clear
            },
        );
    })
}

fn plain(area: Rect, px: Vec<u32>) -> Sprite {
    Sprite {
        w: area.w,
        h: area.h,
        px,
        body: Rect::new(0, 0, area.w, area.h),
        hot: (0, 0),
    }
}

// ------------------------------------------------------------- the outline

/// The line of an outline: a rectangle with round corners. A place on it is
/// how far it is along the line, clockwise from the start of the upper side.
struct Loop {
    w: f32,
    h: f32,
    r: f32,
}

impl Loop {
    /// The straight part of the upper side, and of the right one.
    fn sides(&self) -> (f32, f32) {
        (self.w - 2.0 * self.r, self.h - 2.0 * self.r)
    }

    /// The length of one corner.
    fn turn(&self) -> f32 {
        self.r * std::f32::consts::FRAC_PI_2
    }

    fn length(&self) -> f32 {
        let (across, down) = self.sides();
        2.0 * (across + down) + 4.0 * self.turn()
    }

    /// How far a point is from the line, and the place it is nearest to.
    fn near(&self, x: f32, y: f32) -> (f32, f32) {
        let (across, down) = self.sides();
        let (r, turn) = (self.r, self.turn());
        let (left, right) = (x < r, x > self.w - r);
        let (top, bottom) = (y < r, y > self.h - r);
        // From the start of a corner: the way round it.
        let corner = |cx: f32, cy: f32, from: f32, along: (f32, f32), out: (f32, f32)| {
            let (dx, dy) = (x - cx, y - cy);
            let (a, b) = (dx * along.0 + dy * along.1, dx * out.0 + dy * out.1);
            ((dx.hypot(dy) - r).abs(), from + a.atan2(b) * r)
        };
        let first = across + turn;
        let second = first + down + turn;
        let third = second + across + turn;
        match (left, right, top, bottom) {
            (_, true, true, _) => corner(self.w - r, r, across, (1.0, 0.0), (0.0, -1.0)),
            (_, true, _, true) => {
                corner(self.w - r, self.h - r, first + down, (0.0, 1.0), (1.0, 0.0))
            }
            (true, _, _, true) => corner(r, self.h - r, second + across, (-1.0, 0.0), (0.0, 1.0)),
            (true, _, true, _) => corner(r, r, third + down, (0.0, -1.0), (-1.0, 0.0)),
            _ => {
                let sides = [
                    (y.abs(), x - r),
                    ((x - self.w).abs(), first + y - r),
                    ((y - self.h).abs(), second + self.w - r - x),
                    (x.abs(), third + self.h - r - y),
                ];
                sides
                    .into_iter()
                    .fold(sides[0], |a, b| if b.0 < a.0 { b } else { a })
            }
        }
    }
}

/// The parts of an outline's line that are there, by how the step ended, each
/// from one place on it to another. Empty is all of it.
fn outline_parts(way: &Loop, end: Option<Outcome>, closed: f64, ink: &Ink<'_>) -> Vec<(f32, f32)> {
    let (across, down) = way.sides();
    let (turn, all) = (way.turn(), way.length());
    match end {
        None | Some(Outcome::Confirmed) => {
            let closed = if end.is_some() { closed as f32 } else { 0.0 };
            if closed >= 1.0 {
                return Vec::new();
            }
            let [before, below] = style::OUTLINE_OPEN.map(|v| ink.dpf(v));
            let begins = across + turn + (down / 2.0 + below).min(down);
            let ends = (across - before).max(0.0);
            // It closes from both ends.
            let more = (begins - ends) / 2.0 * closed;
            vec![(begins - more, all + ends + more)]
        }
        Some(Outcome::Failed) => {
            let half = (ink.dpf(style::OUTLINE_BREAK) / 2.0).min(across / 3.0);
            vec![(across / 2.0 + half, all + across / 2.0 - half)]
        }
        Some(Outcome::Refused) => {
            let [v, h] = style::OUTLINE_CORNER.map(|v| ink.dpf(v) - way.r);
            let (v, h) = (v.min(down / 3.0), h.min(across / 3.0));
            let half = across + down + 2.0 * turn;
            [0.0, half]
                .into_iter()
                .flat_map(|from| {
                    let right = from + across + turn;
                    [
                        (from + across - h, right + v),
                        (right + down - v, right + down + turn + h),
                    ]
                })
                .collect()
        }
        Some(Outcome::NoChange | Outcome::Unverified) => Vec::new(),
    }
}

/// The part of an outline around `rect` that falls into `piece`. Its form
/// says how the step ended, also without colour: open on the upper right while
/// it runs, whole when it is confirmed, white when it is not verified, dashes
/// when nothing changed, only the corners when it was refused and a break in
/// the upper side when it failed. `closed` is how far that of a confirmed step
/// has closed.
pub fn outline(
    piece: Rect,
    rect: Rect,
    end: Option<Outcome>,
    closed: f64,
    ink: &Ink<'_>,
) -> Sprite {
    let [_, line, _] = layout::outline_lines(ink.dpi);
    let reach = layout::outline_reach(ink.dpi);
    let (thick, out) = (line as f32 / 2.0, reach as f32 / 2.0);
    let (x0, y0) = (
        (rect.x - piece.x) as f32 - out,
        (rect.y - piece.y) as f32 - out,
    );
    let (w, h) = ((rect.w + reach) as f32, (rect.h + reach) as f32);
    let radius = ink.dpf(style::OUTLINE_RADIUS);
    let way = Loop {
        w,
        h,
        r: radius.min(w / 2.0).min(h / 2.0),
    };
    let parts = outline_parts(&way, end, closed, ink);
    let all = way.length();
    // How much of a pixel at a place on the line is within the parts.
    let there = |at: f32| {
        if parts.is_empty() {
            return 1.0;
        }
        let within = |(a, b): &(f32, f32)| {
            [at, at + all]
                .into_iter()
                .map(|at| 0.5 + (at - a).min(b - at))
                .fold(0.0, f32::max)
        };
        parts.iter().map(within).fold(0.0, f32::max).min(1.0)
    };
    let dash = ink.dpf(style::OUTLINE_DASH);
    let round = dash + ink.dpf(style::OUTLINE_DASH_GAP);
    // A whole number of dashes.
    let round = all / (all / round).round().max(1.0);
    let dashed = |at: f32| {
        if end != Some(Outcome::NoChange) {
            return 1.0;
        }
        let at = at.rem_euclid(round);
        let within = |at: f32| 0.5 + at.min(dash - at);
        within(at).max(within(at - round)).clamp(0.0, 1.0)
    };
    let colors = if !ink.palette.plain {
        style::outline_colors(end)
    } else if matches!(end, None | Some(Outcome::Confirmed)) {
        [ink.palette.accent; 2]
    } else {
        [ink.palette.text; 2]
    };
    let dark = line_edge(ink.palette);
    flat((piece.w, piece.h), |canvas| {
        // Only the strip the line is in is gone through.
        let outer = rect.grown(reach).moved(-piece.x, -piece.y);
        let band = reach + radius.ceil() as i32 + 1;
        let strips = if outer.w <= 2 * band || outer.h <= 2 * band {
            vec![outer]
        } else {
            let sides = outer.h - 2 * band;
            vec![
                Rect::new(outer.x, outer.y, outer.w, band),
                Rect::new(outer.x, outer.bottom() - band, outer.w, band),
                Rect::new(outer.x, outer.y + band, band, sides),
                Rect::new(outer.right() - band, outer.y + band, band, sides),
            ]
        };
        for strip in strips {
            for (half, is_line) in [(out, false), (thick, true)] {
                canvas.shade_with(
                    strip,
                    |x, y| {
                        if is_line {
                            between(&colors, (x0, y0), (x0 + w, y0 + h), (x, y))
                        } else {
                            dark
                        }
                    },
                    |x, y| {
                        let (away, at) = way.near(x - x0, y - y0);
                        let covered = (0.5 + half - away).clamp(0.0, 1.0);
                        if covered <= 0.0 {
                            0.0
                        } else {
                            covered * there(at) * if is_line { dashed(at) } else { 1.0 }
                        }
                    },
                );
            }
        }
    })
}

/// The sign for how a step ended.
pub fn sign(outcome: Outcome, ink: &Ink<'_>) -> Sprite {
    if let Some(art) = ink.art(style::outcome_name(outcome)) {
        return (*art).clone();
    }
    let side = ink.dp(style::OUTCOME_MARK);
    flat((side, side), |canvas| {
        let middle = side as f32 / 2.0;
        let radius = ink.dpf(style::OUTCOME_DISC) / 2.0;
        let edge = ink.dpf(style::OUTCOME_EDGE).max(1.0);
        let ground = Color {
            a: 255,
            ..ink.palette.body
        };
        canvas.disc(middle, middle, radius + edge, ground);
        canvas.disc(middle, middle, radius, ink.palette.outcome(outcome));
        let icon = ink.dpf(style::OUTCOME_ICON);
        let at = middle - icon / 2.0;
        ink.icon(canvas, style::outcome_icon(outcome), at, at, icon, ground);
    })
}

// --------------------------------------------------------------- the badge

/// What a capsule says, part by part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Says {
    /// The state whose mark goes with it.
    pub state: State,
    pub who: String,
    pub text: String,
    pub note: String,
    /// The way to stop. Empty when there is nothing to stop.
    pub key: String,
    /// The word "Stop" is before it, and not only the sign for it.
    pub word: bool,
}

/// The word for a state where nothing else is said of it.
pub fn state_word(state: State) -> &'static str {
    match state {
        State::Idle => "Ready",
        State::Error => "Failed",
        state => state.label(),
    }
}

/// What the capsule says for a badge. `new` is true for the first while of a
/// session, in which a person looks for the way to stop.
pub fn says(badge: &Badge, new: bool) -> Says {
    let text = badge.text.as_str();
    let starts = |word: &str| {
        text.strip_prefix(word)
            .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
    };
    // A caller that knows no state for a refused step says so in words.
    let state = match badge.state {
        State::Error if starts("Refused") => State::Refused,
        state => state,
    };
    // The word for a state in which nothing goes on is always there.
    let word = match state {
        State::Paused | State::Stopped | State::Error | State::Refused => state_word(state),
        _ => "",
    };
    let text = if state == State::Idle && (text.is_empty() || text == state.label()) {
        state_word(state).to_string()
    } else if !word.is_empty() && text.is_empty() {
        word.to_string()
    } else if !word.is_empty() && !starts(word) {
        format!("{word}: {text}")
    } else if text.is_empty() {
        state_word(state).to_string()
    } else {
        text.to_string()
    };
    let (key, plain) = match state {
        State::Idle | State::Stopped => ("", true),
        _ => stop_key(&badge.stop_hint),
    };
    Says {
        state,
        who: if state == State::Idle {
            // Nobody acts: the tool speaks for itself.
            "DeskHawk".into()
        } else {
            by_line(&badge.who)
        },
        text,
        note: badge.note.clone(),
        key: key.to_string(),
        word: new || state == State::Paused || !plain,
    }
}

/// The key in what a caller says of how to stop, and whether it is a key: a
/// square may then stand for the word "Stop".
fn stop_key(hint: &str) -> (&str, bool) {
    let key = hint
        .strip_prefix("Stop: ")
        .or_else(|| hint.strip_suffix(" stops"))
        .unwrap_or(hint);
    (key, key != hint && !key.contains(' '))
}

/// Who is acting, as the capsule and the pointer's tag say it. The name is
/// what a caller says of itself and nothing checks it, so it is led by a word
/// of the overlay's own and holds no signs: one that reads "Stopped" or
/// "Chrome only" is then still seen to be a name.
fn by_line(who: &str) -> String {
    let name = layout::plain_name(who);
    if name.is_empty() {
        name
    } else {
        format!("by {name}")
    }
}

/// The end of what the host says of a step that writes a secret.
const UNREAD: &str = ", not read, not shown";

/// The capsule under the mark, at most `room` pixels wide and, if it has the
/// room, at least `least`: who is acting, what happens, the limit and how to
/// stop.
pub fn capsule(says: &Says, least: i32, room: i32, ink: &Ink<'_>) -> Sprite {
    let skin = ink.skin(&style::PANEL);
    let measure = |s: &str, style| ink.text.width(s, style, ink.dpi);

    // The cap with the way to stop.
    let key_room = room - 2 * ink.dp(style::STOP_PAD + style::STOP_RIGHT);
    let key = ink.line(&says.key, style::STOP_KEY_TEXT, key_room);
    let word = says
        .word
        .then(|| {
            ink.text
                .mask(style::STOP_WORD, style::STOP_WORD_TEXT, ink.dpi)
        })
        .flatten()
        .filter(|_| key.is_some());
    let sign = ink.dp(style::STOP_SIGN);
    let lead = if says.word { width_of(&word) } else { sign };
    let (pad, gap) = (ink.dp(style::STOP_PAD), ink.dp(style::STOP_GAP));
    let stop = if key.is_some() {
        2 * pad + lead + gap + width_of(&key)
    } else {
        0
    };

    let sides = [skin.padding[3], skin.padding[1]];
    let natural = CapsuleWidths {
        who: measure(&says.who, style::CAPSULE_QUIET),
        text: measure(&says.text, style::CAPSULE_TEXT),
        note: measure(&says.note, style::CAPSULE_QUIET),
        stop,
    };
    let kept = if says.text.ends_with(UNREAD) {
        measure(UNREAD, style::CAPSULE_TEXT)
    } else {
        0
    };
    let fit = layout::capsule_fit(natural, kept, sides, room, ink.dpi);
    let who = ink.line(&says.who, style::CAPSULE_QUIET, fit.who);
    let text = {
        let measure = |s: &str| measure(s, style::CAPSULE_TEXT);
        let mut cut = layout::fit_before(&says.text, UNREAD, fit.text, &measure);
        if cut.is_empty() {
            // No room for more than the promise.
            let promise = UNREAD.trim_start_matches(", ");
            cut = layout::fit_text(promise, fit.text, &measure);
        }
        ink.text.mask(&cut, style::CAPSULE_TEXT, ink.dpi)
    };
    let note = {
        let measure = |s: &str| measure(s, style::CAPSULE_QUIET);
        let cut = layout::fit_before(&says.note, " only", fit.note, &measure);
        ink.text.mask(&cut, style::CAPSULE_QUIET, ink.dpi)
    };
    // A cut text is a little narrower than its room, so lay out once more.
    let widths = CapsuleWidths {
        who: width_of(&who),
        text: width_of(&text),
        note: width_of(&note),
        stop: fit.stop,
    };
    let parts = layout::capsule_parts(widths, sides, least.min(room), ink.dpi);
    let (w, h) = (parts.width, ink.dp(style::CAPSULE_HEIGHT));
    let colors = skin.text;
    skin.picture((w, h), &[Rect::new(0, 0, w, h)], ink, |canvas| {
        let base = |style| skin.baseline(h, style, ink);
        let line = base(style::CAPSULE_TEXT);
        write(canvas, &who, parts.who, line, colors.quiet);
        write(canvas, &text, parts.text, line, colors.main);
        write(canvas, &note, parts.note, line, colors.quiet);
        if fit.stop == 0 {
            return;
        }
        let tall = ink.dp(style::STOP_HEIGHT);
        let cap = Rect::new(parts.stop, (h - tall) / 2, stop, tall);
        let radius = ink.dpf(style::STOP_RADIUS);
        let on_key = if ink.palette.plain {
            canvas.round_rect_edge(cap, radius, ink.dpf(1.0).max(1.0), ink.palette.edge);
            colors.main
        } else {
            let [ground, on_key] = style::stop_colors(ink.theme);
            canvas.round_rect(cap, radius, ground);
            on_key
        };
        let x = cap.x + pad;
        if says.word {
            let line = base(style::STOP_WORD_TEXT);
            write(canvas, &word, x, line, colors.main);
        } else {
            let square = Rect::new(x, (h - sign) / 2, sign, sign);
            let radius = ink.dpf(style::STOP_SIGN_RADIUS);
            canvas.round_rect(square, radius, colors.main);
        }
        let line = base(style::STOP_KEY_TEXT);
        write(canvas, &key, x + lead + gap, line, on_key);
    })
}

// ---------------------------------------------------------------- captions

/// A row of key caps, one for each name.
pub fn keys(names: &[String], ink: &Ink<'_>) -> Sprite {
    let skin = ink.skin(&style::KEYCAP);
    let (h, gap) = (ink.dp(style::KEY_HEIGHT), ink.dp(style::KEY_GAP));
    let masks: Vec<Option<TextMask>> = names
        .iter()
        .map(|name| ink.text.mask(name, style::KEY_TEXT, ink.dpi))
        .collect();
    let mut x = 0;
    let caps: Vec<Rect> = masks
        .iter()
        .map(|mask| {
            let w = (width_of(mask) + skin.sides()).max(ink.dp(style::KEY_LEAST));
            let cap = Rect::new(x, 0, w, h);
            x += w + gap;
            cap
        })
        .collect();
    skin.picture((x - gap, h), &caps, ink, |canvas| {
        let baseline = skin.baseline(h, style::KEY_TEXT, ink);
        for (mask, cap) in masks.iter().zip(&caps) {
            let text_x = cap.x + (cap.w - width_of(mask)) / 2;
            write(canvas, mask, text_x, baseline, skin.text.main);
        }
    })
}

// ------------------------------------------------------- the tray, the pill

/// The icon for the notification area, `side` pixels square, for a taskbar of
/// this theme. A size is never made from another one: where the pack has no
/// file of it, the glyph is drawn at that size.
pub fn tray(state: State, side: i32, palette: &Palette, taskbar: Theme) -> Sprite {
    if palette.plain {
        return flat((side, side), |canvas| {
            flat_mark(canvas, state, (0, 0), side, palette);
        });
    }
    let name = format!("tray-{}-{}", style::mark_name(state), taskbar.name());
    let made = pack::entry(&name).and_then(|entry| pack::exact(entry, side));
    made.unwrap_or_else(|| {
        let [eye, brow] = style::glyph_colors(state, taskbar);
        let palette = Palette {
            text: brow,
            ..*palette
        };
        flat((side, side), |canvas| {
            let place = Place {
                x: 0.0,
                y: 0.0,
                height: side as f32,
                turns: 0,
                palette: &palette,
                given: eye,
                opacity: 1.0,
            };
            shape::draw(canvas, style::mark_icon(state), place);
        })
    })
}

/// The pilot's pill: body, edge, state dot and the text, if there is any.
pub fn pill(state: State, line: &str, room: i32, ink: &Ink<'_>) -> Sprite {
    let mask = ink.line(line, style::PILL_TEXT, room);
    let w = layout::pill_width(width_of(&mask), ink.dpi);
    let h = ink.dp(style::PILL_HEIGHT);
    let palette = ink.palette;
    let (body, edge) = if palette.plain {
        (palette.body, palette.edge)
    } else {
        (style::PILL_BODY, style::PILL_EDGE)
    };
    flat((w, h), |canvas| {
        let area = Rect::new(0, 0, w, h);
        let radius = h as f32 / 2.0;
        canvas.round_rect(area, radius, body);
        let line = ink.dpf(style::PILL_EDGE_WIDTH).max(1.0);
        canvas.round_rect_edge(area, radius, line, edge);
        let dot = ink.dpf(style::PILL_DOT) / 2.0;
        let x = ink.dpf(style::PILL_PAD_LEFT) + dot;
        canvas.disc(x, radius, dot, palette.state(state));
        let text_x = ink.dp(style::PILL_PAD_LEFT + style::PILL_DOT + style::PILL_GAP);
        let baseline = ink.baseline(h, style::PILL_TEXT);
        write(canvas, &mask, text_x, baseline, palette.text);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text for tests: each letter is a block, two thirds of its size wide
    /// and as tall as a capital.
    pub struct Blocks;

    impl Typesetter for Blocks {
        fn width(&self, text: &str, style: TextStyle, dpi: u32) -> i32 {
            text.chars().count() as i32 * dp(style.size * 0.6, dpi)
        }

        fn mask(&self, text: &str, style: TextStyle, dpi: u32) -> Option<TextMask> {
            let pad = 2;
            let w = self.width(text, style, dpi) + 2 * pad;
            let cap = dp(style.size * style::CAP_HEIGHT, dpi);
            let ascent = dp(style.size, dpi);
            let h = dp(style.size * 1.3, dpi);
            let mut coverage = vec![0; (w * h) as usize];
            for y in ascent - cap..ascent {
                for x in pad..w - pad {
                    coverage[(y * w + x) as usize] = 255;
                }
            }
            (!text.is_empty()).then_some(TextMask {
                w,
                h,
                pad,
                ascent,
                coverage,
            })
        }
    }

    fn ink(dpi: u32) -> Ink<'static> {
        Ink {
            dpi,
            palette: &Palette::STANDARD,
            text: &Blocks,
            theme: Theme::Dark,
            pack: None,
        }
    }

    /// The same with the sprites of the pack, in both themes, and without.
    fn inks(dpi: u32, pack: &Pack) -> [Ink<'_>; 3] {
        let lit = Ink {
            pack: Some(pack),
            ..ink(dpi)
        };
        let light = Ink {
            theme: Theme::Light,
            ..lit
        };
        [ink(dpi), lit, light]
    }

    const DPIS: [u32; 4] = [96, 120, 144, 192];

    fn at(sprite: &Sprite, x: i32, y: i32) -> u32 {
        sprite.px[(y * sprite.w + x) as usize]
    }

    fn color(c: Color) -> u32 {
        0xFF00_0000 | (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32
    }

    /// No pixel on the border of the picture is touched: nothing is cut off.
    fn is_whole(sprite: &Sprite) -> bool {
        let (w, h) = (sprite.w, sprite.h);
        (0..w).all(|x| at(sprite, x, 0) >> 24 < 3 && at(sprite, x, h - 1) >> 24 < 3)
            && (0..h).all(|y| at(sprite, 0, y) >> 24 < 3 && at(sprite, w - 1, y) >> 24 < 3)
    }

    /// The capsule for a badge that is up for a while.
    fn capsule(badge: &Badge, room: i32, ink: &Ink<'_>) -> Sprite {
        super::capsule(&says(badge, false), 0, room, ink)
    }

    /// Every way the pointer can lie.
    const SIDES: [(bool, bool, bool); 6] = [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (false, false, true),
        (true, false, true),
    ];

    #[test]
    fn the_pointer_has_its_hot_pixel_on_its_shape() {
        let pack = Pack::default();
        for dpi in DPIS {
            for ink in inks(dpi, &pack) {
                for label in ["", "claude"] {
                    for (left, down, above) in SIDES {
                        let side = Side { left, down, above };
                        for writing in [0.0, 1.0] {
                            let p = pointer(label, side, writing, 1.0, &ink);
                            let hot = at(&p, p.hot.0, p.hot.1) >> 24;
                            assert!(hot > 200, "{label} at {dpi}, {writing}: {hot}");
                            // A sprite may use all of its own size.
                            let own = label.is_empty() && ink.pack.is_some();
                            assert!(own || is_whole(&p), "{label} at {dpi}, {side:?}");
                            let body = p.body_at_point(500, 500);
                            assert_eq!(500 - body.x > body.right() - 500, left);
                            // It hangs down from the hot spot, or stands on it.
                            let bare = pointer("", side, writing, 1.0, &ink);
                            let body = bare.body_at_point(500, 500);
                            assert_eq!(body.bottom() - 500 > 500 - body.y, down);
                        }
                        // On the way there is something at every step.
                        let p = pointer(label, side, 0.5, 1.0, &ink);
                        assert!(at(&p, p.hot.0, p.hot.1) >> 24 > 100);
                    }
                }
            }
        }
    }

    #[test]
    fn the_pointer_and_its_name_turn_away_from_the_edges_of_the_screen() {
        let screen = Rect::new(0, 0, 1920, 1080);
        let pack = Pack::default();
        for dpi in [96, 120, 144, 168, 192, 288] {
            for ink in inks(dpi, &pack) {
                let d = |v: f64| dp(v, dpi);
                for (label, name) in [("", 0), ("claude", 1)] {
                    let p = pointer(label, Side::default(), 0.0, 1.0, &ink);
                    let low = name == 1;
                    for (x, y, want) in [
                        (900, 500, (false, false, false)),
                        (1919, 500, (true, false, false)),
                        (900, 0, (false, true, false)),
                        (900, d(21.0), (false, true, false)),
                        (900, d(22.0), (false, false, false)),
                        (1919, 0, (true, true, false)),
                        (0, 0, (false, true, false)),
                        (0, 500, (false, false, false)),
                        (0, 1079, (false, false, true)),
                        (900, 1079, (false, false, true)),
                        (900, 1080 - d(18.0), (false, false, false)),
                        (1919, 1079, (true, false, true)),
                    ] {
                        let side = side_at(x, y, &p, screen, dpi);
                        assert_eq!((side.left, side.down, side.above), want, "{x},{y} at {dpi}");
                        let seen = pointer(label, side, 0.0, 1.0, &ink);
                        let body = seen.body_at_point(x, y);
                        // The sprite begins a little before its hot spot.
                        let near = screen.grown(d(9.0));
                        assert_eq!(body.intersect(&near), Some(body), "{x},{y} at {dpi}");
                        if low {
                            let w = Blocks.width("by claude", style::LABEL_TEXT, dpi)
                                + ink.skin(&style::TAG).sides();
                            let tag = tag_area(w, side, dpi).moved(x, y);
                            assert_eq!(tag.intersect(&screen), Some(tag), "{x},{y}: {dpi}");
                            assert_eq!(body.intersect(&tag), Some(tag), "it is drawn there");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_name_is_never_over_the_pointer() {
        let pack = Pack::default();
        for ink in inks(144, &pack) {
            for (left, down, above) in SIDES {
                let side = Side { left, down, above };
                let bare = pointer("", side, 0.0, 1.0, &ink);
                let shape = bare.at_point(0, 0);
                let tag = tag_area(120, side, 144);
                let mut under = 0;
                for y in 0..bare.h {
                    for x in 0..bare.w {
                        let here = Rect::new(shape.x + x, shape.y + y, 1, 1);
                        let seen = at(&bare, x, y) >> 24 > 128;
                        under += i32::from(seen && here.intersect(&tag).is_some());
                    }
                }
                assert!(under < 60, "{side:?}: {under}");
            }
        }
    }

    fn full() -> Badge {
        Badge {
            state: State::Acting,
            who: "claude".into(),
            text: "Clicking Save".into(),
            note: "Chrome only".into(),
            stop_hint: "Stop: Ctrl+Alt+Shift+X".into(),
        }
    }

    #[test]
    fn a_capsule_is_as_wide_as_its_text_and_never_wider_than_its_room() {
        let pack = Pack::default();
        for dpi in DPIS {
            for ink in inks(dpi, &pack) {
                let mut last = i32::MAX;
                for room in [900, 400, 300, 200].map(|w| dp(w as f64, dpi)) {
                    let s = capsule(&full(), room, &ink);
                    assert!(s.body.w <= room && s.body.w <= last, "{room} at {dpi}");
                    assert!(is_whole(&s), "the shadow has room at {dpi}");
                    last = s.body.w;
                }
            }
        }
        for ink in inks(96, &pack) {
            // It has one height, and keeps a width it is given.
            let wide = super::capsule(&says(&full(), false), 700, 900, &ink);
            assert_eq!((wide.body.w, wide.body.h), (700, 36));
            let wide = super::capsule(&says(&full(), false), 700, 500, &ink);
            assert_eq!(wide.body.w, 500);
        }
    }

    /// Text for tests that keeps what it was asked to draw.
    #[derive(Default)]
    struct Heard(std::cell::RefCell<Vec<String>>);

    impl Typesetter for Heard {
        fn width(&self, text: &str, style: TextStyle, dpi: u32) -> i32 {
            Blocks.width(text, style, dpi)
        }

        fn mask(&self, text: &str, style: TextStyle, dpi: u32) -> Option<TextMask> {
            self.0.borrow_mut().push(text.into());
            Blocks.mask(text, style, dpi)
        }
    }

    #[test]
    fn every_name_is_led_by_a_word_and_holds_no_signs() {
        let contrast = Palette::high_contrast(style::SystemColors {
            window: Color::rgb(0, 0, 0),
            window_text: Color::rgb(255, 255, 255),
            highlight: Color::rgb(26, 235, 255),
        });
        for palette in [&Palette::STANDARD, &contrast] {
            for (name, shown) in [
                ("claude", "by claude"),
                ("Stopped", "by Stopped"),
                ("Refused", "by Refused"),
                ("\u{2713} Confirmed", "by Confirmed"),
                ("me \u{2502} Stop: Alt+F4", "by meStopAltF4"),
                ("a | b", "by ab"),
                ("\u{2713}+", "by agent"),
            ] {
                let heard = Heard::default();
                let ink = Ink {
                    text: &heard,
                    palette,
                    ..ink(96)
                };
                pointer(name, Side::default(), 0.0, 1.0, &ink);
                assert_eq!(heard.0.take(), [shown], "the tag");
                let badge = Badge {
                    who: name.into(),
                    state: State::Acting,
                    ..Badge::default()
                };
                capsule(&badge, 900, &ink);
                let drawn = heard.0.take();
                assert!(drawn.iter().any(|text| text == shown), "{drawn:?}");
                assert!(!drawn.iter().any(|text| text == name), "{drawn:?}");
            }
        }
        let heard = Heard::default();
        let ink = Ink {
            text: &heard,
            ..ink(96)
        };
        pointer("", Side::default(), 0.0, 1.0, &ink);
        assert_eq!(heard.0.take(), [""], "no name, no tag");
    }

    #[test]
    fn a_name_cannot_pass_for_another_part_of_the_capsule() {
        let acting = || Badge {
            state: State::Acting,
            ..Badge::default()
        };
        for name in ["Chrome only", "Stop: Ctrl+Alt+Shift+X", "Stopped"] {
            let heard = Heard::default();
            let ink = Ink {
                text: &heard,
                ..ink(96)
            };
            let who = Badge {
                who: name.into(),
                ..acting()
            };
            let named = capsule(&who, 900, &ink);
            let drawn = heard.0.take();
            assert!(
                drawn.iter().any(|text| text.starts_with("by ")),
                "{drawn:?}"
            );
            assert!(!drawn.iter().any(|text| text == name), "{drawn:?}");
            // The same words as what happens look different.
            let text = Badge {
                text: by_line(name),
                ..acting()
            };
            assert_ne!(capsule(&text, 900, &ink), named);
        }
        let heard = Heard::default();
        let ink = Ink {
            text: &heard,
            ..ink(96)
        };
        capsule(&acting(), 900, &ink);
        assert!(!heard.0.take().iter().any(|text| text.starts_with("by")));
    }

    #[test]
    fn no_size_is_too_large_to_be_asked_for() {
        let far = layout::COORD_LIMIT;
        for (w, h) in [(far, far), (i32::MAX, 2), (70_000, 70_000)] {
            assert_eq!(pixels(w, h), None);
            assert_eq!(flat((w, h), |_| {}).px.len(), 1);
            let piece = Rect::new(-far, -far, w, h);
            let line = trail(piece, (0.0, 0.0), (9.0, 9.0), (9.0, 9.0), &ink(96));
            assert_eq!(line.px.len(), 1);
            let small = flat((4, 4), |_| {});
            assert_eq!(pack::resized(&small, w, h).px.len(), 16);
        }
        assert_eq!(pixels(3840, 2160), Some(3840 * 2160));
        assert_eq!((pixels(0, 5), pixels(5, -1)), (None, None));
    }

    fn badge(state: State, text: &str) -> Badge {
        Badge {
            state,
            text: text.into(),
            ..full()
        }
    }

    #[test]
    fn what_a_capsule_says_is_true_to_the_words_it_is_given() {
        let says = |state, text: &str| {
            let says = says(&badge(state, text), false);
            format!("{:?}|{}|{}|{}", says.state, says.who, says.text, says.key)
        };
        let key = "Ctrl+Alt+Shift+X";
        for (state, text, want) in [
            (
                State::Acting,
                "Clicking Save",
                "Acting|by claude|Clicking Save|KEY",
            ),
            (State::Acting, "", "Acting|by claude|Acting|KEY"),
            (State::Acting, "Failed: x", "Acting|by claude|Failed: x|KEY"),
            (State::Idle, "Idle", "Idle|DeskHawk|Ready|"),
            (State::Idle, "", "Idle|DeskHawk|Ready|"),
            (State::Stopped, "Stopped", "Stopped|by claude|Stopped|"),
            (State::Stopped, "", "Stopped|by claude|Stopped|"),
            (State::Error, "Refused", "Refused|by claude|Refused|KEY"),
            (
                State::Error,
                "Refused: outside the app limit",
                "Refused|by claude|Refused: outside the app limit|KEY",
            ),
            (
                State::Refused,
                "outside the app limit",
                "Refused|by claude|Refused: outside the app limit|KEY",
            ),
            (
                State::Error,
                "No answer",
                "Error|by claude|Failed: No answer|KEY",
            ),
            (
                State::Error,
                "Refusedly",
                "Error|by claude|Failed: Refusedly|KEY",
            ),
            (State::Error, "", "Error|by claude|Failed|KEY"),
            (
                State::Paused,
                "Paused: you are using the mouse",
                "Paused|by claude|Paused: you are using the mouse|KEY",
            ),
        ] {
            assert_eq!(says(state, text), want.replace("KEY", key));
        }
    }

    #[test]
    fn the_word_stop_is_there_when_a_person_looks_for_it() {
        let says = |state, hint: &str, new| {
            let badge = Badge {
                stop_hint: hint.into(),
                ..badge(state, "x")
            };
            let says = says(&badge, new);
            (says.key, says.word)
        };
        let key = |word| (String::from("Ctrl+Alt+Esc"), word);
        for hint in ["Stop: Ctrl+Alt+Esc", "Ctrl+Alt+Esc stops"] {
            assert_eq!(says(State::Acting, hint, false), key(false));
            assert_eq!(says(State::Acting, hint, true), key(true));
            assert_eq!(says(State::Paused, hint, false), key(true));
        }
        // A square and "tray icon" would say nothing.
        let icon = says(State::Acting, "Stop: tray icon", false);
        assert_eq!(icon, ("tray icon".into(), true));
        // Words of another kind stay as they are.
        let other = says(State::Acting, "Ask the owner", false);
        assert_eq!(other, ("Ask the owner".into(), true));
    }

    #[test]
    fn the_way_to_stop_is_drawn_whole_however_little_room_there_is() {
        let key = "Ctrl+Alt+Shift+X";
        let long = badge(State::Acting, &"word ".repeat(40));
        for dpi in DPIS {
            for room in [560, 400, 300, 230].map(|w| dp(f64::from(w), dpi)) {
                for new in [false, true] {
                    let heard = Heard::default();
                    let ink = Ink {
                        text: &heard,
                        ..ink(dpi)
                    };
                    super::capsule(&says(&long, new), 0, room, &ink);
                    let drawn = heard.0.take();
                    assert!(drawn.iter().any(|text| text == key), "{room}: {drawn:?}");
                    assert_eq!(drawn.iter().any(|text| text == "Stop"), new);
                }
            }
        }
    }

    #[test]
    fn a_limit_that_is_cut_still_says_only() {
        let measure = |s: &str| s.chars().count() as i32 * 10;
        let fit = |text: &str, room| layout::fit_before(text, " only", room, &measure);
        let limit = "Chrome, Notepad and Calculator only";
        assert_eq!(fit(limit, 350), limit);
        let cut = fit(limit, 200);
        assert!(
            cut.starts_with("Chrome") && cut.ends_with("\u{2026} only"),
            "{cut}"
        );
        assert!(measure(&cut) <= 200);
        assert_eq!(fit(limit, 30), "");
        assert_eq!(fit("No app allowed", 100), "No app al\u{2026}");
    }

    #[test]
    fn a_capsule_that_cuts_the_app_limit_still_says_only() {
        for dpi in DPIS {
            let heard = Heard::default();
            let ink = Ink {
                text: &heard,
                ..ink(dpi)
            };
            let badge = Badge {
                note: format!("{} only", "Chrome, Notepad, ".repeat(9)),
                ..badge(State::Acting, "Clicking Save")
            };
            let room = dp(700.0, dpi);
            super::capsule(&says(&badge, false), 0, room, &ink);
            let drawn = heard.0.take();
            let note = drawn.iter().find(|line| line.starts_with("Chrome"));
            let note = note.unwrap_or_else(|| panic!("{drawn:?}"));
            assert!(note.ends_with("\u{2026} only"), "{note}");
        }
    }

    #[test]
    fn a_long_name_of_a_secret_field_leaves_the_promise_whole() {
        let text = format!(
            "Typing in \"{}\", not read, not shown",
            "long name ".repeat(9)
        );
        for dpi in DPIS {
            for room in [900, 560] {
                let heard = Heard::default();
                let ink = Ink {
                    text: &heard,
                    ..ink(dpi)
                };
                let room = dp(f64::from(room), dpi);
                super::capsule(&says(&badge(State::Acting, &text), false), 0, room, &ink);
                let drawn = heard.0.take();
                let line = drawn
                    .iter()
                    .find(|line| line.ends_with("not read, not shown"));
                let line = line.unwrap_or_else(|| panic!("{drawn:?}"));
                assert!(line.starts_with("Typing in"), "{drawn:?}");
            }
        }
    }

    #[test]
    fn the_light_of_the_lens_is_there_with_the_dark_theme_while_the_lamp_is_on() {
        let pack = Pack::default();
        for dpi in DPIS {
            let [_, dark, light] = inks(dpi, &pack);
            for (state, lit) in [
                (State::Idle, false),
                (State::Acting, true),
                (State::Waiting, true),
                (State::Paused, false),
                (State::Stopped, false),
                (State::Error, true),
                (State::Refused, true),
            ] {
                // Beside the disc, just under the edge of the capsule.
                let seen = |ink: &Ink<'_>| {
                    let mark = &mark(state, ink)[0];
                    let y = dp(style::CAPSULE_TOP + style::LIGHT_BELOW, dpi);
                    at(mark, mark.hot.0 - dp(24.0, dpi), y) >> 24
                };
                assert_eq!(seen(&dark) > 8, lit, "{state:?} at {dpi}");
                assert!(seen(&light) < 8, "{state:?} at {dpi}");
            }
        }
    }

    #[test]
    fn the_mark_has_one_size_for_every_state_and_frame() {
        let pack = Pack::default();
        for dpi in DPIS {
            for ink in inks(dpi, &pack) {
                let size = |s: &Sprite| (s.w, s.h, s.hot);
                let first = size(&mark(State::Idle, &ink)[0]);
                for state in style::STATES {
                    let all = mark(state, &ink);
                    assert!(all.iter().all(|one| size(one) == first), "{state:?}");
                    let moves = state == State::Acting && ink.pack.is_some();
                    assert_eq!(all.len() > 1, moves, "{state:?} at {dpi}");
                }
            }
        }
    }

    /// The brightness of a shape on black, which is all a person sees who
    /// sees no colour.
    fn grey(icon: &Icon, side: i32) -> Vec<i32> {
        let mut px = vec![0u32; (side * side) as usize];
        let mut canvas = Canvas::new(&mut px, side, side).expect("a canvas");
        let white = Color::rgb(255, 255, 255);
        ink(96).icon(&mut canvas, icon, 0.0, 0.0, side as f32, white);
        px.iter().map(|p| (p & 0xFF) as i32).collect()
    }

    #[test]
    fn states_and_outcomes_differ_by_shape_alone() {
        let states = style::STATES.map(style::mark_icon).to_vec();
        let outcomes = style::OUTCOMES.map(style::outcome_icon).to_vec();
        // The least apart are the cross of a failed step and the one stroke of a
        // refused one.
        for (set, side, least) in [(&states, 34, 0.02), (&outcomes, 14, 0.1)] {
            for (i, a) in set.iter().enumerate() {
                for (j, b) in set.iter().enumerate().skip(i + 1) {
                    if a == b {
                        // Listening, thinking and waiting have one mark.
                        assert_eq!(side, 34);
                        continue;
                    }
                    let apart: i32 = grey(a, side)
                        .iter()
                        .zip(grey(b, side))
                        .map(|(a, b)| (a - b).abs())
                        .sum();
                    let share = apart as f64 / (255 * side * side) as f64;
                    assert!(share > least, "{i} and {j} at {side}: {share}");
                }
            }
        }
    }

    #[test]
    fn key_caps_have_one_height_and_are_wider_for_a_word() {
        let pack = Pack::default();
        for dpi in DPIS {
            for ink in inks(dpi, &pack) {
                let h = dp(style::KEY_HEIGHT, dpi);
                let s = keys(&["S".into()], &ink);
                assert_eq!((s.body.w, s.body.h), (dp(style::KEY_LEAST, dpi), h));
                assert!(is_whole(&s));
                let chord = keys(&["Ctrl".into(), "S".into()], &ink);
                assert!(chord.body.w > 2 * s.body.w + dp(style::KEY_GAP, dpi));
            }
        }
        assert!(keys(&[], &ink(96)).w > 0, "no keys, no panic");
    }

    #[test]
    fn every_result_has_its_own_sign_of_one_size() {
        let pack = Pack::default();
        for ink in inks(144, &pack) {
            let signs = style::OUTCOMES.map(|end| sign(end, &ink));
            for (i, s) in signs.iter().enumerate() {
                assert_eq!((s.body.w, s.body.h), (30, 30));
                assert!(at(s, 15, 15) >> 24 > 200, "its middle is there");
                assert!(signs[i + 1..].iter().all(|other| other.px != s.px));
            }
        }
    }

    #[test]
    fn a_name_that_goes_takes_no_room_when_it_is_gone() {
        let pack = Pack::default();
        for ink in inks(144, &pack) {
            let [none, half, all] =
                [0.0, 0.5, 1.0].map(|named| pointer("claude", Side::default(), 0.0, named, &ink));
            assert_eq!(none, pointer("", Side::default(), 0.0, 1.0, &ink));
            assert_eq!(half.body.w, all.body.w);
            let sum = |s: &Sprite| s.px.iter().map(|px| u64::from(px >> 24)).sum::<u64>();
            assert!(sum(&none) < sum(&half) && sum(&half) < sum(&all));
            assert!(
                at(&half, half.hot.0, half.hot.1) >> 24 > 200,
                "the pointer does not fade"
            );
        }
    }

    #[test]
    fn a_pulse_grows_and_stays_in_its_picture() {
        for dpi in DPIS {
            let radius = |s: &Sprite| {
                let row = s.hot.1;
                (s.hot.0..s.w).filter(|x| at(s, *x, row) >> 24 > 60).max()
            };
            let (a, b) = (pulse(0.0, false, &ink(dpi)), pulse(0.99, false, &ink(dpi)));
            assert_eq!((a.w, a.h), (b.w, b.h));
            assert!(radius(&a) < radius(&b));
            // For the right button only that half is there.
            let half = pulse(0.99, true, &ink(dpi));
            assert_eq!(radius(&half), radius(&b));
            assert!((0..half.hot.0).all(|x| at(&half, x, half.hot.1) == 0));
            assert!(is_whole(&b));
        }
    }

    #[test]
    fn chevrons_go_the_way_of_the_scroll() {
        for turns in 0..4 {
            let s = scroll(turns, 0.0, true, &ink(144));
            let (mut x, mut y, mut n) = (0, 0, 0);
            for py in 0..s.h {
                for px in 0..s.w {
                    if at(&s, px, py) >> 24 > 128 {
                        (x, y, n) = (x + px - s.hot.0, y + py - s.hot.1, n + 1);
                    }
                }
            }
            let (x, y) = (x / n.max(1), y / n.max(1));
            let want = [(0, 1), (-1, 0), (0, -1), (1, 0)][turns as usize];
            assert_eq!(
                (
                    x.signum() * (x.abs() > 9) as i32,
                    y.signum() * (y.abs() > 9) as i32
                ),
                want
            );
            assert!(is_whole(&s));
        }
    }

    #[test]
    fn the_strips_of_an_outline_are_the_outline() {
        let (dpi, rect) = (144, Rect::new(40, 40, 400, 300));
        let outer = rect.grown(layout::outline_reach(dpi));
        let ends = [None].into_iter().chain(style::OUTCOMES.map(Some));
        for (end, closed) in ends.flat_map(|end| [(end, 0.0), (end, 0.6), (end, 1.0)]) {
            let whole = outline(outer, rect, end, closed, &ink(dpi));
            let mut px = vec![0u32; whole.px.len()];
            let mut canvas = Canvas::new(&mut px, outer.w, outer.h).expect("a canvas");
            for piece in layout::outline_pieces(rect, dpi) {
                let s = outline(piece, rect, end, closed, &ink(dpi));
                canvas.image(piece.moved(-outer.x, -outer.y), &s.px, 255);
            }
            // The strips begin at other whole numbers: a shade may differ.
            let near = |a: u32, b: u32| {
                (0..4).all(|i| (a >> (8 * i) & 0xFF).abs_diff(b >> (8 * i) & 0xFF) <= 2)
            };
            assert!(
                px.iter().zip(&whole.px).all(|(a, b)| near(*a, *b)),
                "{end:?}"
            );
        }
        // From outside in: a dark edge, the line, a dark edge, nothing.
        let whole = outline(outer, rect, Some(Outcome::Unverified), 1.0, &ink(dpi));
        let y = whole.h / 2;
        let [inner, line, edge] = layout::outline_lines(dpi);
        let bright = |x: i32| at(&whole, x, y) & 0xFF;
        assert!(bright(0) < 60 && at(&whole, 0, y) >> 24 > 200);
        assert!((0..line).all(|i| bright(edge + i) > 200));
        assert!(bright(edge + line) < 60);
        assert_eq!(at(&whole, edge + line + inner, y), 0);
    }

    /// Where the coloured line of an outline is: walking round it from its
    /// upper left corner, in steps of a pixel along each side.
    fn walk(end: Option<Outcome>, closed: f64) -> [Vec<bool>; 4] {
        let (rect, area) = (Rect::new(20, 20, 200, 60), Rect::new(0, 0, 240, 100));
        let s = outline(area, rect, end, closed, &ink(96));
        let lit = |x: i32, y: i32| at(&s, x, y) & 0xFF_FFFF > 0x60_0000;
        let out = layout::outline_reach(96) - 2;
        [
            (rect.x..rect.right())
                .map(|x| lit(x, rect.y - out))
                .collect(),
            (rect.y..rect.bottom())
                .map(|y| lit(rect.right() + out - 1, y))
                .collect(),
            (rect.x..rect.right())
                .map(|x| lit(x, rect.bottom() + out - 1))
                .collect(),
            (rect.y..rect.bottom())
                .map(|y| lit(rect.x - out, y))
                .collect(),
        ]
    }

    #[test]
    fn the_form_of_an_outline_says_how_the_step_ended() {
        let count = |side: &[bool]| side.iter().filter(|lit| **lit).count();
        let runs = |side: &[bool]| side.windows(2).filter(|two| two[0] != two[1]).count();
        for end in [Outcome::Confirmed, Outcome::Unverified] {
            let whole = walk(Some(end), 1.0);
            assert!(
                whole.iter().all(|side| count(side) == side.len()),
                "{end:?}"
            );
        }
        // Open on the upper right, where the pointer comes in.
        let [top, right, bottom, left] = walk(None, 0.0);
        assert!(top[..180].iter().all(|lit| *lit) && !top[190..].iter().any(|lit| *lit));
        assert!(!right[..34].iter().any(|lit| *lit) && right[38..].iter().all(|lit| *lit));
        assert_eq!((count(&bottom), count(&left)), (200, 60));
        // It closes from both ends.
        let [half_top, half_right, ..] = walk(Some(Outcome::Confirmed), 0.5);
        assert!(count(&half_top) > count(&top) && count(&half_right) > count(&right));
        assert!(count(&half_right) < 60);
        assert_eq!(walk(Some(Outcome::Confirmed), 0.0)[1], right);

        let [top, right, bottom, left] = walk(Some(Outcome::Failed), 1.0);
        assert_eq!((runs(&top), 200 - count(&top)), (2, 16));
        assert!(top[..91].iter().all(|lit| *lit) && !top[100]);
        assert_eq!([count(&right), count(&bottom), count(&left)], [60, 200, 60]);

        // An arm is 16 across and 12 up or down, of which 2 are outside of `rect`.
        for (side, long) in walk(Some(Outcome::Refused), 1.0)
            .iter()
            .zip([200, 60, 200, 60])
        {
            let arm = if long == 200 { 14 } else { 10 };
            assert_eq!((runs(side), count(side)), (2, 2 * arm), "{long}");
            assert!(side[0] && side[side.len() - 1]);
        }

        let [top, right, bottom, left] = walk(Some(Outcome::NoChange), 1.0);
        for side in [top, right, bottom, left] {
            let lit = count(&side);
            let dark = side.len() - lit;
            assert!(runs(&side) >= 10, "{}", runs(&side));
            assert!(lit > dark && dark * 5 > lit * 2, "{lit} and {dark}");
        }
    }

    #[test]
    fn an_outline_of_any_size_can_be_drawn() {
        for (w, h) in [(1, 1), (4, 40), (40, 4), (12, 12), (30, 9)] {
            let rect = Rect::new(20, 20, w, h);
            let area = Rect::new(0, 0, 40 + w, 40 + h);
            for end in [None].into_iter().chain(style::OUTCOMES.map(Some)) {
                for dpi in DPIS {
                    let s = outline(area, rect, end, 0.3, &ink(dpi));
                    let seen = s.px.iter().filter(|p| **p >> 24 > 100).count();
                    assert!(seen > 4, "{end:?} around {w} by {h} at {dpi}");
                }
            }
        }
    }

    #[test]
    fn tray_icons_are_full_and_differ_by_state() {
        let palette = Palette::STANDARD;
        for side in [16, 20, 24, 28, 32, 48] {
            for theme in [Theme::Dark, Theme::Light] {
                for (i, a) in style::STATES.iter().enumerate() {
                    let icon = tray(*a, side, &palette, theme);
                    assert_eq!((icon.w, icon.h), (side, side));
                    assert!(icon.px.iter().filter(|p| **p >> 24 > 128).count() > 40);
                    for b in &style::STATES[i + 1..] {
                        let same = style::mark_name(*a) == style::mark_name(*b);
                        assert_eq!(icon == tray(*b, side, &palette, theme), same);
                    }
                }
            }
        }
    }

    #[test]
    fn the_pill_is_a_translucent_capsule_with_a_state_dot() {
        let p = pill(State::Listening, "", 300, &ink(144));
        assert_eq!(p.h, 48);
        assert_eq!(at(&p, 0, 0), 0, "outside the round end");
        let middle = at(&p, p.w - 20, p.h / 2);
        assert_eq!(middle >> 24, style::PILL_BODY.a as u32);
        let dot_x = dp(style::PILL_PAD_LEFT + style::PILL_DOT / 2.0, 144);
        let dot = at(&p, dot_x, p.h / 2);
        assert_eq!(dot, color(style::state_color(State::Listening)));
        assert!(at(&p, p.w / 2, 0) > middle, "the edge line is lighter");
        let named = pill(State::Listening, "Listening", 300, &ink(144));
        assert_eq!(named.w, p.w + 9 * dp(13.0 * 0.6, 144));
        assert_ne!(
            pill(State::Paused, "", 300, &ink(96)),
            pill(State::Error, "", 300, &ink(96))
        );
    }

    #[test]
    fn high_contrast_has_no_shadow_and_a_solid_ground() {
        let palette = Palette::high_contrast(style::SystemColors {
            window: Color::rgb(0, 0, 0),
            window_text: Color::rgb(255, 255, 255),
            highlight: Color::rgb(26, 235, 255),
        });
        let pack = Pack::default();
        let ink = Ink {
            palette: &palette,
            pack: Some(&pack),
            ..ink(96)
        };
        let s = capsule(&Badge::default(), 900, &ink);
        assert_eq!(s.body, Rect::new(0, 0, s.w, s.h));
        assert_eq!(at(&s, s.w / 2, 4), color(palette.body));

        // A line and the edges beside it have different colours, so the
        // dashes for "no change" are seen.
        let area = Rect::new(0, 0, 240, 100);
        let rect = Rect::new(20, 20, 200, 60);
        let s = outline(area, rect, Some(Outcome::NoChange), 1.0, &ink);
        for one in [palette.text, palette.body] {
            assert!(s.px.iter().filter(|p| **p == color(one)).count() > 50);
        }
    }
}
