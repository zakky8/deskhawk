//! AT-SPI roles, states and interfaces mapped to the shared vocabulary.
//! Pure: no D-Bus, so its tests run anywhere.
//!
//! The shared `deskhawk_scene::scene` module is keyed on UI Automation
//! control-type ids, so a role is mapped to one of those ids and
//! `scene::role_name` gives the word. The role and state
//! numbers are the ones of the AT-SPI wire protocol; on Linux `os::checks`
//! ties each constant to `atspi::Role` and `atspi::State` at compile time.
//!
//! Sources, read 2026-12-18: `atspi-common` 0.14.0 (`role.rs`, `state.rs`,
//! `interface.rs`, and the protocol XML it bundles) and at-spi2-core's
//! `atspi-constants.h` for what each state means.

use deskhawk_core::{ErrorCode, Rect, Result};
use deskhawk_scene::scene::{RawNode, RuntimeId};

// ---------------------------------------------------------------- roles

pub const ROLE_ACCELERATOR_LABEL: u32 = 1;
pub const ROLE_ALERT: u32 = 2;
pub const ROLE_ANIMATION: u32 = 3;
pub const ROLE_CHECK_BOX: u32 = 7;
pub const ROLE_CHECK_MENU_ITEM: u32 = 8;
pub const ROLE_COLOR_CHOOSER: u32 = 9;
pub const ROLE_COLUMN_HEADER: u32 = 10;
pub const ROLE_COMBO_BOX: u32 = 11;
pub const ROLE_DATE_EDITOR: u32 = 12;
pub const ROLE_DESKTOP_ICON: u32 = 13;
pub const ROLE_DESKTOP_FRAME: u32 = 14;
pub const ROLE_DIAL: u32 = 15;
pub const ROLE_DIALOG: u32 = 16;
pub const ROLE_DIRECTORY_PANE: u32 = 17;
pub const ROLE_FILE_CHOOSER: u32 = 19;
pub const ROLE_FILLER: u32 = 20;
pub const ROLE_FONT_CHOOSER: u32 = 22;
pub const ROLE_FRAME: u32 = 23;
pub const ROLE_GLASS_PANE: u32 = 24;
pub const ROLE_HTML_CONTAINER: u32 = 25;
pub const ROLE_ICON: u32 = 26;
pub const ROLE_IMAGE: u32 = 27;
pub const ROLE_INTERNAL_FRAME: u32 = 28;
pub const ROLE_LABEL: u32 = 29;
pub const ROLE_LAYERED_PANE: u32 = 30;
pub const ROLE_LIST: u32 = 31;
pub const ROLE_LIST_ITEM: u32 = 32;
pub const ROLE_MENU: u32 = 33;
pub const ROLE_MENU_BAR: u32 = 34;
pub const ROLE_MENU_ITEM: u32 = 35;
pub const ROLE_OPTION_PANE: u32 = 36;
pub const ROLE_PAGE_TAB: u32 = 37;
pub const ROLE_PAGE_TAB_LIST: u32 = 38;
pub const ROLE_PANEL: u32 = 39;
pub const ROLE_PASSWORD_TEXT: u32 = 40;
pub const ROLE_POPUP_MENU: u32 = 41;
pub const ROLE_PROGRESS_BAR: u32 = 42;
pub const ROLE_BUTTON: u32 = 43;
pub const ROLE_RADIO_BUTTON: u32 = 44;
pub const ROLE_RADIO_MENU_ITEM: u32 = 45;
pub const ROLE_ROOT_PANE: u32 = 46;
pub const ROLE_ROW_HEADER: u32 = 47;
pub const ROLE_SCROLL_BAR: u32 = 48;
pub const ROLE_SCROLL_PANE: u32 = 49;
pub const ROLE_SEPARATOR: u32 = 50;
pub const ROLE_SLIDER: u32 = 51;
pub const ROLE_SPIN_BUTTON: u32 = 52;
pub const ROLE_SPLIT_PANE: u32 = 53;
pub const ROLE_STATUS_BAR: u32 = 54;
pub const ROLE_TABLE: u32 = 55;
pub const ROLE_TABLE_CELL: u32 = 56;
pub const ROLE_TABLE_COLUMN_HEADER: u32 = 57;
pub const ROLE_TABLE_ROW_HEADER: u32 = 58;
pub const ROLE_TEAROFF_MENU_ITEM: u32 = 59;
pub const ROLE_TERMINAL: u32 = 60;
pub const ROLE_TEXT: u32 = 61;
pub const ROLE_TOGGLE_BUTTON: u32 = 62;
pub const ROLE_TOOL_BAR: u32 = 63;
pub const ROLE_TOOL_TIP: u32 = 64;
pub const ROLE_TREE: u32 = 65;
pub const ROLE_TREE_TABLE: u32 = 66;
pub const ROLE_VIEWPORT: u32 = 68;
pub const ROLE_WINDOW: u32 = 69;
pub const ROLE_HEADER: u32 = 71;
pub const ROLE_FOOTER: u32 = 72;
pub const ROLE_PARAGRAPH: u32 = 73;
pub const ROLE_APPLICATION: u32 = 75;
pub const ROLE_AUTOCOMPLETE: u32 = 76;
pub const ROLE_EDITBAR: u32 = 77;
pub const ROLE_EMBEDDED: u32 = 78;
pub const ROLE_ENTRY: u32 = 79;
pub const ROLE_CAPTION: u32 = 81;
pub const ROLE_DOCUMENT_FRAME: u32 = 82;
pub const ROLE_HEADING: u32 = 83;
pub const ROLE_PAGE: u32 = 84;
pub const ROLE_SECTION: u32 = 85;
pub const ROLE_REDUNDANT_OBJECT: u32 = 86;
pub const ROLE_FORM: u32 = 87;
pub const ROLE_LINK: u32 = 88;
pub const ROLE_INPUT_METHOD_WINDOW: u32 = 89;
pub const ROLE_TABLE_ROW: u32 = 90;
pub const ROLE_TREE_ITEM: u32 = 91;
pub const ROLE_DOCUMENT_SPREADSHEET: u32 = 92;
pub const ROLE_DOCUMENT_PRESENTATION: u32 = 93;
pub const ROLE_DOCUMENT_TEXT: u32 = 94;
pub const ROLE_DOCUMENT_WEB: u32 = 95;
pub const ROLE_DOCUMENT_EMAIL: u32 = 96;
pub const ROLE_COMMENT: u32 = 97;
pub const ROLE_LIST_BOX: u32 = 98;
pub const ROLE_GROUPING: u32 = 99;
pub const ROLE_IMAGE_MAP: u32 = 100;
pub const ROLE_NOTIFICATION: u32 = 101;
pub const ROLE_INFO_BAR: u32 = 102;
pub const ROLE_LEVEL_BAR: u32 = 103;
pub const ROLE_TITLE_BAR: u32 = 104;
pub const ROLE_BLOCK_QUOTE: u32 = 105;
pub const ROLE_DEFINITION: u32 = 108;
pub const ROLE_ARTICLE: u32 = 109;
pub const ROLE_LANDMARK: u32 = 110;
pub const ROLE_STATIC: u32 = 116;
pub const ROLE_SUBSCRIPT: u32 = 119;
pub const ROLE_SUPERSCRIPT: u32 = 120;
pub const ROLE_DESCRIPTION_LIST: u32 = 121;
pub const ROLE_DESCRIPTION_TERM: u32 = 122;
pub const ROLE_DESCRIPTION_VALUE: u32 = 123;
pub const ROLE_FOOTNOTE: u32 = 124;
pub const ROLE_PUSH_BUTTON_MENU: u32 = 129;
/// `ATSPI_ROLE_SWITCH`, new in at-spi2-core 2.56. `atspi` 0.30 does not have
/// it yet, which is one reason replies are read as plain numbers.
pub const ROLE_SWITCH: u32 = 130;

