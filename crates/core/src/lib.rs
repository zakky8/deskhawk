//! DeskHawk core: the types every part shares and the [`Desktop`] trait.
//!
//! No operating-system code lives here. A backend (one each for Windows,
//! macOS and Linux) implements [`Desktop`]. The command line and the live
//! pilot are written against the trait only.
//!
//! All rectangles and points are physical screen pixels.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;

pub mod closing;
pub mod gate;
pub mod menu;
pub mod place;

/// Most steps one `act` call may carry.
pub const MAX_STEPS: usize = 32;
/// Longest a single `wait` may block, so it fits every client's tool timeout.
/// The holds, drags and pastes of one `act`, with its waits, keep within it
/// together.
pub const MAX_WAIT_MS: u64 = 45_000;
/// Most points a `drag` may pass on its way.
pub const MAX_DRAG_VIA: usize = 8;
/// Longest a `drag` keeps the button down.
pub const MAX_DRAG_MS: u64 = 5_000;
/// Shortest time a `hold` keeps its keys down.
pub const MIN_HOLD_MS: u64 = 10;
/// Longest time a `hold` keeps its keys down.
pub const MAX_HOLD_MS: u64 = 10_000;
/// Most characters one `type` step may carry. Typing is slow and goes to
/// whatever has focus, so a longer text is sent in several steps.
pub const MAX_TYPE_CHARS: usize = 10_000;
/// Most characters one `paste` step may carry.
pub const MAX_PASTE_CHARS: usize = 100_000;
/// Longest one `paste` keeps its text on the clipboard and waits for the
/// clipboard before and after.
pub const MAX_PASTE_MS: u64 = 9_000;
/// Longest an engine goes on trying to put the old clipboard content back,
/// which can be after its `paste` has ended.
pub const MAX_GIVE_BACK_MS: u64 = 10_000;
/// Longest an engine takes for [`Desktop::clipboard_mark`], and for
/// [`Desktop::clipboard_text`].
pub const MAX_CLIPBOARD_MS: u64 = 3_000;
/// Default cap on elements returned by `see`.
pub const DEFAULT_SEE_MAX: usize = 250;

/// Most owners [`owner_chain`] follows from one window.
pub const MAX_OWNERS: usize = 4;

/// The windows that own `window`, nearest first: its owner, that one's
/// owner and so on, at most [`MAX_OWNERS`]. `owner_of` tells the owner of
/// one window. A window met twice ends the chain.
pub fn owner_chain(window: u64, owner_of: impl Fn(u64) -> Option<u64>) -> Vec<u64> {
    let mut owners = Vec::new();
    let mut last = window;
    while owners.len() < MAX_OWNERS {
        match owner_of(last) {
            Some(owner) if owner != window && !owners.contains(&owner) => {
                owners.push(owner);
                last = owner;
            }
            _ => break,
        }
    }
    owners
}

/// The windows of the [`owner_chain`] that are `listed`. One that is not,
/// such as a hidden window, is passed over, and its own owners still count.
pub fn listed_owners(
    window: u64,
    owner_of: impl Fn(u64) -> Option<u64>,
    listed: impl Fn(u64) -> bool,
) -> Vec<u64> {
    let mut owners = owner_chain(window, owner_of);
    owners.retain(|owner| listed(*owner));
    owners
}

// ---------------------------------------------------------------- geometry

/// A rectangle in physical screen pixels. `x`,`y` is the top-left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
}

// ------------------------------------------------------------------ errors

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// No window or element matched.
    NotFound,
    /// The ref was valid once but its element is gone.
    StaleRef,
    /// The app did not answer before the deadline.
    Timeout,
    /// The engine will not do this (for example: target is not actionable).
    Refused,
    /// A person or an agent stopped the engine. Only a person can resume.
    Stopped,
    /// The person is using the mouse or keyboard right now.
    Paused,
    /// The window belongs to a more privileged process.
    NoAccess,
    /// The target lies outside the apps the person allowed with
    /// `deskhawk limit`. Only the person can change that.
    OutOfScope,
    /// Not available on this platform or in this build.
    Unsupported,
    /// The request itself is malformed.
    Invalid,
    /// An operating-system call failed.
    Os,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
}

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn not_found(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, m)
    }
    pub fn stale(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::StaleRef, m)
    }
    pub fn timeout(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::Timeout, m)
    }
    pub fn refused(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::Refused, m)
    }
    pub fn unsupported(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unsupported, m)
    }
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::Invalid, m)
    }
    pub fn os(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::Os, m)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

