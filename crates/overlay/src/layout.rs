//! Geometry with no operating-system calls: rectangles, sizes at a DPI, where
//! everything sits, what the parts of a badge give up when there is no room,
//! and how a line of text is cut to fit.
//!
//! All rectangles and points are physical screen pixels.

use crate::style;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    /// The part both rectangles cover, if any.
    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (r, b) = (
            self.right().min(other.right()),
            self.bottom().min(other.bottom()),
        );
        (r > x && b > y).then(|| Rect::new(x, y, r - x, b - y))
    }

    /// The smallest rectangle that holds both. An empty one adds nothing.
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let (r, b) = (
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        );
        Rect::new(x, y, r - x, b - y)
    }

    /// The same rectangle with `by` more on every side. It can come out empty.
    pub fn grown(&self, by: i32) -> Rect {
        Rect::new(self.x - by, self.y - by, self.w + 2 * by, self.h + 2 * by)
    }

    /// The same size, moved as little as it takes to be inside `area`. One
    /// that is too large keeps to the left and the top.
    pub fn kept_in(&self, area: &Rect) -> Rect {
        Rect::new(
            self.x.min(area.right() - self.w).max(area.x),
            self.y.min(area.bottom() - self.h).max(area.y),
            self.w,
            self.h,
        )
    }

    pub fn moved(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// A length in dp as whole pixels at `dpi`.
pub fn dp(length: f64, dpi: u32) -> i32 {
    (length * dpi as f64 / 96.0).round() as i32
}

/// A length in dp as pixels at `dpi`, not rounded.
pub fn dpf(length: f64, dpi: u32) -> f32 {
    (length * dpi as f64 / 96.0) as f32
}

/// The largest coordinate taken from a caller. Anything further out is far
/// off every screen, and keeping to it means pixel arithmetic cannot overflow.
pub const COORD_LIMIT: i32 = 1 << 24;

// ---------------------------------------------------------------- monitors

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    /// The system's handle for the monitor, as a number.
    pub id: isize,
    pub rect: Rect,
    /// `rect` without the taskbar and other docked bars.
    pub work: Rect,
    pub dpi: u32,
    pub primary: bool,
}

/// The monitor that holds a point, or the nearest one.
pub fn monitor_at(monitors: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
    monitors.iter().min_by_key(|m| {
        let dx = (m.rect.x - x).max(x - (m.rect.right() - 1)).max(0) as i64;
        let dy = (m.rect.y - y).max(y - (m.rect.bottom() - 1)).max(0) as i64;
        dx * dx + dy * dy
    })
}

/// The rectangle that holds every monitor.
pub fn whole_screen(monitors: &[Monitor]) -> Rect {
    monitors
        .iter()
        .fold(Rect::default(), |all, monitor| all.union(&monitor.rect))
}

/// True when the monitors are where and what they were. Only the room that a
/// docked bar takes can be another.
pub fn same_screens(a: &[Monitor], b: &[Monitor]) -> bool {
    let screen = |m: &Monitor| (m.id, m.rect, m.dpi);
    a.iter().map(screen).eq(b.iter().map(screen))
}

/// A window's area, without the last row of pixels when it would cover a
/// monitor. A window that covers a monitor edge to edge is taken for a
/// full-screen app by the shell and by display drivers, and they change how
/// the desktop behaves under one. The overlay's windows are small, so this
/// only matters on a very small monitor.
pub fn short_of_a_monitor(window: Rect, monitors: &[Monitor]) -> Rect {
    let covers = |m: &Monitor| window.intersect(&m.rect) == Some(m.rect);
    if monitors.iter().any(covers) {
        Rect::new(window.x, window.y, window.w, window.h - 1)
    } else {
        window
    }
}

// ----------------------------------------------------------------- pointer

/// The radius of the click ring, in pixels, at `progress` 0 to 1 of its run.
pub fn pulse_radius(progress: f64, dpi: u32) -> f32 {
    let start = style::PULSE_START_RADIUS;
    let dp = start + (style::PULSE_END_RADIUS - start) * progress.clamp(0.0, 1.0);
    dpf(dp, dpi)
}

// -------------------------------------------------------------------- pill

/// The pill's width for a line of text `text_width` pixels wide.
pub fn pill_width(text_width: i32, dpi: u32) -> i32 {
    let chrome = dp(
        style::PILL_PAD_LEFT + style::PILL_DOT + style::PILL_GAP + style::PILL_PAD_RIGHT,
        dpi,
    );
    chrome + text_width.max(0)
}

/// The widest line of text the pill has room for on a work area `work_width`
/// pixels wide.
pub fn pill_text_room(work_width: i32, dpi: u32) -> i32 {
    let widest = dp(style::PILL_MAX_WIDTH, dpi).min(work_width - 2 * dp(style::PILL_MARGIN, dpi));
    (widest - pill_width(0, dpi)).max(0)
}

/// Where a pill of `width` sits: bottom centre of the work area.
pub fn pill_rect(work: Rect, width: i32, dpi: u32) -> Rect {
    let height = dp(style::PILL_HEIGHT, dpi);
    let margin = dp(style::PILL_MARGIN, dpi);
    Rect::new(
        work.x + (work.w - width) / 2,
        work.bottom() - margin - height,
        width,
        height,
    )
}

/// Where the bar sits: centred, just above the pill's place.
pub fn bar_rect(work: Rect, dpi: u32) -> Rect {
    let margin = dp(style::PILL_MARGIN, dpi);
    let width = dp(style::BAR_WIDTH, dpi).min(work.w - 2 * margin).max(1);
    let height = dp(style::BAR_HEIGHT, dpi);
    let pill_top = work.bottom() - margin - dp(style::PILL_HEIGHT, dpi);
    Rect::new(
        work.x + (work.w - width) / 2,
        pill_top - dp(style::BAR_GAP, dpi) - height,
        width,
        height,
    )
}

// ------------------------------------------------------------------- badge

/// The widths of the parts of the capsule, in pixels. 0 is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CapsuleWidths {
    pub who: i32,
    /// What happens.
    pub text: i32,
    pub note: i32,
    /// The whole cap with the way to stop.
    pub stop: i32,
}

/// Where each part of a capsule starts, in pixels from its left edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CapsuleParts {
    pub who: i32,
    pub text: i32,
    pub note: i32,
    pub stop: i32,
    pub width: i32,
}

/// Lay the parts out in one line. A part of width 0 takes no space. `pad` is
/// the padding on the left and on the right. The capsule is no narrower than
/// `least`: the way to stop stays at its right end then, and without one all
/// is in the middle.
pub fn capsule_parts(widths: CapsuleWidths, pad: [i32; 2], least: i32, dpi: u32) -> CapsuleParts {
    let mut parts = CapsuleParts::default();
    let mut x = pad[0];
    let mut any = false;
    for (width, gap, place) in [
        (widths.who, 0.0, &mut parts.who),
        (widths.text, style::CAPSULE_WHO_GAP, &mut parts.text),
        (widths.note, style::CAPSULE_NOTE_GAP, &mut parts.note),
    ] {
        if width > 0 {
            x += if any { dp(gap, dpi) } else { 0 };
            *place = x;
            x += width;
            any = true;
        }
    }
    let right = if widths.stop > 0 {
        x += if any { dp(style::STOP_BEFORE, dpi) } else { 0 };
        x += widths.stop;
        dp(style::STOP_RIGHT, dpi)
    } else {
        pad[1]
    };
    let natural = x + right;
    // An even width has the same room on both sides of its middle.
    let natural = natural + natural % 2;
    parts.width = natural.max(least);
    if widths.stop > 0 {
        parts.stop = parts.width - right - widths.stop;
    } else {
        let shift = (parts.width - natural) / 2;
        for place in [&mut parts.who, &mut parts.text, &mut parts.note] {
            *place += shift;
        }
    }
    parts
}

