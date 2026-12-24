//! Where the controls of a program made with GTK 4 are on the screen.
//!
//! Such a program does not say. Asked for places on the screen it answers
//! 0,0 for every control, so a click on any of them would go to what lies in
//! the window's top left corner. It does tell the places inside its window,
//! and the X server tells where that window is. This is the sum that is left
//! to do; `os::gtk4` asks for the numbers. Later versions of GTK tell wrong
//! places inside the window too, and then there is no place to be had.
//!
//! Sources, read 2026-12-23: `Component.xml` of AT-SPI 2.52 (`GetExtents`,
//! `GetLayer`) and three pages of the documentation of GTK 4.14.5, on its
//! coordinate systems, on `GtkWindow` and on `GtkPopover`. All that is said
//! here of such programs was seen on that day, with the versions that are
//! named, and with GTK 4.14.5 where none is.

use deskhawk_core::place::Place;
use deskhawk_core::Rect;

use crate::roles::{Extra, Facts};
use crate::session::intersect;
use crate::tree::Walked;

/// `Component.GetLayer`: what shows in a window of its own above the others.
pub const LAYER_POPUP: u32 = 5;
/// The most pixels to a point.
const MOST_SCALE: i32 = 8;
/// The widest border that a window draws within itself where it can have no
/// shadow, for its edges to be dragged. Those seen are 5 points wide.
const WIDEST_BORDER: i32 = 8;

/// What the places mean that a program tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counts {
    /// Places on the screen, as they are asked for.
    OnScreen,
    /// Places inside its window only. A thing is told as what it holds,
    /// without its own padding and border.
    Content,
    /// Places inside its window only, and wrong ones.
    Wrong,
}

/// How a program made with this toolkit counts.
///
/// Tried on 2026-12-23, with buttons in boxes in boxes that have a padding
/// and a border: what GTK 4.4.0, 4.6.9, 4.8.1, 4.10.4 and 4.12.3 tell is
/// right. With 4.14.5 a part is off by its own padding, and in a page of a
/// stack or a notebook by as much again as the page has for a margin. With
/// 4.16.3, 4.18.5, 4.20.1, 4.22.4 and 4.24.1 the padding and the border of
/// all that a button is in are missing in its place. That made up to 58
/// points, where the next button lies. All of these are as far off when they
/// are asked what is at a point, so nothing that they say could put the place
/// right. A version whose first two numbers were not tried is taken for one
/// of them.
pub fn counts(toolkit: &str, version: &str) -> Counts {
    if !toolkit.eq_ignore_ascii_case("gtk") {
        return Counts::OnScreen;
    }
    let mut numbers = version.split('.').map(|number| number.parse::<u32>().ok());
    match (numbers.next().flatten(), numbers.next().flatten()) {
        (Some(4), Some(4 | 6 | 8 | 10 | 12)) => Counts::Content,
        (Some(4..), _) => Counts::Wrong,
        _ => Counts::OnScreen,
    }
}

/// How a place inside a window becomes one on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inside {
    /// What is seen of the window on the screen, without its shadow. Nothing
    /// where nobody tells its place.
    seen: Rect,
    /// Pixels to one of the program's points.
    scale: i32,
    /// The border that the window draws within itself, in points.
    border: i32,
}

impl Inside {
    /// Where nobody tells the place of a window: as the program counts.
    pub const WINDOW: Inside = Inside {
        seen: Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        },
        scale: 1,
        border: 0,
    };

    /// `place` is what the X server says of the window and `window` what the
    /// program says of it. `None` when the two do not agree on the size, as
    /// while it is resized: then no place can be told, and neither can one of
    /// a program that tells wrong ones.
    pub fn of(counts: Counts, place: &Place, window: Rect) -> Option<Inside> {
        if counts != Counts::Content || (window.x, window.y) != (0, 0) || window.is_empty() {
            return None;
        }
        // A window that draws its own title bar has its shadow inside of the
        // X window, and the program does not count that. A title bar of the
        // window manager is outside of it.
        let seen = intersect(place.rect, place.frame);
        // The scale at which both are as big, with a border of this width on
        // every side of what the program tells. It counts whole points, the
        // last one also when only a part of it is there.
        let fits = |border: i32| {
            let is_as_big = |scale: &i32| {
                let over = |told: i32, there: i32| {
                    (told as i64 + 2 * border as i64) * *scale as i64 - there as i64
                };
                let less_than_a_point = 0..*scale as i64;
                [over(window.w, seen.w), over(window.h, seen.h)]
                    .iter()
                    .all(|over| less_than_a_point.contains(over))
            };
            (1..=MOST_SCALE).find(is_as_big)
        };
        let widest = if is_bare(place) { WIDEST_BORDER } else { 0 };
        let (scale, border) = (0..=widest).find_map(|border| Some((fits(border)?, border)))?;
        Some(Inside {
            seen,
            scale,
            border,
        })
    }

    /// The window itself on the screen.
    pub fn window(&self, told: Rect) -> Rect {
        if self.seen.is_empty() {
            told
        } else {
            self.seen
        }
    }

    /// Something in the window on the screen.
    pub fn part(&self, told: Rect) -> Rect {
        let along = |corner: i32, at: i32| {
            let at = at.saturating_add(self.border).saturating_mul(self.scale);
            corner.saturating_add(at)
        };
        Rect::new(
            along(self.seen.x, told.x),
            along(self.seen.y, told.y),
            told.w.saturating_mul(self.scale),
            told.h.saturating_mul(self.scale),
        )
    }

    /// The other way round: a point of the screen as the program counts.
    pub fn told(&self, x: i32, y: i32) -> (i32, i32) {
        let along = |at: i32, corner: i32| {
            let points = at.saturating_sub(corner).div_euclid(self.scale);
            points - self.border
        };
        (along(x, self.seen.x), along(y, self.seen.y))
    }
}

