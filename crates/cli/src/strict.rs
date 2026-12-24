//! The strict connection, which the assistant asks for, and the tasks on it.
//!
//! A client says `"strict": true` in `deskhawk/hello`. The host then answers
//! with the names of the strict rules it keeps, and the client ends the
//! connection when one that it needs is not among them. Strictness can only
//! be turned on: no later greeting takes it away, and no other client of the
//! host notices it.
//!
//! What belongs to one task of the assistant is kept under an id that the host
//! gives out: the window it never reads, its app list, the person's Yes to
//! those apps, and what the person wrote. A client uses several connections
//! for one task, and names the task in the greeting of each.

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::hash::{BuildHasher as _, Hasher as _};
use std::sync::{Arc, Mutex, MutexGuard};

use deskhawk_core::{AppsReply, Error, ErrorCode, Result};
use serde_json::{json, Value};

use crate::format::plain;
use crate::limit::{app_name, MAX_APPS};
use crate::server::{Caller, HostLink};

/// Every strict rule by its name. A program that needs all of them, such as
/// the assistant on a real desktop, does not start with a host that lacks one.
///
/// A name stays what it is and never comes to mean less: a client can be
/// older or newer than the host.
pub const ALL: &[&str] = &[
    // Every risky press asks, whatever `deskhawk confirm` says.
    "risky_press_asks",
    // Enter or a typed line break in a text field asks when the window has a
    // control that sends, publishes, pays or deletes, or the field is named
    // like a message or a reply.
    "enter_beside_sending_asks",
    // Delete outside a text field asks.
    "delete_asks",
    // A press on a control with no name, no help text and no readable text
    // asks. A picture item is judged by the text it was read from.
    "unnamed_control_asks",
    // `open` of an address or a file that the person did not write asks.
    "open_asks",
    // One question before the first action about the apps of the task.
    "task_apps_ask",
    // Nothing outside the app list of the task is read or acted on.
    "task_apps_only",
    // Every step that the excluded window would get is refused, also `type`
    // and `key` without a target, and it is never read.
    "excluded_window_untouched",
    // No step acts in a known terminal, script host or registry editor.
    "no_steps_in_shells",
    // No chord that opens the start menu or a run window, and no Enter in the
    // address field of the file manager or in the system's search or run
    // window.
    "no_launch_keys",
    // No click at a bare position.
    "no_bare_position",
    // No `drag` and no `hold`.
    "no_drag_or_hold",
    // No `paste`, no paste keys, no control or menu item for pasting, and no
    // request for the clipboard, the limit or the `confirm` setting.
    "no_paste",
    // No `set` and no `type` into a password field.
    "no_password_fields",
    // After a stop nothing is read any more either.
    "no_reads_after_stop",
];

/// The strict rules that this build keeps. The package that adds a rule adds
/// its name here, so that no client has to be changed for it.
pub const KEPT: &[&str] = &[];

/// The error code of a greeting with the id of a task that the host does not
/// know, such as one of a host that has ended since. It lies outside the range
/// that JSON-RPC and MCP reserve.
pub(crate) const UNKNOWN_TASK: i64 = -31011;

/// Most tasks a host remembers. A task that is forgotten is unknown, so its
/// client has to start again.
const MAX_TASKS: usize = 64;
/// Most targets of one task that are marked as written by the person, and
/// most characters of one.
const MAX_WRITTEN: usize = 64;
const MAX_WRITTEN_CHARS: usize = 4096;

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn refused(why: impl Into<String>) -> Error {
    Error::new(ErrorCode::Refused, why)
}

// --------------------------------------------------------------- the client

/// Does the host's answer to a strict greeting say that the connection is
/// strict, that it keeps every rule in `needed`, and that it belongs to
/// `task`? If not, the one line that says why.
pub(crate) fn confirmed(
    answer: &Value,
    needed: &[&str],
    task: Option<&str>,
) -> std::result::Result<(), String> {
    const ADVICE: &str =
        "End it with `deskhawk serve --shutdown` and start again with a newer one.";
    let version = plain(answer["version"].as_str().unwrap_or("unknown"), 40);
    let Some(kept) = answer["strict"].as_array() else {
        return Err(format!(
            "the engine host that runs (version {version}) does not know the strict connection, so nothing is done with it. {ADVICE}"
        ));
    };
    let missing: Vec<&str> = needed
        .iter()
        .copied()
        .filter(|rule| kept.iter().all(|has| has != rule))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the engine host that runs (version {version}) does not keep every strict rule that is needed, so nothing is done with it; missing: {}. {ADVICE}",
            missing.join(", ")
        ));
    }
    if task.is_some_and(|task| answer["task"] != task) {
        return Err(format!(
            "the engine host that runs (version {version}) did not take the task, so nothing is done with it. {ADVICE}"
        ));
    }
    Ok(())
}

