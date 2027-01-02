//! The guard's state: the stop latch and the clock of the person's own
//! input. Pure: the X11 thread that feeds it is `os::xwatch`.
//!
//! On X11 the person's input is seen as raw input events of real devices
//! and the stop key is a key grab. On Wayland a client is given neither,
//! so nothing feeds this state there except `stop` itself, and the `guard`
//! and `stop_key` capabilities are left out of `Status`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, ErrorCode, Result};
use deskhawk_scene::keys::{self, VK_CONTROL, VK_F1, VK_LWIN, VK_MENU, VK_SHIFT};

/// The reason recorded when the stop key is pressed.
pub const STOP_KEY_REASON: &str = "stop key";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardConfig {
    /// Chord that stops everything, e.g. "ctrl+alt+shift+x". Empty disables it.
    pub stop_hotkey: String,
    /// How long physical input keeps actions paused, in milliseconds.
    pub pause_ms: u64,
    /// Watch for the person's own mouse and keyboard input.
    pub watch_input: bool,
}

impl Default for GuardConfig {
    fn default() -> Self {
        Self {
            stop_hotkey: "ctrl+alt+shift+x".into(),
            pause_ms: 1500,
            watch_input: true,
        }
    }
}

pub struct GuardState {
    stopped: AtomicBool,
    reason: Mutex<Option<String>>,
    /// How often the stop key was pressed.
    presses: AtomicU64,
    /// When the person last used the mouse or keyboard, in milliseconds
    /// since `epoch` plus one. 0 means no such input has been seen.
    last_input: AtomicU64,
    events_seen: AtomicU64,
    /// The keys the person holds down, by key code. Only good for a key
    /// that was forgotten just before: see [`GuardState::forget_key`].
    persons_keys: [AtomicBool; 256],
    pause_ms: u64,
    epoch: Instant,
}

impl GuardState {
    pub fn new(pause_ms: u64) -> Self {
        Self {
            stopped: AtomicBool::new(false),
            reason: Mutex::new(None),
            presses: AtomicU64::new(0),
            last_input: AtomicU64::new(0),
            events_seen: AtomicU64::new(0),
            persons_keys: [const { AtomicBool::new(false) }; 256],
            pause_ms,
            epoch: Instant::now(),
        }
    }

