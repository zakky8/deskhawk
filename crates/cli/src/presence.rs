//! Presence: the person at the PC sees what an agent does through DeskHawk.
//!
//! A badge says who is acting and what it is doing, a pointer of the tool's
//! own goes to each target, an outline marks the control and how the step
//! ended, and key caps show what is pressed. All words are in the badge: a
//! mark at a control has none, because they would cover what is around it. A
//! tray icon stays for as long as the engine host runs.
//!
//! The engine tells a [`Presenter`] of every step (see
//! [`deskhawk_core::StepWatcher`]). It makes the words on the acting thread
//! and hands them to a thread of its own, which draws on a [`Screen`], so a
//! step waits for the drawing only when the pace asks for it, and then for a
//! bounded time. Nothing here can change what a step does, resume the engine, widen
//! the app limit or answer a question for the person.
//!
//! What a step types is never shown as it was sent, because a program can hide
//! what is typed into it without the engine knowing. A value is shown only
//! once the engine has read it back from the control the step typed into,
//! when the step has ended, and keys only when they cannot be part of a text.
//! After a paste that is not confirmed the field can hold what the person had
//! copied, so then no value is shown at all, also not of a later step, until a
//! `set` has replaced the whole text.
//!
//! Text from other programs (the names of controls) and from the agent is
//! cleaned before it is shown and stands in quotes, so it cannot pass for
//! words of the tool.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use deskhawk_core::marks::{is_mark, unseen};
use deskhawk_core::place::Arrange;
use deskhawk_core::{
    Change, ChangeKind, Desktop, Effect, ErrorCode, MouseButton, Rect, RunState, Step, StepNotice,
    StepResult, StepWatcher, Target, WaitUntil, WindowSel, MAX_WAIT_MS,
};
use deskhawk_scene::open::{clean_target, scheme, Platform};
use serde_json::{json, Map, Value};

use crate::format::{self, looks_like_a_quote};
use crate::limit::Allowed;
use crate::names::names_a_secret;

/// `on`, `off` or `record`; the flag of `serve` wins.
pub const MODE_VAR: &str = "DESKHAWK_PRESENCE";
/// `fast`, `follow` or `slow`; the flag of `serve` wins.
pub const PACE_VAR: &str = "DESKHAWK_PACE";

/// Pointer, outline and key caps go after this long without a step, and the
/// badge says that nothing is going on.
const QUIET_AFTER: Duration = Duration::from_millis(2_500);
/// The badge says how a step ended only when no step begins for this long, so
/// that it does not flicker between the steps of one call.
const GRACE: Duration = Duration::from_millis(150);
/// The badge goes after this long without a step.
const HIDE_AFTER: Duration = Duration::from_secs(10);
/// A step that never reported its end counts as over after this long: longer
/// than any wait or hold may take.
const LOST_AFTER: Duration = Duration::from_secs(120);
/// How long a host that ends waits for the screen to be cleared.
const CLEAR_WAIT: Duration = Duration::from_secs(1);
/// How long a status waits for the drawing to say how it is. It answers at
/// once unless it hangs.
const ASK_WAIT: Duration = Duration::from_millis(200);
/// The drawing has stopped working when it is busy with one event for this
/// long. The next one waits all that time. A picture takes milliseconds.
const HUNG_AFTER: Duration = Duration::from_secs(5);
/// The most events that wait for the drawing. More of them mean that it does
/// not draw, and are dropped.
const QUEUE: usize = 1_024;

/// Longest name of a control, window or target shown, in characters.
const NAME_CHARS: usize = 40;
/// Longest piece shown of the value of a control: its end. The badge has
/// little room and would cut the end off, so this and the name before it are
/// kept short.
const VALUE_CHARS: usize = 24;
/// The engines read at most this much of a value, in UTF-16 units or in
/// characters, and leave the rest out.
const VALUE_READ: usize = 4_096;
/// So many fields are remembered that can hold what the person had copied.
const LATE_PASTES: usize = 32;
/// Longest name of a control before its value, and before the words that say
/// that a text is not read.
const NAME_CHARS_SHORT: usize = 16;
/// Longest name of the first menu of a path with items left out. The badge can
/// have room for some 290 units of text, and the item that is pressed must be
/// in it.
const NAME_CHARS_MENU: usize = 10;
/// How far inside the right edge of a control the pointer rests, in pixels.
const TIP_INSIDE: i32 = 8;
/// How far inside the left edge of a field the pointer stands while text is
/// written, in pixels. Where the text ends is not known here.
const WRITING_INSIDE: i32 = 6;
/// Longest name of who is acting.
const WHO_CHARS: usize = 24;
/// Who is acting when the caller gave no name.
const NOBODY: &str = "agent";
/// The name every command uses when none is given: it says nothing.
const DEFAULT_CLIENT: &str = "cli";

// --------------------------------------------------------------- settings

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    On,
    Off,
    /// Shown in screen recordings too.
    Record,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// No step waits for the pointer, which catches up.
    Fast,
    /// A step waits until the pointer is there.
    Follow,
    /// The same with a slow pointer.
    Slow,
}

impl Pace {
    /// The longest that one step is held up.
    fn most(self) -> Duration {
        Duration::from_millis(match self {
            Self::Fast => 0,
            Self::Follow => 250,
            Self::Slow => 1_200,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Follow => "follow",
            Self::Slow => "slow",
        }
    }
}

/// How the host was asked to show itself. Read once, when it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub mode: Mode,
    pub pace: Pace,
    /// What set the mode, for the status line: the flag or the variable.
    source: &'static str,
}

impl Settings {
    /// From the flags of `serve` and the environment. A flag wins. A flag
    /// with an unknown value is an error; a variable with one is ignored, and
    /// the second part of the answer has a warning for it.
    pub fn read(
        mode_flag: Option<&str>,
        pace_flag: Option<&str>,
        mode_var: Option<&str>,
        pace_var: Option<&str>,
    ) -> Result<(Self, Vec<String>), String> {
        const MODES: &[(&str, Mode)] = &[
            ("on", Mode::On),
            ("off", Mode::Off),
            ("record", Mode::Record),
        ];
        const PACES: &[(&str, Pace)] = &[
            ("fast", Pace::Fast),
            ("follow", Pace::Follow),
            ("slow", Pace::Slow),
        ];
        let mut warnings = Vec::new();
        let (mode, from_flag) = pick(
            "--presence",
            mode_flag,
            MODE_VAR,
            mode_var,
            MODES,
            &mut warnings,
        )?;
        let (pace, _) = pick(
            "--pace",
            pace_flag,
            PACE_VAR,
            pace_var,
            PACES,
            &mut warnings,
        )?;
        let settings = Self {
            mode: mode.unwrap_or(Mode::On),
            pace: pace.unwrap_or(Pace::Fast),
            source: if from_flag { "--presence" } else { MODE_VAR },
        };
        Ok((settings, warnings))
    }
}

/// The value of one setting, if any, and whether the flag gave it.
fn pick<T: Copy>(
    flag: &str,
    flag_value: Option<&str>,
    var: &str,
    var_value: Option<&str>,
    known: &[(&str, T)],
    warnings: &mut Vec<String>,
) -> Result<(Option<T>, bool), String> {
    let find = |text: &str| {
        let text = text.trim();
        let hit = known
            .iter()
            .find(|(word, _)| text.eq_ignore_ascii_case(word));
        hit.map(|(_, value)| *value)
    };
    let words: Vec<&str> = known.iter().map(|(word, _)| *word).collect();
    let words = words.join(", ");
    if let Some(text) = flag_value {
        return match find(text) {
            Some(value) => Ok((Some(value), true)),
            None => Err(format!("{flag}: must be one of {words}")),
        };
    }
    let Some(text) = var_value.filter(|v| !v.trim().is_empty()) else {
        return Ok((None, false));
    };
    let value = find(text);
    if value.is_none() {
        warnings.push(format!("{var} is ignored: it must be one of {words}"));
    }
    Ok((value, false))
}

/// What the host says about presence, in `status` and to its clients.
#[derive(Clone, Debug)]
pub struct Report {
    /// `on`, `record`, `off` or `unavailable`.
    pub word: &'static str,
    detail: String,
    /// While something is shown.
    drawing: Option<Drawing>,
    /// Does the stop key work now? See [`Presence::follow`].
    stop_key: Arc<AtomicBool>,
}

/// The way to ask the drawing how it is. The system can refuse to leave a
/// window out of a picture, which shows only once the window is made, and the
/// drawing can stop working at any time, so it is asked anew for every status.
#[derive(Clone, Debug)]
struct Drawing {
    events: SyncSender<Event>,
    /// The last answers, for a drawing that gives none in time.
    health: Arc<Health>,
}

impl Drawing {
    fn ask(&self) {
        let (answer, answered) = mpsc::channel();
        if !self.health.send(&self.events, Event::Ask(answer)) {
            return;
        }
        match answered.recv_timeout(ASK_WAIT) {
            Ok(seen) => self.health.in_capture.store(seen, Ordering::Relaxed),
            // Until it is known to hang, the last answers stand.
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => self.health.died(),
        }
    }
}

/// What is known of the drawing.
struct Health {
    /// Can a picture of the screen contain it?
    in_capture: AtomicBool,
    /// It has stopped working. It never works again in this host.
    dead: AtomicBool,
    /// Presence was ended on purpose: a drawing that is gone then has not
    /// failed.
    over: AtomicBool,
    /// When this began to count.
    since: Instant,
    /// The drawing is at work since this many milliseconds after `since`, and
    /// one more. Zero while it waits for something to do.
    busy: AtomicU64,
    /// Called when it is first known that the drawing has stopped working.
    on_death: Box<dyn Fn() + Send + Sync>,
}

impl Health {
    fn new(in_capture: bool, on_death: Box<dyn Fn() + Send + Sync>) -> Self {
        Self {
            in_capture: AtomicBool::new(in_capture),
            dead: AtomicBool::new(false),
            over: AtomicBool::new(false),
            since: Instant::now(),
            busy: AtomicU64::new(0),
            on_death,
        }
    }

    fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst)
    }

    /// The drawing does not work any more. Said more than once it counts once.
    fn died(&self) {
        if !self.over.load(Ordering::SeqCst) && !self.dead.swap(true, Ordering::SeqCst) {
            (self.on_death)();
        }
    }

    /// The drawing begins or ends to work on something.
    fn busy(&self, on: bool) {
        let ms = self.since.elapsed().as_millis() as u64;
        self.busy
            .store(if on { ms + 1 } else { 0 }, Ordering::SeqCst);
    }

    /// Give the drawing something to do, without waiting for it. False when
    /// it did not get it. A drawing that hangs is found out here.
    fn send(&self, events: &SyncSender<Event>, event: Event) -> bool {
        let ms = self.since.elapsed().as_millis() as u64;
        let busy = self.busy.load(Ordering::SeqCst);
        if busy > 0 && ms.saturating_sub(busy) >= HUNG_AFTER.as_millis() as u64 {
            self.died();
        }
        let sent = events.try_send(event).is_ok();
        if !sent {
            self.died();
        }
        sent
    }

    /// Ask the screen itself.
    fn check(&self, screen: &dyn Screen) {
        if !screen.alive() {
            self.died();
        }
    }
}

impl std::fmt::Debug for Health {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Health")
            .field("in_capture", &self.in_capture)
            .field("dead", &self.dead)
            .finish_non_exhaustive()
    }
}

/// The name of the field that says whether a picture of the screen can
/// contain what presence shows, next to [`crate::remote::PRESENCE`].
const IN_CAPTURE: &str = "presence_in_capture";
/// What the person is told then.
pub const DRAWING_STOPPED: &str = "the drawing has stopped: restart the engine host to get it back";

impl Report {
    /// The host shows nothing, for this reason.
    pub fn off(why: &str) -> Self {
        Self {
            word: "off",
            detail: why.to_string(),
            drawing: None,
            stop_key: Arc::default(),
        }
    }