// ----------------------------------------------------------------- the task

/// What belongs to one task, on every connection of it.
pub(crate) struct Task {
    id: String,
    /// The window that this task neither reads nor acts in: the terminal in
    /// which the person talks to the assistant.
    excluded: Option<u64>,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    /// The apps it may use, by their names in the app limit. `None` until
    /// the client has sent a list.
    apps: Option<BTreeSet<String>>,
    /// The person said Yes to them.
    agreed: bool,
    /// What `open` may open without a question, because the person wrote it.
    written: BTreeSet<String>,
}

#[allow(dead_code)] // The rules that later packages add ask here.
impl Task {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn excludes(&self, window: u64) -> bool {
        self.excluded == Some(window)
    }

    /// The app list, once there is one.
    pub(crate) fn apps(&self) -> Option<BTreeSet<String>> {
        locked(&self.kept).apps.clone()
    }

    /// Does the app list of the task let this app through? Without a list
    /// only the person's own limit counts, which is not asked here.
    pub(crate) fn allows(&self, app: &str) -> bool {
        let app = app.trim().to_lowercase();
        let kept = locked(&self.kept);
        kept.apps.as_ref().is_none_or(|apps| apps.contains(&app))
    }

    /// Did the person say Yes to the apps of the task?
    pub(crate) fn apps_agreed(&self) -> bool {
        locked(&self.kept).agreed
    }

    /// Did the person themselves write this address or file name?
    pub(crate) fn person_wrote(&self, target: &str) -> bool {
        locked(&self.kept).written.contains(target.trim())
    }

    /// Keep the task to these apps, and give the list back. It never grows: a
    /// list with another app than before is refused and changes nothing.
    pub(crate) fn narrow(&self, apps: BTreeSet<String>) -> Result<BTreeSet<String>> {
        let mut kept = locked(&self.kept);
        if let Some(more) = kept
            .apps
            .as_ref()
            .and_then(|now| apps.iter().find(|app| !now.contains(*app)))
        {
            return Err(refused(format!(
                "nothing was changed: the app list of a task can only get narrower, and {more} is not in it"
            )));
        }
        kept.apps = Some(apps.clone());
        Ok(apps)
    }

    fn mark_written(&self, target: &str) -> Result<()> {
        let target = target.trim();
        if target.is_empty() || target.chars().count() > MAX_WRITTEN_CHARS {
            return Err(Error::invalid(format!(
                "\"target\" must be 1 to {MAX_WRITTEN_CHARS} characters"
            )));
        }
        let mut kept = locked(&self.kept);
        if kept.written.len() >= MAX_WRITTEN && !kept.written.contains(target) {
            return Err(refused(format!(
                "a task holds at most {MAX_WRITTEN} targets that the person wrote"
            )));
        }
        kept.written.insert(target.to_string());
        Ok(())
    }
}

/// The tasks of a host, the oldest first.
#[derive(Default)]
pub struct Tasks(Mutex<VecDeque<Arc<Task>>>);

impl Tasks {
    /// A new task with an id that no other task has, of this host or of the
    /// one before it.
    pub(crate) fn start(&self, excluded: Option<u64>) -> Arc<Task> {
        // Each of these has keys of its own, which come from the system's
        // random numbers.
        let part = || {
            let state = std::collections::hash_map::RandomState::new();
            state.build_hasher().finish()
        };
        let mut tasks = locked(&self.0);
        let task = Arc::new(Task {
            id: format!("{:016x}{:016x}", part(), part()),
            excluded,
            kept: Mutex::default(),
        });
        if tasks.len() >= MAX_TASKS {
            tasks.pop_front();
        }
        tasks.push_back(task.clone());
        task
    }

    pub(crate) fn find(&self, id: &str) -> Option<Arc<Task>> {
        locked(&self.0).iter().find(|task| task.id == id).cloned()
    }
}

// ----------------------------------------------------------- the connection

