//! `menu`: open a path of a window's menu bar level by level and press its
//! last item, with nothing but the actions the items themselves offer.
//!
//! [`walk`] holds the rules, the same on every system: what counts as a
//! match, what is never pressed, how long it may take, and that a menu this
//! step opened is closed again when the path cannot be followed to its end.
//! What differs is behind [`Menus`]: how the items of an open menu are read
//! and how one is opened, pressed and closed.
//!
//! Only items of menus are looked at and named in replies. The value of any
//! element, and so the text of a password field, plays no part here.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::closing::same_name;
use crate::place::{last_window_note, Went};
use crate::{Effect, Element, Error, ErrorCode, Result, WindowInfo};

/// Most levels of a menu path, the item in the menu bar included.
pub const MAX_LEVELS: usize = 5;
/// The last item is pressed this long after the step began, or not at all.
pub const TIME: Duration = Duration::from_millis(5000);

/// How often a menu is read while it is being opened or closed.
const POLL: Duration = Duration::from_millis(30);
/// A menu can show before all of its items do: a name that is not there is
/// looked for this much longer.
const LATE: Duration = Duration::from_millis(400);
/// How long the menus get to close again.
const CLOSING: Duration = Duration::from_millis(1000);
/// A program that missed an answer is not asked anything for about three
/// seconds. For this long it is looked at whether its menus are closed.
const ANSWERS: Duration = Duration::from_millis(3500);
/// A menu that was asked to close, or whose item was pressed, gets this
/// long to go before it is asked (again).
const ASK_AGAIN: Duration = Duration::from_millis(250);
/// Longest name shown in a reply, and most characters of a list of names.
const NAME_CHARS: usize = 60;
const LIST_CHARS: usize = 600;

/// What following a menu path needs from one system, for one window.
pub trait Menus {
    /// The items of the menu bar when `opened` is empty, else those of the
    /// menu that the last item of `opened` opened. `None` while no such
    /// menu shows, and an empty list when it is open and nothing in it can
    /// be seen. For each item it is asked once before that item is opened:
    /// a menu that shows then was open already.
    fn items(&self, opened: &[Element]) -> Result<Option<Vec<Element>>>;

    /// Does the menu that the last item of `opened` opened show? For a
    /// system that can tell so without reading what is in it.
    fn shows(&self, opened: &[Element]) -> Result<bool> {
        Ok(self.items(opened)?.is_some())
    }

    /// How well this item fits the name: the rank `find` gives it, 0 being
    /// the best, or `None` when `find` would not name it.
    fn rank(&self, item: &Element, name: &str) -> Option<u8>;

    /// Does the system say that this item opens a menu of its own?
    fn opens_menu(&self, item: &Element) -> Result<bool>;

    /// Would this item close the window, or the program with it? Then the
    /// text of the refusal, which says how to do that on purpose.
    fn close_refusal(&self, item: &Element) -> Option<String>;

    /// May this item be pressed (see [`crate::Bounds::item`])? Asked before
    /// [`Self::about_to_press`], about the item as it was found. One that is
    /// called something else by the time of the press is not pressed.
    fn may_press(&self, item: &Element) -> Result<()>;

    /// This item is about to be pressed: for a system that shows the person
    /// where a step acts. It may take a moment, in which the menu can change,
    /// so it comes before the last look and before the item is read for the
    /// last time. `true` when it took such a moment: then
    /// [`Self::close_refusal`] is asked once more as well.
    fn about_to_press(&self, _item: &Element) -> bool {
        false
    }

    /// What there is to see now, with the menus as they are. Asked just
    /// before the last item is read for the last time and pressed.
    fn look(&self) -> View;

    /// The last look before an action: an error when the engine is stopped
    /// or the person is using the mouse or keyboard.
    fn clear(&self) -> Result<()>;

    /// What the app limit says about the window now (see
    /// [`crate::Bounds::window`]). It can take a while to tell, so it is
    /// asked before [`Self::clear`] each time.
    fn allowed(&self) -> Result<()>;

    /// Ask the item to open its menu. Whether it did is read afterwards. An
    /// `Err` means that nothing was asked of the program.
    fn open(&self, item: &Element) -> Result<()>;

    /// Press the item. `true` when the program was still busy with it when
    /// the engine stopped waiting for its answer. An `Err` means that it
    /// was not pressed.
    fn press(&self, item: &Element) -> Result<bool>;

    /// The error with which the program answered that press, if it did. The
    /// request had gone out by then, so what came of it is not known. For a
    /// system that can tell so.
    fn press_error(&self) -> Option<String> {
        None
    }

    /// Close the menu that the last item of `opened` opened, which was just
    /// seen open. `again` is set when it was asked to close before.
    fn close(&self, opened: &[Element], again: bool) -> Result<()>;

    /// How long ago the step began.
    fn elapsed(&self) -> Duration;

    fn pause(&self, time: Duration);
}

/// The item a walk pressed.
#[derive(Clone, Debug)]
pub struct Pressed {
    /// As it was just before.
    pub item: Element,
    /// The name it was asked for by.
    pub asked: String,
    /// What there was to see just before, its menu being open.
    pub before: View,
    pub still_running: bool,
    /// See [`Menus::press_error`].
    pub error: Option<String>,
    /// Words for the reply when a menu is open still, or may be, else empty.
    pub left_open: &'static str,
}

/// Why a walk pressed nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unpressed {
    pub effect: Effect,
    pub code: ErrorCode,
    pub detail: String,
}

