//! From what a macOS accessibility element answers to the shared model.
//! Pure: no operating-system calls, so its tests run anywhere.
//!
//! `scene.rs` is shared with the Windows backend and names roles by UI
//! Automation control type id. This module picks the control type that
//! gives each macOS role the same role word a Windows element of that kind
//! has ("button", "edit", "checkbox", ...), and turns the element's value,
//! attributes and action names into the shared states and actions.

use deskhawk_core::Rect;
use deskhawk_scene::scene::RawNode;

use crate::axnames as ax;

/// Longest name kept, in characters (as in the Windows backend).
pub const MAX_NAME: usize = 1024;
/// Longest value kept, in characters.
pub const MAX_VALUE: usize = 4096;
/// Longest app-given id kept, in characters.
const MAX_AID: usize = 256;

// UI Automation control type ids, as `scene::role_name` knows them.
const CT_BUTTON: i32 = 50000;
const CT_CHECKBOX: i32 = 50002;
const CT_COMBOBOX: i32 = 50003;
const CT_EDIT: i32 = 50004;
const CT_LINK: i32 = 50005;
const CT_IMAGE: i32 = 50006;
const CT_LIST: i32 = 50008;
const CT_MENU: i32 = 50009;
const CT_MENUBAR: i32 = 50010;
const CT_MENUITEM: i32 = 50011;
const CT_PROGRESSBAR: i32 = 50012;
const CT_RADIOBUTTON: i32 = 50013;
const CT_SCROLLBAR: i32 = 50014;
const CT_SLIDER: i32 = 50015;
const CT_SPINNER: i32 = 50016;
const CT_TAB: i32 = 50018;
const CT_TABITEM: i32 = 50019;
const CT_TEXT: i32 = 50020;
const CT_TOOLBAR: i32 = 50021;
const CT_TOOLTIP: i32 = 50022;
const CT_TREE: i32 = 50023;
const CT_TREEITEM: i32 = 50024;
const CT_CUSTOM: i32 = 50025;
const CT_GROUP: i32 = 50026;
const CT_THUMB: i32 = 50027;
const CT_DATAGRID: i32 = 50028;
const CT_DATAITEM: i32 = 50029;
const CT_DOCUMENT: i32 = 50030;
const CT_WINDOW: i32 = 50032;
const CT_PANE: i32 = 50033;
const CT_TABLE: i32 = 50036;
const CT_SEPARATOR: i32 = 50038;

/// The value of an element as the app gave it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum AxValue {
    /// Not asked, not present, or a kind this backend does not show.
    #[default]
    None,
    Text(String),
    Number(f64),
    Bool(bool),
}

/// What one accessibility element answered, before mapping.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxFacts {
    pub role: String,
    pub subrole: String,
    /// False when the app did not answer the subrole question at all. That
    /// is different from "has no subrole", and a text field in that state
    /// is treated as a password field.
    pub subrole_known: bool,
    pub title: String,
    pub description: String,
    pub value: AxValue,
    pub enabled: Option<bool>,
    pub focused: Option<bool>,
    /// In screen points, top-left origin. Empty when the app gave none.
    pub rect: Rect,
    pub identifier: String,
    pub expanded: Option<bool>,
    pub disclosing: Option<bool>,
    pub selected: Option<bool>,
    /// Accessibility action names ("AXPress", ...).
    pub actions: Vec<String>,
    /// The system's hash of the element; 0 when unknown.
    pub hash: u64,
}

