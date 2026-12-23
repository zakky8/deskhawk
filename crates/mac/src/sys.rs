//! The line between the engine and the operating system.
//!
//! The engine (`engine.rs`, `actions.rs`, `look.rs`, `find.rs`) holds the
//! behaviour the Windows backend has: refs, the debounce, the settle, the
//! effect verdicts. It is plain Rust written against [`Sys`], so it is
//! tested on any system with a pretend desktop. `mac/` implements [`Sys`]
//! with the macOS APIs.

use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

use deskhawk_core::{Program, Rect, Result, WindowInfo};
use deskhawk_scene::paste::Clipboard;
use deskhawk_scene::scene::RawNode;

use crate::guard::{Guard, Watch};
use crate::keycodes::MacKey;
use crate::open::OpenTarget;
use crate::plan::InputEvent;

/// A live element behind a ref. Only the `Sys` that made it looks inside.
pub(crate) type Handle = Arc<dyn Any + Send + Sync>;

/// One read of one window.
pub(crate) struct ReadOut {
    /// Every element in document order. Index 0 is the window itself.
    pub nodes: Vec<RawNode>,
    /// The live element behind each node.
    pub handles: Vec<Handle>,
    /// The read stopped at the element cap or at its deadline.
    pub truncated: bool,
    /// How long the read took, in milliseconds.
    pub ms: f64,
}

/// An accessibility action on one element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PatternOp {
    /// Press (or pick, for a menu item).
    Invoke,
    /// Write the value: text for a text field, a number for a slider.
    Set(String),
    /// Flip a check box or a switch, or bring it to the given state.
    Toggle(Option<bool>),
    /// Select a row, a tab or a radio button.
    Select,
    /// Open or close a disclosure, an outline row or a pop-up.
    Expand(bool),
}

/// What the person has allowed this process to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Permissions {
    /// Privacy & Security > Accessibility: read and drive other apps.
    pub accessibility: bool,
    /// Privacy & Security > Screen Recording: capture pixels.
    pub screen_recording: bool,
    /// Privacy & Security > Input Monitoring: see the person's own input.
    pub input_monitoring: bool,
}

/// Captured pixels: 3 bytes per pixel, top row first.
pub(crate) struct Shot {
    pub rgb: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The screen rectangle the pixels show. It can be smaller than the one
    /// asked for (the part on one display).
    pub rect: Rect,
}

/// What the event thread tells the engine.
pub(crate) trait EventSink: Send + Sync {
    /// Something inside a window of this process may have changed.
    fn app_changed(&self, pid: u32);
    /// A window may have opened, closed, moved or taken focus.
    fn windows_changed(&self);
}

/// The operating system as the engine needs it. Every method may be called
/// from any thread and returns within the read deadline.
pub(crate) trait Sys: Send + Sync {
    fn permissions(&self) -> Permissions;

    /// Visible windows front to back, then minimized ones.
    fn windows(&self) -> Result<Vec<WindowInfo>>;

    /// Read the whole accessibility tree of a window.
    fn read_window(&self, info: &WindowInfo, deadline: Duration) -> Result<ReadOut>;

    /// Run an accessibility action. `Ok(true)` means the app had not
    /// answered when the call gave up (a menu or a dialog may be open).
    /// `Refused` means the element does not offer the action.
    fn pattern(&self, handle: &Handle, op: &PatternOp) -> Result<bool>;

    /// Ask the element to scroll itself into view. Best effort.
    fn scroll_into_view(&self, handle: &Handle);

    /// Is something that is not part of this element's own window at this
    /// screen point: another window of its app, a palette, a menu? `None`
    /// when the system cannot say.
    fn covered(&self, handle: &Handle, x: i32, y: i32) -> Option<bool>;

    /// Does the app say this window takes its key presses? `Some(false)`
    /// only when the app names another ordinary window. `None` when it
    /// cannot say: a sheet or a dialog holds the keys, or the app does not
    /// answer.
    fn key_window(&self, info: &WindowInfo) -> Option<bool>;

    /// Where the element is right now, as the app says. `StaleRef` when the
    /// element is gone, `Timeout` when the app did not answer in time.
    fn current_rect(&self, handle: &Handle) -> Result<Rect>;

    /// Give the element the keyboard focus.
    fn set_focus(&self, handle: &Handle) -> Result<()>;

    /// Does the element with the keyboard focus hide its text? `None` when
    /// that cannot be told.
    fn focused_is_password(&self) -> Option<bool>;

    /// Restore a window if it is minimized and bring it and its app to the front.
    fn bring_to_front(&self, info: &WindowInfo) -> Result<()>;

    /// Post real input, tagged as the engine's own.
    fn send(&self, events: &[InputEvent]) -> Result<()>;

    /// Is this key down now, whoever pressed it?
    fn key_down(&self, key: MacKey) -> bool;

    /// Is a mouse button down now, whoever pressed it?
    fn button_down(&self) -> bool;

    /// Open an app, a file or an address through the workspace.
    fn open(&self, target: &OpenTarget) -> Result<()>;

    /// The rectangle of every display; the main display is first.
    fn screens(&self) -> Vec<Rect>;

    /// Capture a screen rectangle, or as much of it as one capture can hold.
    fn capture(&self, rect: Rect) -> Result<Shot>;

    /// Capture one window alone, from its own content: no pixel of another
    /// window is in it, even of one lying over it. `window` is the id of a
    /// [`WindowInfo`], which is the window's `CGWindowID`. The `rect` of the
    /// shot is the window's frame in screen points.
    fn capture_window(&self, window: u64) -> Result<Shot>;

    /// Start telling `sink` about changes. Returns whether notifications
    /// will arrive (false: the engine relies on its own polling).
    fn start_events(&self, sink: Arc<dyn EventSink>) -> bool;

    /// Start feeding the guard with the input the system sees. Returns
    /// `Watch::On`, or `Watch::Missing` with what the person has to turn on.
    fn start_guard(&self, guard: Arc<Guard>) -> Watch;

    /// The processes whose windows are tracked, for element notifications.
    fn watch_apps(&self, pids: &[u32]);

    /// Stop every thread this `Sys` started.
    fn shutdown(&self);

    /// The element with the keyboard focus, when its app says which it is.
    fn focused(&self) -> Option<Handle>;

    /// Is the keyboard focus in this element now, or in a part of it, as in
    /// the text of a combo box? No when the app does not say.
    fn holds_focus(&self, handle: &Handle) -> bool;

    /// All text of a field, asked from its app. `None` when it cannot be
    /// read, and for a field that hides its text or may do so.
    fn field_text(&self, handle: &Handle) -> Option<String>;

    /// Does the app answer now? One that is busy does not.
    fn answers(&self, pid: u32) -> bool;

    /// The clipboard, to lend to a paste.
    fn clipboard(&self) -> &dyn Clipboard;

    /// As in [`deskhawk_core::Desktop`].
    fn clipboard_mark(&self) -> Result<u64>;

    /// As in [`deskhawk_core::Desktop`].
    fn clipboard_text(&self, mark: u64) -> Result<String>;

    /// The installed apps, in any order. The id of each is the path of its
    /// bundle.
    fn programs(&self) -> Result<Vec<Program>>;
}
