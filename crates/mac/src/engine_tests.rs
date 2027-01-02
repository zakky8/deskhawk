//! The engine against a pretend desktop (`fake.rs`). These run on any
//! system and cover what the macOS backend shares with the Windows one:
//! refs, routes, the guard, the settle and its verdicts, the timeline.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::{
    Bounds, ChangeKind, Desktop, Effect, Error, ErrorCode, LookTarget, MouseButton, Query, Rect,
    RunState, Scope, SeeOptions, Step, Target, WaitUntil, WindowInfo, WindowSel, MAX_STEPS,
};
use deskhawk_scene::scene::RawNode;

use crate::fake::{node, window, FakeSys, Then};
use crate::guard::{TapEvent, TapKind, Watch};
use crate::keycodes::{
    parse_chord, FLAG_COMMAND, FLAG_CONTROL, FLAG_OPTION, FLAG_SHIFT, KC_COMMAND, KC_SHIFT,
};
use crate::open::OpenTarget;
use crate::permission::no_accessibility;
use crate::plan::{self, InputEvent};
use crate::sys::PatternOp;
use crate::{GuardConfig, MacConfig, MacDesktop};

fn config() -> MacConfig {
    MacConfig {
        settle_quiet_ms: 20,
        settle_deadline_ms: 150,
        window_poll_ms: 20,
        read_deadline_ms: 500,
        ..MacConfig::default()
    }
}

/// The same, with a person who comes back and then stays for a minute.
fn long_pause() -> MacConfig {
    MacConfig {
        guard: GuardConfig {
            pause_ms: 60_000,
            ..GuardConfig::default()
        },
        ..config()
    }
}

fn desktop() -> (Arc<FakeSys>, Arc<MacDesktop>) {
    desktop_with(config(), |_| {})
}

fn desktop_with(cfg: MacConfig, prepare: impl FnOnce(&FakeSys)) -> (Arc<FakeSys>, Arc<MacDesktop>) {
    let sys = FakeSys::new();
    prepare(&sys);
    let desk = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
    (sys, desk)
}

fn see(desk: &MacDesktop) -> deskhawk_core::Snapshot {
    desk.see(
        &WindowSel::Focused,
        &SeeOptions {
            scope: Scope::All,
            max: 0,
            offscreen: true,
        },
    )
    .unwrap()
}

fn one(desk: &MacDesktop, step: Step) -> deskhawk_core::StepResult {
    desk.act(&[step], true).remove(0)
}

fn pointer() -> TapEvent {
    TapEvent {
        kind: TapKind::Pointer,
        keycode: 0,
        flags: 0,
        user_data: 0,
        source_pid: 0,
    }
}

#[test]
fn see_hands_out_refs_and_keeps_them() {
    let (sys, desk) = desktop();
    let first = see(&desk);
    assert_eq!(first.window.title, "Notes");
    assert_eq!(first.total, 10);
    assert!(first.has_tree);
    let refs: Vec<&str> = first.elements.iter().map(|e| e.r.as_str()).collect();
    assert_eq!(
        refs,
        ["e1", "e2", "e3", "e4", "e5", "e6", "e7", "e8", "e9", "e10"]
    );
    assert_eq!(first.elements[1].role, "button");
    assert_eq!(first.elements[1].name, "Add");
    // The password field never carries a value.
    assert!(first.elements[3].password);
    assert_eq!(first.elements[3].value, None);

    let again = see(&desk);
    assert_eq!(again.generation, first.generation);
    assert_eq!(again.elements, first.elements);
    assert_eq!(desk.status().tracked_windows, 1);
    assert_eq!(
        sys.lock().watched,
        vec![7],
        "the window's app is listened to"
    );
}

#[test]
fn an_unknown_ref_a_bad_ref_and_all_windows_are_told_apart() {
    let (_sys, desk) = desktop();
    see(&desk);
    assert_eq!(
        one(
            &desk,
            Step::Invoke {
                target: "e99".into()
            }
        )
        .error,
        Some(ErrorCode::NotFound)
    );
    let bad = one(
        &desk,
        Step::Invoke {
            target: "button".into(),
        },
    );
    assert_eq!(
        (bad.effect, bad.error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );
    assert_eq!(
        desk.see(&WindowSel::All, &SeeOptions::default())
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(
        desk.see(&WindowSel::Id(42), &SeeOptions::default())
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[test]
fn invoke_goes_the_accessibility_way_and_is_confirmed() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Invoke {
            target: "e2".into(),
        },
    );
    assert_eq!(
        (r.route.as_str(), r.effect, r.error),
        ("pattern", Effect::Confirmed, None)
    );
    assert_eq!(r.step, "invoke e2");
    assert!(r
        .changes
        .iter()
        .any(|c| c.window == 1 && matches!(c.kind, ChangeKind::ElementChanged { .. })));
    let s = sys.lock();
    assert_eq!(s.patterns, vec![(1, PatternOp::Invoke)]);
    assert!(
        s.sent.is_empty(),
        "no real input for an accessibility action"
    );
}

#[test]
fn a_press_that_changes_nothing_is_no_change() {
    let (_sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Invoke {
            target: "e8".into(),
        },
    );
    assert_eq!((r.route.as_str(), r.effect), ("pattern", Effect::NoChange));
    assert!(r.changes.is_empty());
}

#[test]
fn an_action_the_element_does_not_offer_is_refused() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Toggle {
            target: "e2".into(),
            to: None,
        },
    );
    assert_eq!(
        (r.effect, r.error, r.route.as_str()),
        (Effect::Refused, Some(ErrorCode::Refused), "none")
    );
    assert!(r.detail.contains("no toggle action"));
    assert!(sys.lock().patterns.is_empty());
}

#[test]
fn set_toggle_select_reach_the_app_and_show_in_the_model() {
    let (sys, desk) = desktop();
    see(&desk);
    let results = desk.act(
        &[
            Step::Set {
                target: "e3".into(),
                text: "Grace".into(),
            },
            Step::Toggle {
                target: "e5".into(),
                to: Some(true),
            },
            Step::Select {
                target: "e9".into(),
            },
        ],
        true,
    );
    assert!(
        results
            .iter()
            .all(|r| r.effect == Effect::Confirmed && r.route == "pattern"),
        "{results:?}"
    );
    assert_eq!(results[0].step, "set e3 \"Grace\"");
    let snap = see(&desk);
    assert_eq!(snap.elements[2].value.as_deref(), Some("Grace"));
    assert_eq!(snap.elements[4].states, vec!["checked"]);
    assert_eq!(snap.elements[8].states, vec!["selected"]);
    assert_eq!(sys.lock().patterns.len(), 3);
}

#[test]
fn setting_a_password_field_is_masked_and_unverified() {
    let (_sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Set {
            target: "e4".into(),
            text: "hunter2".into(),
        },
    );
    assert_eq!(r.step, "set e4 <7 chars>");
    assert_eq!(
        (r.route.as_str(), r.effect),
        ("pattern", Effect::Unverified)
    );
    assert!(!format!("{r:?}").contains("hunter2"));
}

#[test]
fn a_set_is_judged_by_its_own_control_not_by_what_else_changed() {
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().set_ignored = true;
    for (field, effect, detail) in [
        ("e3", Effect::NoChange, "the value is still \"Ada\""),
        // A password is never read, so nothing can confirm it.
        ("e4", Effect::Unverified, "its value could not be read back"),
    ] {
        let r = one(
            &desk,
            Step::Set {
                target: field.into(),
                text: "Grace".into(),
            },
        );
        assert!(!r.changes.is_empty(), "another element changed: {r:?}");
        assert_eq!((r.effect, r.detail.as_str()), (effect, detail));
    }
}

#[test]
fn a_call_the_app_had_not_finished_is_unverified_with_a_note() {
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().still_running = true;
    let r = one(
        &desk,
        Step::Invoke {
            target: "e8".into(),
        },
    );
    assert_eq!(
        (r.route.as_str(), r.effect),
        ("pattern", Effect::Unverified)
    );
    assert!(r.detail.contains("had not finished"));
}

#[test]
fn a_click_on_a_plain_element_is_real_input_at_its_centre() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Click {
            target: Target::Ref("e7".into()),
            button: MouseButton::Left,
            count: 2,
            with: String::new(),
        },
    );
    assert_eq!(
        (r.route.as_str(), r.effect, r.error),
        ("input", Effect::NoChange, None)
    );
    // The canvas is 200 by 200 at 100,100.
    assert_eq!(
        sys.lock().sent,
        plan::click_plan(200, 200, MouseButton::Left, 2, 0)
    );
}

#[test]
fn a_click_on_a_ref_is_the_mouse_whatever_the_element_offers() {
    let (sys, desk) = desktop();
    let elements = see(&desk).elements;
    // "Add" can be invoked, "Row" can be selected and invoked.
    let cases = [
        (1, MouseButton::Left),
        (8, MouseButton::Left),
        (8, MouseButton::Right),
    ];
    let mut want = Vec::new();
    for (i, button) in cases {
        let e = &elements[i];
        let r = one(
            &desk,
            Step::Click {
                target: Target::Ref(e.r.clone()),
                button,
                count: 1,
                with: String::new(),
            },
        );
        assert_eq!((r.route.as_str(), r.error), ("input", None));
        let (x, y) = e.rect.center();
        want.extend(plan::click_plan(x, y, button, 1, 0));
    }
    let s = sys.lock();
    assert_eq!(s.sent, want);
    // Nothing else reaches the element, so a page that keeps the keyboard
    // focus where it was on a mouse press keeps it.
    assert!(s.patterns.is_empty() && s.focus_set.is_empty());
}

