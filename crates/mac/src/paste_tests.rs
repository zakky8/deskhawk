//! `paste`, the clipboard and the installed programs against the pretend
//! desktop. The order of a paste and what comes back after it are tested in
//! `deskhawk_scene::paste` and in `board.rs`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use deskhawk_core::{Anywhere, Bounds, Error, Program, Result, StepResult};
use deskhawk_scene::paste::pretend::{plain, Content};
use deskhawk_scene::paste::{NOT_IN_FIELD, NOT_WHOLE, PASSWORD};

use super::*;

fn paste(into: Option<&str>) -> Step {
    Step::Paste {
        text: "Gr\u{FC}\u{DF}e\n\u{4F60}\u{597D}".into(),
        into: into.map(Into::into),
    }
}

/// The value of the field "Name".
fn name(sys: &FakeSys) -> String {
    let state = sys.lock();
    let field = state.trees[&1].iter().find(|n| n.name == "Name").unwrap();
    field.value.clone().unwrap()
}

const OLD: &str = "what the person copied";

/// Nothing was pasted, and the clipboard is as the person left it.
fn untouched(sys: &FakeSys, r: &StepResult) {
    assert_eq!(r.effect, Effect::Refused, "{}", r.detail);
    assert_eq!(r.route, "none");
    assert!(sys.lock().sent.is_empty(), "{}", r.detail);
    assert_eq!(sys.clipboard.now(), plain(OLD), "{}", r.detail);
}

#[test]
fn a_paste_puts_the_text_into_the_field_and_the_old_content_back() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(&desk, paste(Some("e3")));
    assert_eq!(
        (r.effect, r.route.as_str(), r.detail.as_str()),
        (Effect::Confirmed, "clipboard", "")
    );
    assert_eq!(r.step, "paste <8 chars> into e3");
    assert_eq!(name(&sys), "AdaGr\u{FC}\u{DF}e\n\u{4F60}\u{597D}");
    assert_eq!(sys.clipboard.now(), plain(OLD));
    let state = sys.lock();
    assert_eq!(state.focus_set, [2]);
    assert_eq!(state.sent, plan::chord_plan(&parse_chord("cmd+v").unwrap()));
}

#[test]
fn a_paste_without_a_field_goes_to_the_one_with_the_focus() {
    let (sys, desk) = desktop();
    sys.edit(1, 2, |field| field.focused = true);
    let r = one(&desk, paste(None));
    assert_eq!(
        (r.effect, r.route.as_str()),
        (Effect::Confirmed, "clipboard")
    );
    assert_eq!(r.step, "paste <8 chars>");
    assert!(sys.lock().focus_set.is_empty());
    assert!(name(&sys).starts_with("AdaGr"));

    sys.lock().windows.clear();
    let r = one(&desk, paste(None));
    assert_eq!(r.effect, Effect::Refused);
    assert_eq!(r.detail, "no window has the keyboard");
}

/// The focus goes to another element of the window once the text is lent.
#[test]
fn a_paste_that_names_a_field_goes_to_no_other() {
    for into in [Some("e3"), None] {
        let (sys, desk) = desktop();
        see(&desk);
        sys.edit(1, 2, |name| name.focused = true);
        sys.lock().at_lend = Some(Box::new(|sys| {
            sys.edit(1, 2, |name| name.focused = false);
            sys.edit(1, 9, |more| more.focused = true);
        }));
        let r = one(&desk, paste(into));
        if into.is_some() {
            assert_eq!(r.detail, NOT_IN_FIELD);
            untouched(&sys, &r);
        } else {
            assert_eq!(r.error, None, "{}", r.detail);
            assert!(!sys.lock().sent.is_empty());
        }
    }
}

/// A combo box gives the focus to the text in it.
#[test]
fn a_part_of_the_named_field_counts_as_the_field() {
    let (sys, desk) = desktop();
    // Right after "Name", and deeper.
    let text = node(20, 50004, "Text", 2);
    sys.lock().trees.get_mut(&1).unwrap().insert(3, text);
    let field = ref_of(&desk, 1, "Name");
    sys.lock().at_lend = Some(Box::new(|sys| {
        sys.edit(1, 2, |name| name.focused = false);
        sys.edit(1, 20, |text| text.focused = true);
    }));
    let r = one(&desk, paste(Some(&field)));
    assert_eq!(r.error, None, "{}", r.detail);
    assert_eq!(name(&sys), "Ada");
    let text = sys.lock().trees[&1][3].value.clone();
    assert!(text.is_some_and(|text| text.starts_with("Gr")));
}

