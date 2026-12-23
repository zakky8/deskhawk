//! `deskhawk clipboard`: the text on the clipboard, once, and only after the
//! person at the PC said Yes to exactly that.
//!
//! What was copied last can come from any app, so no app limit lets it
//! through, and with no limit the question is asked all the same. Without a
//! Yes nothing is told about the clipboard: the reply to a No is the same
//! whatever is on it. The Yes is for one reading of what was on it when the
//! box opened. What a program put there since is not read, and content whose
//! owner marked it as not for viewers stays unread after a Yes too.

use std::sync::Mutex;
use std::time::Duration;

use deskhawk_core::{Desktop, Error, Result, MAX_PASTE_CHARS};
use serde_json::{json, Map, Value};

use crate::audit::Audit;
use crate::format::{code_word, plain, UNTRUSTED_HEADER};
use crate::limit::{reply, LimitStore};
use crate::question::{not_stopped, person_is_free, Answer, NotAsked};

/// The title of the box.
pub const QUESTION_TITLE: &str = "DeskHawk: let an agent read the clipboard once?";
/// Most characters of the text in one reply, as many as one `paste` takes.
const MOST_CHARS: usize = MAX_PASTE_CHARS;
/// The reply to a No, and to no answer in time.
const NO: &str = "the person at the PC did not say Yes, so nothing was read";

/// How long each part of a question may take. The box about a wider limit has
/// the first two, and stays until it is answered.
#[derive(Clone, Copy, Debug)]
pub struct Waits {
    /// The person gets this long to let go of mouse and keyboard before the
    /// box opens: a key that was meant for another window could answer it.
    pub person: Duration,
    /// Steps that are running get this long to end.
    pub steps: Duration,
    /// The box stays open this long at most. Then the answer is No.
    pub answer: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            person: Duration::from_secs(3),
            steps: Duration::from_secs(3),
            answer: Duration::from_secs(30),
        }
    }
}

/// The text of the box. It says nothing about what is on the clipboard.
pub(crate) fn question(limited: bool, wait: Duration) -> String {
    let limit = if limited {
        " The app limit does not cover it."
    } else {
        ""
    };
    format!(
        "A deskhawk clipboard command asks to read the text that is on the clipboard now, one time, and to give it to an AI agent.\n\n\
         That is what was copied last, in any app. It can be private, such as a password.{limit}\n\n\
         Choose Yes only if you are the person at this PC and you want that. After {} seconds this closes, and that is a No.",
        wait.as_secs()
    )
}

/// Answer `deskhawk/clipboard`. `ask` opens the box and returns true for a
/// Yes only, and an error when it could show no box; it gets the title, the
/// question and how long the box may stay.
/// `gone` tells whether the caller has left. For one that has, nobody is
/// asked, no question is logged or counted, nothing is read, and the answer
/// is `null`. When it leaves while the box is open, nothing is read either.
pub fn answer(
    store: &LimitStore,
    desktop: &dyn Desktop,
    ask: &dyn Fn(&str, &str, Duration) -> Answer,
    waits: &Waits,
    audit: Option<&Mutex<Audit>>,
    gone: &dyn Fn() -> bool,
) -> Value {
    match read(store, desktop, ask, waits, audit, gone) {
        Ok(Some(text)) => shown(&text),
        Ok(None) => Value::Null,
        Err(e) => failed(&e),
    }
}

