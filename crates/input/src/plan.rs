//! Works out which input events to send. Pure: no operating-system calls, so
//! its tests run anywhere. `send.rs` turns the result into `SendInput` calls.

use deskhawk_scene::keys::{VK_RETURN, VK_TAB};

use crate::Key;

/// One keyboard event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyEvent {
    /// A virtual key going down or up.
    Vk { vk: u16, down: bool },
    /// One UTF-16 unit going down or up, sent as a Unicode keystroke.
    Unit { unit: u16, down: bool },
}

impl KeyEvent {
    fn is_down(self) -> bool {
        match self {
            KeyEvent::Vk { down, .. } | KeyEvent::Unit { down, .. } => down,
        }
    }

    /// The same key with the other direction.
    fn released(self) -> KeyEvent {
        match self {
            KeyEvent::Vk { vk, .. } => KeyEvent::Vk { vk, down: false },
            KeyEvent::Unit { unit, .. } => KeyEvent::Unit { unit, down: false },
        }
    }

    fn same_key(self, other: KeyEvent) -> bool {
        self.released() == other.released()
    }
}

/// Append the events that type one character: "\n" is Enter, "\t" is Tab,
/// "\r" is nothing, anything else is its UTF-16 units, each down then up.
pub(crate) fn char_events(c: char, out: &mut Vec<KeyEvent>) {
    match c {
        '\r' => {}
        '\n' => tap_vk(VK_RETURN, out),
        '\t' => tap_vk(VK_TAB, out),
        _ => {
            let mut buf = [0u16; 2];
            for &unit in c.encode_utf16(&mut buf).iter() {
                out.push(KeyEvent::Unit { unit, down: true });
                out.push(KeyEvent::Unit { unit, down: false });
            }
        }
    }
}

fn tap_vk(vk: u16, out: &mut Vec<KeyEvent>) {
    out.push(KeyEvent::Vk { vk, down: true });
    out.push(KeyEvent::Vk { vk, down: false });
}

