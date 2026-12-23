//! The displays, and one window as a whole: where its app says it is, and
//! asking the app to move it, size it or put it into the Dock.
//!
//! Not run on macOS.
//!
//! Sources, read 2026-12-22: Apple's documentation of
//! `CGGetActiveDisplayList`, `CGDisplayBounds`, `CGDisplayCopyDisplayMode`,
//! `AXUIElementSetAttributeValue`, `AXUIElementIsAttributeSettable` and the
//! attributes `AXPosition`, `AXSize`, `AXMinimized` and `AXMenuBar`.
//!
//! `NSScreen.visibleFrame` would give the part of a display without the menu
//! bar and the Dock. Its documentation asks for an application object, and
//! the binding allows it on the main thread only; this engine has neither.
//! So the menu bar and the Dock are asked where they are.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;

use deskhawk_core::{Error, Rect, Result, WindowInfo};
use objc2_app_kit::NSRunningApplication;
use objc2_application_services::{AXError, AXValue, AXValueType};
use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGSize};
use objc2_core_graphics::{CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID};
use objc2_foundation::NSString;

use super::ax::{self, AxEl, Slot};
use super::capture;
use super::read::{self, MacHandle};
use crate::axnames as n;
use crate::desk::{self, KeptFree};
use crate::sys::{Handle, Put};
use crate::windows;

/// The app that draws the Dock.
const DOCK: &str = "com.apple.dock";

/// How long an app has to tell of all its windows, of which it is asked one
/// by one.
const TELLS: Duration = Duration::from_secs(2);

pub(crate) fn displays() -> Vec<(Rect, f64, bool)> {
    let main = CGMainDisplayID();
    capture::display_ids()
        .into_iter()
        .map(|id| {
            let mode = CGDisplayCopyDisplayMode(id);
            let points = CGDisplayMode::width(mode.as_deref());
            let pixels = CGDisplayMode::pixel_width(mode.as_deref());
            let scale = if points == 0 {
                1.0
            } else {
                pixels as f64 / points as f64
            };
            (capture::display_rect(id), scale, id == main)
        })
        .collect()
}

pub(crate) fn window_handle(info: &WindowInfo, list: &[WindowInfo]) -> Result<Handle> {
    let (mut found, described) = read::every_window(info.pid, TELLS)
        .map_err(|e| ax::error_for(e, "reading the app's windows"))?;
    let at = windows::sure_ax_window(info, list, &described)?.ok_or_else(|| {
        Error::refused(
            "the app has no accessibility element for this window, so nothing can be asked of it",
        )
    })?;
    Ok(Arc::new(MacHandle {
        el: found.swap_remove(at),
        role: n::R_WINDOW.to_string(),
    }))
}

/// The rectangle of an element; empty when it gives none.
fn rect_of(el: &AxEl) -> std::result::Result<Rect, AXError> {
    let slots = el.attrs(&ax::names(&[n::POSITION, n::SIZE]))?;
    let get = |i: usize| slots.get(i).and_then(Slot::value);
    Ok(ax::rect_from(
        get(0).and_then(ax::as_point),
        get(1).and_then(ax::as_size),
    ))
}

pub(crate) fn window_place(window: &Handle) -> Result<(Rect, bool)> {
    let el = &read::mac(window)?.el;
    let failed = |e: AXError| ax::error_for(e, "reading where the window is");
    let rect = rect_of(el).map_err(failed)?;
    if rect.is_empty() {
        return Err(Error::os("the app does not say where the window is"));
    }
    // A window that cannot be minimized need not have the attribute.
    let minimized = match el.attr(n::MINIMIZED) {
        Ok(value) => ax::as_bool(&value).unwrap_or(false),
        Err(e) if e == AXError::NoValue || e == AXError::AttributeUnsupported => false,
        Err(e) => return Err(failed(e)),
    };
    Ok((rect, minimized))
}

fn point(x: i32, y: i32) -> Option<CFRetained<AXValue>> {
    let p = CGPoint {
        x: f64::from(x),
        y: f64::from(y),
    };
    // SAFETY: `p` is a CGPoint, the type named in the call, which copies it.
    unsafe { AXValue::new(AXValueType::CGPoint, NonNull::from(&p).cast::<c_void>()) }
}

fn size(w: i32, h: i32) -> Option<CFRetained<AXValue>> {
    let s = CGSize {
        width: f64::from(w),
        height: f64::from(h),
    };
    // SAFETY: `s` is a CGSize, the type named in the call, which copies it.
    unsafe { AXValue::new(AXValueType::CGSize, NonNull::from(&s).cast::<c_void>()) }
}

/// `Ok(true)` when the app had not answered when the call gave up.
fn set(el: &AxEl, name: &str, value: Option<CFRetained<AXValue>>, doing: &str) -> Result<bool> {
    let value = value.ok_or_else(|| Error::os("the system made no value for it"))?;
    let value: &CFType = &value;
    read::done(el.set(name, value), doing)
}

pub(crate) fn put(window: &Handle, to: &Put, now: &dyn Fn() -> Result<()>) -> Result<bool> {
    let el = &read::mac(window)?.el;
    let allows = |name: &str, what: &str| match el.allows(name) {
        Ok(true) => Ok(()),
        Err(e) if e == AXError::CannotComplete || e == AXError::InvalidUIElement => Err(
            ax::error_for(e, "asking whether this window can be changed"),
        ),
        _ => Err(Error::refused(format!(
            "the app does not let this window be {what}"
        ))),
    };
    let place = |x: i32, y: i32| set(el, n::POSITION, point(x, y), "move");
    let resize = |w: i32, h: i32| set(el, n::SIZE, size(w, h), "resize");
    match *to {
        Put::At(x, y) => {
            allows(n::POSITION, "moved")?;
            now()?;
            place(x, y)
        }
        Put::Size(w, h) => {
            allows(n::SIZE, "resized")?;
            now()?;
            resize(w, h)
        }
        Put::Over(r) => {
            allows(n::POSITION, "moved")?;
            allows(n::SIZE, "resized")?;
            desk::put_over(now, &|| place(r.x, r.y), &|| resize(r.w, r.h))
        }
        Put::Minimized(yes) => {
            allows(n::MINIMIZED, "minimized or restored")?;
            now()?;
            let doing = if yes { "minimize" } else { "restore" };
            read::done(el.set_bool(n::MINIMIZED, yes), doing)
        }
    }
}

pub(crate) fn kept_free(window: &Handle) -> KeptFree {
    let height = |pid: u32| {
        let bar = AxEl::app(pid).element(n::MENU_BAR).ok()?;
        rect_of(&bar).ok().map(|bar| bar.h).filter(|h| *h > 0)
    };
    // The menu bar on screen is that of the app in front.
    let own = || read::mac(window).ok()?.el.pid();
    let front = read::focused_app_pid().and_then(height);
    KeptFree {
        menu_bar: front.or_else(|| own().and_then(height)),
        dock: dock().unwrap_or_default(),
    }
}

/// Where the Dock is: the rectangle of the list that holds its icons.
fn dock() -> Option<Rect> {
    let apps =
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(DOCK));
    let pid = apps.firstObject()?.processIdentifier();
    let pid = u32::try_from(pid).ok().filter(|pid| *pid > 0)?;
    let parts = AxEl::app(pid).children(n::CHILDREN).ok()?;
    let list = parts
        .into_iter()
        .find(|el| el.string(n::ROLE).as_deref() == Some(n::R_LIST))?;
    rect_of(&list).ok()
}