/// The widest a capsule may be on a work area `work_width` pixels wide.
pub fn badge_room(work_width: i32, dpi: u32) -> i32 {
    dp(style::CAPSULE_MAX_WIDTH, dpi).min(work_width - 2 * dp(style::CAPSULE_MARGIN, dpi))
}

/// How much of each part a capsule at most `room` wide shows. What happens is
/// cut first. When little of it would be left, the limit goes, and then the
/// name. The way to stop goes last, and is never cut. The end of what happens
/// that has to stay is `kept` pixels wide.
pub fn capsule_fit(
    natural: CapsuleWidths,
    kept: i32,
    pad: [i32; 2],
    room: i32,
    dpi: u32,
) -> CapsuleWidths {
    // Its width is always even.
    let room = room - room.rem_euclid(2);
    let most = |width: i32, limit: f64| width.min(dp(limit, dpi));
    let full = CapsuleWidths {
        who: most(natural.who, style::CAPSULE_WHO_ROOM),
        text: natural.text,
        note: most(natural.note, style::CAPSULE_NOTE_ROOM),
        stop: natural.stop,
    };
    let no_note = CapsuleWidths { note: 0, ..full };
    let no_name = CapsuleWidths { who: 0, ..no_note };
    let least = natural.text.min(dp(style::CAPSULE_TEXT_LEAST, dpi) + kept);
    let width = |widths: CapsuleWidths| capsule_parts(widths, pad, 0, dpi).width;
    for widths in [full, no_note, no_name] {
        let over = (width(widths) - room).max(0);
        if natural.text - over >= least {
            return CapsuleWidths {
                text: natural.text - over,
                ..widths
            };
        }
    }
    let over = (width(no_name) - room).max(0);
    if over < natural.text {
        return CapsuleWidths {
            text: natural.text - over,
            ..no_name
        };
    }
    let only = CapsuleWidths { text: 0, ..no_name };
    if width(only) <= room {
        only
    } else {
        CapsuleWidths::default()
    }
}

/// Where the badge is: the point under the middle of the mark's disc that is
/// level with the top of the mark's box. It is at the top centre of the work
/// area, or at its bottom centre while a step is at that place.
pub fn badge_at(work: Rect, low: bool, dpi: u32) -> (i32, i32) {
    let y = if low {
        let tall = dp(style::CAPSULE_TOP, dpi) + dp(style::CAPSULE_HEIGHT, dpi);
        work.bottom() - dp(style::BADGE_BOTTOM, dpi) - tall
    } else {
        work.y + dp(style::MARK_TOP, dpi)
    };
    (work.x + work.w / 2, y)
}

/// Whether the badge goes to the bottom of the work area: when less of what it
/// should not lie over is there. `low` is where it is. Once it is at the bottom
/// it stays for as long as anything is at the top, so that it does not go to
/// and fro. Each of `things` has a weight.
pub fn badge_is_low(low: bool, top: Rect, bottom: Rect, things: &[(Rect, u32)]) -> bool {
    let over = |area: Rect| -> u32 {
        let under = things
            .iter()
            .filter(|(it, _)| it.intersect(&area).is_some());
        under.map(|(_, weight)| weight).sum()
    };
    let (above, below) = (over(top), over(bottom));
    if low {
        above > 0 && below <= above
    } else {
        below < above
    }
}

/// The box of the mark of a badge.
pub fn mark_rect((x, y): (i32, i32), dpi: u32) -> Rect {
    let size = dp(style::MARK_BOX, dpi);
    Rect::new(x - dp(style::MARK_CENTRE[0], dpi), y, size, size)
}

/// The capsule of a badge, `w` pixels wide.
pub fn capsule_rect((x, y): (i32, i32), w: i32, dpi: u32) -> Rect {
    let top = y + dp(style::CAPSULE_TOP, dpi);
    Rect::new(x - w / 2, top, w, dp(style::CAPSULE_HEIGHT, dpi))
}

/// Key caps of this size: under the capsule, or over the mark of a badge at
/// the bottom of the screen.
pub fn keys_rect((x, y): (i32, i32), low: bool, (w, h): (i32, i32), dpi: u32) -> Rect {
    let y = if low {
        y - dp(style::CAPTION_MARGIN, dpi) - h
    } else {
        y + dp(style::KEY_TOP, dpi)
    };
    Rect::new(x - w / 2, y, w, h)
}

/// `area` as it is when all that is around `middle` has `share` of its size.
pub fn shrunk(area: Rect, middle: (i32, i32), share: f64) -> Rect {
    let near = |v: i32, m: i32| m + ((v - m) as f64 * share).round() as i32;
    let (x, y) = (near(area.x, middle.0), near(area.y, middle.1));
    let (right, bottom) = (near(area.right(), middle.0), near(area.bottom(), middle.1));
    Rect::new(x, y, (right - x).max(1), (bottom - y).max(1))
}

// ----------------------------------------------------------------- outline

/// How far the outline's lines reach out of the rectangle they are around.
pub fn outline_reach(dpi: u32) -> i32 {
    outline_lines(dpi).iter().sum()
}

/// The widths of the outline's lines, from the inside out: a dark edge, the
/// line, a dark edge. None vanishes.
pub fn outline_lines(dpi: u32) -> [i32; 3] {
    [
        style::OUTLINE_EDGE,
        style::OUTLINE_LINE,
        style::OUTLINE_EDGE,
    ]
    .map(|width| dp(width, dpi).max(1))
}

/// Where the outline of a control at `target` goes, and the DPI it is drawn
/// at. It is kept on the monitor with the middle of the control, so that all
/// of its lines are seen and none is on the monitor beside it. Only a control
/// that really lies on more than one monitor has an outline that does too.
/// `None` when the control is on no monitor.
pub fn outline_place(target: Rect, monitors: &[Monitor]) -> Option<(Rect, u32)> {
    let on = |m: &Monitor| target.intersect(&m.rect);
    let middle = Rect::new(target.x + target.w / 2, target.y + target.h / 2, 1, 1);
    let home = monitors
        .iter()
        .find(|m| m.rect.intersect(&middle).is_some())
        .or_else(|| {
            let shared = |m: &&Monitor| on(m).map_or(0, |part| part.w as i64 * part.h as i64);
            monitors.iter().max_by_key(shared)
        })?;
    on(home)?;
    // A maximised window reaches a few pixels past its monitor on each side.
    let spare = dp(OVERHANG, home.dpi);
    let area = monitors
        .iter()
        .filter(|m| on(m).is_some_and(|part| part.w > spare && part.h > spare))
        .fold(home.rect, |all, m| all.union(&m.rect));
    outline_rect(target, area, home.dpi).map(|rect| (rect, home.dpi))
}

/// How far a window can reach onto the next monitor without being there.
const OVERHANG: f64 = 16.0;

/// The rectangle the outline's inner edge follows for a control at `target`,
/// kept where all of it can be seen. `None` when the control is off screen.
pub fn outline_rect(target: Rect, screen: Rect, dpi: u32) -> Option<Rect> {
    let seen = screen.grown(-outline_reach(dpi));
    let (beside, above) = outline_gaps(target, dpi);
    let around = Rect::new(
        target.x - beside,
        target.y - above,
        target.w + 2 * beside,
        target.h + 2 * above,
    );
    around.intersect(&seen)
}

/// From the edges of a control to the inner edge of its outline: at its sides,
/// and above and below. A low control has the upper and lower lines half
/// inside, so that they do not cross the text above and below it. At its sides
/// they begin right at the edge: its own text can begin and end there, and in a
/// line of text the next word is only a space away.
fn outline_gaps(target: Rect, dpi: u32) -> (i32, i32) {
    let reach = outline_reach(dpi);
    if target.h < dp(style::OUTLINE_ROW, dpi) && target.h > 2 * reach {
        (0, -(reach / 2))
    } else {
        let gap = dp(style::OUTLINE_GAP, dpi);
        (gap, gap)
    }
}