/// The events for a whole text, cut into batches of at most `max_events`
/// (when one character fits) that never split a character.
pub(crate) fn text_batches(text: &str, max_events: usize) -> Vec<Vec<KeyEvent>> {
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut one = Vec::with_capacity(4);
    for c in text.chars() {
        one.clear();
        char_events(c, &mut one);
        if !batch.is_empty() && batch.len() + one.len() > max_events {
            batches.push(std::mem::take(&mut batch));
        }
        batch.extend_from_slice(&one);
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

/// The events for a parsed chord: every key down in order (modifiers come
/// first in a parsed chord), then every key up in reverse.
pub(crate) fn chord_events(keys: &[Key]) -> Vec<KeyEvent> {
    let downs = keys.iter().map(|k| KeyEvent::Vk {
        vk: k.vk,
        down: true,
    });
    let ups = keys.iter().rev().map(|k| KeyEvent::Vk {
        vk: k.vk,
        down: false,
    });
    downs.chain(ups).collect()
}

/// The key-up events that release what is still held after only the first
/// `sent` of `events` went in, last pressed first.
pub(crate) fn still_down(events: &[KeyEvent], sent: usize) -> Vec<KeyEvent> {
    let mut held: Vec<KeyEvent> = Vec::new();
    for &ev in events.iter().take(sent) {
        if ev.is_down() {
            if !held.iter().any(|h| h.same_key(ev)) {
                held.push(ev);
            }
        } else {
            held.retain(|h| !h.same_key(ev));
        }
    }
    held.into_iter().rev().map(KeyEvent::released).collect()
}

/// Turn a pixel position into the 0..=65535 scale that absolute mouse input
/// uses. `origin` and `extent` are the left (or top) edge and the width (or
/// height) of the virtual desktop in pixels.
///
/// The system maps the value back with `pixel = value * extent / 65536`,
/// rounding down, so the value is rounded up to land on the pixel asked for.
pub(crate) fn abs_coord(pos: i32, origin: i32, extent: i32) -> i32 {
    if extent <= 0 {
        return 0;
    }
    let offset = (pos as i64 - origin as i64).clamp(0, extent as i64 - 1);
    let value = (offset * 65536 + extent as i64 - 1) / extent as i64;
    value.clamp(0, 65535) as i32
}

/// What [`crate::scroll_at_while`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scrolled {
    /// Wheel notches sent, both directions together.
    pub notches: usize,
    /// `keep_going` said no before every notch was sent.
    pub interrupted: bool,
}

/// What [`crate::type_text_while`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Typed {
    /// Characters of the text sent, counted from its start.
    pub sent: usize,
    /// `keep_going` said no before the whole text was sent.
    pub interrupted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(unit: u16, down: bool) -> KeyEvent {
        KeyEvent::Unit { unit, down }
    }
    fn vk(vk: u16, down: bool) -> KeyEvent {
        KeyEvent::Vk { vk, down }
    }
    fn text_events(text: &str) -> Vec<KeyEvent> {
        text_batches(text, usize::MAX)
            .into_iter()
            .flatten()
            .collect()
    }

    #[test]
    fn plain_text_is_unicode_units_down_then_up() {
        assert_eq!(
            text_events("hi"),
            [
                unit(0x68, true),
                unit(0x68, false),
                unit(0x69, true),
                unit(0x69, false)
            ]
        );
    }

    #[test]
    fn accented_and_astral_characters() {
        // é is one unit; 😀 (U+1F600) is the surrogate pair D83D DE00.
        assert_eq!(
            text_events("é😀"),
            [
                unit(0xE9, true),
                unit(0xE9, false),
                unit(0xD83D, true),
                unit(0xD83D, false),
                unit(0xDE00, true),
                unit(0xDE00, false)
            ]
        );
    }

    #[test]
    fn newline_is_enter_tab_is_tab_and_cr_is_dropped() {
        assert_eq!(text_events("\n"), [vk(0x0D, true), vk(0x0D, false)]);
        assert_eq!(text_events("\t"), [vk(0x09, true), vk(0x09, false)]);
        assert_eq!(text_events("\r"), []);
        assert_eq!(
            text_events("a\r\nb"),
            [
                unit(0x61, true),
                unit(0x61, false),
                vk(0x0D, true),
                vk(0x0D, false),
                unit(0x62, true),
                unit(0x62, false)
            ]
        );
    }

    #[test]
    fn empty_text_has_no_events() {
        assert!(text_batches("", 8).is_empty());
    }

    #[test]
    fn batches_keep_order_and_never_split_a_character() {
        let text = "ab😀c\nd";
        let batches = text_batches(text, 4);
        assert_eq!(batches.concat(), text_events(text));
        for b in &batches {
            assert!(b.len() <= 4 && b.len() % 2 == 0, "{b:?}");
            // Every key that goes down in a batch comes up in the same batch.
            assert!(still_down(b, b.len()).is_empty());
        }
        // "ab" | "😀" | "c\n" | "d"
        assert_eq!(batches.len(), 4);
        // A limit smaller than one character still sends the character whole.
        let tiny = text_batches("😀", 2);
        assert_eq!(tiny.len(), 1);
        assert_eq!(tiny[0].len(), 4);
    }

    #[test]
    fn chord_presses_in_order_and_releases_in_reverse() {
        let keys = deskhawk_scene::keys::parse_chord("ctrl+shift+s").unwrap();
        assert_eq!(
            chord_events(&keys),
            [
                vk(0x11, true),
                vk(0x10, true),
                vk(0x53, true),
                vk(0x53, false),
                vk(0x10, false),
                vk(0x11, false)
            ]
        );
        let lone = deskhawk_scene::keys::parse_chord("shift").unwrap();
        assert_eq!(chord_events(&lone), [vk(0x10, true), vk(0x10, false)]);
        let single = deskhawk_scene::keys::parse_chord("enter").unwrap();
        assert_eq!(chord_events(&single), [vk(0x0D, true), vk(0x0D, false)]);
    }

    #[test]
    fn still_down_releases_exactly_what_went_in() {
        let keys = deskhawk_scene::keys::parse_chord("ctrl+shift+s").unwrap();
        let events = chord_events(&keys);
        assert_eq!(still_down(&events, 0), []);
        assert_eq!(still_down(&events, 1), [vk(0x11, false)]);
        assert_eq!(still_down(&events, 2), [vk(0x10, false), vk(0x11, false)]);
        assert_eq!(
            still_down(&events, 3),
            [vk(0x53, false), vk(0x10, false), vk(0x11, false)]
        );
        assert_eq!(still_down(&events, 4), [vk(0x10, false), vk(0x11, false)]);
        assert_eq!(still_down(&events, 5), [vk(0x11, false)]);
        assert_eq!(still_down(&events, 6), []);
        // More than there is: the same as all of it.
        assert_eq!(still_down(&events, 99), []);
    }

    #[test]
    fn still_down_for_text() {
        let events = text_events("a😀");
        assert_eq!(still_down(&events, 1), [unit(0x61, false)]);
        assert_eq!(still_down(&events, 2), []);
        assert_eq!(still_down(&events, 3), [unit(0xD83D, false)]);
    }

    /// The system's side of the mapping, as documented for absolute input.
    fn back_to_pixel(value: i32, origin: i32, extent: i32) -> i32 {
        origin + ((value as i64 * extent as i64) / 65536) as i32
    }

    #[test]
    fn abs_coord_lands_on_the_pixel_asked_for() {
        // A single screen, a wide desktop, and one with a screen to the left
        // of the primary (negative origin).
        for (origin, extent) in [
            (0, 1920),
            (0, 1080),
            (0, 2880),
            (0, 1800),
            (0, 5760),
            (-2560, 6400),
            (-1440, 4000),
            (0, 1),
            (0, 65536),
        ] {
            let step = (extent / 997).max(1);
            let mut pos = origin;
            while pos < origin + extent {
                let v = abs_coord(pos, origin, extent);
                assert!((0..=65535).contains(&v));
                assert_eq!(
                    back_to_pixel(v, origin, extent),
                    pos,
                    "pos {pos} on {origin}+{extent}"
                );
                pos += step;
            }
            let last = origin + extent - 1;
            assert_eq!(
                back_to_pixel(abs_coord(last, origin, extent), origin, extent),
                last
            );
        }
    }

    #[test]
    fn abs_coord_clamps_points_off_the_desktop() {
        assert_eq!(abs_coord(-50, 0, 1920), 0);
        assert_eq!(abs_coord(5000, 0, 1920), abs_coord(1919, 0, 1920));
        assert_eq!(abs_coord(10, 0, 0), 0);
    }
}
