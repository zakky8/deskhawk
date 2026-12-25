//! Reading a window's accessibility tree, and the accessibility actions.
//!
//! Run on macOS in CI only: reading the system Calculator, and `invoke` on
//! its buttons.
//!
//! One element costs up to three messages to its app: one bulk read of
//! everything except the value, the value only where `roles::wants_value`
//! says it may be read (never for a secure text field), and the action
//! names where `roles::wants_actions` says there can be any.

use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::{Error, Rect, Result, WindowInfo};
use deskhawk_scene::scene::RawNode;
use objc2_application_services::AXError;
use objc2_core_foundation::{CFNumber, CFType};

use super::ax::{self, AxEl, Slot};
use crate::axnames as n;
use crate::roles::{self, AxFacts, AxValue};
use crate::sys::{Handle, Keys, PatternOp, ReadOut};
use crate::windows::{self, AxWindow};

/// The most elements one read keeps.
pub(crate) const MAX_ELEMENTS: usize = 5000;
/// Deeper than this is not followed (a tree that deep is a loop).
const MAX_DEPTH: u16 = 120;
/// This many calls in a row that the app did not answer end a read.
const MAX_SILENT: u32 = 3;

/// The attributes of the bulk read, in the order `facts` takes them apart.
const BULK: [&str; 13] = [
    n::ROLE,
    n::SUBROLE,
    n::TITLE,
    n::DESCRIPTION,
    n::ENABLED,
    n::FOCUSED,
    n::POSITION,
    n::SIZE,
    n::IDENTIFIER,
    n::EXPANDED,
    n::SELECTED,
    n::DISCLOSING,
    n::CHILDREN,
];

/// The live element behind a ref, with what the read learned about it.
pub(crate) struct MacHandle {
    pub el: AxEl,
    pub role: String,
}

fn handle(el: AxEl, role: &str) -> Handle {
    Arc::new(MacHandle {
        el,
        role: role.to_string(),
    })
}

pub(crate) fn mac(handle: &Handle) -> Result<&MacHandle> {
    handle
        .downcast_ref::<MacHandle>()
        .ok_or_else(|| Error::os("not an element of this desktop"))
}

/// What a window is described by.
const WINDOW: [&str; 4] = [n::TITLE, n::POSITION, n::SIZE, n::MINIMIZED];

/// What the app says about its windows: the elements and, beside each, its
/// rectangle, title and whether it is minimized. The last word: was one left
/// out, because the app did not tell these of it?
pub(crate) fn app_windows(
    pid: u32,
) -> std::result::Result<(Vec<AxEl>, Vec<AxWindow>, bool), AXError> {
    let found = AxEl::app(pid).children(n::WINDOWS)?;
    let wanted = ax::names(&WINDOW);
    let all = found.len();
    let mut els = Vec::with_capacity(found.len());
    let mut described = Vec::with_capacity(found.len());
    for el in found {
        let Ok(slots) = el.attrs(&wanted) else {
            continue;
        };
        described.push(describe(&slots));
        els.push(el);
    }
    let left_out = els.len() < all;
    Ok((els, described, left_out))
}

fn describe(slots: &[Slot]) -> AxWindow {
    let get = |i: usize| slots.get(i).and_then(Slot::value);
    AxWindow {
        title: get(0).and_then(ax::as_string).unwrap_or_default(),
        rect: ax::rect_from(get(1).and_then(ax::as_point), get(2).and_then(ax::as_size)),
        minimized: get(3).and_then(ax::as_bool).unwrap_or(false),
    }
}

/// The same for a step that changes one of them. It is an error when the app
/// does not answer for each in time: another could pass for the one left out.
pub(crate) fn every_window(
    pid: u32,
    deadline: Duration,
) -> std::result::Result<(Vec<AxEl>, Vec<AxWindow>), AXError> {
    let until = Instant::now() + deadline;
    let found = AxEl::app(pid).children(n::WINDOWS)?;
    let wanted = ax::names(&WINDOW);
    let mut described = Vec::with_capacity(found.len());
    for el in &found {
        if Instant::now() >= until {
            return Err(AXError::CannotComplete);
        }
        described.push(describe(&ax::answered(el.attrs(&wanted)?)?));
    }
    Ok((found, described))
}

