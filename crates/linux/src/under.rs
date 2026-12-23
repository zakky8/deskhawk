//! Whose window does a click at a point of the screen go to?
//!
//! The list of windows comes from the accessibility bus, and a program that
//! offers nothing there (xterm, for one) is not in it. By that list a click
//! on such a window goes to the one behind it, and that can be one inside
//! the app limit. So the X server is asked which windows lie at the point.
//!
//! An open menu counts as the window of its program for a click at a point.
//! For a click on a control it does not: the control can lie below it.

use deskhawk_core::{Element, Rect, WindowInfo};

use crate::winlog;

/// Why nothing is sent to a control where a popup of its own program is. The
/// popup can lie over the control, or be one that the control is in and that
/// [`shows`] knows nothing of.
pub const OWN_POPUP: &str = "a menu, a tooltip or another popup of its program is at that place, and nothing tells that the control is in it; use invoke, or click X,Y, which goes to what is on top, or hover another place first in case it is a tooltip";

/// The edges of a menu and those of its popup can be this far apart, in
/// pixels: a popup has a border and can have a shadow.
const EDGE: u32 = 32;

/// What a click at a point goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Under {
    /// No window at all.
    Nothing,
    /// This window of the list.
    Listed(u64),
    /// A menu or another popup that is not in the list, of the program of
    /// this window, and where the X server has it.
    Popup { of: u64, place: Rect },
    /// A window that is not in the list, by its X id. What the window
    /// manager draws around a window is one too.
    Other(u32),
}

/// The numbers of windows that are in no list begin here. Those of the list
/// are counted from 1.
const UNLISTED: u64 = 1 << 63;

impl Under {
    /// A popup has the number of its window.
    pub fn number(self) -> u64 {
        match self {
            Under::Nothing => 0,
            Under::Listed(id) | Under::Popup { of: id, .. } => id,
            Under::Other(xid) => UNLISTED | u64::from(xid),
        }
    }

    pub fn listed(self) -> Option<u64> {
        match self {
            Under::Listed(id) | Under::Popup { of: id, .. } => Some(id),
            Under::Nothing | Under::Other(_) => None,
        }
    }
}

/// Told by the places in the list alone, front first.
pub fn by_place(list: &[WindowInfo], x: i32, y: i32) -> Under {
    match winlog::window_at(list, x, y) {
        0 => Under::Nothing,
        id => Under::Listed(id),
    }
}

/// An X window at a point.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub xid: u32,
    /// The process that made it, where the server tells.
    pub pid: Option<u32>,
    /// Does the window manager list it? It lists no popup.
    pub managed: bool,
    /// Where it is, for one that the window manager does not list. Empty
    /// where the server does not tell.
    pub rect: Rect,
}

/// Tell it from the X windows at the point `at`, outermost first, and the
/// windows of the list, front first, each with its X window where it has one.
///
/// Which program a popup belongs to, the server knows: by the process, and
/// by the bits of its id outside of `numbers` (the `resource-id-mask` of the
/// X protocol). Those are the same in all windows that were made over one
/// connection and in no others.
pub fn whose(
    at: (i32, i32),
    layers: &[Layer],
    listed: &[(&WindowInfo, Option<u32>)],
    numbers: u32,
) -> Under {
    let Some(outermost) = layers.first() else {
        return Under::Nothing;
    };
    let is_there = |xid: Option<u32>| layers.iter().any(|l| Some(l.xid) == xid);
    if let Some((w, _)) = listed.iter().find(|(_, xid)| is_there(*xid)) {
        return Under::Listed(w.id);
    }
    if let Some(own) = layers.iter().find(|l| l.managed) {
        return Under::Other(own.xid);
    }
    let made_by = |layer: &Layer| {
        let process = |(w, _): &&(&WindowInfo, _)| layer.pid == Some(w.pid);
        let connection = |(_, xid): &&(_, Option<u32>)| {
            xid.is_some_and(|xid| xid & !numbers == layer.xid & !numbers)
        };
        let found = listed.iter().find(process);
        found.or_else(|| listed.iter().find(connection))
    };
    let its_own = |layer: &Layer| made_by(layer).map(|(one, _)| (*one, layer.rect));
    let Some((one, place)) = layers.iter().find_map(its_own) else {
        return Under::Other(outermost.xid);
    };
    // The popup itself where the program lists it, else the window it lies
    // over, else the one in front.
    let its = || {
        let all = listed.iter();
        all.filter(|(w, _)| w.id == one.id || (w.pid == one.pid && w.pid != 0))
    };
    let here = |w: &WindowInfo| !w.minimized && w.rect.contains(at.0, at.1);
    if let Some((itself, _)) = its().find(|(w, xid)| xid.is_none() && here(w)) {
        return Under::Listed(itself.id);
    }
    let found = its()
        .find(|(w, _)| here(w))
        .or_else(|| its().find(|(w, _)| w.focused));
    Under::Popup {
        of: found.map_or(one.id, |(w, _)| w.id),
        place,
    }
}

