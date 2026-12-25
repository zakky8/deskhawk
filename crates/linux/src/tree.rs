//! Walk one window's accessibility tree and turn it into raw nodes.
//! Pure: where the facts come from is behind [`Source`], so the walk is
//! tested here with a scripted source. On Linux `os::reader` answers from
//! the app's cache where it has one and with batched calls otherwise.

use std::collections::{HashMap, HashSet};

use deskhawk_core::{Rect, Result};
use deskhawk_scene::scene::RawNode;

use crate::roles::{self, Extra, Facts, Ifaces, TextUse, STATE_MANAGES_DESCENDANTS};
use crate::roles::{ROLE_MENU, STATE_ENABLED, STATE_EXPANDED, STATE_FOCUSABLE, STATE_IS_DEFAULT};
use crate::roles::{STATE_SELECTABLE, STATE_SELECTED, STATE_SENSITIVE, STATE_SHOWING};
use crate::rows::Block;
use crate::system::Handle;

/// A read stops here and is marked truncated.
pub const MAX_ELEMENTS: usize = 5000;
/// Deepest level read. Real trees stay far below it; a tree that loops
/// through objects with fresh paths ends here.
pub const MAX_DEPTH: u16 = 120;
/// Most elements whose text is asked for in one read (one call each).
pub const MAX_TEXT_READS: usize = 600;
/// The path AT-SPI uses for "no object".
pub const NULL_PATH: &str = "/org/a11y/atspi/null";

/// How a row's children are known.
#[derive(Clone, Debug, PartialEq)]
pub enum Kids {
    /// The row says it has none.
    None,
    /// The row came with its children, in order.
    Known(Vec<Handle>),
    /// The object has to be asked.
    Ask,
}

/// What is known about one object before its rectangle and text are read.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub role: u32,
    pub states: u64,
    pub ifaces: Ifaces,
    pub name: String,
    pub children: Kids,
}

/// Where rows and child lists come from. Both answer for a whole level at
/// once so an implementation can send the calls together. An `Err` ends the
/// walk (the deadline passed); an object that cannot be asked is `None` or
/// an empty list.
pub trait Source {
    fn rows(&mut self, objects: &[Handle]) -> Result<Vec<Option<Row>>>;
    fn children(&mut self, objects: &[Handle]) -> Result<Vec<Vec<Handle>>>;
    /// The cells that show of lists that manage their cells themselves.
    /// `None` for a list that cannot be asked for them.
    fn cells(&mut self, lists: &[Handle]) -> Result<Vec<Option<Block>>> {
        Ok(vec![None; lists.len()])
    }
}

/// What of a list that manages its cells itself is not among the objects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unread {
    /// Nothing, as for everything that is not such a list.
    #[default]
    Nothing,
    /// Some rows or cells: those out of sight, or beyond a bound.
    Some,
    /// Any row, if it has rows.
    All,
    /// All that it shows: see [`tell_nothing`].
    Contents,
}

/// One object of the walk, in document order.
#[derive(Clone, Debug, PartialEq)]
pub struct Walked {
    pub handle: Handle,
    pub row: Row,
    pub depth: u16,
    /// Index of the parent in the walk's output.
    pub parent: Option<usize>,
    pub unread: Unread,
    /// It is a cell, or a part of one, of a list that manages its cells
    /// itself.
    pub cell: bool,
}

struct Slot {
    handle: Handle,
    row: Option<Row>,
    kids: Vec<usize>,
    depth: u16,
    unread: Unread,
    cell: bool,
}

/// Walk the tree under `root`, level by level, to at most `cap` objects.
/// Returns the objects in document order and whether the tree was cut.
///
/// The children of an object that manages its descendants (a table with a
/// million virtual cells) are not asked for. The source can know the cells
/// that show, and those are walked. An object reached twice is kept once, so
/// a tree with a loop ends.
pub fn walk(root: &Handle, src: &mut dyn Source, cap: usize) -> Result<(Vec<Walked>, bool)> {
    let mut arena = vec![Slot {
        handle: root.clone(),
        row: None,
        kids: Vec::new(),
        depth: 0,
        unread: Unread::Nothing,
        cell: false,
    }];
    let mut seen: HashSet<Handle> = HashSet::new();
    seen.insert(root.clone());
    let mut level = vec![0usize];
    let mut truncated = false;

    while !level.is_empty() {
        let handles: Vec<Handle> = level.iter().map(|i| arena[*i].handle.clone()).collect();
        let rows = src.rows(&handles)?;
        let mut ask: Vec<usize> = Vec::new();
        let mut managing: Vec<usize> = Vec::new();
        let mut known: Vec<(usize, Vec<Handle>)> = Vec::new();
        for (i, row) in level.iter().zip(rows) {
            let Some(mut row) = row else { continue };
            let kids = std::mem::replace(&mut row.children, Kids::None);
            let deep = arena[*i].depth >= MAX_DEPTH;
            let manages = row.states & STATE_MANAGES_DESCENDANTS != 0;
            let asked = roles::has_cells(row.role) && row.states & STATE_SHOWING != 0;
            arena[*i].row = Some(row);
            match kids {
                Kids::None => {}
                _ if manages => {
                    arena[*i].unread = Unread::All;
                    if asked && !deep {
                        managing.push(*i);
                    }
                }
                Kids::Known(list) if deep => truncated |= !list.is_empty(),
                Kids::Ask if deep => truncated = true,
                Kids::Known(list) => known.push((*i, list)),
                Kids::Ask => ask.push(*i),
            }
        }
        if !ask.is_empty() {
            let handles: Vec<Handle> = ask.iter().map(|i| arena[*i].handle.clone()).collect();
            let lists = src.children(&handles)?;
            known.extend(ask.into_iter().zip(lists));
        }
        if !managing.is_empty() {
            let handles: Vec<Handle> = managing.iter().map(|i| arena[*i].handle.clone()).collect();
            for (i, block) in managing.into_iter().zip(src.cells(&handles)?) {
                let Some(Block { cells, more }) = block else {
                    continue;
                };
                arena[i].unread = if more { Unread::Some } else { Unread::Nothing };
                known.push((i, cells));
            }
        }
        known.sort_by_key(|(i, _)| *i);
        let mut next = Vec::new();
        'level: for (parent, list) in known {
            for h in list {
                if h.path.is_empty() || h.path == NULL_PATH {
                    continue;
                }
                if arena.len() >= cap {
                    truncated = true;
                    break 'level;
                }
                if !seen.insert(h.clone()) {
                    continue;
                }
                let index = arena.len();
                let depth = arena[parent].depth + 1;
                let managed = |row: &Row| row.states & STATE_MANAGES_DESCENDANTS != 0;
                let cell = arena[parent].cell || arena[parent].row.as_ref().is_some_and(managed);
                arena.push(Slot {
                    handle: h,
                    row: None,
                    kids: Vec::new(),
                    depth,
                    unread: Unread::Nothing,
                    cell,
                });
                arena[parent].kids.push(index);
                next.push(index);
            }
        }
        level = next;
    }

    // Document order: parent first, then its children in their own order.
    let mut out: Vec<Walked> = Vec::with_capacity(arena.len());
    let mut placed: Vec<Option<usize>> = vec![None; arena.len()];
    let mut stack: Vec<(usize, Option<usize>)> = vec![(0, None)];
    while let Some((i, parent)) = stack.pop() {
        let Some(row) = arena[i].row.take() else {
            continue;
        };
        placed[i] = Some(out.len());
        out.push(Walked {
            handle: arena[i].handle.clone(),
            row,
            depth: arena[i].depth,
            parent,
            unread: arena[i].unread,
            cell: arena[i].cell,
        });
        let me = placed[i];
        for kid in arena[i].kids.iter().rev() {
            stack.push((*kid, me));
        }
    }
    Ok((out, truncated))
}