impl Unpressed {
    fn refused(code: ErrorCode, detail: String) -> Self {
        Self {
            effect: Effect::Refused,
            code,
            detail,
        }
    }

    fn failed(code: ErrorCode, detail: String) -> Self {
        Self {
            effect: Effect::Failed,
            code,
            detail,
        }
    }
}

impl From<Error> for Unpressed {
    fn from(e: Error) -> Self {
        match e.code {
            ErrorCode::Refused
            | ErrorCode::Invalid
            | ErrorCode::NoAccess
            | ErrorCode::OutOfScope
            | ErrorCode::Stopped
            | ErrorCode::Paused
            | ErrorCode::Unsupported => Self::refused(e.code, e.message),
            _ => Self::failed(e.code, e.message),
        }
    }
}

/// Refuse a path that names nothing or goes too deep.
pub fn check_path(path: &[String]) -> Result<()> {
    if path.is_empty() || path.len() > MAX_LEVELS {
        return Err(Error::invalid(format!(
            "a menu path has 1 to {MAX_LEVELS} names, this one has {}",
            path.len()
        )));
    }
    if path.iter().any(|name| name.trim().is_empty()) {
        return Err(Error::invalid("a name in a menu path is empty"));
    }
    Ok(())
}

/// The step as it is logged: `window` and the names of `path` as they are
/// shown there.
pub fn echo(window: &str, path: &[String], clip: impl Fn(&str) -> String) -> String {
    let names: Vec<String> = path.iter().map(|name| clip(name)).collect();
    format!("menu {window} {}", names.join(" > "))
}

// ---------------------------------------------------------------- the walk

/// Follow the path and press its last item.
///
/// Nothing is pressed that is disabled, that would close the window, or
/// that lies in the middle of the path and opens no menu. What this step
/// opened and what does not close by itself is closed again, whether the
/// path could be followed to its end or not, unless the engine was stopped
/// or the person started to use the PC: then nothing more is done, and the
/// reply says that it is left as it is.
pub fn walk(menus: &dyn Menus, path: &[String]) -> std::result::Result<Pressed, Unpressed> {
    check_path(path)?;
    let mut way = Way::default();
    match follow(menus, path, &mut way) {
        Ok(mut pressed) => {
            pressed.left_open = way.after_press(menus);
            Ok(pressed)
        }
        Err(mut why) => {
            why.detail.push_str(way.give_up(menus));
            Err(why)
        }
    }
}

fn follow(
    menus: &dyn Menus,
    path: &[String],
    way: &mut Way,
) -> std::result::Result<Pressed, Unpressed> {
    for (level, name) in path.iter().enumerate() {
        let last = level + 1 == path.len();
        let item = pick_enabled(menus, &way.opened, name, None)?;
        in_time(menus.elapsed())?;
        let opens = answer(menus, || menus.opens_menu(&item))?;
        if last && !opens {
            return press(menus, &way.opened, name, &item);
        }
        if !opens {
            return Err(Unpressed::failed(
                ErrorCode::NotFound,
                format!(
                    "{} opens no menu, so {} cannot be in it; it was not pressed",
                    shown(&item.name),
                    shown(&path[level + 1])
                ),
            ));
        }
        way.opened.push(item);
        if let Err(why) = way.open_last(menus) {
            way.opened.pop();
            return Err(why);
        }
    }
    // The path ends on an item that has a menu of its own: say what is in it.
    let items = wait_for_items(menus, &way.opened)?;
    Err(Unpressed::refused(
        ErrorCode::Invalid,
        format!(
            "{} opens a menu; name one of its items as well: {}",
            place(&way.opened),
            list(&items)
        ),
    ))
}

/// Press the item that was found for the last name of the path, if it is
/// one to press.
fn press(
    menus: &dyn Menus,
    opened: &[Element],
    name: &str,
    found: &Element,
) -> std::result::Result<Pressed, Unpressed> {
    let refusal = || match menus.close_refusal(found) {
        Some(note) => Err(Unpressed::refused(ErrorCode::Refused, note)),
        None => Ok(()),
    };
    refusal()?;
    menus.may_press(found)?;
    // Asked again after a wait: the shortcut can change while the name stays.
    if menus.about_to_press(found) {
        refusal()?;
    }
    let before = menus.look();
    // Both can take their time, and a program can change a menu that is
    // open: what is pressed is what was just read.
    let item = pick_enabled(menus, opened, name, Some(found))?;
    // By its id too an item can be one that closes the window, and that was
    // asked about the item as it was found.
    if !is_same(&item, found) || item.aid != found.aid {
        return Err(Unpressed::failed(
            ErrorCode::StaleRef,
            format!(
                "{} changed while it was being read, so nothing was pressed; try again",
                place(opened)
            ),
        ));
    }
    act_now(menus)?;
    let still_running = menus.press(&item).map_err(|e| {
        let mut why = Unpressed::from(e);
        if why.effect == Effect::Failed {
            why.detail.push_str("; it was not pressed");
        }
        why
    })?;
    Ok(Pressed {
        item,
        asked: name.to_string(),
        before,
        still_running,
        error: menus.press_error(),
        left_open: "",
    })
}

/// The items on the way that open a menu each, from the menu bar down.
#[derive(Default)]
struct Way {
    opened: Vec<Element>,
    /// So many of them, counted from the first, had their menu open before
    /// this step. Those are not this step's to close.
    found_open: usize,
}

