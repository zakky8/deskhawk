//! The scene model. Pure Rust: no operating-system calls, so everything here
//! is unit-tested without a desktop.
//!
//! A read of one window arrives as a flat list of [`RawNode`]s in document
//! order (parents before children). This module turns them into
//! [`Element`]s, gives each a stable ref, filters them for `see`, and diffs
//! two reads into timeline changes.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use deskhawk_core::{ChangeKind, Element, Rect, Scope, Step};
use deskhawk_core::{CONTENTS_NOT_TOLD, MORE_ROWS_NOT_READ, ROWS_NOT_READ};

/// A runtime id as UI Automation reports it. Empty when the provider gave none.
pub type RuntimeId = Vec<i32>;

/// More changes than this in one diff collapse into one `Rebuilt` entry.
pub const REBUILD_THRESHOLD: usize = 40;

/// State word of a button that closes the whole window: the one in the
/// window's own title bar, not a "Close" inside the window.
pub const CLOSES_WINDOW: &str = "closes_window";

/// One element exactly as the OS read produced it, before it gets a ref.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawNode {
    pub runtime_id: RuntimeId,
    /// UI Automation control type id (50000 is a button, and so on).
    pub control_type: i32,
    pub name: String,
    /// Never set for password elements; [`build_elements`] drops it again.
    pub value: Option<String>,
    pub rect: Rect,
    /// The window itself is 0.
    pub depth: u16,
    pub enabled: bool,
    pub focused: bool,
    pub offscreen: bool,
    pub password: bool,
    pub aid: String,
    pub class_name: String,
    /// 0 off, 1 on, 2 mixed. `None` without a toggle pattern.
    pub toggle: Option<i32>,
    /// 0 collapsed, 1 expanded, 2 partly expanded, 3 leaf. `None` without the pattern.
    pub expand: Option<i32>,
    /// `None` without a selection-item pattern.
    pub selected: Option<bool>,
    pub can_invoke: bool,
    pub can_set: bool,
    pub can_toggle: bool,
    pub can_expand: bool,
    pub can_select: bool,
    pub can_scroll: bool,
    /// The close button of the window's own title bar.
    pub closes_window: bool,
}

/// The role name for a UI Automation control type id.
pub fn role_name(control_type: i32) -> &'static str {
    match control_type {
        50000 => "button",
        50002 => "checkbox",
        50003 => "combobox",
        50004 => "edit",
        50005 => "link",
        50006 => "image",
        50007 => "listitem",
        50008 => "list",
        50009 => "menu",
        50010 => "menubar",
        50011 => "menuitem",
        50012 => "progressbar",
        50013 => "radiobutton",
        50014 => "scrollbar",
        50015 => "slider",
        50016 => "spinner",
        50017 => "statusbar",
        50018 => "tab",
        50019 => "tabitem",
        50020 => "text",
        50021 => "toolbar",
        50022 => "tooltip",
        50023 => "tree",
        50024 => "treeitem",
        50026 => "group",
        50027 => "thumb",
        50028 => "datagrid",
        50029 => "dataitem",
        50030 => "document",
        50031 => "splitbutton",
        50032 => "window",
        50033 => "pane",
        50034 => "header",
        50035 => "headeritem",
        50036 => "table",
        50037 => "titlebar",
        50038 => "separator",
        // 50001 calendar, 50025 custom, 50039 semantic zoom, 50040 app bar
        // and anything newer have no name of their own in the contract.
        _ => "custom",
    }
}

/// The key each node is remembered by across reads.
///
/// It is the runtime id when the provider gave one. A node without one gets
/// a key made from its position in the tree, and a runtime id that appears
/// twice in one read gets a counter appended, so keys are unique in a read.
pub fn node_keys(nodes: &[RawNode]) -> Vec<RuntimeId> {
    let mut keys: Vec<RuntimeId> = Vec::with_capacity(nodes.len());
    let mut seen: HashSet<RuntimeId> = HashSet::with_capacity(nodes.len());
    // child_counter[d] = how many nodes of depth d were seen under the current parent.
    let mut child_counter: Vec<i32> = Vec::new();
    let mut path: Vec<i32> = Vec::new();
    for n in nodes {
        let d = n.depth as usize;
        child_counter.truncate(d + 1);
        while child_counter.len() <= d {
            child_counter.push(0);
        }
        let ordinal = child_counter[d];
        child_counter[d] += 1;
        path.truncate(d);
        while path.len() < d {
            path.push(0);
        }
        path.push(ordinal);

        let mut key = if n.runtime_id.is_empty() {
            let mut k = Vec::with_capacity(path.len() + 2);
            k.push(i32::MIN);
            k.push(n.control_type);
            k.extend_from_slice(&path);
            k
        } else {
            n.runtime_id.clone()
        };
        let mut dup = 0;
        while seen.contains(&key) {
            dup += 1;
            if dup == 1 {
                key.push(i32::MIN + 1);
                key.push(dup);
            } else if let Some(last) = key.last_mut() {
                *last = dup;
            }
        }
        seen.insert(key.clone());
        keys.push(key);
    }
    keys
}

/// What each node looks like apart from its runtime id: its kind, name, the
/// app's own id, depth, size, and place relative to the window's corner. Two
/// reads of an unchanged control give the same value.
pub fn node_prints(nodes: &[RawNode]) -> Vec<u64> {
    let origin = nodes
        .first()
        .map(|n| (n.rect.x, n.rect.y))
        .unwrap_or((0, 0));
    nodes
        .iter()
        .map(|n| {
            let mut hasher = DefaultHasher::new();
            (n.control_type, &n.name, &n.aid, &n.class_name, n.depth).hash(&mut hasher);
            (n.rect.w, n.rect.h, n.rect.x - origin.0, n.rect.y - origin.1).hash(&mut hasher);
            hasher.finish()
        })
        .collect()
}

