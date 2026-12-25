//! Tests of the app limit: the installed programs, `open` by a display name,
//! and `paste`, on the fake desktop.

use super::*;
use crate::fake::Copied;
use std::sync::atomic::{AtomicUsize, Ordering};

fn open(target: &str) -> Step {
    Step::Open {
        target: target.into(),
    }
}

fn paste(text: &str, into: Option<&str>) -> Step {
    Step::Paste {
        text: text.into(),
        into: into.map(String::from),
    }
}

/// The apps of the windows that opened since the fake desktop started.
fn opened(desktop: &FakeDesktop) -> Vec<String> {
    let (changes, _) = desktop.changes_since(0);
    let app = |change: Change| match change.kind {
        ChangeKind::WindowOpened { app, .. } => Some(app),
        _ => None,
    };
    changes.into_iter().filter_map(app).collect()
}

fn value(desktop: &FakeDesktop, window: u64, r: &str) -> Option<String> {
    let snap = desktop.see(&WindowSel::Id(window), &see_all()).unwrap();
    snap.elements.into_iter().find(|e| e.r == r)?.value
}

/// The fake desktop with an `open` that always ends with this error, and a
/// count of how often the installed programs were listed. The first `late`
/// lists take too long.
struct Opens {
    inner: FakeDesktop,
    error: ErrorCode,
    listed: AtomicUsize,
    late: usize,
    /// Installed besides those of the fake desktop.
    more: Vec<Program>,
}

impl Desktop for Opens {
    fn status(&self) -> Status {
        self.inner.status()
    }
    fn windows(&self) -> Result<Vec<WindowInfo>> {
        self.inner.windows()
    }
    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        self.inner.see(window, opts)
    }
    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        self.inner.find(query, max)
    }
    fn search(&self, query: &Query, max: usize) -> Result<deskhawk_core::Found> {
        self.inner.search(query, max)
    }
    fn act(&self, steps: &[Step], _: bool) -> Vec<StepResult> {
        let failed = |step| not_run(0, step, self.error, "the engine's own words".into());
        steps.iter().map(failed).collect()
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
    fn programs(&self) -> Result<Vec<Program>> {
        if self.listed.fetch_add(1, Ordering::SeqCst) < self.late {
            return Err(Error::timeout("the list is late"));
        }
        let mut programs = self.inner.programs()?;
        programs.extend(self.more.iter().cloned());
        Ok(programs)
    }
    fn open_program(&self, program: &Program, bounds: &dyn Bounds) -> Result<StepResult> {
        self.inner.open_program(program, bounds)
    }
}

/// `target` opened on an engine whose own `open` ends with `error`: the
/// result, and how often the installed programs were listed for it.
fn opened_after(error: ErrorCode, target: &str) -> (StepResult, usize) {
    let engine = Arc::new(Opens {
        inner: FakeDesktop::new(),
        error,
        listed: AtomicUsize::new(0),
        late: 0,
        more: Vec::new(),
    });
    let store = Arc::new(LimitStore::new(None, None));
    let lim = Limited::new(engine.clone(), store, false);
    let result = one(&lim, open(target));
    (result, engine.listed.load(Ordering::SeqCst))
}

// -------------------------------------------------------------- programs

