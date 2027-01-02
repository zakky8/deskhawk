//! The app limit: a set of apps outside of which the engine host shows and
//! touches nothing.
//!
//! The person sets it with `deskhawk limit`. It is kept in the file `limit`
//! in the state folder, next to the stop record, so it outlasts the engine
//! host. A host with a real engine also obeys a limit recorded in the default
//! state folder, so a host started with a state folder of its own is no way
//! around it; when both folders hold one, only what both allow is allowed. A
//! limit file that cannot be read or understood allows nothing.
//!
//! On Windows a limit that a version up to 0.1.6 left in the folder it used
//! (see [`crate::state::old_dir`]) still counts as a third record. No new
//! limit is written there: a wider one that the person allowed is written over
//! the record that is there, and `--off` removes it.
//!
//! [`Limited`] stands between the engine and every door of the host (the
//! tools, and the engine's own door), so no option a client sends can widen
//! what it reaches. A narrower limit needs nobody's approval. Any other
//! change is made only after the person answers Yes in a native box, which
//! the engine host shows itself (see [`answer`]).
//!
//! Like the stop record, the file is a signal and not a lock: a program with
//! the same user's rights can change it.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError,
};
use std::time::{Duration, Instant, SystemTime};

use deskhawk_core::marks::{is_mark, unseen};
use deskhawk_core::menu;
use deskhawk_core::place::{fits_in_call, Display};
use deskhawk_core::risk::can_be_pressed;
use deskhawk_core::{
    drag_echo, listed_owners, look_through, program_called, program_named, Bounds, Change,
    ChangeKind, Desktop, Effect, Element, ElementColors, Error, ErrorCode, FindHit, Found, Look,
    LookTarget, MarkedLook, MouseButton, Program, Query, Result, RunState, Scope, SeeOptions,
    Snapshot, Status, Step, StepNotice, StepResult, StepWatcher, Target, Unread, WaitResult,
    WaitUntil, WatcherSlot, WindowInfo, WindowSel, MAX_STEPS, MAX_WAIT_MS,
};
use deskhawk_scene::open::Platform;
use deskhawk_scene::system_keys::{kept_back, kept_back_with_click};
use serde_json::{json, Map, Value};

use crate::audit::{Audit, Utc};
use crate::clipboard::Waits;
use crate::confirm::{self, Confirm, Pressing, AFTER_A_TAB, ASKS_FIRST};
use crate::format::{code_word, hex_id, plain, quote, UNTRUSTED_HEADER};
use crate::presence::open_goes_on;
use crate::private;
use crate::question::{person_is_free, Answer, NotAsked, Pace};
use crate::record::{self, read_record};
use crate::server::Caller;
use crate::tools::NOTICE;

/// The file in the state folder that holds the limit.
pub const LIMIT_FILE: &str = "limit";
/// The title of the box that asks the person about a wider limit.
pub const QUESTION_TITLE: &str = "DeskHawk: let agents use more apps?";
/// The record on disk is read again when it is older than this.
const RELOAD: Duration = Duration::from_millis(250);
/// After a Yes a window gets this long to have the keyboard back.
const FOCUS_BACK: Duration = Duration::from_millis(1000);
/// Why a press is not made that the person said Yes to.
const CHANGED: &str =
    "not pressed: the control or its window changed while the person was asked or the step waited; look again before another try";
/// Why a step does not run whose control could be in the part of a window that
/// was not read.
const CUT: &str =
    "not pressed: only a part of the window could be read, so what this step would press is not known, and the person at the PC wants to be asked before a risky press; invoke a ref, or type into one (--into, or into over MCP)";
/// How often a wait under a limit looks again.
const POLL: Duration = Duration::from_millis(50);
/// How often a `wait_for` step under a limit looks for a stop.
const STOP_LOOK_MS: u64 = 500;
/// Longest app name taken, in characters.
const MAX_APP_CHARS: usize = 64;
/// Most apps one request may put into a limit.
pub(crate) const MAX_APPS: usize = 32;
/// Most apps one question may add, so the box shows every one of them.
const MAX_ADDED: usize = 10;
/// Combining marks taken in a row. More of them draw over the lines around.
const MAX_MARKS: usize = 2;
/// The question must fit a screen of 1366 by 768 at 100% and one of 1920 by
/// 1080 at 150%, buttons included. The second has less room: its taskbar (72),
/// the title bar, the margins and the row of buttons leave 834 pixels, which
/// are 33 lines of 9 point Segoe UI. Three are for how to answer.
pub(crate) const QUESTION_LINES: usize = 30;
/// The width its lines are taken to have, in pixels at 100%. The box can be
/// wider on both screens; less only makes the count higher.
const QUESTION_WIDTH: usize = 700;
/// Names shown from a list that may be shortened, on at most two lines.
const FEW: usize = 5;
/// The one answer, while a limit is set, to a request whose windows cannot
/// all be used. It is the same whatever the reason, so that it tells nothing
/// about windows outside the limit.
const NOT_ALL_USABLE: &str = "limit: nothing was changed. Not all the windows asked for can be used, and while an app limit is set the reply does not say which or why. Give the names of the apps instead (apps, or --app in a terminal)";
/// Refs remembered before those of closed windows are dropped.
const MAX_REFS: usize = 200_000;
/// Why no step runs while a question box is open, this one or another.
const QUESTION_OPEN: &str =
    "a question of DeskHawk's is open at the PC; no step runs until the person answers it";
/// The programs whose windows ask the person a question: about a resume, a
/// wider limit, the clipboard or a press. None of them can be in a limit, so
/// no step under one can answer a box. Without a limit only the gate keeps
/// steps away from it, and each host has its own: another one does not know of
/// the box.
const QUESTION_APPS: &[&str] = &[
    "deskhawk",
    "deskhawk-pilot",
    "zenity",
    "kdialog",
    "osascript",
];

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// How far a wait for quiet has got: quiet since when, and the last change
/// it has looked at.
pub type QuietSoFar = std::cell::Cell<Option<(Instant, u64)>>;

/// What the limit allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Allowed {
    /// No limit: every window, as without this feature.
    Every,
    /// Only the windows of these apps.
    Apps(BTreeSet<String>),
    /// A limit is on record but cannot be read: nothing is allowed. The text
    /// says why.
    Unreadable(String),
}

