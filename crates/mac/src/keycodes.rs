//! From the chord parser's keys to macOS virtual key codes and modifier
//! flags. Pure: no operating-system calls, so its tests run anywhere.
//!
//! `keys.rs` is shared with the Windows input crate and names keys by
//! Windows virtual-key code. This module maps each of them to the macOS key
//! code of the same physical key on a US keyboard (`kVK_ANSI_*`, `kVK_*` in
//! Apple's `HIToolbox/Events.h`).
//!
//! The key code values were checked on 2026-12-18 against the `KeyCode`
//! table of the `core-graphics` crate, version 0.25.0, read on docs.rs. The
//! flag values are `CGEventFlags` in `objc2-core-graphics` 0.3.2.

use deskhawk_scene::keys::{self, *};

use crate::{Error, Key, Result};

/// `kCGEventFlagMaskShift`.
pub const FLAG_SHIFT: u64 = 0x0002_0000;
/// `kCGEventFlagMaskControl`.
pub const FLAG_CONTROL: u64 = 0x0004_0000;
/// `kCGEventFlagMaskAlternate` (the Option key).
pub const FLAG_OPTION: u64 = 0x0008_0000;
/// `kCGEventFlagMaskCommand`.
pub const FLAG_COMMAND: u64 = 0x0010_0000;
/// The four modifier flags a chord can hold.
pub const FLAG_MODIFIERS: u64 = FLAG_SHIFT | FLAG_CONTROL | FLAG_OPTION | FLAG_COMMAND;

pub const KC_RETURN: u16 = 0x24;
pub const KC_TAB: u16 = 0x30;
pub const KC_SPACE: u16 = 0x31;
/// The key above Return that deletes backwards ("Backspace" on a PC keyboard).
pub const KC_DELETE: u16 = 0x33;
pub const KC_ESCAPE: u16 = 0x35;
pub const KC_COMMAND: u16 = 0x37;
pub const KC_SHIFT: u16 = 0x38;
pub const KC_OPTION: u16 = 0x3A;
pub const KC_CONTROL: u16 = 0x3B;
/// The Help key, which sits where Insert is on a PC keyboard.
pub const KC_HELP: u16 = 0x72;
pub const KC_HOME: u16 = 0x73;
pub const KC_PAGE_UP: u16 = 0x74;
pub const KC_FORWARD_DELETE: u16 = 0x75;
pub const KC_END: u16 = 0x77;
pub const KC_PAGE_DOWN: u16 = 0x79;
pub const KC_LEFT: u16 = 0x7B;
pub const KC_RIGHT: u16 = 0x7C;
pub const KC_DOWN: u16 = 0x7D;
pub const KC_UP: u16 = 0x7E;

/// `kVK_ANSI_A` to `kVK_ANSI_Z`, in alphabet order.
const LETTERS: [u16; 26] = [
    0x00, 0x0B, 0x08, 0x02, 0x0E, 0x03, 0x05, 0x04, 0x22, 0x26, 0x28, 0x25, 0x2E, 0x2D, 0x1F, 0x23,
    0x0C, 0x0F, 0x01, 0x11, 0x20, 0x09, 0x0D, 0x07, 0x10, 0x06,
];
/// `kVK_ANSI_0` to `kVK_ANSI_9`.
const DIGITS: [u16; 10] = [0x1D, 0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19];
/// `kVK_F1` to `kVK_F20`. A Mac keyboard has no F21 to F24.
const FUNCTION: [u16; 20] = [
    0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A,
    0x40, 0x4F, 0x50, 0x5A,
];

/// One key of a chord, ready to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacKey {
    /// macOS virtual key code.
    pub code: u16,
    /// The modifier flag this key sets while held; 0 for a key that is not a modifier.
    pub flag: u64,
}

