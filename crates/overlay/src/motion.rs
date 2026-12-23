//! Motion as a function of time, with no clock of its own and no
//! operating-system calls. Times are milliseconds on any steady clock; the
//! caller passes the same clock to every call. How long things take is
//! decided in `style.rs`.

use crate::style::{
    outcome_hold_ms, ALIVE_FRAME_MS, ALIVE_ORDER, ALIVE_STEP_MS, BADGE_ENTER_MS, DRAG_EASE,
    DRAG_MAX_MS, DRAG_MIN_MS, DRAG_MS_PER_DP, ENTER, GLIDE_EASE, GLIDE_MAX_MS, GLIDE_MIN_MS,
    GLIDE_MS_PER_DP, HAND_BACK_MS, KEYS_ENTER_MS, LEAVE_MS, OUTCOME_ENTER_MS, OUTLINE_CLOSE_MS,
    OUTLINE_ENTER_MS, POINTER_AFTER_MS, POINTER_ENTER_MS, POINTER_STAY_MS, PULSE_APART_MS,
    PULSE_MS, SCROLL_MS, TRAIL_FADE_MS, TRAIL_HOLD_MS,
};
use crate::Outcome;

/// How progress follows time: the cubic curve that CSS calls
/// `cubic-bezier(x1, y1, x2, y2)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ease {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

impl Ease {
    /// `x1` and `x2` are times, from 0 to 1.
    pub const fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Ease {
        Ease { x1, y1, x2, y2 }
    }

    /// Progress at `t`, 0 to 1 of the time.
    pub fn at(self, t: f64) -> f64 {
        if t.is_nan() || t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        let curve = |a: f64, b: f64, s: f64| {
            let r = 1.0 - s;
            3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
        };
        // Time only grows along the curve, so halving finds the place.
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..40 {
            let mid = (low + high) / 2.0;
            if curve(self.x1, self.x2, mid) < t {
                low = mid;
            } else {
                high = mid;
            }
        }
        curve(self.y1, self.y2, (low + high) / 2.0)
    }
}

/// What the caller and the system ask of all motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    /// Multiplies the time a glide takes.
    pub pace: f64,
    /// Animation effects are off: things appear, stand still and disappear.
    pub still: bool,
}

impl Tempo {
    /// A pace that is not a sensible number counts as the normal one.
    pub fn new(pace: f32, still: bool) -> Tempo {
        let pace = if pace.is_finite() && pace > 0.0 {
            (pace as f64).clamp(0.1, 20.0)
        } else {
            1.0
        };
        Tempo { pace, still }
    }

    /// How long something of this length takes.
    fn of(self, length: f64) -> f64 {
        if self.still {
            0.0
        } else {
            length
        }
    }
}

/// How long a glide over `distance` pixels takes on a monitor at `dpi`, at
/// the normal pace.
pub fn glide_ms(distance: f64, dpi: u32) -> f64 {
    travel_ms(distance, dpi, GLIDE_MIN_MS, GLIDE_MAX_MS, GLIDE_MS_PER_DP)
}

/// The same for a drag.
pub fn drag_ms(distance: f64, dpi: u32) -> f64 {
    travel_ms(distance, dpi, DRAG_MIN_MS, DRAG_MAX_MS, DRAG_MS_PER_DP)
}

fn travel_ms(distance: f64, dpi: u32, least: f64, most: f64, per_dp: f64) -> f64 {
    let dp = distance.abs() * 96.0 / dpi.max(1) as f64;
    (least + dp * per_dp).clamp(least, most)
}

/// The earlier of two moments, where `None` is never.
pub fn sooner(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        _ => a.or(b),
    }
}

/// Something that comes, fast at first, and fades out evenly.
#[derive(Clone, Copy, Debug)]
pub struct Presence {
    /// How long it takes to come.
    enter: f64,
    from: f64,
    to: f64,
    start: f64,
    fade: f64,
    /// When it goes by itself.
    until: Option<f64>,
}

impl Default for Presence {
    fn default() -> Self {
        Presence::new(OUTLINE_ENTER_MS)
    }
}

impl Presence {
    pub const fn new(enter: f64) -> Presence {
        Presence {
            enter,
            from: 0.0,
            to: 0.0,
            start: f64::NEG_INFINITY,
            fade: LEAVE_MS,
            until: None,
        }
    }

    pub const fn badge() -> Presence {
        Presence::new(BADGE_ENTER_MS)
    }

    pub const fn keys() -> Presence {
        Presence::new(KEYS_ENTER_MS)
    }

    pub fn show(&mut self, now: f64, tempo: Tempo) {
        if self.until.is_some() {
            // It was about to go by itself, or is going: carry on from here.
            let from = self.opacity(now);
            *self = Self {
                from,
                to: 0.0,
                start: f64::NEG_INFINITY,
                until: None,
                ..*self
            };
            self.to = from;
            self.head_for(1.0, now, tempo);
            return;
        }
        self.head_for(1.0, now, tempo);
    }

    pub fn hide(&mut self, now: f64, tempo: Tempo) {
        if self.until.is_some_and(|until| now >= until) {
            return;
        }
        self.until = None;
        self.head_for(0.0, now, tempo);
    }

    /// Go by itself at a moment to come.
    pub fn hide_at(&mut self, moment: f64) {
        if self.to > 0.0 {
            self.until = Some(moment);
        }
    }

    /// The same, unless it goes sooner than that.
    fn hide_by(&mut self, moment: f64) {
        self.hide_at(self.until.map_or(moment, |until| until.min(moment)));
    }

    fn head_for(&mut self, to: f64, now: f64, tempo: Tempo) {
        if self.to != to {
            let length = if to > 0.0 { self.enter } else { LEAVE_MS };
            *self = Self {
                enter: self.enter,
                from: self.opacity(now),
                to,
                start: now,
                fade: tempo.of(length),
                until: None,
            };
        }
    }

    /// 0 (gone) to 1 (fully there).
    pub fn opacity(&self, now: f64) -> f64 {
        let t = progress(now - self.start, self.fade);
        let t = if self.to > 0.0 { ENTER.at(t) } else { t };
        let shown = self.from + (self.to - self.from) * t;
        match self.until {
            Some(until) if now >= until => shown * (1.0 - progress(now - until, self.leave())),
            _ => shown,
        }
    }

    /// How long it takes to go. Nothing takes time while things stand still.
    fn leave(&self) -> f64 {
        if self.fade > 0.0 {
            LEAVE_MS
        } else {
            0.0
        }
    }

    /// How far it has come in from nothing, 0 to 1. What goes, or comes back
    /// before it was gone, stays where it is.
    pub fn entered(&self, now: f64) -> f64 {
        if self.to > 0.0 && self.from <= 0.0 {
            ENTER.at(progress(now - self.start, self.fade))
        } else {
            1.0
        }
    }

    /// True once it is shown or on its way in.
    pub fn wanted(&self) -> bool {
        self.to > 0.0 && self.until.is_none()
    }

    /// When the picture changes next: `now` or before while it fades, a later
    /// moment when it will go by itself, `None` when nothing is to come.
    pub fn next(&self, now: f64) -> Option<f64> {
        if now - self.start < self.fade {
            return Some(now);
        }
        match self.until {
            Some(until) if now < until => Some(until),
            Some(until) if now - until < self.leave() => Some(now),
            _ => None,
        }
    }
}

/// How far a run of `length` is after `spent`, 0 to 1.
fn progress(spent: f64, length: f64) -> f64 {
    if length <= 0.0 {
        if spent >= 0.0 {
            1.0
        } else {
            0.0
        }
    } else {
        (spent / length).clamp(0.0, 1.0)
    }
}

/// Something that plays once at a place, such as the ring of a click.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    x: f64,
    y: f64,
    start: f64,
    length: f64,
    still: bool,
}

impl Run {
    /// 0 to 1 of the run, while it plays.
    fn progress(&self, now: f64) -> Option<f64> {
        let t = (now - self.start) / self.length;
        (0.0..1.0).contains(&t).then_some(t)
    }

    fn end(&self) -> f64 {
        self.start + self.length
    }

    fn next(&self, now: f64) -> Option<f64> {
        let end = self.end();
        if now < self.start {
            Some(self.start)
        } else if now >= end {
            None
        } else if self.still {
            Some(end)
        } else {
            Some(now)
        }
    }
}

