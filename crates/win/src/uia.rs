//! UI Automation: the bulk read of one window and the pattern calls.
//!
//! Everything in this file runs on a pool worker (see `pool.rs`), inside the
//! multithreaded apartment.

use std::time::Instant;

use deskhawk_core::{Error, ErrorCode, Rect, Result};
use deskhawk_scene::scene::{self, RawNode};
use windows::core::{Interface, BSTR, HRESULT};
use windows::Win32::Foundation::{
    DISP_E_MEMBERNOTFOUND, E_ACCESSDENIED, E_NOTIMPL, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER, SAFEARRAY};
use windows::Win32::System::Ole::SafeArrayDestroy;
use windows::Win32::System::Variant::{VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_I4, VT_R8};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HTCLOSE, SMTO_ABORTIFHUNG, WM_NCHITTEST, WM_NULL,
};

use crate::pool::{Mta, Uia};

/// A read stops here and is marked truncated.
pub(crate) const MAX_ELEMENTS: usize = 5000;
/// Longest name kept, in UTF-16 units. Longer names are cut.
const MAX_NAME: usize = 1024;
/// Longest value kept, in UTF-16 units. Longer values are cut.
const MAX_VALUE: usize = 4096;
/// How long a window gets, during a read, to say what is at a point.
const HIT_TEST_MS: u32 = 100;

/// What one bulk read returns: nodes in document order and, beside each,
/// the live element it came from so it can be acted on later.
pub(crate) struct ReadOut {
    pub nodes: Vec<RawNode>,
    pub handles: Vec<Mta<IUIAutomationElement>>,
    pub truncated: bool,
    pub ms: f64,
}

/// Turn a COM error into the engine's error.
pub(crate) fn map_err(what: &str, e: &windows::core::Error) -> Error {
    let code = e.code().0 as u32;
    if code == UIA_E_ELEMENTNOTAVAILABLE {
        Error::new(ErrorCode::StaleRef, format!("{what}: the element is gone"))
    } else if code == UIA_E_TIMEOUT {
        Error::timeout(format!("{what}: the app did not answer"))
    } else if code == E_ACCESSDENIED.0 as u32 {
        Error::new(ErrorCode::NoAccess, format!("{what}: access denied"))
    } else if code == UIA_E_ELEMENTNOTENABLED {
        Error::refused(format!("{what}: the element is disabled"))
    } else if code == UIA_E_NOTSUPPORTED || code == UIA_E_INVALIDOPERATION {
        Error::refused(format!("{what}: the element does not support this"))
    } else {
        Error::os(format!("{what}: error 0x{code:08X}"))
    }
}

/// Create the automation object and the cache request for bulk reads.
/// `read_deadline_ms` bounds how long UI Automation itself waits for an app,
/// so a worker stuck in a hung app comes back.
pub(crate) fn create(read_deadline_ms: u64) -> Result<Uia> {
    // SAFETY: COM is initialised on this thread (the pool does it); the
    // calls below only pass valid interface pointers and constants.
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| map_err("create UI Automation", &e))?;
        if let Ok(a2) = automation.cast::<IUIAutomation2>() {
            let transaction = (read_deadline_ms.saturating_mul(2)).clamp(3_000, 20_000) as u32;
            let connection = read_deadline_ms.clamp(1_000, 2_000) as u32;
            let _ = a2.SetTransactionTimeout(transaction);
            let _ = a2.SetConnectionTimeout(connection);
        }
        let cache = automation
            .CreateCacheRequest()
            .map_err(|e| map_err("cache request", &e))?;
        for property in [
            UIA_RuntimeIdPropertyId,
            UIA_ControlTypePropertyId,
            UIA_NamePropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_HasKeyboardFocusPropertyId,
            UIA_AutomationIdPropertyId,
            UIA_ClassNamePropertyId,
            UIA_IsPasswordPropertyId,
            UIA_ValueValuePropertyId,
            UIA_ValueIsReadOnlyPropertyId,
            UIA_RangeValueValuePropertyId,
            UIA_ToggleToggleStatePropertyId,
            UIA_ExpandCollapseExpandCollapseStatePropertyId,
            UIA_SelectionItemIsSelectedPropertyId,
            UIA_IsInvokePatternAvailablePropertyId,
            UIA_IsValuePatternAvailablePropertyId,
            UIA_IsRangeValuePatternAvailablePropertyId,
            UIA_IsTogglePatternAvailablePropertyId,
            UIA_IsExpandCollapsePatternAvailablePropertyId,
            UIA_IsSelectionItemPatternAvailablePropertyId,
            UIA_IsScrollPatternAvailablePropertyId,
        ] {
            cache
                .AddProperty(property)
                .map_err(|e| map_err("cache request", &e))?;
        }
        let control_view = automation
            .ControlViewCondition()
            .map_err(|e| map_err("control view", &e))?;
        cache
            .SetTreeFilter(&control_view)
            .map_err(|e| map_err("cache request", &e))?;
        cache
            .SetTreeScope(TreeScope_Subtree)
            .map_err(|e| map_err("cache request", &e))?;
        cache
            .SetAutomationElementMode(AutomationElementMode_Full)
            .map_err(|e| map_err("cache request", &e))?;
        Ok(Uia { automation, cache })
    }
}