/// The modifier flag of a Windows modifier key code.
fn modifier_flag(vk: u16) -> Option<(u16, u64)> {
    Some(match vk {
        VK_CONTROL => (KC_CONTROL, FLAG_CONTROL),
        VK_SHIFT => (KC_SHIFT, FLAG_SHIFT),
        VK_MENU => (KC_OPTION, FLAG_OPTION),
        // `win`, `meta` and `cmd` all mean Command here.
        VK_LWIN | VK_RWIN => (KC_COMMAND, FLAG_COMMAND),
        _ => return None,
    })
}

/// The flag a modifier key sets while it is down, 0 for any other key. A
/// keyboard has each of them twice.
pub fn flag_of(code: u16) -> u64 {
    match code {
        KC_SHIFT | 0x3C => FLAG_SHIFT,
        KC_CONTROL | 0x3E => FLAG_CONTROL,
        KC_OPTION | 0x3D => FLAG_OPTION,
        KC_COMMAND | 0x36 => FLAG_COMMAND,
        _ => 0,
    }
}

/// Both keys of a modifier, the left one first. Any other key twice.
pub fn both_sides(code: u16) -> [u16; 2] {
    match code {
        KC_SHIFT => [KC_SHIFT, 0x3C],
        KC_CONTROL => [KC_CONTROL, 0x3E],
        KC_OPTION => [KC_OPTION, 0x3D],
        KC_COMMAND => [KC_COMMAND, 0x36],
        other => [other, other],
    }
}

/// The macOS key code of a key that is not a modifier.
fn key_code(vk: u16) -> Option<u16> {
    Some(match vk {
        VK_RETURN => KC_RETURN,
        VK_ESCAPE => KC_ESCAPE,
        VK_TAB => KC_TAB,
        VK_SPACE => KC_SPACE,
        VK_BACK => KC_DELETE,
        VK_DELETE => KC_FORWARD_DELETE,
        VK_INSERT => KC_HELP,
        VK_HOME => KC_HOME,
        VK_END => KC_END,
        VK_PRIOR => KC_PAGE_UP,
        VK_NEXT => KC_PAGE_DOWN,
        VK_LEFT => KC_LEFT,
        VK_RIGHT => KC_RIGHT,
        VK_UP => KC_UP,
        VK_DOWN => KC_DOWN,
        VK_OEM_PLUS => 0x18,
        VK_OEM_MINUS => 0x1B,
        VK_OEM_4 => 0x21,
        VK_OEM_6 => 0x1E,
        VK_OEM_5 => 0x2A,
        VK_OEM_1 => 0x29,
        VK_OEM_7 => 0x27,
        VK_OEM_COMMA => 0x2B,
        VK_OEM_PERIOD => 0x2F,
        VK_OEM_2 => 0x2C,
        VK_OEM_3 => 0x32,
        0x41..=0x5A => LETTERS[(vk - 0x41) as usize],
        0x30..=0x39 => DIGITS[(vk - 0x30) as usize],
        v if (VK_F1..VK_F1 + 20).contains(&v) => FUNCTION[(v - VK_F1) as usize],
        _ => return None,
    })
}

/// Map one parsed key.
pub fn mac_key(key: Key) -> Result<MacKey> {
    if key.modifier {
        if let Some((code, flag)) = modifier_flag(key.vk) {
            return Ok(MacKey { code, flag });
        }
    } else if let Some(code) = key_code(key.vk) {
        return Ok(MacKey { code, flag: 0 });
    }
    if (VK_F1 + 20..VK_F1 + 24).contains(&key.vk) {
        return Err(Error::unsupported("a Mac keyboard has no F21 to F24 keys"));
    }
    Err(Error::unsupported(format!(
        "the key with code 0x{:02x} has no macOS key",
        key.vk
    )))
}

