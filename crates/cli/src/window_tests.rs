//! Tests of the monitors, the window steps and the menu step on the pretend
//! desktop, through the calls the commands make and behind an app limit.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use deskhawk_core::place::{Arrange, Display};
use deskhawk_core::{
    Desktop, Effect, ErrorCode, LookTarget, Rect, Step, StepResult, WindowInfo, WindowSel,
    MAX_STEPS,
};
use serde_json::{json, Value};

use crate::audit::Audit;
use crate::fake::{FakeDesktop, EDITOR_ID, NOTES_ID};
use crate::limit::{write_limit, LimitStore, Limited};
use crate::tools::{ChangeView, Session, ToolReply};

/// A call the way the commands make it.
fn call(desktop: &Arc<FakeDesktop>, tool: &str, args: Value) -> ToolReply {
    let mut session = Session::new(desktop.clone(), Audit::off(), Instant::now());
    session
        .call(tool, &args, &ChangeView::All, &|| false)
        .expect("a known tool")
}

fn text(reply: &ToolReply) -> &str {
    reply.content[0]["text"].as_str().expect("a text")
}

fn act(desktop: &FakeDesktop, step: Step) -> StepResult {
    let mut results = desktop.act(&[step], true);
    assert_eq!(results.len(), 1);
    results.remove(0)
}

fn arrange(window: u64, to: Arrange) -> Step {
    Step::Arrange {
        window: WindowSel::Id(window),
        to,
    }
}

fn menu(path: &[&str]) -> Step {
    menu_of(EDITOR_ID, path)
}

fn menu_of(window: u64, path: &[&str]) -> Step {
    Step::Menu {
        window: WindowSel::Id(window),
        path: path.iter().map(|name| name.to_string()).collect(),
    }
}

/// One of every new step. All but `restore` would do something to the window.
fn every_step(window: u64) -> Vec<Step> {
    vec![
        arrange(window, Arrange::Resize { w: 700, h: 500 }),
        arrange(window, Arrange::Move { x: 40, y: 50 }),
        arrange(window, Arrange::Maximize),
        arrange(window, Arrange::Minimize),
        arrange(window, Arrange::Restore),
        menu_of(window, &["File", "Save"]),
    ]
}

fn window(desktop: &FakeDesktop, id: u64) -> WindowInfo {
    let windows = desktop.windows().expect("the windows");
    let found = windows.into_iter().find(|w| w.id == id);
    found.expect("the window")
}

/// The pretend desktop behind a limit of these apps, in a folder under
/// `target`. No other test here may use the same `name`: they run at once.
fn limited(name: &str, apps: &[&str]) -> (Arc<FakeDesktop>, Limited, PathBuf) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("tmp")
        .join(format!(
            "deskhawk-unit-window-{name}-{}",
            std::process::id()
        ));
    let _ = std::fs::remove_dir_all(&dir);
    let apps = apps.iter().map(|app| app.to_string()).collect();
    write_limit(&dir, Some(&apps), SystemTime::now()).expect("a limit");
    let desktop = Arc::new(FakeDesktop::new());
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let limited = Limited::new(desktop.clone(), store, false);
    (desktop, limited, dir)
}

// ------------------------------------------------------------- monitors

#[test]
fn displays_has_one_line_for_each_monitor() {
    let desktop = Arc::new(FakeDesktop::new());
    let reply = call(&desktop, "look", json!({ "target": "displays" }));
    assert!(!reply.is_error);
    assert_eq!(
        text(&reply),
        "display 1 [0,0 1920x1080] scale 1 main\n\
         display 2 [-2560,-200 2560x1440] scale 2\n\
         display 3 [1920,0 1280x1024] scale 1.25"
    );
    assert_eq!(
        reply.structured,
        json!({ "displays": [
            { "number": 1, "rect": [0, 0, 1920, 1080], "scale": 1.0, "main": true },
            { "number": 2, "rect": [-2560, -200, 2560, 1440], "scale": 2.0, "main": false },
            { "number": 3, "rect": [1920, 0, 1280, 1024], "scale": 1.25, "main": false },
        ] })
    );
    // What stands beside it is checked as beside any other target.
    let wrong = json!({ "target": "displays", "max_px": -5 });
    let reply = call(&desktop, "look", wrong);
    assert!(reply.is_error);
    assert_eq!(reply.structured["error"]["field"], "max_px");
}