#[test]
fn only_the_programs_inside_the_limit_are_listed() {
    let names = |lim: &Limited| -> Vec<String> {
        let programs = lim.programs().unwrap();
        programs.into_iter().map(|p| p.name).collect()
    };
    let (_, lim, dir) = limited("programs", None);
    assert_eq!(names(&lim).len(), 6);
    lim.store.save(Some(&set(&["fakeedit"]))).unwrap();
    assert_eq!(names(&lim), ["Fake Editor"]);
    // A program that is not known is inside no limit, whatever that names.
    lim.store
        .save(Some(&set(&["fakeedit", "fakenotes", "fakeplayer"])))
        .unwrap();
    assert_eq!(
        names(&lim),
        ["Fake Editor", "Fake Notes", "Fake Player", "Fake Player"]
    );
    fs::write(dir.join(LIMIT_FILE), "{ not a limit").unwrap();
    lim.store.reload();
    assert!(names(&lim).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_list_that_takes_too_long_is_asked_for_once_more() {
    for (late, error) in [(1, false), (2, true)] {
        let engine = Arc::new(Opens {
            inner: FakeDesktop::new(),
            error: ErrorCode::NotFound,
            listed: AtomicUsize::new(0),
            late,
            more: Vec::new(),
        });
        let store = Arc::new(LimitStore::new(None, None));
        let lim = Limited::new(engine.clone(), store, false);
        let v = crate::apps::answer(&lim, &json!({}));
        assert_eq!(v["isError"], error);
        assert_eq!(engine.listed.load(Ordering::SeqCst), 2);
    }
}

#[test]
fn a_program_opens_by_its_display_name_or_its_id() {
    let (desktop, lim, dir) = limited("open-name", None);
    for name in ["Fake Editor", "fake editor", "fake/player-2"] {
        let r = one(&lim, open(name));
        assert_eq!(r.effect, Effect::Confirmed, "{name}: {r:?}");
        assert_eq!(r.route, "shell");
    }
    assert_eq!(opened(&desktop), ["fakeedit", "fakeedit", "fakeplayer"]);
    // A program that is not known opens where there is no limit.
    assert_eq!(one(&lim, open("Fake Web App")).effect, Effect::Confirmed);
    // Nothing of that name: the answer says that both ways were tried.
    let (r, _) = opened_after(ErrorCode::NotFound, "Fake Edit");
    assert_eq!(r.error, Some(ErrorCode::NotFound));
    assert_eq!(
        r.detail,
        "the engine's own words; no installed program has this name"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// On macOS every id is a path, and on Windows some are.
#[test]
fn an_id_opens_as_a_reply_shows_it() {
    let ids = [
        "/Applications/Fake\u{200C}Notes.app",
        "C:\\Tools\\Fake\u{200F}Notes.exe",
        "/Applications/Fake\u{200C}Notes.APP",
        "C:\\Tools\\Fake\u{200F}Notes.EXE",
        "fake/web\u{200D}2",
    ];
    for id in ids {
        let engine = Arc::new(Opens {
            inner: FakeDesktop::new(),
            error: ErrorCode::NotFound,
            listed: AtomicUsize::new(0),
            late: 0,
            // A second one of the name, so that its id is shown.
            more: vec![Program {
                name: "Fake Notes".into(),
                app: "fakenotes".into(),
                id: id.into(),
            }],
        });
        let store = Arc::new(LimitStore::new(None, None));
        let lim = Limited::new(engine.clone(), store, false);
        let listed = crate::apps::answer(&lim, &json!({ "text": "fake notes" }));
        let text = listed["content"][0]["text"].as_str().unwrap();
        let shown = text.lines().last().unwrap().split_once(" id ").unwrap().1;
        assert_ne!(shown, id);
        for target in [shown.to_string(), format!("\"{shown}\"")] {
            let r = one(&lim, open(&target));
            assert_eq!(r.effect, Effect::Confirmed, "{target}: {r:?}");
        }
        assert_eq!(opened(&engine.inner), ["fakenotes", "fakenotes"]);
    }
}

/// The fake desktop with this program too, and an `open` that ends with this
/// error, under a limit of `apps`.
fn with_program(
    folder: &str,
    error: ErrorCode,
    (name, app, id): (&str, &str, &str),
    apps: Option<&[&str]>,
) -> (Arc<Opens>, Limited, PathBuf) {
    let dir = scratch(folder);
    if let Some(apps) = apps {
        write_limit(&dir, Some(&set(apps)), SystemTime::now()).unwrap();
    }
    let engine = Arc::new(Opens {
        inner: FakeDesktop::new(),
        error,
        listed: AtomicUsize::new(0),
        late: 0,
        more: vec![Program {
            name: name.into(),
            app: app.into(),
            id: id.into(),
        }],
    });
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let lim = Limited::new(engine.clone(), store, false);
    (engine, lim, dir)
}

#[test]
fn a_path_is_looked_up_only_when_nothing_is_there() {
    let code = "/Applications/Visual Studio Code.app";
    // The limit says no to the path, with a space in it or without one. The
    // program opens by its name.
    for path in [code, "/Applications/VSCode.app"] {
        let program = ("Visual Studio Code", "code", path);
        let (engine, lim, dir) =
            with_program("open-path", ErrorCode::NotFound, program, Some(&["code"]));
        for target in [path.to_string(), format!("\" {path}\"")] {
            refused_out_of_scope(&one(&lim, open(&target)));
        }
        assert_eq!(engine.listed.load(Ordering::SeqCst), 0);
        assert!(opened(&engine.inner).is_empty());
        let r = one(&lim, open("Visual Studio Code"));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        let _ = fs::remove_dir_all(&dir);
    }
    // The engine says no, for this path or for one that a reply shows alike.
    // Nothing is tried a second time.
    for id in [code, "/Applications/Visual\u{200C}Studio Code.app"] {
        for error in [
            ErrorCode::Refused,
            ErrorCode::Invalid,
            ErrorCode::OutOfScope,
            ErrorCode::Paused,
            ErrorCode::Stopped,
        ] {
            let program = ("Visual Studio Code", "code", id);
            let (engine, lim, dir) = with_program("open-path", error, program, None);
            let r = one(&lim, open(code));
            assert_eq!(r.error, Some(error), "{r:?}");
            assert_eq!(r.detail, "the engine's own words");
            assert_eq!(engine.listed.load(Ordering::SeqCst), 0);
            assert!(opened(&engine.inner).is_empty());
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

/// An id that is no path is looked up like a name, but after a No only as it
/// really is.
#[test]
fn an_id_as_a_reply_shows_it_is_not_looked_up_after_a_no() {
    let id = "fake/web\u{200D}2";
    let program = ("Web Two", "webtwo", id);
    let (engine, lim, dir) = with_program("open-shown", ErrorCode::Refused, program, None);
    let r = one(&lim, open("fake/web 2"));
    assert_eq!(r.error, Some(ErrorCode::Refused), "{r:?}");
    assert!(opened(&engine.inner).is_empty());
    assert_eq!(one(&lim, open(id)).effect, Effect::Confirmed);
    let _ = fs::remove_dir_all(&dir);
    let (engine, lim, dir) = with_program(
        "open-shown",
        ErrorCode::NotFound,
        program,
        Some(&["webtwo"]),
    );
    refused_out_of_scope(&one(&lim, open("fake/web 2")));
    assert!(opened(&engine.inner).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn two_programs_with_one_name_open_neither_and_are_both_named() {
    let (desktop, lim, dir) = limited("open-two", None);
    let r = one(&lim, open("Fake Player"));
    assert_eq!(r.effect, Effect::Refused, "{r:?}");
    assert_eq!(r.error, Some(ErrorCode::Invalid));
    assert!(
        r.detail.contains("fake/player-1 or fake/player-2"),
        "{}",
        r.detail
    );
    assert!(opened(&desktop).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn what_open_took_before_comes_first() {
    // The engine opens something of its own by this name: it is not asked
    // for the installed programs.
    let (desktop, lim, dir) = limited("open-first", None);
    assert_eq!(one(&lim, open("fakeedit")).effect, Effect::Confirmed);
    assert_eq!(opened(&desktop), ["fakeedit"]);
    let _ = fs::remove_dir_all(&dir);

    // Only an engine that found nothing to open is asked for them. One that
    // was told No for a program, or that is stopped, does not get to try the
    // same program a second time.
    for error in [ErrorCode::NotFound, ErrorCode::Refused, ErrorCode::Invalid] {
        let (r, listed) = opened_after(error, "Fake Editor");
        assert_eq!((r.effect, listed), (Effect::Confirmed, 1), "{error:?}");
    }
    for error in [
        ErrorCode::Os,
        ErrorCode::Timeout,
        ErrorCode::Paused,
        ErrorCode::Stopped,
        ErrorCode::NoAccess,
        ErrorCode::Unsupported,
    ] {
        let (r, listed) = opened_after(error, "Fake Editor");
        assert_eq!((r.error, listed), (Some(error), 0), "{error:?}");
        assert_eq!(r.detail, "the engine's own words");
    }
}

#[test]
fn an_address_or_a_full_path_is_not_looked_up_as_a_name() {
    for target in [
        "https://example.com/Fake Editor",
        "C:\\Tools\\Fake Editor",
        "\"C:\\Tools\\Fake Editor\"",
        "c:/tools/Fake Editor",
        "\\\\server\\share\\Fake Editor",
        "\\\\server\\share\\Fake Editor.exe",
        "//server/share/Fake Editor.app",
        "/\\server\\share\\Fake Editor.exe",
        "\\/server/share/Fake Editor.exe",
        "\" /\\server\\share\\Fake Editor.exe\"",
        "https://example.com/Fake Editor.app",
        "C:\\Tools\\FakeEditor.exe",
        "/Applications/FakeEditor.app",
        "/opt/fake/editor",
    ] {
        assert!(!may_be_a_name(target), "{target}");
        let (r, listed) = opened_after(ErrorCode::NotFound, target);
        assert_eq!((r.error, listed), (Some(ErrorCode::NotFound), 0));
    }
    for name in [
        "Fake Editor",
        "7-Zip File Manager",
        "C: Tools",
        "Tools: A/B",
        "\"Paint\"",
        "org.example.App.desktop",
        "",
    ] {
        assert!(may_be_a_name(name), "{name}");
    }
}

#[test]
fn a_name_outside_the_limit_is_refused_like_any_other_target() {
    let (desktop, lim, dir) = limited("open-limit", Some(&["fakeedit"]));
    assert_eq!(one(&lim, open("Fake Editor")).effect, Effect::Confirmed);
    assert_eq!(opened(&desktop), ["fakeedit"]);
    // Installed or not, one program or two, known or not: the same answer,
    // so nothing is learned about programs outside the limit.
    let mut answers = Vec::new();
    for target in [
        "Fake Notes",
        "fake/notes",
        "Fake Player",
        "Fake Web App",
        "No Such Program",
    ] {
        let r = one(&lim, open(target));
        refused_out_of_scope(&r);
        answers.push(r.detail);
    }
    assert!(answers.windows(2).all(|two| two[0] == two[1]));
    assert_eq!(opened(&desktop), ["fakeedit"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_limit_and_the_stop_are_asked_again_right_before_a_program_opens() {
    let (desktop, lim, dir) = limited("open-late", Some(&["fakeedit"]));
    let store = lim.store.clone();
    desktop.midway(move |_| {
        store.save(Some(&set(&["fakenotes"]))).unwrap();
    });
    refused_out_of_scope(&one(&lim, open("Fake Editor")));
    lim.store.save(Some(&set(&["fakeedit"]))).unwrap();
    desktop.midway(|d| d.stop("stop key"));
    let r = one(&lim, open("Fake Editor"));
    assert_eq!(r.error, Some(ErrorCode::Stopped), "{r:?}");
    assert!(opened(&desktop).is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_batch_with_an_open_keeps_its_order_and_its_numbers() {
    let (desktop, lim, dir) = limited("open-batch", None);
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    let steps = [
        invoke("e1"),
        open("Fake Editor"),
        open("Fake Player"),
        invoke("e2"),
    ];
    let results = lim.act(&steps, true);
    let seen: Vec<_> = results.iter().map(|r| (r.index, r.effect)).collect();
    assert_eq!(
        seen,
        [
            (0, Effect::Confirmed),
            (1, Effect::Confirmed),
            (2, Effect::Refused),
            (3, Effect::Skipped)
        ]
    );
    assert_eq!(opened(&desktop), ["fakeedit"]);
    // No program opens while a question of DeskHawk's is on the screen.
    let question = lim.store.asking();
    let r = one(&lim, open("Fake Editor"));
    assert_eq!(r.detail, QUESTION_OPEN);
    drop(question);
    assert_eq!(opened(&desktop), ["fakeedit"]);
    let _ = fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------- paste

#[test]
fn a_paste_reaches_only_a_field_inside_the_limit() {
    let (desktop, lim, dir) = limited("paste", Some(&["fakeedit"]));
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    let copied = desktop.copied();
    let r = one(&lim, paste("long text", Some("e3")));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(
        (r.step.as_str(), r.route.as_str()),
        ("paste <9 chars> into e3", "clipboard")
    );
    assert!(value(&desktop, EDITOR_ID, "e3")
        .unwrap()
        .contains("long text"));
    // A field outside, one that was never shown, and none while a window
    // outside has the keyboard. None of these reaches the engine.
    desktop.midway(|_| panic!("the engine was asked"));
    for into in ["e11", "e999"] {
        let r = one(&lim, paste("long text", Some(into)));
        refused_out_of_scope(&r);
        assert_eq!(r.step, format!("paste <9 chars> into {into}"));
    }
    // The test itself asks the engine for this.
    desktop.midway(|_| ());
    focus_notes(&desktop);
    desktop.midway(|_| panic!("the engine was asked"));
    let r = one(&lim, paste("long text", None));
    refused_out_of_scope(&r);
    assert_eq!(r.step, "paste <9 chars>");
    assert_eq!(
        value(&desktop, NOTES_ID, "e11").as_deref(),
        Some("hello world")
    );
    assert_eq!(desktop.copied(), copied);
    let _ = fs::remove_dir_all(&dir);
}

/// The text is for the window in front, and the engine never gets it when
/// that one is outside.
#[test]
fn a_paste_without_a_field_never_gets_to_the_engine_outside_the_limit() {
    let (desktop, lim, dir) = limited("paste-never-handed-over", Some(&["fakenotes"]));
    let r = one(&lim, paste("long text", None));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::OutOfScope)),
        "{r:?}"
    );
    assert!(desktop.got().is_empty(), "{:?}", desktop.got());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_paste_asks_the_limit_and_the_stop_again_right_before_the_keys() {
    let (desktop, lim, dir) = limited("paste-late", Some(&["fakeedit"]));
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    let before = value(&desktop, EDITOR_ID, "e3");
    // It can wait for seconds, and a window outside comes to the front.
    desktop.midway(focus_notes);
    refused_out_of_scope(&one(&lim, paste("long text", None)));
    desktop.midway(|d| d.stop("stop key"));
    let r = one(&lim, paste("long text", Some("e3")));
    assert_eq!(r.error, Some(ErrorCode::Stopped), "{r:?}");
    assert_eq!(value(&desktop, EDITOR_ID, "e3"), before);
    assert_eq!(
        value(&desktop, NOTES_ID, "e11").as_deref(),
        Some("hello world")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_engine_that_cannot_ask_on_the_way_does_not_paste_under_a_limit() {
    let dir = scratch("paste-engine");
    write_limit(&dir, Some(&set(&["fakeedit"])), SystemTime::now()).unwrap();
    let desktop = Arc::new(FakeDesktop::new());
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let lim = Limited::new(Arc::new(NoWindowCapture(desktop.clone())), store, false);
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    let before = value(&desktop, EDITOR_ID, "e3");
    let r = one(&lim, paste("long text", Some("e3")));
    assert_eq!(r.error, Some(ErrorCode::Unsupported), "{r:?}");
    assert_eq!(value(&desktop, EDITOR_ID, "e3"), before);
    let _ = fs::remove_dir_all(&dir);
}

/// A connection reaches the engine through this desktop. The clipboard is
/// read by the host, which asks the person first.
#[test]
fn a_connection_never_reaches_the_engines_clipboard() {
    let (desktop, lim, dir) = limited("paste-read", None);
    let mark = desktop.clipboard_mark().unwrap();
    assert!(desktop.clipboard_text(mark).is_ok());
    for error in [
        lim.clipboard_mark().unwrap_err(),
        lim.clipboard_text(mark).unwrap_err(),
    ] {
        assert_eq!(error.code, ErrorCode::Unsupported);
    }
    let _ = fs::remove_dir_all(&dir);
}

/// The window in front is the system's own answer there, and it is one that
/// the fake desktop does not have.
#[cfg(windows)]
#[test]
fn a_window_in_front_that_is_not_listed_is_outside_the_limit() {
    let dir = scratch("paste-front");
    write_limit(&dir, Some(&set(&["fakeedit"])), SystemTime::now()).unwrap();
    let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
    let lim = Limited::new(Arc::new(FakeDesktop::new()), store, true);
    out_of_scope(lim.keyboard());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_pretend_paste_keeps_to_the_rules_of_a_real_one() {
    let (desktop, lim, dir) = limited("paste-rules", None);
    lim.see(&WindowSel::Focused, &see_all()).unwrap();
    // e6 is the password field.
    let r = one(&lim, paste("long text", Some("e6")));
    assert_eq!(r.error, Some(ErrorCode::Refused), "{r:?}");
    for copied in [Copied::Picture, Copied::Private("s3cret words".into())] {
        desktop.copy(copied.clone());
        let r = one(&lim, paste("long text", Some("e3")));
        assert_eq!(r.error, Some(ErrorCode::Refused), "{r:?}");
        assert!(!format!("{r:?}").contains("s3cret"));
        assert_eq!(desktop.copied(), copied);
    }
    let _ = fs::remove_dir_all(&dir);
}
