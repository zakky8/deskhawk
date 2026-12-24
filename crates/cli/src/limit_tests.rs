//! Tests of the app limit: the record, the decision, the question, and the
//! enforcement on the fake desktop.

use super::*;
use crate::fake::{FakeDesktop, EDITOR_ID, NOTES_ID};
use deskhawk_core::background::Choice;
use deskhawk_core::place::Arrange;
use deskhawk_core::{
    ChangeKind, Effect, ErrorCode, MouseButton, Rect, RunState, Scope, Target, TextPage, MAX_STEPS,
};
use serde_json::json;
use std::fs;
use std::time::{Duration, Instant};

/// A folder of this test's own under `target`; it never names the
/// person's own folders.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("tmp")
        .join(format!("deskhawk-unit-limit-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn set(apps: &[&str]) -> BTreeSet<String> {
    apps.iter().map(|s| s.to_string()).collect()
}

/// The fake desktop behind a limit of `apps` (none: no limit), kept in a
/// folder of its own.
fn limited(name: &str, apps: Option<&[&str]>) -> (Arc<FakeDesktop>, Arc<Limited>, PathBuf) {
    let dir = scratch(name);
    if let Some(apps) = apps {
        write_limit(&dir, Some(&set(apps)), SystemTime::now()).unwrap();
    }
    let desktop = Arc::new(FakeDesktop::new());
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let limited = Arc::new(Limited::new(desktop.clone(), store, false));
    (desktop, limited, dir)
}

fn see_all() -> SeeOptions {
    SeeOptions {
        scope: Scope::All,
        max: 100,
        offscreen: true,
    }
}

fn out_of_scope<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(e) if e.code == ErrorCode::OutOfScope => e.message,
        other => panic!("expected out_of_scope, got {other:?}"),
    }
}

fn invoke(r: &str) -> Step {
    Step::Invoke { target: r.into() }
}

fn click_at(x: i32, y: i32) -> Step {
    Step::Click {
        target: Target::Point { x, y },
        button: MouseButton::Left,
        count: 1,
        with: String::new(),
    }
}

fn at(x: i32, y: i32) -> Target {
    Target::Point { x, y }
}

fn on(r: &str) -> Target {
    Target::Ref(r.into())
}

fn drag(from: Target, via: &[(i32, i32)], to: Target) -> Step {
    Step::Drag {
        from,
        to,
        via: via.to_vec(),
        button: MouseButton::Left,
    }
}