    fn shown(settings: &Settings, drawing: Drawing, stop_key: Arc<AtomicBool>) -> Self {
        let (word, more) = match settings.mode {
            Mode::Record => ("record", "; screen recordings show it too"),
            _ => ("on", ""),
        };
        let pace = match settings.pace {
            Pace::Fast => String::new(),
            other => format!("; pace {}", other.word()),
        };
        Self {
            word,
            detail: format!("overlay, tray icon{more}{pace}"),
            drawing: Some(drawing),
            stop_key,
        }
    }

    fn unavailable(why: &NoScreen) -> Self {
        Self {
            word: "unavailable",
            detail: match why {
                NoScreen::Unsupported => String::new(),
                NoScreen::Failed(why) => format::plain(why, 200),
            },
            drawing: None,
            stop_key: Arc::default(),
        }
    }

    /// What is known of the drawing, asked anew.
    fn health(&self) -> Option<&Health> {
        let drawing = self.drawing.as_ref()?;
        drawing.ask();
        Some(&drawing.health)
    }

    /// Put it into the JSON of a status. A client that does not know a field
    /// passes over it.
    pub fn add_to(&self, status: &mut Map<String, Value>) {
        status.insert(crate::remote::PRESENCE.into(), json!(self.word));
        if let Some(health) = self.health() {
            let seen = health.in_capture.load(Ordering::Relaxed);
            status.insert(IN_CAPTURE.into(), json!(seen));
            if !health.alive() {
                status.insert(crate::remote::PRESENCE_ALIVE.into(), json!(false));
            }
        }
    }

    /// The line of `deskhawk status`.
    pub fn line(&self) -> String {
        let health = self.health();
        if health.is_some_and(|health| !health.alive()) {
            let stop = if self.stop_key.load(Ordering::SeqCst) {
                "the stop key still works"
            } else {
                "stop with \"deskhawk stop\""
            };
            return format!("presence: {}, but {DRAWING_STOPPED} ({stop})", self.word);
        }
        let seen = health.is_some_and(|health| health.in_capture.load(Ordering::Relaxed));
        match (self.word, self.detail.as_str()) {
            ("unavailable", "") => "presence: not available on this system".to_string(),
            ("unavailable", why) => format!("presence: not available ({why})"),
            // In `record` mode that is what was asked for, and it says so.
            ("on", detail) if seen => {
                format!("presence: on ({detail}; visible to screen capture)")
            }
            (word, detail) => format!("presence: {word} ({detail})"),
        }
    }
}

// ----------------------------------------------------------------- screen

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Acting,
    Waiting,
    Paused,
    Stopped,
    /// A step did not work.
    Error,
    /// A step was refused.
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub state: State,
    pub who: String,
    pub text: String,
    pub note: String,
    pub stop_hint: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Confirmed,
    NoChange,
    Unverified,
    Refused,
    Failed,
}

/// What presence draws on. Every call returns at once and cannot fail.
pub trait Screen: Send {
    fn badge(&self, badge: Badge);
    fn badge_hide(&self);
    fn outline(&self, rect: Rect);
    /// A sign without words: why it ended so, and what the control says now,
    /// are in the badge.
    fn outline_end(&self, outcome: Outcome);
    fn outline_hide(&self);
    fn keys(&self, chord: &str);
    fn keys_hide(&self);
    fn pointer_label(&self, who: &str);
    fn pointer_to(&self, x: i32, y: i32);
    fn pointer_clicks(&self, count: u32, right: bool);
    fn pointer_drag_to(&self, x: i32, y: i32);
    fn pointer_scroll(&self, dx: i32, dy: i32);
    fn pointer_hide(&self);
    /// The pointer takes the form it has while text is written, or its usual
    /// one again.
    fn pointer_writing(&self, on: bool);
    /// How long the pointer still needs to where it is going.
    fn pointer_eta_ms(&self) -> u64;
    fn tray(&self, icon: Option<(State, String)>);
    /// Take everything but the tray icon away.
    fn clear(&self);
    /// The rectangle around all monitors. `None` when it is not known.
    fn area(&self) -> Option<Rect> {
        None
    }
    /// False for good once what is drawn can no longer be relied on.
    fn alive(&self) -> bool {
        true
    }
    /// Can a picture of the screen contain what is drawn here?
    fn in_capture(&self) -> bool;
}

/// Why there is nothing to draw on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoScreen {
    Unsupported,
    Failed(String),
}

/// Starts the screen. The tray menu's Stop is sent to the channel.
pub type Starter =
    Box<dyn FnOnce(&Settings, Sender<()>) -> Result<Box<dyn Screen>, NoScreen> + Send>;

// ------------------------------------------------------------------ words

/// Marks kept in a row. More of them draw over the lines around the text.
const MARKS: usize = 2;

/// Text on one line, without control characters, unseen ones, piles of marks
/// and marks that stand on no letter or digit, cut at `max` characters.
pub fn one_line(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut shown = 0;
    let mut gap = false;
    let mut marks = 0;
    let mut letter = false;
    for c in text.chars() {
        if unseen(c) {
            continue;
        }
        if is_mark(c) {
            marks += 1;
            if !letter || marks > MARKS {
                continue;
            }
        } else {
            marks = 0;
            letter = c.is_alphanumeric();
        }
        if c.is_control() || c.is_whitespace() {
            gap = shown > 0;
            continue;
        }
        if shown + usize::from(gap) >= max {
            out.push('…');
            break;
        }
        if gap {
            out.push(' ');
            shown += 1;
            gap = false;
        }
        out.push(c);
        shown += 1;
    }
    out
}

/// The end of a value on one line, cleaned like every other text. `None` when
/// nothing of it can be shown.
fn value_text(value: &str) -> Option<String> {
    let line = one_line(value, usize::MAX);
    let over = line.chars().count().saturating_sub(VALUE_CHARS);
    if over == 0 {
        return (!line.is_empty()).then_some(line);
    }
    let end: String = line.chars().skip(over).collect();
    Some(format!("…{}", end.trim_start()))
}

/// A name in quotes that it cannot close itself. `None` when nothing of it
/// can be shown.
fn quoted(name: &str) -> Option<String> {
    quoted_to(name, NAME_CHARS)
}

/// [`quoted`], with at most so many characters of the name.
pub(crate) fn quoted_to(name: &str, max: usize) -> Option<String> {
    let mut text = String::new();
    for c in one_line(name, max).chars() {
        // Two in a row look like the double one that ends a name.
        match looks_like_a_quote(c) {
            true if text.ends_with('\'') => {}
            true => text.push('\''),
            false => text.push(c),
        }
    }
    (!text.is_empty()).then(|| format!("\"{text}\""))
}

/// The name of a control in quotes. Many a control has the text beside it for
/// a name, with a colon at the end, which is left out.
fn label(name: &str) -> Option<String> {
    label_to(name, NAME_CHARS)
}

fn label_to(name: &str, max: usize) -> Option<String> {
    let name = one_line(name, usize::MAX);
    quoted_to(name.strip_suffix([':', '\u{FF1A}']).unwrap_or(&name), max)
}

/// A caller's name as the overlay shows it: one word that cannot pass for a
/// part of the sentence around it.
#[cfg(feature = "engine")]
fn plain_name(name: &str) -> String {
    deskhawk_overlay::plain_name(name)
}

/// A build without the engine draws nothing.
#[cfg(not(feature = "engine"))]
fn plain_name(name: &str) -> String {
    one_line(name, WHO_CHARS)
}

/// Who is acting, from the caller's name.
fn who_of(client: &str) -> String {
    let name = plain_name(client);
    if name.is_empty() || name == DEFAULT_CLIENT {
        NOBODY.to_string()
    } else {
        name
    }
}

