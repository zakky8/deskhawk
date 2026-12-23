//! DeskHawk input: real mouse and keyboard input, `open`, the clipboard and
//! the guard.
//!
//! This file is the public contract of the crate: `deskhawk-win` is written
//! against the names and signatures here. The work is done in the modules:
//! `plan` (which events to send), `send` (mouse and keyboard), `shell`
//! (`open`), `clip` (clipboard) and `guard`. Chords are parsed by
//! `deskhawk_scene::keys`; what a drag and a hold do on the way is in
//! `deskhawk_scene::held`. `lend` keeps the old content of the clipboard for
//! a `paste`, and `apps` knows the installed programs.
//!
//! All points are physical screen pixels on the virtual desktop.
//!
//! Only Windows is built so far. On other platforms everything that touches
//! the operating system returns `Unsupported`; [`parse_chord`] works anywhere.
//!
//! Nothing here consults the [`Guard`] before sending input: the caller asks
//! [`Guard::wait_clear`] first, and gives [`drag`] and [`hold`] the question
//! to ask on the way. Nothing here writes to stdout.

// Off Windows only the pure parts are used; the rest waits for its backend.
#![cfg_attr(not(windows), allow(dead_code))]

use std::time::Duration;

use deskhawk_core::{Bounds, Program};
pub use deskhawk_core::{Error, ErrorCode, MouseButton, Result};
use deskhawk_scene::held::{Cut, Point, Way};
use deskhawk_scene::keys;
pub use deskhawk_scene::keys::Key;
pub use plan::{Scrolled, Typed};

mod apps;
#[cfg(windows)]
mod clip;
mod guard;
mod lend;
mod plan;
#[cfg(windows)]
mod send;
mod shell;
#[cfg(windows)]
mod winerr;

pub use guard::Guard;
pub use lend::Clipboard;

/// Value DeskHawk puts in `dwExtraInfo` of every input event it sends, so
/// the guard can tell its own input from a person's.
pub const INPUT_TAG: usize = 0x5045_5247; // "PERG"

/// Write a line to stderr when the environment variable `DESKHAWK_DEBUG` is
/// set. Nothing in this crate ever writes to stdout: it belongs to MCP.
pub(crate) fn debug(message: impl FnOnce() -> String) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("DESKHAWK_DEBUG").is_some()) {
        eprintln!("[deskhawk-input] {}", message());
    }
}

#[cfg(not(windows))]
fn unsupported<T>(what: &str) -> Result<T> {
    Err(Error::unsupported(format!(
        "{what}: only built for Windows so far"
    )))
}

/// Make this process, or failing that the calling thread, per-monitor DPI
/// aware (version 2), so that screen coordinates are physical pixels. Safe to
/// call any number of times from any thread. Every pointer function here
/// calls it first; call it yourself before reading window rectangles that
/// will be passed to them. Does nothing on other platforms.
pub fn ensure_dpi_aware() {
    #[cfg(windows)]
    send::ensure_dpi_aware();
}

/// `Invalid` when the point is on no monitor, as every function here that is
/// given such a point says. Nothing is moved.
pub fn on_screen(x: i32, y: i32) -> Result<()> {
    #[cfg(windows)]
    return send::absolute(x, y).map(|_| ());
    #[cfg(not(windows))]
    {
        let _ = (x, y);
        unsupported("on_screen")
    }
}

/// `Refused` while a mouse button is down, with the words that every function
/// here uses that moves the pointer or presses a button: before DeskHawk
/// presses one it is the person's, even when they hold it still. For a caller
/// that acts on an app before it calls one of them.
pub fn no_button_down() -> Result<()> {
    #[cfg(windows)]
    return send::no_button_down();
    #[cfg(not(windows))]
    unsupported("no_button_down")
}

/// Move the pointer. Fails with `Invalid` when the point is on no screen,
/// with `Refused` while a mouse button is down, as every function here that
/// moves it, and with `Os` when the pointer does not arrive (something else
/// is moving it).
pub fn move_to(x: i32, y: i32) -> Result<()> {
    #[cfg(windows)]
    return send::move_to(x, y);
    #[cfg(not(windows))]
    {
        let _ = (x, y);
        unsupported("move_to")
    }
}

/// Move the pointer to the point and click. `count` is 1, 2 or 3.
pub fn click_at(x: i32, y: i32, button: MouseButton, count: u8) -> Result<()> {
    #[cfg(windows)]
    return send::click_at(x, y, button, count);
    #[cfg(not(windows))]
    {
        let _ = (x, y, button, count);
        unsupported("click_at")
    }
}