impl Way {
    /// Open the menu of the last item, unless it is open. An `Err` means
    /// that nothing was asked of the program for it.
    fn open_last(&mut self, menus: &dyn Menus) -> std::result::Result<(), Unpressed> {
        // One that was not seen closed is not this step's to open, and not
        // to close either.
        if answer(menus, || menus.items(&self.opened))?.is_some() {
            if self.found_open + 1 == self.opened.len() {
                self.found_open += 1;
            }
            return Ok(());
        }
        act_now(menus)?;
        if let Some(item) = self.opened.last() {
            menus.open(item)?;
        }
        Ok(())
    }

    /// See to the menus once an item was pressed. Most programs close them
    /// then. One made with Qt does not when the item is pressed through its
    /// action, and an open menu holds the mouse and the keyboard. Returns
    /// the words for the reply when one is open still.
    fn after_press(&self, menus: &dyn Menus) -> &'static str {
        const UNKNOWN: &str = "whether its menu closed cannot be told";
        if self.opened.is_empty() {
            return "";
        }
        let outermost = &self.opened[..1];
        let end = menus.elapsed() + ANSWERS;
        match goes_by_itself(menus, outermost, end) {
            Some(true) => return "",
            Some(false) => {}
            None => return UNKNOWN,
        }
        match self.close_again(menus, end) {
            Leftover::Left => "its menu is left open",
            Leftover::Stuck => "its menu could not be closed",
            Leftover::Unknown => UNKNOWN,
            Leftover::Nothing | Leftover::Closed => {
                match (self.found_open > 0).then(|| shows(menus, outermost)) {
                    Some(Some(true)) => "the menu that was open before is open still",
                    Some(None) => UNKNOWN,
                    Some(Some(false)) | None => "",
                }
            }
        }
    }

    /// Close what was opened when nothing was pressed. Returns the words
    /// for the reply.
    fn give_up(&self, menus: &dyn Menus) -> &'static str {
        match self.close_again(menus, menus.elapsed() + ANSWERS) {
            Leftover::Nothing => "",
            Leftover::Closed => "; what was opened is closed again",
            Leftover::Left => "; what was opened is left as it is",
            Leftover::Stuck => "; what was opened could not be closed again",
            Leftover::Unknown => "; whether what was opened is closed again cannot be told",
        }
    }

    /// Close what this step opened, the innermost menu first, and look that
    /// it is gone. Once the time for it is over only the outermost menu is
    /// looked at, which takes the others with it: that one is asked to close
    /// at least once, however long the program takes to answer.
    ///
    /// Only a menu that was just seen open is asked to close. On a guess it
    /// could be Escape, and that key would go to whatever has the keyboard.
    /// `end` is when a program that does not answer is given up.
    fn close_again(&self, menus: &dyn Menus, end: Duration) -> Leftover {
        let closing = menus.elapsed() + CLOSING;
        let outermost = self.found_open + 1;
        let mut had_opened = false;
        for depth in (outermost..=self.opened.len()).rev() {
            let path = &self.opened[..depth];
            let mut asked: Option<Duration> = None;
            while depth == outermost || menus.elapsed() < closing {
                // One that was asked to open can still do so after this look.
                if menus.clear().is_err() {
                    return Leftover::Left;
                }
                let open = shows(menus, path);
                let now = menus.elapsed();
                match open {
                    Some(false) => break,
                    None if now >= end => return Leftover::Unknown,
                    None => {}
                    Some(true) => {
                        had_opened = true;
                        let waited = asked.is_some_and(|at| now.saturating_sub(at) >= ASK_AGAIN);
                        if now >= closing && waited {
                            if depth == outermost {
                                return Leftover::Stuck;
                            }
                            break;
                        }
                        if asked.is_none() || waited {
                            // The look took its time, and this is an action
                            // like any other.
                            if menus.allowed().is_err() || menus.clear().is_err() {
                                return Leftover::Left;
                            }
                            // Whether it closed is read, not taken from the
                            // answer, which can take its time as well.
                            let _ = menus.close(path, asked.is_some());
                            asked = Some(menus.elapsed());
                        }
                    }
                }
                menus.pause(POLL);
            }
        }
        if had_opened {
            Leftover::Closed
        } else {
            Leftover::Nothing
        }
    }
}

/// What became of the menus a step opened.
enum Leftover {
    /// None of them showed.
    Nothing,
    Closed,
    /// Closing them was not this step's to do any more.
    Left,
    /// They did not close.
    Stuck,
    /// The program did not answer.
    Unknown,
}

/// Does the menu that the last of these items opened show? `None` when the
/// program does not answer. An item that is gone went with the menu it was
/// in, and its own menu with it. So does all of it with the window.
fn shows(menus: &dyn Menus, opened: &[Element]) -> Option<bool> {
    match menus.shows(opened) {
        Ok(shows) => Some(shows),
        Err(e) if matches!(e.code, ErrorCode::StaleRef | ErrorCode::NotFound) => Some(false),
        Err(_) => None,
    }
}

/// Does the menu close by itself after one of its items was pressed? `None`
/// when the program does not say so before `end`: it can be busy with what
/// the item does. One that is seen open gets some time to go from then on.
fn goes_by_itself(menus: &dyn Menus, opened: &[Element], end: Duration) -> Option<bool> {
    let mut open_since: Option<Duration> = None;
    loop {
        let open = shows(menus, opened);
        let now = menus.elapsed();
        match open {
            Some(false) => return Some(true),
            Some(true) => {
                let since = *open_since.get_or_insert(now);
                if now.saturating_sub(since) >= ASK_AGAIN || now >= end {
                    return Some(false);
                }
            }
            None if now >= end || menus.clear().is_err() => return None,
            None => open_since = None,
        }
        menus.pause(POLL);
    }
}

