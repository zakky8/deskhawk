//! The Yes/No questions that only the person at the PC may answer: how often
//! one may be put, and what counts as a Yes.
//!
//! The box can open while the person types into another window, and the agent
//! chooses the moment. So a Yes needs a pause that typing does not have. On
//! Windows the box is a window of our own (`question/window.rs`), and
//! [`Question`] decides about every key and click in it:
//!
//! - The box opens on No. Enter, Space and Escape say No.
//! - Tab goes to Yes, but only when nothing was pressed for [`REST_MS`], the
//!   opening of the box included. Enter or Space then says Yes, but only
//!   after another such pause. Any other key goes back to No.
//! - A mouse click on Yes counts only after such a pause too.
//! - A Yes that comes from a screen reader or another program, without a key
//!   or a click, counts once the box has been open for that long.
//!
//! On macOS and Linux a program of the system shows the box and tells nothing
//! about keys. There [`yes_twice`] asks a second time, and the text says that
//! a Yes in the first second does not count.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Seek, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use deskhawk_core::{Desktop, Error, ErrorCode, RunState};
use serde_json::{json, Value};

use crate::format::plain;
use crate::private;
use crate::record;

#[cfg(windows)]
#[path = "question/window.rs"]
mod window;
#[cfg(windows)]
pub use window::show;

/// What came of a box: true for a Yes, false for a No or no answer. An error
/// says why no box was shown, so that nobody was asked.
pub type Answer = Result<bool, String>;

/// The pause a Yes needs, in milliseconds.
#[cfg(any(windows, unix, test))]
pub const REST_MS: u64 = 1_000;

// ------------------------------------------------------- what counts as a Yes

/// A key as the box tells them apart.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Tab,
    /// Enter or Space.
    Press,
    /// Escape or Alt+F4.
    Escape,
    /// Every other key: letters, digits, the arrows, Shift and so on.
    Other,
}

/// The key for a virtual-key code of Windows.
#[cfg(any(windows, test))]
pub fn key_of(code: usize, alt: bool) -> Key {
    match code {
        0x09 => Key::Tab,
        0x0D | 0x20 => Key::Press,
        0x1B => Key::Escape,
        0x73 if alt => Key::Escape,
        _ => Key::Other,
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Yes,
    No,
}

/// What happened to the box.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A key went down, or repeats because it is held.
    Key(Key),
    /// A button was pressed: by a click that [`Question::click`] let through,
    /// or by a screen reader or another program.
    Button(Button),
    /// The keyboard focus is on this button now.
    Focus(Button),
    /// The box came to the front, or another window did.
    Front,
    Closed,
    TimeUp,
}

/// One open box. Every time is in milliseconds since it opened.
#[cfg(any(windows, test))]
#[derive(Debug)]
pub struct Question {
    /// How long the box may stay.
    wait: Option<u64>,
    /// The button that has the keyboard.
    on: Button,
    /// When the person last pressed anything here, or the box came to the
    /// front.
    stirred: u64,
}

#[cfg(any(windows, test))]
impl Question {
    pub fn new(wait: Option<u64>) -> Self {
        Self {
            wait,
            on: Button::No,
            stirred: 0,
        }
    }

    pub fn on(&self) -> Button {
        self.on
    }

    fn rested(&self, at: u64) -> bool {
        at.saturating_sub(self.stirred) >= REST_MS
    }

    fn stir(&mut self, at: u64) {
        self.stirred = self.stirred.max(at);
    }

    /// The mouse went down in the box. May the button under it have the
    /// click? No can have every click, so this is asked for Yes.
    pub fn click(&mut self, at: u64) -> bool {
        let rested = self.rested(at);
        self.stir(at);
        rested
    }

