//! Whose window real input goes to: windows that are in no list, and
//! windows that change while a step waits for the person.

use super::desk::{CT_MENUBAR, CT_MENUITEM};
use super::*;
use crate::engine::LIST_FRESH;
use crate::under::{self, Layer, OWN_POPUP};

/// A window in front of all others that the accessibility bus does not tell
/// of: one of the window manager's list, or a popup.
pub(super) struct Unlisted {
    rect: Rect,
    pid: u32,
    popup: bool,
}

const CT_LIST: i32 = 50008;
const CT_MENU: i32 = 50009;

/// All windows of the pretend desktop are made over one connection each.
const NUMBERS: u32 = 0;

impl Fake {
    pub(super) fn what_is_at(&self, x: i32, y: i32, list: &[WindowInfo]) -> Result<Under> {
        let mut s = self.state();
        s.desk.looks += 1;
        if !s.caps.look {
            return Ok(under::by_place(list, x, y));
        }
        let mut unlisted = s.desk.unlisted.iter().enumerate();
        let on_top = unlisted.find(|(_, w)| w.rect.contains(x, y));
        let layer = match on_top {
            Some((n, w)) => Some(Layer {
                xid: 0x100 + n as u32,
                pid: Some(w.pid),
                managed: !w.popup,
                rect: w.rect,
            }),
            None => {
                let mut windows = s.windows.iter();
                let there = |w: &&WindowInfo| !w.minimized && w.rect.contains(x, y);
                windows.find(there).map(|w| Layer {
                    xid: w.id as u32,
                    pid: Some(w.pid),
                    managed: true,
                    rect: w.rect,
                })
            }
        };
        let layers: Vec<Layer> = layer.into_iter().collect();
        let listed: Vec<_> = list.iter().map(|w| (w, Some(w.id as u32))).collect();
        Ok(under::whose((x, y), &layers, &listed, NUMBERS))
    }

    pub(super) fn says_it_is_there(&self, handle: &Handle) -> Result<()> {
        let is_under = self.state().desk.under_another.contains(&handle.path);
        self.moment(desk::When::Aimed);
        if is_under {
            return Err(Error::refused("something else is there"));
        }
        Ok(())
    }
}

impl Unlisted {
    fn window(pid: u32) -> Unlisted {
        Unlisted {
            rect: Rect::new(90, 90, 100, 100),
            pid,
            popup: false,
        }
    }

    fn popup(pid: u32) -> Unlisted {
        Unlisted {
            popup: true,
            ..Unlisted::window(pid)
        }
    }
}

/// The process of the pretend windows, and one that is in no list.
const APP: u32 = 100;
const OTHER: u32 = 300;

const POINT: Target = Target::Point { x: 110, y: 110 };

/// The steps that send the pointer to this place.
fn mouse_at(target: &Target) -> Vec<Step> {
    let mut steps = vec![
        drag(target.clone(), at(50, 50)),
        drag(at(50, 50), target.clone()),
    ];
    steps.extend(click_and_the_like(target));
    steps
}

/// Those that have one place to go to.
fn click_and_the_like(target: &Target) -> Vec<Step> {
    let scroll = Step::Scroll {
        target: target.clone(),
        dx: 0,
        dy: 2,
    };
    let hover = Step::Hover {
        target: target.clone(),
    };
    vec![click_with(target.clone(), ""), hover, scroll]
}

/// The step was refused with these words, and no input went out.
fn kept_back(fake: &Fake, r: &StepResult, why: &str) {
    assert_eq!(r.effect, Effect::Refused, "{r:?}");
    assert!(r.detail.contains(why), "{r:?}");
    assert!(fake.sent().is_empty(), "{:?}", fake.sent());
}