#[test]
fn a_paste_into_a_password_field_is_refused() {
    let (sys, desk) = desktop();
    see(&desk);
    let changes = sys.clipboard.count();
    let r = one(&desk, paste(Some("e4")));
    assert_eq!(
        (r.error, r.detail.as_str()),
        (Some(ErrorCode::Refused), PASSWORD)
    );
    untouched(&sys, &r);
    // The field looked like any other when its window was read.
    for (focused, says) in [(Some(true), PASSWORD), (None, "it cannot be told")] {
        sys.lock().focused_password = focused;
        for into in [Some("e3"), None] {
            let r = one(&desk, paste(into));
            assert!(r.detail.starts_with(says), "{}", r.detail);
            untouched(&sys, &r);
        }
    }
    assert_eq!(sys.clipboard.count(), changes);
}

#[test]
fn a_paste_among_too_many_steps_is_refused_with_them() {
    let (sys, desk) = desktop();
    sys.edit(1, 2, |field| field.focused = true);
    let mut steps = vec![paste(None)];
    steps.resize(MAX_STEPS + 1, Step::Wait { ms: 0 });
    for r in desk.act(&steps, false) {
        assert_eq!(r.error, Some(ErrorCode::Invalid), "{}", r.detail);
        untouched(&sys, &r);
    }
    // One step less, and all of them run.
    let results = desk.act(&steps[..MAX_STEPS], false);
    assert_eq!(results[0].effect, Effect::Confirmed);
}

/// A limit that can end while a paste is under way, and counts the questions.
#[derive(Default)]
struct Limit {
    over: AtomicBool,
    asked: AtomicUsize,
}

impl Bounds for Limit {
    fn points(&self, _points: &[(i32, i32)]) -> Result<()> {
        unreachable!("a paste uses no mouse")
    }
    fn keyboard(&self) -> Result<()> {
        self.program("")
    }
    fn program(&self, _app: &str) -> Result<()> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.over.load(Ordering::SeqCst) {
            return Err(Error::new(ErrorCode::OutOfScope, "outside the limit"));
        }
        Ok(())
    }
}

type Happens = fn(&FakeSys, &Limit);

/// What can come between a step and its action, whatever it is.
const HAPPENS: [(ErrorCode, Happens); 3] = [
    (ErrorCode::Paused, |sys, _| {
        let guard = sys.lock().guard.clone().unwrap();
        guard.on_event(&pointer());
    }),
    (ErrorCode::Stopped, |sys, _| {
        let guard = sys.lock().guard.clone().unwrap();
        guard.stop("asked");
    }),
    (ErrorCode::OutOfScope, |_, limit| {
        limit.over.store(true, Ordering::SeqCst);
    }),
];

#[test]
fn what_changes_once_the_text_is_on_the_clipboard_ends_the_paste_before_the_keys() {
    let cases: [(ErrorCode, Happens); 4] = [
        (ErrorCode::Refused, |sys, _| {
            let rect = Rect::new(0, 0, 800, 600);
            let tree = vec![node(200, 50032, "Other", 0)];
            sys.add_window(window(2, 9, "Other", rect, true), tree);
        }),
        (ErrorCode::Refused, |sys, _| {
            // A dialog that the app itself puts over its window.
            let rect = Rect::new(300, 200, 200, 200);
            let tree = vec![node(200, 50032, "Save", 0)];
            sys.add_window(window(2, 7, "Save", rect, true), tree);
        }),
        (ErrorCode::Refused, |sys, _| {
            sys.lock().focused_password = Some(true);
        }),
        (ErrorCode::Refused, |sys, _| {
            sys.lock().focused_password = None;
        }),
    ];
    for (at, (code, happens)) in HAPPENS.into_iter().chain(cases).enumerate() {
        for into in [Some("e3"), None] {
            let (sys, desk) = desktop();
            see(&desk);
            let limit = Arc::new(Limit::default());
            let seen = limit.clone();
            sys.lock().at_lend = Some(Box::new(move |sys| happens(sys, &seen)));
            let r = desk.act_within(&paste(into), &*limit).unwrap();
            assert_eq!(r.error, Some(code), "{at}: {}", r.detail);
            untouched(&sys, &r);
            assert_eq!(sys.clipboard.count(), 3, "{at}: it was lent and is back");
            assert!(sys.lock().at_lend.is_none());
        }
    }
}