// ----------------------------------------------------------------- windows

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    /// The window handle as an integer. Stable while the window lives.
    pub id: u64,
    pub title: String,
    /// Executable name without extension, lower case ("notepad").
    pub app: String,
    pub pid: u32,
    pub rect: Rect,
    pub focused: bool,
    pub minimized: bool,
    /// False when the window belongs to a more privileged process: it can be
    /// listed but not read or driven.
    pub accessible: bool,
}

/// Which window a request is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowSel {
    /// The foreground window.
    Focused,
    /// A window id from [`WindowInfo::id`].
    Id(u64),
    /// The first visible window whose title contains this text (case-insensitive).
    Title(String),
    /// Every visible top-level window.
    All,
}

// ---------------------------------------------------------------- elements

/// One control on screen.
///
/// `role` is a lower-case name from this list: button, checkbox, combobox,
/// edit, link, image, list, listitem, menu, menubar, menuitem, progressbar,
/// radiobutton, scrollbar, slider, spinner, statusbar, tab, tabitem, text,
/// toolbar, tooltip, tree, treeitem, group, document, pane, window, table,
/// header, headeritem, dataitem, datagrid, splitbutton, titlebar, separator,
/// thumb, custom.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Element {
    /// Short handle such as "e12". Valid until the element disappears.
    #[serde(rename = "ref")]
    pub r: String,
    pub role: String,
    pub name: String,
    /// Current value for edits, sliders and the like. Always `None` for
    /// password fields.
    pub value: Option<String>,
    pub rect: Rect,
    /// Depth in the window's control tree; the window itself is 0.
    pub depth: u16,
    pub enabled: bool,
    pub focused: bool,
    pub offscreen: bool,
    pub password: bool,
    /// Any of: checked, unchecked, mixed, expanded, collapsed, selected,
    /// closes_window (the close button of the window's own title bar).
    pub states: Vec<String>,
    /// Any of: invoke, set, toggle, expand, select, scroll.
    pub actions: Vec<String>,
    /// The app's own stable id for the control, when it has one.
    pub aid: String,
}

/// How much of a window `see` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Controls a person could act on, plus focused and named text near them.
    Interactive,
    /// Every element.
    All,
    /// Elements that carry text (names or values), for reading a window.
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeeOptions {
    pub scope: Scope,
    /// Cap on elements returned.
    pub max: usize,
    /// Include elements scrolled out of view.
    pub offscreen: bool,
}