/// Is the element at `at` one of those that the popup at this place shows?
/// `elements` is its whole window in document order.
///
/// The X server does not know what is in a popup, and the program does not
/// say in which one it shows an element. So it has to be in a menu or in the
/// list of a combo box, and that has to have the left and the right edge of
/// the popup: the menu of an item can lie over the item's own menu, and a
/// tooltip over both. Anything else counts as lying below the popup.
pub fn shows(popup: Rect, elements: &[Element], at: usize) -> bool {
    let Some(element) = elements.get(at).filter(|e| !e.rect.is_empty()) else {
        return false;
    };
    if popup.is_empty() {
        return false;
    }
    let mut depth = element.depth + 1;
    let mut list = None;
    // The element and what holds it, from the inside to the outside.
    for (i, e) in elements[..=at].iter().enumerate().rev() {
        if e.depth >= depth {
            continue;
        }
        depth = e.depth;
        let menu = match e.role.as_str() {
            "menu" => edges([e]),
            // GTK puts the items of a menu right below the item that opens it.
            "menuitem" if i != at => {
                let below = elements[i + 1..].iter().take_while(|b| b.depth > e.depth);
                edges(below.filter(|b| b.depth == e.depth + 1 && b.role == "menuitem"))
            }
            "combobox" => list.and_then(|list| edges([list])),
            "list" | "tree" | "table" => {
                list = list.or(Some(e));
                None
            }
            _ => None,
        };
        if let Some((left, right)) = menu {
            let end = popup.x.saturating_add(popup.w);
            return left.abs_diff(popup.x) <= EDGE && right.abs_diff(end) <= EDGE;
        }
    }
    false
}