/// The apps as one line: `"calculatorapp", "notepad"`. A program chooses its
/// own name, so the quotes keep it apart from the words around it.
fn names<'a>(apps: impl IntoIterator<Item = &'a String>) -> String {
    apps.into_iter()
        .map(|a| format!("\"{}\"", plain(a, 40)))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Allowed {
    /// Is there a limit at all?
    pub fn is_limited(&self) -> bool {
        !matches!(self, Self::Every)
    }

    /// May a window of this app be seen and used? A window with no app name
    /// is allowed only when there is no limit. On Linux an app has the name
    /// it gives itself, capitals and all.
    pub fn allows(&self, app: &str) -> bool {
        let app = as_kept(app);
        match self {
            Self::Every => true,
            Self::Apps(set) => !app.is_empty() && set.contains(&app),
            Self::Unreadable(_) => false,
        }
    }

    /// What both allow.
    fn and(self, other: Allowed) -> Allowed {
        match (self, other) {
            (Self::Every, x) | (x, Self::Every) => x,
            (Self::Unreadable(why), _) | (_, Self::Unreadable(why)) => Self::Unreadable(why),
            (Self::Apps(a), Self::Apps(b)) => Self::Apps(a.intersection(&b).cloned().collect()),
        }
    }

    /// One line for `status` and `deskhawk limit`.
    pub fn line(&self) -> String {
        match self {
            Self::Every => "no limit".to_string(),
            Self::Apps(set) if set.is_empty() => "limit: no app".to_string(),
            Self::Apps(set) => format!("limit: {}", names(set)),
            Self::Unreadable(why) => format!(
                "limit: the limit file cannot be read ({}); nothing is allowed until the person sets the limit again",
                plain(why, 200)
            ),
        }
    }

    /// The message of every refusal: what is allowed, and who can change it.
    /// It never names what was refused.
    pub fn refusal(&self) -> String {
        let what = match self {
            Self::Every => "every app can be seen and used".to_string(),
            Self::Apps(set) if set.is_empty() => "no app can be seen or used".to_string(),
            Self::Apps(set) => format!("only {} can be seen and used", names(set)),
            Self::Unreadable(why) => format!(
                "the limit file cannot be read ({}), so no app can be seen or used",
                plain(why, 200)
            ),
        };
        format!("outside the app limit: {what}; only the person at the PC can widen the limit")
    }

    /// The limit in JSON: `null`, the list of apps, or an empty list and the
    /// reason it cannot be read.
    pub fn json(&self) -> Value {
        match self {
            Self::Every => Value::Null,
            Self::Apps(set) => json!(set),
            Self::Unreadable(_) => json!([]),
        }
    }

    fn error(&self) -> Error {
        Error::new(ErrorCode::OutOfScope, self.refusal())
    }
}

/// The form in which a limit holds and compares the name of an app.
fn as_kept(name: &str) -> String {
    name.trim().to_lowercase()
}

/// An app name as a limit holds it: trimmed and lower case (`notepad`,
/// `calculatorapp`). A name with a folder in it is refused, and so are one
/// that could disguise itself in the question box and the programs that show
/// the person's questions.
pub fn app_name(text: &str) -> std::result::Result<String, String> {
    let name = as_kept(text);
    if name.is_empty() {
        return Err("an app name must not be empty".into());
    }
    let bad = |c: char| c.is_control() || disguises(c) || "/\\:*?\"<>|".contains(c);
    // A mark is drawn on what stands before it: the quote, or other marks.
    let mut marks = MAX_MARKS;
    let piled = name.chars().any(|c| {
        marks = if is_mark(c) { marks + 1 } else { 0 };
        marks > MAX_MARKS
    });
    // Two single quotes side by side are drawn like one double quote.
    let paired = name
        .chars()
        .zip(name.chars().skip(1))
        .any(|(a, b)| single_quote(a) && single_quote(b));
    if name.chars().count() > MAX_APP_CHARS || piled || paired || name.chars().any(bad) {
        return Err(format!(
            "{} is not an app name: give the program's name without a folder, such as notepad",
            quote(&name)
        ));
    }
    if QUESTION_APPS.contains(&name.as_str()) {
        return Err(format!(
            "{name} cannot be in a limit: its windows ask the person questions that only the person may answer"
        ));
    }
    Ok(name)
}

/// Could this character change how a name reads in the question box? It draws
/// nothing, turns the text around, looks like a double quote, or has no shape
/// that is the same everywhere.
fn disguises(c: char) -> bool {
    unseen(c)
        || (c.is_whitespace() && c != ' ')
        || matches!(u32::from(c),
            0xAB | 0xBB | 0x2BA | 0x2DD | 0x2EE | 0x5F4 | 0x2033 | 0x2034 | 0x2036 | 0x2037
            | 0x2057 | 0x2E42 | 0x3003 | 0xFF02
            | 0x201C..=0x201F
            | 0x275D..=0x2760
            | 0x300C..=0x300F
            | 0x301D..=0x301F
            | 0x13430..=0x1343F
            | 0x1D159
            | 0x1F676..=0x1F678
            | 0xE000..=0xF8FF
            | 0xFFF0..=0xFFF8
            | 0xF0000..=0x10FFFF)
}

/// Is this one of the single quotes, primes and accents that look like one?
/// One alone is part of many names.
fn single_quote(c: char) -> bool {
    matches!(
        u32::from(c),
        0x27 | 0x60 | 0xB4 | 0x2B9 | 0x2BC | 0x5F3 | 0x2018..=0x201B | 0x2032 | 0x2035 | 0xFF07
    )
}

/// The limit on record in one folder. No file is no limit; a file that
/// cannot be read or understood allows nothing. So does whatever else is in
/// its place, and a folder that cannot be one (see [`crate::record`]).
pub fn read_limit(dir: &Path) -> Allowed {
    let path = dir.join(LIMIT_FILE);
    let text = match read_record(&path, "nothing is allowed until the limit is set again") {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Allowed::Every,
        Err(e) => return Allowed::Unreadable(format!("{}: {e}", path.display())),
    };
    let apps = serde_json::from_str::<Value>(text.trim())
        .ok()
        .and_then(|v| {
            v.get("apps")?
                .as_array()?
                .iter()
                .map(|a| app_name(a.as_str()?).ok())
                .collect::<Option<BTreeSet<String>>>()
        });
    match apps {
        Some(apps) => Allowed::Apps(apps),
        None => Allowed::Unreadable(format!(
            "{} does not hold a limit DeskHawk wrote",
            path.display()
        )),
    }
}

/// Record a limit in one folder, or remove it (`None`). The new file takes
/// the old one's place in one step, so a reader never sees half of it.
pub fn write_limit(dir: &Path, apps: Option<&BTreeSet<String>>, now: SystemTime) -> io::Result<()> {
    let path = dir.join(LIMIT_FILE);
    let Some(apps) = apps else {
        return record::remove(&path).map(|_| ());
    };
    private::make_dir(dir)?;
    let line = json!({ "t": Utc::from(now).iso(), "apps": apps });
    private::write_file(&path, format!("{line}\n").as_bytes())
}

/// Change the limit that an older version left in the folder `dir`, so that it
/// allows what the person agreed to. A record that allows it already, or none,
/// is left as it is, so nothing new is written there. The record is written
/// over in its place: a new file next to it could be one that only this
/// program sees.
fn widen_old_limit(dir: &Path, apps: Option<&BTreeSet<String>>, now: SystemTime) -> io::Result<()> {
    widen_and_look(dir, apps, now, &read_limit)
}

/// `read` reads the record, before the change and again after it.
fn widen_and_look(
    dir: &Path,
    apps: Option<&BTreeSet<String>>,
    now: SystemTime,
    read: &dyn Fn(&Path) -> Allowed,
) -> io::Result<()> {
    let wanted = apps.map_or(Allowed::Every, |apps| Allowed::Apps(apps.clone()));
    let enough = || wanted.clone().and(read(dir)) == wanted;
    if enough() {
        return Ok(());
    }
    match apps {
        None => write_limit(dir, None, now)?,
        Some(apps) => {
            let line = json!({ "t": Utc::from(now).iso(), "apps": apps });
            // Emptied only once it is known to be no link: to open a link with
            // `truncate` would empty the file that it leads to.
            let mut options = fs::OpenOptions::new();
            let mut file = private::open_in_place(options.write(true), &dir.join(LIMIT_FILE))?;
            file.set_len(0)?;
            file.write_all(format!("{line}\n").as_bytes())?;
        }
    }
    if enough() {
        Ok(())
    } else {
        Err(io::Error::other("it still allows less after the change"))
    }
}

/// The limit of one engine host: its own state folder and, for a host with
/// a real engine, the default one, and what an older version left in the
/// `old` one, which is only read and widened. The records are read again at most four
/// times a second, so a narrower limit set elsewhere soon holds here too.
///
/// The store holds the limit the host last accepted: the one on record when
/// it started, then each one set through [`LimitStore::save`], and each
/// narrower one found on record. What is allowed is what both the held limit
/// and the records allow, so a record that is deleted or made wider never
/// widens a running host. Such a record is written back with the held limit
/// and the event goes to the audit log, once per change. A record that
/// cannot be read allows nothing and is left as it is; the held limit stays,
/// so the record restored to it works again.
pub struct LimitStore {
    own: Option<PathBuf>,
    default: Option<PathBuf>,
    /// Not one of the two above.
    old: Option<PathBuf>,
    current: Mutex<Current>,
    /// Where a record written back is logged.
    audit: OnceLock<Arc<Mutex<Audit>>>,
    /// Shared by every step while it runs and held alone while a question box
    /// is open, so no step's input can land on the box.
    gate: RwLock<()>,
    /// How often the person may be asked, about the limit, the clipboard and
    /// a press.
    pub pace: Pace,
    /// Whether the person is asked before a risky press, kept in the same
    /// folders.
    pub confirm: Confirm,
}

/// What a store knows between two reads of the records.
struct Current {
    /// What is allowed now.
    allowed: Allowed,
    /// When the records were last read.
    at: Instant,
    /// The limit the host accepted. Never [`Allowed::Unreadable`] after the
    /// start: a record that cannot be read does not change it.
    held: Allowed,
    /// The records last written back, as found, so one change is logged once.
    restored: Option<Vec<Allowed>>,
}

/// What `found`, the record of one folder, allows beyond the limit held.
/// A record that cannot be read allows nothing, so nothing beyond it.
fn wider_than(found: &Allowed, held: &Allowed) -> bool {
    !matches!(found, Allowed::Unreadable(_)) && held.clone().and(found.clone()) != *found
}

impl LimitStore {
    pub fn new(own: Option<PathBuf>, default: Option<PathBuf>) -> Self {
        let default = default.filter(|d| own.as_ref() != Some(d));
        let store = Self {
            pace: Pace::new(default.clone().or_else(|| own.clone())),
            confirm: Confirm::new(own.iter().chain(&default).cloned().collect()),
            own,
            default,
            old: None,
            current: Mutex::new(Current {
                allowed: Allowed::Every,
                at: Instant::now(),
                held: Allowed::Every,
                restored: None,
            }),
            audit: OnceLock::new(),
            gate: RwLock::new(()),
        };
        store.started()
    }

    /// Obey the limit in this folder of an older version too.
    pub fn with_old(mut self, old: Option<PathBuf>) -> Self {
        self.old = old;
        self.started()
    }

    /// Hold what is on record, as a host does when it starts.
    fn started(mut self) -> Self {
        let found = self.read();
        let current = self.current.get_mut().unwrap_or_else(|p| p.into_inner());
        current.held = found.clone();
        current.allowed = found;
        self
    }

    /// The old folder, while a limit is on record there.
    pub fn old_record(&self) -> Option<&Path> {
        self.old
            .as_deref()
            .filter(|dir| read_limit(dir).is_limited())
    }

    /// Log every record written back to this audit log.
    pub fn log_to(&self, audit: Arc<Mutex<Audit>>) {
        self.confirm.log_to(audit.clone());
        let _ = self.audit.set(audit);
    }

    /// The folders that the limit is written to.
    fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        self.own.iter().chain(self.default.iter())
    }

    /// What the records of every folder allow together.
    fn read(&self) -> Allowed {
        self.folders()
            .chain(&self.old)
            .map(|dir| read_limit(dir))
            .fold(Allowed::Every, Allowed::and)
    }

    /// What is allowed now.
    pub fn allowed(&self) -> Allowed {
        {
            let current = locked(&self.current);
            if current.at.elapsed() < RELOAD {
                return current.allowed.clone();
            }
        }
        self.reload()
    }

    /// Read the records again.
    pub fn reload(&self) -> Allowed {
        let (allowed, event) = {
            let mut current = locked(&self.current);
            self.follow(&mut current)
        };
        if let Some(event) = event {
            note(self.audit.get().map(|a| a.as_ref()), event);
        }
        allowed
    }

    /// Read the records under the lock: narrow the held limit to what they
    /// allow, write the held limit back to each record that allows more (never
    /// to the old folder), and return what is allowed now and the line to log,
    /// if any.
    fn follow(&self, current: &mut Current) -> (Allowed, Option<Value>) {
        let found: Vec<(&PathBuf, Allowed)> =
            self.folders().map(|dir| (dir, read_limit(dir))).collect();
        let all = found
            .iter()
            .map(|(_, a)| a.clone())
            .chain(self.old.iter().map(|dir| read_limit(dir)))
            .fold(Allowed::Every, Allowed::and);
        let allowed = current.held.clone().and(all);
        if !matches!(allowed, Allowed::Unreadable(_)) {
            current.held = allowed.clone();
        }
        let held = current.held.clone();
        let wider: Vec<&(&PathBuf, Allowed)> =
            found.iter().filter(|(_, a)| wider_than(a, &held)).collect();
        let mut event = None;
        if wider.is_empty() {
            current.restored = None;
        } else {
            let key: Vec<Allowed> = found.iter().map(|(_, a)| a.clone()).collect();
            if current.restored.as_ref() != Some(&key) {
                let now = SystemTime::now();
                let written = match &held {
                    Allowed::Apps(apps) => wider
                        .iter()
                        .all(|(dir, _)| write_limit(dir, Some(apps), now).is_ok()),
                    _ => false,
                };
                event = Some(json!({
                    "limit": if written { "restored" } else { "kept" },
                    "held": held.json(),
                    "found": wider[0].1.json(),
                }));
                current.restored = Some(key);
            }
        }
        current.allowed = allowed.clone();
        current.at = Instant::now();
        (allowed, event)
    }

    /// Taken by a step for as long as it runs. `None` while the question box
    /// is open: the step must not run.
    pub fn acting(&self) -> Option<RwLockReadGuard<'_, ()>> {
        match self.gate.try_read() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// [`LimitStore::asking_within`] without an end to the wait.
    #[cfg(test)]
    pub fn asking(&self) -> RwLockWriteGuard<'_, ()> {
        self.gate
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Taken for as long as a question box is open. It waits for the steps
    /// that are running to end, and no step starts until it is dropped. `None`
    /// when steps are still running after `wait`; until then others can start,
    /// because no box is open yet.
    pub fn asking_within(&self, wait: Duration) -> Option<RwLockWriteGuard<'_, ()>> {
        let begun = Instant::now();
        loop {
            match self.gate.try_write() {
                Ok(guard) => return Some(guard),
                Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) if begun.elapsed() >= wait => return None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    /// Record a new limit, or none, in every folder, hold it, and read it
    /// back. When a limit that an older version left allows less and cannot be
    /// changed, no other is: it would go on to hold. Of the other two folders
    /// both are tried; the first error is returned. This is
    /// the one way the limit held becomes wider: [`answer`] calls it after
    /// the person's Yes.
    pub fn save(&self, apps: Option<&BTreeSet<String>>) -> std::result::Result<Allowed, String> {
        if self.own.is_none() {
            return Err(
                "there is no state folder to keep the limit in; set DESKHAWK_STATE_DIR".into(),
            );
        }
        let now = SystemTime::now();
        let mut first_error = None;
        let (allowed, event) = {
            // Held across the writes, so no read in between finds the old
            // records and narrows the new limit back.
            let mut current = locked(&self.current);
            if let Some(old) = &self.old {
                widen_old_limit(old, apps, now).map_err(|e| {
                    format!(
                        "the limit was not widened: the one that an older version left in {} still holds and cannot be changed: {e}",
                        old.display()
                    )
                })?;
            }
            current.held = match apps {
                Some(apps) => Allowed::Apps(apps.clone()),
                None => Allowed::Every,
            };
            for dir in self.folders() {
                if let Err(e) = write_limit(dir, apps, now) {
                    first_error.get_or_insert_with(|| {
                        format!("cannot write the limit in {}: {e}", dir.display())
                    });
                }
            }
            self.follow(&mut current)
        };
        if let Some(event) = event {
            note(self.audit.get().map(|a| a.as_ref()), event);
        }
        match first_error {
            Some(why) => Err(why),
            None => Ok(allowed),
        }
    }
}

/// What a `deskhawk limit` command asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// No limit.
    Off,
    /// Only these apps.
    Apps(BTreeSet<String>),
}

/// What a change of the limit needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing changes.
    Same,
    /// As narrow as the limit now, or narrower: nobody is asked.
    Narrower,
    /// The person must agree. `added` names the apps that would become
    /// allowed; empty means every app.
    Wider { added: Vec<String> },
}

/// Does `wanted` narrow the limit, or widen it?
pub fn decide(current: &Allowed, wanted: &Wanted) -> Verdict {
    let now = match current {
        Allowed::Every => {
            return match wanted {
                Wanted::Off => Verdict::Same,
                Wanted::Apps(_) => Verdict::Narrower,
            }
        }
        Allowed::Apps(set) => set.clone(),
        Allowed::Unreadable(_) => BTreeSet::new(),
    };
    match wanted {
        Wanted::Off => Verdict::Wider { added: Vec::new() },
        Wanted::Apps(new) if new.is_subset(&now) => Verdict::Narrower,
        Wanted::Apps(new) => Verdict::Wider {
            added: new.difference(&now).cloned().collect(),
        },
    }
}

/// The text of the box that asks about a wider limit. An agent can choose
/// the app names in it, so each stands in quotes, whole, and each new one on
/// a line of its own. [`app_name`] lets no quote, line break or unseen
/// character into a name. The apps allowed now and those dropped may be
/// shortened to the first few; the new ones and all that a Yes allows never
/// are, and [`too_many`] refuses a request that would need too long a text.
pub fn widen_question(current: &Allowed, wanted: &Wanted) -> String {
    let none = BTreeSet::new();
    let now = match current {
        Allowed::Apps(set) => set,
        Allowed::Every | Allowed::Unreadable(_) => &none,
    };
    let what = match wanted {
        Wanted::Off => {
            "After a Yes agents can use every app: the limit would be removed.".to_string()
        }
        Wanted::Apps(new) => {
            let mut what = format!(
                "New:\n    {}\n\nAfter a Yes agents can use these apps and no others:\n    {}",
                new.difference(now)
                    .map(|a| format!("\"{a}\""))
                    .collect::<Vec<_>>()
                    .join("\n    "),
                in_a_row(new)
            );
            let dropped: Vec<&String> = now.difference(new).collect();
            if !dropped.is_empty() {
                what.push_str(&format!(
                    "\n\nNo longer allowed:\n    {}",
                    first_few(&dropped)
                ));
            }
            what
        }
    };
    let now = match current {
        Allowed::Every => "every app".to_string(),
        Allowed::Apps(set) if !set.is_empty() => first_few(&set.iter().collect::<Vec<_>>()),
        Allowed::Apps(_) => "no app".to_string(),
        Allowed::Unreadable(_) => "no app (the limit file cannot be read)".to_string(),
    };
    format!(
        "An agent or a command asks to let AI agents see and use more apps through DeskHawk.\n\n\
         Allowed now:\n    {now}\n\n{what}\n\n\
         Choose Yes only if you are the person at this PC and you want that."
    )
}

/// Names in quotes, one after the other. The mark after each closing quote
/// (U+200E) keeps names written from right to left in their places.
fn in_a_row<'a>(apps: impl IntoIterator<Item = &'a String>) -> String {
    apps.into_iter()
        .map(|a| format!("\"{a}\"\u{200e}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The first of these names, as many as two lines hold but at most [`FEW`],
/// and how many more there are.
fn first_few(apps: &[&String]) -> String {
    (1..=apps.len().min(FEW))
        .rev()
        .map(|n| {
            let mut text = in_a_row(apps[..n].iter().copied());
            if n < apps.len() {
                text.push_str(&format!(" and {} more", apps.len() - n));
            }
            text
        })
        .find(|text| lines_of(&format!("    {text}")) <= 2)
        .unwrap_or_else(|| format!("{} with long names", apps.len()))
}

/// The most pixels a character takes in the question: measured in 9 point
/// Segoe UI at 100% with the fonts Windows takes the other scripts from, and
/// rounded up.
fn pixels(c: char) -> usize {
    match u32::from(c) {
        0x200E => 0,
        // Of a name, which is lower case.
        0x6D | 0x77 | 0x40 | 0x25 | 0x26 => 11,
        0..=0x7F if c.is_ascii_uppercase() => 11,
        0..=0x7F => 8,
        0x80..=0x5FF | 0x2E80..=0x9FFF | 0xAC00..=0xD7A3 => 16,
        _ => 32,
    }
}

/// How many lines a text takes in the question, at most.
pub(crate) fn lines_of(text: &str) -> usize {
    let mut lines = 0;
    for line in text.split('\n') {
        lines += 1;
        let mut used = 0;
        for word in line.split_inclusive(' ') {
            // A space at the end of a line needs no room on it.
            let solid: usize = word.trim_end_matches(' ').chars().map(pixels).sum();
            if used > 0 && used + solid > QUESTION_WIDTH {
                lines += 1;
                used = 0;
            }
            if solid > QUESTION_WIDTH {
                // Broken inside; a character may miss the end of each line.
                let whole = QUESTION_WIDTH - 32;
                lines += solid.div_ceil(whole) - 1;
                used = QUESTION_WIDTH;
            } else {
                used += word.chars().map(pixels).sum::<usize>();
            }
        }
    }
    lines
}

/// Does the question about these apps fit the screen it must fit?
fn fits(current: &Allowed, apps: BTreeSet<String>) -> bool {
    lines_of(&widen_question(current, &Wanted::Apps(apps))) <= QUESTION_LINES
}

/// Why this many apps cannot go into a limit in one request, if they cannot.
fn too_many(current: &Allowed, apps: &BTreeSet<String>) -> Option<String> {
    if apps.len() > MAX_APPS {
        return Some(format!(
            "limit: {} apps in one request; the most is {MAX_APPS}",
            apps.len()
        ));
    }
    match decide(current, &Wanted::Apps(apps.clone())) {
        Verdict::Wider { added } if added.len() > MAX_ADDED => Some(format!(
            "limit: {} apps more than now in one request; the most is {MAX_ADDED}, so that the person can read them all",
            added.len()
        )),
        Verdict::Wider { .. } if !fits(current, apps.clone()) => {
            let first = |n: usize| apps.iter().take(n).cloned().collect();
            let room = (1..apps.len()).rev().find(|n| fits(current, first(*n)));
            Some(format!(
                "limit: the names of these {} apps are too long together: the question to the person shows every app that would be allowed, and with these names it can show {}",
                apps.len(),
                room.unwrap_or(0)
            ))
        }
        _ => None,
    }
}

/// May `open` start this target under a limit of `apps`? Only a program:
/// a bare name or a path whose file name, without `.exe` (or `.app`), is an
/// allowed app. Documents, folders, shortcuts and URLs are refused.
pub fn opens(target: &str, apps: &BTreeSet<String>) -> bool {
    let mut t = target.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t = t[1..t.len() - 1].trim();
    }
    // A scheme (two characters or more before a colon) is a URL; one
    // letter is a drive.
    let scheme = t.find(':').is_some_and(|colon| {
        let s = &t[..colon];
        s.len() >= 2
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    });
    if t.is_empty() || scheme || t.starts_with("\\\\") || t.starts_with("//") {
        return false;
    }
    let name = t.rsplit(['\\', '/']).next().unwrap_or(t);
    let name = name.trim_end_matches(['.', ' ']);
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot + 1..]),
        _ => (name, ""),
    };
    let program =
        ext.is_empty() || ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("app");
    if !program || stem.is_empty() {
        return false;
    }
    // A folder of that name is not a program, except an app bundle.
    if !ext.eq_ignore_ascii_case("app") && Path::new(t).is_dir() {
        return false;
    }
    apps.contains(&stem.to_lowercase())
}