impl Default for SeeOptions {
    fn default() -> Self {
        Self {
            scope: Scope::Interactive,
            max: DEFAULT_SEE_MAX,
            offscreen: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub window: WindowInfo,
    /// Grows when a fresh read differs from the last one.
    pub generation: u64,
    pub elements: Vec<Element>,
    /// Elements in the window before `scope` and `max` were applied.
    pub total: usize,
    pub truncated: bool,
    /// Time the OS read took, in milliseconds (0 when served from the live model).
    pub read_ms: f64,
    /// False when the app exposes no accessibility data worth using.
    pub has_tree: bool,
}

/// A search for elements. `text` is matched case-insensitively against the
/// name, the value and the app's own id. Empty `text` matches every element
/// of the given role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub text: String,
    pub role: Option<String>,
    pub window: WindowSel,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FindHit {
    pub window: WindowInfo,
    pub element: Element,
}

// ---------------------------------------------------------------- timeline

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// Position in the timeline. Starts at 1 and only grows.
    pub seq: u64,
    /// Milliseconds since the engine started.
    pub t_ms: u64,
    /// Window the change belongs to (0 when none).
    pub window: u64,
    #[serde(flatten)]
    pub kind: ChangeKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ChangeKind {
    WindowOpened {
        title: String,
        app: String,
    },
    WindowClosed {
        title: String,
        app: String,
    },
    WindowFocused {
        title: String,
        app: String,
    },
    WindowTitle {
        from: String,
        to: String,
    },
    WindowMoved {
        rect: Rect,
    },
    WindowMinimized,
    WindowRestored,
    ElementAdded {
        element: Element,
    },
    ElementRemoved {
        r: String,
        role: String,
        name: String,
    },
    /// `field` is one of: name, value, enabled, rect, states, focused.
    /// Values of password fields are never placed in `from` or `to`.
    ElementChanged {
        r: String,
        role: String,
        name: String,
        field: String,
        from: String,
        to: String,
    },
    FocusMoved {
        r: String,
        role: String,
        name: String,
    },
    /// The window changed too much to list element by element.
    Rebuilt {
        added: usize,
        removed: usize,
        changed: usize,
    },
    Note {
        text: String,
    },
}

/// What `wait` blocks on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitUntil {
    /// Any timeline entry after `since`.
    AnyChange,
    /// No timeline entry for this long.
    Quiet { ms: u64 },
    /// An element matching the query is present (or absent).
    Element { query: Query, present: bool },
    /// Some element's name or value contains this text (case-insensitive).
    Text { contains: String, window: WindowSel },
    /// A visible window whose title contains this text is present (or absent).
    Window {
        title_contains: String,
        present: bool,
    },
}

impl WaitUntil {
    /// What a wait that ran out of time says: `lead`, the time, and, when
    /// the condition looked for a control or a text in the focused window,
    /// that it did and how to look further.
    pub fn unmet(&self, lead: &str, ms: u64) -> String {
        let focused = match self {
            WaitUntil::Element { query, .. } => query.window == WindowSel::Focused,
            WaitUntil::Text { window, .. } => *window == WindowSel::Focused,
            _ => false,
        };
        let further = if focused {
            " in the focused window; find searches every window, and --window <id> waits on the one it names"
        } else {
            ""
        };
        format!("{lead} {ms} ms{further}")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaitResult {
    pub met: bool,
    /// Timeline entries after the caller's `since`.
    pub changes: Vec<Change>,
    /// Latest timeline position; pass it as the next `since`.
    pub seq: u64,
    pub waited_ms: u64,
}

// ----------------------------------------------------------------- actions

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Where a pointer action lands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// An element ref such as "e12".
    Ref(String),
    /// A raw screen point, for surfaces with no elements.
    Point { x: i32, y: i32 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Click with the real mouse, in the middle of a ref or at a point. Only
    /// where the system lets no program use the mouse (Wayland) does one left
    /// click on a ref run the control's own select or invoke action.
    Click {
        target: Target,
        button: MouseButton,
        count: u8,
        /// Modifiers held down around the click, such as "ctrl+shift". Empty
        /// for none.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        with: String,
    },
    /// Move the real pointer to the middle of a ref or to a point and leave
    /// it there.
    Hover { target: Target },
    /// Press the button at `from`, move past every point of `via` in small
    /// steps, let go at `to`. A drag that ends early lets go where it began.
    Drag {
        from: Target,
        to: Target,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        via: Vec<(i32, i32)>,
        button: MouseButton,
    },
    /// Press a chord, keep it down for `ms`, let go.
    Hold { chord: String, ms: u64 },
    /// Press a control through its accessibility action only. No pointer.
    Invoke { target: String },
    /// Replace the text of an edit control.
    Set { target: String, text: String },
    /// Type text as keystrokes into `into` (focused first) or the current focus.
    Type { text: String, into: Option<String> },
    /// Press a chord such as "ctrl+s", "alt+f4", "enter".
    Key { chord: String },
    /// Scroll by wheel notches; positive `dy` scrolls down.
    Scroll { target: Target, dx: i32, dy: i32 },
    /// Toggle a checkbox or switch; `to` forces a state.
    Toggle { target: String, to: Option<bool> },
    /// Select a list item, tab or radio button.
    Select { target: String },
    /// Expand (`open: true`) or collapse a combo box, tree item or menu.
    Expand { target: String, open: bool },
    /// Bring a window to the front.
    Focus { window: WindowSel },
    /// Resize, move, maximize, minimize or restore a window.
    Arrange {
        window: WindowSel,
        to: place::Arrange,
    },
    /// Open a path of a window's menu bar through the items' own actions and
    /// press the last item of it.
    Menu {
        window: WindowSel,
        path: Vec<String>,
    },
    /// Open an app, file or URL through the shell's open verb. No arguments.
    Open { target: String },
    /// Sleep on the PC.
    Wait { ms: u64 },
    /// Block on the PC until the condition holds or the timeout passes.
    WaitFor { until: WaitUntil, timeout_ms: u64 },
    /// Put text on the clipboard, press the paste keys in `into` (focused
    /// first) or the current focus, then put the old clipboard content back.
    Paste { text: String, into: Option<String> },
}

/// The echo of a `drag`, from the echoes of its two ends.
pub fn drag_echo(from: &str, to: &str, via: &[(i32, i32)], button: MouseButton) -> String {
    let mut s = format!("drag {from} to {to}");
    if !via.is_empty() {
        s.push_str(" via");
        for (x, y) in via {
            s.push_str(&format!(" {x},{y}"));
        }
    }
    match button {
        MouseButton::Left => {}
        MouseButton::Right => s.push_str(" right"),
        MouseButton::Middle => s.push_str(" middle"),
    }
    s
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// The step ran and the scene changed.
    Confirmed,
    /// The step ran and nothing changed before the settle deadline.
    NoChange,
    /// The step ran; the backend could not observe its effect.
    Unverified,
    /// The engine would not run it (stopped, paused, not actionable).
    Refused,
    /// The step was attempted and failed.
    Failed,
    /// An earlier step failed and `stop_on_error` was set.
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepResult {
    pub index: usize,
    /// A short echo of the step that is safe to log: text typed into a
    /// password field appears as its length only.
    pub step: String,
    pub effect: Effect,
    /// "pattern", "input", "clipboard", "shell", "wait" or "none".
    /// "window" for a step that moves, sizes, hides or shows one.
    pub route: String,
    /// Reason or error text; empty on plain success.
    pub detail: String,
    /// Error code when `effect` is `Refused` or `Failed`.
    pub error: Option<ErrorCode>,
    /// Timeline entries produced while the step ran and settled.
    pub changes: Vec<Change>,
    pub ms: f64,
}

// ------------------------------------------------------------------ pixels

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookTarget {
    Element(String),
    Window(WindowSel),
    Region(Rect),
    /// The primary screen.
    Screen,
    /// One monitor, by its number in [`Desktop::displays`].
    Display(u32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorShare {
    /// "#RRGGBB"
    pub hex: String,
    /// A plain name such as "blue", "dark green", "white".
    pub name: String,
    /// Share of the region's pixels, 0.0 to 1.0.
    pub share: f32,
}

/// The result of `look`. Not serializable on purpose: the PNG travels as an
/// MCP image block, not as JSON numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub png: Vec<u8>,
    /// The screen rectangle that was captured.
    pub rect: Rect,
    /// Size of the PNG after scaling.
    pub width: u32,
    pub height: u32,
    /// Main colours, largest share first (at most 5).
    pub colors: Vec<ColorShare>,
}

/// The colours of one element, read from the live picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElementColors {
    #[serde(rename = "ref")]
    pub r: String,
    /// The colour that covers most of the element.
    pub fill: ColorShare,
    /// The next colour by share, usually the text or the icon.
    pub ink: Option<ColorShare>,
}

/// A numbered label drawn on a frame. `r` is the ref to act on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub n: u32,
    #[serde(rename = "ref")]
    pub r: String,
    pub rect: Rect,
}

/// A frame with numbered marks on the controls a model cannot name.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkedLook {
    pub look: Look,
    pub marks: Vec<Mark>,
}

// ------------------------------------------------------------------ status

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Ready,
    /// The person is using the mouse or keyboard.
    Paused,
    /// Stopped by the stop key or by `stop`. Only a person can resume.
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    /// "windows", "macos" or "linux".
    pub platform: String,
    pub state: RunState,
    pub reason: Option<String>,
    /// Names of what this backend can do, e.g. "see", "act", "timeline", "look".
    pub capabilities: Vec<String>,
    /// Latest timeline position.
    pub seq: u64,
    pub tracked_windows: usize,
}

// ---------------------------------------------------------------- programs

/// An installed program, as the system lists it for the person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    /// The name the person sees, such as "Visual Studio Code".
    pub name: String,
    /// The program it starts, as the app limit names it, such as "code".
    /// Empty when that is not known: then it is outside every limit.
    pub app: String,
    /// What the system keeps it under. No two programs have the same.
    pub id: String,
}

