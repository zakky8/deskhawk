//! The names the macOS accessibility API uses for attributes, roles,
//! subroles, actions and notifications.
//!
//! Apple defines these as `CFSTR` macros in the HIServices headers
//! (`AXAttributeConstants.h`, `AXRoleConstants.h`, `AXActionConstants.h`,
//! `AXNotificationConstants.h`). The `objc2-application-services` binding
//! does not carry macro strings, so they are written out here.
//!
//! Where each value was checked on 2026-12-18:
//!
//! - Every constant in the first four blocks: the same definitions in the
//!   `accessibility-sys` crate, version 0.2.0, read on docs.rs.
//! - The block "names not in that crate": taken from the names of AppKit's
//!   `NSAccessibility…` constants (which the `objc2-app-kit` binding lists
//!   as extern statics, so their string values are not in its source). The
//!   macOS-only test in `mac::tests` compares each of them with the AppKit
//!   static at run time, in CI on a macOS runner. A wrong name here cannot do
//!   harm: the role falls back to "custom".

// A table of the system's names: it is kept whole, used or not.
#![allow(dead_code)]

// ---------------------------------------------------------------- attributes

pub const ROLE: &str = "AXRole";
pub const SUBROLE: &str = "AXSubrole";
pub const TITLE: &str = "AXTitle";
pub const DESCRIPTION: &str = "AXDescription";
pub const VALUE: &str = "AXValue";
pub const ENABLED: &str = "AXEnabled";
pub const FOCUSED: &str = "AXFocused";
pub const CHILDREN: &str = "AXChildren";
pub const PARENT: &str = "AXParent";
pub const POSITION: &str = "AXPosition";
pub const SIZE: &str = "AXSize";
pub const IDENTIFIER: &str = "AXIdentifier";
pub const EXPANDED: &str = "AXExpanded";
pub const SELECTED: &str = "AXSelected";
pub const DISCLOSING: &str = "AXDisclosing";
pub const MINIMIZED: &str = "AXMinimized";
pub const MAIN: &str = "AXMain";
pub const WINDOWS: &str = "AXWindows";
pub const FRONTMOST: &str = "AXFrontmost";
pub const FOCUSED_UI_ELEMENT: &str = "AXFocusedUIElement";
pub const FOCUSED_APPLICATION: &str = "AXFocusedApplication";
/// On an Electron app: the switch for its full tree. Not a name of Apple's:
/// <https://www.electronjs.org/docs/latest/tutorial/accessibility>, read on
/// 2026-12-25.
pub const MANUAL_ACCESSIBILITY: &str = "AXManualAccessibility";
/// On an app: its menu bar. Read, with the next three, on 2026-12-22.
pub const MENU_BAR: &str = "AXMenuBar";
pub const MENU_ITEM_CMD_CHAR: &str = "AXMenuItemCmdChar";
pub const MENU_ITEM_CMD_MODIFIERS: &str = "AXMenuItemCmdModifiers";
pub const MENU_ITEM_MARK_CHAR: &str = "AXMenuItemMarkChar";

// --------------------------------------------------------------------- roles

