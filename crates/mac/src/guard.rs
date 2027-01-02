//! The guard: tells the person's own input from the engine's, pauses
//! actions while the person uses mouse or keyboard, and stops everything on
//! the stop key. Pure: the event tap that feeds it lives in `mac/tap.rs`,
//! so the logic here is tested anywhere.
//!
//! On macOS the stop key is not a registered hot key. A listen-only event
//! tap sees every key press, and this module recognises the chord in what
//! the tap reports. Events the engine posted itself carry [`crate::INPUT_TAG`]
//! in their user data and are ignored for both purposes.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, ErrorCode, Result};

use crate::keycodes::{self, FLAG_MODIFIERS};
use crate::{GuardConfig, INPUT_TAG};

const STOP_KEY_REASON: &str = "stop key";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What kind of event the tap saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapKind {
    KeyDown,
    KeyUp,
    /// A modifier key went down or up.
    FlagsChanged,
    /// A button, a move, a drag or the wheel.
    Pointer,
}

/// One event as the tap reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapEvent {
    pub kind: TapKind,
    /// The virtual key code of a key event.
    pub keycode: u16,
    /// The modifier flags in force.
    pub flags: u64,
    /// `kCGEventSourceUserData`: the engine's tag on its own events.
    pub user_data: i64,
    /// `kCGEventSourceUnixProcessID`: 0 for events from a device.
    pub source_pid: i64,
}

/// Whether the tap that feeds the guard is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Watch {
    /// The configuration asks for neither the pause nor the stop key.
    NotWanted,
    /// The tap runs.
    On,
    /// The tap is wanted and could not start. The text says what to turn on.
    Missing(String),
}

pub struct Guard {
    pause_ms: u64,
    watch_input: bool,
    hotkey: Option<(u16, u64)>,
    own_pid: i64,
    epoch: Instant,
    /// Milliseconds since `epoch` of the person's last input, plus one; 0 is never.
    last_user_input: AtomicU64,
    events_seen: AtomicU64,
    /// The keys the person holds down, by key code. A key-up can be missed
    /// while the tap is off, so it is only good for a key that was forgotten
    /// just before: see [`Guard::forget_key`].
    persons_keys: [AtomicBool; 128],
    stopped: AtomicBool,
    reason: Mutex<Option<String>>,
    /// How often the stop key was pressed.
    presses: AtomicU64,
    watch: Mutex<Watch>,
}

impl Guard {
    /// `own_pid` is this process; events it posted are never the person's.
    pub fn new(config: &GuardConfig, own_pid: i64) -> Result<Guard> {
        let hotkey = if config.stop_hotkey.trim().is_empty() {
            None
        } else {
            Some(keycodes::hotkey(&config.stop_hotkey)?)
        };
        Ok(Guard {
            pause_ms: config.pause_ms,
            watch_input: config.watch_input,
            hotkey,
            own_pid,
            epoch: Instant::now(),
            last_user_input: AtomicU64::new(0),
            events_seen: AtomicU64::new(0),
            persons_keys: [const { AtomicBool::new(false) }; 128],
            stopped: AtomicBool::new(false),
            reason: Mutex::new(None),
            presses: AtomicU64::new(0),
            watch: Mutex::new(Watch::NotWanted),
        })
    }

    /// Does this configuration need the event tap at all?
    pub fn wants_tap(&self) -> bool {
        self.watch_input || self.hotkey.is_some()
    }

    pub fn set_watch(&self, watch: Watch) {
        *lock(&self.watch) = watch;
    }

    pub fn watch(&self) -> Watch {
        lock(&self.watch).clone()
    }

    /// The pause works: the tap runs and the configuration asks for it.
    pub fn pause_active(&self) -> bool {
        self.watch_input && self.watch() == Watch::On
    }

    /// The stop key works: the tap runs and a chord is configured.
    pub fn stop_key_active(&self) -> bool {
        self.hotkey.is_some() && self.watch() == Watch::On
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64 + 1
    }

    /// Called by the tap for every event it sees.
    pub fn on_event(&self, ev: &TapEvent) {
        // The engine's own input: not the person's, and never the stop key.
        if ev.user_data == INPUT_TAG || (self.own_pid != 0 && ev.source_pid == self.own_pid) {
            return;
        }
        self.events_seen.fetch_add(1, Ordering::Relaxed);
        // The key first: a step that ends because of the person must find it.
        match ev.kind {
            TapKind::KeyDown => self.note_key(ev.keycode, true),
            TapKind::KeyUp => self.note_key(ev.keycode, false),
            TapKind::FlagsChanged => {
                let flag = keycodes::flag_of(ev.keycode);
                self.note_key(ev.keycode, ev.flags & flag != 0);
            }
            TapKind::Pointer => {}
        }
        if let Some((code, flags)) = self.hotkey {
            if ev.kind == TapKind::KeyDown
                && ev.keycode == code
                && ev.flags & FLAG_MODIFIERS == flags
            {
                // It counts also when something else has stopped it already.
                self.presses.fetch_add(1, Ordering::SeqCst);
                self.stop(STOP_KEY_REASON);
            }
        }
        if self.watch_input {
            self.last_user_input.store(self.now_ms(), Ordering::Release);
        }
    }