/// Read a whole window in one cross-process request and walk the cached
/// result. Stops at [`MAX_ELEMENTS`].
pub(crate) fn read_window(uia: &Uia, hwnd: HWND) -> Result<ReadOut> {
    let started = Instant::now();
    // SAFETY: valid interface pointers; `hwnd` is only a handle value, a
    // dead one makes the call fail cleanly.
    let root = unsafe { uia.automation.ElementFromHandleBuildCache(hwnd, &uia.cache) }
        .map_err(|e| map_err("read window", &e))?;
    let fetched = started.elapsed();

    let mut nodes = Vec::with_capacity(256);
    let mut handles = Vec::with_capacity(256);
    let mut truncated = false;
    let mut stack: Vec<(IUIAutomationElement, u16)> = vec![(root, 0)];
    while let Some((element, depth)) = stack.pop() {
        if nodes.len() >= MAX_ELEMENTS {
            truncated = true;
            break;
        }
        // SAFETY: `element` carries the cache built above; only cached
        // properties are read, which never leaves this process.
        nodes.push(unsafe { read_node(&element, depth) });
        // SAFETY: as above; a leaf has no cached children and returns an error.
        unsafe {
            if let Ok(children) = element.GetCachedChildren() {
                let count = children.Length().unwrap_or(0);
                for i in (0..count).rev() {
                    if let Ok(child) = children.GetElement(i) {
                        stack.push((child, depth.saturating_add(1)));
                    }
                }
            }
        }
        handles.push(Mta(element));
    }
    mark_own_close(&mut nodes, |x, y| hit_test(hwnd, x, y, HIT_TEST_MS));
    crate::debug(|| {
        let total = started.elapsed();
        format!(
            "read: {} elements, app answered in {:.1} ms, walk {:.1} ms",
            nodes.len(),
            fetched.as_secs_f64() * 1000.0,
            (total - fetched).as_secs_f64() * 1000.0
        )
    });
    Ok(ReadOut {
        nodes,
        handles,
        truncated,
        ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Mark the close button of the window's own title bar.
///
/// A standard title bar is an element directly under the window, and its
/// close button has the id "Close" in every language. An app that draws the
/// bar itself (Chrome, Electron) has no such element, but its window still
/// answers "close" to a hit test at the button, so buttons in a top corner
/// are asked about. Those of a standard bar are not: when an app hides that
/// bar, its elements keep a place where another button is now.
fn mark_own_close(nodes: &mut [RawNode], mut hit_test: impl FnMut(i32, i32) -> Option<usize>) {
    let window = nodes.first().map(|n| n.rect).unwrap_or_default();
    let mut in_title_bar = false;
    let mut answers = true;
    for n in nodes.iter_mut().skip(1) {
        if n.depth == 1 {
            in_title_bar = n.control_type == UIA_TitleBarControlTypeId.0;
        }
        if n.control_type != UIA_ButtonControlTypeId.0 {
            continue;
        }
        if in_title_bar {
            n.closes_window = n.aid == "Close";
        } else if answers && in_top_corner(&n.rect, &window) {
            let (x, y) = n.rect.center();
            match hit_test(x, y) {
                Some(at) => n.closes_window = at == HTCLOSE as usize,
                // Busy or hung: not asked again in this read.
                None => answers = false,
            }
        }
    }
}

/// Is a button within its own size of a top corner of the window?
pub(crate) fn in_top_corner(b: &Rect, window: &Rect) -> bool {
    let right = |r: &Rect| r.x.saturating_add(r.w);
    !b.is_empty()
        && b.y.abs_diff(window.y) <= b.h as u32
        && (b.x.abs_diff(window.x) <= b.w as u32 || right(b).abs_diff(right(window)) <= b.w as u32)
}

/// What a popup shows, in one line: what it is, then the texts in it.
/// `None` when it has none.
pub(crate) fn popup_line(nodes: &[RawNode]) -> Option<String> {
    const MOST: usize = 12;
    const LONGEST: usize = 120;
    let kind = nodes
        .iter()
        .map(|n| scene::role_name(n.control_type))
        .find(|role| matches!(*role, "tooltip" | "menu" | "list"))
        .unwrap_or("popup");
    // The popup's own name only when nothing in it has one.
    let mut names: Vec<&str> = Vec::new();
    for n in nodes.iter().skip(1).chain(nodes.first()) {
        let name = n.name.trim();
        let own = n.depth == 0 && !names.is_empty();
        if !name.is_empty() && !own && !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return None;
    }
    let more = if names.len() > MOST { ", ..." } else { "" };
    names.truncate(MOST);
    let cut = |name: &str| name.chars().take(LONGEST).collect::<String>();
    let names: Vec<String> = names.into_iter().map(cut).collect();
    Some(format!("{kind}: {}{more}", names.join(", ")))
}

/// What the window says is at a point of the screen. `None` when it does
/// not answer within `wait_ms`.
pub(crate) fn hit_test(hwnd: HWND, x: i32, y: i32, wait_ms: u32) -> Option<usize> {
    let point = LPARAM(((y as u16 as u32) << 16 | x as u16 as u32) as isize);
    let mut at = 0usize;
    // SAFETY: a question that changes nothing in the window and carries no
    // pointer; `at` outlives the call, which ends after `wait_ms`.
    let answered = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            point,
            SMTO_ABORTIFHUNG,
            wait_ms,
            Some(&mut at),
        )
    };
    (answered.0 != 0).then_some(at)
}

/// Does the window take messages now? A busy one does not within `wait_ms`.
pub(crate) fn answers(hwnd: HWND, wait_ms: u32) -> bool {
    // SAFETY: a message that does nothing and carries no pointer; the call
    // ends after `wait_ms`.
    let answered = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            wait_ms,
            None,
        )
    };
    answered.0 != 0
}