/// Why a greeting is refused.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Mistake(&'static str),
    UnknownTask,
}

/// What a connection has bound itself to.
#[derive(Clone, Default)]
pub(crate) struct Connection {
    strict: bool,
    task: Option<Arc<Task>>,
}

impl Connection {
    #[allow(dead_code)] // The rules that later packages add ask here.
    pub(crate) fn is_strict(&self) -> bool {
        self.strict
    }

    #[allow(dead_code)] // The rules that later packages add ask here.
    pub(crate) fn task(&self) -> Option<&Arc<Task>> {
        self.task.as_ref()
    }

    /// Take what a greeting asks for. It only ever adds, also when the
    /// greeting is then refused for its task: a client that goes on without
    /// looking at the answer is not laxer than it meant to be.
    pub(crate) fn greet(
        &mut self,
        params: &Value,
        tasks: Option<&Tasks>,
    ) -> std::result::Result<(), Refusal> {
        let strict = match params.get("strict") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(strict)) => *strict,
            Some(_) => return Err(Refusal::Mistake("\"strict\" must be true or false")),
        };
        self.strict |= strict;
        let task = match params.get("task") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) => Some(id),
            Some(_) => return Err(Refusal::Mistake("\"task\" must be the id of a task")),
        };
        let Some(id) = task else {
            return Ok(());
        };
        if !self.strict {
            return Err(Refusal::Mistake(
                "a \"task\" needs a strict connection: say \"strict\": true too",
            ));
        }
        match &self.task {
            Some(mine) if mine.id == *id => return Ok(()),
            Some(_) => {
                return Err(Refusal::Mistake(
                    "this connection belongs to another task; open a new one",
                ))
            }
            None => {}
        }
        let known = tasks.and_then(|tasks| tasks.find(id));
        self.task = Some(known.ok_or(Refusal::UnknownTask)?);
        Ok(())
    }

    /// Say in the answer to a greeting what holds on this connection. Nothing
    /// is added for one that is not strict.
    pub(crate) fn add_to(&self, answer: &mut Value, kept: &[&str]) {
        if self.strict {
            answer["strict"] = json!(kept);
            if let Some(task) = &self.task {
                answer["task"] = json!(task.id);
            }
        }
    }
}

thread_local! {
    /// The connection whose request runs on this thread.
    static NOW: RefCell<Connection> = RefCell::default();
}

/// Run `call` for a request of this connection.
pub(crate) fn acting_on<T>(connection: &Connection, call: impl FnOnce() -> T) -> T {
    /// Puts back what was there before, also when the call panics.
    struct Before(Connection);
    impl Drop for Before {
        fn drop(&mut self) {
            NOW.set(std::mem::take(&mut self.0));
        }
    }
    let _before = Before(NOW.replace(connection.clone()));
    call()
}

/// The connection whose request runs on this thread. One that is not strict
/// outside of [`acting_on`].
#[allow(dead_code)] // The rules that later packages add ask here.
pub(crate) fn now() -> Connection {
    NOW.with_borrow(Connection::clone)
}

// ------------------------------------------------- the requests of a task

/// Answer one `deskhawk/task` request: `{"ok": ...}` or `{"err": ...}`.
pub(crate) fn answer(
    connection: &mut Connection,
    host: &dyn HostLink,
    params: &Value,
    caller: Caller<'_>,
) -> Value {
    match run(connection, host, params, caller) {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "err": e }),
    }
}