/// The accessibility element of a listed window, or `Err` with whether the
/// app speaks the accessibility API and only this window was not found.
type Rooted = std::result::Result<AxEl, bool>;

type Pick = fn(Rect, &str, &[AxWindow], bool) -> Option<usize>;

/// The accessibility element of a listed window, when its app has one:
/// `held` when a step holds on to it.
fn window_element(info: &WindowInfo, held: Option<&Handle>) -> Result<Option<AxEl>> {
    let any = |rect, title: &str, told: &[AxWindow], _| windows::pick_ax_window(rect, title, told);
    Ok(root_of(info, held, any)?.ok())
}

/// The same, with this choice among the windows the app tells of.
fn root_of(info: &WindowInfo, held: Option<&Handle>, pick: Pick) -> Result<Rooted> {
    if let Some(held) = held {
        return Ok(Ok(mac(held)?.el.clone()));
    }
    let (mut els, described, left_out) = match app_windows(info.pid) {
        Ok(found) => found,
        // An app that does not speak the accessibility API has no tree; that is not an error.
        Err(e)
            if e == AXError::NotImplemented
                || e == AXError::AttributeUnsupported
                || e == AXError::NoValue =>
        {
            return Ok(Err(false))
        }
        Err(e) => return Err(ax::error_for(e, "reading the app's windows")),
    };
    let at = pick(info.rect, &info.title, &described, left_out);
    Ok(at.map(|i| els.swap_remove(i)).ok_or(true))
}

/// Take a bulk answer apart. Returns the facts and the element's children.
fn facts(el: &AxEl, slots: &[Slot]) -> (AxFacts, Vec<AxEl>) {
    let get = |i: usize| slots.get(i).and_then(Slot::value);
    let text = |i: usize| get(i).and_then(ax::as_string).unwrap_or_default();
    let flag = |i: usize| get(i).and_then(ax::as_bool);
    let role = text(0);
    let subrole_slot = slots.get(1);
    let mut subrole = text(1);
    let mut subrole_known = subrole_slot
        .is_some_and(|s| s.value().is_some_and(|v| ax::as_string(v).is_some()) || s.says_none());
    // A text field decides whether its value may be read. When the bulk
    // answer left the subrole open, ask for it alone: that call says plainly
    // whether there is none or whether the app failed to answer.
    if !subrole_known && roles::is_password(&role, &subrole, false) {
        match el.attr(n::SUBROLE) {
            Ok(v) => {
                if let Some(s) = ax::as_string(&v) {
                    subrole = s;
                    subrole_known = true;
                }
            }
            Err(e) if e == AXError::NoValue || e == AXError::AttributeUnsupported => {
                subrole_known = true
            }
            Err(_) => {}
        }
    }
    let children = get(12).map(ax::elements).unwrap_or_default();
    let facts = AxFacts {
        role,
        subrole,
        subrole_known,
        title: text(2),
        description: text(3),
        value: AxValue::None,
        enabled: flag(4),
        focused: flag(5),
        rect: ax::rect_from(get(6).and_then(ax::as_point), get(7).and_then(ax::as_size)),
        identifier: text(8),
        expanded: flag(9),
        selected: flag(10),
        disclosing: flag(11),
        actions: Vec::new(),
        hash: el.hash(),
    };
    (facts, children)
}

fn value_of(v: &CFType) -> AxValue {
    if let Some(s) = ax::as_string(v) {
        AxValue::Text(s)
    } else if let Some(b) = v.downcast_ref::<objc2_core_foundation::CFBoolean>() {
        AxValue::Bool(b.as_bool())
    } else if let Some(x) = ax::as_f64(v) {
        AxValue::Number(x)
    } else {
        AxValue::None
    }
}