fn text(b: windows::core::Result<BSTR>, max: usize) -> String {
    match b {
        Ok(b) => {
            let units: &[u16] = &b;
            if units.len() > max {
                let mut s = String::from_utf16_lossy(&units[..max]);
                s.push('…');
                s
            } else {
                String::from_utf16_lossy(units)
            }
        }
        Err(_) => String::new(),
    }
}

/// A cached property as a VARIANT; `None` when the provider has none.
unsafe fn cached(element: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> Option<VARIANT> {
    // SAFETY: the caller guarantees `element` has a cache with this property.
    unsafe { element.GetCachedPropertyValue(property).ok() }
}

unsafe fn cached_bool(element: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> bool {
    // SAFETY: the union field read matches the checked variant type.
    unsafe {
        match cached(element, property) {
            Some(v) if v.vt() == VT_BOOL => v.Anonymous.Anonymous.Anonymous.boolVal.0 != 0,
            _ => false,
        }
    }
}

unsafe fn cached_i32(element: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> Option<i32> {
    // SAFETY: the union field read matches the checked variant type.
    unsafe {
        match cached(element, property) {
            Some(v) if v.vt() == VT_I4 => Some(v.Anonymous.Anonymous.Anonymous.lVal),
            _ => None,
        }
    }
}

unsafe fn cached_string(
    element: &IUIAutomationElement,
    property: UIA_PROPERTY_ID,
    max: usize,
) -> Option<String> {
    // SAFETY: the union field read matches the checked variant type; the
    // BSTR stays owned by the VARIANT, which frees it when dropped.
    unsafe {
        match cached(element, property) {
            Some(v) if v.vt() == VT_BSTR => {
                let b: &BSTR = &v.Anonymous.Anonymous.Anonymous.bstrVal;
                let units: &[u16] = b;
                if units.len() > max {
                    let mut s = String::from_utf16_lossy(&units[..max]);
                    s.push('…');
                    Some(s)
                } else {
                    Some(String::from_utf16_lossy(units))
                }
            }
            _ => None,
        }
    }
}

/// Copy the 32-bit integers out of a one-dimensional SAFEARRAY.
unsafe fn i32_array(array: *const SAFEARRAY) -> Vec<i32> {
    if array.is_null() {
        return Vec::new();
    }
    // SAFETY: `array` is a valid SAFEARRAY from UI Automation; its data is
    // `cElements` 4-byte integers when it has one dimension of 4-byte elements.
    unsafe {
        let a = &*array;
        if a.cDims != 1 || a.cbElements != 4 || a.pvData.is_null() {
            return Vec::new();
        }
        let len = a.rgsabound[0].cElements as usize;
        if len > 64 {
            return Vec::new();
        }
        std::slice::from_raw_parts(a.pvData as *const i32, len).to_vec()
    }
}

unsafe fn runtime_id(element: &IUIAutomationElement) -> Vec<i32> {
    // SAFETY: the variant type is checked before the array pointer is read;
    // the array from GetRuntimeId is owned here and destroyed after copying.
    unsafe {
        if let Some(v) = cached(element, UIA_RuntimeIdPropertyId) {
            if v.vt().0 == (VT_ARRAY.0 | VT_I4.0) {
                return i32_array(v.Anonymous.Anonymous.Anonymous.parray);
            }
        }
        match element.GetRuntimeId() {
            Ok(array) if !array.is_null() => {
                let ids = i32_array(array);
                let _ = SafeArrayDestroy(array);
                ids
            }
            _ => Vec::new(),
        }
    }
}

/// One element from its cache. Never calls into the other process, except
/// for the runtime id of providers that did not cache it.
unsafe fn read_node(element: &IUIAutomationElement, depth: u16) -> RawNode {
    // SAFETY: the caller guarantees the element carries the bulk cache.
    unsafe {
        let password = password_or_unknown(element.CachedIsPassword());
        let can_value = cached_bool(element, UIA_IsValuePatternAvailablePropertyId);
        let can_range = cached_bool(element, UIA_IsRangeValuePatternAvailablePropertyId);
        let can_toggle = cached_bool(element, UIA_IsTogglePatternAvailablePropertyId);
        let can_expand = cached_bool(element, UIA_IsExpandCollapsePatternAvailablePropertyId);
        let can_select = cached_bool(element, UIA_IsSelectionItemPatternAvailablePropertyId);

        // The value of a password element is never copied out of the cache.
        let value = if password {
            None
        } else if can_value {
            Some(cached_string(element, UIA_ValueValuePropertyId, MAX_VALUE).unwrap_or_default())
        } else if can_range {
            match cached(element, UIA_RangeValueValuePropertyId) {
                Some(v) if v.vt() == VT_R8 => {
                    let number = v.Anonymous.Anonymous.Anonymous.dblVal;
                    Some(if number.fract() == 0.0 && number.abs() < 1e15 {
                        format!("{}", number as i64)
                    } else {
                        format!("{number}")
                    })
                }
                _ => None,
            }
        } else {
            None
        };
        let read_only = can_value && cached_bool(element, UIA_ValueIsReadOnlyPropertyId);
        let rect = element
            .CachedBoundingRectangle()
            .map(|r| Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top))
            .unwrap_or_default();

        RawNode {
            runtime_id: runtime_id(element),
            control_type: element.CachedControlType().map(|c| c.0).unwrap_or(0),
            name: text(element.CachedName(), MAX_NAME),
            value,
            rect,
            depth,
            enabled: element
                .CachedIsEnabled()
                .map(|b| b.as_bool())
                .unwrap_or(false),
            focused: element
                .CachedHasKeyboardFocus()
                .map(|b| b.as_bool())
                .unwrap_or(false),
            offscreen: element
                .CachedIsOffscreen()
                .map(|b| b.as_bool())
                .unwrap_or(false),
            password,
            aid: text(element.CachedAutomationId(), 256),
            class_name: text(element.CachedClassName(), 256),
            toggle: if can_toggle {
                cached_i32(element, UIA_ToggleToggleStatePropertyId)
            } else {
                None
            },
            expand: if can_expand {
                cached_i32(element, UIA_ExpandCollapseExpandCollapseStatePropertyId)
            } else {
                None
            },
            selected: if can_select {
                Some(cached_bool(element, UIA_SelectionItemIsSelectedPropertyId))
            } else {
                None
            },
            can_invoke: cached_bool(element, UIA_IsInvokePatternAvailablePropertyId),
            can_set: can_value && !read_only,
            can_toggle,
            can_expand,
            can_select,
            can_scroll: cached_bool(element, UIA_IsScrollPatternAvailablePropertyId),
            closes_window: false,
        }
    }
}

// ------------------------------------------------------------ pattern calls

fn pattern<T: Interface>(
    element: &IUIAutomationElement,
    id: UIA_PATTERN_ID,
    action: &str,
) -> Result<T> {
    // SAFETY: a live element; the call fails cleanly when the element is
    // gone or lacks the pattern.
    unsafe { element.GetCurrentPatternAs::<T>(id) }.map_err(|e| {
        let mapped = map_err(action, &e);
        if mapped.code == ErrorCode::Os {
            Error::refused(format!("the element has no {action} action"))
        } else {
            mapped
        }
    })
}

pub(crate) fn invoke(element: &IUIAutomationElement) -> Result<()> {
    let p: IUIAutomationInvokePattern = pattern(element, UIA_InvokePatternId, "invoke")?;
    // SAFETY: a live pattern object.
    unsafe { p.Invoke() }.map_err(|e| map_err("invoke", &e))
}

pub(crate) fn set_value(element: &IUIAutomationElement, text: &str) -> Result<()> {
    let p: IUIAutomationValuePattern = pattern(element, UIA_ValuePatternId, "set")?;
    // SAFETY: a live pattern object and an owned BSTR.
    unsafe { p.SetValue(&BSTR::from(text)) }.map_err(|e| map_err("set", &e))
}

/// Toggle once, or with `to` toggle until the state matches (three tries).
pub(crate) fn toggle(element: &IUIAutomationElement, to: Option<bool>) -> Result<()> {
    let p: IUIAutomationTogglePattern = pattern(element, UIA_TogglePatternId, "toggle")?;
    // SAFETY: a live pattern object.
    unsafe {
        let Some(want) = to else {
            return p.Toggle().map_err(|e| map_err("toggle", &e));
        };
        let want = if want {
            ToggleState_On
        } else {
            ToggleState_Off
        };
        for _ in 0..3 {
            if p.CurrentToggleState().map_err(|e| map_err("toggle", &e))? == want {
                return Ok(());
            }
            p.Toggle().map_err(|e| map_err("toggle", &e))?;
        }
        if p.CurrentToggleState().map_err(|e| map_err("toggle", &e))? == want {
            Ok(())
        } else {
            Err(Error::refused(
                "toggle: the control did not reach the wanted state in three tries",
            ))
        }
    }
}

pub(crate) fn select(element: &IUIAutomationElement) -> Result<()> {
    let p: IUIAutomationSelectionItemPattern =
        pattern(element, UIA_SelectionItemPatternId, "select")?;
    // SAFETY: a live pattern object.
    unsafe { p.Select() }.map_err(|e| map_err("select", &e))
}

pub(crate) fn expand(element: &IUIAutomationElement, open: bool) -> Result<()> {
    let p: IUIAutomationExpandCollapsePattern =
        pattern(element, UIA_ExpandCollapsePatternId, "expand")?;
    // SAFETY: a live pattern object.
    unsafe {
        if open {
            p.Expand()
        } else {
            p.Collapse()
        }
    }
    .map_err(|e| map_err(if open { "expand" } else { "collapse" }, &e))
}

/// Scroll by wheel notches through the scroll pattern: three small steps per notch.
pub(crate) fn scroll(element: &IUIAutomationElement, dx: i32, dy: i32) -> Result<()> {
    let p: IUIAutomationScrollPattern = pattern(element, UIA_ScrollPatternId, "scroll")?;
    let amount = |n: i32| {
        if n > 0 {
            ScrollAmount_SmallIncrement
        } else if n < 0 {
            ScrollAmount_SmallDecrement
        } else {
            ScrollAmount_NoAmount
        }
    };
    let steps = (dx.unsigned_abs().max(dy.unsigned_abs()) as usize * 3).min(90);
    let (mut left_x, mut left_y) = (
        dx.unsigned_abs() as usize * 3,
        dy.unsigned_abs() as usize * 3,
    );
    for _ in 0..steps {
        let h = if left_x > 0 {
            amount(dx)
        } else {
            ScrollAmount_NoAmount
        };
        let v = if left_y > 0 {
            amount(dy)
        } else {
            ScrollAmount_NoAmount
        };
        left_x = left_x.saturating_sub(1);
        left_y = left_y.saturating_sub(1);
        // SAFETY: a live pattern object.
        unsafe { p.Scroll(h, v) }.map_err(|e| map_err("scroll", &e))?;
    }
    Ok(())
}

/// Scroll the element into view when it can do that. Not being able to is fine.
pub(crate) fn scroll_into_view(element: &IUIAutomationElement) {
    // SAFETY: a live element; failures are ignored on purpose.
    unsafe {
        if let Ok(p) =
            element.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
        {
            let _ = p.ScrollIntoView();
        }
    }
}

pub(crate) fn set_focus(element: &IUIAutomationElement) -> Result<()> {
    // SAFETY: a live element.
    unsafe { element.SetFocus() }.map_err(|e| map_err("focus", &e))
}

/// The element's rectangle right now, asked from the app.
pub(crate) fn current_rect(element: &IUIAutomationElement) -> Result<Rect> {
    // SAFETY: a live element.
    let r = unsafe { element.CurrentBoundingRectangle() }.map_err(|e| map_err("rectangle", &e))?;
    Ok(Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// The shortcuts an app tells for a menu item, such as "Ctrl+S", with ";"
/// between them. Empty when it tells none. Some tell the shortcut as the key
/// that is marked in the name, so that one is asked for too.
pub(crate) fn shortcuts(element: &IUIAutomationElement) -> Result<String> {
    // SAFETY: a live element.
    told_shortcuts(unsafe { [element.CurrentAcceleratorKey(), element.CurrentAccessKey()] })
}

/// Both answers together. Only the codes that say that the app has no such
/// property mean that there is no shortcut. After any other error, such as
/// that the element is gone, it is not known whether there is one.
fn told_shortcuts(told: [windows::core::Result<BSTR>; 2]) -> Result<String> {
    let lacks = |e: &windows::core::Error| {
        let not_supported = HRESULT(UIA_E_NOTSUPPORTED as i32);
        [not_supported, E_NOTIMPL, DISP_E_MEMBERNOTFOUND].contains(&e.code())
    };
    let mut out = Vec::new();
    for one in told {
        match one {
            // An app that does not have the one can have the other.
            Err(e) if lacks(&e) => {}
            Err(e) => return Err(map_err("shortcut", &e)),
            one => out.push(text(one, MAX_NAME)),
        }
    }
    out.retain(|one| !one.is_empty());
    Ok(out.join(";"))
}

/// What `menu` asks of an item, each an action the item itself offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuOp {
    Expand,
    Collapse,
    Invoke,
    Toggle,
    Select,
}

/// Run one of a menu item's own actions. The app is asked for the action
/// first, which can take it some time, so `now` has the last word: it is
/// asked right before the action goes out.
pub(crate) fn menu_op(
    element: &IUIAutomationElement,
    op: MenuOp,
    now: &dyn Fn() -> Result<()>,
) -> Result<()> {
    match op {
        MenuOp::Expand => {
            let p: IUIAutomationExpandCollapsePattern =
                pattern(element, UIA_ExpandCollapsePatternId, "expand")?;
            now()?;
            // SAFETY: a live pattern object.
            unsafe { p.Expand() }.map_err(|e| map_err("expand", &e))
        }
        MenuOp::Collapse => {
            let p: IUIAutomationExpandCollapsePattern =
                pattern(element, UIA_ExpandCollapsePatternId, "collapse")?;
            now()?;
            // SAFETY: a live pattern object.
            unsafe { p.Collapse() }.map_err(|e| map_err("collapse", &e))
        }
        MenuOp::Invoke => {
            let p: IUIAutomationInvokePattern = pattern(element, UIA_InvokePatternId, "invoke")?;
            now()?;
            // SAFETY: a live pattern object.
            unsafe { p.Invoke() }.map_err(|e| map_err("invoke", &e))
        }
        MenuOp::Toggle => {
            let p: IUIAutomationTogglePattern = pattern(element, UIA_TogglePatternId, "toggle")?;
            now()?;
            // SAFETY: a live pattern object.
            unsafe { p.Toggle() }.map_err(|e| map_err("toggle", &e))
        }
        MenuOp::Select => {
            let p: IUIAutomationSelectionItemPattern =
                pattern(element, UIA_SelectionItemPatternId, "select")?;
            now()?;
            // SAFETY: a live pattern object.
            unsafe { p.Select() }.map_err(|e| map_err("select", &e))
        }
    }
}

/// Is the element that has keyboard focus a password field?
pub(crate) fn focused_is_password(uia: &Uia) -> Result<bool> {
    // SAFETY: valid interface pointers.
    unsafe {
        let focused = uia
            .automation
            .GetFocusedElement()
            .map_err(|e| map_err("focused element", &e))?;
        Ok(password_or_unknown(focused.CurrentIsPassword()))
    }
}

/// Is this element a password field now? Asks the app.
///
/// The system's own provider for a plain edit field keeps the answer it gave
/// first for as long as the element is held (measured), so a control with a
/// window of its own is asked again through a new element.
pub(crate) fn is_password(uia: &Uia, element: &IUIAutomationElement) -> bool {
    // SAFETY: valid interface pointers; the handle is only passed back.
    unsafe {
        let again = || {
            let window = element.CurrentNativeWindowHandle()?;
            if window.is_invalid() {
                return Ok(false.into());
            }
            uia.automation
                .ElementFromHandle(window)?
                .CurrentIsPassword()
        };
        password_or_unknown(element.CurrentIsPassword()) || password_or_unknown(again())
    }
}

/// The element that has keyboard focus.
pub(crate) fn focused(uia: &Uia) -> Result<Mta<IUIAutomationElement>> {
    // SAFETY: valid interface pointers.
    unsafe { uia.automation.GetFocusedElement() }
        .map(Mta)
        .map_err(|e| map_err("focused element", &e))
}

/// How many parents of the element with the focus are looked at.
const FOCUS_PARENTS: usize = 8;

/// Is the keyboard focus in this element, or in a part of it, as in the edit
/// of a combo box?
pub(crate) fn holds_focus(uia: &Uia, element: &IUIAutomationElement) -> Result<bool> {
    let mut at = focused(uia)?.0;
    // SAFETY: valid interface pointers.
    let walker = unsafe { uia.automation.RawViewWalker() }.map_err(|e| map_err("parents", &e))?;
    for _ in 0..=FOCUS_PARENTS {
        // SAFETY: two live elements.
        let same = unsafe { uia.automation.CompareElements(&at, element) }
            .map_err(|e| map_err("focused element", &e))?;
        if same.as_bool() {
            return Ok(true);
        }
        // SAFETY: a live element. The desktop has no parent, which is an error here.
        match unsafe { walker.GetParentElement(&at) } {
            Ok(parent) => at = parent,
            Err(_) => return Ok(false),
        }
    }
    Ok(false)
}

/// All text of a field, asked from the app. `None` when it cannot be read, is
/// longer than `most` UTF-16 units, or belongs to what may be a password.
pub(crate) fn field_text(uia: &Uia, element: &IUIAutomationElement, most: usize) -> Option<String> {
    if is_password(uia, element) {
        return None;
    }
    // SAFETY: a live element; the strings are owned here.
    let text = unsafe {
        let value = element
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .and_then(|p| p.CurrentValue())
            .ok();
        match value {
            Some(text) if !text.is_empty() => text,
            // An editor for whole documents may have its text elsewhere.
            empty => element
                .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                .and_then(|p| p.DocumentRange())
                .and_then(|all| all.GetText(i32::try_from(most).map_or(-1, |n| n + 1)))
                .ok()
                .or(empty)?,
        }
    };
    let units: &[u16] = &text;
    (units.len() <= most).then(|| String::from_utf16_lossy(units))
}

/// The IsPassword property as read. A read that failed counts as a password
/// field, so its value is never read or echoed.
fn password_or_unknown(read: windows::core::Result<windows::core::BOOL>) -> bool {
    read.map(|b| b.as_bool()).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::BOOL;
    use windows::Win32::Foundation::E_FAIL;

    /// The field is far from every screen, so nobody sees it.
    #[test]
    fn a_field_that_becomes_a_password_field_is_noticed_on_the_element_held() {
        use windows::core::w;
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::*;
        const EM_SETPASSWORDCHAR: u32 = 0xCC;
        let (tx, rx) = std::sync::mpsc::channel();
        let owner = std::thread::spawn(move || {
            // SAFETY: a window of this thread, which serves it until told to
            // end; the system takes it away with the thread.
            unsafe {
                let field = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    w!("Edit"),
                    w!("a text"),
                    WS_POPUP | WS_VISIBLE,
                    27_000,
                    27_000,
                    80,
                    20,
                    None,
                    None,
                    None,
                    None,
                );
                let thread = windows::Win32::System::Threading::GetCurrentThreadId();
                tx.send((field.expect("a field").0 as usize, thread))
                    .unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
        });
        let (field, thread) = rx.recv().unwrap();
        let engine = crate::engine::Engine::bare();
        let read = move |uia: &Uia| {
            let field = HWND(field as *mut core::ffi::c_void);
            // SAFETY: the window lives until the end of the test.
            unsafe {
                let held = uia.automation.ElementFromHandle(field).unwrap();
                let before = is_password(uia, &held);
                SendMessageW(field, EM_SETPASSWORDCHAR, Some(WPARAM(42)), Some(LPARAM(0)));
                Ok((before, is_password(uia, &held)))
            }
        };
        let answers = engine.pool.run(std::time::Duration::from_secs(10), read);
        // SAFETY: a message to the thread this test started.
        unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        owner.join().unwrap();
        assert_eq!(answers.unwrap(), (false, true));
    }

    #[test]
    fn only_an_app_that_does_not_have_the_property_counts_as_one_without_a_shortcut() {
        let has = |key: &str| Ok(BSTR::from(key));
        let fails = |code: HRESULT| Err(windows::core::Error::from(code));
        assert_eq!(told_shortcuts([has(""), has("")]).unwrap(), "");
        let both = told_shortcuts([has("Ctrl+Q"), has("x")]);
        assert_eq!(both.unwrap(), "Ctrl+Q;x");
        for code in [
            HRESULT(UIA_E_NOTSUPPORTED as i32),
            E_NOTIMPL,
            DISP_E_MEMBERNOTFOUND,
        ] {
            // An app that does not have the one can have the other.
            let one = told_shortcuts([fails(code), has("Alt+F4")]);
            assert_eq!(one.unwrap(), "Alt+F4", "{code:?}");
            assert_eq!(told_shortcuts([fails(code), fails(code)]).unwrap(), "");
        }
        for (code, means) in [
            (UIA_E_ELEMENTNOTAVAILABLE as i32, ErrorCode::StaleRef),
            (UIA_E_TIMEOUT as i32, ErrorCode::Timeout),
            (E_ACCESSDENIED.0, ErrorCode::NoAccess),
            (E_FAIL.0, ErrorCode::Os),
            // RPC_E_DISCONNECTED, and that the server threw an exception.
            (0x8001_0108_u32 as i32, ErrorCode::Os),
            (0x8001_0105_u32 as i32, ErrorCode::Os),
        ] {
            let code = HRESULT(code);
            for told in [[fails(code), has("")], [has("Ctrl+S"), fails(code)]] {
                let error = told_shortcuts(told).expect_err("it says nothing");
                assert_eq!(error.code, means, "{code:?}");
            }
        }
    }

    #[test]
    fn a_failed_password_read_counts_as_a_password() {
        assert!(password_or_unknown(Err(windows::core::Error::from(E_FAIL))));
        assert!(password_or_unknown(Ok(BOOL(1))));
        assert!(!password_or_unknown(Ok(BOOL(0))));
    }

    fn node(kind: UIA_CONTROLTYPE_ID, aid: &str, depth: u16, rect: Rect) -> RawNode {
        RawNode {
            control_type: kind.0,
            aid: aid.to_string(),
            depth,
            rect,
            ..RawNode::default()
        }
    }

    fn button(aid: &str, depth: u16, rect: Rect) -> RawNode {
        node(UIA_ButtonControlTypeId, aid, depth, rect)
    }

    fn marked(nodes: &[RawNode]) -> Vec<usize> {
        let all = nodes.iter().enumerate();
        all.filter(|(_, n)| n.closes_window)
            .map(|(i, _)| i)
            .collect()
    }

    /// A maximized browser window at 150 % scaling, places as measured.
    fn browser() -> Vec<RawNode> {
        let full = Rect::new(-11, -11, 2582, 1390);
        vec![
            node(UIA_WindowControlTypeId, "", 0, full),
            node(UIA_PaneControlTypeId, "", 1, full),
            button("", 4, Rect::new(9, 9, 42, 42)),
            button("", 5, Rect::new(360, 21, 24, 24)),
            button("", 5, Rect::new(2423, 0, 69, 60)),
            button("", 5, Rect::new(2492, 0, 70, 60)),
            button("", 9, Rect::new(2480, 180, 48, 48)),
        ]
    }

    #[test]
    fn a_bar_the_app_draws_is_told_by_the_windows_own_answer() {
        let mut nodes = browser();
        let mut asked = Vec::new();
        mark_own_close(&mut nodes, |x, y| {
            asked.push((x, y));
            Some(if x >= 2492 { HTCLOSE as usize } else { 1 })
        });
        assert_eq!(marked(&nodes), [5]);
        // Neither the close button of a tab nor one in the page is asked about.
        assert_eq!(asked, [(30, 30), (2527, 30)]);
    }

    #[test]
    fn a_window_that_does_not_answer_is_asked_once() {
        let mut nodes = browser();
        let mut asked = 0;
        mark_own_close(&mut nodes, |_, _| {
            asked += 1;
            None
        });
        assert_eq!((asked, marked(&nodes)), (1, vec![]));
    }

    #[test]
    fn a_standard_title_bar_is_told_by_its_id_wherever_it_says_it_is() {
        let mut nodes = vec![
            node(UIA_WindowControlTypeId, "", 0, Rect::new(0, 0, 900, 600)),
            node(UIA_TitleBarControlTypeId, "TitleBar", 1, Rect::default()),
            // Left from before the app drew over it: Close is there now.
            button("Maximize", 2, Rect::new(830, 2, 35, 35)),
            button("Close", 2, Rect::default()),
            // A document window inside, with a title bar of its own.
            node(UIA_WindowControlTypeId, "", 1, Rect::new(200, 90, 400, 300)),
            node(UIA_TitleBarControlTypeId, "TitleBar", 2, Rect::default()),
            button("Close", 3, Rect::new(560, 92, 36, 28)),
        ];
        mark_own_close(&mut nodes, |_, _| Some(HTCLOSE as usize));
        assert_eq!(marked(&nodes), [3]);
    }

    #[test]
    fn a_popup_is_told_by_its_kind_and_the_texts_in_it() {
        let named = |kind: UIA_CONTROLTYPE_ID, name: &str, depth: u16| {
            let mut n = node(kind, "", depth, Rect::new(0, 0, 90, 20));
            n.name = name.into();
            n
        };
        let tip = [named(UIA_ToolTipControlTypeId, "Save (Ctrl+S)", 0)];
        assert_eq!(popup_line(&tip).as_deref(), Some("tooltip: Save (Ctrl+S)"));
        // Its own name says nothing more than its items do.
        let menu = [
            named(UIA_MenuControlTypeId, "Context", 0),
            named(UIA_MenuItemControlTypeId, "Cut", 1),
            named(UIA_SeparatorControlTypeId, "", 1),
            named(UIA_MenuItemControlTypeId, "Copy", 1),
            named(UIA_TextControlTypeId, "Copy", 2),
        ];
        assert_eq!(popup_line(&menu).as_deref(), Some("menu: Cut, Copy"));
        // A tooltip an app draws in a window of its own.
        let drawn = [
            named(UIA_PaneControlTypeId, "", 0),
            named(UIA_ToolTipControlTypeId, "Back", 1),
        ];
        assert_eq!(popup_line(&drawn).as_deref(), Some("tooltip: Back"));
        let long: Vec<RawNode> = (0..20)
            .map(|i| named(UIA_ListItemControlTypeId, &format!("{i}").repeat(200), 1))
            .collect();
        let line = popup_line(&long).unwrap();
        assert!(line.ends_with(", ...") && line.chars().count() < 12 * 123 + 20);
        // The shadow of a menu, for one, has nothing to say.
        assert_eq!(popup_line(&[named(UIA_PaneControlTypeId, " ", 0)]), None);
        assert_eq!(popup_line(&[]), None);
    }

    #[test]
    fn the_close_button_can_be_at_the_left_top() {
        let window = Rect::new(100, 100, 800, 600);
        assert!(in_top_corner(&Rect::new(108, 100, 46, 32), &window));
        assert!(in_top_corner(&Rect::new(846, 100, 46, 32), &window));
        assert!(!in_top_corner(&Rect::new(846, 140, 46, 32), &window));
        assert!(!in_top_corner(&Rect::new(400, 100, 46, 32), &window));
        assert!(!in_top_corner(&Rect::default(), &Rect::default()));
    }
}
