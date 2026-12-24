//! `deskhawk confirm`: ask the person before a risky press.
//!
//! When it is on, a step that would press a control whose name says that it
//! sends, deletes, pays or publishes (see [`deskhawk_core::risk`]) runs only
//! after the person at the PC said Yes to that one press in a question box.
//! [`crate::limit::Limited`] looks at each step before it runs and asks here.
//!
//! The setting is the file `confirm` in the state folder, beside the limit,
//! and a host reads it as it reads the limit: its own folder and, with a real
//! engine, the default one, at most four times a second. The stricter record
//! wins. Any file there means on, also one that cannot be read. A running
//! host holds what it once accepted: a record that is deleted is written back
//! and the event is logged. To turn it on needs nobody's approval; it goes
//! off only after the person's Yes in a box ([`answer`]).
//!
//! Like the limit, the file is a signal and not a lock: a program with the
//! same user's rights can change it. And a name is all there is to go by, so
//! this cannot catch everything. `docs/safety.md` says what it misses.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use deskhawk_core::risk::{can_be_pressed, risk_of, Risk, RiskKind};
use deskhawk_core::{Desktop, Element, Error, Result, Step, WindowInfo, MAX_WAIT_MS};
use deskhawk_scene::keys::{parse_chord, VK_RETURN, VK_SPACE};
use serde_json::{json, Map, Value};

use crate::audit::{Audit, Utc};
use crate::clipboard::{failed, Waits};
use crate::limit::{reply, LimitStore};
use crate::presence::quoted_to;
use crate::question::{not_stopped, person_is_free, Answer, NotAsked};
use crate::server::{Caller, Gone};

/// The file in the state folder that says that the person is asked.
pub const CONFIRM_FILE: &str = "confirm";
/// The title of the box about a press. All kinds share it, so a No to one
/// press holds back the question about every other for the usual pause.
pub const PRESS_TITLE: &str = "DeskHawk: let an agent press this?";
/// The title of the box about turning it off.
pub const OFF_TITLE: &str = "DeskHawk: stop asking before a risky press?";
/// What an engine is told when a step has come to a risky control or item that
/// nobody was asked about. The host asks the person then and runs the step
/// again after a Yes.
pub const ASKS_FIRST: &str = "the person at the PC is asked before this is pressed";
/// Why a text is not typed that moves on with a Tab and presses then. Which
/// control has the keyboard by that time cannot be looked at before.
pub const AFTER_A_TAB: &str = "a Tab in this text can move to a control that needs the person's Yes, and a space or a line break after it can press that; type what follows the Tab in a step of its own";
/// The line in `status` while it is on.
pub const LINE: &str =
    "asks first: a press that by its name sends, deletes, pays or publishes needs the person's Yes";
/// What the person is told on turning it on, besides [`LINE`].
pub const MISSES: &str =
    "not asked about: Enter or a typed line break in a text field that sends, as in a chat app; the rest: https://zakky8.github.io/deskhawk/safety.html#the-question-before-a-risky-press";
/// The record on disk is read again when it is older than this.
const RELOAD: Duration = Duration::from_millis(250);
/// A box about a press is open for this long at least, or nobody is asked. A
/// Yes needs a pause of a second first, some systems show two boxes one after
/// the other, and the person has to read what is asked.
const SHORTEST: Duration = Duration::from_secs(5);
/// Most characters of a name or a title in the question.
const NAME_CHARS: usize = 60;

/// Asks the person with a box that closes by itself after the time given.
pub type TimedAsk = Arc<dyn Fn(&str, &str, Duration) -> Answer + Send + Sync>;

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ------------------------------------------------------------------- the status

/// What `status` says besides what it always does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusExtra {
    /// Each without its line end.
    pub lines: Vec<String>,
    pub data: Map<String, Value>,
}

impl StatusExtra {
    /// Put the lines at the end and the fields beside the others. A field that
    /// is there already stays as it is.
    pub fn add_to(self, text: &mut String, data: &mut Map<String, Value>) {
        for line in self.lines {
            text.push_str(&line);
            text.push('\n');
        }
        for (name, value) in self.data {
            data.entry(name).or_insert(value);
        }
    }
}

/// The one place that `status` asks for extra lines and fields about how the
/// person is asked. `confirm` is that of the host, where there is one. There
/// are none today.
pub fn status_extra(_confirm: Option<&Confirm>) -> StatusExtra {
    StatusExtra::default()
}

// ----------------------------------------------------------------- the setting

