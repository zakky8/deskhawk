//! Which of the menus that show belongs to the item that was opened.
//!
//! An open menu can be below its item, elsewhere in the tree of the item's
//! window, or in a window of its own that nothing lists. That depends on
//! what the app is made with, so all three are looked at. A menu that showed
//! before the item was opened is never taken for the item's own, and where
//! two could be it, none is chosen.
//!
//! The rules for the last look before an item is pressed and before Escape
//! are here too. Nothing here asks the system, so these tests run on every
//! one.

use std::collections::HashSet;

use deskhawk_core::closing;
use deskhawk_core::menu::{shown_items, verdict, Menus, Pressed, View};
use deskhawk_core::{Effect, Element, Error, ErrorCode, Result, WindowInfo};
use deskhawk_scene::rank::match_rank;

/// The elements of one window, as they were read last.
pub(crate) struct Tree {
    pub window: u64,
    pub elements: Vec<Element>,
}

/// Where an open menu is: the window that has it, and the ref of the
/// element its items are below.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Spot {
    pub window: u64,
    pub below: String,
}

/// The menus of a tree that show, by their refs: the elements called a menu
/// that have an item on screen.
pub(crate) fn showing(elements: &[Element]) -> Vec<String> {
    let shows = |e: &&Element| e.role == "menu" && shown_items(elements, &e.r).is_some();
    elements.iter().filter(shows).map(|e| e.r.clone()).collect()
}

/// Those that show and did not `before`, without what is inside another of
/// them.
fn came_up(elements: &[Element], before: &HashSet<String>) -> Vec<String> {
    let showing = showing(elements);
    let mut out = Vec::new();
    let mut inside: Option<u16> = None;
    for e in elements {
        if inside.is_some_and(|depth| e.depth <= depth) {
            inside = None;
        }
        if inside.is_none() && !before.contains(&e.r) && showing.contains(&e.r) {
            inside = Some(e.depth);
            out.push(e.r.clone());
        }
    }
    out
}