#[test]
fn the_window_at_a_point_is_the_one_on_top_whether_it_is_listed_or_not() {
    let fake = editor();
    let d = fake.desktop();
    assert_eq!(d.window_at_point(110, 110).unwrap(), Some(1));
    assert_eq!(d.window_at_point(700, 500).unwrap(), None);
    for (on_top, there) in [
        (Unlisted::window(OTHER), None),
        (Unlisted::popup(OTHER), None),
        (Unlisted::window(APP), None),
        // A menu of the program counts as its window.
        (Unlisted::popup(APP), Some(1)),
    ] {
        fake.state().desk.unlisted = vec![on_top];
        assert_eq!(d.window_at_point(110, 110).unwrap(), there);
        assert_eq!(d.window_at_point(30, 30).unwrap(), Some(1));
    }
}

#[test]
fn a_ref_under_a_window_in_no_list_gets_no_input() {
    for (on_top, why) in [
        (Unlisted::window(OTHER), "another window covers"),
        (Unlisted::popup(OTHER), "another window covers"),
        // An open menu of its own program, over a control beside the menu.
        (Unlisted::popup(APP), OWN_POPUP),
    ] {
        let (fake, d, plain) = editor_with_plain();
        fake.state().desk.unlisted = vec![on_top];
        for step in mouse_at(&plain) {
            let r = one(&d, step);
            kept_back(&fake, &r, why);
            assert!(r.detail.contains(name(&plain)), "{r:?}");
        }
    }
}

/// A window with a menu bar, a button below it and a combo box, and what the
/// open menu or the list of the combo box shows. An app made with GTK hangs
/// the items below the item of the bar, one made with Qt puts the menu itself
/// between the two.
fn with_a_popup(shape: &str) -> Arc<Fake> {
    let part = |ct, name, depth, rect| RawNode {
        rect,
        ..node(ct, name, depth)
    };
    let menu = Rect::new(90, 90, 100, 100);
    let row = |n: i32| Rect::new(92, 92 + n * 24, 96, 24);
    let mut nodes = vec![
        part(CT_MENUBAR, "Bar", 1, Rect::new(0, 60, 400, 30)),
        part(CT_MENUITEM, "File", 2, Rect::new(90, 60, 40, 30)),
    ];
    match shape {
        "gtk" => nodes.extend([
            part(CT_MENUITEM, "Open", 3, row(0)),
            part(CT_MENUITEM, "Recent", 3, row(1)),
            part(CT_MENUITEM, "One", 4, Rect::new(140, 116, 96, 24)),
            // One of a menu that is closed has no place.
            part(CT_MENUITEM, "Edit", 2, Rect::new(130, 60, 40, 30)),
            part(CT_MENUITEM, "Copy", 3, Rect::default()),
        ]),
        "qt" => nodes.extend([
            part(CT_MENU, "Menu", 3, menu),
            part(CT_MENUITEM, "Open", 4, row(0)),
            part(CT_TEXT, "Label", 5, row(0)),
        ]),
        _ => nodes.extend([
            part(CT_COMBOBOX, "Size", 1, Rect::new(90, 60, 100, 40)),
            part(CT_EDIT, "Entry", 2, Rect::new(90, 90, 80, 30)),
            part(CT_LIST, "Sizes", 2, Rect::new(91, 91, 98, 98)),
            // Its text is longer than the list is wide.
            part(CT_LISTITEM, "Open", 3, Rect::new(91, 91, 190, 24)),
            // One further down in the list, which has to be scrolled there.
            part(CT_LISTITEM, "Last", 3, Rect::default()),
        ]),
    }
    nodes.push(part(CT_BUTTON, "Cut", 1, Rect::new(100, 100, 60, 20)));
    let fake = Fake::quiet(full());
    fake.add(window(1, "Notes", true), nodes);
    fake.state().desk.unlisted = vec![Unlisted::popup(APP)];
    fake
}