#[test]
fn the_windows_own_close_button_is_found_last_and_left_alone() {
    let (sys, desk) = desktop_with(config(), |sys| {
        let mut own = node(10, 50000, "Close", 1);
        own.can_invoke = true;
        own.closes_window = true;
        let mut page = node(11, 50000, "Close", 2);
        page.can_invoke = true;
        let mut s = sys.lock();
        s.trees.get_mut(&1).unwrap().extend([own, page]);
    });
    let query = Query {
        text: "close".into(),
        role: Some("button".into()),
        window: WindowSel::Focused,
    };
    let hits = desk.find(&query, 10).unwrap();
    let refs: Vec<&str> = hits.iter().map(|h| h.element.r.as_str()).collect();
    assert_eq!(refs, ["e12", "e11"]);
    assert_eq!(hits[1].element.states, ["closes_window"]);

    // By its ref, and by a point on it: (150, 110) is its middle.
    let invoke = Step::Invoke {
        target: "e11".into(),
    };
    for (step, what) in [
        (invoke, "e11 closes"),
        (click_with(on("e11"), ""), "e11 closes"),
        (click_with(at(150, 110), ""), "150,110 closes"),
        (drag(on("e11"), at(300, 300)), "e11 closes"),
        (drag(at(150, 110), at(300, 300)), "150,110 closes"),
        (drag(on("e7"), on("e11")), "e11 closes"),
        (drag(on("e7"), at(150, 110)), "150,110 closes"),
    ] {
        let r = one(&desk, step);
        assert_eq!(
            (r.effect, r.error, r.route.as_str()),
            (Effect::Refused, Some(ErrorCode::Refused), "none")
        );
        assert!(r.detail.starts_with(what), "{}", r.detail);
        let keys = "then key cmd+w (cmd+shift+w in an app with tabs)";
        assert!(r.detail.ends_with(keys), "{}", r.detail);
    }
    assert!(sys.lock().patterns.is_empty() && sys.lock().sent.is_empty());

    // Resting the pointer on it closes nothing.
    let r = one(&desk, Step::Hover { target: on("e11") });
    assert_eq!((r.route.as_str(), r.error), ("input", None));

    // The other one is a button like any other.
    let r = one(
        &desk,
        Step::Invoke {
            target: "e12".into(),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed);
}

#[test]
fn a_click_count_out_of_range_is_refused() {
    let (sys, desk) = desktop();
    see(&desk);
    for target in [Target::Ref("e7".into()), Target::Point { x: 5, y: 5 }] {
        let r = one(
            &desk,
            Step::Click {
                target,
                button: MouseButton::Left,
                count: 4,
                with: String::new(),
            },
        );
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Invalid))
        );
    }
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn a_click_at_a_point_and_a_scroll_send_their_plans() {
    let (sys, desk) = desktop();
    let click = one(
        &desk,
        Step::Click {
            target: Target::Point { x: 30, y: 40 },
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
    assert_eq!(click.route, "input");
    let scroll = one(
        &desk,
        Step::Scroll {
            target: Target::Point { x: 30, y: 40 },
            dx: 0,
            dy: 3,
        },
    );
    assert_eq!(scroll.route, "input");
    let mut want = plan::click_plan(30, 40, MouseButton::Left, 1, 0);
    want.extend(plan::scroll_plan(30, 40, 0, 3));
    assert_eq!(sys.lock().sent, want);
    // The window under the point became tracked, so its changes are seen.
    assert_eq!(desk.status().tracked_windows, 1);
}

#[test]
fn scrolling_an_element_turns_the_wheel_over_it() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Scroll {
            target: Target::Ref("e7".into()),
            dx: 0,
            dy: -2,
        },
    );
    assert_eq!(r.route, "input");
    assert_eq!(sys.lock().sent, plan::scroll_plan(200, 200, 0, -2));
}

#[test]
fn key_chords_are_sent_and_bad_ones_refused_before_anything_happens() {
    let (sys, desk) = desktop();
    let ok = one(
        &desk,
        Step::Key {
            chord: "cmd+s".into(),
        },
    );
    assert_eq!((ok.route.as_str(), ok.error), ("input", None));
    assert_eq!(
        sys.lock().sent,
        plan::chord_plan(&parse_chord("cmd+s").unwrap())
    );

    let f24 = one(
        &desk,
        Step::Key {
            chord: "f24".into(),
        },
    );
    assert_eq!(
        (f24.effect, f24.error),
        (Effect::Refused, Some(ErrorCode::Unsupported))
    );
    let bad = one(
        &desk,
        Step::Key {
            chord: "ctrl+nosuchkey".into(),
        },
    );
    assert_eq!(
        (bad.effect, bad.error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );
    assert_eq!(sys.lock().sent.len(), 4, "nothing more was sent");
}

#[test]
fn typing_into_a_ref_focuses_it_first_and_hides_password_text() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Type {
            text: "hi".into(),
            into: Some("e3".into()),
        },
    );
    assert_eq!(
        (r.route.as_str(), r.step.as_str()),
        ("input", "type \"hi\" into e3")
    );
    assert_eq!(sys.lock().focus_set, vec![2]);
    assert_eq!(sys.lock().sent, plan::text_plan("hi"));

    let secret = one(
        &desk,
        Step::Type {
            text: "hunter2".into(),
            into: Some("e4".into()),
        },
    );
    assert_eq!(secret.step, "type <7 chars> into e4");
    assert_eq!(secret.effect, Effect::Unverified);
    assert!(!format!("{secret:?}").contains("hunter2"));

    // With no ref, the text is hidden whenever the focused element might be a password field.
    sys.lock().focused_password = None;
    assert_eq!(
        one(
            &desk,
            Step::Type {
                text: "abc".into(),
                into: None
            }
        )
        .step,
        "type <3 chars>"
    );
    sys.lock().focused_password = Some(false);
    assert_eq!(
        one(
            &desk,
            Step::Type {
                text: "abc".into(),
                into: None
            }
        )
        .step,
        "type \"abc\""
    );
}

#[test]
fn real_input_is_refused_without_accessibility() {
    let (sys, desk) = desktop_with(config(), |sys| sys.lock().perms.accessibility = false);
    let r = one(
        &desk,
        Step::Key {
            chord: "enter".into(),
        },
    );
    assert_eq!(
        (r.effect, r.error, r.route.as_str()),
        (Effect::Refused, Some(ErrorCode::NoAccess), "none")
    );
    assert!(r.detail.contains(no_accessibility()));
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn real_input_is_refused_when_the_guard_cannot_watch() {
    let why = "Input Monitoring is off for this app: turn it on in System Settings > Privacy & Security > Input Monitoring.";
    let (sys, desk) = desktop_with(config(), |sys| {
        sys.lock().guard_watch = Watch::Missing(why.to_string())
    });
    see(&desk);
    let key = one(
        &desk,
        Step::Key {
            chord: "enter".into(),
        },
    );
    assert_eq!(
        (key.effect, key.error),
        (Effect::Refused, Some(ErrorCode::NoAccess))
    );
    assert!(key.detail.contains("Input Monitoring"));
    assert!(sys.lock().sent.is_empty());
    // Accessibility actions move no mouse and press no key: they still run.
    assert_eq!(
        one(
            &desk,
            Step::Invoke {
                target: "e2".into()
            }
        )
        .effect,
        Effect::Confirmed
    );

    let status = desk.status();
    assert!(!status
        .capabilities
        .iter()
        .any(|c| c == "guard" || c == "stop_key"));
    assert!(status
        .reason
        .as_deref()
        .is_some_and(|r| r.contains("Input Monitoring")));
}

#[test]
fn without_the_guard_asked_for_input_goes_out_unwatched() {
    let cfg = MacConfig {
        guard: GuardConfig {
            stop_hotkey: String::new(),
            pause_ms: 1500,
            watch_input: false,
        },
        ..config()
    };
    let (sys, desk) = desktop_with(cfg, |_| {});
    assert!(sys.lock().guard.is_none(), "no event tap was asked for");
    assert_eq!(
        one(
            &desk,
            Step::Key {
                chord: "enter".into()
            }
        )
        .route,
        "input"
    );
    assert!(!desk
        .status()
        .capabilities
        .iter()
        .any(|c| c == "guard" || c == "stop_key"));
}

#[test]
fn the_persons_input_holds_real_input_back_until_they_stop() {
    let cfg = MacConfig {
        guard: GuardConfig {
            pause_ms: 120,
            ..GuardConfig::default()
        },
        ..config()
    };
    let (sys, desk) = desktop_with(cfg, |_| {});
    see(&desk);
    let guard = sys.lock().guard.clone().unwrap();
    guard.on_event(&pointer());
    assert_eq!(desk.status().state, RunState::Paused);
    // An accessibility action is not held back.
    assert_eq!(
        one(
            &desk,
            Step::Invoke {
                target: "e2".into()
            }
        )
        .effect,
        Effect::Confirmed
    );
    guard.on_event(&pointer());
    let started = Instant::now();
    let r = one(
        &desk,
        Step::Key {
            chord: "enter".into(),
        },
    );
    assert_eq!((r.route.as_str(), r.error), ("input", None));
    assert!(
        started.elapsed() >= Duration::from_millis(100),
        "it waited for the pause to pass"
    );
    assert_eq!(desk.status().state, RunState::Ready);
}

#[test]
fn input_is_refused_as_paused_while_the_person_keeps_going() {
    // A pause longer than the three seconds a step waits for the person.
    let cfg = MacConfig {
        guard: GuardConfig {
            pause_ms: 60_000,
            ..GuardConfig::default()
        },
        ..config()
    };
    let (sys, desk) = desktop_with(cfg, |_| {});
    sys.lock().guard.clone().unwrap().on_event(&pointer());
    let r = one(
        &desk,
        Step::Click {
            target: Target::Point { x: 5, y: 5 },
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
    assert_eq!(
        (r.effect, r.error, r.route.as_str()),
        (Effect::Refused, Some(ErrorCode::Paused), "none")
    );
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn the_stop_key_refuses_every_later_step() {
    let (sys, desk) = desktop();
    see(&desk);
    let guard = sys.lock().guard.clone().unwrap();
    guard.on_event(&TapEvent {
        kind: TapKind::KeyDown,
        keycode: 0x07,
        flags: FLAG_CONTROL | FLAG_OPTION | FLAG_SHIFT,
        user_data: 0,
        source_pid: 0,
    });
    let results = desk.act(
        &[
            Step::Invoke {
                target: "e2".into(),
            },
            Step::Wait { ms: 10 },
        ],
        false,
    );
    for r in &results {
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Stopped))
        );
        assert!(r.detail.contains("stop key"));
    }
    let status = desk.status();
    assert_eq!(status.state, RunState::Stopped);
    assert_eq!(status.reason.as_deref(), Some("stop key"));
    assert_eq!(desk.stop_key_presses(), 1);
    assert!(sys.lock().patterns.is_empty());
}

#[test]
fn stop_from_the_trait_stops_too_and_keeps_the_first_reason() {
    let (_sys, desk) = desktop();
    desk.stop("asked");
    desk.stop("asked again");
    assert_eq!(desk.status().reason.as_deref(), Some("asked"));
    assert_eq!(
        one(
            &desk,
            Step::Key {
                chord: "enter".into()
            }
        )
        .error,
        Some(ErrorCode::Stopped)
    );
}

#[test]
fn after_a_failure_later_steps_are_skipped_when_asked() {
    let (_sys, desk) = desktop();
    see(&desk);
    let steps = [
        Step::Invoke {
            target: "e99".into(),
        },
        Step::Invoke {
            target: "e2".into(),
        },
    ];
    let stopped = desk.act(&steps, true);
    assert_eq!(
        (stopped[0].effect, stopped[1].effect),
        (Effect::Failed, Effect::Skipped)
    );
    let went_on = desk.act(&steps, false);
    assert_eq!(
        (went_on[0].effect, went_on[1].effect),
        (Effect::Failed, Effect::Confirmed)
    );
}

#[test]
fn more_than_the_most_steps_is_refused_whole() {
    let (sys, desk) = desktop();
    let steps: Vec<Step> = (0..MAX_STEPS + 1)
        .map(|_| Step::Key {
            chord: "enter".into(),
        })
        .collect();
    let results = desk.act(&steps, false);
    assert_eq!(results.len(), MAX_STEPS + 1);
    assert!(results
        .iter()
        .all(|r| r.effect == Effect::Refused && r.error == Some(ErrorCode::Invalid)));
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn open_goes_to_the_workspace_and_waits_for_a_window() {
    let (sys, desk) = desktop();
    let mut tree = vec![node(200, 50032, "Untitled", 0)];
    tree[0].rect = Rect::new(50, 50, 400, 300);
    sys.lock().open_makes = Some((
        window(2, 9, "Untitled", Rect::new(50, 50, 400, 300), true),
        tree,
    ));
    let r = one(
        &desk,
        Step::Open {
            target: " TextEdit ".into(),
        },
    );
    assert_eq!(
        (r.route.as_str(), r.effect, r.error),
        ("shell", Effect::Confirmed, None)
    );
    assert!(r.changes.iter().any(|c| c.window == 2
        && matches!(&c.kind, ChangeKind::WindowOpened { title, .. } if title == "Untitled")));
    assert_eq!(
        sys.lock().opened,
        vec![OpenTarget::AppName("TextEdit".into())]
    );
    assert!(
        r.ms < 2000.0,
        "it did not wait out the whole settle time: {} ms",
        r.ms
    );

    let bad = one(
        &desk,
        Step::Open {
            target: "./notes.txt".into(),
        },
    );
    assert_eq!(
        (bad.effect, bad.error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );
    assert_eq!(sys.lock().opened.len(), 1);
}

#[test]
fn open_refuses_scripts_network_paths_and_other_schemes_before_the_workspace() {
    let (sys, desk) = desktop();
    for target in [
        "/Users/a/run.command",
        "file:///tmp/x.sh",
        "//server/share",
        "smb://server/share",
    ] {
        let r = one(
            &desk,
            Step::Open {
                target: target.into(),
            },
        );
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Refused)),
            "{target}"
        );
    }
    assert!(sys.lock().opened.is_empty());
}

