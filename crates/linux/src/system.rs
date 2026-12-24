//! What the engine needs from the operating system, as one trait.
//!
//! The engine, the actions and the tests are written against [`System`] and
//! never name D-Bus or X11. On Linux `os::LinuxSystem` implements it; the
//! unit tests use a scripted one, which is how the engine's logic is tested
//! on a machine with no Linux desktop.

use std::time::Duration;

use deskhawk_core::place::{Arrange, Display, Place};
use deskhawk_core::{Bounds, Error, MouseButton, Program, Rect, Result, WindowInfo};
use deskhawk_scene::held::{Cut, Point, Way};
use deskhawk_scene::paste::Clipboard;
use deskhawk_scene::scene::RawNode;

use crate::session::SessionKind;
use crate::tree::Unread;
use crate::under::Under;
use crate::Key;

/// How many parents of the element with the focus are looked at.
const FOCUS_PARENTS: usize = 8;

/// One accessible object: the D-Bus name of its app and its object path.
/// Plain data, so a model can hold thousands of them and drop them freely.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Handle {
    pub bus: String,
    pub path: String,
}

impl Handle {
    pub fn new(bus: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            bus: bus.into(),
            path: path.into(),
        }
    }
}

/// What one read of one window returns: nodes in document order and, beside
/// each, the object it came from so it can be acted on later.
#[derive(Debug, Default)]
pub struct ReadOut {
    pub nodes: Vec<RawNode>,
    pub handles: Vec<Handle>,
    pub truncated: bool,
    /// The lists whose rows are left out, all or some of them, by their place
    /// in `nodes`.
    pub unread: Vec<(usize, Unread)>,
    /// The button that Enter presses is in the window and is disabled.
    pub default_off: bool,
    /// How long the read took, in milliseconds.
    pub ms: f64,
}

/// An action on one element that goes through the accessibility interface.
#[derive(Clone, Debug, PartialEq)]
pub enum ElementOp {
    Invoke,
    Set(String),
    Toggle(Option<bool>),
    Select,
    Expand(bool),
    Scroll(i32, i32),
    /// Give the element keyboard focus.
    Focus,
    /// Ask the app to scroll the element into view. Failing is fine.
    IntoView,
}

/// What a menu step asks of one menu item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOp {
    /// Open the menu the item has.
    Open,
    /// Close that menu again.
    Close,
    Press,
}

/// Why real input did not go out to its end.
#[derive(Debug)]
pub struct Unsent {
    pub why: Error,
    /// Some of it was out by then, and `why` says how much. Such a step is
    /// not refused, it failed on the way.
    pub partly: bool,
}

impl From<Error> for Unsent {
    /// Nothing went out.
    fn from(why: Error) -> Unsent {
        Unsent { why, partly: false }
    }
}

/// What comes of sending real input.
pub type Sent = std::result::Result<(), Unsent>;

/// What this system can do in this session. A capability the system does
/// not allow is left out of `Status::capabilities`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// Accessibility events arrive and mark windows dirty.
    pub events: bool,
    /// The person's own mouse and keyboard input is seen.
    pub guard: bool,
    /// The stop key is in force.
    pub stop_key: bool,
    /// Real mouse and keyboard input can be sent.
    pub input: bool,
    /// The screen can be captured.
    pub look: bool,
}

/// A window event that names a window the engine already knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    Activated,
    Minimized,
    Restored,
    Closed,
}

pub trait System: Send + Sync {
    fn caps(&self) -> Caps;

    /// Every window, asked from the system now. Front to back where the
    /// system tells the order; otherwise the focused window first.
    fn list_windows(&self) -> Result<Vec<WindowInfo>>;

    /// Read a whole window. Every call to the app has a deadline and the
    /// whole read ends with `Timeout` once `deadline` has passed.
    fn read_window(&self, id: u64, deadline: Duration) -> Result<ReadOut>;

    /// Run one accessibility action. Blocks until the app answered or the
    /// per-call deadline passed.
    fn element_op(&self, handle: &Handle, op: &ElementOp) -> Result<()>;