thread_local! {
    /// The client whose call runs on this thread. The engine calls the
    /// watcher on the thread that acts.
    static CLIENT: RefCell<String> = const { RefCell::new(String::new()) };
    /// Is there a call of a client on this thread now?
    static IN_CALL: Cell<bool> = const { Cell::new(false) };
    /// The end of an `open` that found nothing, until it is known whether the
    /// host opens a program with that name instead: see [`Held`].
    static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// The end of a step that is not told yet.
///
/// An `open` can be two attempts: what the engine opens, and when that finds
/// nothing, the program with this display name. The person sees one step, so
/// the bad end of the first attempt waits on the thread that acts. Only the
/// host knows that something takes its place, and says so with
/// [`open_goes_on`]. Any other step, also another `open`, or the end of the
/// call, tells it.
struct Held {
    events: SyncSender<Event>,
    health: Arc<Health>,
    end: Event,
}

impl Held {
    fn tell(self) {
        self.health.send(&self.events, self.end);
    }
}

/// The `open` that has just ended on this thread is not over: the host opens
/// the program with that name now, or has another reason to give. So is a
/// step that has come to something the person is asked about first. Its first
/// end is dropped, so the caller has to see to it that the watcher is told of
/// another one.
pub(crate) fn open_goes_on() {
    HELD.take();
}

/// Run `call` in the name of this client.
pub fn acting_as<T>(client: &str, call: impl FnOnce() -> T) -> T {
    /// Puts the name before back, also when the call panics.
    struct Before(String, bool);
    impl Drop for Before {
        fn drop(&mut self) {
            // Nothing follows in this call any more.
            if let Some(held) = HELD.take() {
                held.tell();
            }
            CLIENT.set(std::mem::take(&mut self.0));
            IN_CALL.set(self.1);
        }
    }
    let _before = Before(CLIENT.replace(client.to_string()), IN_CALL.replace(true));
    call()
}

/// The client whose call runs on this thread, as it named itself. Empty
/// outside of [`acting_as`].
pub fn client_now() -> String {
    CLIENT.with_borrow(String::clone)
}

fn who_now() -> String {
    CLIENT.with_borrow(|client| who_of(client))
}

/// What a chord is made of.
struct Chord {
    /// The key caps, each once.
    caps: Vec<String>,
    /// Is one of them a key that types a character?
    character: bool,
    ctrl: bool,
    alt: bool,
    win: bool,
    /// The keys besides those that are held.
    keys: usize,
}

/// The key caps of a chord, or `None` for keys that may be part of a text: a
/// character key by itself or with Shift, and any name that is not known.
///
/// Ctrl and Alt together are AltGr on many keyboards, which types characters,
/// so with a character key they show none either.
fn caps(chord: &str) -> Option<String> {
    let chord = read_chord(chord)?;
    let command = chord.win || chord.ctrl != chord.alt;
    // More than one key besides those held is no chord.
    (chord.keys <= 1 && (!chord.character || command)).then(|| chord.caps.join("+"))
}

/// Is this chord written to the log as it is? `Err` has what stands there
/// instead: `<1 key>` for one key that may be part of a text, by the rule of
/// [`caps`], and the length for what is no chord, which may be a text that was
/// meant for `type`.
///
/// The names of a Mac count on a Mac (`mac`), where Option alone types
/// characters too.
pub fn key_for_log(chord: &str, mac: bool) -> Result<(), String> {
    let names = if mac {
        let names = chord
            .split('+')
            .map(|name| match name.trim().to_ascii_lowercase().as_str() {
                "option" | "opt" => "alt",
                "command" => "cmd",
                _ => name,
            });
        names.collect::<Vec<&str>>().join("+")
    } else {
        chord.to_string()
    };
    match read_chord(&names).filter(|read| read.keys <= 1) {
        Some(read) if mac && read.character && read.alt && !read.win => Err("<1 key>".into()),
        Some(_) if caps(&names).is_some() => Ok(()),
        Some(_) => Err("<1 key>".into()),
        None => Err(format!("<{} chars>", chord.chars().count())),
    }
}

/// Take a chord apart, or `None` when it has a name that is not known. The
/// names are those of `deskhawk_scene::keys`, which the engines press.
fn read_chord(chord: &str) -> Option<Chord> {
    let chord = chord.trim().to_ascii_lowercase();
    // The plus key is written `plus`, or as a `+` alone or at the end.
    let names = match chord.strip_suffix("++") {
        Some(head) => format!("{head}+plus"),
        None if chord == "+" => "plus".into(),
        None => chord,
    };
    let (mut ctrl, mut alt, mut win) = (false, false, false);
    let mut shown: Vec<String> = Vec::new();
    let mut character = false;
    let mut keys = 0;
    for name in names.split('+') {
        let cap = match name.trim() {
            "ctrl" | "control" => {
                ctrl = true;
                "Ctrl".into()
            }
            "alt" => {
                alt = true;
                "Alt".into()
            }
            "win" | "meta" | "cmd" => {
                win = true;
                "Win".into()
            }
            "shift" => "Shift".into(),
            "enter" | "return" => "Enter".into(),
            "esc" | "escape" => "Esc".into(),
            "tab" => "Tab".into(),
            "backspace" => "Backspace".into(),
            "delete" | "del" => "Delete".into(),
            "insert" => "Insert".into(),
            "home" => "Home".into(),
            "end" => "End".into(),
            "pageup" | "pgup" => "Page Up".into(),
            "pagedown" | "pgdn" => "Page Down".into(),
            "up" => "Up".into(),
            "down" => "Down".into(),
            "left" => "Left".into(),
            "right" => "Right".into(),
            name => match function_key(name) {
                Some(n) => format!("F{n}"),
                None => {
                    character = true;
                    character_key(name)?
                }
            },
        };
        if !["Ctrl", "Alt", "Win", "Shift"].contains(&cap.as_str()) {
            keys += 1;
        }
        if !shown.contains(&cap) {
            shown.push(cap);
        }
    }
    Some(Chord {
        caps: shown,
        character,
        ctrl,
        alt,
        win,
        keys,
    })
}

/// The number of a function key, `f1` to `f24`.
fn function_key(name: &str) -> Option<u8> {
    let digits = name.strip_prefix('f')?;
    let plain = !digits.starts_with('0') && digits.chars().all(|c| c.is_ascii_digit());
    let n = digits.parse().ok().filter(|_| plain)?;
    (1..=24).contains(&n).then_some(n)
}

/// The cap of a key that types a character.
fn character_key(name: &str) -> Option<String> {
    let mut letters = name.chars();
    match (letters.next(), letters.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() || r"-=[]\;',./`".contains(c) => {
            Some(c.to_ascii_uppercase().to_string())
        }
        _ => match name {
            "space" => Some("Space".into()),
            "plus" => Some("Plus".into()),
            "minus" => Some("-".into()),
            _ => None,
        },
    }
}

/// The system this program runs on, for the rules of `open`.
const HERE: Platform = if cfg!(windows) {
    Platform::Windows
} else if cfg!(target_os = "macos") {
    Platform::MacOs
} else {
    Platform::Linux
};

/// What an `open` starts, without what could be private: a program or a file
/// by its name, a web address by its host, any other address by its scheme.
/// What it is, is decided as `open` decides it.
fn open_text(target: &str) -> String {
    let Ok(target) = clean_target(target, HERE) else {
        return "Opening something".into();
    };
    if let Some(scheme) = scheme(target) {
        if ["http", "https"]
            .iter()
            .any(|web| scheme.eq_ignore_ascii_case(web))
        {
            return web_text(&target[scheme.len() + 1..]);
        }
        return quoted(scheme).map_or("Opening a link".into(), |s| format!("Opening a {s} link"));
    }
    let separators = ['/', '\\'];
    // An address can be written without its scheme. `open` takes it for a
    // path, but what follows the first part must not show.
    let (first, more) = match target.find(separators) {
        Some(end) => (&target[..end], true),
        None => (target, false),
    };
    let spaced = first.contains(char::is_whitespace);
    let numbered = first.starts_with('[');
    // An address has no backslash in it. A path can have one, and then the
    // first part is a folder. What follows shows only if it reads as a file.
    let dotted = more && first.trim_matches('.').contains('.');
    let is_path = target[first.len()..].starts_with('\\');
    let is_host = dotted && !is_path && !spaced && !numbered;
    let is_www = first
        .get(..4)
        .is_some_and(|w| w.eq_ignore_ascii_case("www."));
    if is_host || is_www {
        return web_text(target);
    }
    // A single word before a separator can be a machine of the own network as
    // well as a folder, so what comes after it does not show either. A drive,
    // `.`, `..` and the root are no such word.
    let is_drive = |s: &str| s.len() == 2 && scheme(s).is_none() && s.ends_with(':');
    let plain_start = first.trim_matches('.').is_empty() || is_drive(first);
    let path = target.trim_end_matches(separators);
    let name = path.rsplit(separators).next().unwrap_or("");
    let is_file = dotted && is_path && has_ending(name);
    if (more && !plain_start && !is_file) || has_arguments(target) {
        return "Opening a file".into();
    }
    // With one of these it could be an address with a query, a name and a
    // password, or a name and something more.
    if name.is_empty() || name.contains(['?', '#', '=', '&', '@', '%', ':', ';']) {
        return "Opening a file".into();
    }
    // Without a folder before it the name is all there is to go by, so it has
    // to be a plain one.
    let odd = |c: char| !(c.is_alphanumeric() || is_mark(c) || " ._-+()'".contains(c));
    if name == path && name.contains(odd) {
        return "Opening a file".into();
    }
    // Words without letters or marks that need quotes. A program is named as
    // it is; a name out of a path is a file's.
    let bare = name.chars().count() <= NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if name == path && bare {
        return format!("Opening {name}");
    }
    quoted(name).map_or("Opening a file".into(), |name| format!("Opening {name}"))
}

/// Does this look like a program with what it is told to do? `open` takes it
/// whole for a name, but a password can be in it.
fn has_arguments(target: &str) -> bool {
    let mut words = target.split_whitespace().peekable();
    let mut first = true;
    while let Some(word) = words.next() {
        let option = !first && word.len() > 1 && word.starts_with(['-', '/']);
        if option || (has_ending(word) && words.peek().is_some()) {
            return true;
        }
        first = false;
    }
    // A second path, or a name in quotes and more.
    let colon = target.rfind(':').is_some_and(|at| at != 1);
    colon || target.contains('"')
}

/// Does this end like the name of a program or a file: `script.py`, but not
/// `2.0`?
fn has_ending(word: &str) -> bool {
    let name = word.rsplit(['/', '\\']).next().unwrap_or("");
    name.rsplit_once('.').is_some_and(|(stem, ending)| {
        !stem.is_empty()
            && ending.chars().all(char::is_alphanumeric)
            && ending.chars().any(char::is_alphabetic)
    })
}

/// The end of a host that is too long, because the end is the site it belongs
/// to. The mark in front says that something is missing. A part that was cut
/// through goes too, because the rest of it could read as the name of another
/// site. It stays when fewer than three parts are left without it: those can
/// be an ending such as `co.uk`, which names nobody.
fn host_text(host: &str) -> String {
    let over = host.chars().count().saturating_sub(NAME_CHARS);
    if over == 0 {
        return host.to_string();
    }
    let end: String = host.chars().skip(over).collect();
    let whole = match end.split_once('.') {
        Some((_, rest)) if rest.split('.').filter(|part| !part.is_empty()).count() >= 3 => rest,
        _ => &end,
    };
    format!("…{whole}")
}

/// A web address, given without its scheme, by its host. A user name and a
/// password can stand before the host and can hold any character, so an
/// address with an `@` is not taken apart.
fn web_text(address: &str) -> String {
    let host = address.trim_start_matches(['/', '\\']);
    let host = host.split(['/', '\\', '?', '#']).next().unwrap_or("");
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let plain = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
        && port.is_none_or(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    if plain && !address.contains('@') {
        // Zeros before a port, or one that is none, must not push the name out.
        let port = port.and_then(|port| port.parse::<u16>().ok());
        let port = port.map_or(String::new(), |port| format!(":{port}"));
        format!("Opening {}{port}", host_text(name))
    } else {
        "Opening a web page".into()
    }
}

fn wait_text(until: &WaitUntil) -> String {
    let (what, present) = match until {
        WaitUntil::AnyChange => return "Waiting for a change".into(),
        WaitUntil::Quiet { .. } => return "Waiting for the screen to settle".into(),
        WaitUntil::Element { query, present } => (
            quoted(&query.text).or_else(|| {
                let role = quoted(query.role.as_deref().unwrap_or(""))?;
                Some(format!("a {role}"))
            }),
            *present,
        ),
        WaitUntil::Text { contains, .. } => (quoted(contains), true),
        WaitUntil::Window {
            title_contains,
            present,
        } => (quoted(title_contains), *present),
    };
    let what = what.unwrap_or_else(|| "something".into());
    if present {
        format!("Waiting for {what}")
    } else {
        format!("Waiting for {what} to go")
    }
}

/// What a step does that writes where a text is not read, without the words
/// that say so: see [`unread`]. They matter most, so the name is short.
fn unread_line_of(notice: &StepNotice) -> String {
    let field = label_to(&notice.name, NAME_CHARS_SHORT);
    match (&notice.step, field) {
        (Step::Set { .. }, Some(field)) => format!("Setting {field}"),
        (Step::Paste { .. }, Some(field)) => format!("Pasting text in {field}"),
        (_, Some(field)) => format!("Typing in {field}"),
        (_, None) => line_of(notice),
    }
}

/// Say of a line that the text is not read. Nothing comes after it: the
/// overlay keeps it whole only when the text of the badge ends with exactly
/// these words after a comma.
fn unread(line: &str) -> String {
    format!("{line}, {UNREAD}")
}

const UNREAD: &str = "not read, not shown";

fn a_key() -> String {
    "Pressing a key".into()
}

/// The keys of a notice as caps, when they may be shown.
fn shown_keys(notice: &StepNotice, chord: &str) -> Option<String> {
    (!notice.secret).then(|| caps(chord)).flatten()
}

/// How long a `wait` waits, which is never longer than the engines do.
fn time_text(ms: u64) -> String {
    let ms = ms.min(MAX_WAIT_MS);
    if ms < 1_000 {
        return format!("{ms} ms");
    }
    let tenths = (ms + 50) / 100;
    match tenths % 10 {
        0 => format!("{} s", tenths / 10),
        rest => format!("{}.{rest} s", tenths / 10),
    }
}

/// The word every line of a step begins with, and the one for a step that has ended.
/// The caps of a key stand alone: see [`past`].
const VERBS: [(&str, &str); 28] = [
    ("Clicking", "clicked"),
    ("Double-clicking", "double-clicked"),
    ("Triple-clicking", "triple-clicked"),
    ("Right-clicking", "right-clicked"),
    ("Middle-clicking", "middle-clicked"),
    ("Hovering", "hovered"),
    ("Dragging", "dragged"),
    ("Pressing", "pressed"),
    ("Holding", "held"),
    ("Setting", "set"),
    ("Typing", "typed"),
    ("Pasting", "pasted"),
    ("Scrolling", "scrolled"),
    ("Ticking", "ticked"),
    ("Unticking", "unticked"),
    ("Toggling", "toggled"),
    ("Selecting", "selected"),
    ("Expanding", "expanded"),
    ("Collapsing", "collapsed"),
    ("Bringing", "brought"),
    ("Moving", "moved"),
    ("Resizing", "resized"),
    ("Maximizing", "maximized"),
    ("Minimizing", "minimized"),
    ("Restoring", "restored"),
    ("Choosing", "chose"),
    ("Opening", "opened"),
    ("Waiting", "waited"),
];

/// What a step did, from the line it had while it ran.
fn past(line: &str) -> String {
    let (verb, rest) = match line.split_once(' ') {
        Some((verb, rest)) => (verb, format!(" {rest}")),
        None => (line, String::new()),
    };
    match VERBS.iter().find(|(now, _)| *now == verb) {
        Some((_, then)) => format!("{then}{rest}"),
        None => format!("pressed {line}"),
    }
}

/// A window by its title, for the steps that act on a whole window.
fn window_text(notice: &StepNotice, window: &WindowSel) -> String {
    let title = match window {
        WindowSel::Title(title) => quoted(title),
        _ => None,
    };
    quoted(&notice.name)
        .or(title)
        .unwrap_or_else(|| "a window".into())
}

/// What a menu step chooses: the names of the path as the agent gave them, each
/// as the name of a control is shown. The last one is what is pressed, so those
/// before it are kept short, and the window comes after it. Of a longer path
/// only the first and the last name are there, because the badge cuts a line at
/// its end.
fn menu_text(notice: &StepNotice, window: &WindowSel, path: &[String]) -> String {
    let names = match path {
        [first, _, .., last] => {
            let first = label_to(first, NAME_CHARS_MENU);
            let last = label(last);
            let any = first.is_some() || last.is_some();
            [first, any.then(|| "…".into()), last]
        }
        [first, last] => [label_to(first, NAME_CHARS_SHORT), None, label(last)],
        [only] => [None, None, label(only)],
        [] => [None, None, None],
    };
    let names: Vec<String> = names.into_iter().flatten().collect();
    let window = window_text(notice, window);
    if names.is_empty() {
        format!("Choosing from the menu of {window}")
    } else {
        format!("Choosing {} in {window}", names.join(" > "))
    }
}

/// What a step does, for the badge. This is the whole table. The text of a
/// step that types is no part of it.
fn line_of(notice: &StepNotice) -> String {
    // A control without a name goes by its role, one without both by place.
    let control = called(&notice.name, &notice.role);
    let at = |rect: Option<Rect>| rect.map(|r| r.center()).map(|(x, y)| format!("{x},{y}"));
    let place = at(notice.place);
    let on = |verb: &str| match (&control, &place) {
        (Some(control), _) => format!("{verb} {control}"),
        (None, Some(place)) => format!("{verb} at {place}"),
        (None, None) => verb.to_string(),
    };
    match &notice.step {
        Step::Click {
            button,
            count,
            with,
            ..
        } => {
            let verb = match (button, count) {
                (MouseButton::Left, 2) => "Double-clicking",
                (MouseButton::Left, 3) => "Triple-clicking",
                (MouseButton::Left, _) => "Clicking",
                (MouseButton::Right, _) => "Right-clicking",
                (MouseButton::Middle, _) => "Middle-clicking",
            };
            match caps(with) {
                Some(keys) => format!("{} with {keys}", on(verb)),
                None => on(verb),
            }
        }
        Step::Hover { .. } => match &control {
            Some(control) => format!("Hovering over {control}"),
            None => on("Hovering"),
        },
        Step::Drag { .. } => match called(&notice.to_name, &notice.to_role).or(at(notice.to)) {
            Some(to) => match (&control, &place) {
                (Some(control), _) => format!("Dragging {control} to {to}"),
                (None, Some(from)) => format!("Dragging from {from} to {to}"),
                (None, None) => format!("Dragging to {to}"),
            },
            None => on("Dragging"),
        },
        Step::Key { chord } => shown_keys(notice, chord).unwrap_or_else(a_key),
        Step::Hold { chord, .. } => {
            shown_keys(notice, chord).map_or_else(a_key, |keys| format!("Holding {keys}"))
        }
        Step::Invoke { .. } => on("Pressing"),
        Step::Set { .. } => on("Setting"),
        Step::Type { .. } => match &control {
            Some(control) => format!("Typing in {control}"),
            None => "Typing".into(),
        },
        // The text is never in the notice.
        Step::Paste { .. } => match &control {
            Some(control) => format!("Pasting text in {control}"),
            None => "Pasting text".into(),
        },
        Step::Scroll { .. } => on("Scrolling"),
        Step::Toggle { to, .. } => on(match to {
            Some(true) => "Ticking",
            Some(false) => "Unticking",
            None => "Toggling",
        }),
        Step::Select { .. } => on("Selecting"),
        Step::Expand { open: true, .. } => on("Expanding"),
        Step::Expand { open: false, .. } => on("Collapsing"),
        Step::Focus { window } => {
            format!("Bringing {} to the front", window_text(notice, window))
        }
        Step::Arrange { window, to } => {
            let window = window_text(notice, window);
            match to {
                Arrange::Move { x, y } => format!("Moving {window} to {x},{y}"),
                Arrange::Resize { w, h } => format!("Resizing {window} to {w}x{h}"),
                Arrange::Maximize => format!("Maximizing {window}"),
                Arrange::Minimize => format!("Minimizing {window}"),
                Arrange::Restore => format!("Restoring {window}"),
            }
        }
        Step::Menu { window, path } => menu_text(notice, window, path),
        Step::Open { target } => open_text(target),
        Step::Wait { ms } => format!("Waiting {}", time_text(*ms)),
        Step::WaitFor { until, .. } => wait_text(until),
    }
}

/// What a step that is only known by its echo acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aim {
    /// A control the caller named by its ref.
    Control,
    Point,
    /// What an `open` opens.
    Opened,
    /// A window or nothing.
    Window,
}

/// What a step acts on, from the echo the engine makes of it. An echo can hold
/// text of the caller, which stands in quotes or after the first two words.
fn aim_of(echo: &str) -> Aim {
    let mut words = echo.split(' ');
    match words.next().unwrap_or("") {
        "click" | "hover" | "drag" | "scroll" => match words.next() {
            Some(target) if is_point(target) => Aim::Point,
            _ => Aim::Control,
        },
        "invoke" | "set" | "toggle" | "select" | "expand" | "collapse" => Aim::Control,
        "type" | "paste" => match echo.rsplit_once(" into ") {
            Some((_, target)) if is_ref(target) => Aim::Control,
            _ => Aim::Window,
        },
        "open" => Aim::Opened,
        _ => Aim::Window,
    }
}

/// `e12` or `p3`, as `see` and `look` give them.
pub(crate) fn is_ref(word: &str) -> bool {
    word.strip_prefix(['e', 'p'])
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// `640,360`; a screen to the left of the first one has negative numbers.
fn is_point(word: &str) -> bool {
    let number = |n: &str| n.parse::<i32>().is_ok();
    word.split_once(',')
        .is_some_and(|(x, y)| number(x) && number(y))
}

const NOT_RUN: &str = "the step was not run";

/// Why the engine refused a step, as a sentence of the tool's own. The detail
/// of a refusal can quote the screen, so it is not shown. It is looked at only
/// where the engine's own words stand, before any name from the screen, or
/// where they are all there is, so no name can choose a sentence.
fn refusal(detail: &str) -> &'static str {
    let (first, rest) = detail.split_once(' ').unwrap_or((detail, ""));
    let closes = "closes the whole window; ";
    if (is_ref(first) || is_point(first)) && rest.starts_with(closes)
        || detail
            .strip_prefix("that point ")
            .is_some_and(|rest| rest.starts_with(closes))
    {
        return "it would close the window";
    }
    if detail.starts_with("another window ") {
        return "another window is in the way";
    }
    if detail.starts_with("a window of DeskHawk itself ") {
        return "DeskHawk's own window is there";
    }
    if is_ref(first) {
        if rest == "has no rectangle on screen" {
            return "the control is not on screen";
        }
        let action = rest
            .strip_prefix("has no ")
            .and_then(|rest| rest.strip_suffix(" action"));
        if action.is_some_and(|word| !word.is_empty() && !word.contains(' ')) {
            return "the control cannot do that";
        }
        if rest.starts_with("can close the whole window or end the program") {
            return "it would close the window";
        }
        if rest.starts_with("hides the windows of every other program") {
            return "it would hide other programs";
        }
        if words_are(rest, "has no action to press it with") {
            return "the menu item cannot be pressed";
        }
        if after_name(rest).is_some_and(|rest| words_are(rest, "is disabled")) {
            return "the menu item is disabled";
        }
    }
    if after_name(detail).is_some_and(|rest| rest.starts_with("fits ")) {
        return "more than one menu item fits the name";
    }
    // Of a move or a resize: `at 5000,20 less than ...`.
    let place = rest.split_once(' ').filter(|_| first == "at");
    if place.is_some_and(|(at, rest)| is_numbers(at) && rest.starts_with("less than "))
        || detail.starts_with("from where the window is, less than ")
    {
        return "its title bar would be off the screens";
    }
    let known = REFUSALS.iter().find(|(says, _)| words_are(detail, says));
    known.map_or(NOT_RUN, |(_, why)| why)
}

/// Refusals whose own words stand first, or are all there is, by how they
/// begin. The steps for a window, a menu and a paste come from
/// `deskhawk_core::place`, `deskhawk_core::menu` and `deskhawk_scene::paste`.
const REFUSALS: &[(&str, &str)] = &[
    ("the window is minimized", "the window is minimized"),
    ("the window is maximized", "the window is maximized"),
    (
        "the app does not let this window be",
        "the window does not allow that",
    ),
    (
        "only a window that `windows` lists",
        "that window cannot be used",
    ),
    ("this call has run for", "the call would take too long"),
    ("more than one menu is open", "more than one menu is open"),
    (
        "the program did not say which shortcut",
        "it could close the window",
    ),
    ("which shortcut", "it could close the window"),
    ("this is a password field", "it is a password field"),
    (
        "it cannot be told whether the focus is in a password field",
        "it could be a password field",
    ),
    (
        "this field does not have the keyboard focus",
        "the field does not have the keyboard",
    ),
    ("no window has the keyboard", "no window has the keyboard"),
    (
        "the element's window is not in front",
        "its window is not in front",
    ),
    (
        "what is on the clipboard now could not be put back whole",
        "what you copied could not be kept",
    ),
    (
        "nothing was pasted",
        "another program changed the clipboard",
    ),
    (
        "a question of DeskHawk's is open at the PC",
        "a question waits for your answer",
    ),
];

/// Does the text begin with these words, as whole ones?
fn words_are(text: &str, words: &str) -> bool {
    text.strip_prefix(words)
        .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
}

/// What follows a name in quotes at the start of an error of a menu step. No
/// name has a double quote in it there.
fn after_name(text: &str) -> Option<&str> {
    let (_, rest) = text.strip_prefix('"')?.split_once('"')?;
    rest.strip_prefix(' ')
}

/// `640,360` or `800x600`.
fn is_numbers(word: &str) -> bool {
    word.starts_with(|c: char| c == '-' || c.is_ascii_digit())
        && word
            .chars()
            .all(|c| c.is_ascii_digit() || "-,x".contains(c))
}

/// Why a paste, an `open` or a step for a window did not run or did not work,
/// where the code of the error says too little. As in [`refusal`], only the engine's own
/// words choose a sentence.
fn cause(echo: &str, error: Option<ErrorCode>, detail: &str) -> Option<&'static str> {
    let kind = echo.split(' ').next().unwrap_or("");
    // Behind the menu that an error is about: an item, or the bar itself.
    let menu = || after_name(detail).or(detail.strip_prefix("the menu bar "));
    let says = |words: &str| menu().is_some_and(|rest| words_are(rest, words));
    Some(match (kind, error?) {
        ("paste" | "type", ErrorCode::Invalid) => {
            let long = detail
                .strip_prefix("the text is ")
                .and_then(|rest| rest.split_once(' '))
                .is_some_and(|(n, rest)| is_numbers(n) && words_are(rest, "characters long"));
            match detail {
                _ if long => "the text is too long",
                "there is no text to paste" => "there is no text to paste",
                _ => return None,
            }
        }
        ("open", ErrorCode::Invalid)
            if detail.split_once(' ').is_some_and(|(n, rest)| {
                is_numbers(n) && words_are(rest, "programs have this name")
            }) =>
        {
            "more than one program has this name"
        }
        ("menu", ErrorCode::Invalid) if says("opens a menu") => "it opens another menu",
        ("menu", ErrorCode::NotFound) if says("shows no") => "the menu item is not there",
        ("menu", ErrorCode::NotFound) if says("opens no menu") => "the item opens no menu",
        ("menu", ErrorCode::NotFound)
            if detail.starts_with("the window shows no menu bar")
                || detail.starts_with("no menu bar was found") =>
        {
            "the window has no menu bar"
        }
        ("menu", ErrorCode::StaleRef) if says("changed while it was being read") => {
            "the menu changed"
        }
        ("menu" | "move" | "resize" | "maximize" | "minimize" | "restore", ErrorCode::Timeout)
            if detail.starts_with("the program of this window does not answer") =>
        {
            "the program does not answer"
        }
        _ => return None,
    })
}