#[test]
fn focus_brings_a_window_to_the_front_or_says_the_system_declined() {
    let (sys, desk) = desktop();
    let mut tree = vec![node(200, 50032, "Other", 0), node(201, 50000, "OK", 1)];
    tree[0].rect = Rect::new(900, 0, 400, 300);
    sys.add_window(
        window(2, 9, "Other", Rect::new(900, 0, 400, 300), true),
        tree,
    );
    let r = one(
        &desk,
        Step::Focus {
            window: WindowSel::Title("notes".into()),
        },
    );
    assert_eq!((r.route.as_str(), r.effect), ("input", Effect::Confirmed));
    assert!(r
        .changes
        .iter()
        .any(|c| c.window == 1 && matches!(c.kind, ChangeKind::WindowFocused { .. })));
    assert_eq!(desk.windows().unwrap()[0].id, 1);

    sys.lock().refuse_front = true;
    let declined = one(
        &desk,
        Step::Focus {
            window: WindowSel::Id(2),
        },
    );
    assert_eq!(
        (declined.effect, declined.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
    assert!(declined
        .detail
        .contains("did not let the window come to the front"));
}

#[test]
fn an_element_under_another_apps_window_is_not_clicked() {
    let (sys, desk) = desktop();
    see(&desk);
    // The system declines to bring Notes forward, and another app's window covers the canvas.
    let mut tree = vec![node(200, 50032, "Cover", 0)];
    tree[0].rect = Rect::new(0, 0, 800, 600);
    sys.add_window(window(2, 9, "Cover", Rect::new(0, 0, 800, 600), true), tree);
    sys.lock().refuse_front = true;
    let r = one(
        &desk,
        Step::Click {
            target: Target::Ref("e7".into()),
            button: MouseButton::Left,
            count: 2,
            with: String::new(),
        },
    );
    assert_eq!(r.effect, Effect::Refused);
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn an_element_the_apps_hit_test_finds_covered_is_not_clicked() {
    let (sys, desk) = desktop();
    see(&desk);
    // The window list sees nothing in the way, but the app says a palette
    // or a menu of its own is at that spot.
    sys.lock().covered = Some(true);
    let r = one(
        &desk,
        Step::Click {
            target: Target::Ref("e7".into()),
            button: MouseButton::Left,
            count: 2,
            with: String::new(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
    assert!(r.detail.contains("another window covers e7"));
    assert!(sys.lock().sent.is_empty());

    sys.lock().covered = Some(false);
    let r = one(
        &desk,
        Step::Click {
            target: Target::Ref("e7".into()),
            button: MouseButton::Left,
            count: 2,
            with: String::new(),
        },
    );
    assert_eq!(r.route, "input");
    assert_eq!(
        sys.lock().sent,
        plan::click_plan(200, 200, MouseButton::Left, 2, 0)
    );
}

#[test]
fn the_apps_word_on_its_key_window_decides_where_typing_goes() {
    let (sys, desk) = desktop();
    see(&desk);
    // Another window of the same app is the app's front-most one, beside
    // Notes, and the system declines to change that.
    let mut tree = vec![node(300, 50032, "Colours", 0)];
    tree[0].rect = Rect::new(900, 100, 200, 300);
    sys.add_window(
        window(3, 7, "Colours", Rect::new(900, 100, 200, 300), true),
        tree,
    );
    sys.lock().refuse_front = true;
    let typing = || {
        one(
            &desk,
            Step::Type {
                text: "hi".into(),
                into: Some("e3".into()),
            },
        )
    };

    // The app cannot say who has the keys: the window list decides, and by
    // it Notes is not in front.
    let r = typing();
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
    assert!(sys.lock().sent.is_empty());

    // The app says Notes has the keys (the other window is a palette):
    // nothing is brought forward and the text is typed.
    sys.lock().fronted.clear();
    sys.lock().key_window = Some(true);
    let r = typing();
    assert_eq!((r.route.as_str(), r.error), ("input", None));
    assert!(sys.lock().fronted.is_empty());
    assert_eq!(sys.lock().sent, plan::text_plan("hi"));
}

#[test]
fn typing_is_refused_while_another_document_of_the_app_keeps_the_keys() {
    let (sys, desk) = desktop();
    see(&desk);
    // A second document lies over the middle of Notes; by the window list
    // alone it would pass for a dialog of Notes.
    let mut tree = vec![node(300, 50032, "Other notes", 0)];
    tree[0].rect = Rect::new(300, 200, 200, 200);
    sys.add_window(
        window(3, 7, "Other notes", Rect::new(300, 200, 200, 200), true),
        tree,
    );
    sys.lock().refuse_front = true;
    sys.lock().key_window = Some(false);
    let r = one(
        &desk,
        Step::Type {
            text: "hi".into(),
            into: Some("e3".into()),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
    assert_eq!(sys.lock().fronted, vec![1]);
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn a_dialog_of_the_app_over_the_window_does_not_stop_typing() {
    let (sys, desk) = desktop();
    see(&desk);
    let mut tree = vec![node(300, 50032, "Save", 0)];
    tree[0].rect = Rect::new(300, 200, 200, 200);
    sys.add_window(
        window(3, 7, "Save", Rect::new(300, 200, 200, 200), true),
        tree,
    );
    let r = one(
        &desk,
        Step::Type {
            text: "hi".into(),
            into: Some("e3".into()),
        },
    );
    assert_eq!((r.route.as_str(), r.error), ("input", None));
    assert!(sys.lock().fronted.is_empty());
}

#[test]
fn windows_opening_and_closing_reach_the_timeline_by_themselves() {
    let (sys, desk) = desktop();
    see(&desk);
    let since = desk.status().seq;
    let mut tree = vec![node(200, 50032, "Save As", 0)];
    tree[0].rect = Rect::new(50, 50, 400, 300);
    sys.add_window(
        window(2, 7, "Save As", Rect::new(50, 50, 400, 300), true),
        tree,
    );
    let waited = desk
        .wait(
            since,
            &WaitUntil::Window {
                title_contains: "save as".into(),
                present: true,
            },
            2000,
        )
        .unwrap();
    assert!(waited.met);
    assert!(waited
        .changes
        .iter()
        .any(|c| c.window == 2 && matches!(c.kind, ChangeKind::WindowOpened { .. })));
    assert!(waited
        .changes
        .iter()
        .any(|c| c.window == 2 && matches!(c.kind, ChangeKind::WindowFocused { .. })));

    // The watcher finds the closing with nobody asking.
    let since = waited.seq;
    sys.close_window(2);
    let closed = desk.wait(since, &WaitUntil::AnyChange, 2000).unwrap();
    assert!(closed.met);
    let (changes, _) = desk.changes_since(since);
    assert!(changes.iter().any(|c| c.window == 2
        && matches!(&c.kind, ChangeKind::WindowClosed { title, .. } if title == "Save As")));
}

#[test]
fn a_ref_of_a_closed_window_is_stale() {
    let (sys, desk) = desktop();
    see(&desk);
    sys.close_window(1);
    let r = one(
        &desk,
        Step::Invoke {
            target: "e2".into(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::StaleRef))
    );
}

#[test]
fn an_app_notification_marks_its_tracked_windows_and_the_change_enters_the_timeline() {
    let (sys, desk) = desktop();
    see(&desk);
    let since = desk.status().seq;
    let reads = sys.lock().reads;
    sys.edit(1, 5, |n| n.name = "Goodbye".to_string());
    // A notification from another app does nothing.
    let sink = sys.lock().sink.clone().unwrap();
    sink.app_changed(99);
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(sys.lock().reads, reads);
    assert_eq!(desk.status().seq, since);
    // One from the window's own app leads to a re-read after the debounce.
    sink.app_changed(7);
    let started = Instant::now();
    while desk.status().seq == since && started.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let (changes, _) = desk.changes_since(since);
    assert!(
        changes
            .iter()
            .any(|c| c.window == 1 && matches!(c.kind, ChangeKind::ElementChanged { .. })),
        "{changes:?}"
    );
}

#[test]
fn waiting_finds_a_change_no_notification_announced() {
    let (sys, desk) = desktop();
    see(&desk);
    let since = desk.status().seq;
    sys.edit(1, 5, |n| n.name = "Goodbye".to_string());
    let w = desk
        .wait(
            since,
            &WaitUntil::Text {
                contains: "goodbye".into(),
                window: WindowSel::Focused,
            },
            2000,
        )
        .unwrap();
    assert!(w.met);
    let gone = desk.wait(
        since,
        &WaitUntil::Element {
            query: Query {
                text: "Hello".into(),
                role: None,
                window: WindowSel::Id(1),
            },
            present: false,
        },
        500,
    );
    assert!(gone.unwrap().met);
    let never = desk
        .wait(
            since,
            &WaitUntil::Text {
                contains: "nowhere".into(),
                window: WindowSel::Focused,
            },
            60,
        )
        .unwrap();
    assert!(!never.met);
    assert_eq!(
        desk.wait(
            since,
            &WaitUntil::Text {
                contains: String::new(),
                window: WindowSel::All
            },
            10
        )
        .unwrap_err()
        .code,
        ErrorCode::Invalid
    );
}

#[test]
fn wait_for_as_a_step_confirms_or_times_out() {
    let (sys, desk) = desktop();
    see(&desk);
    sys.edit(1, 5, |n| n.name = "Done".to_string());
    let ok = one(
        &desk,
        Step::WaitFor {
            until: WaitUntil::Text {
                contains: "done".into(),
                window: WindowSel::Focused,
            },
            timeout_ms: 1000,
        },
    );
    assert_eq!((ok.route.as_str(), ok.effect), ("wait", Effect::Confirmed));
    let late = one(
        &desk,
        Step::WaitFor {
            until: WaitUntil::Window {
                title_contains: "nowhere".into(),
                present: true,
            },
            timeout_ms: 50,
        },
    );
    assert_eq!(
        (late.effect, late.error),
        (Effect::Failed, Some(ErrorCode::Timeout))
    );
}

#[test]
fn find_ranks_across_windows_and_takes_a_role() {
    let (sys, desk) = desktop();
    let mut tree = vec![node(200, 50032, "Other", 0), node(201, 50000, "Add row", 1)];
    tree[0].rect = Rect::new(900, 0, 400, 300);
    sys.add_window(
        window(2, 9, "Other", Rect::new(900, 0, 400, 300), true),
        tree,
    );
    let hits = desk
        .find(
            &Query {
                text: "add".into(),
                role: None,
                window: WindowSel::All,
            },
            10,
        )
        .unwrap();
    let found: Vec<(u64, &str)> = hits
        .iter()
        .map(|h| (h.window.id, h.element.name.as_str()))
        .collect();
    assert_eq!(
        found,
        vec![(1, "Add"), (2, "Add row")],
        "the exact name first, though its window is behind"
    );
    let edits = desk
        .find(
            &Query {
                text: String::new(),
                role: Some("edit".into()),
                window: WindowSel::Id(1),
            },
            10,
        )
        .unwrap();
    assert_eq!(edits.len(), 2);
    // A ref from find works in act.
    let r = one(
        &desk,
        Step::Invoke {
            target: hits[0].element.r.clone(),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed);
}

#[test]
fn look_needs_screen_recording_and_returns_a_png() {
    let (sys, desk) = desktop();
    see(&desk);
    let shot = desk.look(&LookTarget::Element("e7".into()), 0).unwrap();
    assert_eq!(&shot.png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(shot.rect, Rect::new(100, 100, 200, 200));
    // Two pixels per point on the pretend display.
    assert_eq!((shot.width, shot.height), (400, 400));
    assert_eq!(shot.colors.len(), 1);
    let small = desk
        .look(&LookTarget::Window(WindowSel::Focused), 100)
        .unwrap();
    assert_eq!(small.rect, Rect::new(0, 0, 800, 600));
    assert_eq!(small.width.max(small.height), 100);
    assert_eq!(
        desk.look(&LookTarget::Screen, 64).unwrap().rect,
        Rect::new(0, 0, 1440, 900)
    );
    assert_eq!(
        desk.look(&LookTarget::Region(Rect::new(5000, 5000, 10, 10)), 0)
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );

    sys.lock().perms.screen_recording = false;
    let err = desk.look(&LookTarget::Screen, 0).unwrap_err();
    assert_eq!(err.code, ErrorCode::NoAccess);
    assert!(err
        .message
        .contains("Privacy & Security > Screen Recording"));
}

/// A second window, in front of Notes and over part of it, with one button.
fn other_window(sys: &FakeSys) {
    let mut win = node(200, 50032, "Other", 0);
    win.rect = Rect::new(400, 0, 400, 300);
    let mut go = node(201, 50000, "Go", 1);
    go.rect = Rect::new(420, 20, 80, 20);
    go.can_invoke = true;
    sys.add_window(
        window(2, 9, "Other", Rect::new(400, 0, 400, 300), true),
        vec![win, go],
    );
}

/// The ref `see` handed out for the element named `name` of a window.
fn ref_of(desk: &MacDesktop, window: u64, name: &str) -> String {
    let snap = desk
        .see(
            &WindowSel::Id(window),
            &SeeOptions {
                scope: Scope::All,
                max: 0,
                offscreen: true,
            },
        )
        .unwrap();
    snap.elements
        .iter()
        .find(|e| e.name == name)
        .map(|e| e.r.clone())
        .unwrap()
}

#[test]
fn look_window_only_takes_the_window_an_element_of_it_or_a_cut_region() {
    let (sys, desk) = desktop();
    other_window(&sys);
    let canvas = ref_of(&desk, 1, "Canvas");

    // The whole window, from its own capture: two pixels per point, left
    // half red and right half green in the pretend capture, though another
    // window lies over its right half.
    let whole = desk
        .look_window_only(1, &LookTarget::Window(WindowSel::Id(1)), 0)
        .unwrap();
    assert_eq!(&whole.png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(whole.rect, Rect::new(0, 0, 800, 600));
    assert_eq!((whole.width, whole.height), (1024, 768));
    assert_eq!(whole.colors.len(), 2);

    // An element of the window: its rectangle, cut from the window picture.
    let element = desk
        .look_window_only(1, &LookTarget::Element(canvas), 0)
        .unwrap();
    assert_eq!(element.rect, Rect::new(100, 100, 200, 200));
    assert_eq!((element.width, element.height), (400, 400));
    assert_eq!(element.colors.len(), 1);
    assert_eq!(element.colors[0].hex, "#FF0000");

    // A region: only its part inside the window, here in the green half.
    let region = desk
        .look_window_only(1, &LookTarget::Region(Rect::new(500, 550, 1000, 1000)), 0)
        .unwrap();
    assert_eq!(region.rect, Rect::new(500, 550, 300, 50));
    assert_eq!((region.width, region.height), (600, 100));
    assert_eq!(region.colors.len(), 1);
    assert_eq!(region.colors[0].hex, "#00FF00");

    // Every picture came from a capture of window 1 alone, none from the screen.
    let s = sys.lock();
    assert_eq!(s.window_captures, vec![1, 1, 1]);
    assert_eq!(s.screen_captures, 0);
}

#[test]
fn look_window_only_refuses_what_is_not_that_window() {
    let (sys, desk) = desktop();
    other_window(&sys);
    let go = ref_of(&desk, 2, "Go");
    ref_of(&desk, 1, "Canvas");

    let err = desk
        .look_window_only(1, &LookTarget::Element(go.clone()), 0)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused);
    assert!(
        err.message.contains("not in that window"),
        "{}",
        err.message
    );
    // The same element is fine for its own window.
    assert!(desk
        .look_window_only(2, &LookTarget::Element(go), 0)
        .is_ok());

    for target in [
        LookTarget::Window(WindowSel::Id(2)),
        LookTarget::Window(WindowSel::Focused),
        LookTarget::Window(WindowSel::All),
        LookTarget::Screen,
    ] {
        assert_eq!(
            desk.look_window_only(1, &target, 0).unwrap_err().code,
            ErrorCode::Invalid,
            "{target:?}"
        );
    }
    assert_eq!(
        desk.look_window_only(1, &LookTarget::Region(Rect::new(900, 700, 50, 50)), 0)
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(
        desk.look_window_only(77, &LookTarget::Window(WindowSel::Id(77)), 0)
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(sys.lock().window_captures, vec![2]);
}

#[test]
fn look_window_only_refuses_a_minimized_or_off_screen_window() {
    let (sys, desk) = desktop();
    let target = LookTarget::Window(WindowSel::Id(1));
    sys.lock().windows[0].minimized = true;
    let err = desk.look_window_only(1, &target, 0).unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused);
    assert!(err.message.contains("minimized"), "{}", err.message);

    {
        let mut s = sys.lock();
        s.windows[0].minimized = false;
        s.windows[0].rect = Rect::new(5000, 5000, 100, 100);
    }
    let err = desk.look_window_only(1, &target, 0).unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);
    assert!(err.message.contains("not on any screen"), "{}", err.message);
    assert!(sys.lock().window_captures.is_empty());
}

#[test]
fn look_window_only_needs_screen_recording() {
    let (sys, desk) = desktop();
    sys.lock().perms.screen_recording = false;
    let err = desk
        .look_window_only(1, &LookTarget::Window(WindowSel::Id(1)), 0)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NoAccess);
    assert!(err
        .message
        .contains("Privacy & Security > Screen Recording"));
    assert!(sys.lock().window_captures.is_empty());
}

#[test]
fn look_window_only_gives_an_error_and_not_a_blank_picture_for_no_pixels() {
    let (sys, desk) = desktop();
    let target = LookTarget::Window(WindowSel::Id(1));
    sys.lock().window_null = true;
    assert_eq!(
        desk.look_window_only(1, &target, 0).unwrap_err().code,
        ErrorCode::Os
    );
    {
        let mut s = sys.lock();
        s.window_null = false;
        s.window_empty = true;
    }
    let err = desk.look_window_only(1, &target, 0).unwrap_err();
    assert_eq!(err.code, ErrorCode::Os);
    assert!(err.message.contains("empty"), "{}", err.message);
    // Without the limit, `look` still captures the screen as before.
    let shot = desk.look(&target, 0).unwrap();
    assert_eq!(shot.rect, Rect::new(0, 0, 800, 600));
    assert_eq!(shot.colors[0].hex, "#0000FF");
    assert_eq!(sys.lock().screen_captures, 1);
    assert_eq!(sys.lock().window_captures, vec![1, 1]);
}

#[test]
fn status_names_what_works_and_what_is_missing() {
    let (sys, desk) = desktop();
    let all = desk.status();
    assert_eq!(
        (all.platform.as_str(), all.state, all.reason.clone()),
        ("macos", RunState::Ready, None)
    );
    for name in [
        "see",
        "find",
        "act",
        "wait",
        "look",
        "timeline",
        "events",
        "guard",
        "stop_key",
        "accessibility",
        "screen_recording",
    ] {
        assert!(
            all.capabilities.iter().any(|c| c == name),
            "{name} in {:?}",
            all.capabilities
        );
    }

    sys.lock().perms.accessibility = false;
    sys.lock().perms.screen_recording = false;
    let none = desk.status();
    for name in [
        "see",
        "find",
        "act",
        "look",
        "accessibility",
        "screen_recording",
        "events",
    ] {
        assert!(
            !none.capabilities.iter().any(|c| c == name),
            "{name} in {:?}",
            none.capabilities
        );
    }
    let reason = none.reason.unwrap();
    assert!(
        reason.contains(no_accessibility())
            && reason.contains("Privacy & Security > Screen Recording")
    );
    assert_eq!(none.state, RunState::Ready);
}

#[test]
fn reading_without_accessibility_says_what_to_turn_on() {
    let (_sys, desk) = desktop_with(config(), |sys| {
        let mut s = sys.lock();
        s.perms.accessibility = false;
        s.windows[0].accessible = false;
    });
    let err = desk
        .see(&WindowSel::Focused, &SeeOptions::default())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NoAccess);
    assert!(err.message.contains(no_accessibility()));
    // Listing windows needs no permission.
    assert_eq!(desk.windows().unwrap().len(), 1);
}

#[test]
fn dropping_the_desktop_stops_the_operating_system_side() {
    let (sys, desk) = desktop();
    see(&desk);
    drop(desk);
    assert!(sys.lock().shut);
}

#[test]
fn a_stop_while_typing_ends_it_between_two_batches_and_says_how_far_it_got() {
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().stop_after_sends = Some(1);
    let text = "x".repeat(plan::TEXT_BATCH * 2 + 8);
    let r = one(
        &desk,
        Step::Type {
            text: text.clone(),
            into: None,
        },
    );
    assert_eq!(
        (r.effect, r.error, r.route.as_str()),
        (Effect::Failed, Some(ErrorCode::Stopped), "input")
    );
    let first = plan::text_batches(&text).remove(0);
    assert!(
        r.detail.contains(&format!(
            "{} of {} characters had been typed",
            first.1,
            text.chars().count()
        )),
        "{}",
        r.detail
    );
    assert_eq!(sys.lock().sent, first.0, "nothing after the stop went out");
}

#[test]
fn typing_is_masked_when_the_focus_turns_to_a_password_field_while_waiting() {
    let (sys, desk) = desktop();
    see(&desk);
    {
        let mut s = sys.lock();
        s.focused_password_first = vec![Some(false)];
        s.focused_password = Some(true);
    }
    let r = one(
        &desk,
        Step::Type {
            text: "hunter2".into(),
            into: None,
        },
    );
    assert_eq!(r.step, "type <7 chars>");
    assert_eq!(r.effect, Effect::Unverified);
    assert!(!format!("{r:?}").contains("hunter2"));
}

#[test]
fn a_text_longer_than_the_limit_is_refused_before_anything_is_sent() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Type {
            text: "x".repeat(deskhawk_core::MAX_TYPE_CHARS + 1),
            into: Some("e3".into()),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );
    assert!(sys.lock().sent.is_empty());
    assert!(sys.lock().focus_set.is_empty());
}

#[test]
fn a_click_on_an_element_that_cannot_be_found_again_sends_nothing() {
    let (sys, desk) = desktop();
    see(&desk);
    // The canvas (e7) leaves the app's tree; the engine's model still has it.
    sys.lock()
        .trees
        .get_mut(&1)
        .unwrap()
        .retain(|n| n.runtime_id != vec![6]);
    let r = one(
        &desk,
        Step::Click {
            target: Target::Ref("e7".into()),
            button: MouseButton::Left,
            count: 2,
            with: String::new(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::StaleRef)),
        "{}",
        r.detail
    );
    assert!(
        r.detail
            .contains("could not be found again after its window came to the front"),
        "{}",
        r.detail
    );
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn open_waits_for_the_person_like_other_input() {
    let cfg = MacConfig {
        guard: GuardConfig {
            pause_ms: 60_000,
            ..GuardConfig::default()
        },
        ..config()
    };
    let (sys, desk) = desktop_with(cfg, |_| {});
    sys.lock().guard.clone().unwrap().on_event(&pointer());
    let r = one(
        &desk,
        Step::Open {
            target: "TextEdit".into(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Paused))
    );
    assert!(sys.lock().opened.is_empty());
}

// ---------------------------------------------- hover, drag, hold, modifiers

fn at(x: i32, y: i32) -> Target {
    Target::Point { x, y }
}

fn on(r: &str) -> Target {
    Target::Ref(r.into())
}

fn drag(from: Target, to: Target) -> Step {
    Step::Drag {
        from,
        to,
        via: Vec::new(),
        button: MouseButton::Left,
    }
}

fn hold(chord: &str, ms: u64) -> Step {
    Step::Hold {
        chord: chord.into(),
        ms,
    }
}

fn click_with(target: Target, with: &str) -> Step {
    Step::Click {
        target,
        button: MouseButton::Left,
        count: 1,
        with: with.into(),
    }
}

/// The button of a drag coming up at a point.
fn up(x: i32, y: i32, button: MouseButton) -> InputEvent {
    InputEvent::Up {
        x,
        y,
        button,
        clicks: 1,
        flags: 0,
    }
}

/// Where the pointer went while a button was down.
fn dragged(sent: &[InputEvent]) -> Vec<(i32, i32)> {
    let place = |e: &InputEvent| match e {
        InputEvent::Drag { x, y, .. } => Some((*x, *y)),
        _ => None,
    };
    sent.iter().filter_map(place).collect()
}

/// Bounds a test decides about: may the pointer be at this point?
struct Where<F>(F);

impl<F: Fn(i32, i32) -> bool + Sync> Bounds for Where<F> {
    fn points(&self, points: &[(i32, i32)]) -> crate::Result<()> {
        if points.iter().all(|(x, y)| (self.0)(*x, *y)) {
            return Ok(());
        }
        Err(Error::new(ErrorCode::OutOfScope, "that is outside"))
    }

    fn keyboard(&self) -> crate::Result<()> {
        self.points(&[(0, 0)])
    }
}

/// The steps that move the pointer.
fn mouse_steps() -> Vec<Step> {
    let scroll = |target| Step::Scroll {
        target,
        dx: 0,
        dy: 1,
    };
    vec![
        click_with(on("e7"), ""),
        click_with(at(5, 5), ""),
        click_with(at(5, 5), "cmd"),
        Step::Hover { target: on("e7") },
        Step::Hover { target: at(5, 5) },
        drag(on("e7"), at(50, 50)),
        scroll(on("e7")),
        scroll(at(5, 5)),
    ]
}

/// The steps that press keys.
fn key_steps() -> Vec<Step> {
    let into = |r: Option<&str>| Step::Type {
        text: "w".into(),
        into: r.map(String::from),
    };
    let key = Step::Key { chord: "w".into() };
    vec![into(Some("e3")), into(None), key, hold("a", 20)]
}

/// Run the steps, all at once, while another step has the turn. `meanwhile`
/// happens while they wait for it.
pub(crate) fn in_line(
    desk: &MacDesktop,
    steps: Vec<Step>,
    run: impl Fn(Step) -> deskhawk_core::StepResult + Sync,
    meanwhile: impl FnOnce(),
) -> Vec<deskhawk_core::StepResult> {
    let turn = desk.engine.turn.take(Duration::ZERO, &|| Ok(())).unwrap();
    std::thread::scope(|all| {
        let run = &run;
        let steps: Vec<_> = steps
            .into_iter()
            .map(|step| all.spawn(move || run(step)))
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        meanwhile();
        drop(turn);
        steps.into_iter().map(|s| s.join().unwrap()).collect()
    })
}

/// A window of the app `pid` that covers everything and takes the keys.
fn over_all(pid: u32) -> (WindowInfo, Vec<RawNode>) {
    let all = Rect::new(0, 0, 800, 600);
    let mut tree = vec![node(200, 50032, "Cover", 0)];
    tree[0].rect = all;
    (window(2, pid, "Cover", all, true), tree)
}

/// Another app's window that covers everything.
fn cover(sys: &FakeSys, after: usize) {
    let (info, tree) = over_all(9);
    sys.lock().after_sends = Some((after, Then::Window(info, tree)));
}

/// The person changes to this window.
fn raise(sys: &FakeSys, id: u64) {
    let mut s = sys.lock();
    s.windows.sort_by_key(|w| w.id != id);
    for w in &mut s.windows {
        w.focused = w.id == id;
    }
}

/// Such a window got nothing, and the refusal does not name it.
fn kept_from_cover(sys: &FakeSys, r: &deskhawk_core::StepResult) {
    let got = (r.effect, r.error);
    let want = (Effect::Refused, Some(ErrorCode::Refused));
    assert_eq!(got, want, "{}: {}", r.step, r.detail);
    assert!(r.detail.starts_with("another window "), "{}", r.detail);
    assert!(!r.detail.contains("Cover") && r.changes.is_empty());
    assert!(sys.lock().sent.is_empty(), "{}", r.step);
}

#[test]
fn a_hover_rests_the_pointer_and_lists_what_appeared() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(&desk, Step::Hover { target: on("e7") });
    assert_eq!(
        (r.step.as_str(), r.route.as_str(), r.error),
        ("hover e7", "input", None)
    );
    assert_eq!(r.effect, Effect::NoChange, "nothing appeared");
    assert_eq!(sys.lock().sent, plan::hover_plan((200, 200), (199, 200)));

    // The app answers the pointer, as with a tip in its page.
    let next = sys.lock().sends + 1;
    sys.lock().after_sends = Some((next, Then::Rename(1, 5, "Saves the file")));
    let r = one(
        &desk,
        Step::Hover {
            target: at(205, 205),
        },
    );
    assert_eq!(
        (r.step.as_str(), r.effect),
        ("hover 205,205", Effect::Confirmed)
    );
    assert!(r
        .changes
        .iter()
        .any(|c| matches!(c.kind, ChangeKind::ElementChanged { .. })));
    assert!(sys.lock().held().is_empty(), "a hover presses nothing");
}

#[test]
fn a_drag_presses_passes_every_point_and_lets_go_at_its_end() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(
        &desk,
        Step::Drag {
            from: on("e7"),
            to: at(400, 300),
            via: vec![(300, 100), (500, 250)],
            button: MouseButton::Right,
        },
    );
    assert_eq!(r.step, "drag e7 to 400,300 via 300,100 500,250 right");
    assert_eq!(
        (r.route.as_str(), r.effect, r.error),
        ("input", Effect::NoChange, None),
        "{}",
        r.detail
    );
    let s = sys.lock();
    let mut press = plan::click_plan(200, 200, MouseButton::Right, 1, 0);
    press.pop();
    assert_eq!(s.sent[..3], press, "it goes there and presses, as a click");
    assert_eq!(s.sent.last(), Some(&up(400, 300, MouseButton::Right)));
    let way = dragged(&s.sent);
    assert_eq!(way.len(), s.sent.len() - 4, "only moves in between");
    assert!(way.len() > 3, "it moves in small steps, not {}", way.len());
    assert!(way.contains(&(300, 100)) && way.contains(&(500, 250)));
    assert_eq!(way.last(), Some(&(400, 300)));
}

#[test]
fn a_drag_is_confirmed_by_what_changed_in_either_window() {
    let (sys, desk) = desktop();
    see(&desk);
    other_window(&sys);
    let next = sys.lock().sends + 2;
    // What was dragged leaves the window where the drag began.
    sys.lock().after_sends = Some((next, Then::Rename(1, 5, "Bye")));
    let r = one(&desk, drag(at(50, 400), at(700, 200)));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Confirmed, None),
        "{}",
        r.detail
    );
    assert!(r.changes.iter().any(|c| c.window == 1));
}

#[test]
fn a_step_in_a_window_that_cannot_be_read_is_unverified() {
    let (sys, desk) = desktop();
    see(&desk);
    let effect = |step| {
        let r = one(&desk, step);
        assert_eq!(r.error, None, "{}: {}", r.step, r.detail);
        r.effect
    };
    assert_eq!(effect(hold("a", 20)), Effect::NoChange);
    other_window(&sys);
    sys.lock().trees.remove(&2);
    let other = || at(700, 200);
    let hover = Step::Hover { target: other() };
    assert_eq!(effect(hover), Effect::Unverified);
    // Where a drag began counts as much as where it ends.
    assert_eq!(effect(drag(at(50, 400), other())), Effect::Unverified);
    assert_eq!(effect(drag(other(), at(50, 400))), Effect::Unverified);
    assert_eq!(effect(drag(at(50, 400), at(90, 400))), Effect::NoChange);
    // A hold is judged by the window that has the keyboard, now the other.
    assert_eq!(effect(hold("a", 20)), Effect::Unverified);
}

#[test]
fn a_step_that_touches_no_window_is_unverified() {
    let (sys, desk) = desktop();
    see(&desk);
    let effect = |step| {
        let r = one(&desk, step);
        assert_eq!(r.error, None, "{}: {}", r.step, r.detail);
        r.effect
    };
    let bare = || at(1000, 700);
    let hover = Step::Hover { target: bare() };
    assert_eq!(effect(hover), Effect::Unverified);
    assert_eq!(effect(drag(at(50, 400), bare())), Effect::Unverified);
    assert_eq!(effect(drag(bare(), at(50, 400))), Effect::Unverified);
    assert_eq!(desk.status().tracked_windows, 1, "no window is not one");
    sys.close_window(1);
    for step in key_steps().split_off(1) {
        assert_eq!(effect(step), Effect::Unverified);
    }
}

#[test]
fn what_a_key_does_in_a_password_field_does_not_show() {
    let (sys, desk) = desktop();
    see(&desk);
    // An app that does not say what has the focus could have it in one.
    for hidden in [Some(true), None, Some(false)] {
        sys.lock().focused_password = hidden;
        for step in key_steps().split_off(2) {
            let r = one(&desk, step);
            let want = match hidden {
                Some(false) => Effect::NoChange,
                _ => Effect::Unverified,
            };
            assert_eq!((r.effect, r.error), (want, None), "{}", r.step);
        }
    }
}

#[test]
fn a_drag_never_ends_on_a_window_that_was_not_seen_there() {
    let (sys, desk) = desktop();
    see(&desk);
    other_window(&sys);
    // Its start brings Notes to the front, over the end.
    let r = one(&desk, drag(on("e7"), at(500, 200)));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused)),
        "{}",
        r.detail
    );
    let s = sys.lock();
    assert_eq!(s.fronted, [1]);
    assert!(s.sent.is_empty());
}

#[test]
fn a_drag_never_begins_on_a_window_that_came_over_its_start() {
    let (sys, desk) = desktop();
    see(&desk);
    // It comes up while the end is looked at a second time, and leaves the
    // end free.
    let rect = Rect::new(180, 180, 300, 300);
    let mut tree = vec![node(200, 50032, "Other", 0)];
    tree[0].rect = rect;
    let other = window(2, 9, "Other", rect, false);
    sys.lock().up_at_place = Some((3, other, tree));
    let r = one(&desk, drag(on("e7"), on("e10")));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused)),
        "{}",
        r.detail
    );
    assert!(r.detail.contains("covers e7"), "{}", r.detail);
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn what_comes_while_the_pointer_goes_to_the_start_prevents_the_press() {
    let run = |prepare: &dyn Fn(&FakeSys), inside: fn(&FakeSys) -> bool| {
        let (sys, desk) = desktop();
        see(&desk);
        prepare(&sys);
        let desktop = sys.clone();
        let limit = Where(move |_, _| inside(&desktop));
        let step = drag(on("e7"), at(500, 400));
        let r = desk.act_within(&step, &limit).unwrap();
        assert_eq!((r.effect, r.route.as_str()), (Effect::Refused, "none"));
        assert_eq!(sys.lock().sent, plan::go_plan(200, 200), "{}", r.detail);
        r.error
    };
    let person = |sys: &FakeSys| sys.lock().after_sends = Some((1, Then::Person(pointer())));
    assert_eq!(run(&person, |_| true), Some(ErrorCode::Paused));
    let stop = |sys: &FakeSys| sys.lock().stop_after_sends = Some(1);
    assert_eq!(run(&stop, |_| true), Some(ErrorCode::Stopped));
    let window = |sys: &FakeSys| cover(sys, 1);
    assert_eq!(run(&window, |_| true), Some(ErrorCode::Refused));
    // The place where it begins is outside the limit by then.
    let leaves = |sys: &FakeSys| sys.lock().sends == 0;
    assert_eq!(run(&|_| {}, leaves), Some(ErrorCode::OutOfScope));
}