/// The menu that is open lies over its own items as well, and those get the
/// click.
#[test]
fn an_item_of_the_popup_that_is_on_top_gets_the_input_and_what_is_below_does_not() {
    for (shape, inside, below) in [
        ("gtk", &["Open", "Recent"][..], &["Cut", "One", "Copy"][..]),
        ("qt", &["Open", "Label"], &["Cut"]),
        ("combo", &["Open", "Sizes"], &["Cut", "Entry"]),
    ] {
        for (names, runs) in [(inside, true), (below, false)] {
            for item in names {
                let fake = with_a_popup(shape);
                let d = fake.desktop();
                let r = ref_of(&d, item);
                for step in mouse_at(&Target::Ref(r.clone())) {
                    let r = one(&d, step);
                    if runs {
                        assert_eq!(r.error, None, "{shape} {item}: {r:?}");
                    } else {
                        assert_eq!(r.effect, Effect::Refused, "{shape} {item}: {r:?}");
                    }
                }
                assert_eq!(fake.sent().is_empty(), !runs, "{shape} {item}");
            }
        }
    }
}

/// The list of a combo box at the lower edge of a dialog reaches over the
/// window behind it, and the popup is counted for the one that is there.
#[test]
fn an_item_of_a_popup_gets_the_input_whichever_window_of_its_program_is_below() {
    for (behind, popup, item, why) in [
        (APP, APP, "Open", None),
        (APP, APP, "Sizes", None),
        (APP, APP, "Cut", Some(OWN_POPUP)),
        (APP, APP, "Entry", Some(OWN_POPUP)),
        // A popup of another program, listed or not, at the same place.
        (APP, OTHER, "Open", Some("another window covers")),
        (OTHER, OTHER, "Open", Some("another window covers")),
    ] {
        let fake = with_a_popup("combo");
        fake.state().windows[0].rect = Rect::new(0, 0, 400, 100);
        fake.state().desk.unlisted = vec![Unlisted::popup(popup)];
        let behind = WindowInfo {
            pid: behind,
            ..window(2, "Behind", false)
        };
        fake.add(behind, Vec::new());
        let d = fake.desktop();
        let target = Target::Ref(ref_of(&d, item));
        for step in mouse_at(&target) {
            let r = one(&d, step);
            match why {
                Some(why) => kept_back(&fake, &r, why),
                None => assert_eq!(r.error, None, "{item}: {r:?}"),
            }
        }
        assert_eq!(fake.sent().is_empty(), why.is_some(), "{item}");
    }
}

/// It had no place when its window was last read.
#[test]
fn an_item_that_is_scrolled_into_view_in_its_popup_gets_the_input() {
    for n in 0..5 {
        let fake = with_a_popup("combo");
        let d = fake.desktop();
        let last = Target::Ref(ref_of(&d, "Last"));
        fake.state().into_view = vec![("Last", "Last", Rect::new(91, 150, 98, 24))];
        let r = one(&d, mouse_at(&last).swap_remove(n));
        assert_eq!(r.error, None, "{n}: {r:?}");
        assert!(!fake.sent().is_empty(), "{n}");
    }
}

/// What lies there can be a tooltip as well, or the popup that the control is
/// in, and a reply is cut at 300 characters.
#[test]
fn a_refusal_for_a_popup_holds_for_every_kind_and_names_the_ways_out() {
    let (fake, d, plain) = editor_with_plain();
    fake.state().desk.unlisted = vec![Unlisted::popup(APP)];
    let r = one(&d, click_with(plain, ""));
    kept_back(&fake, &r, OWN_POPUP);
    for part in ["tooltip", "invoke", "click X,Y", "hover"] {
        assert!(r.detail.contains(part), "{part}: {r:?}");
    }
    assert!(!r.detail.contains("lies over it"), "{r:?}");
    let longest = r.detail.chars().count() + "e4294967295".len();
    assert!(longest <= 300, "{longest}: {r:?}");
}