/// The app names another of its windows than the one in front.
#[test]
fn a_paste_is_not_for_a_window_whose_app_gives_the_keys_to_another() {
    let (sys, desk) = desktop();
    let changes = sys.clipboard.count();
    sys.lock().key_window = Some(false);
    let r = one(&desk, paste(None));
    assert_eq!(r.detail, "another window has the keyboard now");
    untouched(&sys, &r);
    assert_eq!(sys.clipboard.count(), changes);

    // A dialog comes up and the app says that the window behind it keeps
    // the keys. A paste that names its field goes there; without a field it
    // was for what is in front.
    for into in [Some("e3"), None] {
        let (sys, desk) = desktop();
        see(&desk);
        sys.lock().keys_to = Some(1);
        sys.lock().at_lend = Some(Box::new(|sys| {
            let (info, tree) = over_all(7);
            sys.add_window(info, tree);
        }));
        let r = one(&desk, paste(into));
        if into.is_some() {
            assert_eq!(r.effect, Effect::Confirmed, "{}", r.detail);
        } else {
            assert_eq!(r.detail, "another window has the keyboard now");
            untouched(&sys, &r);
        }
    }
}

#[test]
fn a_window_that_comes_while_the_app_is_asked_gets_nothing_from_a_paste() {
    // The app is asked whether its window has the keys: to bring the window
    // to the front, to follow the focus, before the text is lent and right
    // before the keys. And it is asked about the focus.
    let asked = [Some(3), Some(4), None].map(|n| (Some("e3"), n));
    let unnamed = [Some(1), Some(2), None].map(|n| (None, n));
    for (into, at_keys) in asked.into_iter().chain(unnamed) {
        // The app's own dialog is not what the paste is for either.
        for pid in [9, 7] {
            let (sys, desk) = desktop();
            see(&desk);
            {
                let mut s = sys.lock();
                let (info, tree) = over_all(pid);
                match at_keys {
                    Some(n) => s.up_at_keys = Some((n, info, tree)),
                    None => s.up_at_read = Some((info, tree)),
                }
            }
            let r = one(&desk, paste(into));
            let s = sys.lock();
            assert!(s.up_at_keys.is_none() && s.up_at_read.is_none(), "it came");
            drop(s);
            kept_from_cover(&sys, &r);
            untouched(&sys, &r);
        }
    }
}

/// It comes when the app is asked once the field should have the focus.
#[test]
fn a_window_that_comes_with_the_focus_ends_the_paste_there() {
    let (sys, desk) = desktop();
    see(&desk);
    let (info, tree) = over_all(9);
    sys.lock().up_at_keys = Some((2, info, tree));
    let r = one(&desk, paste(Some("e3")));
    assert_eq!(r.detail, "the element's window is not in front");
    untouched(&sys, &r);
}

#[test]
fn what_waited_for_its_turn_asks_the_person_the_stop_and_the_limit_again() {
    let notes = app("Notes", "/Applications/Notes.app");
    for (code, happens) in HAPPENS {
        let (sys, desk) = desktop_with(long_pause(), |_| {});
        see(&desk);
        let open = Step::Open {
            target: "Notes".into(),
        };
        let limit = Limit::default();
        let run = |step| match step {
            Step::Open { .. } => desk.open_program(&notes, &limit).unwrap(),
            step => desk.act_within(&step, &limit).unwrap(),
        };
        let changes = sys.clipboard.count();
        let steps = vec![paste(Some("e3")), paste(None), open];
        for r in in_line(&desk, steps, run, || happens(&sys, &limit)) {
            assert_eq!(r.error, Some(code), "{}: {}", r.step, r.detail);
            untouched(&sys, &r);
        }
        assert_eq!(sys.clipboard.count(), changes);
        assert!(sys.lock().opened.is_empty());
    }
}

/// A key of another call would meet the text on the clipboard.
#[test]
fn no_other_step_comes_between_a_paste_and_the_old_content() {
    let (sys, desk) = desktop();
    see(&desk);
    // The field cannot be read, so the text stays for two seconds.
    sys.lock().text_hidden = true;
    std::thread::scope(|calls| {
        let pasting = calls.spawn(|| one(&desk, paste(Some("e3"))).error);
        while sys.clipboard.now() == plain(OLD) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let r = one(&desk, Step::Key { chord: "w".into() });
        assert_eq!(sys.clipboard.now(), plain(OLD));
        assert_eq!((r.error, pasting.join().unwrap()), (None, None));
    });
    let keys = |chord| plan::chord_plan(&parse_chord(chord).unwrap());
    assert_eq!(sys.lock().sent, [keys("cmd+v"), keys("w")].concat());
}