#[test]
fn a_drag_that_ends_early_lets_go_where_it_began() {
    let run = |prepare: &dyn Fn(&FakeSys)| {
        let (sys, desk) = desktop();
        see(&desk);
        prepare(&sys);
        let r = one(&desk, drag(on("e7"), at(500, 400)));
        assert_eq!((r.effect, r.route.as_str()), (Effect::Failed, "input"));
        assert!(r.detail.contains("where the drag began"), "{}", r.detail);
        let s = sys.lock();
        assert!(s.held().is_empty(), "nothing stays down");
        assert_eq!(s.sent.last(), Some(&up(200, 200, MouseButton::Left)));
        r.error
    };
    let person = |sys: &FakeSys| sys.lock().after_sends = Some((3, Then::Person(pointer())));
    assert_eq!(run(&person), Some(ErrorCode::Paused));
    let stop = |sys: &FakeSys| sys.lock().stop_after_sends = Some(3);
    assert_eq!(run(&stop), Some(ErrorCode::Stopped));
    // A window of another app comes over its end.
    assert_eq!(run(&|sys| cover(sys, 3)), Some(ErrorCode::Refused));
}

#[test]
fn a_window_the_app_shows_while_dragging_does_not_end_the_drag() {
    let (sys, desk) = desktop();
    see(&desk);
    // What is dragged, drawn in a window of its own under the pointer.
    let image = window(3, 7, "", Rect::new(450, 350, 100, 100), false);
    sys.lock().after_sends = Some((3, Then::Window(image, vec![node(300, 50032, "", 0)])));
    let r = one(&desk, drag(on("e7"), at(500, 400)));
    assert_eq!(r.error, None, "{}", r.detail);
    let s = sys.lock();
    assert_eq!(s.sent.last(), Some(&up(500, 400, MouseButton::Left)));
}