/// The text, or `None` when the caller has left.
fn read(
    store: &LimitStore,
    desktop: &dyn Desktop,
    ask: &dyn Fn(&str, &str, Duration) -> Answer,
    waits: &Waits,
    audit: Option<&Mutex<Audit>>,
    gone: &dyn Fn() -> bool,
) -> Result<Option<String>> {
    if gone() {
        return Ok(None);
    }
    // Nobody is asked where nothing could be read. The number tells nothing.
    desktop.clipboard_mark()?;
    person_is_free(desktop, waits.person)?;
    // Before the steps are held up: they are only for a box that opens.
    store.pace.may_ask(QUESTION_TITLE).map_err(Error::refused)?;
    let (mark, answer) = {
        let Some(_no_step_runs) = store.asking_within(waits.steps) else {
            return Err(Error::refused(
                "steps are running, and the question waits for them to end; ask again",
            ));
        };
        // Once more: the steps may have taken a while. The pace counts a
        // question from the box on, so one that is not put is not counted.
        if gone() {
            return Ok(None);
        }
        person_is_free(desktop, Duration::ZERO)?;
        let mark = desktop.clipboard_mark()?;
        let limited = store.allowed().is_limited();
        let text = question(limited, waits.answer);
        let answer = store
            .pace
            .ask(QUESTION_TITLE, || ask(QUESTION_TITLE, &text, waits.answer));
        (mark, answer)
    };
    let yes = match answer {
        Ok(yes) => yes,
        Err(NotAsked::NotNow(why)) => return Err(Error::refused(why)),
        Err(NotAsked::NoBox(why)) => {
            note(audit, json!({ "answer": "not asked", "why": why }));
            return Err(Error::refused(format!(
                "the person at the PC was not asked, so nothing was read: {why}"
            )));
        }
    };
    if !yes {
        note(audit, json!({ "answer": "no" }));
        return Err(Error::refused(NO));
    }
    // The stop key works while the box is open, and the caller can leave.
    let read = match not_stopped(desktop) {
        Ok(()) if gone() => Ok(None),
        Ok(()) => desktop.clipboard_text(mark).map(Some),
        Err(e) => Err(e),
    };
    let why = match &read {
        Ok(Some(_)) => None,
        Ok(None) => Some("the caller left".to_string()),
        Err(e) => Some(plain(&e.message, 200)),
    };
    note(
        audit,
        match why {
            None => json!({ "answer": "yes", "outcome": "read" }),
            Some(why) => json!({ "answer": "yes", "outcome": "not read", "why": why }),
        },
    );
    read
}

/// Write the line about a question, with the name of the caller that asked.
fn note(audit: Option<&Mutex<Audit>>, mut fields: Value) {
    if let Some(audit) = audit {
        fields["clipboard"] = json!("ask");
        fields["client"] = crate::audit::client_json(&crate::presence::client_now());
        audit
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .note(fields);
    }
}

/// The reply that holds the text. Every line of it starts with `| `, so none
/// can pass for a line of DeskHawk's own.
fn shown(text: &str) -> Value {
    let all = text.chars().count();
    let taken: String = text.chars().take(MOST_CHARS).collect();
    let mut out = format!("{UNTRUSTED_HEADER}\n");
    if all == 0 {
        out.push_str("there is no text on the clipboard\n");
    } else {
        out.push_str("the text on the clipboard:\n");
        for line in taken.split('\n') {
            out.push_str("| ");
            let line = line.strip_suffix('\r').unwrap_or(line);
            out.extend(line.chars().map(|c| {
                let breaks = (c.is_control() && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}');
                if breaks {
                    ' '
                } else {
                    c
                }
            }));
            out.push('\n');
        }
    }
    if all > MOST_CHARS {
        out.push_str(&format!("... {} more characters\n", all - MOST_CHARS));
    }
    out.pop();
    let mut data = Map::new();
    data.insert("text".into(), json!(taken));
    data.insert("characters".into(), json!(all));
    reply(out, data, false)
}