/// Where the window of a step stands now, from the engine's words for it:
/// `from normal [10,20 300x200] to maximized [0,0 1920x1040]`, or where it was
/// all along when nothing had changed. `None` when it is minimized, or when the
/// system does not tell.
fn stands_now(detail: &str) -> Option<Rect> {
    let mut now = None;
    for part in detail.split("; ") {
        if now.is_none() {
            let same = "the system was asked, and nothing had changed after ";
            let to = part
                .strip_prefix("from ")
                .and_then(|p| p.rsplit_once(" to "))
                .or_else(|| part.strip_prefix(same)?.split_once(" s: "));
            if let Some((_, to)) = to {
                now = Some(rect_of(to.split_once(' ')?.1)?);
            }
            continue;
        }
        // The engine moved it back to where its title bar shows.
        let back = [
            ", so it was moved back to ",
            ", and moving it back left it at ",
        ];
        let back = back.iter().find_map(|words| part.split_once(words));
        if let Some((_, back)) = back.filter(|_| part.starts_with("less than ")) {
            now = Some(rect_of(back)?);
        } else if part.starts_with("it was asked to come back")
            || part.starts_with("its program does not answer")
        {
            return None;
        }
    }
    now
}

/// `[10,20 300x200]`.
fn rect_of(text: &str) -> Option<Rect> {
    let (at, size) = text.strip_prefix('[')?.strip_suffix(']')?.split_once(' ')?;
    let ((x, y), (w, h)) = (at.split_once(',')?, size.split_once('x')?);
    let n = |n: &str| n.parse::<i32>().ok();
    let rect = Rect::new(n(x)?, n(y)?, n(w)?, n(h)?);
    (!rect.is_empty()).then_some(rect)
}