/// A target without what stands around it.
fn unquoted(target: &str) -> &str {
    target.trim_matches(|c: char| c == '"' || c.is_whitespace())
}

/// An address or a full path is no display name, so the installed programs
/// are not listed for it, but see [`may_be_a_shown_path`].
fn may_be_a_name(target: &str) -> bool {
    let t = unquoted(target);
    let drive = t.get(1..).is_some_and(|rest| {
        t.starts_with(|c: char| c.is_ascii_alphabetic())
            && (rest.starts_with(":\\") || rest.starts_with(":/"))
    });
    !(drive || t.starts_with(['/', '\\']) || t.contains("://"))
}

/// The path of a program can be its id, and a reply shows a space in place of
/// a mark that is not seen. So a path like that may be such an id when nothing
/// is there. One that is there is for the engine alone, which opens it or not.
/// Two separators in front, of either kind, are a network path.
fn may_be_a_shown_path(target: &str) -> bool {
    let t = unquoted(target);
    let separator = |c: char| c == '/' || c == '\\';
    let network = t.starts_with(separator) && t[1..].starts_with(separator);
    let end = t.to_ascii_lowercase();
    !network
        && !t.contains("://")
        && t.contains(' ')
        && (end.ends_with(".app") || end.ends_with(".exe"))
}

// ------------------------------------------------------------ the request

/// A reply of `deskhawk/limit` or another method of the host's own, shaped
/// like a tool result.
pub fn reply(text: String, data: Map<String, Value>, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": Value::Object(data),
        "isError": is_error,
    })
}

fn refused(text: impl Into<String>) -> Value {
    let text = text.into();
    let mut data = Map::new();
    data.insert(
        "error".into(),
        json!({ "code": "invalid", "message": text.clone() }),
    );
    reply(text, data, true)
}

/// May the question about a wider limit open now? The person gets `wait` to
/// pause. A stop is the person's own decision, so until they resume nothing
/// but `deskhawk resume` asks them anything.
fn may_open(desktop: &dyn Desktop, wait: Duration) -> Result<()> {
    person_is_free(desktop, wait).map_err(|e| match e.code {
        ErrorCode::Stopped => Error::new(
            ErrorCode::Stopped,
            "the engine is stopped, so nobody is asked about a wider limit; the person at the PC has to run deskhawk resume first",
        ),
        _ => e,
    })
}

/// The reply when the person was not even asked about a wider limit.
fn not_asked(current: &Allowed, why: &Error) -> Value {
    unchanged(current, false, why)
}

/// The reply when a wider limit was not set.
fn unchanged(current: &Allowed, asked: bool, why: &Error) -> Value {
    let (code, why) = (code_word(why.code), &why.message);
    let mut data = Map::new();
    data.insert("limit".into(), current.json());
    data.insert("changed".into(), json!(false));
    data.insert("asked".into(), json!(asked));
    data.insert("error".into(), json!({ "code": code, "message": why }));
    let text = format!("the limit is unchanged: {why}\n{}", current.line());
    reply(text, data, true)
}

/// A list of strings in the request, or none.
fn strings(params: &Value, key: &str) -> std::result::Result<Vec<String>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) => list
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<String>>>()
            .ok_or_else(|| format!("limit: \"{key}\" must be a list of strings")),
        Some(_) => Err(format!("limit: \"{key}\" must be a list of strings")),
    }
}

/// One window a selector picked, for the reply.
struct Picked {
    sel: String,
    window: WindowInfo,
}

/// The window a selector picks now, and the name of its app in a limit.
fn usable(
    list: &[WindowInfo],
    sel: &str,
    wanted: &WindowSel,
) -> std::result::Result<(String, WindowInfo), String> {
    let Some(window) = list.iter().find(|w| crate::steps::picks(wanted, w)) else {
        return Err(format!(
            "limit: {} picks no window now; open the app first, or give its name instead (apps, or --app in a terminal)",
            quote(sel)
        ));
    };
    if window.app.is_empty() {
        return Err(format!(
            "limit: the window {} picks has no app name; give the name of the app instead (apps, or --app in a terminal)",
            quote(sel)
        ));
    }
    let app = app_name(&window.app).map_err(|why| format!("limit: {why}"))?;
    Ok((app, window.clone()))
}

/// Write a line about the limit, with the name of the caller that asked.
fn note(audit: Option<&Mutex<Audit>>, mut fields: Value) {
    if let Some(audit) = audit {
        fields["client"] = crate::audit::client_json(&crate::presence::client_now());
        locked(audit).note(fields);
    }
}

/// The answer where no app limit is kept.
pub fn not_kept() -> Value {
    reply(
        "this engine host keeps no app limit".into(),
        Map::new(),
        true,
    )
}

/// Answer `deskhawk/limit`: show the limit (no fields), set it to the apps
/// of the windows `windows` picks now and the names in `apps`, or remove it
/// (`off`). A wider limit is set only when `ask` returns true, which in the
/// engine host means the person answered Yes in a native box. It returns an
/// error when no box could be shown. `desktop` is
/// the engine itself, not limited: a selector may pick any window.
#[cfg(any(test, feature = "mcp"))]
pub fn answer(
    store: &LimitStore,
    desktop: &dyn Desktop,
    params: &Value,
    ask: &dyn Fn(&str, &str) -> Answer,
    audit: Option<&Mutex<Audit>>,
) -> Value {
    let waits = Waits::default();
    answer_unless_gone(store, desktop, params, ask, &waits, audit, Caller::STAYS)
}

/// [`answer`] for a caller that can leave: `caller` is asked before a question
/// is put, and once more when it has waited for the steps that were running.
/// When it says yes the person is not asked, no question is logged or counted,
/// nothing changes, and the answer is `null`. Once the person has answered it is
/// asked for the log only, because the answer counts in any case. `waits` says how long the
/// question waits for the person to pause and for the steps to end.
pub fn answer_unless_gone(
    store: &LimitStore,
    desktop: &dyn Desktop,
    params: &Value,
    ask: &dyn Fn(&str, &str) -> Answer,
    waits: &Waits,
    audit: Option<&Mutex<Audit>>,
    caller: Caller<'_>,
) -> Value {
    let off = match params.get("off") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return refused("limit: \"off\" must be true or false"),
    };
    // Counted before anything is read or kept: each entry costs work.
    for key in ["windows", "apps"] {
        let entries = params
            .get(key)
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if entries > MAX_APPS {
            return refused(format!(
                "limit: \"{key}\" has {entries} entries; the most in one request is {MAX_APPS}"
            ));
        }
    }
    let (sels, given) = match (strings(params, "windows"), strings(params, "apps")) {
        (Ok(sels), Ok(apps)) => (sels, apps),
        (Err(why), _) | (_, Err(why)) => return refused(why),
    };
    let current = store.reload();
    if !off && sels.is_empty() && given.is_empty() {
        let mut data = Map::new();
        data.insert("limit".into(), current.json());
        if let Allowed::Unreadable(why) = &current {
            data.insert("error".into(), json!(plain(why, 300)));
        }
        return reply(current.line(), data, false);
    }
    if off && !(sels.is_empty() && given.is_empty()) {
        return refused("limit: off (--off in a terminal) goes alone, without windows and apps");
    }

    // Everything that can be wrong whatever windows are open is told first,
    // so that no later answer depends on it.
    let mut picked = Vec::new();
    let mut named = Vec::new();
    for given in &given {
        match app_name(given) {
            Ok(app) => named.push(app),
            Err(why) => return refused(format!("limit: {why}")),
        }
    }
    let mut wants = Vec::new();
    for sel in &sels {
        match crate::steps::window_sel(&json!(sel), "limit", false, "") {
            Ok(parsed) => wants.push(parsed),
            Err(e) => return refused(format!("limit: {}: {}", quote(sel), e.problem)),
        }
    }
    let wanted = if off {
        Wanted::Off
    } else {
        let mut apps: BTreeSet<String> = named.iter().cloned().collect();
        if let Some(why) = too_many(&current, &apps) {
            return refused(why);
        }
        let list = if sels.is_empty() {
            Vec::new()
        } else {
            match desktop.windows() {
                Ok(list) => list,
                Err(e) => return refused(format!("limit: cannot list the windows: {}", e.message)),
            }
        };
        let mut failure = None;
        for (sel, wanted) in sels.iter().zip(&wants) {
            match usable(&list, sel, wanted) {
                Ok((app, window)) => {
                    apps.insert(app);
                    picked.push(Picked {
                        sel: sel.clone(),
                        window,
                    });
                }
                Err(why) => failure = failure.or(Some(why)),
            }
        }
        if let Some(why) = failure.or_else(|| too_many(&current, &apps)) {
            if !current.is_limited() {
                return refused(why);
            }
            note(
                audit,
                json!({
                    "limit": "refused",
                    "windows": sels.iter().take(MAX_ADDED).map(|s| plain(s, 60)).collect::<Vec<_>>(),
                    "count": sels.len(),
                    "was": current.json(),
                }),
            );
            return refused(NOT_ALL_USABLE);
        }
        Wanted::Apps(apps)
    };

    let verdict = decide(&current, &wanted);
    if verdict == Verdict::Same {
        let mut data = Map::new();
        data.insert("limit".into(), Value::Null);
        data.insert("changed".into(), json!(false));
        return reply("no limit: there was none to remove".into(), data, false);
    }
    let asked = matches!(verdict, Verdict::Wider { .. });
    if let Verdict::Wider { added } = &verdict {
        if (caller.gone)() {
            return Value::Null;
        }
        if let Err(e) = may_open(desktop, waits.person) {
            return not_asked(&current, &e);
        }
        // Before the steps are held up: they are only for a box that opens.
        if let Err(why) = store.pace.may_ask(QUESTION_TITLE) {
            return not_asked(&current, &Error::refused(why));
        }
        let answer = {
            let Some(_no_step_runs) = store.asking_within(waits.steps) else {
                return not_asked(
                    &current,
                    &Error::refused(
                        "steps are running, and the question waits for them to end; ask again",
                    ),
                );
            };
            // The steps may have taken a while. The pace counts a question
            // from here on, so one that is not put is not counted.
            if (caller.gone)() {
                return Value::Null;
            }
            if let Err(e) = may_open(desktop, Duration::ZERO) {
                return not_asked(&current, &e);
            }
            store.pace.ask(QUESTION_TITLE, || {
                ask(QUESTION_TITLE, &widen_question(&current, &wanted))
            })
        };
        let mut line = json!({
            "limit": "ask",
            "added": if added.is_empty() { json!("every app") } else { json!(added) },
            "was": current.json(),
        });
        let yes = match answer {
            Ok(yes) => yes,
            Err(NotAsked::NotNow(why)) => return not_asked(&current, &Error::refused(why)),
            Err(NotAsked::NoBox(why)) => {
                line["answer"] = json!("not asked");
                line["why"] = json!(why);
                note(audit, line);
                let why = format!("the person at the PC was not asked: {why}");
                return not_asked(&current, &Error::refused(why));
            }
        };
        line["answer"] = json!(if yes { "yes" } else { "no" });
        // The answer is the person's own, so it counts all the same.
        line["caller_left"] = json!((caller.left)());
        // The stop key works while the box is open.
        let stopped = yes && desktop.status().state == RunState::Stopped;
        if stopped {
            line["not_set"] = json!("the engine is stopped");
        }
        note(audit, line);
        if !yes {
            let why = Error::refused("the person did not allow more apps");
            return unchanged(&current, true, &why);
        }
        if stopped {
            let why = Error::new(
                ErrorCode::Stopped,
                "the engine was stopped while the question was open, so the Yes changed nothing; the person at the PC has to run deskhawk resume first",
            );
            return unchanged(&current, true, &why);
        }
    }

    let apps = match &wanted {
        Wanted::Off => None,
        Wanted::Apps(apps) => Some(apps),
    };
    let now = match store.save(apps) {
        Ok(now) => now,
        Err(why) => return refused(format!("limit: {why}\n{}", store.reload().line())),
    };
    note(
        audit,
        json!({
            "limit": if apps.is_some() { "set" } else { "off" },
            "apps": now.json(),
            "was": current.json(),
            "asked": asked,
        }),
    );

    let mut data = Map::new();
    data.insert("limit".into(), now.json());
    data.insert("changed".into(), json!(true));
    data.insert("asked".into(), json!(asked));
    if !now.is_limited() {
        return reply(
            "no limit: every app can be seen and used again".into(),
            data,
            false,
        );
    }
    let mut text = now.line();
    for app in &named {
        text.push_str(&format!("\n  app \"{}\"", plain(app, MAX_APP_CHARS)));
    }
    if asked {
        text.push_str("\n  the person allowed this in the question box");
    }
    if !picked.is_empty() {
        // A window chooses its own title.
        text.push('\n');
        text.push_str(UNTRUSTED_HEADER);
        data.insert("notice".into(), json!(NOTICE));
    }
    for p in &picked {
        text.push_str(&format!(
            "\n  {}: window {} {} ({})",
            plain(&p.sel, 80),
            hex_id(p.window.id),
            quote(&p.window.title),
            plain(&p.window.app, 40)
        ));
    }
    data.insert(
        "picked".into(),
        picked
            .iter()
            .map(|p| {
                json!({
                    "window": p.sel,
                    "id": hex_id(p.window.id),
                    "title": plain(&p.window.title, 80),
                    "app": p.window.app,
                })
            })
            .collect(),
    );
    data.insert("apps".into(), json!(named));
    reply(text, data, false)
}