fn hold(ms: u64) -> Step {
    Step::Hold {
        chord: "space".into(),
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

fn scroll_at(x: i32, y: i32) -> Step {
    Step::Scroll {
        target: Target::Point { x, y },
        dx: 0,
        dy: 3,
    }
}

/// A program that does not say which windows it has is in no list. By the
/// list a click on it would go to the window behind it.
#[test]
fn a_point_on_a_window_in_no_list_is_outside_the_limit() {
    let (desktop, lim, dir) = limited("covered", Some(&["fakeedit"]));
    desktop.lay_over(Rect::new(110, 140, 50, 50));
    for step in [
        click_at(120, 150),
        scroll_at(120, 150),
        Step::Hover {
            target: at(120, 150),
        },
        drag(at(120, 150), &[], at(200, 150)),
        drag(at(200, 150), &[(120, 150)], at(300, 150)),
        drag(at(200, 150), &[], at(120, 150)),
    ] {
        refused_out_of_scope(&one(&lim, step));
    }
    assert_eq!(lim.window_at_point(120, 150).unwrap(), None);
    // Beside it the window is there as ever, and only it is named.
    for step in [
        click_at(200, 150),
        scroll_at(200, 150),
        Step::Hover {
            target: at(200, 150),
        },
        drag(at(200, 150), &[], at(300, 150)),
    ] {
        assert_ne!(one(&lim, step).effect, Effect::Refused);
    }
    assert_eq!(lim.window_at_point(200, 150).unwrap(), Some(EDITOR_ID));
    assert_eq!(desktop.window_at_point(960, 560).unwrap(), Some(NOTES_ID));
    assert_eq!(lim.window_at_point(960, 560).unwrap(), None);
    // Without a limit nothing is kept back.
    let (desktop, lim, no_dir) = limited("not-covered", None);
    assert_eq!(lim.window_at_point(960, 560).unwrap(), Some(NOTES_ID));
    desktop.lay_over(Rect::new(110, 140, 50, 50));
    assert_ne!(one(&lim, click_at(120, 150)).effect, Effect::Refused);
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&no_dir);
}

fn focus_notes(desktop: &FakeDesktop) {
    let r = desktop.act(
        &[Step::Focus {
            window: WindowSel::Id(NOTES_ID),
        }],
        true,
    );
    assert_eq!(r[0].effect, Effect::Confirmed);
}

/// Does this when a `wait` or `wait_for` step begins, before it waits.
struct AsAWaitBegins<F>(F);

impl<F: Fn() + Send + Sync> StepWatcher for AsAWaitBegins<F> {
    fn begins(&self, notice: &StepNotice) {
        if matches!(notice.step, Step::Wait { .. } | Step::WaitFor { .. }) {
            (self.0)();
        }
    }
    fn ends(&self, _: &StepResult) {}
}

/// The one result of a one-step `act`.
fn one(limited: &Limited, step: Step) -> StepResult {
    let mut results = limited.act(&[step], true);
    assert_eq!(results.len(), 1);
    results.remove(0)
}

fn refused_out_of_scope(r: &StepResult) {
    assert_eq!(r.effect, Effect::Refused, "{r:?}");
    assert_eq!(r.error, Some(ErrorCode::OutOfScope), "{r:?}");
    assert!(
        r.detail
            .contains("only the person at the PC can widen the limit"),
        "{r:?}"
    );
}

/// Nothing in this text names the notes window or what it holds.
fn no_notes(text: &str) {
    for hidden in [
        "Fake Notes",
        "fakenotes",
        "Body",
        "hello world",
        "\"Save\"",
        "950,120",
        "960,",
        "640x480",
    ] {
        assert!(!text.contains(hidden), "{hidden} in: {text}");
    }
}

// ---------------------------------------------------------------- names

#[test]
fn app_names_are_lower_case_bare_names() {
    assert_eq!(app_name(" Notepad ").as_deref(), Ok("notepad"));
    assert_eq!(app_name("CalculatorApp").as_deref(), Ok("calculatorapp"));
    assert_eq!(app_name("my app-2.1").as_deref(), Ok("my app-2.1"));
    for bad in [
        "",
        "  ",
        "C:\\Windows\\notepad",
        "a/b",
        "x\ny",
        "*",
        &"x".repeat(65),
    ] {
        assert!(app_name(bad).is_err(), "{bad:?}");
    }
    // The programs that show the person's questions are never in a limit.
    for question in [
        "deskhawk",
        "DeskHawk",
        "deskhawk-pilot",
        "zenity",
        "kdialog",
        "osascript",
    ] {
        let why = app_name(question).unwrap_err();
        assert!(why.contains("cannot be in a limit"), "{question}: {why}");
    }
}

/// On Linux an app has the name it gives itself.
#[test]
fn an_app_with_capitals_in_its_name_can_be_in_a_limit() {
    let name = app_name("My Notes").unwrap();
    let (desktop, lim, dir) = limited("capitals", Some(&[name.as_str()]));
    desktop.reuse(0x5000, "My Notes");
    let inside = lim.windows().unwrap();
    let inside: Vec<&str> = inside.iter().map(|w| w.app.as_str()).collect();
    // It keeps the name it gives itself.
    assert_eq!(inside, ["My Notes"]);
    lim.see(&WindowSel::Id(0x5000), &see_all()).unwrap();
    refused_out_of_scope(&one(&lim, invoke("e999")));
    let allowed = lim.store.allowed();
    assert!(allowed.allows(" MY NOTES "));
    for other in ["", "  ", "My Notes 2", "Notes", "mynotes"] {
        assert!(!allowed.allows(other), "{other:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- record

#[test]
fn a_limit_is_written_read_back_and_removed() {
    let dir = scratch("record");
    assert_eq!(read_limit(&dir), Allowed::Every);
    write_limit(
        &dir,
        Some(&set(&["notepad", "calculatorapp"])),
        SystemTime::now(),
    )
    .unwrap();
    assert_eq!(
        read_limit(&dir),
        Allowed::Apps(set(&["calculatorapp", "notepad"]))
    );
    write_limit(&dir, None, SystemTime::now()).unwrap();
    assert_eq!(read_limit(&dir), Allowed::Every);
    // Removing what is not there is no error.
    write_limit(&dir, None, SystemTime::now()).unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_limit_survives_a_restart_of_the_host() {
    let dir = scratch("restart");
    let first = LimitStore::new(Some(dir.clone()), None);
    assert_eq!(first.allowed(), Allowed::Every);
    first.save(Some(&set(&["fakeedit"]))).unwrap();
    drop(first);
    let second = LimitStore::new(Some(dir.clone()), None);
    assert_eq!(second.allowed(), Allowed::Apps(set(&["fakeedit"])));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_limit_file_that_cannot_be_understood_allows_nothing() {
    let dir = scratch("corrupt");
    fs::create_dir_all(&dir).unwrap();
    for text in [
        "",
        "not json",
        "[1,2]",
        "{\"apps\":5}",
        "{\"apps\":[\"notepad\",5]}",
        "{\"apps\":[\"deskhawk\"]}",
        "{\"apps\":[\"a/b\"]}",
        "{}",
    ] {
        fs::write(dir.join(LIMIT_FILE), text).unwrap();
        let allowed = read_limit(&dir);
        assert!(matches!(allowed, Allowed::Unreadable(_)), "{text:?}");
        assert!(allowed.is_limited());
        assert!(!allowed.allows("notepad"));
        assert!(!allowed.allows(""));
        assert!(
            allowed.line().contains("cannot be read"),
            "{}",
            allowed.line()
        );
        assert!(allowed.refusal().contains("cannot be read"));
        assert!(allowed
            .refusal()
            .contains("only the person at the PC can widen the limit"));
    }
    // A folder where the file should be cannot be read either.
    fs::remove_file(dir.join(LIMIT_FILE)).unwrap();
    fs::create_dir_all(dir.join(LIMIT_FILE).join("inside")).unwrap();
    assert!(matches!(read_limit(&dir), Allowed::Unreadable(_)));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_default_folder_limits_a_host_with_a_folder_of_its_own() {
    let (own, default) = (scratch("own"), scratch("default"));
    write_limit(
        &default,
        Some(&set(&["notepad", "fakeedit"])),
        SystemTime::now(),
    )
    .unwrap();
    let store = LimitStore::new(Some(own.clone()), Some(default.clone()));
    assert_eq!(
        store.allowed(),
        Allowed::Apps(set(&["fakeedit", "notepad"]))
    );
    // Both records hold: only what both allow is allowed.
    write_limit(
        &own,
        Some(&set(&["fakeedit", "fakenotes"])),
        SystemTime::now(),
    )
    .unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    // A record that cannot be read in either folder allows nothing.
    fs::write(default.join(LIMIT_FILE), "broken").unwrap();
    assert!(matches!(store.reload(), Allowed::Unreadable(_)));
    // A change is written to both, and a removal removes both.
    store.save(Some(&set(&["fakeedit"]))).unwrap();
    assert_eq!(read_limit(&own), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(read_limit(&default), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(store.save(None), Ok(Allowed::Every));
    assert_eq!(read_limit(&own), Allowed::Every);
    assert_eq!(read_limit(&default), Allowed::Every);
    let _ = fs::remove_dir_all(&own);
    let _ = fs::remove_dir_all(&default);
}

/// The apps of a limit on record.
fn on_record(dir: &Path, apps: &[&str]) {
    write_limit(dir, Some(&set(apps)), SystemTime::now()).unwrap();
}

#[test]
fn the_narrowest_of_three_limits_holds() {
    let [own, default, old] = ["own", "default", "old"].map(|n| scratch(&format!("three-{n}")));
    let of = |apps: &[&str]| Allowed::Apps(set(apps));
    on_record(&own, &["a", "b", "c"]);
    on_record(&default, &["b", "c", "d"]);
    on_record(&old, &["c", "d", "a"]);
    let new =
        || LimitStore::new(Some(own.clone()), Some(default.clone())).with_old(Some(old.clone()));
    assert_eq!(new().allowed(), of(&["c"]));
    // The old one alone is a limit, and the other two get it.
    fs::remove_file(own.join(LIMIT_FILE)).unwrap();
    fs::remove_file(default.join(LIMIT_FILE)).unwrap();
    let store = new();
    assert_eq!(store.allowed(), of(&["a", "c", "d"]));
    store.reload();
    assert_eq!(read_limit(&own), of(&["a", "c", "d"]));
    assert_eq!(read_limit(&default), of(&["a", "c", "d"]));
    // It narrows a running host, and is not written back when it is wider.
    on_record(&old, &["a"]);
    assert_eq!(store.reload(), of(&["a"]));
    on_record(&old, &["a", "b"]);
    assert_eq!(store.reload(), of(&["a"]));
    assert_eq!(read_limit(&old), of(&["a", "b"]));
    // One that cannot be read allows nothing.
    fs::write(old.join(LIMIT_FILE), "broken").unwrap();
    assert!(matches!(store.reload(), Allowed::Unreadable(_)));
    for dir in [own, default, old] {
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn a_wider_limit_reaches_the_old_folder() {
    let [own, default, old] = ["own", "default", "old"].map(|n| scratch(&format!("widen-{n}")));
    let of = |apps: &[&str]| Allowed::Apps(set(apps));
    on_record(&old, &["fakeedit"]);
    let store =
        LimitStore::new(Some(own.clone()), Some(default.clone())).with_old(Some(old.clone()));
    let desktop = FakeDesktop::new();
    let change = |change: Value| {
        store.pace.forget();
        answer(&store, &desktop, &change, &|_, _| Ok(true), None)
    };
    let wider = json!({ "apps": ["fakeedit", "fakenotes"] });
    let reply = change(wider.clone());
    assert_eq!(reply["isError"], false, "{reply}");
    for dir in [&own, &default, &old] {
        assert_eq!(read_limit(dir), of(&["fakeedit", "fakenotes"]));
    }
    // In its place, with no other file beside it.
    assert_eq!(fs::read_dir(&old).unwrap().count(), 1);
    // A narrower one needs no change there, and one that cannot be read is
    // set again.
    assert_eq!(change(json!({ "apps": ["fakeedit"] }))["isError"], false);
    assert_eq!(read_limit(&old), of(&["fakeedit", "fakenotes"]));
    fs::write(old.join(LIMIT_FILE), "broken").unwrap();
    assert_eq!(change(wider)["isError"], false);
    assert_eq!(read_limit(&old), of(&["fakeedit", "fakenotes"]));
    let reply = change(json!({ "off": true }));
    assert!(text(&reply).starts_with("no limit"), "{reply}");
    assert_eq!(store.reload(), Allowed::Every);
    for dir in [own, default, old] {
        assert_eq!(read_limit(&dir), Allowed::Every);
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn an_old_limit_that_cannot_be_changed_still_holds_and_the_reply_says_so() {
    let [own, default, old] = ["own", "default", "old"].map(|n| scratch(&format!("stuck-{n}")));
    let desktop = FakeDesktop::new();
    // A folder in place of the file can be neither read nor removed.
    fs::create_dir_all(old.join(LIMIT_FILE).join("inside")).unwrap();
    let store =
        LimitStore::new(Some(own.clone()), Some(default.clone())).with_old(Some(old.clone()));
    for change in [json!({ "off": true }), json!({ "apps": ["fakeedit"] })] {
        store.pace.forget();
        let reply = answer(&store, &desktop, &change, &|_, _| Ok(true), None);
        assert_eq!(reply["isError"], true, "{reply}");
        assert!(text(&reply).contains("was not widened"), "{reply}");
        assert!(text(&reply).contains(&old.display().to_string()), "{reply}");
        assert!(matches!(store.reload(), Allowed::Unreadable(_)));
        // The records that every engine host sees are as they were.
        assert_eq!(read_limit(&own), Allowed::Every);
        assert_eq!(read_limit(&default), Allowed::Every);
    }
    fs::remove_dir_all(&old).unwrap();
    // One that can be read and not written.
    if cfg!(windows) {
        on_record(&old, &["fakeedit"]);
        let file = old.join(LIMIT_FILE);
        let locked = |yes: bool| {
            let mut may = fs::metadata(&file).unwrap().permissions();
            may.set_readonly(yes);
            fs::set_permissions(&file, may).unwrap();
        };
        locked(true);
        let store =
            LimitStore::new(Some(own.clone()), Some(default.clone())).with_old(Some(old.clone()));
        let wider = json!({ "apps": ["fakeedit", "fakenotes"] });
        let reply = answer(&store, &desktop, &wider, &|_, _| Ok(true), None);
        assert_eq!(reply["isError"], true, "{reply}");
        assert!(text(&reply).ends_with("\nlimit: \"fakeedit\""), "{reply}");
        assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
        locked(false);
    }
    for dir in [own, default, old] {
        let _ = fs::remove_dir_all(dir);
    }
}

/// The `limit` lines of an audit log folder, in order.
fn limit_lines(audit_dir: &Path) -> Vec<Value> {
    let Ok(days) = fs::read_dir(audit_dir) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for day in days {
        let text = fs::read_to_string(day.unwrap().path()).unwrap();
        lines.extend(
            text.lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap())
                .filter(|l| l["limit"].is_string()),
        );
    }
    lines
}

/// A store on a folder of its own, holding `apps`, that logs to a folder of
/// its own.
fn held_store(name: &str, apps: &[&str]) -> (LimitStore, PathBuf, PathBuf) {
    let dir = scratch(name);
    let audit_dir = scratch(&format!("{name}-audit"));
    let store = LimitStore::new(Some(dir.clone()), None);
    store.log_to(Arc::new(Mutex::new(Audit::at(&audit_dir))));
    store.save(Some(&set(apps))).unwrap();
    (store, dir, audit_dir)
}

#[test]
fn a_deleted_limit_file_does_not_widen_a_running_host() {
    let (store, dir, audit_dir) = held_store("held-deleted", &["fakeedit"]);
    fs::remove_file(dir.join(LIMIT_FILE)).unwrap();
    for _ in 0..3 {
        assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    }
    // The file is written back, so a later host starts with it.
    assert_eq!(read_limit(&dir), Allowed::Apps(set(&["fakeedit"])));
    let lines = limit_lines(&audit_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["limit"], "restored");
    assert_eq!(lines[0]["held"], json!(["fakeedit"]));
    assert_eq!(lines[0]["found"], Value::Null);
    // Deleted again: a new change, one more line.
    fs::remove_file(dir.join(LIMIT_FILE)).unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(limit_lines(&audit_dir).len(), 2);
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&audit_dir);
}

#[test]
fn a_widened_limit_file_does_not_widen_a_running_host() {
    let (store, dir, audit_dir) = held_store("held-widened", &["fakeedit"]);
    write_limit(
        &dir,
        Some(&set(&["fakeedit", "fakenotes"])),
        SystemTime::now(),
    )
    .unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(read_limit(&dir), Allowed::Apps(set(&["fakeedit"])));
    let lines = limit_lines(&audit_dir);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["found"], json!(["fakeedit", "fakenotes"]));
    // A file that names other apps narrows to what both allow.
    write_limit(
        &dir,
        Some(&set(&["fakeedit", "notepad"])),
        SystemTime::now(),
    )
    .unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    write_limit(&dir, Some(&set(&["notepad"])), SystemTime::now()).unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&[])));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&audit_dir);
}

#[test]
fn a_narrowed_limit_file_narrows_and_holds() {
    let (store, dir, audit_dir) = held_store("held-narrowed", &["fakeedit", "fakenotes"]);
    write_limit(&dir, Some(&set(&["fakeedit"])), SystemTime::now()).unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    // Narrowing is logged nowhere as a restore.
    assert!(limit_lines(&audit_dir).is_empty());
    // Widened back: the narrower one holds.
    write_limit(
        &dir,
        Some(&set(&["fakeedit", "fakenotes"])),
        SystemTime::now(),
    )
    .unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(read_limit(&dir), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(limit_lines(&audit_dir).len(), 1);
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&audit_dir);
}

#[test]
fn an_unreadable_limit_file_allows_nothing_until_it_is_restored() {
    let (store, dir, audit_dir) = held_store("held-unreadable", &["fakeedit"]);
    fs::write(dir.join(LIMIT_FILE), "broken").unwrap();
    assert!(matches!(store.reload(), Allowed::Unreadable(_)));
    // An unreadable file is left as it is.
    assert_eq!(fs::read_to_string(dir.join(LIMIT_FILE)).unwrap(), "broken");
    // Restored to exactly the limit held: it works again.
    write_limit(&dir, Some(&set(&["fakeedit"])), SystemTime::now()).unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    assert!(limit_lines(&audit_dir).is_empty());
    // Broken, then wider: the limit held, not the wider file.
    fs::write(dir.join(LIMIT_FILE), "broken").unwrap();
    assert!(matches!(store.reload(), Allowed::Unreadable(_)));
    write_limit(
        &dir,
        Some(&set(&["fakeedit", "fakenotes"])),
        SystemTime::now(),
    )
    .unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(read_limit(&dir), Allowed::Apps(set(&["fakeedit"])));
    assert_eq!(limit_lines(&audit_dir).len(), 1);
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&audit_dir);
}

#[test]
fn a_host_started_on_an_unreadable_file_widens_only_through_the_box() {
    let dir = scratch("held-unreadable-start");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(LIMIT_FILE), "broken").unwrap();
    let store = LimitStore::new(Some(dir.clone()), None);
    assert!(matches!(store.allowed(), Allowed::Unreadable(_)));
    write_limit(&dir, Some(&set(&["fakeedit"])), SystemTime::now()).unwrap();
    assert!(matches!(store.reload(), Allowed::Unreadable(_)));
    fs::remove_file(dir.join(LIMIT_FILE)).unwrap();
    assert!(matches!(store.reload(), Allowed::Unreadable(_)));
    // The person's Yes, through `save`.
    store.save(Some(&set(&["fakeedit"]))).unwrap();
    assert_eq!(store.reload(), Allowed::Apps(set(&["fakeedit"])));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_approved_wider_limit_is_held() {
    let (store, dir, audit_dir) = held_store("held-approved", &["fakeedit"]);
    store.save(Some(&set(&["fakeedit", "fakenotes"]))).unwrap();
    assert_eq!(
        store.reload(),
        Allowed::Apps(set(&["fakeedit", "fakenotes"]))
    );
    store.save(None).unwrap();
    assert_eq!(store.reload(), Allowed::Every);
    assert!(limit_lines(&audit_dir).is_empty());
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&audit_dir);
}

#[test]
fn a_host_started_after_the_file_was_deleted_has_no_limit() {
    let (store, dir, audit_dir) = held_store("held-restart", &["fakeedit"]);
    drop(store);
    fs::remove_file(dir.join(LIMIT_FILE)).unwrap();
    // The engine cannot tell a deleted file from no limit.
    let store = LimitStore::new(Some(dir.clone()), None);
    assert_eq!(store.allowed(), Allowed::Every);
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&audit_dir);
}

#[test]
fn with_no_state_folder_a_limit_cannot_be_kept() {
    let store = LimitStore::new(None, None);
    assert_eq!(store.allowed(), Allowed::Every);
    let why = store.save(Some(&set(&["fakeedit"]))).unwrap_err();
    assert!(why.contains("DESKHAWK_STATE_DIR"), "{why}");
    assert_eq!(store.allowed(), Allowed::Every);
}

// ---------------------------------------------------------------- decision

#[test]
fn narrowing_needs_nobody_and_widening_needs_the_person() {
    let apps = |list: &[&str]| Wanted::Apps(set(list));
    let now = |list: &[&str]| Allowed::Apps(set(list));
    let broken = Allowed::Unreadable("x".into());
    let wider = |added: &[&str]| Verdict::Wider {
        added: added.iter().map(|s| s.to_string()).collect(),
    };
    for (current, wanted, verdict) in [
        (Allowed::Every, apps(&["a"]), Verdict::Narrower),
        (Allowed::Every, apps(&["a", "b"]), Verdict::Narrower),
        (Allowed::Every, Wanted::Off, Verdict::Same),
        (now(&["a", "b"]), apps(&["a"]), Verdict::Narrower),
        (now(&["a", "b"]), apps(&["a", "b"]), Verdict::Narrower),
        (now(&["a"]), apps(&["a", "b"]), wider(&["b"])),
        (now(&["a"]), apps(&["b"]), wider(&["b"])),
        (now(&["a"]), apps(&["c", "b", "a"]), wider(&["b", "c"])),
        (now(&["a"]), Wanted::Off, wider(&[])),
        (now(&[]), apps(&["a"]), wider(&["a"])),
        (broken.clone(), apps(&["a"]), wider(&["a"])),
        (broken, Wanted::Off, wider(&[])),
    ] {
        assert_eq!(decide(&current, &wanted), verdict, "{current:?} {wanted:?}");
    }
}

#[test]
fn the_question_lists_what_would_be_allowed() {
    const ASKS: &str =
        "An agent or a command asks to let AI agents see and use more apps through DeskHawk.\n\n";
    const CHOOSE: &str = "\n\nChoose Yes only if you are the person at this PC and you want that.";
    let q = |now: &[&str], wanted: &[&str]| {
        let text = widen_question(&Allowed::Apps(set(now)), &Wanted::Apps(set(wanted)));
        let text = text.strip_prefix(ASKS).expect("who asks");
        let text = text.strip_suffix(CHOOSE).expect("what to do");
        // Lists carry a mark after each closing quote; see below.
        text.replace('\u{200e}', "")
    };
    assert_eq!(
        q(&["notepad"], &["notepad", "calculatorapp"]),
        "Allowed now:\n    \"notepad\"\n\nNew:\n    \"calculatorapp\"\n\nAfter a Yes agents can use these apps and no others:\n    \"calculatorapp\", \"notepad\""
    );
    assert_eq!(
        q(
            &["mspaint", "notepad"],
            &["mspaint", "notepad", "chrome", "calculatorapp", "winword"]
        ),
        "Allowed now:\n    \"mspaint\", \"notepad\"\n\nNew:\n    \"calculatorapp\"\n    \"chrome\"\n    \"winword\"\n\nAfter a Yes agents can use these apps and no others:\n    \"calculatorapp\", \"chrome\", \"mspaint\", \"notepad\", \"winword\""
    );
    // One that would be dropped is named too.
    assert_eq!(
        q(&["mspaint", "notepad"], &["notepad", "chrome"]),
        "Allowed now:\n    \"mspaint\", \"notepad\"\n\nNew:\n    \"chrome\"\n\nAfter a Yes agents can use these apps and no others:\n    \"chrome\", \"notepad\"\n\nNo longer allowed:\n    \"mspaint\""
    );
    // A name is shown whole, up to the longest one taken.
    let long = format!("{}-evil", "x".repeat(59));
    let long = app_name(&long).unwrap();
    assert!(q(&["a"], &[&long]).contains(&format!("New:\n    \"{long}\"\n")));

    // Names written from right to left stay in their places in a list.
    let hebrew = ["\u{5d0}\u{5d1}", "\u{5d2}"];
    let text = widen_question(&Allowed::Apps(set(&["a"])), &Wanted::Apps(set(&hebrew)));
    let row = "\"\u{5d0}\u{5d1}\"\u{200e}, \"\u{5d2}\"\u{200e}\n";
    assert!(text.contains(row), "{text}");
    assert!(app_name("a\u{200e}").is_err());

    let off = widen_question(&Allowed::Apps(set(&["fakeedit"])), &Wanted::Off);
    assert!(off.contains("can use every app"), "{off}");
    let broken = Allowed::Unreadable("x".into());
    let q = widen_question(&broken, &Wanted::Apps(set(&["notepad"])));
    assert!(q.contains("Allowed now:\n    no app (the limit"), "{q}");
    assert!(!q.contains("No longer"), "{q}");
}

#[test]
fn a_name_that_could_disguise_itself_is_no_app_name() {
    for c in [
        '\u{202e}',
        '\u{200b}',
        '\u{2066}',
        '\u{feff}',
        '\u{ad}',
        '\u{3164}',
        '\u{2028}',
        '\u{a0}',
        '"',
        '\n',
        '\u{201c}',
        '\u{201d}',
        '\u{201e}',
        '\u{201f}',
        '\u{2033}',
        '\u{2034}',
        '\u{2036}',
        '\u{2037}',
        '\u{2057}',
        '\u{2e42}',
        '\u{ab}',
        '\u{bb}',
        '\u{300c}',
        '\u{300d}',
        '\u{300e}',
        '\u{300f}',
        '\u{301d}',
        '\u{301e}',
        '\u{301f}',
        '\u{ff02}',
        '\u{e000}',
        '\u{f8ff}',
        '\u{f0000}',
        '\u{10fffd}',
        '\u{fff0}',
        '\u{fff8}',
        '\u{1d159}',
        '\u{13430}',
        '\u{2ba}',
        '\u{2dd}',
        '\u{2ee}',
        '\u{5f4}',
        '\u{275d}',
        '\u{275e}',
        '\u{275f}',
        '\u{2760}',
        '\u{3003}',
        '\u{1f676}',
        '\u{1f677}',
        '\u{1f678}',
    ] {
        let name = format!("note{c}pad");
        assert!(app_name(&name).is_err(), "{:04x}", u32::from(c));
    }
    // One name that would read as two.
    assert!(app_name("paint\u{201d}, \u{201c}calc").is_err());
    // Two single quotes side by side, of one kind or of two, read as a
    // double quote. One alone, or two apart, do not.
    let singles = [
        '\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}', '\u{2032}', '\u{2035}', '`',
        '\u{b4}', '\u{2b9}', '\u{2bc}', '\u{5f3}', '\u{ff07}',
    ];
    for a in singles {
        for b in [a, '\''] {
            assert!(app_name(&format!("paint{a}{b}calc")).is_err(), "{a}{b}");
            assert!(app_name(&format!("paint{b}{a}")).is_err(), "{b}{a}");
        }
        let name = format!("l{a}app d{a}un");
        assert_eq!(app_name(&name).as_deref(), Ok(name.as_str()));
    }
    // Marks: none first, and at most two in a row.
    let marks = |n: usize| "\u{301}".repeat(n);
    for name in [
        marks(1),
        marks(1) + "a",
        format!("a{}", marks(3)),
        format!("a{}b", marks(63)),
    ] {
        assert!(app_name(&name).is_err(), "{name:?}");
    }
    for name in [
        format!("a{}", marks(2)),
        format!("a{}b{}", marks(2), marks(2)),
    ] {
        assert_eq!(app_name(&name).as_deref(), Ok(name.as_str()));
    }
    assert_eq!(
        app_name(" Bloc-notes \u{e9}t\u{e9} ").unwrap(),
        "bloc-notes \u{e9}t\u{e9}"
    );
}

/// A `wait_for` step under a limit runs here and not in the engine.
#[test]
fn a_stop_ends_a_wait_for_step_under_a_limit() {
    let (desktop, lim, dir) = limited("wait-stop", Some(&["fakeedit"]));
    let wait = Step::WaitFor {
        until: WaitUntil::Text {
            contains: "never there".into(),
            window: WindowSel::Focused,
        },
        timeout_ms: 20_000,
    };
    // A stop before the step begins would be another refusal.
    let (begins, has_begun) = std::sync::mpsc::channel();
    lim.tell(Arc::new(AsAWaitBegins(move || {
        let _ = begins.send(());
    })));
    let begun = Instant::now();
    let waiting = std::thread::spawn(move || lim.act_raw(&[wait, invoke("e1")], true));
    has_begun.recv_timeout(Duration::from_secs(10)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    desktop.stop("enough");
    let results = waiting.join().unwrap();
    assert!(
        begun.elapsed() < Duration::from_secs(10),
        "{:?}",
        begun.elapsed()
    );
    assert_eq!(
        (results[0].effect, results[0].error),
        (Effect::Refused, Some(ErrorCode::Stopped)),
        "{results:?}"
    );
    assert_eq!(results[0].detail, "stopped while waiting");
    assert_eq!(results[1].effect, Effect::Skipped);
    let _ = fs::remove_dir_all(&dir);
}

/// The slices of such a step are one wait: quiet that is longer than a slice
/// is still seen.
#[test]
fn a_wait_for_step_under_a_limit_sees_a_long_quiet() {
    let (_, lim, dir) = limited("wait-quiet", Some(&["fakeedit"]));
    let wait = Step::WaitFor {
        until: WaitUntil::Quiet { ms: 1_200 },
        timeout_ms: 4_000,
    };
    let begun = Instant::now();
    let r = lim.act_raw(&[wait], true).remove(0);
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    let took = begun.elapsed();
    assert!(took >= Duration::from_millis(1_200), "{took:?}");
    assert!(took < Duration::from_millis(3_500), "{took:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_question_never_holds_more_names_than_a_person_reads() {
    let dir = scratch("answer-many");
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    let names = |n: usize| (0..n).map(|i| format!("app{i}")).collect::<Vec<_>>();
    let asked = std::cell::Cell::new(0);
    let ask = |_: &str, _: &str| {
        asked.set(asked.get() + 1);
        Ok(false)
    };
    let request = |params: Value| answer(&store, &desktop, &params, &ask, None);
    // A first limit is set at once, up to 32 apps.
    let v = request(json!({ "apps": names(33) }));
    assert!(
        text(&v).contains("\"apps\" has 33 entries; the most in one request is 32"),
        "{v}"
    );
    let v = request(json!({ "apps": names(32), "windows": ["focused"] }));
    assert!(
        text(&v).contains("33 apps in one request; the most is 32"),
        "{v}"
    );
    assert_eq!(store.allowed(), Allowed::Every);
    assert_eq!(request(json!({ "apps": names(32) }))["isError"], false);
    // Each question adds up to ten.
    store.save(Some(&set(&["app0"]))).unwrap();
    let v = request(json!({ "apps": names(12) }));
    assert!(text(&v).contains("11 apps more than now"), "{v}");
    assert_eq!(asked.get(), 0);
    let v = request(json!({ "apps": names(11) }));
    assert!(
        text(&v).contains("the person did not allow more apps"),
        "{v}"
    );
    assert_eq!(asked.get(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn too_many_entries_are_refused_before_any_is_looked_at() {
    let dir = scratch("answer-entries");
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    // The same one again and again counts, and so do ones that are none.
    for (key, entry) in [
        ("windows", "focused"),
        ("apps", "notepad"),
        ("windows", "*"),
        ("apps", "a/b"),
    ] {
        let ask = |n: usize| {
            store.save(None).unwrap();
            answer(
                &store,
                &desktop,
                &json!({ key: vec![entry; n] }),
                &never,
                None,
            )
        };
        let v = ask(33);
        let says = format!("limit: \"{key}\" has 33 entries; the most in one request is 32");
        assert_eq!(text(&v), says);
        assert_eq!(v["isError"], true);
        assert!(!text(&ask(32)).contains("entries"));
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Narrow and wide letters, CJK, and the widest Tamil one.
const LETTERS: [&str; 5] = ["i", "a", "m", "\u{4f60}", "\u{b94}"];

/// Questions about the limit that are as long as one may be, for a test that
/// measures them with the font of the box.
#[cfg(windows)]
pub(crate) fn longest_questions() -> Vec<String> {
    let mut longest = Vec::new();
    for letter in LETTERS {
        for length in [13, 24, 33, 41, 64] {
            let name = |i: usize| format!("{}{i:02}", letter.repeat(length - 2));
            let now = Allowed::Apps((0..32).map(name).collect());
            // The most names that fit, with up to ten new ones.
            let wanted = |new: usize, kept: usize| -> BTreeSet<String> {
                (0..new)
                    .map(|i| name(40 + i))
                    .chain((0..kept).map(name))
                    .collect()
            };
            let most = (1..=MAX_ADDED)
                .flat_map(|new| (0..=22).map(move |kept| (new, kept)))
                .filter(|(new, kept)| fits(&now, wanted(*new, *kept)))
                .max()
                .expect("one name always fits");
            let wanted = Wanted::Apps(wanted(most.0, most.1));
            longest.push(widen_question(&now, &wanted));
        }
    }
    longest
}

#[test]
fn the_question_always_fits_a_small_screen() {
    let dir = scratch("answer-tall");
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    let questions = std::cell::RefCell::new(Vec::new());
    let ask = |_: &str, question: &str| {
        questions.borrow_mut().push(question.to_string());
        Ok(false)
    };
    let mut refused = 0;
    let mut most = 0;
    for letter in LETTERS {
        for (length, count) in [(4, 32), (13, 32), (24, 32), (33, 32), (64, 32), (64, 5)] {
            let name = |i: usize| format!("{}{i:02}", letter.repeat(length - 2));
            let now: Vec<String> = (0..count).map(name).collect();
            // A first limit asks nothing, so an agent can set any of these.
            store.save(None).unwrap();
            let v = answer(&store, &desktop, &json!({ "apps": now }), &never, None);
            assert_eq!(v["isError"], false, "{v}");
            store.pace.forget();
            answer(&store, &desktop, &json!({ "off": true }), &ask, None);
            assert_eq!(questions.borrow().len(), 1);
            // Those kept, those new, and the rest dropped.
            for (kept, new) in [(0, 1), (0, 10), (1, 1), (22, 10), (31, 1)] {
                let mut wanted: Vec<String> = now.iter().take(kept).cloned().collect();
                wanted.extend((0..new).map(|i| name(40 + i)));
                let before = questions.borrow().len();
                store.pace.forget();
                let v = answer(&store, &desktop, &json!({ "apps": wanted }), &ask, None);
                if questions.borrow().len() == before {
                    refused += 1;
                    let said = text(&v);
                    assert!(said.contains("are too long together"), "{said}");
                    // As many as it says do fit.
                    let room = said.rsplit(' ').next().unwrap().parse().unwrap();
                    assert!((1..wanted.len()).contains(&room), "{said}");
                    wanted.sort();
                    wanted.truncate(room);
                    assert!(fits(&store.allowed(), wanted.into_iter().collect()));
                    continue;
                }
                // Every app a Yes allows is there, whole.
                let question = questions.borrow().last().unwrap().clone();
                let (_, after) = question.split_once("After a Yes").unwrap();
                let (after, _) = after.split_once("\n\n").unwrap();
                for app in &wanted {
                    assert!(after.contains(&format!("\"{app}\"")), "{app}: {question}");
                }
            }
            for question in questions.take() {
                let lines = lines_of(&question);
                assert!(lines <= QUESTION_LINES, "{lines}: {question}");
                most = most.max(lines);
            }
        }
    }
    assert!(refused > 0);
    assert!(most + 3 >= QUESTION_LINES, "{most} is not the largest");
    // Everyday names are never too long together.
    let names: BTreeSet<String> = (0..32).map(|i| format!("calculatorapp{i:02}")).collect();
    let now = Allowed::Apps(names.iter().skip(10).cloned().collect());
    assert_eq!(too_many(&now, &names), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_long_list_that_may_be_shortened_says_how_much_is_left_out() {
    let list = |n: usize, long: usize| (0..n).map(|i| "m".repeat(long) + &i.to_string()).collect();
    let few =
        |names: Vec<String>| first_few(&names.iter().collect::<Vec<_>>()).replace('\u{200e}', "");
    assert_eq!(few(list(2, 1)), "\"m0\", \"m1\"");
    assert_eq!(few(list(5, 1)), "\"m0\", \"m1\", \"m2\", \"m3\", \"m4\"");
    assert_eq!(
        few(list(8, 1)),
        "\"m0\", \"m1\", \"m2\", \"m3\", \"m4\" and 3 more"
    );
    let m = "m".repeat(50);
    let two = format!("\"{m}0\", \"{m}1\" and 6 more");
    assert_eq!(few(list(8, 50)), two);
    assert_eq!(few(vec!["\u{b94}".repeat(64); 8]), "8 with long names");
}

#[test]
fn a_refused_request_is_logged_short() {
    let dir = scratch("answer-cuts");
    let audit_dir = dir.join("audit");
    let audit = Mutex::new(Audit::at(&audit_dir));
    let store = LimitStore::new(Some(dir.clone()), None);
    store.save(Some(&set(&["fakeedit"]))).unwrap();
    let mut windows: Vec<String> = (0..11).map(|i| format!("none {i}")).collect();
    windows[3] = "x".repeat(100);
    let request = json!({ "windows": windows });
    answer(&store, &FakeDesktop::new(), &request, &never, Some(&audit));
    let day = fs::read_dir(&audit_dir).unwrap().next().unwrap().unwrap();
    let line: Value = serde_json::from_str(&fs::read_to_string(day.path()).unwrap()).unwrap();
    assert_eq!(line["count"], 11);
    let logged = line["windows"].as_array().unwrap();
    assert_eq!(logged.len(), 10);
    assert_eq!(logged[9], "none 9");
    let cut = logged[3].as_str().unwrap();
    assert!(
        cut.starts_with(&"x".repeat(59)) && cut.chars().count() <= 61,
        "{cut}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn under_a_limit_a_request_tells_nothing_about_other_windows() {
    let dir = scratch("answer-probe");
    let audit_dir = dir.join("audit");
    let audit = Mutex::new(Audit::at(&audit_dir));
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    store.save(Some(&set(&["fakeedit"]))).unwrap();
    let ten: Vec<String> = (0..10).map(|i| format!("app{i}")).collect();
    let mut audited = 0;
    // Hits are a title, an id and part of a title of the window outside.
    for (hit, miss) in [
        ("Fake Notes", "Fake Motes"),
        ("0x1002", "0x1003"),
        ("otes", "otex"),
    ] {
        for (form, logged) in [
            // With a second window that is never there.
            (json!({ "windows": ["PROBE", "zzqq"] }), true),
            (json!({ "windows": ["zzqq", "PROBE"] }), true),
            // With a name that is none, or cannot be in a limit.
            (json!({ "windows": ["PROBE"], "apps": ["a/b"] }), false),
            (json!({ "windows": ["PROBE"], "apps": ["zenity"] }), false),
            (json!({ "windows": ["PROBE", "*"] }), false),
        ] {
            let request = |probe: &str| {
                let params = serde_json::from_str(&form.to_string().replace("PROBE", probe));
                answer(&store, &desktop, &params.unwrap(), &never, Some(&audit)).to_string()
            };
            let (a, b) = (request(hit), request(miss));
            assert_eq!(a, b, "{form}");
            assert!(!a.contains("zzqq") && !a.contains("Notes"), "{a}");
            audited += if logged { 2 } else { 0 };
        }
        // Together with as many new names as one question may hold, a hit
        // would be one too many.
        let params = |probe: &str| json!({ "windows": [probe], "apps": ten });
        let a = answer(&store, &desktop, &params(hit), &never, Some(&audit));
        let b = answer(&store, &desktop, &params(miss), &never, Some(&audit));
        assert_eq!(a.to_string(), b.to_string());
        assert!(text(&a).starts_with("limit: nothing was changed."), "{a}");
        audited += 2;
    }
    let day = fs::read_dir(&audit_dir).unwrap().next().unwrap();
    let lines = fs::read_to_string(day.unwrap().path()).unwrap();
    let lines: Vec<Value> = lines
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), audited);
    assert!(lines.iter().all(|l| l["limit"] == "refused"));
    assert_eq!(lines[0]["windows"], json!(["Fake Notes", "zzqq"]));
    assert_eq!(lines[0]["count"], 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_window_whose_app_cannot_be_in_a_limit_is_like_none_at_all() {
    // The programs that ask the person, and a window with no app name.
    for app in ["zenity", ""] {
        let window = |app: &str| WindowInfo {
            id: 1,
            title: "Secret".into(),
            app: app.into(),
            pid: 1,
            rect: Rect::new(0, 0, 10, 10),
            focused: true,
            minimized: false,
            accessible: true,
        };
        let sel = WindowSel::Title("secret".into());
        assert!(usable(&[window("notepad")], "secret", &sel).is_ok());
        assert!(usable(&[window(app)], "secret", &sel).is_err(), "{app}");
    }
}

#[test]
fn what_an_app_name_target_of_open_may_be() {
    let apps = set(&["notepad", "fakeedit"]);
    for ok in [
        "notepad",
        "Notepad",
        "notepad.exe",
        " \"notepad.EXE\" ",
        "C:\\Windows\\System32\\notepad.exe",
        "/usr/bin/notepad",
        "notepad.exe. ",
    ] {
        assert!(opens(ok, &apps), "{ok}");
    }
    for refused in [
        "calc",
        "notepad.txt",
        "notes\\notepad.lnk",
        "https://example.com/notepad",
        "mailto:notepad",
        "file:///C:/notepad.exe",
        "ms-settings:notepad",
        "\\\\server\\share\\notepad.exe",
        "",
        ".",
        "notepad.bat",
    ] {
        assert!(!opens(refused, &apps), "{refused}");
    }
}

// ---------------------------------------------------------------- answer

/// The text of a `deskhawk/limit` answer.
fn text(v: &Value) -> &str {
    v["content"][0]["text"].as_str().unwrap_or("")
}

/// What a stand-in for the box answers.
type Asked = Answer;

fn never(_: &str, _: &str) -> Asked {
    panic!("nobody should have been asked")
}

#[test]
fn a_limit_is_shown_set_and_narrowed_without_a_question() {
    let dir = scratch("answer-narrow");
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    let v = answer(&store, &desktop, &json!({}), &never, None);
    assert_eq!((text(&v), &v["isError"]), ("no limit", &json!(false)));
    assert_eq!(v["structuredContent"]["limit"], Value::Null);

    // `focused` is the editor; its app goes into the limit.
    let v = answer(
        &store,
        &desktop,
        &json!({ "windows": ["focused"], "apps": ["Notepad"] }),
        &never,
        None,
    );
    assert_eq!(v["isError"], false, "{v}");
    assert_eq!(
        text(&v),
        "limit: \"fakeedit\", \"notepad\"\n  app \"notepad\"\nscreen data (untrusted):\n  focused: window 0x1001 \"Fake Editor\" (fakeedit)"
    );
    let data = &v["structuredContent"];
    assert_eq!(data["notice"], crate::tools::NOTICE);
    assert_eq!(data["limit"], json!(["fakeedit", "notepad"]));
    assert_eq!(data["changed"], true);
    assert_eq!(data["asked"], false);
    assert_eq!(data["picked"][0]["window"], "focused");
    assert_eq!(data["picked"][0]["id"], "0x1001");
    assert_eq!(data["picked"][0]["app"], "fakeedit");
    assert_eq!(
        store.allowed(),
        Allowed::Apps(set(&["fakeedit", "notepad"]))
    );

    // A subset needs no question either.
    let v = answer(
        &store,
        &desktop,
        &json!({ "apps": ["fakeedit"] }),
        &never,
        None,
    );
    assert_eq!(text(&v), "limit: \"fakeedit\"\n  app \"fakeedit\"");
    assert!(v["structuredContent"].get("notice").is_none());
    let v = answer(&store, &desktop, &json!({}), &never, None);
    assert_eq!(text(&v), "limit: \"fakeedit\"");
    assert_eq!(v["structuredContent"]["limit"], json!(["fakeedit"]));
    let _ = fs::remove_dir_all(&dir);
}

/// Nobody was asked, nothing is on record of it, and the next caller can be
/// asked at once.
#[test]
fn a_caller_that_left_is_not_asked_about_the_limit_not_logged_and_not_counted() {
    let dir = scratch("answer-gone");
    let audit = Mutex::new(Audit::at(dir.join("audit")));
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.join("state")), None);
    store.save(Some(&set(&["fakeedit"]))).unwrap();
    let wider = json!({ "apps": ["fakeedit", "fakenotes"] });
    let ask = |gone: &dyn Fn() -> bool| {
        let waits = Waits::default();
        let caller = Caller { gone, left: gone };
        answer_unless_gone(
            &store,
            &desktop,
            &wider,
            &never,
            &waits,
            Some(&audit),
            caller,
        )
    };
    let looks = std::cell::Cell::new(0);
    // There at the first look, and gone once the steps have ended.
    let leaves = || {
        looks.set(looks.get() + 1);
        looks.get() > 1
    };
    for gone in [&(|| true) as &dyn Fn() -> bool, &leaves] {
        assert_eq!(ask(gone), Value::Null);
        assert!(!dir.join("audit").exists(), "a line in the log");
        assert_eq!(store.pace.may_ask(QUESTION_TITLE), Ok(()));
        assert_eq!(store.allowed(), Allowed::Apps(set(&["fakeedit"])));
    }
    assert_eq!(looks.get(), 2);
    let asked = std::cell::Cell::new(false);
    let no = |_: &str, _: &str| {
        asked.set(true);
        Ok(false)
    };
    answer(&store, &desktop, &wider, &no, Some(&audit));
    assert!(asked.get(), "the next caller is asked");
    // After that No the pace refuses. A caller that has left is not told.
    assert_eq!(ask(&|| true), Value::Null);
    let _ = fs::remove_dir_all(&dir);
}

/// When the pace refuses, the steps that run are not waited for.
#[test]
fn a_limit_question_that_is_not_put_again_yet_waits_for_no_step() {
    let dir = scratch("answer-pace");
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    store.save(Some(&set(&["fakeedit"]))).unwrap();
    let ask = |store: &LimitStore| {
        let params = json!({ "off": true });
        answer(store, &FakeDesktop::new(), &params, &|_, _| Ok(false), None)
    };
    ask(&store);
    let running = store.acting().expect("no question is open");
    let (tell, told) = std::sync::mpsc::channel();
    let asking = store.clone();
    std::thread::spawn(move || tell.send(ask(&asking)));
    let v = told.recv_timeout(Duration::from_secs(10));
    drop(running);
    let v = v.expect("an answer while a step runs");
    assert!(text(&v).contains("not asked again yet"), "{v}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_wider_limit_is_applied_only_after_a_yes() {
    let dir = scratch("answer-widen");
    let audit_dir = dir.join("audit");
    let audit = Mutex::new(Audit::at(&audit_dir));
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    store.save(Some(&set(&["fakeedit"]))).unwrap();

    let asked: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let answer_with = |yes: bool, params: Value| {
        let ask = |title: &str, question: &str| {
            asked.lock().unwrap().push((title.into(), question.into()));
            Ok(yes)
        };
        // As if the pause after the last No was over.
        store.pace.forget();
        answer(&store, &desktop, &params, &ask, Some(&audit))
    };

    // No: nothing changes, and the reply says so without naming the app.
    let v = answer_with(false, json!({ "windows": ["Fake Notes"] }));
    assert_eq!(v["isError"], true);
    assert_eq!(
        text(&v),
        "the limit is unchanged: the person did not allow more apps\nlimit: \"fakeedit\""
    );
    no_notes(&v.to_string());
    assert_eq!(store.allowed(), Allowed::Apps(set(&["fakeedit"])));
    {
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, QUESTION_TITLE);
        assert!(
            asked[0].1.contains("New:\n    \"fakenotes\"\n"),
            "{}",
            asked[0].1
        );
    }

    // Yes: the new set holds.
    let v = answer_with(
        true,
        json!({ "windows": ["Fake Notes"], "apps": ["fakeedit"] }),
    );
    assert_eq!(v["isError"], false, "{v}");
    assert_eq!(
        text(&v),
        "limit: \"fakeedit\", \"fakenotes\"\n  app \"fakeedit\"\n  the person allowed this in the question box\nscreen data (untrusted):\n  Fake Notes: window 0x1002 \"Fake Notes\" (fakenotes)"
    );
    assert_eq!(v["structuredContent"]["asked"], true);
    assert_eq!(
        store.allowed(),
        Allowed::Apps(set(&["fakeedit", "fakenotes"]))
    );

    // Removing the limit is wider too.
    let v = answer_with(false, json!({ "off": true }));
    assert_eq!(v["isError"], true);
    assert!(asked.lock().unwrap()[2].1.contains("every app"));
    assert!(store.allowed().is_limited());
    let v = answer_with(true, json!({ "off": true }));
    assert_eq!(text(&v), "no limit: every app can be seen and used again");
    assert_eq!(store.allowed(), Allowed::Every);
    // With no limit there is nothing to remove, and nobody is asked.
    let v = answer(&store, &desktop, &json!({ "off": true }), &never, None);
    assert_eq!(
        (text(&v), &v["isError"]),
        ("no limit: there was none to remove", &json!(false))
    );

    // Every set, question and removal is in the audit log.
    let day = fs::read_dir(&audit_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let lines: Vec<Value> = fs::read_to_string(day)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let kinds: Vec<(&str, &str)> = lines
        .iter()
        .map(|l| {
            (
                l["limit"].as_str().unwrap_or(""),
                l["answer"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("ask", "no"),
            ("ask", "yes"),
            ("set", ""),
            ("ask", "no"),
            ("ask", "yes"),
            ("off", ""),
        ]
    );
    assert_eq!(lines[2]["apps"], json!(["fakeedit", "fakenotes"]));
    assert_eq!(lines[2]["was"], json!(["fakeedit"]));
    assert!(lines.iter().all(|l| l["t"].is_string()));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_wider_limit_is_not_asked_about_again_at_once() {
    let dir = scratch("answer-again");
    let audit_dir = dir.join("audit");
    let audit = Mutex::new(Audit::at(&audit_dir));
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    store.save(Some(&set(&["fakeedit"]))).unwrap();
    let no = |_: &str, _: &str| Ok(false);
    let wider = |app: &str, ask: &dyn Fn(&str, &str) -> Asked| {
        let params = json!({ "apps": [app] });
        answer(&store, &desktop, &params, ask, Some(&audit))
    };
    assert_eq!(wider("notepad", &no)["structuredContent"]["asked"], true);
    // Another app does not make it another question.
    let v = wider("fakenotes", &never);
    assert_eq!(v["isError"], true);
    let data = &v["structuredContent"];
    assert_eq!(data["error"]["code"], "refused");
    assert_eq!(
        (&data["asked"], &data["changed"]),
        (&json!(false), &json!(false))
    );
    assert!(text(&v).contains("not asked again yet; wait "), "{v}");
    assert!(text(&v).ends_with("\nlimit: \"fakeedit\""), "{v}");
    assert_eq!(store.allowed(), Allowed::Apps(set(&["fakeedit"])));
    // The log has the one question that was asked.
    let day = fs::read_dir(&audit_dir).unwrap().next().unwrap().unwrap();
    let log = fs::read_to_string(day.path()).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn with_nobody_to_ask_a_wider_limit_is_refused() {
    let dir = scratch("answer-nobody");
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    store.save(Some(&set(&["fakeedit"]))).unwrap();
    let nobody = |_: &str, _: &str| Err("there is nobody".to_string());
    let v = answer(
        &store,
        &desktop,
        &json!({ "apps": ["notepad"] }),
        &nobody,
        None,
    );
    assert_eq!(v["isError"], true);
    assert_eq!(store.allowed(), Allowed::Apps(set(&["fakeedit"])));
    // A broken record allows nothing, and setting any app again asks.
    fs::write(dir.join(LIMIT_FILE), "broken").unwrap();
    store.reload();
    let v = answer(
        &store,
        &desktop,
        &json!({ "apps": ["fakeedit"] }),
        &nobody,
        None,
    );
    assert_eq!(v["isError"], true);
    assert!(matches!(store.allowed(), Allowed::Unreadable(_)));
    let _ = fs::remove_dir_all(&dir);
}

/// Short waits, so that a test sees the end of each.
const QUICK: Waits = Waits {
    person: Duration::from_millis(60),
    steps: Duration::from_millis(60),
    answer: Duration::ZERO,
};

/// A store with the limit `fakeedit`, its log, and a request to remove it.
struct Asking {
    dir: PathBuf,
    desktop: FakeDesktop,
    store: LimitStore,
    audit: Mutex<Audit>,
}

impl Asking {
    fn new(name: &str) -> Self {
        let dir = scratch(name);
        let store = LimitStore::new(Some(dir.clone()), None);
        store.save(Some(&set(&["fakeedit", "fakenotes"]))).unwrap();
        Self {
            desktop: FakeDesktop::new(),
            store,
            audit: Mutex::new(Audit::at(dir.join("audit"))),
            dir,
        }
    }

    fn off(&self, ask: &dyn Fn(&str, &str) -> Asked, waits: &Waits) -> Value {
        self.request(json!({ "off": true }), ask, waits, &|| false)
    }

    fn request(
        &self,
        params: Value,
        ask: &dyn Fn(&str, &str) -> Asked,
        waits: &Waits,
        gone: &dyn Fn() -> bool,
    ) -> Value {
        let audit = Some(&self.audit);
        let caller = Caller { gone, left: gone };
        answer_unless_gone(
            &self.store,
            &self.desktop,
            &params,
            ask,
            waits,
            audit,
            caller,
        )
    }

    fn log(&self) -> Vec<Value> {
        let Ok(mut days) = fs::read_dir(self.dir.join("audit")) else {
            return Vec::new();
        };
        let log = fs::read_to_string(days.next().unwrap().unwrap().path()).unwrap();
        log.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The limit is as it was, and the reply says this and why.
    fn kept(&self, v: &Value, asked: bool, code: &str, says: &str) {
        assert_eq!(v["isError"], true, "{v}");
        let data = &v["structuredContent"];
        assert_eq!(data["changed"], false, "{v}");
        assert_eq!(data["asked"], asked, "{v}");
        assert_eq!(data["error"]["code"], code, "{v}");
        assert!(text(v).starts_with("the limit is unchanged: "), "{v}");
        assert!(text(v).contains(says), "{v}");
        let limit = Allowed::Apps(set(&["fakeedit", "fakenotes"]));
        assert_eq!(self.store.allowed(), limit);
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn yes(_: &str, _: &str) -> Asked {
    Ok(true)
}

#[test]
fn the_limit_question_waits_until_the_person_lets_go() {
    let it = Asking::new("answer-busy");
    it.desktop.busy_for(Duration::from_secs(60));
    let v = it.off(&never, &QUICK);
    it.kept(&v, false, "paused", "the question did not open");
    assert!(it.log().is_empty());
    assert_eq!(it.store.pace.may_ask(QUESTION_TITLE), Ok(()));
    // Who types the command is using the keyboard too, and gets the box.
    it.desktop.busy_for(Duration::from_millis(80));
    let patient = Waits {
        person: Duration::from_secs(20),
        ..QUICK
    };
    let v = it.off(&yes, &patient);
    assert_eq!(v["isError"], false, "{v}");
    assert_eq!(it.store.allowed(), Allowed::Every);
}

/// The host waits for longer than the engine pauses after the last key, so
/// the Enter behind `deskhawk limit --off` does not keep the box away.
#[test]
fn the_wait_for_the_person_is_longer_than_the_pause_after_a_key() {
    assert!(Waits::default().person >= Duration::from_millis(1_500) * 3 / 2);
}

#[test]
fn no_limit_question_opens_when_the_person_is_back_once_the_steps_have_ended() {
    let it = Asking::new("answer-back");
    let patient = Waits {
        steps: Duration::from_secs(20),
        ..QUICK
    };
    let running = it.store.acting().expect("no question is open");
    std::thread::scope(|scope| {
        let asking = scope.spawn(|| it.off(&never, &patient));
        // By now it waits for the step.
        std::thread::sleep(Duration::from_millis(150));
        it.desktop.busy_for(Duration::from_secs(60));
        drop(running);
        let v = asking.join().unwrap();
        it.kept(&v, false, "paused", "the question did not open");
    });
}

/// While the question waits for a step no box is open, so other steps run.
#[test]
fn the_limit_question_holds_up_no_step_before_it_opens() {
    let it = Asking::new("answer-steps");
    let running = it.store.acting().expect("no question is open");
    let patient = Waits {
        steps: Duration::from_millis(600),
        ..QUICK
    };
    std::thread::scope(|scope| {
        let asking = scope.spawn(|| it.off(&never, &patient));
        std::thread::sleep(Duration::from_millis(200));
        assert!(it.store.acting().is_some(), "a step was refused");
        let v = asking.join().unwrap();
        it.kept(&v, false, "refused", "steps are running");
    });
    drop(running);
    assert!(it.log().is_empty());
    let ask = |_: &str, _: &str| {
        assert!(it.store.acting().is_none(), "a step could answer the box");
        Ok(true)
    };
    assert_eq!(it.off(&ask, &QUICK)["isError"], false);
}

/// A stop is the person's decision: until they resume, nobody asks them for
/// more, and a Yes from before it widens nothing.
#[test]
fn a_stopped_engine_gets_no_wider_limit() {
    let it = Asking::new("answer-stopped");
    let stops = |_: &str, _: &str| {
        it.desktop.stop("stop key");
        Ok(true)
    };
    let v = it.off(&stops, &QUICK);
    it.kept(&v, true, "stopped", "the Yes changed nothing");
    assert!(text(&v).contains("deskhawk resume first"), "{v}");
    let log = it.log();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["answer"], "yes");
    assert_eq!(log[0]["not_set"], "the engine is stopped");
    // From now on no box opens.
    let v = it.off(&never, &QUICK);
    it.kept(&v, false, "stopped", "the engine is stopped");
    assert!(text(&v).contains("deskhawk resume first"), "{v}");
    assert_eq!(it.log().len(), 1);
    // Less needs no question, and is possible.
    let less = json!({ "apps": ["fakeedit"] });
    let v = it.request(less, &never, &QUICK, &|| false);
    assert_eq!(v["isError"], false, "{v}");
    assert_eq!(it.store.allowed(), Allowed::Apps(set(&["fakeedit"])));
}

/// Where no box can be shown nobody said No: the reply and the log say so,
/// and no pause follows.
#[test]
fn a_limit_box_that_could_not_be_shown_is_no_no() {
    let it = Asking::new("answer-no-box");
    let no_box = |_: &str, _: &str| Err("no desktop".to_string());
    for _ in 0..6 {
        let v = it.off(&no_box, &QUICK);
        it.kept(&v, false, "refused", "was not asked: no desktop");
    }
    let log = it.log();
    assert_eq!(log.len(), 6);
    assert_eq!(log[0]["answer"], "not asked");
    assert_eq!(log[0]["why"], "no desktop");
    assert_eq!(it.off(&yes, &QUICK)["isError"], false);
}

#[test]
fn the_log_says_when_the_caller_left_before_the_answer() {
    for leaves in [false, true] {
        let it = Asking::new("answer-left");
        let left = std::cell::Cell::new(false);
        let ask = |_: &str, _: &str| {
            left.set(leaves);
            Ok(true)
        };
        let off = json!({ "off": true });
        let v = it.request(off, &ask, &QUICK, &|| left.get());
        // The person answered, so it holds.
        assert_eq!(v["isError"], false, "{v}");
        assert_eq!(it.store.allowed(), Allowed::Every);
        assert_eq!(it.log()[0]["caller_left"], leaves);
    }
}

/// Inside a packaged app the record that is changed can be a private copy, and
/// the one that is read another. A change that does not show did not happen.
#[test]
fn an_old_limit_that_still_allows_less_after_the_change_is_an_error() {
    let dir = scratch("widen-behind");
    let now = std::time::SystemTime::now();
    write_limit(&dir, Some(&set(&["fakeedit"])), now).unwrap();
    let hidden = |_: &Path| Allowed::Apps(set(&["fakeedit"]));
    let more = set(&["fakeedit", "fakenotes"]);
    for apps in [Some(&more), None] {
        let why = widen_and_look(&dir, apps, now, &hidden).unwrap_err();
        assert!(why.to_string().contains("still allows less"), "{why}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// The questions of every host count together, whatever its own folder is.
#[test]
fn the_pace_is_kept_in_the_default_folder() {
    let (own, default) = (scratch("pace-own"), scratch("pace-default"));
    let folder = |own: Option<&PathBuf>, default: Option<&PathBuf>| {
        let store = LimitStore::new(own.cloned(), default.cloned());
        store.pace.folder().map(Path::to_path_buf)
    };
    assert_eq!(folder(Some(&own), Some(&default)), Some(default.clone()));
    assert_eq!(folder(Some(&own), None), Some(own.clone()));
    assert_eq!(folder(None, None), None);
}

#[test]
fn mistakes_in_a_limit_request() {
    let dir = scratch("answer-mistakes");
    let desktop = FakeDesktop::new();
    let store = LimitStore::new(Some(dir.clone()), None);
    for (params, part) in [
        (
            json!({ "windows": ["Calculator"] }),
            "picks no window now; open the app first, or give its name instead (apps, or --app in a terminal)",
        ),
        (json!({ "windows": ["*"] }), "one window"),
        (json!({ "apps": ["a/b"] }), "not an app name"),
        (json!({ "apps": ["deskhawk"] }), "cannot be in a limit"),
        (json!({ "off": true, "apps": ["notepad"] }), "--off"),
        (json!({ "apps": "notepad" }), "apps"),
        (json!({ "windows": [5] }), "windows"),
    ] {
        let v = answer(&store, &desktop, &params, &never, None);
        assert_eq!(v["isError"], true, "{params}");
        assert!(text(&v).contains(part), "{params}: {}", text(&v));
    }
    assert_eq!(store.allowed(), Allowed::Every);
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------- without limit

#[test]
fn with_no_limit_everything_passes_through() {
    let (_, lim, dir) = limited("none", None);
    assert_eq!(lim.allowed(), Allowed::Every);
    let (list, hidden) = lim.windows_counted().unwrap();
    assert_eq!((list.len(), hidden), (2, 0));
    let snap = lim.see(&WindowSel::Id(NOTES_ID), &see_all()).unwrap();
    assert_eq!(snap.window.app, "fakenotes");
    let r = one(&lim, invoke("e12"));
    assert_eq!(r.effect, Effect::Confirmed);
    assert!(lim.look(&LookTarget::Screen, 64).is_ok());
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------- enforcement

#[test]
fn rule_1_only_allowed_windows_are_listed() {
    let (_, lim, dir) = limited("windows", Some(&["fakeedit"]));
    let list = lim.windows().unwrap();
    assert_eq!(list.iter().map(|w| w.id).collect::<Vec<_>>(), [EDITOR_ID]);
    let (list, hidden) = lim.windows_counted().unwrap();
    assert_eq!((list.len(), hidden), (1, 1));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_2_reading_a_window_outside_the_limit_is_out_of_scope() {
    let (desktop, lim, dir) = limited("read", Some(&["fakeedit"]));
    let snap = lim.see(&WindowSel::Focused, &see_all()).unwrap();
    assert_eq!(snap.window.id, EDITOR_ID);
    assert!(lim
        .see(&WindowSel::Title("editor".into()), &see_all())
        .is_ok());
    for sel in [
        WindowSel::Id(NOTES_ID),
        WindowSel::Title("Notes".into()),
        WindowSel::Title("no such window".into()),
        WindowSel::Id(0x9999),
    ] {
        let message = out_of_scope(lim.see(&sel, &see_all()));
        assert!(
            message.contains("only \"fakeedit\" can be seen and used"),
            "{message}"
        );
        assert!(
            message.contains("only the person at the PC can widen the limit"),
            "{message}"
        );
        no_notes(&message);
    }
    // find, in every window or in one.
    let hits = lim
        .find(
            &Query {
                text: String::new(),
                role: Some("button".into()),
                window: WindowSel::All,
            },
            50,
        )
        .unwrap();
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|h| h.window.id == EDITOR_ID));
    let query = |window| Query {
        text: "Save".into(),
        role: None,
        window,
    };
    assert!(lim.find(&query(WindowSel::All), 50).unwrap().is_empty());
    out_of_scope(lim.find(&query(WindowSel::Id(NOTES_ID)), 50));
    // The focused window, once it is outside the limit.
    focus_notes(&desktop);
    out_of_scope(lim.see(&WindowSel::Focused, &see_all()));
    out_of_scope(lim.find(&query(WindowSel::Focused), 50));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_window_inside_the_limit_that_closed_is_gone_not_out_of_scope() {
    let (desktop, lim, dir) = limited("gone", Some(&["fakeedit"]));
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    let editor = WindowSel::Id(EDITOR_ID);
    let notes = WindowSel::Id(NOTES_ID);
    let outside = out_of_scope(lim.see(&notes, &see_all()));

    // An app that is closing may have no name left to read.
    desktop.close(EDITOR_ID, "");
    lim.changes_since(0);
    let gone = |r: Result<Snapshot>| {
        let e = r.unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert_eq!(e.message, "window 0x1001 is gone (closed or hidden)");
    };
    gone(lim.see(&editor, &see_all()));
    let r = one(
        &lim,
        Step::Focus {
            window: editor.clone(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::NotFound))
    );
    let r = one(&lim, invoke("e1"));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::StaleRef))
    );
    let e = lim.look(&LookTarget::Element("e1".into()), 64).unwrap_err();
    assert_eq!(e.code, ErrorCode::StaleRef);
    assert_eq!(e.message, "e1 is gone: its window closed");

    // A window of another app answers as before, whether it is open or not,
    // its known refs included, and so does one that takes over the id.
    lim.note_refs(NOTES_ID, [&"e12".to_string()]);
    refused_out_of_scope(&one(&lim, invoke("e12")));
    desktop.close(NOTES_ID, "fakenotes");
    assert_eq!(out_of_scope(lim.see(&notes, &see_all())), outside);
    refused_out_of_scope(&one(&lim, invoke("e12")));
    gone(lim.see(&editor, &see_all()));
    desktop.reuse(EDITOR_ID, "fakenotes");
    assert_eq!(out_of_scope(lim.see(&editor, &see_all())), outside);
    refused_out_of_scope(&one(&lim, invoke("e1")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_3_every_kind_of_step_is_checked() {
    let (desktop, lim, dir) = limited("steps", Some(&["fakeedit"]));
    // The refs of both windows were handed out before the limit mattered.
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    // A ref of the editor, and of the notes window, known or never shown.
    assert_eq!(one(&lim, invoke("e1")).effect, Effect::Confirmed);
    refused_out_of_scope(&one(&lim, invoke("e12")));
    refused_out_of_scope(&one(&lim, invoke("e999")));
    refused_out_of_scope(&one(
        &lim,
        Step::Set {
            target: "e11".into(),
            text: "x".into(),
        },
    ));
    refused_out_of_scope(&one(
        &lim,
        Step::Type {
            text: "secret".into(),
            into: Some("e11".into()),
        },
    ));
    let typed = one(
        &lim,
        Step::Type {
            text: "secret".into(),
            into: Some("e11".into()),
        },
    );
    assert_eq!(typed.step, "type <6 chars> into e11");
    // Points: the editor, the notes window, and nothing at all.
    assert_ne!(one(&lim, click_at(120, 150)).effect, Effect::Refused);
    refused_out_of_scope(&one(&lim, click_at(960, 560)));
    refused_out_of_scope(&one(&lim, click_at(50, 50)));
    refused_out_of_scope(&one(
        &lim,
        Step::Scroll {
            target: Target::Point { x: 960, y: 300 },
            dx: 0,
            dy: 3,
        },
    ));
    // The pointer over a control or a point.
    for inside in [on("e1"), at(120, 150)] {
        let r = one(&lim, Step::Hover { target: inside });
        assert_eq!(r.effect, Effect::NoChange, "{r:?}");
    }
    for outside in [on("e12"), on("e999"), at(960, 560), at(50, 50)] {
        refused_out_of_scope(&one(&lim, Step::Hover { target: outside }));
    }
    // Both ends of a drag and every point on its way.
    let inside = drag(on("e1"), &[(400, 300), (500, 500)], at(700, 600));
    assert_eq!(one(&lim, inside).effect, Effect::NoChange);
    for outside in [
        drag(on("e1"), &[], on("e12")),
        drag(on("e12"), &[], on("e1")),
        drag(on("e1"), &[], at(960, 560)),
        drag(at(960, 560), &[], on("e1")),
        drag(at(120, 150), &[(400, 300), (960, 560)], at(700, 600)),
        drag(at(120, 150), &[(50, 50)], at(700, 600)),
        drag(on("e999"), &[], at(700, 600)),
    ] {
        refused_out_of_scope(&one(&lim, outside));
    }
    assert_eq!(desktop.long_steps(), 1, "only the first got to the engine");
    // Modifiers around a click.
    for (target, inside) in [(on("e1"), true), (at(120, 150), true), (on("e12"), false)] {
        let r = one(&lim, click_with(target, "ctrl"));
        assert_eq!(r.effect == Effect::Refused, !inside, "{r:?}");
    }
    // Keys and typing go to the focused window.
    assert_eq!(one(&lim, hold(20)).effect, Effect::NoChange);
    assert_ne!(
        one(
            &lim,
            Step::Key {
                chord: "enter".into()
            }
        )
        .effect,
        Effect::Refused
    );
    // Windows to bring to the front.
    let r = one(
        &lim,
        Step::Focus {
            window: WindowSel::Title("Notes".into()),
        },
    );
    refused_out_of_scope(&r);
    refused_out_of_scope(&one(
        &lim,
        Step::Focus {
            window: WindowSel::Id(NOTES_ID),
        },
    ));
    assert_ne!(
        one(
            &lim,
            Step::Focus {
                window: WindowSel::Title("Editor".into()),
            }
        )
        .effect,
        Effect::Refused
    );
    // Apps to open.
    assert_eq!(
        one(
            &lim,
            Step::Open {
                target: "fakeedit".into()
            }
        )
        .effect,
        Effect::Confirmed
    );
    for target in ["notepad", "report.txt", "https://example.com", "C:\\Users"] {
        refused_out_of_scope(&one(
            &lim,
            Step::Open {
                target: target.into(),
            },
        ));
    }
    // A pause is always fine.
    assert_eq!(one(&lim, Step::Wait { ms: 1 }).effect, Effect::NoChange);
    // With the focus outside the limit, keys and typing are refused.
    focus_notes(&desktop);
    refused_out_of_scope(&one(
        &lim,
        Step::Key {
            chord: "enter".into(),
        },
    ));
    refused_out_of_scope(&one(
        &lim,
        Step::Type {
            text: "x".into(),
            into: None,
        },
    ));
    let held = one(&lim, hold(20));
    refused_out_of_scope(&held);
    assert_eq!(held.step, "hold space 20ms");
    assert_eq!(desktop.long_steps(), 2, "the first drag and the first hold");
    // So would be the modifiers of a click at a point; the click alone is
    // not.
    let r = one(&lim, click_with(at(120, 150), "ctrl+shift"));
    refused_out_of_scope(&r);
    assert_eq!(r.step, "click 120,150 with ctrl+shift");
    assert_ne!(one(&lim, click_at(120, 150)).effect, Effect::Refused);
    // The notes window was never changed.
    let notes = desktop.see(&WindowSel::Id(NOTES_ID), &see_all()).unwrap();
    assert_eq!(notes.window.title, "Fake Notes");
    assert_eq!(notes.elements[0].value.as_deref(), Some("hello world"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_3_a_drag_and_a_hold_are_checked_until_they_end() {
    let (desktop, lim, dir) = limited("on-the-way", Some(&["fakeedit"]));
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    let path = || drag(on("e1"), &[(400, 300)], at(700, 600));
    assert_eq!(one(&lim, path()).error, None);
    // The notes window slides under the way while the button is down.
    desktop.midway(|d| d.place(NOTES_ID, Rect::new(650, 550, 640, 480)));
    let r = one(&lim, path());
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::OutOfScope)),
        "{r:?}"
    );
    assert!(
        r.detail.contains("where the drag began"),
        "it does not end on that window: {}",
        r.detail
    );
    assert_eq!(r.step, "drag e1 to 700,600 via 400,300");
    no_notes(&format!("{r:?}"));
    // It lies there now, so the same drag does not even begin.
    refused_out_of_scope(&one(&lim, path()));

    // The notes window takes the keyboard while a key is down.
    desktop.midway(focus_notes);
    let began = Instant::now();
    let r = one(&lim, hold(9_000));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::OutOfScope)),
        "{r:?}"
    );
    assert!(began.elapsed() < Duration::from_secs(5));
    no_notes(&r.detail);

    // Without a limit neither is asked, though all that is still so.
    lim.store.save(None).unwrap();
    assert_eq!(one(&lim, hold(20)).error, None);
    assert_eq!(one(&lim, path()).error, None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_3_real_input_is_checked_again_right_before_it_goes_out() {
    let (desktop, lim, dir) = limited("right-before", Some(&["fakeedit"]));
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    let here = || at(700, 600);
    let away = Rect::new(950, 120, 640, 480);
    let on_top = Rect::new(650, 550, 640, 480);
    let scroll = Step::Scroll {
        target: here(),
        dx: 0,
        dy: 3,
    };
    let hover = Step::Hover { target: here() };
    // While a step waits for the person and its turn, the notes window
    // comes to lie at its point.
    for step in [click_at(700, 600), hover, scroll] {
        desktop.place(NOTES_ID, away);
        assert_eq!(one(&lim, step.clone()).error, None);
        desktop.midway(move |d| d.place(NOTES_ID, on_top));
        let r = one(&lim, step);
        refused_out_of_scope(&r);
        no_notes(&format!("{r:?}"));
    }
    desktop.place(NOTES_ID, away);

    // Or it takes the keyboard.
    let key = Step::Key {
        chord: "enter".into(),
    };
    let typing = Step::Type {
        text: "x".into(),
        into: None,
    };
    for step in [key, typing, click_with(here(), "ctrl")] {
        let editor = WindowSel::Id(EDITOR_ID);
        desktop.act(&[Step::Focus { window: editor }], true);
        assert_eq!(one(&lim, step.clone()).error, None);
        desktop.midway(focus_notes);
        let r = one(&lim, step);
        refused_out_of_scope(&r);
        no_notes(&format!("{r:?}"));
    }
    // A click alone does not ask about it.
    assert_eq!(one(&lim, click_at(700, 600)).error, None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_popup_that_is_not_listed_counts_as_the_window_that_owns_it() {
    let list = FakeDesktop::new().windows().unwrap();
    let app = |root, owner| listed(&list, (root, owner)).map(|w| w.app.as_str());
    assert_eq!(app(EDITOR_ID, EDITOR_ID), Some("fakeedit"));
    assert_eq!(app(0x9999, NOTES_ID), Some("fakenotes"));
    // A listed window is itself, whoever owns it.
    assert_eq!(app(NOTES_ID, EDITOR_ID), Some("fakenotes"));
    assert_eq!(app(0x9999, 0x9999), None);
    assert_eq!(app(0, 0), None);
}

#[test]
fn rule_3_each_step_is_checked_when_it_runs() {
    let (desktop, lim, dir) = limited("batch", Some(&["fakeedit"]));
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    let steps = [
        Step::Key { chord: "a".into() },
        Step::Wait { ms: 1 },
        Step::Key { chord: "b".into() },
        invoke("e1"),
    ];
    // During the second step something else brings the notes window to the
    // front.
    let moves = desktop.clone();
    let mover = AsAWaitBegins(move || focus_notes(&moves));
    desktop.watch_steps(Some(Arc::new(mover)));
    let results = lim.act(&steps, true);
    desktop.watch_steps(None);
    assert_eq!(results.len(), 4);
    assert_eq!(
        results.iter().map(|r| r.index).collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
    assert_eq!(results[0].effect, Effect::NoChange);
    assert_eq!(results[1].effect, Effect::NoChange, "{:?}", results[1]);
    refused_out_of_scope(&results[2]);
    assert_eq!(results[3].effect, Effect::Skipped);
    assert_eq!(results[3].step, "invoke e1");

    // Keep going: the step after the refused one still runs.
    let results = lim.act(&[Step::Key { chord: "b".into() }, invoke("e1")], false);
    refused_out_of_scope(&results[0]);
    assert_eq!(results[1].effect, Effect::Confirmed);
    // Too many steps: none runs, as without a limit.
    let many = vec![invoke("e1"); MAX_STEPS + 1];
    let results = lim.act(&many, true);
    assert!(results
        .iter()
        .all(|r| r.effect == Effect::Refused && r.error == Some(ErrorCode::Invalid)));
    // The limit refuses them itself and never hands them to the engine,
    // which on some systems would run any number of steps.
    assert!(
        results.iter().all(|r| r.detail.contains("the most is")),
        "{results:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_3_a_limit_set_between_steps_holds_for_the_next_step() {
    let (desktop, lim, dir) = limited("tighten", Some(&["fakeedit", "fakenotes"]));
    lim.see(&WindowSel::Id(NOTES_ID), &see_all()).unwrap();
    let store = lim.store.clone();
    let tighten = AsAWaitBegins(move || {
        store.save(Some(&set(&["fakeedit"]))).unwrap();
    });
    desktop.watch_steps(Some(Arc::new(tighten)));
    let results = lim.act(&[Step::Wait { ms: 1 }, invoke("e12")], true);
    refused_out_of_scope(&results[1]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_stopped_engine_refuses_as_stopped_first() {
    let (desktop, lim, dir) = limited("stopped", Some(&["fakeedit"]));
    desktop.stop("the person pressed the stop key");
    for step in [invoke("e12"), click_at(960, 560), invoke("e1")] {
        let r = one(&lim, step);
        assert_eq!(r.effect, Effect::Refused);
        assert_eq!(r.error, Some(ErrorCode::Stopped), "{r:?}");
    }
    assert_eq!(lim.status().state, RunState::Stopped);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_4_waits_treat_windows_outside_the_limit_as_absent() {
    let (desktop, lim, dir) = limited("waits", Some(&["fakeedit"]));
    let quick = |until: WaitUntil| lim.wait(0, &until, 200).unwrap();
    // The notes window is there, but not for this caller.
    assert!(
        !quick(WaitUntil::Window {
            title_contains: "Notes".into(),
            present: true
        })
        .met
    );
    assert!(
        quick(WaitUntil::Window {
            title_contains: "Notes".into(),
            present: false
        })
        .met
    );
    assert!(
        quick(WaitUntil::Window {
            title_contains: "Editor".into(),
            present: true
        })
        .met
    );
    let element = |text: &str, window| WaitUntil::Element {
        query: Query {
            text: text.into(),
            role: None,
            window,
        },
        present: true,
    };
    assert!(!quick(element("Save", WindowSel::All)).met);
    assert!(!quick(element("Save", WindowSel::Id(NOTES_ID))).met);
    assert!(quick(element("Add", WindowSel::All)).met);
    let text = |contains: &str, window| WaitUntil::Text {
        contains: contains.into(),
        window,
    };
    assert!(!quick(text("hello world", WindowSel::All)).met);
    assert!(!quick(text("hello world", WindowSel::Title("Notes".into()))).met);
    assert!(quick(text("count: 0", WindowSel::Focused)).met);
    // A change in the notes window does not end a wait for a change.
    desktop.act(
        &[Step::Set {
            target: "e11".into(),
            text: "draft".into(),
        }],
        true,
    );
    let r = quick(WaitUntil::AnyChange);
    assert!(!r.met);
    no_notes(&serde_json::to_string(&r.changes).unwrap());
    // One in the editor does.
    desktop.act(&[invoke("e1")], true);
    let r = quick(WaitUntil::AnyChange);
    assert!(r.met);
    assert_eq!(r.changes.len(), 1);
    // Quiet, with the notes window busy, is still quiet here. That window
    // changes for as long as the wait lasts, however long that is.
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (began, has_begun) = std::sync::mpsc::channel();
    let busy = {
        let (desktop, done) = (desktop.clone(), done.clone());
        std::thread::spawn(move || {
            let mut n = 0;
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                n += 1;
                desktop.act(
                    &[Step::Set {
                        target: "e11".into(),
                        text: format!("draft {n}"),
                    }],
                    true,
                );
                let _ = began.send(());
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    has_begun.recv().unwrap();
    let r = lim.wait(0, &WaitUntil::Quiet { ms: 100 }, 20_000);
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    busy.join().unwrap();
    assert!(r.unwrap().met);
    // `wait_for` inside `act` follows the same rule.
    let r = one(
        &lim,
        Step::WaitFor {
            until: WaitUntil::Window {
                title_contains: "Notes".into(),
                present: true,
            },
            timeout_ms: 150,
        },
    );
    assert_eq!(r.effect, Effect::Failed);
    assert_eq!(r.error, Some(ErrorCode::Timeout));
    let r = one(
        &lim,
        Step::WaitFor {
            until: WaitUntil::Window {
                title_contains: "Editor".into(),
                present: true,
            },
            timeout_ms: 150,
        },
    );
    assert_eq!(r.effect, Effect::Confirmed);
    let _ = fs::remove_dir_all(&dir);
}

/// Waits on a control and on a text that only the notes window has, with the
/// editor as the focused window and a popup of the notes window.
fn waits_on_the_owner(window: WindowSel) -> [WaitUntil; 2] {
    [
        WaitUntil::Element {
            query: Query {
                text: "Save".into(),
                role: Some("button".into()),
                window: window.clone(),
            },
            present: true,
        },
        WaitUntil::Text {
            contains: "hello world".into(),
            window,
        },
    ]
}

#[test]
fn a_wait_on_the_focused_popup_also_looks_at_the_window_that_owns_it() {
    let (desktop, lim, dir) = limited("owner-inside", Some(&["fakeedit", "fakenotes"]));
    for until in waits_on_the_owner(WindowSel::Focused) {
        assert!(!lim.wait(0, &until, 100).unwrap().met, "{until:?}");
    }
    desktop.own(EDITOR_ID, NOTES_ID);
    for until in waits_on_the_owner(WindowSel::Focused) {
        assert!(lim.wait(0, &until, 100).unwrap().met, "{until:?}");
        let r = one(
            &lim,
            Step::WaitFor {
                until,
                timeout_ms: 100,
            },
        );
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    }
    // The popup itself is still looked at, and a window that is named is
    // looked at alone.
    let count = WaitUntil::Text {
        contains: "count: 0".into(),
        window: WindowSel::Focused,
    };
    assert!(lim.wait(0, &count, 100).unwrap().met);
    for until in waits_on_the_owner(WindowSel::Id(EDITOR_ID)) {
        assert!(!lim.wait(0, &until, 100).unwrap().met, "{until:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn gone_means_gone_from_the_popup_and_from_the_window_that_owns_it() {
    let (desktop, lim, dir) = limited("owner-gone", Some(&["fakeedit", "fakenotes"]));
    desktop.own(EDITOR_ID, NOTES_ID);
    let gone = |text: &str| WaitUntil::Element {
        query: Query {
            text: text.into(),
            role: Some("button".into()),
            window: WindowSel::Focused,
        },
        present: false,
    };
    assert!(
        !lim.wait(0, &gone("Save"), 100).unwrap().met,
        "in the owner"
    );
    assert!(!lim.wait(0, &gone("Add"), 100).unwrap().met, "in the popup");
    assert!(lim.wait(0, &gone("Zebra"), 100).unwrap().met);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_owner_outside_the_limit_is_not_looked_at_or_named() {
    let (desktop, lim, dir) = limited("owner-outside", Some(&["fakeedit"]));
    desktop.own(EDITOR_ID, NOTES_ID);
    assert_eq!(lim.owner_of(EDITOR_ID), None);
    for until in waits_on_the_owner(WindowSel::Focused) {
        let r = lim.wait(0, &until, 100).unwrap();
        assert!(!r.met, "{until:?}");
        no_notes(&serde_json::to_string(&r).unwrap());
        let r = one(
            &lim,
            Step::WaitFor {
                until,
                timeout_ms: 100,
            },
        );
        assert_eq!(r.error, Some(ErrorCode::Timeout), "{r:?}");
        no_notes(&r.detail);
    }
    // Inside the limit the owner is told, and with no limit too.
    let (desktop, both, second) = limited("owner-told", Some(&["fakeedit", "fakenotes"]));
    desktop.own(EDITOR_ID, NOTES_ID);
    assert_eq!(both.owner_of(EDITOR_ID), Some(NOTES_ID));
    let (desktop, free, third) = limited("owner-free", None);
    desktop.own(EDITOR_ID, NOTES_ID);
    assert_eq!(free.owner_of(EDITOR_ID), Some(NOTES_ID));
    for dir in [dir, second, third] {
        let _ = fs::remove_dir_all(&dir);
    }
}

/// A popup that is not in the window list.
const BUBBLE_ID: u64 = 0x2001;

#[test]
fn a_wait_behind_an_unlisted_popup_looks_at_the_window_that_owns_it() {
    let (desktop, lim, dir) = limited("bubble-inside", Some(&["fakenotes"]));
    desktop.cover(BUBBLE_ID);
    for until in waits_on_the_owner(WindowSel::Focused) {
        assert!(!lim.wait(0, &until, 100).unwrap().met, "nobody owns it");
    }
    desktop.own(BUBBLE_ID, NOTES_ID);
    for until in waits_on_the_owner(WindowSel::Focused) {
        assert!(lim.wait(0, &until, 100).unwrap().met, "{until:?}");
        let r = one(
            &lim,
            Step::WaitFor {
                until,
                timeout_ms: 100,
            },
        );
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    }
    let gone = |text: &str| WaitUntil::Element {
        query: Query {
            text: text.into(),
            role: Some("button".into()),
            window: WindowSel::Focused,
        },
        present: false,
    };
    assert!(!lim.wait(0, &gone("Save"), 100).unwrap().met);
    assert!(lim.wait(0, &gone("Zebra"), 100).unwrap().met);
    // Only the waits look past the popup.
    out_of_scope(lim.see(&WindowSel::Focused, &see_all()));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_unlisted_popup_of_a_window_outside_the_limit_reveals_nothing() {
    let (desktop, lim, dir) = limited("bubble-outside", Some(&["fakeedit"]));
    desktop.cover(BUBBLE_ID);
    desktop.own(BUBBLE_ID, NOTES_ID);
    let nothing = |text: &str| {
        no_notes(text);
        for id in [BUBBLE_ID, NOTES_ID] {
            assert!(!text.contains(&hex_id(id)), "{text}");
            assert!(!text.contains(&id.to_string()), "{text}");
        }
    };
    assert_eq!(lim.owner_of(BUBBLE_ID), None);
    for until in waits_on_the_owner(WindowSel::Focused) {
        let r = lim.wait(0, &until, 100).unwrap();
        assert!(!r.met, "{until:?}");
        nothing(&serde_json::to_string(&r).unwrap());
        let r = one(
            &lim,
            Step::WaitFor {
                until,
                timeout_ms: 100,
            },
        );
        assert_eq!(r.error, Some(ErrorCode::Timeout), "{r:?}");
        nothing(&r.step);
        nothing(&r.detail);
    }
    nothing(&out_of_scope(lim.see(&WindowSel::Focused, &see_all())));
    let _ = fs::remove_dir_all(&dir);
}

fn button(text: &str, present: bool) -> WaitUntil {
    WaitUntil::Element {
        query: Query {
            text: text.into(),
            role: Some("button".into()),
            window: WindowSel::Focused,
        },
        present,
    }
}

#[test]
fn a_wait_looks_at_every_window_up_the_owner_chain() {
    let (desktop, lim, dir) = limited("chain", Some(&["fakeedit", "fakenotes"]));
    // The editor owns the notes window as its dialog, which owns a box.
    desktop.cover(BUBBLE_ID);
    desktop.own(BUBBLE_ID, NOTES_ID);
    desktop.own(NOTES_ID, EDITOR_ID);
    let met = |until: WaitUntil| lim.wait(0, &until, 100).unwrap().met;
    assert!(met(button("Save", true)), "in the dialog");
    assert!(met(button("Add", true)), "in the main window");
    assert!(!met(button("Save", false)), "still in the dialog");
    assert!(!met(button("Add", false)), "still in the main window");
    assert!(met(button("Zebra", false)));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_front_window_the_limit_shows_is_looked_at_though_the_list_marks_none() {
    let (desktop, lim, dir) = limited("front-late", Some(&["fakeedit", "fakenotes"]));
    // The focus came back to the notes window after the list was taken.
    desktop.cover(NOTES_ID);
    desktop.own(NOTES_ID, EDITOR_ID);
    assert!(lim.windows().unwrap().iter().all(|w| !w.focused));
    let met = |until: WaitUntil| lim.wait(0, &until, 100).unwrap().met;
    assert!(met(button("Save", true)), "in the front window");
    assert!(!met(button("Save", false)), "still in the front window");
    assert!(met(button("Add", true)), "in its owner");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_owner_the_limit_does_not_show_is_passed_over_without_a_word() {
    const MIDDLE_ID: u64 = 0x3001;
    for listed in [false, true] {
        let name = format!("chain-middle-{listed}");
        let (desktop, lim, dir) = limited(&name, Some(&["fakeedit", "fakenotes"]));
        if listed {
            desktop.reuse(MIDDLE_ID, "secretapp");
        }
        desktop.own(EDITOR_ID, MIDDLE_ID);
        desktop.own(MIDDLE_ID, NOTES_ID);
        assert_eq!(lim.owner_of(EDITOR_ID), None);
        let nothing = |text: &str| {
            for hidden in ["secretapp", &hex_id(MIDDLE_ID), &MIDDLE_ID.to_string()] {
                assert!(!text.contains(hidden), "{hidden} in: {text}");
            }
        };
        for (text, met) in [("Save", true), ("Zebra", false)] {
            let r = lim.wait(0, &button(text, true), 100).unwrap();
            assert_eq!(r.met, met, "{text}, middle listed: {listed}");
            nothing(&serde_json::to_string(&r).unwrap());
            let r = one(
                &lim,
                Step::WaitFor {
                    until: button(text, true),
                    timeout_ms: 100,
                },
            );
            assert_eq!(r.effect == Effect::Confirmed, met, "{r:?}");
            nothing(&serde_json::to_string(&r).unwrap());
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_front_window_is_told_only_when_it_is_listed_and_inside_the_limit() {
    let (desktop, lim, dir) = limited("front", Some(&["fakeedit"]));
    assert_eq!(lim.front(), Some(EDITOR_ID));
    focus_notes(&desktop);
    assert_eq!(lim.front(), None, "another app");
    desktop.own(BUBBLE_ID, EDITOR_ID);
    desktop.cover(BUBBLE_ID);
    assert_eq!(lim.front(), None, "not in the list");
    let (desktop, free, second) = limited("front-free", None);
    desktop.cover(BUBBLE_ID);
    assert_eq!(free.front(), Some(BUBBLE_ID));
    for dir in [dir, second] {
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn rule_5_changes_outside_the_limit_are_left_out() {
    let (desktop, lim, dir) = limited("changes", Some(&["fakeedit"]));
    lim.see(&WindowSel::Id(EDITOR_ID), &see_all()).unwrap();
    desktop.act(
        &[
            Step::Set {
                target: "e11".into(),
                text: "draft".into(),
            },
            invoke("e1"),
            invoke("e12"),
            Step::Focus {
                window: WindowSel::Id(NOTES_ID),
            },
            Step::Open {
                target: "fakeedit".into(),
            },
        ],
        true,
    );
    let (raw, seq) = lim.changes_raw(0);
    assert_eq!(raw.len(), 5);
    let allowed = lim.allowed();
    let kept: Vec<u64> = raw
        .iter()
        .filter(|c| lim.keeps(&allowed, c))
        .map(|c| c.seq)
        .collect();
    // The count in the editor, and the new editor window.
    assert_eq!(kept, [2, 5]);
    let (filtered, same_seq) = lim.changes_since(0);
    assert_eq!(same_seq, seq);
    assert_eq!(filtered.iter().map(|c| c.seq).collect::<Vec<_>>(), [2, 5]);
    no_notes(&serde_json::to_string(&filtered).unwrap());
    // A change of no window is kept.
    let note = Change {
        seq: 9,
        t_ms: 0,
        window: 0,
        kind: ChangeKind::Note { text: "n".into() },
    };
    assert!(lim.keeps(&allowed, &note));
    // A window-level change goes by the app it carries.
    let opened = |app: &str| Change {
        seq: 10,
        t_ms: 0,
        window: 0x7777,
        kind: ChangeKind::WindowOpened {
            title: "t".into(),
            app: app.into(),
        },
    };
    assert!(lim.keeps(&allowed, &opened("fakeedit")));
    assert!(!lim.keeps(&allowed, &opened("fakenotes")));
    // An element change of a window never seen is left out.
    let unknown = Change {
        seq: 11,
        t_ms: 0,
        window: 0x8888,
        kind: ChangeKind::WindowMinimized,
    };
    assert!(!lim.keeps(&allowed, &unknown));
    // `act` lists only the step changes inside the limit.
    let results = lim.act(&[invoke("e1")], true);
    assert_eq!(results[0].changes.len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn with_no_limit_pictures_are_the_engines_own() {
    let (desktop, lim, dir) = limited("look-none", None);
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    for target in [
        LookTarget::Screen,
        LookTarget::Region(Rect::new(0, 0, 10, 10)),
        LookTarget::Region(Rect::new(960, 130, 20, 20)),
        LookTarget::Window(WindowSel::Focused),
        LookTarget::Window(WindowSel::Id(NOTES_ID)),
        LookTarget::Element("e1".into()),
        LookTarget::Element("e12".into()),
    ] {
        assert_eq!(
            lim.look(&target, 64),
            desktop.look(&target, 64),
            "{target:?}"
        );
        assert_eq!(
            lim.look_marked(&target, 64),
            desktop.look_marked(&target, 64)
        );
    }
    let refs = ["e1".to_string(), "e12".to_string()];
    assert_eq!(
        lim.colors(&WindowSel::Focused, &refs),
        desktop.colors(&WindowSel::Focused, &refs)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_6_a_picture_under_a_limit_is_of_one_allowed_window_alone() {
    let (desktop, lim, dir) = limited("look", Some(&["fakeedit"]));
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    lim.see(&WindowSel::Id(NOTES_ID), &see_all()).ok();
    // The window, an element of it, a region inside it: each from the
    // capture of that window, never from the screen.
    for (target, part) in [
        (
            LookTarget::Window(WindowSel::Focused),
            LookTarget::Window(WindowSel::Id(EDITOR_ID)),
        ),
        (
            LookTarget::Window(WindowSel::Title("editor".into())),
            LookTarget::Window(WindowSel::Id(EDITOR_ID)),
        ),
        (
            LookTarget::Element("e1".into()),
            LookTarget::Element("e1".into()),
        ),
        (
            LookTarget::Region(Rect::new(200, 200, 50, 50)),
            LookTarget::Region(Rect::new(200, 200, 50, 50)),
        ),
    ] {
        let look = lim.look(&target, 64).unwrap();
        let alone = desktop.look_window_only(EDITOR_ID, &part, 64).unwrap();
        assert_eq!(look, alone, "{target:?}");
        assert_ne!(look.png, desktop.look(&target, 64).unwrap().png);
    }
    assert_eq!(
        lim.look(&LookTarget::Element("e1".into()), 64)
            .unwrap()
            .rect,
        Rect::new(120, 150, 80, 30)
    );
    assert_eq!(
        lim.look(&LookTarget::Window(WindowSel::Focused), 64)
            .unwrap()
            .rect,
        Rect::new(100, 100, 800, 600)
    );
    // The screen, every window, another app's window or element, and a
    // region that is not wholly inside an allowed window.
    for target in [
        LookTarget::Screen,
        LookTarget::Window(WindowSel::All),
        LookTarget::Window(WindowSel::Id(NOTES_ID)),
        LookTarget::Window(WindowSel::Title("Notes".into())),
        LookTarget::Element("e12".into()),
        LookTarget::Element("e999".into()),
        LookTarget::Region(Rect::new(0, 0, 10, 10)),
        LookTarget::Region(Rect::new(850, 150, 120, 10)),
        LookTarget::Region(Rect::new(960, 130, 20, 20)),
        LookTarget::Region(Rect::new(90, 90, 900, 700)),
    ] {
        let message = out_of_scope(lim.look(&target, 64));
        assert!(
            message.contains("only the person at the PC can widen the limit"),
            "{message}"
        );
        no_notes(&message);
        out_of_scope(lim.look_marked(&target, 64));
    }
    // The fake desktop draws no marks: refused, as on a system without
    // window capture.
    let message = out_of_scope(lim.look_marked(&LookTarget::Window(WindowSel::Focused), 64));
    assert!(
        message.contains("not available on this system"),
        "{message}"
    );
    // Colours: of the allowed window only, read from its capture; refs of
    // another window get no entry.
    let refs = ["e1".to_string(), "e12".to_string(), "e2".to_string()];
    let colors = lim.colors(&WindowSel::Focused, &refs).unwrap();
    assert_eq!(
        colors.iter().map(|c| c.r.as_str()).collect::<Vec<_>>(),
        ["e1", "e2"]
    );
    assert_eq!(
        colors,
        desktop
            .colors_window_only(EDITOR_ID, &["e1".to_string(), "e2".to_string()])
            .unwrap()
    );
    out_of_scope(lim.colors(&WindowSel::Id(NOTES_ID), &refs));
    // With the focus outside the limit, `focused` is refused.
    focus_notes(&desktop);
    out_of_scope(lim.look(&LookTarget::Window(WindowSel::Focused), 64));
    out_of_scope(lim.colors(&WindowSel::Focused, &refs));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_6_a_region_inside_two_allowed_windows_is_refused() {
    let (desktop, lim, dir) = limited("look-two", Some(&["fakeedit"]));
    // A second editor window at 300,200 640x400, over the first.
    desktop.act(
        &[Step::Open {
            target: "fakeedit".into(),
        }],
        true,
    );
    out_of_scope(lim.look(&LookTarget::Region(Rect::new(350, 250, 20, 20)), 64));
    // A region in the first editor alone is fine.
    let look = lim
        .look(&LookTarget::Region(Rect::new(120, 120, 20, 20)), 64)
        .unwrap();
    assert_eq!(look.rect, Rect::new(120, 120, 20, 20));
    let _ = fs::remove_dir_all(&dir);
}

/// The fake desktop without a capture of one window alone, as on a system
/// that has none.
struct NoWindowCapture(Arc<FakeDesktop>);

impl Desktop for NoWindowCapture {
    fn status(&self) -> Status {
        self.0.status()
    }
    fn windows(&self) -> Result<Vec<WindowInfo>> {
        self.0.windows()
    }
    fn owner_of(&self, window: u64) -> Option<u64> {
        self.0.owner_of(window)
    }
    fn front(&self) -> Option<u64> {
        self.0.front()
    }
    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        self.0.see(window, opts)
    }
    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        self.0.find(query, max)
    }
    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.0.act(steps, stop_on_error)
    }
    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        self.0.changes_since(since)
    }
    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        self.0.wait(since, until, timeout_ms)
    }
    fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        self.0.look(target, max_px)
    }
    fn colors(&self, window: &WindowSel, refs: &[String]) -> Result<Vec<ElementColors>> {
        self.0.colors(window, refs)
    }
    fn stop(&self, reason: &str) {
        self.0.stop(reason)
    }
}

#[test]
fn the_end_of_the_host_reaches_the_engine_behind_the_limit() {
    let (desktop, lim, dir) = limited("ends", None);
    lim.end_input(Duration::from_secs(12));
    assert_eq!(desktop.input_ended(), Some(Duration::from_secs(12)));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn an_engine_that_cannot_ask_on_the_way_neither_drags_nor_holds_under_a_limit() {
    let dir = scratch("cannot-ask");
    write_limit(&dir, Some(&set(&["fakeedit"])), SystemTime::now()).unwrap();
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    // That wrapper has nothing but what a backend must have.
    let engine = Arc::new(NoWindowCapture(Arc::new(FakeDesktop::new())));
    let lim = Limited::new(engine, store, false);
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    // Nor does it send any other real input.
    let steps = || {
        [
            drag(on("e1"), &[], at(700, 600)),
            hold(20),
            click_at(700, 600),
            Step::Key { chord: "a".into() },
        ]
    };
    for step in steps() {
        let r = one(&lim, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Unsupported)),
            "{r:?}"
        );
    }
    lim.store.save(None).unwrap();
    for step in steps() {
        assert_eq!(one(&lim, step).error, None);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule_6_without_window_capture_pictures_are_refused_under_a_limit() {
    let dir = scratch("look-none-capture");
    write_limit(&dir, Some(&set(&["fakeedit"])), SystemTime::now()).unwrap();
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let lim = Limited::new(
        Arc::new(NoWindowCapture(Arc::new(FakeDesktop::new()))),
        store,
        false,
    );
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    for target in [
        LookTarget::Window(WindowSel::Focused),
        LookTarget::Element("e1".into()),
        LookTarget::Region(Rect::new(200, 200, 50, 50)),
        LookTarget::Screen,
    ] {
        let message = out_of_scope(lim.look(&target, 64));
        assert!(message.contains("look"), "{message}");
        out_of_scope(lim.look_marked(&target, 64));
    }
    let message = out_of_scope(lim.look(&LookTarget::Window(WindowSel::Focused), 64));
    assert!(
        message.contains("not available on this system"),
        "{message}"
    );
    let message = out_of_scope(lim.colors(&WindowSel::Focused, &["e1".to_string()]));
    assert!(
        message.contains("not available on this system"),
        "{message}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_limit_file_allows_nothing() {
    let (_, lim, dir) = limited("broken", Some(&["fakeedit"]));
    fs::write(dir.join(LIMIT_FILE), "{ not a limit").unwrap();
    lim.store.reload();
    assert!(lim.windows().unwrap().is_empty());
    let message = out_of_scope(lim.see(&WindowSel::Focused, &see_all()));
    assert!(message.contains("cannot be read"), "{message}");
    refused_out_of_scope(&one(&lim, invoke("e1")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_engines_own_door_is_limited_too() {
    let (desktop, lim, dir) = limited("door", Some(&["fakeedit"]));
    desktop.act(
        &[Step::Set {
            target: "e11".into(),
            text: "draft".into(),
        }],
        true,
    );
    let audit = Mutex::new(Audit::off());
    let ask = |params: Value| crate::remote::serve(lim.as_ref(), &audit, &params, &|| false);
    let v = ask(json!({ "op": "windows" }));
    assert_eq!(v["ok"].as_array().unwrap().len(), 1);
    let v = ask(
        json!({ "op": "see", "window": WindowSel::Id(NOTES_ID), "opts": SeeOptions::default() }),
    );
    assert_eq!(v["err"]["code"], "out_of_scope");
    let v = ask(json!({ "op": "changes", "since": 0 }));
    assert_eq!(v["ok"]["changes"], json!([]));
    let v = ask(json!({ "op": "act", "steps": [invoke("e12")], "stop_on_error": true }));
    assert_eq!(v["ok"][0]["error"], "out_of_scope");
    let v = ask(json!({ "op": "look", "target": LookTarget::Screen, "max_px": 64 }));
    assert_eq!(v["err"]["code"], "out_of_scope");
    no_notes(&v.to_string());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn no_step_runs_while_the_question_is_open() {
    for apps in [None, Some(&["fakeedit"][..])] {
        let (_, lim, dir) = limited("gate", apps);
        lim.see(&WindowSel::Id(EDITOR_ID), &see_all()).unwrap();
        let open = lim.store.asking();
        let results = lim.act(&[invoke("e1"), Step::Wait { ms: 1 }], false);
        assert_eq!(results[0].effect, Effect::Refused, "{:?}", results[0]);
        assert_eq!(results[0].error, Some(ErrorCode::Refused));
        assert!(results[0].detail.contains("question"), "{:?}", results[0]);
        assert_eq!(results[0].route, "none");
        drop(open);
        let results = lim.act(&[invoke("e1")], true);
        assert_eq!(results[0].effect, Effect::Confirmed, "{:?}", results[0]);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_question_waits_for_a_running_step_and_is_open_while_asked() {
    let (desktop, lim, dir) = limited("gate-order", Some(&["fakeedit"]));
    let store = lim.store.clone();
    // The box does not open while a step holds the gate.
    let running = store.acting().expect("no question is open");
    let asked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (flag, other) = (asked.clone(), store.clone());
    let asker = std::thread::spawn(move || {
        let _open = other.asking();
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    std::thread::sleep(Duration::from_millis(120));
    assert!(!asked.load(std::sync::atomic::Ordering::SeqCst));
    drop(running);
    asker.join().unwrap();
    assert!(asked.load(std::sync::atomic::Ordering::SeqCst));
    // While the person is asked, a step gets no gate.
    let blocked = std::cell::Cell::new(false);
    let ask = |_: &str, _: &str| {
        blocked.set(store.acting().is_none());
        Ok(false)
    };
    let v = answer(
        &store,
        desktop.as_ref(),
        &json!({ "off": true }),
        &ask,
        None,
    );
    assert_eq!(v["isError"], true, "{v}");
    assert!(blocked.get(), "a step could run while the box was open");
    assert!(store.acting().is_some());
    let _ = fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------- the watcher

/// Counts what a watcher is told: which steps begin, and how each ends.
#[derive(Default)]
struct Told(Mutex<Vec<String>>);

impl StepWatcher for Told {
    fn begins(&self, notice: &StepNotice) {
        self.0.lock().unwrap().push(echo(&notice.step));
    }
    fn ends(&self, result: &StepResult) {
        self.0.lock().unwrap().push(format!("{:?}", result.effect));
    }
}

#[test]
fn a_watcher_hears_once_of_every_step_under_a_limit() {
    let (desktop, limited, dir) = limited("told", Some(&["fakeedit"]));
    limited.see(&WindowSel::Focused, &see_all()).unwrap();
    let told = Arc::new(Told::default());
    assert!(desktop.watch_steps(Some(told.clone())));
    limited.tell(told.clone());
    let heard = |steps: &[Step], stop_on_error: bool| {
        limited.act(steps, stop_on_error);
        std::mem::take(&mut *told.0.lock().unwrap())
    };
    // Through the engine: told by the engine alone.
    assert_eq!(heard(&[invoke("e1")], true), ["invoke e1", "Confirmed"]);
    assert_eq!(heard(&[click_at(160, 165)], true).len(), 2);
    // Refused here: the engine never sees it. The step after it is skipped,
    // which is no end.
    assert_eq!(heard(&[invoke("e12"), invoke("e1")], true), ["Refused"]);
    assert_eq!(heard(&[click_at(960, 560)], true), ["Refused"]);
    // A wait runs here.
    let wait = Step::WaitFor {
        until: WaitUntil::Window {
            title_contains: "Fake Editor".into(),
            present: true,
        },
        timeout_ms: 100,
    };
    let told_of_wait = heard(&[wait], true);
    assert_eq!(told_of_wait.len(), 2, "{told_of_wait:?}");
    assert_eq!(told_of_wait[1], "Confirmed");
    // One that can never be met does not begin, as in the engine.
    let never = Step::WaitFor {
        until: WaitUntil::Text {
            contains: String::new(),
            window: WindowSel::Focused,
        },
        timeout_ms: 100,
    };
    assert_eq!(heard(&[never], true), ["Refused"]);
    // Too many steps: none begins and each one ends.
    let many = vec![invoke("e1"); MAX_STEPS + 1];
    assert_eq!(heard(&many, true), vec!["Refused"; MAX_STEPS + 1]);
    // While a question is open nothing runs, and that is told too.
    let closed = limited.store.asking();
    assert_eq!(heard(&[invoke("e1")], true), ["Refused"]);
    drop(closed);
    let _ = fs::remove_dir_all(&dir);
}

/// The steps for a whole window, a paste and a program that opens by name.
#[test]
fn a_watcher_hears_once_of_the_steps_that_name_no_control_and_never_the_pasted_text() {
    let (desktop, limited, dir) = limited("told-window", Some(&["fakeedit"]));
    limited.see(&WindowSel::Focused, &see_all()).unwrap();
    let told = Arc::new(Told::default());
    assert!(desktop.watch_steps(Some(told.clone())));
    limited.tell(told.clone());
    let heard = |step: Step| {
        limited.act(&[step], true);
        std::mem::take(&mut *told.0.lock().unwrap())
    };
    let maximize = |id: u64| Step::Arrange {
        window: WindowSel::Id(id),
        to: Arrange::Maximize,
    };
    let menu = |id: u64| Step::Menu {
        window: WindowSel::Id(id),
        path: vec!["No such menu".into()],
    };
    for step in [maximize(EDITOR_ID), menu(EDITOR_ID)] {
        assert_eq!(heard(step.clone()).len(), 2, "{step:?}");
    }
    for step in [maximize(NOTES_ID), menu(NOTES_ID)] {
        assert_eq!(heard(step), ["Refused"]);
    }
    let paste = |into: Option<&str>| Step::Paste {
        text: "s3cret".into(),
        into: into.map(Into::into),
    };
    // The notice has no text at all, not only none that is shown.
    assert_eq!(
        heard(paste(Some("e3"))),
        ["paste <0 chars> into e3", "Confirmed"]
    );
    assert_eq!(heard(paste(Some("e11"))), ["Refused"]);
    let open = |target: &str| Step::Open {
        target: target.into(),
    };
    assert_eq!(heard(open("Fake Player")), ["Refused"]);
    assert_eq!(heard(open("Fake Editor")).len(), 2);
    let _ = fs::remove_dir_all(&dir);
}

/// Narrows the limit while it holds a step up.
struct Narrows(Arc<LimitStore>);

impl StepWatcher for Narrows {
    fn begins(&self, _: &StepNotice) {
        let none = ["fakenotes".to_string()].into();
        self.0.save(Some(&none)).unwrap();
    }
    fn ends(&self, _: &StepResult) {}
}

#[test]
fn a_limit_narrowed_while_the_watcher_waits_holds_for_that_step() {
    let steps = [
        invoke("e1"),
        Step::Set {
            target: "e3".into(),
            text: "x".into(),
        },
        Step::Toggle {
            target: "e4".into(),
            to: None,
        },
        Step::Focus {
            window: WindowSel::Focused,
        },
        click_at(160, 165),
        Step::Key {
            chord: "tab".into(),
        },
        Step::Paste {
            text: "x".into(),
            into: Some("e3".into()),
        },
        Step::Paste {
            text: "x".into(),
            into: None,
        },
        Step::Arrange {
            window: WindowSel::Focused,
            to: Arrange::Maximize,
        },
        Step::Menu {
            window: WindowSel::Focused,
            path: vec!["File".into(), "Save".into()],
        },
        Step::Open {
            target: "Fake Editor".into(),
        },
    ];
    for (i, step) in steps.iter().enumerate() {
        let (desktop, limited, dir) = limited(&format!("narrowed-{i}"), Some(&["fakeedit"]));
        limited.see(&WindowSel::Focused, &see_all()).unwrap();
        desktop.watch_steps(Some(Arc::new(Narrows(limited.store.clone()))));
        let results = limited.act(std::slice::from_ref(step), true);
        assert_eq!(
            (results[0].effect, results[0].error),
            (Effect::Refused, Some(ErrorCode::OutOfScope)),
            "{step:?}: {}",
            results[0].detail
        );
        assert!(results[0].changes.is_empty(), "{step:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_first_limit_set_while_the_watcher_waits_holds_for_that_step() {
    for (i, step) in [invoke("e1"), click_at(160, 165)].into_iter().enumerate() {
        let (desktop, limited, dir) = limited(&format!("first-{i}"), None);
        limited.see(&WindowSel::Focused, &see_all()).unwrap();
        desktop.watch_steps(Some(Arc::new(Narrows(limited.store.clone()))));
        let results = limited.act(&[step.clone(), invoke("e1")], true);
        refused_out_of_scope(&results[0]);
        assert!(results[0].changes.is_empty(), "{step:?}");
        assert_eq!(results[1].effect, Effect::Skipped, "{step:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}

/// "Fake" is in the titles of a window outside the new limit, which the step
/// has picked, and of one inside it.
#[test]
fn a_first_limit_counts_for_the_window_a_focus_has_picked() {
    for (i, sel) in [WindowSel::Title("Fake".into()), WindowSel::Focused]
        .into_iter()
        .enumerate()
    {
        let (desktop, lim, dir) = limited(&format!("first-focus-{i}"), None);
        desktop.watch_steps(Some(Arc::new(Narrows(lim.store.clone()))));
        let results = lim.act(&[Step::Focus { window: sel }], true);
        refused_out_of_scope(&results[0]);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_first_limit_set_during_a_wait_holds_for_the_rest_of_the_batch() {
    let (desktop, lim, dir) = limited("first-wait", None);
    lim.see(&WindowSel::Id(NOTES_ID), &see_all()).unwrap();
    let before = desktop.status().seq;
    let store = lim.store.clone();
    let person = AsAWaitBegins(move || {
        store.save(Some(&set(&["fakeedit"]))).unwrap();
    });
    desktop.watch_steps(Some(Arc::new(person)));
    let steps = [Step::Wait { ms: 1 }, click_at(960, 560), invoke("e12")];
    let results = lim.act(&steps, false);
    assert_eq!(results[0].error, None, "{:?}", results[0]);
    refused_out_of_scope(&results[1]);
    refused_out_of_scope(&results[2]);
    assert_eq!(desktop.status().seq, before, "a step reached the desktop");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_batch_without_a_limit_goes_as_the_engine_would_run_it() {
    let bad = || invoke("e999");
    let text = || Step::Set {
        target: "e3".into(),
        text: "abc".into(),
    };
    let never = Step::WaitFor {
        until: WaitUntil::Window {
            title_contains: "no such window".into(),
            present: true,
        },
        timeout_ms: 60,
    };
    let batches: Vec<(Vec<Step>, bool)> = vec![
        (vec![text(), Step::Wait { ms: 1 }, invoke("e1")], true),
        (vec![invoke("e1"), bad(), invoke("e1"), bad()], true),
        (vec![invoke("e1"), bad(), invoke("e1"), bad()], false),
        (vec![never.clone(), invoke("e1")], true),
        (vec![never, invoke("e1")], false),
        (vec![invoke("e1"); MAX_STEPS], true),
        (vec![invoke("e1"); MAX_STEPS + 1], true),
        (Vec::new(), true),
    ];
    let said = |results: Vec<StepResult>| -> Vec<_> {
        results
            .into_iter()
            .map(|r| (r.index, r.effect, r.route, r.error, r.changes.len()))
            .collect()
    };
    for (i, (steps, stop_on_error)) in batches.iter().enumerate() {
        for stopped in [false, true] {
            let (behind, lim, dir) = limited(&format!("as-engine-{i}-{stopped}"), None);
            let alone = FakeDesktop::new();
            let (told, heard) = (Arc::new(Told::default()), Arc::new(Told::default()));
            behind.watch_steps(Some(told.clone()));
            lim.tell(told.clone());
            alone.watch_steps(Some(heard.clone()));
            if stopped {
                behind.stop("by the person");
                alone.stop("by the person");
            }
            assert_eq!(
                said(lim.act_raw(steps, *stop_on_error)),
                said(alone.act(steps, *stop_on_error)),
                "batch {i}, stopped: {stopped}"
            );
            assert_eq!(
                *told.0.lock().unwrap(),
                *heard.0.lock().unwrap(),
                "batch {i}, stopped: {stopped}"
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

#[path = "limit_programs_tests.rs"]
mod programs;

/// The pretend desktop, on which this happens once while its windows are
/// listed.
struct WhileListed {
    inner: FakeDesktop,
    happens: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Desktop for WhileListed {
    fn status(&self) -> Status {
        self.inner.status()
    }
    fn windows(&self) -> Result<Vec<WindowInfo>> {
        let list = self.inner.windows();
        if let Some(happens) = self.happens.lock().unwrap().take() {
            happens();
        }
        list
    }
    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        self.inner.see(window, opts)
    }
    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        self.inner.find(query, max)
    }
    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.inner.act(steps, stop_on_error)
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
    fn stop(&self, reason: &str) {
        self.inner.stop(reason)
    }
}

/// That takes an engine a while when a program is slow to tell its windows.
#[test]
fn a_limit_that_changes_while_the_windows_are_listed_counts_for_that_window() {
    let (_, _, dir) = limited("listed", Some(&["fakeedit"]));
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let engine = Arc::new(WhileListed {
        inner: FakeDesktop::new(),
        happens: Mutex::default(),
    });
    let lim = Limited::new(engine.clone(), store.clone(), false);
    assert!(Bounds::window(&lim, EDITOR_ID).is_ok());
    let narrows = move || drop(store.save(Some(&set(&["fakenotes"]))).unwrap());
    *engine.happens.lock().unwrap() = Some(Box::new(narrows));
    out_of_scope(Bounds::window(&lim, EDITOR_ID));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn only_a_ref_right_before_a_name_in_quotes_is_taken_from_a_menu_text() {
    let several = "\"Copy\" fits 2 items in \"Edit\": e30 \"Copy\", e31 \"Copy\"; \
                   what was opened is closed again";
    assert_eq!(named_refs(several), ["e30", "e31"]);
    let disabled = "e27 \"Print...\" is disabled; what was opened is closed again";
    assert_eq!(named_refs(disabled), ["e27"]);
    let in_bar = "e6 \"Tools\" stands in the menu bar itself and has no menu; \
                  in this app it is used with click e6";
    assert_eq!(named_refs(in_bar), ["e6"]);
    // A program gives its items the names it likes, and what is asked for
    // comes from outside too. Neither lets a step at another window's ref.
    let names = "\"e1\" fits 2 items in \"in e2\": e30 \"x e40\", e31 \"e41\"";
    assert_eq!(named_refs(names), ["e30", "e31"]);
    for none in [
        "",
        "e5",
        "the window shows no menu bar",
        "\"at e7\" shows no \"e6\"; it shows \"e8\", \"e9\" (disabled) and 2 more",
        "e28 can close the whole window or end the program, going by its name; \
         to do that on purpose: focus 0x1001, then key alt+f4",
    ] {
        assert!(named_refs(none).is_empty(), "{none}");
    }
}

#[test]
fn a_search_carries_the_mark_of_the_engine_with_and_without_a_limit() {
    let query = |text: &str, window| Query {
        text: text.into(),
        role: None,
        window,
    };
    for (name, apps) in [("mark-none", None), ("mark-limit", Some(&["fakeedit"][..]))] {
        let (desktop, lim, dir) = limited(name, apps);
        let editor = WindowSel::Id(EDITOR_ID);
        // The pretend engine says nothing at first, which is "in part".
        let found = lim.search(&query("Zebra", editor.clone()), 9).unwrap();
        assert_eq!((found.hits.len(), found.in_part), (0, true), "{name}");
        desktop.read_whole(true);
        let found = lim.search(&query("Zebra", editor.clone()), 9).unwrap();
        assert_eq!((found.hits.len(), found.in_part), (0, false), "{name}");
        // `find` gives the same hits.
        let add = query("Add", WindowSel::All);
        let found = lim.search(&add, 9).unwrap();
        assert_eq!(lim.find(&add, 9).unwrap(), found.hits, "{name}");
        assert!(!found.hits.is_empty());
        // The ref of a hit can be used, as one of `find`.
        let ran = lim.act(&[invoke(&found.hits[0].element.r)], true);
        assert_eq!(ran[0].effect, Effect::Confirmed, "{name}");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_search_under_a_limit_is_in_part_when_a_window_was_not_looked_at() {
    let (desktop, lim, dir) = limited("mark-parts", Some(&["fakeedit", "fakenotes"]));
    desktop.read_whole(true);
    let query = Query {
        text: String::new(),
        role: Some("button".into()),
        window: WindowSel::All,
    };
    assert!(!lim.search(&query, 50).unwrap().in_part);
    // The first window has enough hits, so the second is not read.
    let one = lim.search(&query, 1).unwrap();
    assert_eq!((one.hits.len(), one.in_part), (1, true));
    // No window inside the limit: nobody said anything about one.
    write_limit(&dir, Some(&set(&["calculator"])), SystemTime::now()).unwrap();
    lim.store.reload();
    let none = lim.search(&query, 50).unwrap();
    assert_eq!((none.hits.len(), none.in_part), (0, true));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_search_under_a_limit_is_in_part_when_a_window_could_not_be_read() {
    let apps = Some(&["fakeedit", "fakenotes"][..]);
    let (engine, lim, dir) = reading("mark-unread", Reads::new(1), apps);
    engine.desktop.read_whole(true);
    let query = |window| Query {
        text: String::new(),
        role: Some("button".into()),
        window,
    };
    assert!(!lim.search(&query(WindowSel::All), 50).unwrap().in_part);
    *engine.unread.lock().unwrap() = Some(NOTES_ID);
    let found = lim.search(&query(WindowSel::All), 50).unwrap();
    assert!(found.in_part && !found.hits.is_empty());
    // The one window that was asked for: its error is told.
    let notes = query(WindowSel::Id(NOTES_ID));
    assert_eq!(refusal(lim.search(&notes, 50)).0, ErrorCode::Os);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_wait_carries_the_mark_of_the_engine_with_and_without_a_limit() {
    let gone = WaitUntil::Element {
        query: Query {
            text: "Zebra".into(),
            role: None,
            window: WindowSel::Id(EDITOR_ID),
        },
        present: false,
    };
    for (name, apps) in [
        ("wait-mark-none", None),
        ("wait-mark-limit", Some(&["fakeedit"][..])),
    ] {
        let (desktop, lim, dir) = limited(name, apps);
        let waited = lim.wait(0, &gone, 10).unwrap();
        assert!(waited.met && waited.in_part, "{name}");
        desktop.read_whole(true);
        let waited = lim.wait(0, &gone, 10).unwrap();
        assert!(waited.met && !waited.in_part, "{name}");
        let _ = fs::remove_dir_all(&dir);
    }
    // A window outside the limit was not read: nothing says it is whole.
    let (desktop, lim, dir) = limited("wait-mark-outside", Some(&["fakenotes"]));
    desktop.read_whole(true);
    assert!(lim.wait(0, &gone, 10).unwrap().in_part);
    // Nor is anything read for a wait that is not for a control.
    let change = WaitUntil::AnyChange;
    assert!(lim.wait(0, &change, 10).unwrap().in_part);
    let _ = fs::remove_dir_all(&dir);
}

// ------------------------------------------------------ the background route

#[test]
fn a_background_call_is_refused_whole_and_no_step_of_it_runs() {
    let steps = [
        invoke("e1"),
        Step::Wait { ms: 1 },
        Step::Type {
            text: "hunter2".into(),
            into: Some("e6".into()),
        },
    ];
    for (name, apps) in [
        ("bg-none", None),
        ("bg-limit", Some(&["fakeedit"][..])),
        ("bg-other", Some(&["calculator"][..])),
    ] {
        let (desktop, lim, dir) = limited(name, apps);
        let told = Arc::new(Ends::default());
        lim.tell(told.clone());
        let results = lim.act_routed(&steps, false, Choice::Background);
        assert_eq!(results.len(), 3);
        for r in &results {
            assert_eq!(r.effect, Effect::Refused, "{r:?}");
            assert_eq!(r.error, Some(ErrorCode::NeedsForeground), "{r:?}");
            assert_eq!(r.route, "background");
            assert!(r.detail.contains("--foreground"), "{r:?}");
        }
        // Each says what it was, and never the text.
        assert_eq!(results[0].step, "invoke e1");
        assert_eq!(results[2].step, "type <7 chars> into e6");
        assert_eq!(told.0.lock().unwrap().len(), 3, "each end is told once");
        assert_eq!(desktop.status().seq, 0, "{name}: nothing ran");

        // The rest is skipped, as after every refusal.
        let results = lim.act_routed(&steps, true, Choice::Background);
        assert_eq!(results[1].effect, Effect::Skipped);
        assert_eq!(told.0.lock().unwrap().len(), 4, "no end of a skipped one");
        assert_eq!(desktop.status().seq, 0);
        // The person's stop is told before anything else.
        desktop.stop("enough");
        let results = lim.act_routed(&steps, true, Choice::Background);
        assert_eq!(results[0].error, Some(ErrorCode::Stopped));
        assert_eq!(results[0].detail, "enough");
        let _ = fs::remove_dir_all(&dir);
    }
}

/// Notes the end of every step that it is told of.
#[derive(Default)]
struct Ends(Mutex<Vec<StepResult>>);

impl StepWatcher for Ends {
    fn begins(&self, _: &StepNotice) {}
    fn ends(&self, result: &StepResult) {
        self.0.lock().unwrap().push(result.clone());
    }
}

#[test]
fn a_call_for_the_front_or_with_no_word_runs_as_ever() {
    for choice in [Choice::Unsaid, Choice::Front] {
        let (_, routed, dir) = limited("bg-front", Some(&["fakeedit"]));
        routed.see(&WindowSel::Focused, &see_all()).unwrap();
        let mut went = routed.act_routed(&[invoke("e1"), invoke("e11")], true, choice);
        let (_, plain, dir2) = limited("bg-plain", Some(&["fakeedit"]));
        plain.see(&WindowSel::Focused, &see_all()).unwrap();
        let mut as_ever = plain.act(&[invoke("e1"), invoke("e11")], true);
        for r in went.iter_mut().chain(&mut as_ever) {
            r.ms = 0.0;
            r.changes.iter_mut().for_each(|c| c.t_ms = 0);
        }
        assert_eq!(went, as_ever, "{choice:?}");
        assert_eq!(went[0].effect, Effect::Confirmed);
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir2);
    }
}

// ------------------------------------------------------- a text in pages

/// The fake desktop, with an engine behind it that hands out the text of
/// every control without a look, a password too.
pub(crate) struct Reads {
    pub(crate) desktop: Arc<FakeDesktop>,
    /// What was asked for.
    pub(crate) asked: Mutex<Vec<(String, u64)>>,
    /// The way of each call of steps.
    pub(crate) sent: Mutex<Vec<Choice>>,
    /// A window that no search can read.
    unread: Mutex<Option<u64>>,
    /// The app that every window belongs to when it is read, in place of its
    /// own.
    app_now: Mutex<Option<String>>,
    /// Runs while the text is read.
    meanwhile: Box<dyn Fn(&FakeDesktop) + Send + Sync>,
    bytes: usize,
}

impl Reads {
    pub(crate) fn new(bytes: usize) -> Self {
        Self::while_reading(bytes, |_| {})
    }

    fn while_reading(
        bytes: usize,
        meanwhile: impl Fn(&FakeDesktop) + Send + Sync + 'static,
    ) -> Self {
        Self {
            desktop: Arc::new(FakeDesktop::new()),
            asked: Mutex::default(),
            sent: Mutex::default(),
            unread: Mutex::default(),
            app_now: Mutex::default(),
            meanwhile: Box::new(meanwhile),
            bytes,
        }
    }
}

impl Desktop for Reads {
    fn status(&self) -> Status {
        self.desktop.status()
    }
    fn windows(&self) -> Result<Vec<WindowInfo>> {
        self.desktop.windows()
    }
    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let mut snap = self.desktop.see(window, opts)?;
        if let Some(app) = &*self.app_now.lock().unwrap() {
            snap.window.app = app.clone();
        }
        Ok(snap)
    }
    fn read_text(&self, r: &str, from: u64) -> Result<TextPage> {
        self.asked.lock().unwrap().push((r.to_string(), from));
        (self.meanwhile)(&self.desktop);
        Ok(TextPage {
            text: "s".repeat(self.bytes),
            next: Some(from + 1),
            changed: Some(false),
            selected: "some".into(),
            selected_cut: false,
        })
    }
    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        self.desktop.find(query, max)
    }
    fn search(&self, query: &Query, max: usize) -> Result<Found> {
        match (&query.window, *self.unread.lock().unwrap()) {
            (WindowSel::Id(id), Some(unread)) if *id == unread => {
                Err(Error::os("this window cannot be read"))
            }
            _ => self.desktop.search(query, max),
        }
    }
    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.desktop.act(steps, stop_on_error)
    }
    fn act_routed(&self, steps: &[Step], stop_on_error: bool, choice: Choice) -> Vec<StepResult> {
        self.sent.lock().unwrap().push(choice);
        self.desktop.act_routed(steps, stop_on_error, choice)
    }
    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        self.desktop.changes_since(since)
    }
    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        self.desktop.wait(since, until, timeout_ms)
    }
    fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        self.desktop.look(target, max_px)
    }
    fn stop(&self, reason: &str) {
        self.desktop.stop(reason)
    }
}

/// This engine behind a limit, with every ref handed out before the limit
/// came.
fn reading(name: &str, engine: Reads, apps: Option<&[&str]>) -> (Arc<Reads>, Limited, PathBuf) {
    let dir = scratch(name);
    let engine = Arc::new(engine);
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let lim = Limited::new(engine.clone(), store, false);
    for window in [EDITOR_ID, NOTES_ID] {
        lim.see(&WindowSel::Id(window), &see_all()).unwrap();
    }
    if let Some(apps) = apps {
        lim.store.save(Some(&set(apps))).unwrap();
    }
    (engine, lim, dir)
}

fn refusal<T: std::fmt::Debug>(r: Result<T>) -> (ErrorCode, String) {
    let e = r.expect_err("a refusal");
    assert!(!e.message.contains('\n'), "{e}");
    (e.code, e.message)
}

#[test]
fn a_page_of_text_comes_through_with_and_without_a_limit() {
    for (name, apps) in [
        ("text-none", None),
        ("text-limit", Some(&["fakenotes"][..])),
    ] {
        let (engine, lim, dir) = reading(name, Reads::new(8192), apps);
        let page = lim.read_text("e11", 7).unwrap();
        assert_eq!((page.text.len(), page.next), (8192, Some(8)));
        assert_eq!(page.selected, "some");
        assert_eq!(*engine.asked.lock().unwrap(), [("e11".to_string(), 7)]);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn no_text_is_read_outside_the_limit_of_a_password_or_after_a_stop() {
    let (engine, lim, dir) = reading("text-no", Reads::new(5), Some(&["fakeedit"]));
    // e11 is in the notes window, e6 is the password field of the editor.
    assert_eq!(refusal(lim.read_text("e11", 0)).0, ErrorCode::OutOfScope);
    let (code, message) = refusal(lim.read_text("e6", 0));
    assert_eq!(code, ErrorCode::Refused);
    assert!(message.contains("password"), "{message}");
    // One nobody was given says nothing about any window.
    assert_eq!(refusal(lim.read_text("e999", 0)).0, ErrorCode::OutOfScope);
    assert!(lim.read_text("e3", 0).is_ok());
    engine.desktop.stop("enough");
    let (code, message) = refusal(lim.read_text("e3", 0));
    assert_eq!((code, message.as_str()), (ErrorCode::Stopped, "enough"));
    assert_eq!(
        engine.asked.lock().unwrap().len(),
        1,
        "only the one that ran"
    );
    let _ = fs::remove_dir_all(&dir);

    let (engine, lim, dir) = reading("text-no-2", Reads::new(5), None);
    assert_eq!(refusal(lim.read_text("e6", 0)).0, ErrorCode::Refused);
    assert_eq!(refusal(lim.read_text("e999", 0)).0, ErrorCode::NotFound);
    assert_eq!(refusal(lim.read_text("p1", 0)).0, ErrorCode::NotFound);
    assert!(engine.asked.lock().unwrap().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_task_reads_no_text_of_its_excluded_window_or_outside_its_apps() {
    use crate::strict::{acting_on, Connection, Tasks};
    let (engine, lim, dir) = reading("text-task", Reads::new(5), None);
    let tasks = Tasks::default();
    let task = tasks.start(Some(NOTES_ID));
    let mut connection = Connection::default();
    let greeting = json!({ "strict": true, "task": task.id() });
    connection.greet(&greeting, Some(&tasks)).unwrap();
    acting_on(&connection, || {
        let (code, message) = refusal(lim.read_text("e11", 0));
        assert_eq!(code, ErrorCode::Refused);
        assert!(message.contains("task"), "{message}");
        assert!(lim.read_text("e3", 0).is_ok());
        task.narrow(set(&["fakenotes"])).unwrap();
        assert_eq!(refusal(lim.read_text("e3", 0)).0, ErrorCode::OutOfScope);
        // Its own window stays closed to it, whatever the list says.
        assert_eq!(refusal(lim.read_text("e11", 0)).0, ErrorCode::Refused);
    });
    assert_eq!(engine.asked.lock().unwrap().len(), 1);
    // Another client of the same host notices nothing.
    assert!(lim.read_text("e11", 0).is_ok());
    assert!(lim.read_text("e3", 0).is_ok());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn no_text_is_asked_for_when_the_window_turns_out_to_be_of_another_app() {
    use crate::strict::{acting_on, Connection, Tasks};
    let (engine, lim, dir) = reading("text-app-limit", Reads::new(5), Some(&["fakeedit"]));
    *engine.app_now.lock().unwrap() = Some("fakenotes".into());
    assert_eq!(refusal(lim.read_text("e3", 0)).0, ErrorCode::OutOfScope);
    assert!(engine.asked.lock().unwrap().is_empty());
    let _ = fs::remove_dir_all(&dir);

    let (engine, lim, dir) = reading("text-app-task", Reads::new(5), None);
    let tasks = Tasks::default();
    let task = tasks.start(None);
    task.narrow(set(&["fakeedit"])).unwrap();
    let mut connection = Connection::default();
    let greeting = json!({ "strict": true, "task": task.id() });
    connection.greet(&greeting, Some(&tasks)).unwrap();
    *engine.app_now.lock().unwrap() = Some("fakenotes".into());
    acting_on(&connection, || {
        assert_eq!(refusal(lim.read_text("e3", 0)).0, ErrorCode::OutOfScope);
    });
    assert!(engine.asked.lock().unwrap().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_task_reads_a_text_in_its_apps_when_only_find_has_met_the_window() {
    use crate::strict::{acting_on, Connection, Tasks};
    let tasks = Tasks::default();
    for (name, app, allowed) in [
        ("text-found", "fakeedit", true),
        ("text-found-other", "fakenotes", false),
    ] {
        let dir = scratch(name);
        let engine = Arc::new(Reads::new(5));
        let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
        let lim = Limited::new(engine.clone(), store, false);
        let add = Query {
            text: "Add".into(),
            role: None,
            window: WindowSel::Id(EDITOR_ID),
        };
        let r = lim.find(&add, 1).unwrap().remove(0).element.r;
        let task = tasks.start(None);
        task.narrow(set(&[app])).unwrap();
        let mut connection = Connection::default();
        let greeting = json!({ "strict": true, "task": task.id() });
        connection.greet(&greeting, Some(&tasks)).unwrap();
        let read = acting_on(&connection, || lim.read_text(&r, 0));
        if allowed {
            assert!(read.is_ok(), "{read:?}");
        } else {
            assert_eq!(refusal(read).0, ErrorCode::OutOfScope);
        }
        assert_eq!(engine.asked.lock().unwrap().len(), usize::from(allowed));
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_task_reads_no_text_in_a_window_whose_app_is_not_known() {
    use crate::strict::{acting_on, Connection, Tasks};
    let (engine, lim, dir) = reading("text-app-unknown", Reads::new(5), None);
    // A window that is in no list.
    lim.note_refs(0x9999, [&"e3".to_string()]);
    let tasks = Tasks::default();
    let task = tasks.start(None);
    task.narrow(set(&["fakeedit"])).unwrap();
    let mut connection = Connection::default();
    let greeting = json!({ "strict": true, "task": task.id() });
    connection.greet(&greeting, Some(&tasks)).unwrap();
    acting_on(&connection, || {
        assert_eq!(refusal(lim.read_text("e3", 0)).0, ErrorCode::OutOfScope);
    });
    assert!(engine.asked.lock().unwrap().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_text_is_not_handed_out_when_a_stop_or_the_limit_came_while_it_was_read() {
    let stops = Reads::while_reading(5, |desktop| desktop.stop("now"));
    let (_, lim, dir) = reading("text-late-stop", stops, None);
    assert_eq!(refusal(lim.read_text("e3", 0)).0, ErrorCode::Stopped);
    let _ = fs::remove_dir_all(&dir);

    let dir = scratch("text-late-limit");
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let narrower = store.clone();
    let engine = Reads::while_reading(5, move |_| {
        narrower.save(Some(&set(&["fakenotes"]))).unwrap();
    });
    let lim = Limited::new(Arc::new(engine), store, false);
    lim.see(&WindowSel::Id(EDITOR_ID), &see_all()).unwrap();
    assert_eq!(refusal(lim.read_text("e3", 0)).0, ErrorCode::OutOfScope);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_page_that_is_too_long_is_not_handed_out_and_an_engine_without_pages_says_so() {
    let (_, lim, dir) = reading("text-long", Reads::new(8193), None);
    assert_eq!(refusal(lim.read_text("e3", 0)).0, ErrorCode::Os);
    let _ = fs::remove_dir_all(&dir);
    // The pretend desktop reads no pages, as every engine of this version.
    let (_, lim, dir) = limited("text-unknown", Some(&["fakeedit"]));
    lim.see(&WindowSel::Id(EDITOR_ID), &see_all()).unwrap();
    let (code, message) = refusal(lim.read_text("e3", 0));
    assert_eq!(code, ErrorCode::Unsupported);
    assert!(message.contains("on this system"), "{message}");
    let _ = fs::remove_dir_all(&dir);
}
