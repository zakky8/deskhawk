//! Geometry with no operating-system calls: rectangles, sizes at a DPI, where
//! the pill and the bar sit, what a frame covers, and how a line of text is
//! cut to fit.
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

    /// The square of pixels within `reach` of the pixel at `cx`,`cy`.
    pub fn around(cx: i32, cy: i32, reach: i32) -> Self {
        Self::new(cx - reach, cy - reach, 2 * reach + 1, 2 * reach + 1)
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

/// The area of a monitor the overlay's window covers: all of it but the last
/// row of pixels. A window that covers a monitor edge to edge is taken for a
/// full-screen app by the shell and by display drivers, and they change how
/// the desktop behaves under one.
pub fn surface_rect(monitor: Rect) -> Rect {
    Rect::new(monitor.x, monitor.y, monitor.w, monitor.h - 1)
}

// ----------------------------------------------------------------- pointer

/// How far the pointer's picture reaches from its centre pixel.
pub fn pointer_reach(dpi: u32) -> i32 {
    dpf(pointer_radius(), dpi).ceil() as i32 + 1
}

/// The pointer's outer radius in dp, edge included.
fn pointer_radius() -> f64 {
    style::POINTER_FILL_RADIUS + style::POINTER_RING_WIDTH + style::POINTER_EDGE_WIDTH
}

/// The radius of the click ring, in pixels, at `progress` 0 to 1 of its run.
pub fn pulse_radius(progress: f64, dpi: u32) -> f32 {
    let start = style::POINTER_FILL_RADIUS + style::POINTER_RING_WIDTH;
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

// ------------------------------------------------------------------ frames

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillItem {
    pub rect: Rect,
    pub opacity: u8,
    /// Changes whenever the pill's picture does.
    pub version: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PulseItem {
    pub x: i32,
    pub y: i32,
    pub radius: f32,
    pub opacity: u8,
    pub dpi: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerItem {
    pub x: i32,
    pub y: i32,
    pub opacity: u8,
    pub dpi: u32,
}

/// Everything on screen at one moment, back to front.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub pill: Option<PillItem>,
    pub pulse: Option<PulseItem>,
    pub pointer: Option<PointerItem>,
}

impl Frame {
    /// The screen area of each item: pill, pulse, pointer.
    pub fn areas(&self) -> [Option<Rect>; 3] {
        [
            self.pill.map(|p| p.rect),
            self.pulse.map(|p| {
                let reach = (p.radius + dpf(style::PULSE_WIDTH, p.dpi) / 2.0).ceil() as i32 + 1;
                Rect::around(p.x, p.y, reach)
            }),
            self.pointer
                .map(|p| Rect::around(p.x, p.y, pointer_reach(p.dpi))),
        ]
    }

    /// The screen areas to repaint to go from `shown` to this frame: for each
    /// item that changed, where it was and where it is now.
    pub fn damage(&self, shown: &Frame) -> Vec<Rect> {
        let changed = [
            self.pill != shown.pill,
            self.pulse != shown.pulse,
            self.pointer != shown.pointer,
        ];
        let (now, before) = (self.areas(), shown.areas());
        (0..3)
            .filter(|i| changed[*i])
            .map(|i| {
                now[i]
                    .unwrap_or_default()
                    .union(&before[i].unwrap_or_default())
            })
            .filter(|area| !area.is_empty())
            .collect()
    }
}

/// An opacity of 0 to 1 as a byte.
pub fn opacity_byte(opacity: f64) -> u8 {
    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

// -------------------------------------------------------------------- text

pub const ELLIPSIS: &str = "\u{2026}";

/// The most characters of a status line that are looked at.
pub const MAX_LINE_CHARS: usize = 240;

/// Any text as one line: line breaks, tabs and control characters become
/// spaces, runs of spaces become one, and the ends are trimmed.
pub fn one_line(text: &str) -> String {
    let mut line = String::new();
    let mut count = 0;
    let mut gap = false;
    for c in text.chars() {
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
        assert_eq!(Rect::around(5, 5, 2), Rect::new(3, 3, 5, 5));
    }

    #[test]
    fn sizes_follow_the_dpi() {
        assert_eq!(dp(32.0, 96), 32);
        assert_eq!(dp(32.0, 144), 48);
        assert_eq!(dp(32.0, 192), 64);
        assert_eq!(dp(13.0, 120), 16);
        assert!(pointer_reach(144) > pointer_reach(96));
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
    fn a_surface_leaves_the_last_row_of_its_monitor() {
        let m = Rect::new(2560, -200, 1920, 1080);
        let s = surface_rect(m);
        assert_eq!((s.x, s.y, s.w, s.h), (2560, -200, 1920, 1079));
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
    fn nothing_changed_means_nothing_to_repaint() {
        let frame = Frame {
            pill: Some(PillItem {
                rect: Rect::new(100, 900, 200, 48),
                opacity: 255,
                version: 3,
            }),
            pulse: None,
            pointer: Some(PointerItem {
                x: 50,
                y: 60,
                opacity: 255,
                dpi: 144,
            }),
        };
        assert!(frame.damage(&frame).is_empty());
        assert!(Frame::default().damage(&Frame::default()).is_empty());
    }

    #[test]
    fn a_moved_pointer_repaints_where_it_was_and_where_it_is() {
        let pill = Some(PillItem {
            rect: Rect::new(100, 900, 200, 48),
            opacity: 255,
            version: 3,
        });
        let at = |x| Frame {
            pill,
            pulse: None,
            pointer: Some(PointerItem {
                x,
                y: 60,
                opacity: 255,
                dpi: 96,
            }),
        };
        let damage = at(300).damage(&at(50));
        assert_eq!(damage.len(), 1, "the pill did not change");
        let reach = pointer_reach(96);
        assert_eq!(
            damage[0],
            Rect::new(50 - reach, 60 - reach, 250 + 2 * reach + 1, 2 * reach + 1)
        );
    }

    #[test]
    fn an_item_that_went_away_repaints_its_old_place() {
        let shown = Frame {
            pill: None,
            pulse: None,
            pointer: Some(PointerItem {
                x: 50,
                y: 60,
                opacity: 255,
                dpi: 96,
            }),
        };
        assert_eq!(
            Frame::default().damage(&shown),
            vec![Rect::around(50, 60, pointer_reach(96))]
        );
        let pill = PillItem {
            rect: Rect::new(1, 2, 30, 40),
            opacity: 255,
            version: 1,
        };
        let with_pill = Frame {
            pill: Some(pill),
            ..Frame::default()
        };
        let new_text = Frame {
            pill: Some(PillItem { version: 2, ..pill }),
            ..Frame::default()
        };
        assert_eq!(
            new_text.damage(&with_pill),
            vec![pill.rect],
            "same place, new picture"
        );
    }

    #[test]
    fn the_pulse_grows_from_the_pointer_to_its_end_radius() {
        assert_eq!(pulse_radius(0.0, 96), 9.0);
        assert_eq!(pulse_radius(1.0, 96), 24.0);
        assert_eq!(pulse_radius(5.0, 96), 24.0);
        assert_eq!(pulse_radius(1.0, 192), 48.0);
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
    fn opacity_is_clamped_to_a_byte() {
        assert_eq!(opacity_byte(0.0), 0);
        assert_eq!(opacity_byte(1.0), 255);
        assert_eq!(opacity_byte(0.5), 128);
        assert_eq!(opacity_byte(-3.0), 0);
        assert_eq!(opacity_byte(f64::NAN), 0);
    }
}