/// The menu of an item opens beside it, or over it where there is no room.
#[test]
fn an_item_under_the_menu_of_another_item_gets_no_input() {
    let fake = with_a_popup("gtk");
    let d = fake.desktop();
    let mut second = Unlisted::popup(APP);
    second.rect = Rect::new(40, 80, 104, 100);
    fake.state().desk.unlisted.insert(0, second);
    let open = Target::Ref(ref_of(&d, "Open"));
    for step in mouse_at(&open) {
        kept_back(&fake, &one(&d, step), OWN_POPUP);
    }
}

/// What is at a point is what the agent saw there, a menu too.
#[test]
fn a_step_at_a_point_goes_to_the_popup_that_is_there() {
    let fake = with_a_popup("gtk");
    let d = fake.desktop();
    for step in mouse_at(&POINT) {
        let r = one(&d, step);
        assert_eq!(r.error, None, "{r:?}");
    }
    assert!(!fake.sent().is_empty());
}

/// The pointer needs a moment to get to where a drag begins, and a menu can
/// open meanwhile.
#[test]
fn a_drag_of_a_ref_does_not_begin_on_a_popup_that_came_over_it() {
    let (fake, d, plain) = editor_with_plain();
    let desktop = Arc::clone(&fake);
    let limit = Where(move |_, _| {
        if !desktop.sent().is_empty() {
            desktop.state().desk.unlisted = vec![Unlisted::popup(APP)];
        }
        true
    });
    let r = d.act_within(&drag(plain, at(50, 50)), &limit).unwrap();
    assert_eq!((r.effect, r.route.as_str()), (Effect::Refused, "none"));
    assert!(r.detail.contains(OWN_POPUP), "{r:?}");
    assert_eq!(fake.sent(), ["go 125,110"]);
}

fn name(target: &Target) -> &str {
    match target {
        Target::Ref(r) => r,
        Target::Point { .. } => panic!("no ref"),
    }
}

/// What goes on in a window that is in no list cannot be read, so nothing is
/// said about it.
#[test]
fn a_step_on_a_window_in_no_list_is_unverified() {
    let fake = editor();
    let d = fake.desktop();
    fake.state().desk.unlisted = vec![Unlisted::window(OTHER)];
    for step in mouse_at(&POINT) {
        let r = one(&d, step);
        assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
    }
    // Nor is it read again and again from now on.
    let scene = crate::engine::lock(&d.engine.scene);
    assert_eq!(scene.tracked, [1]);
}

/// An app that tells no places on the screen is asked what is at the point.
#[test]
fn a_ref_gets_no_input_where_its_app_says_that_something_else_is() {
    let (fake, d, plain) = editor_with_plain();
    fake.state().desk.under_another.insert("/w1/Plain".into());
    let why = format!(
        "{} cannot be aimed at: something else is there",
        name(&plain)
    );
    for step in mouse_at(&plain) {
        kept_back(&fake, &one(&d, step), &why);
    }
    // Another element of that app is not concerned.
    let save = Target::Ref(ref_of(&d, "Save"));
    assert_ne!(one(&d, click_with(save, "")).effect, Effect::Refused);
}

/// Its window is read once more after it was aimed at, and a slow app takes
/// a while for that.
#[test]
fn a_ref_is_looked_at_again_right_before_the_input() {
    for n in 0..3 {
        for (happens, why) in [
            (
                (|s| s.desk.unlisted = vec![Unlisted::window(OTHER)]) as Meanwhile,
                Some("another window covers"),
            ),
            (
                |s| s.desk.unlisted = vec![Unlisted::popup(APP)],
                Some(OWN_POPUP),
            ),
            (
                |s| _ = s.desk.under_another.insert("/w1/Plain".into()),
                Some("something else is there"),
            ),
            (|s| s.desk.unplug_main(), Some("is on no monitor")),
            (|_| {}, None),
        ] {
            let (fake, d, plain) = editor_with_plain();
            let then = Box::new(move |_: &Hub, s: &mut State| happens(s));
            fake.state().desk.meanwhile = Some((desk::When::Aimed, then));
            let r = one(&d, click_and_the_like(&plain).swap_remove(n));
            match why {
                Some(why) => kept_back(&fake, &r, why),
                None => {
                    assert_ne!(r.effect, Effect::Refused, "{r:?}");
                    assert!(!fake.sent().is_empty());
                }
            }
        }
    }
}