/// Right before an action: not in a window outside the app limit, not when
/// stopped, not while the person uses the PC, and not when the step's time
/// is up.
fn act_now(menus: &dyn Menus) -> std::result::Result<(), Unpressed> {
    menus.allowed()?;
    menus.clear()?;
    Ok(in_time(menus.elapsed())?)
}

/// An error once this step has run for too long to open or press anything.
/// Public for a system that asks the program something before it acts, and
/// looks once more after that.
pub fn in_time(elapsed: Duration) -> Result<()> {
    if elapsed >= TIME {
        return Err(too_slow("the menus took too long"));
    }
    Ok(())
}

fn too_slow(what: &str) -> Error {
    Error::timeout(format!(
        "{what}: a menu step has {} seconds in all",
        TIME.as_secs()
    ))
}

fn no_answer() -> Unpressed {
    too_slow("the program did not answer in time").into()
}

/// Ask the program until it answers, for as long as the step has time. That
/// it was busy says nothing about what it would have said.
fn answer<T>(menus: &dyn Menus, ask: impl Fn() -> Result<T>) -> std::result::Result<T, Unpressed> {
    loop {
        match ask() {
            Err(e) if e.code == ErrorCode::Timeout => {}
            done => return Ok(done?),
        }
        menus.clear()?;
        if menus.elapsed() >= TIME {
            return Err(no_answer());
        }
        menus.pause(POLL);
    }
}

/// The items of the menu that was opened last, once it shows.
fn wait_for_items(
    menus: &dyn Menus,
    opened: &[Element],
) -> std::result::Result<Vec<Element>, Unpressed> {
    // Since when the program answers and shows no such menu.
    let mut none_since: Option<Duration> = None;
    loop {
        let found = menus.items(opened);
        let now = menus.elapsed();
        match found {
            Ok(Some(items)) if !items.is_empty() => return Ok(items),
            Ok(_) => {
                let since = *none_since.get_or_insert(now);
                // The menu bar is there or it is not: nothing was asked to
                // open it.
                if opened.is_empty() && now.saturating_sub(since) >= LATE {
                    let none = if menus.look().partial {
                        "no menu bar was found, and not all of the window could be read"
                    } else {
                        "the window shows no menu bar"
                    };
                    return Err(Unpressed::failed(ErrorCode::NotFound, none.to_string()));
                }
            }
            // A program that is busy, for example with opening the menu, can
            // miss a read. That says nothing about what it shows.
            Err(e) if e.code == ErrorCode::Timeout => none_since = None,
            Err(e) => return Err(e.into()),
        }
        menus.clear()?;
        if now >= TIME {
            if opened.is_empty() {
                return Err(no_answer());
            }
            // Whatever the last look said, or did not: it was asked to open.
            return Err(too_slow(&format!(
                "no menu of {} could be seen, so it may be open now or open later",
                place(opened)
            ))
            .into());
        }
        menus.pause(POLL);
    }
}

/// Is it the same item, called as it was? The ref alone does not say so: some
/// programs use the number of an item that is gone for the next one.
fn is_same(item: &Element, known: &Element) -> bool {
    (&item.r, &item.name) == (&known.r, &known.name)
}

/// The item as it is among these elements.
fn same<'a>(elements: &'a [Element], item: &Element) -> Option<&'a Element> {
    elements.iter().find(|e| is_same(e, item))
}

/// The one item of the menu that was opened last that fits the name best.
/// One that is missing or disabled is looked for a little longer, and so is
/// a better one when none has this very name. `known` is the item that was
/// found so before.
fn pick(
    menus: &dyn Menus,
    opened: &[Element],
    name: &str,
    known: Option<&Element>,
) -> std::result::Result<Element, Unpressed> {
    let mut begun = None;
    loop {
        let items = wait_for_items(menus, opened)?;
        let ranks: Vec<Option<u8>> = items.iter().map(|item| menus.rank(item, name)).collect();
        let best = ranks.iter().flatten().min();
        let fitting: Vec<&Element> = items
            .iter()
            .zip(&ranks)
            .filter(|(_, rank)| best.is_some() && rank.as_ref() == best)
            .map(|(item, _)| item)
            .collect();
        let now = menus.elapsed();
        let late = now.saturating_sub(*begun.get_or_insert(now)) >= LATE || now >= TIME;
        let meant = |item: &Element| {
            let named = best == Some(&0) || same_name(&item.name, name);
            named || known.is_some_and(|known| is_same(item, known))
        };
        match fitting.as_slice() {
            [item] if late || (item.enabled && meant(item)) => return Ok((*item).clone()),
            [_, _, ..] if late || best == Some(&0) => {
                return Err(several(&fitting, opened, name));
            }
            _ => {}
        }
        if late {
            return Err(Unpressed::failed(
                ErrorCode::NotFound,
                // It can have more, scrolled out of sight.
                format!(
                    "{} shows no {}; it shows {}",
                    place(opened),
                    shown(name),
                    list(&items)
                ),
            ));
        }
        menus.clear()?;
        menus.pause(POLL);
    }
}