/// Write the Mac names of modifiers the way the shared parser knows them:
/// `option` and `opt` are `alt`, `command` is `cmd`.
fn with_shared_names(chord: &str) -> String {
    if chord.trim() == "+" {
        return chord.to_string();
    }
    chord
        .split('+')
        .map(|name| match name.trim().to_ascii_lowercase().as_str() {
            "option" | "opt" => "alt",
            "command" => "cmd",
            _ => name,
        })
        .collect::<Vec<&str>>()
        .join("+")
}

/// Parse a chord such as "cmd+shift+s", "ctrl+alt+shift+x" or "enter" into
/// macOS keys, modifiers first. `ctrl` is Control, `alt` (or `option`) is
/// Option, `win`, `meta` and `cmd` (or `command`) are Command.
pub fn parse_chord(chord: &str) -> Result<Vec<MacKey>> {
    keys::parse_chord(&with_shared_names(chord))?
        .into_iter()
        .map(mac_key)
        .collect()
}

/// Parse the modifiers of a click, such as "cmd+shift".
pub fn parse_modifiers(text: &str) -> Result<Vec<MacKey>> {
    keys::parse_modifiers(&with_shared_names(text))?
        .into_iter()
        .map(mac_key)
        .collect()
}

/// A stop key: the key code and the exact set of modifier flags held with it.
pub fn hotkey(chord: &str) -> Result<(u16, u64)> {
    let keys = parse_chord(chord)?;
    let flags = keys.iter().fold(0, |all, k| all | k.flag);
    match keys.last() {
        Some(last) if last.flag == 0 && flags != 0 => Ok((last.code, flags)),
        _ => Err(Error::invalid(format!(
            "the stop key {chord:?} needs at least one modifier and one other key"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorCode;

    fn codes(chord: &str) -> Vec<(u16, u64)> {
        parse_chord(chord)
            .unwrap()
            .into_iter()
            .map(|k| (k.code, k.flag))
            .collect()
    }

    #[test]
    fn win_meta_and_cmd_mean_command() {
        for chord in ["win+s", "meta+s", "cmd+s", "command+s", "CMD+S"] {
            assert_eq!(
                codes(chord),
                vec![(KC_COMMAND, FLAG_COMMAND), (0x01, 0)],
                "{chord}"
            );
        }
    }

    #[test]
    fn ctrl_alt_and_shift_map_to_control_option_and_shift() {
        assert_eq!(
            codes("ctrl+alt+shift+x"),
            vec![
                (KC_CONTROL, FLAG_CONTROL),
                (KC_OPTION, FLAG_OPTION),
                (KC_SHIFT, FLAG_SHIFT),
                (0x07, 0)
            ]
        );
        assert_eq!(codes("option+a"), codes("alt+a"));
        assert_eq!(codes("opt+a"), codes("alt+a"));
        assert_eq!(codes("control+a"), codes("ctrl+a"));
    }

    #[test]
    fn a_click_takes_modifiers_by_their_mac_names_too() {
        let codes = |text: &str| -> Vec<u16> {
            let keys = parse_modifiers(text).unwrap();
            keys.iter().map(|k| k.code).collect()
        };
        assert_eq!(codes("win+shift"), [KC_COMMAND, KC_SHIFT]);
        assert_eq!(codes("command+option"), [KC_COMMAND, KC_OPTION]);
        for bad in ["", "cmd+a", "cmd+", "enter"] {
            assert_eq!(
                parse_modifiers(bad).unwrap_err().code,
                ErrorCode::Invalid,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_modifier_has_two_keys_with_one_flag() {
        for modifier in parse_modifiers("ctrl+shift+alt+cmd").unwrap() {
            let [left, right] = both_sides(modifier.code);
            assert!(left == modifier.code && right != left);
            assert_eq!(
                (flag_of(left), flag_of(right)),
                (modifier.flag, modifier.flag)
            );
        }
        assert_eq!(both_sides(KC_RETURN), [KC_RETURN, KC_RETURN]);
        assert_eq!(flag_of(KC_RETURN), 0);
    }

    #[test]
    fn letters_follow_the_ansi_layout() {
        // Spot checks against kVK_ANSI_*: the codes are not in alphabet order.
        for (name, code) in [
            ("a", 0x00),
            ("s", 0x01),
            ("d", 0x02),
            ("q", 0x0C),
            ("w", 0x0D),
            ("z", 0x06),
            ("m", 0x2E),
            ("l", 0x25),
            ("b", 0x0B),
        ] {
            assert_eq!(codes(name), vec![(code, 0)], "{name}");
        }
        // No two letters share a code.
        let mut seen = std::collections::HashSet::new();
        for c in LETTERS {
            assert!(seen.insert(c));
        }
    }

    #[test]
    fn digits_follow_the_ansi_layout() {
        let want = [0x1D, 0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19];
        for (digit, code) in want.iter().enumerate() {
            assert_eq!(codes(&digit.to_string()), vec![(*code, 0)]);
        }
    }

    #[test]
    fn named_keys_map_to_their_mac_keys() {
        let cases = [
            ("enter", KC_RETURN),
            ("return", KC_RETURN),
            ("esc", KC_ESCAPE),
            ("tab", KC_TAB),
            ("space", KC_SPACE),
            ("backspace", KC_DELETE),
            ("delete", KC_FORWARD_DELETE),
            ("insert", KC_HELP),
            ("home", KC_HOME),
            ("end", KC_END),
            ("pageup", KC_PAGE_UP),
            ("pagedown", KC_PAGE_DOWN),
            ("left", KC_LEFT),
            ("right", KC_RIGHT),
            ("up", KC_UP),
            ("down", KC_DOWN),
            ("plus", 0x18),
            ("=", 0x18),
            ("minus", 0x1B),
            ("[", 0x21),
            ("]", 0x1E),
            ("\\", 0x2A),
            (";", 0x29),
            ("'", 0x27),
            (",", 0x2B),
            (".", 0x2F),
            ("/", 0x2C),
            ("`", 0x32),
        ];
        for (name, code) in cases {
            assert_eq!(codes(name), vec![(code, 0)], "{name}");
        }
        assert_eq!(codes("ctrl++"), vec![(KC_CONTROL, FLAG_CONTROL), (0x18, 0)]);
    }

    #[test]
    fn function_keys_stop_at_f20() {
        assert_eq!(codes("f1"), vec![(0x7A, 0)]);
        assert_eq!(codes("f4"), vec![(0x76, 0)]);
        assert_eq!(codes("f12"), vec![(0x6F, 0)]);
        assert_eq!(codes("f20"), vec![(0x5A, 0)]);
        assert_eq!(codes("alt+f4"), vec![(KC_OPTION, FLAG_OPTION), (0x76, 0)]);
        for name in ["f21", "f24"] {
            assert_eq!(
                parse_chord(name).unwrap_err().code,
                ErrorCode::Unsupported,
                "{name}"
            );
        }
    }

    #[test]
    fn a_modifier_alone_is_a_key_press_of_that_modifier() {
        assert_eq!(codes("shift"), vec![(KC_SHIFT, FLAG_SHIFT)]);
        assert_eq!(codes("cmd"), vec![(KC_COMMAND, FLAG_COMMAND)]);
    }

    #[test]
    fn what_the_parser_refuses_stays_refused() {
        for chord in ["", "ctrl+", "ctrl+shift", "a+b", "ctrl+nosuchkey"] {
            assert_eq!(
                parse_chord(chord).unwrap_err().code,
                ErrorCode::Invalid,
                "{chord:?}"
            );
        }
    }

    #[test]
    fn the_default_stop_key_is_control_option_shift_x() {
        assert_eq!(
            hotkey("ctrl+alt+shift+x").unwrap(),
            (0x07, FLAG_CONTROL | FLAG_OPTION | FLAG_SHIFT)
        );
        assert_eq!(hotkey("x").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(hotkey("shift").unwrap_err().code, ErrorCode::Invalid);
    }
}
