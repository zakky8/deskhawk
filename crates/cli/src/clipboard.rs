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
use std::time::{Duration, Instant};

use deskhawk_core::{Desktop, Error, ErrorCode, Result, RunState, MAX_PASTE_CHARS};
use serde_json::{json, Map, Value};

use crate::audit::Audit;
use crate::format::{code_word, plain, UNTRUSTED_HEADER};
use crate::limit::{reply, LimitStore};

/// The title of the box.
pub const QUESTION_TITLE: &str = "DeskHawk: let an agent read the clipboard once?";
/// Most characters of the text in one reply, as many as one `paste` takes.
const MOST_CHARS: usize = MAX_PASTE_CHARS;
/// The reply to a No, and to no answer at all.
const NO: &str = "the person at the PC did not say Yes, so nothing was read";
/// How often a wait looks again.
const LOOK: Duration = Duration::from_millis(20);

/// How long each part of a question may take.
#[derive(Clone, Copy, Debug)]
pub struct Waits {
    /// The person gets this long to let go of mouse and keyboard before the
    /// box opens: a key that was meant for another window could answer it.
    pub person: Duration,
    /// Steps that are running get this long to end.
    pub steps: Duration,
    /// The box stays open this long at most. Then the answer is No.
    pub answer: Duration,
    /// Nobody reads the question in less time than this. A Yes that comes
    /// sooner was a key meant for another window and counts as No.
    pub reading: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            person: Duration::from_secs(3),
            steps: Duration::from_secs(3),
            answer: Duration::from_secs(30),
            reading: Duration::from_millis(700),
        }
    }
}

/// The text of the box. It says nothing about what is on the clipboard.
fn question(limited: bool, wait: Duration) -> String {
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
/// Yes only; it gets the title, the question and how long the box may stay.
pub fn answer(
    store: &LimitStore,
    desktop: &dyn Desktop,
    ask: &dyn Fn(&str, &str, Duration) -> bool,
    waits: &Waits,
    audit: Option<&Mutex<Audit>>,
) -> Value {
    match read(store, desktop, ask, waits, audit) {
        Ok(text) => shown(&text),
        Err(e) => failed(&e),
    }
}

fn read(
    store: &LimitStore,
    desktop: &dyn Desktop,
    ask: &dyn Fn(&str, &str, Duration) -> bool,
    waits: &Waits,
    audit: Option<&Mutex<Audit>>,
) -> Result<String> {
    // Nobody is asked where nothing could be read. The number tells nothing.
    desktop.clipboard_mark()?;
    may_ask(desktop, waits.person)?;
    let (mark, yes) = {
        let Some(_no_step_runs) = store.asking_within(waits.steps) else {
            return Err(Error::refused(
                "steps are running, and the question waits for them to end; ask again",
            ));
        };
        // Once more: the steps may have taken a while.
        may_ask(desktop, Duration::ZERO)?;
        let mark = desktop.clipboard_mark()?;
        let limited = store.allowed().is_limited();
        let opened = Instant::now();
        let yes = ask(
            QUESTION_TITLE,
            &question(limited, waits.answer),
            waits.answer,
        );
        (mark, yes && opened.elapsed() >= waits.reading)
    };
    if let Some(audit) = audit {
        let answer = if yes { "yes" } else { "no" };
        audit
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .note(json!({ "clipboard": "ask", "answer": answer }));
    }
    if !yes {
        return Err(Error::refused(NO));
    }
    // The stop key works while the box is open.
    going_on(desktop)?;
    desktop.clipboard_text(mark)
}

fn going_on(desktop: &dyn Desktop) -> Result<()> {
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

/// May the box open now? The person gets `wait` to pause.
fn may_ask(desktop: &dyn Desktop, wait: Duration) -> Result<()> {
    let begun = Instant::now();
    loop {
        going_on(desktop)?;
        if desktop.status().state != RunState::Paused {
            return Ok(());
        }
        if begun.elapsed() >= wait {
            return Err(Error::new(
                ErrorCode::Paused,
                "the person is using the mouse or keyboard, so the question did not open; ask again in a moment",
            ));
        }
        std::thread::sleep(LOOK);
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
        reading: Duration::ZERO,
    };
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

    fn yes(_: &str, _: &str, _: Duration) -> bool {
        true
    }

    fn never(_: &str, _: &str, _: Duration) -> bool {
        panic!("nobody should have been asked")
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
            true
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
                &|_, _, _| false,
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
            true
        };
        let v = answer(&unlimited(), &desktop, &ask, &QUICK, None);
        assert_eq!(code(&v), "refused");
        assert!(!v.to_string().contains("s3cret"), "{v}");
    }

    #[test]
    fn a_yes_sooner_than_anyone_can_read_counts_as_a_no() {
        let desktop = desktop(Copied::Text(SECRET.into()));
        let waits = Waits {
            reading: Duration::from_millis(200),
            ..QUICK
        };
        let v = answer(&unlimited(), &desktop, &yes, &waits, None);
        assert_eq!(code(&v), "refused");
        let read_first = |_: &str, _: &str, _: Duration| {
            std::thread::sleep(waits.reading);
            true
        };
        let v = answer(&unlimited(), &desktop, &read_first, &waits, None);
        assert_eq!(v["isError"], false, "{v}");
        assert!(Waits::default().reading >= Duration::from_millis(500));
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
            true
        };
        for ask in [&ask as &dyn Fn(&str, &str, Duration) -> bool, &never] {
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
            true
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
            asked.borrow().len() > 2
        };
        let once = || answer(&store, &desktop, &ask, &QUICK, None);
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
            &(|_: &str, _: &str, _: Duration| false) as &dyn Fn(&str, &str, Duration) -> bool,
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
                // The time, and nothing else.
                assert_eq!(line.as_object().unwrap().len(), 3, "{line}");
                assert_eq!(line["clipboard"], "ask");
            })
            .map(|line| line["answer"].clone())
            .collect();
        assert_eq!(answers, ["no", "yes"]);
        assert!(!log.contains("s3cret"), "{log}");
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