/// How far the middle of a round corner of the outline's line is from both
/// sides of the outline's rectangle, inwards.
fn corner_inset(dpi: u32) -> i32 {
    let out = outline_reach(dpi) as f64 / 2.0;
    let round = dpf(style::OUTLINE_RADIUS, dpi) as f64 * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    (round - out).round() as i32
}

/// Where the pointer is while a control is written in: its tip is on the upper
/// right corner of the outline, which is open there, and it reaches up and out
/// from it. So it is on none of the text.
pub fn writing_place(outline: Rect, dpi: u32) -> (i32, i32) {
    let inset = corner_inset(dpi);
    (outline.right() - 1 - inset, outline.y + inset)
}

/// The windows an outline is drawn in. The middle of an outline is empty, so
/// a large one is four strips: a window over the whole control would cost its
/// area in memory and in the compositor's work.
pub fn outline_pieces(rect: Rect, dpi: u32) -> Vec<Rect> {
    let reach = outline_reach(dpi);
    let outer = rect.grown(reach);
    // Each corner is whole in one strip, also when only corners are drawn.
    let [down, across] = style::OUTLINE_CORNER;
    let band = reach + dp(down.max(across), dpi) + 1;
    if outer.w <= 4 * band || outer.h <= 4 * band {
        return vec![outer];
    }
    let sides = outer.h - 2 * band;
    vec![
        Rect::new(outer.x, outer.y, outer.w, band),
        Rect::new(outer.x, outer.bottom() - band, outer.w, band),
        Rect::new(outer.x, outer.y + band, band, sides),
        Rect::new(outer.right() - band, outer.y + band, band, sides),
    ]
}

/// Where the sign for how a step ended is: its middle just outside the lower
/// right corner of the control, and all of it on `screen`. Neither the pointer
/// nor the opening of the outline is there. The lower line of a low control is
/// on its edge, but the sign stays outside, off the control's own text; a
/// control that is too low even for that gets no sign, see [`has_sign`].
pub fn sign_rect(control: Rect, (w, h): (i32, i32), screen: Rect, dpi: u32) -> Rect {
    let out = dp(style::OUTLINE_GAP, dpi) - corner_inset(dpi);
    let (x, y) = (control.right() + out, control.bottom() + out);
    Rect::new(x - w / 2, y - h / 2, w, h).kept_in(&screen)
}

/// Whether a control is large enough for a sign on its corner. For another one
/// the form of the outline and the capsule say how the step ended.
pub fn has_sign(control: Rect, dpi: u32) -> bool {
    let [w, h] = style::OUTCOME_LEAST.map(|least| dp(least, dpi));
    control.w >= w && control.h >= h
}

// ---------------------------------------------------------- the drag's line

/// How far a line reaches from its middle: the disc it starts with is the
/// widest part.
fn trail_reach(dpi: u32) -> f64 {
    dpf(style::TRAIL_START + style::TRAIL_EDGE, dpi) as f64
}

/// The most windows a line is drawn in.
const TRAIL_PIECES: i32 = 8;
/// About how long the part of a line in one window is, in dp.
const TRAIL_PIECE: f64 = 280.0;

/// The part of a drag's line that is seen on `screen`.
#[derive(Clone, Debug, PartialEq)]
pub struct SeenTrail {
    pub from: (f64, f64),
    /// How far the line has come.
    pub head: (f64, f64),
    /// The windows it is drawn in. They depend on the ends of the drag alone,
    /// not on the head, and none reaches out of the screen.
    pub pieces: Vec<Rect>,
}

/// Cut the line of a drag to the screen. Its ends can be far away, and what is
/// drawn must not grow with that. `None` while nothing of it is on screen.
pub fn trail_on(
    screen: Rect,
    from: (f64, f64),
    head: (f64, f64),
    to: (f64, f64),
    dpi: u32,
) -> Option<SeenTrail> {
    if screen.is_empty() {
        return None;
    }
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    // With this much around the screen a cut end is out of sight.
    let around = 2.0 * trail_reach(dpi) + 4.0;
    let (mut enters, mut leaves) = (0.0f64, 1.0f64);
    for (at, way, low, high) in [
        (from.0, dx, screen.x, screen.right()),
        (from.1, dy, screen.y, screen.bottom()),
    ] {
        let (low, high) = (low as f64 - around, high as f64 + around);
        if way == 0.0 {
            if at < low || at > high {
                return None;
            }
            continue;
        }
        let (a, b) = ((low - at) / way, (high - at) / way);
        enters = enters.max(a.min(b));
        leaves = leaves.min(a.max(b));
    }
    if enters > leaves {
        return None;
    }
    let share = if dx.abs() >= dy.abs() {
        if dx == 0.0 {
            1.0
        } else {
            (head.0 - from.0) / dx
        }
    } else {
        (head.1 - from.1) / dy
    };
    if share < enters {
        return None;
    }
    let at = |share: f64| (from.0 + dx * share, from.1 + dy * share);
    let start = if enters > 0.0 { at(enters) } else { from };
    let end = if leaves < 1.0 { at(leaves) } else { to };
    let head = if share > leaves { end } else { head };
    Some(SeenTrail {
        from: start,
        head,
        pieces: trail_pieces(start, end, dpi)
            .into_iter()
            .map(|piece| piece.intersect(&screen).unwrap_or_default())
            .collect(),
    })
}

/// The windows the line of a drag is drawn in: side by side along the longer
/// way, each only as large as its part of the line, so that a long slanted
/// line does not take a window over most of the screen.
pub fn trail_pieces(from: (f64, f64), to: (f64, f64), dpi: u32) -> Vec<Rect> {
    let reach = trail_reach(dpi) + 1.0;
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let flat = dx.abs() >= dy.abs();
    let (long, short) = if flat { (dx, dy) } else { (dy, dx) };
    let count = if short.abs() < 4.0 * reach {
        1
    } else {
        ((long.abs() / dp(TRAIL_PIECE, dpi) as f64).ceil() as i32).clamp(1, TRAIL_PIECES)
    };
    let (start, across) = if flat { from } else { (from.1, from.0) };
    let (low, high) = (start.min(start + long), start.max(start + long));
    let slope = if long == 0.0 { 0.0 } else { short / long };
    // A slanted line is thicker across than its own width.
    let thick = reach * (1.0 + slope * slope).sqrt() + 1.0;
    let cut = |i: i32| match i {
        0 => (low - reach).floor() as i32,
        i if i == count => (high + reach).ceil() as i32,
        i => (low + (high - low) * i as f64 / count as f64).round() as i32,
    };
    (0..count)
        .map(|i| {
            let (a, b) = (cut(i), cut(i + 1));
            // The ends are round and stay within the line's own height.
            let at = |v: i32| across + ((v as f64).clamp(low, high) - start) * slope;
            let (p, q) = (at(a), at(b));
            let near = (p.min(q) - thick).floor() as i32;
            let far = (p.max(q) + thick).ceil() as i32;
            if flat {
                Rect::new(a, near, b - a, far - near)
            } else {
                Rect::new(near, a, far - near, b - a)
            }
        })
        .collect()
}

// --------------------------------------------------------------- key caps

/// The keys of a chord with the names on their caps: "ctrl+shift+s" is Ctrl,
/// Shift and S. A space separates two chords pressed one after the other.
pub fn key_names(chord: &str) -> Vec<String> {
    let mut names = Vec::new();
    for part in join_two_word_keys(chord).split_whitespace() {
        let mut rest = part;
        while !rest.is_empty() && names.len() < MOST_KEYS {
            // The key itself can be "+", as in "ctrl++".
            let end = rest
                .char_indices()
                .skip(1)
                .find(|(_, c)| *c == '+')
                .map_or(rest.len(), |(at, _)| at);
            names.push(key_name(&rest[..end]));
            rest = rest[end..].strip_prefix('+').unwrap_or("");
        }
    }
    // Held keys in the order of the keyboard, for a single chord.
    let held = names.len().saturating_sub(1);
    if !chord.trim().contains(' ') {
        names[..held].sort_by_key(|name| {
            let order = ["Ctrl", "Alt", "Shift", "Win"];
            order.iter().position(|key| key == name).unwrap_or(4)
        });
    }
    names
}