/// The same, for an item that is about to be used: a disabled one is refused.
fn pick_enabled(
    menus: &dyn Menus,
    opened: &[Element],
    name: &str,
    known: Option<&Element>,
) -> std::result::Result<Element, Unpressed> {
    let item = pick(menus, opened, name, known)?;
    if item.enabled {
        return Ok(item);
    }
    Err(Unpressed::refused(
        ErrorCode::Refused,
        format!("{} {} is disabled", item.r, shown(&item.name)),
    ))
}

/// Two items fit a name equally well: which one is meant is not for this
/// step to guess.
fn several(fitting: &[&Element], opened: &[Element], name: &str) -> Unpressed {
    const NAMED: usize = 6;
    let mut named: Vec<String> = fitting
        .iter()
        .take(NAMED)
        .map(|item| format!("{} {}", item.r, shown(&item.name)))
        .collect();
    if fitting.len() > NAMED {
        named.push(format!("{} more", fitting.len() - NAMED));
    }
    let same_name = fitting.iter().all(|item| item.name == fitting[0].name);
    Unpressed::refused(
        ErrorCode::Refused,
        format!(
            "{} fits {} items in {}: {}{}",
            shown(name),
            fitting.len(),
            place(opened),
            named.join(", "),
            if same_name {
                ""
            } else {
                "; give more of the name"
            }
        ),
    )
}

/// The menu that was opened last, in words.
fn place(opened: &[Element]) -> String {
    opened
        .last()
        .map_or_else(|| "the menu bar".to_string(), |item| shown(&item.name))
}

/// A name as replies show it: on one line, cut when it is long.
pub fn shown(name: &str) -> String {
    let breaks = |c: char| c.is_control() || matches!(c, '"' | '\u{2028}' | '\u{2029}');
    let mut out: String = name
        .chars()
        .take(NAME_CHARS)
        .map(|c| if breaks(c) { ' ' } else { c })
        .collect();
    if name.chars().count() > NAME_CHARS {
        out.push('\u{2026}');
    }
    format!("\"{}\"", out.trim())
}

/// What a menu has, as far as it fits a reply.
fn list(items: &[Element]) -> String {
    let named: Vec<&Element> = items.iter().filter(|i| !i.name.trim().is_empty()).collect();
    if named.is_empty() {
        return "no item with a name".to_string();
    }
    let mut out = String::new();
    for (i, item) in named.iter().enumerate() {
        let mut one = shown(&item.name);
        if !item.enabled {
            one.push_str(" (disabled)");
        }
        if out.chars().count() + one.chars().count() > LIST_CHARS {
            out.push_str(&format!(" and {} more", named.len() - i));
            break;
        }
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&one);
    }
    out
}

// ------------------------------------------------- menus in a window's tree

/// The part of a menu an element is, when it is one.
fn is_menu(e: &Element) -> bool {
    matches!(e.role.as_str(), "menu" | "menubar" | "menuitem")
}

/// The elements below the one at `at`, in document order.
fn below(elements: &[Element], at: usize) -> &[Element] {
    let rest = &elements[at + 1..];
    let depth = elements[at].depth;
    let end = rest.iter().position(|e| e.depth <= depth);
    &rest[..end.unwrap_or(rest.len())]
}

/// The menu items below an element, without those that lie below another
/// menu item.
fn items_below(elements: &[Element], at: usize) -> Vec<&Element> {
    let mut out: Vec<&Element> = Vec::new();
    let mut inside: Option<u16> = None;
    for e in below(elements, at) {
        // An item ends with the first element that is not deeper: one in a
        // group that comes after it is an item of its own.
        if inside.is_some_and(|depth| e.depth <= depth) {
            inside = None;
        }
        if e.role == "menuitem" && inside.is_none() {
            inside = Some(e.depth);
            out.push(e);
        }
    }
    out
}

/// Do the items of this menu lie side by side, as those of a menu bar do?
/// Those of a menu that was opened lie one below the other. One item alone
/// is in a bar when most of the room beside it is free.
fn lies_like_a_bar(menu: &Element, items: &[&Element]) -> bool {
    let beside = |a: &Element, b: &Element| {
        let middle = a.rect.y.saturating_add(a.rect.h / 2);
        b.rect.y <= middle && middle < b.rect.y.saturating_add(b.rect.h)
    };
    match items {
        [one] => one.rect.w < menu.rect.w / 2,
        _ => items.windows(2).any(|pair| beside(pair[0], pair[1])),
    }
}

/// The items on screen of the bars with this role that `counts` takes by
/// themselves and by those items, without those that lie below an element
/// with one of the roles in `outside`.
fn items_of(
    elements: &[Element],
    role: &str,
    outside: &[&str],
    counts: fn(&Element, &[&Element]) -> bool,
) -> Vec<Element> {
    let mut out = Vec::new();
    let mut below: Option<u16> = None;
    for (at, e) in elements.iter().enumerate() {
        if below.is_some_and(|depth| e.depth <= depth) {
            below = None;
        }
        if below.is_some() {
            continue;
        }
        if e.role == role {
            let mut items = items_below(elements, at);
            items.retain(|item| !item.offscreen);
            if counts(e, &items) {
                out.extend(items.into_iter().cloned());
            }
        }
        if outside.contains(&e.role.as_str()) {
            below = Some(e.depth);
        }
    }
    out
}

