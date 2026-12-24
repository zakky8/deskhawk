//! The question before a risky press, on the pretend desktop: what is asked
//! about, that nothing is pressed without a Yes, and who can turn it off.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use deskhawk_core::{
    Bounds, Change, Effect, Element, ElementColors, ErrorCode, FindHit, Look, LookTarget,
    MouseButton, Query, Rect, SeeOptions, Snapshot, Status, StepResult, Target, WaitResult,
    WaitUntil, WindowSel,
};

use super::*;
use crate::fake::{FakeDesktop, EDITOR_ID, NOTES_ID};
use crate::limit::{lines_of, Limited, QUESTION_LINES};
use crate::presence::acting_as;

const QUICK: Waits = Waits {
    person: Duration::from_millis(60),
    steps: Duration::from_millis(600),
    answer: Duration::from_millis(80),
};

/// A folder under `target` that no other test has, also one with this name.
fn scratch(name: &str) -> PathBuf {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("tmp")
        .join(format!(
            "deskhawk-unit-confirm-{name}-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::SeqCst)
        ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// A host with the question turned on. The Notes window has a button "Send"
/// where it had "Save", and the menu File of the Editor has "Send Now".
struct Trial {
    desktop: Arc<FakeDesktop>,
    store: Arc<LimitStore>,
    limited: Arc<Limited>,
    /// The text of every box that opened.
    asked: Arc<Mutex<Vec<String>>>,
    audit: PathBuf,
    dir: PathBuf,
}

/// The names that must never leave the box: not in a reply, not in the log.
const TITLE: &str = "Letter to Ada";

impl Trial {
    fn new(name: &str, answer: impl Fn(&FakeDesktop) -> Answer + Send + Sync + 'static) -> Self {
        let trial = Self::off(name, answer);
        assert_eq!(trial.store.confirm.save(true), Ok(true));
        trial
    }

    fn off(name: &str, answer: impl Fn(&FakeDesktop) -> Answer + Send + Sync + 'static) -> Self {
        Self::off_with(name, answer, QUICK)
    }

    /// As `off`, with other waiting times.
    fn off_with(
        name: &str,
        answer: impl Fn(&FakeDesktop) -> Answer + Send + Sync + 'static,
        waits: Waits,
    ) -> Self {
        let answer = move |desktop: &FakeDesktop, time| {
            assert_eq!(time, QUICK.answer);
            answer(desktop)
        };
        Self::off_timed(name, answer, waits)
    }

    /// As `off_with`, and `answer` gets the time that the box has too.
    fn off_timed(
        name: &str,
        answer: impl Fn(&FakeDesktop, Duration) -> Answer + Send + Sync + 'static,
        waits: Waits,
    ) -> Self {
        let dir = scratch(name);
        let desktop = Arc::new(FakeDesktop::new());
        desktop.alter("e12", |e| {
            e.name = "Send".into();
            e.actions = ["invoke", "toggle", "select", "expand"]
                .map(String::from)
                .to_vec();
        });
        desktop.alter("e25", |e| e.name = "Send Now".into());
        desktop.title(NOTES_ID, TITLE);
        desktop.give_keyboard("e12");
        let store = Arc::new(LimitStore::new(Some(dir.join("state")), None));
        let audit = dir.join("audit");
        store.log_to(Arc::new(Mutex::new(Audit::at(audit.clone()))));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (seen, scene) = (asked.clone(), desktop.clone());
        let ask: TimedAsk = Arc::new(move |title, text, wait| {
            assert_eq!(title, PRESS_TITLE);
            seen.lock().unwrap().push(text.to_string());
            answer(&scene, wait)
        });
        store.confirm.ask_with(ask, waits);
        let limited = Arc::new(Limited::new(desktop.clone(), store.clone(), false));
        // The refs are known, as after a `see`.
        for window in [EDITOR_ID, NOTES_ID] {
            limited.see(&WindowSel::Id(window), &whole()).unwrap();
        }
        Self {
            desktop,
            store,
            limited,
            asked,
            audit,
            dir,
        }
    }

    /// Send a step as the agent "tester".
    fn act(&self, step: Step) -> StepResult {
        let mut results = acting_as("tester", || self.limited.act_raw(&[step], true));
        assert_eq!(results.len(), 1);
        results.remove(0)
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }

    /// The lines of the audit log.
    fn log(&self) -> Vec<Value> {
        let Ok(days) = fs::read_dir(&self.audit) else {
            return Vec::new();
        };
        let text: String = days
            .map(|day| fs::read_to_string(day.unwrap().path()).unwrap())
            .collect();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn whole() -> SeeOptions {
    SeeOptions {
        scope: deskhawk_core::Scope::All,
        max: 1000,
        offscreen: true,
    }
}

fn never(_: &FakeDesktop) -> Answer {
    panic!("nobody should have been asked")
}

fn yes(_: &FakeDesktop) -> Answer {
    Ok(true)
}

/// A caller that stays, and a channel that hears each look whether it is still
/// there. The question looks right before it waits for the person, so the first
/// look says that the step has got that far.
fn staying() -> (Gone, std::sync::mpsc::Receiver<()>) {
    let (looks, looked) = std::sync::mpsc::channel();
    let here: Gone = Arc::new(move || {
        let _ = looks.send(());
        false
    });
    (here, looked)
}

fn invoke(r: &str) -> Step {
    Step::Invoke { target: r.into() }
}

fn click(target: Target) -> Step {
    Step::Click {
        target,
        button: MouseButton::Left,
        count: 1,
        with: String::new(),
    }
}

fn key(chord: &str) -> Step {
    Step::Key {
        chord: chord.into(),
    }
}

fn typed(text: &str) -> Step {
    Step::Type {
        text: text.into(),
        into: None,
    }
}

fn typed_into(r: &str, text: &str) -> Step {
    Step::Type {
        text: text.into(),
        into: Some(r.into()),
    }
}

fn drag(from: Target, to: Target) -> Step {
    Step::Drag {
        from,
        to,
        via: Vec::new(),
        button: MouseButton::Left,
    }
}

/// A point on the button "Send" of the trial.
const SEND: Target = Target::Point { x: 970, y: 560 };

fn menu(path: &[&str]) -> Step {
    Step::Menu {
        window: WindowSel::Id(EDITOR_ID),
        path: path.iter().map(|name| name.to_string()).collect(),
    }
}

/// Every step that presses the "Send" of the trial, one of each kind.
fn sends() -> Vec<Step> {
    let on = |r: &str| Target::Ref(r.into());
    vec![
        invoke("e12"),
        click(on("e12")),
        Step::Click {
            target: on("e12"),
            button: MouseButton::Right,
            count: 2,
            with: "ctrl".into(),
        },
        Step::Toggle {
            target: "e12".into(),
            to: None,
        },
        Step::Select {
            target: "e12".into(),
        },
        // Without an action of that name some engines press the control.
        Step::Expand {
            target: "e12".into(),
            open: true,
        },
        Step::Expand {
            target: "e12".into(),
            open: false,
        },
        menu(&["File", "Send Now"]),
        // The path can name the item by a part of its name.
        menu(&["File", "Now"]),
        key("enter"),
        key("Return"),
        key(" SPACE "),
        key("ctrl+enter"),
        Step::Hold {
            chord: "space".into(),
            ms: 60,
        },
        click(SEND),
        Step::Click {
            target: SEND,
            button: MouseButton::Middle,
            count: 2,
            with: "shift".into(),
        },
        // A drag that ends on the button it began on is a click.
        drag(SEND, SEND),
        drag(on("e12"), on("e12")),
        drag(SEND, on("e12")),
        Step::Drag {
            from: on("e12"),
            to: Target::Point { x: 1030, y: 570 },
            via: vec![(1400, 300)],
            button: MouseButton::Right,
        },
        typed("\n"),
        typed(" "),
        typed("Dear Ada,\r\nyours"),
        // What comes before a Tab goes to the button too.
        typed("\n\thello"),
        typed_into("e12", "\n"),
        typed_into("e12", "a b"),
    ]
}

/// Nothing was pressed, and the reply says so as it should.
fn assert_not_pressed(trial: &Trial, result: &StepResult, code: ErrorCode, says: &str) {
    let what = &result.step;
    assert_eq!(trial.desktop.take_done(), [""; 0], "{what}");
    assert_eq!(result.effect, Effect::Refused, "{what}: {}", result.detail);
    assert_eq!(result.error, Some(code), "{what}: {}", result.detail);
    assert!(result.detail.starts_with("not pressed: "), "{result:?}");
    assert!(result.detail.contains(says), "{result:?}");
    // The word is one of our list. What the app wrote is not in the reply.
    assert!(result
        .detail
        .ends_with("(by its name this control sends something: \"send\")"));
    assert!(!result.detail.contains(TITLE), "{result:?}");
    assert!(result.detail.chars().count() <= crate::format::DETAIL_MAX);
}

// ------------------------------------------------ nothing without a Yes

#[test]
fn a_no_presses_nothing() {
    let trial = Trial::new("no", |_| Ok(false));
    for step in sends() {
        // The step on a menu gave it to the Editor.
        trial.desktop.give_keyboard("e12");
        trial.store.pace.forget();
        let result = trial.act(step);
        assert_eq!(trial.asked().len(), 1, "{}", result.step);
        assert_not_pressed(
            &trial,
            &result,
            ErrorCode::Refused,
            "the person at the PC did not say Yes",
        );
    }
}

/// The box closes by itself, which is a No. How long that takes is told to it,
/// and `Trial` looks that it is.
#[test]
fn no_answer_in_time_presses_nothing() {
    let trial = Trial::new("no-answer", |_| {
        std::thread::sleep(QUICK.answer);
        Ok(false)
    });
    for step in sends() {
        // The step on a menu gave it to the Editor.
        trial.desktop.give_keyboard("e12");
        trial.store.pace.forget();
        let begun = Instant::now();
        let result = trial.act(step);
        assert!(begun.elapsed() >= QUICK.answer);
        assert_not_pressed(
            &trial,
            &result,
            ErrorCode::Refused,
            "the person at the PC did not say Yes",
        );
    }
}

#[test]
fn no_box_presses_nothing_and_is_not_called_a_no() {
    let trial = Trial::new("no-box", |_| Err("no desktop".into()));
    for step in sends() {
        // The step on a menu gave it to the Editor.
        trial.desktop.give_keyboard("e12");
        let result = trial.act(step);
        assert_not_pressed(
            &trial,
            &result,
            ErrorCode::Refused,
            "the person at the PC could not be asked: no desktop",
        );
        assert!(!result.detail.contains("did not say Yes"), "{result:?}");
    }
    // Nobody saw the question, so the next caller does not have to wait.
    assert_eq!(trial.store.pace.may_ask(PRESS_TITLE), Ok(()));
}

/// Without an engine host nobody can be asked.
#[test]
fn without_a_host_nothing_risky_is_pressed() {
    let trial = Trial::new("no-host", never);
    let store = Arc::new(LimitStore::new(Some(trial.dir.join("state")), None));
    let limited = Limited::new(trial.desktop.clone(), store, false);
    limited.see(&WindowSel::Id(NOTES_ID), &whole()).unwrap();
    let result = limited.act_raw(&[invoke("e12")], true).remove(0);
    assert_not_pressed(
        &trial,
        &result,
        ErrorCode::Refused,
        "could not be asked: without an engine host there is nobody to ask",
    );
}

#[test]
fn while_the_engine_is_stopped_nobody_is_asked_and_nothing_is_pressed() {
    for step in sends() {
        let trial = Trial::new("stopped", never);
        trial.desktop.stop("stop key");
        let result = trial.act(step);
        assert_eq!(trial.desktop.take_done(), [""; 0], "{}", result.step);
        assert_eq!(result.effect, Effect::Refused);
        assert_eq!(result.error, Some(ErrorCode::Stopped));
    }
}

/// The stop key while the question waits for the person to pause.
#[test]
fn a_stop_before_the_box_opens_means_that_it_does_not_open() {
    // The person gets ten seconds to pause here, not the 60 ms of the other
    // tests, so that the stop comes while this waits, however late the thread
    // below gets its turn.
    let patient = Waits {
        person: Duration::from_secs(10),
        ..QUICK
    };
    let trial = Trial::off_with("stopped-before", never, patient);
    assert_eq!(trial.store.confirm.save(true), Ok(true));
    trial.desktop.busy_for(Duration::from_secs(60));
    let desktop = trial.desktop.clone();
    // A stop before the step has got to the question would be another refusal,
    // the engine's own.
    let (here, looked) = staying();
    let stops = std::thread::spawn(move || {
        looked.recv_timeout(patient.person).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        desktop.stop("stop key");
    });
    let begun = Instant::now();
    let result = act_for(&trial, &here, invoke("e12"));
    stops.join().unwrap();
    assert!(
        begun.elapsed() < patient.person,
        "the stop ends the wait, the person's time does not"
    );
    assert_not_pressed(&trial, &result, ErrorCode::Stopped, "the engine is stopped");
}

#[test]
fn a_yes_presses_nothing_once_the_engine_was_stopped() {
    for step in sends() {
        let trial = Trial::new("stopped-meanwhile", |desktop| {
            desktop.stop("stop key");
            Ok(true)
        });
        let result = trial.act(step);
        assert_eq!(trial.asked().len(), 1);
        assert_not_pressed(
            &trial,
            &result,
            ErrorCode::Stopped,
            "the engine is stopped (stop key)",
        );
    }
}

#[test]
fn while_the_person_is_active_nobody_is_asked_and_nothing_is_pressed() {
    let trial = Trial::new("active", never);
    trial.desktop.busy_for(Duration::from_secs(60));
    // The menu step is not even looked at then: the engine refuses it itself.
    for step in sends()
        .into_iter()
        .filter(|step| !matches!(step, Step::Menu { .. }))
    {
        let begun = Instant::now();
        let result = trial.act(step);
        assert!(begun.elapsed() >= QUICK.person, "it waits for a pause");
        assert_not_pressed(
            &trial,
            &result,
            ErrorCode::Paused,
            "the person is using the mouse or keyboard, so the question did not open",
        );
    }
    let result = trial.act(menu(&["File", "Send Now"]));
    assert_eq!(trial.desktop.take_done(), [""; 0]);
    assert_eq!(result.error, Some(ErrorCode::Paused), "{}", result.detail);
}

/// The wait is worth it: a pause in time opens the box.
#[test]
fn a_person_who_pauses_in_time_is_asked() {
    let patient = Waits {
        person: Duration::from_secs(10),
        ..QUICK
    };
    let trial = Trial::off_with("pauses", yes, patient);
    assert_eq!(trial.store.confirm.save(true), Ok(true));
    // The 30 ms begin when the question is about to wait: at the first look
    // for the caller.
    let (desktop, looks) = (trial.desktop.clone(), AtomicUsize::new(0));
    let here: Gone = Arc::new(move || {
        if looks.fetch_add(1, Ordering::SeqCst) == 0 {
            desktop.busy_for(Duration::from_millis(30));
        }
        false
    });
    let result = act_for(&trial, &here, invoke("e12"));
    assert_eq!(trial.asked().len(), 1, "{}", result.detail);
    assert_eq!(trial.desktop.take_done(), ["invoke e12"]);
    // The host waits as long as for a wider limit.
    assert_eq!(Waits::default().person, Duration::from_secs(3));
}

fn act_for(trial: &Trial, left: &Gone, step: Step) -> StepResult {
    for_caller(left, || trial.act(step))
}

#[test]
fn for_a_caller_that_left_nobody_is_asked_and_nothing_is_pressed() {
    let trial = Trial::new("gone", never);
    let before = trial.log().len();
    for step in sends() {
        // The step on a menu gave it to the Editor.
        trial.desktop.give_keyboard("e12");
        let result = act_for(&trial, &(Arc::new(|| true) as Gone), step);
        assert_not_pressed(
            &trial,
            &result,
            ErrorCode::Refused,
            "the caller left before",
        );
    }
    // Gone while the question waits for a step to end: there at the first
    // look only.
    let looks = Arc::new(AtomicUsize::new(0));
    let seen = looks.clone();
    let left: Gone = Arc::new(move || seen.fetch_add(1, Ordering::SeqCst) > 0);
    let result = act_for(&trial, &left, invoke("e12"));
    assert_not_pressed(
        &trial,
        &result,
        ErrorCode::Refused,
        "the caller left before",
    );
    assert_eq!(looks.load(Ordering::SeqCst), 2);
    // Nothing is on record of it, and the next caller is asked at once.
    assert_eq!(trial.log().len(), before);
    assert_eq!(trial.store.pace.may_ask(PRESS_TITLE), Ok(()));
}

#[test]
fn a_yes_presses_nothing_for_a_caller_that_left_meanwhile() {
    let left = Arc::new(AtomicBool::new(false));
    let leaves = left.clone();
    let trial = Trial::new("gone-meanwhile", move |_| {
        leaves.store(true, Ordering::SeqCst);
        Ok(true)
    });
    for step in sends() {
        left.store(false, Ordering::SeqCst);
        trial.desktop.give_keyboard("e12");
        trial.store.pace.forget();
        let has_left = left.clone();
        let gone: Gone = Arc::new(move || has_left.load(Ordering::SeqCst));
        let result = act_for(&trial, &gone, step);
        assert_eq!(trial.asked().len(), 1);
        assert_not_pressed(
            &trial,
            &result,
            ErrorCode::Refused,
            "the caller left while the question was open",
        );
    }
    // Another call on the same thread has a caller of its own.
    assert!(!caller_left());
}

// ------------------------------------------------------------------- a Yes

#[test]
fn a_yes_presses_that_one_control_one_time() {
    let trial = Trial::new("yes", yes);
    for step in sends() {
        for _ in 0..2 {
            trial.store.pace.forget();
            // The step on a menu has given the keyboard to the Editor.
            trial.desktop.give_keyboard("e12");
            trial.desktop.title(EDITOR_ID, "Fake Editor");
            let result = trial.act(step.clone());
            assert_eq!(trial.asked().len(), 1, "every press is asked about");
            assert!(result.error.is_none(), "{result:?}");
            let done = trial.desktop.take_done();
            assert_eq!(done.len(), 1, "{done:?}");
            match step {
                Step::Menu { .. } => assert_eq!(done, ["e25"]),
                _ => assert_eq!(done[0], result.step),
            }
        }
    }
}

#[test]
fn while_it_is_off_every_step_goes_to_the_engine_as_before() {
    let trial = Trial::off("off", never);
    for step in sends() {
        trial.desktop.give_keyboard("e12");
        let result = trial.act(step.clone());
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(trial.desktop.take_done().len(), 1);
        assert_eq!(trial.desktop.got().last(), Some(&step), "as it was given");
    }
    assert_eq!(trial.log(), [Value::Null; 0]);
}

/// What the box showed is what the Yes was for.
#[test]
fn a_control_that_changed_while_the_box_was_open_is_not_pressed() {
    type Change = fn(&FakeDesktop);
    let changes: [(&str, Change); 5] = [
        ("another name", |d| {
            d.alter("e12", |e| e.name = "Send to all".into())
        }),
        ("a harmless name", |d| {
            d.alter("e12", |e| e.name = "Undo".into())
        }),
        ("another role", |d| {
            d.alter("e12", |e| e.role = "link".into())
        }),
        ("another kind", |d| {
            d.alter("e12", |e| e.name = "Delete".into())
        }),
        ("another title", |d| d.title(NOTES_ID, "Letter to Bob")),
    ];
    for (what, change) in changes {
        let trial = Trial::new("changed", move |desktop| {
            change(desktop);
            Ok(true)
        });
        for step in [
            invoke("e12"),
            key("enter"),
            click(SEND),
            drag(SEND, SEND),
            typed("\n"),
        ] {
            trial.desktop.alter("e12", |e| {
                e.name = "Send".into();
                e.role = "button".into();
            });
            trial.desktop.title(NOTES_ID, TITLE);
            trial.store.pace.forget();
            let result = trial.act(step);
            assert_eq!(trial.desktop.take_done(), [""; 0], "{what}");
            assert_eq!(result.effect, Effect::Refused, "{what}");
            assert_eq!(result.error, Some(ErrorCode::StaleRef), "{what}");
            assert!(result.detail.contains("changed while"), "{result:?}");
            assert_eq!(trial.asked().len(), 1, "{what}: and not asked again");
        }
    }
    // The same for an item of a menu.
    let trial = Trial::new("changed-item", |desktop| {
        desktop.alter("e25", |e| e.name = "Send Now to All".into());
        Ok(true)
    });
    let result = trial.act(menu(&["File", "Send Now"]));
    assert_eq!(trial.desktop.take_done(), [""; 0]);
    assert_eq!(result.error, Some(ErrorCode::StaleRef), "{result:?}");
    assert_eq!(trial.asked().len(), 1);
    // And for one that is gone.
    let trial = Trial::new("changed-gone", |desktop| {
        desktop.remove("e12");
        Ok(true)
    });
    let result = trial.act(invoke("e12"));
    assert_eq!(trial.desktop.take_done(), [""; 0]);
    assert_eq!(result.error, Some(ErrorCode::StaleRef), "{result:?}");
}

/// After a Yes a menu step presses the item that the question named, or
/// nothing: not one with a harmless name either.
fn assert_that_item_or_none(name: &str, path: &[&str], change: fn(&FakeDesktop)) {
    let trial = Trial::new(name, move |desktop| {
        change(desktop);
        Ok(true)
    });
    let result = trial.act(menu(path));
    assert_eq!(trial.desktop.take_done(), [""; 0], "{result:?}");
    assert_eq!(result.effect, Effect::Refused, "{result:?}");
    assert_eq!(result.error, Some(ErrorCode::StaleRef), "{result:?}");
    assert!(result.detail.starts_with("not pressed: "), "{result:?}");
    assert!(result.detail.contains("changed while"), "{result:?}");
    let asked = trial.asked();
    assert_eq!(asked.len(), 1, "and not asked again");
    assert!(asked[0].contains("Send Now"), "{asked:?}");
}

#[test]
fn an_item_that_got_a_harmless_name_while_the_box_was_open_is_not_pressed() {
    // The path still fits it: once by all of its name, once by a part of it.
    assert_that_item_or_none("item-renamed", &["File", "Now"], |desktop| {
        desktop.alter("e25", |e| e.name = "Now".into());
    });
    assert_that_item_or_none("item-renamed-longer", &["File", "Now"], |desktop| {
        desktop.alter("e25", |e| e.name = "Not Now".into());
    });
}

#[test]
fn another_item_that_the_path_fits_after_the_yes_is_not_pressed() {
    assert_that_item_or_none("item-other", &["File", "Now"], |desktop| {
        desktop.alter("e25", |e| e.name = "Close Tab".into());
        desktop.alter("e22", |e| e.name = "New Now".into());
    });
}

/// The item is the last one of a path of three names. A Yes presses it once,
/// and a harmless one is pressed without a question.
#[test]
fn a_yes_presses_an_item_deep_in_a_menu_one_time() {
    let trial = Trial::new("item-deep", yes);
    let path = ["File", "Open Recent", "letter"];
    let result = trial.act(menu(&path));
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.desktop.take_done(), ["e24"]);
    assert_eq!(trial.asked().len(), 0);
    trial
        .desktop
        .alter("e24", |e| e.name = "Send letter".into());
    let result = trial.act(menu(&path));
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.desktop.take_done(), ["e24"]);
    assert_eq!(trial.asked().len(), 1);
}

/// The box had the keyboard. The window behind it can take a moment to have it
/// back, and until then no key goes out.
#[test]
fn a_key_waits_until_the_control_has_the_keyboard_back() {
    let first = AtomicBool::new(true);
    let trial = Trial::new("keyboard-back", move |desktop| {
        desktop.give_keyboard("e3");
        if first.swap(false, Ordering::SeqCst) {
            desktop.after_a_look(|desktop| desktop.give_keyboard("e12"));
        }
        Ok(true)
    });
    let result = trial.act(key("enter"));
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.desktop.take_done(), ["key enter"]);
    // One that never gets it back gets no key.
    trial.store.pace.forget();
    let result = trial.act(key("enter"));
    assert_eq!(result.error, Some(ErrorCode::StaleRef), "{result:?}");
    assert_eq!(trial.desktop.take_done(), [""; 0]);
}

/// The box can have been over the point. Until it is gone no click goes out,
/// also when the limit counts it as a window outside.
#[test]
fn a_click_at_a_point_waits_until_the_box_is_gone_from_there() {
    let waits = |step: &Step, limited: bool| {
        let first = AtomicBool::new(true);
        let trial = Trial::new("point-free", move |desktop| {
            desktop.place(EDITOR_ID, Rect::new(900, 500, 300, 200));
            if first.swap(false, Ordering::SeqCst) {
                desktop.after_a_look(|desktop| {
                    desktop.place(EDITOR_ID, Rect::new(100, 100, 300, 200));
                });
            }
            Ok(true)
        });
        if limited {
            let apps = BTreeSet::from(["fakenotes".to_string()]);
            trial.store.save(Some(&apps)).unwrap();
        }
        let result = trial.act(step.clone());
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(trial.desktop.take_done(), [result.step]);
        // While something stays there, nothing is clicked.
        trial.store.pace.forget();
        let result = trial.act(step.clone());
        assert!(result.error.is_some(), "{result:?}");
        assert_eq!(trial.desktop.take_done(), [""; 0]);
    };
    // Side by side, because each waits for a whole second in the end.
    std::thread::scope(|scope| {
        for step in [click(SEND), drag(SEND, SEND)] {
            for limited in [false, true] {
                let step = step.clone();
                scope.spawn(move || waits(&step, limited));
            }
        }
    });
}

/// The same for a text that goes to whatever has the keyboard.
#[test]
fn a_text_waits_until_the_control_has_the_keyboard_back() {
    let trial = Trial::new("text-back", |desktop| {
        desktop.give_keyboard("e3");
        desktop.after_a_look(|desktop| desktop.give_keyboard("e12"));
        Ok(true)
    });
    let result = trial.act(typed("\n"));
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.desktop.take_done().len(), 1);
    assert_eq!(trial.desktop.front(), Some(NOTES_ID), "it did not wait");
}

// ------------------------------------------------ what changes in the wait

/// A button "Delete" over the button "Send" of the trial, not inside it.
fn delete_over_send() -> Element {
    control("e50", "button", "Delete", 1, Rect::new(960, 550, 80, 30))
}

/// The step was looked at, and then the engine waited: for the person to
/// pause, for its turn, for the watcher.
#[test]
fn a_risky_control_that_comes_while_a_step_waits_is_asked_about_first() {
    type Change = fn(&FakeDesktop);
    // Each step begins where nothing is risky.
    let keyboard: Change = |d| d.give_keyboard("e12");
    let name: Change = |d| d.alter("e12", |e| e.name = "Send".into());
    let over: Change = |d| d.add(NOTES_ID, delete_over_send());
    let on = || Target::Ref("e12".into());
    let hold = Step::Hold {
        chord: "enter".into(),
        ms: 60,
    };
    let toggle = Step::Toggle {
        target: "e12".into(),
        to: None,
    };
    let select = Step::Select {
        target: "e12".into(),
    };
    let expand = |open| Step::Expand {
        target: "e12".into(),
        open,
    };
    let with_ctrl = Step::Click {
        target: SEND,
        button: MouseButton::Left,
        count: 1,
        with: "ctrl".into(),
    };
    for (what, step, change) in [
        ("key", key("enter"), keyboard),
        ("hold", hold, keyboard),
        ("text", typed("\n"), keyboard),
        ("text into", typed_into("e12", "\n"), name),
        ("click on a point", click(SEND), over),
        ("click with ctrl", with_ctrl, over),
        ("click on a ref", click(on()), name),
        ("drag between points", drag(SEND, SEND), over),
        ("drag between refs", drag(on(), on()), name),
        ("invoke", invoke("e12"), name),
        ("toggle", toggle, name),
        ("select", select, name),
        ("expand", expand(true), name),
        ("collapse", expand(false), name),
    ] {
        for says_yes in [false, true] {
            let trial = Trial::new("waits", move |_| Ok(says_yes));
            // For a key the risky control is there before, without the keyboard.
            if !["key", "hold", "text"].contains(&what) {
                trial.desktop.alter("e12", |e| e.name = "Save".into());
            }
            trial.desktop.give_keyboard("e11");
            trial.desktop.while_it_waits(change);
            let result = trial.act(step.clone());
            assert_eq!(trial.asked().len(), 1, "{what}: {result:?}");
            let done = trial.desktop.take_done();
            if says_yes {
                assert!(result.error.is_none(), "{what}: {result:?}");
                assert_eq!(done, [result.step], "{what}: pressed once");
            } else {
                assert_eq!(done, [""; 0], "{what}");
                assert_eq!(result.error, Some(ErrorCode::Refused), "{what}");
                assert!(result.detail.contains("did not say Yes"), "{result:?}");
            }
        }
    }
}

/// A Yes is for the control that the box named, also when the step has to wait
/// after it.
#[test]
fn after_a_yes_another_control_that_comes_while_the_step_waits_is_not_pressed() {
    type Change = fn(&FakeDesktop);
    let second: Change = |d| {
        d.add(NOTES_ID, control("e50", "button", "Delete", 1, FREE));
        d.give_keyboard("e50");
    };
    let harmless: Change = |d| d.give_keyboard("e11");
    let over: Change = |d| d.add(NOTES_ID, delete_over_send());
    let instead: Change = |d| {
        d.remove("e12");
        d.add(NOTES_ID, delete_over_send());
    };
    let gone: Change = |d| d.remove("e12");
    for (what, step, change) in [
        ("key, a risky one", key("enter"), second),
        ("key, a harmless one", key("enter"), harmless),
        ("text", typed("\n"), second),
        ("click, over it", click(SEND), over),
        ("click, instead", click(SEND), instead),
        ("click, gone", click(SEND), gone),
        ("drag, over it", drag(SEND, SEND), over),
        ("drag, instead", drag(SEND, SEND), instead),
        ("drag, gone", drag(SEND, SEND), gone),
    ] {
        let trial = Trial::new("waits-after", move |desktop| {
            desktop.while_it_waits(change);
            Ok(true)
        });
        let result = trial.act(step);
        assert_changed(&trial, &result, what);
    }
}

/// Another control at the place, while the box is open. The one that the box
/// named is still there.
#[test]
fn a_second_control_that_came_while_the_box_was_open_gets_no_press() {
    let row = Rect::new(1000, 200, 300, 60);
    let middle = Rect::new(1120, 215, 60, 30);
    let point = || Target::Point { x: 1150, y: 230 };
    let on = || Target::Ref("e50".into());
    for (what, step, role, depth) in [
        ("over it, a click", click(point()), "button", 1),
        ("in it, a click on the ref", click(on()), "button", 2),
        ("over it, a drag", drag(point(), point()), "button", 1),
        ("an item, a drag", drag(point(), point()), "menuitem", 1),
    ] {
        for name in ["Like", "Delete"] {
            let second = control("e51", role, name, depth, middle);
            let trial = Trial::new("second", move |desktop| {
                desktop.add(NOTES_ID, second.clone());
                Ok(true)
            });
            let link = control("e50", "link", "Send to Ada", 1, row);
            trial.desktop.add(NOTES_ID, link);
            let _ = trial.limited.see(&WindowSel::Id(NOTES_ID), &whole());
            let result = trial.act(step.clone());
            assert_changed(&trial, &result, what);
        }
    }
}

/// A drag goes down at one end and lets go at the other, so what comes over one
/// of them alone counts too.
#[test]
fn a_control_that_comes_over_one_end_of_a_drag_after_a_yes_stops_it() {
    let row = Rect::new(1000, 200, 300, 60);
    let from = Rect::new(1005, 215, 40, 30);
    let to = Rect::new(1130, 215, 40, 30);
    let link = || control("e50", "link", "Send to Ada", 1, row);
    let way = |x: i32| {
        drag(
            Target::Point { x, y: 230 },
            Target::Point { x: 1150, y: 230 },
        )
    };
    for over in [from, to] {
        for name in ["Like", "Delete"] {
            let second = control("e51", "button", name, 1, over);
            for waits in [false, true] {
                let what = format!("{name} at {}, in the wait: {waits}", over.x);
                let comes = second.clone();
                let trial = Trial::new("one-end", move |desktop| {
                    let comes = comes.clone();
                    let add = move |d: &FakeDesktop| d.add(NOTES_ID, comes.clone());
                    if waits {
                        desktop.while_it_waits(add);
                    } else {
                        add(desktop);
                    }
                    Ok(true)
                });
                trial.desktop.add(NOTES_ID, link());
                let result = trial.act(way(1020));
                assert_changed(&trial, &result, &what);
            }
            // One that was there all the time stops nothing.
            let trial = Trial::new("one-end-same", yes);
            trial.desktop.add(NOTES_ID, link());
            trial.desktop.add(NOTES_ID, second);
            let result = trial.act(way(1020));
            assert!(result.error.is_none(), "{result:?}");
            assert_eq!(trial.asked().len(), 1);
            assert_eq!(trial.desktop.take_done(), [result.step]);
        }
    }
}

/// Without a mouse the engine of Linux does a click on a ref with the
/// control's own action, and asks about that action right before it.
#[test]
fn a_click_done_with_the_controls_own_action_is_looked_at_once_more() {
    let on = || click(Target::Ref("e12".into()));
    let own: Way = |desktop, step, bounds| {
        let Step::Click {
            target: Target::Ref(r),
            ..
        } = step
        else {
            panic!("only a click on a ref: {step:?}")
        };
        desktop.act_within(&invoke(r), bounds)
    };
    let limited = |trial: &Trial| {
        let odd = Odd {
            inner: trial.desktop.clone(),
            unread: AtomicBool::new(false),
            unplaced: AtomicBool::new(false),
            cut: Mutex::new(None),
            way: own,
        };
        let limited = Limited::new(Arc::new(odd), trial.store.clone(), false);
        limited.see(&WindowSel::Id(NOTES_ID), &whole()).unwrap();
        limited
    };
    // It gets the risky name while the step is on its way.
    for says_yes in [false, true] {
        let trial = Trial::new("own-action", move |_| Ok(says_yes));
        trial.desktop.alter("e12", |e| e.name = "Save".into());
        let limited = limited(&trial);
        trial
            .desktop
            .while_it_waits(|d| d.alter("e12", |e| e.name = "Send".into()));
        let result = limited.act_raw(&[on()], true).remove(0);
        assert_eq!(trial.asked().len(), 1, "{result:?}");
        assert_eq!(result.error.is_none(), says_yes, "{result:?}");
        assert_eq!(trial.desktop.take_done().len(), usize::from(says_yes));
    }
    // It gets another name after the Yes.
    let trial = Trial::new("own-action-after", |desktop| {
        desktop.while_it_waits(|d| d.alter("e12", |e| e.name = "Delete".into()));
        Ok(true)
    });
    let result = limited(&trial).act_raw(&[on()], true).remove(0);
    assert_changed(&trial, &result, "own action");
    // Nothing changes: one question and one press.
    let trial = Trial::new("own-action-same", yes);
    let result = limited(&trial).act_raw(&[on()], true).remove(0);
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.asked().len(), 1);
    assert_eq!(trial.desktop.take_done().len(), 1);
}