/// The ring a click sends out, anchored where the click landed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pulse {
    pub x: f64,
    pub y: f64,
    /// 0 to 1 of the ring's run.
    pub progress: f64,
    /// Only the right half of it, for the other mouse button.
    pub right: bool,
    /// It stands there at its full size.
    pub still: bool,
}

/// The most rings of one click: a double click has two.
pub const PULSES: usize = 2;

/// The chevrons of a scroll.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scroll {
    pub x: f64,
    pub y: f64,
    /// Quarter turns clockwise from down.
    pub turns: u8,
    pub progress: f64,
    pub still: bool,
}

/// The line a drag leaves: as far as the pointer has come, or all of it once
/// the pointer is there or was sent on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trail {
    /// Counts the drags, so that two lines are never taken for one.
    pub id: u64,
    pub from: (f64, f64),
    pub head: (f64, f64),
    /// Where the drag is going. The line never leaves the way there.
    pub to: (f64, f64),
    pub opacity: f64,
}

#[derive(Clone, Copy, Debug)]
struct TrailRun {
    id: u64,
    /// When the pointer sets off along the line. Before that there is none.
    begins: f64,
    from: (f64, f64),
    to: (f64, f64),
    /// When all of the line is there: the pointer is at its end, or was sent
    /// elsewhere.
    landed: f64,
    fade: f64,
}

impl TrailRun {
    fn is_over(&self, now: f64) -> bool {
        progress(now - self.landed - TRAIL_HOLD_MS, self.fade) >= 1.0
    }
}

/// How many lines can be seen at a time. A further one takes the place of the
/// oldest.
pub const TRAILS: usize = 4;

/// One way from a point to another.
#[derive(Clone, Copy, Debug)]
struct Leg {
    from: (f64, f64),
    to: (f64, f64),
    start: f64,
    duration: f64,
    ease: Ease,
}

impl Leg {
    fn end(&self) -> f64 {
        self.start + self.duration
    }

    fn position(&self, now: f64) -> (f64, f64) {
        let e = self.ease.at(progress(now - self.start, self.duration));
        if e >= 1.0 {
            return self.to;
        }
        (
            self.from.0 + (self.to.0 - self.from.0) * e,
            self.from.1 + (self.to.1 - self.from.1) * e,
        )
    }
}

/// The tool's pointer: where it is, where it is going, its click ring, the
/// chevrons of a scroll and the line of a drag.
#[derive(Clone, Copy, Debug)]
pub struct Pointer {
    /// The way to the start of a drag, until `leg` begins.
    approach: Option<Leg>,
    leg: Leg,
    /// Until the caller hides it. All the while it knows where it is, so that
    /// it sets off from there for the next step.
    presence: Presence,
    /// It is seen only on its way and for a moment at each place, because
    /// there it lies over what the step is about.
    near: Presence,
    /// The name beside it, which is there on the way.
    name: Presence,
    /// Nobody has seen the name that it has now.
    unread: bool,
    /// The name stays for a moment at this place too.
    named: bool,
    pulses: [Option<Run>; PULSES],
    /// The last click was with the right button.
    right: bool,
    scroll: Option<(Run, u8)>,
    /// The lines of the last drags. Each keeps its place until it has faded.
    lines: [Option<TrailRun>; TRAILS],
    /// Counts the drags.
    drags: u64,
    /// The person has taken over since it was last sent anywhere.
    handed_back: bool,
}

impl Default for Pointer {
    fn default() -> Self {
        Self {
            approach: None,
            leg: Leg {
                from: (0.0, 0.0),
                to: (0.0, 0.0),
                start: 0.0,
                duration: 0.0,
                ease: GLIDE_EASE,
            },
            presence: Presence::new(POINTER_ENTER_MS),
            near: Presence::new(POINTER_ENTER_MS),
            name: Presence::new(POINTER_ENTER_MS),
            unread: true,
            named: false,
            pulses: [None; PULSES],
            right: false,
            scroll: None,
            lines: [None; TRAILS],
            drags: 0,
            handed_back: false,
        }
    }
}

impl Pointer {
    /// Go to a point. A hidden pointer appears there; a shown one glides from
    /// wherever it is now.
    pub fn move_to(&mut self, x: f64, y: f64, now: f64, dpi: u32, tempo: Tempo) {
        let here = self.turn_away(now);
        self.handed_back = false;
        self.approach = None;
        self.leg = if self.presence.opacity(now) > 0.0 {
            glide(here, (x, y), now, dpi, tempo)
        } else {
            self.unread = true;
            glide((x, y), (x, y), now, dpi, STILL)
        };
        self.presence.show(now, tempo);
        self.arrive(now, tempo);
    }

    /// Lead the way that it was just sent on to another point.
    pub fn aim(&mut self, x: f64, y: f64, now: f64, dpi: u32, tempo: Tempo) {
        if !self.presence.wanted() || self.approach.is_some() {
            return;
        }
        let to = (x, y);
        // It appeared at the point, or is not to be seen moving.
        let from = if self.leg.duration > 0.0 {
            self.leg.from
        } else {
            to
        };
        self.leg = glide(from, to, self.leg.start, dpi, tempo);
        self.unread = self.named;
        self.arrive(now, tempo);
    }

    /// Another name is beside it from now on.
    pub fn rename(&mut self) {
        self.unread = true;
    }

    /// It is on its way to a place: be seen until a moment after it is there.
    /// The name is there on the way, and stays as long as the pointer when it
    /// is a new one.
    fn arrive(&mut self, now: f64, tempo: Tempo) {
        self.stay(self.landing(), now, tempo);
        self.named = std::mem::take(&mut self.unread);
        if self.named || now < self.landing() {
            let more = if self.named { POINTER_STAY_MS } else { 0.0 };
            self.name.show(now, tempo);
            self.name.hide_at(self.landing() + more);
        } else {
            self.name.hide(now, tempo);
        }
    }

    /// Be seen for a moment from then on.
    fn stay(&mut self, from: f64, now: f64, tempo: Tempo) {
        self.near.show(now, tempo);
        self.near.hide_at(from + POINTER_STAY_MS);
    }

    /// The step is over: make room for what came of it, as soon as the ring of
    /// a click has been seen.
    pub fn step_ended(&mut self, now: f64) {
        let scroll = self.scroll.iter().map(|(run, _)| run);
        let shown = self.pulses.iter().flatten().chain(scroll);
        let shown = shown.map(Run::end).fold(self.landing(), f64::max);
        self.near.hide_by(shown.max(now + POINTER_AFTER_MS));
    }

    /// A drag, slower, and with a line behind it. It starts where the pointer
    /// was sent before: a pointer that is not there yet goes there first, so
    /// that the line is the way the drag really takes. A pointer that is
    /// hidden, or on its way out, appears at the point with no line, because
    /// it comes from nowhere.
    pub fn drag_to(&mut self, x: f64, y: f64, now: f64, dpi: u32, tempo: Tempo) {
        let to = (x, y);
        let here = self.turn_away(now);
        self.handed_back = false;
        if !self.presence.wanted() {
            self.approach = None;
            self.leg = glide(to, to, now, dpi, STILL);
            self.unread = true;
            self.presence.show(now, tempo);
            self.arrive(now, tempo);
            return;
        }
        let from = self.leg.to;
        let before = self.approach.take();
        if now < self.leg.end() && !tempo.still {
            self.approach = Some(match before {
                // On its way to the start of this drag, by a plain glide.
                None if self.leg.ease == GLIDE_EASE => self.leg,
                _ => glide(here, from, now, dpi, tempo),
            });
        }
        let duration = if tempo.still {
            0.0
        } else {
            drag_ms((x - from.0).hypot(y - from.1), dpi) * tempo.pace
        };
        self.leg = Leg {
            from,
            to,
            start: self.approach.map_or(now, |leg| leg.end()),
            duration,
            ease: DRAG_EASE,
        };
        self.presence.show(now, tempo);
        self.arrive(now, tempo);
        if from != to {
            self.drags += 1;
            let line = TrailRun {
                id: self.drags,
                begins: self.leg.start,
                from,
                to,
                landed: self.leg.end(),
                fade: if tempo.still { 0.0 } else { TRAIL_FADE_MS },
            };
            // A free place, or else that of the oldest line.
            let age = |line: &Option<TrailRun>| {
                line.filter(|line| !line.is_over(now)).map_or(0, |l| l.id)
            };
            if let Some(place) = self.lines.iter_mut().min_by_key(|line| age(line)) {
                *place = Some(line);
            }
        }
    }

