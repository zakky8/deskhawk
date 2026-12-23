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
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError,
};
use std::time::{Duration, Instant, SystemTime};

use deskhawk_core::menu;
use deskhawk_core::place::{fits_in_call, Display};
use deskhawk_core::{
    drag_echo, listed_owners, program_named, Bounds, Change, ChangeKind, Desktop, Effect,
    ElementColors, Error, ErrorCode, FindHit, Look, LookTarget, MarkedLook, MouseButton, Program,
    Query, Result, RunState, Scope, SeeOptions, Snapshot, Status, Step, StepResult, Target,
    WaitResult, WaitUntil, WindowInfo, WindowSel, MAX_STEPS, MAX_WAIT_MS,
};
use serde_json::{json, Map, Value};

use crate::audit::{Audit, Utc};
use crate::format::{hex_id, plain, quote};

/// The file in the state folder that holds the limit.
pub const LIMIT_FILE: &str = "limit";
/// The title of the box that asks the person about a wider limit.
pub const QUESTION_TITLE: &str = "DeskHawk: let agents use more apps?";
/// The record on disk is read again when it is older than this.
const RELOAD: Duration = Duration::from_millis(250);
/// How often a wait under a limit looks again.
const POLL: Duration = Duration::from_millis(50);
/// Longest app name taken, in characters.
const MAX_APP_CHARS: usize = 64;
/// Refs remembered before those of closed windows are dropped.
const MAX_REFS: usize = 200_000;
/// Why no step runs while a question box is open, this one or another.
const QUESTION_OPEN: &str =
    "a question of DeskHawk's is open at the PC; no step runs until the person answers it";
/// The programs whose windows ask the person a question: about a resume, a
/// wider limit or the clipboard. None of them can be in a limit, so no step
/// under one can answer a box. Without a limit only the gate keeps steps away
/// from it, and each host has its own: another one does not know of the box.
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