/// What a ref string points at right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefState {
    /// The element is in the model of this window.
    Live { window: u64, number: u64 },
    /// The ref was handed out once and its element is gone.
    Stale,
    /// No such ref was ever handed out, or the text is not a ref.
    Unknown,
}

/// Refs for every element the engine has read. One counter for the whole
/// engine; a ref stays with its runtime id for as long as the element keeps
/// appearing in reads of its window.
#[derive(Debug, Default)]
pub struct Refs {
    issued: u64,
    /// Per window: key to (ref number, print).
    windows: HashMap<u64, HashMap<RuntimeId, (u64, u64)>>,
    owner: HashMap<u64, u64>,
    /// The windows whose elements keep their refs while they are gone, once
    /// for each step that asked for it.
    held: Vec<u64>,
}

impl Refs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Until [`Refs::release`], an element of this window that is missing in
    /// a read keeps its ref, for when it is there again: a read can end
    /// early, and an open menu can hide a part of its window. For a step
    /// that compares what was read before and after it.
    pub fn hold(&mut self, window: u64) {
        self.held.push(window);
    }

    /// The next read forgets again what it does not find.
    pub fn release(&mut self, window: u64) {
        if let Some(at) = self.held.iter().position(|w| *w == window) {
            self.held.swap_remove(at);
        }
    }

    /// Give every node of a fresh read of `window` its ref number. `keys`
    /// come from [`node_keys`] and `prints` from [`node_prints`].
    ///
    /// Known keys keep their number. An app can also drop a control and
    /// build the same one again under a new runtime id: when exactly one
    /// control left and exactly one arrived with the same print, it keeps
    /// its number too. Refs of elements that are no longer in the window are
    /// forgotten, so using them reports a stale ref.
    pub fn assign(&mut self, window: u64, keys: &[RuntimeId], prints: &[u64]) -> Vec<u64> {
        let print_of = |i: usize| prints.get(i).copied().unwrap_or(0);
        let mut old = self.windows.remove(&window).unwrap_or_default();
        let mut next: HashMap<RuntimeId, (u64, u64)> = HashMap::with_capacity(keys.len());
        let mut out = vec![0u64; keys.len()];
        let mut arrived: Vec<usize> = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            match old.remove(key) {
                Some((number, _)) => {
                    next.insert(key.clone(), (number, print_of(i)));
                    out[i] = number;
                }
                None => arrived.push(i),
            }
        }

        let mut left: HashMap<u64, Vec<u64>> = HashMap::new();
        for (number, print) in old.values() {
            left.entry(*print).or_default().push(*number);
        }
        let mut arrivals: HashMap<u64, usize> = HashMap::new();
        for &i in &arrived {
            *arrivals.entry(print_of(i)).or_default() += 1;
        }
        let mut kept: HashSet<u64> = HashSet::new();
        for i in arrived {
            let print = print_of(i);
            let same_control = match left.get(&print) {
                Some(numbers) if numbers.len() == 1 && arrivals.get(&print) == Some(&1) => {
                    Some(numbers[0])
                }
                _ => None,
            };
            let number = match same_control {
                Some(number) => {
                    kept.insert(number);
                    number
                }
                None => {
                    self.issued += 1;
                    self.owner.insert(self.issued, window);
                    self.issued
                }
            };
            next.insert(keys[i].clone(), (number, print));
            out[i] = number;
        }
        let held = self.held.contains(&window);
        for (key, (number, print)) in old {
            if held && !kept.contains(&number) {
                next.insert(key, (number, print));
            } else if !kept.contains(&number) {
                self.owner.remove(&number);
            }
        }
        self.windows.insert(window, next);
        out
    }

    /// Forget every ref of a window (it closed or left the model cache).
    pub fn forget_window(&mut self, window: u64) {
        if let Some(old) = self.windows.remove(&window) {
            for (number, _) in old.into_values() {
                self.owner.remove(&number);
            }
        }
    }

    /// The highest ref number handed out so far.
    pub fn issued(&self) -> u64 {
        self.issued
    }

    pub fn lookup(&self, r: &str) -> RefState {
        match parse_ref(r) {
            None => RefState::Unknown,
            Some(number) => match self.owner.get(&number) {
                Some(window) => RefState::Live {
                    window: *window,
                    number,
                },
                None if number >= 1 && number <= self.issued => RefState::Stale,
                None => RefState::Unknown,
            },
        }
    }
}