/// Is it on in this folder? What cannot be looked at counts as on.
fn recorded(dir: &Path) -> bool {
    match fs::symlink_metadata(dir.join(CONFIRM_FILE)) {
        Ok(_) => true,
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// Record in one folder that it is on, or take the record away.
fn record(dir: &Path, on: bool, now: SystemTime) -> io::Result<()> {
    let path = dir.join(CONFIRM_FILE);
    if !on {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(dir)?;
    let line = json!({ "t": Utc::from(now).iso(), "confirm": "on" });
    let fresh = dir.join(format!("{CONFIRM_FILE}.new"));
    fs::write(&fresh, format!("{line}\n"))?;
    fs::rename(&fresh, &path)
}

/// Whether the person is asked, as one engine host knows it, and how.
pub struct Confirm {
    folders: Vec<PathBuf>,
    now: Mutex<Now>,
    /// How the person is asked about a press. Without a host nobody is.
    ask: OnceLock<(TimedAsk, Waits)>,
    /// Where the questions, and a record written back, are logged.
    audit: OnceLock<Arc<Mutex<Audit>>>,
}

struct Now {
    /// What this host accepted. Only [`Confirm::save`] turns it off.
    on: bool,
    /// When the records were last read.
    at: Instant,
    /// The records last written back, as found, so one change is logged once.
    restored: Option<Vec<bool>>,
}

impl Confirm {
    pub fn new(folders: Vec<PathBuf>) -> Self {
        let on = folders.iter().any(|dir| recorded(dir));
        Self {
            folders,
            now: Mutex::new(Now {
                on,
                at: Instant::now(),
                restored: None,
            }),
            ask: OnceLock::new(),
            audit: OnceLock::new(),
        }
    }

    pub fn log_to(&self, audit: Arc<Mutex<Audit>>) {
        let _ = self.audit.set(audit);
    }

    /// Ask the person about a press with this.
    pub fn ask_with(&self, ask: TimedAsk, waits: Waits) {
        let _ = self.ask.set((ask, waits));
    }

    /// Is it on now?
    pub fn on(&self) -> bool {
        {
            let now = locked(&self.now);
            if now.at.elapsed() < RELOAD {
                return now.on;
            }
        }
        self.reload()
    }

    /// Read the records again. One that is on turns this host on, and one
    /// that is off is written back while this host is on.
    pub fn reload(&self) -> bool {
        let (on, event) = {
            let mut now = locked(&self.now);
            self.follow(&mut now)
        };
        if let Some(event) = event {
            note(self.audit.get().map(|a| a.as_ref()), event);
        }
        on
    }

    fn follow(&self, now: &mut Now) -> (bool, Option<Value>) {
        let found: Vec<bool> = self.folders.iter().map(|dir| recorded(dir)).collect();
        now.on |= found.contains(&true);
        now.at = Instant::now();
        let mut event = None;
        if !now.on || !found.contains(&false) {
            now.restored = None;
        } else if now.restored.as_ref() != Some(&found) {
            let lacking = self.folders.iter().zip(&found).filter(|(_, on)| !**on);
            let mut written = true;
            for (dir, _) in lacking {
                written &= record(dir, true, SystemTime::now()).is_ok();
            }
            event = Some(json!({ "confirm": if written { "restored" } else { "kept" } }));
            now.restored = Some(found);
        }
        (now.on, event)
    }

    /// Turn it on or off in every folder, and read it back. This is the one
    /// way to turn it off: [`answer`] calls it after the person's Yes.
    fn save(&self, on: bool) -> std::result::Result<bool, String> {
        if self.folders.is_empty() {
            return Err(
                "there is no state folder to keep the setting in; set DESKHAWK_STATE_DIR".into(),
            );
        }
        let mut first_error = None;
        let (on, event) = {
            // Held across the writes, so no read in between finds half of it.
            let mut now = locked(&self.now);
            now.on = on;
            for dir in &self.folders {
                if let Err(e) = record(dir, on, SystemTime::now()) {
                    first_error.get_or_insert_with(|| {
                        format!("cannot change the setting in {}: {e}", dir.display())
                    });
                }
            }
            self.follow(&mut now)
        };
        if let Some(event) = event {
            note(self.audit.get().map(|a| a.as_ref()), event);
        }
        first_error.map_or(Ok(on), Err)
    }
}

/// Write a line, with the name of the caller. It holds the kind and a word of
/// our own lists, and nothing that an app wrote.
fn note(audit: Option<&Mutex<Audit>>, mut fields: Value) {
    if let Some(audit) = audit {
        fields["client"] = crate::audit::client_json(&crate::presence::client_now());
        locked(audit).note(fields);
    }
}

// ------------------------------------------------------------------ the caller

thread_local! {
    /// Asks whether the caller whose step runs on this thread has left.
    static LEFT: RefCell<Option<Gone>> = const { RefCell::new(None) };
}

/// Run `call` for a caller that can leave. For one that has left nobody is
/// asked, and its Yes presses nothing.
pub fn for_caller<T>(left: &Gone, call: impl FnOnce() -> T) -> T {
    /// Puts back what was there before, also when the call panics.
    struct Before(Option<Gone>);
    impl Drop for Before {
        fn drop(&mut self) {
            LEFT.set(self.0.take());
        }
    }
    let _before = Before(LEFT.replace(Some(left.clone())));
    call()
}

fn caller_left() -> bool {
    let left = LEFT.with_borrow(Clone::clone);
    left.is_some_and(|left| left())
}

// ------------------------------------------------------------------- the press

/// Could this step press a control? A paste and every key but Enter and Space
/// are not looked at. `expand` and `collapse` are: where a control has no
/// action of that name, some engines run the one it is pressed with.
pub fn presses(step: &Step) -> bool {
    match step {
        Step::Invoke { .. }
        | Step::Toggle { .. }
        | Step::Select { .. }
        | Step::Expand { .. }
        | Step::Menu { .. }
        | Step::Click { .. }
        | Step::Drag { .. } => true,
        Step::Key { chord } | Step::Hold { chord, .. } => key_presses(chord),
        Step::Type { text, .. } => text_presses(text),
        _ => false,
    }
}

/// Can this text, typed, press the control that has the keyboard? An engine
/// types a line break as Enter. A Tab moves on and presses nothing. The other
/// signs that are not seen are counted too, as some system could take one of
/// them for Enter; where they do no harm nothing is lost.
pub fn text_presses(text: &str) -> bool {
    text.contains(|c: char| c != '\t' && (c.is_whitespace() || c.is_control()))
}

/// Is this Enter or Space, alone or with modifiers? The control that has the
/// keyboard is pressed by them.
fn key_presses(chord: &str) -> bool {
    parse_chord(chord).is_ok_and(|keys| {
        keys.iter()
            .any(|key| [VK_RETURN, VK_SPACE].contains(&key.vk))
    })
}

/// A risky control as it was when it was looked at. After a Yes it must still
/// be the same in all of this, which is all that the question showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pressing {
    window: u64,
    /// `None` for an item of a menu: its ref is another one each time the
    /// menu opens.
    r: Option<String>,
    role: String,
    name: String,
    title: String,
    risk: Risk,
    /// The ref, role and name of every control that the step could press, this
    /// one too: nothing says which of those at one place is on top.
    all: Vec<(String, String, String)>,
}

impl Pressing {
    /// `None` when nothing says that a press on it is risky.
    pub fn of(window: &WindowInfo, r: Option<&str>, role: &str, name: &str) -> Option<Self> {
        let risk = risk_of(role, name, &window.title)?;
        Some(Self {
            window: window.id,
            r: r.map(str::to_string),
            role: role.to_string(),
            name: name.to_string(),
            title: window.title.clone(),
            risk,
            all: Vec::new(),
        })
    }

    /// The first of these controls of a window that is risky, and with it what
    /// else the step could press.
    pub fn first<'a>(
        window: &WindowInfo,
        controls: impl IntoIterator<Item = &'a Element>,
    ) -> Option<Self> {
        let controls: Vec<&Element> = controls.into_iter().collect();
        let mut risky = controls
            .iter()
            .find_map(|e| Self::of(window, Some(&e.r), &e.role, &e.name))?;
        risky.all = controls
            .iter()
            .filter(|e| can_be_pressed(&e.role))
            .map(|e| (e.r.clone(), e.role.clone(), e.name.clone()))
            .collect();
        Some(risky)
    }

    /// What else could get the press, besides what [`Pressing::first`] was
    /// given.
    pub fn also<'a>(&mut self, controls: impl IntoIterator<Item = &'a Element>) {
        let more = controls.into_iter();
        self.all
            .extend(more.map(|e| (e.r.clone(), e.role.clone(), e.name.clone())));
    }

    /// Why it was not pressed. It names nothing that an app wrote.
    pub fn not_pressed(&self, why: &str) -> String {
        let does = match self.risk.kind {
            RiskKind::Send => "sends",
            RiskKind::Delete => "deletes",
            RiskKind::Pay => "pays or orders",
            RiskKind::Publish => "publishes",
        };
        format!(
            "not pressed: {why} (by its name this control {does} something: \"{}\")",
            self.risk.word
        )
    }
}