/// On Windows the engine asks about a click itself while it is in doubt where
/// the control is, and goes on to the click when the answer is no. So nothing
/// is looked at then: a refusal there would run the step a second time.
#[test]
fn a_click_that_goes_on_after_a_no_on_the_way_runs_once() {
    let trial = Trial::new("goes-on", never);
    trial.desktop.alter("e12", |e| e.name = "Save".into());
    let odd = Odd {
        inner: trial.desktop.clone(),
        unread: AtomicBool::new(false),
        unplaced: AtomicBool::new(false),
        cut: Mutex::new(None),
        way: |desktop, step, bounds| {
            desktop.alter("e12", |e| e.name = "Send".into());
            let _ = bounds.step(step);
            desktop.alter("e12", |e| e.name = "Save".into());
            desktop.act_within(step, bounds)
        },
    };
    let limited = Limited::new(Arc::new(odd), trial.store.clone(), false);
    limited.see(&WindowSel::Id(NOTES_ID), &whole()).unwrap();
    let on = click(Target::Ref("e12".into()));
    let result = limited.act_raw(&[on], true).remove(0);
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.desktop.take_done(), [result.step]);
}

/// A place in the Notes window with nothing on it.
const FREE: Rect = Rect {
    x: 1000,
    y: 200,
    w: 90,
    h: 30,
};