/// "e12" to 12. Anything else is `None`.
pub fn parse_ref(r: &str) -> Option<u64> {
    let digits = r.strip_prefix('e')?;
    if digits.is_empty() || digits.len() > 18 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

pub fn ref_string(number: u64) -> String {
    format!("e{number}")
}

/// Turn raw nodes and their ref numbers into elements. The value of a
/// password element is dropped here whatever the reader put in the node.
pub fn build_elements(nodes: &[RawNode], numbers: &[u64]) -> Vec<Element> {
    nodes
        .iter()
        .zip(numbers.iter())
        .map(|(n, number)| {
            let mut states = Vec::new();
            match n.toggle {
                Some(1) => states.push("checked".to_string()),
                Some(0) => states.push("unchecked".to_string()),
                Some(_) => states.push("mixed".to_string()),
                None => {}
            }
            match n.expand {
                Some(0) => states.push("collapsed".to_string()),
                Some(1) | Some(2) => states.push("expanded".to_string()),
                _ => {}
            }
            if n.selected == Some(true) {
                states.push("selected".to_string());
            }
            if n.closes_window {
                states.push(CLOSES_WINDOW.to_string());
            }
            let mut actions = Vec::new();
            for (on, name) in [
                (n.can_invoke, "invoke"),
                (n.can_set, "set"),
                (n.can_toggle, "toggle"),
                (n.can_expand, "expand"),
                (n.can_select, "select"),
                (n.can_scroll, "scroll"),
            ] {
                if on {
                    actions.push(name.to_string());
                }
            }
            Element {
                r: ref_string(*number),
                role: role_name(n.control_type).to_string(),
                name: n.name.clone(),
                value: if n.password { None } else { n.value.clone() },
                rect: n.rect,
                depth: n.depth,
                enabled: n.enabled,
                focused: n.focused,
                offscreen: n.offscreen,
                password: n.password,
                states,
                actions,
                aid: n.aid.clone(),
            }
        })
        .collect()
}

/// Does pressing this element close the whole window?
pub fn closes_window(e: &Element) -> bool {
    e.states.iter().any(|s| s == CLOSES_WINDOW)
}

/// Why this step is not run on this element: it would close the whole
/// window, most likely in place of something inside it. `chord` is the
/// system's own for closing a window on purpose.
pub fn close_refusal(step: &Step, e: &Element, window: u64, chord: &str) -> Option<String> {
    let presses = matches!(
        step,
        Step::Invoke { .. } | Step::Click { .. } | Step::Drag { .. }
    );
    (presses && closes_window(e)).then(|| close_note(&e.r, window, chord))
}

/// Says that `what`, the ref of an element or a point, closes its window,
/// and how to do that on purpose.
pub fn close_note(what: &str, window: u64, chord: &str) -> String {
    format!(
        "{what} closes the whole window; to do that on purpose: focus 0x{window:x}, then key {chord}"
    )
}

/// The element that closes the whole window, when this point lies on it.
pub fn close_at(all: &[Element], x: i32, y: i32) -> Option<&Element> {
    all.iter()
        .find(|e| closes_window(e) && !e.offscreen && e.rect.contains(x, y))
}

/// Does this show something that is not among the elements: rows, or all of
/// what is in it?
pub fn leaves_something_out(e: &Element) -> bool {
    let words = [ROWS_NOT_READ, MORE_ROWS_NOT_READ, CONTENTS_NOT_TOLD];
    e.states.iter().any(|s| words.contains(&s.as_str()))
}

/// Does the element count as interactive by itself?
fn is_control(e: &Element) -> bool {
    !e.actions.is_empty() || e.focused || e.role == "edit"
}

/// For every element, the index of its previous and next sibling in a flat
/// document-order list.
fn siblings(all: &[Element]) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
    let mut prev = vec![None; all.len()];
    let mut next = vec![None; all.len()];
    let mut last_at_depth: Vec<Option<usize>> = Vec::new();
    for (i, e) in all.iter().enumerate() {
        let d = e.depth as usize;
        last_at_depth.truncate(d + 1);
        while last_at_depth.len() <= d {
            last_at_depth.push(None);
        }
        if let Some(j) = last_at_depth[d] {
            prev[i] = Some(j);
            next[j] = Some(i);
        }
        last_at_depth[d] = Some(i);
    }
    (prev, next)
}

/// Apply `scope`, the off-screen switch and `max` to a window's elements.
/// Returns the kept elements in document order and whether more matched
/// than `max` allowed.
///
/// The rules:
/// - `All` keeps every element.
/// - `Text` keeps elements with a name or a non-empty value.
/// - `Interactive` keeps an element when it has at least one action, or it
///   has keyboard focus, or it is an edit, or what it shows is not read; and it
///   keeps a named `text` element when the sibling just before or just after
///   it is one of those (that is how a label sits beside its control).
/// - With `offscreen` false, elements scrolled out of view are left out.
pub fn filter(all: &[Element], scope: Scope, max: usize, offscreen: bool) -> (Vec<Element>, bool) {
    let (prev, next) = match scope {
        Scope::Interactive => siblings(all),
        _ => (Vec::new(), Vec::new()),
    };
    let mut out = Vec::new();
    let mut matched = 0usize;
    for (i, e) in all.iter().enumerate() {
        if !offscreen && e.offscreen {
            continue;
        }
        let keep = match scope {
            Scope::All => true,
            Scope::Text => !e.name.is_empty() || e.value.as_deref().is_some_and(|v| !v.is_empty()),
            Scope::Interactive => {
                is_control(e)
                    || leaves_something_out(e)
                    || (e.role == "text"
                        && !e.name.is_empty()
                        && (prev[i].is_some_and(|j| is_control(&all[j]))
                            || next[i].is_some_and(|j| is_control(&all[j]))))
            }
        };
        if keep {
            matched += 1;
            if out.len() < max {
                out.push(e.clone());
            }
        }
    }
    let truncated = matched > out.len();
    (out, truncated)
}

/// The states that can change while the element stays what it is.
fn changing_states(e: &Element) -> Vec<&str> {
    let words = e.states.iter().map(String::as_str);
    words.filter(|s| *s != CLOSES_WINDOW).collect()
}

fn rect_text(r: &Rect) -> String {
    format!("{},{} {}x{}", r.x, r.y, r.w, r.h)
}

fn shifted(r: &Rect, origin: (i32, i32)) -> Rect {
    Rect::new(r.x - origin.0, r.y - origin.1, r.w, r.h)
}

