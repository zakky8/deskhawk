//! Motion as a function of time, with no clock of its own and no
//! operating-system calls. Times are milliseconds on any steady clock; the
//! caller passes the same clock to every call.

/// The longest a glide takes, however far the pointer goes.
pub const GLIDE_MAX_MS: f64 = 180.0;
/// The shortest glide, so a small hop is still seen as a move.
pub const GLIDE_MIN_MS: f64 = 60.0;
/// How long the ring of a click runs.
pub const PULSE_MS: f64 = 360.0;
/// How long the pointer and the pill take to appear or go.
pub const FADE_MS: f64 = 110.0;

/// Fast at first, settling at the end. `t` is 0 to 1.
pub fn ease_out(t: f64) -> f64 {
    let rest = 1.0 - t.clamp(0.0, 1.0);
    1.0 - rest * rest * rest
}

/// How long a glide over `distance` pixels takes on a monitor at `dpi`.
pub fn glide_ms(distance: f64, dpi: u32) -> f64 {
    let dp = distance.abs() * 96.0 / dpi.max(1) as f64;
    (GLIDE_MIN_MS + dp * 0.15).clamp(GLIDE_MIN_MS, GLIDE_MAX_MS)
}

/// Something that fades in and out.
#[derive(Clone, Copy, Debug)]
pub struct Presence {
    from: f64,
    to: f64,
    start: f64,
}

impl Default for Presence {
    fn default() -> Self {
        Self {
            from: 0.0,
            to: 0.0,
            start: f64::NEG_INFINITY,
        }
    }
}

impl Presence {
    pub fn show(&mut self, now: f64) {
        self.head_for(1.0, now);
    }

    pub fn hide(&mut self, now: f64) {
        self.head_for(0.0, now);
    }

    fn head_for(&mut self, to: f64, now: f64) {
        if self.to != to {
            *self = Self {
                from: self.opacity(now),
                to,
                start: now,
            };
        }
    }

    /// 0 (gone) to 1 (fully there).
    pub fn opacity(&self, now: f64) -> f64 {
        let t = ((now - self.start) / FADE_MS).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * t
    }

    /// True once it is shown or on its way in.
    pub fn wanted(&self) -> bool {
        self.to > 0.0
    }

    /// True while the opacity is still changing.
    pub fn fading(&self, now: f64) -> bool {
        now - self.start < FADE_MS
    }
}

/// The ring a click sends out, anchored where the click landed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pulse {
    pub x: f64,
    pub y: f64,
    /// 0 to 1 of the ring's run.
    pub progress: f64,
}

/// The tool's pointer: where it is, where it is going, and its click ring.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pointer {
    from: (f64, f64),
    to: (f64, f64),
    start: f64,
    duration: f64,
    presence: Presence,
    /// Where the last click landed and when its ring starts.
    pulse: Option<(f64, f64, f64)>,
}

impl Pointer {
    /// Go to a point. A hidden pointer appears there; a shown one glides from
    /// wherever it is now, in at most [`GLIDE_MAX_MS`].
    pub fn move_to(&mut self, x: f64, y: f64, now: f64, dpi: u32) {
        if self.presence.opacity(now) <= 0.0 {
            self.from = (x, y);
            self.duration = 0.0;
        } else {
            self.from = self.position(now);
            self.duration = glide_ms((x - self.from.0).hypot(y - self.from.1), dpi);
        }
        self.to = (x, y);
        self.start = now;
        self.presence.show(now);
    }

    /// Pulse once where the pointer is going. While it glides, the ring waits
    /// for it to land. A hidden pointer does not click.
    pub fn click(&mut self, now: f64) {
        if self.presence.wanted() {
            self.pulse = Some((self.to.0, self.to.1, now.max(self.start + self.duration)));
        }
    }

    pub fn hide(&mut self, now: f64) {
        self.presence.hide(now);
        self.pulse = None;
    }

