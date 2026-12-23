//! Works out which input events to send on X11. Pure: no X connection, so
//! its tests run anywhere. `os::x11` turns the result into XTEST requests.
//!
//! How a keycode's list of keysyms is read follows the core protocol
//! ("Keyboards" chapter of the X Window System Protocol, read 2026-12-18):
//! a single keysym K stands for "K NoSymbol K NoSymbol", a pair for the
//! pair twice, the first two are group 1 and the next two group 2, and a
//! group whose second entry is NoSymbol repeats the first, or is the lower
//! and upper case of a letter. Third-level symbols (AltGr) are an XKB
//! matter: the XKB protocol specification puts group 1's levels 3 and 4 in
//! columns 4 and 5 of the core list.

use std::cell::Cell;

use deskhawk_core::{Error, MouseButton, Result};
use deskhawk_scene::held::{self, Keyboard, RealTime};

use crate::keysyms::{self, NO_SYMBOL, XK_ISO_LEVEL3_SHIFT, XK_RETURN, XK_SHIFT_L, XK_TAB};
use crate::system::{Sent, Unsent};
use crate::Key;

/// Most wheel notches in one scroll, as in the Windows backend.
pub const MAX_NOTCHES: u32 = 1000;
/// The pointer rests this long at a point before a button or the wheel.
const HOVER_MS: u16 = 12;
/// Between the clicks of a double or triple click.
const CLICK_GAP_MS: u16 = 60;
/// A short breath after every this many typed characters.
const TEXT_RUN: usize = 20;
const TEXT_PAUSE_MS: u16 = 8;

/// One step of real input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ev {
    Key {
        code: u8,
        down: bool,
    },
    Button {
        button: u8,
        down: bool,
    },
    /// Move the pointer to a point of the root window.
    Move {
        x: i16,
        y: i16,
    },
    /// Wait this many milliseconds before the next event.
    Pause(u16),
}

impl Ev {
    fn released(self) -> Option<Ev> {
        match self {
            Ev::Key { code, .. } => Some(Ev::Key { code, down: false }),
            Ev::Button { button, .. } => Some(Ev::Button {
                button,
                down: false,
            }),
            _ => None,
        }
    }
}

/// The server's keyboard mapping, as `GetKeyboardMapping` returns it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    pub min_keycode: u8,
    /// How many keysyms each keycode has in `syms`.
    pub per: usize,
    pub syms: Vec<u32>,
}

/// What the keyboard is doing when a plan is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyState {
    /// The layout group in force, 0 for the first.
    pub group: u8,
    /// Caps Lock is on.
    pub caps: bool,
}

/// Where a keysym sits on the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub code: u8,
    pub shift: bool,
    pub level3: bool,
}

impl Keymap {
    fn codes(&self) -> impl Iterator<Item = u8> + '_ {
        let count = self.syms.len().checked_div(self.per).unwrap_or(0);
        (0..count).filter_map(move |i| u8::try_from(self.min_keycode as usize + i).ok())
    }

    /// The raw list of one keycode.
    fn list(&self, code: u8) -> &[u32] {
        if self.per == 0 || code < self.min_keycode {
            return &[];
        }
        let start = (code - self.min_keycode) as usize * self.per;
        self.syms.get(start..start + self.per).unwrap_or(&[])
    }

    /// The keysym of a key in a group (0 or 1) at level 0 (plain) or 1
    /// (with Shift), by the core protocol's rules.
    pub fn sym(&self, code: u8, group: u8, level: u8) -> u32 {
        let raw = self.list(code);
        let used = raw
            .iter()
            .rposition(|s| *s != NO_SYMBOL)
            .map_or(0, |i| i + 1);
        let at = |i: usize| raw.get(i).copied().unwrap_or(NO_SYMBOL);
        let four = match used {
            0 => return NO_SYMBOL,
            1 => [at(0), NO_SYMBOL, at(0), NO_SYMBOL],
            2 => [at(0), at(1), at(0), at(1)],
            3 => [at(0), at(1), at(2), NO_SYMBOL],
            _ => [at(0), at(1), at(2), at(3)],
        };
        let (first, second) = if group == 0 {
            (four[0], four[1])
        } else {
            (four[2], four[3])
        };
        if second != NO_SYMBOL {
            return if level == 0 { first } else { second };
        }
        match keysyms::case_pair(first) {
            Some((lower, upper)) => {
                if level == 0 {
                    lower
                } else {
                    upper
                }
            }
            None => first,
        }
    }

    /// Third-level symbols of group 1: columns 4 and 5.
    fn sym3(&self, code: u8, level: u8) -> u32 {
        self.list(code)
            .get(4 + level as usize)
            .copied()
            .unwrap_or(NO_SYMBOL)
    }

    /// The first key that carries this keysym in any column: how a modifier
    /// key is found.
    pub fn code_of(&self, keysym: u32) -> Option<u8> {
        if keysym == NO_SYMBOL {
            return None;
        }
        self.codes()
            .find(|c| self.list(*c).first() == Some(&keysym))
            .or_else(|| self.codes().find(|c| self.list(*c).contains(&keysym)))
    }

    /// Where a keysym can be typed in the group in force. A key that gives
    /// it without a modifier wins over one that needs Shift, and that over
    /// one that needs the third level.
    pub fn find(&self, keysym: u32, group: u8) -> Option<Hit> {
        if keysym == NO_SYMBOL {
            return None;
        }
        let group = group.min(1);
        let mut best: Option<(u8, Hit)> = None;
        for code in self.codes() {
            let ranks = [
                (0u8, self.sym(code, group, 0), false, false),
                (1, self.sym(code, group, 1), true, false),
                (
                    2,
                    if group == 0 {
                        self.sym3(code, 0)
                    } else {
                        NO_SYMBOL
                    },
                    false,
                    true,
                ),
                (
                    3,
                    if group == 0 {
                        self.sym3(code, 1)
                    } else {
                        NO_SYMBOL
                    },
                    true,
                    true,
                ),
            ];
            for (rank, sym, shift, level3) in ranks {
                if sym == keysym && best.is_none_or(|(r, _)| rank < r) {
                    best = Some((
                        rank,
                        Hit {
                            code,
                            shift,
                            level3,
                        },
                    ));
                }
            }
            if matches!(best, Some((0, _))) {
                break;
            }
        }
        best.map(|(_, hit)| hit)
    }
}