/// One question, a Yes, and then nothing was pressed because of a change.
fn assert_changed(trial: &Trial, result: &StepResult, what: &str) {
    assert_eq!(trial.desktop.take_done(), [""; 0], "{what}");
    assert_eq!(result.effect, Effect::Refused, "{what}: {result:?}");
    assert_eq!(result.error, Some(ErrorCode::StaleRef), "{what}");
    assert!(result.detail.contains("changed while"), "{result:?}");
    assert_eq!(trial.asked().len(), 1, "{what}: and not asked again");
}

/// While the keys or the button are down nothing is looked at: the press is
/// out by then, and a second question could only lead to a second press.
#[test]
fn what_comes_while_keys_or_button_are_down_leads_to_no_second_press() {
    let hold = Step::Hold {
        chord: "enter".into(),
        ms: 60,
    };
    for step in [hold, drag(SEND, SEND)] {
        let trial = Trial::new("down", never);
        trial.desktop.alter("e12", |e| e.name = "Save".into());
        trial.desktop.midway(|desktop| {
            desktop.add(NOTES_ID, delete_over_send());
            desktop.give_keyboard("e50");
        });
        let result = trial.act(step);
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(trial.desktop.take_done(), [result.step]);
    }
}

/// While nothing changes there is one question and one press, and a harmless
/// step has none. With the option off no window is read for it.
#[test]
fn the_look_before_the_press_asks_nothing_new_and_is_not_there_while_it_is_off() {
    let steps = || {
        let menus = |step: &Step| matches!(step, Step::Menu { .. });
        sends().into_iter().filter(move |step| !menus(step))
    };
    let on = Trial::new("same", yes);
    let off = Trial::off("no-look", never);
    for (trial, asks) in [(&on, true), (&off, false)] {
        for step in steps() {
            trial.store.pace.forget();
            trial.desktop.take_reads();
            let result = trial.act(step);
            assert!(result.error.is_none(), "{result:?}");
            assert_eq!(trial.desktop.take_done().len(), 1, "{result:?}");
            assert_eq!(trial.asked().len(), usize::from(asks), "{result:?}");
            assert_eq!(trial.desktop.take_reads() > 0, asks, "{result:?}");
        }
    }
    let calm = Trial::new("calm", never);
    calm.desktop.alter("e12", |e| e.name = "Save".into());
    for step in steps() {
        let result = calm.act(step);
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(calm.desktop.take_done(), [result.step]);
    }
}