/// The line of a stop. Only a person may resume, so it says how.
const STOPPED: &str = "Stopped: to continue, run deskhawk resume";

/// Why a step did not run or did not work, for the badge.
#[derive(Debug, PartialEq, Eq)]
struct Reason {
    state: State,
    text: String,
}

/// The reason in words of the tool, with the control the step acted on, if it
/// is known.
fn reason(ending: &Ending, control: Option<&str>) -> Reason {
    let not_there = || {
        let what = control.unwrap_or(match ending.aim {
            Aim::Control => "the control",
            Aim::Opened => "what it opens",
            Aim::Point | Aim::Window => "the window",
        });
        format!("{what} is not there")
    };
    let refused = ending.effect == Effect::Refused;
    // The badge is away from the control, so it names it where it can.
    let (mut why, joins) = match ending.error {
        _ if ending.cause.is_some() => (ending.cause.unwrap_or_default().into(), ""),
        Some(ErrorCode::Stopped) => {
            return Reason {
                state: State::Stopped,
                text: STOPPED.into(),
            }
        }
        Some(ErrorCode::Paused) => {
            return Reason {
                state: State::Paused,
                text: "Paused: you are using the PC".into(),
            }
        }
        Some(ErrorCode::StaleRef) => (
            format!("{} is not there", control.unwrap_or("the control")),
            "",
        ),
        Some(ErrorCode::NotFound) => (not_there(), ""),
        Some(ErrorCode::Timeout) => ("it took too long".into(), " for "),
        Some(ErrorCode::NoAccess) => ("the system does not allow it".into(), " for "),
        Some(ErrorCode::OutOfScope) => ("outside the app limit".into(), ""),
        Some(ErrorCode::Unsupported) => ("not available here".into(), " for "),
        Some(ErrorCode::Invalid) => ("the step is not valid".into(), " for "),
        Some(ErrorCode::Os) => ("a system error".into(), " at "),
        Some(ErrorCode::Refused) | None if refused => (ending.refusal.into(), ""),
        // It began, and then something spoke against it.
        Some(ErrorCode::Refused) if ending.refusal != NOT_RUN => (ending.refusal.into(), ""),
        Some(ErrorCode::Refused) | None => (
            format!("{} did not work", control.unwrap_or("the step")),
            "",
        ),
    };
    if let Some(control) = control.filter(|_| !refused && !joins.is_empty()) {
        why = format!("{why}{joins}{control}");
    }
    let (state, word) = if refused {
        (State::Refused, "Refused")
    } else {
        (State::Error, "Failed")
    };
    Reason {
        state,
        text: format!("{word}: {why}"),
    }
}

/// A control by its name, or by its role if it has none.
fn called(name: &str, role: &str) -> Option<String> {
    label(name).or_else(|| quoted(role).map(|role| format!("a {role}")))
}

/// The app limit in a few words, for the badge. `None` without one.
pub fn limit_note(allowed: &Allowed) -> Option<String> {
    let apps = match allowed {
        Allowed::Every => return None,
        Allowed::Unreadable(_) => return Some("No app allowed".into()),
        Allowed::Apps(apps) => apps,
    };
    let name = |app: &String| {
        // An app can be given any name, also one that reads like words of
        // the tool. A single plain word cannot.
        let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        if app.is_empty() || !app.chars().all(plain) {
            return quoted_to(app, WHO_CHARS).unwrap_or_else(|| "an app".into());
        }
        let app = one_line(app, WHO_CHARS);
        let mut letters = app.chars();
        let first = letters.next().map(|c| c.to_uppercase().to_string());
        first.unwrap_or_default() + letters.as_str()
    };
    Some(match apps.len() {
        0 => "No app allowed".into(),
        1 | 2 => {
            let names: Vec<String> = apps.iter().map(name).collect();
            format!("{} only", names.join(" and "))
        }
        n => format!("{n} apps only"),
    })
}

/// How the person stops everything, given whether the stop key works.
fn stop_hint(key_works: bool) -> String {
    if key_works {
        format!("{} stops", format::STOP_KEY)
    } else {
        "Stop: tray icon".into()
    }
}

// ---------------------------------------------------------------- picture

/// What goes on the screen for one step. It holds no secret: it is made from
/// the notice before it leaves the acting thread.
#[derive(Clone, Debug, PartialEq, Eq)]
struct View {
    state: State,
    text: String,
    /// What it did, for the badge once it has ended.
    past: String,
    /// It acts on a control or at a point, whether or not it is known where
    /// that is.
    aims: bool,
    at: Option<(i32, i32)>,
    outline: Option<Rect>,
    motion: Motion,
    /// The keys it presses, as caps, when they may be shown.
    keys: Option<String>,
    /// It puts text into a control.
    writes: bool,
    /// It gives a whole window another place or size.
    arranges: bool,
    /// The control the step acts on, for the words on why it did not work.
    control: Option<String>,
    /// The ref and the name of the control whose value may be shown once it was
    /// read back.
    typed_into: Option<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    None,
    /// So many presses, of the right button or another one. Shown only when
    /// the click goes out: see [`Show::click`].
    Click(u32, bool),
    Drag(i32, i32),
    Scroll(i32, i32),
}

/// Where the pointer rests for a step that sends no input to a point of the
/// control: inside the right edge, so that it does not cover the name, or
/// inside the left edge while text is written. In a small control it goes no
/// further than the middle.
fn rest(rect: Rect, writes: bool) -> (i32, i32) {
    let (middle, y) = rect.center();
    let x = if writes {
        rect.x.saturating_add(WRITING_INSIDE).min(middle)
    } else {
        let right = rect.x.saturating_add(rect.w);
        right.saturating_sub(TIP_INSIDE).max(middle)
    };
    (x, y)
}

impl View {
    fn of(notice: &StepNotice) -> Self {
        let step = &notice.step;
        let on_control = match step {
            Step::Click { target, .. }
            | Step::Hover { target }
            | Step::Scroll { target, .. }
            | Step::Drag { from: target, .. } => matches!(target, Target::Ref(_)),
            Step::Invoke { .. }
            | Step::Set { .. }
            | Step::Toggle { .. }
            | Step::Select { .. }
            | Step::Expand { .. }
            | Step::Type { .. }
            | Step::Paste { .. } => true,
            _ => false,
        };
        // These act by themselves, so no pointer goes there, and no step waits
        // for one.
        let arranges = matches!(step, Step::Arrange { .. });
        let whole = arranges || matches!(step, Step::Menu { .. });
        let place = notice.place.filter(|rect| !rect.is_empty());
        let aims = on_control
            || matches!(
                step,
                Step::Click { .. } | Step::Hover { .. } | Step::Scroll { .. } | Step::Drag { .. }
            );
        let writes = matches!(
            step,
            Step::Type { .. } | Step::Set { .. } | Step::Paste { .. }
        );
        let (text, past) = if writes && notice.secret {
            let line = unread_line_of(notice);
            (unread(&line), unread(&past(&line)))
        } else {
            let line = line_of(notice);
            let past = past(&line);
            (line, past)
        };
        // Of a drag from one control to another it is not known which of them
        // was not there.
        let two = matches!(
            step,
            Step::Drag {
                to: Target::Ref(_),
                ..
            }
        );
        Self {
            state: match step {
                Step::Wait { .. } | Step::WaitFor { .. } => State::Waiting,
                _ => State::Acting,
            },
            past,
            text,
            aims,
            // Real input goes to the middle of the place the engine reports,
            // and there the pointer and its click have to be.
            at: place.filter(|_| aims).map(|rect| match step {
                Step::Invoke { .. }
                | Step::Set { .. }
                | Step::Toggle { .. }
                | Step::Select { .. }
                | Step::Expand { .. }
                | Step::Type { .. }
                | Step::Paste { .. } => rest(rect, writes),
                _ => rect.center(),
            }),
            outline: place.filter(|_| on_control || whole),
            motion: match step {
                Step::Click { button, count, .. } => {
                    Motion::Click((*count).into(), *button == MouseButton::Right)
                }
                Step::Scroll { dx, dy, .. } => Motion::Scroll(*dx, *dy),
                Step::Drag { .. } => match notice.to.map(|rect| rect.center()) {
                    Some((x, y)) => Motion::Drag(x, y),
                    None => Motion::None,
                },
                _ => Motion::None,
            },
            keys: match step {
                Step::Key { chord } | Step::Hold { chord, .. } => shown_keys(notice, chord),
                _ => None,
            },
            writes,
            arranges,
            control: called(&notice.name, &notice.role)
                .filter(|_| (on_control && !two) || arranges),
            typed_into: match step {
                Step::Set { target, .. } => Some(target.clone()),
                Step::Type { into, .. } | Step::Paste { into, .. } => into.clone(),
                _ => None,
            }
            .filter(|_| !notice.secret && !names_a_secret(&notice.name))
            .map(|r| (r, notice.name.clone())),
        }
    }

    /// Without what lies outside the area of all monitors. An app can say
    /// that a control is anywhere, and nothing can be shown there.
    fn within(mut self, area: Option<Rect>) -> Self {
        let on = |(x, y): &(i32, i32)| area.is_none_or(|area| area.contains(*x, *y));
        self.outline = self
            .outline
            .filter(|rect| area.is_none_or(|area| area.meets(rect)));
        // Of a control that reaches over the edge the middle can still show.
        let middle = || self.outline.map(|rect| rect.center());
        self.at = self
            .at
            .and_then(|at| Some(at).filter(on).or_else(|| middle().filter(on)));
        if self.at.is_none() {
            // The pointer does not go there, so it must not press or drag
            // where it happens to be.
            self.motion = Motion::None;
        }
        if let Motion::Drag(x, y) = self.motion {
            if !on(&(x, y)) {
                self.motion = Motion::None;
            }
        }
        self
    }
}

/// A step that is running, as far as the screen knows.
struct Running {
    /// The thread it runs on: several callers can act at once.
    by: ThreadId,
    who: String,
    since: Instant,
    view: View,
}

/// How a step ended, as far as presence needs it. It is made on the thread
/// that acts, and holds nothing more of the result than can be shown.
#[derive(Debug)]
struct Ending {
    effect: Effect,
    error: Option<ErrorCode>,
    aim: Aim,
    refusal: &'static str,
    /// Why, where the code says too little: see [`cause`].
    cause: Option<&'static str>,
    /// Where the window of a step for a whole one stands now.
    stands: Option<Rect>,
    /// The end of the new value of the control the step wrote to, as the
    /// engine read it. The engine reports none of a password field.
    value: Option<String>,
}