#[test]
fn a_paste_outside_the_limit_does_not_touch_the_clipboard() {
    let (sys, desk) = desktop();
    see(&desk);
    let changes = sys.clipboard.count();
    let limit = Limit::default();
    limit.over.store(true, Ordering::SeqCst);
    let r = desk.act_within(&paste(Some("e3")), &limit).unwrap();
    assert_eq!(r.error, Some(ErrorCode::OutOfScope));
    untouched(&sys, &r);
    assert_eq!(sys.clipboard.count(), changes);
}

#[test]
fn a_paste_waits_for_the_person_and_obeys_a_stop() {
    let cfg = MacConfig {
        guard: GuardConfig {
            pause_ms: 60_000,
            ..GuardConfig::default()
        },
        ..config()
    };
    let (sys, desk) = desktop_with(cfg, |_| {});
    see(&desk);
    sys.lock().guard.clone().unwrap().on_event(&pointer());
    let r = one(&desk, paste(Some("e3")));
    assert_eq!(r.error, Some(ErrorCode::Paused));
    untouched(&sys, &r);
    assert!(sys.lock().focus_set.is_empty());

    desk.stop("asked");
    let limit = Limit::default();
    let r = desk.act_within(&paste(Some("e3")), &limit).unwrap();
    assert_eq!(r.error, Some(ErrorCode::Stopped));
    untouched(&sys, &r);
    assert_eq!(limit.asked.load(Ordering::SeqCst), 0);
}

/// The step waits for its turn, or for the person, who is soon done.
#[test]
fn a_paste_without_a_field_is_not_for_a_window_that_comes_while_it_waits() {
    for person in [false, true] {
        let (sys, desk) = desktop();
        let changes = sys.clipboard.count();
        if person {
            sys.lock().guard.clone().unwrap().on_event(&pointer());
        }
        let come = || {
            let (info, tree) = over_all(9);
            sys.add_window(info, tree);
        };
        for r in in_line(&desk, vec![paste(None)], |step| one(&desk, step), come) {
            kept_from_cover(&sys, &r);
            untouched(&sys, &r);
        }
        assert_eq!(sys.clipboard.count(), changes);
    }
}

#[test]
fn a_paste_is_confirmed_by_its_field_only() {
    // The field stays as it is while something else in the window changes.
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().paste_ignored = true;
    sys.lock().at_lend = Some(Box::new(|sys| {
        sys.edit(1, 5, |other| other.name.push('*'));
    }));
    let r = one(&desk, paste(Some("e3")));
    assert_eq!(r.effect, Effect::Unverified);
    let says = "the field was read and has not changed; if the app comes";
    assert!(r.detail.starts_with(says), "{}", r.detail);
    assert!(!r.changes.is_empty());
    assert_eq!(sys.clipboard.now(), plain(OLD));

    // The field cannot be read.
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().text_hidden = true;
    let r = one(&desk, paste(Some("e3")));
    assert_eq!(r.effect, Effect::Unverified);
    assert!(r.detail.starts_with("the field cannot be read"));
    assert_eq!(sys.clipboard.now(), plain(OLD));
}

