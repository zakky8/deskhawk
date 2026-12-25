//! Real input: Quartz events, each tagged as the engine's own.
//!
//! Run on macOS in CI only, with a key press and a click. Scrolling and what
//! `hover`, `drag`, `hold` and `click --with` send have not run there.
//!
//! The tag (`INPUT_TAG`) travels in the event's source user data. The guard's
//! event tap reads it back and so tells this input from the person's.

use std::time::Duration;

use deskhawk_core::{Error, ErrorCode, MouseButton, Result};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventType, CGMouseButton, CGPreflightPostEventAccess, CGScrollEventUnit,
};

use crate::keycodes::MacKey;
use crate::permission::no_accessibility;
use crate::plan::{self, InputEvent};
use crate::INPUT_TAG;

fn point(x: i32, y: i32) -> CGPoint {
    CGPoint {
        x: x as f64,
        y: y as f64,
    }
}

fn button_parts(button: MouseButton, down: bool) -> (CGEventType, CGMouseButton) {
    match (button, down) {
        (MouseButton::Left, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
        (MouseButton::Left, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
        (MouseButton::Right, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
        (MouseButton::Right, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
        (MouseButton::Middle, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
        (MouseButton::Middle, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
    }
}

/// The kind of a move with this button down.
fn drag_parts(button: MouseButton) -> (CGEventType, CGMouseButton) {
    match button {
        MouseButton::Left => (CGEventType::LeftMouseDragged, CGMouseButton::Left),
        MouseButton::Right => (CGEventType::RightMouseDragged, CGMouseButton::Right),
        MouseButton::Middle => (CGEventType::OtherMouseDragged, CGMouseButton::Center),
    }
}

/// Is this key down now, on a keyboard or through a posted event? For a
/// modifier either side counts.
pub(crate) fn key_down(key: MacKey) -> bool {
    const NOW: CGEventSourceStateID = CGEventSourceStateID::CombinedSessionState;
    if key.flag == 0 {
        CGEventSource::key_state(NOW, key.code)
    } else {
        CGEventSource::flags_state(NOW).0 & key.flag != 0
    }
}

/// Is a mouse button down now?
pub(crate) fn button_down() -> bool {
    [
        CGMouseButton::Left,
        CGMouseButton::Right,
        CGMouseButton::Center,
    ]
    .into_iter()
    .any(|b| CGEventSource::button_state(CGEventSourceStateID::CombinedSessionState, b))
}

/// Build the Quartz event for one planned event. `None` for a pause, and
/// when the system would not make the event.
fn build(source: Option<&CGEventSource>, ev: &InputEvent) -> Option<CFRetained<CGEvent>> {
    match ev {
        InputEvent::Pause { .. } => None,
        InputEvent::Move { x, y } => CGEvent::new_mouse_event(
            source,
            CGEventType::MouseMoved,
            point(*x, *y),
            CGMouseButton::Left,
        ),
        InputEvent::Drag { x, y, button } => {
            let (kind, which) = drag_parts(*button);
            CGEvent::new_mouse_event(source, kind, point(*x, *y), which)
        }
        InputEvent::Down {
            x,
            y,
            button,
            clicks,
            flags,
        }
        | InputEvent::Up {
            x,
            y,
            button,
            clicks,
            flags,
        } => {
            let (kind, which) = button_parts(*button, matches!(ev, InputEvent::Down { .. }));
            let event = CGEvent::new_mouse_event(source, kind, point(*x, *y), which)?;
            // What makes the second press of a pair a double click.
            CGEvent::set_integer_value_field(
                Some(&event),
                CGEventField::MouseEventClickState,
                *clicks as i64,
            );
            if *flags != 0 {
                let own = CGEvent::flags(Some(&event)).0;
                CGEvent::set_flags(Some(&event), CGEventFlags(own | *flags));
            }
            Some(event)
        }
        InputEvent::Key { code, down, flags } => {
            let event = CGEvent::new_keyboard_event(source, *code, *down)?;
            // Apps read a shortcut from the flags on the key event itself.
            CGEvent::set_flags(Some(&event), CGEventFlags(*flags));
            Some(event)
        }
        InputEvent::Text { units, down } => {
            let event = CGEvent::new_keyboard_event(source, 0, *down)?;
            CGEvent::set_flags(Some(&event), CGEventFlags(0));
            // SAFETY: the pointer and the length describe `units`, which outlives the call; the call copies them.
            unsafe {
                CGEvent::keyboard_set_unicode_string(Some(&event), units.len() as _, units.as_ptr())
            };
            Some(event)
        }
        InputEvent::Wheel { wheel1, wheel2, .. } => CGEvent::new_scroll_wheel_event2(
            source,
            CGScrollEventUnit::Line,
            2,
            *wheel1,
            *wheel2,
            0,
        ),
    }
}

fn post(source: Option<&CGEventSource>, ev: &InputEvent) -> bool {
    if let InputEvent::Pause { ms } = ev {
        std::thread::sleep(Duration::from_millis(*ms as u64));
        return true;
    }
    let Some(event) = build(source, ev) else {
        return false;
    };
    CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceUserData, INPUT_TAG);
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    true
}

/// Post the events in order. When one cannot be made, whatever is still
/// held down is let go before the error is returned.
pub(crate) fn send(events: &[InputEvent]) -> Result<()> {
    if !CGPreflightPostEventAccess() {
        return Err(Error::new(ErrorCode::NoAccess, no_accessibility()));
    }
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
    let source = source.as_deref();
    CGEventSource::set_user_data(source, INPUT_TAG);
    for (sent, ev) in events.iter().enumerate() {
        if !post(source, ev) {
            for release in plan::releases(events, sent) {
                let _ = post(source, &release);
            }
            return Err(Error::os(format!(
                "the system did not make input event {} of {}",
                sent + 1,
                events.len()
            )));
        }
    }
    Ok(())
}
