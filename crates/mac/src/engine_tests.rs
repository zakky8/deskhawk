//! The engine against a pretend desktop (`fake.rs`). These run on any
//! system and cover what the macOS backend shares with the Windows one:
//! refs, routes, the guard, the settle and its verdicts, the timeline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::{
    ChangeKind, Desktop, Effect, ErrorCode, LookTarget, MouseButton, Query, Rect, RunState, Scope,
    SeeOptions, Step, Target, WaitUntil, WindowSel, MAX_STEPS,
};

use crate::fake::{node, window, FakeSys};
use crate::guard::{TapEvent, TapKind, Watch};
use crate::keycodes::{parse_chord, FLAG_CONTROL, FLAG_OPTION, FLAG_SHIFT};
use crate::open::OpenTarget;
use crate::plan;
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
        },
    );
    assert_eq!(
        (r.route.as_str(), r.effect, r.error),
        ("input", Effect::NoChange, None)
    );
    // The canvas is 200 by 200 at 100,100.
    assert_eq!(
        sys.lock().sent,
        plan::click_plan(200, 200, MouseButton::Left, 2)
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
            },
        );
        assert_eq!((r.route.as_str(), r.error), ("input", None));
        let (x, y) = e.rect.center();
        want.extend(plan::click_plan(x, y, button, 1));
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

    for step in [
        Step::Invoke {
            target: "e11".into(),
        },
        Step::Click {
            target: Target::Ref("e11".into()),
            button: MouseButton::Left,
            count: 1,
        },
    ] {
        let r = one(&desk, step);
        assert_eq!(
            (r.effect, r.error, r.route.as_str()),
            (Effect::Refused, Some(ErrorCode::Refused), "none")
        );
        let keys = "then key cmd+w (cmd+shift+w in an app with tabs)";
        assert!(r.detail.ends_with(keys), "{}", r.detail);
    }
    assert!(sys.lock().patterns.is_empty() && sys.lock().sent.is_empty());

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
    let mut want = plan::click_plan(30, 40, MouseButton::Left, 1);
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
    assert!(r.detail.contains("Privacy & Security > Accessibility"));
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
        },
    );
    assert_eq!(r.route, "input");
    assert_eq!(
        sys.lock().sent,
        plan::click_plan(200, 200, MouseButton::Left, 2)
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
        reason.contains("Privacy & Security > Accessibility")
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
    assert!(err.message.contains("Privacy & Security > Accessibility"));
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
