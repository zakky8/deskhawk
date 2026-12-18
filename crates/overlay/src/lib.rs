//! DeskHawk on screen: what the person sees while the pilot works.
//!
//! * **The pointer.** The tool's own pointer, a small disc that glides to
//!   each target and pulses once on a click. It is not the system cursor and
//!   does not look like it.
//! * **The status pill.** One state and one short line of text, near the
//!   bottom centre of the monitor in use.
//! * **The bar.** A one-line input the person opens with a hotkey. It is the
//!   only part that takes focus or accepts input.
//!
//! The pointer and the pill are drawn in click-through windows, one per
//! monitor in use, that are never activated, stay out of the taskbar and
//! Alt+Tab, and are left out of screen capture, so the engine's own frames
//! never show them.
//!
//! This crate draws; it decides nothing. The caller says where the pointer
//! goes and what the pill reads. Every call returns at once and is safe from
//! any thread: the windows live on a thread of their own. Drawing is best
//! effort, so a failure to draw is never an error or a panic for the caller.
//!
//! All coordinates are physical screen pixels.
//!
//! ```no_run
//! use deskhawk_overlay::{Options, Overlay, State};
//!
//! let overlay = Overlay::start(Options::default())?;
//! overlay.status(State::Acting, "Opening Settings");
//! overlay.pointer_to(640, 360);
//! overlay.pointer_click();
//! // Dropping the overlay removes everything from the screen.
//! # Ok::<(), deskhawk_overlay::Error>(())
//! ```

// Only Windows has an overlay so far; elsewhere the drawing code is unused.
#![cfg_attr(not(windows), allow(dead_code))]

mod layout;
mod motion;
mod paint;
mod sprite;
mod style;
#[cfg(windows)]
mod win;

use std::fmt;
use std::sync::mpsc::Sender;

/// The window class of the click-through windows, so other code (a window
/// list, a test) can tell them from the person's own windows.
pub const WINDOW_CLASS: &str = "DeskHawkOverlay";
/// The window class of the input bar.
pub const BAR_CLASS: &str = "DeskHawkOverlayBar";
/// The window class of the hidden window that receives the bar's hotkey.
pub const HOST_CLASS: &str = "DeskHawkOverlayHost";

/// What the pill says the pilot is doing. Each state has its own colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Listening,
    Thinking,
    Acting,
    Paused,
    Stopped,
    Error,
}

impl State {
    /// The word shown when [`Overlay::status`] is given no text.
    pub fn label(self) -> &'static str {
        match self {
            State::Listening => "Listening",
            State::Thinking => "Thinking",
            State::Acting => "Acting",
            State::Paused => "Paused",
            State::Stopped => "Stopped",
            State::Error => "Error",
        }
    }
}

/// How to start the overlay.
#[derive(Clone, Debug)]
pub struct Options {
    /// Leave the overlay's windows out of screen capture. On by default.
    /// Turn it off to let a recording show the pointer and the pill.
    pub exclude_from_capture: bool,
    /// The input bar. `None`, the default, means no bar and no hotkey.
    pub bar: Option<Bar>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            exclude_from_capture: true,
            bar: None,
        }
    }
}

/// The one-line input bar.
#[derive(Clone, Debug)]
pub struct Bar {
    /// Each line the person enters is sent here, trimmed and never empty.
    pub lines: Sender<String>,
    /// Register `Ctrl+Alt+Shift+Space`, system-wide, to open and close the
    /// bar. Without it only [`Overlay::bar_open`] opens the bar.
    pub hotkey: bool,
}

/// What the overlay can do on this system, as found when it started and
/// updated as windows are made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// The overlay's windows are left out of screen capture. False when
    /// [`Options::exclude_from_capture`] is off or the system refused; a
    /// caller that captures the screen then has to expect the overlay in it.
    pub capture_exclusion: bool,
    /// Sizes follow the DPI of each monitor. False on a system too old for
    /// it, where the overlay may be drawn at the wrong size.
    pub per_monitor_dpi: bool,
    /// The bar's hotkey is registered. False when it was not asked for or
    /// another program holds the key.
    pub bar_hotkey: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// There is no overlay for this platform.
    Unsupported,
    /// An operating-system call failed while the overlay was starting.
    Os(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported => f.write_str("the overlay is not available on this platform"),
            Error::Os(message) => write!(f, "the overlay could not start: {message}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// The overlay. Dropping it removes everything it put on screen.
pub struct Overlay {
    #[cfg(windows)]
    handle: win::Handle,
}

impl Overlay {
    /// Start the overlay. Nothing is shown until the first call that shows
    /// something.
    #[cfg(windows)]
    pub fn start(options: Options) -> Result<Overlay> {
        Ok(Overlay {
            handle: win::Handle::start(options)?,
        })
    }

    /// Start the overlay. Nothing is shown until the first call that shows
    /// something.
    #[cfg(not(windows))]
    pub fn start(options: Options) -> Result<Overlay> {
        let _ = options;
        Err(Error::Unsupported)
    }

    /// Move the pointer to a point on screen. A hidden pointer appears
    /// there; a shown one glides, in at most 180 ms.
    pub fn pointer_to(&self, x: i32, y: i32) {
        let limit = layout::COORD_LIMIT;
        self.send(Command::PointerTo(
            x.clamp(-limit, limit),
            y.clamp(-limit, limit),
        ));
    }

    /// Pulse the pointer once, where it is or, while it glides, where it
    /// lands. A hidden pointer does nothing.
    pub fn pointer_click(&self) {
        self.send(Command::PointerClick);
    }

    pub fn pointer_hide(&self) {
        self.send(Command::PointerHide);
    }

    /// Show the pill with a state and one short line of text. Text that does
    /// not fit is cut with an ellipsis; with no text the pill names the state.
    pub fn status(&self, state: State, text: &str) {
        self.send(Command::Status(state, layout::one_line(text)));
    }

    pub fn status_hide(&self) {
        self.send(Command::StatusHide);
    }

    /// Open the input bar and give it the keyboard. Does nothing when the
    /// overlay was started without [`Options::bar`].
    pub fn bar_open(&self) {
        self.send(Command::BarOpen);
    }

    pub fn bar_close(&self) {
        self.send(Command::BarClose);
    }

    pub fn capabilities(&self) -> Capabilities {
        #[cfg(windows)]
        return self.handle.capabilities();
        #[cfg(not(windows))]
        Capabilities {
            capture_exclusion: false,
            per_monitor_dpi: false,
            bar_hotkey: false,
        }
    }

    fn send(&self, command: Command) {
        #[cfg(windows)]
        self.handle.send(command);
        #[cfg(not(windows))]
        let _ = command;
    }
}

/// What a call asks the overlay's thread to do.
enum Command {
    PointerTo(i32, i32),
    PointerClick,
    PointerHide,
    Status(State, String),
    StatusHide,
    BarOpen,
    BarClose,
    Quit,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overlay_can_be_shared_between_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<Overlay>();
    }

    #[test]
    fn capture_exclusion_is_on_and_the_bar_is_off_unless_asked() {
        let options = Options::default();
        assert!(options.exclude_from_capture);
        assert!(options.bar.is_none());
    }

    #[test]
    fn every_state_has_a_word() {
        for state in [
            State::Listening,
            State::Thinking,
            State::Acting,
            State::Paused,
            State::Stopped,
            State::Error,
        ] {
            assert!(!state.label().is_empty());
        }
    }
}