// UI Automation control-type ids, the key of `scene::role_name`.
const CT_BUTTON: i32 = 50000;
const CT_CHECKBOX: i32 = 50002;
const CT_COMBOBOX: i32 = 50003;
const CT_EDIT: i32 = 50004;
const CT_LINK: i32 = 50005;
const CT_IMAGE: i32 = 50006;
const CT_LISTITEM: i32 = 50007;
const CT_LIST: i32 = 50008;
const CT_MENU: i32 = 50009;
const CT_MENUBAR: i32 = 50010;
const CT_MENUITEM: i32 = 50011;
const CT_PROGRESSBAR: i32 = 50012;
const CT_RADIOBUTTON: i32 = 50013;
const CT_SCROLLBAR: i32 = 50014;
const CT_SLIDER: i32 = 50015;
const CT_SPINNER: i32 = 50016;
const CT_STATUSBAR: i32 = 50017;
const CT_TAB: i32 = 50018;
const CT_TABITEM: i32 = 50019;
const CT_TEXT: i32 = 50020;
const CT_TOOLBAR: i32 = 50021;
const CT_TOOLTIP: i32 = 50022;
const CT_TREE: i32 = 50023;
const CT_TREEITEM: i32 = 50024;
const CT_CUSTOM: i32 = 50025;
const CT_GROUP: i32 = 50026;
const CT_DATAITEM: i32 = 50029;
const CT_DOCUMENT: i32 = 50030;
const CT_WINDOW: i32 = 50032;
const CT_PANE: i32 = 50033;
const CT_HEADERITEM: i32 = 50035;
const CT_TABLE: i32 = 50036;
const CT_TITLEBAR: i32 = 50037;
const CT_SEPARATOR: i32 = 50038;

// --------------------------------------------------------------- states

pub const STATE_ACTIVE: u64 = 1 << 1;
pub const STATE_CHECKED: u64 = 1 << 4;
pub const STATE_EDITABLE: u64 = 1 << 7;
pub const STATE_ENABLED: u64 = 1 << 8;
pub const STATE_EXPANDABLE: u64 = 1 << 9;
pub const STATE_EXPANDED: u64 = 1 << 10;
pub const STATE_FOCUSABLE: u64 = 1 << 11;
pub const STATE_FOCUSED: u64 = 1 << 12;
pub const STATE_HORIZONTAL: u64 = 1 << 14;
pub const STATE_ICONIFIED: u64 = 1 << 15;
pub const STATE_PRESSED: u64 = 1 << 20;
pub const STATE_SELECTABLE: u64 = 1 << 22;
pub const STATE_SELECTED: u64 = 1 << 23;
pub const STATE_SENSITIVE: u64 = 1 << 24;
pub const STATE_SHOWING: u64 = 1 << 25;
pub const STATE_VISIBLE: u64 = 1 << 30;
pub const STATE_MANAGES_DESCENDANTS: u64 = 1 << 31;
pub const STATE_IS_DEFAULT: u64 = 1 << 39;
pub const STATE_INDETERMINATE: u64 = 1 << 32;
pub const STATE_CHECKABLE: u64 = 1 << 41;
pub const STATE_HAS_POPUP: u64 = 1 << 42;
pub const STATE_READ_ONLY: u64 = 1 << 43;

/// The state set as it travels: an array of 32-bit words, low word first.
pub fn states_from_wire(words: &[u32]) -> u64 {
    let low = words.first().copied().unwrap_or(0) as u64;
    let high = words.get(1).copied().unwrap_or(0) as u64;
    low | (high << 32)
}

// ----------------------------------------------------------- interfaces

/// The interfaces of an object that this backend uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ifaces(pub u8);

impl Ifaces {
    pub const ACTION: u8 = 1;
    pub const COMPONENT: u8 = 2;
    pub const EDITABLE_TEXT: u8 = 4;
    pub const TEXT: u8 = 8;
    pub const VALUE: u8 = 16;
    pub const SELECTION: u8 = 32;

    pub fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }

    /// From interface names as `GetInterfaces` and the cache give them
    /// ("org.a11y.atspi.Action"). Names this backend does not use are skipped.
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Ifaces {
        let mut bits = 0;
        for name in names {
            bits |= match name.strip_prefix("org.a11y.atspi.").unwrap_or(name) {
                "Action" => Self::ACTION,
                "Component" => Self::COMPONENT,
                "EditableText" => Self::EDITABLE_TEXT,
                "Text" => Self::TEXT,
                "Value" => Self::VALUE,
                "Selection" => Self::SELECTION,
                _ => 0,
            };
        }
        Ifaces(bits)
    }
}

// -------------------------------------------------------------- mapping

/// The UI Automation control type that stands for an AT-SPI role.
///
/// Two choices worth knowing: `ROLE_MENU` is the item that opens a submenu
/// ("File" in a menu bar), so it is a "menuitem" like its neighbours, and
/// the popup itself (`ROLE_POPUP_MENU`) is the "menu". `ROLE_TEXT` is used
/// by toolkits both for entry fields and for text that only shows, so it is
/// an "edit" only while it has the editable state.
pub fn control_type(role: u32, states: u64) -> i32 {
    match role {
        ROLE_BUTTON | ROLE_TOGGLE_BUTTON | ROLE_PUSH_BUTTON_MENU => CT_BUTTON,
        ROLE_CHECK_BOX | ROLE_SWITCH => CT_CHECKBOX,
        ROLE_COMBO_BOX => CT_COMBOBOX,
        ROLE_ENTRY | ROLE_PASSWORD_TEXT | ROLE_EDITBAR | ROLE_AUTOCOMPLETE | ROLE_DATE_EDITOR => {
            CT_EDIT
        }
        ROLE_TEXT => {
            if states & STATE_EDITABLE != 0 {
                CT_EDIT
            } else {
                CT_TEXT
            }
        }
        ROLE_LINK => CT_LINK,
        ROLE_IMAGE | ROLE_ICON | ROLE_DESKTOP_ICON | ROLE_ANIMATION | ROLE_IMAGE_MAP => CT_IMAGE,
        ROLE_LIST_ITEM => CT_LISTITEM,
        ROLE_LIST | ROLE_LIST_BOX | ROLE_DESCRIPTION_LIST => CT_LIST,
        ROLE_POPUP_MENU => CT_MENU,
        ROLE_MENU_BAR => CT_MENUBAR,
        ROLE_MENU
        | ROLE_MENU_ITEM
        | ROLE_CHECK_MENU_ITEM
        | ROLE_RADIO_MENU_ITEM
        | ROLE_TEAROFF_MENU_ITEM => CT_MENUITEM,
        ROLE_PROGRESS_BAR | ROLE_LEVEL_BAR => CT_PROGRESSBAR,
        ROLE_RADIO_BUTTON => CT_RADIOBUTTON,
        ROLE_SCROLL_BAR => CT_SCROLLBAR,
        ROLE_SLIDER | ROLE_DIAL => CT_SLIDER,
        ROLE_SPIN_BUTTON => CT_SPINNER,
        ROLE_STATUS_BAR => CT_STATUSBAR,
        ROLE_PAGE_TAB_LIST => CT_TAB,
        ROLE_PAGE_TAB => CT_TABITEM,
        ROLE_LABEL
        | ROLE_STATIC
        | ROLE_ACCELERATOR_LABEL
        | ROLE_CAPTION
        | ROLE_PARAGRAPH
        | ROLE_HEADING
        | ROLE_BLOCK_QUOTE
        | ROLE_FOOTNOTE
        | ROLE_COMMENT
        | ROLE_SUBSCRIPT
        | ROLE_SUPERSCRIPT
        | ROLE_DESCRIPTION_TERM
        | ROLE_DESCRIPTION_VALUE
        | ROLE_DEFINITION => CT_TEXT,
        ROLE_TOOL_BAR => CT_TOOLBAR,
        ROLE_TOOL_TIP => CT_TOOLTIP,
        ROLE_TREE | ROLE_TREE_TABLE => CT_TREE,
        ROLE_TREE_ITEM => CT_TREEITEM,
        ROLE_GROUPING | ROLE_FORM | ROLE_SECTION | ROLE_LANDMARK | ROLE_ARTICLE | ROLE_HEADER
        | ROLE_FOOTER => CT_GROUP,
        ROLE_TABLE_ROW | ROLE_TABLE_CELL => CT_DATAITEM,
        ROLE_DOCUMENT_FRAME
        | ROLE_DOCUMENT_TEXT
        | ROLE_DOCUMENT_WEB
        | ROLE_DOCUMENT_EMAIL
        | ROLE_DOCUMENT_SPREADSHEET
        | ROLE_DOCUMENT_PRESENTATION
        | ROLE_TERMINAL
        | ROLE_HTML_CONTAINER
        | ROLE_PAGE => CT_DOCUMENT,
        ROLE_FRAME
        | ROLE_DIALOG
        | ROLE_WINDOW
        | ROLE_ALERT
        | ROLE_FILE_CHOOSER
        | ROLE_COLOR_CHOOSER
        | ROLE_FONT_CHOOSER
        | ROLE_INTERNAL_FRAME
        | ROLE_NOTIFICATION
        | ROLE_INPUT_METHOD_WINDOW => CT_WINDOW,
        ROLE_PANEL
        | ROLE_FILLER
        | ROLE_SCROLL_PANE
        | ROLE_SPLIT_PANE
        | ROLE_VIEWPORT
        | ROLE_LAYERED_PANE
        | ROLE_ROOT_PANE
        | ROLE_GLASS_PANE
        | ROLE_OPTION_PANE
        | ROLE_DIRECTORY_PANE
        | ROLE_DESKTOP_FRAME
        | ROLE_APPLICATION
        | ROLE_EMBEDDED
        | ROLE_REDUNDANT_OBJECT
        | ROLE_INFO_BAR => CT_PANE,
        ROLE_COLUMN_HEADER | ROLE_ROW_HEADER | ROLE_TABLE_COLUMN_HEADER | ROLE_TABLE_ROW_HEADER => {
            CT_HEADERITEM
        }
        ROLE_TABLE => CT_TABLE,
        ROLE_TITLE_BAR => CT_TITLEBAR,
        ROLE_SEPARATOR => CT_SEPARATOR,
        _ => CT_CUSTOM,
    }
}