#[test]
fn a_screen_is_looked_at_by_its_number() {
    let desktop = Arc::new(FakeDesktop::new());
    let look = |target: Value| {
        call(
            &desktop,
            "look",
            json!({ "target": target, "image": false }),
        )
    };
    let reply = look(json!({ "screen": 2 }));
    assert!(!reply.is_error);
    assert!(text(&reply).starts_with("look [-2560,-200 2560x1440] as "));
    // The word alone stays the main screen.
    for main in [json!("screen"), json!({ "screen": 1 })] {
        assert!(text(&look(main)).starts_with("look [0,0 1920x1080] as "));
    }
    for unknown in [0, 9] {
        let reply = look(json!({ "screen": unknown }));
        assert!(reply.is_error);
        assert_eq!(reply.structured["error"]["code"], "not_found");
        let end = format!(
            "error not_found: there is no monitor {unknown}; the numbers there are: 1, 2, 3"
        );
        assert!(text(&reply).ends_with(&end), "{}", text(&reply));
    }
}

#[test]
fn a_monitor_unplugged_after_displays_no_longer_counts() {
    let desktop = Arc::new(FakeDesktop::new());
    assert_eq!(desktop.displays().unwrap().len(), 3);
    let there = Arrange::Move { x: -1500, y: 40 };
    desktop.unplug(2);
    let r = act(&desktop, arrange(EDITOR_ID, there));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
    assert_eq!(
        r.detail,
        "at -1500,40 less than 120x24 points of its title bar would be on a monitor; \
         the nearest allowed position is -680,40"
    );
    assert_eq!(window(&desktop, EDITOR_ID).rect.x, 100);
    // What was number 3 is number 2 now, and there is no third.
    let look = |n: u32| desktop.look(&LookTarget::Display(n), 64);
    assert_eq!(look(2).unwrap().rect.x, 1920);
    assert_eq!(look(3).unwrap_err().code, ErrorCode::NotFound);
}

// --------------------------------------------------------- one window

#[test]
fn a_window_step_tells_where_the_window_was_and_is() {
    let desktop = FakeDesktop::new();
    for (to, detail) in [
        (
            // On the monitor left of the main one, which has another scale.
            Arrange::Move { x: -1500, y: 40 },
            "from normal [100,100 800x600] to normal [-1500,40 800x600]",
        ),
        (
            Arrange::Resize { w: 640, h: 480 },
            "from normal [-1500,40 800x600] to normal [-1500,40 640x480]",
        ),
        (
            Arrange::Maximize,
            "from normal [-1500,40 640x480] to maximized [-2560,-200 2560x1440]",
        ),
        (
            Arrange::Restore,
            "from maximized [-2560,-200 2560x1440] to normal [-1500,40 640x480]",
        ),
    ] {
        let r = act(&desktop, arrange(EDITOR_ID, to));
        assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
        assert_eq!(r.route, "window");
        assert_eq!(r.detail, detail);
        assert_eq!(r.step, to.echo("0x1001"));
    }
    let now = window(&desktop, EDITOR_ID);
    assert_eq!(now.rect, Rect::new(-1500, 40, 640, 480));
    // Asked for what it already is, nothing happens and nothing is claimed.
    for to in [Arrange::Restore, Arrange::Move { x: -1500, y: 40 }] {
        let r = act(&desktop, arrange(EDITOR_ID, to));
        assert_eq!((r.effect, r.changes.len()), (Effect::NoChange, 0), "{r:?}");
    }
}

#[test]
fn a_step_that_would_hide_the_title_bar_names_the_nearest_value_and_that_one_works() {
    // On the left monitor a point is two pixels, on the right one 1.25.
    for (x, y, nearest) in [
        (3200, 100, (3050, 100)),
        (100, 1070, (100, 1056)),
        (100, -30, (100, 0)),
        (-3300, 300, (-3120, 300)),
        (-1500, 1230, (-1500, 1192)),
    ] {
        let desktop = FakeDesktop::new();
        let r = act(&desktop, arrange(EDITOR_ID, Arrange::Move { x, y }));
        assert_eq!(r.effect, Effect::Refused, "{x},{y}: {r:?}");
        let (x, y) = nearest;
        let ends = format!("the nearest allowed position is {x},{y}");
        assert!(r.detail.ends_with(&ends), "{r:?}");
        assert_eq!(window(&desktop, EDITOR_ID).rect.x, 100);
        let r = act(&desktop, arrange(EDITOR_ID, Arrange::Move { x, y }));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    }
}