/// The one program with this display name, upper and lower case being the
/// same, or else the one with this id. Two programs with the name are an
/// error that gives the ids of both, so that one of them can be opened.
pub fn program_named<'a>(programs: &'a [Program], name: &str) -> Result<&'a Program> {
    let name = name.trim();
    let quoted = name.len() >= 2 && name.starts_with('"') && name.ends_with('"');
    let name = if quoted {
        name[1..name.len() - 1].trim()
    } else {
        name
    };
    let lower = name.to_lowercase();
    let named: Vec<&Program> = programs
        .iter()
        .filter(|p| !name.is_empty() && p.name.trim().to_lowercase() == lower)
        .collect();
    match named[..] {
        [one] => Ok(one),
        [] => programs
            .iter()
            .find(|p| !name.is_empty() && p.id == name)
            .ok_or_else(|| Error::not_found("no installed program has this name")),
        _ => {
            let ids: Vec<&str> = named.iter().map(|p| p.id.as_str()).collect();
            Err(Error::invalid(format!(
                "{} programs have this name; open one of them by its id: {}",
                named.len(),
                ids.join(" or ")
            )))
        }
    }
}

// ------------------------------------------------------------------- trait

/// Where a step with real input may go. Every such step asks right before
/// its input goes out, a `drag` before every move as well, and a `hold` again
/// and again while its keys are down: windows move and come to the front in
/// that time. An error ends the step.
pub trait Bounds: Sync {
    /// Every one of these screen points must lie on a window that may be used.
    fn points(&self, points: &[(i32, i32)]) -> Result<()>;
    /// The window that has the keyboard must be one that may be used.
    fn keyboard(&self) -> Result<()>;
    /// This program, by its name in the app limit, must be one that may be
    /// used. Nothing is allowed that does not say so.
    fn program(&self, _app: &str) -> Result<()> {
        Err(Error::refused("nothing says that this program may start"))
    }
    /// This window, by its id, must be one that may be used. A window step
    /// and a menu step ask before everything they ask the system for. To look
    /// a window up can take a while, so a menu step asks [`Bounds::program`]
    /// for the app of its window once more right before it acts. Nothing is
    /// allowed that does not say so.
    fn window(&self, _id: u64) -> Result<()> {
        Err(Error::refused("nothing says that this window may be used"))
    }
}