/// The text of the box about a press. The name and the title are what an app
/// or a page wrote, so each stands on a line of its own, cut and in quotes
/// that it cannot close. The mark after each (U+200E) keeps a name written
/// from right to left in its place.
fn press_question(what: &Pressing, wait: Duration) -> String {
    let does = match what.risk.kind {
        RiskKind::Send => "send something",
        RiskKind::Delete => "delete something",
        RiskKind::Pay => "pay or order something",
        RiskKind::Publish => "publish something",
    };
    let shown = |text: &str| {
        quoted_to(text, NAME_CHARS).map_or("(none)".into(), |t| format!("{t}\u{200e}"))
    };
    format!(
        "An AI agent wants to press a control that by its name can {does}.\n\n\
         The control:\n    {}\n\
         In the window:\n    {}\n\n\
         The app chose both names. A Yes is for this one press.\n\n\
         Choose Yes only if you are the person at this PC and you want that. After {} seconds this closes, and that is a No.",
        shown(&what.name),
        shown(&what.title),
        wait.as_secs()
    )
}

/// The text of the box about turning it off.
fn off_question() -> String {
    "An agent or a command asks to turn off the question before a risky press.\n\n\
     Now you are asked before DeskHawk presses a control that by its name sends, deletes, pays or publishes something.\n\n\
     After a Yes agents can press such controls without asking you.\n\n\
     Choose Yes only if you are the person at this PC and you want that."
        .to_string()
}