#[test]
fn a_size_below_the_smallest_is_unverified_with_the_size_it_got() {
    let desktop = FakeDesktop::new();
    let small = Arrange::Resize { w: 200, h: 480 };
    let r = act(&desktop, arrange(EDITOR_ID, small));
    assert_eq!((r.effect, r.error), (Effect::Unverified, None));
    assert_eq!(
        r.detail,
        "asked for 200x480, it is 320x480; the window may have a smallest size of its own; \
         from normal [100,100 800x600] to normal [100,100 320x480]"
    );
}

#[test]
fn minimizing_the_last_window_of_a_program_says_so_in_every_reply() {
    let desktop = Arc::new(FakeDesktop::new());
    let step = json!({ "steps": [{ "minimize": "0x1001" }] });
    let reply = call(&desktop, "act", step);
    let note = "; this was the last window of fakeedit (process 4001) on screen; \
                if this command was started from it, its output is hidden too, \
                and restore 0x1001 shows it again";
    let detail = format!("from normal [100,100 800x600] to minimized{note}");
    assert!(text(&reply).contains(&detail), "{}", text(&reply));
    assert_eq!(reply.structured["steps"][0]["detail"], json!(detail));
    assert!(window(&desktop, EDITOR_ID).minimized);
    // With another window of the same program on screen it is not said.
    let desktop = FakeDesktop::new();
    act(&desktop, menu(&["File", "Save As..."]));
    let r = act(&desktop, arrange(EDITOR_ID, Arrange::Minimize));
    assert_eq!(r.detail, "from normal [100,100 800x600] to minimized");
}

// --------------------------------------------------------------- menus

#[test]
fn a_menu_path_is_opened_and_its_last_item_pressed() {
    let desktop = FakeDesktop::new();
    for (path, detail) in [
        (&["File", "Save"][..], "the title of the window changed"),
        (
            &["view", "status"],
            "pressed \"Status Bar\"; the item is no longer checked",
        ),
        (&["View", "Status Bar"], "the item is checked now"),
        (
            &["File", "Save As..."],
            "a window of the same program opened",
        ),
    ] {
        let r = act(&desktop, menu(path));
        assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
        assert_eq!((r.route.as_str(), r.detail.as_str()), ("pattern", detail));
        assert_eq!(desktop.open_menus(), 0);
    }
    // An item that does nothing: that the step brought the window to the
    // front first, from behind the dialog, is listed but is no effect of it.
    for changes in [1, 0] {
        let r = act(&desktop, menu(&["File", "Open Recent", "letter.txt"]));
        assert_eq!(r.effect, Effect::NoChange, "{r:?}");
        assert_eq!(r.changes.len(), changes, "{r:?}");
    }
}

#[test]
fn a_menu_of_a_minimized_window_is_used_once_the_window_is_back() {
    let desktop = FakeDesktop::new();
    act(&desktop, arrange(EDITOR_ID, Arrange::Minimize));
    assert!(window(&desktop, EDITOR_ID).minimized);
    let r = act(&desktop, menu(&["File", "Save"]));
    assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
    let now = window(&desktop, EDITOR_ID);
    assert!(!now.minimized && now.focused, "{now:?}");
    // That it came back is no effect of an item that does nothing.
    act(&desktop, arrange(EDITOR_ID, Arrange::Minimize));
    let r = act(&desktop, menu(&["File", "Open Recent", "letter.txt"]));
    assert_eq!(r.effect, Effect::NoChange, "{r:?}");
}

#[test]
fn a_menu_step_that_cannot_go_on_presses_nothing_and_says_why() {
    let desktop = Arc::new(FakeDesktop::new());
    for (path, code, reason) in [
        (
            json!(["File", "Open Recent", "b.txt"]),
            "not_found",
            "\"Open Recent\" shows no \"b.txt\"; it shows \"letter.txt\"; \
             what was opened is closed again",
        ),
        (
            json!(["Fiel"]),
            "not_found",
            "the menu bar shows no \"Fiel\"; it shows \"File\", \"Edit\", \"View\"",
        ),
        (
            json!(["File", "Print..."]),
            "refused",
            "e27 \"Print...\" is disabled; what was opened is closed again",
        ),
        (
            json!(["Edit", "Copy"]),
            "refused",
            "\"Copy\" fits 2 items in \"Edit\": e30 \"Copy\", e31 \"Copy\"; \
             what was opened is closed again",
        ),
        (
            json!(["File", "Exit"]),
            "refused",
            "e28 can close the whole window or end the program, going by its name; \
             to do that on purpose: focus 0x1001, then key alt+f4; \
             what was opened is closed again",
        ),
    ] {
        let step = json!({ "steps": [{ "menu": "0x1001", "path": path }] });
        let reply = call(&desktop, "act", step);
        assert!(reply.is_error);
        let step = &reply.structured["steps"][0];
        assert_eq!(step["error"], code, "{step}");
        assert_eq!(step["detail"], reason, "{step}");
        // The reason says it all; a hint to list the windows would mislead.
        assert!(!text(&reply).contains("hint:"), "{}", text(&reply));
        assert_eq!(desktop.open_menus(), 0);
    }
    assert_eq!(desktop.windows().unwrap().len(), 2);
    assert_eq!(window(&desktop, EDITOR_ID).title, "Fake Editor");
    let r = act(&desktop, menu_of(NOTES_ID, &["File"]));
    assert_eq!(r.detail, "the window shows no menu bar");
}