/// The changes between two reads of one window.
///
/// Elements are matched by ref. Rectangles are compared relative to the
/// window's own corner (`old_origin`, `new_origin`), so dragging a window
/// across the screen is not a change of every element in it. A password
/// element has no value in the model, so none can appear here.
/// [`CLOSES_WINDOW`] says what a button is, not what happened to it, and a
/// busy app can leave it out of one read, so it never makes a change.
///
/// A diff with more than [`REBUILD_THRESHOLD`] entries collapses into one
/// `Rebuilt` entry.
pub fn diff(
    old: &[Element],
    new: &[Element],
    old_origin: (i32, i32),
    new_origin: (i32, i32),
) -> Vec<ChangeKind> {
    let old_by_ref: HashMap<&str, &Element> = old.iter().map(|e| (e.r.as_str(), e)).collect();
    let new_refs: HashSet<&str> = new.iter().map(|e| e.r.as_str()).collect();

    let mut removed = Vec::new();
    for e in old {
        if !new_refs.contains(e.r.as_str()) {
            removed.push(ChangeKind::ElementRemoved {
                r: e.r.clone(),
                role: e.role.clone(),
                name: e.name.clone(),
            });
        }
    }

    let mut added = Vec::new();
    let mut changed = Vec::new();
    let mut changed_elements = 0usize;
    let mut focus_gained: Option<&Element> = None;
    let mut focus_lost: Option<&Element> = None;
    for e in new {
        let Some(o) = old_by_ref.get(e.r.as_str()) else {
            if e.focused {
                focus_gained = Some(e);
            }
            added.push(ChangeKind::ElementAdded { element: e.clone() });
            continue;
        };
        let before = changed.len();
        let mut push = |field: &str, from: String, to: String| {
            changed.push(ChangeKind::ElementChanged {
                r: e.r.clone(),
                role: e.role.clone(),
                name: e.name.clone(),
                field: field.to_string(),
                from,
                to,
            });
        };
        if o.name != e.name {
            push("name", o.name.clone(), e.name.clone());
        }
        if !e.password && !o.password && o.value != e.value {
            push(
                "value",
                o.value.clone().unwrap_or_default(),
                e.value.clone().unwrap_or_default(),
            );
        }
        if o.enabled != e.enabled {
            push("enabled", o.enabled.to_string(), e.enabled.to_string());
        }
        let (so, sn) = (changing_states(o), changing_states(e));
        if so != sn {
            push("states", so.join(","), sn.join(","));
        }
        let (ro, rn) = (shifted(&o.rect, old_origin), shifted(&e.rect, new_origin));
        if ro != rn {
            push("rect", rect_text(&o.rect), rect_text(&e.rect));
        }
        if changed.len() > before {
            changed_elements += 1;
        }
        if e.focused && !o.focused {
            focus_gained = Some(e);
        } else if !e.focused && o.focused {
            focus_lost = Some(e);
        }
    }

    let mut focus = Vec::new();
    match (focus_gained, focus_lost) {
        (Some(e), _) => {
            focus.push(ChangeKind::FocusMoved {
                r: e.r.clone(),
                role: e.role.clone(),
                name: e.name.clone(),
            });
        }
        (None, Some(e)) => focus.push(ChangeKind::ElementChanged {
            r: e.r.clone(),
            role: e.role.clone(),
            name: e.name.clone(),
            field: "focused".to_string(),
            from: "true".to_string(),
            to: "false".to_string(),
        }),
        (None, None) => {}
    }

    let total = removed.len() + added.len() + changed.len() + focus.len();
    if total > REBUILD_THRESHOLD {
        return vec![ChangeKind::Rebuilt {
            added: added.len(),
            removed: removed.len(),
            changed: changed_elements,
        }];
    }
    let mut out = Vec::with_capacity(total);
    out.extend(removed);
    out.extend(added);
    out.extend(changed);
    out.extend(focus);
    out
}

/// Is the element of this ref part of the window's standard title bar?
///
/// The buttons of that bar are known by their ids when the window is read.
/// An app that draws over the bar leaves them a place where another button
/// is now, so what is at that place says nothing about them.
pub fn in_standard_bar(elements: &[Element], r: &str) -> bool {
    let mut in_bar = false;
    for e in elements {
        if e.depth <= 1 {
            in_bar = e.depth == 1 && e.role == "titlebar";
        }
        if e.r == r {
            return in_bar && e.depth > 1;
        }
    }
    false
}