/// The UI Automation control type whose role word fits a macOS role.
pub fn control_type(role: &str, subrole: &str) -> i32 {
    match role {
        ax::R_BUTTON
        | ax::R_MENU_BUTTON
        | ax::R_DISCLOSURE_TRIANGLE
        | ax::R_COLOR_WELL
        | ax::R_DOCK_ITEM => CT_BUTTON,
        ax::R_CHECK_BOX => CT_CHECKBOX,
        ax::R_RADIO_BUTTON if subrole == ax::S_TAB_BUTTON => CT_TABITEM,
        ax::R_RADIO_BUTTON => CT_RADIOBUTTON,
        ax::R_POP_UP_BUTTON | ax::R_COMBO_BOX => CT_COMBOBOX,
        ax::R_TEXT_FIELD
        | ax::R_TEXT_AREA
        | ax::R_TIME_FIELD
        | ax::R_DATE_FIELD
        | ax::R_DATE_TIME_AREA => CT_EDIT,
        ax::R_STATIC_TEXT | ax::R_HEADING | ax::R_LIST_MARKER => CT_TEXT,
        ax::R_LINK => CT_LINK,
        ax::R_IMAGE => CT_IMAGE,
        ax::R_LIST => CT_LIST,
        ax::R_MENU => CT_MENU,
        ax::R_MENU_BAR => CT_MENUBAR,
        ax::R_MENU_ITEM | ax::R_MENU_BAR_ITEM => CT_MENUITEM,
        ax::R_PROGRESS_INDICATOR
        | ax::R_BUSY_INDICATOR
        | ax::R_LEVEL_INDICATOR
        | ax::R_RELEVANCE_INDICATOR => CT_PROGRESSBAR,
        ax::R_SCROLL_BAR => CT_SCROLLBAR,
        ax::R_SLIDER => CT_SLIDER,
        ax::R_INCREMENTOR => CT_SPINNER,
        ax::R_TAB_GROUP => CT_TAB,
        ax::R_TOOLBAR => CT_TOOLBAR,
        ax::R_HELP_TAG => CT_TOOLTIP,
        ax::R_OUTLINE | ax::R_BROWSER => CT_TREE,
        ax::R_ROW if subrole == ax::S_OUTLINE_ROW => CT_TREEITEM,
        ax::R_ROW => CT_DATAITEM,
        ax::R_GROUP | ax::R_RADIO_GROUP | ax::R_COLUMN | ax::R_CELL => CT_GROUP,
        ax::R_VALUE_INDICATOR | ax::R_HANDLE => CT_THUMB,
        ax::R_GRID => CT_DATAGRID,
        ax::R_TABLE => CT_TABLE,
        ax::R_WEB_AREA => CT_DOCUMENT,
        ax::R_WINDOW | ax::R_SHEET | ax::R_DRAWER => CT_WINDOW,
        ax::R_APPLICATION
        | ax::R_SCROLL_AREA
        | ax::R_SPLIT_GROUP
        | ax::R_POPOVER
        | ax::R_PAGE
        | ax::R_LAYOUT_AREA => CT_PANE,
        ax::R_SPLITTER => CT_SEPARATOR,
        _ => CT_CUSTOM,
    }
}

/// Roles that hold text a person types.
fn is_text_entry(role: &str) -> bool {
    matches!(role, ax::R_TEXT_FIELD | ax::R_TEXT_AREA | ax::R_COMBO_BOX)
}

/// Is this a field whose text must never be read?
///
/// A secure text field says so in its subrole. A text field whose subrole
/// the app did not answer could be one, so it counts as one.
pub fn is_password(role: &str, subrole: &str, subrole_known: bool) -> bool {
    subrole == ax::S_SECURE_TEXT_FIELD || (is_text_entry(role) && !subrole_known)
}

/// Should the reader ask this element for its value? Asked in a second
/// call, after role and subrole are known, and never for a password field.
pub fn wants_value(role: &str, subrole: &str, subrole_known: bool) -> bool {
    if is_password(role, subrole, subrole_known) {
        return false;
    }
    matches!(
        role,
        ax::R_TEXT_FIELD
            | ax::R_TEXT_AREA
            | ax::R_COMBO_BOX
            | ax::R_STATIC_TEXT
            | ax::R_HEADING
            | ax::R_LINK
            | ax::R_CHECK_BOX
            | ax::R_RADIO_BUTTON
            | ax::R_POP_UP_BUTTON
            | ax::R_MENU_BUTTON
            | ax::R_SLIDER
            | ax::R_INCREMENTOR
            | ax::R_PROGRESS_INDICATOR
            | ax::R_LEVEL_INDICATOR
            | ax::R_RELEVANCE_INDICATOR
            | ax::R_SCROLL_BAR
            | ax::R_VALUE_INDICATOR
            | ax::R_DISCLOSURE_TRIANGLE
            | ax::R_TIME_FIELD
            | ax::R_DATE_FIELD
            | ax::R_CELL
    )
}