/// [`click_at`] with these modifiers down around the clicks. One the person
/// holds down already is neither pressed nor let go. `NoAccess`, as for
/// [`drag`] and [`hold`], where the release would not arrive.
pub fn click_with(x: i32, y: i32, button: MouseButton, count: u8, with: &[Key]) -> Result<()> {
    #[cfg(windows)]
    return send::click_with(x, y, button, count, with);
    #[cfg(not(windows))]
    {
        let _ = (x, y, button, count, with);
        unsupported("click_with")
    }
}

/// [`click_with`], calling `goes_out` once, right before the first press is
/// handed to the system and after every check made here. It is not called for
/// a click that these checks end. It must return at once: the modifiers are
/// down meanwhile. Should it panic, nothing is pressed and the modifiers come
/// up.
pub fn click_telling(
    x: i32,
    y: i32,
    button: MouseButton,
    count: u8,
    with: &[Key],
    goes_out: &dyn Fn(),
) -> Result<()> {
    #[cfg(windows)]
    return send::click_telling(x, y, button, count, with, goes_out);
    #[cfg(not(windows))]
    {
        let _ = (x, y, button, count, with, goes_out);
        unsupported("click_telling")
    }
}

/// Rest the pointer on a point. It comes from `beside`, a point next to it,
/// so that the app sees it move even if it was there already.
pub fn hover(at: Point, beside: Point) -> Result<()> {
    #[cfg(windows)]
    return send::hover(at, beside);
    #[cfg(not(windows))]
    {
        let _ = (at, beside);
        unsupported("hover")
    }
}

/// Drag along the way: press at its start, move in small steps, let go at
/// its end. `clear` (no stop, the person is not using the PC) and `bounds`
/// are asked right before the press and every move, `begins` right before the
/// press and `lands` right before the end. When one says no on the way, or
/// the time is up, the button is let go where the drag began.
pub fn drag(
    way: &Way,
    button: MouseButton,
    clear: &dyn Fn() -> Result<()>,
    bounds: &dyn Bounds,
    begins: &dyn Fn() -> Result<()>,
    lands: &dyn Fn() -> Result<()>,
) -> std::result::Result<(), Cut> {
    #[cfg(windows)]
    return send::drag(way, button, clear, bounds, begins, lands);
    #[cfg(not(windows))]
    {
        let _ = (way, button, clear, bounds, begins, lands);
        unsupported("drag").map_err(Cut::before)
    }
}

/// Keep a parsed chord down for `time`. `clear` and `bounds` are asked before
/// it goes down and while it is, `begins` right before; the first no lets go.
pub fn hold(
    keys: &[Key],
    time: Duration,
    clear: &dyn Fn() -> Result<()>,
    bounds: &dyn Bounds,
    begins: &dyn Fn() -> Result<()>,
) -> std::result::Result<(), Cut> {
    #[cfg(windows)]
    return send::hold(keys, time, clear, bounds, begins);
    #[cfg(not(windows))]
    {
        let _ = (keys, time, clear, bounds, begins);
        unsupported("hold").map_err(Cut::before)
    }
}

/// Turn the wheel at the point. Positive `dy` scrolls down, positive `dx`
/// scrolls right; the unit is one wheel notch.
pub fn scroll_at(x: i32, y: i32, dx: i32, dy: i32) -> Result<()> {
    #[cfg(windows)]
    return send::scroll_at(x, y, dx, dy);
    #[cfg(not(windows))]
    {
        let _ = (x, y, dx, dy);
        unsupported("scroll_at")
    }
}

/// [`scroll_at`], asking `keep_going` between batches of notches. When it
/// says no, the rest is not sent.
pub fn scroll_at_while(
    x: i32,
    y: i32,
    dx: i32,
    dy: i32,
    keep_going: &mut dyn FnMut() -> bool,
) -> Result<Scrolled> {
    #[cfg(windows)]
    return send::scroll_at_while(x, y, dx, dy, keep_going);
    #[cfg(not(windows))]
    {
        let _ = (x, y, dx, dy, keep_going);
        unsupported("scroll_at")
    }
}

/// [`type_text`], asking `keep_going` between batches of keys. When it says
/// no, typing ends between two characters with no key held down.
pub fn type_text_while(text: &str, keep_going: &mut dyn FnMut() -> bool) -> Result<Typed> {
    #[cfg(windows)]
    return send::type_text_while(text, keep_going);
    #[cfg(not(windows))]
    {
        let _ = (text, keep_going);
        unsupported("type_text")
    }
}