    /// The element's rectangle right now, in the same coordinates as a read
    /// of `window` gives.
    fn element_rect(&self, window: u64, handle: &Handle) -> Result<Rect>;

    /// Would a click at this point, on the window that is there, go to this
    /// element? An error says why not. An app that knows where its controls
    /// are on the screen is asked only for a cell of a GTK 3 list, whose rows
    /// can have moved since they were read.
    fn reaches(&self, window: u64, handle: &Handle, x: i32, y: i32) -> Result<()>;

    /// Does the element with keyboard focus hide its text? `None` when that
    /// cannot be told; callers then treat it as hidden.
    fn focus_is_password(&self) -> Option<bool>;

    /// Restore the window if it is minimized and bring it to the front.
    fn activate(&self, id: u64) -> Result<()>;

    /// One sentence for a step that needs real input when `caps().input`
    /// is false: why there is none here.
    fn why_no_input(&self) -> String {
        "real mouse and keyboard input is not available in this session".to_string()
    }

    /// What a click at this point would go to. `list` is what the last
    /// `list_windows` gave.
    fn under(&self, x: i32, y: i32, list: &[WindowInfo]) -> Result<Under>;

    /// Click with the modifiers in `with` down, where the person does not
    /// hold them already.
    fn click(&self, at: Point, button: MouseButton, count: u8, with: &[Key]) -> Sent;
    /// Rest the pointer on a point; it comes from the one beside it.
    fn hover(&self, at: Point, beside: Point) -> Sent;
    /// Is a mouse button down now, whoever pressed it?
    fn button_down(&self) -> Result<bool>;
    /// `deskhawk_scene::held::drag` with this system's mouse.
    fn drag(
        &self,
        way: &Way,
        button: MouseButton,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
        begins: &dyn Fn() -> Result<()>,
        lands: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Cut>;
    /// `deskhawk_scene::held::hold` with this system's keyboard.
    fn hold(
        &self,
        keys: &[Key],
        time: Duration,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
        begins: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Cut>;
    fn scroll(&self, x: i32, y: i32, dx: i32, dy: i32) -> Sent;
    fn type_text(&self, text: &str) -> Sent;
    fn press(&self, keys: &[Key]) -> Sent;

    /// The rectangle of the whole screen.
    fn screen(&self) -> Result<Rect>;
    /// Copy a screen rectangle into RGB bytes (3 per pixel, top row first).
    fn capture(&self, rect: Rect) -> Result<Vec<u8>>;

    /// The kind of session in which windows cannot be placed, monitors not
    /// be listed and menus not be opened. `None` where all of it can be done.
    fn no_desk(&self) -> Option<SessionKind>;

    /// The monitors there are now.
    fn displays(&self) -> Result<Vec<Display>>;

    /// Can the place the list gives for this window be that of another one?
    /// It is when one like it could not be told apart, and when nobody tells
    /// where the window is.
    fn place_is_a_guess(&self, id: u64) -> bool;

    /// Where a window is now and how it is shown.
    fn place(&self, id: u64) -> Result<Place>;

    /// Ask for a window to be moved, resized, maximized, minimized or
    /// restored. What comes of it is for `place` to tell.
    fn arrange(&self, id: u64, to: &Arrange) -> Result<()>;

    /// Is the window on a desktop, or workspace, that is not shown now?
    fn on_other_desktop(&self, id: u64) -> bool;

    /// The window in front by the window manager's own number, whether it is
    /// listed or not. 0 where nobody tells.
    fn in_front(&self) -> u32;

    /// Did the app of this window stop answering a moment ago? Its windows
    /// are listed as they were then, so one it opened since is missing.
    fn is_silent(&self, id: u64) -> bool;

    /// Does this item open a menu of its own, by what the app says it is?
    /// Asked for an item with no menu below it in the tree.
    fn opens_menu(&self, item: &Handle) -> Result<bool>;

    /// The keyboard shortcuts an app names for a menu item, as it spells
    /// them. Empty when it has none to tell; an `Err` means that it is not
    /// known whether it has one.
    fn shortcuts(&self, item: &Handle) -> Result<String>;

    /// Run one of the item's own actions. `now` is asked when all is ready,
    /// right before the request goes to the app: when it fails, that error
    /// is returned and nothing was asked of the app.
    fn menu_op(&self, item: &Handle, op: MenuOp, now: &dyn Fn() -> Result<()>) -> Result<()>;

    /// Would the app of this item hear nothing until all is done that the
    /// item is for, when it is pressed through its action? Such an item is
    /// chosen in its menu and pressed with a key.
    fn pressed_by_key(&self, item: &Handle) -> Result<bool>;

    /// Choose an item of an open menu, as the arrow keys do. `Ok` once the
    /// app says that the item shows and is the chosen one. `now` is asked
    /// right before the app is asked for that, as for `menu_op`.
    fn choose(&self, item: &Handle, now: &dyn Fn() -> Result<()>) -> Result<()>;

    /// Does this item of a menu show now? One short question to its app, for
    /// the last look before a key goes to the menu.
    fn shows(&self, item: &Handle) -> Result<bool>;

    /// Press a key for the menu that is open. `now` is asked right before
    /// the key goes down, as for `menu_op`.
    fn menu_key(&self, keys: &[Key], now: &dyn Fn() -> Result<()>) -> Result<()>;

    /// Is this menu item checked, or the one of its group that counts? It
    /// was called `name`, and what is called something else now is another
    /// item: that is an error.
    fn is_checked(&self, item: &Handle, name: &str) -> Result<bool>;

    /// Open an app, a file or a URL with the desktop's opener.
    fn open(&self, target: &str) -> Result<()>;

    /// The engine started or stopped following a window.
    fn track(&self, _id: u64) {}
    fn untrack(&self, _id: u64) {}

    /// End the system's threads. Called once.
    fn shutdown(&self) {}

    /// The element that took the keyboard focus last, when it is one of this
    /// window's app and says that it still has the focus.
    fn focused(&self, window: u64) -> Option<Handle>;

    /// Does this element say that it has the keyboard focus now?
    fn has_focus(&self, handle: &Handle) -> bool;

    /// The element that this one is a part of.
    fn parent(&self, handle: &Handle) -> Option<Handle>;

    /// Is the keyboard focus in this element of `window` now, or in a part of
    /// it, as in the entry of a combo box? No when the app does not say.
    fn holds_focus(&self, window: u64, handle: &Handle) -> bool {
        if self.has_focus(handle) {
            return true;
        }
        let mut at = self.focused(window);
        for _ in 0..FOCUS_PARENTS {
            at = at.and_then(|at| self.parent(&at));
            if at.as_ref() == Some(handle) {
                return true;
            }
        }
        false
    }

    /// Does this element hide its text, as a password field does? `None`
    /// when that cannot be told.
    fn hides_text(&self, handle: &Handle) -> Option<bool>;

    /// All text of a field, asked from its app. `None` when it cannot be
    /// read, and for a field that hides its text or may do so.
    fn field_text(&self, handle: &Handle) -> Option<String>;

    /// Does the app of this element answer? One that is busy does not.
    fn answers(&self, handle: &Handle) -> bool;

    /// The clipboard, to lend to a paste.
    fn clipboard(&self) -> &dyn Clipboard;

    /// As in [`deskhawk_core::Desktop`].
    fn clipboard_mark(&self) -> Result<u64>;

    /// As in [`deskhawk_core::Desktop`].
    fn clipboard_text(&self, mark: u64) -> Result<String>;

    /// The installed programs, in any order. The id of each is that of its
    /// desktop entry.
    fn programs(&self) -> Result<Vec<Program>>;

    /// Start an installed program. Finding it again takes a while, so
    /// `ready` is asked right before the start.
    fn open_program(&self, program: &Program, ready: &dyn Fn() -> Result<()>) -> Result<()>;

    /// As in [`deskhawk_core::Desktop`].
    fn keeps_clipboard(&self) -> bool;
}