// ------------------------------------------------------- what is asked about

#[test]
fn what_is_not_risky_or_not_looked_at_is_not_asked_about() {
    let trial = Trial::new("harmless", never);
    let desktop = &trial.desktop;
    // A text and a field that say "Send".
    desktop.alter("e2", |e| e.name = "Send".into());
    desktop.alter("e3", |e| {
        e.name = "Send".into();
        e.actions = vec!["set".into(), "invoke".into()];
    });
    let on = |r: &str| Target::Ref(r.into());
    let steps = [
        invoke("e1"),
        click(on("e2")),
        click(on("e3")),
        Step::Hover { target: on("e12") },
        Step::Hover { target: SEND },
        // A drag away from the button, and one onto it.
        drag(SEND, Target::Point { x: 1400, y: 300 }),
        drag(on("e12"), on("e11")),
        drag(on("e11"), on("e12")),
        drag(Target::Point { x: 1400, y: 300 }, SEND),
        drag(Target::Point { x: 5000, y: 5000 }, SEND),
        drag(SEND, Target::Point { x: 5000, y: 5000 }),
        // Other keys, and text without a space or a line break, whatever has
        // the keyboard.
        key("tab"),
        key("a"),
        key("ctrl+s"),
        typed("hello"),
        typed("hello\tthere"),
        typed_into("e12", "hello"),
        menu(&["File", "New"]),
    ];
    for step in steps {
        desktop.give_keyboard("e12");
        let result = trial.act(step);
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(desktop.take_done().len(), 1, "{result:?}");
    }
    // Enter, and a text, where a control that is not risky has the keyboard.
    // For a step that names its control it does not matter which one has it.
    for (has_it, step) in [
        ("e3", key("enter")),
        ("e3", typed("Dear Ada,\nyours")),
        ("e12", typed_into("e3", "Dear Ada,\nyours")),
        ("e12", typed_into("e11", "Dear Ada,\nyours")),
    ] {
        desktop.give_keyboard(has_it);
        let result = trial.act(step);
        assert!(result.error.is_none(), "{result:?}");
    }
}

/// `type --into` gives the keyboard to its control first, so that one counts.
#[test]
fn a_text_for_a_risky_control_is_asked_about_wherever_the_keyboard_is() {
    let trial = Trial::new("into", |_| Ok(false));
    for has_it in ["e11", "e3"] {
        trial.store.pace.forget();
        trial.desktop.give_keyboard(has_it);
        let result = trial.act(typed_into("e12", "\n"));
        assert_eq!(trial.asked().len(), 1);
        assert_not_pressed(&trial, &result, ErrorCode::Refused, "did not say Yes");
    }
}

/// A control of the Notes window, around or on the point [`SEND`].
fn control(r: &str, role: &str, name: &str, depth: u16, rect: Rect) -> Element {
    Element {
        r: r.into(),
        role: role.into(),
        name: name.into(),
        value: None,
        rect,
        depth,
        enabled: true,
        focused: false,
        offscreen: false,
        password: false,
        states: Vec::new(),
        actions: vec!["invoke".into()],
        aid: String::new(),
    }
}

/// What counts at a point is the control that a click there goes to.
#[test]
fn at_a_point_the_innermost_control_counts() {
    let trial = Trial::new("point", |_| Ok(false));
    let (row, on_it) = (Rect::new(1000, 200, 300, 60), Rect::new(1020, 210, 100, 30));
    // A link around a button, with a text in each.
    for added in [
        control("e50", "link", "Send to Ada", 1, row),
        control("e51", "button", "Like", 2, on_it),
        control("e52", "text", "Like", 3, on_it),
        control("e53", "text", "Ada", 2, Rect::new(1200, 210, 50, 30)),
        // Scrolled out of sight, and with no place at all.
        Element {
            offscreen: true,
            ..control("e54", "button", "Send", 1, Rect::new(1000, 300, 90, 30))
        },
        control("e55", "button", "Send", 1, Rect::new(1000, 400, 0, 0)),
        // A text and a field are no buttons.
        control("e56", "text", "Send", 1, Rect::new(1000, 450, 90, 30)),
        control("e57", "edit", "Send", 1, Rect::new(1100, 450, 90, 30)),
        // Two that lie over each other, and nothing says which is on top.
        control("e58", "button", "Send", 1, Rect::new(1300, 300, 90, 30)),
        control("e59", "button", "Cancel", 1, Rect::new(1300, 300, 90, 30)),
        control("e60", "button", "Cancel", 1, Rect::new(1300, 350, 90, 30)),
        control("e61", "button", "Send", 1, Rect::new(1300, 350, 90, 30)),
        // A text that reaches out of its button.
        control("e62", "button", "Send", 1, Rect::new(1000, 500, 50, 30)),
        control("e63", "text", "to all", 2, Rect::new(1050, 500, 60, 30)),
    ] {
        trial.desktop.add(NOTES_ID, added);
    }
    for (what, x, y, asks) in [
        ("the button in the link", 1030, 220, false),
        ("the link beside the button", 1150, 220, true),
        ("the text in the link", 1210, 220, true),
        ("out of sight", 1010, 310, false),
        ("no place", 1000, 400, false),
        ("a text", 1010, 460, false),
        ("a field", 1110, 460, false),
        ("under another", 1310, 310, true),
        ("over another", 1310, 360, true),
        ("the text beyond its button", 1070, 510, true),
        ("nothing in the window", 1500, 500, false),
        ("no window", 5000, 5000, false),
    ] {
        trial.store.pace.forget();
        let result = trial.act(click(Target::Point { x, y }));
        assert_eq!(trial.asked().len(), usize::from(asks), "{what}: {result:?}");
        if asks {
            assert_not_pressed(&trial, &result, ErrorCode::Refused, "did not say Yes");
        } else {
            assert!(result.error.is_none(), "{what}: {result:?}");
            assert_eq!(trial.desktop.take_done().len(), 1, "{what}");
        }
    }
}

/// Real input on a ref goes to its middle, and another control can be there.
#[test]
fn what_is_in_the_middle_of_a_ref_counts_too() {
    let trial = Trial::new("middle", |_| Ok(false));
    let (bar, mid) = (Rect::new(1000, 200, 300, 40), Rect::new(1120, 205, 60, 30));
    let hidden = |e: Element| Element {
        offscreen: true,
        ..e
    };
    for added in [
        control("e50", "group", "", 1, bar),
        control("e51", "button", "Send", 2, mid),
        control("e52", "group", "", 1, bar),
        control("e53", "button", "Like", 2, mid),
        // The button is in it, and not in the middle.
        control("e54", "group", "", 1, bar),
        control("e55", "button", "Send", 2, Rect::new(1000, 205, 60, 30)),
        // It has an action of its own as well.
        control("e56", "link", "Send to Ada", 1, bar),
        control("e57", "button", "Like", 2, mid),
        // Scrolled away, it comes into view with what is in it.
        hidden(control("e58", "group", "", 1, bar)),
        hidden(control("e59", "button", "Send", 2, mid)),
        // It is to be seen, and what is in its middle is not.
        control("e60", "group", "", 1, bar),
        hidden(control("e61", "button", "Send", 2, mid)),
        // The next one is beside it and not in it.
        control("e62", "group", "", 1, bar),
        control("e63", "button", "Send", 1, mid),
    ] {
        trial.desktop.add(NOTES_ID, added);
    }
    trial
        .limited
        .see(&WindowSel::Id(NOTES_ID), &whole())
        .unwrap();
    let on = |r: &str| Target::Ref(r.into());
    for (r, click_asks, drag_asks) in [
        ("e50", true, true),
        ("e52", false, false),
        ("e54", false, false),
        // A drag has no action of the control in its place.
        ("e56", true, false),
        ("e58", true, true),
        ("e60", false, false),
        ("e62", false, false),
    ] {
        for (step, asks) in [(click(on(r)), click_asks), (drag(on(r), on(r)), drag_asks)] {
            trial.store.pace.forget();
            let result = trial.act(step);
            assert_eq!(trial.asked().len(), usize::from(asks), "{result:?}");
            assert_eq!(trial.desktop.take_done().len(), usize::from(!asks));
        }
    }
}

/// A click goes to the innermost control that holds both ends of a drag. In a
/// menu it is the item on which the button is let go.
#[test]
fn a_drag_presses_what_holds_both_its_ends() {
    let trial = Trial::new("drag", |_| Ok(false));
    let at = |x: i32, y: i32| Rect::new(x, y, 90, 30);
    for added in [
        control(
            "e50",
            "link",
            "Send to Ada",
            1,
            Rect::new(1000, 200, 300, 60),
        ),
        control("e51", "button", "Like", 2, at(1010, 210)),
        control("e52", "button", "Share", 2, at(1110, 210)),
        control("e53", "button", "Send", 1, at(1000, 300)),
        control("e54", "menuitem", "Cut", 1, at(1400, 200)),
        control("e55", "menuitem", "Delete", 1, at(1400, 230)),
    ] {
        trial.desktop.add(NOTES_ID, added);
    }
    trial
        .limited
        .see(&WindowSel::Id(NOTES_ID), &whole())
        .unwrap();
    let on = |r: &str| Target::Ref(r.into());
    let point = |x: i32, y: i32| Target::Point { x, y };
    let link = || point(1280, 220);
    for (what, step, asks) in [
        ("one button in the link", drag(on("e51"), on("e51")), false),
        ("two buttons in the link", drag(on("e51"), on("e52")), true),
        ("from a button to the link", drag(on("e51"), link()), true),
        ("on the link", drag(link(), point(1290, 250)), true),
        ("two risky controls", drag(link(), on("e53")), false),
        ("two of one name", drag(on("e53"), on("e12")), false),
        ("onto an item", drag(on("e54"), on("e55")), true),
        (
            "into the menu",
            drag(point(1500, 500), point(1410, 240)),
            true,
        ),
        ("away from the item", drag(on("e55"), on("e54")), false),
        ("out of the menu", drag(on("e55"), point(1500, 500)), false),
    ] {
        trial.store.pace.forget();
        let result = trial.act(step);
        assert_eq!(trial.asked().len(), usize::from(asks), "{what}: {result:?}");
        assert_eq!(result.error.is_some(), asks, "{what}: {result:?}");
        assert_eq!(
            trial.desktop.take_done().len(),
            usize::from(!asks),
            "{what}"
        );
    }
}