/// One entry of an app's bulk cache (`Cache.GetItems`), as plain data.
#[derive(Clone, Debug, PartialEq)]
pub struct CacheEntry {
    pub object: Handle,
    pub parent: Handle,
    /// The object's place among its parent's children.
    pub index: i32,
    /// How many children the object says it has.
    pub count: i32,
    /// The children themselves, where the app's cache form carries them.
    pub children: Option<Vec<Handle>>,
    pub role: u32,
    pub states: u64,
    pub ifaces: Ifaces,
    pub name: String,
}

/// Rows from an app's cache, by object path, for the objects of `bus`.
///
/// The current cache form gives each object its parent, its index and a
/// child count, not its children. The children are then the entries that
/// name the object as their parent, in index order; when they do not add
/// up to the count, the object is asked directly instead ([`Kids::Ask`]),
/// so a cache that holds only part of a tree costs calls, never elements.
pub fn cache_rows(bus: &str, entries: Vec<CacheEntry>) -> HashMap<String, Row> {
    let mut by_parent: HashMap<String, Vec<(i32, Handle)>> = HashMap::new();
    for e in &entries {
        if e.children.is_none() && e.object.bus == bus && e.parent.bus == bus {
            by_parent
                .entry(e.parent.path.clone())
                .or_default()
                .push((e.index, e.object.clone()));
        }
    }
    let mut rows = HashMap::with_capacity(entries.len());
    for e in entries {
        if e.object.bus != bus {
            continue;
        }
        let children = match e.children {
            Some(list) if list.is_empty() => Kids::None,
            Some(list) => Kids::Known(list),
            None if e.count < 0 && open_menu(e.role, e.states) => Kids::Ask,
            // The walk does not ask for these, only for the cells that show.
            None if e.count < 0 && e.states & STATE_MANAGES_DESCENDANTS != 0 => Kids::Ask,
            None if e.count <= 0 => Kids::None,
            None => match by_parent.remove(&e.object.path) {
                Some(mut kids) => {
                    kids.sort_by_key(|(index, _)| *index);
                    let in_order = kids
                        .iter()
                        .enumerate()
                        .all(|(at, (index, _))| *index == at as i32);
                    if in_order && kids.len() == e.count as usize {
                        Kids::Known(kids.into_iter().map(|(_, handle)| handle).collect())
                    } else {
                        Kids::Ask
                    }
                }
                None => Kids::Ask,
            },
        };
        rows.insert(
            e.object.path,
            Row {
                role: e.role,
                states: e.states,
                ifaces: e.ifaces,
                name: e.name,
                children,
            },
        );
    }
    rows
}

/// Does this app leave its menus out of its cache, their items uncounted?
/// GTK 3 does: it says -1 for each.
pub fn menus_uncounted(entries: &[CacheEntry]) -> bool {
    let uncounted = |e: &CacheEntry| e.role == ROLE_MENU && e.count < 0 && e.children.is_none();
    entries.iter().any(uncounted)
}

/// Is this the item of a menu that shows? In such an app only its items are
/// asked for: those of closed menus are not on screen, there can be hundreds
/// of them, and each is a few calls.
pub fn open_menu(role: u32, states: u64) -> bool {
    role == ROLE_MENU && states & (STATE_SELECTED | STATE_EXPANDED) != 0
}

/// The same for an object that its app was asked for on its own, `app` being
/// the one with uncounted menus if there is one. A window can hold a part of
/// another program, a page for example, and what that says of its own menus
/// has another meaning.
pub fn kids_of(object: &Handle, app: Option<&str>, role: u32, states: u64) -> Kids {
    let closed = role == ROLE_MENU && !open_menu(role, states);
    if closed && app == Some(object.bus.as_str()) {
        Kids::None
    } else {
        Kids::Ask
    }
}