/// Does a read hold anything a caller could use?
///
/// An app that draws its own content, or a browser window whose page tree
/// is not built yet, still answers with its window, the frame's title bar
/// and a few bare panes. That is a tree in name only. This is true when at
/// least one element is something else: a control, a text, a list, a
/// document. The title bar and what is inside it do not count.
pub fn worth_using(elements: &[Element]) -> bool {
    let mut titlebar_depth: Option<u16> = None;
    for e in elements {
        if let Some(depth) = titlebar_depth {
            if e.depth > depth {
                continue;
            }
            titlebar_depth = None;
        }
        match e.role.as_str() {
            "titlebar" => titlebar_depth = Some(e.depth),
            "window" | "pane" => {}
            _ => return true,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::{MouseButton, Target};

    #[test]
    fn a_frame_and_bare_panes_are_not_worth_using() {
        let mut refs = Refs::new();
        // A browser window before its page tree exists: nested panes only.
        let stub = [
            node(&[1, 0], 50032, "Some page", 0),
            node(&[1, 1], 50033, "", 1),
            node(&[1, 2], 50033, "Legacy Window", 2),
        ];
        assert!(!worth_using(&build(&mut refs, 1, &stub)));
        // A self-drawn app with a standard frame: title bar, its buttons, one pane.
        let framed = [
            node(&[2, 0], 50032, "Game", 0),
            node(&[2, 1], 50037, "", 1),
            node(&[2, 2], 50000, "Minimize", 2),
            node(&[2, 3], 50000, "Close", 2),
            node(&[2, 4], 50033, "", 1),
        ];
        assert!(!worth_using(&build(&mut refs, 2, &framed)));
        // The same with one real control after the title bar.
        let mut real = framed.to_vec();
        real.push(node(&[2, 5], 50000, "Play", 2));
        assert!(worth_using(&build(&mut refs, 2, &real)));
        assert!(worth_using(&build(&mut refs, 3, &sample())));
        assert!(!worth_using(&[]));
    }

    #[test]
    fn only_what_is_under_the_standard_title_bar_is_part_of_it() {
        let mut refs = Refs::new();
        let nodes = [
            node(&[4, 0], 50032, "Editor", 0),
            node(&[4, 1], 50037, "", 1),
            node(&[4, 2], 50000, "Maximize", 2),
            node(&[4, 3], 50000, "Close", 2),
            node(&[4, 4], 50033, "", 1),
            // The app's own button, drawn where the bar was.
            node(&[4, 5], 50000, "Close", 2),
        ];
        let all = build(&mut refs, 4, &nodes);
        let part: Vec<bool> = all.iter().map(|e| in_standard_bar(&all, &e.r)).collect();
        assert_eq!(part, [false, false, true, true, false, false]);
        assert!(!in_standard_bar(&all, "e999"));
        assert!(!in_standard_bar(&[], "e1"));
    }

    fn node(rid: &[i32], ct: i32, name: &str, depth: u16) -> RawNode {
        RawNode {
            runtime_id: rid.to_vec(),
            control_type: ct,
            name: name.to_string(),
            depth,
            enabled: true,
            rect: Rect::new(10, 10, 50, 20),
            ..RawNode::default()
        }
    }

    fn build(refs: &mut Refs, window: u64, nodes: &[RawNode]) -> Vec<Element> {
        let keys = node_keys(nodes);
        let numbers = refs.assign(window, &keys, &node_prints(nodes));
        build_elements(nodes, &numbers)
    }

    /// A window like the fixture: button, label, label, edit, checkbox.
    fn sample() -> Vec<RawNode> {
        let mut add = node(&[42, 1], 50000, "Add", 1);
        add.can_invoke = true;
        let count = node(&[42, 2], 50020, "Count: 0", 1);
        let label = node(&[42, 3], 50020, "Name:", 1);
        let mut edit = node(&[42, 4], 50004, "Name:", 1);
        edit.can_set = true;
        edit.value = Some(String::new());
        let mut check = node(&[42, 5], 50002, "Enable extra", 1);
        check.can_toggle = true;
        check.toggle = Some(0);
        vec![
            node(&[42, 0], 50032, "Fixture", 0),
            add,
            count,
            label,
            edit,
            check,
        ]
    }

    #[test]
    fn roles_follow_the_contract_list() {
        assert_eq!(role_name(50000), "button");
        assert_eq!(role_name(50004), "edit");
        assert_eq!(role_name(50007), "listitem");
        assert_eq!(role_name(50008), "list");
        assert_eq!(role_name(50020), "text");
        assert_eq!(role_name(50032), "window");
        assert_eq!(role_name(50001), "custom");
        assert_eq!(role_name(7), "custom");
    }

    #[test]
    fn refs_count_up_from_one_and_stay_with_the_runtime_id() {
        let mut refs = Refs::new();
        let first = build(&mut refs, 7, &sample());
        let names: Vec<&str> = first.iter().map(|e| e.r.as_str()).collect();
        assert_eq!(names, ["e1", "e2", "e3", "e4", "e5", "e6"]);

        // Same window, different order and one new element.
        let mut nodes = sample();
        nodes.swap(1, 5);
        nodes.push(node(&[42, 9], 50000, "New", 1));
        let second = build(&mut refs, 7, &nodes);
        assert_eq!(second[1].r, "e6");
        assert_eq!(second[5].r, "e2");
        assert_eq!(second[6].r, "e7");
        assert_eq!(refs.issued(), 7);
    }

    #[test]
    fn one_counter_serves_every_window() {
        let mut refs = Refs::new();
        build(&mut refs, 1, &sample());
        let other = build(&mut refs, 2, &sample());
        assert_eq!(other[0].r, "e7");
        assert_eq!(
            refs.lookup("e1"),
            RefState::Live {
                window: 1,
                number: 1
            }
        );
        assert_eq!(
            refs.lookup("e7"),
            RefState::Live {
                window: 2,
                number: 7
            }
        );
    }

    #[test]
    fn a_ref_whose_element_left_is_stale_and_an_unseen_one_is_unknown() {
        let mut refs = Refs::new();
        build(&mut refs, 7, &sample());
        let mut nodes = sample();
        nodes.remove(1);
        build(&mut refs, 7, &nodes);
        assert_eq!(refs.lookup("e2"), RefState::Stale);
        assert_eq!(
            refs.lookup("e3"),
            RefState::Live {
                window: 7,
                number: 3
            }
        );
        assert_eq!(refs.lookup("e99"), RefState::Unknown);
        assert_eq!(refs.lookup("e0"), RefState::Unknown);
        assert_eq!(refs.lookup("button"), RefState::Unknown);
        assert_eq!(refs.lookup("e-1"), RefState::Unknown);
        refs.forget_window(7);
        assert_eq!(refs.lookup("e3"), RefState::Stale);
    }

    #[test]
    fn an_element_that_is_missing_for_a_while_keeps_its_ref_while_that_is_held() {
        let mut refs = Refs::new();
        let whole = build(&mut refs, 7, &sample());
        let read = |refs: &mut Refs, elements: usize| build(refs, 7, &sample()[..elements]);
        let live = |refs: &Refs, r: &str| matches!(refs.lookup(r), RefState::Live { .. });

        refs.hold(7);
        assert_eq!(read(&mut refs, 3), whole[..3]);
        assert_eq!(read(&mut refs, 2), whole[..2]);
        assert!(live(&refs, "e6"));
        assert_eq!(read(&mut refs, 6), whole, "and all are back");
        // One that is built anew takes the ref over all the same.
        let mut nodes = sample();
        nodes[5].runtime_id = vec![42, 99];
        assert_eq!(build(&mut refs, 7, &nodes)[5].r, "e6");
        // Held twice, it takes two to let go.
        refs.hold(7);
        refs.release(7);
        read(&mut refs, 2);
        assert!(live(&refs, "e3"));

        refs.release(7);
        read(&mut refs, 2);
        assert_eq!(refs.lookup("e3"), RefState::Stale);
        assert_eq!(read(&mut refs, 3)[2].r, "e7");
        // Another window was never held.
        build(&mut refs, 8, &sample());
        refs.hold(7);
        build(&mut refs, 8, &sample()[..2]);
        assert_eq!(refs.lookup("e10"), RefState::Stale);
    }

    #[test]
    fn nodes_without_a_runtime_id_get_a_key_from_their_place_in_the_tree() {
        let nodes = vec![
            node(&[], 50032, "w", 0),
            node(&[], 50000, "a", 1),
            node(&[], 50000, "b", 1),
            node(&[], 50020, "c", 2),
        ];
        let keys = node_keys(&nodes);
        let unique: HashSet<&RuntimeId> = keys.iter().collect();
        assert_eq!(unique.len(), 4);
        assert_eq!(keys, node_keys(&nodes));
    }

    #[test]
    fn a_runtime_id_seen_twice_in_one_read_still_gives_two_keys() {
        let nodes = vec![
            node(&[1, 2], 50000, "a", 0),
            node(&[1, 2], 50000, "b", 1),
            node(&[1, 2], 50000, "c", 1),
        ];
        let keys = node_keys(&nodes);
        let unique: HashSet<&RuntimeId> = keys.iter().collect();
        assert_eq!(unique.len(), 3);
        let mut refs = Refs::new();
        let numbers = refs.assign(1, &keys, &node_prints(&nodes));
        assert_eq!(numbers, [1, 2, 3]);
    }

    #[test]
    fn a_control_rebuilt_under_a_new_runtime_id_keeps_its_ref() {
        let mut refs = Refs::new();
        let first = build(&mut refs, 7, &sample());
        let mut nodes = sample();
        nodes[1].runtime_id = vec![42, 99];
        let second = build(&mut refs, 7, &nodes);
        assert_eq!(second[1].r, first[1].r);
        assert_eq!(refs.issued(), first.len() as u64);
        assert!(diff(&first, &second, (0, 0), (0, 0)).is_empty());
    }

    #[test]
    fn look_alikes_that_arrive_together_get_new_refs() {
        let mut refs = Refs::new();
        let mut nodes = vec![
            node(&[1], 50032, "w", 0),
            node(&[2], 50000, "Row", 1),
            node(&[3], 50000, "Row", 1),
        ];
        build(&mut refs, 7, &nodes);
        nodes[1].runtime_id = vec![8];
        nodes[2].runtime_id = vec![9];
        let second = build(&mut refs, 7, &nodes);
        assert_eq!(second[1].r, "e4");
        assert_eq!(second[2].r, "e5");
        assert_eq!(refs.lookup("e2"), RefState::Stale);
        assert_eq!(refs.lookup("e3"), RefState::Stale);
    }

    #[test]
    fn states_and_actions_are_named_in_a_fixed_order() {
        let mut n = node(&[1], 50002, "x", 0);
        n.toggle = Some(1);
        n.expand = Some(0);
        n.selected = Some(true);
        n.can_invoke = true;
        n.can_set = true;
        n.can_toggle = true;
        n.can_expand = true;
        n.can_select = true;
        n.can_scroll = true;
        let e = &build_elements(&[n], &[1])[0];
        assert_eq!(e.states, ["checked", "collapsed", "selected"]);
        assert_eq!(
            e.actions,
            ["invoke", "set", "toggle", "expand", "select", "scroll"]
        );

        let mut mixed = node(&[2], 50002, "y", 0);
        mixed.toggle = Some(2);
        mixed.expand = Some(3);
        mixed.selected = Some(false);
        let e = &build_elements(&[mixed], &[2])[0];
        assert_eq!(e.states, ["mixed"]);
        assert!(e.actions.is_empty());
    }

    #[test]
    fn the_windows_own_close_button_is_marked_and_the_mark_is_never_a_change() {
        let mut refs = Refs::new();
        let mut nodes = sample();
        let unmarked = build(&mut refs, 7, &nodes);
        nodes[1].closes_window = true;
        let marked = build(&mut refs, 7, &nodes);
        assert_eq!(marked[1].states, [CLOSES_WINDOW]);
        let closing = marked.iter().filter(|e| closes_window(e)).count();
        assert_eq!(closing, 1);
        assert!(diff(&unmarked, &marked, (0, 0), (0, 0)).is_empty());
        assert!(diff(&marked, &unmarked, (0, 0), (0, 0)).is_empty());
    }

    #[test]
    fn a_click_and_an_invoke_on_the_own_close_button_are_turned_down() {
        let mut close = node(&[1], 50000, "Close", 2);
        let page = &build_elements(&[close.clone()], &[8])[0];
        close.closes_window = true;
        let own = &build_elements(&[close], &[2])[0];
        let invoke = Step::Invoke {
            target: own.r.clone(),
        };
        let click = Step::Click {
            target: Target::Ref(own.r.clone()),
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        };
        let drag = Step::Drag {
            from: Target::Ref("e1".into()),
            to: Target::Ref(own.r.clone()),
            via: vec![],
            button: MouseButton::Left,
        };
        let hover = Step::Hover {
            target: Target::Ref(own.r.clone()),
        };
        let expand = Step::Expand {
            target: own.r.clone(),
            open: true,
        };
        let why = |step: &Step, e: &Element| close_refusal(step, e, 0x110608, "alt+f4");
        assert_eq!(
            why(&invoke, own).as_deref(),
            Some("e2 closes the whole window; to do that on purpose: focus 0x110608, then key alt+f4")
        );
        assert_eq!(why(&click, own), why(&invoke, own));
        assert_eq!(why(&drag, own), why(&invoke, own));
        // Resting on it closes nothing: it shows what the button is for.
        assert_eq!(why(&hover, own), None);
        assert_eq!(why(&expand, own), None);
        assert_eq!(why(&invoke, page), None);
        assert_eq!(why(&click, page), None);
    }

    #[test]
    fn a_point_on_the_own_close_button_is_found_and_no_other() {
        let mut close = node(&[1], 50000, "Close", 2);
        close.rect = deskhawk_core::Rect::new(760, 0, 40, 30);
        let page = build_elements(&[close.clone()], &[8]);
        close.closes_window = true;
        let own = build_elements(&[close.clone()], &[2]);
        assert_eq!(close_at(&own, 760, 0).map(|e| e.r.as_str()), Some("e2"));
        assert_eq!(close_at(&own, 799, 29).map(|e| e.r.as_str()), Some("e2"));
        assert_eq!(close_at(&own, 800, 10), None);
        assert_eq!(close_at(&own, 759, 10), None);
        assert_eq!(close_at(&page, 770, 10), None);
        close.offscreen = true;
        assert_eq!(close_at(&build_elements(&[close], &[2]), 770, 10), None);
    }

    #[test]
    fn a_password_value_never_reaches_an_element() {
        let mut n = node(&[1], 50004, "Secret:", 0);
        n.password = true;
        n.value = Some("s3cret-value".to_string());
        let e = &build_elements(&[n], &[1])[0];
        assert!(e.password);
        assert_eq!(e.value, None);
        assert!(!format!("{e:?}").contains("s3cret"));
    }

    #[test]
    fn interactive_scope_keeps_controls_and_the_labels_beside_them() {
        let mut refs = Refs::new();
        let mut nodes = sample();
        // A text with no control beside it, under a group of its own.
        nodes.push(node(&[42, 6], 50026, "", 1));
        nodes.push(node(&[42, 7], 50020, "Lonely", 2));
        let all = build(&mut refs, 7, &nodes);
        let (kept, truncated) = filter(&all, Scope::Interactive, 100, false);
        let names: Vec<&str> = kept.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Add", "Count: 0", "Name:", "Name:", "Enable extra"]);
        assert!(!truncated);
    }

    #[test]
    fn interactive_scope_keeps_the_focused_element_and_any_edit() {
        let mut win = node(&[1], 50032, "w", 0);
        win.focused = true;
        let edit = node(&[2], 50004, "", 1);
        let pane = node(&[3], 50033, "", 1);
        let all = build_elements(&[win, edit, pane], &[1, 2, 3]);
        let (kept, _) = filter(&all, Scope::Interactive, 100, false);
        let roles: Vec<&str> = kept.iter().map(|e| e.role.as_str()).collect();
        assert_eq!(roles, ["window", "edit"]);
    }

    #[test]
    fn interactive_scope_keeps_what_shows_something_that_is_not_read() {
        let win = node(&[1], 50032, "w", 0);
        let read = node(&[2], 50036, "", 1);
        let unread = node(&[3], 50036, "", 1);
        let mut all = build_elements(&[win, read, unread], &[1, 2, 3]);
        for word in [ROWS_NOT_READ, MORE_ROWS_NOT_READ, CONTENTS_NOT_TOLD] {
            all[2].states = vec![word.to_string()];
            let (kept, _) = filter(&all, Scope::Interactive, 100, false);
            let refs: Vec<&str> = kept.iter().map(|e| e.r.as_str()).collect();
            assert_eq!(refs, ["e3"], "{word}");
        }
    }

    #[test]
    fn text_scope_keeps_names_and_values() {
        let mut refs = Refs::new();
        let mut nodes = sample();
        nodes[4].name.clear();
        nodes[4].value = Some("typed".to_string());
        nodes.push(node(&[42, 8], 50033, "", 1));
        let all = build(&mut refs, 7, &nodes);
        let (kept, _) = filter(&all, Scope::Text, 100, false);
        assert_eq!(kept.len(), 6);
        assert!(kept.iter().any(|e| e.value.as_deref() == Some("typed")));
    }

    #[test]
    fn max_cuts_the_list_and_reports_it() {
        let mut refs = Refs::new();
        let all = build(&mut refs, 7, &sample());
        let (kept, truncated) = filter(&all, Scope::All, 2, false);
        assert_eq!(kept.len(), 2);
        assert!(truncated);
        let (kept, truncated) = filter(&all, Scope::All, 6, false);
        assert_eq!(kept.len(), 6);
        assert!(!truncated);
    }

    #[test]
    fn offscreen_elements_are_left_out_unless_asked_for() {
        let mut nodes = sample();
        nodes[1].offscreen = true;
        let mut refs = Refs::new();
        let all = build(&mut refs, 7, &nodes);
        let (kept, _) = filter(&all, Scope::All, 100, false);
        assert_eq!(kept.len(), 5);
        let (kept, _) = filter(&all, Scope::All, 100, true);
        assert_eq!(kept.len(), 6);
    }

    #[test]
    fn diff_of_equal_reads_is_empty() {
        let mut refs = Refs::new();
        let a = build(&mut refs, 7, &sample());
        let b = build(&mut refs, 7, &sample());
        assert!(diff(&a, &b, (0, 0), (0, 0)).is_empty());
    }

    #[test]
    fn diff_reports_name_value_enabled_and_state_changes() {
        let mut refs = Refs::new();
        let a = build(&mut refs, 7, &sample());
        let mut nodes = sample();
        nodes[2].name = "Count: 1".to_string();
        nodes[4].value = Some("hello".to_string());
        nodes[1].enabled = false;
        nodes[5].toggle = Some(1);
        let b = build(&mut refs, 7, &nodes);
        let changes = diff(&a, &b, (0, 0), (0, 0));
        assert_eq!(changes.len(), 4);
        assert!(changes.contains(&ChangeKind::ElementChanged {
            r: "e3".into(),
            role: "text".into(),
            name: "Count: 1".into(),
            field: "name".into(),
            from: "Count: 0".into(),
            to: "Count: 1".into(),
        }));
        assert!(changes.contains(&ChangeKind::ElementChanged {
            r: "e5".into(),
            role: "edit".into(),
            name: "Name:".into(),
            field: "value".into(),
            from: "".into(),
            to: "hello".into(),
        }));
        assert!(changes.contains(&ChangeKind::ElementChanged {
            r: "e2".into(),
            role: "button".into(),
            name: "Add".into(),
            field: "enabled".into(),
            from: "true".into(),
            to: "false".into(),
        }));
        assert!(changes.contains(&ChangeKind::ElementChanged {
            r: "e6".into(),
            role: "checkbox".into(),
            name: "Enable extra".into(),
            field: "states".into(),
            from: "unchecked".into(),
            to: "checked".into(),
        }));
    }

    #[test]
    fn diff_reports_added_and_removed_elements() {
        let mut refs = Refs::new();
        let a = build(&mut refs, 7, &sample());
        let mut nodes = sample();
        nodes.remove(2);
        nodes.push(node(&[42, 9], 50000, "New", 1));
        let b = build(&mut refs, 7, &nodes);
        let changes = diff(&a, &b, (0, 0), (0, 0));
        assert_eq!(changes.len(), 2);
        assert_eq!(
            changes[0],
            ChangeKind::ElementRemoved {
                r: "e3".into(),
                role: "text".into(),
                name: "Count: 0".into()
            }
        );
        match &changes[1] {
            ChangeKind::ElementAdded { element } => {
                assert_eq!(element.name, "New");
                assert_eq!(element.r, "e7");
            }
            other => panic!("expected an added element, got {other:?}"),
        }
    }

    #[test]
    fn moving_the_whole_window_is_not_an_element_change_but_a_resize_is() {
        let mut refs = Refs::new();
        let a = build(&mut refs, 7, &sample());
        let mut nodes = sample();
        for n in &mut nodes {
            n.rect.x += 300;
            n.rect.y += 40;
        }
        let b = build(&mut refs, 7, &nodes);
        assert!(diff(&a, &b, (0, 0), (300, 40)).is_empty());

        nodes[1].rect.w += 5;
        let c = build(&mut refs, 7, &nodes);
        let changes = diff(&a, &c, (0, 0), (300, 40));
        assert_eq!(changes.len(), 1);
        match &changes[0] {
            ChangeKind::ElementChanged {
                field, from, to, ..
            } => {
                assert_eq!(field, "rect");
                assert_eq!(from, "10,10 50x20");
                assert_eq!(to, "310,50 55x20");
            }
            other => panic!("expected a rect change, got {other:?}"),
        }
    }

    #[test]
    fn focus_moving_is_one_entry_and_focus_leaving_is_a_change() {
        let mut refs = Refs::new();
        let mut nodes = sample();
        nodes[1].focused = true;
        let a = build(&mut refs, 7, &nodes);
        nodes[1].focused = false;
        nodes[4].focused = true;
        let b = build(&mut refs, 7, &nodes);
        let changes = diff(&a, &b, (0, 0), (0, 0));
        assert_eq!(
            changes,
            [ChangeKind::FocusMoved {
                r: "e5".into(),
                role: "edit".into(),
                name: "Name:".into()
            }]
        );

        nodes[4].focused = false;
        let c = build(&mut refs, 7, &nodes);
        let changes = diff(&b, &c, (0, 0), (0, 0));
        assert_eq!(changes.len(), 1);
        match &changes[0] {
            ChangeKind::ElementChanged {
                r, field, from, to, ..
            } => {
                assert_eq!(
                    (r.as_str(), field.as_str(), from.as_str(), to.as_str()),
                    ("e5", "focused", "true", "false")
                );
            }
            other => panic!("expected a focus change, got {other:?}"),
        }
    }

    #[test]
    fn a_password_element_never_produces_a_value_change() {
        let mut refs = Refs::new();
        let mut secret = node(&[9], 50004, "Secret:", 0);
        secret.password = true;
        secret.value = Some("one".to_string());
        let a = build(&mut refs, 7, std::slice::from_ref(&secret));
        secret.value = Some("two".to_string());
        let b = build(&mut refs, 7, std::slice::from_ref(&secret));
        assert!(diff(&a, &b, (0, 0), (0, 0)).is_empty());
    }

    #[test]
    fn more_than_forty_changes_collapse_into_rebuilt() {
        let mut refs = Refs::new();
        let old: Vec<RawNode> = (0..50).map(|i| node(&[1, i], 50000, "old", 1)).collect();
        let a = build(&mut refs, 7, &old);
        let mut nodes: Vec<RawNode> = (0..30)
            .map(|i| node(&[1, i], 50000, "renamed", 1))
            .collect();
        nodes.extend((100..115).map(|i| node(&[1, i], 50000, "new", 1)));
        let b = build(&mut refs, 7, &nodes);
        let changes = diff(&a, &b, (0, 0), (0, 0));
        assert_eq!(
            changes,
            [ChangeKind::Rebuilt {
                added: 15,
                removed: 20,
                changed: 30
            }]
        );

        // Exactly forty stays a list.
        let old: Vec<RawNode> = (0..40).map(|i| node(&[2, i], 50000, "old", 1)).collect();
        let a = build(&mut refs, 8, &old);
        let new: Vec<RawNode> = (0..40).map(|i| node(&[2, i], 50000, "new", 1)).collect();
        let b = build(&mut refs, 8, &new);
        assert_eq!(diff(&a, &b, (0, 0), (0, 0)).len(), 40);
    }
}
