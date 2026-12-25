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

use crate::axnames::S_STANDARD_WINDOW;
use crate::desk::KeptFree;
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
    /// The app did not say in time what is in one of the elements, or
    /// something about it.
    pub late: bool,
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

/// A change of one window as a whole, in screen points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Put {
    /// Its top left corner goes here. Its size stays.
    At(i32, i32),
    /// It gets this size. Its corner stays.
    Size(i32, i32),
    /// It gets this place and this size.
    Over(Rect),
    /// Into the Dock, or back out of it.
    Minimized(bool),
}

/// What a menu step asks of an item, through the item's own actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuOp {
    /// Open the menu of the item.
    Open,
    /// Run its command.
    Press,
    /// Close the menu that the item opened.
    Close,
}

/// One item of a menu bar or of a menu.
pub(crate) struct MenuNode {
    pub node: RawNode,
    pub handle: Handle,
    /// Does it open a menu of its own?
    pub opens: bool,
    /// The chord shown beside it, such as "cmd+q", or nothing. `None` when
    /// the app did not say in time.
    pub shortcut: Option<String>,
}

/// What an app says of where its key presses go, seen from one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keys {
    /// To this window.
    Here,
    /// To another ordinary window of the app.
    Elsewhere,
    /// To a sheet, a dialog, a panel or an alert, which can belong to this
    /// window or not. Also to another window of which the app did not say
    /// what it is.
    Other,
    /// The app did not answer, or what it names cannot be compared with this
    /// window: then nobody knows.
    Unsure,
    /// The app names no window at all.
    Untold,
}

impl Keys {
    /// From the window that the app names: `is_this` tells whether it is the
    /// one asked about, where that can be told.
    pub fn to_named(is_this: Option<bool>, subrole: impl FnOnce() -> Option<String>) -> Keys {
        match is_this {
            Some(true) => Keys::Here,
            Some(false) if subrole().as_deref() == Some(S_STANDARD_WINDOW) => Keys::Elsewhere,
            Some(false) => Keys::Other,
            None => Keys::Unsure,
        }
    }
}

/// What the person has allowed this process to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Permissions {
    /// Accessibility access: read and drive other apps. The entry of System
    /// Settings has had three names, see `permission`.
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

/// The live elements of the windows that steps hold on to, once for each
/// step: two can hold the same window at a time.
#[derive(Default)]
pub(crate) struct HeldWindows(Vec<(u64, Handle)>);

impl HeldWindows {
    /// One more step holds the window, or with `None` one less.
    pub fn set(&mut self, window: u64, element: Option<Handle>) {
        if let Some(element) = element {
            self.0.push((window, element));
        } else if let Some(at) = self.0.iter().position(|(id, _)| *id == window) {
            self.0.remove(at);
        }
    }