/// The node for a window whose app gave no accessibility element. `late`: the
/// app has a tree for its windows, and it is not known what is in this one.
fn frame_only(info: &WindowInfo, started: Instant, late: bool) -> ReadOut {
    let node = RawNode {
        control_type: 50032,
        name: info.title.clone(),
        rect: info.rect,
        enabled: true,
        ..Default::default()
    };
    ReadOut {
        nodes: vec![node],
        handles: vec![handle(AxEl::app(info.pid), n::R_WINDOW)],
        truncated: false,
        late,
        ms: started.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Read the whole tree of a window, in document order.
pub(crate) fn read_window(
    info: &WindowInfo,
    held: Option<&Handle>,
    deadline: Duration,
) -> Result<ReadOut> {
    let started = Instant::now();
    let until = started + deadline;
    let root = match root_of(info, held, windows::pick_for_read)? {
        Ok(root) => root,
        Err(late) => return Ok(frame_only(info, started, late)),
    };
    let wanted = ax::names(&BULK);

    let mut nodes: Vec<RawNode> = Vec::new();
    let mut handles: Vec<Handle> = Vec::new();
    let mut truncated = false;
    let mut late = false;
    let mut silent = 0u32;
    let mut window_rect = info.rect;
    // Depth first, children pushed last to first, so nodes come out in document order.
    let mut stack: Vec<(AxEl, u16)> = vec![(root, 0)];

    while let Some((el, depth)) = stack.pop() {
        if nodes.len() >= MAX_ELEMENTS || Instant::now() >= until {
            late |= nodes.len() < MAX_ELEMENTS;
            truncated = true;
            break;
        }
        let slots = match el.attrs(&wanted) {
            Ok(slots) => {
                silent = 0;
                late |= slots.iter().any(Slot::is_late);
                slots
            }
            Err(e) if depth == 0 => return Err(ax::error_for(e, "reading the window")),
            Err(e) => {
                // An element that went away while the tree was read is left
                // out. An app that stopped answering ends the read.
                if e == AXError::CannotComplete {
                    late = true;
                    silent += 1;
                    if silent >= MAX_SILENT {
                        truncated = true;
                        break;
                    }
                }
                continue;
            }
        };
        let (mut f, children) = facts(&el, &slots);
        if depth == 0 && !f.rect.is_empty() {
            window_rect = f.rect;
        }
        if roles::wants_value(&f.role, &f.subrole, f.subrole_known) {
            match el.attr(n::VALUE) {
                Ok(v) => f.value = value_of(&v),
                Err(e) => late |= e == AXError::CannotComplete,
            }
        }
        if roles::wants_actions(&f.role) {
            f.actions = el.actions().unwrap_or_default();
        }
        nodes.push(roles::raw_node(&f, depth, window_rect));
        handles.push(handle(el, &f.role));
        if depth < MAX_DEPTH {
            for child in children.into_iter().rev() {
                stack.push((child, depth + 1));
            }
        } else {
            truncated |= !children.is_empty();
        }
    }
    if !stack.is_empty() {
        truncated = true;
    }
    if nodes.is_empty() {
        return Ok(frame_only(info, started, late || truncated));
    }
    Ok(ReadOut {
        nodes,
        handles,
        truncated,
        late,
        ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

// ----------------------------------------------------------------- actions

/// `Ok(false)`: done. `Ok(true)`: the app had not answered when the call
/// gave up, which is what a press that opens a menu or a modal dialog does.
pub(super) fn done(e: AXError, doing: &str) -> Result<bool> {
    if e == AXError::Success {
        Ok(false)
    } else if e == AXError::CannotComplete {
        Ok(true)
    } else {
        Err(ax::error_for(e, doing))
    }
}

fn perform_first(el: &AxEl, wanted: &[&str], doing: &str) -> Result<bool> {
    let offered = el.actions().map_err(|e| ax::error_for(e, doing))?;
    match wanted.iter().find(|w| offered.iter().any(|o| o == *w)) {
        Some(action) => done(el.perform(action), doing),
        None => Err(Error::refused(format!(
            "{doing}: the element does not offer that action"
        ))),
    }
}

/// Is a check box, switch, radio button or disclosure triangle on?
fn is_on(el: &AxEl) -> Option<bool> {
    el.number(n::VALUE).map(|x| x != 0.0)
}

pub(crate) fn pattern(handle: &Handle, op: &PatternOp) -> Result<bool> {
    let h = mac(handle)?;
    let el = &h.el;
    match op {
        PatternOp::Invoke => perform_first(el, &[n::A_PRESS, n::A_PICK], "press"),
        PatternOp::Set(text) => {
            if !el.settable(n::VALUE) {
                return Err(Error::refused(
                    "set: the app does not let this value be changed",
                ));
            }
            if roles::value_is_a_number(&h.role) {
                let number: f64 = text
                    .trim()
                    .parse()
                    .map_err(|_| Error::invalid("set: this element takes a number"))?;
                let value: &CFType = &CFNumber::new_f64(number);
                done(el.set(n::VALUE, value), "set")
            } else {
                let value: &CFType = &ax::cfstr(text);
                done(el.set(n::VALUE, value), "set")
            }
        }
        PatternOp::Toggle(to) => {
            if let (Some(want), Some(now)) = (*to, is_on(el)) {
                if want == now {
                    return Ok(false);
                }
            }
            perform_first(el, &[n::A_PRESS], "toggle")
        }
        PatternOp::Select => {
            if el.settable(n::SELECTED) {
                return done(el.set_bool(n::SELECTED, true), "select");
            }
            if h.role == n::R_RADIO_BUTTON {
                if is_on(el) == Some(true) {
                    return Ok(false);
                }
                return perform_first(el, &[n::A_PRESS], "select");
            }
            Err(Error::refused(
                "select: the app does not let this element be selected",
            ))
        }
        PatternOp::Expand(open) => {
            for attribute in [n::EXPANDED, n::DISCLOSING] {
                if el.settable(attribute) {
                    return done(el.set_bool(attribute, *open), "expand");
                }
            }
            if h.role == n::R_DISCLOSURE_TRIANGLE {
                if is_on(el) == Some(*open) {
                    return Ok(false);
                }
                return perform_first(el, &[n::A_PRESS], "expand");
            }
            if *open {
                perform_first(el, &[n::A_SHOW_MENU, n::A_PRESS], "expand")
            } else {
                perform_first(el, &[n::A_CANCEL], "collapse")
            }
        }
    }
}

pub(crate) fn scroll_into_view(handle: &Handle) {
    if let Ok(h) = mac(handle) {
        // Best effort: many elements do not offer it, and the click is aimed
        // at wherever the element then is.
        let _ = h.el.perform(n::A_SCROLL_TO_VISIBLE);
    }
}

/// Is something that is not part of the element's own window at this point?
pub(crate) fn covered(handle: &Handle, x: i32, y: i32) -> Option<bool> {
    let h = mac(handle).ok()?;
    let hit = AxEl::system().element_at(x as f32, y as f32).ok()?;
    if hit.same(&h.el) {
        return Some(false);
    }
    if let (Some(theirs), Some(ours)) = (hit.pid(), h.el.pid()) {
        if theirs != ours {
            return Some(true);
        }
    }
    // The window (or sheet) the element is in. An element that is itself a
    // window has none, and then the window list alone decides.
    let ours = h.el.element(n::WINDOW).ok()?;
    if hit.same(&ours) {
        return Some(false);
    }
    match hit.element(n::WINDOW) {
        Ok(theirs) => Some(!theirs.same(&ours)),
        // No window: an open menu or the menu bar lies there. Anything else
        // without one is an element whose app does not say, and that is no verdict.
        Err(_) => {
            let role = hit.string(n::ROLE).unwrap_or_default();
            [n::R_MENU, n::R_MENU_ITEM, n::R_MENU_BAR, n::R_MENU_BAR_ITEM]
                .contains(&role.as_str())
                .then_some(true)
        }
    }
}

/// Does the app say this window takes its key presses?
pub(crate) fn key_window(info: &WindowInfo, held: Option<&Handle>) -> Keys {
    let keyed = match AxEl::app(info.pid).element(n::FOCUSED_WINDOW) {
        Ok(keyed) => keyed,
        Err(e) if e == AXError::NoValue || e == AXError::AttributeUnsupported => {
            return Keys::Untold
        }
        Err(_) => return Keys::Unsure,
    };
    let ours = window_element(info, held).ok().flatten();
    Keys::to_named(ours.map(|ours| keyed.same(&ours)), || {
        keyed.string(n::SUBROLE)
    })
}

/// Does the app say that a sheet of this window takes its key presses? A
/// sheet hangs from its window, or from another sheet, as the one for a new
/// folder does from the one that saves. `None` when a question got no answer.
pub(crate) fn keys_to_a_sheet(info: &WindowInfo, held: Option<&Handle>) -> Option<bool> {
    const SHEETS: usize = 4;
    // "There is none" is an answer; every other error is not.
    let no =
        |e: AXError| (e == AXError::NoValue || e == AXError::AttributeUnsupported).then_some(false);
    let mut at = match AxEl::app(info.pid).element(n::FOCUSED_WINDOW) {
        Ok(keyed) => keyed,
        Err(e) => return no(e),
    };
    let ours = window_element(info, held).ok().flatten()?;
    for _ in 0..SHEETS {
        match at.attr(n::ROLE) {
            Ok(role) if ax::as_string(&role).as_deref() == Some(n::R_SHEET) => {}
            Ok(_) => return Some(false),
            Err(e) => return no(e),
        }
        at = match at.element(n::PARENT) {
            Ok(parent) => parent,
            Err(e) => return no(e),
        };
        if at.same(&ours) {
            return Some(true);
        }
    }
    Some(false)
}

/// Where the element is now. An element that gives no position or size has
/// an empty rectangle, which the caller refuses to aim at.
pub(crate) fn current_rect(handle: &Handle) -> Result<Rect> {
    let h = mac(handle)?;
    let slots =
        h.el.attrs(&ax::names(&[n::POSITION, n::SIZE]))
            .map_err(|e| ax::error_for(e, "rectangle"))?;
    let get = |i: usize| slots.get(i).and_then(Slot::value);
    Ok(ax::rect_from(
        get(0).and_then(ax::as_point),
        get(1).and_then(ax::as_size),
    ))
}

pub(crate) fn set_focus(handle: &Handle) -> Result<()> {
    let h = mac(handle)?;
    if !h.el.settable(n::FOCUSED) {
        return Err(Error::refused("the element cannot take the keyboard focus"));
    }
    match h.el.set_bool(n::FOCUSED, true) {
        e if e == AXError::Success => Ok(()),
        e => Err(ax::error_for(e, "focus")),
    }
}

/// Does the element with the keyboard focus hide its text?
pub(crate) fn focused_is_password() -> Option<bool> {
    let focused = AxEl::system().element(n::FOCUSED_UI_ELEMENT).ok()?;
    hides_text(&focused)
}

fn hides_text(focused: &AxEl) -> Option<bool> {
    let role = focused.string(n::ROLE)?;
    let (subrole, known) = match focused.attr(n::SUBROLE) {
        Ok(v) => (ax::as_string(&v).unwrap_or_default(), true),
        Err(e) if e == AXError::NoValue || e == AXError::AttributeUnsupported => {
            (String::new(), true)
        }
        Err(_) => (String::new(), false),
    };
    Some(roles::is_password(&role, &subrole, known))
}

/// The element with the keyboard focus.
pub(crate) fn focused() -> Option<Handle> {
    let focused = AxEl::system().element(n::FOCUSED_UI_ELEMENT).ok()?;
    let role = focused.string(n::ROLE)?;
    Some(handle(focused, &role))
}

/// How many parents of the element with the focus are looked at.
const FOCUS_PARENTS: usize = 8;

/// Is the keyboard focus in this element, or in a part of it?
pub(crate) fn holds_focus(handle: &Handle) -> bool {
    let Ok(field) = mac(handle) else {
        return false;
    };
    let mut at = AxEl::system().element(n::FOCUSED_UI_ELEMENT);
    for _ in 0..=FOCUS_PARENTS {
        let Ok(el) = at else { return false };
        if el.same(&field.el) {
            return true;
        }
        at = el.element(n::PARENT);
    }
    false
}

/// How long, in seconds, an app gets for one look at the field of a paste.
const LOOK: f32 = 0.3;
/// The same for the question whether it answers at all.
const ANSWER: f32 = 0.1;

/// All text of a field. Another thread that asks the same element meanwhile
/// has the shorter time as well, see `ax::AxEl`.
pub(crate) fn field_text(handle: &Handle) -> Option<String> {
    let el = &mac(handle).ok()?.el;
    el.set_timeout(LOOK);
    let text = match hides_text(el) {
        Some(false) => el.string(n::VALUE),
        _ => None,
    };
    // Zero is the timeout of the whole process again.
    el.set_timeout(0.0);
    text
}

/// Does the app answer? Any error but the one for no answer is one.
pub(crate) fn answers(pid: u32) -> bool {
    let app = AxEl::app(pid);
    app.set_timeout(ANSWER);
    !matches!(app.attr(n::ROLE), Err(e) if e == AXError::CannotComplete)
}

/// Is the app's switch for its full tree on? `None` when it has none, does not
/// let it be set or does not say how it stands. No Mac has run this and
/// [`set_full_tree`].
pub(crate) fn full_tree(pid: u32) -> Result<Option<bool>> {
    let app = AxEl::app(pid);
    let said = match app.allows(n::MANUAL_ACCESSIBILITY) {
        Ok(true) => app.attr(n::MANUAL_ACCESSIBILITY),
        Ok(false) => return Ok(None),
        Err(e) => Err(e),
    };
    match said {
        Ok(value) => Ok(ax::as_bool(&value)),
        Err(e) if e == AXError::CannotComplete => {
            Err(ax::error_for(e, "asking for the app's full tree"))
        }
        Err(_) => Ok(None),
    }
}

/// Turn that switch. `Ok(true)` when the app did not answer in time.
pub(crate) fn set_full_tree(pid: u32, on: bool) -> Result<bool> {
    match AxEl::app(pid).set_bool(n::MANUAL_ACCESSIBILITY, on) {
        e if e == AXError::Success => Ok(false),
        e if e == AXError::CannotComplete => Ok(true),
        e => Err(ax::error_for(e, "switching the app's full tree")),
    }
}

/// The process of the app that has the keyboard, as the accessibility API sees it.
pub(crate) fn focused_app_pid() -> Option<u32> {
    AxEl::system().element(n::FOCUSED_APPLICATION).ok()?.pid()
}

/// Restore a window if it is minimized, raise it, and bring its app forward.
/// `now` is asked before each request goes out: to find the window can take
/// its time, and so can each answer. Returns whether the accessibility API
/// took the request.
pub(crate) fn raise(
    info: &WindowInfo,
    held: Option<&Handle>,
    now: &dyn Fn() -> Result<()>,
) -> Result<bool> {
    let window = window_element(info, held)?;
    if let Some(window) = &window {
        if window.boolean(n::MINIMIZED) == Some(true) {
            now()?;
            let _ = window.set_bool(n::MINIMIZED, false);
        }
        now()?;
        let _ = window.perform(n::A_RAISE);
        now()?;
        let _ = window.set_bool(n::MAIN, true);
    }
    now()?;
    let app = AxEl::app(info.pid);
    Ok(app.set_bool(n::FRONTMOST, true) == AXError::Success && window.is_some())
}