/// The items of a window's menu bar, out of its elements. `None` when it
/// shows none.
///
/// The menu in the title bar, with which a window is moved, sized and
/// closed, is not one of them. Neither is a menu bar in a web page: there
/// the page decides what its items are called and what they do. When there
/// is only such a one, the error says so. A bar that has no size is not
/// drawn, and counts only when there is no other: LibreOffice has one of its
/// own beside the one it shows with GTK, with the same items.
///
/// Some toolkits call their menu bar a menu. With `or_menus` a menu that
/// stands in the window itself counts too when there is no menu bar, unless
/// it lies there like one that was opened: that one is the person's.
pub fn bar_items(elements: &[Element], or_menus: bool) -> Result<Option<Vec<Element>>> {
    let drawn = |bar: &Element, _: &[&Element]| !bar.rect.is_empty();
    let any = |_: &Element, _: &[&Element]| true;
    for counts in [drawn, any] {
        let own = items_of(elements, "menubar", &["titlebar", "document"], counts);
        if !own.is_empty() {
            return Ok(Some(own));
        }
    }
    if or_menus {
        let outside = ["titlebar", "document", "menubar", "menu", "menuitem"];
        let own = items_of(elements, "menu", &outside, lies_like_a_bar);
        if !own.is_empty() {
            return Ok(Some(own));
        }
    }
    if items_of(elements, "menubar", &["titlebar"], any).is_empty() {
        return Ok(None);
    }
    Err(Error::not_found(
        "the window shows no menu bar of its own; the one of the page in it is used with find and click",
    ))
}

/// The items of the menu that hangs below the element of this ref, when it
/// shows.
pub fn shown_items(elements: &[Element], r: &str) -> Option<Vec<Element>> {
    let at = elements.iter().position(|e| e.r == r)?;
    let items = items_below(elements, at).into_iter();
    let showing: Vec<Element> = items.filter(|item| !item.offscreen).cloned().collect();
    (!showing.is_empty()).then_some(showing)
}

/// Does a menu hang below the element of this ref, open or not?
pub fn has_menu_below(elements: &[Element], r: &str) -> bool {
    let at = elements.iter().position(|e| e.r == r);
    at.is_some_and(|at| below(elements, at).iter().any(is_menu))
}

// -------------------------------------------------------- what came of it

/// What there is to see of a window and of the desktop around it.
#[derive(Clone, Debug, Default)]
pub struct View {
    /// The window's elements. `None` when they cannot be read.
    pub elements: Option<Vec<Element>>,
    /// Some of them can be missing: the window has too many, or its program
    /// did not answer for each of them.
    pub partial: bool,
    /// The windows there are. `None` when they cannot be listed, or when
    /// the program did not say what the list needs from it.
    pub windows: Option<Vec<WindowInfo>>,
}

/// What the system's own answers before and after say about the press.
/// `closed` is what there was to see before the first menu was opened, and
/// `after` what there is to see once the window has settled.
///
/// Only what differs from `closed` and from the look right before the press
/// counts as the item's doing. The second tells what changed by itself while
/// the menus were opened, the first what an open menu changes in the rest of
/// the window, such as a hint in the status bar. Menus that opened and
/// closed, and the keyboard focus going there and back, are no effect, and
/// what another program did meanwhile is no proof.
///
/// When the window is no longer on screen, `on_screen` is asked for the
/// windows there are, to tell whether it was the last one of its program.
pub fn verdict(
    window: &WindowInfo,
    pressed: &Pressed,
    closed: &View,
    after: &View,
    on_screen: impl FnOnce() -> Result<Vec<WindowInfo>>,
) -> (Effect, String) {
    let (effect, what) = match (&pressed.error, what_came(window, pressed, closed, after)) {
        (Some(error), (effect, _)) if effect != Effect::Confirmed => {
            let text = format!(
                "the program answered the press with an error ({error}), so the item may or may not have run"
            );
            (Effect::Unverified, text)
        }
        (_, came) => came,
    };
    let item = &pressed.item;
    let mut said: Vec<String> = Vec::new();
    if !same_name(&item.name, &pressed.asked) {
        said.push(format!("pressed {}", shown(&item.name)));
    }
    said.push(what);
    if let Some(list) = &after.windows {
        let went = match list.iter().find(|w| w.id == window.id) {
            None => Some(Went::Gone),
            Some(is) => is.minimized.then_some(Went::Minimized),
        };
        said.extend(went.and_then(|went| last_window_note(window, went, on_screen())));
    }
    said.push(pressed.left_open.to_string());
    said.retain(|part| !part.is_empty());
    (effect, said.join("; "))
}