/// Should the reader ask this element for its action names? A few roles
/// never have any; skipping the call for them saves one round trip each.
pub fn wants_actions(role: &str) -> bool {
    !matches!(
        role,
        ax::R_STATIC_TEXT
            | ax::R_VALUE_INDICATOR
            | ax::R_GROW_AREA
            | ax::R_COLUMN
            | ax::R_SPLITTER
            | ax::R_HEADING
    )
}

/// Roles whose value a `set` step may write.
pub fn takes_a_value(role: &str) -> bool {
    matches!(
        role,
        ax::R_TEXT_FIELD
            | ax::R_TEXT_AREA
            | ax::R_COMBO_BOX
            | ax::R_SLIDER
            | ax::R_INCREMENTOR
            | ax::R_TIME_FIELD
            | ax::R_DATE_FIELD
    )
}

/// Roles whose value is a number (a slider and its relatives).
pub fn value_is_a_number(role: &str) -> bool {
    matches!(
        role,
        ax::R_SLIDER
            | ax::R_INCREMENTOR
            | ax::R_PROGRESS_INDICATOR
            | ax::R_LEVEL_INDICATOR
            | ax::R_RELEVANCE_INDICATOR
            | ax::R_SCROLL_BAR
            | ax::R_VALUE_INDICATOR
    )
}

fn is_toggle(role: &str, subrole: &str) -> bool {
    role == ax::R_CHECK_BOX || subrole == ax::S_SWITCH || subrole == ax::S_TOGGLE
}

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => text[..at].to_string(),
        None => text.to_string(),
    }
}