    pub fn position(&self, now: f64) -> (f64, f64) {
        let t = if self.duration > 0.0 {
            (now - self.start) / self.duration
        } else {
            1.0
        };
        let e = ease_out(t);
        (
            self.from.0 + (self.to.0 - self.from.0) * e,
            self.from.1 + (self.to.1 - self.from.1) * e,
        )
    }

    pub fn opacity(&self, now: f64) -> f64 {
        self.presence.opacity(now)
    }

    /// Where the pointer is going, while it is shown or on its way in.
    pub fn target(&self) -> Option<(f64, f64)> {
        self.presence.wanted().then_some(self.to)
    }

    /// The click ring, while it runs.
    pub fn pulse(&self, now: f64) -> Option<Pulse> {
        let (x, y, start) = self.pulse?;
        let progress = (now - start) / PULSE_MS;
        (0.0..1.0)
            .contains(&progress)
            .then_some(Pulse { x, y, progress })
    }

    /// True while anything about the pointer still changes with time.
    pub fn animating(&self, now: f64) -> bool {
        now - self.start < self.duration
            || self.presence.fading(now)
            || self
                .pulse
                .is_some_and(|(_, _, start)| now - start < PULSE_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown_at(x: f64, y: f64) -> Pointer {
        let mut p = Pointer::default();
        p.move_to(x, y, 0.0, 96);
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
    }

    #[test]
    fn a_glide_never_takes_more_than_180_ms() {
        assert_eq!(GLIDE_MAX_MS, 180.0);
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
    fn a_hidden_pointer_appears_at_its_target() {
        let mut p = Pointer::default();
        assert_eq!(p.opacity(0.0), 0.0);
        assert!(!p.animating(0.0));
        assert_eq!(p.target(), None);
        p.move_to(800.0, 600.0, 1000.0, 96);
        assert_eq!(
            p.position(1000.0),
            (800.0, 600.0),
            "no glide in from nowhere"
        );
        assert_eq!(p.opacity(1000.0), 0.0);
        assert!(p.opacity(1000.0 + FADE_MS / 2.0) > 0.0);
        assert_eq!(p.opacity(1000.0 + FADE_MS), 1.0);
        assert_eq!(p.target(), Some((800.0, 600.0)));
    }

    #[test]
    fn a_shown_pointer_glides_and_lands_exactly() {
        let mut p = shown_at(100.0, 100.0);
        p.move_to(2100.0, 100.0, 500.0, 96);
        assert_eq!(p.position(500.0), (100.0, 100.0));
        let mut last = 100.0;
        for ms in 1..=180 {
            let (x, y) = p.position(500.0 + ms as f64);
            assert!(x >= last && x <= 2100.0 && y == 100.0, "{ms} ms: {x},{y}");
            last = x;
        }
        assert_eq!(p.position(500.0 + GLIDE_MAX_MS), (2100.0, 100.0));
        assert_eq!(p.position(1e12), (2100.0, 100.0));
        assert!(p.animating(500.0 + GLIDE_MAX_MS - 1.0));
        assert!(!p.animating(500.0 + GLIDE_MAX_MS));
    }

    #[test]
    fn a_new_target_mid_glide_starts_from_where_the_pointer_is() {
        let mut p = shown_at(0.0, 0.0);
        p.move_to(1000.0, 0.0, 200.0, 96);
        let mid = p.position(260.0);
        assert!(mid.0 > 0.0 && mid.0 < 1000.0);
        p.move_to(0.0, 500.0, 260.0, 96);
        assert_eq!(p.position(260.0), mid, "no jump");
        assert_eq!(p.position(260.0 + GLIDE_MAX_MS), (0.0, 500.0));
    }

    #[test]
    fn a_click_at_rest_pulses_at_once_and_once() {
        let mut p = shown_at(40.0, 50.0);
        assert_eq!(p.pulse(300.0), None);
        p.click(300.0);
        assert_eq!(
            p.pulse(300.0),
            Some(Pulse {
                x: 40.0,
                y: 50.0,
                progress: 0.0
            })
        );
        let half = p.pulse(300.0 + PULSE_MS / 2.0).unwrap();
        assert!((half.progress - 0.5).abs() < 1e-9);
        assert!(p.animating(300.0 + PULSE_MS - 1.0));
        assert_eq!(p.pulse(300.0 + PULSE_MS), None);
        assert!(!p.animating(300.0 + PULSE_MS));
        assert_eq!(p.pulse(1e9), None, "it does not come back");
    }

    #[test]
    fn a_click_during_a_glide_pulses_on_landing_at_the_target() {
        let mut p = shown_at(0.0, 0.0);
        p.move_to(5000.0, 0.0, 400.0, 96);
        p.click(410.0);
        assert_eq!(p.pulse(410.0), None, "not while it is still on its way");
        assert_eq!(p.pulse(400.0 + GLIDE_MAX_MS - 1.0), None);
        assert_eq!(
            p.pulse(400.0 + GLIDE_MAX_MS),
            Some(Pulse {
                x: 5000.0,
                y: 0.0,
                progress: 0.0
            })
        );
        // The ring stays where the click landed when the pointer moves on.
        p.move_to(0.0, 0.0, 400.0 + GLIDE_MAX_MS + 10.0, 96);
        let ring = p.pulse(400.0 + GLIDE_MAX_MS + 50.0).unwrap();
        assert_eq!((ring.x, ring.y), (5000.0, 0.0));
    }

    #[test]
    fn a_hidden_pointer_does_not_click() {
        let mut p = Pointer::default();
        p.click(10.0);
        assert_eq!(p.pulse(10.0), None);
        assert!(!p.animating(10.0));
    }

    #[test]
    fn hiding_fades_out_and_then_everything_is_still() {
        let mut p = shown_at(10.0, 10.0);
        p.click(500.0);
        p.hide(510.0);
        assert_eq!(p.pulse(520.0), None, "the ring goes with the pointer");
        assert_eq!(p.opacity(510.0), 1.0);
        assert!(p.opacity(510.0 + FADE_MS / 2.0) < 1.0);
        assert_eq!(p.opacity(510.0 + FADE_MS), 0.0);
        assert!(p.animating(510.0 + FADE_MS - 1.0));
        assert!(
            !p.animating(510.0 + FADE_MS),
            "nothing left to draw: no more frames"
        );
        assert_eq!(p.target(), None);
    }

    #[test]
    fn showing_again_mid_fade_carries_on_from_the_current_opacity() {
        let mut pill = Presence::default();
        pill.show(0.0);
        pill.hide(1000.0);
        let half = pill.opacity(1000.0 + FADE_MS / 2.0);
        assert!((half - 0.5).abs() < 1e-9);
        pill.show(1000.0 + FADE_MS / 2.0);
        assert_eq!(
            pill.opacity(1000.0 + FADE_MS / 2.0),
            half,
            "no flash to full or to nothing"
        );
        assert_eq!(pill.opacity(1000.0 + FADE_MS * 1.5), 1.0);
        // Asking for what it already does changes nothing.
        let before = pill.opacity(2000.0);
        pill.show(2000.0);
        assert_eq!(pill.opacity(2000.0), before);
        assert!(!pill.fading(2000.0));
    }

    #[test]
    fn a_pointer_caught_mid_fade_out_glides_from_where_it_is() {
        let mut p = shown_at(100.0, 100.0);
        p.hide(1000.0);
        p.move_to(900.0, 100.0, 1000.0 + FADE_MS / 2.0, 96);
        assert_eq!(p.position(1000.0 + FADE_MS / 2.0), (100.0, 100.0));
        assert_eq!(
            p.position(1000.0 + FADE_MS / 2.0 + GLIDE_MAX_MS),
            (900.0, 100.0)
        );
        assert_eq!(p.opacity(1000.0 + FADE_MS * 2.0), 1.0);
    }
}