fn what_came(
    window: &WindowInfo,
    pressed: &Pressed,
    closed: &View,
    after: &View,
) -> (Effect, String) {
    let confirmed = |what: &str| (Effect::Confirmed, what.to_string());
    let unverified = |what: &str| (Effect::Unverified, what.to_string());
    let before = &pressed.before;

    let mut elsewhere = false;
    let mut listed = false;
    let mut ticking = false;
    if let (Some(first), Some(then), Some(now)) = (&closed.windows, &before.windows, &after.windows)
    {
        fn find(list: &[WindowInfo], id: u64) -> Option<&WindowInfo> {
            list.iter().find(|w| w.id == id)
        }
        let known = |w: &WindowInfo| find(first, w.id).is_some() || find(then, w.id).is_some();
        let ours = |w: &&WindowInfo| w.pid == window.pid && w.app == window.app;
        if let (Some(first_it), Some(then_it)) = (find(first, window.id), find(then, window.id)) {
            let Some(it) = find(now, window.id) else {
                return confirmed("the window is gone: it was closed or hidden");
            };
            if now.iter().filter(ours).any(|w| !known(w)) {
                return confirmed("a window of the same program opened");
            }
            let mut there = then.iter().filter(ours);
            if there.any(|w| find(first, w.id).is_some() && find(now, w.id).is_none()) {
                return confirmed("a window of the same program closed");
            }
            let in_front = |w: &WindowInfo| w.focused && w.id != window.id;
            if first_it.focused && then_it.focused && now.iter().filter(ours).any(in_front) {
                return confirmed("another window of the same program came to the front");
            }
            if it.title != first_it.title && it.title != then_it.title {
                if !counts_on(&first_it.title, &it.title) && !counts_on(&then_it.title, &it.title) {
                    return confirmed("the title of the window changed");
                }
                ticking = true;
            }
            let stands = |w: &WindowInfo| (w.rect, w.minimized);
            if stands(it) != stands(first_it) && stands(it) != stands(then_it) {
                return confirmed(if it.minimized {
                    "the window is minimized now"
                } else {
                    "the window has another size or place"
                });
            }
            elsewhere = it.focused != then_it.focused || now.iter().any(|w| !known(w));
            listed = true;
        }
    }
    let (Some(first), Some(then), Some(now)) =
        (&closed.elements, &before.elements, &after.elements)
    else {
        return unverified("what the item did cannot be seen in this window");
    };
    let partial = closed.partial || before.partial || after.partial;
    let contents = what_became(first, then, now, partial);
    let changed = contents == Contents::Changed;
    ticking |= contents == Contents::CountsOn;
    let bar = bar_came(first, then, now).filter(|_| !partial);
    let item = &pressed.item;
    match same(now, item) {
        // Some programs tell of a check mark only while it is there.
        Some(is) => match (checked(item), checked(is)) {
            (Some(false) | None, Some(true)) => return confirmed("the item is checked now"),
            (Some(true), Some(false) | None) => {
                return confirmed("the item is no longer checked");
            }
            // One of a group is chosen. An item that is only lit up in an
            // open menu is called selected too, so this look has to be at
            // closed menus, and so has the first where it shows the item.
            _ if pressed.left_open.is_empty() && has(is, "selected") => {
                let was = same(first, item).unwrap_or(item);
                if !has(was, "selected") {
                    return confirmed("the item is selected now");
                }
            }
            _ => {}
        },
        None if checked(item).is_some() && !changed && bar.is_none() => {
            return unverified("whether the item is checked now cannot be seen");
        }
        None => {}
    }
    if changed {
        return confirmed("the window has changed");
    }
    if let Some(what) = bar {
        return confirmed(what);
    }
    if pressed.still_running {
        return unverified("the program was still busy with it (a dialog may be open)");
    }
    // LibreOffice, for one, sets its marks when it opens the menu.
    if checked(item).is_some() {
        return unverified(
            "the item has the mark it had before; some programs change it only when its menu opens again",
        );
    }
    if elsewhere {
        return unverified("nothing changed in this window, but something else on screen did");
    }
    if ticking {
        return unverified("only a number changed, as a clock or a counter does by itself");
    }
    if partial {
        return unverified("nothing changed in what could be read of this window");
    }
    if !listed {
        return unverified(
            "nothing changed in this window; whether another one opened or closed cannot be told",
        );
    }
    let has_menu = same(now, item).is_some_and(|is| shown_items(now, &is.r).is_some());
    if has_menu && shown_items(then, &item.r).is_none() {
        let text = "it opened a menu, which is open still; name one of its items as well";
        return (Effect::NoChange, text.to_string());
    }
    // It can have done something that no program can read, such as drawing.
    let text = "the program tells of no change";
    (Effect::NoChange, text.to_string())
}

fn has(item: &Element, state: &str) -> bool {
    item.states.iter().any(|s| s == state)
}

/// Has an item a check mark? `None` for one that never shows one.
fn checked(item: &Element) -> Option<bool> {
    if has(item, "checked") {
        Some(true)
    } else if has(item, "unchecked") {
        Some(false)
    } else {
        None
    }
}

/// A text with one mark for each number in it, whatever its digits.
fn without_numbers(text: &str) -> String {
    let mut out = String::new();
    let mut number = false;
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        // Most spinners are made of the dots of Braille.
        let turns = ('\u{2800}'..='\u{28ff}').contains(&c);
        let digit_next = rest.peek().is_some_and(|c| c.is_numeric());
        let sign = matches!(c, '-' | '+' | '\u{2212}');
        // Between the groups of three, as in "1 000" and "1'000".
        let groups = matches!(
            c,
            ' ' | '\u{a0}' | '\u{2009}' | '\u{202f}' | '\'' | '\u{2019}'
        );
        number = turns
            || c.is_numeric()
            || (number && matches!(c, '.' | ',' | ':'))
            || (digit_next && (sign || (number && groups)));
        if !number {
            out.push(c);
        } else if !out.ends_with('\0') {
            out.push('\0');
        }
    }
    out
}

/// Can this be a clock or a counter: is all but its numbers as it was? One
/// that stood still between two looks is not told from one that ticks.
fn counts_on(first: &str, now: &str) -> bool {
    without_numbers(first) == without_numbers(now)
}

/// What became of a window's contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contents {
    Same,
    /// Nothing changed but clocks and counters.
    CountsOn,
    Changed,
}

/// What an element looks like, without where it is and the focus. The value
/// of a password field is not one to look at.
#[derive(Clone, Copy, PartialEq)]
struct Looks<'a> {
    role: &'a str,
    name: &'a str,
    value: Option<&'a str>,
    enabled: bool,
    offscreen: bool,
    states: &'a [String],
}