    /// The answer, when this event gives one.
    pub fn happens(&mut self, at: u64, event: Event) -> Option<bool> {
        if self.wait.is_some_and(|wait| at >= wait) {
            return Some(false);
        }
        match event {
            Event::Key(Key::Tab) => {
                self.on = if self.on == Button::No && self.rested(at) {
                    Button::Yes
                } else {
                    Button::No
                };
                self.stir(at);
                None
            }
            Event::Key(Key::Press) => Some(self.on == Button::Yes && self.rested(at)),
            Event::Key(Key::Other) | Event::Front => {
                self.on = Button::No;
                self.stir(at);
                None
            }
            Event::Focus(button) => {
                if self.on != button {
                    self.on = button;
                    self.stir(at);
                }
                None
            }
            // Too early it does nothing: the box stays for a later Yes.
            Event::Button(Button::Yes) => (at >= REST_MS).then_some(true),
            Event::Button(Button::No) | Event::Key(Key::Escape) => Some(false),
            Event::Closed | Event::TimeUp => Some(false),
        }
    }
}

/// Milliseconds from `opened` to `then`, both readings of the 32-bit clock of
/// Windows that starts again at 0 after 49 days. 0 when `then` was earlier.
#[cfg(any(windows, test))]
pub fn since(opened: u32, then: u32) -> u64 {
    u64::try_from(then.wrapping_sub(opened) as i32).unwrap_or(0)
}