fn run(
    connection: &mut Connection,
    host: &dyn HostLink,
    params: &Value,
    caller: Caller<'_>,
) -> Result<Value> {
    let op = params.get("op").and_then(Value::as_str).unwrap_or("");
    if !["start", "apps", "ask_apps", "written"].contains(&op) {
        return Err(Error::invalid(format!(
            "unknown op \"{}\"; a task has start, apps, ask_apps and written",
            plain(op, 40)
        )));
    }
    if !connection.strict {
        return Err(refused(
            "a task needs a strict connection: say \"strict\": true in deskhawk/hello",
        ));
    }
    if op == "start" {
        // Said also when there is none, so that nobody forgets it.
        let excluded = match params.get("excluded") {
            Some(Value::Null) => None,
            Some(id) if id.as_u64().is_some_and(|id| id != 0) => id.as_u64(),
            _ => {
                return Err(Error::invalid(
                    "\"excluded\" must be the id of the window that the task never reads, or null for none",
                ))
            }
        };
        if connection.task.is_some() {
            return Err(refused(
                "this connection belongs to a task already; open a new one for another task",
            ));
        }
        let Some(tasks) = host.tasks() else {
            return Err(Error::unsupported("this engine host keeps no tasks"));
        };
        let task = tasks.start(excluded);
        let id = task.id.clone();
        connection.task = Some(task);
        return Ok(json!({ "task": id }));
    }
    let Some(task) = &connection.task else {
        return Err(refused("this connection has no task yet; start one first"));
    };
    match op {
        "apps" => Ok(json!({ "apps": task.narrow(app_list(params)?)? })),
        "ask_apps" => {
            if task.apps().is_none() {
                return Err(Error::invalid(
                    "send the app list of the task before the question about it",
                ));
            }
            // One question for all apps of the task: a Yes is kept.
            if task.apps_agreed() {
                return Ok(json!(AppsReply::new(deskhawk_core::AppsAnswer::Yes, "")));
            }
            let reply = host.ask_task_apps(task, caller);
            if reply.allows() {
                locked(&task.kept).agreed = true;
            }
            Ok(json!(reply))
        }
        _ => {
            let target = params.get("target").and_then(Value::as_str).unwrap_or("");
            task.mark_written(target).map(|()| Value::Null)
        }
    }
}

