//! What macOS leaves open about a window as a whole and about menus: which
//! part of a display a maximized window fills, whether a menu shows, and how
//! the chord beside a menu item is written. Pure: no operating-system calls,
//! so its tests run anywhere.
//!
//! macOS has no state "maximized" that another program can set or read. A
//! window counts as maximized here when it fills the display it is on, apart
//! from the menu bar and the Dock.

use std::time::{Duration, Instant};

use deskhawk_core::place::Display;
use deskhawk_core::{Error, Rect, Result};

use crate::look::intersect;
use crate::sys::MenuNode;

/// How far the left edge of a maximized window may be off, in points.
const NEAR: i32 = 2;
/// How much lower than expected its top may be: the menu bar is higher on a
/// display with a camera in it than on the others.
const LOWER: i32 = 16;
/// How far it may stop short of the right and the bottom: an app can keep its
/// windows to whole characters and lines.
const SHORT: i32 = 32;

/// What a maximized window leaves free.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct KeptFree {
    /// Height of the menu bar, in points. `None` when no app tells it.
    pub menu_bar: Option<i32>,
    /// Where the Dock is. Empty when that cannot be told.
    pub dock: Rect,
}

/// The display that holds most of a window; the main one when none does.
pub(crate) fn display_of(window: &Rect, displays: &[Display]) -> Option<Rect> {
    let shared = |d: &&Display| {
        let part = intersect(*window, d.rect);
        i64::from(part.w) * i64::from(part.h)
    };
    let most = displays.iter().filter(|d| shared(d) > 0).max_by_key(shared);
    most.or(displays.first()).map(|d| d.rect)
}