/// The apps as one line: `calculatorapp, notepad`.
fn names<'a>(apps: impl IntoIterator<Item = &'a String>) -> String {
    apps.into_iter()
        .map(|a| plain(a, 40))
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
        format!(
            "outside the app limit: {what}; only the person at the PC can change the limit, with `deskhawk limit`"
        )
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
/// `calculatorapp`). A name with a folder in it is refused, and so are the
/// programs that show the person's questions.
pub fn app_name(text: &str) -> std::result::Result<String, String> {
    let name = as_kept(text);
    if name.is_empty() {
        return Err("an app name must not be empty".into());
    }
    let bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    if name.chars().count() > MAX_APP_CHARS || name.chars().any(bad) {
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

/// The limit on record in one folder. No file is no limit; a file that
/// cannot be read or understood allows nothing.
pub fn read_limit(dir: &Path) -> Allowed {
    let path = dir.join(LIMIT_FILE);
    let text = match fs::read_to_string(&path) {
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
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    fs::create_dir_all(dir)?;
    let line = json!({ "t": Utc::from(now).iso(), "apps": apps });
    let fresh = dir.join(format!("{LIMIT_FILE}.new"));
    fs::write(&fresh, format!("{line}\n"))?;
    fs::rename(&fresh, &path)
}

/// The limit of one engine host: its own state folder and, for a host with
/// a real engine, the default one. The records are read again at most four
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
    current: Mutex<Current>,
    /// Where a record written back is logged.
    audit: OnceLock<Arc<Mutex<Audit>>>,
    /// Shared by every step while it runs and held alone while a question box
    /// is open, so no step's input can land on the box.
    gate: RwLock<()>,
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
        let mut store = Self {
            own,
            default,
            current: Mutex::new(Current {
                allowed: Allowed::Every,
                at: Instant::now(),
                held: Allowed::Every,
                restored: None,
            }),
            audit: OnceLock::new(),
            gate: RwLock::new(()),
        };
        let found = store.read();
        let current = store.current.get_mut().unwrap_or_else(|p| p.into_inner());
        current.held = found.clone();
        current.allowed = found;
        store
    }

    /// Log every record written back to this audit log.
    pub fn log_to(&self, audit: Arc<Mutex<Audit>>) {
        let _ = self.audit.set(audit);
    }

    fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        self.own.iter().chain(self.default.iter())
    }

    /// What the records of every folder allow together.
    fn read(&self) -> Allowed {
        self.folders()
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
    /// allow, write the held limit back to each record that allows more, and
    /// return what is allowed now and the line to log, if any.
    fn follow(&self, current: &mut Current) -> (Allowed, Option<Value>) {
        let found: Vec<(&PathBuf, Allowed)> =
            self.folders().map(|dir| (dir, read_limit(dir))).collect();
        let all = found
            .iter()
            .map(|(_, a)| a.clone())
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

    /// Taken for as long as the question box is open. It waits for the steps
    /// that are running to end, and no step starts until it is dropped.
    pub fn asking(&self) -> RwLockWriteGuard<'_, ()> {
        self.gate
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The same, but not for longer than `wait`: `None` when steps are still
    /// running then.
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
    /// back. Both folders are tried; the first error is returned. This is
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

/// The text of the box that asks about a wider limit. The app names come
/// from the engine's window list and are shown as plain words.
pub fn widen_question(current: &Allowed, added: &[String]) -> String {
    let now = match current {
        Allowed::Every => "every app".to_string(),
        Allowed::Apps(set) if !set.is_empty() => names(set),
        Allowed::Apps(_) => "no app".to_string(),
        Allowed::Unreadable(_) => "no app (the limit file cannot be read)".to_string(),
    };
    let would = if added.is_empty() {
        "every app: the limit would be removed".to_string()
    } else {
        format!("{} as well", names(added))
    };
    format!(
        "A deskhawk limit command asks to let AI agents see and use more apps through DeskHawk.\n\n\
         Allowed now: {now}\nWould be allowed: {would}\n\n\
         Choose Yes only if you are the person at this PC and you want that."
    )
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

/// An address or a full path is no display name, so the installed programs
/// are not listed for it.
fn may_be_a_name(target: &str) -> bool {
    let t = target.trim().trim_start_matches('"');
    let drive = t.get(1..).is_some_and(|rest| {
        t.starts_with(|c: char| c.is_ascii_alphabetic())
            && (rest.starts_with(":\\") || rest.starts_with(":/"))
    });
    !(drive || t.starts_with(['/', '\\']) || t.contains("://"))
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

fn note(audit: Option<&Mutex<Audit>>, fields: Value) {
    if let Some(audit) = audit {
        locked(audit).note(fields);
    }
}

/// Answer `deskhawk/limit`: show the limit (no fields), set it to the apps
/// of the windows `windows` picks now and the names in `apps`, or remove it
/// (`off`). A wider limit is set only when `ask` returns true, which in the
/// engine host means the person answered Yes in a native box. `desktop` is
/// the engine itself, not limited: a selector may pick any window.
pub fn answer(
    store: &LimitStore,
    desktop: &dyn Desktop,
    params: &Value,
    ask: &dyn Fn(&str, &str) -> bool,
    audit: Option<&Mutex<Audit>>,
) -> Value {
    let off = match params.get("off") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return refused("limit: \"off\" must be true or false"),
    };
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
        return refused("limit: --off takes no window and no --app");
    }

    let mut picked = Vec::new();
    let mut named = Vec::new();
    let wanted = if off {
        Wanted::Off
    } else {
        let list = if sels.is_empty() {
            Vec::new()
        } else {
            match desktop.windows() {
                Ok(list) => list,
                Err(e) => return refused(format!("limit: cannot list the windows: {}", e.message)),
            }
        };
        let mut apps = BTreeSet::new();
        for sel in &sels {
            let parsed = match crate::steps::window_sel(&json!(sel), "limit", false, "") {
                Ok(parsed) => parsed,
                Err(e) => return refused(format!("limit: {}: {}", quote(sel), e.problem)),
            };
            let Some(window) = list.iter().find(|w| crate::steps::picks(&parsed, w)) else {
                return refused(format!(
                    "limit: {} picks no window now; open the app first, or name it with --app NAME",
                    quote(sel)
                ));
            };
            if window.app.is_empty() {
                return refused(format!(
                    "limit: the window {} picks has no app name; name the app with --app NAME",
                    quote(sel)
                ));
            }
            match app_name(&window.app) {
                Ok(app) => apps.insert(app),
                Err(why) => return refused(format!("limit: {why}")),
            };
            picked.push(Picked {
                sel: sel.clone(),
                window: window.clone(),
            });
        }
        for given in &given {
            match app_name(given) {
                Ok(app) => {
                    apps.insert(app.clone());
                    named.push(app);
                }
                Err(why) => return refused(format!("limit: {why}")),
            }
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
        let yes = {
            let _no_step_runs = store.asking();
            ask(QUESTION_TITLE, &widen_question(&current, added))
        };
        note(
            audit,
            json!({
                "limit": "ask",
                "added": if added.is_empty() { json!("every app") } else { json!(added) },
                "was": current.json(),
                "answer": if yes { "yes" } else { "no" },
            }),
        );
        if !yes {
            let mut data = Map::new();
            data.insert("limit".into(), current.json());
            data.insert("changed".into(), json!(false));
            data.insert("asked".into(), json!(true));
            data.insert(
                "error".into(),
                json!({ "code": "refused", "message": "the person did not allow more apps" }),
            );
            return reply(
                format!(
                    "the limit is unchanged: the person did not allow more apps\n{}",
                    current.line()
                ),
                data,
                true,
            );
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
    if apps.is_none() {
        return reply(
            "no limit: every app can be seen and used again".into(),
            data,
            false,
        );
    }
    let mut text = now.line();
    for p in &picked {
        text.push_str(&format!(
            "\n  {}: window {} {} ({})",
            plain(&p.sel, 80),
            hex_id(p.window.id),
            quote(&p.window.title),
            plain(&p.window.app, 40)
        ));
    }
    for app in &named {
        text.push_str(&format!("\n  --app {}", plain(app, 40)));
    }
    if asked {
        text.push_str("\n  the person allowed this in the question box");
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

/// The engine as every door of the host sees it: within the limit.
///
/// With no limit, every call goes to the engine unchanged. With a limit,
/// windows of other apps are left out of every list and refused as targets
/// with `out_of_scope`, and the steps of an `act` are checked one at a time
/// as each is about to run. A step with real input is checked again right
/// before its input goes out, and a `drag` or a `hold`, which keeps something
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
}

impl Limited {
    pub fn new(inner: Arc<dyn Desktop>, store: Arc<LimitStore>, system_points: bool) -> Self {
        Self {
            inner,
            store,
            system_points,
            seen: Mutex::new(Seen::default()),
        }
    }

    pub fn allowed(&self) -> Allowed {
        self.store.allowed()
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
        #[cfg(windows)]
        if self.system_points {
            return listed(list, crate::pipe::window_at(x, y)).cloned();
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
        match step {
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
        }
    }

    fn stopped(&self) -> bool {
        self.inner.status().state == RunState::Stopped
    }

    /// `wait_for` under a limit, as the engine runs it.
    fn wait_for(&self, until: &WaitUntil, timeout_ms: u64) -> StepResult {
        let total = timeout_ms.min(MAX_WAIT_MS);
        let since = self.inner.status().seq;
        let mut result = StepResult {
            index: 0,
            step: echo(&Step::WaitFor {
                until: until.clone(),
                timeout_ms,
            }),
            effect: Effect::Confirmed,
            route: "wait".into(),
            detail: String::new(),
            error: None,
            changes: Vec::new(),
            ms: 0.0,
        };
        match self.wait_limited(since, until, total) {
            Ok(r) if r.met => {}
            Ok(_) => {
                result.effect = Effect::Failed;
                result.error = Some(ErrorCode::Timeout);
                result.detail = until.unmet("the condition was not met within", total);
            }
            Err(e) => {
                result.effect = if e.code == ErrorCode::Stopped {
                    Effect::Refused
                } else {
                    Effect::Failed
                };
                result.error = Some(e.code);
                result.detail = e.message;
            }
        }
        result.changes = self.inner.changes_since(since).0;
        result
    }

    /// Run steps, each checked within the limit just before it runs. The
    /// changes of every window stay in the results.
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
        // An `open` can need the list of installed programs (see `open`).
        let opens = steps.iter().any(|step| matches!(step, Step::Open { .. }));
        if !opens && !self.allowed().is_limited() {
            let Some(_running) = self.store.acting() else {
                return none_runs(ErrorCode::Refused, QUESTION_OPEN.into());
            };
            let results = self.inner.act(steps, stop_on_error);
            self.note_results(&results);
            return results;
        }
        // Never handed to the engine unchecked, whatever the engine would do
        // with it.
        if steps.len() > MAX_STEPS {
            return none_runs(
                ErrorCode::Invalid,
                format!("{} steps in one call; the most is {MAX_STEPS}", steps.len()),
            );
        }
        let mut out = Vec::with_capacity(steps.len());
        let mut failed = false;
        for (index, step) in steps.iter().enumerate() {
            let begun = Instant::now();
            let allowed = self.allowed();
            // A step that can send input holds the gate while it is checked
            // and run; a wait sends nothing and does not hold up the question.
            let waits = matches!(step, Step::Wait { .. } | Step::WaitFor { .. });
            let running = if waits { None } else { self.store.acting() };
            let mut result = if failed && stop_on_error {
                StepResult {
                    index,
                    step: echo(step),
                    effect: Effect::Skipped,
                    route: "none".into(),
                    detail: "an earlier step did not succeed".into(),
                    error: None,
                    changes: Vec::new(),
                    ms: 0.0,
                }
            } else if !waits && running.is_none() {
                not_run(index, step, ErrorCode::Refused, QUESTION_OPEN.into())
            } else if let (Step::Open { target }, false) = (step, self.stopped()) {
                self.open(&allowed, step, target)
            } else if let (Err(e), false) =
                (fits_in_call(steps, index, called.elapsed()), self.stopped())
            {
                // The engine gets one step at a time here and does not know
                // how long the call has run.
                not_run(index, step, e.code, e.message)
            } else if !allowed.is_limited() || self.stopped() {
                // A stop comes first: the engine refuses the step itself.
                self.run_one(step)
            } else {
                match self.check_step(&allowed, step) {
                    Ok(Step::WaitFor { until, timeout_ms }) => self.wait_for(&until, timeout_ms),
                    Ok(checked) if sends_input(&checked) => self.run_within(&checked),
                    // They wait like a step with real input.
                    Ok(checked @ (Step::Arrange { .. } | Step::Menu { .. })) => {
                        let result = self.run_within(&checked);
                        self.note_named(&checked, &result);
                        result
                    }
                    Ok(checked) => self.run_one(&checked),
                    Err(e) => StepResult {
                        index,
                        step: echo(step),
                        effect: match e.code {
                            ErrorCode::NotFound | ErrorCode::StaleRef => Effect::Failed,
                            _ => Effect::Refused,
                        },
                        route: "none".into(),
                        detail: e.message,
                        error: Some(e.code),
                        changes: Vec::new(),
                        ms: 0.0,
                    },
                }
            };
            result.index = index;
            if result.effect != Effect::Skipped {
                result.ms = begun.elapsed().as_secs_f64() * 1000.0;
            }
            if matches!(result.effect, Effect::Refused | Effect::Failed) {
                failed = true;
            }
            drop(running);
            self.note_changes(&result.changes);
            out.push(result);
        }
        out
    }

    /// `open`: what the engine opens, and, when that finds nothing to open,
    /// the installed program with this display name. Under a limit a program
    /// outside it counts as not installed: the refusal is the one for any
    /// other target outside, and nothing is learned about the program.
    fn open(&self, allowed: &Allowed, step: &Step, target: &str) -> StepResult {
        let mut result = if !allowed.is_limited() {
            self.run_one(step)
        } else {
            match self.check_step(allowed, step) {
                Ok(checked) => self.run_one(&checked),
                Err(e) => not_run(0, step, e.code, e.message),
            }
        };
        // Any other error is about something that is there, or about now. A
        // refusal can be about now too: another step has the turn, or the host
        // is ending. The name is looked up all the same then.
        let nothing_to_open = matches!(
            result.error,
            Some(
                ErrorCode::NotFound
                    | ErrorCode::Refused
                    | ErrorCode::Invalid
                    | ErrorCode::OutOfScope
            )
        );
        if !nothing_to_open || !may_be_a_name(target) {
            return result;
        }
        let programs = match self.programs() {
            Ok(programs) => programs,
            Err(e) => {
                if e.code != ErrorCode::Unsupported {
                    result.detail = format!("{}; {}", result.detail, e.message);
                }
                return result;
            }
        };
        match program_named(&programs, target) {
            Ok(program) => match self.inner.open_program(program, self) {
                Ok(opened) => opened,
                Err(e) => not_run(0, step, e.code, e.message),
            },
            // Several programs have this name.
            Err(e) if e.code == ErrorCode::Invalid => not_run(0, step, e.code, e.message),
            Err(e) => {
                // A refusal stays as it is: under a limit nothing tells
                // whether a program outside it is installed.
                if result.error == Some(ErrorCode::NotFound) {
                    result.detail = format!("{}; {}", result.detail, e.message);
                }
                result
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

    /// One step with real input. It can wait for seconds, for the person and
    /// for its turn, so the engine asks this limit again right before the
    /// input goes out, and until it ends when it keeps something down.
    fn run_within(&self, step: &Step) -> StepResult {
        match self.inner.act_within(step, self) {
            Ok(result) => {
                self.note_changes(&result.changes);
                result
            }
            Err(e) => not_run(0, step, e.code, e.message),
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

    /// A wait, with the changes of every window in its result.
    pub fn wait_raw(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        if !self.allowed().is_limited() {
            let result = self.inner.wait(since, until, timeout_ms)?;
            self.note_changes(&result.changes);
            return Ok(result);
        }
        self.wait_limited(since, until, timeout_ms)
    }

    /// A wait whose condition sees only the windows inside the limit. It looks
    /// again every 50 ms. `change` and `quiet` count only the changes the
    /// limit lets through; `quiet` counts from the start of the wait.
    fn wait_limited(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        let begun = Instant::now();
        let deadline = begun + Duration::from_millis(timeout_ms.min(MAX_WAIT_MS));
        let mut last_seen = match until {
            WaitUntil::Quiet { .. } => self.inner.status().seq,
            _ => since,
        };
        let mut quiet_since = begun;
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
            let met = match until {
                WaitUntil::AnyChange => changes.iter().any(|c| self.keeps(&allowed, c)),
                WaitUntil::Quiet { ms } => quiet_since.elapsed() >= Duration::from_millis(*ms),
                WaitUntil::Element { query, present } => {
                    let found = self
                        .waited_on(&allowed, &query.window)
                        .into_iter()
                        .any(|window| {
                            let one = Query {
                                window,
                                ..query.clone()
                            };
                            self.find_within(&allowed, &one, 1)
                                .is_ok_and(|hits| !hits.is_empty())
                        });
                    found == *present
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
    fn find_within(&self, allowed: &Allowed, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        let windows = match &query.window {
            WindowSel::All => self
                .list()?
                .into_iter()
                .filter(|w| allowed.allows(&w.app))
                .collect(),
            one => vec![self.pick(allowed, one)?],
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
            let found = match self.inner.find(&one, max - hits.len()) {
                Ok(found) => found,
                Err(e) if query.window != WindowSel::All => return Err(e),
                Err(_) => continue,
            };
            for hit in found {
                self.note_refs(hit.window.id, [&hit.element.r]);
                if hit.window.id == w.id && allowed.allows(&hit.window.app) {
                    hits.push(hit);
                }
            }
        }
        hits.truncate(max);
        Ok(hits)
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
#[cfg(any(windows, test))]
fn listed(list: &[WindowInfo], (root, owner): (u64, u64)) -> Option<&WindowInfo> {
    [root, owner]
        .into_iter()
        .filter(|id| *id != 0)
        .find_map(|id| list.iter().find(|w| w.id == id))
}

/// Does this step send real mouse or keyboard input?
fn sends_input(step: &Step) -> bool {
    matches!(
        step,
        Step::Click { .. }
            | Step::Hover { .. }
            | Step::Drag { .. }
            | Step::Scroll { .. }
            | Step::Type { .. }
            | Step::Key { .. }
            | Step::Hold { .. }
            | Step::Paste { .. }
    )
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
        #[cfg(windows)]
        if self.system_points {
            return self.still_inside(|allowed, list| {
                listed(list, crate::pipe::window_in_front()).is_some_and(|w| allowed.allows(&w.app))
            });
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
        let allowed = self.allowed();
        if allowed.is_limited() {
            return self.find_within(&allowed, query, max);
        }
        let hits = self.inner.find(query, max)?;
        for hit in &hits {
            self.note_refs(hit.window.id, [&hit.element.r]);
        }
        Ok(hits)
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
        let mut result = self.wait_raw(since, until, timeout_ms)?;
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

    fn end_input(&self, most: Duration) {
        self.inner.end_input(most)
    }

    fn keeps_clipboard(&self) -> bool {
        self.inner.keeps_clipboard()
    }
}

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

/// A short echo of a step that is safe to log, for a step the engine did not
/// see. Text to type or set appears as its length only.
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
mod tests;