impl Ending {
    /// `into`: the ref of the control whose value may be shown.
    fn of(result: &StepResult, into: Option<&str>) -> Self {
        let value = |change: &Change| match &change.kind {
            ChangeKind::ElementChanged {
                r, name, field, to, ..
            } if field == "value" && Some(r.as_str()) == into && !names_a_secret(name) => {
                Some(to.clone())
            }
            _ => None,
        };
        // The end of a value that was cut is not what the field ends with.
        let whole = |value: &String| value.encode_utf16().count() < VALUE_READ;
        Self {
            effect: result.effect,
            error: result.error,
            aim: aim_of(&result.step),
            refusal: refusal(&result.detail),
            cause: cause(&result.step, result.error, &result.detail),
            stands: stands_now(&result.detail),
            value: result
                .changes
                .iter()
                .rev()
                .find_map(value)
                .filter(whole)
                .and_then(|value| value_text(&value)),
        }
    }
}

/// Did the step put its text there, and nothing else? An app that comes to the
/// keys of a paste late pastes what the person had copied before, and the
/// engine reads that from the field like any other value. A paste that is
/// confirmed can have that warning too, or one about the clipboard, and a `set`
/// one that the app was not done. One without a word beside it has none.
fn put_only_its_text(result: &StepResult) -> bool {
    result.effect == Effect::Confirmed && result.detail.is_empty()
}

/// What the control a step typed into says now, if the engine read it. Only of
/// a step that is confirmed it is said that the control `is` so: of any other
/// it is no more than what was read.
fn says_now(name: &str, value: &str, outcome: Outcome) -> Option<String> {
    let value = quoted_to(value, usize::MAX)?;
    Some(match label_to(name, NAME_CHARS_SHORT) {
        Some(name) if outcome == Outcome::Confirmed => format!("{name} is {value}"),
        Some(name) => format!("{name} reads {value}"),
        None => format!("the control reads {value}"),
    })
}

/// How the last step ended, until the badge says so.
struct Done {
    who: String,
    text: String,
    at: Instant,
    /// A refusal of another caller has its time first.
    put_off: bool,
}

/// What is on the screen. Every method is given the time, so the tests need
/// no clock.
struct Show {
    screen: Box<dyn Screen>,
    /// The app limit in a few words, asked again for every badge.
    note: Box<dyn Fn() -> Option<String> + Send>,
    /// How the person stops everything, asked again for every badge too.
    stop_hint: Box<dyn Fn() -> String + Send>,
    /// One step of each caller that acts, in the order they began. The last
    /// one is on the screen.
    running: Vec<Running>,
    /// Whose step did not run or work, by name, and until when the badge says
    /// why. No other caller's step takes the words away before that. Then the
    /// badge says what the step that runs does. Every command of a program is
    /// a connection of its own, so only the name says that a caller goes on.
    told: Option<(String, Instant)>,
    /// How the last step ended, when no other one ran.
    done: Option<Done>,
    /// When the last step began or ended, until the badge is gone.
    last: Option<Instant>,
    /// Pointer, outline and key caps are gone.
    quiet: bool,
    outlined: bool,
    /// Key caps were shown and not taken away. They also go by themselves.
    capped: bool,
    /// An outline or the mark of how a step ended is on the screen.
    marked: bool,
    /// The pointer is on the screen.
    pointing: bool,
    /// The step that the pointer was sent to last, while it is there.
    aimed: Option<ThreadId>,
    /// The step for which the pointer has its writing form.
    writing: Option<ThreadId>,
    stopped: bool,
    /// Who the badge names.
    who: String,
    /// Who the pointer names: whose step moved it last.
    pointed: String,
    tray: Option<(State, String)>,
}

impl Show {
    fn new(
        screen: Box<dyn Screen>,
        note: Box<dyn Fn() -> Option<String> + Send>,
        stop_hint: Box<dyn Fn() -> String + Send>,
        stopped: bool,
    ) -> Self {
        let mut show = Self {
            screen,
            note,
            stop_hint,
            running: Vec::new(),
            told: None,
            done: None,
            last: None,
            quiet: true,
            outlined: false,
            capped: false,
            marked: false,
            pointing: false,
            aimed: None,
            writing: None,
            stopped,
            who: String::new(),
            pointed: String::new(),
            tray: None,
        };
        show.icon(State::Idle);
        show
    }

    /// Bring the tray icon in line with the state. A stop outlasts all else.
    fn icon(&mut self, state: State) {
        let state = if self.stopped { State::Stopped } else { state };
        let tip = match state {
            State::Idle => "DeskHawk: idle".to_string(),
            State::Acting => format!("DeskHawk: {} is acting", self.who),
            State::Waiting => format!("DeskHawk: {} is waiting", self.who),
            State::Paused => "DeskHawk: paused, you are using the PC".to_string(),
            State::Stopped => "DeskHawk: stopped".to_string(),
            State::Error => "DeskHawk: a step did not work".to_string(),
            State::Refused => "DeskHawk: a step was refused".to_string(),
        };
        let icon = Some((state, tip));
        if self.tray != icon {
            self.tray = icon.clone();
            self.screen.tray(icon);
        }
    }

    /// Say it on the badge. After a stop nothing else is said.
    fn badge(&mut self, state: State, text: String) {
        let (state, text, stop_hint) = if self.stopped {
            (State::Stopped, STOPPED.into(), String::new())
        } else if state == State::Stopped {
            (state, text, String::new())
        } else {
            (state, text, (self.stop_hint)())
        };
        // What says that a text is not shown must not be cut for the limit.
        let note = if text.ends_with(UNREAD) {
            None
        } else {
            (self.note)()
        };
        // The last caller is not who stopped the engine.
        let who = match state {
            State::Stopped => String::new(),
            _ => self.who.clone(),
        };
        self.screen.badge(Badge {
            state,
            who,
            text,
            note: note.unwrap_or_default(),
            stop_hint,
        });
        self.icon(state);
    }

    fn begin(&mut self, by: ThreadId, who: String, view: View, now: Instant) {
        // A step can still begin before the engine knows of the stop. It is
        // refused then.
        if self.stopped {
            return;
        }
        // A caller runs one step at a time: one still here never reported
        // its end.
        self.running.retain(|running| running.by != by);
        self.last = Some(now);
        self.quiet = false;
        self.done = None;
        let view = view.within(self.screen.area());
        self.aim(by, &who, &view);
        match view.motion {
            // It can still be a while until the click goes out, or it never
            // does.
            Motion::None | Motion::Click(..) => {}
            Motion::Drag(x, y) => self.screen.pointer_drag_to(x, y),
            Motion::Scroll(dx, dy) => self.screen.pointer_scroll(dx, dy),
        }
        self.caps(&view);
        let told = |(whose, until): &(String, Instant)| *whose != who && now < *until;
        if !self.told.as_ref().is_some_and(told) {
            self.told = None;
            self.badge(view.state, view.text.clone());
        }
        self.running.push(Running {
            by,
            who,
            since: now,
            view,
        });
    }

    /// The click of the step of this thread goes out now: show its ring, once.
    /// The ring is drawn at the pointer, so there is none for a step that is
    /// not the one on the screen. Nor is there one while the pointer is still
    /// where a later step had it: a refusal in the badge keeps the earlier one
    /// from coming back when the later one ends.
    fn click(&mut self, by: ThreadId) {
        if self.aimed != Some(by) {
            return;
        }
        let Some(running) = self.running.last_mut().filter(|running| running.by == by) else {
            return;
        };
        if let Motion::Click(count, right) = running.view.motion {
            running.view.motion = Motion::None;
            self.screen.pointer_clicks(count, right);
        }
    }

    /// Name who acts, and put pointer and outline where the step acts. The
    /// pointer has the name and the form of the step it stands at. Where a
    /// step acts at a place that is not known, or belongs to another caller
    /// than the pointer, the pointer would mark the wrong control, so it goes.
    ///
    /// The order of the calls counts. The overlay takes a pointer that writes
    /// off the text when the outline comes around the point it was sent to, so
    /// the outline is last. Each `pointer_label` makes a name count as new and
    /// stay for longer, so it is sent only when the caller is another one.
    fn aim(&mut self, by: ThreadId, who: &str, view: &View) {
        self.who = who.to_string();
        if let Some((x, y)) = view.at {
            if self.pointed != who {
                self.screen.pointer_label(who);
                self.pointed = who.to_string();
            }
            self.screen.pointer_to(x, y);
            self.pointing = true;
            self.aimed = Some(by);
            self.write(view.writes.then_some(by));
        } else if view.aims || self.pointed != who {
            self.unpoint();
        }
        if let Some(rect) = view.outline {
            self.screen.outline(rect);
            self.marked = true;
        } else if self.outlined || (self.marked && view.aims && view.at.is_none()) {
            self.unmark();
        }
        self.outlined = view.outline.is_some();
    }

    /// The window of the step on the screen went to this place. The outline
    /// goes there too. With no place there is nothing to mark: the window is
    /// minimized, or nobody knows where it is.
    fn arranged(&mut self, now: Option<Rect>) {
        let area = self.screen.area();
        match now.filter(|now| area.is_none_or(|area| area.meets(now))) {
            Some(now) => {
                self.screen.outline(now);
                self.outlined = true;
                self.marked = true;
            }
            None if self.marked => self.unmark(),
            None => {}
        }
    }

    /// Give the pointer its writing form for the step of this thread, or take
    /// it away.
    fn write(&mut self, by: Option<ThreadId>) {
        let before = std::mem::replace(&mut self.writing, by);
        if before.is_some() != by.is_some() {
            self.screen.pointer_writing(by.is_some());
        }
    }

    /// Take the pointer away, if it is there.
    fn unpoint(&mut self) {
        self.aimed = None;
        if std::mem::take(&mut self.pointing) {
            self.write(None);
            self.screen.pointer_hide();
        }
    }

    /// Take the outline, or the mark it left, away.
    fn unmark(&mut self) {
        self.outlined = false;
        self.marked = false;
        self.screen.outline_hide();
    }

    /// Show the keys of a step, or take those of the one before away.
    fn caps(&mut self, view: &View) {
        match &view.keys {
            Some(chord) => self.screen.keys(chord),
            None if self.capped => self.screen.keys_hide(),
            None => {}
        }
        self.capped = view.keys.is_some();
    }

    /// Go back to the step that began last of those still running, if any.
    /// Its click is not shown a second time.
    fn fall_back(&mut self) {
        let Some(running) = self.running.last() else {
            return;
        };
        // A monitor can have gone since the step began.
        let mut view = running.view.clone().within(self.screen.area());
        // A drag has left the place where it began.
        if let Motion::Drag(x, y) = view.motion {
            view.at = Some((x, y));
        }
        let (by, who) = (running.by, running.who.clone());
        self.aim(by, &who, &view);
        self.caps(&view);
        self.told = None;
        self.badge(view.state, view.text);
    }

    fn end(&mut self, by: ThreadId, who: String, ending: Ending, now: Instant) {
        // The form belongs to the step, whatever its end is.
        if self.writing == Some(by) {
            self.write(None);
        }
        let Some(outcome) = outcome_of(ending.effect).filter(|_| !self.stopped) else {
            return;
        };
        let at = self.running.iter().position(|running| running.by == by);
        let on_screen = at.is_some_and(|at| at + 1 == self.running.len());
        let ended = at.map(|at| self.running.remove(at)).map(|ended| ended.view);
        let bad = matches!(ending.effect, Effect::Refused | Effect::Failed);
        let why = bad.then(|| {
            let control = ended.as_ref().and_then(|view| view.control.as_deref());
            reason(&ending, control)
        });
        let says = ended.as_ref().and_then(|view| {
            let (_, name) = view.typed_into.as_ref()?;
            says_now(name, ending.value.as_deref()?, outcome)
        });
        if on_screen {
            let went = matches!(outcome, Outcome::Confirmed | Outcome::Unverified);
            if went && ended.as_ref().is_some_and(|view| view.arranges) {
                self.arranged(ending.stands);
            }
            if std::mem::take(&mut self.outlined) {
                self.screen.outline_end(outcome);
            }
            // While the badge says why another step did not work, it goes on
            // saying so.
            if self.told.is_none() {
                self.fall_back();
            }
        }
        if self.running.is_empty() || on_screen {
            self.last = Some(now);
            self.quiet = false;
        }
        if let Some(view) = ended.as_ref().filter(|_| self.running.is_empty()) {
            let word = match outcome {
                Outcome::Confirmed => Some("Confirmed"),
                Outcome::NoChange => Some("No change"),
                Outcome::Unverified => Some("Not verified"),
                Outcome::Refused | Outcome::Failed => None,
            };
            let what = says.unwrap_or_else(|| view.past.clone());
            let soon = now + GRACE;
            let told = self.told.as_ref().map_or(soon, |(_, until)| *until);
            self.done = word.map(|word| Done {
                who: who.clone(),
                text: format!("{word}: {what}"),
                at: soon.max(told),
                put_off: told > soon,
            });
        }
        // Said also while a step of another caller is on the screen.
        if let Some(why) = why {
            // What is marked is not where a step that never began would have
            // acted. A step that still runs keeps its marks.
            let aimed = matches!(ending.aim, Aim::Control | Aim::Point);
            if ended.is_none() && aimed && self.running.is_empty() {
                self.unpoint();
                if self.marked {
                    self.unmark();
                }
            }
            self.last = Some(now);
            self.quiet = false;
            self.done = None;
            // The badge alone: the pointer can be at the step of another
            // caller, and keeps the name of that one.
            self.told = Some((who.clone(), now + QUIET_AFTER));
            self.who = who;
            self.badge(why.state, why.text);
        }
    }