#[test]
fn content_that_could_not_be_put_back_refuses_the_paste() {
    let (sys, desk) = desktop();
    see(&desk);
    let picture = Content {
        whole: false,
        ..plain("")
    };
    sys.clipboard.put(picture.clone());
    let r = one(&desk, paste(Some("e3")));
    assert_eq!((r.effect, r.detail.as_str()), (Effect::Refused, NOT_WHOLE));
    assert_eq!(sys.clipboard.now(), picture);
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn a_text_that_no_paste_takes_is_refused_before_anything() {
    let (sys, desk) = desktop();
    let r = one(
        &desk,
        Step::Paste {
            text: "x".repeat(deskhawk_core::MAX_PASTE_CHARS + 1),
            into: Some("e99".into()),
        },
    );
    assert_eq!(r.error, Some(ErrorCode::Invalid));
    untouched(&sys, &r);
}

fn app(name: &str, id: &str) -> Program {
    Program {
        name: name.into(),
        app: name.to_lowercase(),
        id: id.into(),
    }
}

#[test]
fn programs_come_in_the_order_of_their_names() {
    let (sys, desk) = desktop();
    sys.lock().programs = vec![
        app("b", "/3"),
        app("B", "/2"),
        app("a", "/4"),
        app("C", "/1"),
    ];
    let ids: Vec<String> = desk.programs().unwrap().into_iter().map(|p| p.id).collect();
    assert_eq!(ids, ["/4", "/2", "/3", "/1"]);
}

#[test]
fn a_program_opens_by_the_path_of_its_bundle() {
    let (sys, desk) = desktop();
    let rect = Rect::new(50, 50, 400, 300);
    let tree = vec![node(200, 50032, "Untitled", 0)];
    sys.lock().open_makes = Some((window(2, 9, "Untitled", rect, true), tree));
    let notes = app("Notes; say hi", "/Applications/Notes.app");
    let r = desk.open_program(&notes, &Anywhere).unwrap();
    assert_eq!((r.effect, r.route.as_str()), (Effect::Confirmed, "shell"));
    assert_eq!(r.step, "open Notes; say hi");
    assert_eq!(
        sys.lock().opened,
        [OpenTarget::Path("/Applications/Notes.app".into())]
    );
}

#[test]
fn a_program_opens_only_after_the_limit_the_person_and_the_stop_allow_it() {
    let cfg = MacConfig {
        guard: GuardConfig {
            pause_ms: 60_000,
            ..GuardConfig::default()
        },
        ..config()
    };
    let (sys, desk) = desktop_with(cfg, |_| {});
    let notes = app("Notes", "/Applications/Notes.app");
    let limit = Limit::default();
    limit.over.store(true, Ordering::SeqCst);
    let r = desk.open_program(&notes, &limit).unwrap();
    assert_eq!(r.error, Some(ErrorCode::OutOfScope));
    sys.lock().guard.clone().unwrap().on_event(&pointer());
    let r = desk.open_program(&notes, &Anywhere).unwrap();
    assert_eq!(r.error, Some(ErrorCode::Paused));
    desk.stop("asked");
    let r = desk.open_program(&notes, &Anywhere).unwrap();
    assert_eq!(r.error, Some(ErrorCode::Stopped));
    assert_eq!(r.detail, "stopped: asked");
    assert!(sys.lock().opened.is_empty());
}

/// Allows every program, and something happens while it is asked.
struct Meanwhile<'a>(&'a (dyn Fn() + Sync));

impl Bounds for Meanwhile<'_> {
    fn points(&self, _points: &[(i32, i32)]) -> Result<()> {
        unreachable!("opening uses no mouse")
    }
    fn keyboard(&self) -> Result<()> {
        unreachable!("opening uses no keys")
    }
    fn program(&self, _app: &str) -> Result<()> {
        (self.0)();
        Ok(())
    }
}

#[test]
fn a_person_or_a_stop_that_comes_while_the_limit_is_asked_holds_a_program_back() {
    for (code, stops) in [(ErrorCode::Paused, false), (ErrorCode::Stopped, true)] {
        let (sys, desk) = desktop();
        let guard = sys.lock().guard.clone().unwrap();
        let limit = Meanwhile(&|| {
            if stops {
                guard.stop("asked");
            } else {
                guard.on_event(&pointer());
            }
        });
        let notes = app("Notes", "/Applications/Notes.app");
        let r = desk.open_program(&notes, &limit).unwrap();
        assert_eq!(r.error, Some(code));
        assert!(sys.lock().opened.is_empty());
    }
}

#[test]
fn a_program_keeps_its_turn_until_it_starts() {
    let (_sys, desk) = desktop();
    let taken = AtomicBool::new(false);
    let limit = Meanwhile(&|| {
        let turn = desk.engine.turn.take(Duration::ZERO, &|| Ok(()));
        taken.store(turn.is_err(), Ordering::SeqCst);
    });
    let notes = app("Notes", "/Applications/Notes.app");
    let r = desk.open_program(&notes, &limit).unwrap();
    assert_eq!(r.error, None, "{}", r.detail);
    assert!(taken.load(Ordering::SeqCst));
}

#[test]
fn a_program_opens_once_the_person_has_paused() {
    let cfg = MacConfig {
        guard: GuardConfig {
            pause_ms: 120,
            ..GuardConfig::default()
        },
        ..config()
    };
    let (sys, desk) = desktop_with(cfg, |_| {});
    sys.lock().guard.clone().unwrap().on_event(&pointer());
    let started = Instant::now();
    let notes = app("Notes", "/Applications/Notes.app");
    let r = desk.open_program(&notes, &Anywhere).unwrap();
    assert_eq!((r.route.as_str(), r.error), ("shell", None));
    // No window comes up, and that can be seen.
    assert_eq!(r.effect, Effect::NoChange);
    assert!(started.elapsed() >= Duration::from_millis(100));
    assert_eq!(sys.lock().opened.len(), 1);
}

#[test]
fn the_clipboard_is_the_systems() {
    let (sys, desk) = desktop();
    let mark = desk.clipboard_mark().unwrap();
    assert_eq!(mark, sys.clipboard.count());
    assert_eq!(desk.clipboard_text(mark).unwrap(), OLD);
}
