//! DeskHawk on screen: what the person sees while an agent uses the PC.
//!
//! * **The badge.** At the top centre of the monitor in use: the tool's mark,
//!   whose lens is the state, and under it a capsule with who is acting, what
//!   it is doing, the app limit and how to stop it. Both fade while the
//!   person's mouse is over them. While a step is at that place they are at
//!   the bottom centre.
//! * **The pointer.** The tool's own pointer, which glides to each target
//!   with a name beside it. It is not the system cursor and does not look
//!   like it. It shows clicks, drags and scrolls, and is gone a moment later.
//!   When the person takes over it goes back to the mark.
//! * **The outline** around the control a step acts on, with a form for how the
//!   step ended and, if the control is large enough, a sign at its corner.
//! * **Key caps** under the badge for key presses.
//! * **The tray icon**, with the state and a way to stop.
//! * **The pill** of the voice pilot: one state and one short line of text,
//!   near the bottom centre of the monitor in use.
//! * **The bar.** A one-line input the person opens with a hotkey. It is the
//!   only part that takes focus or accepts input.
//!
//! All but the bar and the tray icon are drawn in small click-through windows
//! that are never activated, stay out of the taskbar and Alt+Tab, and are left
//! out of screen capture, so the engine's own frames never show them.
//!
//! # What may cover a window
//!
//! A mark at a control points at what a step acts on. It does not hide what
//! the person needs to judge the step: the control, the text that was just
//! entered, the result beside it and the controls around it. So words are in
//! the badge and nowhere else, and at the control:
//!
//! * The pointer is seen on its way and until 400 ms after it has landed, or
//!   150 ms after the step's end when that is sooner. Its name goes when it
//!   lands, unless it is new to the person: then it goes with the pointer.
//!   On low rows it also lies on the rows beside the one that is clicked, for
//!   the same short time.
//! * When text is entered the pointer is a pen on the upper right corner of
//!   the outline, outside the text, and has no name. It is seen for the same
//!   400 ms, or 150 ms after the step's end, and not for as long as the typing
//!   takes.
//! * The outline is outside the control. For a control lower than 30 units and
//!   higher than about 9 it is on the control's own edges, where it covers the
//!   least of the text around: the upper and lower lines are half inside, and
//!   the side lines begin right at the edge. Letters that reach down can still
//!   be under it in something lower than about 23 units, and so can, at both
//!   ends of a link inside a line of text, the edges of the letters next to the
//!   line and a whole bracket, comma or full stop that touches the link, until
//!   the outline goes.
//! * The sign of the result is just outside the lower right corner of the
//!   control and goes with the outline: 820 ms after a step that ended well,
//!   1520 ms after one that was refused or failed. A control lower than 23
//!   units or narrower than 24 has none, because its text can reach into that
//!   corner; the form of the outline and the badge say how the step ended.
//!
//! Then everything takes 160 ms to go. A step on the same control keeps the
//! outline, so that a quick row of steps does not flicker. The rest is less
//! steady: the sign goes and comes with each step, and the pointer has begun to
//! fade and comes back when the next step begins more than 150 ms after the last
//! one ended, or when that one took longer than 400 ms.
//!
//! With animation effects off in the system nothing moves or fades, and in
//! high-contrast mode the system's colours are used. How everything looks is
//! decided by the sprite pack in `assets/sprites` and by `style.rs`.
//!
//! This crate draws; it decides nothing. The caller says where the pointer
//! goes and what the pill reads. Every call returns at once and is safe from
//! any thread: the windows live on a thread of their own. Drawing is best
//! effort, so a failure to draw is never an error or a panic for the caller.
//!
//! All coordinates are physical screen pixels.
//!
//! # Known limits
//!
//! * [`Overlay::alive`] does not notice a drawing thread that hangs, only one
//!   that has ended or failed.
//! * A tray icon whose picture the system refuses for a long time keeps the
//!   picture it had, next to a tip that is up to date.
//! * The heading of the tray icon's menu is fixed when the menu opens, so it
//!   does not follow the state while the menu stays open.
//! * A window class that could not be registered stays so until the process
//!   ends, and no overlay starts in it.
//! * With the bar's hotkey registered, a hotkey message that another program
//!   posts cannot be told from the system's, and it opens or closes the bar.
//! * Another program of the same person can post the message with which the
//!   taskbar reports a click on the icon, and so open the icon's menu. "Stop"
//!   still needs the person's choice in it.
//! * A window that another program has hidden is shown again only with the next
//!   call that shows something.
//! * The outline can touch text, mainly in two places. In rows lower than about
//!   23 units its upper and lower lines meet the letters that reach down, in the
//!   row and in the one above. Measured in rows of 16 units at a scale of 150%,
//!   for "Budget page.pdf (gjpqy)" at 12 units, which has many such letters: 115
//!   of the 1001 pixels of the letters above. At the ends of a link inside a
//!   line of text its side lines are about as wide as the space between two
//!   words, so they can touch the letters on both sides. Measured for "see the
//!   terms of use and more" at 12 units, with "terms of use" as the link: 10 of
//!   the 556 pixels of the line's letters at 100%, 16 of 782 at 125%, 20 of 965
//!   at 150% and 10 of 1681 at 200%. It is more where letters reach down, and a
//!   bracket, comma or full stop right at the link can be hidden whole.
//! * An icon that another program takes away is back after about 20 seconds.
//! * The size limit of the sprite pack is checked by a test, not by the build.
//! * Tests cannot check these on a real screen: that the window that was in
//!   front is so again after the icon's menu closes, a monitor that is plugged
//!   in or changes its scale, a restart of Explorer, high contrast, Windows 10,
//!   and memory over days of use.
//!
//! # Differences from the design
//!
//! * A name is reduced to letters, digits, "-" and "_", and "by" is before it.
//!   Where the caller gives no name there is none and no tag at the pointer;
//!   the design has the word "agent" there.
//! * There is no tag with a word and a note for the result: on a real screen it
//!   lay on the control below. Its sprite alone is on the corner of the
//!   outline, and the words are in the capsule.
//! * There is no caption for typed text: it lay beside or on the field, moved
//!   when the text changed, and said what the field and the capsule show.
//! * The name at the pointer goes when the pointer lands, and the pointer goes
//!   soon after. The design leaves both at the control, where they lay on its
//!   neighbour and on the result.
//! * The pen is on the corner of the outline. In the design it is in the
//!   field, where it lay on the text that was just entered.
//!   It keeps this form until it is gone, where the design turns it back in
//!   140 ms: the larger form would cover what was written.
//! * The outline of a low control is on its own edges. Farther out, as in the
//!   design, it cut through the text of the rows above and below and lay on the
//!   words beside a link.
//! * A low or narrow control has no sign for the result: it lay on the end of
//!   the control's own text.
//! * The capsule takes its new width in the same frame as its words, and keeps
//!   the old one only when the new one is less than 24 units narrower. In the
//!   design it gets narrower after 2,000 ms, and until then new words stood in
//!   a capsule made for others.
//! * The mark changes its lens at once. The design blends the two for 160 ms,
//!   in which the words were already new.
//! * The line of a drag is there as a whole, stays a moment and fades. The
//!   design shows it only while the button is down.
//! * The badge goes to the bottom while a step is at its place, and the
//!   pointer turns away from the edges of the screen.
//! * The capsule has a least width, so that the light of the lens is on it.
//!   With too little room the app limit goes first and then the name.
//! * An icon size without a file of its own is drawn flat.
//! * The stop key in the capsule has the regular weight: the system's font has
//!   no medium one, which the design asks for.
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
mod mail;
mod motion;
mod pack;
mod paint;
#[cfg(windows)]
#[doc(hidden)]
pub mod preview;
mod shape;
mod sprite;
mod style;
#[cfg(windows)]
mod win;