    /// The engine is stopped, whoever stopped it.
    fn stop(&mut self, now: Instant) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        self.running.clear();
        self.told = None;
        self.done = None;
        self.settle();
        self.say_stopped(now);
    }

    /// Say how to go on after a stop, for as long as the badge stays. A host
    /// can also start while a stop is on record.
    fn say_stopped(&mut self, now: Instant) {
        self.last = Some(now);
        self.badge(State::Stopped, STOPPED.into());
    }

    /// Take pointer, outline and key caps away.
    fn settle(&mut self) {
        self.quiet = true;
        self.outlined = false;
        self.capped = false;
        self.marked = false;
        self.pointing = false;
        self.aimed = None;
        self.write(None);
        self.screen.pointer_hide();
        self.screen.outline_hide();
        self.screen.keys_hide();
    }

    /// Do what is due by now.
    fn tick(&mut self, now: Instant) {
        let shown = self.running.last().map(|running| running.by);
        self.running
            .retain(|running| now.duration_since(running.since) < LOST_AFTER);
        if let Some(running) = self.running.last() {
            let told = self.told.as_ref().is_some_and(|(_, until)| now >= *until);
            if told || (Some(running.by) != shown && self.told.is_none()) {
                self.fall_back();
            }
            return;
        }
        self.told.take_if(|(_, until)| now >= *until);
        if let Some(done) = self.done.take_if(|done| now >= done.at) {
            // Nobody acts any more, so the state is the one of rest.
            self.who = done.who;
            self.badge(State::Idle, done.text);
            if done.put_off {
                // The step is over for long. Without a time of its own the
                // line would go as soon as it is there.
                self.last = Some(now);
            }
        }
        let Some(last) = self.last else { return };
        let age = now.duration_since(last);
        if age >= QUIET_AFTER && !self.quiet {
            self.settle();
            self.badge(State::Idle, "Ready".into());
        }
        if age >= HIDE_AFTER {
            self.last = None;
            self.screen.badge_hide();
        }
    }

    /// How long until [`Show::tick`] has something to do, if ever.
    fn due(&self, now: Instant) -> Option<Duration> {
        // The first one began first.
        let at = match (self.running.first(), self.last) {
            (Some(running), _) => {
                let lost = running.since + LOST_AFTER;
                self.told
                    .as_ref()
                    .map_or(lost, |(_, until)| lost.min(*until))
            }
            (None, Some(last)) if self.quiet => last + HIDE_AFTER,
            (None, Some(last)) => {
                let quiet = last + QUIET_AFTER;
                self.done.as_ref().map_or(quiet, |done| quiet.min(done.at))
            }
            (None, None) => return None,
        };
        Some(at.saturating_duration_since(now))
    }
}

/// The mark for the end of a step. A step that was skipped has none.
fn outcome_of(effect: Effect) -> Option<Outcome> {
    Some(match effect {
        Effect::Confirmed => Outcome::Confirmed,
        Effect::NoChange => Outcome::NoChange,
        Effect::Unverified => Outcome::Unverified,
        Effect::Refused => Outcome::Refused,
        Effect::Failed => Outcome::Failed,
        Effect::Skipped => return None,
    })
}

// ---------------------------------------------------------------- threads

#[derive(Debug)]
enum Event {
    Begin {
        by: ThreadId,
        who: String,
        view: View,
        /// Where the time the pointer needs is sent, when the step waits.
        answer: Option<Sender<Duration>>,
    },
    Click(ThreadId),
    End {
        by: ThreadId,
        who: String,
        ending: Ending,
    },
    Stopped,
    /// Can a picture of the screen contain what is drawn?
    Ask(Sender<bool>),
    Quit(Sender<()>),
}