/// How much of an element shows: `told` is its own place and after it those
/// of all that hold it. One of these may have no place to tell and still show
/// what is in it.
pub fn shows(told: &[Option<Rect>]) -> Rect {
    let Some((Some(own), holders)) = told.split_first() else {
        return Rect::default();
    };
    let holders = holders.iter().copied().flatten();
    holders.fold(*own, intersect)
}

/// Is there neither a title bar of the window manager around this window nor
/// a shadow in it? Then what is around it is as wide on all sides, or nothing.
fn is_bare(place: &Place) -> bool {
    let (rect, frame) = (place.rect, place.frame);
    let end = |at: i32, size: i32| at as i64 + size as i64;
    let sides = [
        rect.x as i64 - frame.x as i64,
        rect.y as i64 - frame.y as i64,
        end(frame.x, frame.w) - end(rect.x, rect.w),
        end(frame.y, frame.h) - end(rect.y, rect.h),
    ];
    sides[0] >= 0 && sides.iter().all(|side| *side == sides[0])
}

/// The elements that show in the window, by what was told of their places
/// inside it. Only of them is more asked: a big table has thousands of
/// elements, most of them out of view.
pub fn to_ask_more_of(facts: &[Facts], extras: &[Extra]) -> Vec<usize> {
    let window = extras.first().and_then(|e| e.rect).unwrap_or_default();
    let read = facts.iter().zip(extras).enumerate();
    let in_view = read.filter(|(_, (fact, extra))| {
        let part = extra.rect.map(|told| intersect(told, window));
        fact.showing && part.is_some_and(|part| !part.is_empty())
    });
    in_view.map(|(i, _)| i).collect()
}

/// Does the name of its first action tell what steps can do with an element?
/// One has either actions of its own or commands, as far as seen, so the
/// first is like the others. Only those that open and close a row of a tree
/// are commands and of use.
pub fn first_action_tells(facts: &Facts) -> bool {
    !facts.can_expand
}