    /// Leave the way it is on, and say where that is. The drag was asked for
    /// and is done whether or not the pointer gets to show it, so a line that
    /// is not finished, or not begun, is there as a whole from now on.
    fn turn_away(&mut self, now: f64) -> (f64, f64) {
        let here = self.position(now);
        for line in self.lines.iter_mut().flatten() {
            line.begins = line.begins.min(now);
            line.landed = line.landed.min(now);
        }
        here
    }

    fn landing(&self) -> f64 {
        self.leg.end()
    }

    fn run(&self, now: f64, length: f64, tempo: Tempo) -> Run {
        Run {
            x: self.leg.to.0,
            y: self.leg.to.1,
            start: now.max(self.landing()),
            length,
            still: tempo.still,
        }
    }

    /// Pulse once where the pointer is going. While it glides, the ring waits
    /// for it to land. A click of more than one has two rings, one after the
    /// other. A hidden pointer does not click.
    pub fn click(&mut self, count: u32, right: bool, now: f64, tempo: Tempo) {
        if self.presence.wanted() {
            let first = self.run(now, PULSE_MS, tempo);
            let second = Run {
                start: first.start + PULSE_APART_MS,
                ..first
            };
            self.stay(first.start, now, tempo);
            self.right = right;
            self.pulses = [Some(first), (count > 1 && !tempo.still).then_some(second)];
        }
    }

    /// The person takes over: go to the mark and be gone there. With nothing
    /// moving, or no mark, it only goes. Being told so again before the next
    /// step changes nothing, also when the mark has moved. A caller may have
    /// hidden it just before the first time.
    pub fn hand_back(&mut self, mark: Option<(f64, f64)>, now: f64, tempo: Tempo) {
        if std::mem::replace(&mut self.handed_back, true) {
            return;
        }
        let here = self.position(now);
        let seen = self.opacity(now) > 0.0;
        self.hide(now, tempo);
        if let (Some(to), true, false) = (mark, seen, tempo.still) {
            self.approach = None;
            self.leg = Leg {
                from: here,
                to,
                start: now,
                duration: HAND_BACK_MS,
                ease: GLIDE_EASE,
            };
            self.presence.show(now, tempo);
            self.near.show(now, tempo);
            self.presence.hide_at(now + HAND_BACK_MS - LEAVE_MS);
        }
    }

    /// Show a scroll, in the direction with the larger distance. It waits for
    /// the pointer to land, as a click does.
    pub fn scroll(&mut self, dx: i32, dy: i32, now: f64, tempo: Tempo) {
        let turns = match (dx.unsigned_abs() > dy.unsigned_abs(), dx > 0, dy > 0) {
            (true, false, _) => 1,
            (true, true, _) => 3,
            (false, _, true) => 0,
            (false, _, false) => 2,
        };
        if self.presence.wanted() && (dx, dy) != (0, 0) {
            let run = self.run(now, SCROLL_MS, tempo);
            self.stay(run.start, now, tempo);
            self.scroll = Some((run, turns));
        }
    }

    pub fn hide(&mut self, now: f64, tempo: Tempo) {
        self.presence.hide(now, tempo);
        self.near.hide(now, tempo);
        self.name.hide(now, tempo);
        self.pulses = [None; PULSES];
        self.scroll = None;
        self.lines = [None; TRAILS];
    }

    pub fn position(&self, now: f64) -> (f64, f64) {
        match &self.approach {
            Some(approach) if now < self.leg.start => approach.position(now),
            _ => self.leg.position(now),
        }
    }

    pub fn opacity(&self, now: f64) -> f64 {
        self.presence.opacity(now).min(self.near.opacity(now))
    }

    /// It is seen on its way back after the person took over.
    pub fn is_going_back(&self, now: f64) -> bool {
        self.handed_back && self.opacity(now) > 0.0
    }

    /// How much of its name is there, 0 to 1.
    pub fn name(&self, now: f64) -> f64 {
        self.name.opacity(now)
    }

    /// Where the pointer is going, while it is shown or on its way in.
    pub fn target(&self) -> Option<(f64, f64)> {
        self.presence.wanted().then_some(self.leg.to)
    }

    /// Milliseconds until the pointer is where it is going.
    pub fn eta(&self, now: f64) -> f64 {
        if self.presence.wanted() {
            (self.landing() - now).max(0.0)
        } else {
            0.0
        }
    }

    /// The rings of a click, while they run.
    pub fn pulses(&self, now: f64) -> [Option<Pulse>; PULSES] {
        self.pulses.map(|run| {
            let run = run?;
            run.progress(now).map(|progress| Pulse {
                x: run.x,
                y: run.y,
                progress,
                right: self.right,
                still: run.still,
            })
        })
    }

    /// How far down the pointer is in its dip for a click, 0 to 1.
    pub fn dip(&self, now: f64) -> f64 {
        let depth = |pulse: Pulse| {
            let here = (pulse.x, pulse.y) == self.position(now) && !pulse.still;
            f64::from(here) * (pulse.progress * std::f64::consts::PI).sin()
        };
        let all = self.pulses(now).into_iter().flatten();
        all.map(depth).fold(0.0, f64::max)
    }

    /// The chevrons of a scroll, while they run.
    pub fn scrolling(&self, now: f64) -> Option<Scroll> {
        let (run, turns) = self.scroll?;
        run.progress(now).map(|progress| Scroll {
            x: run.x,
            y: run.y,
            turns,
            progress,
            still: run.still,
        })
    }

    /// The lines of the last drags, until they have faded. A line has the
    /// same place in all frames.
    pub fn trails(&self, now: f64) -> [Option<Trail>; TRAILS] {
        self.lines.map(|line| {
            let run = line.filter(|run| now >= run.begins && !run.is_over(now))?;
            // Only the last drag can still be under way.
            let head = if now < run.landed {
                self.position(now)
            } else {
                run.to
            };
            Some(Trail {
                id: run.id,
                from: run.from,
                head,
                to: run.to,
                opacity: 1.0 - progress(now - run.landed - TRAIL_HOLD_MS, run.fade),
            })
        })
    }

    /// When the picture changes next, as [`Presence::next`] says it.
    pub fn next(&self, now: f64) -> Option<f64> {
        let glide = (now < self.leg.end()).then_some(now);
        let lines = self.lines.iter().flatten().filter_map(|run| {
            let fades = run.landed + TRAIL_HOLD_MS;
            if now < fades {
                Some(fades)
            } else {
                (now - fades < run.fade).then_some(now)
            }
        });
        [
            self.presence.next(now),
            self.near.next(now),
            self.name.next(now),
            self.pulses[0].and_then(|run| run.next(now)),
            self.pulses[1].and_then(|run| run.next(now)),
            self.scroll.and_then(|(run, _)| run.next(now)),
        ]
        .into_iter()
        .chain(lines.map(Some))
        .fold(glide, sooner)
    }
}

/// Things stand still: used for a pointer that appears at a place.
const STILL: Tempo = Tempo {
    pace: 1.0,
    still: true,
};

fn glide(from: (f64, f64), to: (f64, f64), now: f64, dpi: u32, tempo: Tempo) -> Leg {
    // One that is there already has no way to go.
    let duration = if tempo.still || from == to {
        0.0
    } else {
        glide_ms((to.0 - from.0).hypot(to.1 - from.1), dpi) * tempo.pace
    };
    Leg {
        from,
        to,
        start: now,
        duration,
        ease: GLIDE_EASE,
    }
}

/// The outline: there until it is ended or taken away.
#[derive(Clone, Copy, Debug, Default)]
pub struct Outline {
    pub presence: Presence,
    pub outcome: Option<Outcome>,
    /// How far the outline of a confirmed step has closed.
    closing: Blend,
    /// How far the sign for the result has come in.
    sign: Blend,
}

impl Outline {
    /// Be there for a step. One on the control that already has the outline,
    /// `same`, keeps it, so that a quick row of steps does not flicker. For
    /// another control it fades in anew.
    pub fn show(&mut self, same: bool, now: f64, tempo: Tempo) {
        let mut presence = Presence::default();
        if same {
            presence = self.presence;
        }
        presence.show(now, tempo);
        *self = Outline {
            presence,
            ..Outline::default()
        };
    }

