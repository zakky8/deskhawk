//! `paste`, the clipboard and the installed programs against the scripted
//! system. The order of a paste and what comes back after it are tested in
//! `deskhawk_scene::paste` and in `selection.rs`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use deskhawk_core::{Anywhere, Bounds, StepResult, MAX_STEPS};
use deskhawk_scene::paste::pretend::Content;
use deskhawk_scene::paste::{NOT_IN_FIELD, NOT_WHOLE, PASSWORD};

use super::*;

fn paste(into: Option<&str>) -> Step {
    Step::Paste {
        text: "Gr\u{FC}\u{DF}e\n\u{4F60}\u{597D}".into(),
        into: into.map(Into::into),
    }
}

fn one(d: &LinuxDesktop, step: Step) -> StepResult {
    d.act(&[step], true).swap_remove(0)
}

/// The value of the field "Name".
fn name(fake: &Fake) -> Option<String> {
    fake.state().node_mut(1, "Name").value.clone()
}

const OLD: &str = "what the person copied";

/// Nothing was pasted, and the clipboard is as the person left it.
fn untouched(fake: &Fake, r: &StepResult) {
    assert_eq!(r.effect, Effect::Refused, "{}", r.detail);
    assert_eq!(r.route, "none");
    let pressed = fake.state().inputs.iter().any(|i| i.starts_with("press"));
    assert!(!pressed, "{}", r.detail);
    assert_eq!(fake.clipboard.now(), plain(OLD), "{}", r.detail);
}

#[test]
fn a_paste_puts_the_text_into_the_field_and_the_old_content_back() {
    let fake = editor();
    let d = fake.desktop();
    let field = ref_of(&d, "Name");
    let r = one(&d, paste(Some(&field)));
    assert_eq!(
        (r.effect, r.route.as_str(), r.detail.as_str()),
        (Effect::Confirmed, "clipboard", "")
    );
    assert_eq!(r.step, format!("paste <8 chars> into {field}"));
    let pasted = "Gr\u{FC}\u{DF}e\n\u{4F60}\u{597D}";
    assert_eq!(name(&fake).as_deref(), Some(pasted));
    assert_eq!(fake.clipboard.now(), plain(OLD));
    assert_eq!(fake.state().inputs, ["activate 1", "press 2 keys"]);
}

#[test]
fn a_paste_without_a_field_goes_to_the_one_with_the_focus() {
    let fake = editor();
    let d = fake.desktop();
    fake.state().focus = Some("/w1/Name".into());
    let r = one(&d, paste(None));
    assert_eq!(
        (r.effect, r.route.as_str()),
        (Effect::Confirmed, "clipboard")
    );
    assert_eq!(r.step, "paste <8 chars>");
    assert_eq!(fake.state().inputs, ["press 2 keys"]);
    assert!(fake.state().ops.is_empty());
    assert!(name(&fake).is_some_and(|name| name.starts_with("Gr")));

    // The focus that was told of last is in a window that is not in front.
    fake.add(window(2, "Other", false), vec![node(CT_EDIT, "Field", 1)]);
    fake.state().focus = Some("/w2/Field".into());
    fake.state().inputs.clear();
    let r = one(&d, paste(None));
    assert!(r.detail.starts_with("it cannot be told"), "{}", r.detail);
    untouched(&fake, &r);

    fake.state().windows.clear();
    fake.hub.windows_dirty();
    let r = one(&d, paste(None));
    assert_eq!(r.detail, "no window has the keyboard");
    untouched(&fake, &r);
}

/// The focus goes to another field of the window once the text is lent.
#[test]
fn a_paste_that_names_a_field_goes_to_no_other() {
    for named in [true, false] {
        let fake = editor();
        let d = fake.desktop();
        let field = ref_of(&d, "Name");
        fake.state().focus = Some("/w1/Name".into());
        fake.state().meanwhile = Some(Box::new(|fake| {
            fake.state().focus = Some("/w1/Plain".into());
        }));
        let r = one(&d, paste(named.then_some(&field)));
        if named {
            assert_eq!(r.detail, NOT_IN_FIELD);
            untouched(&fake, &r);
        } else {
            assert_eq!(r.error, None, "{}", r.detail);
            assert_eq!(fake.sent(), ["press 2 keys"]);
        }
    }
}