/// Is this role a top-level window of an app?
pub fn is_window_role(role: u32) -> bool {
    matches!(
        role,
        ROLE_FRAME
            | ROLE_DIALOG
            | ROLE_WINDOW
            | ROLE_ALERT
            | ROLE_FILE_CHOOSER
            | ROLE_COLOR_CHOOSER
            | ROLE_FONT_CHOOSER
    )
}

/// Which read fills an element's text, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextUse {
    /// The text is not read.
    None,
    /// The Text interface's content becomes the value (entry fields).
    Value,
    /// The Text interface's content becomes the name when the name is empty
    /// (paragraphs and headings of documents and web pages).
    Name,
}

/// Everything about one element that follows from its role, states and
/// interfaces alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub control_type: i32,
    pub enabled: bool,
    pub focused: bool,
    pub showing: bool,
    pub password: bool,
    pub toggle: Option<i32>,
    pub expand: Option<i32>,
    pub selected: Option<bool>,
    pub can_invoke: bool,
    pub can_set: bool,
    pub can_toggle: bool,
    pub can_expand: bool,
    pub can_select: bool,
    /// It is its parent that selects it, and no action of its own.
    pub selected_by_parent: bool,
    pub can_scroll: bool,
    pub text: TextUse,
    /// The Value interface's number becomes the value.
    pub number: bool,
}

fn is_radio(role: u32) -> bool {
    matches!(role, ROLE_RADIO_BUTTON | ROLE_RADIO_MENU_ITEM)
}

fn is_toggle_role(role: u32) -> bool {
    matches!(
        role,
        ROLE_CHECK_BOX | ROLE_CHECK_MENU_ITEM | ROLE_TOGGLE_BUTTON | ROLE_SWITCH
    )
}

fn is_entry_role(role: u32) -> bool {
    matches!(
        role,
        ROLE_ENTRY
            | ROLE_TEXT
            | ROLE_EDITBAR
            | ROLE_AUTOCOMPLETE
            | ROLE_DATE_EDITOR
            | ROLE_TERMINAL
    )
}

fn is_prose_role(role: u32) -> bool {
    matches!(
        role,
        ROLE_PARAGRAPH
            | ROLE_HEADING
            | ROLE_LABEL
            | ROLE_STATIC
            | ROLE_SECTION
            | ROLE_LINK
            | ROLE_LIST_ITEM
            | ROLE_TABLE_CELL
            | ROLE_CAPTION
            | ROLE_BLOCK_QUOTE
            | ROLE_FOOTNOTE
            | ROLE_COMMENT
            | ROLE_DESCRIPTION_TERM
            | ROLE_DESCRIPTION_VALUE
    )
}

fn sets_number(role: u32) -> bool {
    matches!(role, ROLE_SLIDER | ROLE_SPIN_BUTTON | ROLE_DIAL)
}

/// Map one object. `parent_selects` says whether its parent offers the
/// Selection interface, which is where "select this child" is asked.
pub fn facts(role: u32, states: u64, ifaces: Ifaces, parent_selects: bool) -> Facts {
    let on = |s: u64| states & s != 0;
    let password = role == ROLE_PASSWORD_TEXT;
    let action = ifaces.has(Ifaces::ACTION);

    // Radio buttons are "selected", as in UI Automation; everything else
    // that can be checked is a toggle. A menu item of a Qt app has no state
    // that says it can be checked, only one while it is.
    let checked_item = role == ROLE_MENU_ITEM && on(STATE_CHECKED);
    let toggles = !is_radio(role) && (is_toggle_role(role) || on(STATE_CHECKABLE) || checked_item);
    let toggle = if !toggles {
        None
    } else if on(STATE_INDETERMINATE) {
        Some(2)
    } else if on(STATE_CHECKED) || (role == ROLE_TOGGLE_BUTTON && on(STATE_PRESSED)) {
        Some(1)
    } else {
        Some(0)
    };
    let expand = if on(STATE_EXPANDABLE) {
        Some(i32::from(on(STATE_EXPANDED)))
    } else {
        None
    };
    let selected = if is_radio(role) {
        Some(on(STATE_CHECKED))
    } else if on(STATE_SELECTABLE) {
        Some(on(STATE_SELECTED))
    } else {
        None
    };

    let selected_by_parent = parent_selects && (on(STATE_SELECTABLE) || role == ROLE_PAGE_TAB);

    let editable_text =
        ifaces.has(Ifaces::EDITABLE_TEXT) && on(STATE_EDITABLE) && !on(STATE_READ_ONLY);
    let number = ifaces.has(Ifaces::VALUE);
    let text = if password || !ifaces.has(Ifaces::TEXT) {
        // A password field's text is never asked for, whatever else is true.
        TextUse::None
    } else if is_entry_role(role) || editable_text {
        TextUse::Value
    } else if is_prose_role(role) {
        TextUse::Name
    } else {
        TextUse::None
    };

    Facts {
        control_type: control_type(role, states),
        // What the person can use is sensitive. Most programs call it enabled
        // too, those made with GTK 4 do not (atspi-constants.h, and seen).
        enabled: on(STATE_SENSITIVE),
        focused: on(STATE_FOCUSED),
        showing: on(STATE_SHOWING),
        password,
        toggle,
        expand,
        selected,
        can_invoke: action,
        can_set: editable_text || (number && sets_number(role) && !on(STATE_READ_ONLY)),
        can_toggle: toggles && action,
        can_expand: on(STATE_EXPANDABLE) && action,
        can_select: (is_radio(role) && action) || selected_by_parent,
        selected_by_parent,
        can_scroll: role == ROLE_SCROLL_BAR && number,
        text,
        // A password field that also offers Value is not read either.
        number: number && !password && text != TextUse::Value,
    }
}

/// What is left of that for a cell of a list that manages its cells itself.
/// Such a list is one of GTK 3, and this is what its cells did on 2026-12-24
/// (GTK 3.24.41):
///
/// - A cell with text has three actions, "expand or contract", "edit" and
///   "activate", and each did what its name says, in the right row.
/// - A cell with a check mark names a "toggle" that activates the row and
///   does not change the mark, and it does not tell whether the mark is set.
/// - The list answers no to every request to select a cell.
///
/// So only a cell with text offers a step, and never one of the other two.
pub fn facts_of_a_cell(facts: Facts, ifaces: Ifaces) -> Facts {
    let text = ifaces.has(Ifaces::TEXT);
    Facts {
        can_invoke: facts.can_invoke && text,
        can_expand: facts.can_expand && text,
        can_toggle: false,
        can_select: false,
        selected_by_parent: false,
        can_set: false,
        ..facts
    }
}