/// Put what was read of the window of such a program on the screen.
///
/// Nothing is told of the place of a popover and of what is in it (a menu,
/// the list of a drop-down): it shows in a window of its own, and the program
/// tells it at the button that opened it. Nor of what another program shows
/// inside the window, for that counts in its own way. Such an element is on
/// the screen all the same. Where no place in the window can be told, the
/// elements that the program tells outside of it are still known to be out
/// of view, as most rows of a long list are.
pub fn put_on_screen(walked: &[Walked], extras: &mut [Extra], inside: Option<&Inside>) {
    let window = extras.first().and_then(|e| e.rect).unwrap_or_default();
    let mut above: Vec<bool> = Vec::with_capacity(walked.len());
    for (i, (w, extra)) in walked.iter().zip(extras).enumerate() {
        let below_one = w.parent.is_some_and(|p| above.get(p) == Some(&true));
        above.push(below_one || extra.layer == Some(LAYER_POPUP));
        let Some(told) = extra.rect.take() else {
            continue;
        };
        let its_own = walked.first().is_some_and(|f| f.handle.bus == w.handle.bus);
        let in_window = its_own && !above[i];
        extra.rect = match inside {
            Some(inside) if i == 0 => Some(inside.window(told)),
            Some(inside) if in_window => Some(inside.part(told)),
            _ => None,
        };
        let out_of_view = in_window && !window.is_empty() && intersect(told, window).is_empty();
        extra.unplaced = extra.rect.is_none() && !told.is_empty() && !out_of_view;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles;
    use crate::system::Handle;
    use crate::tree::{Kids, Row};
    use deskhawk_core::place::WindowState;

    /// A window of the X server at 1980,330 with what is around it: left,
    /// right, top, bottom; less than nothing for a shadow in it.
    fn window(w: i32, h: i32, around: [i32; 4]) -> Place {
        let [left, right, top, bottom] = around;
        Place {
            state: WindowState::Normal,
            rect: Rect::new(1980, 330, w, h),
            frame: Rect::new(1980 - left, 330 - top, w + left + right, h + top + bottom),
        }
    }

    const TOLD: Rect = Rect {
        x: 0,
        y: 0,
        w: 520,
        h: 420,
    };
    const BUTTON: Rect = Rect {
        x: 57,
        y: 34,
        w: 60,
        h: 34,
    };

    fn of(place: &Place, told: Rect) -> Option<Inside> {
        Inside::of(Counts::Content, place, told)
    }

    fn button(place: &Place) -> Option<Rect> {
        Some(of(place, TOLD)?.part(BUTTON))
    }

    #[test]
    fn a_window_with_the_managers_title_bar_counts_from_its_corner() {
        let place = window(520, 420, [1, 1, 20, 5]);
        assert_eq!(button(&place), Some(Rect::new(2037, 364, 60, 34)));
    }

    #[test]
    fn a_window_that_draws_its_title_bar_counts_from_inside_its_shadow() {
        let place = window(548, 449, [-14, -14, -12, -17]);
        let inside = of(&place, TOLD).unwrap();
        assert_eq!(inside.window(TOLD), Rect::new(1994, 342, 520, 420));
        assert_eq!(inside.part(BUTTON), Rect::new(2051, 376, 60, 34));
    }

    #[test]
    fn on_a_screen_at_double_scale_a_point_is_two_pixels() {
        let place = window(1096, 898, [-28, -28, -24, -34]);
        let inside = of(&place, TOLD).unwrap();
        assert_eq!(inside.window(TOLD), Rect::new(2008, 354, 1040, 840));
        assert_eq!(inside.part(BUTTON), Rect::new(2122, 422, 120, 68));
        assert_eq!(inside.told(2122, 422), (57, 34));
        assert_eq!(inside.told(2123, 423), (57, 34));
        // Where the pixels do not go up in points, the last one is counted
        // whole: a maximized window, as it was seen.
        let place = window(1920, 1061, [0, 0, 19, 0]);
        let inside = of(&place, Rect::new(0, 0, 960, 531)).unwrap();
        assert_eq!(inside.part(BUTTON), Rect::new(2094, 398, 120, 68));
        assert_eq!(of(&place, Rect::new(0, 0, 960, 532)), None);
        assert_eq!(of(&place, Rect::new(0, 0, 960, 530)), None);
        assert_eq!(of(&place, Rect::new(0, 0, 961, 531)), None);
        let place = window(1918, 1061, [0, 0, 19, 0]);
        assert_eq!(of(&place, Rect::new(0, 0, 640, 354)).unwrap().scale, 3);
    }

    #[test]
    fn where_the_sizes_differ_no_place_is_told() {
        for (w, h) in [(521, 420), (520, 421), (1040, 420), (520, 840), (0, 0)] {
            for around in [[0; 4], [1, 1, 20, 5]] {
                assert_eq!(of(&window(w, h, around), TOLD), None, "{w}x{h}");
            }
        }
        let place = window(520, 420, [0; 4]);
        for told in [Rect::new(-5, -5, 520, 420), Rect::default()] {
            assert_eq!(of(&place, told), None, "{told:?}");
        }
        assert_eq!(of(&window(0, 0, [0; 4]), Rect::default()), None);
    }

    #[test]
    fn a_point_of_the_screen_is_told_as_the_program_counts() {
        let plain = of(&window(520, 420, [1, 1, 20, 5]), TOLD).unwrap();
        let (x, y) = plain.part(BUTTON).center();
        assert_eq!(plain.told(x, y), BUTTON.center());
        assert_eq!(plain.told(1979, 329), (-1, -1));
        // With a border of 5 points, at double scale too.
        for (w, h) in [(530, 430), (1060, 860)] {
            let bordered = of(&window(w, h, [0; 4]), TOLD).unwrap();
            let (x, y) = bordered.part(BUTTON).center();
            assert_eq!(bordered.told(x, y), BUTTON.center());
        }
    }

    #[test]
    fn a_window_told_without_its_border_is_known_by_its_size() {
        // Its content is told, and what lies in that from its corner on.
        let content = Rect::new(0, 0, 510, 410);
        let bare = window(520, 420, [0; 4]);
        // Nothing around it, or a thin line on every side.
        for place in [&bare, &window(520, 420, [1; 4])] {
            let inside = of(place, content).unwrap();
            assert_eq!(inside.window(content), Rect::new(1980, 330, 520, 420));
            assert_eq!(inside.part(BUTTON), Rect::new(2042, 369, 60, 34));
        }
        // At double scale the border is as wide in points.
        let double = window(1040, 840, [0; 4]);
        let at = Rect::new(1980 + 124, 330 + 78, 120, 68);
        assert_eq!(of(&double, content).unwrap().part(BUTTON), at);
        // With a shadow or the title bar of the window manager it has none.
        let shadow = window(548, 449, [-14, -14, -12, -17]);
        let titled = window(520, 420, [1, 1, 20, 5]);
        assert_eq!(button(&shadow), Some(Rect::new(2051, 376, 60, 34)));
        assert_eq!(button(&titled), Some(Rect::new(2037, 364, 60, 34)));
        assert_eq!(button(&bare), Some(Rect::new(2037, 364, 60, 34)));
        // Not one that is wider on one side, nor one no window has.
        for (w, h) in [(511, 410), (510, 411), (512, 410), (502, 402)] {
            assert_eq!(of(&bare, Rect::new(0, 0, w, h)), None, "{w}x{h}");
        }
        assert_eq!(of(&titled, content), None);
        assert_eq!(of(&shadow, content), None);
    }

    #[test]
    fn the_version_of_a_program_tells_what_its_places_mean() {
        let of = |version: &str| counts("GTK", version);
        for version in ["4.4.0", "4.6.9", "4.8.1", "4.10.4", "4.12.3"] {
            assert_eq!(of(version), Counts::Content, "{version}");
        }
        // Those that were seen to be wrong, and those that were not tried.
        let wrong = ["4.14.5", "4.16.3", "4.18.5", "4.20.1", "4.22.4", "4.24.1"];
        let untried = [
            "4.0.3", "4.2.1", "4.5.0", "4.7.2", "4.9.4", "4.11.1", "4.13.9", "4.120.1", "4", "4.x",
            "5.0", "5.4",
        ];
        for version in wrong.into_iter().chain(untried) {
            assert_eq!(of(version), Counts::Wrong, "{version}");
        }
        for (toolkit, version) in [
            ("gtk", "3.24.41"),
            ("GAIL", "4.14.5"),
            ("Qt", "6.4.2"),
            ("GTK", ""),
            ("", ""),
        ] {
            assert_eq!(
                counts(toolkit, version),
                Counts::OnScreen,
                "{toolkit} {version}"
            );
        }
    }

    #[test]
    fn no_place_is_made_of_wrong_ones() {
        // Both sizes agree, and still nothing is believed.
        let place = window(520, 420, [1, 1, 20, 5]);
        for counts in [Counts::Wrong, Counts::OnScreen] {
            assert_eq!(Inside::of(counts, &place, TOLD), None);
        }
    }

    #[test]
    fn an_element_shows_as_far_as_all_that_hold_it_do() {
        let own = Rect::new(10, 90, 60, 34);
        let row = Some(own);
        let list = Some(Rect::new(0, 0, 200, 100));
        assert_eq!(shows(&[row]), own);
        assert_eq!(shows(&[row, list, Some(TOLD)]), Rect::new(10, 90, 60, 10));
        // The page of a notebook has no place, and what is in it shows.
        assert_eq!(shows(&[row, None, Some(TOLD)]), own);
        // One that is as good as closed hides it.
        let closed = Some(Rect::new(10, 90, 0, 0));
        assert!(shows(&[row, closed, Some(TOLD)]).is_empty());
        // Its own place has to be told.
        assert!(shows(&[None, list, Some(TOLD)]).is_empty());
        assert!(shows(&[]).is_empty());
    }

    fn walked(parent: Option<usize>, bus: &str) -> Walked {
        Walked {
            handle: Handle::new(bus, "/a"),
            row: Row {
                role: 0,
                states: 0,
                ifaces: roles::Ifaces(0),
                name: String::new(),
                children: Kids::None,
            },
            depth: 0,
            parent,
            unread: crate::tree::Unread::Nothing,
            cell: false,
        }
    }

    fn told(rect: Rect, layer: u32) -> Extra {
        Extra {
            rect: Some(rect),
            layer: Some(layer),
            ..Extra::default()
        }
    }

    #[test]
    fn only_of_what_shows_in_the_window_more_is_asked() {
        let shows = roles::facts(0, roles::STATE_SHOWING, roles::Ifaces(0), false);
        let hidden = roles::facts(0, 0, roles::Ifaces(0), false);
        let below = Rect::new(10, 420, 60, 34);
        let half = Rect::new(10, 400, 60, 34);
        let read = [
            (shows, told(TOLD, 3)),
            (shows, told(BUTTON, 3)),
            (hidden, told(BUTTON, 3)),
            (shows, told(below, 3)),
            (shows, told(half, 3)),
            (shows, told(Rect::default(), 3)),
            (shows, Extra::default()),
        ];
        let (facts, extras): (Vec<Facts>, Vec<Extra>) = read.into_iter().unzip();
        assert_eq!(to_ask_more_of(&facts, &extras), [0, 1, 4]);
        assert!(to_ask_more_of(&[], &[]).is_empty());

        // A row of a tree has three commands, and one of them opens it.
        let opens = Facts {
            can_expand: true,
            ..shows
        };
        assert!(first_action_tells(&shows) && !first_action_tells(&opens));
    }

    #[test]
    fn what_is_in_a_popover_or_of_another_program_has_no_place() {
        let tree = [
            walked(None, ":1.7"),
            walked(Some(0), ":1.7"),
            // A popover, its button, and what is in that.
            walked(Some(1), ":1.7"),
            walked(Some(2), ":1.7"),
            walked(Some(3), ":1.7"),
            // Beside it, and a page of another program.
            walked(Some(1), ":1.7"),
            walked(Some(1), ":1.8"),
        ];
        let read = || {
            let mut read = vec![told(BUTTON, 3); tree.len()];
            read[0] = told(TOLD, 3);
            read[2] = told(BUTTON, LAYER_POPUP);
            read
        };
        let inside = of(&window(520, 420, [1, 1, 20, 5]), TOLD).unwrap();
        let mut extras = read();
        put_on_screen(&tree, &mut extras, Some(&inside));
        let button = Some(Rect::new(2037, 364, 60, 34));
        let places: Vec<_> = extras.iter().map(|e| e.rect).collect();
        let of_window = Some(Rect::new(1980, 330, 520, 420));
        assert_eq!(places, [of_window, button, None, None, None, button, None]);
        let unplaced: Vec<_> = extras.iter().map(|e| e.unplaced).collect();
        assert_eq!(unplaced, [false, false, true, true, true, false, true]);

        // With no place for the window there is none for anything in it.
        let mut extras = read();
        extras[5] = Extra::default();
        extras[6] = told(Rect::new(0, 0, 0, 32617), 3);
        put_on_screen(&tree, &mut extras, None);
        assert!(extras.iter().all(|e| e.rect.is_none()));
        let unplaced: Vec<_> = extras.iter().map(|e| e.unplaced).collect();
        assert_eq!(unplaced, [true, true, true, true, true, false, false]);
    }

    #[test]
    fn a_row_out_of_view_is_known_as_one_where_no_place_can_be_told() {
        // As such a program tells it: the window at less than nothing.
        let frame = Rect::new(-5, -5, 520, 420);
        let below = Rect::new(10, 415, 60, 34);
        let half = Rect::new(10, 400, 60, 34);
        let tree = [
            walked(None, ":1.7"),
            walked(Some(0), ":1.7"),
            walked(Some(0), ":1.7"),
            // The list of a drop-down reaches past the window.
            walked(Some(0), ":1.7"),
            walked(Some(3), ":1.7"),
            // What another program shows counts from elsewhere.
            walked(Some(0), ":1.8"),
        ];
        let read = |window: Rect| {
            vec![
                told(window, 3),
                told(half, 3),
                told(below, 3),
                told(below, LAYER_POPUP),
                told(below, 3),
                told(below, 3),
            ]
        };
        let mut extras = read(frame);
        put_on_screen(&tree, &mut extras, None);
        assert!(extras.iter().all(|e| e.rect.is_none()));
        let unplaced: Vec<_> = extras.iter().map(|e| e.unplaced).collect();
        assert_eq!(unplaced, [true, true, false, true, true, true]);
        // Where not even the window is told, nothing is known to be outside.
        let mut extras = read(Rect::default());
        put_on_screen(&tree, &mut extras, None);
        let unplaced: Vec<_> = extras.iter().map(|e| e.unplaced).collect();
        assert_eq!(unplaced, [false, true, true, true, true, true]);
    }
}