fn tap(code: u8, out: &mut Vec<Ev>) {
    out.push(Ev::Key { code, down: true });
    out.push(Ev::Key { code, down: false });
}

/// Where one character is typed, or `None` when the layout has no key for it.
fn char_hit(c: char, map: &Keymap, state: KeyState) -> Option<Hit> {
    let mut hit = keysyms::char_keysyms(c)
        .into_iter()
        .find_map(|s| map.find(s, state.group))?;
    // With Caps Lock on, a letter key gives the other case, so Shift is
    // turned around for letters. (This is what XKB keyboards do; the core
    // protocol's own rule knows no way back to lower case.)
    if state.caps && !hit.level3 && (c.is_lowercase() || c.is_uppercase()) {
        hit.shift = !hit.shift;
    }
    Some(hit)
}

/// The events that type a text: "\n" is Enter, "\t" is Tab, "\r" is
/// nothing, every other character is the key that carries it, with Shift or
/// the third-level key held where the layout needs it.
///
/// A character the layout has no key for makes the whole text `Refused`
/// before anything is sent. The keyboard mapping is never changed to make
/// room for it: that would be a change to the person's system.
pub fn text_plan(text: &str, map: &Keymap, state: KeyState) -> Result<Vec<Ev>> {
    let shift = map.code_of(XK_SHIFT_L);
    let level3 = map.code_of(XK_ISO_LEVEL3_SHIFT);
    let mut out = Vec::with_capacity(text.len() * 2);
    let mut missing = 0usize;
    for (i, c) in text.chars().enumerate() {
        if i > 0 && i % TEXT_RUN == 0 {
            out.push(Ev::Pause(TEXT_PAUSE_MS));
        }
        let hit = match c {
            '\r' => continue,
            '\n' => map.find(XK_RETURN, state.group),
            '\t' => map.find(XK_TAB, state.group),
            c => char_hit(c, map, state),
        };
        let held: Option<Vec<u8>> = hit.and_then(|h| {
            let mut held = Vec::new();
            if h.level3 {
                held.push(level3?);
            }
            if h.shift {
                held.push(shift?);
            }
            Some(held)
        });
        let (Some(hit), Some(held)) = (hit, held) else {
            missing += 1;
            continue;
        };
        for code in &held {
            out.push(Ev::Key {
                code: *code,
                down: true,
            });
        }
        tap(hit.code, &mut out);
        for code in held.iter().rev() {
            out.push(Ev::Key {
                code: *code,
                down: false,
            });
        }
    }
    if missing > 0 {
        return Err(Error::refused(format!(
            "the keyboard layout has no key for {missing} of the characters; use set on the element, or switch the layout"
        )));
    }
    Ok(out)
}