fn draw(mut show: Show, events: Receiver<Event>, health: &Health) {
    loop {
        let next = match show.due(Instant::now()) {
            Some(wait) => events.recv_timeout(wait),
            None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let now = Instant::now();
        health.busy(true);
        if !matches!(next, Ok(Event::Quit(_))) {
            health.check(&*show.screen);
        }
        match next {
            Ok(Event::Begin {
                by,
                who,
                view,
                answer,
            }) => {
                show.begin(by, who, view, now);
                if let Some(answer) = answer {
                    let mut left = Duration::from_millis(show.screen.pointer_eta_ms());
                    // It can have failed at this very step.
                    health.check(&*show.screen);
                    if show.stopped || !health.alive() {
                        left = Duration::ZERO;
                    }
                    let _ = answer.send(left);
                }
            }
            Ok(Event::Click(by)) => show.click(by),
            Ok(Event::End { by, who, ending }) => show.end(by, who, ending, now),
            Ok(Event::Stopped) => show.stop(now),
            Ok(Event::Ask(answer)) => {
                let _ = answer.send(show.screen.in_capture());
            }
            Err(RecvTimeoutError::Timeout) => show.tick(now),
            Ok(Event::Quit(done)) => {
                show.write(None);
                show.screen.clear();
                show.screen.tray(None);
                // The overlay takes its windows and its icon with it.
                drop(show);
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        health.busy(false);
    }
}

thread_local! {
    /// The control that the step on this thread puts text into, until the step
    /// has ended. A step begins and ends on one thread.
    static INTO: RefCell<Option<Written>> = const { RefCell::new(None) };
}

/// The step that puts text into a control.
struct Written {
    field: Field,
    how: How,
    /// The value may be shown, as far as the notice of the step says.
    shows: bool,
    /// How many pastes were remembered when the step began.
    after: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Typed,
    Set,
    /// The text comes from the clipboard: see [`put_only_its_text`].
    Pasted,
}

/// A control that takes text, as far as one can be told from another here.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Field {
    window: Option<u64>,
    /// `None` when the step named no control: then it can be any one of the
    /// window.
    r: Option<String>,
    role: String,
    name: String,
}

impl Field {
    /// The control that a step puts text into, and how.
    fn of(notice: &StepNotice) -> Option<(Self, How)> {
        let (r, how) = match &notice.step {
            Step::Set { target, .. } => (Some(target), How::Set),
            Step::Type { into, .. } => (into.as_ref(), How::Typed),
            Step::Paste { into, .. } => (into.as_ref(), How::Pasted),
            _ => return None,
        };
        let field = Self {
            window: notice.window,
            r: r.cloned(),
            role: notice.role.clone(),
            name: notice.name.clone(),
        };
        Some((field, how))
    }

    /// Can the two be one control? A ref is given once and goes with its
    /// control. An app can build a control anew, which then has another ref,
    /// so one of the same window with the same role and name counts as the
    /// same.
    fn can_be(&self, other: &Self) -> bool {
        let (Some(a), Some(b)) = (&self.r, &other.r) else {
            return self.can_share_window(other);
        };
        let alike = self.role == other.role && self.name == other.name;
        a == b || alike && self.can_share_window(other)
    }

    fn can_share_window(&self, other: &Self) -> bool {
        self.window.is_none() || other.window.is_none() || self.window == other.window
    }
}

/// The fields that can hold what the person had copied, because a paste into
/// them was not confirmed or had a warning: the app can come to its keys at any
/// time later. No step shows a value of one of them. A `set` replaces the whole
/// text, so one that is confirmed takes its field out.
#[derive(Default)]
struct LatePastes {
    /// The oldest first, at most [`LATE_PASTES`].
    fields: Vec<LatePaste>,
    /// How many were ever remembered.
    count: u64,
    /// One was pushed out by a newer one, and its window can still be there.
    /// It is not known any more which field that was, so no value is shown.
    lost: bool,
}

struct LatePaste {
    field: Field,
    /// Its number, counted by [`LatePastes::count`].
    number: u64,
    /// The engine said that the window closed. It says so also of one that is
    /// only hidden, so the field is kept until its place is needed.
    closed: bool,
}

impl LatePastes {
    fn hides(&self, field: &Field) -> bool {
        self.lost || self.fields.iter().any(|late| late.field.can_be(field))
    }

    /// Can the title of this window hold what was pasted late? An app can name
    /// its window after the text in it.
    fn hides_title(&self, window: Option<u64>) -> bool {
        let same = |late: &LatePaste| {
            late.field.window.is_none() || window.is_none() || late.field.window == window
        };
        self.lost || self.fields.iter().any(same)
    }

    /// The step begins. Its window is there, whatever was said of it before.
    fn begins(&mut self, window: Option<u64>) {
        for late in &mut self.fields {
            late.closed &= late.field.window != window;
        }
    }

    /// The step has ended. May the value of its control be shown?
    fn ends(&mut self, into: Option<&Written>, result: &StepResult) -> bool {
        let mut shows = false;
        if let Some(into) = into {
            let clean = put_only_its_text(result);
            shows = into.shows && !self.hides(&into.field) && (clean || into.how != How::Pasted);
            match into.how {
                How::Pasted if !clean => self.remember(&into.field, result.effect),
                How::Set if clean => self.forget(into),
                _ => {}
            }
        }
        for change in &result.changes {
            let closed = match change.kind {
                ChangeKind::WindowClosed { .. } => true,
                ChangeKind::WindowOpened { .. } => false,
                _ => continue,
            };
            for late in &mut self.fields {
                if late.field.window == Some(change.window) {
                    late.closed = closed;
                }
            }
        }
        shows
    }

    fn remember(&mut self, field: &Field, effect: Effect) {
        let mut field = field.clone();
        if field.r.is_none() {
            // No window had the keyboard, so nothing was pasted anywhere.
            if field.window.is_none() && effect == Effect::Refused {
                return;
            }
            // It is for the whole window: see [`Field::r`].
            field.role.clear();
            field.name.clear();
        }
        self.fields.retain(|late| late.field != field);
        if self.fields.len() >= LATE_PASTES {
            let closed = self.fields.iter().position(|late| late.closed);
            self.lost |= closed.is_none();
            self.fields.remove(closed.unwrap_or(0));
        }
        self.count += 1;
        self.fields.push(LatePaste {
            field,
            number: self.count,
            closed: false,
        });
    }

    /// The whole text of this very control was replaced. A paste that ended
    /// after the `set` began can still come after it, and one that named no
    /// control can have gone to another one.
    fn forget(&mut self, set: &Written) {
        self.fields
            .retain(|late| late.number > set.after || late.field.r != set.field.r);
    }
}

/// The notice of a step for a whole window without the title of it, also
/// without the one the agent gave: it can have read it. `None` for any other
/// step.
fn without_title(notice: &StepNotice) -> Option<StepNotice> {
    let mut untitled = notice.clone();
    match &mut untitled.step {
        Step::Focus { window } | Step::Arrange { window, .. } | Step::Menu { window, .. } => {
            *window = WindowSel::Focused;
        }
        _ => return None,
    }
    untitled.name.clear();
    Some(untitled)
}

/// The watcher the engine gets.
struct Presenter {
    events: SyncSender<Event>,
    health: Arc<Health>,
    /// The longest one step waits for the pointer; zero for never.
    most: Duration,
    /// Steps of several callers can run at once.
    late: Mutex<LatePastes>,
}

impl Presenter {
    fn late(&self) -> MutexGuard<'_, LatePastes> {
        self.late.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl StepWatcher for Presenter {
    fn begins(&self, notice: &StepNotice) {
        if let Some(held) = HELD.take() {
            held.tell();
        }
        let untitled = without_title(notice).filter(|_| self.late().hides_title(notice.window));
        let view = View::of(untitled.as_ref().unwrap_or(notice));
        let pasted = matches!(notice.step, Step::Paste { .. });
        INTO.set({
            let mut late = self.late();
            late.begins(notice.window);
            Field::of(notice).map(|(field, how)| Written {
                shows: view.typed_into.is_some() && !late.hides(&field),
                field,
                how,
                after: late.count,
            })
        });
        // A paste is not held up for the drawing.
        let shows = view.at.is_some() && !pasted;
        let waits = !self.holds_at_most().is_zero() && shows;
        let (answer, arrives) = if waits {
            let (answer, arrives) = mpsc::channel();
            (Some(answer), Some(arrives))
        } else {
            (None, None)
        };
        let begun = Instant::now();
        let event = Event::Begin {
            by: std::thread::current().id(),
            who: who_now(),
            view,
            answer,
        };
        let sent = self.health.send(&self.events, event);
        // One that is found to hang now does not answer either.
        let Some(arrives) = arrives.filter(|_| sent && self.health.alive()) else {
            return;
        };
        match arrives.recv_timeout(self.most) {
            Ok(needs) => {
                std::thread::sleep(needs.min(self.most.saturating_sub(begun.elapsed())));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => self.health.died(),
        }
    }

    fn holds_at_most(&self) -> Duration {
        // No step waits for a pointer that is not drawn any more.
        if self.health.alive() {
            self.most
        } else {
            Duration::ZERO
        }
    }

    /// The click goes out as soon as this returns: the last looks are made, and
    /// its modifiers can be down. So it waits for nothing, not for the pointer
    /// and not for the drawing, and hands the request on or drops it. That the
    /// drawing has stopped is not told from here either, because telling it
    /// writes to the log: the end of the step finds it out.
    ///
    /// The ring is at the pointer, which was sent to the control when the step
    /// began, and says how many presses the notice had.
    fn clicks(&self, _at: (i32, i32)) {
        if self.health.alive() {
            let click = Event::Click(std::thread::current().id());
            let _ = self.events.try_send(click);
        }
    }

    fn ends(&self, result: &StepResult) {
        // The value goes no further than here when it may not be shown.
        let into = INTO.take();
        let shows = self.late().ends(into.as_ref(), result);
        let into = into.filter(|_| shows).and_then(|into| into.field.r);
        let ending = Ending::of(result, into.as_deref());
        let opens = ending.aim == Aim::Opened;
        if let Some(held) = HELD.take() {
            held.tell();
        }
        // After these the host looks for a program with that name.
        let may_go_on = matches!(
            ending.error,
            Some(
                ErrorCode::NotFound
                    | ErrorCode::Refused
                    | ErrorCode::Invalid
                    | ErrorCode::OutOfScope
            )
        );
        let end = Event::End {
            by: std::thread::current().id(),
            who: who_now(),
            ending,
        };
        let asks = result.detail.starts_with(crate::confirm::ASKS_FIRST);
        if (opens && may_go_on || asks) && IN_CALL.get() {
            HELD.set(Some(Held {
                events: self.events.clone(),
                health: self.health.clone(),
                end,
            }));
        } else {
            self.health.send(&self.events, end);
        }
    }
}

/// Presence while the host runs. Dropping it takes everything off the screen.
pub struct Presence {
    desktop: Arc<dyn Desktop>,
    /// Does the stop key work? What is shown and the report read it.
    stop_key: Arc<AtomicBool>,
    watcher: Arc<Presenter>,
}

impl Presence {
    /// For steps that end before they reach the engine.
    pub fn watcher(&self) -> Arc<dyn StepWatcher> {
        self.watcher.clone()
    }

    /// Bring what is shown in line with the state of the engine: is it
    /// stopped, and does the stop key work, which can change while it runs?
    pub fn follow(&self, status: &deskhawk_core::Status) {
        let works = !format::stop_key_inactive(status);
        self.stop_key.store(works, Ordering::SeqCst);
        if status.state == RunState::Stopped {
            self.stopped();
        }
    }

    /// The engine is stopped. Said more than once it is said once.
    fn stopped(&self) {
        self.watcher
            .health
            .send(&self.watcher.events, Event::Stopped);
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        self.desktop.watch_steps(None);
        self.watcher.health.over.store(true, Ordering::SeqCst);
        // Waited for, but not for long: an icon whose program is gone stays
        // in the notification area until the mouse passes over it.
        let (done, cleared) = mpsc::channel();
        let until = Instant::now() + CLEAR_WAIT;
        let mut quit = Event::Quit(done);
        while let Err(TrySendError::Full(event)) = self.watcher.events.try_send(quit) {
            if Instant::now() >= until {
                return;
            }
            quit = event;
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = cleared.recv_timeout(until.saturating_duration_since(Instant::now()));
    }
}

/// Show the steps of `desktop`, the engine itself, on the screen `starter`
/// makes. Without a screen the host runs on without presence, and the report
/// says so. `note` gives the app limit in a few words. The tray menu's Stop
/// is sent to `on_stop`. `on_death` is called once, when it is first known
/// that the drawing has stopped working.
pub fn start(
    settings: &Settings,
    starter: Option<Starter>,
    desktop: Arc<dyn Desktop>,
    note: Box<dyn Fn() -> Option<String> + Send>,
    on_stop: Sender<()>,
    on_death: Box<dyn Fn() + Send + Sync>,
) -> (Report, Option<Presence>) {
    let Some(starter) = starter else {
        return (Report::off("fake desktop"), None);
    };
    if settings.mode == Mode::Off {
        return (Report::off(settings.source), None);
    }
    let failed = |why: NoScreen| {
        if let NoScreen::Failed(why) = &why {
            crate::warn(&format!("no presence: {}", format::plain(why, 200)));
        }
        (Report::unavailable(&why), None)
    };
    let screen = match starter(settings, on_stop) {
        Ok(screen) => screen,
        Err(why) => return failed(why),
    };
    let status = desktop.status();
    let stop_key = Arc::new(AtomicBool::new(!format::stop_key_inactive(&status)));
    let works = stop_key.clone();
    let hint = Box::new(move || stop_hint(works.load(Ordering::SeqCst)));
    let stopped = status.state == RunState::Stopped;
    let (events, queue) = mpsc::sync_channel(QUEUE);
    let health = Arc::new(Health::new(screen.in_capture(), on_death));
    let asked = Drawing {
        events: events.clone(),
        health: health.clone(),
    };
    let known = health.clone();
    let drawing = std::thread::Builder::new()
        .name("deskhawk-presence".into())
        .spawn(move || {
            known.busy(true);
            let mut show = Show::new(screen, note, hint, stopped);
            if stopped {
                show.say_stopped(Instant::now());
            }
            known.busy(false);
            draw(show, queue, &known);
        });
    if let Err(e) = drawing {
        return failed(NoScreen::Failed(format!("cannot start a thread: {e}")));
    }
    let presence = Presence {
        desktop: desktop.clone(),
        stop_key: stop_key.clone(),
        watcher: Arc::new(Presenter {
            events,
            health,
            most: settings.pace.most(),
            late: Mutex::default(),
        }),
    };
    if !desktop.watch_steps(Some(presence.watcher())) {
        return failed(NoScreen::Unsupported);
    }
    (Report::shown(settings, asked, stop_key), Some(presence))
}

// ---------------------------------------------------------------- overlay

/// The overlay as the screen, in a build that has the engine.
#[cfg(feature = "engine")]
pub fn overlay(settings: &Settings, on_stop: Sender<()>) -> Result<Box<dyn Screen>, NoScreen> {
    let options = deskhawk_overlay::Options {
        exclude_from_capture: settings.mode != Mode::Record,
        pace: if settings.pace == Pace::Slow {
            3.0
        } else {
            1.0
        },
        on_stop: Some(on_stop),
        ..Default::default()
    };
    match deskhawk_overlay::Overlay::start(options) {
        Ok(overlay) => Ok(Box::new(overlay)),
        Err(deskhawk_overlay::Error::Unsupported) => Err(NoScreen::Unsupported),
        Err(e) => Err(NoScreen::Failed(e.to_string())),
    }
}

#[cfg(not(feature = "engine"))]
pub fn overlay(_settings: &Settings, _on_stop: Sender<()>) -> Result<Box<dyn Screen>, NoScreen> {
    Err(NoScreen::Unsupported)
}

#[cfg(feature = "engine")]
impl From<State> for deskhawk_overlay::State {
    fn from(state: State) -> Self {
        match state {
            State::Idle => Self::Idle,
            State::Acting => Self::Acting,
            State::Waiting => Self::Waiting,
            State::Paused => Self::Paused,
            State::Stopped => Self::Stopped,
            State::Error => Self::Error,
            State::Refused => Self::Refused,
        }
    }
}

#[cfg(feature = "engine")]
impl From<Outcome> for deskhawk_overlay::Outcome {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Confirmed => Self::Confirmed,
            Outcome::NoChange => Self::NoChange,
            Outcome::Unverified => Self::Unverified,
            Outcome::Refused => Self::Refused,
            Outcome::Failed => Self::Failed,
        }
    }
}

#[cfg(feature = "engine")]
impl From<Badge> for deskhawk_overlay::Badge {
    fn from(badge: Badge) -> Self {
        Self {
            state: badge.state.into(),
            who: badge.who,
            text: badge.text,
            note: badge.note,
            stop_hint: badge.stop_hint,
        }
    }
}

/// Can a picture contain the drawing, given what the overlay can do?
#[cfg(feature = "engine")]
fn seen_in_capture(can: &deskhawk_overlay::Capabilities) -> bool {
    !can.capture_exclusion
}

/// A place as the overlay takes it: the left upper corner, then the size.
#[cfg(feature = "engine")]
fn corner_and_size(rect: Rect) -> (i32, i32, i32, i32) {
    (rect.x, rect.y, rect.w, rect.h)
}

#[cfg(feature = "engine")]
impl Screen for deskhawk_overlay::Overlay {
    fn badge(&self, badge: Badge) {
        self.badge(badge.into());
    }
    fn badge_hide(&self) {
        self.badge_hide();
    }
    fn outline(&self, rect: Rect) {
        let (x, y, w, h) = corner_and_size(rect);
        self.outline(x, y, w, h);
    }
    fn outline_end(&self, outcome: Outcome) {
        self.outline_end(outcome.into());
    }
    fn outline_hide(&self) {
        self.outline_hide();
    }
    fn keys(&self, chord: &str) {
        self.keys(chord);
    }
    fn keys_hide(&self) {
        self.caption_hide();
    }
    fn pointer_label(&self, who: &str) {
        self.pointer_label(who);
    }
    fn pointer_to(&self, x: i32, y: i32) {
        self.pointer_to(x, y);
    }
    fn pointer_clicks(&self, count: u32, right: bool) {
        self.pointer_clicks(count, right);
    }
    fn pointer_drag_to(&self, x: i32, y: i32) {
        self.pointer_drag_to(x, y);
    }
    fn pointer_scroll(&self, dx: i32, dy: i32) {
        self.pointer_scroll(dx, dy);
    }
    fn pointer_hide(&self) {
        self.pointer_hide();
    }
    fn pointer_writing(&self, on: bool) {
        self.pointer_writing(on);
    }
    fn pointer_eta_ms(&self) -> u64 {
        self.pointer_eta_ms()
    }
    fn tray(&self, icon: Option<(State, String)>) {
        self.tray(icon.map(|(state, tip)| deskhawk_overlay::Tray {
            state: state.into(),
            tip,
        }));
    }
    fn clear(&self) {
        self.clear();
    }
    #[cfg(windows)]
    fn area(&self) -> Option<Rect> {
        Some(deskhawk_win::virtual_screen())
    }
    fn alive(&self) -> bool {
        self.alive()
    }
    fn in_capture(&self) -> bool {
        seen_in_capture(&self.capabilities())
    }
}

#[cfg(test)]
#[path = "presence_tests.rs"]
pub mod tests;