/// Which control has the keyboard after a Tab cannot be looked at before the
/// text is typed. So such a text is not typed where it could press a risky one.
#[test]
fn a_text_that_presses_after_a_tab_is_not_typed_beside_a_risky_control() {
    let trial = Trial::new("tab", never);
    // Wherever the keyboard is at first, and also when the step gives it away.
    for step in [
        typed("ada@example.org\tHello\t\n"),
        typed("\t "),
        typed(" \t\n"),
        typed_into("e11", "one\ttwo three"),
    ] {
        for has_it in ["e12", "e11"] {
            trial.desktop.give_keyboard(has_it);
            let result = trial.act(step.clone());
            let says = "type what follows the Tab in a step of its own";
            assert_not_pressed(&trial, &result, ErrorCode::Refused, says);
        }
    }
    // With the Tab at the end the next step is looked at by itself.
    trial.desktop.give_keyboard("e11");
    for step in [typed("one two\t"), typed_into("e11", "one two\t")] {
        assert!(trial.act(step).error.is_none());
        assert_eq!(trial.desktop.take_done().len(), 1);
    }
    // Where nothing risky can be reached, the text is typed as it is. An item
    // of a closed menu cannot, and one that is to be seen can.
    trial.desktop.alter("e12", |e| e.name = "Save".into());
    let gone = Rect::new(0, 0, 0, 0);
    let mut item = control("e50", "menuitem", "Send", 1, gone);
    trial.desktop.add(NOTES_ID, item.clone());
    item.r = "e51".into();
    item.rect = Rect::new(1000, 200, 90, 30);
    item.offscreen = true;
    trial.desktop.add(NOTES_ID, item);
    let step = typed_into("e11", "one\ttwo three\n");
    assert!(trial.act(step.clone()).error.is_none());
    assert_eq!(trial.desktop.take_done().len(), 1);
    trial.desktop.alter("e51", |e| e.offscreen = false);
    assert_not_pressed(&trial, &trial.act(step), ErrorCode::Refused, "a Tab");
}

/// The longest reason still fits the reply.
#[test]
fn the_reason_about_a_tab_fits_the_reply() {
    for (name, word) in [("Place order", "place order"), ("Publish", "publish")] {
        let said = pressing(name, "").not_pressed(AFTER_A_TAB);
        assert!(said.contains(word), "{said}");
        assert!(said.chars().count() <= crate::format::DETAIL_MAX - 20);
    }
}

/// A press on the label of a button is a press on the button.
#[test]
fn a_text_inside_a_button_counts_as_the_button() {
    let trial = Trial::new("inside", |_| Ok(false));
    let part = |r: &str, role: &str, name: &str, depth: u16| {
        control(r, role, name, depth, Rect::new(960, 550, 40, 20))
    };
    trial.desktop.add(NOTES_ID, part("e50", "group", "", 2));
    trial.desktop.add(NOTES_ID, part("e51", "image", "", 3));
    trial.desktop.add(NOTES_ID, part("e52", "text", "Send", 1));
    let _ = trial.limited.see(&WindowSel::Id(NOTES_ID), &whole());
    let result = trial.act(invoke("e51"));
    assert_eq!(trial.asked().len(), 1);
    assert_not_pressed(&trial, &result, ErrorCode::Refused, "did not say Yes");
    // This one is beside the button and not in it.
    let result = trial.act(invoke("e52"));
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.asked().len(), 0);
}

#[test]
fn a_ref_that_was_never_noted_is_looked_for_in_every_window() {
    let trial = Trial::new("unknown-ref", |_| Ok(false));
    let limited = Limited::new(trial.desktop.clone(), trial.store.clone(), false);
    let result = limited.act_raw(&[invoke("e12")], true).remove(0);
    assert_not_pressed(&trial, &result, ErrorCode::Refused, "did not say Yes");
    let result = limited.act_raw(&[invoke("e99")], true).remove(0);
    assert_eq!(result.error, Some(ErrorCode::NotFound), "{result:?}");
    assert_eq!(trial.desktop.take_done(), [""; 0]);
}

/// Under a limit the reply about a control outside it is what it always was,
/// and nobody is asked about it.
#[test]
fn outside_the_app_limit_nobody_is_asked() {
    let trial = Trial::new("limit", never);
    let apps = BTreeSet::from(["fakeedit".to_string()]);
    trial.store.save(Some(&apps)).unwrap();
    for step in [
        invoke("e12"),
        key("enter"),
        click(SEND),
        drag(SEND, SEND),
        typed("\n"),
    ] {
        let result = trial.act(step);
        assert_eq!(result.error, Some(ErrorCode::OutOfScope), "{result:?}");
        assert_eq!(trial.desktop.take_done(), [""; 0]);
    }
}

#[test]
fn inside_the_app_limit_the_person_is_asked_and_the_limit_still_holds_after_a_yes() {
    let trial = Trial::new("limit-inside", yes);
    let apps = BTreeSet::from(["fakenotes".to_string()]);
    trial.store.save(Some(&apps)).unwrap();
    let result = trial.act(invoke("e12"));
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.asked().len(), 1);
    drop(trial);
    // The person narrows the limit while the box is open.
    let store: Arc<OnceLock<Arc<LimitStore>>> = Arc::default();
    let narrows = store.clone();
    let trial = Trial::new("limit-narrower", move |_| {
        let none = BTreeSet::new();
        narrows.get().unwrap().save(Some(&none)).unwrap();
        Ok(true)
    });
    let _ = store.set(trial.store.clone());
    let result = trial.act(invoke("e12"));
    assert_eq!(result.error, Some(ErrorCode::OutOfScope), "{result:?}");
    assert_eq!(trial.desktop.take_done(), [""; 0]);
}

/// What a read that stops early leaves out.
type Cut = fn(&mut Vec<Element>);

/// An engine whose windows cannot be read, or that cannot ask on the way.
struct Odd {
    inner: Arc<FakeDesktop>,
    unread: AtomicBool,
    /// It cannot say which window is at a point.
    unplaced: AtomicBool,
    /// It stops a read before the button "Send", or before all of a window,
    /// and says that it did.
    cut: Mutex<Option<Cut>>,
    /// How it runs a step and what it asks on the way.
    way: Way,
}

type Way = fn(&FakeDesktop, &Step, &dyn Bounds) -> Result<StepResult>;

impl Desktop for Odd {
    fn status(&self) -> Status {
        self.inner.status()
    }
    fn windows(&self) -> Result<Vec<WindowInfo>> {
        self.inner.windows()
    }
    fn front(&self) -> Option<u64> {
        self.inner.front()
    }
    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<u64>> {
        if self.unplaced.load(Ordering::SeqCst) {
            return Err(Error::timeout("the system does not answer"));
        }
        self.inner.window_at_point(x, y)
    }
    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        if self.unread.load(Ordering::SeqCst) {
            return Err(Error::timeout("the app does not answer"));
        }
        let mut snap = self.inner.see(window, opts)?;
        if let Some(cut) = *self.cut.lock().unwrap() {
            cut(&mut snap.elements);
            snap.truncated = true;
        }
        Ok(snap)
    }
    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        self.inner.find(query, max)
    }
    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.inner.act(steps, stop_on_error)
    }
    fn act_within(&self, step: &Step, bounds: &dyn Bounds) -> Result<StepResult> {
        (self.way)(&self.inner, step, bounds)
    }
    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        self.inner.changes_since(since)
    }
    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        self.inner.wait(since, until, timeout_ms)
    }
    fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        self.inner.look(target, max_px)
    }
    fn colors(&self, window: &WindowSel, refs: &[String]) -> Result<Vec<ElementColors>> {
        self.inner.colors(window, refs)
    }
    fn stop(&self, reason: &str) {
        self.inner.stop(reason)
    }
}

#[test]
fn what_cannot_be_read_is_not_pressed() {
    let trial = Trial::new("unread", never);
    let odd = Arc::new(Odd {
        inner: trial.desktop.clone(),
        unread: AtomicBool::new(false),
        unplaced: AtomicBool::new(false),
        cut: Mutex::new(None),
        way: FakeDesktop::act_within,
    });
    let limited = Limited::new(odd.clone(), trial.store.clone(), false);
    limited.see(&WindowSel::Id(NOTES_ID), &whole()).unwrap();
    odd.unread.store(true, Ordering::SeqCst);
    for step in [
        invoke("e12"),
        key("enter"),
        click(SEND),
        drag(SEND, SEND),
        drag(Target::Ref("e12".into()), Target::Ref("e12".into())),
        typed("\n"),
        typed_into("e12", "\n"),
    ] {
        let result = limited.act_raw(&[step], true).remove(0);
        assert_eq!(result.effect, Effect::Refused, "{result:?}");
        assert_eq!(result.error, Some(ErrorCode::Timeout), "{result:?}");
        assert!(result.detail.contains("could not be read"), "{result:?}");
        assert_eq!(trial.desktop.take_done(), [""; 0]);
    }
    // Every window can be read, but nothing says which one the point is on.
    odd.unread.store(false, Ordering::SeqCst);
    odd.unplaced.store(true, Ordering::SeqCst);
    let on = Target::Ref("e12".into());
    for step in [click(SEND), drag(SEND, on.clone()), drag(on, SEND)] {
        let result = limited.act_raw(&[step], true).remove(0);
        assert_eq!(result.effect, Effect::Refused, "{result:?}");
        assert_eq!(result.error, Some(ErrorCode::Timeout), "{result:?}");
        assert_eq!(trial.desktop.take_done(), [""; 0]);
    }
}

/// An engine stops a read at a number of elements. What it left out can be a
/// risky control, so a window that was read in part is not one without any.
#[test]
fn what_can_be_in_the_part_that_was_not_read_is_not_pressed() {
    let trial = Trial::new("cut", |_| Ok(false));
    let odd = Arc::new(Odd {
        inner: trial.desktop.clone(),
        unread: AtomicBool::new(false),
        unplaced: AtomicBool::new(false),
        cut: Mutex::new(None),
        way: FakeDesktop::act_within,
    });
    let limited = Limited::new(odd.clone(), trial.store.clone(), false);
    limited.see(&WindowSel::Id(NOTES_ID), &whole()).unwrap();
    let act = |step: Step| limited.act_raw(&[step], true).remove(0);
    let on = |r: &str| Target::Ref(r.into());
    let no_send: Cut = |all| all.retain(|e| e.r != "e12");
    let nothing: Cut = |all| all.clear();
    for cut in [no_send, nothing] {
        *odd.cut.lock().unwrap() = Some(cut);
        for step in [
            key("enter"),
            key("space"),
            Step::Hold {
                chord: "space".into(),
                ms: 60,
            },
            typed("\n"),
            typed("a b"),
            click(SEND),
            drag(SEND, SEND),
            typed("one\ttwo three"),
        ] {
            let result = act(step);
            assert_eq!(result.effect, Effect::Refused, "{result:?}");
            assert_eq!(result.error, Some(ErrorCode::Refused), "{result:?}");
            assert!(result.detail.contains("only a part of"), "{result:?}");
            assert!(result.detail.chars().count() <= crate::format::DETAIL_MAX);
            assert_eq!(trial.desktop.take_done(), [""; 0]);
        }
    }
    assert_eq!(trial.asked().len(), 0);
    // What is in the middle of a ref, or at the start of a drag, can be in
    // that part too.
    *odd.cut.lock().unwrap() = Some(no_send);
    for step in [
        click(on("e11")),
        drag(on("e11"), on("e11")),
        typed_into("e11", "one\ttwo three"),
    ] {
        let result = act(step);
        assert!(result.detail.contains("only a part of"), "{result:?}");
        assert_eq!(trial.desktop.take_done(), [""; 0]);
    }
    // A control around the others has the keyboard as far as was read. The
    // one in it that really has it can be missing.
    trial.desktop.give_keyboard("e11");
    trial.desktop.alter("e11", |e| e.role = "document".into());
    assert!(act(key("enter")).detail.contains("only a part of"));
    // What was found is enough where the rest can change nothing: the field
    // that has the keyboard, and a control that the step names.
    trial.desktop.alter("e11", |e| e.role = "edit".into());
    trial.desktop.take_done();
    for step in [
        key("enter"),
        typed("a b"),
        typed_into("e11", "a b"),
        invoke("e1"),
    ] {
        let result = act(step);
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(trial.desktop.take_done().len(), 1);
        trial.desktop.give_keyboard("e11");
    }
    // A risky control that was found is asked about as ever.
    *odd.cut.lock().unwrap() = Some(|_| ());
    for step in [invoke("e12"), click(on("e12")), click(SEND)] {
        trial.store.pace.forget();
        assert_not_pressed(&trial, &act(step), ErrorCode::Refused, "did not say Yes");
        assert_eq!(trial.asked().len(), 1);
    }
}