/// An app limit that everything is inside of until this says otherwise.
struct Until(Arc<AtomicBool>);

impl Until {
    /// It is over once an app said for the `n`th time what is at a point.
    fn answer(&self, n: usize) -> desk::Meanwhile {
        let over = Until(Arc::clone(&self.0));
        Box::new(move |_, s| match n {
            1 => over.0.store(true, Ordering::SeqCst),
            _ => s.desk.meanwhile = Some((desk::When::Aimed, over.answer(n - 1))),
        })
    }
}

impl Bounds for Until {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        if self.0.load(Ordering::SeqCst) {
            return Err(Error::new(ErrorCode::OutOfScope, "that is outside"));
        }
        Ok(())
    }

    fn keyboard(&self) -> Result<()> {
        panic!("no step of these presses a key")
    }
}

/// An app can take its time to say what is at a point, so the app limit is
/// asked after that.
#[test]
fn a_ref_gets_no_input_when_the_limit_ends_while_its_app_says_what_is_there() {
    for at in 0..3 {
        let mut answers = 0;
        loop {
            let (fake, d, plain) = editor_with_plain();
            let limit = Until(Arc::default());
            let ends = limit.answer(answers + 1);
            fake.state().desk.meanwhile = Some((desk::When::Aimed, ends));
            let step = click_and_the_like(&plain).swap_remove(at);
            let r = d.act_within(&step, &limit).unwrap();
            if fake.state().desk.meanwhile.is_some() {
                break;
            }
            answers += 1;
            assert_eq!(r.error, Some(ErrorCode::OutOfScope), "{answers}: {r:?}");
            assert_eq!(fake.sent(), [""; 0], "{answers}");
        }
        assert!(answers > 1, "asked {answers} times");
    }
}

/// The steps that send input. The first ones are for a ref.
const WITH_INPUT: [fn(&LinuxDesktop) -> Step; 11] = [
    |d| click_with(Target::Ref(ref_of(d, "Plain")), ""),
    |d| Step::Hover {
        target: Target::Ref(ref_of(d, "Plain")),
    },
    |d| click_and_the_like(&Target::Ref(ref_of(d, "Plain"))).swap_remove(2),
    |d| key_steps(&ref_of(d, "Name")).swap_remove(0),
    |d| drag(Target::Ref(ref_of(d, "Plain")), at(50, 50)),
    |_| click_with(POINT, "ctrl"),
    |_| Step::Hover { target: POINT },
    |_| click_and_the_like(&POINT).swap_remove(2),
    |_| key_steps("").swap_remove(1),
    |_| key_steps("").swap_remove(2),
    |_| hold("a", 20),
];

/// Run a step in a slow app, and let this happen while the `n`th question
/// that the step asks is answered. `None` when its input was out by then, or
/// when it asks less. Else what it says, whether its input went out, and the
/// window in front at the end.
fn during_question(
    n: usize,
    step: fn(&LinuxDesktop) -> Step,
    happens: fn(&Fake),
) -> Option<(StepResult, bool, u64)> {
    let fake = editor();
    fake.add(window(2, "Other", false), vec![]);
    let d = fake.desktop();
    let step = step(&d);
    // By the time the window is read, the list of windows is old.
    fake.state().desk.read_takes = LIST_FRESH + Duration::from_millis(10);
    fake.state().desk.at_question = Some((n, happens));
    let r = one(&d, step);
    let sent = !fake.sent().is_empty();
    let s = fake.state();
    // Its window comes to the front first, which is no input yet.
    let is_input = |sent: &String| !sent.starts_with("activate");
    let too_late = s.inputs[..s.desk.sent_by_then].iter().any(is_input);
    if s.desk.at_question.is_some() || too_late {
        return None;
    }
    let front = s.windows.iter().find(|w| w.focused);
    Some((r, sent, front.map_or(0, |w| w.id)))
}