#[test]
fn a_drag_does_not_let_go_over_a_window_that_was_somewhere_else() {
    let run = |end: Target, prepare: &dyn Fn(&FakeSys), then: Then| {
        let (sys, desk) = desktop();
        see(&desk);
        prepare(&sys);
        sys.lock().after_sends = Some((3, then));
        let r = one(&desk, drag(at(200, 500), end));
        assert_eq!(
            (r.effect, r.error),
            (Effect::Failed, Some(ErrorCode::Refused)),
            "{}",
            r.detail
        );
        assert!(r.detail.contains("came over its end"), "{}", r.detail);
        let last = up(200, 500, MouseButton::Left);
        assert_eq!(sys.lock().sent.last(), Some(&last));
    };
    // The program has a second window, so far behind the first.
    let behind = |sys: &FakeSys| {
        let second = window(3, 7, "Notes 2", Rect::new(450, 350, 100, 100), false);
        sys.lock().windows.push(second);
    };
    run(at(500, 400), &behind, Then::Raise(3));
    // A new window of the program at the end does not show what is dragged.
    let new = window(3, 9, "Ask", Rect::new(650, 150, 100, 100), false);
    let new = Then::Window(new, vec![node(300, 50032, "Ask", 0)]);
    run(at(700, 200), &other_window, new);
}