// ---------------------------------------------------------- enforcement

/// What the engine has handed out, whatever the limit was at the time.
#[derive(Default)]
struct Seen {
    /// The window of every ref. A ref names one control of one window for
    /// the life of the engine and is never handed out again.
    refs: HashMap<String, u64>,
    /// The app of every window.
    apps: HashMap<u64, String>,
    /// The last name read for the app of every window. An app that is
    /// closing may have none left to read, and `apps` then holds an empty one.
    named: HashMap<u64, String>,
}

impl Seen {
    fn note_app(&mut self, window: u64, app: &str) {
        self.apps.insert(window, app.to_string());
        if !app.is_empty() {
            self.named.insert(window, app.to_string());
        }
    }
}

/// Why a window that is not listed any more was not searched.
const HUNG: &str = "the app does not respond, and the system hides its window";

/// The engine as every door of the host sees it: within the limit.
///
/// With no limit, every call goes to the engine unchanged. With a limit,
/// windows of other apps are left out of every list and refused as targets
/// with `out_of_scope`, and the steps of an `act` are checked one at a time
/// as each is about to run. A step that acts is checked again right before it
/// does, and a `drag` or a `hold`, which keeps something
/// down for a while, again and again until it ends. The methods of
/// [`Desktop`] leave the changes of other windows out too; the `_raw` methods
/// keep them for a caller that counts what it leaves out.
pub struct Limited {
    inner: Arc<dyn Desktop>,
    store: Arc<LimitStore>,
    /// Ask the system which window is at a point or in front, instead of
    /// reading it off the window list. Off for the fake desktop.
    system_points: bool,
    seen: Mutex<Seen>,
    /// Told of the steps that end here and never reach the engine, which
    /// tells the same watcher of all others.
    watcher: WatcherSlot,
}

impl Limited {
    pub fn new(inner: Arc<dyn Desktop>, store: Arc<LimitStore>, system_points: bool) -> Self {
        Self {
            inner,
            store,
            system_points,
            seen: Mutex::new(Seen::default()),
            watcher: WatcherSlot::default(),
        }
    }

    /// Tell `watcher` of the steps that never reach the engine: those the
    /// limit refuses, and the waits that run here.
    pub fn tell(&self, watcher: Arc<dyn StepWatcher>) {
        self.watcher.set(Some(watcher));
    }

    pub fn allowed(&self) -> Allowed {
        self.store.allowed()
    }

    /// Is the person asked before a risky press?
    pub fn asks(&self) -> bool {
        self.store.confirm.on()
    }

    /// Answer a request about the limit where no engine host runs. Nobody
    /// can be asked there, so the limit never becomes wider.
    #[cfg(feature = "mcp")]
    pub fn answer_alone(&self, params: &Value, audit: &Mutex<Audit>) -> Value {
        answer(
            &self.store,
            self.inner.as_ref(),
            params,
            &|_, _| Err("without an engine host there is nobody to ask".into()),
            Some(audit),
        )
    }

    /// The engine's window list, every window, noting each one's app.
    fn list(&self) -> Result<Vec<WindowInfo>> {
        let list = self.inner.windows()?;
        let mut seen = locked(&self.seen);
        for w in &list {
            seen.note_app(w.id, &w.app);
        }
        if seen.refs.len() > MAX_REFS {
            let open: std::collections::HashSet<u64> = list.iter().map(|w| w.id).collect();
            seen.refs.retain(|_, window| open.contains(window));
        }
        Ok(list)
    }

    /// Note the apps of the windows open now, for the changes about to be
    /// listed.
    pub fn note_windows(&self) {
        let _ = self.list();
    }