/// A slow app holds up every question that is asked before the input.
#[test]
fn no_input_goes_out_after_a_stop_or_once_the_person_starts() {
    std::thread::scope(|scope| {
        for step in WITH_INPUT {
            scope.spawn(move || {
                let stop: fn(&Fake) = |fake| fake.hub.guard.stop("stop key");
                let mut last = 0;
                while let Some((r, sent, _)) = during_question(last + 1, step, stop) {
                    assert_eq!((r.error, sent), (Some(ErrorCode::Stopped), false), "{r:?}");
                    last += 1;
                }
                assert!(last > 1, "only {last} questions");
                // On another day it asks a little less or more.
                let person: fn(&Fake) = |fake| fake.hub.guard.note_user_input();
                let ran = (1..=last)
                    .rev()
                    .find_map(|n| during_question(n, step, person));
                let (r, sent, _) = ran.expect("a question");
                assert_eq!((r.error, sent), (Some(ErrorCode::Paused), false), "{r:?}");
            });
        }
    });
}

/// Another window can come to the front meanwhile. The step may bring its
/// own back there first.
#[test]
fn input_for_a_ref_goes_to_no_window_that_came_to_the_front_meanwhile() {
    std::thread::scope(|scope| {
        for step in &WITH_INPUT[..5] {
            scope.spawn(move || {
                let other_comes: fn(&Fake) = |fake| {
                    let mut s = fake.state();
                    s.windows.swap(0, 1);
                    s.windows.iter_mut().for_each(|w| w.focused = w.id == 2);
                    drop(s);
                    fake.hub.windows_dirty();
                };
                let mut n = 1;
                while let Some((r, sent, front)) = during_question(n, *step, other_comes) {
                    assert!(!sent || front == 1, "{n}: {r:?}");
                    n += 1;
                }
                assert!(n > 2, "only {n} questions");
            });
        }
    });
}

/// A program can take the pointer with the first click, as a game does, and
/// the person can come back while the wheel turns. A step that is refused did
/// not run, and this one did in part.
#[test]
fn a_step_that_ends_half_way_failed_and_says_how_far_it_got() {
    let held = || Error::refused("the pointer is not at that point");
    let person = || Error::new(ErrorCode::Paused, "the person started");
    let double = |target: Target| Step::Click {
        target,
        button: MouseButton::Left,
        count: 2,
        with: String::new(),
    };
    let scroll = |target: Target| Step::Scroll {
        target,
        dx: 0,
        dy: 5,
    };
    let typing = |into: Option<String>| Step::Type {
        text: "hihih".into(),
        into,
    };
    let key = |_: String| Step::Key {
        chord: "ctrl+s".into(),
    };
    let (clicks, notches) = (
        "1 of 2 clicks had been sent",
        "2 of 5 wheel notches had been sent",
    );
    let characters = "3 of 5 characters had been typed";
    type Make<'a> = &'a dyn Fn(String) -> Step;
    let steps: [(Make, usize, Error, &str); 8] = [
        (&|r| double(on(&r)), 5, held(), clicks),
        (&|_| double(POINT), 5, person(), clicks),
        (&|r| scroll(on(&r)), 6, held(), notches),
        (&|_| scroll(POINT), 6, person(), notches),
        (&|r| typing(Some(r)), 6, person(), characters),
        (&|_| typing(None), 6, person(), characters),
        (
            &key,
            1,
            person(),
            "1 of 4 input events had already been sent",
        ),
        (
            &|r| Step::Hover { target: on(&r) },
            2,
            person(),
            "1 of 2 moves of the pointer had been sent",
        ),
    ];
    for (step, n, why, said) in steps {
        let (fake, d, plain) = editor_with_plain();
        let step = step(name(&plain).into());
        fake.state().ends_before = Some((n, why.clone()));
        let r = one(&d, step.clone());
        // The word "refused" would say that it did not run.
        let code = match why.code {
            ErrorCode::Refused => ErrorCode::Os,
            code => code,
        };
        assert_eq!(
            (r.effect, r.route.as_str(), r.error),
            (Effect::Failed, "input", Some(code)),
            "{r:?}"
        );
        assert_eq!(r.detail, format!("{}; {said}", why.message));
        // Before the first event of it nothing ran.
        fake.state().ends_before = Some((0, why.clone()));
        let r = one(&d, step);
        assert_eq!(
            (r.effect, r.route.as_str(), r.error),
            (Effect::Refused, "none", Some(why.code)),
            "{r:?}"
        );
        assert_eq!(r.detail, why.message);
    }
    // The pointer went there, and that is all.
    let (fake, d, plain) = editor_with_plain();
    fake.state().ends_before = Some((2, held()));
    let r = one(&d, double(plain));
    assert_eq!((r.effect, r.route.as_str()), (Effect::Refused, "none"));
    assert!(r.detail.ends_with("; no button was pressed"), "{r:?}");
}

