//! Search ranking: how well an element matches a query, and the order
//! hits are listed in.

use deskhawk_core::Element;

use crate::scene::closes_window;

/// How well an element matches. Lower is better; `None` is no match.
///
/// `needle` and `role` must already be lower case. An empty needle matches
/// every element (of the role, when one is given).
///
/// 0: the name is the text. 1: the name starts with it, or the app's own id
/// is the text. 2: the name contains it, or the value is the text. 3: the
/// value or the app's own id contains it.
pub fn match_rank(e: &Element, needle: &str, role: Option<&str>) -> Option<u8> {
    if let Some(role) = role {
        if e.role != role {
            return None;
        }
    }
    if needle.is_empty() {
        return Some(0);
    }
    let name = e.name.to_lowercase();
    // Some programs fill a name up with spaces.
    let bare = name.trim();
    let aid = e.aid.to_lowercase();
    let value = e.value.as_deref().map(str::to_lowercase);
    let mut best: Option<u8> = None;
    let mut consider = |rank: u8| best = Some(best.map_or(rank, |b| b.min(rank)));
    if name == needle || bare == needle {
        consider(0);
    } else if name.starts_with(needle) || bare.starts_with(needle) {
        consider(1);
    } else if name.contains(needle) {
        consider(2);
    }
    if aid == needle {
        consider(1);
    } else if aid.contains(needle) {
        consider(3);
    }
    if let Some(value) = value {
        if value == needle {
            consider(2);
        } else if value.contains(needle) {
            consider(3);
        }
    }
    best
}

/// Match quality, usable or not, window order, position in the window.
pub type SortKey = (u8, u8, usize, usize);

/// Sort key: match quality first, then controls a person could use right
/// now (on screen and enabled), then front-most window, then document order.
/// A button that closes the whole window comes after every other hit.
pub fn sort_key(rank: u8, e: &Element, window_order: usize, position: usize) -> SortKey {
    let usable = !e.offscreen && e.enabled;
    let rank = if closes_window(e) { u8::MAX } else { rank };
    (rank, if usable { 0 } else { 1 }, window_order, position)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::Rect;

    fn el(role: &str, name: &str, value: Option<&str>, aid: &str) -> Element {
        Element {
            r: "e1".into(),
            role: role.into(),
            name: name.into(),
            value: value.map(str::to_string),
            rect: Rect::new(0, 0, 10, 10),
            depth: 1,
            enabled: true,
            focused: false,
            offscreen: false,
            password: false,
            states: vec![],
            actions: vec![],
            aid: aid.into(),
        }
    }

    #[test]
    fn exact_then_prefix_then_substring() {
        assert_eq!(
            match_rank(&el("button", "Add", None, ""), "add", None),
            Some(0)
        );
        assert_eq!(
            match_rank(&el("button", "Add row", None, ""), "add", None),
            Some(1)
        );
        assert_eq!(
            match_rank(&el("button", "Quick add", None, ""), "add", None),
            Some(2)
        );
        assert_eq!(
            match_rank(&el("button", "Remove", None, ""), "add", None),
            None
        );
    }

    #[test]
    fn a_name_is_found_with_and_without_the_spaces_around_it() {
        let rank = |name: &str, needle: &str| {
            let e = el("menuitem", name, None, "");
            match_rank(&e, needle, None)
        };
        assert_eq!(rank("  Save      ", "save"), Some(0));
        assert_eq!(rank("  Save As...", "save"), Some(1));
        assert_eq!(rank("  Save As...", "  save"), Some(1));
        // What is asked for with a space is there as well: a wait for it to
        // go must not end at once.
        assert_eq!(rank("Total: ", "total: "), Some(0));
        assert_eq!(rank("Total:  EUR ", "total: "), Some(1));
        assert_eq!(rank("The total: ", "total: "), Some(2));
        assert_eq!(rank("Total:", "total: "), None);
    }

    #[test]
    fn value_and_own_id_also_match() {
        assert_eq!(
            match_rank(&el("edit", "Name:", Some("Address"), ""), "add", None),
            Some(3)
        );
        assert_eq!(
            match_rank(&el("edit", "Name:", Some("add"), ""), "add", None),
            Some(2)
        );
        assert_eq!(
            match_rank(&el("button", "", None, "AddButton"), "add", None),
            Some(3)
        );
        assert_eq!(
            match_rank(&el("button", "", None, "add"), "add", None),
            Some(1)
        );
        // The best field wins.
        assert_eq!(
            match_rank(&el("button", "Add", Some("add more"), "x-add"), "add", None),
            Some(0)
        );
    }

    #[test]
    fn role_must_match_exactly_and_empty_text_matches_all_of_a_role() {
        assert_eq!(
            match_rank(&el("button", "Add", None, ""), "add", Some("button")),
            Some(0)
        );
        assert_eq!(
            match_rank(&el("button", "Add", None, ""), "add", Some("edit")),
            None
        );
        assert_eq!(
            match_rank(&el("listitem", "Alpha", None, ""), "", Some("listitem")),
            Some(0)
        );
        assert_eq!(
            match_rank(&el("listitem", "Alpha", None, ""), "", None),
            Some(0)
        );
    }

    #[test]
    fn the_windows_own_close_button_comes_after_every_other_hit() {
        let mut own = el("button", "Close", None, "");
        own.states = vec![crate::scene::CLOSES_WINDOW.into()];
        let mut hidden = el("button", "Close dialog", None, "");
        hidden.offscreen = true;
        assert!(sort_key(1, &hidden, 3, 90) < sort_key(0, &own, 0, 2));
    }

    #[test]
    fn usable_controls_come_first_within_a_match_class() {
        let on = el("button", "Add", None, "");
        let mut off = el("button", "Add", None, "");
        off.enabled = false;
        let mut hidden = el("button", "Add", None, "");
        hidden.offscreen = true;
        let prefix = el("button", "Add row", None, "");
        let mut keys = [
            (sort_key(1, &prefix, 0, 0), "prefix"),
            (sort_key(0, &hidden, 0, 1), "hidden"),
            (sort_key(0, &off, 0, 2), "disabled"),
            (sort_key(0, &on, 1, 9), "usable in a window further back"),
        ];
        keys.sort();
        let order: Vec<&str> = keys.iter().map(|k| k.1).collect();
        assert_eq!(
            order,
            [
                "usable in a window further back",
                "hidden",
                "disabled",
                "prefix"
            ]
        );
    }
}