#[test]
fn a_bug_while_something_is_down_lets_go_of_it() {
    let (sys, desk) = desktop();
    see(&desk);
    let steps = [
        (drag(on("e7"), at(500, 400)), 3),
        (hold("cmd+shift+a", 5000), 3),
        (click_with(on("e7"), "cmd+shift"), 3),
    ];
    for (step, after) in steps {
        let sends = {
            let mut s = sys.lock();
            s.sent.clear();
            s.after_sends = Some((s.sends + after, Then::Panic));
            s.sends
        };
        let ended = catch_unwind(AssertUnwindSafe(|| one(&desk, step.clone())));
        assert!(ended.is_err(), "{step:?} was to hit the bug");
        let s = sys.lock();
        assert!(s.sends > sends + after, "something was let go");
        assert!(s.held().is_empty(), "{step:?} left something down");
    }
}

#[test]
fn a_release_the_system_does_not_take_is_said() {
    let (sys, desk) = desktop();
    see(&desk);
    for step in [
        drag(on("e7"), at(500, 400)),
        hold("cmd+a", 60),
        click_with(on("e7"), "cmd"),
    ] {
        {
            let mut s = sys.lock();
            s.sent.clear();
            s.after_sends = Some((s.sends + 2, Then::Fail));
        }
        let r = one(&desk, step);
        assert_eq!((r.effect, r.error), (Effect::Failed, Some(ErrorCode::Os)));
        assert!(r.detail.contains("may still be down"), "{}", r.detail);
    }
}

#[test]
fn a_drag_is_kept_inside_its_bounds_all_the_way() {
    let (sys, desk) = desktop();
    see(&desk);
    let step = drag(on("e7"), at(400, 200));
    // Its way crosses ground it may not touch: it never starts.
    let r = desk.act_within(&step, &Where(|x, _| x < 300)).unwrap();
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::OutOfScope))
    );
    assert!(sys.lock().sent.is_empty());

    // The same ground is taken away while it is under way.
    let desktop = sys.clone();
    let shrinking = Where(move |x, _| x < 300 || desktop.lock().sends == 0);
    let r = desk.act_within(&step, &shrinking).unwrap();
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::OutOfScope))
    );
    let s = sys.lock();
    assert!(dragged(&s.sent).iter().all(|(x, _)| *x < 300));
    assert_eq!(s.sent.last(), Some(&up(200, 200, MouseButton::Left)));
    assert!(s.held().is_empty());
}