/// A key of a chord, and for a modifier the key of the same one on the
/// right side of the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChordKey {
    pub code: u8,
    pub right: Option<u8>,
}

/// The keys of a parsed chord on this keyboard, in its order.
pub fn chord_keys(keys: &[Key], map: &Keymap, state: KeyState) -> Result<Vec<ChordKey>> {
    let mut found = Vec::with_capacity(keys.len());
    for key in keys {
        let keysym = keysyms::vk_keysym(key.vk)
            .ok_or_else(|| Error::invalid("the chord has a key this system has no name for"))?;
        let code = if key.modifier {
            map.code_of(keysym)
        } else {
            // The same physical key whatever level the layout puts it on.
            map.find(keysym, state.group)
                .map(|h| h.code)
                .or_else(|| map.code_of(keysym))
        };
        found.push(ChordKey {
            code: code.ok_or_else(|| {
                Error::refused("the keyboard layout has no key for a key of the chord")
            })?,
            right: keysyms::right_side(keysym).and_then(|right| map.code_of(right)),
        });
    }
    Ok(found)
}

/// The events for a parsed chord: every key down in order (modifiers come
/// first in a parsed chord), then every key up in reverse.
pub fn chord_plan(keys: &[Key], map: &Keymap, state: KeyState) -> Result<Vec<Ev>> {
    let keys = chord_keys(keys, map, state)?;
    let downs = keys.iter().map(|k| Ev::Key {
        code: k.code,
        down: true,
    });
    let ups = keys.iter().rev().map(|k| Ev::Key {
        code: k.code,
        down: false,
    });
    Ok(downs.chain(ups).collect())
}

/// The release events for what is still held after only the first `sent` of
/// `events` went out, last pressed first.
pub fn still_down(events: &[Ev], sent: usize) -> Vec<Ev> {
    let mut held: Vec<Ev> = Vec::new();
    for ev in events.iter().take(sent) {
        let Some(up) = ev.released() else { continue };
        if *ev == up {
            held.retain(|h| *h != up);
        } else if !held.contains(&up) {
            held.push(up);
        }
    }
    held.into_iter().rev().collect()
}

/// What a plan is counted in when it ends half way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Clicks,
    Notches,
    Characters,
    /// The keys of a chord going down and up.
    Keys,
    /// The pointer going from one point to the next.
    Moves,
}

/// Send a plan event by event. `now` is asked before each one, with its
/// place in the plan, and `one` sends it. When either says no, what is still
/// down is let go, and nothing more is sent.
pub fn send(
    events: &[Ev],
    unit: Unit,
    now: &dyn Fn(usize) -> Result<()>,
    one: &dyn Fn(&Ev) -> Result<()>,
) -> Sent {
    for (sent, ev) in events.iter().enumerate() {
        if let Err(why) = now(sent).and_then(|()| one(ev)) {
            for up in still_down(events, sent) {
                let _ = one(&up);
            }
            return Err(unit.cut(events, sent, why));
        }
    }
    Ok(())
}

impl Unit {
    /// Only the first `sent` events of a plan went out. What was down by then
    /// has been let go, so a button that was only pressed has clicked too.
    fn cut(self, events: &[Ev], sent: usize, why: Error) -> Unsent {
        if sent == 0 {
            return why.into();
        }
        // Up to an event, how many of these there are.
        let count = |upto: usize| {
            let counts = |i: &usize| match (self, events[*i]) {
                (Unit::Clicks | Unit::Notches, Ev::Button { down, .. }) => down,
                // Shift goes down before the key that types, and that one
                // comes up right after it went down.
                (Unit::Characters, Ev::Key { code, down: true }) => {
                    events.get(i + 1) == Some(&Ev::Key { code, down: false })
                }
                (Unit::Keys, _) | (Unit::Moves, Ev::Move { .. }) => true,
                _ => false,
            };
            (0..upto).filter(counts).count()
        };
        let what = match self {
            Unit::Clicks => "clicks had been sent",
            Unit::Notches => "wheel notches had been sent",
            Unit::Characters => "characters had been typed",
            Unit::Keys => "input events had already been sent",
            Unit::Moves => "moves of the pointer had been sent",
        };
        let done = count(sent);
        let partly = done > 0 || self == Unit::Characters;
        let said = match self {
            Unit::Clicks if !partly => "no button was pressed".to_string(),
            Unit::Notches if !partly => "the wheel was not turned".to_string(),
            _ => format!("{done} of {} {what}", count(events.len())),
        };
        Unsent {
            why: Error::new(why.code, format!("{}; {said}", why.message)),
            partly,
        }
    }
}