/// A combo box gives the focus to the entry in it.
#[test]
fn a_part_of_the_named_field_counts_as_the_field() {
    let into_the_entry: OnOp = Box::new(|s, path, op| {
        if *op == ElementOp::Focus {
            s.focus = Some(format!("{path}/entry"));
        }
        Ok(())
    });
    let fake = Fake::new(full(), into_the_entry);
    let entry = node(CT_EDIT, "Size/entry", 2);
    let tree = vec![node(CT_COMBOBOX, "Size", 1), entry];
    fake.add(window(1, "Notes", true), tree);
    let d = fake.desktop();
    let r = one(&d, paste(Some(&ref_of(&d, "Size"))));
    assert_eq!(r.error, None, "{}", r.detail);
    assert_eq!(fake.sent(), ["press 2 keys"]);
    let entry = fake.state().node_mut(1, "Size/entry").value.clone();
    assert!(entry.is_some_and(|text| text.starts_with("Gr")));
}

#[test]
fn a_paste_into_a_password_field_is_refused() {
    let fake = editor();
    let d = fake.desktop();
    let secret = ref_of(&d, "Secret");
    let changes = fake.clipboard.count();
    let r = one(&d, paste(Some(&secret)));
    assert_eq!(
        (r.error, r.detail.as_str()),
        (Some(ErrorCode::Refused), PASSWORD)
    );
    untouched(&fake, &r);
    assert!(fake.state().inputs.is_empty());
    assert_eq!(fake.clipboard.count(), changes);
    // The field looked like any other when its window was read.
    type Change = fn(&mut State);
    let cases: [(&str, Change); 2] = [
        (PASSWORD, |s| s.node_mut(1, "Name").password = true),
        ("it cannot be told", |s| s.role_unknown = true),
    ];
    for (says, change) in cases {
        for named in [true, false] {
            let fake = editor();
            let d = fake.desktop();
            let field = ref_of(&d, "Name");
            fake.state().focus = Some("/w1/Name".into());
            change(&mut fake.state());
            let r = one(&d, paste(named.then_some(&field)));
            assert!(r.detail.starts_with(says), "{}", r.detail);
            untouched(&fake, &r);
            assert_eq!(fake.clipboard.count(), changes);
        }
    }
}

#[test]
fn a_paste_among_too_many_steps_is_refused_with_them() {
    let fake = editor();
    let d = fake.desktop();
    fake.state().focus = Some("/w1/Name".into());
    let mut steps = vec![paste(None)];
    steps.resize(MAX_STEPS + 1, Step::Wait { ms: 0 });
    for r in d.act(&steps, false) {
        assert_eq!(r.error, Some(ErrorCode::Invalid), "{}", r.detail);
        untouched(&fake, &r);
    }
    // One step less, and all of them run.
    let results = d.act(&steps[..MAX_STEPS], false);
    assert_eq!(results[0].effect, Effect::Confirmed);
}

/// A limit that can end while a step is under way, and counts the questions.
#[derive(Default)]
struct Limit {
    over: AtomicBool,
    asked: AtomicUsize,
}

