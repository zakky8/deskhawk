//! The menu bar of an app, and the menus that open from it.
//!
//! Not run on macOS.
//!
//! Sources, read 2026-12-22: Apple's documentation of the attributes
//! `AXMenuBar`, `AXEnabled`, `AXMenuItemCmdChar`, `AXMenuItemCmdModifiers`
//! and `AXMenuItemMarkChar`, of the actions `AXPress` and `AXCancel`, and of
//! `AXUIElementPerformAction` and `AXUIElementSetMessagingTimeout`.
//!
//! Only menu items are read, and of those never a value.

use std::sync::Arc;
use std::time::Duration;

use deskhawk_core::{Error, Result};
use deskhawk_scene::scene::RawNode;
use objc2_application_services::AXError;
use objc2_core_foundation::{CFArray, CFString};

use super::ax::{self, AxEl, Slot};
use super::read::{self, MacHandle};
use crate::axnames as n;
use crate::desk;
use crate::roles::{self, AxFacts};
use crate::sys::{Handle, MenuNode, MenuOp};

/// How long one call waits for an item that opens a menu, in seconds. An app
/// may not answer a press before the menu closes again, so a longer wait
/// would only cost time.
const OPENING: f32 = 0.3;

/// The attributes of an item, in the order `item` takes them apart. Those
/// from `CHORD` on may be missing.
const BULK: [&str; 11] = [
    n::ROLE,
    n::TITLE,
    n::DESCRIPTION,
    n::ENABLED,
    n::POSITION,
    n::SIZE,
    n::IDENTIFIER,
    n::CHILDREN,
    n::MENU_ITEM_MARK_CHAR,
    n::MENU_ITEM_CMD_CHAR,
    n::MENU_ITEM_CMD_MODIFIERS,
];

const CHORD: usize = 9;

/// What the app says of one item.
struct Told {
    role: String,
    node: RawNode,
    opens: bool,
    shortcut: Option<String>,
}

/// The shortcut of an item, from what the app answered for its key and for
/// its modifiers; empty when it has none. `None` when that is not known: such
/// an item is not pressed, because it may be the one that ends the app.
pub(super) fn shortcut(key: Option<&Slot>, modifiers: Option<&Slot>) -> Option<String> {
    let key = key?.told(ax::as_string)?;
    if key.is_empty() {
        return Some(key);
    }
    Some(desk::chord(&key, modifiers?.told(ax::as_f64)? as i64))
}

/// One item, or `None` for something else and for an item that went away
/// while the menu was read.
fn item(el: &AxEl, wanted: &CFArray<CFString>) -> Result<Option<Told>> {
    let slots = match el.attrs(wanted) {
        Ok(slots) => slots,
        Err(e) if e == AXError::InvalidUIElement => return Ok(None),
        Err(e) => return Err(ax::error_for(e, "reading a menu")),
    };
    let get = |i: usize| slots.get(i).and_then(Slot::value);
    let text = |i: usize| get(i).and_then(ax::as_string).unwrap_or_default();
    let told = |i: usize| !slots.get(i).is_some_and(Slot::is_late);
    if !(0..CHORD).all(told) {
        return Err(ax::error_for(AXError::CannotComplete, "reading a menu"));
    }
    let role = text(0);
    if role != n::R_MENU_ITEM && role != n::R_MENU_BAR_ITEM {
        return Ok(None);
    }
    let facts = AxFacts {
        role: role.clone(),
        subrole_known: true,
        title: text(1),
        description: text(2),
        // An item that does not say that it can be used is not pressed.
        enabled: Some(get(3).and_then(ax::as_bool).unwrap_or(false)),
        rect: ax::rect_from(get(4).and_then(ax::as_point), get(5).and_then(ax::as_size)),
        identifier: text(6),
        hash: el.hash(),
        ..AxFacts::default()
    };
    let mut node = roles::raw_node(&facts, 0, facts.rect);
    node.toggle = (!text(8).trim().is_empty()).then_some(1);
    let opens = get(7).is_some_and(|v| !ax::elements(v).is_empty());
    let shortcut = shortcut(slots.get(CHORD), slots.get(CHORD + 1));
    Ok(Some(Told {
        role,
        node,
        opens,
        shortcut,
    }))
}