    fn note_refs<'a>(&self, window: u64, refs: impl IntoIterator<Item = &'a String>) {
        let mut seen = locked(&self.seen);
        for r in refs {
            seen.refs.insert(r.clone(), window);
        }
    }

    fn note_changes(&self, changes: &[Change]) {
        let mut seen = locked(&self.seen);
        for c in changes {
            match &c.kind {
                ChangeKind::WindowOpened { app, .. }
                | ChangeKind::WindowClosed { app, .. }
                | ChangeKind::WindowFocused { app, .. } => {
                    seen.note_app(c.window, app);
                }
                ChangeKind::ElementAdded { element } => {
                    seen.refs.insert(element.r.clone(), c.window);
                }
                ChangeKind::ElementRemoved { r, .. }
                | ChangeKind::ElementChanged { r, .. }
                | ChangeKind::FocusMoved { r, .. } => {
                    seen.refs.insert(r.clone(), c.window);
                }
                _ => {}
            }
        }
    }

    fn note_results(&self, results: &[StepResult]) {
        for r in results {
            self.note_changes(&r.changes);
        }
    }

    fn app_of(&self, window: u64) -> Option<String> {
        locked(&self.seen).apps.get(&window).cloned()
    }

    fn window_allowed(&self, allowed: &Allowed, window: u64) -> bool {
        self.app_of(window).is_some_and(|app| allowed.allows(&app))
    }

    /// Was this window inside the limit, and is it no longer open? Only then
    /// is the caller told so. Any other window is outside the limit, open or
    /// not, so nothing is learned about the windows of other apps.
    fn gone(&self, allowed: &Allowed, window: u64) -> bool {
        let app = locked(&self.seen).named.get(&window).cloned();
        app.is_some_and(|app| allowed.allows(&app))
            && self
                .list()
                .is_ok_and(|open| open.iter().all(|w| w.id != window))
    }

    /// The window of a ref, when it is inside the limit.
    fn window_of(&self, allowed: &Allowed, r: &str) -> Result<u64> {
        let window = locked(&self.seen).refs.get(r).copied();
        match window {
            Some(w) if self.window_allowed(allowed, w) => Ok(w),
            Some(w) if self.gone(allowed, w) => {
                Err(Error::stale(format!("{r} is gone: its window closed")))
            }
            _ => Err(allowed.error()),
        }
    }

    /// Is this change listed under the limit? A change of no window is; a
    /// window opening, closing or coming to the front goes by the app it
    /// carries; any other by the app of its window. A window never seen is
    /// outside.
    pub fn keeps(&self, allowed: &Allowed, c: &Change) -> bool {
        if !allowed.is_limited() || c.window == 0 {
            return true;
        }
        match &c.kind {
            ChangeKind::WindowOpened { app, .. }
            | ChangeKind::WindowClosed { app, .. }
            | ChangeKind::WindowFocused { app, .. } => allowed.allows(app),
            _ => self.window_allowed(allowed, c.window),
        }
    }

    fn keep(&self, allowed: &Allowed, changes: Vec<Change>) -> Vec<Change> {
        changes
            .into_iter()
            .filter(|c| self.keeps(allowed, c))
            .collect()
    }

    /// The windows inside the limit, and how many others there are.
    pub fn windows_counted(&self) -> Result<(Vec<WindowInfo>, usize)> {
        let allowed = self.allowed();
        let list = self.list()?;
        let total = list.len();
        let inside: Vec<WindowInfo> = list
            .into_iter()
            .filter(|w| allowed.allows(&w.app))
            .collect();
        let outside = total - inside.len();
        Ok((inside, outside))
    }

    /// The one window inside the limit that a selector picks. Windows of
    /// other apps count as absent, so whether one of them would have matched
    /// is never told.
    fn pick(&self, allowed: &Allowed, sel: &WindowSel) -> Result<WindowInfo> {
        if *sel == WindowSel::All {
            return Err(Error::invalid("one window is needed here, not all"));
        }
        self.list()?
            .into_iter()
            .filter(|w| allowed.allows(&w.app))
            .find(|w| crate::steps::picks(sel, w))
            .ok_or_else(|| match sel {
                WindowSel::Id(id) if self.gone(allowed, *id) => {
                    let id = hex_id(*id);
                    Error::not_found(format!("window {id} is gone (closed or hidden)"))
                }
                _ => allowed.error(),
            })
    }

    /// The listed window at a screen point: the one the system reports
    /// there, or else the one the engine tells of. Where neither can say it,
    /// there is none.
    fn window_at(&self, list: &[WindowInfo], x: i32, y: i32) -> Option<WindowInfo> {
        #[cfg(all(windows, feature = "engine"))]
        if self.system_points {
            return listed(list, deskhawk_win::limited_window_at(x, y)).cloned();
        }
        // Built without the engine, Windows cannot be asked: then no window
        // is known to be there.
        #[cfg(all(windows, not(feature = "engine")))]
        if self.system_points {
            return None;
        }
        #[cfg(not(windows))]
        let _ = self.system_points;
        let there = self.inner.window_at_point(x, y).ok().flatten()?;
        list.iter().find(|w| w.id == there).cloned()
    }

    /// Is this screen point on a window inside the limit?
    fn point_allowed(&self, allowed: &Allowed, list: &[WindowInfo], (x, y): (i32, i32)) -> bool {
        self.window_at(list, x, y)
            .is_some_and(|w| allowed.allows(&w.app))
    }

    /// The step to run when it is inside the limit; selectors are replaced by
    /// the id of the window checked, so the engine acts on that window.
    fn check_step(&self, allowed: &Allowed, step: &Step) -> Result<Step> {
        let inside = |ok: bool| {
            if ok {
                Ok(step.clone())
            } else {
                Err(allowed.error())
            }
        };
        let checked = match step {
            Step::Click {
                target: Target::Ref(r),
                ..
            }
            | Step::Hover {
                target: Target::Ref(r),
            }
            | Step::Scroll {
                target: Target::Ref(r),
                ..
            }
            | Step::Invoke { target: r }
            | Step::Set { target: r, .. }
            | Step::Toggle { target: r, .. }
            | Step::Select { target: r }
            | Step::Expand { target: r, .. }
            | Step::Type { into: Some(r), .. } => self.window_of(allowed, r).map(|_| step.clone()),
            Step::Click {
                target: Target::Point { x, y },
                with,
                ..
            } => {
                let list = self.list()?;
                // The modifiers go to the window that has the keyboard.
                inside(
                    self.point_allowed(allowed, &list, (*x, *y))
                        && (with.is_empty() || focus_allowed(allowed, &list)),
                )
            }
            Step::Hover {
                target: Target::Point { x, y },
            }
            | Step::Scroll {
                target: Target::Point { x, y },
                ..
            } => {
                let list = self.list()?;
                inside(self.point_allowed(allowed, &list, (*x, *y)))
            }
            Step::Drag { from, to, via, .. } => {
                let mut points = via.clone();
                for end in [from, to] {
                    match end {
                        Target::Ref(r) => {
                            self.window_of(allowed, r)?;
                        }
                        Target::Point { x, y } => points.push((*x, *y)),
                    }
                }
                let list = self.list()?;
                inside(
                    points
                        .iter()
                        .all(|point| self.point_allowed(allowed, &list, *point)),
                )
            }
            Step::Type { into: None, .. } | Step::Key { .. } | Step::Hold { .. } => {
                let list = self.list()?;
                inside(focus_allowed(allowed, &list))
            }
            Step::Focus { window } => self.pick(allowed, window).map(|w| Step::Focus {
                window: WindowSel::Id(w.id),
            }),
            Step::Arrange { window, to } => self.pick(allowed, window).map(|w| Step::Arrange {
                window: WindowSel::Id(w.id),
                to: *to,
            }),
            Step::Menu { window, path } => self.pick(allowed, window).map(|w| Step::Menu {
                window: WindowSel::Id(w.id),
                path: path.clone(),
            }),
            Step::Open { target } => match allowed {
                Allowed::Apps(apps) => inside(opens(target, apps)),
                _ => inside(false),
            },
            Step::Wait { .. } | Step::WaitFor { .. } => Ok(step.clone()),
            Step::Paste { into: Some(r), .. } => self.window_of(allowed, r).map(|_| step.clone()),
            Step::Paste { into: None, .. } => inside(focus_allowed(allowed, &self.list()?)),
        }?;
        self.chord_reaches_the_app(allowed, step)?;
        Ok(checked)
    }

    /// Under a limit the keys of a step must be for the app in front. The
    /// window there says nothing about a chord that the system answers.
    fn chord_reaches_the_app(&self, allowed: &Allowed, step: &Step) -> Result<()> {
        if !allowed.is_limited() {
            return Ok(());
        }
        let system = || match self.inner.status().platform.as_str() {
            "windows" => Some(Platform::Windows),
            "macos" => Some(Platform::MacOs),
            "linux" => Some(Platform::Linux),
            _ => None,
        };
        let why = match step {
            Step::Key { chord } | Step::Hold { chord, .. } => kept_back(chord, system())?,
            Step::Click { with, .. } if !with.is_empty() => kept_back_with_click(with, system())?,
            _ => None,
        };
        match why {
            Some(why) => Err(Error::new(
                ErrorCode::OutOfScope,
                format!("{why}; {}", allowed.refusal()),
            )),
            None => Ok(()),
        }
    }

    fn stopped(&self) -> bool {
        self.inner.status().state == RunState::Stopped
    }

    /// `wait_for` under a limit, as the engine runs it.
    fn wait_for(&self, until: &WaitUntil, timeout_ms: u64) -> StepResult {
        let total = timeout_ms.min(MAX_WAIT_MS);
        let since = self.inner.status().seq;
        let step = Step::WaitFor {
            until: until.clone(),
            timeout_ms,
        };
        if until.check().is_ok() {
            self.watcher.begins(&StepNotice::new(&step, false, false));
        }
        // In slices, so that a stop ends it early. The slices are one wait:
        // they share how long it has been quiet.
        let quiet = QuietSoFar::default();
        let (waited, _) = crate::tools::sliced(
            &|until, slice| self.wait_limited(since, until, slice, &quiet),
            until,
            total,
            STOP_LOOK_MS,
            &|| self.stopped(),
        );
        let waited = match waited {
            Ok(r) if !r.met && self.stopped() => {
                Err(Error::new(ErrorCode::Stopped, "stopped while waiting"))
            }
            waited => waited,
        };
        let mut result = StepResult {
            index: 0,
            step: echo(&step),
            effect: Effect::Confirmed,
            route: "wait".into(),
            detail: String::new(),
            error: None,
            changes: Vec::new(),
            ms: 0.0,
            window: None,
        };
        match waited {
            Ok(r) if r.met => {}
            Ok(_) => {
                result.effect = Effect::Failed;
                result.error = Some(ErrorCode::Timeout);
                result.detail = until.unmet("the condition was not met within", total);
            }
            Err(e) => {
                result.effect = match e.code {
                    ErrorCode::Stopped | ErrorCode::Invalid => Effect::Refused,
                    _ => Effect::Failed,
                };
                result.error = Some(e.code);
                result.detail = e.message;
            }
        }
        result.changes = self.inner.changes_since(since).0;
        result
    }

    /// Tell the watcher how steps ended that the engine never saw.
    fn told(&self, results: Vec<StepResult>) -> Vec<StepResult> {
        results.iter().for_each(|r| self.watcher.ends(r));
        results
    }

    /// Run steps one at a time, each checked within the limit as it is just
    /// before the step runs. So a limit the person sets while a batch runs
    /// holds for the rest of it, the first one too. The changes of every
    /// window stay in the results.
    pub fn act_raw(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.act_since(Instant::now(), steps, stop_on_error)
    }

    /// [`Limited::act_raw`] for a call that began at `called`.
    pub(crate) fn act_since(
        &self,
        called: Instant,
        steps: &[Step],
        stop_on_error: bool,
    ) -> Vec<StepResult> {
        let none_runs = |code: ErrorCode, detail: String| -> Vec<StepResult> {
            steps
                .iter()
                .enumerate()
                .map(|(index, step)| not_run(index, step, code, detail.clone()))
                .collect()
        };
        // Never handed to the engine unchecked, whatever the engine would do
        // with it.
        if steps.len() > MAX_STEPS {
            return self.told(none_runs(
                ErrorCode::Invalid,
                format!("{} steps in one call; the most is {MAX_STEPS}", steps.len()),
            ));
        }
        let mut out = Vec::with_capacity(steps.len());
        let mut failed = false;
        for (index, step) in steps.iter().enumerate() {
            let begun = Instant::now();
            let allowed = self.allowed();
            // A step that can send input holds the gate while it is checked
            // and run; a wait sends nothing and does not hold up the question.
            let waits = matches!(step, Step::Wait { .. } | Step::WaitFor { .. });
            let mut running = if waits { None } else { self.store.acting() };
            // Does the engine see the step, and so tell of it?
            let mut in_engine = false;
            // With no limit a stop is the answer for every step left, as in
            // the engine.
            let skips = failed && stop_on_error && (allowed.is_limited() || !self.stopped());
            let mut result = if skips {
                StepResult {
                    index,
                    step: echo(step),
                    effect: Effect::Skipped,
                    route: "none".into(),
                    detail: "an earlier step did not succeed".into(),
                    error: None,
                    changes: Vec::new(),
                    ms: 0.0,
                    window: None,
                }
            } else if !waits && running.is_none() {
                not_run(index, step, ErrorCode::Refused, QUESTION_OPEN.into())
            } else if self.stopped() {
                // A stop comes first: the engine refuses the step itself.
                in_engine = true;
                self.run_one(step)
            } else if let Step::Open { target } = step {
                let (result, told) = self.open(&allowed, step, target);
                in_engine = told;
                result
            } else if let Err(e) = fits_in_call(steps, index, called.elapsed()) {
                // The engine gets one step at a time here and does not know
                // how long the call has run.
                not_run(index, step, e.code, e.message)
            } else if confirm::presses(step) && self.store.confirm.on() {
                let (result, told) = self.press(step, &mut running);
                in_engine = told;
                result
            } else if waits && !allowed.is_limited() {
                in_engine = true;
                self.run_one(step)
            } else if !allowed.is_limited() {
                in_engine = true;
                self.run_within(step, self)
            } else {
                match self.check_step(&allowed, step) {
                    Ok(Step::WaitFor { until, timeout_ms }) => self.wait_for(&until, timeout_ms),
                    Ok(checked) => {
                        in_engine = true;
                        if waits {
                            self.run_one(&checked)
                        } else {
                            let result = self.run_within(&checked, self);
                            self.note_named(&checked, &result);
                            result
                        }
                    }
                    Err(e) => not_started(step, e),
                }
            };
            if matches!(step, Step::Key { .. } | Step::Hold { .. })
                && result.error.is_none()
                && result.effect != Effect::Skipped
                && matches!(self.keyboard(), Err(e) if e.code == ErrorCode::OutOfScope)
            {
                result.detail = match result.detail.as_str() {
                    "" => KEYBOARD_LEFT.into(),
                    said => format!("{said}; {KEYBOARD_LEFT}"),
                };
            }
            result.index = index;
            if result.effect != Effect::Skipped {
                result.ms = begun.elapsed().as_secs_f64() * 1000.0;
            }
            if matches!(result.effect, Effect::Refused | Effect::Failed) {
                failed = true;
            }
            drop(running);
            if !in_engine && result.effect != Effect::Skipped {
                self.watcher.ends(&result);
            }
            self.note_changes(&result.changes);
            out.push(result);
        }
        out
    }

    /// `open`: what the engine opens, and, when that finds nothing to open,
    /// the installed program with this display name or id. Under a limit a
    /// program outside it counts as not installed: the refusal is the one for
    /// any other target outside, and nothing is learned about the program.
    ///
    /// Also says whether the engine saw the step, and so told the watcher of
    /// its end. When the program is opened, or cannot be because several have
    /// the name, that is the end of the step, and what the watcher holds of
    /// the first attempt is dropped.
    fn open(&self, allowed: &Allowed, step: &Step, target: &str) -> (StepResult, bool) {
        let checked = if allowed.is_limited() {
            self.check_step(allowed, step)
        } else {
            Ok(step.clone())
        };
        let (mut result, told) = match checked {
            Ok(checked) => (self.run_within(&checked, self), true),
            Err(e) => (not_run(0, step, e.code, e.message), false),
        };
        // Any other error is about something that is there, or about now. A
        // refusal can be about now too: another step has the turn, or the host
        // is ending. A name is looked up all the same then. What may only be
        // an id as a reply shows it is not: another thing can really have that
        // name or path, and the No was for that one.
        let nothing_there = result.error == Some(ErrorCode::NotFound);
        let nothing_to_open = matches!(
            result.error,
            Some(
                ErrorCode::NotFound
                    | ErrorCode::Refused
                    | ErrorCode::Invalid
                    | ErrorCode::OutOfScope
            )
        );
        let look_it_up = if may_be_a_name(target) {
            nothing_to_open
        } else {
            nothing_there && may_be_a_shown_path(target)
        };
        if !look_it_up {
            return (result, told);
        }
        let programs = match self.programs() {
            Ok(programs) => programs,
            Err(e) => {
                if e.code != ErrorCode::Unsupported {
                    result.detail = format!("{}; {}", result.detail, e.message);
                }
                return (result, told);
            }
        };
        // What is held when the engine never saw this step is the end of an
        // earlier one, and that has to be told.
        let first_end_is_not_the_last = || {
            if told {
                open_goes_on();
            }
        };
        let found = if nothing_there {
            program_named(&programs, target)
        } else {
            program_called(&programs, target)
        };
        match found {
            Ok(program) => {
                first_end_is_not_the_last();
                match self.inner.open_program(program, self) {
                    Ok(opened) => (opened, true),
                    Err(e) => (not_run(0, step, e.code, e.message), false),
                }
            }
            // Several programs have this name.
            Err(e) if e.code == ErrorCode::Invalid => {
                first_end_is_not_the_last();
                (not_run(0, step, e.code, e.message), false)
            }
            Err(e) => {
                // A refusal stays as it is: under a limit nothing tells
                // whether a program outside it is installed.
                if result.error == Some(ErrorCode::NotFound) {
                    result.detail = format!("{}; {}", result.detail, e.message);
                }
                (result, told)
            }
        }
    }

    /// One step through the engine.
    fn run_one(&self, step: &Step) -> StepResult {
        let mut results = self.inner.act(std::slice::from_ref(step), true);
        self.note_results(&results);
        match results.pop() {
            Some(result) if results.is_empty() => result,
            _ => StepResult {
                index: 0,
                step: echo(step),
                effect: Effect::Failed,
                route: "none".into(),
                detail: "the engine answered a different number of steps".into(),
                error: Some(ErrorCode::Os),
                changes: Vec::new(),
                ms: 0.0,
                window: None,
            },
        }
    }

    fn still_inside(&self, inside: impl Fn(&Allowed, &[WindowInfo]) -> bool) -> Result<()> {
        let allowed = self.allowed();
        if !allowed.is_limited() || inside(&allowed, &self.list()?) {
            Ok(())
        } else {
            Err(allowed.error())
        }
    }

    /// One step that acts. It can wait for seconds, for the person, for its
    /// turn and for the watcher, so the engine asks this limit again right
    /// before it acts, and until it ends when it keeps something down. With no
    /// limit set the questions cost next to nothing, and one set meanwhile is
    /// seen.
    fn run_within(&self, step: &Step, bounds: &dyn Bounds) -> StepResult {
        let bounds = ChordToo {
            limited: self,
            step,
            bounds,
        };
        match self.inner.act_within(step, &bounds) {
            Ok(result) => {
                self.note_changes(&result.changes);
                result
            }
            // An engine that cannot ask on the way runs a step only while
            // there is nothing to ask. What a menu step presses is known only
            // on the way.
            Err(e)
                if e.code == ErrorCode::Unsupported
                    && !self.allowed().is_limited()
                    && !(matches!(step, Step::Menu { .. }) && self.store.confirm.on()) =>
            {
                self.run_one(step)
            }
            Err(e) => {
                let result = not_run(0, step, e.code, e.message);
                self.watcher.ends(&result);
                result
            }
        }
    }

    /// A step that could press a control, while the person wants to be asked
    /// before a risky press. It is looked at before it runs, once more after a
    /// Yes, which was for the control the question showed, and by [`Pass`]
    /// right before the engine acts, which can have waited until then. `running`
    /// is the gate the step holds. It is given back while the person is asked,
    /// so that the box can open.
    ///
    /// Also says whether the engine saw the step last, and so told the
    /// watcher of its end.
    fn press<'a>(
        &'a self,
        step: &Step,
        running: &mut Option<RwLockReadGuard<'a, ()>>,
    ) -> (StepResult, bool) {
        let mut window = None;
        let (mut result, told) = self.press_and_ask(step, running, &mut window);
        result.window = result.window.or(window);
        (result, told)
    }

    /// [`Limited::press`], which gives the result its window. An attempt that
    /// the question ended leaves in `window` the one it went on with: what
    /// comes after it can end the step before it has a window again.
    fn press_and_ask<'a>(
        &'a self,
        step: &Step,
        running: &mut Option<RwLockReadGuard<'a, ()>>,
        window: &mut Option<u64>,
    ) -> (StepResult, bool) {
        let mut agreed: Option<Pressing> = None;
        loop {
            let looked = match &agreed {
                Some(agreed) => self.looked_again(step, agreed),
                None => self.looked_at(step),
            };
            let (checked, risky) = match looked {
                Ok(looked) => looked,
                Err(e) => return (not_started(step, e), false),
            };
            let asks = match risky {
                Some(risky) if agreed.as_ref() != Some(&risky) => risky,
                None if agreed.is_some() && !matches!(checked, Step::Menu { .. }) => {
                    return (not_run(0, step, ErrorCode::StaleRef, CHANGED.into()), false)
                }
                _ => {
                    let bounds = Pass {
                        limited: self,
                        step: &checked,
                        agreed: agreed.as_ref(),
                        asks: Mutex::new(None),
                        dragging: AtomicBool::new(false),
                    };
                    let result = self.run_within(&checked, &bounds);
                    let asks = locked(&bounds.asks).take();
                    let Some(asks) = asks else {
                        self.note_named(&checked, &result);
                        return (result, true);
                    };
                    // That was not the end of the step.
                    open_goes_on();
                    *window = result.window.or(*window);
                    asks
                }
            };
            if agreed.is_some() {
                return (not_run(0, step, ErrorCode::StaleRef, CHANGED.into()), false);
            }
            drop(running.take());
            if let Err(e) = confirm::ask_about(&self.store, self.inner.as_ref(), &asks) {
                return (not_run(0, step, e.code, e.message), false);
            }
            *running = self.store.acting();
            if running.is_none() {
                return (
                    not_run(0, step, ErrorCode::Refused, QUESTION_OPEN.into()),
                    false,
                );
            }
            agreed = Some(asks);
        }
    }

    /// The step to run when it is inside the limit, and the risky control that
    /// it would press.
    fn looked_at(&self, step: &Step) -> Result<(Step, Option<Pressing>)> {
        // The question can have been open for a while.
        let allowed = self.allowed();
        let checked = match (step, allowed.is_limited()) {
            // The engine must act on the window that was asked about. One
            // that is not there is for the engine to report.
            (Step::Menu { window, path }, false) => {
                let window = match self.pick(&allowed, window) {
                    Ok(w) => WindowSel::Id(w.id),
                    Err(_) => window.clone(),
                };
                let path = path.clone();
                Step::Menu { window, path }
            }
            (_, false) => step.clone(),
            (_, true) => self.check_step(&allowed, step)?,
        };
        let risky = self.pressed_by(&checked)?;
        Ok((checked, risky))
    }

    /// The same after a Yes to `agreed`. The box had the keyboard until now and
    /// can have been over a point. So a step that goes to whatever is there
    /// gives it a moment to be gone.
    fn looked_again(&self, step: &Step, agreed: &Pressing) -> Result<(Step, Option<Pressing>)> {
        let begun = Instant::now();
        let goes_there = matches!(
            step,
            Step::Key { .. }
                | Step::Hold { .. }
                | Step::Type { into: None, .. }
                | Step::Drag { .. }
                | Step::Click {
                    target: Target::Point { .. },
                    ..
                }
        );
        loop {
            let looked = self.looked_at(step);
            let same = matches!(&looked, Ok((_, Some(now))) if now == agreed);
            if same || !goes_there || begun.elapsed() >= FOCUS_BACK {
                return looked;
            }
            std::thread::sleep(POLL);
        }
    }

    /// The risky control that this step would press, as it is now. `None` when
    /// nothing says that it is one. For an item of a menu the engine asks on
    /// the way, see [`Pass`]. What cannot be read is not pressed, and in a
    /// window that was read only in part nothing is taken for harmless that
    /// the missing part could change.
    fn pressed_by(&self, step: &Step) -> Result<Option<Pressing>> {
        match step {
            Step::Invoke { target: r }
            | Step::Toggle { target: r, .. }
            | Step::Select { target: r }
            | Step::Expand { target: r, .. } => Ok(self.holding(r)?.and_then(|(snap, at)| {
                Pressing::first(&snap.window, pressed_at(&snap.elements, at))
            })),
            Step::Click { target, .. } => {
                let Some((snap, hit)) = self.hit(target)? else {
                    return Ok(None);
                };
                // A click on a ref can run the control's own action, or go to
                // whatever is in its middle.
                let own = match target {
                    Target::Ref(_) => pressed_at(&snap.elements, hit[0]),
                    Target::Point { .. } => None,
                };
                let there = innermost(&snap.elements, &controls_of(&snap.elements, &hit));
                let risky = Pressing::first(&snap.window, own.into_iter().chain(there));
                unless_cut(risky, snap.truncated)
            }
            Step::Drag { from, to, .. } => {
                let Some((snap, ends)) = self.hit(to)? else {
                    return Ok(None);
                };
                let mut cut = snap.truncated;
                let ends = controls_of(&snap.elements, &ends);
                // One that holds both ends is clicked. In an open menu the item
                // under the pointer is pressed when the button is let go,
                // wherever it went down.
                let mut at_start: Vec<Element> = Vec::new();
                let began: BTreeSet<String> = match self.hit(from)? {
                    Some((snap, began)) => {
                        cut |= snap.truncated;
                        let began = controls_of(&snap.elements, &began);
                        let under = innermost(&snap.elements, &began);
                        at_start = under.into_iter().cloned().collect();
                        began
                            .into_iter()
                            .map(|at| snap.elements[at].r.clone())
                            .collect()
                    }
                    None => BTreeSet::new(),
                };
                let both = ends
                    .iter()
                    .copied()
                    .filter(|at| began.contains(&snap.elements[*at].r))
                    .collect();
                let item = innermost(&snap.elements, &ends)
                    .into_iter()
                    .filter(|e| e.role == "menuitem");
                let clicked = innermost(&snap.elements, &both).into_iter().chain(item);
                let mut risky = Pressing::first(&snap.window, clicked);
                if let Some(risky) = &mut risky {
                    // What is at one end only can get the drag or the drop.
                    let at_end = innermost(&snap.elements, &ends);
                    risky.also(at_end.into_iter().chain(&at_start));
                }
                unless_cut(risky, cut)
            }
            Step::Key { .. } | Step::Hold { .. } => match self.in_front()? {
                Some(snap) => by_keyboard(&snap),
                None => Ok(None),
            },
            Step::Type { text, into } => {
                let (snap, at) = match into {
                    // Typing gives this one the keyboard first.
                    Some(r) => match self.holding(r)? {
                        Some((snap, at)) => (snap, Some(at)),
                        None => return Ok(None),
                    },
                    None => match self.in_front()? {
                        Some(snap) => (snap, None),
                        None => return Ok(None),
                    },
                };
                let (before, after) = text.split_once('\t').unwrap_or((text, ""));
                if confirm::text_presses(after) {
                    let reached = snap.elements.iter().filter(|e| tab_reaches(e));
                    if let Some(risky) = Pressing::first(&snap.window, reached) {
                        return Err(Error::refused(risky.not_pressed(AFTER_A_TAB)));
                    }
                    unless_cut(None, snap.truncated)?;
                }
                if !confirm::text_presses(before) {
                    return Ok(None);
                }
                match at {
                    Some(at) => Ok(Pressing::first(
                        &snap.window,
                        pressed_at(&snap.elements, at),
                    )),
                    None => by_keyboard(&snap),
                }
            }
            _ => Ok(None),
        }
    }

    /// A window with every element of it, read now. `None` when it is gone.
    fn read_whole(&self, window: &WindowSel) -> Result<Option<Snapshot>> {
        self.read_all_of(window, true)
    }

    /// [`Self::read_whole`]. Unless the caller `named` the window, nothing is
    /// set in its app for it.
    fn read_all_of(&self, window: &WindowSel, named: bool) -> Result<Option<Snapshot>> {
        let opts = SeeOptions {
            scope: Scope::All,
            max: usize::MAX,
            offscreen: true,
        };
        let read = if named {
            self.inner.see(window, &opts)
        } else {
            self.inner.see_as_it_is(window, &opts)
        };
        match read {
            Ok(snap) => Ok(Some(snap)),
            Err(e) if e.code == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(unread(&e)),
        }
    }

    /// The window that has the keyboard, read now.
    fn in_front(&self) -> Result<Option<Snapshot>> {
        if let Some(front) = self.inner.front() {
            let snap = self.read_whole(&WindowSel::Id(front))?;
            if snap.is_some() {
                return Ok(snap);
            }
        }
        self.read_whole(&WindowSel::Focused)
    }

    /// The window that holds the element of this ref, read now, and where in it
    /// the element is. `None` for a part of a picture: that is a text or an
    /// image, never a button.
    fn holding(&self, r: &str) -> Result<Option<(Snapshot, usize)>> {
        if r.starts_with('p') {
            return Ok(None);
        }
        let known = locked(&self.seen).refs.get(r).copied();
        let windows = match known {
            Some(window) => vec![window],
            // Handed out in a way that is not noted here.
            None => self.list()?.iter().map(|w| w.id).collect(),
        };
        for window in windows {
            let snap = match self.read_all_of(&WindowSel::Id(window), known.is_some()) {
                Ok(Some(snap)) => snap,
                Ok(None) if known.is_some() => {
                    return Err(Error::stale(format!("{r} is gone: its window closed")))
                }
                Err(e) if known.is_some() => return Err(e),
                _ => continue,
            };
            if let Some(at) = snap.elements.iter().position(|e| e.r == *r) {
                return Ok(Some((snap, at)));
            }
        }
        Err(match known {
            Some(_) => Error::stale(format!("{r} is gone: its element is no longer on screen")),
            None => Error::not_found(format!("{r} is not known; refs come from see and find")),
        })
    }

    /// The window that a click on this target goes to, read now, and the
    /// elements that the click hits. For a ref its own element is the first,
    /// and then come those inside it that are in its middle, as real input goes
    /// there. `None` where there is nothing to look at.
    fn hit(&self, target: &Target) -> Result<Option<(Snapshot, Vec<usize>)>> {
        let (x, y) = match target {
            Target::Ref(r) => {
                return Ok(self.holding(r)?.map(|(snap, at)| {
                    let hit = std::iter::once(at)
                        .chain(in_the_middle(&snap.elements, at))
                        .collect();
                    (snap, hit)
                }))
            }
            Target::Point { x, y } => (*x, *y),
        };
        for window in self.windows_there(x, y)? {
            let Some(snap) = self.read_whole(&WindowSel::Id(window))? else {
                continue;
            };
            let hit: Vec<usize> = (0..snap.elements.len())
                .filter(|at| !snap.elements[*at].offscreen)
                .filter(|at| snap.elements[*at].rect.contains(x, y))
                .collect();
            if !hit.is_empty() {
                return Ok(Some((snap, hit)));
            }
            // It can be in the part that was not read.
            unless_cut(None, snap.truncated)?;
        }
        Ok(None)
    }

    /// The window that a click at this point goes to, and behind it the one
    /// that it belongs to. On Windows an open menu is a window of its own that
    /// is in no list, and it can be read as one.
    fn windows_there(&self, x: i32, y: i32) -> Result<Vec<u64>> {
        #[cfg(all(windows, feature = "engine"))]
        if self.system_points {
            let (window, owner) = deskhawk_win::limited_window_at(x, y);
            let mut there = vec![window, owner];
            there.retain(|id| *id != 0);
            there.dedup();
            return Ok(there);
        }
        match self.inner.window_at_point(x, y) {
            Ok(window) => Ok(window.into_iter().collect()),
            Err(e) => Err(unread(&e)),
        }
    }

    /// The answer to a menu step can name items of its window by their refs,
    /// such as the two that have one name, for the next step to use.
    fn note_named(&self, step: &Step, result: &StepResult) {
        if let Step::Menu {
            window: WindowSel::Id(id),
            ..
        } = step
        {
            self.note_refs(*id, &named_refs(&result.detail));
        }
    }

    /// The changes since `since`, of every window.
    pub fn changes_raw(&self, since: u64) -> (Vec<Change>, u64) {
        let (changes, seq) = self.inner.changes_since(since);
        self.note_changes(&changes);
        (changes, seq)
    }

    /// A wait, with the changes of every window in its result. A wait that is
    /// made of several passes the same `quiet` to each.
    pub fn wait_raw(
        &self,
        since: u64,
        until: &WaitUntil,
        timeout_ms: u64,
        quiet: &QuietSoFar,
    ) -> Result<WaitResult> {
        if !self.allowed().is_limited() {
            let result = self.inner.wait(since, until, timeout_ms)?;
            self.note_changes(&result.changes);
            return Ok(result);
        }
        self.wait_limited(since, until, timeout_ms, quiet)
    }

    /// A wait whose condition sees only the windows inside the limit. It looks
    /// again every 50 ms. `change` and `quiet` count only the changes the
    /// limit lets through; `quiet` counts from the start of the wait,
    /// or from where `quiet` says the wait before this one had got to.
    fn wait_limited(
        &self,
        since: u64,
        until: &WaitUntil,
        timeout_ms: u64,
        quiet: &QuietSoFar,
    ) -> Result<WaitResult> {
        until.check()?;
        let begun = Instant::now();
        let deadline = begun + Duration::from_millis(timeout_ms.min(MAX_WAIT_MS));
        let (mut quiet_since, mut last_seen) = match (until, quiet.get()) {
            (WaitUntil::Quiet { .. }, Some(before)) => before,
            (WaitUntil::Quiet { .. }, None) => (begun, self.inner.status().seq),
            _ => (begun, since),
        };
        loop {
            let allowed = self.allowed();
            let (changes, seq) = self.changes_raw(since);
            if changes
                .iter()
                .any(|c| c.seq > last_seen && self.keeps(&allowed, c))
            {
                quiet_since = Instant::now();
            }
            last_seen = last_seen.max(seq);
            quiet.set(Some((quiet_since, last_seen)));
            let met = match until {
                WaitUntil::AnyChange => changes.iter().any(|c| self.keeps(&allowed, c)),
                WaitUntil::Quiet { ms } => quiet_since.elapsed() >= Duration::from_millis(*ms),
                WaitUntil::Element { query, present } => {
                    let windows = self.waited_on(&allowed, &query.window);
                    let found = look_through(windows, |window| {
                        let one = Query {
                            window,
                            ..query.clone()
                        };
                        match self.search_within(&allowed, &one, 1) {
                            Ok(found) if !found.hits.is_empty() => Ok(true),
                            Ok(mut found) => match found.unread.pop() {
                                Some(unread) => Err(unread.why),
                                None => Ok(false),
                            },
                            // A window outside the limit counts as absent.
                            Err(e) if e.code == ErrorCode::OutOfScope => Ok(false),
                            Err(e) => Err(e),
                        }
                    });
                    let hidden = found == Some(false) && self.hung_in_front(&query.window);
                    found == Some(*present) && !hidden
                }
                WaitUntil::Text { contains, window } => {
                    let mut found = false;
                    for one in self.waited_on(&allowed, window) {
                        found = found || self.text_within(&allowed, contains, &one)?;
                    }
                    found
                }
                WaitUntil::Window {
                    title_contains,
                    present,
                } => {
                    let found = self.list()?.iter().any(|w| {
                        allowed.allows(&w.app) && crate::steps::title_has(&w.title, title_contains)
                    });
                    found == *present
                }
            };
            let now = Instant::now();
            if met || now >= deadline {
                return Ok(WaitResult {
                    met,
                    changes,
                    seq,
                    waited_ms: begun.elapsed().as_millis() as u64,
                });
            }
            std::thread::sleep((deadline - now).min(POLL));
        }
    }

    /// Could the window meant be one whose app hangs? Windows hides such a
    /// window and shows a ghost in its place, which has the focus and the
    /// title of it and may not count as a window of its app. Then nobody
    /// knows what is in the window meant.
    fn hung_in_front(&self, sel: &WindowSel) -> bool {
        match sel {
            WindowSel::Focused => self.inner.front().is_some_and(|id| self.inner.hangs(id)),
            WindowSel::Title(title) => self.list().is_ok_and(|list| {
                let titled = |w: &&WindowInfo| crate::steps::title_has(&w.title, title);
                list.iter().filter(titled).any(|w| self.inner.hangs(w.id))
            }),
            // These are looked for by the id they had.
            WindowSel::Id(_) | WindowSel::All => false,
        }
    }

    /// The windows inside the limit that were listed before and are not now,
    /// and whose app hangs: hidden behind a ghost.
    fn hidden_and_hung(&self, allowed: &Allowed, list: &[WindowInfo]) -> Vec<Unread> {
        let known: Vec<(u64, String)> = {
            let seen = locked(&self.seen);
            let inside = seen.named.iter().filter(|(_, app)| allowed.allows(app));
            inside.map(|(id, app)| (*id, app.clone())).collect()
        };
        known
            .into_iter()
            .filter(|(id, _)| list.iter().all(|w| w.id != *id) && self.inner.hangs(*id))
            .map(|(id, app)| {
                let window = WindowInfo {
                    id,
                    title: String::new(),
                    app,
                    pid: 0,
                    rect: Default::default(),
                    focused: false,
                    minimized: false,
                    accessible: true,
                };
                Unread::new(&window, Error::timeout(HUNG))
            })
            .collect()
    }

    /// What a wait for a control or a text looks at: the selector itself,
    /// and for the focused window also the windows that own it. The focus can
    /// be in a window that is not in the window list, such as a bubble, so
    /// with no listed one the engine names the window in front. Any of these
    /// that the limit does not show is passed over, neither read nor named.
    fn waited_on(&self, allowed: &Allowed, sel: &WindowSel) -> Vec<WindowSel> {
        if *sel != WindowSel::Focused {
            return vec![sel.clone()];
        }
        let shown = |id: u64| self.pick(allowed, &WindowSel::Id(id)).is_ok();
        let focused = self.pick(allowed, sel).ok().map(|w| w.id);
        let Some(start) = focused.or_else(|| self.inner.front()) else {
            return vec![sel.clone()];
        };
        let owners = listed_owners(start, |id| self.inner.owner_of(id), shown);
        let windows: Vec<WindowSel> = Some(start)
            .filter(|id| shown(*id))
            .into_iter()
            .chain(owners)
            .map(WindowSel::Id)
            .collect();
        if windows.is_empty() {
            return vec![sel.clone()];
        }
        windows
    }

    /// The window that owns this one, when both are inside the limit.
    fn owner_within(&self, allowed: &Allowed, window: u64) -> Option<u64> {
        let owner = self.inner.owner_of(window)?;
        [window, owner]
            .into_iter()
            .all(|id| self.pick(allowed, &WindowSel::Id(id)).is_ok())
            .then_some(owner)
    }

    /// Does an element of a window inside the limit hold this text in its
    /// name or value?
    fn text_within(&self, allowed: &Allowed, contains: &str, sel: &WindowSel) -> Result<bool> {
        let windows: Vec<WindowInfo> = match sel {
            WindowSel::All => self
                .list()?
                .into_iter()
                .filter(|w| allowed.allows(&w.app))
                .collect(),
            one => self.pick(allowed, one).into_iter().collect(),
        };
        let needle = contains.to_lowercase();
        let opts = SeeOptions {
            scope: Scope::All,
            max: crate::tools::SEE_MAX_CAP as usize,
            offscreen: true,
        };
        Ok(windows.iter().any(|w| {
            self.inner
                .see(&WindowSel::Id(w.id), &opts)
                .is_ok_and(|snap| {
                    snap.elements.iter().any(|e| {
                        e.name.to_lowercase().contains(&needle)
                            || (!e.password
                                && e.value
                                    .as_deref()
                                    .is_some_and(|v| v.to_lowercase().contains(&needle)))
                    })
                })
        }))
    }

    /// `find` within the limit: one window, or every window inside it, front
    /// to back.
    fn search_within(&self, allowed: &Allowed, query: &Query, max: usize) -> Result<Found> {
        let mut unread = Vec::new();
        let windows = match &query.window {
            WindowSel::All => {
                let list = self.list()?;
                unread = self.hidden_and_hung(allowed, &list);
                list.into_iter()
                    .filter(|w| allowed.allows(&w.app))
                    .collect()
            }
            one => vec![self.pick(allowed, one).map_err(|e| match one {
                // Hidden, not closed.
                WindowSel::Id(id) if e.says_gone() && self.inner.hangs(*id) => Error::timeout(HUNG),
                _ => e,
            })?],
        };
        let mut hits = Vec::new();
        for w in windows {
            if hits.len() >= max {
                break;
            }
            let one = Query {
                window: WindowSel::Id(w.id),
                ..query.clone()
            };
            let found = match self.inner.search(&one, max - hits.len()) {
                Ok(found) => found,
                Err(e) if query.window != WindowSel::All => return Err(e),
                Err(e) => {
                    if !e.says_gone() {
                        unread.push(Unread::new(&w, e));
                    }
                    continue;
                }
            };
            unread.extend(found.unread.into_iter().filter(|u| u.window.id == w.id));
            for hit in found.hits {
                self.note_refs(hit.window.id, [&hit.element.r]);
                if hit.window.id == w.id && allowed.allows(&hit.window.app) {
                    hits.push(hit);
                }
            }
        }
        hits.truncate(max);
        Ok(Found { hits, unread })
    }

    /// The refusal of a picture that is not of one window inside the limit.
    fn no_pixels(&self, allowed: &Allowed) -> Error {
        Error::new(
            ErrorCode::OutOfScope,
            format!(
                "{} (while a limit is set, look shows one window inside it, an element of one, or a region wholly inside one; never the screen)",
                allowed.refusal()
            ),
        )
    }

    /// A backend that cannot capture one window alone gives no picture
    /// under a limit; any other error is passed on.
    fn unless_unsupported(&self, allowed: &Allowed, e: Error) -> Error {
        if e.code != ErrorCode::Unsupported {
            return e;
        }
        Error::new(
            ErrorCode::OutOfScope,
            format!(
                "{} (look and colours under a limit are not available on this system: it cannot capture one window alone)",
                allowed.refusal()
            ),
        )
    }

    /// The one window inside the limit a picture is taken of, and the target
    /// as the engine gets it: a selector becomes that window's id. A region
    /// must lie wholly inside exactly one window inside the limit.
    fn picture_of(&self, allowed: &Allowed, target: &LookTarget) -> Result<(u64, LookTarget)> {
        match target {
            LookTarget::Screen | LookTarget::Window(WindowSel::All) => Err(self.no_pixels(allowed)),
            LookTarget::Display(_) => Err(self.no_pixels(allowed)),
            LookTarget::Window(sel) => {
                let w = self.pick(allowed, sel)?;
                Ok((w.id, LookTarget::Window(WindowSel::Id(w.id))))
            }
            LookTarget::Element(r) => self.window_of(allowed, r).map(|w| (w, target.clone())),
            LookTarget::Region(rect) if rect.is_empty() => {
                Err(Error::invalid("the region is empty"))
            }
            LookTarget::Region(rect) => {
                let holding: Vec<u64> = self
                    .list()?
                    .into_iter()
                    .filter(|w| allowed.allows(&w.app) && !w.minimized && holds(&w.rect, rect))
                    .map(|w| w.id)
                    .collect();
                match holding[..] {
                    [one] => Ok((one, target.clone())),
                    _ => Err(self.no_pixels(allowed)),
                }
            }
        }
    }
}