const MOST_KEYS: usize = 8;

/// "Page Up" is one key, however it is written.
fn join_two_word_keys(chord: &str) -> String {
    let mut chord = chord.to_lowercase();
    for (words, key) in [
        ("page up", "pageup"),
        ("page down", "pagedown"),
        ("caps lock", "capslock"),
        ("print screen", "printscreen"),
        (" + ", "+"),
    ] {
        chord = chord.replace(words, key);
    }
    chord
}

fn key_name(key: &str) -> String {
    let name = match key {
        "ctrl" | "control" => "Ctrl",
        "shift" => "Shift",
        "alt" | "option" => "Alt",
        "win" | "windows" | "super" | "meta" | "cmd" => "Win",
        "enter" | "return" => "Enter",
        "esc" | "escape" => "Esc",
        "tab" => "Tab",
        "space" => "Space",
        "backspace" => "Backspace",
        "delete" | "del" => "Del",
        "insert" | "ins" => "Ins",
        "home" => "Home",
        "end" => "End",
        "pageup" | "pgup" => "PgUp",
        "pagedown" | "pgdn" => "PgDn",
        "left" => "\u{2190}",
        "up" => "\u{2191}",
        "right" => "\u{2192}",
        "down" => "\u{2193}",
        "plus" => "+",
        "minus" => "-",
        "comma" => ",",
        "period" | "dot" => ".",
        "capslock" => "Caps",
        "printscreen" | "prtsc" => "PrtSc",
        "menu" | "apps" => "Menu",
        // A letter, a digit, a sign, F5: in capitals. Anything longer only
        // begins with one.
        _ if key.chars().count() <= 3 => return key.to_uppercase(),
        _ => {
            let mut letters = key.chars();
            let first = letters.next().into_iter().flat_map(char::to_uppercase);
            return first.chain(letters.take(11)).collect();
        }
    };
    name.to_string()
}

