//! Tests that need macOS itself. CI runs them with the other unit tests on a
//! hosted macOS runner. Elsewhere
//! `cargo check --target aarch64-apple-darwin --all-targets` compiles them.
//! On a Mac they are part of `cargo test` (TESTING.md, step 1).
//!
//! None of them needs a permission, reads another app, or posts input.

use objc2_app_kit::{
    NSAccessibilityCancelAction, NSAccessibilityListRole, NSAccessibilityMenuBarAttribute,
    NSAccessibilityMenuBarItemRole, NSAccessibilityMenuItemRole, NSAccessibilityPositionAttribute,
    NSAccessibilitySelectedAttribute, NSAccessibilitySizeAttribute,
};
use objc2_app_kit::{
    NSAccessibilityDateTimeAreaRole, NSAccessibilityDisclosingAttribute,
    NSAccessibilityExpandedAttribute, NSAccessibilityFocusedUIElementAttribute,
    NSAccessibilityFocusedWindowAttribute, NSAccessibilityFocusedWindowChangedNotification,
    NSAccessibilityFrontmostAttribute, NSAccessibilityHeadingRole,
    NSAccessibilityIdentifierAttribute, NSAccessibilityLayoutChangedNotification,
    NSAccessibilityLinkRole, NSAccessibilityListMarkerRole, NSAccessibilityMinimizedAttribute,
    NSAccessibilityPageRole, NSAccessibilityParentAttribute, NSAccessibilityPickAction,
    NSAccessibilityPressAction, NSAccessibilityRaiseAction, NSAccessibilityRoleAttribute,
    NSAccessibilityScrollToVisibleAction, NSAccessibilitySecureTextFieldSubrole,
    NSAccessibilityShowMenuAction, NSAccessibilityStandardWindowSubrole,
    NSAccessibilitySubroleAttribute, NSAccessibilitySwitchSubrole, NSAccessibilityTabButtonSubrole,
    NSAccessibilityTextLinkSubrole, NSAccessibilityTitleChangedNotification,
    NSAccessibilityToggleSubrole, NSAccessibilityUIElementDestroyedNotification,
    NSAccessibilityValueChangedNotification, NSAccessibilityWebAreaRole,
    NSAccessibilityWindowAttribute, NSAccessibilityWindowCreatedNotification,
};
use objc2_application_services::AXError;
use objc2_core_foundation::{CFNumber, CFRetained, CFType};
use objc2_foundation::NSString;

use super::ax::{cfstr, Slot};
use super::{capture, desk, menus, MacSys};
use crate::axnames as n;
use crate::sys::Sys;
use crate::MacConfig;

/// The names written out in `axnames.rs`, beside the constant AppKit exports
/// for the same thing.
fn pairs() -> Vec<(&'static str, &'static NSString)> {
    // SAFETY: these are constant strings that AppKit exports, valid for the whole process.
    unsafe {
        vec![
            (n::R_LINK, NSAccessibilityLinkRole),
            (n::R_HEADING, NSAccessibilityHeadingRole),
            (n::R_WEB_AREA, NSAccessibilityWebAreaRole),
            (n::R_DATE_TIME_AREA, NSAccessibilityDateTimeAreaRole),
            (n::R_PAGE, NSAccessibilityPageRole),
            (n::R_LIST_MARKER, NSAccessibilityListMarkerRole),
            (n::S_TAB_BUTTON, NSAccessibilityTabButtonSubrole),
            (n::S_TEXT_LINK, NSAccessibilityTextLinkSubrole),
            (n::A_SCROLL_TO_VISIBLE, NSAccessibilityScrollToVisibleAction),
            (n::WINDOW, NSAccessibilityWindowAttribute),
            (n::FOCUSED_WINDOW, NSAccessibilityFocusedWindowAttribute),
            (n::S_STANDARD_WINDOW, NSAccessibilityStandardWindowSubrole),
            // A sample of the names taken from the reference crate, so a
            // slip there shows too.
            (n::ROLE, NSAccessibilityRoleAttribute),
            (n::SUBROLE, NSAccessibilitySubroleAttribute),
            (n::PARENT, NSAccessibilityParentAttribute),
            (n::EXPANDED, NSAccessibilityExpandedAttribute),
            (n::DISCLOSING, NSAccessibilityDisclosingAttribute),
            (n::MINIMIZED, NSAccessibilityMinimizedAttribute),
            (n::FRONTMOST, NSAccessibilityFrontmostAttribute),
            (n::IDENTIFIER, NSAccessibilityIdentifierAttribute),
            (
                n::FOCUSED_UI_ELEMENT,
                NSAccessibilityFocusedUIElementAttribute,
            ),
            (
                n::S_SECURE_TEXT_FIELD,
                NSAccessibilitySecureTextFieldSubrole,
            ),
            (n::S_SWITCH, NSAccessibilitySwitchSubrole),
            (n::S_TOGGLE, NSAccessibilityToggleSubrole),
            (n::A_PRESS, NSAccessibilityPressAction),
            (n::A_PICK, NSAccessibilityPickAction),
            (n::A_RAISE, NSAccessibilityRaiseAction),
            (n::A_SHOW_MENU, NSAccessibilityShowMenuAction),
            (
                n::N_FOCUSED_WINDOW_CHANGED,
                NSAccessibilityFocusedWindowChangedNotification,
            ),
            (
                n::N_WINDOW_CREATED,
                NSAccessibilityWindowCreatedNotification,
            ),
            (
                n::N_UI_ELEMENT_DESTROYED,
                NSAccessibilityUIElementDestroyedNotification,
            ),
            (n::N_VALUE_CHANGED, NSAccessibilityValueChangedNotification),
            (n::N_TITLE_CHANGED, NSAccessibilityTitleChangedNotification),
            (
                n::N_LAYOUT_CHANGED,
                NSAccessibilityLayoutChangedNotification,
            ),
            // What the window steps and `menu` use.
            (n::POSITION, NSAccessibilityPositionAttribute),
            (n::SIZE, NSAccessibilitySizeAttribute),
            (n::SELECTED, NSAccessibilitySelectedAttribute),
            (n::MENU_BAR, NSAccessibilityMenuBarAttribute),
            (n::R_LIST, NSAccessibilityListRole),
            (n::R_MENU_BAR_ITEM, NSAccessibilityMenuBarItemRole),
            (n::R_MENU_ITEM, NSAccessibilityMenuItemRole),
            (n::A_CANCEL, NSAccessibilityCancelAction),
        ]
    }
}

