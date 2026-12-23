//! Tests that need macOS itself. They are compiled by
//! `cargo check --target aarch64-apple-darwin --all-targets` and have never
//! run: run `cargo test` on a Mac (TESTING.md, step 1).
//!
//! None of them needs a permission, reads another app, or posts input.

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
use objc2_foundation::NSString;

use super::{capture, MacSys};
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

#[test]
fn asking_for_permissions_and_the_window_list_needs_none() {
    let sys = MacSys::start(&MacConfig::default()).unwrap();
    // Whatever the answers are, asking must neither fail nor block.
    let _ = sys.permissions();
    assert!(sys.windows().is_ok());
    sys.shutdown();
}