/// Click while these keys are held down, see [`held::with_modifiers`]. They
/// are input as well: some programs open a menu when Alt alone is pressed.
pub fn click_with<K: Keyboard>(board: &K, keys: &[K::Key], clicks: impl FnOnce() -> Sent) -> Sent {
    // One that is down already is the person's and is not pressed.
    let ours = keys.iter().any(|key| !board.is_down(*key));
    let partly = Cell::new(false);
    let clicked = held::with_modifiers(board, keys, &RealTime::new(), || {
        clicks().map_err(|mut cut| {
            if ours && !cut.partly {
                let said = "; the keys held for the click had been pressed";
                cut.why.message.push_str(said);
            }
            partly.set(ours || cut.partly);
            cut.why
        })
    });
    clicked.map_err(|why| Unsent {
        why,
        partly: partly.get(),
    })
}

/// The move to a point, when it is on the screen.
pub fn point(x: i32, y: i32) -> Result<Ev> {
    match (i16::try_from(x), i16::try_from(y)) {
        (Ok(x), Ok(y)) if x >= 0 && y >= 0 => Ok(Ev::Move { x, y }),
        _ => Err(Error::invalid("the point is not on the screen")),
    }
}

/// The X button of a mouse button. Buttons are numbered from one; left,
/// middle, right are 1, 2, 3.
pub fn button_number(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
    }
}

/// The events that take the pointer to a point, where it rests a moment.
pub fn go_plan(x: i32, y: i32) -> Result<Vec<Ev>> {
    Ok(vec![point(x, y)?, Ev::Pause(HOVER_MS)])
}

/// The events for a click: move, rest, then press and release `count` times.
pub fn click_plan(x: i32, y: i32, button: MouseButton, count: u8) -> Result<Vec<Ev>> {
    if !(1..=3).contains(&count) {
        return Err(Error::invalid(format!(
            "click count must be 1, 2 or 3, not {count}"
        )));
    }
    let b = button_number(button);
    let mut out = go_plan(x, y)?;
    for i in 0..count {
        if i > 0 {
            out.push(Ev::Pause(CLICK_GAP_MS));
        }
        out.push(Ev::Button {
            button: b,
            down: true,
        });
        out.push(Ev::Button {
            button: b,
            down: false,
        });
    }
    Ok(out)
}

/// The events that begin a drag where the pointer is by now. A press goes
/// where the pointer is, so it is put on the point once more.
pub fn press_plan(x: i32, y: i32, button: MouseButton) -> Result<Vec<Ev>> {
    let button = button_number(button);
    Ok(vec![point(x, y)?, Ev::Button { button, down: true }])
}

/// The events that rest the pointer on a point. It comes from `beside`, a
/// point next to it, so that the app sees it move even if it was there
/// already.
pub fn hover_plan(at: (i32, i32), beside: (i32, i32)) -> Result<Vec<Ev>> {
    let at = point(at.0, at.1)?;
    // A point at the edge of the screen may have none beside it.
    let beside = point(beside.0, beside.1).unwrap_or(at);
    Ok(vec![beside, Ev::Pause(HOVER_MS), at])
}