use std::fmt;
use std::sync::mpsc::Sender;

/// The window class of the click-through windows, so other code (a window
/// list, a test) can tell them from the person's own windows.
pub const WINDOW_CLASS: &str = deskhawk_core::OWN_WINDOW_CLASS_PREFIX;
/// The window class of the input bar.
pub const BAR_CLASS: &str = "DeskHawkOverlayBar";
/// The window class of the hidden window that receives the bar's hotkey.
pub const HOST_CLASS: &str = "DeskHawkOverlayHost";
/// The window class of the hidden window behind the tray icon.
pub const TRAY_CLASS: &str = "DeskHawkOverlayTray";

// The engine knows the tool's own windows by how the class name starts, and
// leaves them out of what it reports.
const _: () = assert!(is_own(BAR_CLASS) && is_own(HOST_CLASS) && is_own(TRAY_CLASS));

const fn is_own(class: &str) -> bool {
    let (class, prefix) = (
        class.as_bytes(),
        deskhawk_core::OWN_WINDOW_CLASS_PREFIX.as_bytes(),
    );
    let mut i = 0;
    while i < prefix.len() {
        if i >= class.len() || class[i] != prefix[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// What the tool is doing. Each state has its own colour and its own shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum State {
    /// Nothing is going on.
    #[default]
    Idle,
    Listening,
    Thinking,
    Acting,
    /// Waiting for something: a window, an answer, the person.
    Waiting,
    Paused,
    Stopped,
    /// A step did not work.
    Error,
    /// A step was refused and did not run.
    Refused,
}

impl State {
    /// The word shown when a badge or a pill is given no text.
    pub fn label(self) -> &'static str {
        match self {
            State::Idle => "Idle",
            State::Waiting => "Waiting",
            State::Listening => "Listening",
            State::Thinking => "Thinking",
            State::Acting => "Acting",
            State::Paused => "Paused",
            State::Stopped => "Stopped",
            State::Error => "Error",
            State::Refused => "Refused",
        }
    }
}

/// The badge at the top of the monitor in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Badge {
    pub state: State,
    /// Who is acting, for example "claude", which is shown as "by claude". It
    /// is shown as [`plain_name`] gives it. Empty shows none.
    pub who: String,
    /// What it is doing, for example "Clicking Save". Empty shows the state's
    /// word. In [`State::Idle`] the capsule says "DeskHawk" and "Ready", and in
    /// the states in which nothing goes on it starts with the word for the
    /// state, for example "Paused: you are using the mouse". A text of
    /// [`State::Error`] that starts with "Refused" is shown as
    /// [`State::Refused`].
    pub text: String,
    /// The app limit, for example "Chrome only". Empty shows none.
    pub note: String,
    /// How to stop: a key as "Stop: Ctrl+Alt+Esc" or "Ctrl+Alt+Esc stops", or
    /// a place as "Stop: tray icon". It is shown as a cap at the end of the
    /// capsule, with a square for the word "Stop" except at the start of a
    /// session and while paused. Empty shows none, and there is none when
    /// nothing can be stopped, in [`State::Idle`] and [`State::Stopped`].
    pub stop_hint: String,
}

