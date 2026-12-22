//! Works out which input events to send. Pure: no operating-system calls,
//! so its tests run anywhere. `mac/input.rs` turns the result into Quartz
//! events.

use deskhawk_core::MouseButton;

use crate::keycodes::{MacKey, KC_RETURN, KC_TAB};

/// The pointer rests this long on a spot before a click or a wheel turn, so
/// the app under it sees the pointer arrive first (as in the Windows backend).
pub const HOVER_MS: u32 = 12;
/// Characters typed between two short pauses.
pub const TEXT_BATCH: usize = 16;
/// The pause after each batch of typed characters.
pub const TEXT_PAUSE_MS: u32 = 2;
/// Most wheel notches one scroll step sends on each axis.
pub const MAX_NOTCHES: i32 = 1000;
/// Most lines one wheel event carries; more are sent as several events.
pub const WHEEL_CHUNK: i32 = 10;
/// The sign of `wheel1` that moves the view down. The shared contract says a
/// positive `dy` scrolls down. Apple's pages read on 2026-12-18 do not say
/// which sign `CGEventCreateScrollWheelEvent2` takes for "down"; -1 is the
/// convention macOS mouse drivers use. TESTING.md step 10 checks it on a real
/// Mac; if the view moves the wrong way, this is the one place to change.
pub const WHEEL_DOWN_SIGN: i32 = -1;
/// The same for `wheel2` and "right".
pub const WHEEL_RIGHT_SIGN: i32 = -1;

/// One event to post, in screen points with the origin at the top left of
/// the main display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// Move the pointer.
    Move { x: i32, y: i32 },
    /// Move the pointer while this button is down.
    Drag { x: i32, y: i32, button: MouseButton },
    /// A mouse button goes down. `clicks` is 1 for a first press, 2 for the
    /// press that makes a double click, 3 for a triple click. `flags` are
    /// the modifiers that go with the click; an app reads them here.
    Down {
        x: i32,
        y: i32,
        button: MouseButton,
        clicks: u8,
        flags: u64,
    },
    /// The button comes up again, with the same `clicks` and `flags`.
    Up {
        x: i32,
        y: i32,
        button: MouseButton,
        clicks: u8,
        flags: u64,
    },
    /// A key goes down or up. `flags` is the modifier mask in force.
    Key { code: u16, down: bool, flags: u64 },
    /// A keystroke that carries text instead of a key: the UTF-16 units of
    /// one character.
    Text { units: Vec<u16>, down: bool },
    /// Turn the wheel at a spot, by lines. The signs are the system's.
    Wheel {
        x: i32,
        y: i32,
        wheel1: i32,
        wheel2: i32,
    },
    /// Wait before the next event.
    Pause { ms: u32 },
}

/// The events for a parsed chord: every key down in order (modifiers come
/// first), then every key up in reverse. Each event carries the modifier
/// flags held at that moment, which is what apps read a shortcut from.
pub fn chord_plan(keys: &[MacKey]) -> Vec<InputEvent> {
    let mut out = Vec::with_capacity(keys.len() * 2);
    let mut flags = 0u64;
    for k in keys {
        flags |= k.flag;
        out.push(InputEvent::Key {
            code: k.code,
            down: true,
            flags,
        });
    }
    for k in keys.iter().rev() {
        // A modifier that comes up is no longer part of the mask.
        flags &= !k.flag;
        out.push(InputEvent::Key {
            code: k.code,
            down: false,
            flags,
        });
    }
    out
}

/// The events that take the pointer to a point, where it rests a moment.
pub fn go_plan(x: i32, y: i32) -> Vec<InputEvent> {
    vec![
        InputEvent::Move { x, y },
        InputEvent::Pause { ms: HOVER_MS },
    ]
}

/// The events for `count` clicks at a point: move there, rest a moment,
/// then press and release, numbering the clicks so the app sees a double or
/// triple click. `flags` are the modifiers held around them.
pub fn click_plan(x: i32, y: i32, button: MouseButton, count: u8, flags: u64) -> Vec<InputEvent> {
    let mut out = go_plan(x, y);
    for clicks in 1..=count.clamp(1, 3) {
        out.push(InputEvent::Down {
            x,
            y,
            button,
            clicks,
            flags,
        });
        out.push(InputEvent::Up {
            x,
            y,
            button,
            clicks,
            flags,
        });
    }
    out
}

/// The events that rest the pointer on a point. It comes from `beside`, a
/// point next to it, so that the app sees it move even if it was there
/// already.
pub fn hover_plan(at: (i32, i32), beside: (i32, i32)) -> Vec<InputEvent> {
    vec![
        InputEvent::Move {
            x: beside.0,
            y: beside.1,
        },
        InputEvent::Pause { ms: HOVER_MS },
        InputEvent::Move { x: at.0, y: at.1 },
    ]
}