/// The left and the right edge of these elements together, without those that
/// do not show.
fn edges<'a>(elements: impl IntoIterator<Item = &'a Element>) -> Option<(i32, i32)> {
    let shown = elements.into_iter().filter(|e| !e.rect.is_empty());
    shown
        .map(|e| (e.rect.x, e.rect.x.saturating_add(e.rect.w)))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::winlog::tests::win;
    use deskhawk_core::Rect;

    const NUMBERS: u32 = 0x001f_ffff;
    /// The connections of two programs that are in the list, of the window
    /// manager, and of a program that is in no list.
    const NOTES: u32 = 0x0020_0000;
    const MAIL: u32 = 0x0040_0000;
    const MANAGER: u32 = 0x0060_0000;
    const TERMINAL: u32 = 0x0080_0000;

    /// A window of 300 x 200 with its left edge there.
    fn at(id: u64, pid: u32, x: i32) -> WindowInfo {
        WindowInfo {
            pid,
            rect: Rect::new(x, 0, 300, 200),
            ..win(id, "Window", id == 2)
        }
    }

    fn popup(xid: u32, pid: u32) -> Layer {
        Layer {
            xid,
            pid: (pid != 0).then_some(pid),
            managed: false,
            rect: MENU,
        }
    }

    const MENU: Rect = Rect {
        x: 40,
        y: 40,
        w: 200,
        h: 300,
    };

    /// A menu that lies over this window, or belongs to it.
    fn menu_of(of: u64) -> Under {
        Under::Popup { of, place: MENU }
    }

    fn managed(xid: u32) -> Layer {
        Layer {
            managed: true,
            ..popup(xid, 0)
        }
    }

    #[test]
    fn a_click_goes_to_the_window_on_top_and_not_to_the_one_behind_it() {
        let (notes, mail) = (at(1, 100, 0), at(2, 200, 0));
        let listed = [(&notes, Some(NOTES | 7)), (&mail, Some(MAIL | 7))];
        let whose = |there: &[Layer]| whose((50, 50), there, &listed, NUMBERS);
        let frame = |number: u32| popup(MANAGER | number, 900);
        assert_eq!(whose(&[]), Under::Nothing);
        // With and without what the window manager draws around it, and down
        // to a window inside of it.
        assert_eq!(whose(&[managed(NOTES | 7)]), Under::Listed(1));
        let mails = [frame(3), managed(MAIL | 7), popup(MAIL | 9, 200)];
        assert_eq!(whose(&mails), Under::Listed(2));
        // A program that is in no list, and a title bar alone.
        let terminal = [frame(5), managed(TERMINAL | 7), popup(TERMINAL | 8, 300)];
        assert_eq!(whose(&terminal), Under::Other(TERMINAL | 7));
        assert_eq!(whose(&mails[..1]), Under::Other(MANAGER | 3));
    }

    /// Such as one of its own that it does not tell of on the bus.
    #[test]
    fn another_window_of_the_same_program_is_not_the_one_behind_it() {
        let notes = at(1, 100, 0);
        let listed = [(&notes, Some(NOTES | 7))];
        let second = Layer {
            pid: Some(100),
            ..managed(NOTES | 9)
        };
        let whose = whose((50, 50), &[second], &listed, NUMBERS);
        assert_eq!(whose, Under::Other(NOTES | 9));
    }

    #[test]
    fn a_popup_belongs_to_the_window_of_its_program() {
        let (mail, first, second) = (at(3, 200, 0), at(1, 100, 0), at(2, 100, 500));
        let listed = [
            (&mail, Some(MAIL | 7)),
            (&first, Some(NOTES | 7)),
            (&second, Some(NOTES | 9)),
        ];
        let whose = |x: i32, there: Layer| whose((x, 50), &[there], &listed, NUMBERS);
        // Told by its process, or by its connection alone. It is the window
        // it lies over, else the one of its program that is in front.
        for pid in [100, 0] {
            let menu = popup(NOTES | 20, pid);
            assert_eq!(whose(50, menu), menu_of(1), "{pid}");
            assert_eq!(whose(550, menu), menu_of(2), "{pid}");
            assert_eq!(whose(400, menu), menu_of(2), "{pid}");
        }
        // Over another connection of the same program.
        assert_eq!(whose(50, popup(TERMINAL | 1, 100)), menu_of(1));
        assert_eq!(whose(900, popup(MAIL | 20, 200)), menu_of(3));
        // One of a program that is in no list.
        let other = TERMINAL | 20;
        assert_eq!(whose(50, popup(other, 300)), Under::Other(other));
        assert_eq!(whose(50, popup(other, 0)), Under::Other(other));
        // It lies over no window that is minimized.
        let minimized = WindowInfo {
            minimized: true,
            ..first.clone()
        };
        let listed = [(&minimized, Some(NOTES | 7)), (&second, Some(NOTES | 9))];
        let menu = [popup(NOTES | 20, 100)];
        let whose = super::whose((50, 50), &menu, &listed, NUMBERS);
        assert_eq!(whose, menu_of(2));
    }

    #[test]
    fn a_popup_that_the_program_lists_itself_is_told_from_the_window_below() {
        let (notes, menu) = (at(1, 100, 0), at(5, 100, 100));
        // A process that is not known is no reason to take two for one.
        let (unknown, elsewhere) = (at(6, 0, 0), at(7, 0, 0));
        let listed = [
            (&unknown, Some(MAIL | 7)),
            (&notes, Some(NOTES | 7)),
            (&menu, None),
            (&elsewhere, None),
        ];
        let whose = |x: i32, there: Layer| whose((x, 50), &[there], &listed, NUMBERS);
        assert_eq!(whose(150, popup(NOTES | 20, 100)), Under::Listed(5));
        assert_eq!(whose(50, popup(NOTES | 20, 100)), menu_of(1));
        assert_eq!(whose(50, popup(MAIL | 20, 0)), menu_of(6));
    }

    /// Which is all there is to tell what a popup shows by.
    #[test]
    fn a_popup_shows_the_menu_that_has_its_edges() {
        let element = |role: &str, depth, x, w| Element {
            r: String::new(),
            role: role.into(),
            name: String::new(),
            value: None,
            rect: Rect::new(x, 60, w, 20),
            depth,
            enabled: true,
            focused: false,
            offscreen: false,
            password: false,
            states: Vec::new(),
            actions: Vec::new(),
            aid: String::new(),
        };
        let elements = [
            element("window", 0, 0, 400),
            element("menubar", 1, 0, 400),
            element("menuitem", 2, 100, 40),
            // Its menu, and one item with a second menu and one that does not
            // show.
            element("menuitem", 3, 100, 160),
            element("menuitem", 4, 260, 90),
            element("menuitem", 3, 0, 0),
            element("button", 1, 100, 160),
        ];
        let shown = |x, w| -> Vec<usize> {
            let popup = Rect::new(x, 50, w, 200);
            let all = 0..elements.len();
            all.filter(|at| shows(popup, &elements, *at)).collect()
        };
        assert_eq!(shown(100, 160), [3]);
        assert_eq!(shown(260, 90), [4]);
        // With a border, and with a shadow on both sides.
        assert_eq!(shown(99, 162), [3]);
        assert_eq!(shown(74, 212), [3]);
        // A tooltip, and a menu that lies over a part of this one or is much
        // wider.
        for (x, w) in [(100, 60), (180, 80), (60, 200), (100, 300)] {
            assert_eq!(shown(x, w), [0; 0], "{x} {w}");
        }
        assert!(!shows(Rect::new(100, 50, 160, 200), &elements, 7));
        assert!(!shows(Rect::default(), &elements, 3));
    }

    #[test]
    fn only_a_window_of_the_list_is_told_as_one() {
        let list = [at(1, 100, 0)];
        assert_eq!(by_place(&list, 50, 50).listed(), Some(1));
        assert_eq!(by_place(&list, 350, 50), Under::Nothing);
        assert_eq!(Under::Nothing.listed(), None);
        assert_eq!(Under::Other(7).listed(), None);
        // For a click at a point a menu is its window.
        assert_eq!((menu_of(3).listed(), menu_of(3).number()), (Some(3), 3));
    }
}