/// An opacity of 0 to 1 as a byte.
pub fn opacity_byte(opacity: f64) -> u8 {
    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

// -------------------------------------------------------------------- text

pub const ELLIPSIS: &str = "\u{2026}";

/// The most characters of a status line that are looked at.
pub const MAX_LINE_CHARS: usize = 240;
/// The most characters of any text that are read at all. A text can be of any
/// length and nothing but blanks, and it is read on the caller's thread.
const MOST_READ: usize = 64 * MAX_LINE_CHARS;
/// The most characters of the name of who is acting.
pub const MAX_NAME_CHARS: usize = 24;
/// What is shown for a name with nothing in it that can be shown.
pub const NO_NAME: &str = "agent";

/// The name a caller gives itself, as it may be shown: one word of letters,
/// digits, hyphens and underscores. Nothing checks such a name, and with a
/// sign or a space it could look like a part of the overlay that says
/// something else. A list of what looks like a sign has no end, so what may
/// stay is listed: see [`is_letter`]. One accent may follow a letter. An empty
/// name stays empty.
pub fn plain_name(name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    let mut plain = String::new();
    let mut takes_accent = false;
    let kept = name.chars().take(MOST_READ).filter(|c| {
        let accent = takes_accent && is_accent(*c);
        // What is left out does not come between a letter and its accent.
        let stays = is_letter(*c) || c.is_ascii_digit() || matches!(c, '-' | '_');
        if stays || accent {
            takes_accent = is_letter(*c);
        }
        stays || accent
    });
    plain.extend(kept.take(MAX_NAME_CHARS));
    if plain.is_empty() {
        NO_NAME.into()
    } else {
        plain
    }
}

/// A letter that may be in a name: basic Latin, Latin-1, Latin Extended-A and
/// B, basic Greek and basic Cyrillic. Not among them are the two raised
/// letters, the times and division signs, and the clicks, which look like
/// bars and an exclamation mark.
fn is_letter(c: char) -> bool {
    matches!(c,
        'A'..='Z' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{1BF}'
        | '\u{1C4}'..='\u{24F}'
        | '\u{386}' | '\u{388}'..='\u{38A}' | '\u{38C}' | '\u{38E}'..='\u{3A1}'
        | '\u{3A3}'..='\u{3CE}'
        | '\u{400}'..='\u{45F}')
}

/// An accent that languages write over or under a letter. The other marks of
/// that block strike the letter through, or are not seen.
fn is_accent(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{314}' | '\u{31B}' | '\u{323}'..='\u{331}')
}

/// True for a character that draws nothing, or that turns the direction of
/// the text around it. A text could hide or reorder words with it.
fn unseen(c: char) -> bool {
    matches!(u32::from(c),
        0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x2800 | 0x3164 | 0xFFA0
        | 0xFEFF
        | 0x180B..=0x180F
        | 0x200B..=0x200F
        | 0x202A..=0x202E
        | 0x2060..=0x206F
        | 0xFE00..=0xFE0F
        | 0xFFF9..=0xFFFB
        | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A
        | 0xE0000..=0xE0FFF)
}

/// Any text as one line: line breaks, tabs and control characters become
/// spaces, runs of spaces become one, and the ends are trimmed. Characters
/// that are not seen or that reorder the text are left out. Of a very long
/// text only the beginning is read.
pub fn one_line(text: &str) -> String {
    let mut line = String::new();
    let mut count = 0;
    let mut gap = false;
    for c in text.chars().take(MOST_READ).filter(|c| !unseen(*c)) {
        if c.is_whitespace() || c.is_control() {
            gap = true;
            continue;
        }
        if gap && count > 0 {
            line.push(' ');
            count += 1;
        }
        gap = false;
        line.push(c);
        count += 1;
        if count >= MAX_LINE_CHARS {
            break;
        }
    }
    line
}

/// `text` if it is at most `room` wide, or else its longest beginning that
/// fits with an ellipsis after it. `measure` gives the width of a string.
///
/// A cut never falls before a combining mark, a variation selector or a
/// joiner, so an accented letter or a joined emoji is kept whole or dropped
/// whole.
pub fn fit_text(text: &str, room: i32, measure: &dyn Fn(&str) -> i32) -> String {
    if measure(text) <= room {
        return text.to_string();
    }
    let cuts: Vec<usize> = text
        .char_indices()
        .filter(|(at, c)| !clings(*c) && !text[..*at].ends_with('\u{200D}'))
        .map(|(at, _)| at)
        .collect();
    let cut_at = |i: usize| format!("{}{ELLIPSIS}", text[..cuts[i]].trim_end());
    // Find the longest beginning that fits. Width grows with length, so this
    // is a binary search; the loop after it covers a font where it does not.
    let (mut low, mut high) = (0, cuts.len());
    while high - low > 1 {
        let mid = (low + high) / 2;
        if measure(&cut_at(mid)) <= room {
            low = mid;
        } else {
            high = mid;
        }
    }
    while low > 0 && measure(&cut_at(low)) > room {
        low -= 1;
    }
    let fitted = if cuts.is_empty() {
        ELLIPSIS.to_string()
    } else {
        cut_at(low)
    };
    if measure(&fitted) <= room {
        fitted
    } else {
        String::new()
    }
}

/// `text` cut to `room` pixels, but not its end when that is `kept`: "only"
/// after a list of apps, or that a text is not read. Without it the rest says
/// something else. Empty when there is no room for both.
pub fn fit_before(text: &str, kept: &str, room: i32, measure: &dyn Fn(&str) -> i32) -> String {
    match text.strip_suffix(kept) {
        Some(rest) if measure(text) > room && room > 0 => {
            let cut = fit_text(rest, room - measure(kept), measure);
            if cut.is_empty() {
                cut
            } else {
                cut + kept
            }
        }
        _ => fit_text(text, room, measure),
    }
}

/// True for a character that belongs to the one before it.
fn clings(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}'      // combining diacritical marks
        | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}'    // combining marks for symbols
        | '\u{FE20}'..='\u{FE2F}'
        | '\u{200D}'                 // zero-width joiner
        | '\u{FE00}'..='\u{FE0F}'    // variation selectors
        | '\u{E0100}'..='\u{E01EF}'
        | '\u{1F3FB}'..='\u{1F3FF}'  // emoji skin tones
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is 10 wide, except marks and joiners, which add nothing.
    fn ten_each(s: &str) -> i32 {
        s.chars().filter(|c| !clings(*c)).count() as i32 * 10
    }

    fn monitor(id: isize, x: i32, y: i32, w: i32, h: i32, dpi: u32) -> Monitor {
        Monitor {
            id,
            rect: Rect::new(x, y, w, h),
            work: Rect::new(x, y, w, h - 48),
            dpi,
            primary: id == 1,
        }
    }

    #[test]
    fn rectangles_intersect_and_join() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.intersect(&b), Some(Rect::new(5, 5, 5, 5)));
        assert_eq!(
            a.intersect(&Rect::new(10, 0, 5, 5)),
            None,
            "touching is not overlapping"
        );
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
        assert_eq!(a.union(&Rect::default()), a);
        assert_eq!(Rect::default().union(&b), b);
    }

    #[test]
    fn sizes_follow_the_dpi() {
        assert_eq!(dp(32.0, 96), 32);
        assert_eq!(dp(32.0, 144), 48);
        assert_eq!(dp(32.0, 192), 64);
        assert_eq!(dp(13.0, 120), 16);
        assert!(pill_width(0, 192) == 2 * pill_width(0, 96));
    }

    #[test]
    fn the_pill_sits_at_the_bottom_centre_of_the_work_area() {
        for dpi in [96, 144, 192] {
            let work = Rect::new(-1920, 0, 1920, 1032);
            let width = pill_width(200, dpi);
            let pill = pill_rect(work, width, dpi);
            assert_eq!(pill.h, dp(32.0, dpi));
            assert_eq!(
                pill.bottom(),
                work.bottom() - dp(16.0, dpi),
                "above the taskbar, with a margin"
            );
            let (left, right) = (pill.x - work.x, work.right() - pill.right());
            assert!((left - right).abs() <= 1, "centred: {left} and {right}");
        }
    }

    #[test]
    fn the_pill_never_outgrows_the_work_area() {
        // A narrow monitor: the room for text shrinks, down to none.
        for work_width in [3000, 500, 300, 40] {
            let room = pill_text_room(work_width, 96);
            let widest = pill_width(room, 96);
            assert!(widest <= dp(style::PILL_MAX_WIDTH, 96));
            assert!(room == 0 || widest <= work_width - 2 * dp(style::PILL_MARGIN, 96));
        }
        assert_eq!(pill_width(pill_text_room(3000, 96), 96), 420);
    }

    #[test]
    fn the_bar_sits_just_above_the_pill() {
        let work = Rect::new(0, 0, 2560, 1392);
        let bar = bar_rect(work, 144);
        let pill = pill_rect(work, pill_width(100, 144), 144);
        assert_eq!(bar.bottom() + dp(style::BAR_GAP, 144), pill.y);
        assert_eq!(bar.w, dp(style::BAR_WIDTH, 144));
        assert_eq!(bar.x - work.x, work.right() - bar.right());
        assert!(bar_rect(Rect::new(0, 0, 300, 600), 96).w <= 300);
    }

    #[test]
    fn a_point_belongs_to_its_monitor_or_the_nearest() {
        let monitors = [
            monitor(1, 0, 0, 2560, 1440, 144),
            monitor(2, 2560, 0, 1920, 1080, 96),
        ];
        assert_eq!(monitor_at(&monitors, 10, 10).map(|m| m.id), Some(1));
        assert_eq!(monitor_at(&monitors, 2560, 500).map(|m| m.id), Some(2));
        assert_eq!(monitor_at(&monitors, 2559, 500).map(|m| m.id), Some(1));
        assert_eq!(
            monitor_at(&monitors, 9000, 500).map(|m| m.id),
            Some(2),
            "off to the right"
        );
        assert_eq!(
            monitor_at(&monitors, -50, -50).map(|m| m.id),
            Some(1),
            "off the top-left corner"
        );
        assert_eq!(monitor_at(&[], 0, 0), None);
    }

    #[test]
    fn the_pulse_grows_from_the_pointer_to_its_end_radius() {
        assert_eq!(pulse_radius(0.0, 96), 4.0);
        assert_eq!(pulse_radius(1.0, 96), 10.0);
        assert_eq!(pulse_radius(5.0, 96), 10.0);
        assert_eq!(pulse_radius(1.0, 192), 20.0);
    }

    #[test]
    fn text_that_fits_is_left_alone() {
        assert_eq!(fit_text("Listening", 90, &ten_each), "Listening");
        assert_eq!(fit_text("", 0, &ten_each), "");
    }

    #[test]
    fn long_text_is_cut_with_an_ellipsis() {
        let cut = fit_text("Opening the settings window", 120, &ten_each);
        assert_eq!(
            cut, "Opening the\u{2026}",
            "the space before the cut is dropped"
        );
        assert!(ten_each(&cut) <= 120);
        let cut = fit_text("abcdefghijklmnopqrstuvwxyz", 100, &ten_each);
        assert_eq!(cut, "abcdefghi\u{2026}");
    }

    #[test]
    fn every_width_gives_the_longest_cut_that_fits() {
        let text = "The quick brown fox jumps over the lazy dog";
        for room in 0..=ten_each(text) + 10 {
            let cut = fit_text(text, room, &ten_each);
            assert!(ten_each(&cut) <= room, "room {room}: {cut:?}");
            if room >= ten_each(text) {
                assert_eq!(cut, text);
            } else if room >= 10 {
                assert!(cut.ends_with(ELLIPSIS), "room {room}: {cut:?}");
                // One more character would not fit, unless a space was dropped.
                assert!(ten_each(&cut) > room - 20, "room {room}: {cut:?}");
            } else {
                assert_eq!(cut, "", "no room even for the ellipsis");
            }
        }
    }

    #[test]
    fn a_cut_keeps_marks_and_joined_emoji_whole() {
        // "e" + combining acute, four times: each pair is one cell wide.
        let accented = "e\u{0301}e\u{0301}e\u{0301}e\u{0301}";
        assert_eq!(
            fit_text(accented, 30, &ten_each),
            "e\u{0301}e\u{0301}\u{2026}"
        );
        // A family emoji is three people held by joiners.
        let family = "ab\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}cd";
        for room in 0..80 {
            let cut = fit_text(family, room, &ten_each);
            let body = cut.trim_end_matches(ELLIPSIS);
            assert!(!body.ends_with('\u{200D}'), "room {room}: {cut:?}");
            assert!(
                !body.contains('\u{1F468}') || body.contains('\u{1F467}'),
                "room {room}: {cut:?}"
            );
        }
    }

    #[test]
    fn a_status_line_is_one_line() {
        assert_eq!(
            one_line("  Saving\r\n\tthe   file \u{7} now  "),
            "Saving the file now"
        );
        assert_eq!(one_line("\n\n"), "");
        let long = "x".repeat(10_000);
        assert_eq!(one_line(&long).chars().count(), MAX_LINE_CHARS);
    }

    #[test]
    fn a_name_is_letters_digits_and_little_else() {
        for (name, plain) in [
            ("claude", "claude"),
            ("codex", "codex"),
            ("Claude Code", "ClaudeCode"),
            ("gpt-5_mini", "gpt-5_mini"),
            ("M\u{FC}ller", "M\u{FC}ller"),
            ("Mu\u{308}ller", "Mu\u{308}ller"),
            ("\u{3A9}mega", "\u{3A9}mega"),
            (
                "\u{411}\u{43E}\u{440}\u{438}\u{441}",
                "\u{411}\u{43E}\u{440}\u{438}\u{441}",
            ),
            ("me | Stop: Alt+F4", "meStopAltF4"),
            ("x \u{FFDC} Alt\u{5341}F4 stops", "xAltF4stops"),
            ("Stop\u{A4FD} Alt\u{5341}F4", "StopAltF4"),
            ("x I Stop Alt F4", "xIStopAltF4"),
            ("by x \u{2D4F} Ctrl.Alt.F4 stops", "byxCtrlAltF4stops"),
            ("\u{2713} Confirmed", "Confirmed"),
            ("  a \r\n\t b  ", "ab"),
            // One accent for a letter, and none by itself.
            ("e\u{301}\u{302}\u{303}", "e\u{301}"),
            ("\u{301}a \u{301}5\u{301}-\u{301}", "a\u{301}5-"),
            ("e\u{323}o\u{31B}", "e\u{323}o\u{31B}"),
            // Marks that strike letters through, and one that is not seen.
            ("a\u{336}b\u{336}c\u{338}", "abc"),
            ("a\u{334}\u{301}", "a\u{301}"),
            ("e\u{34F}\u{301}", "e\u{301}"),
            ("a\u{315}b\u{332}c\u{36F}", "abc"),
            ("\u{2713}\u{2502}:+", NO_NAME),
            ("\u{4E2D}\u{6587}", NO_NAME),
            ("   ", NO_NAME),
            ("", ""),
        ] {
            assert_eq!(plain_name(name), plain, "{name:?}");
            assert_eq!(plain_name(plain), plain, "doing it twice changes nothing");
        }
        for long in ["x".repeat(500), "ab ".repeat(500), "e\u{301}".repeat(500)] {
            assert_eq!(plain_name(&long).chars().count(), MAX_NAME_CHARS);
        }
    }

    #[test]
    fn a_name_has_no_character_that_looks_like_a_sign_or_a_gap() {
        let signs = [
            0x20, 0x2E, 0x3A, 0x2B, 0x7C, 0xA0, 0xAA, 0xB7, 0xBA, 0xD7, 0xF7, 0x1C0, 0x1C1, 0x1C2,
            0x1C3, 0x2B9, 0x2C8, 0x2D0, 0x37E, 0x387, 0x5C0, 0x5D5, 0x627, 0x7CA, 0x964, 0x115F,
            0x16C1, 0x200B, 0x202E, 0x2160, 0x2502, 0x2713, 0x2D4F, 0x3007, 0x3163, 0x3164, 0x4E00,
            0x4E28, 0x5341, 0xA4F2, 0xA4F8, 0xA4FD, 0xA78C, 0xA78F, 0xFE31, 0xFF5C, 0xFFA0, 0xFFDC,
            0xFFE8, 0x10320, 0x1D7CF, 0x1F6D1, 0x20062,
        ];
        for code in signs.into_iter().chain(0x1F170..=0x1F189) {
            let c = char::from_u32(code).expect("a character");
            assert_eq!(plain_name(&format!("a{c}b")), "ab", "{code:#x}");
            assert_eq!(plain_name(&c.to_string()), NO_NAME, "{code:#x}");
        }
        // Whatever comes in, only letters, digits and two signs come out.
        for c in (0..=0x10_FFFF).filter_map(char::from_u32) {
            if !plain_name(&c.to_string()).starts_with(c) {
                continue;
            }
            let ascii = c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
            assert!(ascii || (c.is_alphabetic() && c < '\u{460}'), "{c:?}");
        }
    }

    #[test]
    fn a_huge_text_is_not_read_to_its_end() {
        for filler in [" ", "\u{200B}", "\n"] {
            let huge = filler.repeat(1_000_000);
            assert_eq!(one_line(&format!("{huge}x")), "");
            assert_eq!(plain_name(&format!("{huge}x")), NO_NAME);
        }
    }

    #[test]
    fn characters_that_hide_or_reorder_text_are_left_out() {
        for c in [
            '\u{AD}',
            '\u{61C}',
            '\u{200B}',
            '\u{200D}',
            '\u{200E}',
            '\u{200F}',
            '\u{202A}',
            '\u{202E}',
            '\u{2060}',
            '\u{2066}',
            '\u{2069}',
            '\u{FEFF}',
            '\u{E0041}',
        ] {
            let text = format!("{c}Save{c} {c} as{c}");
            assert_eq!(one_line(&text), "Save as", "{:#x}", c as u32);
            // They do not push the text out of what is looked at either.
            let hidden = format!("Save{}", c.to_string().repeat(5000));
            assert_eq!(one_line(&format!("{hidden}!")), "Save!");
        }
        assert_eq!(one_line("e\u{301}"), "e\u{301}", "an accent stays");
    }

    #[test]
    fn opacity_is_clamped_to_a_byte() {
        assert_eq!(opacity_byte(0.0), 0);
        assert_eq!(opacity_byte(1.0), 255);
        assert_eq!(opacity_byte(0.5), 128);
        assert_eq!(opacity_byte(-3.0), 0);
        assert_eq!(opacity_byte(f64::NAN), 0);
    }

    #[test]
    fn only_a_window_over_a_whole_monitor_is_cut_short() {
        let monitors = [
            monitor(1, 0, 0, 1920, 1080, 96),
            monitor(2, 1920, 0, 800, 600, 96),
        ];
        let over = Rect::new(1900, -5, 900, 700);
        assert_eq!(short_of_a_monitor(over, &monitors).h, 699);
        let part = Rect::new(0, 0, 1920, 1079);
        assert_eq!(short_of_a_monitor(part, &monitors), part);
        assert_eq!(whole_screen(&monitors), Rect::new(0, 0, 2720, 1080));
    }

    const FULL: CapsuleWidths = CapsuleWidths {
        who: 60,
        text: 150,
        note: 80,
        stop: 140,
    };
    const PAD: [i32; 2] = [15, 15];

    fn scaled(widths: CapsuleWidths, dpi: u32) -> CapsuleWidths {
        let s = |v: i32| v * dpi as i32 / 96;
        CapsuleWidths {
            who: s(widths.who),
            text: s(widths.text),
            note: s(widths.note),
            stop: s(widths.stop),
        }
    }

    #[test]
    fn the_parts_of_a_capsule_never_overlap_and_have_their_gaps() {
        for dpi in [96, 120, 144, 192] {
            for (who, text, note, stop) in [
                (0, 60, 0, 0),
                (50, 60, 0, 0),
                (50, 60, 81, 130),
                (0, 61, 0, 130),
                (0, 0, 0, 130),
            ] {
                let widths = CapsuleWidths {
                    who,
                    text,
                    note,
                    stop,
                };
                let pad = PAD.map(|v| dp(v as f64, dpi));
                for least in [0, 900] {
                    let p = capsule_parts(widths, pad, least, dpi);
                    let mut end = pad[0];
                    for (x, w) in [(p.who, who), (p.text, text), (p.note, note)] {
                        if w > 0 {
                            assert!(x >= end, "{widths:?}");
                            end = x + w;
                        }
                    }
                    assert_eq!(p.width % 2, 0);
                    if stop > 0 {
                        assert_eq!(p.stop + stop, p.width - dp(7.0, dpi));
                        assert!(p.stop >= end);
                    } else {
                        let first = if who > 0 { p.who } else { p.text };
                        assert!((first - (p.width - end)).abs() <= 1, "{p:?}");
                    }
                    assert!(p.width >= least);
                }
            }
        }
        let p = capsule_parts(FULL, PAD, 0, 96);
        assert_eq!((p.who, p.text, p.note, p.stop), (15, 82, 242, 337));
        assert_eq!(p.width, 484);
    }

    #[test]
    fn a_capsule_fits_its_room_and_gives_up_the_way_to_stop_last() {
        for dpi in [96, 144, 192] {
            let natural = scaled(FULL, dpi);
            let pad = PAD.map(|v| dp(v as f64, dpi));
            let mut before = (true, true, true);
            for room in (dp(190.0, dpi)..dp(800.0, dpi)).rev() {
                let fit = capsule_fit(natural, 0, pad, room, dpi);
                assert!(capsule_parts(fit, pad, 0, dpi).width <= room, "{room}");
                let has = (fit.note > 0, fit.who > 0, fit.text > 0);
                assert!(has.0 <= before.0 && has.1 <= before.1 && has.2 <= before.2);
                assert!(!has.0 || has.1, "the limit goes before the name");
                assert!(!has.1 || has.2, "the name goes before what happens");
                assert_eq!(fit.stop, natural.stop, "the way to stop is whole");
                before = has;
            }
            assert_eq!(capsule_fit(natural, 0, pad, dp(800.0, dpi), dpi), natural);
        }
        // Far too narrow: no panic, nothing negative.
        assert_eq!(capsule_fit(FULL, 0, PAD, 10, 96), CapsuleWidths::default());
    }

    #[test]
    fn the_badge_has_its_places_in_the_middle_above_and_below() {
        // With the taskbar at the top, the work area starts below it.
        let work = Rect::new(-1920, 48, 1920, 1032);
        for dpi in [96, 120, 144, 192] {
            for low in [false, true] {
                let at = badge_at(work, low, dpi);
                let mark = mark_rect(at, dpi);
                let capsule = capsule_rect(at, 402, dpi);
                assert_eq!(capsule.x - work.x, work.right() - capsule.right());
                let disc = mark.x + dp(style::MARK_CENTRE[0], dpi);
                assert_eq!(disc, capsule.x + capsule.w / 2, "the disc is in the middle");
                let lens = mark.y + dp(style::MARK_CENTRE[1] + style::MARK_DISC / 2.0, dpi);
                assert!(
                    (lens - capsule.y - dp(5.0, dpi)).abs() <= 1,
                    "it lies over it"
                );
                let all = mark.union(&capsule);
                assert_eq!(all.intersect(&work), Some(all));
                if low {
                    assert_eq!(work.bottom() - capsule.bottom(), dp(12.0, dpi));
                } else {
                    assert_eq!(mark.y - work.y, dp(6.0, dpi));
                    assert!((capsule.bottom() - work.y - dp(84.0, dpi)).abs() <= 1);
                }
                let keys = keys_rect(at, low, (90, dp(34.0, dpi)), dpi);
                assert_eq!(keys.intersect(&all), None);
                assert_eq!(keys.intersect(&work), Some(keys));
                if !low {
                    assert!((keys.y - work.y - dp(110.0, dpi)).abs() <= 1);
                }
            }
        }
        assert_eq!(badge_room(4000, 96), dp(style::CAPSULE_MAX_WIDTH, 96));
        assert_eq!(badge_room(500, 96), 500 - 32);
    }

    #[test]
    fn what_shrinks_keeps_its_middle() {
        let area = Rect::new(100, 50, 200, 80);
        assert_eq!(shrunk(area, (200, 90), 1.0), area);
        assert_eq!(shrunk(area, (200, 90), 0.5), Rect::new(150, 70, 100, 40));
    }

    #[test]
    fn an_outline_is_around_its_control_and_on_the_screen() {
        let screen = Rect::new(0, 0, 1920, 1080);
        for dpi in [96, 144, 192] {
            let gap = dp(style::OUTLINE_GAP, dpi);
            let button = Rect::new(300, 200, 120, 60);
            assert_eq!(outline_rect(button, screen, dpi), Some(button.grown(gap)));
            // A maximised window reaches a little past the screen.
            let window = Rect::new(-8, -8, 1936, 1096);
            let around = outline_rect(window, screen, dpi).expect("an outline");
            assert_eq!(around.grown(outline_reach(dpi)), screen);
            assert_eq!(outline_rect(Rect::new(3000, 5, 9, 9), screen, dpi), None);
        }
    }

    #[test]
    fn an_outline_stays_on_the_monitor_of_its_control() {
        let big = monitor(1, 0, 0, 2560, 1440, 144);
        let small = monitor(2, 2560, 200, 1920, 1080, 96);
        let both = [big, small];
        let around = |target| {
            outline_place(target, &both).map(|(rect, dpi)| (rect.grown(outline_reach(dpi)), dpi))
        };
        // Windows that fill one of them, also maximised ones, which reach a
        // little onto the other.
        for (m, by) in [(big, 0), (big, 12), (small, 0), (small, 8)] {
            assert_eq!(around(m.rect.grown(by)), Some((m.rect, m.dpi)), "{by}");
        }
        // Controls in the corners.
        for m in both {
            let r = m.rect;
            for (x, y) in [
                (r.x, r.y),
                (r.right() - 60, r.y),
                (r.x, r.bottom() - 30),
                (r.right() - 60, r.bottom() - 30),
            ] {
                let (rect, dpi) = around(Rect::new(x, y, 60, 30)).expect("an outline");
                assert_eq!((rect.intersect(&r), dpi), (Some(rect), m.dpi), "{x},{y}");
            }
        }
        // One that is on both keeps both ends.
        let across = Rect::new(2000, 400, 1200, 500);
        let (rect, _) = around(across).expect("an outline");
        assert!(rect.x < 2000 && rect.right() > 3200);
        assert_eq!(around(Rect::new(2600, 20, 90, 40)), None, "on none");
        assert_eq!(outline_place(across, &[]), None);
    }

    #[test]
    fn a_line_to_a_far_point_takes_no_more_than_the_screen() {
        let far = COORD_LIMIT as f64;
        let screen = Rect::new(-1920, 0, 5760, 2160);
        let points = [
            (960.0, 540.0),
            (30_000.0, 30_000.0),
            (far, far),
            (-far, far),
            (far, -far),
            (-far, -far),
            (far, 700.0),
            (300.0, -far),
        ];
        let mut seen = 0;
        for from in points {
            for to in points.into_iter().filter(|to| *to != from) {
                for dpi in [96, 192] {
                    let Some(trail) = trail_on(screen, from, to, to, dpi) else {
                        continue;
                    };
                    seen += 1;
                    let mut total = 0;
                    for piece in trail.pieces.iter().filter(|piece| !piece.is_empty()) {
                        assert_eq!(piece.intersect(&screen), Some(*piece));
                        total += crate::paint::pixels(piece.w, piece.h).expect("a sane size");
                    }
                    assert!(total < 5760 * 2160 / 3, "{total} for {from:?} {to:?}");
                    for (end, cut) in [(from, trail.from), (to, trail.head)] {
                        let on = Rect::new(end.0 as i32, end.1 as i32, 1, 1);
                        assert_eq!(end == cut, screen.intersect(&on).is_some());
                    }
                }
            }
        }
        assert!(seen > 20, "{seen}");
        let off = trail_on(screen, (0.0, -900.0), (900.0, -900.0), (900.0, -900.0), 96);
        assert_eq!(off, None, "beside the screen");
        let none = Rect::default();
        assert_eq!(trail_on(none, (0.0, 0.0), (9.0, 9.0), (9.0, 9.0), 96), None);
        // On the screen it is the line itself, and none before it comes in.
        let (from, to) = ((10.0, 10.0), (900.0, 400.0));
        let whole = trail_on(screen, from, to, to, 96).expect("a line");
        assert_eq!((whole.from, whole.head), (from, to));
        assert_eq!(whole.pieces, trail_pieces(from, to, 96));
        let (from, to) = ((-far, 500.0), (900.0, 500.0));
        assert_eq!(trail_on(screen, from, (-9000.0, 500.0), to, 96), None);
    }

    #[test]
    fn the_strips_of_a_large_outline_join_and_leave_the_middle_free() {
        let rect = Rect::new(100, 100, 1500, 800);
        let pieces = outline_pieces(rect, 144);
        assert_eq!(pieces.len(), 4);
        for (i, a) in pieces.iter().enumerate() {
            for b in &pieces[i + 1..] {
                assert_eq!(a.intersect(b), None);
            }
        }
        let outer = rect.grown(outline_reach(144));
        let all = pieces.iter().fold(Rect::default(), |all, p| all.union(p));
        assert_eq!(all, outer);
        let area: i32 = pieces.iter().map(|p| p.w * p.h).sum();
        assert!(area < outer.w * outer.h / 5, "a small part of the area");
        assert_eq!(outline_pieces(Rect::new(0, 0, 90, 24), 96).len(), 1);
    }

    #[test]
    fn a_tight_row_has_its_outline_between_the_lines_of_text() {
        let screen = Rect::new(0, 0, 3000, 2000);
        for dpi in [96, 120, 144, 168, 192, 288] {
            let d = |v: f64| dp(v, dpi);
            let row = Rect::new(d(270.0), d(290.0), d(237.0), d(17.0));
            let line = outline_rect(row, screen, dpi).expect("an outline");
            let outer = line.grown(outline_reach(dpi));
            // A row has about three free pixels above and below its text.
            assert!(outer.bottom() - row.bottom() <= d(2.5), "{dpi}: {outer:?}");
            assert!(
                line.y - row.y <= d(2.5) && outer.intersect(&row) == Some(row),
                "{dpi}"
            );
            // Its text can reach its sides, and the next word can be a space
            // away, so there the lines begin right at the edge.
            assert_eq!((line.x, line.right()), (row.x, row.right()));
            // The same up to the limit, and all around from there on.
            for (high, inside) in [(29.0, true), (30.0, false)] {
                let control = Rect::new(d(100.0), d(100.0), d(240.0), d(high));
                let line = outline_rect(control, screen, dpi).expect("an outline");
                assert_eq!(line == control.grown(d(2.0)), !inside, "{high} at {dpi}");
                assert_eq!(line.y > control.y, inside, "{high} at {dpi}");
                assert_eq!(line.bottom() < control.bottom(), inside);
                assert_eq!((line.x, line.w) == (control.x, control.w), inside);
            }
            // So has something that would have no middle left, up to the height
            // at which both lines meet. That one is in pixels.
            let least = 2 * outline_reach(dpi);
            for (high, usual) in [(least, true), (least + 1, false)] {
                let control = Rect::new(500, 500, d(60.0), high);
                let line = outline_rect(control, screen, dpi).expect("an outline");
                assert_eq!(line == control.grown(d(2.0)), usual, "{high} at {dpi}");
                assert_eq!((line.x, line.w) == (control.x, control.w), !usual);
                assert!(line.h > 0, "{high} at {dpi}");
            }
            let dot = Rect::new(500, 500, d(6.0), d(6.0));
            assert_eq!(outline_rect(dot, screen, dpi), Some(dot.grown(d(2.0))));
        }
    }

    #[test]
    fn a_low_or_narrow_control_has_no_sign() {
        for dpi in [96, 120, 144, 192] {
            for (w, h, has) in [
                (100.0, 23.0, true),
                (100.0, 22.0, false),
                (24.0, 40.0, true),
                (23.0, 40.0, false),
                // An ordinary button, lower than what counts as a row.
                (100.0, 28.0, true),
            ] {
                let control = Rect::new(9, 9, dp(w, dpi), dp(h, dpi));
                assert_eq!(has_sign(control, dpi), has, "{w} by {h} at {dpi}");
            }
        }
    }

    #[test]
    fn the_sign_and_the_pen_are_on_corners_and_on_the_screen() {
        let screen = Rect::new(0, 0, 1920, 1080);
        for dpi in [96, 120, 144, 192] {
            let d = |v: f64| dp(v, dpi);
            let field = Rect::new(300, 200, d(240.0), d(24.0));
            let outline = outline_rect(field, screen, dpi).expect("an outline");
            let size = (d(20.0), d(20.0));
            for h in [23.0, 24.0, 29.0, 30.0, 60.0] {
                let control = Rect { h: d(h), ..field };
                let sign = sign_rect(control, size, screen, dpi);
                let middle = (sign.x + sign.w / 2, sign.y + sign.h / 2);
                // As far out for a low control as for a high one.
                let corner = (control.right() + d(2.0), control.bottom() + d(2.0));
                assert!((middle.0 - corner.0).abs() <= 1, "{h} at {dpi}");
                assert!((middle.1 - corner.1).abs() <= 1, "{h} at {dpi}");
            }
            let sign = sign_rect(field, size, screen, dpi);
            assert!(
                sign.right() - field.right() <= d(13.0),
                "it ends before what is beside it"
            );
            let (x, y) = writing_place(outline, dpi);
            assert!((x - outline.right()).abs() <= d(1.0) && (y - outline.y).abs() <= d(1.0));
            for edge in [Rect::new(1700, 1000, 220, 80), Rect::new(0, 0, 1920, 1080)] {
                let outline = outline_rect(edge, screen, dpi).expect("an outline");
                let sign = sign_rect(edge, size, screen, dpi);
                assert_eq!(sign.intersect(&screen), Some(sign));
                let (x, y) = writing_place(outline, dpi);
                assert!(screen.intersect(&Rect::new(x, y, 1, 1)).is_some());
            }
        }
    }

    #[test]
    fn the_pieces_of_a_line_hold_all_of_it_and_never_overlap() {
        let ends = [
            ((100.0, 100.0), (2300.0, 1300.0)),
            ((2300.0, 100.0), (100.0, 900.0)),
            ((500.0, 1400.0), (700.0, 3.0)),
            ((50.0, 50.0), (900.0, 52.0)),
            ((50.0, 50.0), (50.0, 50.0)),
            ((0.0, 0.0), (400.0, 400.0)),
        ];
        for (from, to) in ends {
            for dpi in [96, 192] {
                let pieces = trail_pieces(from, to, dpi);
                assert!(!pieces.is_empty() && pieces.len() <= 8);
                for (i, a) in pieces.iter().enumerate() {
                    for b in &pieces[i + 1..] {
                        assert_eq!(a.intersect(b), None, "{from:?} {to:?}");
                    }
                }
                // Each pixel within the line's width is in some piece.
                let reach = trail_reach(dpi);
                for step in 0..=500 {
                    let t = step as f64 / 500.0;
                    let at = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
                    for turn in 0..16 {
                        let a = turn as f64 / 16.0 * std::f64::consts::TAU;
                        let x = (at.0 + a.cos() * reach).floor() as i32;
                        let y = (at.1 + a.sin() * reach).floor() as i32;
                        assert!(
                            pieces
                                .iter()
                                .any(|p| p.intersect(&Rect::new(x, y, 1, 1)).is_some()),
                            "{x},{y} of {from:?} {to:?} at {dpi}"
                        );
                    }
                }
            }
        }
        let long = trail_pieces((0.0, 0.0), (2500.0, 1400.0), 96);
        let area: i32 = long.iter().map(|p| p.w * p.h).sum();
        assert!(area < 2500 * 1400 / 6, "far less than one window: {area}");
    }

    #[test]
    fn a_chord_becomes_key_caps() {
        let caps = |chord: &str| key_names(chord).join("|");
        assert_eq!(caps("ctrl+shift+s"), "Ctrl|Shift|S");
        assert_eq!(caps("CTRL + S"), "Ctrl|S");
        assert_eq!(caps("ctrl++"), "Ctrl|+");
        assert_eq!(caps("+"), "+");
        assert_eq!(caps("alt+f4"), "Alt|F4");
        assert_eq!(caps("F12"), "F12");
        assert_eq!(caps("enter"), "Enter");
        assert_eq!(caps("escape"), "Esc");
        assert_eq!(caps("left"), "\u{2190}");
        assert_eq!(caps("Ctrl+Page Up"), "Ctrl|PgUp");
        assert_eq!(caps("ctrl+k ctrl+s"), "Ctrl|K|Ctrl|S");
        assert_eq!(caps("win+volumemute"), "Win|Volumemute");
        assert_eq!(caps(""), "");
        assert_eq!(key_names(&"a+".repeat(500)).len(), MOST_KEYS);
    }
}