/// Type text into whatever has keyboard focus, as Unicode keystrokes.
/// "\n" is sent as Enter and "\t" as Tab.
pub fn type_text(text: &str) -> Result<()> {
    #[cfg(windows)]
    return send::type_text(text);
    #[cfg(not(windows))]
    {
        let _ = text;
        unsupported("type_text")
    }
}

/// Parse a chord such as "ctrl+shift+s", "alt+f4", "enter", "win+r", "a".
/// Names are case-insensitive. Modifiers come first in the result.
///
/// Modifiers: `ctrl`/`control`, `shift`, `alt`, `win`/`meta`/`cmd`. Keys:
/// `enter`/`return`, `esc`/`escape`, `tab`, `space`, `backspace`,
/// `delete`/`del`, `insert`, `home`, `end`, `pageup`/`pgup`,
/// `pagedown`/`pgdn`, `up`, `down`, `left`, `right`, `f1` to `f24`, `a` to
/// `z`, `0` to `9`, the characters ``- = [ ] \ ; ' , . / ` `` and the words
/// `plus` and `minus`. A chord is any number of modifiers and one key, or one
/// modifier alone. Anything else is `Invalid`.
pub fn parse_chord(chord: &str) -> Result<Vec<Key>> {
    keys::parse_chord(chord)
}

/// Press a chord: modifiers down, key down and up, modifiers up.
pub fn press(chord: &str) -> Result<()> {
    #[cfg(windows)]
    return send::press(chord);
    #[cfg(not(windows))]
    {
        // A bad chord is reported as such on every platform.
        keys::parse_chord(chord)?;
        unsupported("press")
    }
}

/// Open an app, file or URL through the shell's open verb. `target` is passed
/// whole as the thing to open and never split into a program and arguments.
pub fn open(target: &str) -> Result<()> {
    #[cfg(windows)]
    return shell::open(target);
    #[cfg(not(windows))]
    {
        // A bad target is reported as such on every platform.
        shell::clean_target(target)?;
        unsupported("open")
    }
}

/// The installed programs of the Start menu, packaged ones included, in the
/// order of their names.
pub fn programs() -> Result<Vec<Program>> {
    #[cfg(windows)]
    return apps::programs();
    #[cfg(not(windows))]
    unsupported("programs")
}

/// Open exactly this one of [`programs`]. `ready` is asked once it is found,
/// right before it opens; nothing opens when that is an error.
pub fn open_program(program: &Program, ready: &dyn Fn() -> Result<()>) -> Result<()> {
    #[cfg(windows)]
    return apps::open(program, ready);
    #[cfg(not(windows))]
    {
        let _ = (program, ready);
        unsupported("open_program")
    }
}

/// The text on the clipboard. Empty when the clipboard holds no text.
pub fn clipboard_text() -> Result<String> {
    #[cfg(windows)]
    return clip::clipboard_text();
    #[cfg(not(windows))]
    unsupported("clipboard_text")
}

/// Replace the clipboard's content with this text.
pub fn set_clipboard_text(text: &str) -> Result<()> {
    #[cfg(windows)]
    return clip::set_clipboard_text(text);
    #[cfg(not(windows))]
    {
        let _ = text;
        unsupported("set_clipboard_text")
    }
}

/// A number for what is on the clipboard now, another one after every change.
/// Nothing of the content is read.
pub fn clipboard_mark() -> Result<u64> {
    #[cfg(windows)]
    return lend::mark();
    #[cfg(not(windows))]
    unsupported("clipboard_mark")
}

/// The text on the clipboard, provided that it is still what `mark` stands
/// for. Empty when it holds no text. Content that its owner marked as not for
/// clipboard history or viewers is refused.
pub fn clipboard_text_if(mark: u64) -> Result<String> {
    #[cfg(windows)]
    return lend::text(mark);
    #[cfg(not(windows))]
    {
        let _ = mark;
        unsupported("clipboard_text_if")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardConfig {
    /// Chord that stops everything, e.g. "ctrl+alt+shift+x". Empty disables it.
    pub stop_hotkey: String,
    /// How long physical input keeps actions paused, in milliseconds.
    pub pause_ms: u64,
    /// Watch for the person's own mouse and keyboard input.
    pub watch_input: bool,
}

impl Default for GuardConfig {
    fn default() -> Self {
        Self {
            stop_hotkey: "ctrl+alt+shift+x".into(),
            pause_ms: 1500,
            watch_input: true,
        }
    }
}