/// The elements around the one at this place, from the inside out. The elements
/// are in the order of the tree, so those around one come before it and are
/// less deep.
fn around(elements: &[Element], at: usize) -> impl Iterator<Item = usize> + '_ {
    let mut depth = elements[at].depth;
    (0..at).rev().filter(move |i| {
        let around = elements[*i].depth < depth;
        if around {
            depth = elements[*i].depth;
        }
        around
    })
}

/// The elements inside the one at this place that are in the middle of it. One
/// that is out of sight is scrolled into view before it is clicked, and those
/// inside it come with it.
fn in_the_middle(elements: &[Element], at: usize) -> impl Iterator<Item = usize> + '_ {
    let outer = &elements[at];
    let (x, y) = outer.rect.center();
    (at + 1..elements.len())
        .take_while(move |i| elements[*i].depth > outer.depth)
        .filter(move |i| outer.offscreen || !elements[*i].offscreen)
        .filter(move |i| elements[*i].rect.contains(x, y))
}

/// The control that a press on this element presses. A text or a picture inside
/// a button passes the press on to it.
fn pressed_at(elements: &[Element], at: usize) -> Option<&Element> {
    std::iter::once(at)
        .chain(around(elements, at))
        .map(|i| &elements[i])
        .find(|e| can_be_pressed(&e.role))
}

