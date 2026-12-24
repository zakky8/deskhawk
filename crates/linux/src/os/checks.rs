//! Compile-time checks: the role and state numbers in `roles` are the ones
//! the `atspi` crate uses. `roles` keeps its own constants so the mapping
//! and its tests build on every system; this file is where a wrong number
//! there would stop the Linux build.
//!
//! `ROLE_SWITCH` (130) is newer than `atspi` 0.30's list and has no
//! counterpart to check against.

use atspi::{Role, State};

use crate::roles::*;

macro_rules! same_roles {
    ($($ours:ident = $theirs:ident),* $(,)?) => {
        $(const _: () = assert!(Role::$theirs as u32 == $ours);)*
    };
}

macro_rules! same_states {
    ($($ours:ident = $theirs:ident),* $(,)?) => {
        $(const _: () = assert!(State::$theirs as u64 == $ours);)*
    };
}

same_roles! {
    ROLE_ALERT = Alert,
    ROLE_CHECK_BOX = CheckBox,
    ROLE_CHECK_MENU_ITEM = CheckMenuItem,
    ROLE_COLOR_CHOOSER = ColorChooser,
    ROLE_COLUMN_HEADER = ColumnHeader,
    ROLE_COMBO_BOX = ComboBox,
    ROLE_DATE_EDITOR = DateEditor,
    ROLE_DIAL = Dial,
    ROLE_DIALOG = Dialog,
    ROLE_FILE_CHOOSER = FileChooser,
    ROLE_FILLER = Filler,
    ROLE_FONT_CHOOSER = FontChooser,
    ROLE_FRAME = Frame,
    ROLE_ICON = Icon,
    ROLE_IMAGE = Image,
    ROLE_LABEL = Label,
    ROLE_LIST = List,
    ROLE_LIST_ITEM = ListItem,
    ROLE_MENU = Menu,
    ROLE_MENU_BAR = MenuBar,
    ROLE_MENU_ITEM = MenuItem,
    ROLE_PAGE_TAB = PageTab,
    ROLE_PAGE_TAB_LIST = PageTabList,
    ROLE_PANEL = Panel,
    ROLE_PASSWORD_TEXT = PasswordText,
    ROLE_POPUP_MENU = PopupMenu,
    ROLE_PROGRESS_BAR = ProgressBar,
    ROLE_BUTTON = Button,
    ROLE_RADIO_BUTTON = RadioButton,
    ROLE_RADIO_MENU_ITEM = RadioMenuItem,
    ROLE_ROW_HEADER = RowHeader,
    ROLE_SCROLL_BAR = ScrollBar,
    ROLE_SCROLL_PANE = ScrollPane,
    ROLE_SEPARATOR = Separator,
    ROLE_SLIDER = Slider,
    ROLE_SPIN_BUTTON = SpinButton,
    ROLE_SPLIT_PANE = SplitPane,
    ROLE_STATUS_BAR = StatusBar,
    ROLE_TABLE = Table,
    ROLE_TABLE_CELL = TableCell,
    ROLE_TABLE_COLUMN_HEADER = TableColumnHeader,
    ROLE_TABLE_ROW_HEADER = TableRowHeader,
    ROLE_TERMINAL = Terminal,
    ROLE_TEXT = Text,
    ROLE_TOGGLE_BUTTON = ToggleButton,
    ROLE_TOOL_BAR = ToolBar,
    ROLE_TOOL_TIP = ToolTip,
    ROLE_TREE = Tree,
    ROLE_TREE_TABLE = TreeTable,
    ROLE_VIEWPORT = Viewport,
    ROLE_WINDOW = Window,
    ROLE_HEADER = Header,
    ROLE_FOOTER = Footer,
    ROLE_PARAGRAPH = Paragraph,
    ROLE_APPLICATION = Application,
    ROLE_AUTOCOMPLETE = Autocomplete,
    ROLE_EDITBAR = Editbar,
    ROLE_ENTRY = Entry,
    ROLE_CAPTION = Caption,
    ROLE_DOCUMENT_FRAME = DocumentFrame,
    ROLE_HEADING = Heading,
    ROLE_PAGE = Page,
    ROLE_SECTION = Section,
    ROLE_FORM = Form,
    ROLE_LINK = Link,
    ROLE_TABLE_ROW = TableRow,
    ROLE_TREE_ITEM = TreeItem,
    ROLE_DOCUMENT_SPREADSHEET = DocumentSpreadsheet,
    ROLE_DOCUMENT_PRESENTATION = DocumentPresentation,
    ROLE_DOCUMENT_TEXT = DocumentText,
    ROLE_DOCUMENT_WEB = DocumentWeb,
    ROLE_DOCUMENT_EMAIL = DocumentEmail,
    ROLE_COMMENT = Comment,
    ROLE_LIST_BOX = ListBox,
    ROLE_GROUPING = Grouping,
    ROLE_IMAGE_MAP = ImageMap,
    ROLE_NOTIFICATION = Notification,
    ROLE_INFO_BAR = InfoBar,
    ROLE_LEVEL_BAR = LevelBar,
    ROLE_TITLE_BAR = TitleBar,
    ROLE_BLOCK_QUOTE = BlockQuote,
    ROLE_DEFINITION = Definition,
    ROLE_ARTICLE = Article,
    ROLE_LANDMARK = Landmark,
    ROLE_STATIC = Static,
    ROLE_SUBSCRIPT = Subscript,
    ROLE_SUPERSCRIPT = Superscript,
    ROLE_DESCRIPTION_LIST = DescriptionList,
    ROLE_DESCRIPTION_TERM = DescriptionTerm,
    ROLE_DESCRIPTION_VALUE = DescriptionValue,
    ROLE_FOOTNOTE = Footnote,
    ROLE_PUSH_BUTTON_MENU = PushButtonMenu,
}

same_states! {
    STATE_ACTIVE = Active,
    STATE_CHECKED = Checked,
    STATE_EDITABLE = Editable,
    STATE_ENABLED = Enabled,
    STATE_EXPANDABLE = Expandable,
    STATE_EXPANDED = Expanded,
    STATE_FOCUSED = Focused,
    STATE_HORIZONTAL = Horizontal,
    STATE_ICONIFIED = Iconified,
    STATE_PRESSED = Pressed,
    STATE_SELECTABLE = Selectable,
    STATE_SELECTED = Selected,
    STATE_SENSITIVE = Sensitive,
    STATE_SHOWING = Showing,
    STATE_VISIBLE = Visible,
    STATE_MANAGES_DESCENDANTS = ManagesDescendants,
    STATE_INDETERMINATE = Indeterminate,
    STATE_IS_DEFAULT = IsDefault,
    STATE_CHECKABLE = Checkable,
    STATE_HAS_POPUP = HasPopup,
    STATE_READ_ONLY = ReadOnly,
}