/// The keys that go with a click are down before the pointer moves.
#[test]
fn keys_that_were_pressed_for_a_click_that_did_not_come_are_told() {
    let why = "the pointer is not at that point";
    let pressed = "; no button was pressed; the keys held for the click had been pressed";
    for (n, persons, partly, said) in [
        (2, false, true, pressed),
        // The person's own key is not pressed.
        (2, true, false, "; no button was pressed"),
        (3, false, true, "; 1 of 1 clicks had been sent"),
        (3, true, true, "; 1 of 1 clicks had been sent"),
    ] {
        let (fake, d, plain) = editor_with_plain();
        fake.state().ends_before = Some((n, Error::refused(why)));
        if persons {
            fake.state().persons_keys = vec![VK_CONTROL];
        }
        let r = one(&d, click_with(plain, "ctrl"));
        let is = match partly {
            true => (Effect::Failed, Some(ErrorCode::Os)),
            false => (Effect::Refused, Some(ErrorCode::Refused)),
        };
        assert_eq!((r.effect, r.error), is, "{r:?}");
        assert_eq!(r.detail, format!("{why}{said}"));
        let keys: &[String] = &[
            format!("down key{VK_CONTROL}"),
            format!("up key{VK_CONTROL}"),
        ];
        assert_eq!(fake.sent(), if persons { &[] } else { keys }, "{r:?}");
    }
}

#[test]
fn what_has_no_place_gets_no_input_and_can_be_invoked() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    fake.state().desk.unplaced.insert("/w1/Save".into());
    let why = format!("{save} cannot be aimed at: nobody tells where it is");
    for step in mouse_at(&Target::Ref(save.clone())) {
        kept_back(&fake, &one(&d, step), &why);
    }
    let r = one(&d, Step::Invoke { target: save });
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
}

/// What the person does during a step.
type Meanwhile = fn(&mut State);

/// Run a step that has to wait for its turn, and let this happen once it
/// has looked at where its input would go.
fn during_the_wait(fake: &Arc<Fake>, step: Step, meanwhile: impl FnOnce(&mut State)) -> StepResult {
    let d = fake.desktop();
    let turn = d.engine.turn.take(Duration::ZERO, &|| Ok(())).unwrap();
    let looks = match step {
        Step::Drag { .. } => 2,
        _ => 1,
    };
    std::thread::scope(|scope| {
        let step = scope.spawn(|| one(&d, step));
        while fake.state().desk.looks < looks && !step.is_finished() {
            std::thread::sleep(Duration::from_millis(1));
        }
        meanwhile(&mut fake.state());
        fake.hub.windows_dirty();
        drop(turn);
        step.join().unwrap()
    })
}