fn items(found: Vec<AxEl>, deadline: Duration) -> Result<Vec<MenuNode>> {
    let wanted = ax::names(&BULK);
    desk::read_each(found, deadline, |el| {
        let Some(told) = item(&el, &wanted)? else {
            return Ok(None);
        };
        if told.opens {
            el.set_timeout(OPENING);
        }
        let role = told.role;
        Ok(Some(MenuNode {
            node: told.node,
            handle: Arc::new(MacHandle { el, role }),
            opens: told.opens,
            shortcut: told.shortcut,
        }))
    })
}

pub(crate) fn bar(pid: u32, deadline: Duration) -> Result<Vec<MenuNode>> {
    let children = match AxEl::app(pid).element(n::MENU_BAR) {
        Ok(bar) => bar.children(n::CHILDREN),
        Err(e) => Err(e),
    };
    match children {
        Ok(found) => items(found, deadline),
        Err(e) if e == AXError::NoValue || e == AXError::AttributeUnsupported => Ok(Vec::new()),
        Err(e) => Err(ax::error_for(e, "reading the menu bar")),
    }
}

/// The menu below an item: the one child such an item has.
fn menu_of(el: &AxEl) -> std::result::Result<Option<AxEl>, AXError> {
    match el.children(n::CHILDREN) {
        Ok(found) => Ok(found.into_iter().next()),
        Err(e) if e == AXError::NoValue || e == AXError::AttributeUnsupported => Ok(None),
        Err(e) => Err(e),
    }
}

/// What is in the menu below an item, while that shows. An app that does not
/// answer is an error: its menu may show.
fn shown(item: &AxEl) -> Result<Option<Vec<AxEl>>> {
    let failed = |e: AXError| ax::error_for(e, "reading a menu");
    let Some(menu) = menu_of(item).map_err(failed)? else {
        return Ok(None);
    };
    let slots = menu
        .attrs(&ax::names(&[n::POSITION, n::SIZE, n::CHILDREN]))
        .and_then(ax::answered)
        .map_err(failed)?;
    let get = |i: usize| slots.get(i).and_then(Slot::value);
    let rect = ax::rect_from(get(0).and_then(ax::as_point), get(1).and_then(ax::as_size));
    let selected = match item.attr(n::SELECTED) {
        Ok(value) => ax::as_bool(&value),
        Err(e) if e == AXError::NoValue || e == AXError::AttributeUnsupported => None,
        Err(e) => return Err(failed(e)),
    };
    let inside = || get(2).map(ax::elements).unwrap_or_default();
    Ok(desk::menu_shows(selected, &rect).then(inside))
}

pub(crate) fn shows(handle: &Handle) -> Result<bool> {
    Ok(shown(&read::mac(handle)?.el)?.is_some())
}

pub(crate) fn below(handle: &Handle, deadline: Duration) -> Result<Option<Vec<MenuNode>>> {
    let Some(found) = shown(&read::mac(handle)?.el)? else {
        return Ok(None);
    };
    let mut found = items(found, deadline)?;
    desk::drop_stand_ins(&mut found);
    Ok(Some(found))
}

pub(crate) fn again(handle: &Handle) -> Result<RawNode> {
    let item = item(&read::mac(handle)?.el, &ax::names(&BULK))?;
    item.map(|item| item.node)
        .ok_or_else(|| Error::stale("the menu item is gone"))
}

/// Run one of an item's own actions, with a last look once it is known what
/// the item offers.
pub(crate) fn act(handle: &Handle, op: MenuOp, now: &dyn Fn() -> Result<()>) -> Result<bool> {
    let item = &read::mac(handle)?.el;
    let (wanted, doing): (&[&str], _) = match op {
        MenuOp::Open => (&[n::A_PRESS, n::A_PICK], "opening a menu"),
        MenuOp::Press => (&[n::A_PRESS, n::A_PICK], "pressing a menu item"),
        MenuOp::Close => (&[n::A_CANCEL], "closing a menu"),
    };
    let failed = |e: AXError| ax::error_for(e, doing);
    // It can be the menu that offers to close, or the item it belongs to.
    let menu = match op {
        MenuOp::Close => menu_of(item).map_err(failed)?,
        _ => None,
    };
    for el in menu.iter().chain([item]) {
        let offers = el.actions().map_err(failed)?;
        if let Some(action) = wanted.iter().find(|w| offers.iter().any(|o| o == *w)) {
            now()?;
            return read::done(el.perform(action), doing);
        }
    }
    Err(Error::refused(format!(
        "{doing}: no action for that is offered"
    )))
}