/// A number the way a person writes it: no decimals for a whole number, at
/// most three otherwise.
pub fn number_text(n: f64) -> String {
    if !n.is_finite() {
        return String::new();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let s = format!("{n:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn intersects(a: &Rect, b: &Rect) -> bool {
    let (ax0, ay0, ax1, ay1) = (
        a.x as i64,
        a.y as i64,
        a.x as i64 + a.w as i64,
        a.y as i64 + a.h as i64,
    );
    let (bx0, by0, bx1, by1) = (
        b.x as i64,
        b.y as i64,
        b.x as i64 + b.w as i64,
        b.y as i64 + b.h as i64,
    );
    ax0 < bx1 && bx0 < ax1 && ay0 < by1 && by0 < ay1
}

/// Turn the answers of one element into the node `scene.rs` works with.
///
/// `window` is the rectangle of the element's window; an element with no
/// rectangle, or one wholly outside the window, is off screen.
pub fn raw_node(f: &AxFacts, depth: u16, window: Rect) -> RawNode {
    let role = f.role.as_str();
    let subrole = f.subrole.as_str();
    let password = is_password(role, subrole, f.subrole_known);
    let has = |action: &str| f.actions.iter().any(|a| a == action);

    let value_text = match &f.value {
        AxValue::Text(t) => Some(t.clone()),
        AxValue::Number(n) => Some(number_text(*n)),
        AxValue::Bool(_) | AxValue::None => None,
    };
    let value_number = match &f.value {
        AxValue::Number(n) => Some(*n),
        AxValue::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    };

    let mut name = if !f.title.is_empty() {
        f.title.clone()
    } else {
        f.description.clone()
    };
    let toggle = if is_toggle(role, subrole) {
        value_number.map(|n| {
            if n == 0.0 {
                0
            } else if n == 1.0 {
                1
            } else {
                2
            }
        })
    } else {
        None
    };
    let selected = match f.selected {
        Some(s) => Some(s),
        None if role == ax::R_RADIO_BUTTON => value_number.map(|n| n != 0.0),
        None => None,
    };
    let expand = match (f.expanded, f.disclosing) {
        (Some(open), _) | (None, Some(open)) => Some(if open { 1 } else { 0 }),
        (None, None) if role == ax::R_DISCLOSURE_TRIANGLE => {
            value_number.map(|n| if n != 0.0 { 1 } else { 0 })
        }
        (None, None) => None,
    };

    // The value: never for a password field, and not where it only repeats
    // a state (a check box) or the name (a label).
    let value = if password
        || toggle.is_some()
        || role == ax::R_RADIO_BUTTON
        || role == ax::R_DISCLOSURE_TRIANGLE
    {
        None
    } else if matches!(role, ax::R_STATIC_TEXT | ax::R_HEADING | ax::R_LINK) {
        match value_text {
            Some(text) if name.is_empty() => {
                name = text;
                None
            }
            Some(text) if text != name && !text.is_empty() => Some(text),
            _ => None,
        }
    } else {
        value_text
    };

    let menu_item = matches!(role, ax::R_MENU_ITEM | ax::R_MENU_BAR_ITEM);
    let opens_a_menu = matches!(
        role,
        ax::R_POP_UP_BUTTON | ax::R_MENU_BUTTON | ax::R_COMBO_BOX
    );
    let pressable = has(ax::A_PRESS) || has(ax::A_PICK);

    RawNode {
        runtime_id: if f.hash == 0 {
            Vec::new()
        } else {
            vec![
                f.hash as u32 as i32,
                (f.hash >> 32) as u32 as i32,
                control_type(role, subrole),
            ]
        },
        control_type: control_type(role, subrole),
        name: clip(&name, MAX_NAME),
        value: value.map(|v| clip(&v, MAX_VALUE)),
        rect: f.rect,
        depth,
        enabled: f.enabled.unwrap_or(true),
        focused: f.focused.unwrap_or(false),
        offscreen: depth > 0 && (f.rect.is_empty() || !intersects(&f.rect, &window)),
        password,
        aid: clip(&f.identifier, MAX_AID),
        class_name: f.subrole.clone(),
        toggle,
        expand,
        selected,
        can_invoke: pressable,
        can_set: takes_a_value(role),
        can_toggle: is_toggle(role, subrole) && has(ax::A_PRESS),
        can_expand: expand.is_some()
            || (opens_a_menu && (has(ax::A_PRESS) || has(ax::A_SHOW_MENU))),
        can_select: !menu_item
            && (f.selected.is_some() || (role == ax::R_RADIO_BUTTON && has(ax::A_PRESS))),
        // macOS has no accessibility scroll action; scrolling is real wheel input.
        can_scroll: false,
        closes_window: subrole == ax::S_CLOSE_BUTTON,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_scene::scene::{build_elements, role_name};

    fn facts(role: &str) -> AxFacts {
        AxFacts {
            role: role.to_string(),
            subrole_known: true,
            rect: Rect::new(10, 10, 50, 20),
            hash: 7,
            ..Default::default()
        }
    }

    fn element(f: &AxFacts) -> deskhawk_core::Element {
        let node = raw_node(f, 1, Rect::new(0, 0, 800, 600));
        build_elements(&[node], &[1]).remove(0)
    }

    #[test]
    fn roles_get_the_words_the_windows_backend_uses() {
        let cases = [
            ("AXButton", "", "button"),
            ("AXCheckBox", "", "checkbox"),
            ("AXCheckBox", "AXSwitch", "checkbox"),
            ("AXRadioButton", "", "radiobutton"),
            ("AXRadioButton", "AXTabButton", "tabitem"),
            ("AXPopUpButton", "", "combobox"),
            ("AXComboBox", "", "combobox"),
            ("AXTextField", "", "edit"),
            ("AXTextField", "AXSecureTextField", "edit"),
            ("AXTextField", "AXSearchField", "edit"),
            ("AXTextArea", "", "edit"),
            ("AXStaticText", "", "text"),
            ("AXLink", "", "link"),
            ("AXImage", "", "image"),
            ("AXList", "", "list"),
            ("AXMenu", "", "menu"),
            ("AXMenuBar", "", "menubar"),
            ("AXMenuItem", "", "menuitem"),
            ("AXMenuBarItem", "", "menuitem"),
            ("AXProgressIndicator", "", "progressbar"),
            ("AXScrollBar", "", "scrollbar"),
            ("AXSlider", "", "slider"),
            ("AXIncrementor", "", "spinner"),
            ("AXTabGroup", "", "tab"),
            ("AXToolbar", "", "toolbar"),
            ("AXHelpTag", "", "tooltip"),
            ("AXOutline", "", "tree"),
            ("AXRow", "AXOutlineRow", "treeitem"),
            ("AXRow", "AXTableRow", "dataitem"),
            ("AXGroup", "", "group"),
            ("AXTable", "", "table"),
            ("AXGrid", "", "datagrid"),
            ("AXWebArea", "", "document"),
            ("AXWindow", "AXStandardWindow", "window"),
            ("AXSheet", "", "window"),
            ("AXScrollArea", "", "pane"),
            ("AXSplitter", "", "separator"),
            ("AXUnknown", "", "custom"),
            ("AXSomethingNew", "", "custom"),
        ];
        for (role, subrole, want) in cases {
            assert_eq!(
                role_name(control_type(role, subrole)),
                want,
                "{role} {subrole}"
            );
        }
    }

    #[test]
    fn a_button_with_press_can_be_invoked() {
        let mut f = facts("AXButton");
        f.title = "Save".into();
        f.actions = vec!["AXPress".into()];
        let e = element(&f);
        assert_eq!(e.role, "button");
        assert_eq!(e.name, "Save");
        assert_eq!(e.actions, vec!["invoke"]);
        assert!(e.states.is_empty());
        assert!(e.enabled && !e.offscreen && !e.password);
    }

    #[test]
    fn a_check_box_reports_its_state_and_not_a_value() {
        let mut f = facts("AXCheckBox");
        f.actions = vec!["AXPress".into()];
        for (value, state) in [(0.0, "unchecked"), (1.0, "checked"), (2.0, "mixed")] {
            f.value = AxValue::Number(value);
            let e = element(&f);
            assert_eq!(e.states, vec![state]);
            assert_eq!(e.value, None);
            assert_eq!(e.actions, vec!["invoke", "toggle"]);
        }
        // A switch is a check box with a subrole; a boolean value counts too.
        f.subrole = "AXSwitch".into();
        f.value = AxValue::Bool(true);
        assert_eq!(element(&f).states, vec!["checked"]);
    }

    #[test]
    fn a_radio_button_and_a_tab_are_selected_by_their_value() {
        let mut f = facts("AXRadioButton");
        f.actions = vec!["AXPress".into()];
        f.value = AxValue::Number(1.0);
        let on = element(&f);
        assert_eq!(on.states, vec!["selected"]);
        assert_eq!(on.actions, vec!["invoke", "select"]);
        f.value = AxValue::Number(0.0);
        assert!(element(&f).states.is_empty());
        f.subrole = "AXTabButton".into();
        assert_eq!(element(&f).role, "tabitem");
    }

    #[test]
    fn a_row_is_selectable_and_shows_whether_it_is_open() {
        let mut f = facts("AXRow");
        f.subrole = "AXOutlineRow".into();
        f.selected = Some(true);
        f.disclosing = Some(false);
        let e = element(&f);
        assert_eq!(e.role, "treeitem");
        assert_eq!(e.states, vec!["collapsed", "selected"]);
        assert_eq!(e.actions, vec!["expand", "select"]);
        f.disclosing = Some(true);
        assert_eq!(element(&f).states, vec!["expanded", "selected"]);
    }

    #[test]
    fn the_windows_own_close_button_has_a_state_word() {
        let mut f = facts("AXButton");
        f.subrole = "AXCloseButton".into();
        assert_eq!(element(&f).states, vec!["closes_window"]);
        f.subrole = "AXMinimizeButton".into();
        assert!(element(&f).states.is_empty());
    }

    #[test]
    fn a_menu_item_is_invoked_and_never_selected() {
        let mut f = facts("AXMenuItem");
        f.selected = Some(false);
        f.actions = vec!["AXPress".into(), "AXPick".into(), "AXCancel".into()];
        assert_eq!(element(&f).actions, vec!["invoke"]);
        // Pick alone is enough to invoke.
        f.actions = vec!["AXPick".into()];
        assert_eq!(element(&f).actions, vec!["invoke"]);
    }

    #[test]
    fn a_pop_up_button_expands_and_shows_its_choice() {
        let mut f = facts("AXPopUpButton");
        f.value = AxValue::Text("Medium".into());
        f.actions = vec!["AXPress".into(), "AXShowMenu".into()];
        let e = element(&f);
        assert_eq!(e.value.as_deref(), Some("Medium"));
        assert_eq!(e.actions, vec!["invoke", "expand"]);
    }

    #[test]
    fn a_text_field_takes_a_value_and_shows_it() {
        let mut f = facts("AXTextField");
        f.description = "Name".into();
        f.value = AxValue::Text("Ada".into());
        let e = element(&f);
        assert_eq!(
            (e.role.as_str(), e.name.as_str(), e.value.as_deref()),
            ("edit", "Name", Some("Ada"))
        );
        assert_eq!(e.actions, vec!["set"]);
    }

    #[test]
    fn a_secure_field_never_carries_a_value() {
        let mut f = facts("AXTextField");
        f.subrole = "AXSecureTextField".into();
        // Even if a reader put the text here by mistake, it does not get out.
        f.value = AxValue::Text("hunter2".into());
        assert!(!wants_value("AXTextField", "AXSecureTextField", true));
        let node = raw_node(&f, 1, Rect::new(0, 0, 800, 600));
        assert!(node.password);
        assert_eq!(node.value, None);
        let e = element(&f);
        assert!(e.password);
        assert_eq!(e.value, None);
        assert_eq!(e.actions, vec!["set"]);
    }

    #[test]
    fn a_text_field_that_did_not_say_its_subrole_counts_as_secure() {
        assert!(is_password("AXTextField", "", false));
        assert!(!wants_value("AXTextField", "", false));
        assert!(!is_password("AXTextField", "", true));
        assert!(wants_value("AXTextField", "", true));
        // Other roles are not text entry; an unanswered subrole hides nothing.
        assert!(!is_password("AXButton", "", false));
    }

    #[test]
    fn a_label_is_named_by_its_text() {
        let mut f = facts("AXStaticText");
        f.value = AxValue::Text("Total: 42".into());
        let e = element(&f);
        assert_eq!(
            (e.role.as_str(), e.name.as_str(), e.value),
            ("text", "Total: 42", None)
        );
        // With a title of its own, different text is kept as the value.
        f.title = "Total".into();
        let e = element(&f);
        assert_eq!(
            (e.name.as_str(), e.value.as_deref()),
            ("Total", Some("Total: 42"))
        );
        assert!(!wants_actions("AXStaticText"));
    }

    #[test]
    fn a_slider_shows_a_number() {
        let mut f = facts("AXSlider");
        f.value = AxValue::Number(0.5);
        f.actions = vec!["AXIncrement".into(), "AXDecrement".into()];
        let e = element(&f);
        assert_eq!(e.value.as_deref(), Some("0.5"));
        assert_eq!(e.actions, vec!["set"]);
        assert_eq!(number_text(3.0), "3");
        assert_eq!(number_text(-2.0), "-2");
        assert_eq!(number_text(0.12345), "0.123");
        assert_eq!(number_text(f64::NAN), "");
    }

    #[test]
    fn disabled_focused_and_off_screen_are_carried_over() {
        let mut f = facts("AXButton");
        f.enabled = Some(false);
        f.focused = Some(true);
        let e = element(&f);
        assert!(!e.enabled && e.focused);
        f.rect = Rect::new(900, 10, 50, 20);
        assert!(element(&f).offscreen, "outside the window");
        f.rect = Rect::new(0, 0, 0, 0);
        assert!(element(&f).offscreen, "no rectangle");
        // The window itself is never off screen.
        assert!(!raw_node(&f, 0, Rect::new(0, 0, 800, 600)).offscreen);
    }

    #[test]
    fn long_text_is_cut_on_a_character_boundary() {
        let mut f = facts("AXTextArea");
        f.title = "é".repeat(MAX_NAME + 10);
        f.value = AxValue::Text("😀".repeat(MAX_VALUE + 10));
        let node = raw_node(&f, 1, Rect::new(0, 0, 800, 600));
        assert_eq!(node.name.chars().count(), MAX_NAME);
        assert_eq!(node.value.map(|v| v.chars().count()), Some(MAX_VALUE));
    }

    #[test]
    fn the_key_of_an_element_comes_from_its_hash() {
        let mut f = facts("AXButton");
        f.hash = 0x1_0000_0002;
        assert_eq!(
            raw_node(&f, 1, Rect::default()).runtime_id,
            vec![2, 1, CT_BUTTON]
        );
        f.hash = 0;
        assert!(raw_node(&f, 1, Rect::default()).runtime_id.is_empty());
    }
}