    pub fn get(&self, window: u64) -> Option<Handle> {
        let mut newest = self.0.iter().rev();
        let held = newest.find(|(id, _)| *id == window);
        held.map(|(_, element)| Arc::clone(element))
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The operating system as the engine needs it. Every method may be called
/// from any thread and returns within the read deadline.
pub(crate) trait Sys: Send + Sync {
    fn permissions(&self) -> Permissions;

    /// Visible windows front to back, then minimized ones.
    fn windows(&self) -> Result<Vec<WindowInfo>>;

    /// The same for what became of the windows of this app. `None` also
    /// when the app did not answer for them: without its word a title is
    /// empty, and a window in the Dock can be missing.
    fn windows_told_by(&self, pid: u32) -> Option<Vec<WindowInfo>>;

    /// Is there still such a window, though it is in no list: on another
    /// Space, or with its app hidden? `false` once it has closed.
    fn still_there(&self, window: u64) -> bool;

    /// Until this is called with `None`, the listed window with this id is
    /// this live element, whatever else is like it. For a step that made
    /// sure which one it is, and changes what it could be told by. When two
    /// steps hold it, it stays held until both have let go (see [`HeldWindows`]).
    fn hold_window(&self, window: u64, element: Option<Handle>);

    /// Read the whole accessibility tree of a window.
    fn read_window(&self, info: &WindowInfo, deadline: Duration) -> Result<ReadOut>;

    /// The app that runs under this process id now, for
    /// [`same_app`](Sys::same_app). `None` when the system knows no such app.
    fn running_app(&self, pid: u32) -> Option<Handle>;

    /// Are these two the same running app? An app that was started again is
    /// another one, also under the same process id.
    fn same_app(&self, one: &Handle, other: &Handle) -> bool;

    /// Is the switch for the app's full accessibility tree on? `None` when it
    /// has no such switch or does not let it be set, an error when it did not
    /// answer in time.
    fn full_tree(&self, pid: u32) -> Result<Option<bool>>;

    /// Turn that switch. `Ok(true)` means the app had not answered when the
    /// call gave up, and may still do it.
    fn set_full_tree(&self, pid: u32, on: bool) -> Result<bool>;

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

    /// Does the app say this window takes its key presses?
    fn key_window(&self, info: &WindowInfo) -> Keys;

    /// Does the app say that a sheet of this window takes its key presses, or
    /// a sheet of such a sheet? `None` when it did not say in time.
    fn keys_to_a_sheet(&self, info: &WindowInfo) -> Option<bool>;

    /// Where the element is right now, as the app says. `StaleRef` when the
    /// element is gone, `Timeout` when the app did not answer in time.
    fn current_rect(&self, handle: &Handle) -> Result<Rect>;

    /// Give the element the keyboard focus.
    fn set_focus(&self, handle: &Handle) -> Result<()>;

    /// Does the element with the keyboard focus hide its text? `None` when
    /// that cannot be told.
    fn focused_is_password(&self) -> Option<bool>;

    /// Restore a window if it is minimized and bring it and its app to the
    /// front. `now` is asked before each request goes out.
    fn bring_to_front(&self, info: &WindowInfo, now: &dyn Fn() -> Result<()>) -> Result<()>;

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

    /// Every display: its rectangle, how many pixels a point has on it, and
    /// whether it is the main one.
    fn displays(&self) -> Vec<(Rect, f64, bool)>;

    /// The live element of a window out of this list. It stays the window's
    /// own when the window moves, which a rectangle does not. `Refused` when
    /// the app has two windows that this could be.
    fn window_handle(&self, info: &WindowInfo, list: &[WindowInfo]) -> Result<Handle>;

    /// Where the app says its window is, and whether it is in the Dock.
    fn window_place(&self, window: &Handle) -> Result<(Rect, bool)>;

    /// Ask the app of a window for a change. `now` is asked before each
    /// request goes out, once the app has said that it allows it. An error
    /// means that nothing was changed; what came of it otherwise is for
    /// `window_place` to tell. `Ok(true)` means the app had not answered
    /// when the call gave up, and may still do it.
    fn put(&self, window: &Handle, to: &Put, now: &dyn Fn() -> Result<()>) -> Result<bool>;

    /// The menu bar and the Dock, which a maximized window leaves free.
    fn kept_free(&self, window: &Handle) -> KeptFree;

    /// The items of the menu bar of a window's app, the Apple menu first.
    /// Empty when the app has none, `Timeout` when they could not be read
    /// by the deadline.
    fn menu_bar(&self, info: &WindowInfo, deadline: Duration) -> Result<Vec<MenuNode>>;

    /// Does the menu that an item opened show?
    fn menu_shows(&self, item: &Handle) -> Result<bool>;

    /// The items of the menu that an item opened. `None` while it does not
    /// show, `Timeout` when they could not be read by the deadline.
    fn menu_below(&self, item: &Handle, deadline: Duration) -> Result<Option<Vec<MenuNode>>>;

    /// One menu item as it is now, open menu or not.
    fn menu_item(&self, item: &Handle) -> Result<RawNode>;

    /// Run one of an item's own actions. `now` is asked right before, once
    /// the app has said what the item offers. `Refused` when it offers no
    /// such action. `Ok(true)` means the app had not answered when the call
    /// gave up, which one that shows a menu does not do before that closes.
    fn menu_op(&self, item: &Handle, op: MenuOp, now: &dyn Fn() -> Result<()>) -> Result<bool>;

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
