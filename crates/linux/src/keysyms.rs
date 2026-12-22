//! Keys as X11 keysyms. Pure: no X connection, so its tests run anywhere.
//!
//! The chord parser (`keys.rs`, shared with the Windows backend) speaks
//! Windows virtual-key codes; this turns one into the keysym of the same
//! key. Values were read on 2026-12-18 from libxkbcommon's
//! `xkbcommon-keysyms.h`, which carries the X.Org `keysymdef.h` values.

use deskhawk_scene::keys::*;

pub const NO_SYMBOL: u32 = 0;
pub const XK_BACKSPACE: u32 = 0xff08;
pub const XK_TAB: u32 = 0xff09;
pub const XK_RETURN: u32 = 0xff0d;
pub const XK_ESCAPE: u32 = 0xff1b;
pub const XK_HOME: u32 = 0xff50;
pub const XK_LEFT: u32 = 0xff51;
pub const XK_UP: u32 = 0xff52;
pub const XK_RIGHT: u32 = 0xff53;
pub const XK_DOWN: u32 = 0xff54;
pub const XK_PRIOR: u32 = 0xff55;
pub const XK_NEXT: u32 = 0xff56;
pub const XK_END: u32 = 0xff57;
pub const XK_INSERT: u32 = 0xff63;
pub const XK_NUM_LOCK: u32 = 0xff7f;
pub const XK_F1: u32 = 0xffbe;
pub const XK_SHIFT_L: u32 = 0xffe1;
pub const XK_CONTROL_L: u32 = 0xffe3;
pub const XK_CAPS_LOCK: u32 = 0xffe5;
pub const XK_ALT_L: u32 = 0xffe9;
pub const XK_SUPER_L: u32 = 0xffeb;
pub const XK_DELETE: u32 = 0xffff;
pub const XK_ISO_LEVEL3_SHIFT: u32 = 0xfe03;
/// The legacy keysym of the euro sign, which many layouts still carry.
const XK_EUROSIGN: u32 = 0x20ac;
/// A Unicode character with no older keysym is its code point plus this.
const UNICODE_BASE: u32 = 0x0100_0000;

/// The keysym of a virtual key, or `None` for a code the parser never makes.
/// Letters are their lower-case keysym: the key is the same and a chord
/// that wants the capital names `shift` itself.
pub fn vk_keysym(vk: u16) -> Option<u32> {
    Some(match vk {
        VK_BACK => XK_BACKSPACE,
        VK_TAB => XK_TAB,
        VK_RETURN => XK_RETURN,
        VK_SHIFT => XK_SHIFT_L,
        VK_CONTROL => XK_CONTROL_L,
        VK_MENU => XK_ALT_L,
        VK_ESCAPE => XK_ESCAPE,
        VK_SPACE => 0x20,
        VK_PRIOR => XK_PRIOR,
        VK_NEXT => XK_NEXT,
        VK_END => XK_END,
        VK_HOME => XK_HOME,
        VK_LEFT => XK_LEFT,
        VK_UP => XK_UP,
        VK_RIGHT => XK_RIGHT,
        VK_DOWN => XK_DOWN,
        VK_INSERT => XK_INSERT,
        VK_DELETE => XK_DELETE,
        VK_LWIN | VK_RWIN => XK_SUPER_L,
        // The punctuation keys of a US keyboard, as in `keys.rs`.
        VK_OEM_1 => ';' as u32,
        VK_OEM_PLUS => '=' as u32,
        VK_OEM_COMMA => ',' as u32,
        VK_OEM_MINUS => '-' as u32,
        VK_OEM_PERIOD => '.' as u32,
        VK_OEM_2 => '/' as u32,
        VK_OEM_3 => '`' as u32,
        VK_OEM_4 => '[' as u32,
        VK_OEM_5 => '\\' as u32,
        VK_OEM_6 => ']' as u32,
        VK_OEM_7 => '\'' as u32,
        0x41..=0x5A => vk as u32 + 0x20,
        0x30..=0x39 => vk as u32,
        v if (VK_F1..VK_F1 + 24).contains(&v) => XK_F1 + (v - VK_F1) as u32,
        _ => return None,
    })
}

/// The keysym of the same modifier on the right side of the keyboard.
pub fn right_side(keysym: u32) -> Option<u32> {
    match keysym {
        XK_SHIFT_L | XK_CONTROL_L | XK_ALT_L | XK_SUPER_L => Some(keysym + 1),
        _ => None,
    }
}

/// The keysyms a keyboard mapping may use for a character, most likely
/// first. Latin-1 characters are their own keysym; every other character is
/// its code point plus 0x01000000. Layouts for other scripts often still
/// use the older per-script keysyms, which are not listed here, so such a
/// character is reported as not on the keyboard (see `plan::text_plan`).
pub fn char_keysyms(c: char) -> [u32; 2] {
    let cp = c as u32;
    match cp {
        0x20..=0x7e | 0xa0..=0xff => [cp, NO_SYMBOL],
        0x20ac => [XK_EUROSIGN, UNICODE_BASE + cp],
        _ => [UNICODE_BASE + cp, NO_SYMBOL],
    }
}