    fn reason(&self) -> MutexGuard<'_, Option<String>> {
        // A panic while the lock was held cannot leave the reason half-written.
        self.reason
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64 + 1
    }

    /// Stop all actions. The first reason given is the one kept. There is
    /// no way back inside this process: a person resumes by restarting it.
    pub fn stop(&self, reason: &str) {
        let mut slot = self.reason();
        if slot.is_none() {
            *slot = Some(reason.to_owned());
        }
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// The stop key was pressed. It counts also when something else has
    /// stopped the engine already.
    pub fn stop_key_pressed(&self) {
        self.presses.fetch_add(1, Ordering::SeqCst);
        self.stop(STOP_KEY_REASON);
    }

    pub fn stop_key_presses(&self) -> u64 {
        self.presses.load(Ordering::SeqCst)
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn stop_reason(&self) -> Option<String> {
        self.reason().clone()
    }

    /// The person used the mouse or keyboard just now.
    pub fn note_user_input(&self) {
        self.last_input.store(self.now_ms(), Ordering::Release);
    }

    /// The person pressed or let go of this key. Said before
    /// [`GuardState::note_user_input`]: a step that ends because of the
    /// person must find it.
    pub fn note_key(&self, code: u8, down: bool) {
        self.persons_keys[usize::from(code)].store(down, Ordering::SeqCst);
    }

    /// From now on, [`GuardState::persons_key`] tells about this key.
    pub fn forget_key(&self, code: u8) {
        self.note_key(code, false);
    }

    /// Has the person pressed this key since [`GuardState::forget_key`],
    /// and not let go?
    pub fn persons_key(&self, code: u8) -> bool {
        self.persons_keys[usize::from(code)].load(Ordering::SeqCst)
    }

    /// An input event was shown to the guard, whoever sent it. A number
    /// that grows proves the watcher is alive.
    pub fn note_event(&self) {
        self.events_seen.fetch_add(1, Ordering::Relaxed);
    }

    pub fn input_events_seen(&self) -> u64 {
        self.events_seen.load(Ordering::Relaxed)
    }

    fn idle_ms(&self) -> Option<u64> {
        match self.last_input.load(Ordering::Acquire) {
            0 => None,
            last => Some(self.now_ms().saturating_sub(last)),
        }
    }

    /// True when the person used the mouse or keyboard within the last `ms`.
    pub fn user_active_within(&self, ms: u64) -> bool {
        self.idle_ms().is_some_and(|idle| idle <= ms)
    }

    /// Is the pause after the person's last input still running? The exact
    /// opposite of what `wait_clear` waits for.
    pub fn paused(&self) -> bool {
        self.idle_ms().is_some_and(|idle| idle < self.pause_ms)
    }

    /// Wait until the person has been idle for the configured pause.
    /// Returns `Err(Stopped)` at once if stopped, and `Err(Paused)` if the
    /// person is still active after `max_wait_ms`.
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

/// A stop hotkey: which modifiers, and the virtual key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    pub vk: u16,
}

/// Parse a stop hotkey, or `None` when the chord is empty (no hotkey). A
/// hotkey is one key with modifiers; a function key may stand alone, any
/// other key may not, because it would be taken away from every app.
pub fn hotkey_parts(chord: &str) -> Result<Option<Hotkey>> {
    if chord.trim().is_empty() {
        return Ok(None);
    }
    let mut hot = Hotkey {
        ctrl: false,
        shift: false,
        alt: false,
        win: false,
        vk: 0,
    };
    let mut key = None;
    for k in keys::parse_chord(chord)? {
        if k.modifier {
            match k.vk {
                VK_CONTROL => hot.ctrl = true,
                VK_SHIFT => hot.shift = true,
                VK_MENU => hot.alt = true,
                VK_LWIN => hot.win = true,
                _ => {}
            }
        } else {
            key = Some(k.vk);
        }
    }
    let Some(vk) = key else {
        return Err(Error::invalid(format!(
            "stop hotkey {chord:?} needs a key that is not a modifier"
        )));
    };
    let function_key = (VK_F1..VK_F1 + 24).contains(&vk);
    if !(hot.ctrl || hot.shift || hot.alt || hot.win || function_key) {
        return Err(Error::invalid(format!(
            "stop hotkey {chord:?} needs ctrl, alt, shift or win with it"
        )));
    }
    hot.vk = vk;
    Ok(Some(hot))
}

/// Is an input device one of the X server's XTEST devices? The server
/// names them "Virtual core XTEST pointer" and "Virtual core XTEST
/// keyboard" (xserver `Xext/xtest.c`, read 2026-12-18), and every event
/// sent through the XTEST extension comes from one of them. Their events
/// are software's, this engine's included, and never count as the person's.
pub fn is_xtest_device(name: &str) -> bool {
    name.contains("XTEST")
}

/// Which modifier (0 Shift, 1 Lock, 2 Control, 3 to 7 Mod1 to Mod5) a key
/// is, from the reply to `GetModifierMapping`: `per` keycodes for each of
/// the eight modifiers, in that order, 0 for an unused slot.
pub fn modifier_index(mapping: &[u8], per: usize, code: u8) -> Option<u8> {
    if per == 0 || code == 0 {
        return None;
    }
    mapping
        .chunks(per)
        .take(8)
        .position(|keys| keys.contains(&code))
        .map(|i| i as u8)
}

/// The modifier masks to grab a key with so the grab holds whatever Caps
/// Lock and Num Lock are doing: a passive grab matches the modifier state
/// exactly, so each combination of the two is its own grab.
pub fn grab_masks(base: u16, caps: u16, num: u16) -> Vec<u16> {
    let mut out = vec![base];
    for extra in [caps, num, caps | num] {
        let mask = base | extra;
        if !out.contains(&mask) {
            out.push(mask);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_the_persons_from_its_press_to_its_release() {
        let g = GuardState::new(100);
        g.note_key(38, true);
        assert!(g.persons_key(38) && !g.persons_key(39));
        g.note_key(38, false);
        assert!(!g.persons_key(38));
        // Down from before counts for nothing once it is forgotten.
        g.note_key(38, true);
        g.forget_key(38);
        assert!(!g.persons_key(38));
    }

    #[test]
    fn the_first_stop_reason_is_kept() {
        let g = GuardState::new(1500);
        assert!(!g.stopped());
        assert_eq!(g.stop_reason(), None);
        g.stop("asked to");
        g.stop("again");
        assert!(g.stopped());
        assert_eq!(g.stop_reason().as_deref(), Some("asked to"));
    }

    #[test]
    fn a_press_of_the_stop_key_counts_also_after_another_stop() {
        let g = GuardState::new(1500);
        g.stop("asked to");
        assert_eq!(g.stop_key_presses(), 0);
        g.stop_key_pressed();
        assert_eq!(g.stop_key_presses(), 1);
        assert_eq!(g.stop_reason().as_deref(), Some("asked to"));
        let g = GuardState::new(1500);
        g.stop_key_pressed();
        assert_eq!(g.stop_reason().as_deref(), Some(STOP_KEY_REASON));
    }

    #[test]
    fn input_pauses_for_a_while() {
        let g = GuardState::new(300);
        assert!(!g.paused());
        assert!(g.wait_clear(0).is_ok());
        // The pause is counted from the input, so the test measures from
        // there too and does not depend on how fast its own lines run.
        let seen = Instant::now();
        g.note_user_input();
        assert!(g.paused());
        assert!(g.user_active_within(1000));
        assert_eq!(g.wait_clear(0).unwrap_err().code, ErrorCode::Paused);
        // Waiting long enough clears it.
        assert!(g.wait_clear(5000).is_ok());
        assert!(seen.elapsed() >= Duration::from_millis(300));
        assert!(!g.paused());
    }

    #[test]
    fn a_stop_ends_a_wait_at_once() {
        let g = GuardState::new(5000);
        g.note_user_input();
        g.stop("stop key");
        let err = g.wait_clear(5000).unwrap_err();
        assert_eq!(err.code, ErrorCode::Stopped);
        assert!(err.message.contains("stop key"));
    }

    #[test]
    fn events_are_counted() {
        let g = GuardState::new(1500);
        g.note_event();
        g.note_event();
        assert_eq!(g.input_events_seen(), 2);
    }

    #[test]
    fn the_default_hotkey_parses() {
        let hot = hotkey_parts(&GuardConfig::default().stop_hotkey)
            .unwrap()
            .unwrap();
        assert_eq!(
            hot,
            Hotkey {
                ctrl: true,
                shift: true,
                alt: true,
                win: false,
                vk: 0x58
            }
        );
        assert_eq!(hotkey_parts("  ").unwrap(), None);
        assert!(hotkey_parts("f9").unwrap().is_some());
        assert_eq!(hotkey_parts("x").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(hotkey_parts("ctrl").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(
            hotkey_parts("ctrl+nosuchkey").unwrap_err().code,
            ErrorCode::Invalid
        );
    }

    #[test]
    fn xtest_devices_are_told_apart_by_name() {
        assert!(is_xtest_device("Virtual core XTEST pointer"));
        assert!(is_xtest_device("Virtual core XTEST keyboard"));
        assert!(!is_xtest_device("Virtual core pointer"));
        assert!(!is_xtest_device("AT Translated Set 2 keyboard"));
    }

    #[test]
    fn modifiers_are_found_in_the_mapping() {
        // Two keycodes per modifier: Shift 50 62, Lock 66, Control 37 105,
        // Mod1 64 108, Mod2 77, Mod3 none, Mod4 133 134, Mod5 92.
        let mapping = [
            50, 62, 66, 0, 37, 105, 64, 108, 77, 0, 0, 0, 133, 134, 92, 0,
        ];
        assert_eq!(modifier_index(&mapping, 2, 50), Some(0));
        assert_eq!(modifier_index(&mapping, 2, 66), Some(1));
        assert_eq!(modifier_index(&mapping, 2, 105), Some(2));
        assert_eq!(modifier_index(&mapping, 2, 64), Some(3));
        assert_eq!(modifier_index(&mapping, 2, 77), Some(4));
        assert_eq!(modifier_index(&mapping, 2, 133), Some(6));
        assert_eq!(modifier_index(&mapping, 2, 99), None);
        assert_eq!(modifier_index(&mapping, 2, 0), None);
        assert_eq!(modifier_index(&mapping, 0, 50), None);
    }

    #[test]
    fn a_grab_is_made_for_every_lock_state() {
        assert_eq!(
            grab_masks(0b1101, 0b10, 0b10000),
            vec![0b1101, 0b1111, 0b11101, 0b11111]
        );
        // No Num Lock on this keyboard: two grabs, not four.
        assert_eq!(grab_masks(0b1101, 0b10, 0), vec![0b1101, 0b1111]);
    }
}