/// No bounds: the whole desktop may be used.
pub struct Anywhere;

impl Bounds for Anywhere {
    fn points(&self, _points: &[(i32, i32)]) -> Result<()> {
        Ok(())
    }
    fn keyboard(&self) -> Result<()> {
        Ok(())
    }
    fn program(&self, _app: &str) -> Result<()> {
        Ok(())
    }
    fn window(&self, _id: u64) -> Result<()> {
        Ok(())
    }
}

/// A desktop the engine can see and drive.
///
/// Every method may be called from any thread. Methods that touch the OS
/// honour the backend's read deadline and never block forever.
pub trait Desktop: Send + Sync {
    fn status(&self) -> Status;

    /// Visible top-level windows, front to back.
    fn windows(&self) -> Result<Vec<WindowInfo>>;

    /// The window that owns this one directly, when another window does: the
    /// window a dialog or a bubble belongs to. `None` also on a backend that cannot tell.
    fn owner_of(&self, _window: u64) -> Option<u64> {
        None
    }

    /// The window that holds the foreground, listed or not. `None` when no
    /// window does or the backend cannot tell.
    fn front(&self) -> Option<u64> {
        None
    }

    /// The listed window that a click at this point of the screen goes to,
    /// or into a menu of whose program it goes. `None` when no window is
    /// there, or one that is not listed: a list can lack the windows of
    /// programs that tell nothing of themselves.
    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<u64>> {
        let there = |w: &&WindowInfo| !w.minimized && w.rect.contains(x, y);
        Ok(self.windows()?.iter().find(there).map(|w| w.id))
    }

    /// The monitors there are now. Number 1 is the main one.
    fn displays(&self) -> Result<Vec<place::Display>> {
        Err(Error::unsupported("this backend cannot list the monitors"))
    }

    /// The elements of one window. `WindowSel::All` is invalid here.
    /// Calling `see` on a window makes it a tracked window.
    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot>;

    /// Elements matching the query, best matches first, at most `max`.
    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>>;

    /// Run steps in order. Returns one result per step, always the same
    /// length as `steps`: after a failure with `stop_on_error`, the rest are
    /// `Effect::Skipped`.
    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult>;