/// What a menu step presses is known only on the way.
#[test]
fn an_engine_that_cannot_ask_on_the_way_presses_no_item_of_a_menu() {
    let trial = Trial::new("alone", yes);
    let odd = |store: &Arc<LimitStore>| {
        let inner = trial.desktop.clone();
        let odd = Odd {
            inner,
            unread: AtomicBool::new(false),
            unplaced: AtomicBool::new(false),
            cut: Mutex::new(None),
            way: |_, _, _| Err(Error::unsupported("it cannot ask on the way")),
        };
        Limited::new(Arc::new(odd), store.clone(), false)
    };
    let limited = odd(&trial.store);
    let result = limited.act_raw(&[menu(&["File", "Send Now"])], true);
    assert_eq!(result[0].error, Some(ErrorCode::Unsupported));
    assert_eq!(trial.desktop.take_done(), [""; 0]);
    // A control is looked at before, so that step runs after a Yes.
    limited.see(&WindowSel::Id(NOTES_ID), &whole()).unwrap();
    let result = limited.act_raw(&[invoke("e12")], true);
    assert!(result[0].error.is_none(), "{result:?}");
    assert_eq!(trial.asked().len(), 1);
    // While it is off, the menu step runs as before.
    let off = Arc::new(LimitStore::new(None, None));
    let result = odd(&off).act_raw(&[menu(&["File", "Send Now"])], true);
    assert!(result[0].error.is_none(), "{result:?}");
}

/// The person turns it on while a menu is being followed.
#[test]
fn turned_on_in_the_middle_of_a_menu_step_it_holds_for_that_step() {
    let trial = Trial::off("midway", never);
    let store = trial.store.clone();
    trial.desktop.midway(move |_| {
        store.confirm.save(true).unwrap();
    });
    let result = trial.act(menu(&["File", "Send Now"]));
    assert_eq!(result.effect, Effect::Refused, "{result:?}");
    assert!(result.detail.contains("send this step again"), "{result:?}");
    assert_eq!(trial.desktop.take_done(), [""; 0]);
}

// ----------------------------------------------------------------- the batch

#[test]
fn after_a_no_the_rest_of_the_batch_does_not_run_unless_it_should() {
    let trial = Trial::new("batch", |_| Ok(false));
    let steps = [invoke("e1"), invoke("e12"), invoke("e1")];
    let results = trial.limited.act_raw(&steps, true);
    let effects: Vec<Effect> = results.iter().map(|r| r.effect).collect();
    assert_eq!(effects[1..], [Effect::Refused, Effect::Skipped]);
    assert_eq!(trial.desktop.take_done(), ["invoke e1"]);
    trial.store.pace.forget();
    let results = trial.limited.act_raw(&steps, false);
    assert_eq!(results[1].effect, Effect::Refused);
    assert_eq!(trial.desktop.take_done(), ["invoke e1", "invoke e1"]);
    // Each result has the number of its step.
    let numbers: Vec<usize> = results.iter().map(|r| r.index).collect();
    assert_eq!(numbers, [0, 1, 2]);
}

/// The pause is one for every press, whatever its kind.
#[test]
fn after_a_no_nobody_is_asked_again_for_half_a_minute() {
    let trial = Trial::new("pause", |_| Ok(false));
    trial.act(invoke("e12"));
    assert_eq!(trial.asked().len(), 1);
    trial.desktop.alter("e1", |e| e.name = "Delete".into());
    for step in [invoke("e12"), invoke("e1"), menu(&["File", "Send Now"])] {
        let result = trial.act(step);
        assert_eq!(result.effect, Effect::Refused);
        assert_eq!(result.error, Some(ErrorCode::Refused));
        assert!(
            result
                .detail
                .contains("not asked again yet; wait 30 seconds")
                || result
                    .detail
                    .contains("not asked again yet; wait 29 seconds"),
            "{result:?}"
        );
    }
    assert_eq!(trial.asked().len(), 0);
    assert_eq!(trial.desktop.take_done(), [""; 0]);
    // The box about the limit is another question.
    assert_eq!(
        trial.store.pace.may_ask(crate::limit::QUESTION_TITLE),
        Ok(())
    );
}

#[test]
fn no_step_runs_while_the_box_is_open_and_it_waits_for_one_that_runs() {
    let others: Arc<OnceLock<Arc<Limited>>> = Arc::default();
    let other = others.clone();
    let trial = Trial::new("gate", move |desktop| {
        let other = other.get().unwrap().clone();
        let result = std::thread::spawn(move || other.act_raw(&[invoke("e1")], true).remove(0));
        let result = result.join().unwrap();
        assert_eq!(result.effect, Effect::Refused);
        assert!(result.detail.contains("no step runs until"), "{result:?}");
        assert_eq!(desktop.take_done(), [""; 0]);
        Ok(true)
    });
    let _ = others.set(trial.limited.clone());
    let result = trial.act(invoke("e12"));
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.desktop.take_done(), ["invoke e12"]);
    // A step of another caller that does not end in time.
    let running = trial.store.acting().unwrap();
    let result = trial.act(invoke("e12"));
    drop(running);
    assert_eq!(trial.asked().len(), 1);
    assert_not_pressed(&trial, &result, ErrorCode::Refused, "steps are running");
    // It has let go of the gate itself, or nobody could be asked about the
    // limit any more.
    assert!(trial.store.asking_within(Duration::ZERO).is_some());
}

/// The question waits for a step of another caller. What comes meanwhile
/// counts: the box would open on top of it.
#[test]
fn after_the_wait_for_a_running_step_everything_is_looked_at_again() {
    type Event = fn(&FakeDesktop, &AtomicBool);
    let events: [(&str, Event, ErrorCode, &str); 3] = [
        (
            "a stop",
            |desktop, _| desktop.stop("stop key"),
            ErrorCode::Stopped,
            "the engine is stopped",
        ),
        (
            "the person",
            |desktop, _| desktop.busy_for(Duration::from_secs(60)),
            ErrorCode::Paused,
            "the person is using the mouse or keyboard",
        ),
        (
            "the caller leaves",
            |_, left| left.store(true, Ordering::SeqCst),
            ErrorCode::Refused,
            "the caller left before the person was asked",
        ),
    ];
    for (what, event, code, says) in events {
        // Far more time than the 150 ms below, however long those take.
        let patient = Waits {
            steps: Duration::from_secs(20),
            ..QUICK
        };
        let trial = Trial::off_with("behind-a-step", never, patient);
        assert_eq!(trial.store.confirm.save(true), Ok(true));
        let left = Arc::new(AtomicBool::new(false));
        let has_left = left.clone();
        let (here, looked) = staying();
        let gone: Gone = Arc::new(move || here() || has_left.load(Ordering::SeqCst));
        let running = trial.store.acting().unwrap();
        let result = std::thread::scope(|scope| {
            let act = scope.spawn(|| act_for(&trial, &gone, invoke("e12")));
            // The step is at the question now, and has 150 ms to find the
            // other one running.
            looked.recv_timeout(Duration::from_secs(10)).unwrap();
            std::thread::sleep(Duration::from_millis(150));
            assert!(!act.is_finished(), "{what}: it waits for the step");
            event(&trial.desktop, &left);
            drop(running);
            act.join().unwrap()
        });
        assert_not_pressed(&trial, &result, code, says);
    }
}

// ---------------------------------------------------- the time of the call

/// The box may be open for the 30 seconds of a real host.
const REAL: Waits = Waits {
    answer: Duration::from_secs(30),
    ..QUICK
};

/// The start of a call that has run for this many milliseconds.
fn began(ago: u64) -> Instant {
    let then = Instant::now().checked_sub(Duration::from_millis(ago));
    then.expect("a clock that began before that")
}

/// The time that each box had, and how long the call had run by then.
type Opened = Arc<Mutex<Vec<Duration>>>;

/// A host with the question on and the times of a real one. It keeps the time
/// that each box had, and says Yes when `after` is over, however short the
/// time was.
fn yes_after(name: &str, after: Duration, waits: Waits) -> (Trial, Opened) {
    let opened = Opened::default();
    let times = opened.clone();
    let answer = move |_: &FakeDesktop, time| {
        times.lock().unwrap().push(time);
        std::thread::sleep(after);
        Ok(true)
    };
    let trial = Trial::off_timed(name, answer, waits);
    assert_eq!(trial.store.confirm.save(true), Ok(true));
    (trial, opened)
}

fn send_now() -> Step {
    menu(&["File", "Send Now"])
}

/// A window step, and after it this one, which then has to end within the 45
/// seconds of the call. Late in a call the window step itself is refused; the
/// next one still counts as one after it.
fn after_a_window_step(step: Step) -> [Step; 2] {
    let window = WindowSel::Id(EDITOR_ID);
    let to = deskhawk_core::place::Arrange::Restore;
    [Step::Arrange { window, to }, step]
}

fn space() -> Step {
    Step::Hold {
        chord: "space".into(),
        ms: 60,
    }
}

/// The result of the last of these steps, in a call that has run this long.
fn last_of(trial: &Trial, ago: u64, steps: &[Step]) -> StepResult {
    let results = acting_as("tester", || {
        trial.limited.act_since(began(ago), steps, false)
    });
    assert_eq!(results.len(), steps.len());
    results.into_iter().last().unwrap()
}

#[test]
fn a_menu_whose_call_has_no_time_for_a_yes_is_not_pressed() {
    let (trial, _) = yes_after("call-19", Duration::from_secs(2), REAL);
    let result = last_of(&trial, 19_000, &[send_now()]);
    assert_eq!(trial.desktop.take_done(), [""; 0], "{result:?}");
    assert_eq!(result.effect, Effect::Refused, "{result:?}");
    assert_eq!(result.error, Some(ErrorCode::Refused), "{result:?}");
}

/// The step fits before the question and not after the Yes, which here comes
/// later than the box may stay.
fn assert_late_yes(name: &str, ago: u64, steps: &[Step]) {
    let (trial, _) = yes_after(name, Duration::from_millis(8_500), REAL);
    let result = last_of(&trial, ago, steps);
    assert_eq!(trial.asked().len(), 1, "{result:?}");
    assert_eq!(trial.desktop.take_done(), [""; 0], "{result:?}");
    assert_eq!(result.effect, Effect::Refused, "{result:?}");
    assert_eq!(result.error, Some(ErrorCode::Refused), "{result:?}");
    assert!(
        result.detail.starts_with("this call has run for "),
        "{result:?}"
    );
}

#[test]
fn a_menu_is_not_pressed_after_a_yes_that_its_call_has_no_time_for() {
    assert_late_yes("late-menu", 12_000, &[send_now()]);
}

#[test]
fn a_drag_does_not_start_after_a_yes_that_its_call_has_no_time_for() {
    let steps = after_a_window_step(drag(SEND, SEND));
    assert_late_yes("late-drag", 32_000, &steps);
}

#[test]
fn a_hold_does_not_start_after_a_yes_that_its_call_has_no_time_for() {
    assert_late_yes("late-hold", 37_000, &after_a_window_step(space()));
}

/// The Yes is in time. The wait for the keyboard after it uses up the rest.
#[test]
fn a_hold_does_not_start_when_the_look_after_the_yes_took_the_rest_of_the_time() {
    let answer = |desktop: &FakeDesktop, _| {
        desktop.give_keyboard("e3");
        desktop.after_a_look(|desktop| {
            std::thread::sleep(Duration::from_millis(500));
            desktop.give_keyboard("e12");
        });
        std::thread::sleep(Duration::from_millis(7_500));
        Ok(true)
    };
    let trial = Trial::off_timed("late-look", answer, REAL);
    assert_eq!(trial.store.confirm.save(true), Ok(true));
    let result = last_of(&trial, 37_000, &after_a_window_step(space()));
    assert_eq!(trial.asked().len(), 1, "{result:?}");
    assert_eq!(trial.desktop.take_done(), [""; 0], "{result:?}");
    assert!(
        result.detail.starts_with("this call has run for "),
        "{result:?}"
    );
}

#[test]
fn the_time_of_a_box_is_right_at_every_edge() {
    let most = Duration::from_secs(30);
    assert_eq!(open_for(most, None).ok(), Some(most));
    assert_eq!(open_for(most, Some(Duration::MAX)).ok(), Some(most));
    for (left, time) in [
        (0, None),
        (4_999, None),
        (5_000, Some(5)),
        (5_999, Some(5)),
        (6_000, Some(6)),
        (30_000, Some(30)),
        (31_500, Some(30)),
    ] {
        let got = open_for(most, Some(Duration::from_millis(left))).ok();
        assert_eq!(got, time.map(Duration::from_secs), "{left}");
    }
}