/// The app limit looks at the window before the step waits, and one that is
/// in no list can come there meanwhile.
#[test]
fn a_step_at_a_point_is_for_the_window_that_was_there_when_it_was_asked_for() {
    for step in mouse_at(&POINT) {
        let fake = editor();
        let r = during_the_wait(&fake, step.clone(), |s| {
            s.desk.unlisted = vec![Unlisted::window(OTHER)];
        });
        kept_back(&fake, &r, "another window came to that point");
        let fake = editor();
        let r = during_the_wait(&fake, step, |_| {});
        assert_eq!(r.error, None, "{r:?}");
        assert!(!fake.sent().is_empty());
    }
}

/// A terminal is in no list, and one looks like the other there.
#[test]
fn keys_go_to_no_other_window_in_no_list_that_came_to_the_front_meanwhile() {
    let typing = Step::Type {
        text: "hello".into(),
        into: None,
    };
    let key = Step::Key { chord: "w".into() };
    for step in [typing, key, hold("a", 20)] {
        for then in [70, 71] {
            let fake = editor();
            for window in &mut fake.state().windows {
                window.focused = false;
            }
            fake.state().desk.front = 70;
            let r = during_the_wait(&fake, step.clone(), |s| s.desk.front = then);
            if then == 70 {
                assert_eq!(r.error, None, "{r:?}");
                assert!(!fake.sent().is_empty());
            } else {
                kept_back(&fake, &r, "another window came to the front");
            }
        }
    }
}

/// The system would put the pointer at the edge of the nearest monitor, and
/// something else is there.
#[test]
fn nothing_is_sent_to_a_point_that_is_on_no_monitor() {
    let (fake, d, plain) = editor_with_plain();
    fake.state().desk.narrow_to(120);
    // The window goes on past the edge, and the middle of this element too.
    let out = at(130, 110);
    assert_eq!(d.window_at_point(130, 110).unwrap(), Some(1));
    let on_the_way = Step::Drag {
        from: at(50, 50),
        to: POINT,
        via: vec![(130, 110)],
        button: MouseButton::Left,
    };
    for step in mouse_at(&out).into_iter().chain([on_the_way]) {
        let r = one(&d, step);
        kept_back(&fake, &r, "130,110 is on no monitor");
        assert_eq!(r.error, Some(ErrorCode::Invalid), "{r:?}");
    }
    let why = format!("the middle of {} is on no monitor", name(&plain));
    for step in mouse_at(&plain) {
        kept_back(&fake, &one(&d, step), &why);
    }
    for step in mouse_at(&POINT) {
        let r = one(&d, step.clone());
        assert_eq!(r.error, None, "{r:?}");
        let fake = editor();
        let r = during_the_wait(&fake, step, |s| s.desk.unplug_main());
        kept_back(&fake, &r, "is on no monitor");
    }
}

#[test]
fn a_drag_does_not_let_go_where_a_monitor_is_gone() {
    let fake = editor();
    let d = fake.desktop();
    let desktop = Arc::clone(&fake);
    // Once the button is down the monitor ends before the drag does.
    let limit = Where(move |_, _| {
        if !desktop.held().is_empty() {
            desktop.state().desk.narrow_to(120);
        }
        true
    });
    let step = drag(at(50, 50), at(130, 110));
    let r = d.act_within(&step, &limit).unwrap();
    assert_eq!((r.effect, r.route.as_str()), (Effect::Failed, "input"));
    assert!(r.detail.contains("130,110 is on no monitor"), "{r:?}");
    assert!(fake.held().is_empty());
    let sent = fake.sent();
    assert!(
        sent.last().is_some_and(|e| e.starts_with("up ")),
        "{sent:?}"
    );
}