    /// Run one step with real input and keep it inside `bounds` for as long
    /// as it lasts. A backend that cannot ask on the way must not run it.
    fn act_within(&self, _step: &Step, _bounds: &dyn Bounds) -> Result<StepResult> {
        Err(Error::unsupported(
            "this backend cannot keep real input inside the app limit",
        ))
    }

    /// Timeline entries with `seq > since`, and the latest position.
    /// Never blocks.
    fn changes_since(&self, since: u64) -> (Vec<Change>, u64);

    /// Block until the condition holds or `timeout_ms` passes
    /// (capped at [`MAX_WAIT_MS`]).
    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult>;

    /// Capture pixels as a PNG no larger than `max_px` on its longest side.
    fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look>;

    /// Fill and text colours for the given refs of one window, read from the
    /// live picture. No image is returned.
    fn colors(&self, _window: &WindowSel, _refs: &[String]) -> Result<Vec<ElementColors>> {
        Err(Error::unsupported(
            "this backend cannot read element colours",
        ))
    }

    /// Like [`Desktop::look`], with numbered marks drawn on the frame.
    fn look_marked(&self, _target: &LookTarget, _max_px: u32) -> Result<MarkedLook> {
        Err(Error::unsupported("this backend cannot draw marks"))
    }

    /// Like [`Desktop::look`], from a capture of the one window `window`
    /// alone, so no pixel of any other window is in it, even of one lying
    /// over it. `target` is that window as `WindowSel::Id(window)`, an
    /// element of it, or a region, which cuts the picture to that part.
    fn look_window_only(&self, _window: u64, _target: &LookTarget, _max_px: u32) -> Result<Look> {
        Err(Error::unsupported(
            "this backend cannot capture one window alone",
        ))
    }

    /// Like [`Desktop::look_marked`], from a capture of the one window
    /// `window` alone, as [`Desktop::look_window_only`] takes it.
    fn look_marked_window_only(
        &self,
        _window: u64,
        _target: &LookTarget,
        _max_px: u32,
    ) -> Result<MarkedLook> {
        Err(Error::unsupported(
            "this backend cannot capture one window alone",
        ))
    }

    /// Like [`Desktop::colors`], read from a capture of the one window
    /// `window` alone. Refs of other windows get no entry.
    fn colors_window_only(&self, _window: u64, _refs: &[String]) -> Result<Vec<ElementColors>> {
        Err(Error::unsupported(
            "this backend cannot capture one window alone",
        ))
    }

    /// Stop all actions. There is no `resume` on this trait on purpose.
    fn stop(&self, reason: &str);

    /// The program is about to end, and every step with it. Wait, at most
    /// this long, until no step has a key or a button down or its own text on
    /// the clipboard, and let none send input after that.
    fn end_input(&self, _most: Duration) {}

    /// The installed programs, in the order of their names.
    fn programs(&self) -> Result<Vec<Program>> {
        Err(Error::unsupported(
            "this backend cannot list the installed programs",
        ))
    }

    /// Open exactly this program of [`Desktop::programs`], under the same
    /// watch as the step `open`. `bounds` is asked about it once more right
    /// before it starts.
    fn open_program(&self, _program: &Program, _bounds: &dyn Bounds) -> Result<StepResult> {
        Err(Error::unsupported(
            "this backend cannot open a program by its display name",
        ))
    }

    /// A number for what is on the clipboard now. It is another one after
    /// every change. Reads nothing of the content.
    fn clipboard_mark(&self) -> Result<u64> {
        Err(Error::unsupported("this backend cannot read the clipboard"))
    }

    /// The text on the clipboard, provided that it is still what `mark`
    /// stands for. Content that its owner marked as not for viewers is
    /// refused.
    fn clipboard_text(&self, _mark: u64) -> Result<String> {
        Err(Error::unsupported("this backend cannot read the clipboard"))
    }