/// One question, and what goes with it.
struct Put<'a> {
    title: &'a str,
    /// The text for a box that is open this long.
    text: &'a dyn Fn(Duration) -> String,
    /// How long the box may be open from now on. An error when that is too
    /// short to ask anybody.
    time: &'a dyn Fn() -> Result<Duration>,
    /// The line for the audit log, without the answer.
    line: Value,
    /// A Yes counts for nothing once the caller has left.
    needs_caller: bool,
}

/// Put a question to the person, by the rules of the box about a wider limit:
/// not while the engine is stopped or the person uses mouse or keyboard, not
/// while a step runs, and not again too soon. `Ok` is a Yes that still
/// counts.
fn put(
    store: &LimitStore,
    desktop: &dyn Desktop,
    question: Put<'_>,
    ask: &dyn Fn(&str, &str, Duration) -> Answer,
    waits: &Waits,
    audit: Option<&Mutex<Audit>>,
    caller: Caller<'_>,
) -> Result<()> {
    let Put {
        title,
        text,
        time,
        mut line,
        needs_caller,
    } = question;
    let left = || Error::refused("the caller left before the person was asked");
    if (caller.gone)() {
        return Err(left());
    }
    // Nobody waits for a box that has no time.
    time()?;
    person_is_free(desktop, waits.person)?;
    // Before the steps are held up: they are only for a box that opens.
    store.pace.may_ask(title).map_err(Error::refused)?;
    let mut no_time = None;
    let answer = {
        let Some(_no_step_runs) = store.asking_within(waits.steps) else {
            return Err(Error::refused(
                "steps are running, or another question is open, and the question waits for them to end; ask again",
            ));
        };
        // Once more: the steps may have taken a while. The pace counts a
        // question from the box on, so one that is not put is not counted.
        if (caller.gone)() {
            return Err(left());
        }
        person_is_free(desktop, Duration::ZERO)?;
        // The waits have used up time, so it is worked out only now.
        store.pace.ask(title, || match time() {
            Ok(time) => ask(title, &text(time), time),
            Err(e) => {
                no_time = Some(e.clone());
                Err(e.message)
            }
        })
    };
    if let Some(e) = no_time {
        return Err(e);
    }
    let answered = match answer {
        Err(NotAsked::NotNow(why)) => return Err(Error::refused(why)),
        Err(NotAsked::NoBox(why)) => {
            line["answer"] = json!("not asked");
            line["why"] = json!(why);
            Err(Error::refused(format!(
                "the person at the PC could not be asked: {why}"
            )))
        }
        Ok(false) => {
            line["answer"] = json!("no");
            Err(Error::refused("the person at the PC did not say Yes"))
        }
        Ok(true) => {
            line["answer"] = json!("yes");
            // The stop key works while the box is open, and the caller can
            // leave.
            let counts = match not_stopped(desktop) {
                Ok(()) if needs_caller && (caller.left)() => Err(Error::refused(
                    "the caller left while the question was open",
                )),
                counts => counts,
            };
            line["counts"] = json!(counts.is_ok());
            counts
        }
    };
    line["caller_left"] = json!((caller.left)());
    note(audit, line);
    answered
}