/// Every control that one of these elements is, or is in.
fn controls_of(elements: &[Element], hit: &[usize]) -> BTreeSet<usize> {
    hit.iter()
        .flat_map(|at| std::iter::once(*at).chain(around(elements, *at)))
        .filter(|at| can_be_pressed(&elements[*at].role))
        .collect()
}

/// Those of these controls that a click there could press. One around another
/// of them is left out, as the inner one gets the click. Of two that lie over
/// each other nothing says which is on top, so both count.
fn innermost<'a>(elements: &'a [Element], controls: &BTreeSet<usize>) -> Vec<&'a Element> {
    let outer: BTreeSet<usize> = controls
        .iter()
        .flat_map(|at| around(elements, *at))
        .collect();
    controls
        .difference(&outer)
        .map(|at| &elements[*at])
        .collect()
}

/// The elements that have the keyboard: most often one, in some apps also those
/// around it.
fn with_keyboard(elements: &[Element]) -> impl Iterator<Item = &Element> {
    elements.iter().filter(|e| e.focused)
}

/// The risky control of this window that Enter or Space presses now.
fn by_keyboard(snap: &Snapshot) -> Result<Option<Pressing>> {
    // Nothing inside one of these can have the keyboard besides it. Around
    // others the one that has it can be in the part that was not read.
    let is_it = |e: &Element| {
        can_be_pressed(&e.role)
            || [
                "edit",
                "combobox",
                "checkbox",
                "radiobutton",
                "slider",
                "spinner",
            ]
            .contains(&e.role.as_str())
    };
    let cut = snap.truncated && !with_keyboard(&snap.elements).any(is_it);
    let risky = Pressing::first(&snap.window, with_keyboard(&snap.elements));
    unless_cut(risky, cut)
}

/// What was found in a window, unless that is nothing and the window was read
/// only in part: engines stop a read at a number of elements. A risky control
/// can be in the rest.
fn unless_cut(risky: Option<Pressing>, cut: bool) -> Result<Option<Pressing>> {
    if risky.is_none() && cut {
        return Err(Error::refused(CUT));
    }
    Ok(risky)
}

/// Can a Tab get to this control? Some apps tell of the items of their closed
/// menus too, and it gets to none of those.
fn tab_reaches(e: &Element) -> bool {
    e.role != "menuitem" || !(e.offscreen || e.rect.is_empty())
}

/// The error for a press on something that could not be read.
fn unread(e: &Error) -> Error {
    Error::new(
        e.code,
        format!(
            "not pressed: what it would press could not be read ({}), and the person at the PC wants to be asked before a risky press",
            e.message
        ),
    )
}

/// The bounds of a step while the person wants to be asked before a risky
/// press: the app limit, and the Yes. The engine asks right before it acts,
/// and the step is looked at once more then: while the engine waited, another
/// control can have got the keyboard or have come to the place.
struct Pass<'a> {
    limited: &'a Limited,
    step: &'a Step,
    /// What the person said Yes to.
    agreed: Option<&'a Pressing>,
    /// Set once the engine has come to something that is not to be pressed:
    /// before a Yes what needs it. After a Yes that is anything but what it
    /// was for, also something harmless or nothing, and only that there is
    /// something here counts.
    asks: Mutex<Option<Pressing>>,
    /// Is this a drag whose last look was made?
    dragging: AtomicBool,
}

impl Pass<'_> {
    /// May the step press this, as things are now?
    fn judge(&self, now: Option<Pressing>) -> Result<()> {
        if now.as_ref() == self.agreed {
            return Ok(());
        }
        *locked(&self.asks) = now.or_else(|| self.agreed.cloned());
        Err(Error::refused(ASKS_FIRST))
    }

    /// The app limit, and when `looks` the step itself. That can take a while,
    /// so the limit is asked again after it.
    fn last_look(&self, looks: bool, limit: impl Fn() -> Result<()>) -> Result<()> {
        limit()?;
        if !looks {
            return Ok(());
        }
        self.judge(self.limited.pressed_by(self.step)?)?;
        limit()
    }
}

impl Bounds for Pass<'_> {
    /// A drag asks about its whole way first. It asks about its beginning alone
    /// when the pointer is there, right before the button goes down, and after
    /// that about each place it moves to.
    fn points(&self, points: &[(i32, i32)]) -> Result<()> {
        let looks = match self.step {
            Step::Click { .. } => true,
            Step::Drag { .. } => points.len() == 1 && !self.dragging.swap(true, Ordering::SeqCst),
            _ => false,
        };
        self.last_look(looks, || self.limited.points(points))
    }

    fn keyboard(&self) -> Result<()> {
        let looks = matches!(
            self.step,
            Step::Key { .. } | Step::Hold { .. } | Step::Type { .. }
        );
        self.last_look(looks, || self.limited.keyboard())
    }

    /// The press is out by now, and a look would keep the keys down longer.
    fn keys_held(&self) -> Result<()> {
        self.limited.keys_held()
    }

    /// What counts is the step that the engine asks about. On Linux without a
    /// mouse a click is done with the control's own action, and it asks about
    /// that one. When it asks about a click itself, as on Windows while it is
    /// in doubt about the place, nothing is looked at: it can go on after a no,
    /// and it asks [`Bounds::points`] before the click goes out.
    fn step(&self, step: &Step) -> Result<()> {
        let looks = matches!(
            step,
            Step::Invoke { .. } | Step::Toggle { .. } | Step::Select { .. } | Step::Expand { .. }
        );
        self.last_look(looks, || self.limited.step(step))
    }

    fn program(&self, app: &str) -> Result<()> {
        self.limited.program(app)
    }

    fn window(&self, id: u64) -> Result<()> {
        self.limited.window(id)
    }

    fn item(&self, window: u64, item: &Element) -> Result<()> {
        let list = self.limited.list()?;
        let Some(window) = list.iter().find(|w| w.id == window) else {
            return Err(Error::not_found("the window closed"));
        };
        // Whatever the engine calls it, in a menu a press is on an item.
        self.judge(Pressing::of(window, None, "menuitem", &item.name))
    }
}