    /// Would what the person copied be gone from the clipboard if this
    /// program ended now? One with nothing else to do then stays.
    fn keeps_clipboard(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_center_and_contains() {
        let r = Rect::new(10, 20, 100, 50);
        assert_eq!(r.center(), (60, 45));
        assert!(r.contains(10, 20));
        assert!(!r.contains(110, 20));
        assert!(Rect::new(0, 0, 0, 5).is_empty());
    }

    #[test]
    fn the_owner_chain_is_followed_to_its_end() {
        let chain = |links: &[(u64, u64)]| {
            owner_chain(1, |id| {
                let link = links.iter().find(|(owned, _)| *owned == id);
                link.map(|(_, owner)| *owner)
            })
        };
        assert!(chain(&[]).is_empty());
        assert_eq!(chain(&[(1, 2), (2, 3)]), [2, 3]);
        // A cycle ends it, through the first window or not.
        assert!(chain(&[(1, 1)]).is_empty());
        assert_eq!(chain(&[(1, 2), (2, 1)]), [2]);
        assert_eq!(chain(&[(1, 2), (2, 3), (3, 2)]), [2, 3]);
        let long = [(1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (6, 7)];
        assert_eq!(chain(&long), [2, 3, 4, 5], "at most {MAX_OWNERS}");
    }

    #[test]
    fn an_owner_that_is_not_listed_is_passed_over() {
        // 1 belongs to 2, and 2 to 3.
        let owner_of = |id| (id < 3).then_some(id + 1);
        assert_eq!(listed_owners(1, owner_of, |_| true), [2, 3]);
        assert_eq!(listed_owners(1, owner_of, |id| id != 2), [3]);
        assert_eq!(listed_owners(1, owner_of, |id| id != 3), [2]);
        assert!(listed_owners(2, owner_of, |id| id != 3).is_empty());
    }

    #[test]
    fn an_unmet_wait_names_the_focused_window_only_when_it_looked_there() {
        let element = |window| WaitUntil::Element {
            query: Query {
                text: "Save".into(),
                role: None,
                window,
            },
            present: true,
        };
        let text = |window| WaitUntil::Text {
            contains: "Saved".into(),
            window,
        };
        let further = "in the focused window; find searches every window, and --window <id> waits on the one it names";
        for until in [element(WindowSel::Focused), text(WindowSel::Focused)] {
            assert_eq!(
                until.unmet("condition not met after", 50),
                format!("condition not met after 50 ms {further}")
            );
        }
        for until in [
            element(WindowSel::All),
            element(WindowSel::Id(7)),
            text(WindowSel::Title("Notes".into())),
            WaitUntil::AnyChange,
            WaitUntil::Quiet { ms: 9 },
            WaitUntil::Window {
                title_contains: "Notes".into(),
                present: true,
            },
        ] {
            assert_eq!(
                until.unmet("the condition was not met within", 50),
                "the condition was not met within 50 ms"
            );
        }
    }

    #[test]
    fn change_serializes_flat_with_kind_tag() {
        let c = Change {
            seq: 7,
            t_ms: 1200,
            window: 42,
            kind: ChangeKind::WindowOpened {
                title: "Save As".into(),
                app: "notepad".into(),
            },
        };
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["seq"], 7);
        assert_eq!(v["kind"], "window_opened");
        assert_eq!(v["title"], "Save As");
        let back: Change = serde_json::from_value(v).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn the_out_of_scope_code_has_its_own_name() {
        let v = serde_json::to_value(ErrorCode::OutOfScope).unwrap();
        assert_eq!(v, "out_of_scope");
        let back: ErrorCode = serde_json::from_value(v).unwrap();
        assert_eq!(back, ErrorCode::OutOfScope);
        let e = Error::new(ErrorCode::OutOfScope, "outside the app limit");
        assert_eq!(serde_json::to_value(&e).unwrap()["code"], "out_of_scope");
    }

    #[test]
    fn a_click_without_modifiers_reads_and_writes_as_it_always_did() {
        let old = r#"{"click":{"target":{"ref":"e1"},"button":"left","count":1}}"#;
        let plain: Step = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&plain).unwrap(), old);
        let Step::Click { with, .. } = &plain else {
            panic!("{plain:?}");
        };
        assert_eq!(with, "");
        let held = Step::Click {
            target: Target::Ref("e1".into()),
            button: MouseButton::Left,
            count: 1,
            with: "ctrl+shift".into(),
        };
        let v = serde_json::to_value(&held).unwrap();
        assert_eq!(v["click"]["with"], "ctrl+shift");
        assert_eq!(serde_json::from_value::<Step>(v).unwrap(), held);
    }