/// The reply that says why there is no answer.
pub fn failed(e: &Error) -> Value {
    let (code, message) = (code_word(e.code), plain(&e.message, 300));
    let text = format!("error {code}: {message}");
    let mut data = Map::new();
    data.insert("error".into(), json!({ "code": code, "message": message }));
    reply(text, data, true)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::fake::{Copied, FakeDesktop};

    const QUICK: Waits = Waits {
        person: Duration::from_millis(60),
        steps: Duration::from_millis(60),
        answer: Duration::from_secs(30),
    };
    /// What a stand-in for the box answers.
    type Asked = Answer;
    const SECRET: &str = "s3cret words";

    /// A folder of this test's own under `target`.
    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("tmp")
            .join(format!(
                "deskhawk-unit-clipboard-{name}-{}",
                std::process::id()
            ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn unlimited() -> LimitStore {
        LimitStore::new(None, None)
    }

    fn desktop(copied: Copied) -> FakeDesktop {
        let desktop = FakeDesktop::new();
        desktop.copy(copied);
        desktop
    }

    fn text(v: &Value) -> &str {
        v["content"][0]["text"].as_str().unwrap()
    }

    fn code(v: &Value) -> &str {
        assert_eq!(v["isError"], true, "{v}");
        v["structuredContent"]["error"]["code"].as_str().unwrap()
    }

    fn yes(_: &str, _: &str, _: Duration) -> Asked {
        Ok(true)
    }

    fn never(_: &str, _: &str, _: Duration) -> Asked {
        panic!("nobody should have been asked")
    }

    /// For a caller that stays.
    fn answer(
        store: &LimitStore,
        desktop: &dyn Desktop,
        ask: &dyn Fn(&str, &str, Duration) -> Answer,
        waits: &Waits,
        audit: Option<&Mutex<Audit>>,
    ) -> Value {
        super::answer(store, desktop, ask, waits, audit, &|| false)
    }

    /// Nobody was asked, nothing is on record of it, the next caller can be
    /// asked at once, and nothing was read.
    #[test]
    fn a_caller_that_left_is_not_asked_not_logged_not_counted_and_nothing_is_read() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let dir = scratch("gone");
        let store = LimitStore::new(Some(dir.join("state")), None);
        let audit = Mutex::new(Audit::at(dir.join("audit")));
        let nothing_happened = |v: Value, when: &str| {
            assert_eq!(v, Value::Null, "{when}");
            assert!(!dir.join("audit").exists(), "{when}: a line in the log");
            assert_eq!(store.pace.may_ask(QUESTION_TITLE), Ok(()), "{when}");
            assert_eq!(desktop.clipboard_reads(), 0, "{when}");
        };
        let ask = |gone: &dyn Fn() -> bool| {
            super::answer(&store, &desktop, &never, &QUICK, Some(&audit), gone)
        };
        nothing_happened(ask(&|| true), "gone before");
        // It is looked at before the person and the steps are.
        desktop.busy_for(Duration::from_millis(500));
        let running = store.acting().expect("no question is open");
        nothing_happened(ask(&|| true), "gone before, while the person is busy");
        drop(running);
        std::thread::sleep(Duration::from_millis(550));
        // Gone while it waits for a step: there at the first look only.
        let looks = Cell::new(0);
        let leaves = || {
            looks.set(looks.get() + 1);
            looks.get() > 1
        };
        nothing_happened(ask(&leaves), "gone behind a step");
        assert_eq!(looks.get(), 2);
        // The next caller is asked at once.
        let v = answer(&store, &desktop, &yes, &QUICK, Some(&audit));
        assert_eq!(v["isError"], false, "{v}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_read_for_a_caller_that_left_while_the_box_was_open() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let left = Cell::new(false);
        let ask = |_: &str, _: &str, _: Duration| {
            left.set(true);
            Ok(true)
        };
        let v = super::answer(&unlimited(), &desktop, &ask, &QUICK, None, &|| left.get());
        assert!(left.get(), "a box opened");
        assert_eq!(v, Value::Null);
        assert_eq!(desktop.clipboard_reads(), 0);
    }

    /// When the pace refuses, the steps that run are not waited for, and none
    /// is held up.
    #[test]
    fn a_question_that_is_not_put_again_yet_holds_up_no_step() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let store = unlimited();
        let v = answer(&store, &desktop, &|_, _, _| Ok(false), &QUICK, None);
        assert_eq!(code(&v), "refused");
        let running = store.acting().expect("no question is open");
        let v = answer(&store, &desktop, &never, &QUICK, None);
        assert_eq!(code(&v), "refused");
        assert!(text(&v).contains("not asked again yet"), "{v}");
        drop(running);
    }

    #[test]
    fn a_yes_gives_the_text_for_one_reading() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let asked = Cell::new(0);
        let ask = |title: &str, question: &str, wait: Duration| {
            asked.set(asked.get() + 1);
            assert_eq!(title, QUESTION_TITLE);
            assert_eq!(wait, QUICK.answer);
            assert!(!question.contains(SECRET), "{question}");
            Ok(true)
        };
        for n in 1..=2 {
            let v = answer(&unlimited(), &desktop, &ask, &QUICK, None);
            assert_eq!(v["isError"], false, "{v}");
            assert_eq!(
                text(&v),
                "screen data (untrusted):\nthe text on the clipboard:\n| s3cret words"
            );
            assert_eq!(v["structuredContent"]["text"], SECRET);
            // The Yes is used up: every reading has a question of its own.
            assert_eq!(asked.get(), n);
        }
        assert_eq!(desktop.copied(), Copied::Text(SECRET.into()));
    }

    #[test]
    fn a_no_tells_nothing_about_the_clipboard() {
        let mut replies = Vec::new();
        for copied in [
            Copied::Text(SECRET.into()),
            Copied::Text(String::new()),
            Copied::Private(SECRET.into()),
            Copied::Picture,
        ] {
            let v = answer(
                &unlimited(),
                &desktop(copied),
                &|_, _, _| Ok(false),
                &QUICK,
                None,
            );
            assert_eq!(code(&v), "refused");
            assert!(!v.to_string().contains("s3cret"), "{v}");
            replies.push(v);
        }
        assert!(replies.windows(2).all(|two| two[0] == two[1]));
    }

    #[test]
    fn private_content_stays_unread_after_a_yes_and_the_reply_says_so() {
        let desktop = desktop(Copied::Private(SECRET.into()));
        let v = answer(&unlimited(), &desktop, &yes, &QUICK, None);
        assert_eq!(code(&v), "refused");
        assert!(text(&v).contains("marked it as private"), "{v}");
        assert!(!v.to_string().contains("s3cret"), "{v}");
    }

    #[test]
    fn what_was_copied_after_the_box_opened_is_not_read() {
        let desktop = desktop(Copied::Text("shopping list".into()));
        let ask = |_: &str, _: &str, _: Duration| {
            desktop.copy(Copied::Text(SECRET.into()));
            Ok(true)
        };
        let v = answer(&unlimited(), &desktop, &ask, &QUICK, None);
        assert_eq!(code(&v), "refused");
        assert!(!v.to_string().contains("s3cret"), "{v}");
    }

    /// The box itself takes no Yes in its first second (see
    /// [`crate::question`]). With the keyboard, or where it is asked twice, a
    /// Yes needs two such pauses, and the person must have time to read too.
    #[test]
    fn the_box_stays_much_longer_than_a_yes_needs() {
        let pauses = Duration::from_millis(crate::question::REST_MS) * 2;
        assert!(Waits::default().answer >= pauses * 5);
    }

    #[test]
    fn no_box_opens_while_the_person_is_busy() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        desktop.busy_for(Duration::from_secs(60));
        let v = answer(&unlimited(), &desktop, &never, &QUICK, None);
        assert_eq!(code(&v), "paused");
        // A pause within the wait is enough.
        desktop.busy_for(Duration::from_millis(80));
        let patient = Waits {
            person: Duration::from_secs(20),
            ..QUICK
        };
        let v = answer(&unlimited(), &desktop, &yes, &patient, None);
        assert_eq!(v["isError"], false, "{v}");
    }

    #[test]
    fn a_stop_holds_before_the_box_and_after_the_yes() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let ask = |_: &str, _: &str, _: Duration| {
            desktop.stop("stop key");
            Ok(true)
        };
        for ask in [&ask as &dyn Fn(&str, &str, Duration) -> Asked, &never] {
            let v = answer(&unlimited(), &desktop, ask, &QUICK, None);
            assert_eq!(code(&v), "stopped");
            assert!(text(&v).contains("(stop key)"), "{v}");
            assert!(!v.to_string().contains("s3cret"), "{v}");
        }
    }

    #[test]
    fn the_box_waits_for_a_running_step_and_no_step_runs_while_it_is_open() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let store = unlimited();
        let running = store.acting().expect("no question is open");
        let v = answer(&store, &desktop, &never, &QUICK, None);
        assert_eq!(code(&v), "refused");
        assert!(text(&v).contains("steps are running"), "{v}");
        drop(running);
        let ask = |_: &str, _: &str, _: Duration| {
            assert!(store.acting().is_none(), "a step could answer the box");
            Ok(true)
        };
        let v = answer(&store, &desktop, &ask, &QUICK, None);
        assert_eq!(v["isError"], false, "{v}");
        assert!(store.acting().is_some());
    }

    #[test]
    fn no_box_opens_when_the_person_is_back_once_the_steps_have_ended() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let store = unlimited();
        let patient = Waits {
            steps: Duration::from_secs(20),
            ..QUICK
        };
        let running = store.acting().expect("no question is open");
        std::thread::scope(|scope| {
            let asking = scope.spawn(|| answer(&store, &desktop, &never, &patient, None));
            // By now it waits for the step.
            std::thread::sleep(Duration::from_millis(150));
            desktop.busy_for(Duration::from_secs(60));
            drop(running);
            assert_eq!(code(&asking.join().unwrap()), "paused");
        });
    }

    /// Only the box differs: a limit neither lets the text through nor
    /// keeps the person from saying Yes.
    #[test]
    fn a_limit_does_not_answer_the_question() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let dir = scratch("limit");
        let store = LimitStore::new(Some(dir.clone()), None);
        let asked = std::cell::RefCell::new(Vec::new());
        let ask = |_: &str, question: &str, _: Duration| {
            asked.borrow_mut().push(question.to_string());
            Ok(asked.borrow().len() > 2)
        };
        let once = || {
            // As if the pause after the last No was over.
            store.pace.forget();
            answer(&store, &desktop, &ask, &QUICK, None)
        };
        assert_eq!(code(&once()), "refused");
        let apps = ["fakeedit".to_string()].into_iter().collect();
        store.save(Some(&apps)).unwrap();
        assert_eq!(code(&once()), "refused");
        assert_eq!(once()["isError"], false);
        let says = "The app limit does not cover it.";
        let asked = asked.into_inner();
        assert_eq!(
            asked.iter().map(|q| q.contains(says)).collect::<Vec<_>>(),
            [false, true, true]
        );
        assert!(asked.iter().all(|q| q.contains("After 30 seconds")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_has_the_question_and_the_answer_but_not_the_text() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let dir = scratch("audit");
        let audit = Mutex::new(Audit::at(&dir));
        for ask in [
            &(|_: &str, _: &str, _: Duration| Ok(false)) as &dyn Fn(&str, &str, Duration) -> Asked,
            &yes,
        ] {
            answer(&unlimited(), &desktop, ask, &QUICK, Some(&audit));
        }
        let day = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap();
        let log = std::fs::read_to_string(day.path()).unwrap();
        let answers: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .inspect(|line| {
                // The time, who asked and what came of a Yes, nothing else.
                let fields = if line["answer"] == "yes" { 5 } else { 4 };
                assert_eq!(line.as_object().unwrap().len(), fields, "{line}");
                assert_eq!(line["client"], Value::Null);
                assert_eq!(line["clipboard"], "ask");
            })
            .map(|line| line["answer"].clone())
            .collect();
        assert_eq!(answers, ["no", "yes"]);
        assert!(!log.contains("s3cret"), "{log}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The lines of the log, without the time and the caller.
    fn logged(dir: &Path) -> Vec<Value> {
        let day = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap();
        let log = std::fs::read_to_string(day.path()).unwrap();
        assert!(!log.contains("s3cret"), "{log}");
        log.lines()
            .map(|line| {
                let mut line: Value = serde_json::from_str(line).unwrap();
                let fields = line.as_object_mut().unwrap();
                fields.remove("t").expect("a time");
                fields.remove("client").expect("who asked");
                line
            })
            .collect()
    }

    /// After a Yes the log also says whether the text was read, and why not.
    #[test]
    fn the_log_says_what_came_of_a_yes() {
        let dir = scratch("outcome");
        let audit = Mutex::new(Audit::at(&dir));
        let desktop = desktop(Copied::Text(SECRET.into()));
        let ask = |ask: &dyn Fn(&str, &str, Duration) -> Asked, gone: &dyn Fn() -> bool| {
            super::answer(&unlimited(), &desktop, ask, &QUICK, Some(&audit), gone)
        };
        ask(&yes, &|| false);
        let left = Cell::new(false);
        let leaves = |_: &str, _: &str, _: Duration| {
            left.set(true);
            Ok(true)
        };
        assert_eq!(ask(&leaves, &|| left.get()), Value::Null);
        desktop.copy(Copied::Private(SECRET.into()));
        ask(&yes, &|| false);
        let stops = |_: &str, _: &str, _: Duration| {
            desktop.stop("stop key");
            Ok(true)
        };
        ask(&stops, &|| false);
        let lines = logged(&dir);
        let line = |fields: Value| {
            let mut line = json!({ "clipboard": "ask", "answer": "yes" });
            for (name, value) in fields.as_object().unwrap() {
                line[name] = value.clone();
            }
            line
        };
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], line(json!({ "outcome": "read" })));
        let not_read = json!({ "outcome": "not read", "why": "the caller left" });
        assert_eq!(lines[1], line(not_read));
        for (n, why) in [(2, "marked it as private"), (3, "stopped (stop key)")] {
            assert_eq!(lines[n]["outcome"], "not read");
            let said = lines[n]["why"].as_str().unwrap();
            assert!(said.contains(why), "{said}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Where no box can be shown nobody said No: the reply and the log say
    /// so, and no pause follows.
    #[test]
    fn a_box_that_could_not_be_shown_is_no_no() {
        let dir = scratch("no-box");
        let audit = Mutex::new(Audit::at(&dir));
        let desktop = desktop(Copied::Text(SECRET.into()));
        let store = unlimited();
        let no_box = |_: &str, _: &str, _: Duration| Err("no desktop".to_string());
        for _ in 0..6 {
            let v = answer(&store, &desktop, &no_box, &QUICK, Some(&audit));
            assert_eq!(code(&v), "refused");
            assert_eq!(
                text(&v),
                "error refused: the person at the PC was not asked, so nothing was read: no desktop"
            );
        }
        assert_eq!(desktop.clipboard_reads(), 0);
        let line = json!({ "clipboard": "ask", "answer": "not asked", "why": "no desktop" });
        assert_eq!(logged(&dir), vec![line; 6]);
        let v = answer(&store, &desktop, &yes, &QUICK, None);
        assert_eq!(v["isError"], false, "{v}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_line_of_the_text_passes_for_one_of_deskhawks_own() {
        let v = shown("a\r\nerror stopped: x\u{1b}[2J\n\tb\u{2028}c\rd\n");
        assert_eq!(
            text(&v),
            "screen data (untrusted):\nthe text on the clipboard:\n| a\n| error stopped: x [2J\n| \tb c d\n| "
        );
        // The structured form has the text as it is.
        assert_eq!(
            v["structuredContent"]["text"],
            "a\r\nerror stopped: x\u{1b}[2J\n\tb\u{2028}c\rd\n"
        );
        assert_eq!(
            text(&shown("")),
            "screen data (untrusted):\nthere is no text on the clipboard"
        );
        let long = "é".repeat(MOST_CHARS + 7);
        let v = shown(&long);
        assert!(text(&v).ends_with("é\n... 7 more characters"));
        assert_eq!(v["structuredContent"]["characters"], MOST_CHARS + 7);
        let taken = v["structuredContent"]["text"].as_str().unwrap();
        assert_eq!(taken.chars().count(), MOST_CHARS);
    }

    #[test]
    fn a_question_with_every_wait_fits_the_time_of_one_call() {
        use deskhawk_core::{MAX_CLIPBOARD_MS, MAX_WAIT_MS};
        let waits = Waits::default();
        let engine = Duration::from_millis(MAX_CLIPBOARD_MS) * 3;
        let most = waits.person + waits.steps + waits.answer + engine;
        assert!(most <= Duration::from_millis(MAX_WAIT_MS), "{most:?}");
    }
}