/// The bounds of a step, and at each question that comes before its keys or
/// while they are down also whether its chord is one for the app in front: a
/// limit can have been set since the step was checked.
struct ChordToo<'a> {
    limited: &'a Limited,
    step: &'a Step,
    bounds: &'a dyn Bounds,
}

impl ChordToo<'_> {
    fn chord(&self) -> Result<()> {
        self.limited
            .chord_reaches_the_app(&self.limited.allowed(), self.step)
    }
}

impl Bounds for ChordToo<'_> {
    fn points(&self, points: &[(i32, i32)]) -> Result<()> {
        self.bounds.points(points)?;
        self.chord()
    }

    fn keyboard(&self) -> Result<()> {
        self.bounds.keyboard()?;
        self.chord()
    }

    fn keys_held(&self) -> Result<()> {
        self.bounds.keys_held()?;
        self.chord()
    }

    fn step(&self, step: &Step) -> Result<()> {
        self.bounds.step(step)?;
        self.chord()
    }

    fn program(&self, app: &str) -> Result<()> {
        self.bounds.program(app)
    }

    fn window(&self, id: u64) -> Result<()> {
        self.bounds.window(id)
    }

    fn item(&self, window: u64, item: &Element) -> Result<()> {
        self.bounds.item(window, item)
    }
}

/// Does `outer` hold all of `inner`?
fn holds(outer: &deskhawk_core::Rect, inner: &deskhawk_core::Rect) -> bool {
    let end = |at: i32, len: i32| at as i64 + len as i64;
    inner.x >= outer.x
        && inner.y >= outer.y
        && end(inner.x, inner.w) <= end(outer.x, outer.w)
        && end(inner.y, inner.h) <= end(outer.y, outer.h)
}

/// Does a window inside the limit have the keyboard?
fn focus_allowed(allowed: &Allowed, list: &[WindowInfo]) -> bool {
    list.iter().any(|w| w.focused && allowed.allows(&w.app))
}

/// The one of a window and the top of its owner chain that is in the list,
/// the window first: a popup that is not listed counts as its owner.
#[cfg(any(all(windows, feature = "engine"), test))]
fn listed(list: &[WindowInfo], (root, owner): (u64, u64)) -> Option<&WindowInfo> {
    [root, owner]
        .into_iter()
        .filter(|id| *id != 0)
        .find_map(|id| list.iter().find(|w| w.id == id))
}

/// The limit as it is at each question, against the windows as they are.
impl Bounds for Limited {
    fn points(&self, points: &[(i32, i32)]) -> Result<()> {
        self.still_inside(|allowed, list| {
            points
                .iter()
                .all(|point| self.point_allowed(allowed, list, *point))
        })
    }

    /// The limit can have been narrowed since the step was checked.
    fn step(&self, step: &Step) -> Result<()> {
        let allowed = self.allowed();
        if !allowed.is_limited() {
            return Ok(());
        }
        self.check_step(&allowed, step).map(|_| ())
    }

    fn window(&self, id: u64) -> Result<()> {
        let allowed = self.allowed();
        if !allowed.is_limited() {
            return Ok(());
        }
        let window = self.pick(&allowed, &WindowSel::Id(id))?;
        // To list the windows can take a while, and the limit can change in
        // that time.
        self.program(&window.app)
    }

    fn keyboard(&self) -> Result<()> {
        // As for a point. A step into a control has made sure by then that
        // its window is in front, or one that belongs to it.
        #[cfg(all(windows, feature = "engine"))]
        if self.system_points {
            return self.still_inside(|allowed, list| {
                listed(list, deskhawk_win::limited_window_in_front())
                    .is_some_and(|w| allowed.allows(&w.app))
            });
        }
        // As for a point: what cannot be asked is not inside.
        #[cfg(all(windows, not(feature = "engine")))]
        if self.system_points {
            return self.still_inside(|_, _| false);
        }
        self.still_inside(focus_allowed)
    }

    fn program(&self, app: &str) -> Result<()> {
        let allowed = self.allowed();
        if allowed.allows(app) {
            Ok(())
        } else {
            Err(allowed.error())
        }
    }

    /// The app limit has no say in what a window's own menu holds. The person
    /// can have asked to be asked since the step began.
    fn item(&self, _window: u64, _item: &Element) -> Result<()> {
        if self.store.confirm.on() {
            return Err(Error::refused(
                "not pressed: the person at the PC wants to be asked before a risky press since a moment ago; send this step again",
            ));
        }
        Ok(())
    }
}

impl Desktop for Limited {
    fn status(&self) -> Status {
        self.inner.status()
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        let allowed = self.allowed();
        let list = self.list()?;
        Ok(list
            .into_iter()
            .filter(|w| allowed.allows(&w.app))
            .collect())
    }

    fn owner_of(&self, window: u64) -> Option<u64> {
        let allowed = self.allowed();
        if !allowed.is_limited() {
            return self.inner.owner_of(window);
        }
        self.owner_within(&allowed, window)
    }

    fn front(&self) -> Option<u64> {
        let allowed = self.allowed();
        let front = self.inner.front()?;
        let told = !allowed.is_limited() || self.pick(&allowed, &WindowSel::Id(front)).is_ok();
        told.then_some(front)
    }

    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<u64>> {
        let there = self.inner.window_at_point(x, y)?;
        let allowed = self.allowed();
        if !allowed.is_limited() {
            return Ok(there);
        }
        let inside = self.windows()?;
        Ok(there.filter(|id| inside.iter().any(|w| w.id == *id)))
    }

    /// Where the monitors are says nothing about any window, so a limit
    /// leaves nothing out.
    fn displays(&self) -> Result<Vec<Display>> {
        self.inner.displays()
    }

    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let allowed = self.allowed();
        let snap = if allowed.is_limited() {
            let w = self.pick(&allowed, window)?;
            let snap = self.inner.see(&WindowSel::Id(w.id), opts)?;
            if snap.window.id != w.id || !allowed.allows(&snap.window.app) {
                return Err(allowed.error());
            }
            snap
        } else {
            self.inner.see(window, opts)?
        };
        locked(&self.seen).note_app(snap.window.id, &snap.window.app);
        self.note_refs(snap.window.id, snap.elements.iter().map(|e| &e.r));
        Ok(snap)
    }

    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        self.search(query, max).map(|found| found.hits)
    }

    fn search(&self, query: &Query, max: usize) -> Result<Found> {
        let allowed = self.allowed();
        if allowed.is_limited() {
            return self.search_within(&allowed, query, max);
        }
        let found = self.inner.search(query, max)?;
        for hit in &found.hits {
            self.note_refs(hit.window.id, [&hit.element.r]);
        }
        Ok(found)
    }

    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        let mut results = self.act_raw(steps, stop_on_error);
        let allowed = self.allowed();
        for r in &mut results {
            r.changes = self.keep(&allowed, std::mem::take(&mut r.changes));
        }
        results
    }

    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        let (changes, seq) = self.changes_raw(since);
        (self.keep(&self.allowed(), changes), seq)
    }

    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        let mut result = self.wait_raw(since, until, timeout_ms, &QuietSoFar::default())?;
        result.changes = self.keep(&self.allowed(), result.changes);
        Ok(result)
    }

    /// Under a limit, from a capture of the one window inside it that the
    /// target names, which holds nothing of the windows over it.
    fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        let allowed = self.allowed();
        if !allowed.is_limited() {
            return self.inner.look(target, max_px);
        }
        let (window, part) = self.picture_of(&allowed, target)?;
        self.inner
            .look_window_only(window, &part, max_px)
            .map_err(|e| self.unless_unsupported(&allowed, e))
    }

    /// Under a limit, for the refs of the one window inside it only, read
    /// from a capture of that window alone.
    fn colors(&self, window: &WindowSel, refs: &[String]) -> Result<Vec<ElementColors>> {
        let allowed = self.allowed();
        if !allowed.is_limited() {
            return self.inner.colors(window, refs);
        }
        let w = self.pick(&allowed, window)?;
        let refs: Vec<String> = {
            let seen = locked(&self.seen);
            refs.iter()
                .filter(|r| seen.refs.get(*r) == Some(&w.id))
                .cloned()
                .collect()
        };
        self.inner
            .colors_window_only(w.id, &refs)
            .map_err(|e| self.unless_unsupported(&allowed, e))
    }

    fn look_marked(&self, target: &LookTarget, max_px: u32) -> Result<MarkedLook> {
        let allowed = self.allowed();
        if !allowed.is_limited() {
            return self.inner.look_marked(target, max_px);
        }
        let (window, part) = self.picture_of(&allowed, target)?;
        let marked = self
            .inner
            .look_marked_window_only(window, &part, max_px)
            .map_err(|e| self.unless_unsupported(&allowed, e))?;
        self.note_refs(window, marked.marks.iter().map(|m| &m.r));
        Ok(marked)
    }

    /// The installed programs inside the limit. Listing them takes a while,
    /// so the limit is the one that holds afterwards.
    fn programs(&self) -> Result<Vec<Program>> {
        let mut programs = self.inner.programs()?;
        let allowed = self.allowed();
        programs.retain(|p| allowed.allows(&p.app));
        Ok(programs)
    }

    fn stop(&self, reason: &str) {
        self.inner.stop(reason)
    }

    fn stop_key_presses(&self) -> u64 {
        self.inner.stop_key_presses()
    }

    fn end_input(&self, most: Duration) {
        self.inner.end_input(most)
    }

    fn keeps_clipboard(&self) -> bool {
        self.inner.keeps_clipboard()
    }
}

/// Said after a step that pressed keys under a limit, when the keyboard is not
/// in a window inside it any more.
const KEYBOARD_LEFT: &str = "the keyboard is not in a window inside the app limit now; steps that send keys to the window in front are refused until it is";

/// The result of a step that was refused before the engine saw it.
fn not_run(index: usize, step: &Step, code: ErrorCode, detail: String) -> StepResult {
    StepResult {
        index,
        step: echo(step),
        effect: Effect::Refused,
        route: "none".into(),
        detail,
        error: Some(code),
        changes: Vec::new(),
        ms: 0.0,
        window: None,
    }
}

/// The result of a step that something spoke against before it ran.
fn not_started(step: &Step, e: Error) -> StepResult {
    let effect = match e.code {
        ErrorCode::NotFound | ErrorCode::StaleRef => Effect::Failed,
        _ => Effect::Refused,
    };
    StepResult {
        effect,
        ..not_run(0, step, e.code, e.message)
    }
}

/// The refs that the engine's text for a menu step names. Each stands before
/// the name of its item in quotes. A name is the program's own, and has no
/// quote in it there.
fn named_refs(text: &str) -> Vec<String> {
    let before = text.rsplit_once('"').map_or("", |(before, _)| before);
    let around_names = before.split('"').step_by(2);
    let last_words = around_names.filter_map(|part| part.split_whitespace().last());
    let refs = last_words.filter(|word| crate::steps::is_ref(word));
    refs.map(str::to_string).collect()
}

/// How a step names its window, as an echo shows it.
fn window_text(window: &WindowSel) -> String {
    match window {
        WindowSel::Focused => "focused".to_string(),
        WindowSel::Id(id) => hex_id(*id),
        WindowSel::Title(t) => quote(t),
        WindowSel::All => "*".to_string(),
    }
}

/// A short echo of a step for the reply, for a step the engine did not see.
/// Text to type or set appears as its length only, but every key is named.
pub(crate) fn echo(step: &Step) -> String {
    let clip = |s: &str| plain(s, 60);
    let at = |t: &Target| match t {
        Target::Ref(r) => clip(r),
        Target::Point { x, y } => format!("{x},{y}"),
    };
    let hidden = |text: &str| format!("<{} chars>", text.chars().count());
    match step {
        Step::Click {
            target,
            button,
            count,
            with,
        } => {
            let mut s = format!("click {}", at(target));
            match button {
                MouseButton::Left => {}
                MouseButton::Right => s.push_str(" right"),
                MouseButton::Middle => s.push_str(" middle"),
            }
            if *count != 1 {
                s.push_str(&format!(" x{count}"));
            }
            if !with.is_empty() {
                s.push_str(&format!(" with {}", clip(with)));
            }
            s
        }
        Step::Hover { target } => format!("hover {}", at(target)),
        Step::Drag {
            from,
            to,
            via,
            button,
        } => drag_echo(&at(from), &at(to), via, *button),
        Step::Hold { chord, ms } => format!("hold {} {ms}ms", clip(chord)),
        Step::Invoke { target } => format!("invoke {}", clip(target)),
        Step::Set { target, text } => format!("set {} {}", clip(target), hidden(text)),
        Step::Type { text, into } => match into {
            Some(r) => format!("type {} into {}", hidden(text), clip(r)),
            None => format!("type {}", hidden(text)),
        },
        Step::Key { chord } => format!("key {}", clip(chord)),
        Step::Scroll { target, dx, dy } => {
            let mut s = format!("scroll {} dy={dy}", at(target));
            if *dx != 0 {
                s.push_str(&format!(" dx={dx}"));
            }
            s
        }
        Step::Toggle { target, to } => match to {
            Some(true) => format!("toggle {} to on", clip(target)),
            Some(false) => format!("toggle {} to off", clip(target)),
            None => format!("toggle {}", clip(target)),
        },
        Step::Select { target } => format!("select {}", clip(target)),
        Step::Expand { target, open } => format!(
            "{} {}",
            if *open { "expand" } else { "collapse" },
            clip(target)
        ),
        Step::Focus { window } => match window {
            WindowSel::Focused => "focus focused".to_string(),
            WindowSel::Id(id) => format!("focus {}", hex_id(*id)),
            WindowSel::Title(t) => format!("focus {}", quote(t)),
            WindowSel::All => "focus *".to_string(),
        },
        Step::Arrange { window, to } => to.echo(&window_text(window)),
        Step::Menu { window, path } => {
            menu::echo(&window_text(window), path, |name| quote(&clip(name)))
        }
        Step::Open { target } => format!("open {}", clip(target)),
        Step::Wait { ms } => format!("wait {ms}ms"),
        Step::WaitFor { timeout_ms, .. } => format!("wait_for (up to {timeout_ms} ms)"),
        Step::Paste { text, into } => match into {
            Some(r) => format!("paste {} into {}", hidden(text), clip(r)),
            None => format!("paste {}", hidden(text)),
        },
    }
}

#[cfg(test)]
#[path = "limit_tests.rs"]
pub(crate) mod tests;