    /// Show how the step ended, wait, and go. Nothing without an outline, and
    /// nothing for one that has ended: a step ends once, and the first word
    /// on that stands. `Mail` keeps the same one of two that wait together.
    pub fn end(&mut self, outcome: Outcome, now: f64, tempo: Tempo) {
        if self.presence.wanted() {
            self.outcome = Some(outcome);
            let closes = tempo.of(OUTLINE_CLOSE_MS);
            self.closing.restart(now, closes);
            self.sign.restart(now, tempo.of(OUTCOME_ENTER_MS));
            self.presence
                .hide_at(now + closes + outcome_hold_ms(outcome));
        }
    }

    pub fn closed(&self, now: f64) -> f64 {
        ENTER.at(self.closing.at(now))
    }

    pub fn sign(&self, now: f64) -> f64 {
        ENTER.at(self.sign.at(now))
    }

    pub fn next(&self, now: f64) -> Option<f64> {
        [self.closing.next(now), self.sign.next(now)]
            .into_iter()
            .fold(self.presence.next(now), sooner)
    }
}

/// A number on its way from one value to another.
#[derive(Clone, Copy, Debug, Default)]
pub struct Blend {
    from: f64,
    to: f64,
    start: f64,
    length: f64,
}

impl Blend {
    /// Be on the way to `to` for `length` from now. Going there already
    /// changes nothing.
    pub fn head_for(&mut self, to: f64, now: f64, length: f64) {
        if self.to != to {
            *self = Blend {
                from: self.at(now),
                to,
                start: now,
                length,
            };
        }
    }

    /// Run from 0 to 1, whatever it did before.
    pub fn restart(&mut self, now: f64, length: f64) {
        *self = Blend {
            from: 0.0,
            to: 1.0,
            start: now,
            length,
        };
    }

    pub fn at(&self, now: f64) -> f64 {
        self.from + (self.to - self.from) * progress(now - self.start, self.length)
    }

    /// `now` while it moves, `None` once it is there.
    pub fn next(&self, now: f64) -> Option<f64> {
        (now - self.start < self.length).then_some(now)
    }
}

/// The mark's slow loop while something acts: it goes through a few pictures,
/// each fading into the next, and round again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AliveRun {
    pub start: f64,
}

impl AliveRun {
    /// The two pictures to mix out of `count`, and how far it is towards the
    /// second, 0 to 1 in steps.
    pub fn pose(&self, now: f64, count: usize) -> (usize, usize, f64) {
        let tick = ((now - self.start).max(0.0) / ALIVE_FRAME_MS).floor();
        let at = tick * ALIVE_FRAME_MS / ALIVE_STEP_MS;
        let turn = |step: f64| {
            let step = step as usize % ALIVE_ORDER.len();
            ALIVE_ORDER[step].min(count.saturating_sub(1))
        };
        let step = at.floor() % ALIVE_ORDER.len() as f64;
        (turn(step), turn(step + 1.0), at.fract())
    }

    /// When the next picture is due.
    pub fn next(&self, now: f64) -> f64 {
        let ticks = ((now - self.start).max(0.0) / ALIVE_FRAME_MS).floor();
        self.start + (ticks + 1.0) * ALIVE_FRAME_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: Tempo = Tempo {
        pace: 1.0,
        still: false,
    };
    fn ease_out(t: f64) -> f64 {
        GLIDE_EASE.at(t)
    }

    /// True while each frame is another picture.
    fn moving(next: Option<f64>, now: f64) -> bool {
        next.is_some_and(|at| at <= now)
    }

    impl Pointer {
        fn pulse(&self, now: f64) -> Option<Pulse> {
            self.pulses(now)[0]
        }

        /// The line of the last drag that is seen.
        fn trail(&self, now: f64) -> Option<Trail> {
            let all = self.trails(now).into_iter().flatten();
            all.max_by_key(|line| line.id)
        }
    }

    fn shown_at(x: f64, y: f64) -> Pointer {
        let mut p = Pointer::default();
        p.move_to(x, y, 0.0, 96, NORMAL);
        p
    }

    #[test]
    fn easing_runs_from_nought_to_one_and_never_back() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert_eq!(ease_out(-4.0), 0.0);
        assert_eq!(ease_out(9.0), 1.0);
        let mut last = 0.0;
        for i in 1..=100 {
            let v = ease_out(i as f64 / 100.0);
            assert!(v >= last, "step {i}");
            last = v;
        }
        assert!(ease_out(0.5) > 0.5, "most of the way is covered early");
        assert!(ENTER.at(0.3) > 0.6, "what comes in is there soon");
    }

    #[test]
    fn a_glide_never_takes_more_than_300_ms() {
        assert_eq!((GLIDE_MIN_MS, GLIDE_MAX_MS), (120.0, 300.0));
        assert_eq!(glide_ms(1000.0, 96), 240.0);
        for distance in [0.0, 1.0, 50.0, 400.0, 3000.0, 1e9, f64::INFINITY] {
            for dpi in [0, 96, 144, 288] {
                let ms = glide_ms(distance, dpi);
                assert!(
                    (GLIDE_MIN_MS..=GLIDE_MAX_MS).contains(&ms),
                    "{distance} px at {dpi} dpi: {ms}"
                );
            }
        }
        assert!(
            glide_ms(600.0, 96) > glide_ms(100.0, 96),
            "further takes longer"
        );
        assert_eq!(
            glide_ms(300.0, 96),
            glide_ms(450.0, 144),
            "the same distance on screen"
        );
    }

    #[test]
    fn a_blend_goes_there_once_and_turns_back_without_a_jump() {
        let mut blend = Blend::default();
        assert_eq!((blend.at(0.0), blend.next(0.0)), (0.0, None));
        blend.head_for(1.0, 100.0, 200.0);
        assert_eq!((blend.at(100.0), blend.at(200.0)), (0.0, 0.5));
        blend.head_for(1.0, 200.0, 200.0);
        assert_eq!(blend.at(300.0), 1.0, "it is not started again");
        blend.head_for(0.0, 200.0, 200.0);
        assert_eq!(blend.at(200.0), 0.5);
        assert!(moving(blend.next(399.0), 399.0));
        assert_eq!((blend.at(400.0), blend.next(400.0)), (0.0, None));
        blend.head_for(1.0, 500.0, 0.0);
        assert_eq!((blend.at(500.0), blend.next(500.0)), (1.0, None));
    }

    #[test]
    fn the_loop_goes_there_and_back_and_wakes_seldom() {
        let run = AliveRun { start: 1000.0 };
        let round = ALIVE_STEP_MS * ALIVE_ORDER.len() as f64;
        assert_eq!(round, 3600.0);
        for count in [2, 3, 5] {
            let (mut now, mut wakes, mut last) = (1000.0, 0, 0.0);
            let mut order = Vec::new();
            while now < 1000.0 + round {
                let (a, b, share) = run.pose(now, count);
                assert!(a < count && b < count);
                assert!((0.0..=1.0).contains(&share));
                // No jump: how much of the first picture is seen moves little.
                let first =
                    if a == 0 { 1.0 - share } else { 0.0 } + if b == 0 { share } else { 0.0 };
                if wakes > 0 {
                    assert!((first - last).abs() < 0.1, "{first} after {last}");
                }
                last = first;
                if order.last() != Some(&a) {
                    order.push(a);
                }
                let next = run.next(now);
                assert!(next > now);
                now = next;
                wakes += 1;
            }
            let want: &[usize] = if count == 2 { &[0, 1] } else { &[0, 1, 2, 1] };
            assert_eq!(order, want);
            assert!(wakes as f64 / (round / 1000.0) <= 15.0, "{wakes}");
        }
        assert_eq!(run.pose(5000.0, 1).0, 0, "one picture, no panic");
    }

    #[test]
    fn a_hidden_pointer_appears_at_its_target() {
        let mut p = Pointer::default();
        assert_eq!(p.opacity(0.0), 0.0);
        assert!(!moving(p.next(0.0), 0.0));
        assert_eq!(p.target(), None);
        p.move_to(800.0, 600.0, 1000.0, 96, NORMAL);
        assert_eq!(
            p.position(1000.0),
            (800.0, 600.0),
            "no glide in from nowhere"
        );
        assert_eq!(p.opacity(1000.0), 0.0);
        assert!(p.opacity(1000.0 + POINTER_ENTER_MS / 2.0) > 0.0);
        assert_eq!(p.opacity(1000.0 + POINTER_ENTER_MS), 1.0);
        assert_eq!(p.target(), Some((800.0, 600.0)));
    }