#[test]
fn a_drag_needs_both_its_ends_in_view() {
    let below = Rect::new(90, 390, 100, 20);
    // Bringing the start (6) into view scrolls the end (9) down once.
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().into_view = vec![(6, 9, below)];
    let r = one(&desk, drag(on("e7"), on("e10")));
    assert_eq!(r.error, None, "{}", r.detail);
    let last = up(140, 400, MouseButton::Left);
    assert_eq!(sys.lock().sent.last(), Some(&last), "where the end is now");

    // They do not fit: each one pushes the other away.
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().into_view = vec![(6, 9, below), (9, 9, Rect::new(90, 90, 100, 20))];
    let r = one(&desk, drag(on("e7"), on("e10")));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
    assert!(r.detail.contains("e7 and e10 do not show"), "{}", r.detail);
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn a_drag_that_makes_no_sense_is_refused_with_nothing_pressed() {
    let (sys, desk) = desktop();
    see(&desk);
    let invalid = |step| {
        let r = one(&desk, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Invalid)),
            "{}",
            r.step
        );
    };
    invalid(drag(at(50, 50), at(50, 50)));
    invalid(drag(on("button"), at(50, 50)));
    invalid(Step::Drag {
        from: at(50, 50),
        to: at(60, 60),
        via: vec![(70, 70); 9],
        button: MouseButton::Left,
    });
    let gone = one(&desk, drag(at(50, 50), on("e99")));
    assert_eq!(gone.error, Some(ErrorCode::NotFound));
    // The person holds a button and keeps the mouse still.
    sys.lock().button_before = true;
    let r = one(&desk, drag(at(50, 50), at(60, 60)));
    assert_eq!(r.error, Some(ErrorCode::Refused));
    assert!(r.detail.contains("already down"), "{}", r.detail);
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn a_button_the_person_holds_still_stops_every_step_with_the_mouse() {
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().button_before = true;
    for step in mouse_steps() {
        let r = one(&desk, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Refused)),
            "{}",
            r.step
        );
        assert!(r.detail.contains("already down"), "{}", r.detail);
        assert!(sys.lock().sent.is_empty(), "{}", r.step);
    }
}

#[test]
fn a_hold_keeps_its_keys_down_for_its_time() {
    let (sys, desk) = desktop();
    let started = Instant::now();
    let r = one(&desk, hold("cmd+shift+a", 60));
    assert!(started.elapsed() >= Duration::from_millis(60));
    assert_eq!(
        (r.step.as_str(), r.route.as_str(), r.error),
        ("hold cmd+shift+a 60ms", "input", None)
    );
    let keys = parse_chord("cmd+shift+a").unwrap();
    assert_eq!(sys.lock().sent, plan::chord_plan(&keys));

    for step in [hold("cmd+a", 9), hold("cmd+a", 10_001), hold("nokey", 50)] {
        let r = one(&desk, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Invalid))
        );
    }
    assert_eq!(sys.lock().sent.len(), 6, "nothing more was sent");
}

#[test]
fn a_hold_that_ends_early_lets_go_at_once() {
    let run = |prepare: &dyn Fn(&FakeSys)| {
        let (sys, desk) = desktop();
        prepare(&sys);
        let started = Instant::now();
        let r = one(&desk, hold("shift+a", 9000));
        assert!(started.elapsed() < Duration::from_secs(4));
        assert_eq!((r.effect, r.route.as_str()), (Effect::Failed, "input"));
        assert!(r.detail.contains("of 9000 ms"), "{}", r.detail);
        let s = sys.lock();
        assert!(s.held().is_empty(), "nothing stays down");
        assert_eq!(s.sent.len(), 4, "two keys down and up again");
        r.error
    };
    let person = |sys: &FakeSys| sys.lock().after_sends = Some((2, Then::Person(pointer())));
    assert_eq!(run(&person), Some(ErrorCode::Paused));
    let stop = |sys: &FakeSys| sys.lock().stop_after_sends = Some(2);
    assert_eq!(run(&stop), Some(ErrorCode::Stopped));
}

#[test]
fn a_hold_ends_when_the_keyboard_leaves_its_bounds() {
    let (sys, desk) = desktop();
    let outside = Where(|_, _| false);
    let r = desk.act_within(&hold("shift+a", 9000), &outside).unwrap();
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::OutOfScope))
    );
    assert!(sys.lock().sent.is_empty());

    let desktop = sys.clone();
    let shrinking = Where(move |_, _| desktop.lock().sends == 0);
    let r = desk.act_within(&hold("shift+a", 9000), &shrinking).unwrap();
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::OutOfScope))
    );
    assert!(sys.lock().held().is_empty());
}

#[test]
fn a_click_with_modifiers_has_them_down_around_it_and_in_its_events() {
    let (sys, desk) = desktop();
    see(&desk);
    let r = one(&desk, click_with(on("e7"), "cmd+shift"));
    assert_eq!(
        (r.step.as_str(), r.route.as_str(), r.error),
        ("click e7 with cmd+shift", "input", None)
    );
    let both = FLAG_COMMAND | FLAG_SHIFT;
    let key = |code, down, flags| InputEvent::Key { code, down, flags };
    let mut want = vec![
        key(KC_COMMAND, true, FLAG_COMMAND),
        key(KC_SHIFT, true, both),
    ];
    want.extend(plan::click_plan(200, 200, MouseButton::Left, 1, both));
    want.extend([
        key(KC_SHIFT, false, FLAG_COMMAND),
        key(KC_COMMAND, false, 0),
    ]);
    assert_eq!(sys.lock().sent, want);

    for with in ["a", "cmd+", "cmd+enter"] {
        for target in [on("e7"), at(5, 5)] {
            let r = one(&desk, click_with(target, with));
            assert_eq!(
                (r.effect, r.error),
                (Effect::Refused, Some(ErrorCode::Invalid)),
                "{with:?}"
            );
        }
    }
    assert_eq!(sys.lock().sent, want, "nothing more was sent");
}

#[test]
fn a_modifier_the_person_holds_is_neither_pressed_nor_let_go() {
    let (sys, desk) = desktop();
    see(&desk);
    sys.lock().persons_keys = vec![KC_SHIFT];
    for step in [hold("cmd+shift+a", 20), click_with(on("e7"), "cmd+shift")] {
        sys.lock().sent.clear();
        let r = one(&desk, step);
        assert_eq!(r.error, None, "{}", r.detail);
        let s = sys.lock();
        assert!(!s
            .sent
            .iter()
            .any(|e| matches!(e, InputEvent::Key { code, .. } if *code == KC_SHIFT)));
        // It counts all the same: an app reads it from the events.
        let both = FLAG_COMMAND | FLAG_SHIFT;
        let down = |e: &&InputEvent| matches!(e, InputEvent::Key { down: true, .. });
        for e in s.sent.iter().filter(down) {
            assert!(matches!(e, InputEvent::Key { flags, .. } if *flags == both));
        }
        assert!(s.held().is_empty());
    }
}

#[test]
fn a_key_the_person_takes_over_is_left_to_them() {
    let (sys, desk) = desktop();
    let key = TapEvent {
        kind: TapKind::KeyDown,
        ..pointer()
    };
    // The person presses the very key (0 is "a") that a hold has down.
    sys.lock().after_sends = Some((1, Then::Person(key)));
    let r = one(&desk, hold("a", 9000));
    assert_eq!(r.error, Some(ErrorCode::Paused));
    let down = InputEvent::Key {
        code: 0,
        down: true,
        flags: 0,
    };
    assert_eq!(sys.lock().sent, [down], "it comes up when they let go");
}

#[test]
fn a_key_one_call_holds_does_not_change_what_another_sends() {
    let run = |step: Step| {
        let (sys, desk) = desktop();
        std::thread::scope(|calls| {
            let first = calls.spawn(|| one(&desk, hold("ctrl", 200)).error);
            while sys.lock().sends == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            let r = one(&desk, step);
            assert_eq!(r.error, None, "{}", r.detail);
            assert_eq!(first.join().unwrap(), None);
        });
        let s = sys.lock();
        let ctrl = plan::chord_plan(&parse_chord("ctrl").unwrap());
        assert_eq!(s.sent[..2], ctrl, "the rest comes after the hold");
        assert!(s.sent.len() > 2);
    };
    // Each has a desktop of its own, so they can all run at once.
    std::thread::scope(|all| {
        for step in [
            Step::Key { chord: "w".into() },
            Step::Type {
                text: "w".into(),
                into: None,
            },
            Step::Scroll {
                target: at(5, 5),
                dx: 0,
                dy: 1,
            },
            Step::Hover { target: at(5, 5) },
            click_with(at(5, 5), "shift"),
            drag(at(5, 5), at(50, 50)),
            hold("a", 20),
        ] {
            all.spawn(move || run(step));
        }
    });
}

#[test]
fn a_person_who_begins_while_a_step_gets_ready_comes_first() {
    for step in [
        Step::Hover { target: at(5, 5) },
        drag(at(5, 5), at(50, 50)),
        hold("cmd+a", 50),
        click_with(at(5, 5), "cmd"),
    ] {
        // Nobody has looked yet, so the step reads the window itself.
        let (sys, desk) = desktop();
        sys.lock().person_at_read = Some(pointer());
        let r = one(&desk, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Paused)),
            "{}",
            r.step
        );
        assert!(sys.lock().sent.is_empty(), "{}", r.step);
    }
}

#[test]
fn a_window_that_comes_while_the_step_reads_gets_nothing_meant_for_a_ref() {
    for step in [
        click_with(on("e7"), ""),
        Step::Hover { target: on("e7") },
        drag(on("e7"), at(50, 50)),
        Step::Scroll {
            target: on("e7"),
            dx: 0,
            dy: 1,
        },
        key_steps().swap_remove(0),
    ] {
        // The app's own dialog is not what the step is for either.
        for pid in [9, 7] {
            let (sys, desk) = desktop();
            see(&desk);
            sys.lock().up_at_read = Some(over_all(pid));
            kept_from_cover(&sys, &one(&desk, step.clone()));
        }
    }
}

#[test]
fn a_window_that_comes_while_the_app_is_asked_gets_no_text() {
    // The app is asked whether its window has the keys: to bring the window
    // to the front, to follow the focus, and in the last look. The app's own
    // dialog is not what the step is for either.
    for says in [None, Some(true)] {
        for pid in [9, 7] {
            let (sys, desk) = desktop();
            see(&desk);
            {
                let mut s = sys.lock();
                s.key_window = says;
                let (info, tree) = over_all(pid);
                s.up_at_keys = Some((3, info, tree));
            }
            kept_from_cover(&sys, &one(&desk, key_steps().swap_remove(0)));
            assert!(sys.lock().up_at_keys.is_none(), "it came");
        }
    }
}