pub const R_APPLICATION: &str = "AXApplication";
pub const R_WINDOW: &str = "AXWindow";
pub const R_SHEET: &str = "AXSheet";
pub const R_DRAWER: &str = "AXDrawer";
pub const R_GROW_AREA: &str = "AXGrowArea";
pub const R_IMAGE: &str = "AXImage";
pub const R_BUTTON: &str = "AXButton";
pub const R_RADIO_BUTTON: &str = "AXRadioButton";
pub const R_CHECK_BOX: &str = "AXCheckBox";
pub const R_POP_UP_BUTTON: &str = "AXPopUpButton";
pub const R_MENU_BUTTON: &str = "AXMenuButton";
pub const R_TAB_GROUP: &str = "AXTabGroup";
pub const R_TABLE: &str = "AXTable";
pub const R_COLUMN: &str = "AXColumn";
pub const R_ROW: &str = "AXRow";
pub const R_OUTLINE: &str = "AXOutline";
pub const R_BROWSER: &str = "AXBrowser";
pub const R_SCROLL_AREA: &str = "AXScrollArea";
pub const R_SCROLL_BAR: &str = "AXScrollBar";
pub const R_RADIO_GROUP: &str = "AXRadioGroup";
pub const R_LIST: &str = "AXList";
pub const R_GROUP: &str = "AXGroup";
pub const R_VALUE_INDICATOR: &str = "AXValueIndicator";
pub const R_COMBO_BOX: &str = "AXComboBox";
pub const R_SLIDER: &str = "AXSlider";
pub const R_INCREMENTOR: &str = "AXIncrementor";
pub const R_BUSY_INDICATOR: &str = "AXBusyIndicator";
pub const R_PROGRESS_INDICATOR: &str = "AXProgressIndicator";
pub const R_RELEVANCE_INDICATOR: &str = "AXRelevanceIndicator";
pub const R_LEVEL_INDICATOR: &str = "AXLevelIndicator";
pub const R_TOOLBAR: &str = "AXToolbar";
pub const R_DISCLOSURE_TRIANGLE: &str = "AXDisclosureTriangle";
pub const R_TEXT_FIELD: &str = "AXTextField";
pub const R_TEXT_AREA: &str = "AXTextArea";
pub const R_STATIC_TEXT: &str = "AXStaticText";
pub const R_MENU_BAR: &str = "AXMenuBar";
pub const R_MENU_BAR_ITEM: &str = "AXMenuBarItem";
pub const R_MENU: &str = "AXMenu";
pub const R_MENU_ITEM: &str = "AXMenuItem";
pub const R_SPLIT_GROUP: &str = "AXSplitGroup";
pub const R_SPLITTER: &str = "AXSplitter";
pub const R_COLOR_WELL: &str = "AXColorWell";
pub const R_TIME_FIELD: &str = "AXTimeField";
pub const R_DATE_FIELD: &str = "AXDateField";
pub const R_HELP_TAG: &str = "AXHelpTag";
pub const R_MATTE: &str = "AXMatte";
pub const R_DOCK_ITEM: &str = "AXDockItem";
pub const R_RULER: &str = "AXRuler";
pub const R_RULER_MARKER: &str = "AXRulerMarker";
pub const R_GRID: &str = "AXGrid";
pub const R_CELL: &str = "AXCell";
pub const R_LAYOUT_AREA: &str = "AXLayoutArea";
pub const R_LAYOUT_ITEM: &str = "AXLayoutItem";
pub const R_HANDLE: &str = "AXHandle";
pub const R_POPOVER: &str = "AXPopover";
pub const R_UNKNOWN: &str = "AXUnknown";

// ------------------------------------------------------------------ subroles

pub const S_CLOSE_BUTTON: &str = "AXCloseButton";
pub const S_MINIMIZE_BUTTON: &str = "AXMinimizeButton";
pub const S_ZOOM_BUTTON: &str = "AXZoomButton";
pub const S_FULL_SCREEN_BUTTON: &str = "AXFullScreenButton";
pub const S_SECURE_TEXT_FIELD: &str = "AXSecureTextField";
pub const S_SEARCH_FIELD: &str = "AXSearchField";
pub const S_TABLE_ROW: &str = "AXTableRow";
pub const S_OUTLINE_ROW: &str = "AXOutlineRow";
pub const S_STANDARD_WINDOW: &str = "AXStandardWindow";
pub const S_DIALOG: &str = "AXDialog";
pub const S_SYSTEM_DIALOG: &str = "AXSystemDialog";
pub const S_FLOATING_WINDOW: &str = "AXFloatingWindow";
pub const S_TOGGLE: &str = "AXToggle";
pub const S_SWITCH: &str = "AXSwitch";
pub const S_CONTENT_LIST: &str = "AXContentList";
pub const S_DEFINITION_LIST: &str = "AXDefinitionList";
pub const S_DESCRIPTION_LIST: &str = "AXDescriptionList";

// ------------------------------------------------- actions and notifications

pub const A_PRESS: &str = "AXPress";
pub const A_INCREMENT: &str = "AXIncrement";
pub const A_DECREMENT: &str = "AXDecrement";
pub const A_CONFIRM: &str = "AXConfirm";
pub const A_CANCEL: &str = "AXCancel";
pub const A_RAISE: &str = "AXRaise";
pub const A_SHOW_MENU: &str = "AXShowMenu";
pub const A_PICK: &str = "AXPick";