/// Is the button that Enter presses in this window there and disabled? A
/// program marks it as the default one also while it is disabled (seen on
/// 2026-12-24 in the file chooser of GTK 3.24.41).
pub fn default_is_off(walked: &[Walked]) -> bool {
    let off = |states: u64| {
        states & STATE_IS_DEFAULT != 0
            && states & STATE_SHOWING != 0
            && states & STATE_ENABLED == 0
            && states & STATE_SENSITIVE == 0
    };
    walked.iter().any(|w| off(w.row.states))
}

/// The facts of every walked object. `rows_tell_late` is what
/// [`roles::made_with_gtk4`] says of the program: there a row of a list
/// that selects its children counts as one that can be selected, also
/// before it says so, or `select` would be refused for every row that was
/// never selected.
pub fn all_facts(walked: &[Walked], rows_tell_late: bool) -> Vec<Facts> {
    walked
        .iter()
        .map(|w| {
            let parent_selects = w
                .parent
                .and_then(|p| walked.get(p))
                .is_some_and(|p| p.row.ifaces.has(Ifaces::SELECTION));
            let late = rows_tell_late && parent_selects && roles::is_list_row(w.row.role);
            let states = if late {
                w.row.states | STATE_SELECTABLE
            } else {
                w.row.states
            };
            let facts = roles::facts(w.row.role, states, w.row.ifaces, parent_selects);
            if w.cell {
                roles::facts_of_a_cell(facts, w.row.ifaces)
            } else {
                facts
            }
        })
        .collect()
}

/// Which reads one object still needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Need {
    pub rect: bool,
    pub text: bool,
    pub number: bool,
}

/// Decide the reads beside the tree. An object that is not showing is not
/// asked for anything; text is asked for the first [`MAX_TEXT_READS`]
/// objects that carry any; a password field is never asked for its text
/// (`roles::facts` gives it no text use and no number).
pub fn plan_reads(walked: &[Walked], facts: &[Facts]) -> Vec<Need> {
    let mut texts = 0;
    walked
        .iter()
        .zip(facts)
        .map(|(w, f)| {
            if !f.showing {
                return Need::default();
            }
            let wants_text = match f.text {
                TextUse::None => false,
                TextUse::Value => true,
                TextUse::Name => w.row.name.trim().is_empty(),
            };
            let text = wants_text && !f.password && texts < MAX_TEXT_READS;
            if text {
                texts += 1;
            }
            Need {
                rect: w.row.ifaces.has(Ifaces::COMPONENT),
                text,
                number: f.number && !f.password,
            }
        })
        .collect()
}

/// Which objects are part of a menu that opens over the window and past its
/// edges: all that hang below a menu or below an item of one.
fn in_a_menu(walked: &[Walked]) -> Vec<bool> {
    let mut out: Vec<bool> = Vec::with_capacity(walked.len());
    for w in walked {
        let inside = w.parent.is_some_and(|p| {
            out.get(p).is_some_and(|inside| *inside)
                || walked
                    .get(p)
                    .is_some_and(|p| roles::is_menu_part(p.row.role))
        });
        out.push(inside);
    }
    out
}

/// Less than this in either direction is no view of anything.
const VIEW: i32 = 64;

/// Which objects take the focus and tell nothing of what they show: no name, no
/// object in them, no text, value, choice or action. A program can draw a whole
/// view of files like that. The icon view of Thunar 4.18.8 is one (seen
/// 2026-12-24): its toolkit, exo 4.18.0, describes the icons in a way that
/// GTK 3 does not ask for.
pub fn tell_nothing(walked: &[Walked], extras: &[Extra]) -> Vec<usize> {
    let holds: HashSet<usize> = walked.iter().filter_map(|w| w.parent).collect();
    let tells = Ifaces::ACTION | Ifaces::TEXT | Ifaces::VALUE | Ifaces::SELECTION;
    let there = STATE_FOCUSABLE | STATE_SHOWING;
    let is_view = |(i, (w, extra)): &(usize, (&Walked, &Extra))| {
        w.parent.is_some()
            && !holds.contains(i)
            && w.unread == Unread::Nothing
            && w.row.states & there == there
            && !w.row.ifaces.has(tells)
            && w.row.name.trim().is_empty()
            && extra.rect.is_some_and(|r| r.w >= VIEW && r.h >= VIEW)
    };
    let all = walked.iter().zip(extras).enumerate();
    all.filter(is_view).map(|(i, _)| i).collect()
}