#[test]
fn a_window_that_comes_during_the_last_hit_test_gets_no_mouse_input() {
    for step in [
        click_with(on("e7"), ""),
        Step::Hover { target: on("e7") },
        Step::Scroll {
            target: on("e7"),
            dx: 0,
            dy: 1,
        },
    ] {
        let (sys, desk) = desktop();
        see(&desk);
        {
            let (info, tree) = over_all(9);
            sys.lock().up_at_hit = Some((2, info, tree));
        }
        kept_from_cover(&sys, &one(&desk, step));
        assert!(sys.lock().up_at_hit.is_none(), "it came");
    }
}

#[test]
fn a_window_that_comes_while_the_step_asks_about_the_focus_gets_no_keys() {
    for step in key_steps().split_off(1) {
        let (sys, desk) = desktop();
        see(&desk);
        sys.lock().up_at_read = Some(over_all(9));
        kept_from_cover(&sys, &one(&desk, step));
    }
}

#[test]
fn a_window_that_comes_while_a_step_waits_gets_nothing_from_it() {
    let mut steps = vec![
        click_with(at(5, 5), ""),
        Step::Hover { target: at(5, 5) },
        drag(at(5, 5), at(50, 50)),
        Step::Scroll {
            target: at(5, 5),
            dx: 0,
            dy: 1,
        },
    ];
    steps.extend(key_steps().split_off(1));
    // The step waits for its turn, or for the person, who is soon done.
    for person in [false, true] {
        let (sys, desk) = desktop();
        // The engine knows the window that comes. Its close button will be
        // at the point, and no refusal may tell how to close it.
        let (info, mut tree) = over_all(9);
        let mut close = node(201, 50000, "Close", 1);
        close.rect = Rect::new(0, 0, 20, 20);
        close.closes_window = true;
        tree.push(close);
        sys.add_window(info, tree);
        ref_of(&desk, 2, "Close");
        raise(&sys, 1);
        see(&desk);
        if person {
            sys.lock().guard.clone().unwrap().on_event(&pointer());
        }
        let come = || raise(&sys, 2);
        for r in in_line(&desk, steps.clone(), |step| one(&desk, step), come) {
            kept_from_cover(&sys, &r);
        }
    }
}

#[test]
fn a_window_that_a_hold_brings_up_does_not_end_it() {
    let (sys, desk) = desktop();
    cover(&sys, 2);
    let r = one(&desk, hold("cmd+tab", 60));
    assert_eq!(r.error, None, "{}", r.detail);
    assert!(sys.lock().held().is_empty());
    assert_eq!(sys.lock().sent.len(), 4);
}

#[test]
fn a_step_that_waited_for_its_turn_asks_the_person_and_the_stop_again() {
    for stop in [false, true] {
        let (sys, desk) = desktop_with(long_pause(), |_| {});
        see(&desk);
        other_window(&sys);
        let mut steps = mouse_steps();
        steps.extend(key_steps());
        steps.push(Step::Focus {
            window: WindowSel::Id(1),
        });
        steps.push(Step::Open {
            target: "TextEdit".into(),
        });
        let guard = sys.lock().guard.clone().unwrap();
        let come = || {
            if stop {
                desk.stop("asked");
            } else {
                guard.on_event(&pointer());
            }
        };
        let code = if stop {
            ErrorCode::Stopped
        } else {
            ErrorCode::Paused
        };
        for r in in_line(&desk, steps, |step| one(&desk, step), come) {
            let got = (r.effect, r.error);
            assert_eq!(got, (Effect::Refused, Some(code)), "{}", r.step);
        }
        let s = sys.lock();
        assert!(s.sent.is_empty() && s.opened.is_empty());
        assert!(s.fronted.is_empty() && s.focus_set.is_empty());
    }
}

#[test]
fn a_step_that_waited_for_its_turn_asks_the_limit_again() {
    let (sys, desk) = desktop();
    see(&desk);
    let mut steps = mouse_steps();
    steps.extend(key_steps());
    let inside = AtomicBool::new(true);
    let limit = Where(|_, _| inside.load(Ordering::SeqCst));
    let run = |step: Step| desk.act_within(&step, &limit).unwrap();
    for r in in_line(&desk, steps, run, || inside.store(false, Ordering::SeqCst)) {
        let got = (r.effect, r.error);
        let want = (Effect::Refused, Some(ErrorCode::OutOfScope));
        assert_eq!(got, want, "{}", r.step);
    }
    assert!(sys.lock().sent.is_empty());

    // The modifiers of a click go to the window that has the keyboard.
    let no_keys = Where(|x, y| (x, y) != (0, 0));
    let click = |with| desk.act_within(&click_with(at(5, 5), with), &no_keys);
    assert_eq!(click("").unwrap().error, None);
    assert_eq!(click("cmd").unwrap().error, Some(ErrorCode::OutOfScope));
}

#[test]
fn the_new_steps_are_refused_like_all_real_input() {
    let steps = || {
        [
            Step::Hover { target: at(5, 5) },
            drag(at(5, 5), at(50, 50)),
            hold("cmd+a", 50),
            click_with(at(5, 5), "cmd"),
        ]
    };
    let refused = |sys: &FakeSys, desk: &MacDesktop, code| {
        // Each may wait seconds for the person, so they all do at once.
        std::thread::scope(|all| {
            for step in steps() {
                all.spawn(move || {
                    let r = one(desk, step);
                    let got = (r.effect, r.error);
                    assert_eq!(got, (Effect::Refused, Some(code)), "{}", r.step);
                });
            }
        });
        assert!(sys.lock().sent.is_empty());
    };

    // The person is using the computer.
    let (sys, desk) = desktop_with(long_pause(), |_| {});
    sys.lock().guard.clone().unwrap().on_event(&pointer());
    refused(&sys, &desk, ErrorCode::Paused);
    // After a stop.
    desk.stop("asked");
    refused(&sys, &desk, ErrorCode::Stopped);
    // The same on the way that a limit takes, and it is not even asked.
    let never = Where(|_, _| panic!("asked after a stop"));
    for step in [drag(at(5, 5), at(50, 50)), hold("cmd+a", 50)] {
        let r = desk.act_within(&step, &never).unwrap();
        assert_eq!(r.error, Some(ErrorCode::Stopped), "{}", r.detail);
    }
    // Without the permission to send input, or to see the person's.
    let (sys, desk) = desktop_with(config(), |sys| sys.lock().perms.accessibility = false);
    refused(&sys, &desk, ErrorCode::NoAccess);
    let (sys, desk) = desktop_with(config(), |sys| {
        sys.lock().guard_watch = Watch::Missing("Input Monitoring is off".into())
    });
    refused(&sys, &desk, ErrorCode::NoAccess);
}

#[path = "paste_tests.rs"]
mod paste;

/// The system would put the pointer at the edge of the nearest display, and
/// something else is there.
#[test]
fn nothing_is_sent_to_a_point_that_is_on_no_display() {
    let display = |x: i32, w: i32| vec![(Rect::new(x, 0, w, 900), 2.0, true)];
    let (sys, desk) = desktop();
    see(&desk);
    // The window goes on past the edge, and the middle of e7 is there too.
    sys.lock().desk.monitors = display(0, 100);
    assert_eq!(desk.window_at_point(130, 110).unwrap(), Some(1));
    let out = || at(130, 110);
    let scroll = Step::Scroll {
        target: out(),
        dx: 0,
        dy: 1,
    };
    let by_way_of = Step::Drag {
        from: at(5, 5),
        to: at(50, 50),
        via: vec![(130, 110)],
        button: MouseButton::Left,
    };
    let beyond = [
        click_with(out(), ""),
        Step::Hover { target: out() },
        scroll,
        drag(out(), at(50, 50)),
        drag(at(50, 50), out()),
        by_way_of,
    ];
    for step in beyond {
        let r = one(&desk, step);
        let got = (r.effect, r.error);
        assert_eq!(got, (Effect::Refused, Some(ErrorCode::Invalid)), "{r:?}");
        assert_eq!(r.detail, "130,110 is on no monitor");
    }
    for step in mouse_steps() {
        let r = one(&desk, step);
        if r.step.contains("e7") {
            assert_eq!(r.error, Some(ErrorCode::Refused), "{r:?}");
            let why = "the middle of e7 is on no monitor";
            assert!(r.detail.starts_with(why), "{r:?}");
        } else {
            assert_eq!(r.error, None, "{r:?}");
        }
    }
    sys.lock().sent.clear();
    // The display goes while the steps wait, and the one beside it is left.
    sys.lock().desk.monitors = display(0, 1440);
    let mut steps = mouse_steps();
    steps.retain(|step| !matches!(step, Step::Drag { .. }));
    steps.push(drag(at(5, 5), at(50, 50)));
    let unplug = || sys.lock().desk.monitors = display(1440, 800);
    for r in in_line(&desk, steps, |step| one(&desk, step), unplug) {
        assert_eq!(r.effect, Effect::Refused, "{r:?}");
        assert!(r.detail.contains("is on no monitor"), "{r:?}");
    }
    assert!(sys.lock().sent.is_empty());
}

#[test]
fn a_drag_does_not_let_go_where_a_display_is_gone() {
    let (sys, desk) = desktop();
    see(&desk);
    let desktop = sys.clone();
    // Once the button is down the display ends before the drag does.
    let limit = Where(move |_, _| {
        let mut s = desktop.lock();
        if !s.held().is_empty() {
            s.desk.monitors = vec![(Rect::new(0, 0, 450, 900), 2.0, true)];
        }
        true
    });
    let step = drag(at(5, 5), at(500, 400));
    let r = desk.act_within(&step, &limit).unwrap();
    assert_eq!((r.effect, r.route.as_str()), (Effect::Failed, "input"));
    assert!(r.detail.contains("500,400 is on no monitor"), "{r:?}");
    let s = sys.lock();
    assert!(s.held().is_empty());
    assert_eq!(s.sent.last(), Some(&up(5, 5, MouseButton::Left)));
}

/// Under an app limit a step at a point is for the app of this window.
#[test]
fn the_window_at_a_point_is_the_front_most_one_that_shows() {
    let there = |minimized: bool, x: i32| {
        let (_, desk) = desktop_with(config(), |sys| {
            let mut over = window(2, 8, "Over it", Rect::new(20, 20, 300, 200), false);
            over.minimized = minimized;
            sys.lock().windows.insert(0, over);
        });
        desk.window_at_point(x, 40).unwrap()
    };
    assert_eq!(there(false, 30), Some(2));
    assert_eq!(there(true, 30), Some(1));
    assert_eq!(there(false, 500), Some(1));
    assert_eq!(there(false, 5000), None);
}