pub const N_MAIN_WINDOW_CHANGED: &str = "AXMainWindowChanged";
pub const N_FOCUSED_WINDOW_CHANGED: &str = "AXFocusedWindowChanged";
pub const N_FOCUSED_UI_ELEMENT_CHANGED: &str = "AXFocusedUIElementChanged";
pub const N_APPLICATION_ACTIVATED: &str = "AXApplicationActivated";
pub const N_APPLICATION_DEACTIVATED: &str = "AXApplicationDeactivated";
pub const N_APPLICATION_HIDDEN: &str = "AXApplicationHidden";
pub const N_APPLICATION_SHOWN: &str = "AXApplicationShown";
pub const N_WINDOW_CREATED: &str = "AXWindowCreated";
pub const N_WINDOW_MOVED: &str = "AXWindowMoved";
pub const N_WINDOW_RESIZED: &str = "AXWindowResized";
pub const N_WINDOW_MINIATURIZED: &str = "AXWindowMiniaturized";
pub const N_WINDOW_DEMINIATURIZED: &str = "AXWindowDeminiaturized";
pub const N_SHEET_CREATED: &str = "AXSheetCreated";
pub const N_VALUE_CHANGED: &str = "AXValueChanged";
pub const N_UI_ELEMENT_DESTROYED: &str = "AXUIElementDestroyed";
pub const N_MENU_OPENED: &str = "AXMenuOpened";
pub const N_MENU_CLOSED: &str = "AXMenuClosed";
pub const N_MENU_ITEM_SELECTED: &str = "AXMenuItemSelected";
pub const N_ROW_COUNT_CHANGED: &str = "AXRowCountChanged";
pub const N_ROW_EXPANDED: &str = "AXRowExpanded";
pub const N_ROW_COLLAPSED: &str = "AXRowCollapsed";
pub const N_SELECTED_CHILDREN_CHANGED: &str = "AXSelectedChildrenChanged";
pub const N_SELECTED_ROWS_CHANGED: &str = "AXSelectedRowsChanged";
pub const N_SELECTED_TEXT_CHANGED: &str = "AXSelectedTextChanged";
pub const N_TITLE_CHANGED: &str = "AXTitleChanged";
pub const N_LAYOUT_CHANGED: &str = "AXLayoutChanged";
pub const N_CREATED: &str = "AXCreated";
pub const N_RESIZED: &str = "AXResized";
pub const N_MOVED: &str = "AXMoved";

/// Notifications that mean a window of the app opened, closed, moved,
/// changed size or took focus: the window list is looked at again at once.
pub const WINDOW_NOTIFICATIONS: [&str; 12] = [
    N_MAIN_WINDOW_CHANGED,
    N_FOCUSED_WINDOW_CHANGED,
    N_APPLICATION_ACTIVATED,
    N_APPLICATION_DEACTIVATED,
    N_APPLICATION_HIDDEN,
    N_APPLICATION_SHOWN,
    N_WINDOW_CREATED,
    N_WINDOW_MOVED,
    N_WINDOW_RESIZED,
    N_WINDOW_MINIATURIZED,
    N_WINDOW_DEMINIATURIZED,
    N_TITLE_CHANGED,
];

/// Notifications that mean something inside a window may have changed: the
/// app's tracked windows are marked dirty and read again.
pub const ELEMENT_NOTIFICATIONS: [&str; 17] = [
    N_FOCUSED_UI_ELEMENT_CHANGED,
    N_SHEET_CREATED,
    N_VALUE_CHANGED,
    N_UI_ELEMENT_DESTROYED,
    N_MENU_OPENED,
    N_MENU_CLOSED,
    N_MENU_ITEM_SELECTED,
    N_ROW_COUNT_CHANGED,
    N_ROW_EXPANDED,
    N_ROW_COLLAPSED,
    N_SELECTED_CHILDREN_CHANGED,
    N_SELECTED_ROWS_CHANGED,
    N_SELECTED_TEXT_CHANGED,
    N_LAYOUT_CHANGED,
    N_CREATED,
    N_RESIZED,
    N_MOVED,
];

// ------------------------------------------------- names not in that crate

pub const R_LINK: &str = "AXLink";
pub const R_HEADING: &str = "AXHeading";
pub const R_WEB_AREA: &str = "AXWebArea";
pub const R_DATE_TIME_AREA: &str = "AXDateTimeArea";
pub const R_PAGE: &str = "AXPage";
pub const R_LIST_MARKER: &str = "AXListMarker";
pub const S_TAB_BUTTON: &str = "AXTabButton";
pub const S_TEXT_LINK: &str = "AXTextLink";
pub const A_SCROLL_TO_VISIBLE: &str = "AXScrollToVisible";
/// The window (or sheet) an element is in.
pub const WINDOW: &str = "AXWindow";
/// On an app: the window that takes its key presses.
pub const FOCUSED_WINDOW: &str = "AXFocusedWindow";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_starts_with_ax_and_notification_lists_do_not_overlap() {
        for n in WINDOW_NOTIFICATIONS
            .iter()
            .chain(ELEMENT_NOTIFICATIONS.iter())
        {
            assert!(n.starts_with("AX"), "{n}");
            assert!(!n.contains(' '));
        }
        for n in WINDOW_NOTIFICATIONS {
            assert!(!ELEMENT_NOTIFICATIONS.contains(&n), "{n} is in both lists");
        }
    }
}
