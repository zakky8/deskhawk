//! Chord parsing. Pure: no operating-system calls, so its tests run anywhere.
//!
//! Virtual-key codes are the Windows ones. Punctuation keys are the keys of a
//! US keyboard layout (`VK_OEM_*`); on other layouts the same physical keys
//! are pressed.

use deskhawk_core::{Error, Result};

/// One key of a parsed chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// Windows virtual-key code. The other backends map it to their own keys.
    pub vk: u16,
    /// True for ctrl, shift, alt and win.
    pub modifier: bool,
}

pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21;
pub const VK_NEXT: u16 = 0x22;
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_LWIN: u16 = 0x5B;
pub const VK_RWIN: u16 = 0x5C;
pub const VK_F1: u16 = 0x70;
pub const VK_OEM_1: u16 = 0xBA; // ;
pub const VK_OEM_PLUS: u16 = 0xBB; // =
pub const VK_OEM_COMMA: u16 = 0xBC; // ,
pub const VK_OEM_MINUS: u16 = 0xBD; // -
pub const VK_OEM_PERIOD: u16 = 0xBE; // .
pub const VK_OEM_2: u16 = 0xBF; // /
pub const VK_OEM_3: u16 = 0xC0; // `
pub const VK_OEM_4: u16 = 0xDB; // [
pub const VK_OEM_5: u16 = 0xDC; // \
pub const VK_OEM_6: u16 = 0xDD; // ]
pub const VK_OEM_7: u16 = 0xDE; // '

/// Parse a chord such as "ctrl+shift+s", "alt+f4" or "enter". Modifiers
/// come first in the result. `deskhawk_input::parse_chord` lists the names.
pub fn parse_chord(chord: &str) -> Result<Vec<Key>> {
    let trimmed = chord.trim();
    if trimmed.is_empty() {
        return Err(Error::invalid("empty chord"));
    }
    // `+` separates names, so the plus key is written `plus`. A chord that
    // ends in the separator followed by `+` ("ctrl++"), or is `+` alone,
    // means the plus key too.
    let names: Vec<&str> = if trimmed == "+" {
        vec!["plus"]
    } else if let Some(head) = trimmed.strip_suffix("++") {
        head.split('+').chain(std::iter::once("plus")).collect()
    } else {
        trimmed.split('+').collect()
    };

    let mut modifiers: Vec<Key> = Vec::new();
    let mut key: Option<Key> = None;
    for raw in names {
        let name = raw.trim().to_ascii_lowercase();
        if name.is_empty() {
            return Err(Error::invalid(format!(
                "chord {chord:?} has an empty key name"
            )));
        }
        if let Some(vk) = modifier_vk(&name) {
            if !modifiers.iter().any(|m| m.vk == vk) {
                modifiers.push(Key { vk, modifier: true });
            }
        } else if let Some(vk) = key_vk(&name) {
            if key.is_some() {
                return Err(Error::invalid(format!(
                    "chord {chord:?} has more than one key that is not a modifier"
                )));
            }
            key = Some(Key {
                vk,
                modifier: false,
            });
        } else {
            return Err(Error::invalid(format!(
                "unknown key name {:?} in chord {chord:?}",
                raw.trim()
            )));
        }
    }

    match key {
        Some(k) => {
            modifiers.push(k);
            Ok(modifiers)
        }
        // A modifier on its own is a key press of that modifier.
        None if modifiers.len() == 1 => Ok(modifiers),
        None => Err(Error::invalid(format!(
            "chord {chord:?} has modifiers but no key"
        ))),
    }
}

/// Parse the modifiers of `click --with`: one or more of ctrl, shift, alt
/// and win, joined by `+`.
pub fn parse_modifiers(text: &str) -> Result<Vec<Key>> {
    let mut modifiers: Vec<Key> = Vec::new();
    for name in text.split('+') {
        let Some(vk) = modifier_vk(&name.trim().to_ascii_lowercase()) else {
            return Err(Error::invalid(format!(
                "a click can hold ctrl, shift, alt and win, joined by +, not {text:?}"
            )));
        };
        if !modifiers.iter().any(|m| m.vk == vk) {
            modifiers.push(Key { vk, modifier: true });
        }
    }
    Ok(modifiers)
}