    #[test]
    fn a_drag_travels_as_json_with_and_without_points_on_the_way() {
        let straight =
            r#"{"drag":{"from":{"ref":"e3"},"to":{"point":{"x":5,"y":6}},"button":"left"}}"#;
        let step: Step = serde_json::from_str(straight).unwrap();
        assert_eq!(serde_json::to_string(&step).unwrap(), straight);
        let around = Step::Drag {
            from: Target::Ref("e3".into()),
            to: Target::Point { x: 5, y: 6 },
            via: vec![(10, 20), (-3, 4)],
            button: MouseButton::Right,
        };
        let v = serde_json::to_value(&around).unwrap();
        assert_eq!(v["drag"]["via"], serde_json::json!([[10, 20], [-3, 4]]));
        assert_eq!(serde_json::from_value::<Step>(v).unwrap(), around);
    }

    #[test]
    fn the_echo_of_a_drag_names_both_ends_and_the_way() {
        assert_eq!(
            drag_echo("e3", "e9", &[], MouseButton::Left),
            "drag e3 to e9"
        );
        assert_eq!(
            drag_echo("e3", "5,6", &[(10, 20), (-3, 4)], MouseButton::Right),
            "drag e3 to 5,6 via 10,20 -3,4 right"
        );
    }

    #[test]
    fn a_call_can_hold_the_longest_drag_and_the_longest_hold() {
        const { assert!(MAX_DRAG_MS + MAX_HOLD_MS <= MAX_WAIT_MS) };
        const { assert!(MIN_HOLD_MS < MAX_HOLD_MS) };
    }

    #[test]
    fn a_paste_travels_as_json_like_a_type() {
        let into = Step::Paste {
            text: "x".into(),
            into: Some("e5".into()),
        };
        let v = serde_json::to_value(&into).unwrap();
        assert_eq!(v, serde_json::json!({"paste": {"text": "x", "into": "e5"}}));
        assert_eq!(serde_json::from_value::<Step>(v).unwrap(), into);
        const { assert!(MAX_PASTE_CHARS > MAX_TYPE_CHARS && MAX_PASTE_MS < MAX_WAIT_MS) };
    }

    #[test]
    fn a_program_is_found_by_its_whole_display_name_only() {
        let program = |name: &str, id: &str| Program {
            name: name.into(),
            app: "x".into(),
            id: id.into(),
        };
        let all = [
            program("Paint", "id-1"),
            program("Paint 3D", "id-2"),
            program("Notes", "id-3"),
            program("NOTES", "id-4"),
            program(" Padded ", "id-5"),
        ];
        for name in ["Paint", "pAINT", " \"Paint\" ", "id-1"] {
            assert_eq!(program_named(&all, name).unwrap().id, "id-1", "{name}");
        }
        assert_eq!(program_named(&all, " Padded ").unwrap().id, "id-5");
        for name in ["Pain", "Paint 3", "", "\"\"", "\"", "ID-1"] {
            let e = program_named(&all, name).unwrap_err();
            assert_eq!(e.code, ErrorCode::NotFound, "{name}");
        }
    }

    #[test]
    fn two_programs_with_one_name_are_an_error_that_lists_both() {
        let program = |name: &str, id: &str| Program {
            name: name.into(),
            app: "x".into(),
            id: id.into(),
        };
        let all = [program("Notes", "id-3"), program("NOTES", "id-4")];
        let e = program_named(&all, "notes").unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid);
        assert!(e.message.contains("id-3 or id-4"), "{}", e.message);
        // Either of them can be opened by what the error gave.
        assert_eq!(program_named(&all, "id-4").unwrap().name, "NOTES");
    }

    #[test]
    fn bounds_that_say_nothing_about_programs_allow_none() {
        struct Silent;
        impl Bounds for Silent {
            fn points(&self, _points: &[(i32, i32)]) -> Result<()> {
                Ok(())
            }
            fn keyboard(&self) -> Result<()> {
                Ok(())
            }
        }
        assert!(Silent.program("notepad").is_err());
        assert!(Anywhere.program("notepad").is_ok());
        assert!(Silent.window(1).is_err());
        assert!(Anywhere.window(1).is_ok());
    }

    #[test]
    fn element_ref_field_is_named_ref_in_json() {
        let e = Element {
            r: "e1".into(),
            role: "button".into(),
            name: "OK".into(),
            value: None,
            rect: Rect::new(1, 2, 3, 4),
            depth: 2,
            enabled: true,
            focused: false,
            offscreen: false,
            password: false,
            states: vec![],
            actions: vec!["invoke".into()],
            aid: String::new(),
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["ref"], "e1");
    }
}