#[test]
fn the_names_written_out_match_the_ones_appkit_exports() {
    for (ours, theirs) in pairs() {
        assert_eq!(ours, theirs.to_string());
    }
}

#[test]
fn the_main_display_is_listed_first_and_is_not_empty() {
    let screens = capture::screens();
    assert!(!screens.is_empty());
    assert!(!screens[0].is_empty());
    // The main display is the origin of the coordinates everything here uses.
    assert_eq!((screens[0].x, screens[0].y), (0, 0));
}

/// On a pasteboard of its own: the person's clipboard is not touched.
#[test]
fn the_count_that_clearing_returns_stays_while_this_program_writes() {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardContentsOptions, NSPasteboardItem, NSPasteboardWriting,
    };
    use objc2_foundation::{NSArray, NSData};

    let board = NSPasteboard::pasteboardWithUniqueName();
    let count =
        board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    assert_eq!(board.changeCount(), count);
    let item = NSPasteboardItem::new();
    let name = NSString::from_str("public.utf8-plain-text");
    assert!(item.setData_forType(&NSData::with_bytes(b"x"), &name));
    let item = ProtocolObject::<dyn NSPasteboardWriting>::from_retained(item);
    assert!(board.writeObjects(&NSArray::from_retained_slice(&[item])));
    assert_eq!(board.changeCount(), count);
}

/// An answer that leaves the shortcut open is not taken for "none".
#[test]
fn a_menu_item_has_no_shortcut_only_when_the_app_says_so() {
    let value = |v: CFRetained<CFType>| Slot::Value(v);
    let key = |text: &str| value(cfstr(text).into());
    let held = |mask: i32| value(CFNumber::new_i32(mask).into());
    let failed = Slot::Failed;
    let shortcut = |key: Slot, held: Slot| menus::shortcut(Some(&key), Some(&held));

    assert_eq!(shortcut(key("Q"), held(0)).as_deref(), Some("cmd+q"));
    assert_eq!(
        shortcut(key("H"), held(1 << 1)).as_deref(),
        Some("cmd+alt+h")
    );
    for none in [AXError::NoValue, AXError::AttributeUnsupported] {
        assert_eq!(shortcut(failed(none), failed(none)).as_deref(), Some(""));
        assert_eq!(shortcut(key("Q"), failed(none)).as_deref(), Some("cmd+q"));
        // Without a key its modifiers do not matter.
        let late = failed(AXError::CannotComplete);
        assert_eq!(shortcut(failed(none), late).as_deref(), Some(""));
    }
    assert_eq!(shortcut(Slot::Empty, Slot::Empty).as_deref(), Some(""));
    for open in [
        AXError::CannotComplete,
        AXError::Failure,
        AXError::InvalidUIElement,
    ] {
        assert_eq!(shortcut(failed(open), held(0)), None);
        assert_eq!(shortcut(key("Q"), failed(open)), None);
    }
    assert_eq!(shortcut(held(0), held(0)), None);
    assert_eq!(menus::shortcut(None, Some(&held(0))), None);
    assert_eq!(menus::shortcut(Some(&key("Q")), None), None);
}

#[test]
fn every_display_has_a_scale_and_one_is_the_main_one() {
    let displays = desk::displays();
    let rects: Vec<_> = displays.iter().map(|(rect, ..)| *rect).collect();
    assert_eq!(rects, capture::screens());
    assert!(displays.iter().all(|(_, scale, _)| *scale > 0.0));
    let main: Vec<bool> = displays.iter().map(|(.., main)| *main).collect();
    assert!(main[0] && !main[1..].contains(&true));
}

#[test]
fn asking_for_permissions_and_the_window_list_needs_none() {
    let sys = MacSys::start(&MacConfig::default()).unwrap();
    // Whatever the answers are, asking must neither fail nor block.
    let _ = sys.permissions();
    assert!(sys.windows().is_ok());
    sys.shutdown();
}