/// The character a keysym stands for, where that is simple to tell.
fn keysym_char(sym: u32) -> Option<char> {
    match sym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(sym),
        s if s > UNICODE_BASE && s <= UNICODE_BASE + 0x10ffff => char::from_u32(s - UNICODE_BASE),
        _ => None,
    }
}

fn char_keysym(c: char) -> u32 {
    char_keysyms(c)[0]
}

/// The lower- and upper-case forms of an alphabetic keysym, or `None` when
/// it has no two forms. Used for the core protocol's rule about a key that
/// lists one letter only.
pub fn case_pair(sym: u32) -> Option<(u32, u32)> {
    let c = keysym_char(sym)?;
    let mut lower = c.to_lowercase();
    let mut upper = c.to_uppercase();
    let (l, u) = (lower.next()?, upper.next()?);
    if l == u || lower.next().is_some() || upper.next().is_some() {
        return None;
    }
    Some((char_keysym(l), char_keysym(u)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_scene::keys::parse_chord;

    fn syms(chord: &str) -> Vec<u32> {
        parse_chord(chord)
            .unwrap()
            .iter()
            .map(|k| vk_keysym(k.vk).unwrap())
            .collect()
    }

    #[test]
    fn chords_become_keysyms() {
        assert_eq!(syms("ctrl+s"), vec![XK_CONTROL_L, 's' as u32]);
        assert_eq!(
            syms("ctrl+alt+shift+x"),
            vec![XK_CONTROL_L, XK_ALT_L, XK_SHIFT_L, 'x' as u32]
        );
        assert_eq!(syms("alt+f4"), vec![XK_ALT_L, 0xffc1]);
        assert_eq!(syms("win+r"), vec![XK_SUPER_L, 'r' as u32]);
        assert_eq!(syms("enter"), vec![XK_RETURN]);
        assert_eq!(syms("shift+tab"), vec![XK_SHIFT_L, XK_TAB]);
        assert_eq!(syms("ctrl+plus"), vec![XK_CONTROL_L, '=' as u32]);
        assert_eq!(syms("ctrl+0"), vec![XK_CONTROL_L, '0' as u32]);
    }

    #[test]
    fn every_named_key_has_a_keysym() {
        let names = [
            "enter",
            "esc",
            "tab",
            "space",
            "backspace",
            "delete",
            "insert",
            "home",
            "end",
            "pageup",
            "pagedown",
            "up",
            "down",
            "left",
            "right",
            "plus",
            "minus",
            "[",
            "]",
            "\\",
            ";",
            "'",
            ",",
            ".",
            "/",
            "`",
            "a",
            "z",
            "0",
            "9",
            "f1",
            "f12",
            "f24",
            "ctrl",
            "shift",
            "alt",
            "win",
        ];
        for name in names {
            let keys = parse_chord(name).unwrap();
            assert!(vk_keysym(keys[0].vk).is_some(), "{name}");
        }
        assert_eq!(syms("f1"), vec![0xffbe]);
        assert_eq!(syms("f12"), vec![0xffc9]);
        assert_eq!(syms("f24"), vec![0xffd5]);
        assert_eq!(syms("delete"), vec![0xffff]);
        assert_eq!(syms("pageup"), vec![0xff55]);
        assert_eq!(syms("left"), vec![0xff51]);
        assert_eq!(vk_keysym(0x07), None);
    }

    #[test]
    fn characters_become_keysyms() {
        assert_eq!(char_keysyms('a'), ['a' as u32, 0]);
        assert_eq!(char_keysyms('~'), [0x7e, 0]);
        assert_eq!(char_keysyms('é'), [0xe9, 0]);
        assert_eq!(char_keysyms('ł'), [0x0100_0142, 0]);
        assert_eq!(char_keysyms('€'), [0x20ac, 0x0100_20ac]);
        assert_eq!(char_keysyms('😀'), [0x0101_f600, 0]);
    }

    #[test]
    fn letters_have_two_cases_and_other_keys_do_not() {
        assert_eq!(case_pair('a' as u32), Some(('a' as u32, 'A' as u32)));
        assert_eq!(case_pair('Q' as u32), Some(('q' as u32, 'Q' as u32)));
        assert_eq!(case_pair(0xe9), Some((0xe9, 0xc9)));
        assert_eq!(case_pair('1' as u32), None);
        assert_eq!(case_pair(XK_RETURN), None);
        assert_eq!(
            case_pair(0xdf),
            None,
            "sharp s has no single upper-case form"
        );
    }
}