/// The app names of a request, as the app limit writes them.
fn app_list(params: &Value) -> Result<BTreeSet<String>> {
    let not_a_list =
        || Error::invalid("\"apps\" must be a list of app names, such as [\"notepad\"]");
    let given = params.get("apps").and_then(Value::as_array);
    let given = given.ok_or_else(not_a_list)?;
    if given.len() > MAX_APPS {
        return Err(Error::invalid(format!(
            "a task holds at most {MAX_APPS} apps"
        )));
    }
    let name = |v: &Value| {
        let text = v.as_str().ok_or_else(not_a_list)?;
        app_name(text).map_err(Error::invalid)
    };
    given.iter().map(name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn the_rules_of_this_build_are_some_of_all_rules_and_no_name_comes_twice() {
        let all: HashSet<_> = ALL.iter().collect();
        assert_eq!(all.len(), ALL.len());
        assert_eq!(KEPT.iter().collect::<HashSet<_>>().len(), KEPT.len());
        assert!(KEPT.iter().all(|rule| all.contains(rule)));
        for rule in ALL {
            assert!(rule.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        }
    }

    #[test]
    fn a_host_that_does_not_say_or_lacks_a_rule_is_refused_in_one_line() {
        let needed = [ALL[0], ALL[1]];
        let full = json!({ "version": "9.9", "strict": [ALL[1], "a_newer_rule", ALL[0]] });
        assert_eq!(confirmed(&full, &needed, None), Ok(()));
        // A client that needs no rule still needs a host that says it is
        // strict.
        assert_eq!(
            confirmed(&json!({ "strict": [] }), &[], None),
            Ok(()),
            "strict and no rule asked for"
        );
        for lax in [json!({ "version": "0.2.1" }), json!({ "strict": true })] {
            assert!(confirmed(&lax, &[], None).is_err(), "{lax}");
        }
        for (answer, says) in [
            // 0.2.1 and before pass over the field.
            (json!({ "version": "0.2.1" }), "0.2.1"),
            (json!({ "version": "9.9", "strict": true }), "9.9"),
            (json!({ "version": "9.9", "strict": [ALL[0]] }), ALL[1]),
            (Value::Null, "strict"),
        ] {
            let why = confirmed(&answer, &needed, None).expect_err("not strict enough");
            assert!(why.contains(says), "{why}");
            assert!(!why.contains('\n'), "{why}");
        }
        // What the host calls itself is not trusted to be short or one line.
        let odd = json!({ "version": "9\n9".repeat(500) });
        let why = confirmed(&odd, &needed, None).unwrap_err();
        assert!(!why.contains('\n') && why.len() < 600, "{why}");
    }

    #[test]
    fn a_host_that_does_not_take_the_task_is_refused() {
        let with = |task: Value| json!({ "version": "9.9", "strict": [], "task": task });
        assert_eq!(confirmed(&with(json!("t1")), &[], Some("t1")), Ok(()));
        for other in [Value::Null, json!("t2"), json!(1)] {
            assert!(confirmed(&with(other), &[], Some("t1")).is_err());
        }
    }

    #[test]
    fn a_task_gets_an_id_that_no_other_task_of_any_host_has() {
        let (one, other) = (Tasks::default(), Tasks::default());
        let ids: HashSet<String> = (0..20)
            .flat_map(|_| [one.start(None), other.start(None)])
            .map(|task| task.id().to_string())
            .collect();
        assert_eq!(ids.len(), 40);
        // The id of one host is unknown to another, as after a restart.
        let task = one.start(Some(7));
        assert!(one.find(task.id()).is_some_and(|t| t.excludes(7)));
        assert!(other.find(task.id()).is_none());
        assert!(one.find("").is_none());
    }

    #[test]
    fn a_host_forgets_the_oldest_task_when_there_are_too_many() {
        let tasks = Tasks::default();
        let first = tasks.start(None);
        let second = tasks.start(None);
        for _ in 2..=MAX_TASKS {
            tasks.start(None);
        }
        assert!(tasks.find(first.id()).is_none());
        assert!(tasks.find(second.id()).is_some());
    }

    fn apps(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn the_app_list_of_a_task_only_gets_narrower() {
        let task = Tasks::default().start(None);
        assert_eq!(task.apps(), None);
        assert!(task.allows("anything"), "no list was sent yet");
        assert!(task.narrow(apps(&["notes", "mail", "player"])).is_ok());
        assert!(task.allows("Mail") && !task.allows("editor"));
        assert!(task.narrow(apps(&["mail", "notes"])).is_ok());
        // Back to what it was, or to something else: neither, and nothing
        // changes, not even the part that would have been allowed.
        for wider in [&["mail", "notes", "player"][..], &["mail", "editor"]] {
            let e = task.narrow(apps(wider)).expect_err("wider");
            assert_eq!(e.code, ErrorCode::Refused);
        }
        assert_eq!(task.apps(), Some(apps(&["mail", "notes"])));
        // Down to nothing is narrower too.
        assert!(task.narrow(apps(&[])).is_ok());
        assert!(!task.allows("mail"));
    }

    #[test]
    fn only_what_was_marked_was_written_by_the_person() {
        let task = Tasks::default().start(None);
        assert!(!task.person_wrote("https://example.com/a"));
        task.mark_written("  https://example.com/a ").unwrap();
        assert!(task.person_wrote("https://example.com/a"));
        for other in ["https://example.com/A", "https://example.com/a?b=1", ""] {
            assert!(!task.person_wrote(other), "{other}");
        }
        assert!(task.mark_written(" ").is_err());
        assert!(task
            .mark_written(&"a".repeat(MAX_WRITTEN_CHARS + 1))
            .is_err());
        for n in 1..MAX_WRITTEN {
            task.mark_written(&format!("{n}.txt")).unwrap();
        }
        assert!(task.mark_written("one more.txt").is_err());
        task.mark_written("1.txt").expect("it is marked already");
    }

    #[test]
    fn a_strict_greeting_with_a_mistake_in_its_task_leaves_the_connection_strict() {
        let tasks = Tasks::default();
        let mut line = Connection::default();
        let refused = line.greet(&json!({ "strict": true, "task": 7 }), Some(&tasks));
        assert!(matches!(refused, Err(Refusal::Mistake(_))), "{refused:?}");
        assert!(line.is_strict() && line.task().is_none());
    }

    #[test]
    fn the_thread_of_a_call_knows_its_connection_and_nothing_else_does() {
        let tasks = Tasks::default();
        let mut line = Connection::default();
        assert!(!now().is_strict());
        line.greet(&json!({ "strict": true }), Some(&tasks))
            .unwrap();
        line.task = Some(tasks.start(Some(5)));
        acting_on(&line, || {
            assert!(now().is_strict());
            assert!(now().task().is_some_and(|t| t.excludes(5)));
            std::thread::spawn(|| assert!(!now().is_strict()))
                .join()
                .unwrap();
            // A call inside a call, and one that panics, put it back.
            acting_on(&Connection::default(), || assert!(!now().is_strict()));
            let _ = std::panic::catch_unwind(|| {
                acting_on(&Connection::default(), || panic!("on purpose"))
            });
            assert!(now().is_strict());
        });
        assert!(!now().is_strict() && now().task().is_none());
    }
}