/// The part of a display that a maximized window fills.
pub(crate) fn room(display: &Rect, kept: &KeptFree) -> Rect {
    let menu_bar = kept.menu_bar.unwrap_or(0).clamp(0, display.h / 4);
    let (mut left, mut right) = (display.x, display.x + display.w);
    let (top, mut bottom) = (display.y + menu_bar, display.y + display.h);
    let dock = intersect(kept.dock, *display);
    let (middle, half_way) = (display.x + display.w / 2, display.y + display.h / 2);
    if dock.is_empty() {
        // Hidden, or on another display.
    } else if dock.w >= dock.h {
        if dock.y > half_way {
            bottom = dock.y;
        }
    } else if dock.x > middle {
        right = dock.x;
    } else if dock.x + dock.w < middle {
        left = dock.x + dock.w;
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// Does the window fill this room, or the whole display, as a window in full
/// screen does?
pub(crate) fn fills(window: &Rect, room: &Rect, display: &Rect) -> bool {
    let right = |r: &Rect| r.x + r.w;
    let bottom = |r: &Rect| r.y + r.h;
    let left_fits = [room.x, display.x]
        .iter()
        .any(|x| (window.x - x).abs() <= NEAR);
    left_fits
        && (display.y - NEAR..=room.y + LOWER).contains(&window.y)
        && (right(room) - SHORT..=right(display) + NEAR).contains(&right(window))
        && (bottom(room) - SHORT..=bottom(display) + NEAR).contains(&bottom(window))
}

/// Does a window that fills this room by the rule above end before the right
/// or the bottom of it? One in full screen ends beyond both.
pub(crate) fn falls_short(window: &Rect, room: &Rect) -> bool {
    window.x + window.w < room.x + room.w - NEAR || window.y + window.h < room.y + room.h - NEAR
}

/// The window as it is, at the nearest place where all of it lies in this
/// room. One that is larger starts at the top left corner.
pub(crate) fn moved_into(window: &Rect, room: &Rect) -> Rect {
    let near = |at: i32, size: i32, from: i32, room: i32| {
        let last = from.saturating_add(room.saturating_sub(size).max(0));
        at.clamp(from, last)
    };
    Rect::new(
        near(window.x, window.w, room.x, room.w),
        near(window.y, window.h, room.y, room.h),
        window.w,
        window.h,
    )
}

/// Give a window a place and a size, one request after the other and each
/// after one more look with `now`. A size can be cut to the display the
/// window comes from, and a window can be moved when it gets a size: hence
/// the place first and once more at the end. An error means that nothing was
/// changed. When it cannot go on after the first request it ends there, and
/// the look at the window afterwards tells what became of it. `Ok(true)`
/// when the app did not answer one of them in time.
pub(crate) fn put_over(
    now: &dyn Fn() -> Result<()>,
    place: &dyn Fn() -> Result<bool>,
    size: &dyn Fn() -> Result<bool>,
) -> Result<bool> {
    now()?;
    let mut busy = place()?;
    for next in [size, place] {
        match now().and_then(|()| next()) {
            Ok(late) => busy |= late,
            Err(_) => break,
        }
    }
    Ok(busy)
}

/// Take what an app gave one by one. For each the app is asked once more,
/// and one that is slow to answer is not waited for longer than `deadline`.
pub(crate) fn read_each<T, U>(
    found: Vec<T>,
    deadline: Duration,
    read: impl Fn(T) -> Result<Option<U>>,
) -> Result<Vec<U>> {
    let end = Instant::now() + deadline;
    let mut out = Vec::with_capacity(found.len());
    for one in found {
        if Instant::now() >= end {
            return Err(Error::timeout("reading a menu: the app answers too slowly"));
        }
        out.extend(read(one)?);
    }
    Ok(out)
}

/// Does the menu of an item show? `selected` is what the app says of the
/// item, `menu` the rectangle of the menu below it. A Mac app lists the
/// items of its menus while they are closed as well, but says which of them
/// can be used only once they are open, so the list alone is no sign.
pub(crate) fn menu_shows(selected: Option<bool>, menu: &Rect) -> bool {
    selected != Some(false) && !menu.is_empty()
}

/// Leave out the items that take the place of others while a modifier key is
/// held: those have no rectangle until then.
pub(crate) fn drop_stand_ins(items: &mut Vec<MenuNode>) {
    if items.iter().any(|item| !item.node.rect.is_empty()) {
        items.retain(|item| !item.node.rect.is_empty());
    }
}

/// The chord of a menu item in this tool's spelling, from its key and from
/// the mask of its modifiers. Command is part of it unless the mask says not.
pub(crate) fn chord(key: &str, modifiers: i64) -> String {
    const SHIFT: i64 = 1 << 0;
    const OPTION: i64 = 1 << 1;
    const CONTROL: i64 = 1 << 2;
    const NO_COMMAND: i64 = 1 << 3;
    if key.trim().is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for (held, name) in [
        (modifiers & NO_COMMAND == 0, "cmd+"),
        (modifiers & CONTROL != 0, "ctrl+"),
        (modifiers & OPTION != 0, "alt+"),
        (modifiers & SHIFT != 0, "shift+"),
    ] {
        if held {
            out.push_str(name);
        }
    }
    out.push_str(&key.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::place::number_displays;
    use deskhawk_core::ErrorCode;
    use deskhawk_scene::scene::RawNode;
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;

    const MAIN: Rect = Rect {
        x: 0,
        y: 0,
        w: 1440,
        h: 900,
    };

    fn kept(dock: Rect) -> KeptFree {
        let menu_bar = Some(25);
        KeptFree { menu_bar, dock }
    }

    #[test]
    fn a_window_is_moved_into_a_room_as_near_as_it_can_be() {
        let room = Rect::new(0, 25, 1440, 805);
        let cases = [
            (Rect::new(40, 60, 400, 300), (40, 60)),
            (Rect::new(-900, 50, 400, 300), (0, 50)),
            (Rect::new(1500, 900, 400, 300), (1040, 530)),
            // Larger than the room: its title bar starts in it.
            (Rect::new(-1900, -80, 1920, 1055), (0, 25)),
        ];
        for (window, at) in cases {
            let there = moved_into(&window, &room);
            assert_eq!((there.x, there.y), at);
            assert_eq!((there.w, there.h), (window.w, window.h));
        }
    }

    #[test]
    fn a_maximized_window_leaves_the_menu_bar_and_the_dock_free() {
        let cases = [
            (Rect::new(200, 830, 1040, 70), Rect::new(0, 25, 1440, 805)),
            (Rect::new(0, 100, 64, 700), Rect::new(64, 25, 1376, 875)),
            (Rect::new(1376, 100, 64, 700), Rect::new(0, 25, 1376, 875)),
            // Hidden below the edge, not told, or on the display to the left.
            (Rect::new(200, 900, 1040, 70), Rect::new(0, 25, 1440, 875)),
            (Rect::new(0, 0, 0, 0), Rect::new(0, 25, 1440, 875)),
            (Rect::new(-1500, 830, 900, 70), Rect::new(0, 25, 1440, 875)),
        ];
        for (dock, expected) in cases {
            assert_eq!(room(&MAIN, &kept(dock)), expected, "{dock:?}");
        }
        let left = Rect::new(-1920, -100, 1920, 1080);
        let dock = Rect::new(-1400, 910, 900, 70);
        assert_eq!(
            room(&left, &kept(dock)),
            Rect::new(-1920, -75, 1920, 985),
            "a display left of the main one"
        );
        // Nonsense does not leave a window without room.
        let odd = KeptFree {
            menu_bar: Some(5000),
            dock: MAIN,
        };
        assert_eq!(room(&MAIN, &odd), Rect::new(0, 225, 1440, 675));
    }

    #[test]
    fn a_window_that_fills_the_room_counts_as_maximized() {
        let room = Rect::new(0, 25, 1440, 805);
        for full in [
            room,
            // Whole characters and lines, a higher menu bar, full screen.
            Rect::new(0, 25, 1425, 780),
            Rect::new(0, 38, 1440, 792),
            MAIN,
        ] {
            assert!(fills(&full, &room, &MAIN), "{full:?}");
        }
        for other in [
            Rect::new(10, 25, 1430, 805),
            Rect::new(0, 60, 1440, 770),
            Rect::new(0, 25, 1400, 805),
            Rect::new(0, 25, 1440, 700),
            Rect::new(0, 25, 2000, 805),
            Rect::new(-1440, 25, 1440, 805),
        ] {
            assert!(!fills(&other, &room, &MAIN), "{other:?}");
        }
    }

    #[test]
    fn a_window_that_ends_before_the_room_does_falls_short_of_it() {
        let room = Rect::new(0, 25, 1440, 805);
        for full in [room, Rect::new(0, 25, 1438, 803), MAIN] {
            assert!(!falls_short(&full, &room), "{full:?}");
        }
        for short in [Rect::new(0, 25, 1430, 805), Rect::new(0, 25, 1440, 790)] {
            assert!(fills(&short, &room, &MAIN) && falls_short(&short, &room));
        }
    }

    /// What was asked for, in this order. `last_look` fails at the look with
    /// this number, counted from 1, and the app is late to answer the
    /// request with the number `late`.
    fn asked(last_look: usize, late: usize) -> (Vec<&'static str>, Result<bool>) {
        let (asked, looks) = (RefCell::new(Vec::new()), Cell::new(0));
        let now = || {
            looks.set(looks.get() + 1);
            if looks.get() == last_look {
                return Err(Error::refused("the person started"));
            }
            Ok(())
        };
        let ask = |what: &'static str| {
            asked.borrow_mut().push(what);
            Ok(asked.borrow().len() == late)
        };
        let done = put_over(&now, &|| ask("place"), &|| ask("size"));
        (asked.into_inner(), done)
    }

    #[test]
    fn a_place_and_a_size_are_asked_for_one_by_one_with_a_look_before_each() {
        let all = ["place", "size", "place"];
        assert_eq!(asked(0, 0), (all.to_vec(), Ok(false)));
        for late in 1..=3 {
            assert_eq!(asked(0, late), (all.to_vec(), Ok(true)), "{late}");
        }
        let (nothing, refused) = asked(1, 0);
        assert!(nothing.is_empty() && refused.is_err());
        // Something was changed by then, so it is no error.
        assert_eq!(asked(2, 0), (all[..1].to_vec(), Ok(false)));
        assert_eq!(asked(3, 0), (all[..2].to_vec(), Ok(false)));
        // The app takes no place, so it is not asked for a size either.
        let size = Cell::new(false);
        let no = put_over(&|| Ok(()), &|| Err(Error::os("no")), &|| {
            size.set(true);
            Ok(false)
        });
        assert!(no.is_err() && !size.get());
    }

    #[test]
    fn items_are_read_one_by_one_and_not_longer_than_there_is_time() {
        let read = Cell::new(0);
        let slow = |n: i32| {
            read.set(read.get() + 1);
            std::thread::sleep(Duration::from_millis(20));
            Ok((n % 2 == 0).then_some(n))
        };
        let all = read_each(vec![1, 2, 3, 4], Duration::from_secs(60), slow);
        assert_eq!((all, read.take()), (Ok(vec![2, 4]), 4));
        let late = read_each((0..500).collect(), Duration::from_millis(50), slow);
        assert_eq!(late.unwrap_err().code, ErrorCode::Timeout);
        assert!(read.get() < 10, "{} were read", read.get());
        // An error of one of them ends it.
        let gone = |_: i32| -> Result<Option<i32>> { Err(Error::stale("gone")) };
        let gone = read_each(vec![1], Duration::from_secs(60), gone);
        assert_eq!(gone.unwrap_err().code, ErrorCode::StaleRef);
    }

    #[test]
    fn a_window_belongs_to_the_display_that_holds_most_of_it() {
        let left = Rect::new(-1920, -100, 1920, 1080);
        let displays = number_displays([(MAIN, 2.0, true), (left, 1.0, false)]);
        let on = |x: i32| display_of(&Rect::new(x, 50, 800, 600), &displays);
        assert_eq!(on(10), Some(MAIN));
        assert_eq!(on(-300), Some(MAIN));
        assert_eq!(on(-500), Some(left));
        assert_eq!(on(9000), Some(MAIN), "on none: the main one");
        assert_eq!(display_of(&MAIN, &[]), None);
    }

    #[test]
    fn a_menu_shows_when_it_has_a_place_and_its_item_is_not_said_to_be_closed() {
        let menu = Rect::new(80, 25, 220, 400);
        let none = Rect::new(0, 900, 0, 0);
        assert!(menu_shows(Some(true), &menu));
        assert!(menu_shows(None, &menu));
        // A rectangle left over from the last time it was open.
        assert!(!menu_shows(Some(false), &menu));
        // Lit up, and its menu is not there yet.
        assert!(!menu_shows(Some(true), &none));
        assert!(!menu_shows(None, &none));
    }

    #[test]
    fn a_chord_is_spelled_as_the_rest_of_the_tool_spells_it() {
        assert_eq!(chord("Q", 0), "cmd+q");
        assert_eq!(chord("W", 1), "cmd+shift+w");
        assert_eq!(chord("W", 2), "cmd+alt+w");
        assert_eq!(chord("F", 4), "cmd+ctrl+f");
        assert_eq!(chord("c", 8), "c");
        assert_eq!(chord("", 0), "");
        assert_eq!(chord(" ", 0), "");
    }

    #[test]
    fn an_item_that_only_shows_while_a_key_is_held_is_left_out() {
        let item = |name: &str, rect: Rect| MenuNode {
            node: RawNode {
                name: name.to_string(),
                rect,
                ..RawNode::default()
            },
            handle: Arc::new(()),
            opens: false,
            shortcut: None,
        };
        let names = |items: &[MenuNode]| -> Vec<String> {
            items.iter().map(|i| i.node.name.clone()).collect()
        };
        let none = Rect::new(0, 0, 0, 0);
        let mut items = vec![
            item("Close", Rect::new(80, 60, 200, 22)),
            item("Close All", none),
        ];
        drop_stand_ins(&mut items);
        assert_eq!(names(&items), ["Close"]);
        // An app that gives no rectangle at all keeps its items.
        let mut items = vec![item("One", none), item("Two", none)];
        drop_stand_ins(&mut items);
        assert_eq!(names(&items), ["One", "Two"]);
    }
}