/// The menu of the item with this ref in the windows a step already knows,
/// that of the item first. `before` holds the menus that showed when the
/// item was opened. Two of these windows can tell of the same menu, so the
/// first that has one is asked for no more than that.
pub(crate) fn in_trees(
    item: &str,
    trees: &[Tree],
    before: &HashSet<String>,
) -> Result<Option<Spot>> {
    let spot = |tree: &Tree, below: &str| Spot {
        window: tree.window,
        below: below.to_string(),
    };
    for tree in trees {
        if shown_items(&tree.elements, item).is_some() {
            return Ok(Some(spot(tree, item)));
        }
    }
    for tree in trees {
        let new = came_up(&tree.elements, before);
        if let Some(found) = the_only(new.iter().map(|r| spot(tree, r)))? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// The menu among the windows that came up since the item was opened. A
/// window with a menu bar of its own is no menu.
pub(crate) fn in_new_windows(trees: &[Tree]) -> Result<Option<Spot>> {
    the_only(trees.iter().filter_map(|tree| {
        let root = tree.elements.first()?;
        if tree.elements.iter().any(|e| e.role == "menubar") {
            return None;
        }
        shown_items(&tree.elements, &root.r)?;
        Some(Spot {
            window: tree.window,
            below: root.r.clone(),
        })
    }))
}

/// Does the item with this ref say, in what was just read, that its menu is
/// open? Then it is, also when nothing of it can be found.
pub(crate) fn says_open(item: &str, trees: &[Tree]) -> bool {
    let mut all = trees.iter().flat_map(|tree| &tree.elements);
    all.any(|e| e.r == item && is(e, "expanded"))
}

fn the_only(mut found: impl Iterator<Item = Spot>) -> Result<Option<Spot>> {
    let first = found.next();
    if found.next().is_some() {
        return Err(Error::refused(
            "more than one menu is open, and which one belongs to the item cannot be told",
        ));
    }
    Ok(first)
}

/// Does an item open a menu of its own? One with the action to expand that
/// is neither open nor closed "does not expand or collapse".
pub(crate) fn expands(item: &Element) -> bool {
    offers(item, "expand") && (is(item, "collapsed") || is(item, "expanded"))
}

/// Is an item in this state, as it was read last?
pub(crate) fn is(item: &Element, state: &str) -> bool {
    item.states.iter().any(|s| s == state)
}

pub(crate) fn offers(item: &Element, action: &str) -> bool {
    item.actions.iter().any(|a| a == action)
}

/// How well an item fits a name, as `find` ranks it. A menu can have the
/// shortcut behind the name, after a tab: "Save\tCtrl+S" fits "save" as well
/// as "Save" does, and better than "Save As...\tCtrl+Shift+S".
pub(crate) fn rank(item: &Element, name: &str) -> Option<u8> {
    let name = name.to_lowercase();
    let bare = item.name.split_once('\t').and_then(|(bare, _)| {
        let item = Element {
            name: bare.to_string(),
            ..item.clone()
        };
        match_rank(&item, &name, None)
    });
    let whole = match_rank(item, &name, None);
    whole.into_iter().chain(bare).min()
}

/// The number of the command behind an item of a classic menu, which UI
/// Automation gives it as its id: "305" as seen on Windows 11, "Item 305" as
/// other versions are known to write it.
pub(crate) fn command(item: &Element) -> Option<u32> {
    let number = item.aid.strip_prefix("Item ").unwrap_or(&item.aid);
    number.parse().ok()
}

/// Is this the text of a classic menu item with this name? The text has a `&`
/// before the letter that is underlined and can have the shortcut behind a
/// tab, and the name can have both or neither.
pub(crate) fn fits_text(name: &str, text: &str) -> bool {
    let bare = |s: &str| {
        let before = s.split('\t').next().unwrap_or_default();
        before.replace('&', "").trim().to_string()
    };
    let name = bare(name);
    !name.is_empty() && name == bare(text)
}

/// Put the check mark that the system keeps for a classic menu on an item.
/// UI Automation tells nothing of such a mark. Of an item without one it
/// cannot be said whether it ever shows one, so nothing is put on that. What
/// UI Automation does tell stays.
fn put_mark(item: &mut Element, marked: Option<bool>) {
    let told = is(item, "checked") || is(item, "unchecked");
    if marked == Some(true) && !told {
        item.states.push("checked".to_string());
    }
}

/// The same for what there is to see after the press. The item went with its
/// menu then, and the system still tells of its mark.
fn put_mark_after(elements: &mut Vec<Element>, item: &Element, marked: Option<bool>) {
    if marked.is_none() {
        return;
    }
    let same = |e: &&mut Element| (&e.r, &e.name) == (&item.r, &item.name);
    if let Some(there) = elements.iter_mut().find(same) {
        return put_mark(there, marked);
    }
    let mut gone = item.clone();
    gone.states.retain(|s| s != "checked");
    put_mark(&mut gone, marked);
    elements.push(gone);
}

/// What came of a press, with the check mark that the system kept for the item
/// right before it (`was`) and keeps for it now (`is`) seen as if the window
/// told of it. Without a certain mark before the press, the one after it tells
/// of no change, so it is left out. See [`verdict`].
pub(crate) fn came_of_it(
    window: &WindowInfo,
    mut pressed: Pressed,
    closed: &View,
    mut after: View,
    (was, is): (Option<bool>, Option<bool>),
    on_screen: impl FnOnce() -> Result<Vec<WindowInfo>>,
) -> (Effect, String) {
    put_mark(&mut pressed.item, was);
    if let Some(elements) = &mut after.elements {
        put_mark_after(elements, &pressed.item, was.and(is));
    }
    verdict(window, &pressed, closed, &after, on_screen)
}

/// The refusal of an item that would close the window or end its program.
/// `shortcuts` is what the app said when it was asked for those of the item.
/// It can be the shortcut alone that tells such an item, so one whose
/// shortcut could not be told is refused as well, whatever the reason was.
pub(crate) fn close_refusal(
    item: &Element,
    shortcuts: Result<String>,
    window: &WindowInfo,
    chord: &str,
) -> Option<String> {
    match shortcuts {
        Ok(shortcuts) => closing::close_refusal(item, &shortcuts, window, chord),
        Err(e) if e.code == ErrorCode::Timeout => Some(closing::cannot_tell(item)),
        Err(e) => Some(closing::cannot_ask(item, &e)),
    }
}

/// What a press came to: whether the app was still busy with it when the
/// engine stopped waiting, and the error with which it answered. Such an
/// error does not say whether the item ran: one that is gone can have gone
/// with its menu. `out` says whether the request went out to the app. An
/// `Err` means that the item was not pressed.
pub(crate) fn after_press(out: bool, done: Result<bool>) -> Result<(bool, Option<String>)> {
    match done {
        // The app may be running the command, a dialog for example.
        Err(e) if out && e.code == ErrorCode::Timeout => Ok((true, None)),
        Err(e) if out && e.code != ErrorCode::Refused => Ok((false, Some(e.message))),
        done => done.map(|busy| (busy, None)),
    }
}

/// Send Escape with `press`, for a menu that no action of its own closes.
/// The key goes to the window that has the keyboard, and `in_front` says
/// whether that is the one with the menu, or the menu.
///
/// The other questions take their time: the app limit lists the windows,
/// and to look at the menu the app is asked. So the window in front comes
/// last. The menu can close by itself while the limit is asked, and then
/// Escape would go to the window itself: there is nothing left to do.
pub(crate) fn escape(
    menus: &dyn Menus,
    opened: &[Element],
    in_front: impl FnOnce() -> bool,
    press: impl FnOnce() -> Result<()>,
) -> Result<()> {
    menus.allowed()?;
    if !menus.shows(opened)? {
        return Ok(());
    }
    menus.clear()?;
    if !in_front() {
        return Err(Error::refused("another window came to the front"));
    }
    press()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use deskhawk_core::Rect;

    /// "e1 menuitem File" at a depth.
    fn el(depth: u16, what: &str) -> Element {
        let mut words = what.splitn(3, ' ');
        let mut word = || words.next().unwrap_or_default().to_string();
        Element {
            r: word(),
            role: word(),
            name: word(),
            value: None,
            rect: Rect::new(0, 0, 100, 20),
            depth,
            enabled: true,
            focused: false,
            offscreen: false,
            password: false,
            states: vec![],
            actions: vec![],
            aid: String::new(),
        }
    }

    fn tree(window: u64, elements: Vec<Element>) -> Tree {
        Tree { window, elements }
    }

    fn at(window: u64, below: &str) -> Option<Spot> {
        Some(Spot {
            window,
            below: below.to_string(),
        })
    }

    fn refs(list: &[&str]) -> HashSet<String> {
        list.iter().map(|r| r.to_string()).collect()
    }

    /// A window with a menu bar and a text.
    fn plain() -> Vec<Element> {
        vec![
            el(0, "e1 window Notes"),
            el(1, "e2 menubar"),
            el(2, "e3 menuitem File"),
            el(2, "e4 menuitem Edit"),
            el(1, "e5 edit Text"),
        ]
    }

    #[test]
    fn a_menu_below_its_item_is_the_items_own() {
        let mut all = plain();
        all.insert(3, el(3, "e6 menu"));
        all.insert(4, el(4, "e7 menuitem Open"));
        // Another menu came up in the same moment: the place decides.
        all.push(el(1, "e8 menu"));
        all.push(el(2, "e9 menuitem Copy"));
        let found = in_trees("e3", &[tree(1, all)], &refs(&[]));
        assert_eq!(found.unwrap(), at(1, "e3"));
    }

    #[test]
    fn a_menu_elsewhere_in_the_window_counts_when_it_was_not_there_before() {
        let mut all = plain();
        assert_eq!(showing(&all), Vec::<String>::new());
        all.push(el(1, "e6 menu"));
        all.push(el(2, "e7 menuitem Copy"));
        let before: HashSet<String> = showing(&all).into_iter().collect();
        assert_eq!(before, refs(&["e6"]));
        let found = in_trees("e3", &[tree(1, all)], &before);
        assert_eq!(found.unwrap(), None);

        let mut all = plain();
        all.push(el(1, "e6 menu"));
        all.push(el(2, "e7 menuitem Copy"));
        all.push(el(1, "e8 menu File"));
        all.push(el(2, "e9 menuitem Open"));
        let found = in_trees("e3", &[tree(1, all)], &before);
        assert_eq!(found.unwrap(), at(1, "e8"));
    }

    #[test]
    fn a_menu_whose_items_are_off_screen_is_not_open() {
        let mut all = plain();
        all.push(el(1, "e6 menu File"));
        all.push(Element {
            offscreen: true,
            ..el(2, "e7 menuitem Open")
        });
        let found = in_trees("e3", &[tree(1, all)], &refs(&[]));
        assert_eq!(found.unwrap(), None);
    }

    #[test]
    fn of_two_menus_that_came_up_none_is_chosen() {
        let mut all = plain();
        all.push(el(1, "e6 menu"));
        all.push(el(2, "e7 menuitem Copy"));
        all.push(el(1, "e8 menu"));
        all.push(el(2, "e9 menuitem Open"));
        let two = in_trees("e3", &[tree(1, all)], &refs(&[]));
        assert_eq!(two.unwrap_err().code, ErrorCode::Refused);

        let popup = |window, r: &str| {
            tree(
                window,
                vec![
                    el(0, &format!("{r}0 menu")),
                    el(1, &format!("{r}1 menuitem Open")),
                ],
            )
        };
        let two = in_new_windows(&[popup(7, "e7"), popup(8, "e8")]);
        assert_eq!(two.unwrap_err().code, ErrorCode::Refused);
    }

    #[test]
    fn a_menu_that_two_windows_tell_of_is_found_once() {
        // The item is in a menu with a window of its own (7). The menu it
        // opened is told of there, inside the first, and in the main window
        // (1), beside the first.
        let mut popup = vec![
            el(0, "e10 menu File"),
            el(1, "e11 menuitem Recent"),
            el(1, "e12 menu Recent"),
            el(2, "e13 menuitem First"),
        ];
        let mut main = plain();
        main.push(el(1, "e14 menu File"));
        main.push(el(2, "e15 menuitem Recent"));
        main.push(el(1, "e16 menu Recent"));
        main.push(el(2, "e17 menuitem First"));
        let before = refs(&["e10", "e14"]);
        let both = [tree(7, popup.clone()), tree(1, main.clone())];
        assert_eq!(in_trees("e11", &both, &before).unwrap(), at(7, "e12"));
        // Only the main window tells of it.
        popup.truncate(2);
        let one = [tree(7, popup), tree(1, main)];
        assert_eq!(in_trees("e11", &one, &before).unwrap(), at(1, "e16"));
    }

    #[test]
    fn a_menu_inside_another_that_came_up_is_part_of_it() {
        let mut all = plain();
        all.push(el(1, "e6 menu"));
        all.push(el(2, "e7 menu"));
        all.push(el(3, "e8 menuitem Open"));
        assert_eq!(showing(&all), ["e6", "e7"]);
        let found = in_trees("e3", &[tree(1, all)], &refs(&[]));
        assert_eq!(found.unwrap(), at(1, "e6"));
    }

    #[test]
    fn a_menu_can_have_a_window_of_its_own() {
        let menu = tree(
            7,
            vec![
                el(0, "e10 pane"),
                el(1, "e11 menuitem Open"),
                el(1, "e12 menuitem Quit"),
            ],
        );
        let tip = tree(8, vec![el(0, "e20 pane"), el(1, "e21 text Opens a file")]);
        // A second window of the app has menu items too, those of its bar.
        let window = tree(9, plain());
        let empty = tree(10, vec![]);
        let found = in_new_windows(&[tip, window, menu, empty]);
        assert_eq!(found.unwrap(), at(7, "e10"));
        assert_eq!(in_new_windows(&[]).unwrap(), None);
    }

    #[test]
    fn an_item_that_says_its_menu_is_open_is_believed() {
        let mut all = plain();
        assert!(!says_open("e3", &[tree(1, all.clone())]));
        all[2].states.push("expanded".to_string());
        assert!(says_open("e3", &[tree(2, vec![]), tree(1, all.clone())]));
        // Not when another item says so, and not without a new look.
        assert!(!says_open("e4", &[tree(1, all)]));
        assert!(!says_open("e3", &[]));
    }

    #[test]
    fn an_item_that_neither_opens_nor_closes_has_no_menu() {
        let item = |states: &[&str], actions: &[&str]| Element {
            states: states.iter().map(|s| s.to_string()).collect(),
            actions: actions.iter().map(|s| s.to_string()).collect(),
            ..el(2, "e3 menuitem File")
        };
        assert!(expands(&item(&["collapsed"], &["expand"])));
        assert!(expands(&item(&["expanded"], &["invoke", "expand"])));
        assert!(!expands(&item(&[], &["invoke", "expand"])));
        assert!(!expands(&item(&["checked"], &["toggle"])));
    }

    fn window() -> WindowInfo {
        WindowInfo {
            id: 1,
            title: "Notes".into(),
            app: "notes".into(),
            pid: 7,
            rect: Rect::new(0, 0, 800, 600),
            focused: true,
            minimized: false,
            accessible: true,
        }
    }

    #[test]
    fn an_item_whose_shortcut_is_not_told_is_refused() {
        // Its name is none of those that are known, and it has Ctrl+Q.
        let item = el(2, "e7 menuitem Leave");
        let refusal = |told| close_refusal(&item, told, &window(), "alt+f4");
        assert_eq!(refusal(Ok(String::new())), None);
        assert_eq!(refusal(Ok("Ctrl+L".to_string())), None);
        assert!(refusal(Ok("Ctrl+Q".to_string())).is_some());
        let late = refusal(Err(Error::timeout("shortcut: the app did not answer")));
        assert!(late.unwrap().contains("did not say which shortcut e7 has"));
        for code in [
            ErrorCode::StaleRef,
            ErrorCode::NoAccess,
            ErrorCode::Os,
            ErrorCode::Refused,
            ErrorCode::NotFound,
        ] {
            let text = refusal(Err(Error::new(code, "shortcut: it went wrong")));
            let text = text.unwrap_or_else(|| panic!("{code:?} counts as no shortcut"));
            assert!(text.contains("could not be told"), "{text}");
            assert!(text.contains("it went wrong"), "{text}");
        }
    }

    #[test]
    fn the_mark_that_the_system_keeps_is_seen_after_the_menu_closed() {
        let item = Element {
            aid: "305".into(),
            ..el(3, "e7 menuitem Status bar")
        };
        assert_eq!(command(&item), Some(305));
        let older = Element {
            aid: "Item 305".into(),
            ..item.clone()
        };
        assert_eq!(command(&older), Some(305));
        assert_eq!(command(&el(3, "e7 menuitem 305")), None);

        let view = |elements: Vec<Element>| View {
            elements: Some(elements),
            partial: false,
            windows: Some(vec![window()]),
        };
        let press_of = |item: &Element, was: Option<bool>, is: Option<bool>| {
            let pressed = Pressed {
                item: item.clone(),
                asked: "Status bar".into(),
                before: view(plain()),
                still_running: false,
                error: None,
                left_open: "",
            };
            let seen = || Ok(vec![window()]);
            let (closed, after) = (view(plain()), view(plain()));
            came_of_it(&window(), pressed, &closed, after, (was, is), seen)
        };
        let press = |was, is| press_of(&item, was, is);
        let (effect, said) = press(Some(false), Some(true));
        assert_eq!(
            (effect, said.as_str()),
            (Effect::Confirmed, "the item is checked now")
        );
        let (effect, said) = press(Some(true), Some(false));
        assert_eq!(
            (effect, said.as_str()),
            (Effect::Confirmed, "the item is no longer checked")
        );
        // It has the mark it had: the program may set it later.
        assert_eq!(press(Some(true), Some(true)).0, Effect::Unverified);
        // Without a mark before and after it may be one that never has any.
        assert_eq!(press(Some(false), Some(false)).0, Effect::NoChange);
        // What it had before is not certain, so it may be the mark it had.
        let (effect, said) = press(None, Some(true));
        assert_eq!(effect, Effect::NoChange, "{said}");
        // Not a classic menu: the system keeps nothing.
        assert_eq!(press(None, None).0, Effect::NoChange);
        // UI Automation told of a mark, and the item went with its menu: of
        // the mark now nobody tells.
        let told = Element {
            states: vec!["checked".into()],
            ..item.clone()
        };
        let (effect, said) = press_of(&told, None, None);
        assert_eq!(effect, Effect::Unverified, "{said}");
    }

    #[test]
    fn the_text_of_a_menu_fits_the_name_without_its_letter_and_shortcut() {
        for (name, text) in [
            ("Save", "&Save\tCtrl+S"),
            ("Save\tCtrl+S", "&Save\tCtrl+S"),
            ("Save", "Save"),
            ("Find & Replace", "&Find && Replace"),
        ] {
            assert!(fits_text(name, text), "{name} {text}");
        }
        for (name, text) in [
            ("Save", "Save &As..."),
            ("Save", "&Close"),
            ("Save", ""),
            ("", ""),
            ("&", "&"),
        ] {
            assert!(!fits_text(name, text), "{name} {text}");
        }
    }

    #[test]
    fn a_mark_that_ui_automation_tells_stays() {
        let mut item = el(3, "e7 menuitem Status bar");
        item.states.push("unchecked".into());
        put_mark(&mut item, Some(true));
        assert_eq!(item.states, ["unchecked"]);
        let mut all = vec![item.clone()];
        put_mark_after(&mut all, &item, Some(true));
        assert_eq!((all.len(), &all[0].states), (1, &item.states));
    }

    #[test]
    fn only_an_app_that_gives_no_answer_counts_as_busy() {
        let after = |out, done: Result<bool>| after_press(out, done).map_err(|e| e.code);
        assert_eq!(after(true, Ok(false)), Ok((false, None)));
        assert_eq!(after(true, Ok(true)), Ok((true, None)));
        assert_eq!(after(true, Err(Error::timeout("late"))), Ok((true, None)));
        for code in [ErrorCode::StaleRef, ErrorCode::NoAccess, ErrorCode::Os] {
            let error = || Error::new(code, "invoke: it went wrong");
            let told = Some("invoke: it went wrong".to_string());
            assert_eq!(after(true, Err(error())), Ok((false, told)), "{code:?}");
            assert_eq!(after(false, Err(error())), Err(code));
        }
        // An app that says no has not done it.
        for out in [true, false] {
            let no = after(out, Err(Error::refused("it is disabled")));
            assert_eq!(no, Err(ErrorCode::Refused));
        }
        assert_eq!(
            after(false, Err(Error::timeout("late"))),
            Err(ErrorCode::Timeout)
        );
    }

    /// The open menu of a window, right before Escape goes to it. What is
    /// asked is noted down, and while one of the questions is answered
    /// something can happen.
    struct LastLook {
        asked: RefCell<Vec<&'static str>>,
        /// During which question, and what.
        meanwhile: (&'static str, &'static str),
        open: Cell<bool>,
        in_front: Cell<bool>,
        free: Cell<bool>,
        inside: Cell<bool>,
    }

    impl LastLook {
        fn new(during: &'static str, what: &'static str) -> Self {
            LastLook {
                asked: RefCell::new(Vec::new()),
                meanwhile: (during, what),
                open: Cell::new(true),
                in_front: Cell::new(true),
                free: Cell::new(true),
                inside: Cell::new(true),
            }
        }

        fn ask(&self, question: &'static str, answer: &Cell<bool>) -> bool {
            self.asked.borrow_mut().push(question);
            if self.meanwhile.0 == question {
                match self.meanwhile.1 {
                    "the menu closes" => self.open.set(false),
                    "a dialog opens" => self.in_front.set(false),
                    "the person comes back" => self.free.set(false),
                    "the limit changes" => self.inside.set(false),
                    _ => {}
                }
            }
            answer.get()
        }

        /// Was the key sent? And what came of it.
        fn escape(&self) -> (bool, Result<()>) {
            let sent = Cell::new(false);
            let done = escape(
                self,
                &[el(2, "e3 menuitem File")],
                || self.ask("front", &self.in_front),
                || {
                    sent.set(true);
                    Ok(())
                },
            );
            (sent.get(), done)
        }
    }

    impl Menus for LastLook {
        fn shows(&self, _: &[Element]) -> Result<bool> {
            Ok(self.ask("open", &self.open))
        }
        fn allowed(&self) -> Result<()> {
            let outside = || Error::new(ErrorCode::OutOfScope, "outside");
            self.ask("limit", &self.inside)
                .then_some(())
                .ok_or_else(outside)
        }
        fn clear(&self) -> Result<()> {
            let paused = || Error::new(ErrorCode::Paused, "the person is there");
            self.ask("person", &self.free)
                .then_some(())
                .ok_or_else(paused)
        }
        fn items(&self, _: &[Element]) -> Result<Option<Vec<Element>>> {
            unreachable!()
        }
        fn rank(&self, _: &Element, _: &str) -> Option<u8> {
            unreachable!()
        }
        fn opens_menu(&self, _: &Element) -> Result<bool> {
            unreachable!()
        }
        fn close_refusal(&self, _: &Element) -> Option<String> {
            unreachable!()
        }
        fn may_press(&self, _: &Element) -> Result<()> {
            unreachable!()
        }
        fn look(&self) -> View {
            unreachable!()
        }
        fn open(&self, _: &Element) -> Result<()> {
            unreachable!()
        }
        fn press(&self, _: &Element) -> Result<bool> {
            unreachable!()
        }
        fn close(&self, _: &[Element], _: bool) -> Result<()> {
            unreachable!()
        }
        fn elapsed(&self) -> Duration {
            unreachable!()
        }
        fn pause(&self, _: Duration) {
            unreachable!()
        }
    }

    #[test]
    fn escape_goes_out_only_when_the_last_look_finds_the_window_in_front() {
        let quiet = LastLook::new("", "");
        let (sent, done) = quiet.escape();
        assert!(sent && done.is_ok());
        assert_eq!(quiet.asked.take(), ["limit", "open", "person", "front"]);

        // Each question takes its time. What happens meanwhile is seen.
        for during in ["limit", "open", "person"] {
            let (sent, done) = LastLook::new(during, "a dialog opens").escape();
            assert!(!sent, "during {during}");
            assert_eq!(done.unwrap_err().code, ErrorCode::Refused);
        }
        for during in ["limit", "open"] {
            let (sent, done) = LastLook::new(during, "the person comes back").escape();
            assert!(!sent, "during {during}");
            assert_eq!(done.unwrap_err().code, ErrorCode::Paused);
        }
        let (sent, done) = LastLook::new("limit", "the limit changes").escape();
        assert!(!sent);
        assert_eq!(done.unwrap_err().code, ErrorCode::OutOfScope);
    }

    #[test]
    fn no_escape_goes_to_a_window_whose_menu_closed_by_itself() {
        // That is what was wanted, so it is no error.
        let (sent, done) = LastLook::new("limit", "the menu closes").escape();
        assert!(!sent);
        assert!(done.is_ok());
    }

    #[test]
    fn a_shortcut_behind_the_name_does_not_make_two_names_equal() {
        let save = el(1, "e1 menuitem Save\tCtrl+S");
        let save_as = el(1, "e2 menuitem Save As...\tCtrl+Shift+S");
        assert_eq!(rank(&save, "Save"), Some(0));
        assert_eq!(rank(&save_as, "Save"), Some(1));
        assert_eq!(rank(&save_as, "save as..."), Some(0));
        // What `find` finds is still found, and fits as well as there.
        assert_eq!(rank(&save, "Ctrl+S"), Some(2));
        assert_eq!(rank(&save, "Save\tCtrl+S"), Some(0));
        assert_eq!(rank(&save, "Print"), None);
        assert_eq!(rank(&el(1, "e3 menuitem Print"), "print"), Some(0));
    }
}