/// Turn the walk and what was read beside it into raw nodes. The first
/// object is the window itself; its shifted rectangle is what "inside the
/// window" is measured against. A menu is not: it reaches past the window.
pub fn build_nodes(
    walked: &[Walked],
    facts: &[Facts],
    extras: &[Extra],
    shift: (i32, i32),
) -> Vec<RawNode> {
    let frame: Option<Rect> = extras
        .first()
        .and_then(|e| e.rect)
        .filter(|r| !r.is_empty())
        .map(|r| {
            Rect::new(
                r.x.saturating_add(shift.0),
                r.y.saturating_add(shift.1),
                r.w,
                r.h,
            )
        });
    let none = Extra::default();
    let in_a_menu = in_a_menu(walked);
    walked
        .iter()
        .zip(facts)
        .enumerate()
        .map(|(i, (w, f))| {
            let extra = extras.get(i).unwrap_or(&none);
            // The window is measured against nothing.
            let within = if i == 0 || in_a_menu[i] { None } else { frame };
            roles::raw_node(
                &w.handle.bus,
                &w.handle.path,
                &w.row.name,
                f,
                extra,
                w.depth,
                shift,
                within,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::*;
    use deskhawk_core::Error;
    use std::collections::HashMap;

    const LIVE: u64 = STATE_ENABLED | STATE_SENSITIVE | STATE_SHOWING | STATE_VISIBLE;

    fn h(n: &str) -> Handle {
        Handle::new(":1.7", format!("/a/{n}"))
    }

    /// A scripted tree: each object has a row and a child list.
    #[derive(Default)]
    struct Fake {
        rows: HashMap<Handle, Row>,
        kids: HashMap<Handle, Vec<Handle>>,
        row_calls: usize,
        kid_calls: usize,
        fail_after: Option<usize>,
        /// What is told of the lists that manage their cells.
        blocks: HashMap<Handle, Block>,
        lists_asked: Vec<Handle>,
    }

    impl Fake {
        fn add(&mut self, name: &str, role: u32, kids: &[&str]) {
            let list: Vec<Handle> = kids.iter().map(|k| h(k)).collect();
            self.kids.insert(h(name), list);
            self.rows.insert(
                h(name),
                Row {
                    role,
                    states: LIVE,
                    ifaces: Ifaces(Ifaces::COMPONENT),
                    name: name.to_string(),
                    children: Kids::Ask,
                },
            );
        }
    }

    impl Source for Fake {
        fn rows(&mut self, objects: &[Handle]) -> Result<Vec<Option<Row>>> {
            self.row_calls += 1;
            if self.fail_after.is_some_and(|n| self.row_calls > n) {
                return Err(Error::timeout("the app did not answer"));
            }
            Ok(objects.iter().map(|o| self.rows.get(o).cloned()).collect())
        }
        fn children(&mut self, objects: &[Handle]) -> Result<Vec<Vec<Handle>>> {
            self.kid_calls += 1;
            Ok(objects
                .iter()
                .map(|o| self.kids.get(o).cloned().unwrap_or_default())
                .collect())
        }
        fn cells(&mut self, lists: &[Handle]) -> Result<Vec<Option<Block>>> {
            self.lists_asked.extend_from_slice(lists);
            Ok(lists.iter().map(|l| self.blocks.get(l).cloned()).collect())
        }
    }

    fn names(walked: &[Walked]) -> Vec<(String, u16)> {
        walked
            .iter()
            .map(|w| (w.row.name.clone(), w.depth))
            .collect()
    }

    fn pair(n: &str, d: u16) -> (String, u16) {
        (n.to_string(), d)
    }

    fn entry(path: &str, parent: &str, index: i32, count: i32) -> CacheEntry {
        CacheEntry {
            object: Handle::new(":1.5", path),
            parent: Handle::new(":1.5", parent),
            index,
            count,
            children: None,
            role: ROLE_BUTTON,
            states: LIVE,
            ifaces: Ifaces::default(),
            name: path.to_string(),
        }
    }

    #[test]
    fn a_cache_gives_children_through_parent_links() {
        let mut other = entry("/other", "/w", 2, 0);
        other.object.bus = ":1.9".into();
        let rows = cache_rows(
            ":1.5",
            vec![
                entry("/w", "/app", 0, 2),
                entry("/b", "/w", 1, 0),
                entry("/a", "/w", 0, 0),
                entry("/part", "/app", 1, 3),
                entry("/p0", "/part", 0, 0),
                other,
            ],
        );
        assert_eq!(
            rows["/w"].children,
            Kids::Known(vec![Handle::new(":1.5", "/a"), Handle::new(":1.5", "/b")])
        );
        assert_eq!(rows["/a"].children, Kids::None);
        // The cache holds one of three children: the object is asked.
        assert_eq!(rows["/part"].children, Kids::Ask);
        // Another app's object is not this cache's to answer for.
        assert!(!rows.contains_key("/other"));
        assert_eq!(rows.len(), 5);
    }

    #[test]
    fn a_cache_with_gaps_or_its_own_child_lists() {
        // Two entries claim index 0: the order cannot be trusted.
        let rows = cache_rows(
            ":1.5",
            vec![
                entry("/w", "/app", 0, 2),
                entry("/a", "/w", 0, 0),
                entry("/b", "/w", 0, 0),
            ],
        );
        assert_eq!(rows["/w"].children, Kids::Ask);
        // The older form carries the children; they are used as they are.
        let mut old = entry("/w", "/app", 0, 0);
        old.children = Some(vec![Handle::new(":1.5", "/z"), Handle::new(":1.5", "/y")]);
        let mut leaf = entry("/z", "/w", 0, 0);
        leaf.children = Some(Vec::new());
        let rows = cache_rows(":1.5", vec![old, leaf]);
        assert_eq!(
            rows["/w"].children,
            Kids::Known(vec![Handle::new(":1.5", "/z"), Handle::new(":1.5", "/y")])
        );
        assert_eq!(rows["/z"].children, Kids::None);
    }

    /// The list of a GTK 3 program tells that it manages its rows, and -1 for
    /// their number (seen on 2026-12-24 with GTK 3.24.41).
    #[test]
    fn a_list_that_manages_rows_it_does_not_count_is_marked_and_not_asked() {
        let list = |states: u64| {
            let mut table = entry("/table", "/w", 0, -1);
            table.role = ROLE_TABLE;
            table.states = states;
            let rows = cache_rows(":1.5", vec![entry("/w", "/app", 0, 1), table]);
            let mut f = Fake::default();
            f.add("w", ROLE_FRAME, &["table"]);
            f.add("table", ROLE_TABLE, &[]);
            f.rows.get_mut(&h("table")).unwrap().states = states;
            f.rows.get_mut(&h("table")).unwrap().children = rows["/table"].children.clone();
            let (walked, _) = walk(&h("w"), &mut f, MAX_ELEMENTS).unwrap();
            walked.last().unwrap().unread
        };
        assert_eq!(list(STATE_MANAGES_DESCENDANTS), Unread::All);
        assert_eq!(list(0), Unread::Nothing, "nothing is known about its rows");
    }

    #[test]
    fn a_menu_whose_items_are_not_counted_is_asked_while_it_shows() {
        let menu = |path: &str, states: u64| CacheEntry {
            role: ROLE_MENU,
            states: LIVE | states,
            ..entry(path, "/bar", 0, -1)
        };
        let entries = vec![
            menu("/closed", 0),
            menu("/open", STATE_SELECTED),
            menu("/expanded", STATE_EXPANDED),
            // Not a menu: a list that does not count its rows stays unread.
            CacheEntry {
                states: LIVE | STATE_SELECTED,
                ..entry("/list", "/w", 0, -1)
            },
        ];
        assert!(menus_uncounted(&entries));
        let rows = cache_rows(":1.5", entries);
        assert_eq!(rows["/closed"].children, Kids::None);
        assert_eq!(rows["/open"].children, Kids::Ask);
        assert_eq!(rows["/expanded"].children, Kids::Ask);
        assert_eq!(rows["/list"].children, Kids::None);
        // An app that counts them, and one that tells of nothing else.
        let counted = CacheEntry {
            count: 3,
            ..menu("/menu", 0)
        };
        assert!(!menus_uncounted(&[counted]));
        assert!(!menus_uncounted(&[entry("/list", "/w", 0, -1)]));
        // The same for one that is not in the cache, in that app alone.
        let (own, page) = (Handle::new(":1.5", "/m"), Handle::new(":1.9", "/m"));
        let app = Some(":1.5");
        assert_eq!(kids_of(&own, app, ROLE_MENU, LIVE), Kids::None);
        let open = LIVE | STATE_SELECTED;
        assert_eq!(kids_of(&own, app, ROLE_MENU, open), Kids::Ask);
        assert_eq!(kids_of(&own, app, ROLE_PANEL, LIVE), Kids::Ask);
        assert_eq!(kids_of(&own, None, ROLE_MENU, LIVE), Kids::Ask);
        assert_eq!(kids_of(&page, app, ROLE_MENU, LIVE), Kids::Ask);
    }

    #[test]
    fn walks_in_document_order_with_depths() {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["bar", "body"]);
        f.add("bar", ROLE_TOOL_BAR, &["save", "open"]);
        f.add("save", ROLE_BUTTON, &[]);
        f.add("open", ROLE_BUTTON, &[]);
        f.add("body", ROLE_PANEL, &["text"]);
        f.add("text", ROLE_ENTRY, &[]);
        let (walked, cut) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        assert!(!cut);
        assert_eq!(
            names(&walked),
            vec![
                pair("win", 0),
                pair("bar", 1),
                pair("save", 2),
                pair("open", 2),
                pair("body", 1),
                pair("text", 2)
            ]
        );
        assert_eq!(walked[2].parent, Some(1));
        assert_eq!(walked[4].parent, Some(0));
        assert_eq!(walked[5].parent, Some(4));
        // One round of calls per level, not per object.
        assert_eq!(f.row_calls, 3);
    }

    #[test]
    fn known_children_are_not_asked_for() {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &[]);
        f.add("a", ROLE_BUTTON, &[]);
        f.add("b", ROLE_BUTTON, &[]);
        f.rows.get_mut(&h("win")).unwrap().children = Kids::Known(vec![h("a"), h("b")]);
        f.rows.get_mut(&h("a")).unwrap().children = Kids::None;
        f.rows.get_mut(&h("b")).unwrap().children = Kids::None;
        let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        assert_eq!(walked.len(), 3);
        assert_eq!(f.kid_calls, 0);
    }

    #[test]
    fn the_cap_cuts_the_tree_and_says_so() {
        let mut f = Fake::default();
        let kids: Vec<String> = (0..50).map(|i| format!("k{i}")).collect();
        let refs: Vec<&str> = kids.iter().map(String::as_str).collect();
        f.add("win", ROLE_FRAME, &refs);
        for k in &kids {
            f.add(k, ROLE_BUTTON, &[]);
        }
        let (walked, cut) = walk(&h("win"), &mut f, 10).unwrap();
        assert!(cut);
        assert_eq!(walked.len(), 10);
        let (all, cut) = walk(&h("win"), &mut f, 51).unwrap();
        assert!(!cut);
        assert_eq!(all.len(), 51);
    }

    #[test]
    fn a_loop_in_the_tree_ends() {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["a"]);
        f.add("a", ROLE_PANEL, &["b", "a"]);
        f.add("b", ROLE_PANEL, &["win", "a"]);
        let (walked, cut) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        assert!(!cut);
        assert_eq!(
            names(&walked),
            vec![pair("win", 0), pair("a", 1), pair("b", 2)]
        );
    }

    #[test]
    fn objects_that_do_not_answer_drop_out_with_their_children() {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["gone", "ok"]);
        f.add("ok", ROLE_BUTTON, &[]);
        f.kids.insert(h("gone"), vec![h("orphan")]);
        f.add("orphan", ROLE_BUTTON, &[]);
        let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        assert_eq!(names(&walked), vec![pair("win", 0), pair("ok", 1)]);
    }

    #[test]
    fn null_children_are_skipped_and_managed_descendants_not_walked() {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["table"]);
        f.kids
            .get_mut(&h("win"))
            .unwrap()
            .push(Handle::new(":1.7", NULL_PATH));
        f.add("table", ROLE_TABLE, &["cell"]);
        f.rows.get_mut(&h("table")).unwrap().states |= STATE_MANAGES_DESCENDANTS;
        f.add("cell", ROLE_TABLE_CELL, &[]);
        let (walked, cut) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        assert!(!cut);
        assert_eq!(names(&walked), vec![pair("win", 0), pair("table", 1)]);
        // The table is marked for what was left out, and only the table.
        let unread: Vec<Unread> = walked.iter().map(|w| w.unread).collect();
        assert_eq!(unread, vec![Unread::Nothing, Unread::All]);
    }

    /// A window with a list between two buttons. The list has a cell of two
    /// parts and one of its own, and says so when it is asked.
    fn with_a_list(more: bool) -> Fake {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["before", "list", "after"]);
        f.add("before", ROLE_BUTTON, &[]);
        f.add("after", ROLE_BUTTON, &[]);
        f.add("list", ROLE_TABLE, &["never asked for"]);
        f.rows.get_mut(&h("list")).unwrap().states |= STATE_MANAGES_DESCENDANTS;
        f.rows.get_mut(&h("list")).unwrap().ifaces = Ifaces(Ifaces::SELECTION);
        f.add("cell", ROLE_TABLE_CELL, &["icon", "text"]);
        for name in ["icon", "text", "size"] {
            f.add(name, ROLE_TABLE_CELL, &[]);
        }
        for name in ["text", "size"] {
            let cell = f.rows.get_mut(&h(name)).unwrap();
            cell.states |= STATE_SELECTABLE;
            cell.ifaces = Ifaces(Ifaces::ACTION | Ifaces::TEXT);
        }
        let cells = vec![h("cell"), h("size")];
        f.blocks.insert(h("list"), Block { cells, more });
        f
    }

    #[test]
    fn the_cells_that_a_list_tells_are_walked_in_its_place() {
        for (more, unread) in [(true, Unread::Some), (false, Unread::Nothing)] {
            let mut f = with_a_list(more);
            let (walked, cut) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
            assert!(!cut);
            let told = [
                ("win", 0),
                ("before", 1),
                ("list", 1),
                ("cell", 2),
                ("icon", 3),
                ("text", 3),
                ("size", 2),
                ("after", 1),
            ];
            assert_eq!(names(&walked), told.map(|(n, d)| pair(n, d)));
            for w in &walked {
                let list = w.row.name == "list";
                let left_out = if list { unread } else { Unread::Nothing };
                assert_eq!(w.unread, left_out, "{}", w.row.name);
                let cell = ["cell", "icon", "text", "size"].contains(&w.row.name.as_str());
                assert_eq!(w.cell, cell, "{}", w.row.name);
            }
            // Its cells offer less than other elements like them.
            let facts = all_facts(&walked, false);
            let selects = walked.iter().zip(&facts).filter(|(_, f)| f.can_select);
            assert_eq!(selects.count(), 0);
            let presses = walked.iter().zip(&facts).filter(|(_, f)| f.can_invoke);
            let presses: Vec<&str> = presses.map(|(w, _)| w.row.name.as_str()).collect();
            assert_eq!(presses, ["text", "size"]);
        }
    }

    /// Only a part of the window that takes the focus, is large enough and
    /// tells nothing at all is taken for a view that keeps to itself.
    #[test]
    fn a_view_that_tells_nothing_of_what_it_shows_is_known() {
        type Change = fn(&mut Fake, &mut Extra);
        let flagged = |change: Change| {
            let mut f = Fake::default();
            f.add("win", ROLE_FRAME, &["scrolls"]);
            f.add("scrolls", ROLE_SCROLL_PANE, &["view", "bar"]);
            f.add("view", ROLE_PANEL, &[]);
            f.add("bar", ROLE_SCROLL_BAR, &[]);
            f.add("icon", ROLE_ICON, &[]);
            for name in ["win", "scrolls", "view"] {
                let row = f.rows.get_mut(&h(name)).unwrap();
                row.states |= STATE_FOCUSABLE;
                row.name.clear();
            }
            let place = Extra {
                rect: Some(Rect::new(0, 0, 400, 300)),
                ..Extra::default()
            };
            let mut view = place.clone();
            change(&mut f, &mut view);
            let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
            let mut extras = vec![place; walked.len()];
            let at = walked.iter().position(|w| w.handle == h("view")).unwrap();
            extras[at] = view;
            let views = tell_nothing(&walked, &extras).into_iter();
            let views = views.map(|i| walked[i].handle.clone());
            views.collect::<Vec<_>>() == [h("view")]
        };
        fn row(f: &mut Fake) -> &mut Row {
            f.rows.get_mut(&h("view")).unwrap()
        }
        assert!(flagged(|_, _| {}));
        let tells: [Change; 9] = [
            |f, _| row(f).name = "Drawing".into(),
            |f, _| row(f).states &= !STATE_FOCUSABLE,
            |f, _| row(f).states &= !STATE_SHOWING,
            |f, _| row(f).ifaces.0 |= Ifaces::TEXT,
            |f, _| row(f).ifaces.0 |= Ifaces::VALUE,
            |f, _| row(f).ifaces.0 |= Ifaces::ACTION,
            |f, _| row(f).ifaces.0 |= Ifaces::SELECTION,
            |f, _| f.kids.get_mut(&h("view")).unwrap().push(h("icon")),
            |_, view| view.rect = Some(Rect::new(0, 0, 400, VIEW - 1)),
        ];
        for (i, change) in tells.into_iter().enumerate() {
            assert!(!flagged(change), "change {i}");
        }
        assert!(!flagged(|_, view| view.rect = None));
    }

    #[test]
    fn only_a_table_that_shows_is_asked_for_its_cells() {
        let asked = |role: u32, states: u64| {
            let mut f = with_a_list(false);
            let list = f.rows.get_mut(&h("list")).unwrap();
            (list.role, list.states) = (role, states);
            let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
            (f.lists_asked.len(), walked[2].unread)
        };
        let manages = LIVE | STATE_MANAGES_DESCENDANTS;
        assert_eq!(asked(ROLE_TABLE, manages), (1, Unread::Nothing));
        assert_eq!(asked(ROLE_TREE_TABLE, manages), (1, Unread::Nothing));
        assert_eq!(asked(ROLE_LIST, manages), (0, Unread::All));
        assert_eq!(
            asked(ROLE_TABLE, STATE_MANAGES_DESCENDANTS),
            (0, Unread::All)
        );
        // Any other table is read through its children, as ever.
        assert_eq!(asked(ROLE_TABLE, LIVE), (0, Unread::Nothing));
    }

    #[test]
    fn cells_count_towards_the_most_elements_of_a_window() {
        let mut f = with_a_list(false);
        // Beside the list is a pane, so both are asked for at one time. What
        // comes first in the window is kept.
        f.add("after", ROLE_PANEL, &["last"]);
        f.add("last", ROLE_BUTTON, &[]);
        let (walked, cut) = walk(&h("win"), &mut f, 6).unwrap();
        assert!(cut);
        let kept: Vec<&str> = walked.iter().map(|w| w.row.name.as_str()).collect();
        assert_eq!(kept, ["win", "before", "list", "cell", "size", "after"]);
    }

    #[test]
    fn a_table_that_manages_no_cells_has_nothing_left_out() {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["table"]);
        f.add("table", ROLE_TABLE, &[]);
        let table = f.rows.get_mut(&h("table")).unwrap();
        table.states |= STATE_MANAGES_DESCENDANTS;
        table.children = Kids::None;
        let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        assert!(walked.iter().all(|w| w.unread == Unread::Nothing));
    }

    #[test]
    fn only_a_default_button_that_shows_and_is_disabled_makes_enter_wait() {
        // The states of the Open button of the GTK 3 file chooser, read on
        // 2026-12-24 before and after a path was typed.
        let on = STATE_ENABLED | STATE_SENSITIVE | STATE_SHOWING | STATE_VISIBLE;
        let off = STATE_SHOWING | STATE_VISIBLE;
        let waits = |role: u32, states: u64| {
            let mut f = Fake::default();
            f.add("win", ROLE_FRAME, &["open"]);
            f.add("open", role, &[]);
            f.rows.get_mut(&h("open")).unwrap().states = states;
            let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
            default_is_off(&walked)
        };
        assert!(waits(ROLE_BUTTON, off | STATE_IS_DEFAULT));
        assert!(!waits(ROLE_BUTTON, on | STATE_IS_DEFAULT));
        assert!(!waits(ROLE_BUTTON, off));
        assert!(!waits(ROLE_BUTTON, STATE_IS_DEFAULT), "it does not show");
    }

    #[test]
    fn a_row_that_tells_late_is_selected_by_its_list() {
        // The list of zenity 4.0.1 with GTK 4.14.5, as read on 2026-12-24: the
        // row that is selected says so, and a row whose selection has never
        // changed says nothing about selection. The list selects each of them
        // when it is asked.
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["list", "box"]);
        f.add("list", ROLE_LIST, &["apple", "banana", "label"]);
        f.add("apple", ROLE_TABLE_ROW, &[]);
        f.add("banana", ROLE_TABLE_ROW, &[]);
        f.add("label", ROLE_LABEL, &[]);
        f.add("box", ROLE_PANEL, &["item"]);
        f.add("item", ROLE_LIST_ITEM, &[]);
        f.rows.get_mut(&h("list")).unwrap().ifaces = Ifaces(Ifaces::COMPONENT | Ifaces::SELECTION);
        f.rows.get_mut(&h("apple")).unwrap().states |= STATE_SELECTABLE | STATE_SELECTED;
        let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        let of = |facts: &[Facts], name: &str| {
            let at = walked.iter().position(|w| w.row.name == name).unwrap();
            facts[at]
        };

        // A program whose rows say at once what they are: nothing is added.
        let told = all_facts(&walked, false);
        assert!(of(&told, "apple").can_select);
        assert!(!of(&told, "banana").can_select);
        assert_eq!(of(&told, "banana").selected, None);

        let late = all_facts(&walked, true);
        assert!(of(&late, "banana").can_select);
        assert!(of(&late, "banana").selected_by_parent);
        assert_eq!(of(&late, "banana").selected, Some(false));
        assert_eq!(of(&late, "apple").selected, Some(true));
        // Only a row, and only one whose parent selects.
        assert!(!of(&late, "label").can_select);
        assert!(!of(&late, "item").can_select);
        assert!(!of(&late, "list").can_select);
    }

    #[test]
    fn a_deadline_ends_the_walk_with_its_error() {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["a"]);
        f.add("a", ROLE_BUTTON, &[]);
        f.fail_after = Some(1);
        let err = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap_err();
        assert_eq!(err.code, deskhawk_core::ErrorCode::Timeout);
    }

    #[test]
    fn reads_are_planned_from_facts() {
        let mut f = Fake::default();
        f.add(
            "win",
            ROLE_FRAME,
            &["user", "pass", "para", "named", "hidden", "bar"],
        );
        f.add("user", ROLE_ENTRY, &[]);
        f.add("pass", ROLE_PASSWORD_TEXT, &[]);
        f.add("para", ROLE_PARAGRAPH, &[]);
        f.add("named", ROLE_PARAGRAPH, &[]);
        f.add("hidden", ROLE_ENTRY, &[]);
        f.add("bar", ROLE_PROGRESS_BAR, &[]);
        let text = Ifaces(Ifaces::COMPONENT | Ifaces::TEXT | Ifaces::EDITABLE_TEXT);
        for n in ["user", "pass", "para", "named", "hidden"] {
            f.rows.get_mut(&h(n)).unwrap().ifaces = text;
        }
        f.rows.get_mut(&h("user")).unwrap().states |= STATE_EDITABLE;
        f.rows.get_mut(&h("pass")).unwrap().states |= STATE_EDITABLE;
        f.rows.get_mut(&h("para")).unwrap().name = String::new();
        f.rows.get_mut(&h("hidden")).unwrap().states = STATE_ENABLED;
        f.rows.get_mut(&h("bar")).unwrap().ifaces = Ifaces(Ifaces::COMPONENT | Ifaces::VALUE);

        let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        let facts = all_facts(&walked, false);
        let needs = plan_reads(&walked, &facts);
        let by_name: HashMap<&str, Need> = walked
            .iter()
            .map(|w| w.handle.path.trim_start_matches("/a/"))
            .zip(needs.iter().copied())
            .collect();
        assert_eq!(
            by_name["user"],
            Need {
                rect: true,
                text: true,
                number: false
            }
        );
        // The password field: its rectangle, and nothing that holds its text.
        assert_eq!(
            by_name["pass"],
            Need {
                rect: true,
                text: false,
                number: false
            }
        );
        // A nameless paragraph is read; a named one is not.
        assert!(by_name["para"].text);
        assert!(!by_name["named"].text);
        assert_eq!(by_name["hidden"], Need::default());
        assert_eq!(
            by_name["bar"],
            Need {
                rect: true,
                text: false,
                number: true
            }
        );
    }

    #[test]
    fn text_reads_stop_at_the_budget() {
        let mut f = Fake::default();
        let kids: Vec<String> = (0..MAX_TEXT_READS + 25).map(|i| format!("p{i}")).collect();
        let refs: Vec<&str> = kids.iter().map(String::as_str).collect();
        f.add("win", ROLE_FRAME, &refs);
        for k in &kids {
            f.add(k, ROLE_ENTRY, &[]);
            f.rows.get_mut(&h(k)).unwrap().ifaces = Ifaces(Ifaces::TEXT);
        }
        let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        let needs = plan_reads(&walked, &all_facts(&walked, false));
        assert_eq!(needs.iter().filter(|n| n.text).count(), MAX_TEXT_READS);
    }

    #[test]
    fn nodes_are_built_with_the_window_as_the_frame() {
        let mut f = Fake::default();
        f.add("win", ROLE_FRAME, &["list"]);
        f.add("list", ROLE_LIST, &["item", "far"]);
        f.add("item", ROLE_LIST_ITEM, &[]);
        f.add("far", ROLE_LIST_ITEM, &[]);
        f.rows.get_mut(&h("list")).unwrap().ifaces = Ifaces(Ifaces::COMPONENT | Ifaces::SELECTION);
        f.rows.get_mut(&h("item")).unwrap().states |= STATE_SELECTABLE | STATE_SELECTED;
        f.rows.get_mut(&h("far")).unwrap().states |= STATE_SELECTABLE;
        let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
        let facts = all_facts(&walked, false);
        let extras = vec![
            Extra {
                rect: Some(Rect::new(0, 0, 400, 300)),
                ..Default::default()
            },
            Extra {
                rect: Some(Rect::new(0, 30, 400, 270)),
                ..Default::default()
            },
            Extra {
                rect: Some(Rect::new(0, 30, 400, 20)),
                ..Default::default()
            },
            Extra {
                rect: Some(Rect::new(0, 900, 400, 20)),
                ..Default::default()
            },
        ];
        // The toolkit reported window-relative positions; the window sits at 100,50.
        let nodes = build_nodes(&walked, &facts, &extras, (100, 50));
        assert_eq!(nodes[0].rect, Rect::new(100, 50, 400, 300));
        assert!(!nodes[0].offscreen);
        assert_eq!(nodes[2].rect, Rect::new(100, 80, 400, 20));
        assert!(nodes[2].can_select);
        assert_eq!(nodes[2].selected, Some(true));
        assert!(!nodes[2].offscreen);
        // Scrolled out below the window's edge.
        assert!(nodes[3].offscreen);
        assert_eq!(
            deskhawk_scene::scene::role_name(nodes[1].control_type),
            "list"
        );
    }

    /// A window that is smaller than its menus: they open past its edges.
    #[test]
    fn what_is_in_a_menu_counts_wherever_it_lies() {
        // GTK hangs the items below the item in the bar, Qt puts the menu
        // itself between the two.
        for popup in [false, true] {
            let mut f = Fake::default();
            f.add("win", ROLE_FRAME, &["bar", "button"]);
            f.add("bar", ROLE_MENU_BAR, &["file", "help"]);
            let below: &[&str] = if popup { &["menu"] } else { &["print", "more"] };
            let role = if popup { ROLE_MENU_ITEM } else { ROLE_MENU };
            f.add("file", role, below);
            f.add("menu", ROLE_POPUP_MENU, &["print", "more"]);
            f.add("print", ROLE_MENU_ITEM, &["label"]);
            f.add("label", ROLE_LABEL, &[]);
            f.add("more", ROLE_MENU_ITEM, &[]);
            f.add("help", ROLE_MENU_ITEM, &[]);
            f.add("button", ROLE_BUTTON, &[]);
            f.rows.get_mut(&h("more")).unwrap().states = STATE_ENABLED | STATE_SENSITIVE;
            let (walked, _) = walk(&h("win"), &mut f, MAX_ELEMENTS).unwrap();
            let rects = |name: &str| match name {
                "win" => Rect::new(100, 100, 360, 62),
                "bar" | "file" => Rect::new(100, 120, 40, 20),
                "help" => Rect::new(900, 120, 40, 20),
                // Below the window, and the button is scrolled out there.
                _ => Rect::new(100, 200, 80, 20),
            };
            let extras: Vec<Extra> = walked
                .iter()
                .map(|w| Extra {
                    rect: Some(rects(&w.row.name)),
                    ..Default::default()
                })
                .collect();
            let nodes = build_nodes(&walked, &all_facts(&walked, false), &extras, (0, 0));
            let hidden: Vec<&str> = nodes
                .iter()
                .filter(|n| n.offscreen)
                .map(|n| n.name.as_str())
                .collect();
            // An item that is not showing stays hidden, and so does one of
            // the bar itself that is past the edge.
            assert_eq!(hidden, ["more", "help", "button"], "popup {popup}");
        }
    }
}