/// The events for turning the wheel at a point. Positive `dy` scrolls down,
/// positive `dx` scrolls right; the unit is one notch.
///
/// X has no wheel event: by the convention of the X.Org input drivers a
/// notch is a press and release of button 4 (up), 5 (down), 6 (left) or
/// 7 (right).
pub fn scroll_plan(x: i32, y: i32, dx: i32, dy: i32) -> Result<Vec<Ev>> {
    if dx.unsigned_abs() > MAX_NOTCHES || dy.unsigned_abs() > MAX_NOTCHES {
        return Err(Error::invalid(format!(
            "scroll of more than {MAX_NOTCHES} notches"
        )));
    }
    let mut out = vec![point(x, y)?];
    if dx == 0 && dy == 0 {
        return Ok(out);
    }
    out.push(Ev::Pause(HOVER_MS));
    let mut notches = |button: u8, n: u32| {
        for i in 0..n {
            if i > 0 && i % 16 == 0 {
                out.push(Ev::Pause(5));
            }
            out.push(Ev::Button { button, down: true });
            out.push(Ev::Button {
                button,
                down: false,
            });
        }
    };
    notches(if dy > 0 { 5 } else { 4 }, dy.unsigned_abs());
    notches(if dx > 0 { 7 } else { 6 }, dx.unsigned_abs());
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::keysyms::*;
    use deskhawk_core::ErrorCode;
    use deskhawk_scene::keys::parse_chord;

    /// A small US keyboard with an AltGr level on two keys. Keycodes are
    /// the usual evdev ones, which nothing here depends on.
    pub(crate) fn us_keymap() -> Keymap {
        let per = 6;
        let min = 8u8;
        let mut syms = vec![NO_SYMBOL; (255 - min as usize + 1) * per];
        let mut set = |code: u8, list: &[u32]| {
            let start = (code - min) as usize * per;
            syms[start..start + list.len()].copy_from_slice(list);
        };
        let c = |ch: char| ch as u32;
        set(9, &[XK_ESCAPE]);
        set(10, &[c('1'), c('!')]);
        set(11, &[c('2'), c('@')]);
        set(13, &[c('4'), c('$'), c('4'), c('$'), 0x20ac]);
        set(21, &[c('='), c('+')]);
        set(22, &[XK_BACKSPACE]);
        set(23, &[XK_TAB]);
        // "q" lists the lower case only: the upper case follows by rule.
        set(24, &[c('q')]);
        set(26, &[c('e'), c('E'), c('e'), c('E'), 0xe9, 0xc9]);
        set(27, &[c('r'), c('R')]);
        set(36, &[XK_RETURN]);
        set(37, &[XK_CONTROL_L]);
        set(38, &[c('a'), c('A')]);
        set(39, &[c('s'), c('S')]);
        set(43, &[c('h'), c('H')]);
        set(31, &[c('i'), c('I')]);
        set(50, &[XK_SHIFT_L]);
        set(53, &[c('x'), c('X')]);
        set(64, &[XK_ALT_L]);
        set(65, &[c(' ')]);
        set(70, &[0xffc1]);
        set(108, &[XK_ISO_LEVEL3_SHIFT]);
        set(133, &[XK_SUPER_L]);
        Keymap {
            min_keycode: min,
            per,
            syms,
        }
    }

    fn key(code: u8, down: bool) -> Ev {
        Ev::Key { code, down }
    }

    const PLAIN: KeyState = KeyState {
        group: 0,
        caps: false,
    };

    #[test]
    fn a_modifier_knows_the_key_on_the_right_side() {
        let mut map = us_keymap();
        let right_shift = 62u8;
        let start = (right_shift - map.min_keycode) as usize * map.per;
        map.syms[start] = XK_SHIFT_L + 1;
        let chord = parse_chord("ctrl+shift+a").unwrap();
        let keys = chord_keys(&chord, &map, PLAIN).unwrap();
        let key = |code, right| ChordKey { code, right };
        assert_eq!(
            keys,
            [key(37, None), key(50, Some(right_shift)), key(38, None)]
        );
    }

    #[test]
    fn a_drag_begins_like_a_click_and_a_hover_comes_from_beside() {
        let press = press_plan(10, 20, MouseButton::Right).unwrap();
        let click = click_plan(10, 20, MouseButton::Right, 1).unwrap();
        assert_eq!(go_plan(10, 20).unwrap(), click[..2]);
        assert_eq!(press, [click[0], click[2]]);
        let up = Ev::Button {
            button: 3,
            down: false,
        };
        assert_eq!(still_down(&press, press.len()), [up]);

        let (here, beside) = (Ev::Move { x: 10, y: 20 }, Ev::Move { x: 9, y: 20 });
        assert_eq!(
            hover_plan((10, 20), (9, 20)).unwrap(),
            [beside, Ev::Pause(HOVER_MS), here]
        );
        // At the edge of the screen there is no point beside it.
        assert!(hover_plan((0, 20), (-1, 20)).is_ok());
        assert!(hover_plan((-1, 20), (0, 20)).is_err());
        assert!(press_plan(-1, 20, MouseButton::Left).is_err());
    }

    #[test]
    fn the_core_rules_read_a_keycode() {
        let map = us_keymap();
        // A single keysym: both groups, and its two cases.
        assert_eq!(map.sym(24, 0, 0), 'q' as u32);
        assert_eq!(map.sym(24, 0, 1), 'Q' as u32);
        assert_eq!(map.sym(24, 1, 1), 'Q' as u32);
        // A pair: the same in both groups.
        assert_eq!(map.sym(10, 0, 1), '!' as u32);
        assert_eq!(map.sym(10, 1, 0), '1' as u32);
        // A key that is not a letter repeats itself at level 1.
        assert_eq!(map.sym(36, 0, 1), XK_RETURN);
        assert_eq!(map.sym(200, 0, 0), NO_SYMBOL);
        assert_eq!(map.sym(3, 0, 0), NO_SYMBOL);
    }

    #[test]
    fn keysyms_are_found_with_the_fewest_modifiers() {
        let map = us_keymap();
        assert_eq!(
            map.find('a' as u32, 0),
            Some(Hit {
                code: 38,
                shift: false,
                level3: false
            })
        );
        assert_eq!(
            map.find('A' as u32, 0),
            Some(Hit {
                code: 38,
                shift: true,
                level3: false
            })
        );
        assert_eq!(
            map.find('Q' as u32, 0),
            Some(Hit {
                code: 24,
                shift: true,
                level3: false
            })
        );
        assert_eq!(
            map.find(0xe9, 0),
            Some(Hit {
                code: 26,
                shift: false,
                level3: true
            })
        );
        assert_eq!(
            map.find(0xc9, 0),
            Some(Hit {
                code: 26,
                shift: true,
                level3: true
            })
        );
        assert_eq!(
            map.find(0x20ac, 0),
            Some(Hit {
                code: 13,
                shift: false,
                level3: true
            })
        );
        assert_eq!(map.find('z' as u32, 0), None);
        assert_eq!(map.code_of(XK_SHIFT_L), Some(50));
        assert_eq!(map.code_of(XK_ISO_LEVEL3_SHIFT), Some(108));
        assert_eq!(map.code_of(0xfe11), None);
    }

    #[test]
    fn a_chord_is_downs_then_ups_in_reverse() {
        let map = us_keymap();
        let keys = parse_chord("ctrl+s").unwrap();
        assert_eq!(
            chord_plan(&keys, &map, PLAIN).unwrap(),
            vec![key(37, true), key(39, true), key(39, false), key(37, false)]
        );

        let stop = parse_chord("ctrl+alt+shift+x").unwrap();
        assert_eq!(
            chord_plan(&stop, &map, PLAIN).unwrap(),
            vec![
                key(37, true),
                key(64, true),
                key(50, true),
                key(53, true),
                key(53, false),
                key(50, false),
                key(64, false),
                key(37, false)
            ]
        );
        assert_eq!(
            chord_plan(&parse_chord("alt+f4").unwrap(), &map, PLAIN)
                .unwrap()
                .len(),
            4
        );
        assert_eq!(
            chord_plan(&parse_chord("enter").unwrap(), &map, PLAIN).unwrap(),
            vec![key(36, true), key(36, false)]
        );
        // "plus" is the key that carries "=" on this layout.
        assert_eq!(
            chord_plan(&parse_chord("ctrl+plus").unwrap(), &map, PLAIN).unwrap()[1],
            key(21, true)
        );
        assert_eq!(
            chord_plan(&parse_chord("win+r").unwrap(), &map, PLAIN).unwrap()[0],
            key(133, true)
        );
    }

    #[test]
    fn a_chord_the_layout_cannot_press_is_refused() {
        let map = us_keymap();
        let err = chord_plan(&parse_chord("ctrl+z").unwrap(), &map, PLAIN).unwrap_err();
        assert_eq!(err.code, ErrorCode::Refused);
        let empty = Keymap::default();
        assert!(chord_plan(&parse_chord("ctrl+s").unwrap(), &empty, PLAIN).is_err());
    }

    #[test]
    fn text_holds_shift_and_the_third_level_where_needed() {
        let map = us_keymap();
        assert_eq!(
            text_plan("Hi", &map, PLAIN).unwrap(),
            vec![
                key(50, true),
                key(43, true),
                key(43, false),
                key(50, false),
                key(31, true),
                key(31, false)
            ]
        );
        assert_eq!(
            text_plan("é", &map, PLAIN).unwrap(),
            vec![
                key(108, true),
                key(26, true),
                key(26, false),
                key(108, false)
            ]
        );
        assert_eq!(
            text_plan("É", &map, PLAIN).unwrap(),
            vec![
                key(108, true),
                key(50, true),
                key(26, true),
                key(26, false),
                key(50, false),
                key(108, false)
            ]
        );
        assert_eq!(text_plan("€", &map, PLAIN).unwrap()[1], key(13, true));
        assert_eq!(
            text_plan("a\n\tq\r", &map, PLAIN).unwrap(),
            vec![
                key(38, true),
                key(38, false),
                key(36, true),
                key(36, false),
                key(23, true),
                key(23, false),
                key(24, true),
                key(24, false)
            ]
        );
        assert_eq!(text_plan("", &map, PLAIN).unwrap(), Vec::new());
    }

    #[test]
    fn caps_lock_turns_shift_around_for_letters_only() {
        let map = us_keymap();
        let caps = KeyState {
            group: 0,
            caps: true,
        };
        assert_eq!(
            text_plan("a", &map, caps).unwrap(),
            vec![key(50, true), key(38, true), key(38, false), key(50, false)]
        );
        assert_eq!(
            text_plan("A", &map, caps).unwrap(),
            vec![key(38, true), key(38, false)]
        );
        assert_eq!(
            text_plan("1", &map, caps).unwrap(),
            vec![key(10, true), key(10, false)]
        );
        assert_eq!(text_plan("!", &map, caps).unwrap().len(), 4);
    }

    #[test]
    fn text_the_layout_cannot_type_is_refused_whole_and_counted() {
        let map = us_keymap();
        let err = text_plan("aж😀a", &map, PLAIN).unwrap_err();
        assert_eq!(err.code, ErrorCode::Refused);
        assert!(err.message.contains("2 of the characters"));
        assert!(!err.message.contains('ж'));
        // A second group has no third level here.
        assert!(text_plan(
            "é",
            &map,
            KeyState {
                group: 1,
                caps: false
            }
        )
        .is_err());
        assert!(text_plan(
            "a",
            &map,
            KeyState {
                group: 1,
                caps: false
            }
        )
        .is_ok());
    }

    #[test]
    fn long_text_pauses_now_and_then() {
        let map = us_keymap();
        let plan = text_plan(&"a".repeat(45), &map, PLAIN).unwrap();
        assert_eq!(plan.iter().filter(|e| matches!(e, Ev::Pause(_))).count(), 2);
        assert_eq!(
            plan.iter()
                .filter(|e| matches!(e, Ev::Key { down: true, .. }))
                .count(),
            45
        );
    }

    #[test]
    fn a_click_is_move_rest_press_release() {
        let b = |down| Ev::Button { button: 1, down };
        assert_eq!(
            click_plan(100, 200, MouseButton::Left, 1).unwrap(),
            vec![
                Ev::Move { x: 100, y: 200 },
                Ev::Pause(12),
                b(true),
                b(false)
            ]
        );
        let double = click_plan(5, 6, MouseButton::Left, 2).unwrap();
        assert_eq!(
            double,
            vec![
                Ev::Move { x: 5, y: 6 },
                Ev::Pause(12),
                b(true),
                b(false),
                Ev::Pause(60),
                b(true),
                b(false)
            ]
        );
        assert_eq!(
            click_plan(1, 1, MouseButton::Right, 1).unwrap()[2],
            Ev::Button {
                button: 3,
                down: true
            }
        );
        assert_eq!(
            click_plan(1, 1, MouseButton::Middle, 1).unwrap()[2],
            Ev::Button {
                button: 2,
                down: true
            }
        );
        assert_eq!(
            click_plan(1, 1, MouseButton::Left, 3)
                .unwrap()
                .iter()
                .filter(|e| matches!(e, Ev::Button { down: true, .. }))
                .count(),
            3
        );
    }

    #[test]
    fn bad_clicks_are_invalid() {
        assert_eq!(
            click_plan(1, 1, MouseButton::Left, 0).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(
            click_plan(1, 1, MouseButton::Left, 4).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(
            click_plan(-5, 1, MouseButton::Left, 1).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(
            click_plan(1, 40_000, MouseButton::Left, 1)
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
    }

    #[test]
    fn the_wheel_is_buttons_four_to_seven() {
        let downs = |plan: &[Ev]| -> Vec<u8> {
            plan.iter()
                .filter_map(|e| {
                    if let Ev::Button { button, down: true } = e {
                        Some(*button)
                    } else {
                        None
                    }
                })
                .collect()
        };
        assert_eq!(downs(&scroll_plan(10, 10, 0, 3).unwrap()), vec![5, 5, 5]);
        assert_eq!(downs(&scroll_plan(10, 10, 0, -2).unwrap()), vec![4, 4]);
        assert_eq!(downs(&scroll_plan(10, 10, 1, 0).unwrap()), vec![7]);
        assert_eq!(downs(&scroll_plan(10, 10, -1, 1).unwrap()), vec![5, 6]);
        assert_eq!(
            scroll_plan(10, 10, 0, 0).unwrap(),
            vec![Ev::Move { x: 10, y: 10 }]
        );
        assert_eq!(
            scroll_plan(10, 10, 0, i32::MIN).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(
            scroll_plan(10, 10, 0, 1001).unwrap_err().code,
            ErrorCode::Invalid
        );
        // Every press has its release.
        let plan = scroll_plan(10, 10, 2, 40).unwrap();
        assert_eq!(
            plan.iter()
                .filter(|e| matches!(e, Ev::Button { down: false, .. }))
                .count(),
            42
        );
    }

    #[test]
    fn what_is_still_held_is_released_last_pressed_first() {
        let map = us_keymap();
        let plan = chord_plan(&parse_chord("ctrl+alt+shift+x").unwrap(), &map, PLAIN).unwrap();
        assert_eq!(still_down(&plan, 0), Vec::new());
        assert_eq!(
            still_down(&plan, 3),
            vec![key(50, false), key(64, false), key(37, false)]
        );
        assert_eq!(
            still_down(&plan, 5),
            vec![key(50, false), key(64, false), key(37, false)]
        );
        assert_eq!(still_down(&plan, plan.len()), Vec::new());
        let click = click_plan(1, 1, MouseButton::Left, 2).unwrap();
        assert_eq!(
            still_down(&click, 3),
            vec![Ev::Button {
                button: 1,
                down: false
            }]
        );
        assert_eq!(still_down(&click, 4), Vec::new());
    }

    /// Send a plan that ends before its `n`th event, and give back what was
    /// sent, what is still down at the end, and what is said.
    fn cut_at(plan: &[Ev], unit: Unit, n: usize) -> (usize, Vec<Ev>, Unsent) {
        let out = std::cell::RefCell::new(Vec::new());
        let now = |at: usize| match at == n {
            true => Err(Error::refused("why")),
            false => Ok(()),
        };
        let one = |ev: &Ev| {
            out.borrow_mut().push(*ev);
            Ok(())
        };
        let said = send(plan, unit, &now, &one).unwrap_err();
        assert_eq!(said.why.code, ErrorCode::Refused);
        let out = out.into_inner();
        assert_eq!(out[..n], plan[..n]);
        (n, still_down(&out, out.len()), said)
    }

    /// A program that takes the pointer with the first click, and a person
    /// who comes back while the wheel turns.
    #[test]
    fn a_plan_that_ends_half_way_says_how_much_went_out() {
        let map = us_keymap();
        let clicks = click_plan(30, 40, MouseButton::Left, 3).unwrap();
        let wheel = scroll_plan(30, 40, 1, 2).unwrap();
        let text = text_plan("aS\r€", &map, PLAIN).unwrap();
        let chord = chord_plan(&parse_chord("ctrl+s").unwrap(), &map, PLAIN).unwrap();
        let hover = hover_plan((30, 40), (29, 40)).unwrap();
        let none = "why; no button was pressed";
        let still = "why; the wheel was not turned";
        for (plan, unit, said) in [
            (
                clicks,
                Unit::Clicks,
                vec![
                    (0, "why"),
                    (1, none),
                    (2, none),
                    (3, "why; 1 of 3 clicks had been sent"),
                    (5, "why; 1 of 3 clicks had been sent"),
                    (6, "why; 2 of 3 clicks had been sent"),
                    (9, "why; 3 of 3 clicks had been sent"),
                ],
            ),
            (
                wheel,
                Unit::Notches,
                vec![
                    (0, "why"),
                    (2, still),
                    (4, "why; 1 of 3 wheel notches had been sent"),
                    (6, "why; 2 of 3 wheel notches had been sent"),
                ],
            ),
            (
                text,
                Unit::Characters,
                vec![
                    (0, "why"),
                    (2, "why; 1 of 3 characters had been typed"),
                    // The Shift of the next one.
                    (3, "why; 1 of 3 characters had been typed"),
                    (4, "why; 2 of 3 characters had been typed"),
                    (9, "why; 3 of 3 characters had been typed"),
                ],
            ),
            (
                chord,
                Unit::Keys,
                vec![
                    (0, "why"),
                    (1, "why; 1 of 4 input events had already been sent"),
                ],
            ),
            (
                hover,
                Unit::Moves,
                vec![
                    (0, "why"),
                    (1, "why; 1 of 2 moves of the pointer had been sent"),
                ],
            ),
        ] {
            for (n, said) in said {
                let (_, down, cut) = cut_at(&plan, unit, n);
                assert_eq!(cut.why.message, said, "{unit:?} {n}");
                // Refused is only what did not begin.
                assert_eq!(cut.partly, said.contains(" of "), "{unit:?} {n}");
                assert_eq!(down, [], "{unit:?} {n}");
            }
        }
    }

    /// A character that needs Shift begins with a key that types nothing.
    #[test]
    fn a_shift_alone_is_no_character_and_still_not_nothing() {
        let text = text_plan("S", &us_keymap(), PLAIN).unwrap();
        let (_, _, cut) = cut_at(&text, Unit::Characters, 1);
        assert!(cut.partly);
        let said = "why; 0 of 1 characters had been typed";
        assert_eq!(cut.why.message, said);
    }
}