/// The events for a wheel turn at a point. Positive `dy` scrolls down and
/// positive `dx` scrolls right, in notches (lines).
pub fn scroll_plan(x: i32, y: i32, dx: i32, dy: i32) -> Vec<InputEvent> {
    let mut out = vec![
        InputEvent::Move { x, y },
        InputEvent::Pause { ms: HOVER_MS },
    ];
    let mut left_y = dy.clamp(-MAX_NOTCHES, MAX_NOTCHES);
    let mut left_x = dx.clamp(-MAX_NOTCHES, MAX_NOTCHES);
    while left_y != 0 || left_x != 0 {
        let step_y = left_y.clamp(-WHEEL_CHUNK, WHEEL_CHUNK);
        let step_x = left_x.clamp(-WHEEL_CHUNK, WHEEL_CHUNK);
        left_y -= step_y;
        left_x -= step_x;
        out.push(InputEvent::Wheel {
            x,
            y,
            wheel1: step_y * WHEEL_DOWN_SIGN,
            wheel2: step_x * WHEEL_RIGHT_SIGN,
        });
    }
    out
}

/// Every event that types a text, in one list: the batches of
/// [`text_batches`] joined.
#[cfg(test)]
pub fn text_plan(text: &str) -> Vec<InputEvent> {
    text_batches(text)
        .into_iter()
        .flat_map(|(events, _)| events)
        .collect()
}

/// The events that type a text: "\n" is Return, "\t" is Tab, "\r" is
/// nothing, anything else is a keystroke carrying that character. They come
/// in batches of [`TEXT_BATCH`] typed characters, each ending with a short
/// pause so a slow app keeps up, and each with the number of characters of
/// the text it covers (a "\r" counts with the batch it sits in). No key is
/// held at the end of a batch, so typing can stop between two.
pub fn text_batches(text: &str) -> Vec<(Vec<InputEvent>, usize)> {
    let mut batches = Vec::new();
    let mut out = Vec::new();
    let mut covered = 0usize;
    let mut typed = 0usize;
    for c in text.chars() {
        covered += 1;
        match c {
            '\r' => continue,
            '\n' => tap(KC_RETURN, &mut out),
            '\t' => tap(KC_TAB, &mut out),
            _ => {
                let mut buf = [0u16; 2];
                let units = c.encode_utf16(&mut buf).to_vec();
                out.push(InputEvent::Text {
                    units: units.clone(),
                    down: true,
                });
                out.push(InputEvent::Text { units, down: false });
            }
        }
        typed += 1;
        if typed.is_multiple_of(TEXT_BATCH) {
            out.push(InputEvent::Pause { ms: TEXT_PAUSE_MS });
            batches.push((std::mem::take(&mut out), covered));
            covered = 0;
        }
    }
    if covered > 0 {
        batches.push((out, covered));
    }
    batches
}

fn tap(code: u16, out: &mut Vec<InputEvent>) {
    out.push(InputEvent::Key {
        code,
        down: true,
        flags: 0,
    });
    out.push(InputEvent::Key {
        code,
        down: false,
        flags: 0,
    });
}