    #[test]
    fn a_shown_pointer_glides_and_lands_exactly() {
        let mut p = shown_at(100.0, 100.0);
        p.move_to(2100.0, 100.0, 500.0, 96, NORMAL);
        assert_eq!(p.position(500.0), (100.0, 100.0));
        let mut last = 100.0;
        for ms in 1..=300 {
            let (x, y) = p.position(500.0 + ms as f64);
            assert!(x >= last && x <= 2100.0 && y == 100.0, "{ms} ms: {x},{y}");
            last = x;
        }
        assert_eq!(p.position(500.0 + GLIDE_MAX_MS), (2100.0, 100.0));
        assert_eq!(p.position(1e12), (2100.0, 100.0));
        assert!(moving(
            p.next(500.0 + GLIDE_MAX_MS - 1.0),
            500.0 + GLIDE_MAX_MS - 1.0
        ));
        let landed = 500.0 + GLIDE_MAX_MS;
        assert!(moving(p.next(landed), landed), "its name goes");
        let rests = landed + LEAVE_MS;
        assert_eq!(p.next(rests), Some(landed + POINTER_STAY_MS));
    }

    #[test]
    fn a_new_target_mid_glide_starts_from_where_the_pointer_is() {
        let mut p = shown_at(0.0, 0.0);
        p.move_to(1000.0, 0.0, 200.0, 96, NORMAL);
        let mid = p.position(260.0);
        assert!(mid.0 > 0.0 && mid.0 < 1000.0);
        p.move_to(0.0, 500.0, 260.0, 96, NORMAL);
        assert_eq!(p.position(260.0), mid, "no jump");
        assert_eq!(p.position(260.0 + GLIDE_MAX_MS), (0.0, 500.0));
    }

    #[test]
    fn a_click_at_rest_pulses_at_once_and_once() {
        let mut p = shown_at(40.0, 50.0);
        assert_eq!(p.pulse(300.0), None);
        p.click(1, false, 300.0, NORMAL);
        assert_eq!(
            p.pulse(300.0),
            Some(Pulse {
                x: 40.0,
                y: 50.0,
                progress: 0.0,
                right: false,
                still: false,
            })
        );
        let half = p.pulse(300.0 + PULSE_MS / 2.0).unwrap();
        assert!((half.progress - 0.5).abs() < 1e-9);
        assert!(moving(
            p.next(300.0 + PULSE_MS - 1.0),
            300.0 + PULSE_MS - 1.0
        ));
        assert_eq!(p.pulse(300.0 + PULSE_MS), None);
        assert_eq!(
            p.next(POINTER_STAY_MS + LEAVE_MS),
            Some(300.0 + POINTER_STAY_MS),
            "asleep until the pointer goes"
        );
        assert_eq!(p.pulse(1e9), None, "it does not come back");
    }

    #[test]
    fn a_click_during_a_glide_pulses_on_landing_at_the_target() {
        let mut p = shown_at(0.0, 0.0);
        p.move_to(5000.0, 0.0, 400.0, 96, NORMAL);
        p.click(1, false, 410.0, NORMAL);
        assert_eq!(p.pulse(410.0), None, "not while it is still on its way");
        assert_eq!(p.pulse(400.0 + GLIDE_MAX_MS - 1.0), None);
        assert_eq!(
            p.pulse(400.0 + GLIDE_MAX_MS),
            Some(Pulse {
                x: 5000.0,
                y: 0.0,
                progress: 0.0,
                right: false,
                still: false,
            })
        );
        // The ring stays where the click landed when the pointer moves on.
        p.move_to(0.0, 0.0, 400.0 + GLIDE_MAX_MS + 10.0, 96, NORMAL);
        let ring = p.pulse(400.0 + GLIDE_MAX_MS + 50.0).unwrap();
        assert_eq!((ring.x, ring.y), (5000.0, 0.0));
    }

    #[test]
    fn a_hidden_pointer_does_not_click() {
        let mut p = Pointer::default();
        p.click(1, false, 10.0, NORMAL);
        assert_eq!(p.pulse(10.0), None);
        assert!(!moving(p.next(10.0), 10.0));
    }

    #[test]
    fn hiding_fades_out_and_then_everything_is_still() {
        let mut p = shown_at(10.0, 10.0);
        p.click(1, false, 300.0, NORMAL);
        p.hide(310.0, NORMAL);
        assert_eq!(p.pulse(320.0), None, "the ring goes with the pointer");
        assert_eq!(p.opacity(310.0), 1.0);
        assert!(p.opacity(310.0 + LEAVE_MS / 2.0) < 1.0);
        assert_eq!(p.opacity(310.0 + LEAVE_MS), 0.0);
        assert!(moving(
            p.next(310.0 + LEAVE_MS - 1.0),
            310.0 + LEAVE_MS - 1.0
        ));
        assert!(
            !moving(p.next(310.0 + LEAVE_MS), 310.0 + LEAVE_MS),
            "nothing left to draw: no more frames"
        );
        assert_eq!(p.target(), None);
    }

    #[test]
    fn showing_again_mid_fade_carries_on_from_the_current_opacity() {
        let mut pill = Presence::default();
        pill.show(0.0, NORMAL);
        pill.hide(1000.0, NORMAL);
        let half = pill.opacity(1000.0 + LEAVE_MS / 2.0);
        assert!((half - 0.5).abs() < 1e-9);
        assert_eq!(pill.entered(1000.0 + LEAVE_MS / 2.0), 1.0);
        pill.show(1000.0 + LEAVE_MS / 2.0, NORMAL);
        assert_eq!(
            pill.opacity(1000.0 + LEAVE_MS / 2.0),
            half,
            "no flash to full or to nothing"
        );
        assert_eq!(pill.opacity(1000.0 + LEAVE_MS * 1.5), 1.0);
        // Asking for what it already does changes nothing.
        let before = pill.opacity(2000.0);
        pill.show(2000.0, NORMAL);
        assert_eq!(pill.opacity(2000.0), before);
        assert!(pill.next(2000.0).is_none());
    }

    #[test]
    fn a_pointer_caught_mid_fade_out_glides_from_where_it_is() {
        let mut p = shown_at(100.0, 100.0);
        p.hide(1000.0, NORMAL);
        p.move_to(900.0, 100.0, 1000.0 + LEAVE_MS / 2.0, 96, NORMAL);
        assert_eq!(p.position(1000.0 + LEAVE_MS / 2.0), (100.0, 100.0));
        assert_eq!(
            p.position(1000.0 + LEAVE_MS / 2.0 + GLIDE_MAX_MS),
            (900.0, 100.0)
        );
        assert_eq!(p.opacity(1000.0 + LEAVE_MS * 2.0), 1.0);
    }

    #[test]
    fn an_ease_passes_through_its_curve() {
        // This one is exactly one minus the cube of what is left.
        let cube = Ease::new(1.0 / 3.0, 1.0, 2.0 / 3.0, 1.0);
        for i in 0..=20 {
            let t = i as f64 / 20.0;
            assert!((cube.at(t) - (1.0 - (1.0 - t).powi(3))).abs() < 1e-6);
        }
        let line = Ease::new(0.3, 0.3, 0.7, 0.7);
        assert!((line.at(0.42) - 0.42).abs() < 1e-6);
        assert_eq!(line.at(f64::NAN), 0.0);
    }