// ----------------------------------------------- when no step may run

/// Nothing may have moved, opened or changed.
fn untouched(desktop: &FakeDesktop) {
    let rects = |id| {
        let w = window(desktop, id);
        (w.rect, w.minimized, w.title)
    };
    let fresh = FakeDesktop::new();
    for id in [EDITOR_ID, NOTES_ID] {
        let was = window(&fresh, id);
        assert_eq!(rects(id), (was.rect, was.minimized, was.title));
    }
    assert_eq!(desktop.open_menus(), 0);
    assert_eq!(desktop.changes_since(0).1, 0);
}

#[test]
fn no_window_or_menu_step_runs_while_the_person_uses_the_pc() {
    let desktop = FakeDesktop::new();
    desktop.busy_for(Duration::from_secs(60));
    for step in every_step(EDITOR_ID) {
        let r = act(&desktop, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Paused)),
            "{r:?}"
        );
    }
    untouched(&desktop);
    desktop.busy_for(Duration::ZERO);
    let r = act(&desktop, every_step(EDITOR_ID).remove(0));
    assert_eq!(r.effect, Effect::Confirmed);
}

#[test]
fn no_window_or_menu_step_runs_after_a_stop() {
    let desktop = FakeDesktop::new();
    desktop.stop("the person said so");
    for step in every_step(EDITOR_ID) {
        let r = act(&desktop, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Stopped)),
            "{r:?}"
        );
    }
    untouched(&desktop);
}

