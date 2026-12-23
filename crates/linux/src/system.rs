//! What the engine needs from the operating system, as one trait.
//!
//! The engine, the actions and the tests are written against [`System`] and
//! never name D-Bus or X11. On Linux `os::LinuxSystem` implements it; the
//! unit tests use a scripted one, which is how the engine's logic is tested
//! on a machine with no Linux desktop.

use std::time::Duration;

use deskhawk_core::{Bounds, MouseButton, Program, Rect, Result, WindowInfo};
use deskhawk_scene::held::{Cut, Point, Way};
use deskhawk_scene::paste::Clipboard;
use deskhawk_scene::scene::RawNode;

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

    /// Click with the modifiers in `with` down, where the person does not
    /// hold them already.
    fn click(&self, at: Point, button: MouseButton, count: u8, with: &[Key]) -> Result<()>;
    /// Rest the pointer on a point; it comes from the one beside it.
    fn hover(&self, at: Point, beside: Point) -> Result<()>;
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
    fn scroll(&self, x: i32, y: i32, dx: i32, dy: i32) -> Result<()>;
    fn type_text(&self, text: &str) -> Result<()>;
    fn press(&self, keys: &[Key]) -> Result<()>;

    /// The rectangle of the whole screen.
    fn screen(&self) -> Result<Rect>;
    /// Copy a screen rectangle into RGB bytes (3 per pixel, top row first).
    fn capture(&self, rect: Rect) -> Result<Vec<u8>>;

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