/// Write the Mac names of modifiers the way the shared parser knows them:
/// `option` and `opt` are `alt`, `command` is `cmd`.
pub fn with_mac_names(chord: &str) -> String {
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

fn modifier_vk(name: &str) -> Option<u16> {
    Some(match name {
        "ctrl" | "control" => VK_CONTROL,
        "shift" => VK_SHIFT,
        "alt" => VK_MENU,
        "win" | "meta" | "cmd" => VK_LWIN,
        _ => return None,
    })
}

fn key_vk(name: &str) -> Option<u16> {
    let named = match name {
        "enter" | "return" => VK_RETURN,
        "esc" | "escape" => VK_ESCAPE,
        "tab" => VK_TAB,
        "space" => VK_SPACE,
        "backspace" => VK_BACK,
        "delete" | "del" => VK_DELETE,
        "insert" => VK_INSERT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "pgup" => VK_PRIOR,
        "pagedown" | "pgdn" => VK_NEXT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "plus" | "=" => VK_OEM_PLUS,
        "minus" | "-" => VK_OEM_MINUS,
        "[" => VK_OEM_4,
        "]" => VK_OEM_6,
        "\\" => VK_OEM_5,
        ";" => VK_OEM_1,
        "'" => VK_OEM_7,
        "," => VK_OEM_COMMA,
        "." => VK_OEM_PERIOD,
        "/" => VK_OEM_2,
        "`" => VK_OEM_3,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    let bytes = name.as_bytes();
    match bytes {
        // Letters and digits share their code with the upper-case ASCII character.
        [c @ b'a'..=b'z'] => Some((c - b'a') as u16 + 0x41),
        [c @ b'0'..=b'9'] => Some(*c as u16),
        [b'f', digits @ ..] if !digits.is_empty() && digits.len() <= 2 && digits[0] != b'0' => {
            let n: u16 = std::str::from_utf8(digits).ok()?.parse().ok()?;
            (1..=24).contains(&n).then(|| VK_F1 + n - 1)
        }
        _ => None,
    }
}

/// True for keys that sit on the extended part of the keyboard. Sent without
/// the extended flag, the arrows and their neighbours are taken for number-pad
/// keys, which breaks them when Shift is held.
pub fn is_extended(vk: u16) -> bool {
    matches!(
        vk,
        VK_PRIOR
            | VK_NEXT
            | VK_END
            | VK_HOME
            | VK_LEFT
            | VK_UP
            | VK_RIGHT
            | VK_DOWN
            | VK_INSERT
            | VK_DELETE
            | VK_LWIN
            | VK_RWIN
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::ErrorCode;

    fn vks(chord: &str) -> Vec<(u16, bool)> {
        parse_chord(chord)
            .unwrap_or_else(|e| panic!("{chord:?}: {e}"))
            .into_iter()
            .map(|k| (k.vk, k.modifier))
            .collect()
    }

    fn invalid(chord: &str) {
        match parse_chord(chord) {
            Err(e) => assert_eq!(e.code, ErrorCode::Invalid, "{chord:?}"),
            Ok(keys) => panic!("{chord:?} parsed as {keys:?}"),
        }
    }

    #[test]
    fn ctrl_shift_s() {
        assert_eq!(
            vks("ctrl+shift+s"),
            [(0x11, true), (0x10, true), (0x53, false)]
        );
    }

    #[test]
    fn names_are_case_insensitive() {
        assert_eq!(vks("Alt+F4"), [(0x12, true), (0x73, false)]);
        assert_eq!(vks("CTRL+SHIFT+S"), vks("ctrl+shift+s"));
        assert_eq!(vks("Enter"), vks("enter"));
    }

    #[test]
    fn single_keys() {
        assert_eq!(vks("enter"), [(0x0D, false)]);
        assert_eq!(vks("a"), [(0x41, false)]);
        assert_eq!(vks("z"), [(0x5A, false)]);
        assert_eq!(vks("0"), [(0x30, false)]);
        assert_eq!(vks("9"), [(0x39, false)]);
    }

    #[test]
    fn win_r() {
        assert_eq!(vks("win+r"), [(0x5B, true), (0x52, false)]);
        assert_eq!(vks("meta+r"), vks("win+r"));
        assert_eq!(vks("cmd+r"), vks("win+r"));
    }

    #[test]
    fn plus_and_minus_as_words() {
        assert_eq!(vks("ctrl+plus"), [(0x11, true), (0xBB, false)]);
        assert_eq!(vks("ctrl+minus"), [(0x11, true), (0xBD, false)]);
        assert_eq!(vks("ctrl+="), vks("ctrl+plus"));
        assert_eq!(vks("ctrl+-"), vks("ctrl+minus"));
    }

    #[test]
    fn a_trailing_plus_sign_is_the_plus_key() {
        assert_eq!(vks("ctrl++"), vks("ctrl+plus"));
        assert_eq!(
            vks("ctrl+shift++"),
            [(0x11, true), (0x10, true), (0xBB, false)]
        );
        assert_eq!(vks("+"), [(0xBB, false)]);
    }

    #[test]
    fn a_lone_modifier_is_a_key_press() {
        assert_eq!(vks("shift"), [(0x10, true)]);
        assert_eq!(vks("win"), [(0x5B, true)]);
        assert_eq!(vks("Control"), [(0x11, true)]);
    }

    #[test]
    fn modifiers_come_first_whatever_the_order_written() {
        assert_eq!(vks("s+ctrl"), [(0x11, true), (0x53, false)]);
        assert_eq!(
            vks("shift+tab+alt"),
            [(0x10, true), (0x12, true), (0x09, false)]
        );
    }

    #[test]
    fn a_repeated_modifier_counts_once() {
        assert_eq!(vks("ctrl+control+c"), [(0x11, true), (0x43, false)]);
    }

    #[test]
    fn spaces_around_names_are_ignored() {
        assert_eq!(vks("  ctrl + shift + s "), vks("ctrl+shift+s"));
    }

    #[test]
    fn every_named_key() {
        let table: &[(&str, u16)] = &[
            ("enter", 0x0D),
            ("return", 0x0D),
            ("esc", 0x1B),
            ("escape", 0x1B),
            ("tab", 0x09),
            ("space", 0x20),
            ("backspace", 0x08),
            ("delete", 0x2E),
            ("del", 0x2E),
            ("insert", 0x2D),
            ("home", 0x24),
            ("end", 0x23),
            ("pageup", 0x21),
            ("pgup", 0x21),
            ("pagedown", 0x22),
            ("pgdn", 0x22),
            ("up", 0x26),
            ("down", 0x28),
            ("left", 0x25),
            ("right", 0x27),
            ("-", 0xBD),
            ("=", 0xBB),
            ("[", 0xDB),
            ("]", 0xDD),
            ("\\", 0xDC),
            (";", 0xBA),
            ("'", 0xDE),
            (",", 0xBC),
            (".", 0xBE),
            ("/", 0xBF),
            ("`", 0xC0),
            ("plus", 0xBB),
            ("minus", 0xBD),
        ];
        for (name, vk) in table {
            assert_eq!(vks(name), [(*vk, false)], "{name}");
        }
    }

    #[test]
    fn function_keys() {
        assert_eq!(vks("f1"), [(0x70, false)]);
        assert_eq!(vks("f12"), [(0x7B, false)]);
        assert_eq!(vks("F24"), [(0x87, false)]);
        for n in 1..=24u16 {
            assert_eq!(vks(&format!("f{n}")), [(0x70 + n - 1, false)]);
        }
        invalid("f0");
        invalid("f25");
        invalid("f01");
        invalid("f100");
        // A bare "f" is the letter.
        assert_eq!(vks("f"), [(0x46, false)]);
    }

    #[test]
    fn letters_and_digits() {
        for (i, c) in ('a'..='z').enumerate() {
            assert_eq!(vks(&c.to_string()), [(0x41 + i as u16, false)]);
        }
        for (i, c) in ('0'..='9').enumerate() {
            assert_eq!(vks(&c.to_string()), [(0x30 + i as u16, false)]);
        }
    }

    #[test]
    fn empty_chord_is_invalid() {
        invalid("");
        invalid("   ");
    }

    #[test]
    fn unknown_name_is_invalid() {
        invalid("ctrl+bogus");
        invalid("hyper+s");
        invalid("é");
        invalid("ab");
    }

    #[test]
    fn modifiers_without_a_key_are_invalid() {
        invalid("ctrl+shift");
        invalid("ctrl+alt+shift+win");
    }

    #[test]
    fn the_modifiers_of_a_click() {
        let held = |text: &str| -> Vec<u16> {
            let keys = parse_modifiers(text).unwrap_or_else(|e| panic!("{text:?}: {e}"));
            assert!(keys.iter().all(|k| k.modifier));
            keys.iter().map(|k| k.vk).collect()
        };
        assert_eq!(held("ctrl"), [0x11]);
        assert_eq!(held(" Shift + ALT "), [0x10, 0x12]);
        assert_eq!(held("cmd"), held("win"));
        assert_eq!(held("ctrl+control+shift"), [0x11, 0x10]);
        for wrong in ["", "+", "ctrl+", "ctrl+a", "a", "enter", "ctrl shift"] {
            let e = parse_modifiers(wrong).unwrap_err();
            assert_eq!(e.code, ErrorCode::Invalid, "{wrong:?}");
        }
    }

    #[test]
    fn more_than_one_key_is_invalid() {
        invalid("a+b");
        invalid("ctrl+a+b");
        invalid("enter+tab");
    }

    #[test]
    fn empty_names_are_invalid() {
        invalid("ctrl+");
        invalid("+s");
        invalid("ctrl+ +s");
        invalid("++");
        invalid("ctrl+++");
    }

    #[test]
    fn extended_keys() {
        for vk in [
            VK_LEFT, VK_UP, VK_RIGHT, VK_DOWN, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_INSERT,
            VK_DELETE, VK_LWIN,
        ] {
            assert!(is_extended(vk), "{vk:#x}");
        }
        for vk in [
            VK_RETURN, VK_TAB, VK_SHIFT, VK_CONTROL, VK_MENU, 0x41, VK_F1, VK_SPACE, VK_BACK,
            VK_ESCAPE,
        ] {
            assert!(!is_extended(vk), "{vk:#x}");
        }
    }
}