impl Bounds for Limit {
    fn points(&self, _points: &[(i32, i32)]) -> Result<()> {
        unreachable!("neither step uses the mouse")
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

type Happens = fn(&Fake, &Limit);

/// What can come between a step and its action, whatever it is.
const HAPPENS: [(ErrorCode, Happens); 3] = [
    (ErrorCode::Paused, |fake, _| {
        fake.hub.guard.note_user_input();
    }),
    (ErrorCode::Stopped, |fake, _| fake.hub.guard.stop("asked")),
    (ErrorCode::OutOfScope, |_, limit| {
        limit.over.store(true, Ordering::SeqCst);
    }),
];

#[test]
fn what_changes_once_the_text_is_on_the_clipboard_ends_the_paste_before_the_keys() {
    let cases: [(ErrorCode, Happens); 4] = [
        (ErrorCode::Refused, |fake, _| {
            // The list of windows is not old enough to be fetched again.
            let mut s = fake.state();
            s.windows[0].focused = false;
            s.windows.push(window(2, "Other", true));
        }),
        (ErrorCode::Refused, |fake, _| {
            fake.state().node_mut(1, "Name").password = true;
        }),
        (ErrorCode::Refused, |fake, _| {
            fake.state().focus = Some("/w1/Secret".into());
        }),
        (ErrorCode::Refused, |fake, _| fake.state().focus = None),
    ];
    for (at, (code, happens)) in HAPPENS.into_iter().chain(cases).enumerate() {
        for named in [true, false] {
            let fake = editor();
            let d = fake.desktop();
            let field = ref_of(&d, "Name");
            fake.state().focus = Some("/w1/Name".into());
            let limit = Arc::new(Limit::default());
            let seen = limit.clone();
            fake.state().meanwhile = Some(Box::new(move |fake| happens(fake, &seen)));
            let step = paste(named.then_some(&field));
            let r = d.act_within(&step, &*limit).unwrap();
            assert_eq!(r.error, Some(code), "{at}: {}", r.detail);
            untouched(&fake, &r);
            assert_eq!(fake.clipboard.count(), 3, "{at}: it was lent and is back");
            assert!(fake.state().meanwhile.is_none());
        }
    }
}

#[test]
fn a_paste_outside_the_limit_does_not_touch_the_clipboard() {
    let fake = editor();
    let d = fake.desktop();
    let field = ref_of(&d, "Name");
    let changes = fake.clipboard.count();
    let limit = Limit::default();
    limit.over.store(true, Ordering::SeqCst);
    let r = d.act_within(&paste(Some(&field)), &limit).unwrap();
    assert_eq!(r.error, Some(ErrorCode::OutOfScope));
    untouched(&fake, &r);
    assert_eq!(fake.clipboard.count(), changes);
}

#[test]
fn a_paste_waits_for_the_person_and_obeys_a_stop() {
    let fake = editor();
    let d = fake.desktop();
    let field = ref_of(&d, "Name");
    fake.hub.guard.note_user_input();
    let r = one(&d, paste(Some(&field)));
    assert_eq!(r.error, Some(ErrorCode::Paused));
    untouched(&fake, &r);

    d.stop("asked");
    let limit = Limit::default();
    let r = d.act_within(&paste(Some(&field)), &limit).unwrap();
    assert_eq!(r.error, Some(ErrorCode::Stopped));
    untouched(&fake, &r);
    assert_eq!(limit.asked.load(Ordering::SeqCst), 0);
    let state = fake.state();
    assert!(state.inputs.is_empty() && state.ops.is_empty());
}

/// The step waits for its turn, or for the person, who is soon done.
#[test]
fn a_paste_without_a_field_is_not_for_a_window_that_comes_while_it_waits() {
    for person in [false, true] {
        let mut fake = editor();
        Arc::get_mut(&mut fake).unwrap().hub = Hub::new(1000, 4096);
        let d = fake.desktop();
        fake.state().focus = Some("/w1/Name".into());
        let changes = fake.clipboard.count();
        if person {
            fake.hub.guard.note_user_input();
        }
        let come = || {
            fake.state().windows[0].focused = false;
            fake.add(window(2, "Chat", true), vec![node(CT_EDIT, "Field", 1)]);
            fake.state().focus = Some("/w2/Field".into());
            fake.hub.windows_dirty();
        };
        for r in in_line(&d, vec![paste(None)], |step| one(&d, step), come) {
            kept_from_chat(&fake, &r);
            untouched(&fake, &r);
        }
        assert_eq!(fake.clipboard.count(), changes);
    }
}

#[test]
fn a_window_that_comes_while_the_app_is_asked_gets_nothing_from_a_paste() {
    for named in [true, false] {
        // The editor's own dialog is not what the paste is for either.
        for pid in [200, 100] {
            let fake = editor();
            let d = fake.desktop();
            let field = ref_of(&d, "Name");
            fake.state().focus = Some("/w1/Name".into());
            fake.state().up_at_read = Some(chat(pid));
            let changes = fake.clipboard.count();
            let r = one(&d, paste(named.then_some(&field)));
            assert!(fake.state().up_at_read.is_none(), "it came");
            kept_from_chat(&fake, &r);
            untouched(&fake, &r);
            assert_eq!(fake.clipboard.count(), changes);
        }
    }
}

/// It comes while the app puts the focus into the field.
#[test]
fn a_window_that_comes_with_the_focus_ends_the_paste_there() {
    let comes: OnOp = Box::new(|s, _, op| {
        if *op == ElementOp::Focus {
            s.windows[0].focused = false;
            s.windows.insert(0, chat(200));
        }
        Ok(())
    });
    let fake = Fake::new(full(), comes);
    fake.add(window(1, "Notes", true), vec![node(CT_EDIT, "Name", 1)]);
    let d = fake.desktop();
    let r = one(&d, paste(Some(&ref_of(&d, "Name"))));
    assert_eq!(r.detail, "the element's window is not in front");
    untouched(&fake, &r);
}

#[test]
fn what_waited_for_its_turn_asks_the_person_the_stop_and_the_limit_again() {
    let notes = app("Notes", "org.example.Notes.desktop");
    for (code, happens) in HAPPENS {
        let fake = editor();
        let d = fake.desktop();
        let named = paste(Some(&ref_of(&d, "Name")));
        fake.state().focus = Some("/w1/Name".into());
        let open = Step::Open {
            target: "Notes".into(),
        };
        let limit = Limit::default();
        let run = |step| match step {
            Step::Open { .. } => d.open_program(&notes, &limit).unwrap(),
            step => d.act_within(&step, &limit).unwrap(),
        };
        let changes = fake.clipboard.count();
        let come = || happens(&fake, &limit);
        for r in in_line(&d, vec![named, paste(None), open], run, come) {
            assert_eq!(r.error, Some(code), "{}: {}", r.step, r.detail);
            untouched(&fake, &r);
        }
        assert_eq!(fake.clipboard.count(), changes);
        assert!(fake.state().opened.is_empty());
    }
}

/// A key of another call would meet the text on the clipboard.
#[test]
fn no_other_step_comes_between_a_paste_and_the_old_content() {
    let fake = editor();
    let d = fake.desktop();
    let field = ref_of(&d, "Name");
    // It cannot be read, so the text stays for two seconds.
    fake.state().text_hidden = true;
    std::thread::scope(|calls| {
        let pasting = calls.spawn(|| one(&d, paste(Some(&field))).error);
        while fake.clipboard.now() == plain(OLD) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let r = one(&d, Step::Key { chord: "w".into() });
        assert_eq!(fake.clipboard.now(), plain(OLD));
        assert_eq!((r.error, pasting.join().unwrap()), (None, None));
    });
    assert_eq!(fake.sent(), ["press 2 keys", "press 1 keys"]);
}

#[test]
fn a_program_keeps_its_turn_until_it_starts() {
    let fake = editor();
    let d = fake.desktop();
    let taken = Arc::new(AtomicBool::new(false));
    let (engine, seen) = (d.clone(), taken.clone());
    fake.state().meanwhile = Some(Box::new(move |_| {
        let turn = engine.engine.turn.take(Duration::ZERO, &|| Ok(()));
        seen.store(turn.is_err(), Ordering::SeqCst);
    }));
    let notes = app("Notes", "org.example.Notes.desktop");
    let r = d.open_program(&notes, &Anywhere).unwrap();
    assert_eq!(r.error, None, "{}", r.detail);
    assert!(taken.load(Ordering::SeqCst));
}

#[test]
fn a_paste_on_wayland_is_refused_before_anything() {
    let fake = editor();
    fake.state().caps = wayland();
    let d = fake.desktop();
    let field = ref_of(&d, "Name");
    let changes = fake.clipboard.count();
    fake.state().focus = Some("/w1/Name".into());
    for into in [Some(field.as_str()), None] {
        let r = one(&d, paste(into));
        assert_eq!(r.error, Some(ErrorCode::Unsupported));
        assert!(r.detail.contains("Wayland"), "{}", r.detail);
        untouched(&fake, &r);
    }
    assert!(fake.state().ops.is_empty());
    assert_eq!(fake.clipboard.count(), changes);
}

#[test]
fn a_paste_is_confirmed_by_its_field_only() {
    // The field stays as it is while something else in the window changes.
    let fake = editor();
    let d = fake.desktop();
    let field = ref_of(&d, "Name");
    fake.state().paste_ignored = true;
    fake.state().meanwhile = Some(Box::new(|fake| {
        fake.state().node_mut(1, "Ready").value = Some("busy".into());
    }));
    let r = one(&d, paste(Some(&field)));
    assert_eq!(r.effect, Effect::Unverified);
    let says = "the field was read and has not changed; if the app comes";
    assert!(r.detail.starts_with(says), "{}", r.detail);
    assert!(!r.changes.is_empty());
    assert_eq!(fake.clipboard.now(), plain(OLD));

    // The field cannot be read.
    let fake = editor();
    let d = fake.desktop();
    let field = ref_of(&d, "Name");
    fake.state().text_hidden = true;
    let r = one(&d, paste(Some(&field)));
    assert_eq!(r.effect, Effect::Unverified);
    assert!(r.detail.starts_with("the field cannot be read"));
    assert_eq!(fake.clipboard.now(), plain(OLD));
}

#[test]
fn content_that_could_not_be_put_back_refuses_the_paste() {
    let fake = editor();
    let d = fake.desktop();
    let field = ref_of(&d, "Name");
    let picture = Content {
        whole: false,
        ..plain("")
    };
    fake.clipboard.put(picture.clone());
    let r = one(&d, paste(Some(&field)));
    assert_eq!((r.effect, r.detail.as_str()), (Effect::Refused, NOT_WHOLE));
    assert_eq!(fake.clipboard.now(), picture);
    assert_eq!(fake.state().inputs, ["activate 1"]);
}

#[test]
fn a_text_that_no_paste_takes_is_refused_before_anything() {
    let fake = editor();
    let d = fake.desktop();
    let r = one(
        &d,
        Step::Paste {
            text: "x".repeat(deskhawk_core::MAX_PASTE_CHARS + 1),
            into: Some("e99".into()),
        },
    );
    assert_eq!(r.error, Some(ErrorCode::Invalid));
    untouched(&fake, &r);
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
    let fake = editor();
    fake.state().programs = vec![app("b", "3"), app("B", "2"), app("a", "4"), app("C", "1")];
    let programs = fake.desktop().programs().unwrap();
    let ids: Vec<&str> = programs.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["4", "2", "3", "1"]);
}

#[test]
fn a_program_opens_by_the_id_of_its_entry() {
    let fake = editor();
    // It works without real input too.
    fake.state().caps = wayland();
    fake.state().open_brings = Some(window(2, "Untitled", true));
    let notes = app("Notes; say hi", "org.example.Notes.desktop");
    let r = fake.desktop().open_program(&notes, &Anywhere).unwrap();
    assert_eq!((r.effect, r.route.as_str()), (Effect::Confirmed, "shell"));
    assert_eq!(r.step, "open Notes; say hi");
    assert_eq!(fake.state().opened, ["org.example.Notes.desktop"]);
}

#[test]
fn a_program_opens_only_after_the_limit_the_person_and_the_stop_allow_it() {
    let notes = app("Notes", "org.example.Notes.desktop");
    for (code, happens) in HAPPENS {
        for late in [false, true] {
            let fake = editor();
            let d = fake.desktop();
            let limit = Arc::new(Limit::default());
            if late {
                let seen = limit.clone();
                fake.state().meanwhile = Some(Box::new(move |fake| happens(fake, &seen)));
            } else {
                happens(&fake, &limit);
            }
            let r = d.open_program(&notes, &*limit).unwrap();
            assert_eq!((r.effect, r.error), (Effect::Refused, Some(code)), "{late}");
            assert!(fake.state().opened.is_empty());
        }
    }
}

#[test]
fn a_program_opens_once_the_person_has_paused() {
    let mut fake = editor();
    Arc::get_mut(&mut fake).unwrap().hub = Hub::new(120, 4096);
    let d = fake.desktop();
    fake.hub.guard.note_user_input();
    let started = std::time::Instant::now();
    let notes = app("Notes", "org.example.Notes.desktop");
    let r = d.open_program(&notes, &Anywhere).unwrap();
    assert_eq!((r.route.as_str(), r.error), ("shell", None));
    // No window comes up, and that can be seen.
    assert_eq!(r.effect, Effect::NoChange);
    assert!(started.elapsed() >= Duration::from_millis(100));
    assert_eq!(fake.state().opened.len(), 1);
}

#[test]
fn the_clipboard_is_the_systems() {
    let fake = editor();
    let d = fake.desktop();
    let mark = d.clipboard_mark().unwrap();
    assert_eq!(mark, fake.clipboard.count());
    assert_eq!(d.clipboard_text(mark).unwrap(), OLD);
    assert!(!d.keeps_clipboard());
    fake.state().keeps_clipboard = true;
    assert!(d.keeps_clipboard());
}