#[test]
fn no_window_or_menu_step_leaves_the_app_limit() {
    let (desktop, lim, dir) = limited("steps", &["fakeedit"]);
    let by_title = |step: Step| match step {
        Step::Arrange { to, .. } => Step::Arrange {
            window: WindowSel::Title("Notes".into()),
            to,
        },
        Step::Menu { path, .. } => Step::Menu {
            window: WindowSel::Title("Notes".into()),
            path,
        },
        other => other,
    };
    let steps = every_step(NOTES_ID).into_iter();
    for step in steps.flat_map(|s| [s.clone(), by_title(s)]) {
        let r = lim.act(&[step], true).remove(0);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::OutOfScope)),
            "{r:?}"
        );
        assert!(!r.detail.contains("Fake Notes") && !r.detail.contains("fakenotes"));
    }
    untouched(&desktop);
    // Inside the limit they run.
    for step in every_step(EDITOR_ID).into_iter().take(2) {
        let r = lim.act(&[step], true).remove(0);
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    }
    let r = lim.act(&[menu(&["File", "Save"])], true).remove(0);
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The front one of the two windows whose title has this part is outside.
#[test]
fn a_title_means_a_window_inside_the_app_limit() {
    let (desktop, lim, dir) = limited("title", &["fakenotes"]);
    for step in every_step(NOTES_ID) {
        let window = WindowSel::Title("Fake".into());
        let (step, error) = match step {
            Step::Arrange { to, .. } => (Step::Arrange { window, to }, None),
            // This window has no menu bar.
            Step::Menu { path, .. } => (Step::Menu { window, path }, Some(ErrorCode::NotFound)),
            other => panic!("{other:?}"),
        };
        let r = lim.act(&[step], true).remove(0);
        assert!(r.step.contains("0x1002"), "{r:?}");
        assert_eq!(r.error, error, "{r:?}");
    }
    let editor = window(&FakeDesktop::new(), EDITOR_ID);
    assert_eq!(window(&desktop, EDITOR_ID).rect, editor.rect);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_app_limit_is_asked_again_right_before_a_window_or_menu_step_acts() {
    let (desktop, _, dir) = limited("asked-again", &["fakeedit"]);
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let lim = Limited::new(desktop.clone(), store.clone(), false);
    for step in every_step(EDITOR_ID) {
        // A window that is neither minimized nor maximized is as it was.
        if matches!(
            step,
            Step::Arrange {
                to: Arrange::Restore,
                ..
            }
        ) {
            continue;
        }
        store.save(Some(&["fakeedit".to_string()].into())).unwrap();
        // The limit changes while the step waits for the person.
        let other = store.clone();
        desktop.midway(move |_| {
            other.save(Some(&["fakenotes".to_string()].into())).unwrap();
        });
        let r = lim.act(&[step], true).remove(0);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::OutOfScope)),
            "{r:?}"
        );
    }
    untouched(&desktop);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_refs_that_a_menu_step_names_are_inside_the_app_limit() {
    let (_, lim, dir) = limited("refs", &["fakeedit"]);
    let invoke = Step::Invoke {
        target: "e31".into(),
    };
    let r = lim.act(std::slice::from_ref(&invoke), true).remove(0);
    assert_eq!(r.error, Some(ErrorCode::OutOfScope), "{r:?}");
    let r = lim.act(&[menu(&["Edit", "Copy"])], true).remove(0);
    assert!(r.detail.contains("e31 \"Copy\""), "{r:?}");
    // Now the step gets to the engine, whatever that makes of it.
    let r = lim.act(&[invoke], true).remove(0);
    assert_ne!(r.error, Some(ErrorCode::OutOfScope), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn under_an_app_limit_no_monitor_is_shown_but_all_are_listed() {
    let (desktop, lim, dir) = limited("look", &["fakeedit"]);
    // The number that is not there gets the same answer as the others.
    for n in [1, 2, 3, 9] {
        let error = lim.look(&LookTarget::Display(n), 64).unwrap_err();
        assert_eq!(error.code, ErrorCode::OutOfScope, "{n}: {error:?}");
        assert_eq!(
            error.message,
            lim.look(&LookTarget::Screen, 64).unwrap_err().message
        );
        let error = lim.look_marked(&LookTarget::Display(n), 64).unwrap_err();
        assert_eq!(error.code, ErrorCode::OutOfScope, "{n}: {error:?}");
    }
    let listed: Vec<Display> = lim.displays().unwrap();
    assert_eq!(listed, desktop.displays().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

// -------------------------------------------------------- one call

#[test]
fn a_call_still_has_at_most_32_steps() {
    let steps = vec![arrange(EDITOR_ID, Arrange::Move { x: 40, y: 50 }); MAX_STEPS + 1];
    let (desktop, lim, dir) = limited("many", &["fakeedit"]);
    let every = [desktop.act(&steps, false), lim.act(&steps, false)];
    for r in every.iter().flatten() {
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Invalid)),
            "{r:?}"
        );
    }
    untouched(&desktop);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_step_that_would_end_after_the_45_seconds_of_its_call_is_not_started() {
    let (desktop, lim, dir) = limited("late", &["fakeedit"]);
    let began = |ago: u64| {
        let then = Instant::now().checked_sub(Duration::from_secs(ago));
        then.expect("a clock that began before that")
    };
    for step in every_step(EDITOR_ID) {
        let r = lim.act_since(began(26), &[step], true).remove(0);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Refused)),
            "{r:?}"
        );
        assert!(r.detail.starts_with("this call has run for 26."), "{r:?}");
    }
    untouched(&desktop);
    // No wait after one lasts longer than the call may, and nobody waits to
    // find that out: neither where the limit hands the steps on one by one,
    // nor where the engine gets them all.
    let called = Instant::now();
    let call = [every_step(EDITOR_ID).remove(1), Step::Wait { ms: 45_000 }];
    for out in [
        lim.act_raw(&call, true),
        FakeDesktop::new().act(&call, true),
    ] {
        assert_eq!(out[0].effect, Effect::Confirmed, "{:?}", out[0]);
        assert_eq!(out[1].error, Some(ErrorCode::Refused), "{:?}", out[1]);
    }
    assert!(called.elapsed() < Duration::from_secs(40));
    // After a stop that is what it says, and earlier in the call it runs.
    let first = &every_step(EDITOR_ID)[..1];
    let r = lim.act_since(began(19), first, true).remove(0);
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    desktop.stop("the person said so");
    let r = lim.act_since(began(26), first, true).remove(0);
    assert_eq!(r.error, Some(ErrorCode::Stopped), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