/// The key an object is remembered by across reads: two hashes, of the
/// app's bus name and of the object path. Both stay the same for as long as
/// the object lives.
pub fn runtime_id(bus: &str, path: &str) -> RuntimeId {
    fn fnv(text: &str) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in text.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }
    let (b, p) = (fnv(bus), fnv(path));
    vec![
        b as u32 as i32,
        (b >> 32) as u32 as i32,
        p as u32 as i32,
        (p >> 32) as u32 as i32,
    ]
}

/// Longest name kept, in characters. Longer names are cut.
pub const MAX_NAME: usize = 1024;
/// Longest value kept, in characters. Longer values are cut.
pub const MAX_VALUE: usize = 4096;

/// Tidy text from the Text interface: embedded objects appear in it as
/// U+FFFC and are dropped; the result is cut to `max` characters.
pub fn clean_text(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| *c != '\u{FFFC}')
        .take(max)
        .collect()
}

/// A number from the Value interface as short text: no trailing zeros.
pub fn number_text(v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// What the reads beside the tree found for one element.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extra {
    pub rect: Option<Rect>,
    /// It is on the screen, and nobody can tell where.
    pub unplaced: bool,
    pub text: Option<String>,
    pub number: Option<f64>,
    /// `Component.GetLayer`, where it was asked for.
    pub layer: Option<u32>,
    /// The names of its actions, where they were asked for.
    pub actions: Option<Vec<String>>,
}

/// Build the raw node of one element.
///
/// `shift` is added to the rectangle (see `winlog::origin_shift`); `frame`
/// is the window's own rectangle after the shift, and an element that is
/// not showing, has no size or lies outside it counts as off screen. One
/// that is on the screen at a place nobody can tell does not.
#[allow(clippy::too_many_arguments)]
pub fn raw_node(
    bus: &str,
    path: &str,
    name: &str,
    f: &Facts,
    extra: &Extra,
    depth: u16,
    shift: (i32, i32),
    frame: Option<Rect>,
) -> RawNode {
    let rect = extra
        .rect
        .map(|r| {
            Rect::new(
                r.x.saturating_add(shift.0),
                r.y.saturating_add(shift.1),
                r.w,
                r.h,
            )
        })
        .unwrap_or_default();
    let outside = frame.is_some_and(|w| {
        !rect.is_empty()
            && (rect.x as i64 >= w.x as i64 + w.w as i64
                || rect.y as i64 >= w.y as i64 + w.h as i64
                || rect.x as i64 + rect.w as i64 <= w.x as i64
                || rect.y as i64 + rect.h as i64 <= w.y as i64)
    });
    let mut name: String = name.chars().take(MAX_NAME).collect();
    let mut value = None;
    if !f.password {
        match (f.text, &extra.text) {
            (TextUse::Value, Some(t)) => value = Some(clean_text(t, MAX_VALUE)),
            (TextUse::Name, Some(t)) if name.trim().is_empty() => {
                name = clean_text(t, MAX_NAME).trim().to_string()
            }
            _ => {}
        }
        if value.is_none() && f.number {
            value = extra.number.map(number_text);
        }
    }
    // An app made with GTK 4 says of all its objects that they have actions.
    let offers = |wants: &[ActionWant]| {
        let names = extra.actions.as_ref();
        names.is_none_or(|names| wants.iter().any(|want| pick_action(names, *want).is_some()))
    };
    RawNode {
        runtime_id: runtime_id(bus, path),
        control_type: f.control_type,
        name,
        value,
        rect,
        depth,
        enabled: f.enabled,
        focused: f.focused,
        offscreen: !f.showing || (rect.is_empty() && !extra.unplaced) || outside,
        password: f.password,
        // AT-SPI's accessible id is one more call per element and few
        // toolkits set it, so it is not read.
        aid: String::new(),
        class_name: String::new(),
        toggle: f.toggle,
        expand: f.expand,
        selected: f.selected,
        can_invoke: f.can_invoke && offers(&[ActionWant::Default]),
        can_set: f.can_set,
        can_toggle: f.can_toggle && offers(&[ActionWant::Toggle]),
        can_expand: f.can_expand && offers(&[ActionWant::Open, ActionWant::Close]),
        can_select: f.can_select && (f.selected_by_parent || offers(&[ActionWant::Default])),
        can_scroll: f.can_scroll,
        // The window manager's title bar is not in the tree, and the close
        // button of a header bar that the app draws has no mark of its own.
        closes_window: false,
    }
}

// ------------------------------------------------------- action choice

/// Which of an object's named actions does a step mean? AT-SPI has one
/// Action interface with a list of names that each toolkit chooses, so the
/// choice is by name where a name helps and the first action otherwise.
/// The effect of the call is checked afterwards by reading the window.
///
/// A command ([`is_command`]) is not what an object is for and never chosen,
/// but for the two of a row in a tree that do what the step asks.
pub fn pick_action(names: &[String], op: ActionWant) -> Option<usize> {
    let find = |words: &[&str]| {
        names
            .iter()
            .position(|n| !is_command(n) && words.iter().any(|w| n.to_lowercase().contains(w)))
    };
    let command = |name: &str| names.iter().position(|n| n == name);
    // A cell of a GTK 3 list. What it is for is the last of its actions, and
    // the first would do nothing in most rows and answer that it did it.
    if op == ActionWant::Default && names.first().is_some_and(|n| n == "expand or contract") {
        return names.iter().position(|n| n == "activate");
    }
    let found = match op {
        ActionWant::Default => None,
        ActionWant::Toggle => find(&["toggle"]),
        ActionWant::Open => find(&["expand"])
            .or_else(|| find(&["open"]))
            .or_else(|| command("listitem.expand")),
        ActionWant::Close => find(&["collapse", "contract"])
            .or_else(|| find(&["close"]))
            .or_else(|| command("listitem.collapse")),
        // Qt has one action, "ShowMenu", that opens a menu and closes it
        // again. GTK opens one with the item's only action and has none to
        // close it.
        ActionWant::OpenMenu => find(&["showmenu", "show menu"]),
        ActionWant::CloseMenu => return find(&["showmenu", "show menu"]),
    };
    found.or_else(|| names.iter().position(|n| !is_command(n)))
}

/// The same choice from the names as the app told them, `None` being one that
/// it did not tell. That can be a command, so it is not chosen.
pub fn pick_told(names: &[Option<String>], op: ActionWant) -> Option<usize> {
    let told = names.iter().enumerate();
    let (at, names): (Vec<usize>, Vec<String>) = told
        .filter_map(|(i, name)| Some((i, name.clone()?)))
        .unzip();
    pick_action(&names, op).map(|found| at[found])
}