    fn note_key(&self, code: u16, down: bool) {
        if let Some(key) = self.persons_keys.get(usize::from(code)) {
            key.store(down, Ordering::SeqCst);
        }
    }

    /// From now on, [`Guard::persons_key`] tells about this key.
    pub fn forget_key(&self, code: u16) {
        self.note_key(code, false);
    }

    /// Has the person pressed this key since [`Guard::forget_key`], and not
    /// let go?
    pub fn persons_key(&self, code: u16) -> bool {
        self.persons_keys
            .get(usize::from(code))
            .is_some_and(|key| key.load(Ordering::SeqCst))
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Stop everything. The first reason given is the one kept.
    pub fn stop(&self, reason: &str) {
        let mut slot = lock(&self.reason);
        if slot.is_none() {
            *slot = Some(reason.to_string());
        }
        self.stopped.store(true, Ordering::SeqCst);
    }

    pub fn stop_key_presses(&self) -> u64 {
        self.presses.load(Ordering::SeqCst)
    }

    pub fn stop_reason(&self) -> Option<String> {
        lock(&self.reason).clone()
    }

    /// How many events of the person's the tap has reported.
    pub fn input_events_seen(&self) -> u64 {
        self.events_seen.load(Ordering::Relaxed)
    }

    fn idle_ms(&self) -> Option<u64> {
        match self.last_user_input.load(Ordering::Acquire) {
            0 => None,
            at => Some(self.now_ms().saturating_sub(at)),
        }
    }

    /// Did the person use mouse or keyboard within the last `ms`?
    pub fn user_active_within(&self, ms: u64) -> bool {
        self.idle_ms().is_some_and(|idle| idle < ms)
    }

    /// Wait until the person has left mouse and keyboard alone for the pause
    /// time. `Paused` when that does not happen within `max_wait_ms`,
    /// `Stopped` when the stop key or `stop` came first.
    pub fn wait_clear(&self, max_wait_ms: u64) -> Result<()> {
        let start = Instant::now();
        loop {
            if self.stopped() {
                let reason = self.stop_reason().unwrap_or_default();
                return Err(Error::new(ErrorCode::Stopped, format!("stopped: {reason}")));
            }
            let left = match self.idle_ms() {
                None => 0,
                Some(idle) => self.pause_ms.saturating_sub(idle),
            };
            if left == 0 {
                return Ok(());
            }
            let waited = start.elapsed().as_millis() as u64;
            if waited >= max_wait_ms {
                return Err(Error::new(
                    ErrorCode::Paused,
                    "the person is using the mouse or keyboard",
                ));
            }
            // Short naps, so a stop during the wait is noticed quickly.
            std::thread::sleep(Duration::from_millis(
                left.min(max_wait_ms - waited).min(20),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keycodes::{FLAG_COMMAND, FLAG_CONTROL, FLAG_OPTION, FLAG_SHIFT};

    const X: u16 = 0x07;
    const CHORD: u64 = FLAG_CONTROL | FLAG_OPTION | FLAG_SHIFT;

    fn guard() -> Guard {
        Guard::new(&GuardConfig::default(), 4242).unwrap()
    }

    fn key(keycode: u16, flags: u64) -> TapEvent {
        TapEvent {
            kind: TapKind::KeyDown,
            keycode,
            flags,
            user_data: 0,
            source_pid: 0,
        }
    }

    fn pointer() -> TapEvent {
        TapEvent {
            kind: TapKind::Pointer,
            keycode: 0,
            flags: 0,
            user_data: 0,
            source_pid: 0,
        }
    }

    #[test]
    fn the_persons_input_pauses_and_then_clears() {
        let g = Guard::new(
            &GuardConfig {
                pause_ms: 300,
                ..GuardConfig::default()
            },
            4242,
        )
        .unwrap();
        assert!(!g.user_active_within(300));
        assert!(g.wait_clear(0).is_ok(), "nothing seen yet");
        // The pause is counted from the event, so the test measures from
        // there too and does not depend on how fast its own lines run.
        let seen = Instant::now();
        g.on_event(&pointer());
        assert!(g.user_active_within(300));
        assert_eq!(g.input_events_seen(), 1);
        assert_eq!(g.wait_clear(10).unwrap_err().code, ErrorCode::Paused);
        assert!(g.wait_clear(5000).is_ok());
        assert!(seen.elapsed() >= Duration::from_millis(300));
        assert!(!g.user_active_within(300));
    }

    #[test]
    fn the_engines_own_events_are_not_the_persons() {
        let g = guard();
        let mut tagged = pointer();
        tagged.user_data = INPUT_TAG;
        g.on_event(&tagged);
        let mut from_us = pointer();
        from_us.source_pid = 4242;
        g.on_event(&from_us);
        assert_eq!(g.input_events_seen(), 0);
        assert!(!g.user_active_within(1500));
        // Another program's injected event is somebody else's input.
        let mut other = pointer();
        other.source_pid = 77;
        g.on_event(&other);
        assert!(g.user_active_within(1500));
    }

    #[test]
    fn control_option_shift_x_stops() {
        let g = guard();
        g.on_event(&key(X, CHORD));
        assert!(g.stopped());
        assert_eq!(g.stop_reason().as_deref(), Some("stop key"));
        assert_eq!(g.wait_clear(1000).unwrap_err().code, ErrorCode::Stopped);
    }

    #[test]
    fn near_misses_do_not_stop() {
        let g = guard();
        g.on_event(&key(X, FLAG_CONTROL | FLAG_SHIFT));
        g.on_event(&key(X, CHORD | FLAG_COMMAND));
        g.on_event(&key(0x06, CHORD));
        g.on_event(&TapEvent {
            kind: TapKind::KeyUp,
            ..key(X, CHORD)
        });
        g.on_event(&TapEvent {
            kind: TapKind::FlagsChanged,
            ..key(X, CHORD)
        });
        assert!(!g.stopped());
        // Flags outside the four modifiers (caps lock, for one) do not matter.
        g.on_event(&key(X, CHORD | 0x1_0000));
        assert!(g.stopped());
    }

    #[test]
    fn a_key_is_the_persons_from_its_press_to_its_release() {
        const SHIFT: u16 = keycodes::KC_SHIFT;
        let g = guard();
        let up = |code| TapEvent {
            kind: TapKind::KeyUp,
            ..key(code, 0)
        };
        let modifier = |flags| TapEvent {
            kind: TapKind::FlagsChanged,
            ..key(SHIFT, flags)
        };
        assert!(!g.persons_key(X) && !g.persons_key(SHIFT));
        g.on_event(&key(X, 0));
        g.on_event(&modifier(FLAG_SHIFT));
        assert!(g.persons_key(X) && g.persons_key(SHIFT));
        g.on_event(&up(X));
        g.on_event(&modifier(0));
        assert!(!g.persons_key(X) && !g.persons_key(SHIFT));
        // Down from before counts for nothing once it is forgotten.
        g.on_event(&key(X, 0));
        g.forget_key(X);
        assert!(!g.persons_key(X));
        // The engine's own key is not the person's.
        g.on_event(&TapEvent {
            user_data: INPUT_TAG,
            ..key(X, 0)
        });
        assert!(!g.persons_key(X));
        // A code that is no key is no trouble.
        g.on_event(&key(60_000, 0));
        assert!(!g.persons_key(60_000));
    }

    #[test]
    fn a_tagged_stop_chord_does_not_stop() {
        let g = guard();
        let mut ev = key(X, CHORD);
        ev.user_data = INPUT_TAG;
        g.on_event(&ev);
        assert!(!g.stopped());
    }

    #[test]
    fn the_first_stop_reason_is_kept() {
        let g = guard();
        g.stop("asked by the agent");
        g.on_event(&key(X, CHORD));
        assert_eq!(g.stop_reason().as_deref(), Some("asked by the agent"));
    }

    #[test]
    fn a_press_of_the_stop_key_counts_also_after_another_stop() {
        let g = guard();
        g.stop("asked by the agent");
        g.on_event(&key(0x06, CHORD));
        assert_eq!(g.stop_key_presses(), 0);
        g.on_event(&key(X, CHORD));
        assert_eq!(g.stop_key_presses(), 1);
    }

    #[test]
    fn capabilities_follow_the_tap_and_the_configuration() {
        let g = guard();
        assert!(g.wants_tap());
        assert!(
            !g.pause_active() && !g.stop_key_active(),
            "the tap is not running yet"
        );
        g.set_watch(Watch::On);
        assert!(g.pause_active() && g.stop_key_active());
        g.set_watch(Watch::Missing("turn on Input Monitoring".into()));
        assert!(!g.pause_active() && !g.stop_key_active());

        let quiet = Guard::new(
            &GuardConfig {
                stop_hotkey: String::new(),
                pause_ms: 1500,
                watch_input: false,
            },
            1,
        )
        .unwrap();
        assert!(!quiet.wants_tap());
        let key_only = Guard::new(
            &GuardConfig {
                watch_input: false,
                ..GuardConfig::default()
            },
            1,
        )
        .unwrap();
        assert!(key_only.wants_tap());
        key_only.set_watch(Watch::On);
        assert!(key_only.stop_key_active() && !key_only.pause_active());
        key_only.on_event(&pointer());
        assert!(!key_only.user_active_within(1500), "input is not watched");
    }

    #[test]
    fn a_stop_key_that_does_not_parse_is_refused() {
        for chord in ["x", "ctrl+", "ctrl+nosuchkey"] {
            let cfg = GuardConfig {
                stop_hotkey: chord.into(),
                ..GuardConfig::default()
            };
            assert_eq!(
                Guard::new(&cfg, 1).err().map(|e| e.code),
                Some(ErrorCode::Invalid),
                "{chord}"
            );
        }
    }
}