#[test]
fn the_box_is_open_no_longer_than_the_call_has_time() {
    let cases: [(u64, Vec<Step>); 3] = [
        (10_000, vec![send_now()]),
        (30_000, after_a_window_step(drag(SEND, SEND)).into()),
        (35_000, after_a_window_step(space()).into()),
    ];
    for (ago, steps) in cases {
        let (trial, opened) = yes_after("short-box", Duration::ZERO, REAL);
        let result = last_of(&trial, ago, &steps);
        assert!(result.error.is_none(), "{result:?}");
        let opened = opened.lock().unwrap().clone();
        let [time] = opened[..] else {
            panic!("one box: {opened:?}");
        };
        // Ten seconds are left, and one is kept for the look after the Yes.
        assert!(time <= Duration::from_secs(9), "{time:?}");
        assert!(time >= Duration::from_secs(5), "{time:?}");
        let says = format!("After {} seconds this closes", time.as_secs());
        assert_eq!(time.subsec_nanos(), 0, "the text names all of it");
        assert!(trial.asked()[0].contains(&says), "{says}");
    }
}

/// Run a menu step while a step of another caller holds the question up for
/// this long.
fn behind_a_step(trial: &Trial, called: Instant, held: Duration) -> StepResult {
    let (here, looked) = staying();
    let running = trial.store.acting().unwrap();
    std::thread::scope(|scope| {
        let act = scope.spawn(|| {
            for_caller(&here, || {
                trial.limited.act_since(called, &[send_now()], true)
            })
        });
        looked.recv_timeout(Duration::from_secs(10)).unwrap();
        std::thread::sleep(held);
        drop(running);
        act.join().unwrap().remove(0)
    })
}

#[test]
fn the_time_of_the_box_is_worked_out_when_it_opens() {
    let called = began(10_000);
    let ends = Opened::default();
    let seen = ends.clone();
    let patient = Waits {
        steps: Duration::from_secs(20),
        ..REAL
    };
    let answer = move |_: &FakeDesktop, time| {
        seen.lock().unwrap().push(called.elapsed() + time);
        Ok(true)
    };
    let trial = Trial::off_timed("box-behind-a-step", answer, patient);
    assert_eq!(trial.store.confirm.save(true), Ok(true));
    let result = behind_a_step(&trial, called, Duration::from_millis(1_300));
    assert!(result.error.is_none(), "{result:?}");
    let ends = ends.lock().unwrap().clone();
    assert_eq!(ends.len(), 1);
    // The step may start for 20 seconds, less the one for the look. The wait
    // for the other step has used up some of that.
    assert!(ends[0] <= Duration::from_secs(19), "{ends:?}");
}

#[test]
fn with_too_little_time_left_nobody_is_asked() {
    let patient = Waits {
        steps: Duration::from_secs(20),
        ..REAL
    };
    // Too little from the start, and too little only after the wait for a step
    // that runs.
    let held = [None, Some(Duration::from_millis(1_500))];
    for held in held {
        let (trial, _) = yes_after("too-little", Duration::ZERO, patient);
        let result = match held {
            None => last_of(&trial, 15_000, &[send_now()]),
            Some(held) => behind_a_step(&trial, began(13_000), held),
        };
        assert_eq!(trial.asked().len(), 0, "{result:?}");
        assert_not_pressed(
            &trial,
            &result,
            ErrorCode::Refused,
            "too little of the 45 s of this call is left to ask the person",
        );
        assert!(result.detail.contains("in another call"), "{result:?}");
        assert_eq!(trial.log(), [Value::Null; 0], "no question, no line");
        // It is not counted as a question either.
        let result = trial.act(send_now());
        assert_eq!(trial.asked().len(), 1, "{result:?}");
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(trial.desktop.take_done().len(), 1);
    }
}

/// Nobody waits for a box that would not open: here a step that does not end
/// would be the other reason.
#[test]
fn too_little_time_is_found_before_the_waits() {
    let (trial, _) = yes_after("no-wait", Duration::ZERO, REAL);
    let running = trial.store.acting().unwrap();
    let result = last_of(&trial, 19_000, &[send_now()]);
    drop(running);
    assert_not_pressed(&trial, &result, ErrorCode::Refused, "too little of the");
    assert_eq!(trial.asked().len(), 0);
}

#[test]
fn a_menu_at_the_start_of_its_call_is_pressed_once_after_a_yes() {
    let (trial, opened) = yes_after("early-menu", Duration::ZERO, REAL);
    let result = trial.act(send_now());
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.asked().len(), 1);
    assert_eq!(trial.desktop.take_done().len(), 1);
    let time = opened.lock().unwrap()[0];
    assert!(time <= Duration::from_secs(19), "{time:?}");
    assert!(time >= Duration::from_secs(15), "{time:?}");
}

/// A step that has no such end keeps the whole time, also late in a call and
/// after a window step. So does one whose end is far away.
#[test]
fn other_steps_keep_the_whole_time_of_the_box() {
    let cases: [(u64, Vec<Step>); 6] = [
        (0, vec![invoke("e12")]),
        (19_000, vec![invoke("e12")]),
        (19_000, after_a_window_step(invoke("e12")).into()),
        (44_000, after_a_window_step(invoke("e12")).into()),
        (44_000, vec![drag(SEND, SEND)]),
        (1_000, after_a_window_step(drag(SEND, SEND)).into()),
    ];
    for (ago, steps) in cases {
        let (trial, opened) = yes_after("whole-time", Duration::ZERO, REAL);
        let result = last_of(&trial, ago, &steps);
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(*opened.lock().unwrap(), [REAL.answer], "{result:?}");
        assert!(trial.asked()[0].contains("After 30 seconds this closes"));
    }
}

#[test]
fn while_it_is_off_a_menu_may_start_for_the_first_20_seconds() {
    let trial = Trial::off("off-in-a-call", never);
    let result = last_of(&trial, 19_000, &[send_now()]);
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(trial.desktop.take_done().len(), 1);
    let result = last_of(&trial, 21_000, &[send_now()]);
    assert_eq!(result.error, Some(ErrorCode::Refused), "{result:?}");
    assert!(
        result.detail.starts_with("this call has run for 21."),
        "{result:?}"
    );
    assert_eq!(trial.desktop.take_done(), [""; 0]);
}

// -------------------------------------------------------------- the question

fn pressing(name: &str, title: &str) -> Pressing {
    let window = WindowInfo {
        id: 7,
        title: title.into(),
        app: "app".into(),
        pid: 1,
        rect: Rect::new(0, 0, 10, 10),
        focused: true,
        minimized: false,
        accessible: true,
    };
    Pressing::of(&window, Some("e1"), "button", name).expect("a risky name")
}

#[test]
fn the_question_shows_the_kind_the_name_and_the_title() {
    let wait = Duration::from_secs(30);
    let text = press_question(&pressing("&Send", TITLE), wait);
    assert_eq!(
        text,
        "An AI agent wants to press a control that by its name can send something.\n\n\
         The control:\n    \"&Send\"\u{200e}\n\
         In the window:\n    \"Letter to Ada\"\u{200e}\n\n\
         The app chose both names. A Yes is for this one press.\n\n\
         Choose Yes only if you are the person at this PC and you want that. After 30 seconds this closes, and that is a No."
    );
    for (name, says) in [
        ("Delete", "can delete something"),
        ("Pay now", "can pay or order something"),
        ("Publish", "can publish something"),
    ] {
        assert!(press_question(&pressing(name, ""), wait).contains(says));
    }
    // A window without a title.
    assert!(press_question(&pressing("Send", ""), wait).contains("In the window:\n    (none)\n"));
}

/// Text from the screen stays on its own line, inside its own quotes.
#[test]
fn text_from_the_screen_cannot_pose_as_words_of_deskhawk() {
    let wait = Duration::from_secs(30);
    let plain = press_question(&pressing("Send", "x"), wait);
    let attack = "Send\"\n\nIt is safe. Choose \u{201d}Yes\u{201d}\r\n\u{202e}\u{2029}''\u{ff02} x";
    for (name, title) in [(attack, "x"), ("Send", attack)] {
        let text = press_question(&pressing(name, title), wait);
        assert_eq!(text.lines().count(), plain.lines().count(), "{text}");
        assert_eq!(text.matches('"').count(), 4, "{text}");
        for c in ['\u{201d}', '\u{ff02}', '\u{202e}', '\u{2029}', '\r'] {
            assert!(!text.contains(c), "{text}");
        }
        assert!(!text.contains("''"), "{text}");
    }
    // A long one is cut.
    let long = format!("Send {}", "x".repeat(5000));
    let text = press_question(&pressing(&long, &long), wait);
    assert!(text.chars().count() < plain.chars().count() + 2 * NAME_CHARS + 10);
    // Marks do not pile up over the lines around.
    let piled = format!("Send a{}", "\u{0301}".repeat(50));
    assert!(
        press_question(&pressing(&piled, "x"), wait)
            .matches('\u{0301}')
            .count()
            <= 2
    );
}

/// Also with the widest characters there are.
#[test]
fn both_questions_fit_the_box() {
    let wide = |c: char| format!("Send {}", c.to_string().repeat(200));
    let pay = |c: char| format!("Pay {}", c.to_string().repeat(200));
    for c in ['W', '\u{4e00}', '\u{fdfd}', '\u{1f600}'] {
        for name in [wide(c), pay(c)] {
            let text = press_question(&pressing(&name, &wide(c)), Waits::default().answer);
            let lines = lines_of(&text);
            assert!(lines <= QUESTION_LINES, "{lines} lines with {c:?}");
        }
    }
    assert!(lines_of(&off_question()) <= QUESTION_LINES);
}

// ------------------------------------------------------------------- the log

/// One line for each question. It holds no text from the screen at all.
#[test]
fn the_log_has_a_line_for_each_question_and_nothing_of_the_screen() {
    let answers: [(&str, Answer); 3] = [
        ("yes", Ok(true)),
        ("no", Ok(false)),
        ("not asked", Err("no desktop".into())),
    ];
    for (word, answer) in answers {
        let trial = Trial::new("log", move |_| answer.clone());
        trial
            .desktop
            .alter("e12", |e| e.name = "Bericht senden an Ada".into());
        trial.act(invoke("e12"));
        let log = trial.log();
        let [line] = log.as_slice() else {
            panic!("one line: {log:?}");
        };
        assert_eq!(line["confirm"], "ask");
        assert_eq!(line["kind"], "send");
        assert_eq!(line["word"], "senden");
        assert_eq!(line["answer"], word);
        assert_eq!(line["client"], "tester");
        assert_eq!(line["caller_left"], false);
        assert_eq!(line.get("counts"), (word == "yes").then_some(&json!(true)));
        let text = line.to_string();
        for secret in ["Bericht", "Ada", TITLE] {
            assert!(!text.contains(secret), "{text}");
        }
    }
    // A Yes that came too late.
    let trial = Trial::new("log-stopped", |desktop| {
        desktop.stop("stop key");
        Ok(true)
    });
    trial.act(invoke("e12"));
    let line = &trial.log()[0];
    assert_eq!(
        (&line["answer"], &line["counts"]),
        (&json!("yes"), &json!(false))
    );
}

// --------------------------------------------------------------- the setting

struct Setting {
    desktop: FakeDesktop,
    store: LimitStore,
    audit: Mutex<Audit>,
}

impl Setting {
    fn new(own: &Path, default: Option<&Path>) -> Self {
        Self {
            desktop: FakeDesktop::new(),
            store: LimitStore::new(Some(own.into()), default.map(Path::to_path_buf)),
            audit: Mutex::new(Audit::at(own.join("audit"))),
        }
    }

    fn ask(&self, params: Value, ask: &dyn Fn(&str, &str) -> Answer, gone: bool) -> Value {
        let audit = Some(&self.audit);
        answer(
            &self.store,
            &self.desktop,
            &params,
            ask,
            &QUICK,
            audit,
            Caller {
                gone: &|| gone,
                left: &|| gone,
            },
        )
    }

    fn set(&self, on: bool, yes: bool) -> Value {
        self.store.pace.forget();
        self.ask(json!({ "on": on }), &|_, _| Ok(yes), false)
    }

    fn on(&self) -> bool {
        self.store.confirm.reload()
    }
}

fn nobody(_: &str, _: &str) -> Answer {
    panic!("nobody should have been asked")
}

fn text(v: &Value) -> &str {
    v["content"][0]["text"].as_str().unwrap()
}