/// How a step ended, for the mark on its outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    Confirmed,
    NoChange,
    Unverified,
    Refused,
    Failed,
}

impl Outcome {
    /// The word for it.
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Confirmed => "Confirmed",
            Outcome::NoChange => "No change",
            Outcome::Unverified => "Not verified",
            Outcome::Refused => "Refused",
            Outcome::Failed => "Failed",
        }
    }
}

/// The icon in the notification area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tray {
    pub state: State,
    /// The text shown when the mouse rests on the icon.
    pub tip: String,
}

/// How to start the overlay.
#[derive(Clone, Debug)]
pub struct Options {
    /// Leave the overlay's windows out of screen capture. On by default.
    /// Turn it off to let a recording show the pointer and the pill.
    pub exclude_from_capture: bool,
    /// The input bar. `None`, the default, means no bar and no hotkey.
    pub bar: Option<Bar>,
    /// Multiplies the time of the pointer's glide: 1.0 is the normal speed,
    /// 3.0 a slow one that is easy to follow.
    pub pace: f32,
    /// The tray icon's menu has "Stop"; choosing it sends here. `None`: no
    /// Stop entry.
    pub on_stop: Option<Sender<()>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            exclude_from_capture: true,
            bar: None,
            pace: 1.0,
            on_stop: None,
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
    /// Every window the overlay draws in is left out of screen capture. False
    /// when [`Options::exclude_from_capture`] is off, before Windows 10
    /// version 2004, which cannot do it, and while there is a window that the
    /// system refused it for. A caller that captures the screen then has to
    /// expect the overlay in it. This says nothing of the tray icon: the icon,
    /// its menu and its tip belong to the taskbar and are never left out.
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
    /// there; a shown one glides, in at most 300 ms at the normal
    /// [`Options::pace`]. It is seen on the way and for 400 ms at the point,
    /// or until 150 ms after [`outline_end`](Self::outline_end), and then
    /// fades. It glides from there to the next point all the same.
    pub fn pointer_to(&self, x: i32, y: i32) {
        let (x, y) = near(x, y);
        self.send(Command::PointerTo(x, y));
    }

    /// Pulse the pointer once, where it is or, while it glides, where it
    /// lands. A hidden pointer does nothing.
    pub fn pointer_click(&self) {
        self.pointer_clicks(1, false);
    }

    /// The same for a click of `count` presses, of the right button if `right`:
    /// more than one press is two rings, and the right button half a ring.
    pub fn pointer_clicks(&self, count: u32, right: bool) {
        self.send(Command::PointerClick(count, right));
    }

    pub fn pointer_hide(&self) {
        self.send(Command::PointerHide);
    }