impl Looks<'_> {
    /// Can these two be the same, where either look can lack a name, a value
    /// or a state, and numbers do not count?
    fn could_be(was: &Self, now: &Self) -> bool {
        let text = |a: &str, b: &str| a == b || counts_on(a, b);
        let name = was.name.is_empty() || now.name.is_empty() || text(was.name, now.name);
        let value = match (was.value, now.value) {
            (Some(a), Some(b)) => text(a, b),
            _ => true,
        };
        let within = |a: &Self, b: &Self| a.states.iter().all(|s| b.states.contains(s));
        let rest = |looks: &Self| (looks.role, looks.enabled, looks.offscreen);
        name && value && (within(was, now) || within(now, was)) && rest(was) == rest(now)
    }

    /// Are these two the same but for their numbers?
    fn counts_on(first: &Self, now: &Self) -> bool {
        let counts = |text: fn(&Self) -> &str| {
            let (a, c) = (text(first), text(now));
            a == c || counts_on(a, c)
        };
        let bare = |looks: &Self| Looks {
            name: "",
            value: looks.value.map(|_| ""),
            ..*looks
        };
        counts(|looks| looks.name)
            && counts(|looks| looks.value.unwrap_or_default())
            && bare(now) == bare(first)
    }
}

/// The elements of a window apart from its menus, by their refs.
fn contents(elements: &[Element]) -> HashMap<&str, Looks<'_>> {
    let mut out = HashMap::new();
    let mut menu: Option<u16> = None;
    for e in elements {
        if menu.is_some_and(|depth| e.depth <= depth) {
            menu = None;
        }
        if menu.is_none() && is_menu(e) {
            menu = Some(e.depth);
        }
        if menu.is_none() {
            let looks = Looks {
                role: &e.role,
                name: &e.name,
                value: e.value.as_deref().filter(|_| !e.password),
                enabled: e.enabled,
                offscreen: e.offscreen,
                states: &e.states,
            };
            out.insert(e.r.as_str(), looks);
        }
    }
    out
}

/// Menus are no contents, but whether the window has its menu bar is to be
/// seen: what became of it since both looks, if anything.
fn bar_came(first: &[Element], then: &[Element], now: &[Element]) -> Option<&'static str> {
    let bars = |list: &[Element]| {
        let bars = list.iter().filter(|e| e.role == "menubar" && !e.offscreen);
        bars.count()
    };
    let (first, then, now) = (bars(first), bars(then), bars(now));
    if now == first || now == then {
        None
    } else if now < then {
        Some("the menu bar of the window is gone")
    } else {
        Some("the window has another menu bar now")
    }
}

/// Is anything in the window, apart from its menus and the focus, neither as
/// it was at first nor as it was right before the press? With `partial` a
/// look can lack elements, or what an element is called and holds, so what
/// is missing in one of the looks is no change, whichever it is.
///
/// Some programs build a part of their window anew when they draw it, and a
/// web page does so with a text that changes. So one that went and one that
/// came, both looking the same, count as one that stayed.
fn what_became(first: &[Element], then: &[Element], now: &[Element], partial: bool) -> Contents {
    let (first, then, now) = (contents(first), contents(then), contents(now));
    let refs: HashSet<&&str> = first.keys().chain(then.keys()).chain(now.keys()).collect();
    let mut found = Contents::Same;
    let (mut went, mut came) = (Vec::new(), Vec::new());
    let (mut only_first, mut only_then) = (Vec::new(), Vec::new());
    for r in refs {
        match (first.get(*r), then.get(*r), now.get(*r)) {
            (Some(a), None, None) => only_first.push(a),
            (None, Some(b), None) => only_then.push(b),
            (a, b, c) if c == a || c == b => {}
            (Some(a), _, Some(c)) if Looks::counts_on(a, c) => found = Contents::CountsOn,
            (_, Some(b), Some(c)) if Looks::counts_on(b, c) => found = Contents::CountsOn,
            (Some(a), Some(b), Some(c))
                if partial && [a, b].iter().any(|was| Looks::could_be(was, c)) => {}
            (Some(_), Some(_), Some(_)) => return Contents::Changed,
            _ if partial => {}
            (Some(_), Some(b), None) => went.push(b),
            (None, None, Some(c)) => came.push(c),
            _ => return Contents::Changed,
        }
    }
    for c in came {
        // One that looks the same goes before one that differs in numbers.
        let partner = |list: &mut Vec<&Looks<'_>>| {
            let same = list.iter().position(|b| *b == c);
            let at = same.or_else(|| list.iter().position(|b| Looks::counts_on(b, c)))?;
            list.swap_remove(at);
            Some(same.is_some())
        };
        let same = match partner(&mut went) {
            Some(same) => same,
            None => {
                let was = [partner(&mut only_first), partner(&mut only_then)];
                if was == [None, None] {
                    return Contents::Changed;
                }
                was.contains(&Some(true))
            }
        };
        if !same {
            found = Contents::CountsOn;
        }
    }
    // One that was there at both looks, each time built anew, and has no
    // successor now went with the press.
    let stood = |b: &&Looks<'_>| only_first.iter().any(|a| a == b || Looks::counts_on(a, b));
    if went.is_empty() && (partial || !only_then.iter().any(stood)) {
        found
    } else {
        Contents::Changed
    }
}

#[cfg(test)]
#[path = "menu_tests.rs"]
mod tests;