/// Is this the name of a command, such as `window.close` or `clipboard.copy`?
/// Those have a prefix and a dot (the documentation of GTK 4.14.5, read
/// 2026-12-23, for `gtk_widget_class_install_action`). GTK 4 lists every
/// command of an object among its actions, in no fixed order: a window its
/// closing, a text its copying, beside what a click on it does if that does
/// anything.
fn is_command(name: &str) -> bool {
    let word = |part: &str| {
        let fits = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
        !part.is_empty() && part.chars().all(fits)
    };
    name.contains('.') && name.split('.').all(word)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionWant {
    Default,
    Toggle,
    Open,
    Close,
    /// Open the menu of a menu item.
    OpenMenu,
    /// Close it again: `None` when the item offers nothing for that.
    CloseMenu,
}

/// The rectangle an app tells of an object. GTK gives one that is not on
/// screen the smallest number there is for its place, as an item has whose
/// menu closed since its states were read.
pub fn told_rect((x, y, w, h): (i32, i32, i32, i32)) -> Option<Rect> {
    let placed = x != i32::MIN && y != i32::MIN;
    placed.then(|| Rect::new(x, y, w.max(0), h.max(0)))
}

/// Is an object of this role a menu, or an item of a menu or a menu bar?
pub fn is_menu_part(role: u32) -> bool {
    matches!(
        role,
        ROLE_POPUP_MENU
            | ROLE_MENU
            | ROLE_MENU_ITEM
            | ROLE_CHECK_MENU_ITEM
            | ROLE_RADIO_MENU_ITEM
            | ROLE_TEAROFF_MENU_ITEM
    )
}

/// Does a menu item of this role and in this state open a menu? AT-SPI has
/// a role of its own for one that does. An app made with GTK 4 gives it the
/// role that all its items have, and the state "has popup".
pub fn opens_menu(role: u32, states: u64) -> bool {
    role == ROLE_MENU || states & STATE_HAS_POPUP != 0
}

/// Does an app of this toolkit do what a menu item is for while it answers
/// the request to press it, and hear nothing on the accessibility bus until
/// that is done? GTK 2 and 3 do. A dialog that such an item opens lasts as
/// long as the answer, and the first key pressed in it holds up the app for
/// good: it tells that bus of every key and waits to be answered.
/// LibreOffice draws with GTK 3 and gives its own name and version.
pub fn held_by_a_press(toolkit: &str, version: &str) -> bool {
    match toolkit.to_lowercase().as_str() {
        "gtk" | "gail" => major(version).is_none_or(|major| major < 4),
        "vcl" => true,
        _ => false,
    }
}

/// Is this program made with GTK 4? Its lists differ in two ways, both seen on
/// 2026-12-24 with GTK 4.14.5. Other versions of GTK 4 were not tried and are
/// taken to do the same.
///
/// A row says that it can be selected only once its selection has changed.
/// Until then it has neither the state "selectable" nor "selected", and its
/// list selects it all the same when it is asked (`Selection.SelectChild`).
///
/// A row tells its place among the rows that the list shows, and
/// `SelectChild` counts those too that the list holds and does not show. See
/// [`all_rows_show`].
pub fn made_with_gtk4(toolkit: &str, version: &str) -> bool {
    toolkit.eq_ignore_ascii_case("gtk") && major(version).is_some_and(|major| major >= 4)
}

/// Is this program made with GTK 3? Its lists manage their cells themselves
/// and tell which one is at a point: see [`crate::rows`]. LibreOffice draws
/// with GTK 3, has tables of its own and gives another name.
pub fn made_with_gtk3(toolkit: &str, version: &str) -> bool {
    toolkit.eq_ignore_ascii_case("gtk") && major(version) == Some(3)
}

/// Can an object of this role have rows and columns of cells?
pub fn has_cells(role: u32) -> bool {
    matches!(role, ROLE_TABLE | ROLE_TREE_TABLE)
}

/// Does a list show every row that it holds? `next` is its answer to whether
/// the child after the last one it shows is selected. An answer means that
/// there is such a child, and an error that there is none. A list that did not
/// answer in time, or that is gone, has said neither.
pub fn all_rows_show<T>(next: Result<T>) -> Result<bool> {
    match next {
        Ok(_) => Ok(false),
        Err(e) if matches!(e.code, ErrorCode::Timeout | ErrorCode::StaleRef) => Err(e),
        Err(_) => Ok(true),
    }
}

/// Is this a row of a list?
pub fn is_list_row(role: u32) -> bool {
    matches!(role, ROLE_TABLE_ROW | ROLE_LIST_ITEM)
}

/// The first number of a version.
pub fn major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

/// The new position of a scroll bar after `notches` wheel notches. One
/// notch is three of the bar's own steps, as in the Windows backend; a bar
/// that names no step moves a twentieth of its range per step.
pub fn scrolled_value(current: f64, min: f64, max: f64, step: f64, notches: i32) -> f64 {
    let range = (max - min).abs();
    let step = if step > 0.0 { step } else { range / 20.0 };
    let wanted = current + step * 3.0 * notches as f64;
    if max >= min {
        wanted.clamp(min, max)
    } else {
        wanted
    }
}

#[cfg(test)]
mod tests {
    use deskhawk_core::Error;

    use super::*;
    use deskhawk_scene::scene::role_name;

    fn word(role: u32, states: u64) -> &'static str {
        role_name(control_type(role, states))
    }

    #[test]
    fn an_object_that_is_not_on_screen_has_no_rectangle() {
        assert_eq!(told_rect((i32::MIN, i32::MIN, 90, 22)), None);
        assert_eq!(told_rect((-40, 7, 90, 22)), Some(Rect::new(-40, 7, 90, 22)));
        assert_eq!(told_rect((3, 4, -1, -1)), Some(Rect::new(3, 4, 0, 0)));
    }

    #[test]
    fn an_item_that_opens_a_menu_is_told_by_its_role_or_its_state() {
        assert!(opens_menu(ROLE_MENU, LIVE));
        assert!(opens_menu(ROLE_MENU_ITEM, LIVE | STATE_HAS_POPUP));
        assert!(!opens_menu(ROLE_MENU_ITEM, LIVE));
        assert!(!opens_menu(ROLE_CHECK_MENU_ITEM, LIVE | STATE_CHECKED));
    }

    #[test]
    fn an_app_that_hears_nothing_while_it_answers_a_press_is_told_by_its_toolkit() {
        for (toolkit, version, held) in [
            ("gtk", "3.24.41", true),
            ("gtk", "2.24.33", true),
            ("GAIL", "1.22.0", true),
            // GTK that tells no version it is known by is taken for an old one.
            ("gtk", "", true),
            ("GTK", "4.14.5", false),
            ("VCL", "24.2", true),
            ("Qt", "5.15.13", false),
            ("Gecko", "128.0", false),
            ("", "", false),
        ] {
            assert_eq!(
                held_by_a_press(toolkit, version),
                held,
                "{toolkit} {version}"
            );
        }
    }

    #[test]
    fn roles_map_to_the_shared_words() {
        let cases: &[(u32, &str)] = &[
            (ROLE_BUTTON, "button"),
            (ROLE_TOGGLE_BUTTON, "button"),
            (ROLE_CHECK_BOX, "checkbox"),
            (ROLE_SWITCH, "checkbox"),
            (ROLE_COMBO_BOX, "combobox"),
            (ROLE_ENTRY, "edit"),
            (ROLE_PASSWORD_TEXT, "edit"),
            (ROLE_LINK, "link"),
            (ROLE_IMAGE, "image"),
            (ROLE_ICON, "image"),
            (ROLE_LIST_ITEM, "listitem"),
            (ROLE_LIST, "list"),
            (ROLE_LIST_BOX, "list"),
            (ROLE_POPUP_MENU, "menu"),
            (ROLE_MENU_BAR, "menubar"),
            (ROLE_MENU, "menuitem"),
            (ROLE_MENU_ITEM, "menuitem"),
            (ROLE_CHECK_MENU_ITEM, "menuitem"),
            (ROLE_PROGRESS_BAR, "progressbar"),
            (ROLE_RADIO_BUTTON, "radiobutton"),
            (ROLE_SCROLL_BAR, "scrollbar"),
            (ROLE_SLIDER, "slider"),
            (ROLE_SPIN_BUTTON, "spinner"),
            (ROLE_STATUS_BAR, "statusbar"),
            (ROLE_PAGE_TAB_LIST, "tab"),
            (ROLE_PAGE_TAB, "tabitem"),
            (ROLE_LABEL, "text"),
            (ROLE_STATIC, "text"),
            (ROLE_PARAGRAPH, "text"),
            (ROLE_HEADING, "text"),
            (ROLE_TOOL_BAR, "toolbar"),
            (ROLE_TOOL_TIP, "tooltip"),
            (ROLE_TREE, "tree"),
            (ROLE_TREE_ITEM, "treeitem"),
            (ROLE_GROUPING, "group"),
            (ROLE_TABLE_CELL, "dataitem"),
            (ROLE_DOCUMENT_WEB, "document"),
            (ROLE_TERMINAL, "document"),
            (ROLE_FRAME, "window"),
            (ROLE_DIALOG, "window"),
            (ROLE_ALERT, "window"),
            (ROLE_PANEL, "pane"),
            (ROLE_FILLER, "pane"),
            (ROLE_SCROLL_PANE, "pane"),
            (ROLE_COLUMN_HEADER, "headeritem"),
            (ROLE_TABLE, "table"),
            (ROLE_TITLE_BAR, "titlebar"),
            (ROLE_SEPARATOR, "separator"),
            (0, "custom"),
            (67, "custom"),
            (9999, "custom"),
        ];
        for (role, want) in cases {
            assert_eq!(word(*role, 0), *want, "role {role}");
        }
    }

    #[test]
    fn a_text_role_is_an_edit_only_while_editable() {
        assert_eq!(word(ROLE_TEXT, STATE_EDITABLE), "edit");
        assert_eq!(word(ROLE_TEXT, 0), "text");
    }

    #[test]
    fn the_state_set_is_two_words_low_first() {
        assert_eq!(states_from_wire(&[]), 0);
        assert_eq!(states_from_wire(&[1 << 25]), STATE_SHOWING);
        assert_eq!(states_from_wire(&[0, 1]), STATE_INDETERMINATE);
        assert_eq!(states_from_wire(&[0, 1 << 9]), STATE_CHECKABLE);
        assert_eq!(
            states_from_wire(&[1 << 12, 1 << 11]),
            STATE_FOCUSED | STATE_READ_ONLY
        );
    }

    #[test]
    fn interfaces_come_from_their_names() {
        let i = Ifaces::from_names([
            "org.a11y.atspi.Accessible",
            "org.a11y.atspi.Action",
            "org.a11y.atspi.Component",
            "org.a11y.atspi.Value",
        ]);
        assert!(i.has(Ifaces::ACTION) && i.has(Ifaces::COMPONENT) && i.has(Ifaces::VALUE));
        assert!(!i.has(Ifaces::TEXT) && !i.has(Ifaces::EDITABLE_TEXT) && !i.has(Ifaces::SELECTION));
        assert_eq!(
            Ifaces::from_names(["Text", "EditableText", "Selection"]).0,
            Ifaces::TEXT | Ifaces::EDITABLE_TEXT | Ifaces::SELECTION
        );
    }

    const LIVE: u64 = STATE_ENABLED | STATE_SENSITIVE | STATE_SHOWING | STATE_VISIBLE;

    #[test]
    fn enabled_focused_and_showing_come_from_states() {
        let f = facts(
            ROLE_BUTTON,
            LIVE | STATE_FOCUSED,
            Ifaces(Ifaces::ACTION),
            false,
        );
        assert!(f.enabled && f.focused && f.showing && f.can_invoke);
        assert!(!f.can_toggle && !f.can_set && !f.can_select && !f.can_expand && !f.can_scroll);
        assert_eq!((f.toggle, f.expand, f.selected), (None, None, None));

        let grey = facts(
            ROLE_BUTTON,
            STATE_SHOWING | STATE_VISIBLE,
            Ifaces(Ifaces::ACTION),
            false,
        );
        assert!(!grey.enabled);
        let half = facts(
            ROLE_BUTTON,
            STATE_SHOWING | STATE_ENABLED,
            Ifaces(Ifaces::ACTION),
            false,
        );
        assert!(!half.enabled);
        let gtk4 = facts(
            ROLE_BUTTON,
            STATE_SHOWING | STATE_SENSITIVE,
            Ifaces(Ifaces::ACTION),
            false,
        );
        assert!(gtk4.enabled);
        let hidden = facts(
            ROLE_BUTTON,
            STATE_ENABLED | STATE_SENSITIVE,
            Ifaces(Ifaces::ACTION),
            false,
        );
        assert!(!hidden.showing);
    }

    #[test]
    fn check_boxes_and_switches_toggle() {
        let a = Ifaces(Ifaces::ACTION);
        assert_eq!(facts(ROLE_CHECK_BOX, LIVE, a, false).toggle, Some(0));
        assert_eq!(
            facts(ROLE_CHECK_BOX, LIVE | STATE_CHECKED, a, false).toggle,
            Some(1)
        );
        assert_eq!(
            facts(
                ROLE_CHECK_BOX,
                LIVE | STATE_CHECKED | STATE_INDETERMINATE,
                a,
                false
            )
            .toggle,
            Some(2)
        );
        assert_eq!(
            facts(ROLE_SWITCH, LIVE | STATE_CHECKED, a, false).toggle,
            Some(1)
        );
        assert_eq!(
            facts(ROLE_TOGGLE_BUTTON, LIVE | STATE_PRESSED, a, false).toggle,
            Some(1)
        );
        assert_eq!(
            facts(ROLE_MENU_ITEM, LIVE | STATE_CHECKABLE, a, false).toggle,
            Some(0)
        );
        // Qt says that an item is checked, not that it can be.
        assert_eq!(
            facts(ROLE_MENU_ITEM, LIVE | STATE_CHECKED, a, false).toggle,
            Some(1)
        );
        assert_eq!(facts(ROLE_MENU_ITEM, LIVE, a, false).toggle, None);
        assert!(facts(ROLE_CHECK_BOX, LIVE, a, false).can_toggle);
        // Without the Action interface there is nothing to call.
        assert!(!facts(ROLE_CHECK_BOX, LIVE, Ifaces(0), false).can_toggle);
        assert_eq!(
            facts(ROLE_BUTTON, LIVE | STATE_PRESSED, a, false).toggle,
            None
        );
    }

    #[test]
    fn radio_buttons_are_selected_not_toggled() {
        let f = facts(
            ROLE_RADIO_BUTTON,
            LIVE | STATE_CHECKED,
            Ifaces(Ifaces::ACTION),
            false,
        );
        assert_eq!(f.toggle, None);
        assert_eq!(f.selected, Some(true));
        assert!(f.can_select && !f.can_toggle);
        assert_eq!(
            facts(ROLE_RADIO_BUTTON, LIVE, Ifaces(Ifaces::ACTION), false).selected,
            Some(false)
        );
    }

    #[test]
    fn a_list_that_has_a_child_after_the_last_one_it_shows_does_not_show_all() {
        // What GTK 4.14.5 answers for a list of 300 rows, and for one of 3.
        assert_eq!(all_rows_show(Ok(false)), Ok(false));
        assert_eq!(all_rows_show(Ok(true)), Ok(false));
        let no_child = Error::os("the app answered with the error InvalidArgs");
        assert_eq!(all_rows_show::<bool>(Err(no_child)), Ok(true));
        // Nothing is selected in a list that has not said how it is.
        for unsaid in [Error::timeout("late"), Error::stale("gone")] {
            assert_eq!(all_rows_show::<bool>(Err(unsaid.clone())), Err(unsaid));
        }
    }

    #[test]
    fn rows_that_tell_late_are_told_by_their_toolkit() {
        for (toolkit, version, late) in [
            ("GTK", "4.14.5", true),
            ("gtk", "4.14.5", true),
            // Versions of GTK 4 that were not tried are taken to do the same.
            ("GTK", "4.0.0", true),
            ("gtk", "3.24.41", false),
            ("gtk", "", false),
            ("GAIL", "1.22.0", false),
            ("Qt", "6.4.2", false),
            ("", "", false),
        ] {
            assert_eq!(
                made_with_gtk4(toolkit, version),
                late,
                "{toolkit} {version}"
            );
        }
    }

    #[test]
    fn selection_needs_a_parent_that_selects() {
        let item = LIVE | STATE_SELECTABLE;
        assert!(facts(ROLE_LIST_ITEM, item, Ifaces(0), true).can_select);
        assert!(!facts(ROLE_LIST_ITEM, item, Ifaces(0), false).can_select);
        assert_eq!(
            facts(ROLE_LIST_ITEM, item | STATE_SELECTED, Ifaces(0), true).selected,
            Some(true)
        );
        assert_eq!(
            facts(ROLE_LIST_ITEM, item, Ifaces(0), true).selected,
            Some(false)
        );
        assert!(facts(ROLE_PAGE_TAB, LIVE, Ifaces(0), true).can_select);
        assert_eq!(facts(ROLE_LABEL, LIVE, Ifaces(0), true).selected, None);
    }

    #[test]
    fn expandable_things_expand() {
        let a = Ifaces(Ifaces::ACTION);
        assert_eq!(
            facts(ROLE_TREE_ITEM, LIVE | STATE_EXPANDABLE, a, false).expand,
            Some(0)
        );
        assert_eq!(
            facts(
                ROLE_TREE_ITEM,
                LIVE | STATE_EXPANDABLE | STATE_EXPANDED,
                a,
                false
            )
            .expand,
            Some(1)
        );
        assert!(facts(ROLE_COMBO_BOX, LIVE | STATE_EXPANDABLE, a, false).can_expand);
        assert!(!facts(ROLE_COMBO_BOX, LIVE | STATE_EXPANDABLE, Ifaces(0), false).can_expand);
        assert_eq!(facts(ROLE_TREE_ITEM, LIVE, a, false).expand, None);
    }

    #[test]
    fn entries_set_text_and_sliders_set_numbers() {
        let entry = Ifaces(Ifaces::TEXT | Ifaces::EDITABLE_TEXT);
        let f = facts(ROLE_ENTRY, LIVE | STATE_EDITABLE, entry, false);
        assert!(f.can_set);
        assert_eq!(f.text, TextUse::Value);
        assert!(
            !facts(ROLE_ENTRY, LIVE, entry, false).can_set,
            "not editable"
        );
        assert!(
            !facts(
                ROLE_ENTRY,
                LIVE | STATE_EDITABLE | STATE_READ_ONLY,
                entry,
                false
            )
            .can_set
        );

        let slider = facts(ROLE_SLIDER, LIVE, Ifaces(Ifaces::VALUE), false);
        assert!(slider.can_set && slider.number && !slider.can_scroll);
        let bar = facts(ROLE_PROGRESS_BAR, LIVE, Ifaces(Ifaces::VALUE), false);
        assert!(!bar.can_set && bar.number);
        let scroll = facts(ROLE_SCROLL_BAR, LIVE, Ifaces(Ifaces::VALUE), false);
        assert!(scroll.can_scroll && !scroll.can_set);
    }

    #[test]
    fn a_password_field_is_never_read() {
        let everything =
            Ifaces(Ifaces::TEXT | Ifaces::EDITABLE_TEXT | Ifaces::VALUE | Ifaces::ACTION);
        let f = facts(ROLE_PASSWORD_TEXT, LIVE | STATE_EDITABLE, everything, false);
        assert!(f.password);
        assert_eq!(f.text, TextUse::None);
        assert!(!f.number);
        // It can still be written to.
        assert!(f.can_set);

        // Even when a reader hands text over, the node carries none.
        let extra = Extra {
            rect: Some(Rect::new(1, 2, 30, 10)),
            text: Some("hunter2".into()),
            number: Some(7.0),
            ..Default::default()
        };
        let node = raw_node(
            ":1.5",
            "/org/a11y/atspi/accessible/9",
            "Password",
            &f,
            &extra,
            2,
            (0, 0),
            None,
        );
        assert!(node.password);
        assert_eq!(node.value, None);
        assert_eq!(node.name, "Password");
    }

    #[test]
    fn prose_text_fills_an_empty_name_only() {
        let f = facts(ROLE_PARAGRAPH, LIVE, Ifaces(Ifaces::TEXT), false);
        assert_eq!(f.text, TextUse::Name);
        let extra = Extra {
            rect: Some(Rect::new(0, 0, 5, 5)),
            text: Some(" Hello \u{FFFC}world ".into()),
            number: None,
            ..Default::default()
        };
        let node = raw_node(":1.5", "/a/1", "", &f, &extra, 1, (0, 0), None);
        assert_eq!(node.name, "Hello world");
        assert_eq!(node.value, None);
        let named = raw_node(":1.5", "/a/1", "Title", &f, &extra, 1, (0, 0), None);
        assert_eq!(named.name, "Title");
    }

    #[test]
    fn nodes_carry_values_rects_and_the_off_screen_mark() {
        let f = facts(
            ROLE_ENTRY,
            LIVE | STATE_EDITABLE,
            Ifaces(Ifaces::TEXT | Ifaces::EDITABLE_TEXT),
            false,
        );
        let extra = Extra {
            rect: Some(Rect::new(10, 20, 100, 30)),
            text: Some("abc".into()),
            number: None,
            ..Default::default()
        };
        let frame = Some(Rect::new(500, 300, 800, 600));
        let node = raw_node(":1.5", "/a/2", "Name", &f, &extra, 3, (500, 300), frame);
        assert_eq!(node.rect, Rect::new(510, 320, 100, 30));
        assert_eq!(node.value.as_deref(), Some("abc"));
        assert_eq!(node.depth, 3);
        assert!(!node.offscreen);
        assert_eq!(role_name(node.control_type), "edit");

        // Outside the window: off screen.
        let far = Extra {
            rect: Some(Rect::new(5000, 20, 100, 30)),
            ..Default::default()
        };
        assert!(raw_node(":1.5", "/a/3", "", &f, &far, 3, (500, 300), frame).offscreen);
        // No rectangle at all: off screen.
        assert!(raw_node(":1.5", "/a/4", "", &f, &Extra::default(), 3, (0, 0), frame).offscreen);
        // Not showing: off screen even with a rectangle.
        let hidden = facts(
            ROLE_ENTRY,
            STATE_ENABLED | STATE_SENSITIVE,
            Ifaces(0),
            false,
        );
        assert!(raw_node(":1.5", "/a/5", "", &hidden, &extra, 3, (0, 0), None).offscreen);

        let slider = facts(ROLE_SLIDER, LIVE, Ifaces(Ifaces::VALUE), false);
        let at = Extra {
            rect: Some(Rect::new(0, 0, 9, 9)),
            text: None,
            number: Some(42.0),
            ..Default::default()
        };
        assert_eq!(
            raw_node(":1.5", "/a/6", "", &slider, &at, 1, (0, 0), None)
                .value
                .as_deref(),
            Some("42")
        );
    }

    #[test]
    fn runtime_ids_are_stable_and_distinct() {
        let a = runtime_id(":1.42", "/org/a11y/atspi/accessible/17");
        assert_eq!(a, runtime_id(":1.42", "/org/a11y/atspi/accessible/17"));
        assert_ne!(a, runtime_id(":1.42", "/org/a11y/atspi/accessible/18"));
        assert_ne!(a, runtime_id(":1.43", "/org/a11y/atspi/accessible/17"));
        assert_eq!(a.len(), 4);
    }

    #[test]
    fn numbers_print_short() {
        assert_eq!(number_text(3.0), "3");
        assert_eq!(number_text(0.5), "0.5");
        assert_eq!(number_text(-2.25), "-2.25");
        assert_eq!(number_text(1.0 / 3.0), "0.3333");
        assert_eq!(number_text(f64::NAN), "");
    }

    #[test]
    fn actions_are_picked_by_name_then_by_position() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_action(&[], ActionWant::Default), None);
        assert_eq!(
            pick_action(&names(&["click"]), ActionWant::Default),
            Some(0)
        );
        assert_eq!(
            pick_action(&names(&["Press", "Toggle"]), ActionWant::Toggle),
            Some(1)
        );
        assert_eq!(pick_action(&names(&["click"]), ActionWant::Toggle), Some(0));
        assert_eq!(
            pick_action(
                &names(&["activate", "expand or contract"]),
                ActionWant::Open
            ),
            Some(1)
        );
        assert_eq!(
            pick_action(
                &names(&["activate", "expand or contract"]),
                ActionWant::Close
            ),
            Some(1)
        );
        assert_eq!(
            pick_action(&names(&["expand", "collapse"]), ActionWant::Close),
            Some(1)
        );
        assert_eq!(pick_action(&names(&["press"]), ActionWant::Open), Some(0));
        // A menu item of Qt, one of GTK, and one with nothing to offer.
        let qt = names(&["Press", "ShowMenu"]);
        assert_eq!(pick_action(&qt, ActionWant::OpenMenu), Some(1));
        assert_eq!(pick_action(&qt, ActionWant::CloseMenu), Some(1));
        let gtk = names(&["click"]);
        assert_eq!(pick_action(&gtk, ActionWant::OpenMenu), Some(0));
        assert_eq!(pick_action(&gtk, ActionWant::CloseMenu), None);
        assert_eq!(pick_action(&[], ActionWant::OpenMenu), None);
    }

    /// The names that GTK 4.14.5 gives, seen on 2026-12-23.
    #[test]
    fn a_command_is_never_what_a_step_means() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let window = names(&[
            "window.close",
            "window.minimize",
            "window.toggle-maximized",
            "default.activate",
        ]);
        let label = names(&["clipboard.copy", "selection.delete", "link.open"]);
        for want in [
            ActionWant::Default,
            ActionWant::Toggle,
            ActionWant::Open,
            ActionWant::Close,
            ActionWant::OpenMenu,
            ActionWant::CloseMenu,
        ] {
            assert_eq!(pick_action(&window, want), None, "{want:?}");
            assert_eq!(pick_action(&label, want), None, "{want:?}");
        }
        // The one that is none, wherever it stands.
        let button = names(&["page.save", "click", "page.close-other"]);
        for want in [ActionWant::Default, ActionWant::Toggle, ActionWant::Close] {
            assert_eq!(pick_action(&button, want), Some(1), "{want:?}");
        }
        // A row of a tree opens and closes by a command of that name.
        let row = names(&[
            "listitem.toggle-expand",
            "listitem.collapse",
            "listitem.expand",
        ]);
        assert_eq!(pick_action(&row, ActionWant::Open), Some(2));
        assert_eq!(pick_action(&row, ActionWant::Close), Some(1));
        assert_eq!(pick_action(&row, ActionWant::Default), None);
        assert_eq!(pick_action(&row, ActionWant::Toggle), None);
        // A dot alone makes no command, and an empty name is none.
        for name in ["Open...", "Go. Now", ".hidden", "press", ""] {
            assert_eq!(pick_action(&names(&[name]), ActionWant::Default), Some(0));
        }
    }

    /// A GTK 4 window that takes no input for a while says that it has its
    /// four commands and tells the name of none.
    #[test]
    fn an_action_whose_name_is_not_told_is_never_run() {
        let told = |v: &[Option<&str>]| -> Vec<Option<String>> {
            v.iter().map(|name| name.map(str::to_string)).collect()
        };
        for want in [
            ActionWant::Default,
            ActionWant::Toggle,
            ActionWant::Close,
            ActionWant::OpenMenu,
        ] {
            assert_eq!(pick_told(&told(&[None; 4]), want), None, "{want:?}");
        }
        let one = told(&[None, Some("window.close"), Some("click"), None]);
        assert_eq!(pick_told(&one, ActionWant::Default), Some(2));
        assert_eq!(pick_told(&told(&[Some("")]), ActionWant::Default), Some(0));
    }

    #[test]
    fn an_element_offers_only_what_it_has_an_action_for() {
        let node = |f: &Facts, actions: Option<&[&str]>| {
            let extra = Extra {
                actions: actions.map(|a| a.iter().map(|s| s.to_string()).collect()),
                ..Default::default()
            };
            raw_node(":1.5", "/a/1", "", f, &extra, 1, (0, 0), None)
        };
        let all = Ifaces(Ifaces::ACTION);
        let label = facts(ROLE_LABEL, LIVE, all, false);
        assert!(!node(&label, Some(&["clipboard.copy"])).can_invoke);
        assert!(!node(&label, Some(&[])).can_invoke);
        assert!(node(&label, Some(&["click"])).can_invoke);
        // Where nobody asked, the interface is the answer.
        assert!(node(&label, None).can_invoke);

        let check = facts(ROLE_CHECK_BOX, LIVE, all, false);
        assert!(!node(&check, Some(&[])).can_toggle);
        assert!(node(&check, Some(&["click"])).can_toggle);
        let row = facts(ROLE_LIST_ITEM, LIVE | STATE_EXPANDABLE, all, false);
        for command in ["listitem.expand", "listitem.collapse"] {
            let row = node(&row, Some(&[command]));
            assert!(row.can_expand && !row.can_invoke);
        }
        assert!(!node(&row, Some(&["listitem.scroll-to"])).can_expand);
        // A radio button is pressed, a row of a list is selected by the list.
        let radio = facts(ROLE_RADIO_BUTTON, LIVE, all, false);
        assert!(!node(&radio, Some(&[])).can_select);
        assert!(node(&radio, Some(&["click"])).can_select);
        let item = facts(ROLE_LIST_ITEM, LIVE | STATE_SELECTABLE, all, true);
        assert!(node(&item, Some(&[])).can_select);
    }

    #[test]
    fn what_shows_at_a_place_nobody_tells_is_not_off_screen() {
        let extra = Extra {
            unplaced: true,
            ..Default::default()
        };
        let item = |states| {
            let f = facts(ROLE_MENU_ITEM, states, Ifaces(0), false);
            let frame = Some(Rect::new(0, 0, 9, 9));
            raw_node(":1.5", "/a/1", "", &f, &extra, 1, (0, 0), frame)
        };
        assert!(!item(LIVE).offscreen && item(LIVE).rect.is_empty());
        assert!(item(LIVE & !STATE_SHOWING).offscreen);
    }

    #[test]
    fn a_scroll_bar_moves_three_steps_a_notch_and_stays_in_range() {
        assert_eq!(scrolled_value(0.0, 0.0, 100.0, 1.0, 2), 6.0);
        assert_eq!(scrolled_value(50.0, 0.0, 100.0, 0.0, 1), 65.0);
        assert_eq!(scrolled_value(99.0, 0.0, 100.0, 1.0, 5), 100.0);
        assert_eq!(scrolled_value(1.0, 0.0, 100.0, 1.0, -5), 0.0);
    }

    #[test]
    fn a_cell_of_a_gtk_3_list_offers_only_what_it_does() {
        let cell = |more: u64, ifaces: u8| {
            let states = LIVE | STATE_SELECTABLE | more;
            let ifaces = Ifaces(Ifaces::ACTION | Ifaces::COMPONENT | ifaces);
            facts_of_a_cell(facts(ROLE_TABLE_CELL, states, ifaces, true), ifaces)
        };
        let does = |f: Facts| {
            [
                f.can_invoke,
                f.can_expand,
                f.can_toggle,
                f.can_select,
                f.can_set,
            ]
        };
        let nothing = [false; 5];
        assert_eq!(
            does(cell(0, Ifaces::TEXT)),
            [true, false, false, false, false]
        );
        assert_eq!(
            does(cell(STATE_EXPANDABLE, Ifaces::TEXT)),
            [true, true, false, false, false]
        );
        // One with a check mark or a picture has no text. The toggle of the
        // first does not change the mark.
        assert_eq!(does(cell(0, 0)), nothing);
        assert_eq!(does(cell(STATE_CHECKABLE | STATE_EXPANDABLE, 0)), nothing);
        let entry = Ifaces::TEXT | Ifaces::EDITABLE_TEXT;
        assert!(!cell(STATE_EDITABLE | STATE_CHECKABLE, entry).can_set);
        assert!(!cell(STATE_EDITABLE | STATE_CHECKABLE, entry).can_toggle);
        // What it is and shows stays.
        assert_eq!(cell(STATE_SELECTED, Ifaces::TEXT).selected, Some(true));
        assert!(!cell(0, Ifaces::TEXT).selected_by_parent);
    }

    #[test]
    fn a_cell_is_pressed_by_what_activates_it() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let cell = names(&["expand or contract", "edit", "activate"]);
        assert_eq!(pick_action(&cell, ActionWant::Default), Some(2));
        assert_eq!(pick_action(&cell, ActionWant::Open), Some(0));
        assert_eq!(pick_action(&cell, ActionWant::Close), Some(0));
        // Never by another one that comes first.
        let other = names(&["expand or contract", "edit"]);
        assert_eq!(pick_action(&other, ActionWant::Default), None);
    }

    #[test]
    fn only_gtk_3_is_asked_for_the_cells_that_show() {
        for (toolkit, version, is) in [
            ("gtk", "3.24.41", true),
            ("GTK", "3.0", true),
            ("GTK", "4.14.5", false),
            ("gtk", "2.24.33", false),
            ("VCL", "3.24.41", false),
            ("Qt", "3.3", false),
            ("gtk", "", false),
            ("", "", false),
        ] {
            assert_eq!(made_with_gtk3(toolkit, version), is, "{toolkit} {version}");
        }
        assert!(has_cells(ROLE_TABLE) && has_cells(ROLE_TREE_TABLE));
        assert!(!has_cells(ROLE_LIST) && !has_cells(ROLE_TREE));
    }
}