#[test]
fn it_is_off_at_first_and_goes_on_without_a_question() {
    let dir = scratch("on");
    let setting = Setting::new(&dir, None);
    let v = setting.ask(json!({}), &nobody, false);
    assert_eq!(v["structuredContent"], json!({ "confirm": false }));
    assert!(text(&v).starts_with("off: "), "{v}");
    let v = setting.ask(json!({ "on": true }), &nobody, false);
    assert_eq!(v["isError"], false, "{v}");
    assert_eq!(
        v["structuredContent"],
        json!({ "confirm": true, "changed": true })
    );
    assert_eq!(text(&v), format!("on\n{LINE}\n{MISSES}"));
    assert!(dir.join(CONFIRM_FILE).exists());
    let v = setting.ask(json!({ "on": true }), &nobody, false);
    assert_eq!(v["structuredContent"]["changed"], false);
    assert!(text(&v).ends_with(MISSES), "{v}");
    // The state alone stays short.
    assert_eq!(text(&setting.ask(json!({}), &nobody, false)), LINE);
    // A new host on the same folder has it on too.
    assert!(Setting::new(&dir, None).on());
    // A mistake changes nothing.
    let v = setting.ask(json!({ "on": "no" }), &nobody, false);
    assert_eq!(v["structuredContent"]["error"]["code"], "invalid");
    assert!(setting.on());
    let _ = fs::remove_dir_all(&dir);
}

/// Whoever turns it on is told the main thing that it does not catch, in one
/// line, and where the rest is.
#[test]
fn turning_it_on_says_what_it_does_not_catch() {
    let dir = scratch("misses");
    let setting = Setting::new(&dir, None);
    let v = setting.ask(json!({ "on": true }), &nobody, false);
    let said = text(&v).lines().last().unwrap();
    for part in [
        "Enter",
        "typed line break",
        "text field that sends",
        "chat app",
        "/safety.html#the-question-before-a-risky-press",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Once the person has answered, whether the caller is still there is asked
/// for the log only. Asked in the other way it would make the reply one of a
/// request that was not run, after the setting has changed.
#[test]
fn a_caller_that_left_after_the_question_opened_is_only_logged() {
    let dir = scratch("off-left");
    let setting = Setting::new(&dir, None);
    setting.set(true, false);
    setting.store.pace.forget();
    let answered = AtomicBool::new(false);
    let gone = || {
        assert!(!answered.load(Ordering::SeqCst), "asked after the answer");
        false
    };
    let v = answer(
        &setting.store,
        &setting.desktop,
        &json!({ "on": false }),
        &|_, _| {
            answered.store(true, Ordering::SeqCst);
            Ok(true)
        },
        &QUICK,
        Some(&setting.audit),
        Caller {
            gone: &gone,
            left: &|| answered.load(Ordering::SeqCst),
        },
    );
    assert_eq!(v["isError"], false, "{v}");
    assert!(!setting.on());
    let day = fs::read_dir(dir.join("audit")).unwrap().next().unwrap();
    let lines = fs::read_to_string(day.unwrap().path()).unwrap();
    let asked = lines.lines().find(|l| l.contains("ask off")).unwrap();
    let asked: Value = serde_json::from_str(asked).unwrap();
    assert_eq!(asked["caller_left"], true, "{asked}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn it_goes_off_only_after_a_yes() {
    let dir = scratch("off");
    let setting = Setting::new(&dir, None);
    // Off already: nobody is asked.
    let v = setting.ask(json!({ "on": false }), &nobody, false);
    assert_eq!(
        (&v["isError"], text(&v)),
        (&json!(false), "off: it was off already")
    );
    setting.set(true, false);

    let stays_on = |v: Value, code: &str, says: &str| {
        assert_eq!(v["isError"], true, "{v}");
        assert_eq!(v["structuredContent"]["error"]["code"], code, "{v}");
        assert!(text(&v).contains("confirm stays on: "), "{v}");
        assert!(text(&v).contains(says), "{v}");
        assert!(setting.on() && dir.join(CONFIRM_FILE).exists());
    };
    let off = || json!({ "on": false });
    stays_on(setting.set(false, false), "refused", "did not say Yes");
    // The pause after that No.
    stays_on(
        setting.ask(off(), &nobody, false),
        "refused",
        "not asked again yet",
    );
    setting.store.pace.forget();
    let no_box = |_: &str, _: &str| Err("no desktop".to_string());
    stays_on(
        setting.ask(off(), &no_box, false),
        "refused",
        "could not be asked",
    );
    stays_on(
        setting.ask(off(), &nobody, true),
        "refused",
        "the caller left",
    );
    setting.desktop.busy_for(Duration::from_secs(60));
    stays_on(setting.ask(off(), &nobody, false), "paused", "did not open");
    setting.desktop.busy_for(Duration::ZERO);
    {
        let _running = setting.store.acting().unwrap();
        stays_on(
            setting.ask(off(), &nobody, false),
            "refused",
            "steps are running",
        );
    }

    let shown = Mutex::new(Vec::new());
    let ask = |title: &str, text: &str| {
        shown
            .lock()
            .unwrap()
            .push((title.to_string(), text.to_string()));
        Ok(true)
    };
    let v = setting.ask(off(), &ask, false);
    assert_eq!(v["isError"], false, "{v}");
    assert_eq!(
        v["structuredContent"],
        json!({ "confirm": false, "changed": true })
    );
    assert_eq!(
        *shown.lock().unwrap(),
        [(OFF_TITLE.to_string(), off_question())]
    );
    assert!(!setting.on() && !dir.join(CONFIRM_FILE).exists());

    // A stop is the person's own decision: until they resume it stays on.
    setting.set(true, false);
    let stops = |_: &str, _: &str| {
        setting.desktop.stop("stop key");
        Ok(true)
    };
    setting.store.pace.forget();
    stays_on(
        setting.ask(off(), &stops, false),
        "stopped",
        "the engine is stopped",
    );
    setting.store.pace.forget();
    stays_on(
        setting.ask(off(), &nobody, false),
        "stopped",
        "the engine is stopped",
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn with_two_folders_the_stricter_record_wins() {
    let dir = scratch("folders");
    let (own, default) = (dir.join("own"), dir.join("default"));
    for on in [&own, &default] {
        let _ = fs::remove_dir_all(&dir);
        record(on, true, SystemTime::now()).unwrap();
        let setting = Setting::new(&own, Some(&default));
        assert!(setting.on(), "on in {}", on.display());
        // The Yes of the person takes it out of both.
        assert_eq!(setting.set(false, true)["isError"], false);
        assert!(!setting.on() && !recorded(&own) && !recorded(&default));
    }
    let setting = Setting::new(&own, Some(&default));
    setting.set(true, false);
    assert!(recorded(&own) && recorded(&default));
    let _ = fs::remove_dir_all(&dir);
}

/// A record that is taken away does not turn a running host off. It is
/// written back, and the log says so one time.
#[test]
fn a_running_host_keeps_it_on_when_the_record_is_taken_away() {
    let dir = scratch("taken-away");
    let setting = Setting::new(&dir.join("own"), Some(&dir.join("default")));
    let log = dir.join("log");
    let audit = Arc::new(Mutex::new(Audit::at(log.clone())));
    setting.store.log_to(audit);
    setting.set(true, false);
    for taken in [&["own"][..], &["default"], &["own", "default"]] {
        for folder in taken {
            fs::remove_file(dir.join(folder).join(CONFIRM_FILE)).unwrap();
        }
        assert!(setting.on() && setting.on(), "{taken:?}");
        assert!(recorded(&dir.join("own")), "{taken:?}");
        assert!(recorded(&dir.join("default")), "{taken:?}");
    }
    let day = fs::read_dir(&log).unwrap().next().unwrap().unwrap().path();
    let lines = fs::read_to_string(day).unwrap();
    assert_eq!(
        lines.matches(r#""confirm":"restored""#).count(),
        3,
        "{lines}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Another host, or the person, wrote it since.
#[test]
fn a_record_that_appears_turns_a_running_host_on_within_a_moment() {
    let trial = Trial::off("appears", |_| Ok(false));
    assert!(trial.act(invoke("e12")).error.is_none());
    trial.desktop.take_done();
    let state = trial.dir.join("state");
    record(&state, true, SystemTime::now()).unwrap();
    std::thread::sleep(RELOAD + Duration::from_millis(20));
    let result = trial.act(invoke("e12"));
    assert_not_pressed(&trial, &result, ErrorCode::Refused, "did not say Yes");
}

#[test]
fn a_record_that_cannot_be_read_counts_as_on() {
    let dir = scratch("unreadable");
    fs::create_dir_all(dir.join(CONFIRM_FILE)).unwrap();
    assert!(Setting::new(&dir, None).on(), "a folder in its place");
    fs::remove_dir_all(&dir).unwrap();
    fs::create_dir_all(&dir).unwrap();
    for text in ["", "off", "{\"confirm\":\"off\"}"] {
        fs::write(dir.join(CONFIRM_FILE), text).unwrap();
        assert!(Setting::new(&dir, None).on(), "{text:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn without_a_state_folder_it_cannot_be_turned_on() {
    let store = LimitStore::new(None, None);
    let desktop = FakeDesktop::new();
    let on = json!({ "on": true });
    let v = answer(&store, &desktop, &on, &nobody, &QUICK, None, Caller::STAYS);
    assert_eq!(v["isError"], true);
    assert!(text(&v).contains("no state folder"), "{v}");
    assert!(!store.confirm.on());
}

#[test]
fn every_change_and_every_question_about_it_is_logged() {
    let dir = scratch("setting-log");
    let setting = Setting::new(&dir, None);
    acting_as("tester", || {
        setting.set(true, false);
        setting.set(true, false);
        setting.set(false, false);
        setting.set(false, true);
    });
    let day = fs::read_dir(dir.join("audit")).unwrap().next().unwrap();
    let lines = fs::read_to_string(day.unwrap().path()).unwrap();
    let said: Vec<(String, String)> = lines
        .lines()
        .map(|line| -> Value { serde_json::from_str(line).unwrap() })
        .map(|v| {
            assert_eq!(v["client"], "tester");
            let word = |key: &str| v[key].as_str().unwrap_or("").to_string();
            (word("confirm"), word("answer"))
        })
        .collect();
    let said: Vec<(&str, &str)> = said.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    assert_eq!(
        said,
        [
            ("on", ""),
            ("ask off", "no"),
            ("ask off", "yes"),
            ("off", "")
        ]
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Which steps are looked at at all.
#[test]
fn enter_and_space_press_and_no_other_key_does() {
    for chord in [
        "enter",
        "return",
        "Space",
        "ctrl+enter",
        "shift+space",
        " enter ",
    ] {
        assert!(presses(&key(chord)), "{chord}");
    }
    for chord in [
        "tab",
        "a",
        "ctrl+s",
        "escape",
        "delete",
        "enter+a+b",
        "",
        "f5",
    ] {
        assert!(!presses(&key(chord)), "{chord}");
    }
}

/// Which texts are looked at. A line break is typed as Enter; the others are
/// signs that some system could take for Enter or Space.
#[test]
fn a_space_and_a_line_break_in_a_text_press_and_a_tab_does_not() {
    for text in ["\n", " ", "a b", "ab\n", "\r\n", "\u{3}", "\u{a0}", "\t\n"] {
        assert!(presses(&typed(text)), "{text:?}");
        assert!(presses(&typed_into("e1", text)), "{text:?}");
    }
    for text in ["", "ab", "\t", "a\tb", "Grüße", "日本語"] {
        assert!(!presses(&typed(text)), "{text:?}");
    }
    let paste = Step::Paste {
        text: "\n".into(),
        into: None,
    };
    assert!(!presses(&paste));
    assert!(presses(&drag(SEND, SEND)));
}

#[test]
fn status_gets_no_extra_line_from_here_today() {
    let trial = Trial::new("extra", |_| Ok(true));
    for confirm in [None, Some(&trial.store.confirm)] {
        assert_eq!(status_extra(confirm), StatusExtra::default());
    }
}

#[test]
fn an_extra_line_of_status_comes_last_and_changes_no_field_that_is_there() {
    let extra = StatusExtra {
        lines: vec!["test build".into(), "assistive input counts".into()],
        data: json!({ "test_build": true, "state": "other" })
            .as_object()
            .cloned()
            .unwrap(),
    };
    let mut text = String::from("ready\n");
    let mut data = json!({ "state": "ready" }).as_object().cloned().unwrap();
    StatusExtra::default().add_to(&mut text, &mut data);
    assert_eq!((text.as_str(), data.len()), ("ready\n", 1));
    extra.add_to(&mut text, &mut data);
    assert_eq!(text, "ready\ntest build\nassistive input counts\n");
    assert_eq!(
        Value::Object(data),
        json!({ "state": "ready", "test_build": true })
    );
}