/// Ask with a box that tells only which button was pressed: two boxes, one
/// after the other, each with No as its default, and a Yes counts only when
/// its box was open for [`REST_MS`]. `wait` is for both together. `show` gets
/// the text and the time left, and returns true for a Yes and an error when it
/// could show no box; `clock` is the time since any fixed moment.
#[cfg(any(unix, test))]
pub fn yes_twice(
    question: &str,
    wait: Option<Duration>,
    clock: &dyn Fn() -> Duration,
    show: &dyn Fn(&str, Option<Duration>) -> Answer,
) -> Answer {
    let begun = clock();
    // The second text is the longer one, so the first box is not the largest.
    let first =
        format!("{question} Wait a second before you say Yes: a Yes given sooner counts as No.");
    let again = format!(
        "You said Yes. Please wait a second and say it once more: a key that was meant for another window could have done it.\n\n{question}"
    );
    for text in [&first, &again] {
        let opened = clock();
        let left = wait.map(|wait| wait.saturating_sub(opened.saturating_sub(begun)));
        if left.is_some_and(|left| left.is_zero())
            || !show(text, left)?
            || clock().saturating_sub(opened) < Duration::from_millis(REST_MS)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What the end of a program that shows a box says when it was no Yes: a No,
/// or that it could show no box. Both end with the same code, and only what
/// it wrote to its error output tells them apart. A program that says nothing
/// about a failure counts as a No.
#[cfg(any(unix, test))]
pub fn no_or_no_box(macos: bool, code: Option<i32>, errors: &str) -> Answer {
    let failed = if macos {
        // Every error ends with its number, and -128 is that of the No button.
        code != Some(0) && errors.contains("(-") && !errors.contains("(-128)")
    } else {
        let errors = errors.to_lowercase();
        // The warnings that these programs write beside a box do not count.
        code.is_some_and(|code| code > 1)
            || [
                "cannot open display",
                "failed to open display",
                "could not connect to display",
                "platform plugin could be initialized",
            ]
            .iter()
            .any(|says| errors.contains(says))
    };
    if !failed {
        return Ok(false);
    }
    let first = errors.lines().find(|line| !line.trim().is_empty());
    Err(format!(
        "the question could not be shown ({})",
        plain(first.unwrap_or("the program gave no reason").trim(), 150)
    ))
}

// ----------------------------------------------------- when it may be asked

/// May a box open now? Never while the engine is stopped. The person gets
/// `wait` to let go of mouse and keyboard: a key that was meant for another
/// window could answer it.
pub fn person_is_free(desktop: &dyn Desktop, wait: Duration) -> Result<(), Error> {
    let begun = Instant::now();
    loop {
        not_stopped(desktop)?;
        if desktop.status().state != RunState::Paused {
            return Ok(());
        }
        if begun.elapsed() >= wait {
            return Err(Error::new(
                ErrorCode::Paused,
                "the person is using the mouse or keyboard, so the question did not open; ask again in a moment",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An error when the engine is stopped.
pub fn not_stopped(desktop: &dyn Desktop) -> Result<(), Error> {
    let status = desktop.status();
    if status.state == RunState::Stopped {
        let reason = status.reason.as_deref().unwrap_or("no reason given");
        return Err(Error::new(
            ErrorCode::Stopped,
            format!(
                "the engine is stopped ({}); only the person at the PC can resume it",
                plain(reason, 200)
            ),
        ));
    }
    Ok(())
}

// --------------------------------------------------------------- the box's size

/// A rectangle inside the box: left, top, width, height.
#[cfg(any(windows, test))]
pub type Area = [i32; 4];

/// Where everything in the box is, in pixels.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    pub size: (i32, i32),
    pub icon: Area,
    pub text: Area,
    pub yes: Area,
    pub no: Area,
}

/// Lay out the box for a monitor with this much room. `height_of` tells how
/// high the text is at a width. `None` when the whole text has no room: a
/// question that cannot be read in full is not asked.
#[cfg(any(windows, test))]
pub fn layout(dpi: u32, room: (i32, i32), height_of: &dyn Fn(i32) -> i32) -> Option<Layout> {
    let px = |n: i32| n * dpi.max(96) as i32 / 96;
    let (edge, icon, gap) = (px(16), px(32), px(12));
    let (button_w, button_h) = (px(88), px(28));
    let left = edge + icon + gap;
    // Some of the room is for the title bar. A box that leaves some of the
    // screen free is easier to read; a long question gets all of it.
    let heights = [room.1 / 10 * 8, room.1 - px(40)];
    let sizes = heights
        .iter()
        .flat_map(|most| [380, 540, 720, 900].map(|width| (width, *most)));
    sizes.into_iter().find_map(|(width, most)| {
        let text_w = px(width);
        let text_h = height_of(text_w).max(icon);
        let size = (left + text_w + edge, edge * 3 + text_h + button_h);
        if size.0 > room.0 / 10 * 9 || size.1 > most {
            return None;
        }
        let top = edge * 2 + text_h;
        let no = size.0 - edge - button_w;
        Some(Layout {
            size,
            icon: [edge, edge, icon, icon],
            text: [left, edge, text_w, text_h],
            yes: [no - gap - button_w, top, button_w, button_h],
            no: [no, top, button_w, button_h],
        })
    })
}

// ------------------------------------------------------- how often it is asked

/// The file in the state folder with the questions of the last minute. The
/// engine host and `deskhawk resume` are different programs, and a new host
/// knows nothing of the one before.
pub const FILE: &str = "questions";
/// An empty file next to it. Every program holds a shared lock on it while
/// its box is open. The system ends the lock with the program, so the box of a
/// program that died counts as open for as long as another one is, at most.
pub const OPEN_FILE: &str = "questions.open";
/// After no Yes the same question is not put again for this long.
const AGAIN_MS: u64 = 30_000;
/// Most questions, of every kind together, within [`MINUTE_MS`].
const MOST: usize = 4;
const MINUTE_MS: u64 = 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    title: String,
    /// Unix time in milliseconds.
    opened: u64,
    /// The same as `opened` while the box is open.
    closed: u64,
    yes: bool,
    /// The box is on the screen.
    open: bool,
    /// This program put it. Not in the file.
    ours: bool,
}

impl Asked {
    fn read(v: &Value) -> Option<Self> {
        Some(Self {
            title: v["title"].as_str()?.to_string(),
            opened: v["opened"].as_u64()?,
            closed: v["closed"].as_u64()?,
            yes: v["yes"].as_bool()?,
            open: v["open"].as_bool().unwrap_or(false),
            ours: false,
        })
    }

    fn json(&self) -> Value {
        json!({
            "title": self.title,
            "opened": self.opened,
            "closed": self.closed,
            "yes": self.yes,
            "open": self.open,
        })
    }

    /// The same question, put at the same time?
    fn is(&self, other: &Self) -> bool {
        self.opened == other.opened && self.title == other.title
    }

    /// Does it still count at this time? An open box does for as long as its
    /// program holds the lock.
    fn counts(&self, now: u64) -> bool {
        self.open || self.closed.saturating_add(MINUTE_MS) > now
    }

    /// The clock was set back after the answer when its time is one to come.
    /// The answer still counts, from now on: it is not lost, and it holds
    /// nothing back for longer than any other. `opened` stays, because other
    /// programs know the question by it.
    fn put_right(&mut self, now: u64) {
        if !self.open {
            self.closed = self.closed.min(now);
        }
    }

    /// When it was put, for the bound per minute. Never later than its end.
    fn put_at(&self) -> u64 {
        self.opened.min(self.closed)
    }
}

/// May the question with this title be put now? If not, why, in words for
/// the agent. A title stands for one kind of question: another app name in
/// it does not make it a new one.
fn may_ask(asked: &[Asked], title: &str, now: u64) -> Result<(), String> {
    if asked.iter().any(|a| a.open && a.title == title) {
        return Err(
            "this question is open at the PC now and waits for the person's answer, so it is not put a second time"
                .into(),
        );
    }
    let seconds = |until: u64| until.saturating_sub(now).div_ceil(1000);
    let refused = asked
        .iter()
        .filter(|a| a.title == title && !a.yes)
        .map(|a| a.closed.saturating_add(AGAIN_MS))
        .filter(|until| *until > now)
        .max();
    if let Some(until) = refused {
        return Err(format!(
            "the person at the PC did not say Yes to this question a moment ago, so it is not asked again yet; wait {} seconds",
            seconds(until)
        ));
    }
    let mut ends: Vec<u64> = asked
        .iter()
        .map(|a| a.put_at().saturating_add(MINUTE_MS))
        .filter(|end| *end > now)
        .collect();
    ends.sort_unstable_by(|a, b| b.cmp(a));
    match ends.get(MOST - 1) {
        Some(end) => Err(format!(
            "the person at the PC was asked {MOST} questions within a minute, so no other is asked yet; wait {} seconds",
            seconds(*end)
        )),
        None => Ok(()),
    }
}

/// Why a question got no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotAsked {
    /// It is too early for it, or it is open already. Nothing was tried.
    NotNow(String),
    /// Its box could not be shown.
    NoBox(String),
}

/// Keeps the questions apart: a pause after each that got no Yes, and a
/// bound per minute for all of them.
pub struct Pace {
    /// The folder of the shared files. Without one only this program's own
    /// questions count.
    folder: Option<PathBuf>,
    asked: Mutex<Vec<Asked>>,
}

impl Pace {
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self {
            folder,
            asked: Mutex::new(Vec::new()),
        }
    }

    /// May the question with this title be put now? An error says why not.
    pub fn may_ask(&self, title: &str) -> Result<(), String> {
        self.with(&unix_ms, |asked, now| may_ask(asked, title, now))
    }

    /// Put a question to the person with `open`, which returns true for a
    /// Yes, and an error when it could show no box. A question that nobody
    /// saw is not counted.
    pub fn ask(&self, title: &str, open: impl FnOnce() -> Answer) -> Result<bool, NotAsked> {
        self.ask_at(title, &unix_ms, open)
    }

    fn ask_at(
        &self,
        title: &str,
        clock: &dyn Fn() -> u64,
        open: impl FnOnce() -> Answer,
    ) -> Result<bool, NotAsked> {
        let (this, held) = self
            .with(clock, |asked, opened| {
                may_ask(asked, title, opened)?;
                let this = Asked {
                    title: title.to_string(),
                    opened,
                    closed: opened,
                    yes: false,
                    open: true,
                    ours: true,
                };
                asked.push(this.clone());
                Ok((this, self.hold_open()))
            })
            .map_err(NotAsked::NotNow)?;
        let answer = open();
        self.with(clock, |asked, closed| {
            asked.retain(|a| !a.is(&this));
            if let Ok(yes) = answer {
                // However long the box was open. A clock that was set back
                // meanwhile must not make the answer one from the future.
                asked.push(Asked {
                    opened: this.opened.min(closed),
                    closed,
                    yes,
                    open: false,
                    ..this
                });
            }
        });
        // Only now, so that nobody finds an open box without its lock.
        drop(held);
        answer.map_err(NotAsked::NoBox)
    }

    /// Change the list, in this program and in the file. A file that cannot
    /// be used is left out: what this program knows still holds.
    fn with<T>(
        &self,
        clock: &dyn Fn() -> u64,
        change: impl FnOnce(&mut Vec<Asked>, u64) -> T,
    ) -> T {
        let mut asked = self.asked.lock().unwrap_or_else(|p| p.into_inner());
        let mut shared = self.shared().ok();
        // Only now: what another program wrote while this one waited for the
        // file would look like something from a time to come.
        let now = clock();
        if let Some(list) = shared.as_mut().and_then(read_all) {
            // The program that put it has taken it out: nobody saw it.
            asked.retain(|a| a.ours || !a.open || list.iter().any(|other| other.is(a)));
            for other in list {
                match asked.iter_mut().find(|a| a.is(&other)) {
                    // Another program had it open when this one last looked.
                    Some(known) => {
                        let ended = known.open && !other.open;
                        if !known.ours && (ended || other.closed > known.closed) {
                            *known = other;
                        } else if !known.open && !other.open && known.closed > now {
                            // The clock was set back, and another program has
                            // seen it: the pause began then, not now.
                            known.closed = known.closed.min(other.closed);
                        }
                    }
                    None => asked.push(other),
                }
            }
        }
        if asked.iter().any(|a| a.open && !a.ours) && !self.another_is_open() {
            // Its program died. It counts as a No at the time it opened.
            for a in asked.iter_mut().filter(|a| !a.ours) {
                a.open = false;
            }
        }
        asked.iter_mut().for_each(|a| a.put_right(now));
        asked.retain(|a| a.counts(now));
        let result = change(&mut asked, now);
        if let Some(file) = &mut shared {
            let list: Vec<Value> = asked.iter().map(Asked::json).collect();
            let _ = write_all(file, &json!(list));
        }
        result
    }

    /// Tell the other programs that a box is open, until this is dropped.
    fn hold_open(&self) -> Option<File> {
        let file = self.file(OPEN_FILE).ok()?;
        file.try_lock_shared().ok()?;
        Some(file)
    }

    /// Does any program hold a box open?
    fn another_is_open(&self) -> bool {
        self.file(OPEN_FILE)
            .is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
    }

    fn file(&self, name: &str) -> io::Result<File> {
        let folder = self.folder.as_ref().ok_or(io::ErrorKind::NotFound)?;
        private::make_dir(folder)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let path = folder.join(name);
        // Refused, the file would leave each program with its own questions
        // only, and the pause would not hold in the others.
        #[cfg(unix)]
        private::clear_the_place(&path);
        private::open_in_place(&mut options, &path).inspect_err(|e| {
            let meaning = "the pause after a question may not hold in other programs";
            record::report_once(&path, e, meaning);
        })
    }

    /// The file, locked until it is dropped.
    fn shared(&self) -> io::Result<File> {
        let file = self.file(FILE)?;
        let begun = Instant::now();
        while file.try_lock().is_err() {
            if begun.elapsed() > Duration::from_secs(1) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(file)
    }

    #[cfg(test)]
    fn may_ask_at(&self, title: &str, now: u64) -> Result<(), String> {
        self.with(&|| now, |asked, now| may_ask(asked, title, now))
    }

    #[cfg(test)]
    pub fn folder(&self) -> Option<&std::path::Path> {
        self.folder.as_deref()
    }

    /// For tests that ask again at once: as if the pause was over.
    #[cfg(test)]
    pub fn forget(&self) {
        self.asked.lock().unwrap().clear();
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_file(folder.join(FILE));
        }
    }
}

/// The list in the file. `None` when there is none that can be read.
fn read_all(file: &mut File) -> Option<Vec<Asked>> {
    let text = record::read_open(file, record::MOST).ok()?;
    match serde_json::from_slice(&text) {
        Ok(Value::Array(list)) => Some(list.iter().filter_map(Asked::read).collect()),
        _ => None,
    }
}

fn write_all(file: &mut File, list: &Value) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(format!("{list}\n").as_bytes())
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

#[cfg(test)]
#[path = "question/tests.rs"]
mod tests;