/// The events that let go of what is still held after only the first `sent`
/// of `events` went out: keys and mouse buttons, last pressed first. Used
/// when posting stops half way, so no key or button stays down.
pub fn releases(events: &[InputEvent], sent: usize) -> Vec<InputEvent> {
    let mut held: Vec<InputEvent> = Vec::new();
    for ev in events.iter().take(sent) {
        match ev {
            InputEvent::Key {
                code,
                down: true,
                flags,
            } if !held
                .iter()
                .any(|h| matches!(h, InputEvent::Key { code: c, .. } if c == code)) =>
            {
                held.push(InputEvent::Key {
                    code: *code,
                    down: false,
                    flags: *flags,
                });
            }
            // A key that is already held is not held twice.
            InputEvent::Key { down: true, .. } => {}
            InputEvent::Key {
                code, down: false, ..
            } => held.retain(|h| !matches!(h, InputEvent::Key { code: c, .. } if c == code)),
            InputEvent::Down {
                x,
                y,
                button,
                clicks,
                ..
            } => held.push(InputEvent::Up {
                x: *x,
                y: *y,
                button: *button,
                clicks: *clicks,
                flags: 0,
            }),
            InputEvent::Up { button, .. } => {
                held.retain(|h| !matches!(h, InputEvent::Up { button: b, .. } if b == button))
            }
            _ => {}
        }
    }
    held.reverse();
    // Whatever is let go, no modifier is claimed to be held any more.
    for ev in &mut held {
        if let InputEvent::Key { flags, .. } = ev {
            *flags = 0;
        }
    }
    held
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keycodes::{parse_chord, FLAG_COMMAND, FLAG_SHIFT, KC_COMMAND, KC_SHIFT};

    fn key(code: u16, down: bool, flags: u64) -> InputEvent {
        InputEvent::Key { code, down, flags }
    }

    #[test]
    fn a_chord_goes_down_in_order_and_up_in_reverse_with_its_flags() {
        let plan = chord_plan(&parse_chord("cmd+shift+s").unwrap());
        assert_eq!(
            plan,
            vec![
                key(KC_COMMAND, true, FLAG_COMMAND),
                key(KC_SHIFT, true, FLAG_COMMAND | FLAG_SHIFT),
                key(0x01, true, FLAG_COMMAND | FLAG_SHIFT),
                key(0x01, false, FLAG_COMMAND | FLAG_SHIFT),
                key(KC_SHIFT, false, FLAG_COMMAND),
                key(KC_COMMAND, false, 0),
            ]
        );
    }

    #[test]
    fn a_plain_key_is_one_press_with_no_flags() {
        assert_eq!(
            chord_plan(&parse_chord("enter").unwrap()),
            vec![key(KC_RETURN, true, 0), key(KC_RETURN, false, 0)]
        );
        // A modifier alone: its flag is set while it is down and clear after.
        assert_eq!(
            chord_plan(&parse_chord("shift").unwrap()),
            vec![key(KC_SHIFT, true, FLAG_SHIFT), key(KC_SHIFT, false, 0)]
        );
    }

    #[test]
    fn every_key_that_goes_down_comes_up() {
        for chord in ["ctrl+alt+shift+x", "cmd+a", "f5", "win+r"] {
            let plan = chord_plan(&parse_chord(chord).unwrap());
            assert!(releases(&plan, plan.len()).is_empty(), "{chord}");
            assert_eq!(plan.len() % 2, 0);
        }
    }

    #[test]
    fn a_click_moves_rests_presses_and_releases() {
        assert_eq!(
            click_plan(100, 200, MouseButton::Left, 1, FLAG_COMMAND),
            vec![
                InputEvent::Move { x: 100, y: 200 },
                InputEvent::Pause { ms: HOVER_MS },
                InputEvent::Down {
                    x: 100,
                    y: 200,
                    button: MouseButton::Left,
                    clicks: 1,
                    flags: FLAG_COMMAND
                },
                InputEvent::Up {
                    x: 100,
                    y: 200,
                    button: MouseButton::Left,
                    clicks: 1,
                    flags: FLAG_COMMAND
                },
            ]
        );
    }

    #[test]
    fn a_hover_comes_from_beside() {
        let hover = hover_plan((7, 8), (6, 8));
        assert_eq!(hover[0], InputEvent::Move { x: 6, y: 8 });
        assert_eq!(hover[2], InputEvent::Move { x: 7, y: 8 });
        assert!(releases(&hover, hover.len()).is_empty());
    }

    #[test]
    fn a_double_click_numbers_its_clicks() {
        let plan = click_plan(5, 6, MouseButton::Right, 2, 0);
        let states: Vec<(bool, u8)> = plan
            .iter()
            .filter_map(|e| match e {
                InputEvent::Down {
                    clicks,
                    button: MouseButton::Right,
                    ..
                } => Some((true, *clicks)),
                InputEvent::Up {
                    clicks,
                    button: MouseButton::Right,
                    ..
                } => Some((false, *clicks)),
                _ => None,
            })
            .collect();
        assert_eq!(states, vec![(true, 1), (false, 1), (true, 2), (false, 2)]);
        // More than three is cut to three; zero still clicks once.
        assert_eq!(click_plan(0, 0, MouseButton::Left, 9, 0).len(), 2 + 6);
        assert_eq!(click_plan(0, 0, MouseButton::Left, 0, 0).len(), 2 + 2);
        assert!(releases(&plan, plan.len()).is_empty());
    }

    #[test]
    fn scrolling_down_uses_the_down_sign_and_is_cut_into_chunks() {
        let plan = scroll_plan(10, 20, 0, 3);
        assert_eq!(plan[0], InputEvent::Move { x: 10, y: 20 });
        assert_eq!(
            plan[2],
            InputEvent::Wheel {
                x: 10,
                y: 20,
                wheel1: 3 * WHEEL_DOWN_SIGN,
                wheel2: 0
            }
        );
        assert_eq!(plan.len(), 3);

        let big = scroll_plan(0, 0, -4, 25);
        let wheels: Vec<(i32, i32)> = big
            .iter()
            .filter_map(|e| match e {
                InputEvent::Wheel { wheel1, wheel2, .. } => Some((*wheel1, *wheel2)),
                _ => None,
            })
            .collect();
        assert_eq!(wheels.len(), 3);
        assert_eq!(
            wheels.iter().map(|w| w.0).sum::<i32>(),
            25 * WHEEL_DOWN_SIGN
        );
        assert_eq!(
            wheels.iter().map(|w| w.1).sum::<i32>(),
            -4 * WHEEL_RIGHT_SIGN
        );
        assert!(wheels
            .iter()
            .all(|w| w.0.abs() <= WHEEL_CHUNK && w.1.abs() <= WHEEL_CHUNK));
    }

    #[test]
    fn a_huge_scroll_is_capped_and_no_scroll_sends_no_wheel() {
        let wheels = scroll_plan(0, 0, 0, i32::MAX)
            .iter()
            .filter(|e| matches!(e, InputEvent::Wheel { .. }))
            .count();
        assert_eq!(wheels as i32, MAX_NOTCHES / WHEEL_CHUNK);
        assert_eq!(scroll_plan(0, 0, 0, 0).len(), 2);
    }

    #[test]
    fn text_is_typed_as_characters_with_enter_and_tab_as_keys() {
        let plan = text_plan("a\r\n\té");
        assert_eq!(
            plan,
            vec![
                InputEvent::Text {
                    units: vec![0x61],
                    down: true
                },
                InputEvent::Text {
                    units: vec![0x61],
                    down: false
                },
                key(KC_RETURN, true, 0),
                key(KC_RETURN, false, 0),
                key(KC_TAB, true, 0),
                key(KC_TAB, false, 0),
                InputEvent::Text {
                    units: vec![0xE9],
                    down: true
                },
                InputEvent::Text {
                    units: vec![0xE9],
                    down: false
                },
            ]
        );
    }

    #[test]
    fn a_character_outside_the_basic_plane_stays_in_one_event() {
        let plan = text_plan("😀");
        assert_eq!(plan.len(), 2);
        assert!(matches!(&plan[0], InputEvent::Text { units, down: true } if units.len() == 2));
    }

    #[test]
    fn long_text_pauses_between_batches() {
        let plan = text_plan(&"x".repeat(TEXT_BATCH * 2 + 1));
        let pauses = plan
            .iter()
            .filter(|e| matches!(e, InputEvent::Pause { .. }))
            .count();
        assert_eq!(pauses, 2);
        assert!(text_plan("").is_empty());
    }

    #[test]
    fn text_batches_cover_every_character_and_hold_no_key_at_their_end() {
        let text = format!(
            "{}\r\n{}\r",
            "a".repeat(TEXT_BATCH - 1),
            "é".repeat(TEXT_BATCH + 3)
        );
        let batches = text_batches(&text);
        assert_eq!(
            batches.iter().map(|(_, n)| n).sum::<usize>(),
            text.chars().count()
        );
        let joined: Vec<InputEvent> = batches
            .iter()
            .flat_map(|(e, _)| e.iter().cloned())
            .collect();
        assert_eq!(joined, text_plan(&text));
        for (events, _) in &batches {
            assert!(
                releases(events, events.len()).is_empty(),
                "a batch leaves nothing held"
            );
        }
        // 15 "a", "\r" and "\n" fill the first batch; the "\r" counts there.
        assert_eq!(batches[0].1, TEXT_BATCH + 1);
        assert!(text_batches("").is_empty());
        assert_eq!(text_batches("\r"), vec![(Vec::new(), 1)]);
    }

    #[test]
    fn a_plan_cut_short_releases_what_is_held() {
        let plan = chord_plan(&parse_chord("cmd+shift+s").unwrap());
        // After the three key-downs only.
        assert_eq!(
            releases(&plan, 3),
            vec![
                key(0x01, false, 0),
                key(KC_SHIFT, false, 0),
                key(KC_COMMAND, false, 0)
            ]
        );
        assert_eq!(releases(&plan, 1), vec![key(KC_COMMAND, false, 0)]);
        assert!(releases(&plan, 0).is_empty());

        let click = click_plan(1, 2, MouseButton::Left, 1, FLAG_SHIFT);
        assert_eq!(
            releases(&click, 3),
            vec![InputEvent::Up {
                x: 1,
                y: 2,
                button: MouseButton::Left,
                clicks: 1,
                flags: 0
            }]
        );
    }
}