    #[test]
    fn pace_stretches_the_glide_and_the_eta() {
        let slow = Tempo::new(3.0, false);
        let mut p = shown_at(0.0, 0.0);
        p.move_to(5000.0, 0.0, 1000.0, 96, slow);
        assert_eq!(p.eta(1000.0), 3.0 * GLIDE_MAX_MS);
        assert_eq!(p.eta(1000.0 + GLIDE_MAX_MS), 2.0 * GLIDE_MAX_MS);
        assert!(p.position(1000.0 + 2.9 * GLIDE_MAX_MS).0 < 5000.0);
        assert_eq!(p.position(1000.0 + 3.0 * GLIDE_MAX_MS), (5000.0, 0.0));
        assert_eq!(p.eta(1000.0 + 3.0 * GLIDE_MAX_MS), 0.0);
        for odd in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            assert_eq!(Tempo::new(odd, false).pace, 1.0, "{odd}");
        }
    }

    #[test]
    fn a_pointer_that_is_hidden_or_appears_has_no_way_to_go() {
        let mut p = Pointer::default();
        assert_eq!(p.eta(0.0), 0.0);
        p.move_to(500.0, 500.0, 10.0, 96, NORMAL);
        assert_eq!(p.eta(10.0), 0.0, "it appears there");
        p.move_to(0.0, 0.0, 500.0, 96, NORMAL);
        assert!(p.eta(510.0) > 0.0);
        p.hide(520.0, NORMAL);
        assert_eq!(p.eta(520.0), 0.0);
    }

    #[test]
    fn a_drag_draws_a_line_that_stays_and_then_fades() {
        let mut p = shown_at(100.0, 0.0);
        assert_eq!(p.trail(500.0), None);
        p.drag_to(900.0, 0.0, 500.0, 96, NORMAL);
        let landed = 500.0 + drag_ms(800.0, 96);
        let mid = p.trail(500.0 + drag_ms(800.0, 96) / 2.0).expect("a line");
        assert_eq!(mid.from, (100.0, 0.0));
        assert_eq!(mid.head, p.position(500.0 + drag_ms(800.0, 96) / 2.0));
        assert_eq!(mid.opacity, 1.0);
        let whole = p.trail(landed + TRAIL_HOLD_MS).expect("still there");
        assert_eq!((whole.head, whole.opacity), ((900.0, 0.0), 1.0));
        assert_eq!(
            p.next(landed + LEAVE_MS),
            Some(landed + TRAIL_HOLD_MS),
            "no frames while it only stays"
        );
        let half = p
            .trail(landed + TRAIL_HOLD_MS + TRAIL_FADE_MS / 2.0)
            .expect("fading");
        assert!((half.opacity - 0.5).abs() < 1e-9);
        let gone = landed + TRAIL_HOLD_MS + TRAIL_FADE_MS;
        assert_eq!((p.trail(gone), p.next(gone)), (None, None));
    }

    #[test]
    fn a_drag_is_shown_whole_when_the_pointer_is_sent_on() {
        // While the pointer is on its way to the start, just as it gets
        // there, and half way along the line.
        for after in [0.0, 10.0, glide_ms(100.0, 96), 200.0, 300.0] {
            let mut p = shown_at(0.0, 0.0);
            p.move_to(100.0, 0.0, 500.0, 96, NORMAL);
            p.drag_to(900.0, 0.0, 500.0, 96, NORMAL);
            let now = 500.0 + after;
            let here = p.position(now);
            p.move_to(0.0, 700.0, now, 96, NORMAL);
            assert_eq!(p.position(now), here, "the pointer does not jump");
            for later in [0.0, TRAIL_HOLD_MS] {
                let line = p.trail(now + later).expect("a line");
                assert_eq!((line.from, line.head), ((100.0, 0.0), (900.0, 0.0)));
                assert_eq!(line.opacity, 1.0, "{after}");
            }
            assert_eq!(p.trail(now + TRAIL_HOLD_MS + TRAIL_FADE_MS), None);
        }
        // From nowhere there is nothing to draw a line from.
        let mut hidden = Pointer::default();
        hidden.drag_to(50.0, 50.0, 0.0, 96, NORMAL);
        assert_eq!(hidden.trail(1.0), None);
        assert_eq!(hidden.position(1.0), (50.0, 50.0));
    }

    #[test]
    fn a_drag_right_after_a_move_starts_where_the_move_goes() {
        let (start, end) = ((500.0, 300.0), (900.0, 300.0));
        let mut p = shown_at(100.0, 100.0);
        p.move_to(start.0, start.1, 1000.0, 96, NORMAL);
        let there = 1000.0 + p.eta(1000.0);
        p.drag_to(end.0, end.1, 1000.0, 96, NORMAL);
        assert_eq!(p.position(1000.0), (100.0, 100.0), "no jump");
        assert_eq!(p.position(there), start, "it visits the start");
        assert_eq!(p.trail(there - 1.0), None, "no line on the way there");
        let line = p.trail(there + 50.0).expect("a line");
        assert_eq!((line.from, line.to), (start, end));
        assert_eq!(line.head, p.position(there + 50.0));
        let landed = there + drag_ms(400.0, 96);
        assert_eq!(p.eta(1000.0), landed - 1000.0);
        assert_eq!(p.position(landed), end);
        assert!(moving(p.next(there - 1.0), there - 1.0));

        // The same for a pointer that the move makes appear.
        let mut p = Pointer::default();
        p.move_to(start.0, start.1, 0.0, 96, NORMAL);
        p.drag_to(end.0, end.1, 0.0, 96, NORMAL);
        assert_eq!(p.position(0.0), start);
        assert_eq!(p.trail(50.0).expect("a line").from, start);

        // And with nothing moving: the whole line at once.
        let mut p = shown_at(100.0, 100.0);
        p.move_to(start.0, start.1, 1000.0, 96, STILL);
        p.drag_to(end.0, end.1, 1000.0, 96, STILL);
        let line = p.trail(1000.0).expect("a line");
        assert_eq!((line.from, line.head), (start, end));
        assert_eq!((p.position(1000.0), p.eta(1000.0)), (end, 0.0));
    }

    #[test]
    fn a_drag_right_after_a_drag_starts_where_that_one_ends() {
        let mut p = shown_at(0.0, 0.0);
        p.drag_to(1000.0, 0.0, 500.0, 96, NORMAL);
        p.drag_to(1000.0, 800.0, 600.0, 96, NORMAL);
        let there = 600.0 + glide_ms(1000.0 - p.position(600.0).0, 96);
        assert_eq!(p.position(there), (1000.0, 0.0));
        let line = p.trail(there + 50.0).expect("a line");
        assert_eq!((line.from, line.to), ((1000.0, 0.0), (1000.0, 800.0)));
        // The first line is whole from then on, in a place of its own.
        let lines = |at: f64| p.trails(at).map(|line| line.map(|l| (l.from, l.head)));
        let first = Some(((0.0, 0.0), (1000.0, 0.0)));
        assert_eq!(lines(600.0), [first, None, None, None]);
        let both = lines(there + 50.0);
        assert_eq!(
            (both[0], both[1].map(|l| l.0)),
            (first, Some((1000.0, 0.0)))
        );
    }

    #[test]
    fn many_drags_at_once_keep_the_last_lines() {
        let mut p = shown_at(0.0, 0.0);
        for i in 1..=7 {
            p.drag_to(i as f64 * 100.0, 0.0, 500.0 + i as f64, 96, NORMAL);
        }
        p.move_to(0.0, 0.0, 510.0, 96, NORMAL);
        let mut ends: Vec<f64> = p.trails(511.0).iter().flatten().map(|l| l.head.0).collect();
        ends.sort_by(f64::total_cmp);
        assert_eq!(ends, [400.0, 500.0, 600.0, 700.0]);
        assert_eq!(p.next(5000.0), None);
        assert_eq!(p.trails(5000.0), [None; TRAILS]);
    }

    #[test]
    fn a_drag_by_a_pointer_that_is_going_has_no_line() {
        let mut p = shown_at(100.0, 100.0);
        p.hide(1000.0, NORMAL);
        let now = 1000.0 + LEAVE_MS / 2.0;
        p.drag_to(900.0, 100.0, now, 96, NORMAL);
        assert_eq!(p.position(now), (900.0, 100.0), "it appears there");
        assert_eq!(p.eta(now), 0.0);
        assert!((0..2000).all(|ms| p.trail(now + ms as f64).is_none()));
        assert_eq!(p.opacity(now + 2.0 * LEAVE_MS), 1.0);
    }

    #[test]
    fn a_scroll_points_where_it_goes() {
        let turns = |dx, dy| {
            let mut p = shown_at(5.0, 5.0);
            p.scroll(dx, dy, 500.0, NORMAL);
            p.scrolling(510.0).map(|s| s.turns)
        };
        assert_eq!(turns(0, 3), Some(0), "down");
        assert_eq!(turns(-3, 1), Some(1), "left");
        assert_eq!(turns(0, -3), Some(2), "up");
        assert_eq!(turns(3, 0), Some(3), "right");
        assert_eq!(turns(0, 0), None);
        assert_eq!(turns(i32::MIN, i32::MAX), Some(1));
        let mut hidden = Pointer::default();
        hidden.scroll(0, 1, 0.0, NORMAL);
        assert_eq!(hidden.scrolling(1.0), None);
    }

    #[test]
    fn an_ended_outline_waits_and_then_goes_by_itself() {
        let mut o = Outline::default();
        o.end(Outcome::Failed, 0.0, NORMAL);
        assert_eq!(o.outcome, None, "there is nothing to end");
        for end in [Outcome::Confirmed, Outcome::Failed] {
            o.show(false, 0.0, NORMAL);
            assert_eq!(o.next(500.0), None, "it stays as long as it takes");
            o.end(end, 500.0, NORMAL);
            assert_eq!((o.closed(500.0), o.sign(500.0)), (0.0, 0.0));
            assert!(moving(o.next(501.0), 501.0), "it closes");
            let there = 500.0 + OUTLINE_CLOSE_MS;
            assert_eq!((o.closed(there), o.sign(there)), (1.0, 1.0));
            let goes = there + outcome_hold_ms(end);
            assert_eq!(o.presence.opacity(goes), 1.0);
            assert_eq!(o.next(there + 1.0), Some(goes), "asleep until then");
            assert!(moving(o.next(goes + 1.0), goes + 1.0));
            assert_eq!(o.presence.opacity(goes + LEAVE_MS), 0.0);
            assert_eq!(o.next(goes + LEAVE_MS), None);
            o.show(false, goes + LEAVE_MS / 2.0, NORMAL);
            assert_eq!(o.outcome, None, "the next outline starts clean");
            assert_eq!(o.presence.opacity(goes + LEAVE_MS * 2.0), 1.0);
        }
        assert!(outcome_hold_ms(Outcome::Refused) > outcome_hold_ms(Outcome::NoChange));
    }

    #[test]
    fn a_double_click_has_two_rings_and_the_pointer_dips() {
        let mut p = shown_at(40.0, 50.0);
        p.click(2, true, 300.0, NORMAL);
        let rings = |at: f64| p.pulses(at).map(|ring| ring.is_some());
        assert_eq!(rings(301.0), [true, false]);
        assert_eq!(rings(301.0 + PULSE_APART_MS), [true, true]);
        assert_eq!(rings(301.0 + PULSE_MS), [false, true]);
        assert!(p.pulses(301.0)[0].is_some_and(|ring| ring.right));
        assert!(p.dip(300.0 + PULSE_MS / 2.0) > 0.9);
        let over = 300.0 + PULSE_MS + PULSE_APART_MS;
        assert_eq!((p.dip(over), rings(over)), (0.0, [false, false]));
        p.click(1, false, 900.0, NORMAL);
        assert_eq!(p.pulses(995.0).iter().flatten().count(), 1);
        p.click(2, false, 2000.0, STILL);
        assert_eq!(p.pulses(2100.0).iter().flatten().count(), 1);
        assert_eq!(p.dip(2100.0), 0.0);
    }

    #[test]
    fn a_pointer_that_is_handed_back_goes_to_the_mark_and_is_gone() {
        let mark = Some((900.0, 30.0));
        let shown_at = |x, y| {
            let mut p = shown_at(x, y);
            p.click(1, false, 900.0, NORMAL);
            p
        };
        let mut p = shown_at(100.0, 500.0);
        // The caller may have hidden it just before.
        p.hide(1000.0, NORMAL);
        p.hand_back(mark, 1000.0, NORMAL);
        assert_eq!((p.target(), p.eta(1000.0)), (None, 0.0), "it does no step");
        assert_eq!(p.position(1000.0), (100.0, 500.0));
        assert_eq!(p.opacity(1040.0), 1.0);
        assert_eq!(p.position(1000.0 + HAND_BACK_MS), (900.0, 30.0));
        assert_eq!(p.opacity(1000.0 + HAND_BACK_MS), 0.0);
        assert_eq!(p.next(1000.0 + HAND_BACK_MS), None);
        // A new step cuts it short, from where it is.
        p.move_to(100.0, 500.0, 2000.0, 96, NORMAL);
        p.hand_back(mark, 2300.0, NORMAL);
        let here = p.position(2400.0);
        assert_ne!(here, (100.0, 500.0));
        p.move_to(500.0, 500.0, 2400.0, 96, NORMAL);
        assert_eq!(p.position(2400.0), here);
        assert_eq!(p.opacity(2700.0), 1.0);
        for (mark, tempo) in [(None, NORMAL), (mark, STILL)] {
            let mut p = shown_at(100.0, 500.0);
            p.hand_back(mark, 1000.0, tempo);
            assert_eq!(p.position(1200.0), (100.0, 500.0));
            assert_eq!(p.opacity(1000.0 + LEAVE_MS), 0.0);
        }
        // One that nobody sees does not come out for it.
        let mut p = shown_at(100.0, 500.0);
        p.hand_back(mark, 3000.0, NORMAL);
        assert_eq!((p.opacity(3040.0), p.next(3200.0)), (0.0, None));
        let mut hidden = Pointer::default();
        hidden.hand_back(Some((9.0, 9.0)), 0.0, NORMAL);
        assert_eq!(hidden.opacity(50.0), 0.0);
    }

    #[test]
    fn a_pointer_that_is_handed_back_again_and_again_goes_once() {
        let mark = Some((900.0, 30.0));
        let mut p = shown_at(100.0, 500.0);
        p.hide(100.0, NORMAL);
        let mut before = 1.0;
        for i in 0..100 {
            let now = 100.0 + 10.0 * f64::from(i);
            if i % 20 == 0 {
                p.hand_back(mark, now, NORMAL);
            }
            let seen = p.opacity(now);
            assert!(seen <= before, "{seen} after {before} at {now}");
            before = seen;
        }
        assert_eq!(before, 0.0);
        assert_eq!(p.position(1100.0), (900.0, 30.0));
    }

    #[test]
    fn a_pointer_that_is_handed_back_does_not_follow_a_mark_that_moves() {
        for drags in [false, true] {
            let mut p = shown_at(960.0, 60.0);
            p.hand_back(Some((960.0, 1000.0)), 100.0, NORMAL);
            let before = p.opacity(300.0);
            assert!(before > 0.0 && before < 1.0, "it is on its way out");
            p.hand_back(Some((960.0, 30.0)), 300.0, NORMAL);
            assert!(p.opacity(301.0) < before);
            assert!(p.position(320.0).1 > 500.0, "it does not turn round");
            assert_eq!(p.opacity(100.0 + HAND_BACK_MS), 0.0);
            // After a new step the person can take over again.
            if drags {
                p.drag_to(500.0, 500.0, 2000.0, 96, NORMAL);
            } else {
                p.move_to(500.0, 500.0, 2000.0, 96, NORMAL);
            }
            p.hand_back(Some((960.0, 30.0)), 2300.0, NORMAL);
            assert_eq!(p.position(2300.0 + HAND_BACK_MS), (960.0, 30.0));
            assert_eq!(p.opacity(2300.0 + HAND_BACK_MS), 0.0);
        }
    }

    #[test]
    fn a_pointer_that_is_at_the_mark_is_handed_back_too() {
        let mut p = shown_at(900.0, 30.0);
        p.hand_back(Some((900.0, 30.0)), 100.0, NORMAL);
        assert!(!p.presence.wanted());
        assert_eq!(p.opacity(100.0 + HAND_BACK_MS), 0.0);
    }

    #[test]
    fn something_about_to_go_by_itself_can_be_kept_or_sent_off() {
        let mut p = Presence::default();
        p.show(0.0, NORMAL);
        p.hide_at(1000.0);
        p.show(1000.0 + LEAVE_MS / 2.0, NORMAL);
        assert!((p.opacity(1000.0 + LEAVE_MS / 2.0) - 0.5).abs() < 1e-9);
        assert_eq!(p.opacity(2000.0), 1.0);
        p.hide_at(5000.0);
        p.hide(3000.0, NORMAL);
        assert_eq!(p.opacity(3000.0 + LEAVE_MS), 0.0);
        assert_eq!(p.next(3000.0 + LEAVE_MS), None);
    }

    #[test]
    fn with_animation_off_nothing_moves_or_fades() {
        let mut p = Pointer::default();
        p.move_to(10.0, 10.0, 0.0, 96, STILL);
        assert_eq!(p.opacity(0.0), 1.0);
        assert_eq!(p.next(0.0), Some(POINTER_STAY_MS));
        p.drag_to(900.0, 10.0, 100.0, 96, STILL);
        assert_eq!(p.position(100.0), (900.0, 10.0));
        assert_eq!(p.eta(100.0), 0.0);
        let line = p.trail(100.0).expect("the whole line at once");
        assert_eq!((line.head, line.opacity), ((900.0, 10.0), 1.0));
        assert_eq!(p.next(100.0), Some(100.0 + TRAIL_HOLD_MS));
        assert_eq!(p.trail(100.0 + TRAIL_HOLD_MS), None);
        p.click(2, false, 1000.0, STILL);
        p.scroll(0, 1, 1000.0, STILL);
        let ring = |at: f64| p.pulse(at).map(|pulse| pulse.still);
        assert_eq!(ring(1000.0), Some(true), "it stands");
        assert_eq!(ring(1000.0 + PULSE_MS - 1.0), Some(true));
        assert_eq!(p.next(1000.0), Some(1000.0 + PULSE_MS));
        assert_eq!(ring(1000.0 + PULSE_MS), None, "and is gone");
        p.hide(3000.0, STILL);
        assert_eq!((p.opacity(3000.0), p.next(3000.0)), (0.0, None));

        let mut o = Outline::default();
        o.show(false, 0.0, STILL);
        assert_eq!((o.presence.opacity(0.0), o.next(0.0)), (1.0, None));
        o.end(Outcome::Refused, 10.0, STILL);
        assert_eq!((o.closed(10.0), o.sign(10.0)), (1.0, 1.0));
        let hold = outcome_hold_ms(Outcome::Refused);
        assert_eq!(o.next(10.0), Some(10.0 + hold));
        assert_eq!(o.presence.opacity(10.0 + hold), 0.0);
    }

    #[test]
    fn a_pointer_is_seen_for_a_moment_and_sets_off_from_where_it_was() {
        let mut p = shown_at(100.0, 100.0);
        assert_eq!(p.opacity(POINTER_STAY_MS), 1.0);
        let gone = POINTER_STAY_MS + LEAVE_MS;
        assert_eq!((p.opacity(gone), p.next(gone)), (0.0, None));
        assert_eq!(p.target(), Some((100.0, 100.0)), "it is still there");
        assert_eq!(p.next(200.0), Some(POINTER_STAY_MS), "it wakes once");
        // A step seconds later: a glide, not a jump, and no click unseen.
        p.move_to(900.0, 100.0, 5000.0, 96, NORMAL);
        assert_eq!(p.position(5000.0), (100.0, 100.0));
        let lands = 5000.0 + p.eta(5000.0);
        assert!(lands > 5100.0);
        assert_eq!(p.opacity(lands + POINTER_STAY_MS), 1.0);
        assert_eq!(p.opacity(lands + POINTER_STAY_MS + LEAVE_MS), 0.0);
        p.click(1, false, 9000.0, NORMAL);
        assert_eq!(p.opacity(9000.0 + PULSE_MS), 1.0);
        p.scroll(0, 1, 12_000.0, NORMAL);
        assert_eq!(p.opacity(12_000.0 + SCROLL_MS), 1.0);
        assert_eq!(p.opacity(13_000.0), 0.0);
        // Still: the same moments, and nothing fades.
        let mut p = Pointer::default();
        p.move_to(5.0, 5.0, 0.0, 96, STILL);
        assert_eq!(p.opacity(POINTER_STAY_MS - 1.0), 1.0);
        assert_eq!(p.opacity(POINTER_STAY_MS), 0.0);
        assert_eq!(p.next(POINTER_STAY_MS), None);
    }

    #[test]
    fn the_end_of_a_step_sends_the_pointer_away_after_its_ring() {
        let mut p = shown_at(100.0, 100.0);
        p.step_ended(100.0);
        assert_eq!(p.opacity(100.0 + POINTER_AFTER_MS), 1.0);
        assert_eq!(p.opacity(100.0 + POINTER_AFTER_MS + LEAVE_MS), 0.0);
        // Later than it would go by itself changes nothing.
        let mut p = shown_at(100.0, 100.0);
        p.step_ended(POINTER_STAY_MS - 10.0);
        assert_eq!(p.opacity(POINTER_STAY_MS + LEAVE_MS), 0.0);
        // The rings of a click are seen to their end.
        p.move_to(200.0, 100.0, 2000.0, 96, NORMAL);
        p.click(2, false, 2000.0, NORMAL);
        let rings = 2000.0 + p.eta(2000.0) + PULSE_APART_MS + PULSE_MS;
        p.step_ended(2010.0);
        assert_eq!(p.opacity(rings), 1.0);
        assert_eq!(p.opacity(rings + LEAVE_MS), 0.0);
        // The next step on the same place in a quick row: no flicker, no way.
        let mut p = shown_at(100.0, 100.0);
        for i in 1..20 {
            let now = f64::from(i) * 100.0;
            p.step_ended(now);
            p.move_to(100.0, 100.0, now + 50.0, 96, NORMAL);
            assert_eq!(p.eta(now + 50.0), 0.0);
            assert_eq!((p.opacity(now + 50.0), p.opacity(now + 99.0)), (1.0, 1.0));
        }
    }

    #[test]
    fn a_name_is_there_on_the_way_and_a_new_one_a_moment_longer() {
        let mut p = shown_at(100.0, 100.0);
        assert_eq!(p.name(POINTER_STAY_MS), 1.0, "the pointer is new");
        p.move_to(500.0, 100.0, 1000.0, 96, NORMAL);
        let lands = 1000.0 + p.eta(1000.0);
        assert_eq!(p.name(lands), 1.0);
        assert_eq!(p.name(lands + LEAVE_MS), 0.0, "it is known");
        p.move_to(500.0, 100.0, 2000.0, 96, NORMAL);
        assert_eq!(p.name(2100.0), 0.0, "there is no way to go");
        p.rename();
        p.move_to(500.0, 100.0, 3000.0, 96, NORMAL);
        assert_eq!(p.name(3000.0 + POINTER_STAY_MS), 1.0, "another one");
        p.rename();
        p.move_to(500.0, 100.0, 4000.0, 96, STILL);
        assert_eq!(
            (p.name(4000.0), p.name(4399.0), p.name(4400.0)),
            (1.0, 1.0, 0.0)
        );
        p.move_to(900.0, 100.0, 5000.0, 96, STILL);
        assert_eq!(p.name(5000.0), 0.0);
    }

    #[test]
    fn a_way_that_was_just_begun_can_lead_elsewhere() {
        let mut p = shown_at(100.0, 100.0);
        p.move_to(500.0, 100.0, 1000.0, 96, NORMAL);
        p.aim(700.0, 90.0, 1001.0, 96, NORMAL);
        assert_eq!(p.position(1000.0), (100.0, 100.0));
        let lands = 1000.0 + glide_ms(600.0_f64.hypot(10.0), 96);
        assert!((p.eta(1001.0) - (lands - 1001.0)).abs() < 1e-9);
        assert_eq!(p.position(lands), (700.0, 90.0));
        assert_eq!(p.opacity(lands + POINTER_STAY_MS), 1.0);
        // One that comes from nowhere appears at the right point.
        let mut p = shown_at(100.0, 100.0);
        p.aim(700.0, 90.0, 1.0, 96, NORMAL);
        assert_eq!((p.position(1.0), p.eta(1.0)), ((700.0, 90.0), 0.0));
        assert_eq!(p.name(POINTER_STAY_MS), 1.0, "its name is new all the same");
        // Sent back into the control where it is on the corner: it stays.
        p.move_to(500.0, 100.0, 2000.0, 96, NORMAL);
        p.aim(700.0, 90.0, 2000.0, 96, NORMAL);
        assert_eq!(p.position(2050.0), (700.0, 90.0));
        assert_eq!(p.name(2050.0), 0.0);
        let mut p = Pointer::default();
        p.aim(700.0, 90.0, 0.0, 96, NORMAL);
        assert_eq!(p.target(), None);
    }

    #[test]
    fn an_outline_stays_for_the_next_step_on_the_same_control() {
        let mut o = Outline::default();
        o.show(false, 0.0, NORMAL);
        o.end(Outcome::Confirmed, 500.0, NORMAL);
        o.show(true, 700.0, NORMAL);
        assert_eq!(o.presence.opacity(700.0), 1.0);
        assert_eq!(
            (o.outcome, o.sign(700.0), o.closed(700.0)),
            (None, 0.0, 0.0)
        );
        assert_eq!(o.presence.opacity(9000.0), 1.0, "it waits for the new end");
        o.show(false, 9000.0, NORMAL);
        assert_eq!(o.presence.opacity(9000.0), 0.0);
    }
}