/// How long the box about a press is open when an answer counts for `left`
/// more, or without an end. In whole seconds, as its text names them.
fn open_for(most: Duration, left: Option<Duration>) -> Result<Duration> {
    let Some(left) = left else {
        return Ok(most);
    };
    if left < SHORTEST {
        return Err(Error::refused(format!(
            "too little of the {} s of this call is left to ask the person; send this step in another call",
            MAX_WAIT_MS / 1000
        )));
    }
    Ok(most.min(Duration::from_secs(left.as_secs())))
}

/// Ask the person about this press. `Ok` only after a Yes to it. An error
/// says why it is not pressed. `time_left` tells how much longer an answer
/// counts, and `None` for a step whose call gives it no end.
pub fn ask_about(
    store: &LimitStore,
    desktop: &dyn Desktop,
    what: &Pressing,
    time_left: &dyn Fn() -> Option<Duration>,
) -> Result<()> {
    let nobody: (TimedAsk, Waits) = (
        Arc::new(|_, _, _| Err("without an engine host there is nobody to ask".into())),
        Waits::default(),
    );
    let (ask, waits) = store.confirm.ask.get().unwrap_or(&nobody);
    let question = Put {
        title: PRESS_TITLE,
        text: &|time| press_question(what, time),
        time: &|| open_for(waits.answer, time_left()),
        line: json!({
            "confirm": "ask",
            "kind": what.risk.kind.word(),
            "word": what.risk.word,
        }),
        needs_caller: true,
    };
    put(
        store,
        desktop,
        question,
        ask.as_ref(),
        waits,
        store.confirm.audit.get().map(|a| a.as_ref()),
        Caller {
            gone: &caller_left,
            left: &caller_left,
        },
    )
    .map_err(|e| Error::new(e.code, what.not_pressed(&e.message)))
}

// ----------------------------------------------------------------- the request

/// The answer where the setting is not kept.
pub fn not_kept() -> Value {
    failed(&Error::unsupported(
        "this engine host does not ask before a risky press",
    ))
}

fn told(on: bool, changed: Option<bool>, text: &str) -> Value {
    let mut data = Map::new();
    data.insert("confirm".into(), json!(on));
    if let Some(changed) = changed {
        data.insert("changed".into(), json!(changed));
    }
    reply(text.into(), data, false)
}

/// Answer `deskhawk/confirm`: tell whether it is on (no fields), or turn it
/// on or off (`on`). It goes off only when `ask` returns true, which in the
/// engine host means that the person answered Yes in a native box. Nobody is
/// asked for a `caller` that is gone. Once the person has answered it is asked
/// for the log only, because the answer counts in any case.
pub fn answer(
    store: &LimitStore,
    desktop: &dyn Desktop,
    params: &Value,
    ask: &dyn Fn(&str, &str) -> Answer,
    waits: &Waits,
    audit: Option<&Mutex<Audit>>,
    caller: Caller<'_>,
) -> Value {
    let wanted = match params.get("on") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(on)) => Some(*on),
        Some(_) => return failed(&Error::invalid(
            "confirm: \"on\" must be true (deskhawk confirm on) or false (deskhawk confirm off)",
        )),
    };
    let on = store.confirm.reload();
    let off = "off: no press is asked about; deskhawk confirm on changes that";
    match wanted {
        None => return told(on, None, if on { LINE } else { off }),
        Some(false) if !on => return told(false, Some(false), "off: it was off already"),
        Some(true) => {}
        Some(false) => {
            let question = Put {
                title: OFF_TITLE,
                text: &|_| off_question(),
                // It stays until it is answered, or as long as `ask` lets it.
                time: &|| Ok(waits.answer),
                line: json!({ "confirm": "ask off" }),
                // The answer is the person's own, so it counts all the same.
                needs_caller: false,
            };
            if let Err(e) = put(
                store,
                desktop,
                question,
                &|title, text, _| ask(title, text),
                waits,
                audit,
                caller,
            ) {
                let message = format!("confirm stays on: {}", e.message);
                return failed(&Error::new(e.code, message));
            }
        }
    }
    let wanted = wanted == Some(true);
    let now = match store.confirm.save(wanted) {
        Ok(now) => now,
        Err(why) => return failed(&Error::new(deskhawk_core::ErrorCode::Os, why)),
    };
    let changed = now != on;
    if changed {
        note(audit, json!({ "confirm": if now { "on" } else { "off" } }));
    }
    let text = match (now, changed) {
        (true, true) => format!("on\n{LINE}\n{MISSES}"),
        (true, false) => format!("on: it was on already\n{LINE}\n{MISSES}"),
        (false, _) => "off: the person allowed it in the question box".to_string(),
    };
    told(now, Some(changed), &text)
}

#[cfg(test)]
#[path = "confirm_tests.rs"]
mod tests;