    /// Turn the pointer into its small writing form while text is typed, and
    /// back. Hiding the pointer, or [`clear`](Self::clear), turns it back too.
    /// While it writes, the next [`outline`](Self::outline) around the point it
    /// was sent to takes it to that outline's upper right corner, off the text.
    /// It turns back when it is sent on or cannot be seen.
    pub fn pointer_writing(&self, on: bool) {
        self.send(Command::PointerWriting(on));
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

    /// Show the badge, or change what it says.
    pub fn badge(&self, badge: Badge) {
        self.send(Command::Badge(Badge {
            state: badge.state,
            who: layout::plain_name(&badge.who),
            text: layout::one_line(&badge.text),
            note: layout::one_line(&badge.note),
            stop_hint: layout::one_line(&badge.stop_hint),
        }));
    }

    pub fn badge_hide(&self) {
        self.send(Command::BadgeHide);
    }

    /// Outline a rectangle on screen: the control a step acts on. It stays
    /// until [`outline_end`](Self::outline_end),
    /// [`outline_hide`](Self::outline_hide) or the next `outline`. A rectangle
    /// with no area only removes the one before.
    pub fn outline(&self, x: i32, y: i32, w: i32, h: i32) {
        let (x, y) = near(x, y);
        let (w, h) = near(w.max(0), h.max(0));
        self.send(Command::Outline(layout::Rect::new(x, y, w, h)));
    }

    /// End the outline with the form for how the step ended and, if the
    /// control is at least 24 units wide and 23 high, a sign; it then fades by
    /// itself. The pointer fades too, after a moment. Without an outline, and
    /// for one that has ended, the outline and the sign do nothing.
    pub fn outline_end(&self, outcome: Outcome) {
        self.send(Command::OutlineEnd(outcome));
    }

    /// The same. The `note` is not drawn: words at the control would cover what
    /// is around it, so they belong in [`Badge::text`].
    pub fn outline_end_with(&self, outcome: Outcome, note: &str) {
        let _ = note;
        self.outline_end(outcome);
    }

    pub fn outline_hide(&self) {
        self.send(Command::OutlineHide);
    }

    /// Key caps under the badge, for example "ctrl+s". They go by themselves
    /// after a moment, or with [`caption_hide`](Self::caption_hide) or the
    /// next [`typing`](Self::typing).
    pub fn keys(&self, chord: &str) {
        self.send(Command::Keys(layout::one_line(chord)));
    }

    /// Text is being typed, or was read back from its field. Nothing is drawn
    /// for it and the text goes nowhere: a caption by the field would cover
    /// what is typed or the controls around it, so the words belong in
    /// [`Badge::text`]. It takes key caps away, as the next caption.
    pub fn typing(&self, text: Option<&str>) {
        let _ = text;
        self.caption_hide();
    }

    /// The same with the name of the field, and whether it holds a secret. Both
    /// are ignored.
    pub fn typing_in(&self, field: &str, secret: bool) {
        let _ = (field, secret);
        self.caption_hide();
    }

    /// Take the key caps away.
    pub fn caption_hide(&self) {
        self.send(Command::KeysHide);
    }

    /// The name that travels with the pointer, shown like [`Badge::who`]. It
    /// goes when the pointer arrives; a new one, and that of a pointer that was
    /// hidden, stays as long as the pointer does. Empty for none.
    pub fn pointer_label(&self, who: &str) {
        self.send(Command::PointerLabel(layout::plain_name(who)));
    }

    /// A drag: the pointer travels to this point and leaves a line that fades.
    /// The line starts where the pointer was last sent. When it is not there
    /// yet, as right after [`pointer_to`](Self::pointer_to), it goes there
    /// first. When the pointer is sent on before it is done, the whole line is
    /// there at once. A pointer that is hidden or fading out appears at the
    /// point, with no line.
    pub fn pointer_drag_to(&self, x: i32, y: i32) {
        let (x, y) = near(x, y);
        self.send(Command::PointerDragTo(x, y));
    }

    /// A scroll at the pointer; positive `dy` is down, positive `dx` right. A
    /// hidden pointer shows nothing.
    pub fn pointer_scroll(&self, dx: i32, dy: i32) {
        self.send(Command::PointerScroll(dx, dy));
    }

    /// Show, change or (with `None`) remove the tray icon.
    pub fn tray(&self, tray: Option<Tray>) {
        self.send(Command::Tray(tray.map(clean_tray)));
    }

    /// Milliseconds the pointer still needs to reach where it is going; 0
    /// when it is there or hidden. It counts from the call that sent the
    /// pointer off, so it can be read right after
    /// [`pointer_to`](Self::pointer_to).
    pub fn pointer_eta_ms(&self) -> u64 {
        #[cfg(windows)]
        return self.handle.pointer_eta_ms();
        #[cfg(not(windows))]
        0
    }

    /// Hide everything at once (pointer, outline, key caps, badge, pill),
    /// leaving the tray icon and an open input bar.
    pub fn clear(&self) {
        self.send(Command::Clear);
    }

    /// False once the overlay has stopped working: its drawing thread has
    /// ended, or something failed inside one of its windows, so that what is
    /// on screen can no longer be relied on. It never becomes true again; a
    /// new overlay has to be started.
    pub fn alive(&self) -> bool {
        #[cfg(windows)]
        return self.handle.alive();
        #[cfg(not(windows))]
        false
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

/// The name a caller gives itself, as the overlay shows it. Nothing checks
/// such a name, so it is cut down to one word that cannot pass for anything
/// else: letters of basic Latin, Latin-1, Latin Extended-A and B, basic Greek
/// and basic Cyrillic, the digits 0 to 9, `-` and `_`, at most 24 characters.
/// One combining accent may follow a letter. All else is left out, spaces too.
/// An empty name stays empty, and one with nothing left is "agent".
///
/// ```
/// assert_eq!(deskhawk_overlay::plain_name("Claude Code"), "ClaudeCode");
/// ```
pub fn plain_name(name: &str) -> String {
    layout::plain_name(name)
}

/// A point, or a width and a height, that can be reckoned with: no further out
/// than any screen can be.
fn near(x: i32, y: i32) -> (i32, i32) {
    let limit = layout::COORD_LIMIT;
    (x.clamp(-limit, limit), y.clamp(-limit, limit))
}

fn clean_tray(tray: Tray) -> Tray {
    Tray {
        state: tray.state,
        tip: layout::one_line(&tray.tip),
    }
}

/// What a call asks the overlay's thread to do.
enum Command {
    PointerTo(i32, i32),
    /// How many presses, and whether of the right button.
    PointerClick(u32, bool),
    PointerHide,
    PointerLabel(String),
    PointerDragTo(i32, i32),
    PointerScroll(i32, i32),
    PointerWriting(bool),
    Badge(Badge),
    BadgeHide,
    Outline(layout::Rect),
    OutlineEnd(Outcome),
    OutlineHide,
    Keys(String),
    KeysHide,
    Tray(Option<Tray>),
    Clear,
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
    fn the_engine_knows_every_window_of_the_overlay() {
        for class in [WINDOW_CLASS, BAR_CLASS, HOST_CLASS, TRAY_CLASS] {
            assert!(is_own(class), "{class}");
        }
        assert!(!is_own("Notepad") && !is_own("DeskHawk"));
    }

    #[test]
    fn the_tip_of_the_tray_icon_is_one_clean_line() {
        let tray = clean_tray(Tray {
            state: State::Acting,
            tip: "DeskHawk:\r\n \u{202E}Acting\u{200B}".into(),
        });
        assert_eq!(tray.tip, "DeskHawk: Acting");
    }

    #[cfg(windows)]
    #[test]
    fn points_and_sizes_beyond_any_screen_are_brought_near() {
        let overlay = Overlay {
            handle: win::Handle::idle(),
        };
        let (least, most) = (i32::MIN, i32::MAX);
        let far = layout::COORD_LIMIT;
        overlay.pointer_to(least, most);
        overlay.outline(most, least, most, least);
        let sent = overlay.handle.waiting();
        let [Command::PointerTo(x, y), Command::Outline(rect)] = sent[..] else {
            panic!("{} commands", sent.len());
        };
        assert_eq!((x, y), (-far, far));
        assert_eq!(rect, layout::Rect::new(far, -far, far, 0));
        overlay.pointer_drag_to(most, least);
        let sent = overlay.handle.waiting();
        assert!(matches!(sent[..], [Command::PointerDragTo(x, y)] if (x, y) == (far, -far)));
        assert_eq!(near(-7, 9), (-7, 9));
    }

    #[cfg(windows)]
    #[test]
    fn typing_takes_the_key_caps_away() {
        let overlay = Overlay {
            handle: win::Handle::idle(),
        };
        let typed: [&dyn Fn(); 3] = [
            &|| overlay.typing(Some("text")),
            &|| overlay.typing(None),
            &|| overlay.typing_in("Name", true),
        ];
        for call in typed {
            call();
            assert!(matches!(overlay.handle.waiting()[..], [Command::KeysHide]));
        }
    }

    #[test]
    fn every_state_has_a_word() {
        for state in style::STATES {
            assert!(!state.label().is_empty());
        }
    }
}
