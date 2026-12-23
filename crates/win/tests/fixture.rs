//! Integration tests against the two test windows: the fixture, which has
//! standard controls, and the canvas, which paints everything itself and is
//! read from its picture.
//!
//! Build the test windows first, then run the tests one at a time:
//!
//! ```text
//! cargo build -p deskhawk-fixture
//! cargo test -p deskhawk-win -- --test-threads=1
//! ```
//!
//! The tests that are not ignored use accessibility patterns and posted
//! messages on the test windows and nothing else. The ignored ones send real
//! mouse and keyboard input to a test window, each only after checking that
//! it is the foreground window and the person is idle. Run them by hand, a
//! few times at most:
//!
//! ```text
//! cargo test -p deskhawk-win --test fixture -- --test-threads=1 --ignored real_
//! cargo test -p deskhawk-win --test fixture -- --test-threads=1 --ignored --nocapture timing_fixture
//! ```
//!
//! Privacy: a failure message here never prints text from a window other
//! than the test windows and the fixture's dialog. Timeline entries of other windows are
//! reduced to their kind.

#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::{
    Bounds, Change, ChangeKind, Desktop, Effect, Element, Error, ErrorCode, LookTarget,
    MouseButton, Query, Rect, Result, RunState, Scope, SeeOptions, Snapshot, Step, StepNotice,
    StepResult, StepWatcher, Target, WaitUntil, WindowSel, MAX_STEPS, OWN_WINDOW_CLASS_PREFIX,
};
use deskhawk_win::{GuardConfig, WinConfig, WinDesktop};

// ------------------------------------------------------------------ helpers

struct Fixture {
    child: Child,
    hwnd: u64,
    pid: u32,
}

impl Fixture {
    /// The fixture: a window with standard controls.
    fn start(extra: &[&str]) -> Fixture {
        Self::start_program("deskhawk-fixture.exe", extra)
    }

    /// The canvas: a window that paints everything itself.
    fn canvas(extra: &[&str]) -> Fixture {
        Self::start_program("deskhawk-canvas.exe", extra)
    }

    fn start_program(program: &str, extra: &[&str]) -> Fixture {
        let exe = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("debug")
            .join(program);
        assert!(
            exe.exists(),
            "{program} is not built; run: cargo build -p deskhawk-fixture"
        );
        let mut child = Command::new(&exe)
            .args(["--timeout-s", "90"])
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the fixture starts");
        let stdout = child.stdout.take().expect("fixture stdout");
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(line) => line,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the fixture did not print its ready line within 15 s");
            }
        };
        let mut hwnd = 0u64;
        let mut pid = 0u32;
        for word in line.split_whitespace() {
            if let Some(v) = word.strip_prefix("hwnd=") {
                hwnd = v.parse().unwrap_or(0);
            } else if let Some(v) = word.strip_prefix("pid=") {
                pid = v.parse().unwrap_or(0);
            }
        }
        if !line.starts_with("ready ") || hwnd == 0 || pid == 0 {
            let _ = child.kill();
            let _ = child.wait();
            panic!("unexpected ready line from the fixture: {line:?}");
        }
        Fixture { child, hwnd, pid }
    }

    fn sel(&self) -> WindowSel {
        WindowSel::Id(self.hwnd)
    }

    /// End the fixture process (one this test started) and wait for it.
    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An engine for pattern-only tests: no stop key, no input hooks.
fn desktop() -> Arc<WinDesktop> {
    let guard = GuardConfig {
        stop_hotkey: String::new(),
        pause_ms: 1500,
        watch_input: false,
    };
    WinDesktop::start(WinConfig {
        guard,
        ..WinConfig::default()
    })
    .expect("the engine starts")
}

/// An engine with the full guard, for the tests that send real input.
fn guarded_desktop() -> Arc<WinDesktop> {
    WinDesktop::start(WinConfig::default()).expect("the engine starts")
}

fn everything() -> SeeOptions {
    SeeOptions {
        scope: Scope::All,
        max: 1000,
        offscreen: true,
    }
}

fn see_all(d: &WinDesktop, f: &Fixture) -> Snapshot {
    d.see(&f.sel(), &everything()).expect("see the fixture")
}

/// The fixture element with this role and name. The panic message prints
/// fixture content only.
fn el<'a>(s: &'a Snapshot, role: &str, name: &str) -> &'a Element {
    s.elements
        .iter()
        .find(|e| e.role == role && e.name == name)
        .unwrap_or_else(|| {
            let have: Vec<String> = s
                .elements
                .iter()
                .map(|e| format!("{} {:?}", e.role, e.name))
                .collect();
            panic!("no {role} named {name:?} in the fixture; it has: {have:?}")
        })
}

fn has(list: &[String], item: &str) -> bool {
    list.iter().any(|s| s == item)
}

/// Timeline entries as text that is safe to print: full detail for the
/// windows named in `own`, only the kind for any other window.
fn safe(changes: &[Change], own: &[u64]) -> String {
    let mut out = String::new();
    for c in changes {
        if own.contains(&c.window) {
            out.push_str(&format!("\n  #{} {:?}", c.seq, c.kind));
        } else {
            let full = format!("{:?}", c.kind);
            let kind: String = full
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric())
                .collect();
            out.push_str(&format!("\n  #{} <another window: {kind}>", c.seq));
        }
    }
    if out.is_empty() {
        out.push_str(" (none)");
    }
    out
}

/// A step result as text that is safe to print.
fn shown(r: &StepResult, own: &[u64]) -> String {
    format!(
        "step={:?} effect={:?} route={} error={:?} detail={:?} ms={:.1} changes:{}",
        r.step,
        r.effect,
        r.route,
        r.error,
        r.detail,
        r.ms,
        safe(&r.changes, own)
    )
}

fn changed_to(changes: &[Change], window: u64, field: &str, to: &str) -> bool {
    changes.iter().any(|c| c.window == window && matches!(&c.kind, ChangeKind::ElementChanged { field: f, to: t, .. } if f == field && t == to))
}

fn one(d: &WinDesktop, step: Step) -> StepResult {
    let mut results = d.act(&[step], true);
    assert_eq!(results.len(), 1, "one step gives one result");
    results.remove(0)
}

fn drag(from: Target, to: Target) -> Step {
    Step::Drag {
        from,
        to,
        via: Vec::new(),
        button: MouseButton::Left,
    }
}

/// Bounds with nothing inside. A test that sends no input gives them to a
/// drag, which then could not begin even if it was not refused before.
struct Nowhere;

impl Bounds for Nowhere {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        Err(Error::new(ErrorCode::OutOfScope, "nothing is allowed here"))
    }
    fn keyboard(&self) -> Result<()> {
        self.points(&[])
    }
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.total_cmp(b));
    if values.is_empty() {
        return f64::NAN;
    }
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

// --------------------------------------------------------- pattern-only tests

#[test]
fn see_lists_the_fixture_controls() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);

    assert_eq!(s.window.id, f.hwnd);
    assert_eq!(s.window.title, "DeskHawk Fixture");
    assert_eq!(s.window.app, "deskhawk-fixture");
    assert_eq!(s.window.pid, f.pid);
    assert!(s.window.accessible);
    assert!(!s.window.minimized);
    assert!(s.window.rect.w > 0 && s.window.rect.h > 0);
    assert!(s.has_tree);
    assert!(!s.truncated);
    assert!(s.generation >= 1);
    assert_eq!(
        s.total,
        s.elements.len(),
        "scope all with a large max returns every element"
    );

    let add = el(&s, "button", "Add");
    assert!(add.enabled && has(&add.actions, "invoke"));
    assert!(!add.rect.is_empty());
    let name = el(&s, "edit", "Name:");
    assert!(has(&name.actions, "set"));
    assert_eq!(name.value.as_deref(), Some(""));
    let closing: Vec<&Element> = s
        .elements
        .iter()
        .filter(|e| has(&e.states, "closes_window"))
        .collect();
    assert_eq!(closing.len(), 1, "one button closes the window");
    assert_eq!(closing[0].role, "button");
    let r = one(
        &d,
        Step::Invoke {
            target: closing[0].r.clone(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused)),
        "{}",
        shown(&r, &[f.hwnd])
    );
    // A drag may neither begin nor end on it.
    let (add_ref, close_ref) = (&add.r, &closing[0].r);
    for (from, to) in [(add_ref, close_ref), (close_ref, add_ref)] {
        let step = drag(Target::Ref(from.clone()), Target::Ref(to.clone()));
        let r = d.act_within(&step, &Nowhere).expect("a result");
        assert_eq!(
            (r.effect, r.error, r.route.as_str()),
            (Effect::Refused, Some(ErrorCode::Refused), "none"),
            "{}",
            shown(&r, &[f.hwnd])
        );
        assert!(r.detail.contains("closes the whole window"));
    }
    let check = el(&s, "checkbox", "Enable extra");
    assert!(has(&check.actions, "toggle"));
    assert!(
        has(&check.states, "unchecked"),
        "states: {:?}",
        check.states
    );
    let extra = el(&s, "button", "Extra");
    assert!(!extra.enabled, "Extra starts disabled");
    for item in ["Alpha", "Beta", "Gamma"] {
        let li = el(&s, "listitem", item);
        assert!(has(&li.actions, "select"));
        assert!(!has(&li.states, "selected"));
    }
    el(&s, "text", "Count: 0");
    el(&s, "text", "Extra: idle");
    el(&s, "button", "Open dialog");

    // Refs look like e12 and no two elements share one.
    let mut refs: Vec<&str> = s.elements.iter().map(|e| e.r.as_str()).collect();
    assert!(refs
        .iter()
        .all(|r| r.len() >= 2 && r.starts_with('e') && r[1..].chars().all(|c| c.is_ascii_digit())));
    refs.sort();
    refs.dedup();
    assert_eq!(refs.len(), s.elements.len());

    // The interactive scope is a smaller view of the same elements, with the same refs.
    let interactive = d.see(&f.sel(), &SeeOptions::default()).expect("see");
    assert!(interactive.elements.len() < s.elements.len());
    assert_eq!(interactive.total, s.total);
    assert_eq!(el(&interactive, "button", "Add").r, add.r);
    assert!(interactive
        .elements
        .iter()
        .all(|e| s.elements.iter().any(|a| a.r == e.r)));

    // A second read hands out the same refs.
    let again = see_all(&d, &f);
    assert_eq!(el(&again, "button", "Add").r, add.r);
    assert_eq!(
        again.generation, s.generation,
        "nothing changed, so the generation stays"
    );

    // The window list has the fixture, and the engine says it is following one window.
    let windows = d.windows().expect("windows");
    let mine = windows
        .iter()
        .find(|w| w.id == f.hwnd)
        .expect("the fixture is in the window list");
    assert_eq!(mine.title, "DeskHawk Fixture");
    let status = d.status();
    assert_eq!(status.platform, "windows");
    assert_eq!(status.state, RunState::Ready);
    assert_eq!(status.tracked_windows, 1);
    assert_eq!(
        d.see(&WindowSel::Title("deskhawk fix".into()), &everything())
            .expect("see by title")
            .window
            .id,
        f.hwnd
    );
}

#[test]
fn the_password_value_never_leaves_the_app() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);

    let dump = format!("{s:?}");
    assert!(
        !dump.contains("s3cret-value"),
        "the secret is in the snapshot"
    );
    assert!(
        !dump.contains("s3cret"),
        "part of the secret is in the snapshot"
    );
    let secret: Vec<&Element> = s.elements.iter().filter(|e| e.password).collect();
    assert_eq!(secret.len(), 1, "exactly one password element");
    assert_eq!(secret[0].role, "edit");
    assert_eq!(secret[0].value, None);
    let secret_ref = secret[0].r.clone();

    // It cannot be found by its value either.
    let hits = d
        .find(
            &Query {
                text: "s3cret".into(),
                role: None,
                window: f.sel(),
            },
            10,
        )
        .expect("find");
    assert!(hits.is_empty());

    // Text set into it is echoed as a length, and nothing in the result carries it.
    let r = one(
        &d,
        Step::Set {
            target: secret_ref.clone(),
            text: "hunter2".into(),
        },
    );
    assert_eq!(r.step, format!("set {secret_ref} <7 chars>"));
    // A password is never read back, so nothing can confirm it.
    assert_eq!(r.effect, Effect::Unverified, "{}", shown(&r, &[f.hwnd]));
    assert!(!format!("{r:?}").contains("hunter2"));
    let after = see_all(&d, &f);
    let dump = format!("{after:?}");
    assert!(!dump.contains("hunter2") && !dump.contains("s3cret"));
}

#[test]
fn invoke_on_add_is_confirmed_and_reports_the_new_count() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let add = el(&s, "button", "Add").r.clone();
    let seq0 = d.status().seq;

    let r = one(
        &d,
        Step::Invoke {
            target: add.clone(),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.route, "pattern");
    assert_eq!(r.step, format!("invoke {add}"));
    assert_eq!(r.error, None);
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Count: 1"),
        "{}",
        shown(&r, &[f.hwnd])
    );
    assert!(r.changes.iter().all(|c| c.seq > seq0));

    // The same change is in the timeline.
    let (since, seq) = d.changes_since(seq0);
    assert!(changed_to(&since, f.hwnd, "name", "Count: 1"));
    assert!(seq > seq0);

    // The read after the step shows it, with a newer generation.
    let after = see_all(&d, &f);
    el(&after, "text", "Count: 1");
    assert!(after.generation > s.generation);
}

#[test]
fn set_puts_text_in_the_edit() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let edit = el(&s, "edit", "Name:").r.clone();

    let r = one(
        &d,
        Step::Set {
            target: edit.clone(),
            text: "hello".into(),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.route, "pattern");
    assert_eq!(r.step, format!("set {edit} \"hello\""));
    assert!(
        changed_to(&r.changes, f.hwnd, "value", "hello"),
        "{}",
        shown(&r, &[f.hwnd])
    );

    let after = see_all(&d, &f);
    let now = el(&after, "edit", "Name:");
    assert_eq!(now.value.as_deref(), Some("hello"));
    assert_eq!(now.r, edit, "the edit keeps its ref");

    // An element that cannot take text refuses, and nothing is sent.
    let add = el(&after, "button", "Add").r.clone();
    let r = one(
        &d,
        Step::Set {
            target: add,
            text: "x".into(),
        },
    );
    assert_eq!(r.effect, Effect::Refused, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.error, Some(ErrorCode::Refused));
}

#[test]
fn toggle_on_the_checkbox_enables_extra() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let check = el(&s, "checkbox", "Enable extra").r.clone();

    let r = one(
        &d,
        Step::Toggle {
            target: check.clone(),
            to: Some(true),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.route, "pattern");
    let extra_enabled = r.changes.iter().any(|c| {
        matches!(&c.kind, ChangeKind::ElementChanged { name, field, from, to, .. }
            if name == "Extra" && field == "enabled" && from == "false" && to == "true")
    });
    assert!(extra_enabled, "{}", shown(&r, &[f.hwnd]));
    assert!(
        changed_to(&r.changes, f.hwnd, "states", "checked"),
        "{}",
        shown(&r, &[f.hwnd])
    );

    // Asking for the state it already has changes nothing.
    let r = one(
        &d,
        Step::Toggle {
            target: check.clone(),
            to: Some(true),
        },
    );
    assert_eq!(r.effect, Effect::NoChange, "{}", shown(&r, &[f.hwnd]));

    // Extra can be invoked now, and says so.
    let after = see_all(&d, &f);
    let extra = el(&after, "button", "Extra");
    assert!(extra.enabled);
    let r = one(
        &d,
        Step::Invoke {
            target: extra.r.clone(),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Extra: clicked"),
        "{}",
        shown(&r, &[f.hwnd])
    );
}

#[test]
fn select_marks_beta_selected() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let beta = el(&s, "listitem", "Beta").r.clone();

    let r = one(
        &d,
        Step::Select {
            target: beta.clone(),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.route, "pattern");

    let after = see_all(&d, &f);
    assert!(has(&el(&after, "listitem", "Beta").states, "selected"));
    assert!(!has(&el(&after, "listitem", "Alpha").states, "selected"));
    assert!(!has(&el(&after, "listitem", "Gamma").states, "selected"));
}

#[test]
fn a_dialog_opens_is_seen_and_closes() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let open = el(&s, "button", "Open dialog").r.clone();
    let seq0 = d.status().seq;

    // The app does not answer this call until the dialog closes. The engine
    // must come back anyway.
    let started = Instant::now();
    let r = one(&d, Step::Invoke { target: open });
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "invoke took {took:?}");
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));

    let present = WaitUntil::Window {
        title_contains: "Fixture Dialog".into(),
        present: true,
    };
    let w = d.wait(seq0, &present, 3000).expect("wait");
    assert!(w.met, "the dialog did not show");
    let (changes, _) = d.changes_since(seq0);
    let opened = changes.iter().find(
        |c| matches!(&c.kind, ChangeKind::WindowOpened { title, .. } if title == "Fixture Dialog"),
    );
    let dialog_id = opened.map(|c| c.window).unwrap_or_else(|| {
        panic!(
            "no WindowOpened for the dialog:{}",
            safe(&changes, &[f.hwnd])
        )
    });

    let dialog = d
        .see(&WindowSel::Title("Fixture Dialog".into()), &everything())
        .expect("see the dialog");
    assert_eq!(dialog.window.id, dialog_id);
    assert_eq!(dialog.window.pid, f.pid);
    assert!(dialog
        .elements
        .iter()
        .any(|e| e.name == "Hello from the fixture"));
    let ok = el(&dialog, "button", "OK").r.clone();

    let seq1 = d.status().seq;
    let r = one(&d, Step::Invoke { target: ok });
    assert_eq!(
        r.effect,
        Effect::Confirmed,
        "{}",
        shown(&r, &[f.hwnd, dialog_id])
    );
    let gone = WaitUntil::Window {
        title_contains: "Fixture Dialog".into(),
        present: false,
    };
    let w = d.wait(seq1, &gone, 3000).expect("wait");
    assert!(w.met, "the dialog did not close");
    let (changes, _) = d.changes_since(seq1);
    assert!(
        changes.iter().any(|c| c.window == dialog_id && matches!(&c.kind, ChangeKind::WindowClosed { title, .. } if title == "Fixture Dialog")),
        "no WindowClosed for the dialog:{}",
        safe(&changes, &[f.hwnd, dialog_id])
    );

    // The dialog's refs are gone, and the fixture answers again.
    let r = one(
        &d,
        Step::Invoke {
            target: el(&dialog, "button", "OK").r.clone(),
        },
    );
    assert_eq!(
        r.error,
        Some(ErrorCode::StaleRef),
        "{}",
        shown(&r, &[f.hwnd, dialog_id])
    );
    let after = see_all(&d, &f);
    el(&after, "button", "Add");
}

#[test]
fn find_returns_the_add_button_first() {
    let f = Fixture::start(&[]);
    let d = desktop();

    let hits = d
        .find(
            &Query {
                text: "add".into(),
                role: None,
                window: f.sel(),
            },
            5,
        )
        .expect("find");
    assert!(!hits.is_empty());
    assert_eq!(
        (hits[0].element.role.as_str(), hits[0].element.name.as_str()),
        ("button", "Add")
    );
    assert_eq!(hits[0].window.id, f.hwnd);

    // An exact role with no text lists every element of that role, in order.
    let items = d
        .find(
            &Query {
                text: String::new(),
                role: Some("listitem".into()),
                window: f.sel(),
            },
            10,
        )
        .expect("find");
    let names: Vec<&str> = items.iter().map(|h| h.element.name.as_str()).collect();
    assert_eq!(names, ["Alpha", "Beta", "Gamma"]);

    // The limit holds.
    let limited = d
        .find(
            &Query {
                text: String::new(),
                role: None,
                window: f.sel(),
            },
            2,
        )
        .expect("find");
    assert_eq!(limited.len(), 2);

    // A ref that came from find can be acted on.
    let r = one(
        &d,
        Step::Invoke {
            target: hits[0].element.r.clone(),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Count: 1"),
        "{}",
        shown(&r, &[f.hwnd])
    );

    // Across every window: the fixture's checkbox is the exact match and
    // comes first. Only counts are printed about other windows.
    let started = Instant::now();
    let all = d
        .find(
            &Query {
                text: "enable extra".into(),
                role: Some("checkbox".into()),
                window: WindowSel::All,
            },
            5,
        )
        .expect("find in all windows");
    eprintln!(
        "find in all windows: {} hits in {:.0} ms",
        all.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    assert!(
        !all.is_empty(),
        "the fixture's checkbox was not found across all windows"
    );
    assert_eq!(all[0].window.id, f.hwnd);
    assert_eq!(all[0].element.name, "Enable extra");
}

#[test]
fn look_returns_a_png_with_colours() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);

    let look = d
        .look(&LookTarget::Window(f.sel()), 0)
        .expect("look at the fixture");
    assert_eq!(look.rect, s.window.rect);
    assert!(look.width > 0 && look.height > 0);
    assert!(look.width.max(look.height) <= 1024);
    assert!(!look.colors.is_empty() && look.colors.len() <= 5);
    for c in &look.colors {
        assert!(
            c.hex.len() == 7 && c.hex.starts_with('#'),
            "hex {:?}",
            c.hex
        );
        assert!(!c.name.is_empty());
        assert!(c.share > 0.0 && c.share <= 1.0);
    }
    assert!(look.colors.iter().map(|c| c.share).sum::<f32>() <= 1.001);
    assert!(
        look.colors.windows(2).all(|p| p[0].share >= p[1].share),
        "largest share first"
    );

    let mut reader = png::Decoder::new(std::io::Cursor::new(&look.png))
        .read_info()
        .expect("a PNG header");
    let mut pixels = vec![0u8; reader.output_buffer_size().expect("a buffer size")];
    let frame = reader.next_frame(&mut pixels).expect("PNG pixels");
    assert_eq!((frame.width, frame.height), (look.width, look.height));

    // One element, scaled down to a small picture.
    let add = el(&s, "button", "Add");
    let small = d
        .look(&LookTarget::Element(add.r.clone()), 32)
        .expect("look at Add");
    assert_eq!(small.rect, add.rect);
    assert!(small.width.max(small.height) <= 32 && small.width > 0 && small.height > 0);

    // A region inside the fixture, and the primary screen.
    let region = deskhawk_core::Rect::new(s.window.rect.x + 10, s.window.rect.y + 10, 40, 30);
    let part = d
        .look(&LookTarget::Region(region), 0)
        .expect("look at a region");
    assert_eq!((part.rect, part.width, part.height), (region, 40, 30));
    let screen = d
        .look(&LookTarget::Screen, 200)
        .expect("look at the screen");
    assert!(screen.width.max(screen.height) == 200);

    // Nothing to capture is an error, not an empty picture.
    let nowhere = deskhawk_core::Rect::new(-100_000, -100_000, 10, 10);
    assert_eq!(
        d.look(&LookTarget::Region(nowhere), 0).unwrap_err().code,
        ErrorCode::Invalid
    );
}

#[test]
fn an_old_ref_is_stale_after_the_fixture_stops() {
    let mut f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let add = el(&s, "button", "Add").r.clone();
    let hwnd = f.hwnd;
    let seq0 = d.status().seq;

    f.stop();
    let gone = WaitUntil::Window {
        title_contains: "DeskHawk Fixture".into(),
        present: false,
    };
    assert!(
        d.wait(seq0, &gone, 5000).expect("wait").met,
        "the fixture window is still listed"
    );

    let r = one(
        &d,
        Step::Invoke {
            target: add.clone(),
        },
    );
    assert_eq!(r.effect, Effect::Failed, "{}", shown(&r, &[hwnd]));
    assert_eq!(r.error, Some(ErrorCode::StaleRef));
    assert_eq!(r.route, "none");
    assert_eq!(
        d.look(&LookTarget::Element(add), 0).unwrap_err().code,
        ErrorCode::StaleRef
    );
    assert_eq!(
        d.see(&WindowSel::Id(hwnd), &everything()).unwrap_err().code,
        ErrorCode::NotFound
    );

    // A ref that was never handed out and something that is not a ref.
    let r = one(
        &d,
        Step::Invoke {
            target: "e99999999".into(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::NotFound))
    );
    let r = one(
        &d,
        Step::Invoke {
            target: "the add button".into(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );

    // The timeline says the window closed, and the engine no longer follows it.
    let (changes, _) = d.changes_since(seq0);
    assert!(
        changes
            .iter()
            .any(|c| c.window == hwnd && matches!(c.kind, ChangeKind::WindowClosed { .. })),
        "no WindowClosed for the fixture:{}",
        safe(&changes, &[hwnd])
    );
    let until = Instant::now() + Duration::from_secs(2);
    while d.status().tracked_windows != 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(d.status().tracked_windows, 0);
}

#[test]
fn the_sequence_number_only_grows() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let add = el(&s, "button", "Add").r.clone();

    let mut last = d.status().seq;
    for round in 1..=3 {
        let r = one(
            &d,
            Step::Invoke {
                target: add.clone(),
            },
        );
        assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
        let (changes, seq) = d.changes_since(0);
        assert!(seq > last, "round {round}: seq {seq} did not pass {last}");
        assert!(
            changes.windows(2).all(|p| p[0].seq < p[1].seq),
            "entries are in order"
        );
        assert!(
            changes.windows(2).all(|p| p[0].t_ms <= p[1].t_ms),
            "entry times do not go back"
        );
        assert!(changes.iter().all(|c| c.seq >= 1 && c.seq <= seq));
        assert_eq!(
            changes.last().map(|c| c.seq),
            Some(seq),
            "the newest entry carries the newest number"
        );
        last = seq;
    }
    // Asking from the newest number, or from beyond it, returns nothing and
    // never a smaller number. Other windows may add entries meanwhile.
    let (_, now) = d.changes_since(last);
    assert!(now >= last);
    let (ahead, seq) = d.changes_since(u64::MAX);
    assert!(ahead.is_empty());
    assert!(seq >= now);
    assert!(d.status().seq >= seq);
}

#[test]
fn wait_sees_text_and_elements() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let add = el(&s, "button", "Add").r.clone();
    let seq0 = d.status().seq;

    // Not there yet: the wait runs to its timeout and says so.
    let text = WaitUntil::Text {
        contains: "count: 1".into(),
        window: f.sel(),
    };
    let w = d.wait(seq0, &text, 300).expect("wait");
    assert!(!w.met);
    assert!(
        (280..2000).contains(&w.waited_ms),
        "waited {} ms",
        w.waited_ms
    );

    let r = one(&d, Step::Invoke { target: add });
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    let w = d.wait(seq0, &text, 2000).expect("wait");
    assert!(w.met);
    assert!(
        changed_to(&w.changes, f.hwnd, "name", "Count: 1"),
        "{}",
        safe(&w.changes, &[f.hwnd])
    );
    assert!(w.seq > seq0);

    let there = WaitUntil::Element {
        query: Query {
            text: "extra: idle".into(),
            role: Some("text".into()),
            window: f.sel(),
        },
        present: true,
    };
    assert!(d.wait(seq0, &there, 1000).expect("wait").met);
    let absent = WaitUntil::Element {
        query: Query {
            text: "Extra: clicked".into(),
            role: None,
            window: f.sel(),
        },
        present: false,
    };
    assert!(d.wait(seq0, &absent, 1000).expect("wait").met);
    assert!(
        d.wait(seq0, &WaitUntil::AnyChange, 1000).expect("wait").met,
        "the count change is after seq0"
    );

    // The same conditions as steps.
    let results = d.act(
        &[
            Step::WaitFor {
                until: text.clone(),
                timeout_ms: 1000,
            },
            Step::WaitFor {
                until: WaitUntil::Text {
                    contains: "Count: 99".into(),
                    window: f.sel(),
                },
                timeout_ms: 200,
            },
            Step::Wait { ms: 1 },
        ],
        true,
    );
    assert_eq!(results.len(), 3);
    assert_eq!(
        (results[0].effect, results[0].route.as_str()),
        (Effect::Confirmed, "wait")
    );
    assert_eq!(
        (results[1].effect, results[1].error),
        (Effect::Failed, Some(ErrorCode::Timeout))
    );
    assert_eq!(
        results[2].effect,
        Effect::Skipped,
        "a step after a failed one is skipped"
    );
}

/// The event path on its own: a change the engine did not make raises an
/// event, the event marks the tracked window, and the debounced re-read
/// puts the difference in the timeline. Nothing here asks the engine to
/// read. (The change is a message posted to the fixture's checkbox, which
/// is not real input.)
#[test]
fn an_event_brings_an_outside_change_into_the_timeline() {
    let f = Fixture::start(&[]);
    let d = desktop();
    see_all(&d, &f); // makes the fixture a tracked window
    let seq0 = d.status().seq;

    set_check_from_outside(&f, true);

    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let (changes, _) = d.changes_since(seq0);
        if changed_to(&changes, f.hwnd, "states", "checked") {
            break;
        }
        assert!(
            Instant::now() < until,
            "the change did not reach the timeline within 3 s:{}",
            safe(&changes, &[f.hwnd])
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A classic static label changes without raising any event. Nothing marks
/// the window, so the change is found by the re-read that `wait` does while
/// somebody waits.
#[test]
fn a_silent_change_is_found_while_waiting() {
    let f = Fixture::start(&[]);
    let d = desktop();
    see_all(&d, &f);
    let seq0 = d.status().seq;

    press_add_from_outside(&f);

    let until = Instant::now() + Duration::from_secs(3);
    let mut cursor = seq0;
    loop {
        let w = d.wait(cursor, &WaitUntil::AnyChange, 1000).expect("wait");
        let (changes, _) = d.changes_since(seq0);
        if changed_to(&changes, f.hwnd, "name", "Count: 1") {
            break;
        }
        cursor = w.seq;
        assert!(
            Instant::now() < until,
            "the change was not found within 3 s:{}",
            safe(&changes, &[f.hwnd])
        );
    }
}

fn fixture_child(f: &Fixture, id: i32) -> windows::Win32::Foundation::HWND {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetDlgItem;
    let main = HWND(f.hwnd as usize as *mut core::ffi::c_void);
    // SAFETY: a plain lookup in a window of the fixture this test started.
    unsafe { GetDlgItem(Some(main), id) }.expect("a control of the fixture")
}

/// Tell the fixture its Add button was clicked, the way the button itself
/// would: a posted `WM_COMMAND`. No mouse or keyboard input is involved.
fn press_add_from_outside(f: &Fixture) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_COMMAND};
    const ID_ADD: i32 = 101;
    let main = HWND(f.hwnd as usize as *mut core::ffi::c_void);
    let button = fixture_child(f, ID_ADD);
    // SAFETY: a posted message to a window of the fixture this test started.
    unsafe {
        PostMessageW(
            Some(main),
            WM_COMMAND,
            WPARAM(ID_ADD as usize),
            LPARAM(button.0 as isize),
        )
    }
    .expect("post to the fixture");
}

/// Set the fixture's checkbox mark with a posted `BM_SETCHECK`. The system
/// raises a state-change event for it. No mouse or keyboard input is involved.
fn set_check_from_outside(f: &Fixture, checked: bool) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, BM_SETCHECK};
    const ID_ENABLE: i32 = 104;
    let check = fixture_child(f, ID_ENABLE);
    // SAFETY: a posted message to a control of the fixture this test started.
    unsafe {
        PostMessageW(
            Some(check),
            BM_SETCHECK,
            WPARAM(usize::from(checked)),
            LPARAM(0),
        )
    }
    .expect("post to the fixture");
}

// ------------------------------------------------------ the tool's own windows
//
// The engine leaves out events of its own process, so the windows here belong
// to another one: this test program, started again for one helper "test".

/// Set for the program that shows the overlay windows.
const OVERLAY_HELPER: &str = "DESKHAWK_TEST_OVERLAY";

fn hwnd(id: u64) -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(id as usize as *mut core::ffi::c_void)
}

/// Windows like those of the overlay, in a process of their own.
struct Overlay {
    child: Child,
    /// Covers the whole screen, with the styles the overlay uses.
    screen: u64,
    /// Would be listed if it were not for its class: a title, no tool window.
    titled: u64,
}

impl Overlay {
    /// Windows that count as the tool's own.
    fn start() -> Overlay {
        Overlay::started(true)
    }

    fn started(trusted: bool) -> Overlay {
        let mut child = Command::new(std::env::current_exe().expect("this program"))
            .args(["--ignored", "--exact", "helper_shows_overlay_windows"])
            .arg("--nocapture")
            .env(OVERLAY_HELPER, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the overlay helper starts");
        if trusted {
            // Before it shows anything: this program is not `deskhawk.exe`.
            assert!(deskhawk_win::add_own_process(child.id()));
        }
        let stdout = child.stdout.take().expect("helper stdout");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(|line| line.ok()) {
                // The test harness prints on the same line.
                if let Some((_, ids)) = line.split_once("overlay-ready ") {
                    let ids = ids.split_whitespace().map(|id| id.parse().unwrap_or(0));
                    let _ = tx.send(ids.collect::<Vec<u64>>());
                }
            }
        });
        let ids = rx.recv_timeout(Duration::from_secs(15));
        let mut overlay = Overlay {
            child,
            screen: 0,
            titled: 0,
        };
        match ids.as_deref() {
            Ok([screen, titled]) if *screen != 0 && *titled != 0 => {
                (overlay.screen, overlay.titled) = (*screen, *titled);
            }
            other => panic!("no overlay windows: {other:?}"),
        }
        overlay
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Is the large window shown, in front of the fixture and over this point?
    fn covers(&self, f: &Fixture, (x, y): (i32, i32)) -> bool {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindow, GetWindowRect, IsWindowVisible, GW_HWNDNEXT,
        };
        let mut r = RECT::default();
        // SAFETY: plain questions about windows of programs this test started.
        unsafe {
            let shown = IsWindowVisible(hwnd(self.screen)).as_bool()
                && GetWindowRect(hwnd(self.screen), &mut r).is_ok();
            let mut below = hwnd(self.screen);
            let mut over = false;
            while let Ok(next) = GetWindow(below, GW_HWNDNEXT) {
                over |= next == hwnd(f.hwnd);
                below = next;
            }
            shown && over && x >= r.left && x < r.right && y >= r.top && y < r.bottom
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Not a test: the program that [`Overlay::start`] runs. Without its variable
/// it does nothing. It ends by itself after 90 seconds.
#[test]
#[ignore = "a helper that other tests start"]
fn helper_shows_overlay_windows() {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;

    if std::env::var_os(OVERLAY_HELPER).is_none() {
        return;
    }
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: forwarded as received.
        unsafe { DefWindowProcW(h, m, w, l) }
    }
    let class = HSTRING::from(format!("{OWN_WINDOW_CLASS_PREFIX}Test"));
    let through = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
    // SAFETY: windows of this thread, with a class that lives as long as the
    // program; the message loop below serves them.
    unsafe {
        let _ = SetProcessDPIAware();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&wc), 0);
        let show = |ex: WINDOW_EX_STYLE, w: i32, h: i32| {
            let title = w!("DeskHawk overlay test");
            let made = CreateWindowExW(
                ex, &class, title, WS_POPUP, 0, 0, w, h, None, None, None, None,
            );
            let hwnd = made.expect("a window");
            // Hardly to be seen, but not fully transparent: the mouse would
            // go through that anyway.
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 8, LWA_ALPHA).expect("alpha");
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd.0 as usize
        };
        let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let titled = show(through, 60, 60);
        let screen = show(through | WS_EX_TOOLWINDOW, w, h);
        println!("overlay-ready {screen} {titled}");
        SetTimer(None, 0, 90_000, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 && msg.message != WM_TIMER {
            DispatchMessageW(&msg);
        }
    }
}

#[test]
fn the_tools_own_windows_are_seen_nowhere_and_in_nobodys_way() {
    use windows::core::w;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, SetWindowPos, SetWindowTextW, WindowFromPoint, GA_ROOT, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER,
    };
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let seq0 = d.status().seq;

    let mut o = Overlay::start();
    let ids = [o.screen, o.titled];
    let add = el(&s, "button", "Add");
    let at = add.rect.center();
    assert!(o.covers(&f, at), "the overlay does not cover the fixture");
    // What the engine relies on: the system's own hit test passes over it.
    // SAFETY: plain questions.
    let hit = unsafe { GetAncestor(WindowFromPoint(POINT { x: at.0, y: at.1 }), GA_ROOT) };
    assert!(!ids.contains(&(hit.0 as usize as u64)));

    let windows = d.windows().expect("windows");
    assert!(windows.iter().any(|w| w.id == f.hwnd));
    assert!(windows.iter().all(|w| !ids.contains(&w.id)));
    assert!(!d.front().is_some_and(|id| ids.contains(&id)));
    for id in ids {
        let seen = d.see(&WindowSel::Id(id), &everything());
        assert_eq!(seen.unwrap_err().code, ErrorCode::NotFound);
    }
    let titled = WaitUntil::Window {
        title_contains: "DeskHawk overlay test".into(),
        present: true,
    };
    assert!(!d.wait(seq0, &titled, 200).expect("wait").met);

    // The fixture is read and used as if nothing was over it.
    let again = see_all(&d, &f);
    assert_eq!(el(&again, "button", "Add").r, add.r);
    let query = Query {
        text: "add".into(),
        role: Some("button".into()),
        window: f.sel(),
    };
    assert_eq!(d.find(&query, 1).expect("find")[0].element.r, add.r);
    let step = Step::Invoke {
        target: add.r.clone(),
    };
    let r = one(&d, step);
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    // Colours are read only of a control that no window covers.
    let colors = d.colors(&f.sel(), std::slice::from_ref(&add.r));
    assert_eq!(colors.expect("colors").len(), 1);

    // It moves, gets another title and goes away without a word.
    // SAFETY: a window of the helper this test started.
    unsafe {
        let how = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        SetWindowPos(hwnd(o.titled), None, 30, 30, 0, 0, how).expect("move it");
        SetWindowTextW(hwnd(o.titled), w!("DeskHawk overlay test 2")).expect("rename it");
    }
    std::thread::sleep(Duration::from_millis(400));
    o.stop();
    std::thread::sleep(Duration::from_millis(400));
    let (changes, _) = d.changes_since(seq0);
    assert!(
        changes.iter().all(|c| !ids.contains(&c.window)),
        "{}",
        safe(&changes, &ids)
    );
}

/// The class alone hides nothing: any program can choose it.
#[test]
fn a_window_with_the_class_from_another_program_is_an_ordinary_one() {
    let d = desktop();
    let o = Overlay::started(false);
    assert!(!deskhawk_win::is_own_window(o.titled));
    assert!(!deskhawk_win::is_own_window(o.screen));
    let windows = d.windows().expect("windows");
    assert!(windows.iter().any(|w| w.id == o.titled), "it is listed");
    // And from a program that is trusted it is not.
    assert!(deskhawk_win::add_own_process(o.child.id()));
    assert!(deskhawk_win::is_own_window(o.titled));
    let windows = d.windows().expect("windows");
    assert!(windows.iter().all(|w| w.id != o.titled));
}

/// Lets something happen to the fixture while it holds a step up.
struct During(Box<dyn Fn() + Send + Sync>);

impl StepWatcher for During {
    fn begins(&self, _: &StepNotice) {
        (self.0)();
    }
    fn ends(&self, _: &StepResult) {}
}

/// Run one step and let this happen in the watcher's time.
fn one_during(d: &WinDesktop, step: Step, what: impl Fn() + Send + Sync + 'static) -> StepResult {
    d.watch_steps(Some(Arc::new(During(Box::new(what)))));
    let r = one(d, step);
    d.watch_steps(None);
    r
}

#[test]
fn a_step_acts_on_what_is_there_after_the_watcher() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
    const ID_NAME: i32 = 103;
    const EM_SETPASSWORDCHAR: u32 = 0xCC;
    let mut f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let own = [f.hwnd];

    // The field turns into a password field: what is set shows nowhere.
    let field = fixture_child(&f, ID_NAME).0 as usize;
    let set = Step::Set {
        target: el(&s, "edit", "Name:").r.clone(),
        text: "hunter2".into(),
    };
    let r = one_during(&d, set, move || {
        // SAFETY: a posted message to a control of the fixture this test
        // started.
        unsafe {
            let field = Some(hwnd(field as u64));
            PostMessageW(field, EM_SETPASSWORDCHAR, WPARAM(42), LPARAM(0)).expect("post");
        }
        std::thread::sleep(Duration::from_millis(100));
    });
    assert!(r.step.contains("<7 chars>"), "{}", shown(&r, &own));
    assert!(!format!("{r:?}").contains("hunter2"));

    // It is gone.
    let add = Step::Invoke {
        target: el(&s, "button", "Add").r.clone(),
    };
    let pid = f.child.id();
    let r = one_during(&d, add.clone(), move || {
        let done = Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        assert!(done.is_ok_and(|status| status.success()));
        std::thread::sleep(Duration::from_millis(300));
    });
    assert_eq!(r.effect, Effect::Failed, "{}", shown(&r, &own));
    f.stop();

    // A stop, with a fixture of its own: it is the last thing here.
    let f = Fixture::start(&[]);
    let s = see_all(&d, &f);
    let add = Step::Invoke {
        target: el(&s, "button", "Add").r.clone(),
    };
    let stopped = d.clone();
    let r = one_during(&d, add, move || stopped.stop("test"));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Stopped)),
        "{}",
        shown(&r, &[f.hwnd])
    );
    assert!(r.changes.iter().all(|c| c.window != f.hwnd));
}

/// The app limit as a control's own action meets it: this happens when the
/// engine asks for the last time, and gives the answer.
struct Last<F>(F);

impl<F: Fn() -> Result<()> + Sync> Bounds for Last<F> {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        Nowhere.points(&[])
    }
    fn keyboard(&self) -> Result<()> {
        Nowhere.keyboard()
    }
    fn step(&self, _: &Step) -> Result<()> {
        (self.0)()
    }
}

/// Press "Add" by its own action inside these bounds, and expect that it is
/// turned down with this code and not pressed.
fn add_is_turned_down(d: &WinDesktop, f: &Fixture, last: &dyn Bounds, code: ErrorCode) {
    let s = see_all(d, f);
    let add = Step::Invoke {
        target: el(&s, "button", "Add").r.clone(),
    };
    let seq0 = d.status().seq;
    let r = d.act_within(&add, last).expect("a result");
    assert_eq!(
        (r.effect, r.error, r.route.as_str()),
        (Effect::Refused, Some(code), "none"),
        "{}",
        shown(&r, &[f.hwnd])
    );
    std::thread::sleep(Duration::from_millis(200));
    let (changes, _) = d.changes_since(seq0);
    // The fixture counts the presses in a text of its own.
    let counted =
        |c: &Change| c.window == f.hwnd && matches!(c.kind, ChangeKind::ElementChanged { .. });
    assert!(
        !changes.iter().any(counted),
        "{}",
        safe(&changes, &[f.hwnd])
    );
}

#[test]
fn the_limit_is_asked_right_before_a_controls_own_action() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let narrower = Last(|| Err(Error::new(ErrorCode::OutOfScope, "narrower by now")));
    add_is_turned_down(&d, &f, &narrower, ErrorCode::OutOfScope);
}

#[test]
fn a_stop_that_comes_with_the_last_question_ends_a_controls_own_action() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let stops = Last(|| {
        d.stop("test");
        Ok(())
    });
    add_is_turned_down(&d, &f, &stops, ErrorCode::Stopped);
}

/// Keeps what the engine tells it.
#[derive(Default)]
struct Recorder {
    begun: std::sync::Mutex<Vec<StepNotice>>,
    ended: std::sync::Mutex<Vec<StepResult>>,
    clicked: std::sync::Mutex<Vec<(i32, i32)>>,
}

impl StepWatcher for Recorder {
    fn begins(&self, notice: &StepNotice) {
        self.begun.lock().unwrap().push(notice.clone());
    }
    fn clicks(&self, at: (i32, i32)) {
        self.clicked.lock().unwrap().push(at);
    }
    fn ends(&self, result: &StepResult) {
        self.ended.lock().unwrap().push(result.clone());
    }
}

#[test]
fn a_watcher_is_told_where_a_step_acts_and_no_password() {
    let f = Fixture::start(&[]);
    let d = desktop();
    let s = see_all(&d, &f);
    let watcher = Arc::new(Recorder::default());
    assert!(d.watch_steps(Some(watcher.clone())));
    let add = el(&s, "button", "Add");
    let secret = s.elements.iter().find(|e| e.password).expect("a password");
    let set = |target: &str, text: &str| Step::Set {
        target: target.into(),
        text: text.into(),
    };
    let name = el(&s, "edit", "Name:");
    let steps = [
        Step::Invoke {
            target: add.r.clone(),
        },
        set(&name.r, "hello"),
        set(&secret.r, "hunter2"),
        // Refused: a button takes no text.
        set(&add.r, "x"),
    ];
    let results = d.act(&steps, true);
    d.watch_steps(None);
    one(&d, Step::Wait { ms: 1 });

    let begun = watcher.begun.lock().unwrap();
    assert_eq!(begun.len(), 3);
    assert!(begun.iter().all(|n| n.window == Some(f.hwnd)));
    assert!(begun.iter().all(|n| !n.real_input && n.to.is_none()));
    let window = s.window.rect;
    let inside = |r: Rect| window.contains(r.x, r.y) && window.contains(r.x + r.w, r.y + r.h);
    assert!(begun.iter().all(|n| n.place.is_some_and(inside)));
    assert_eq!(begun[0].place, Some(add.rect));
    assert_eq!(
        (begun[0].role.as_str(), begun[0].name.as_str()),
        ("button", "Add")
    );
    assert_eq!((&begun[1].step, begun[1].secret), (&steps[1], false));
    assert_eq!(begun[2].step, set(&secret.r, ""));
    assert!(begun[2].secret);
    let ended = watcher.ended.lock().unwrap();
    assert_eq!(*ended, results);
    assert_eq!(ended[3].effect, Effect::Refused);
    assert!(!format!("{begun:?} {ended:?}").contains("hunter2"));
}

// ------------------------------------------------ a window read from its picture
//
// The canvas has no controls, so the engine reads its picture: what it
// shows becomes elements with refs `pN`. Text is read by the system's
// recogniser; the tests that need a name say so and pass without one.

/// Can text in a picture be read on this PC?
fn text_can_be_read() -> bool {
    let can = deskhawk_capture::capabilities().ocr;
    if !can {
        eprintln!("no text recogniser on this PC: the checks that need text are skipped");
    }
    can
}

fn pictured(s: &Snapshot) -> Vec<&Element> {
    s.elements
        .iter()
        .filter(|e| has(&e.states, "pixels"))
        .collect()
}

/// The canvas item whose text contains this. The panic message prints
/// canvas content only.
fn item<'a>(s: &'a Snapshot, text: &str) -> &'a Element {
    pictured(s)
        .into_iter()
        .find(|e| e.name.contains(text))
        .unwrap_or_else(|| {
            let have: Vec<String> = s
                .elements
                .iter()
                .map(|e| format!("{} {} {:?}", e.r, e.role, e.name))
                .collect();
            panic!("nothing on the canvas reads {text:?}; it has: {have:?}")
        })
}

/// Tell the canvas its box was pressed, with the message it defines for
/// that. No mouse or keyboard input is involved.
fn press_start_from_outside(c: &Fixture) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
    let main = HWND(c.hwnd as usize as *mut core::ffi::c_void);
    // SAFETY: a posted message to the canvas this test started.
    unsafe { PostMessageW(Some(main), WM_APP + 1, WPARAM(0), LPARAM(0)) }
        .expect("post to the canvas");
}

#[test]
fn a_window_that_only_paints_is_read_from_its_picture() {
    let c = Fixture::canvas(&[]);
    let d = desktop();
    assert!(has(&d.status().capabilities, "pixels"));
    let s = see_all(&d, &c);
    assert!(!s.has_tree, "the canvas has no controls");
    let items = pictured(&s);
    assert!(!items.is_empty(), "the picture gave no items");
    for e in &items {
        assert!(
            e.r.strip_prefix('p')
                .is_some_and(|n| n.parse::<u64>().is_ok()),
            "{} is not a picture ref",
            e.r
        );
        assert!(e.role == "text" || e.role == "image", "role {}", e.role);
        assert_eq!(e.actions, vec!["click".to_string()]);
        let (x, y) = e.rect.center();
        assert!(
            s.window.rect.contains(x, y),
            "{} lies outside the canvas",
            e.r
        );
    }
    assert!(s.total >= items.len());

    // A picture item has no control behind it: only its place can be used.
    let r = one(
        &d,
        Step::Invoke {
            target: items[0].r.clone(),
        },
    );
    assert_eq!(
        (r.effect, r.error, r.route.as_str()),
        (Effect::Refused, Some(ErrorCode::Unsupported), "none"),
        "{}",
        shown(&r, &[c.hwnd])
    );

    if !text_can_be_read() {
        return;
    }
    let start = item(&s, "Start");
    assert_eq!(start.role, "text");
    let count = item(&s, "Count");
    assert!(
        count.rect.y > start.rect.y,
        "the count is painted below the box"
    );

    // A second read hands out the same refs.
    let again = see_all(&d, &c);
    assert_eq!(item(&again, "Start").r, start.r);

    // Text scope keeps the text and drops the rest; find reaches it too.
    let text_only = d
        .see(
            &c.sel(),
            &SeeOptions {
                scope: Scope::Text,
                max: 1000,
                offscreen: true,
            },
        )
        .expect("see");
    assert!(pictured(&text_only).iter().all(|e| e.role == "text"));
    let hits = d
        .find(
            &Query {
                text: "start".into(),
                role: Some("text".into()),
                window: c.sel(),
            },
            5,
        )
        .expect("find");
    assert_eq!(
        hits.first().map(|h| h.element.r.as_str()),
        Some(start.r.as_str())
    );

    // Colours come as data, with no picture: white on the blue box.
    let colors = d
        .colors(&c.sel(), std::slice::from_ref(&start.r))
        .expect("colors");
    assert_eq!(colors.len(), 1);
    assert!(colors[0].fill.name.contains("blue"), "{:?}", colors[0]);
    assert!(
        colors[0]
            .ink
            .as_ref()
            .is_some_and(|ink| ink.name.contains("white")),
        "{:?}",
        colors[0]
    );
}

#[test]
fn a_change_in_the_picture_reaches_the_timeline() {
    if !text_can_be_read() {
        return;
    }
    let c = Fixture::canvas(&[]);
    let d = desktop();
    let s = see_all(&d, &c);
    let start = item(&s, "Start").r.clone();
    item(&s, "Count 0");
    let seq0 = d.status().seq;

    press_start_from_outside(&c);

    let w = d
        .wait(
            seq0,
            &WaitUntil::Text {
                contains: "Count 1".into(),
                window: c.sel(),
            },
            8000,
        )
        .expect("wait");
    assert!(
        w.met,
        "the new count was not read within 8 s:{}",
        safe(&w.changes, &[c.hwnd])
    );
    assert!(
        w.changes.iter().any(|ch| ch.window == c.hwnd),
        "{}",
        safe(&w.changes, &[c.hwnd])
    );
    eprintln!(
        "picture change: met after {} ms:{}",
        w.waited_ms,
        safe(&w.changes, &[c.hwnd])
    );

    // The press turned the box green. The item kept its ref.
    let after = see_all(&d, &c);
    assert_eq!(item(&after, "Start").r, start);
    let colors = d
        .colors(&c.sel(), std::slice::from_ref(&start))
        .expect("colors");
    assert!(
        colors
            .first()
            .is_some_and(|c| c.fill.name.contains("green")),
        "{colors:?}"
    );
}

#[test]
fn a_picture_ref_is_stale_after_the_canvas_stops() {
    let mut c = Fixture::canvas(&[]);
    let d = desktop();
    let s = see_all(&d, &c);
    let r = pictured(&s).first().expect("a picture item").r.clone();
    c.stop();

    // Invoke is refused for a picture item before anything is sent, so
    // this loop never sends input, whatever the ref's state.
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let result = one(&d, Step::Invoke { target: r.clone() });
        if result.error == Some(ErrorCode::StaleRef) {
            assert_eq!(result.effect, Effect::Failed);
            break;
        }
        assert!(
            Instant::now() < until,
            "the ref is not stale 5 s after the canvas stopped: {}",
            shown(&result, &[c.hwnd])
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let never = one(
        &d,
        Step::Invoke {
            target: "p999999".into(),
        },
    );
    assert_eq!(
        never.error,
        Some(ErrorCode::NotFound),
        "{}",
        shown(&never, &[c.hwnd])
    );
}

#[test]
fn limits_and_stop_are_enforced() {
    let d = desktop();

    // More steps than the limit: none runs.
    let too_many = vec![Step::Wait { ms: 1 }; MAX_STEPS + 1];
    let results = d.act(&too_many, false);
    assert_eq!(results.len(), MAX_STEPS + 1);
    assert!(results.iter().enumerate().all(|(i, r)| r.index == i
        && r.effect == Effect::Refused
        && r.error == Some(ErrorCode::Invalid)));

    // Exactly the limit runs.
    let results = d.act(&vec![Step::Wait { ms: 1 }; MAX_STEPS], false);
    assert_eq!(results.len(), MAX_STEPS);
    assert!(results
        .iter()
        .all(|r| r.route == "wait" && r.error.is_none()));

    // Without stop-on-error every step is tried.
    let results = d.act(
        &[
            Step::Invoke {
                target: "e99999999".into(),
            },
            Step::Wait { ms: 1 },
        ],
        false,
    );
    assert_eq!(results[0].effect, Effect::Failed);
    assert_ne!(results[1].effect, Effect::Skipped);

    // A bad selector and a bad wait are errors, not hangs.
    assert_eq!(
        d.see(&WindowSel::All, &SeeOptions::default())
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(
        d.see(&WindowSel::Id(1), &SeeOptions::default())
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    let empty = WaitUntil::Text {
        contains: String::new(),
        window: WindowSel::Focused,
    };
    assert_eq!(d.wait(0, &empty, 10).unwrap_err().code, ErrorCode::Invalid);

    // Opening nothing is refused before the shell is asked.
    let results = d.act(
        &[Step::Open {
            target: "  ".into(),
        }],
        true,
    );
    assert_eq!(
        (results[0].effect, results[0].error),
        (Effect::Refused, Some(ErrorCode::Invalid)),
        "{:?}",
        results[0].detail
    );

    // After a stop nothing acts any more, and reading still works.
    assert_eq!(d.status().state, RunState::Ready);
    d.stop("test stop");
    let status = d.status();
    assert_eq!(status.state, RunState::Stopped);
    assert_eq!(status.reason.as_deref(), Some("test stop"));
    let at = |x, y| Target::Point { x, y };
    let hold = Step::Hold {
        chord: "a".into(),
        ms: 10,
    };
    let mut results = d.act(
        &[
            Step::Wait { ms: 1 },
            Step::Key { chord: "a".into() },
            // On no screen: if the stop ever failed to hold, nothing is dragged.
            Step::Hover {
                target: at(1_000_000, 5),
            },
            drag(at(1_000_000, 5), at(1_000_050, 5)),
            hold.clone(),
        ],
        false,
    );
    results.extend(d.act_within(&hold, &Nowhere));
    results.extend(d.act_within(&drag(at(1_000_000, 5), at(1_000_050, 5)), &Nowhere));
    assert_eq!(results.len(), 7);
    assert!(
        results
            .iter()
            .all(|r| r.effect == Effect::Refused && r.error == Some(ErrorCode::Stopped)),
        "{results:?}"
    );
    assert!(d.windows().is_ok());
}

// ------------------------------------------------------------ real input
//
// Real input goes only to the fixture, and only after
// checking, immediately before, that the fixture is the foreground window.

/// Bring the fixture to the front (it was started with `--activate`; this
/// covers the system having refused that) and wait until it is the
/// foreground window and the person has been idle long enough that the
/// engine will act at once. Panics, sending nothing, when that does not
/// happen within a few seconds.
fn clear_to_send(d: &WinDesktop, f: &Fixture) {
    let until = Instant::now() + Duration::from_secs(8);
    let mut asked = false;
    loop {
        let front = d
            .windows()
            .expect("windows")
            .iter()
            .find(|w| w.focused)
            .map(|w| w.id);
        let state = d.status().state;
        if front == Some(f.hwnd) && state == RunState::Ready {
            return;
        }
        if front != Some(f.hwnd) && state == RunState::Ready && !asked {
            asked = true;
            let r = one(d, Step::Focus { window: f.sel() });
            eprintln!("focus step: effect={:?} error={:?}", r.effect, r.error);
        }
        assert!(
            Instant::now() < until,
            "not sending input: fixture in front = {}, engine state = {state:?}",
            front == Some(f.hwnd)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "takes the foreground for the fixture"]
fn real_focus_brings_the_fixture_to_the_front() {
    let f = Fixture::start(&[]); // shown without being activated
    let d = guarded_desktop();
    let front = |d: &WinDesktop| {
        d.windows()
            .expect("windows")
            .iter()
            .find(|w| w.focused)
            .map(|w| w.id)
    };
    let was_front = front(&d) == Some(f.hwnd);

    // Wait for the person to be idle, as the engine itself would.
    let until = Instant::now() + Duration::from_secs(8);
    while d.status().state != RunState::Ready {
        assert!(
            Instant::now() < until,
            "not taking the foreground: the person is using the machine"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let r = one(&d, Step::Focus { window: f.sel() });
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, format!("focus 0x{:x}", f.hwnd));
    assert!(
        matches!(r.effect, Effect::Confirmed | Effect::NoChange),
        "{}",
        shown(&r, &[f.hwnd])
    );
    assert_eq!(
        front(&d),
        Some(f.hwnd),
        "the fixture is the foreground window after the step"
    );
    eprintln!(
        "focus: fixture in front before = {was_front}, effect = {:?}, {:.0} ms",
        r.effect, r.ms
    );
}

#[test]
#[ignore = "takes the foreground for the fixture"]
fn real_wait_looks_at_the_window_that_owns_the_focused_one() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let open = el(&see_all(&d, &f), "button", "Open dialog").r.clone();
    clear_to_send(&d, &f);
    let r = one(&d, Step::Invoke { target: open });
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));

    // The dialog belongs to the fixture and is in front of it.
    let until = Instant::now() + Duration::from_secs(3);
    let dialog = loop {
        let list = d.windows().expect("windows");
        let front = list.iter().find(|w| w.focused);
        if let Some(w) = front.filter(|w| w.pid == f.pid && w.title == "Fixture Dialog") {
            break w.id;
        }
        assert!(Instant::now() < until, "the dialog is not in front");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(d.owner_of(dialog), Some(f.hwnd));
    assert_eq!(d.owner_of(f.hwnd), None);

    let add = |window, present| WaitUntil::Element {
        query: Query {
            text: "Add".into(),
            role: Some("button".into()),
            window,
        },
        present,
    };
    let seq = d.status().seq;
    // Only the fixture's main window has the button.
    let w = d
        .wait(seq, &add(WindowSel::Id(dialog), true), 300)
        .expect("wait");
    assert!(!w.met, "a window that is named is looked at alone");
    let w = d
        .wait(seq, &add(WindowSel::Focused, true), 3000)
        .expect("wait");
    assert!(w.met, "the owner was not looked at");
    assert!(w.waited_ms < 1500, "waited {} ms", w.waited_ms);
    let count = WaitUntil::Text {
        contains: "Count: 0".into(),
        window: WindowSel::Focused,
    };
    assert!(d.wait(seq, &count, 3000).expect("wait").met);
    let w = d
        .wait(seq, &add(WindowSel::Focused, false), 300)
        .expect("wait");
    assert!(!w.met, "the button is still in the owner");
}

#[test]
#[ignore = "sends a real mouse click to the fixture"]
fn real_click_on_a_point_and_on_an_element() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let add = el(&s, "button", "Add");
    let (x, y) = add.rect.center();
    assert!(
        s.window.rect.contains(x, y),
        "the point is inside the fixture"
    );

    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Click {
            target: Target::Point { x, y },
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, format!("click {x},{y}"));
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Count: 1"),
        "{}",
        shown(&r, &[f.hwnd])
    );

    // On its ref the same click goes out, though the button has an action
    // of its own.
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Click {
            target: Target::Ref(add.r.clone()),
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Count: 2"),
        "{}",
        shown(&r, &[f.hwnd])
    );

    // A click on the ref of the edit lands at its centre, and the keyboard
    // focus follows.
    let edit = el(&s, "edit", "Name:");
    assert!(!has(&edit.actions, "invoke") && !edit.focused);
    let edit = edit.r.clone();
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Click {
            target: Target::Ref(edit.clone()),
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, format!("click {edit}"));
    let after = see_all(&d, &f);
    assert!(
        el(&after, "edit", "Name:").focused,
        "the edit has the keyboard focus after the click"
    );
    eprintln!("second click: {}", shown(&r, &[f.hwnd]));
}

#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_with_a_modifier_and_none_on_the_own_close_button() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let add = el(&s, "button", "Add").r.clone();
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Click {
            target: Target::Ref(add.clone()),
            button: MouseButton::Left,
            count: 1,
            with: "ctrl".into(),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, format!("click {add} with ctrl"));
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Count: 1"),
        "{}",
        shown(&r, &[f.hwnd])
    );

    // A point on the window's own close button is refused like its ref.
    let close = s
        .elements
        .iter()
        .find(|e| has(&e.states, "closes_window"))
        .expect("a close button");
    let (x, y) = close.rect.center();
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Click {
            target: Target::Point { x, y },
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused)),
        "{}",
        shown(&r, &[f.hwnd])
    );
    let (ax, ay) = el(&s, "button", "Add").rect.center();
    let step = drag(Target::Point { x: ax, y: ay }, Target::Point { x, y });
    let r = d.act_within(&step, &Nowhere).expect("a result");
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused)),
        "{}",
        shown(&r, &[f.hwnd])
    );
    see_all(&d, &f);
}

#[test]
#[ignore = "moves the real pointer over the fixture"]
fn real_hover_over_two_buttons() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let add = el(&s, "button", "Add").r.clone();
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Hover {
            target: Target::Ref(add.clone()),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, format!("hover {add}"));
    // The button has no tooltip, and nothing was pressed.
    assert!(
        matches!(r.effect, Effect::NoChange | Effect::Confirmed),
        "{}",
        shown(&r, &[f.hwnd])
    );
    assert_eq!(el(&see_all(&d, &f), "text", "Count: 0").name, "Count: 0");

    // The system gives the buttons of a title bar a tooltip. The close
    // button may be hovered: that presses nothing.
    let close = s
        .elements
        .iter()
        .find(|e| has(&e.states, "closes_window"))
        .expect("a close button");
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Hover {
            target: Target::Ref(close.r.clone()),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    eprintln!("hover over the close button: {}", shown(&r, &[f.hwnd]));
    see_all(&d, &f);
}

#[test]
#[ignore = "drags with the real mouse in the fixture"]
fn real_drag_in_a_list_and_by_the_title_bar() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let (alpha, gamma) = (
        el(&s, "listitem", "Alpha").r.clone(),
        el(&s, "listitem", "Gamma").r.clone(),
    );
    // A list box selects the item under the pointer while the button is down.
    clear_to_send(&d, &f);
    let r = one(
        &d,
        drag(Target::Ref(alpha.clone()), Target::Ref(gamma.clone())),
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, format!("drag {alpha} to {gamma}"));
    let after = see_all(&d, &f);
    assert!(has(&el(&after, "listitem", "Gamma").states, "selected"));
    assert!(!has(&el(&after, "listitem", "Alpha").states, "selected"));

    // The title bar, left of the middle: between the title and the buttons.
    let window = s.window.rect;
    let close = s
        .elements
        .iter()
        .find(|e| has(&e.states, "closes_window"))
        .expect("a close button");
    let (x, y) = (window.x + window.w / 2, close.rect.center().1);
    clear_to_send(&d, &f);
    let r = one(
        &d,
        drag(
            Target::Point { x, y },
            Target::Point {
                x: x - 120,
                y: y - 80,
            },
        ),
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    let moved = see_all(&d, &f).window.rect;
    assert!(
        (moved.x - window.x + 120).abs() <= 2 && (moved.y - window.y + 80).abs() <= 2,
        "from {window:?} to {moved:?}"
    );
    eprintln!("drag by the title bar: {}", shown(&r, &[f.hwnd]));
}

#[test]
#[ignore = "holds a real key down in the fixture"]
fn real_hold_of_a_key() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let edit = el(&s, "edit", "Name:").r.clone();
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Click {
            target: Target::Ref(edit),
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));

    wait_for_focus(&d, &f, "edit", "Name:");
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Hold {
            chord: "shift+a".into(),
            ms: 300,
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, "hold shift+a 300ms");
    assert!(r.ms >= 300.0, "{}", shown(&r, &[f.hwnd]));
    // One press that lasts.
    let after = see_all(&d, &f);
    let value = el(&after, "edit", "Name:")
        .value
        .clone()
        .unwrap_or_default();
    assert!(value.eq_ignore_ascii_case("a"), "the edit holds {value:?}");
}

/// The page moves the keyboard to its password field while the watcher holds
/// the step up. The keys go there, and what they were shows nowhere.
#[test]
#[ignore = "sends real keyboard input to the fixture"]
fn real_typing_that_ends_up_in_a_password_field_is_hidden() {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    const ID_NAME: i32 = 103;
    const ID_SECRET: i32 = 108;
    fn give_keyboard(control: usize) {
        let control = hwnd(control as u64);
        // SAFETY: controls of the fixture this test started; the threads are
        // taken apart again.
        unsafe {
            let (me, other) = (
                GetCurrentThreadId(),
                GetWindowThreadProcessId(control, None),
            );
            assert!(AttachThreadInput(me, other, true).as_bool());
            let _ = SetFocus(Some(control));
            let _ = AttachThreadInput(me, other, false);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    see_all(&d, &f);
    clear_to_send(&d, &f);
    let [name, secret] = [ID_NAME, ID_SECRET].map(|id| fixture_child(&f, id).0 as usize);
    give_keyboard(name);
    wait_for_focus(&d, &f, "edit", "Name:");
    let typed = Step::Type {
        text: "hunter2".into(),
        into: None,
    };
    let r = one_during(&d, typed, move || give_keyboard(secret));
    assert_eq!(r.step, "type <7 chars>", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Unverified, "{}", shown(&r, &[f.hwnd]));
    assert!(!format!("{r:?}").contains("hunter2"));
}

/// The button moves while the watcher holds the step up: the click goes where
/// it is by then.
#[test]
#[ignore = "sends real mouse input to the fixture"]
fn real_click_goes_to_where_the_button_moved() {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    };
    const ID_ADD: i32 = 101;
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    clear_to_send(&d, &f);
    let button = fixture_child(&f, ID_ADD).0 as usize;
    let add = el(&s, "button", "Add");
    let click = Step::Click {
        target: Target::Ref(add.r.clone()),
        button: MouseButton::Left,
        count: 1,
        with: String::new(),
    };
    let r = one_during(&d, click, move || {
        // SAFETY: moves a control of the fixture this test started.
        unsafe {
            let how = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            SetWindowPos(hwnd(button as u64), None, 4, 4, 0, 0, how).expect("move it");
        }
        std::thread::sleep(Duration::from_millis(100));
    });
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
}

#[test]
#[ignore = "types real keystrokes into the fixture"]
fn real_type_into_the_edit() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let edit = el(&s, "edit", "Name:").r.clone();
    let secret = s
        .elements
        .iter()
        .find(|e| e.password)
        .expect("the password edit")
        .r
        .clone();

    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Type {
            text: "abc".into(),
            into: Some(edit.clone()),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, format!("type \"abc\" into {edit}"));
    let after = see_all(&d, &f);
    assert_eq!(el(&after, "edit", "Name:").value.as_deref(), Some("abc"));

    // Typed into the password field, the text is echoed as a length only.
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Type {
            text: "pw".into(),
            into: Some(secret.clone()),
        },
    );
    assert_eq!(r.step, format!("type <2 chars> into {secret}"));
    assert!(
        matches!(r.effect, Effect::Unverified | Effect::Confirmed),
        "{}",
        shown(&r, &[f.hwnd])
    );
    assert!(!format!("{:?}", see_all(&d, &f)).contains("s3cret"));
}

#[test]
#[ignore = "clicks and types in the fixture under an overlay window"]
fn real_input_goes_through_the_tools_own_window() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let watcher = Arc::new(Recorder::default());
    d.watch_steps(Some(watcher.clone()));
    let s = see_all(&d, &f);
    let (add, edit) = (el(&s, "button", "Add"), el(&s, "edit", "Name:"));
    let o = Overlay::start();
    let (x, y) = add.rect.center();
    let click = |target: Target| Step::Click {
        target,
        button: MouseButton::Left,
        count: 1,
        with: String::new(),
    };
    for (count, target) in [(1, Target::Ref(add.r.clone())), (2, Target::Point { x, y })] {
        clear_to_send(&d, &f);
        assert!(
            o.covers(&f, (x, y)),
            "the overlay does not cover the button"
        );
        let r = one(&d, click(target));
        assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
        assert!(
            changed_to(&r.changes, f.hwnd, "name", &format!("Count: {count}")),
            "{}",
            shown(&r, &[f.hwnd])
        );
    }
    clear_to_send(&d, &f);
    assert!(o.covers(&f, edit.rect.center()));
    let typed = Step::Type {
        text: "abc".into(),
        into: Some(edit.r.clone()),
    };
    let r = one(&d, typed.clone());
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    let after = see_all(&d, &f);
    assert_eq!(el(&after, "edit", "Name:").value.as_deref(), Some("abc"));

    // The watcher was told of each, with the place it acted on. A `focus` of
    // `clear_to_send` may be among them.
    let begun = watcher.begun.lock().unwrap();
    let sent: Vec<&StepNotice> = begun.iter().filter(|n| n.real_input).collect();
    let places: Vec<Option<Rect>> = sent.iter().map(|n| n.place).collect();
    let dot = Rect::new(x, y, 1, 1);
    assert_eq!(places, [Some(add.rect), Some(dot), Some(edit.rect)]);
    assert_eq!((&sent[2].step, sent[2].secret), (&typed, false));
}

/// A click with the left button on this ref.
fn click_ref(r: &str) -> Step {
    Step::Click {
        target: Target::Ref(r.into()),
        button: MouseButton::Left,
        count: 1,
        with: String::new(),
    }
}

/// `Stray` says it is where `Banner` is until it has had the focus. The click
/// reaches it, and the watcher is told where the click went.
#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_reaches_a_control_that_is_reported_elsewhere() {
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let (stray, banner) = (el(&s, "button", "Stray"), el(&s, "text", "Banner"));
    assert_eq!(stray.rect, banner.rect, "it is misplaced");
    let there = Rect {
        y: stray.rect.y + stray.rect.h,
        ..stray.rect
    };
    clear_to_send(&d, &f);
    // One of the tool's own windows lies over all of it.
    let o = Overlay::start();
    assert!(o.covers(&f, there.center()));
    let watcher = Arc::new(Recorder::default());
    d.watch_steps(Some(watcher.clone()));
    let r = one(&d, click_ref(&stray.r));
    d.watch_steps(None);
    let said = shown(&r, &[f.hwnd]);
    assert_eq!(r.effect, Effect::Confirmed, "{said}");
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Stray hit 1"),
        "{said}"
    );
    assert!(r.detail.contains("got the keyboard focus"), "{said}");
    assert!(r.detail.contains("went to the new one"), "{said}");
    // The focus came before the click and is an effect of the step.
    assert_eq!(focus_moves(&r), [stray.r.as_str()], "{said}");
    let begun = watcher.begun.lock().unwrap();
    let places: Vec<Option<Rect>> = begun.iter().map(|n| n.place).collect();
    assert_eq!(places, [Some(stray.rect), Some(there)]);
    // The click is told once, where it went.
    assert_eq!(*watcher.clicked.lock().unwrap(), [there.center()]);
    assert_eq!(watcher.ended.lock().unwrap().len(), 1);
}

/// Where the keyboard focus went during a step.
fn focus_moves(r: &StepResult) -> Vec<&str> {
    r.changes
        .iter()
        .filter_map(|c| match &c.kind {
            ChangeKind::FocusMoved { r, .. } => Some(r.as_str()),
            _ => None,
        })
        .collect()
}

/// Scroll the panel of a fixture with `--misplaced`: what stands still in it
/// is misplaced again. A message, no input.
fn scroll_the_panel(f: &Fixture) {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SendMessageW, WM_VSCROLL};
    // SAFETY: a message without pointers to the fixture this test started.
    unsafe {
        let panel = FindWindowExW(Some(hwnd(f.hwnd)), None, w!("DeskHawkMisplaced"), None);
        SendMessageW(panel.expect("the panel"), WM_VSCROLL, None, None);
    }
    // A window read less than 100 ms ago is not read again.
    std::thread::sleep(Duration::from_millis(200));
}

/// `Stray` with the keyboard focus and misplaced all the same: its ref.
fn stray_with_the_focus(d: &WinDesktop, f: &Fixture) -> String {
    let stray = el(&see_all(d, f), "button", "Stray").r.clone();
    clear_to_send(d, f);
    let r = one(d, click_ref(&stray));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    keep_the_focus_on_stray(d, f);
    stray
}

/// Wait until `Stray` says that it has the keyboard focus and is misplaced,
/// giving it the focus again (a message, no input) when it has lost it, and
/// until input can be sent.
fn keep_the_focus_on_stray(d: &WinDesktop, f: &Fixture) {
    use windows::core::w;
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetForegroundWindow, SendMessageW, WM_APP,
    };
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        scroll_the_panel(f);
        let s = see_all(d, f);
        let now = el(&s, "button", "Stray");
        let misplaced = now.rect == el(&s, "text", "Banner").rect;
        if now.focused && misplaced {
            break;
        }
        // SAFETY: a plain query.
        let in_front = unsafe { GetForegroundWindow() } == hwnd(f.hwnd);
        let how = format!(
            "focused = {}, misplaced = {misplaced}, fixture in front = {in_front}, {}",
            now.focused,
            last_hit(&s)
        );
        assert!(
            Instant::now() < until,
            "the test cannot begin, Stray never kept the focus: {how}"
        );
        eprintln!("set-up: the focus is given to Stray again: {how}");
        clear_to_send(d, f);
        // SAFETY: a message without pointers to the fixture this test started.
        unsafe {
            let panel = FindWindowExW(Some(hwnd(f.hwnd)), None, w!("DeskHawkMisplaced"), None);
            // TAKE_FOCUS for STRAY, see `misplaced.rs` of the fixture.
            SendMessageW(panel.expect("the panel"), WM_APP + 1, Some(WPARAM(1)), None);
        }
    }
    clear_to_send(d, f);
}

/// Wait until this control says that it has the keyboard focus.
fn wait_for_focus(d: &WinDesktop, f: &Fixture, role: &str, name: &str) {
    let until = Instant::now() + Duration::from_secs(3);
    while !el(&see_all(d, f), role, name).focused {
        assert!(
            Instant::now() < until,
            "the test cannot go on, {name} never got the focus"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A control that has the focus is reached too, and has the focus afterwards.
#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_reaches_a_control_that_has_the_focus_and_is_reported_elsewhere() {
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let stray = stray_with_the_focus(&d, &f);
    let watcher = Arc::new(Recorder::default());
    d.watch_steps(Some(watcher.clone()));
    let r = one(&d, click_ref(&stray));
    d.watch_steps(None);
    let said = shown(&r, &[f.hwnd]);
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Stray hit 2"),
        "{said}"
    );
    assert!(r.detail.contains("and back"), "{said}");
    let s = see_all(&d, &f);
    let (now, banner) = (el(&s, "button", "Stray"), el(&s, "text", "Banner"));
    assert!(now.focused);
    let begun = watcher.begun.lock().unwrap();
    let places: Vec<Option<Rect>> = begun.iter().map(|n| n.place).collect();
    assert_eq!(places, [Some(banner.rect), Some(now.rect)]);
}

/// The focus goes away and comes back only where the step may act, asked
/// before the way to the page, after it, and before the way back.
#[test]
#[ignore = "sends real mouse input to the fixture"]
fn real_focus_goes_away_and_back_only_where_the_step_may_act() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // Stopped at the first question, or at the second once the page is found,
    // the control keeps the focus. Stopped at the third, the focus is not moved
    // again and the step says where it is.
    for (stop_at, keeps) in [(1, true), (2, true), (3, false)] {
        let f = Fixture::start(&["--activate", "--misplaced"]);
        let d = guarded_desktop();
        let stray = stray_with_the_focus(&d, &f);
        let step = click_ref(&stray);
        if stop_at == 1 {
            let outside = OnlyPoints(|| Err(Error::new(ErrorCode::OutOfScope, "not here")));
            let r = d.act_within(&step, &outside).expect("a result");
            let said = shown(&r, &[f.hwnd]);
            assert!(
                changed_to(&r.changes, f.hwnd, "name", "Banner hit 2"),
                "{said}"
            );
            assert!(r.detail.is_empty(), "{said}");
            keep_the_focus_on_stray(&d, &f);
        }
        let asked = AtomicUsize::new(0);
        let stops = OnlyPoints(|| {
            if asked.fetch_add(1, Ordering::SeqCst) + 1 == stop_at {
                d.stop("test");
            }
            Ok(())
        });
        let r = d.act_within(&step, &stops).expect("a result");
        let said = shown(&r, &[f.hwnd]);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Stopped)),
            "{said}"
        );
        assert_eq!(
            r.detail.contains("moved to the control's page"),
            !keeps,
            "{said}"
        );
        let s = see_all(&d, &f);
        assert_eq!(el(&s, "button", "Stray").focused, keeps, "{said}");
    }

    // The app limit says no while the focus is on the page.
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let stray = stray_with_the_focus(&d, &f);
    let asked = AtomicUsize::new(0);
    let narrows = OnlyPoints(|| match asked.fetch_add(1, Ordering::SeqCst) {
        0 | 1 => Ok(()),
        _ => Err(Error::new(ErrorCode::OutOfScope, "not here")),
    });
    let r = d
        .act_within(&click_ref(&stray), &narrows)
        .expect("a result");
    let said = shown(&r, &[f.hwnd]);
    assert_eq!(r.error, Some(ErrorCode::OutOfScope), "{said}");
    assert!(r.detail.contains("moved to the control's page"), "{said}");
    let s = see_all(&d, &f);
    assert!(!el(&s, "button", "Stray").focused, "{said}");
    assert_eq!(last_hit(&s), "Stray hit 1");
}

/// The faults of the panel, as in `misplaced.rs` of the fixture.
mod fault {
    pub const MUTE: usize = 1;
    pub const NOTES: usize = 2;
    pub const REFUSES: usize = 4;
    pub const PAGE_LATE: usize = 8;
    pub const WALK_LATE: usize = 16;
    pub const GONE: usize = 32;
    pub const NATIVE: usize = 64;
    pub const COVERED: usize = 128;
    pub const OUTSIDE: usize = 256;
    pub const NO_PAGE: usize = 512;
    pub const RESTLESS: usize = 1024;
    pub const STUCK: usize = 2048;
    pub const LOWER: usize = 4096;
    pub const TITLE_BAR: usize = 8192;
    pub const LATE: usize = 16384;
    pub const SLOW_ANSWER: usize = 32768;
    pub const HOPS: usize = 65536;
    pub const PAGE_OPENS: usize = 131072;
    pub const STRAY_OPENS: usize = 262144;
}

/// Give the panel of this window these faults. A message, no input.
fn set_faults(window: u64, faults: usize) {
    use windows::core::w;
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SendMessageW, WM_APP};
    // SAFETY: a message without pointers to the fixture this test started.
    unsafe {
        let panel = FindWindowExW(Some(hwnd(window)), None, w!("DeskHawkMisplaced"), None);
        let panel = panel.expect("the panel");
        SendMessageW(panel, WM_APP + 3, Some(WPARAM(faults)), None);
    }
}

/// What the fixture says was hit last.
fn last_hit(s: &Snapshot) -> String {
    let names = s.elements.iter().map(|e| e.name.as_str());
    let mut hits = names.filter(|n| n.contains(" hit ") || n.starts_with("Count: "));
    hits.next().expect("the counter").to_string()
}

/// How a click on `Stray` with these faults ends: the error, what the detail
/// says (`""` for an empty one), what was hit last and whether `Stray` has the
/// focus in the end.
type Ending = (
    usize,
    Option<ErrorCode>,
    &'static [&'static str],
    &'static str,
    bool,
);

fn check_endings(had_focus: bool, endings: &[Ending]) {
    for (faults, error, says, hit, focused) in endings {
        let f = Fixture::start(&["--activate", "--misplaced"]);
        let d = guarded_desktop();
        let stray = if had_focus {
            stray_with_the_focus(&d, &f)
        } else {
            el(&see_all(&d, &f), "button", "Stray").r.clone()
        };
        clear_to_send(&d, &f);
        set_faults(f.hwnd, *faults);
        let r = one(&d, click_ref(&stray));
        // A call that came too late has ended by then.
        std::thread::sleep(Duration::from_millis(1_000));
        set_faults(f.hwnd, 0);
        let said = format!("faults {faults}: {}", shown(&r, &[f.hwnd]));
        assert_eq!(r.error, *error, "{said}");
        for says in *says {
            assert!(r.detail.contains(says), "{says}: {said}");
        }
        assert_eq!(r.detail.is_empty(), says.is_empty(), "{said}");
        std::thread::sleep(Duration::from_millis(150));
        let s = see_all(&d, &f);
        assert_eq!(last_hit(&s), *hit, "{said}");
        assert_eq!(el(&s, "button", "Stray").focused, *focused, "{said}");
    }
}

#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_says_what_became_of_the_focus_it_gave() {
    use fault::*;
    const GIVEN: &str = "it got the keyboard focus";
    check_endings(
        false,
        &[
            (
                STUCK,
                None,
                &[GIVEN, "did not change"],
                "Banner hit 1",
                true,
            ),
            (
                COVERED,
                None,
                &[GIVEN, "although the app said that something else is there"],
                "Banner hit 1",
                true,
            ),
            (
                RESTLESS,
                None,
                &[GIVEN, "still changing"],
                "Stray hit 1",
                true,
            ),
            (
                REFUSES,
                None,
                &["with an error", "did not change"],
                "Banner hit 1",
                false,
            ),
            // Outside the window: refused before, and still where the place
            // stays wrong.
            (
                OUTSIDE,
                None,
                &[GIVEN, "went to the new one"],
                "Stray hit 1",
                true,
            ),
            (
                OUTSIDE | STUCK,
                Some(ErrorCode::Refused),
                &["covers", "had been moved to the control"],
                "Count: 0",
                true,
            ),
            (
                OUTSIDE | REFUSES,
                Some(ErrorCode::Refused),
                &["covers", "with an error"],
                "Count: 0",
                false,
            ),
            // Too late: no click, and the step does not claim to know.
            (
                LATE,
                Some(ErrorCode::Timeout),
                &["may have moved"],
                "Count: 0",
                true,
            ),
            (
                GONE,
                Some(ErrorCode::StaleRef),
                &["had been moved to the control"],
                "Count: 0",
                true,
            ),
            // A window of the app that was not there before gets no click.
            (
                STRAY_OPENS,
                Some(ErrorCode::Refused),
                &[
                    "window of the app came over",
                    "had been moved to the control",
                ],
                "Count: 0",
                true,
            ),
        ],
    );
}

#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_without_a_correction_goes_on_as_before() {
    use fault::*;
    check_endings(
        false,
        &[
            (NATIVE, None, &[], "Banner hit 1", false),
            (TITLE_BAR, None, &[], "Banner hit 1", false),
            (SLOW_ANSWER, None, &[], "Banner hit 1", false),
        ],
    );
    // A key held down can act on a selection, which a moving focus can change.
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let stray = el(&see_all(&d, &f), "button", "Stray").r.clone();
    for (with, hit) in [("ctrl", "Banner hit 1"), ("shift", "Banner hit 2")] {
        clear_to_send(&d, &f);
        let step = Step::Click {
            target: Target::Ref(stray.clone()),
            button: MouseButton::Left,
            count: 1,
            with: with.into(),
        };
        let r = one(&d, step);
        let s = see_all(&d, &f);
        assert_eq!((last_hit(&s).as_str(), r.detail.as_str()), (hit, ""));
        assert!(!el(&s, "button", "Stray").focused);
    }
}

#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_says_what_became_of_the_focus_that_went_to_the_page() {
    use fault::*;
    check_endings(
        true,
        &[
            (NO_PAGE, None, &[], "Banner hit 2", true),
            (
                REFUSES,
                None,
                &["gives it back with an error"],
                "Banner hit 2",
                false,
            ),
            (
                PAGE_LATE,
                Some(ErrorCode::Timeout),
                &["may have moved"],
                "Stray hit 1",
                false,
            ),
            // The way to the page took too long: the focus stays where it is,
            // also after the step has ended.
            (
                WALK_LATE,
                Some(ErrorCode::Timeout),
                &["no answer"],
                "Stray hit 1",
                true,
            ),
            // A control that answers too late on the way back.
            (
                LATE,
                Some(ErrorCode::Timeout),
                &["to the control's page and may be back"],
                "Stray hit 1",
                true,
            ),
            // The app opens a window as the focus goes to the page: there is
            // no way back past it. Or as it comes back: it gets no click.
            (
                PAGE_OPENS,
                Some(ErrorCode::Refused),
                &["another window came over", "was not put back"],
                "Stray hit 1",
                false,
            ),
            (
                STRAY_OPENS,
                Some(ErrorCode::Refused),
                &["window of the app came over", "page and back"],
                "Stray hit 1",
                true,
            ),
        ],
    );
}

/// The focus that the click gave counts as its effect. What the app did
/// meanwhile is listed and does not.
#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_only_the_given_focus_is_an_effect_from_before_the_click() {
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let stray = el(&see_all(&d, &f), "button", "Stray").r.clone();
    clear_to_send(&d, &f);
    set_faults(f.hwnd, fault::MUTE);
    let r = one(&d, click_ref(&stray));
    let said = shown(&r, &[f.hwnd]);
    assert_eq!(r.effect, Effect::Confirmed, "{said}");
    assert_eq!(focus_moves(&r), [stray.as_str()], "{said}");

    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let stray = stray_with_the_focus(&d, &f);
    set_faults(f.hwnd, fault::MUTE | fault::NOTES);
    let r = one(&d, click_ref(&stray));
    let said = shown(&r, &[f.hwnd]);
    let left = changed_to(&r.changes, f.hwnd, "name", "the field was left");
    assert!(left, "{said}");
    assert_eq!(r.effect, Effect::NoChange, "{said}");
}

/// Lets something happen when a step is told for the second time.
struct AtSecond<F> {
    told: Recorder,
    what: F,
}

impl<F: Fn() + Send + Sync> StepWatcher for AtSecond<F> {
    fn begins(&self, notice: &StepNotice) {
        self.told.begins(notice);
        if self.told.begun.lock().unwrap().len() == 2 {
            (self.what)();
        }
    }
    fn clicks(&self, at: (i32, i32)) {
        self.told.clicks(at);
    }
    fn ends(&self, _: &StepResult) {}
}

/// The click goes to the place that was read last: after the second notice,
/// and after the question about a control that was where it said.
#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_goes_to_the_place_that_was_read_last() {
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let stray = el(&s, "button", "Stray");
    let (x, y) = stray.rect.center();
    let lower = (x, y + stray.rect.h + 10);
    clear_to_send(&d, &f);
    let window = f.hwnd;
    let watcher = Arc::new(AtSecond {
        told: Recorder::default(),
        what: move || set_faults(window, fault::LOWER),
    });
    d.watch_steps(Some(watcher.clone()));
    let r = one(&d, click_ref(&stray.r));
    let said = shown(&r, &[f.hwnd]);
    assert_eq!(watcher.told.begun.lock().unwrap().len(), 2, "{said}");
    assert_eq!(*watcher.told.clicked.lock().unwrap(), [lower], "{said}");
    assert!(r.detail.contains("still changing"), "{said}");

    set_faults(f.hwnd, fault::HOPS);
    clear_to_send(&d, &f);
    watcher.told.clicked.lock().unwrap().clear();
    let r = one(&d, click_ref(&stray.r));
    d.watch_steps(None);
    let said = shown(&r, &[f.hwnd]);
    assert!(r.detail.is_empty(), "{said}");
    assert_eq!(*watcher.told.clicked.lock().unwrap(), [lower], "{said}");
}

/// A window that comes to the front after the second notice, a stop before it.
#[test]
#[ignore = "sends real mouse input to the fixture"]
fn real_second_notice_is_followed_by_a_look_and_not_given_after_a_stop() {
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let stray = el(&see_all(&d, &f), "button", "Stray").r.clone();
    clear_to_send(&d, &f);
    let other = std::sync::Mutex::new(None);
    let other = Arc::new(other);
    let opened = Arc::clone(&other);
    let watcher = Arc::new(AtSecond {
        told: Recorder::default(),
        what: move || {
            let far = Fixture::start(&["--activate", "--x", "40", "--y", "40"]);
            *opened.lock().unwrap() = Some(far);
            std::thread::sleep(Duration::from_millis(200));
        },
    });
    d.watch_steps(Some(watcher.clone()));
    let r = one(&d, click_ref(&stray));
    d.watch_steps(None);
    let said = shown(&r, &[f.hwnd]);
    assert!(r.detail.contains("not in front"), "{said}");
    assert!(r.detail.contains("had been moved to the control"), "{said}");
    assert!(watcher.told.clicked.lock().unwrap().is_empty(), "{said}");
    drop(other.lock().unwrap().take());

    // The place never comes to rest, so the stop comes during the wait.
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let stray = el(&see_all(&d, &f), "button", "Stray").r.clone();
    clear_to_send(&d, &f);
    set_faults(f.hwnd, fault::RESTLESS);
    let watcher = Arc::new(Recorder::default());
    d.watch_steps(Some(watcher.clone()));
    let stopper = Arc::clone(&d);
    let stops = OnlyPoints(move || {
        let d = Arc::clone(&stopper);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            d.stop("test");
        });
        Ok(())
    });
    let r = d.act_within(&click_ref(&stray), &stops).expect("a result");
    d.watch_steps(None);
    let said = shown(&r, &[f.hwnd]);
    assert_eq!(r.error, Some(ErrorCode::Stopped), "{said}");
    assert_eq!(watcher.begun.lock().unwrap().len(), 1, "{said}");
    assert!(watcher.clicked.lock().unwrap().is_empty(), "{said}");
}

/// Another window that is in front, or over the place, when the focus is about
/// to be moved: it is not.
#[test]
#[ignore = "sends real mouse input to the fixture"]
fn real_focus_is_not_moved_behind_another_window() {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE,
    };
    for (activate, why) in [(true, "not in front"), (false, "another window came over")] {
        let f = Fixture::start(&["--activate", "--misplaced"]);
        let d = guarded_desktop();
        let s = see_all(&d, &f);
        let stray = el(&s, "button", "Stray");
        let (x, y) = stray.rect.center();
        clear_to_send(&d, &f);
        let other = std::sync::Mutex::new(None);
        let covers = OnlyPoints(|| {
            let far = ["--x", "40", "--y", "40", "--activate"];
            let window = Fixture::start(&far[..if activate { 5 } else { 4 }]);
            if !activate {
                // SAFETY: moves a window this test started, without giving it
                // the focus.
                unsafe {
                    let how = SWP_NOSIZE | SWP_NOACTIVATE;
                    let on_top = Some(HWND_TOPMOST);
                    SetWindowPos(hwnd(window.hwnd), on_top, x - 200, y - 200, 0, 0, how)
                        .expect("move it");
                }
            }
            std::thread::sleep(Duration::from_millis(200));
            *other.lock().unwrap() = Some(window);
            Ok(())
        });
        let r = d
            .act_within(&click_ref(&stray.r), &covers)
            .expect("a result");
        drop(other.lock().unwrap().take());
        let said = shown(&r, &[f.hwnd]);
        assert_eq!(r.error, Some(ErrorCode::Refused), "{said}");
        assert!(r.detail.contains(why), "{said}");
        // Nothing was moved, and nothing says that it was.
        assert!(!r.detail.contains("focus"), "{said}");
        std::thread::sleep(Duration::from_millis(150));
        let s = see_all(&d, &f);
        assert!(!el(&s, "button", "Stray").focused, "{said}");
        assert_eq!(last_hit(&s), "Count: 0");
    }
}

/// The watcher hears of a click at a point right before it goes out, and of
/// none that is refused.
#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_at_a_point_is_told_when_it_goes_out() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let at = el(&see_all(&d, &f), "button", "Add").rect.center();
    let click = Step::Click {
        target: Target::Point { x: at.0, y: at.1 },
        button: MouseButton::Left,
        count: 2,
        with: String::new(),
    };
    let watcher = Arc::new(Recorder::default());
    d.watch_steps(Some(watcher.clone()));
    clear_to_send(&d, &f);
    let r = one(&d, click.clone());
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(*watcher.clicked.lock().unwrap(), [at]);
    let nowhere = Last(|| Err(Error::new(ErrorCode::OutOfScope, "not here")));
    let r = d.act_within(&click, &nowhere).expect("a result");
    d.watch_steps(None);
    assert_eq!(r.error, Some(ErrorCode::OutOfScope));
    assert_eq!(watcher.clicked.lock().unwrap().len(), 1);
}

/// `Buried` is where it says, under `Banner`: the click goes to its place as
/// it always did. A control that nothing is wrong with is left alone.
#[test]
#[ignore = "sends real mouse clicks to the fixture"]
fn real_click_on_a_covered_control_goes_on_as_before() {
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    clear_to_send(&d, &f);
    let r = one(&d, click_ref(&el(&s, "button", "Buried").r));
    let said = shown(&r, &[f.hwnd]);
    assert!(r.detail.contains("got the keyboard focus"), "{said}");
    assert!(r.detail.contains("did not change"), "{said}");
    let buried = see_all(&d, &f);
    assert!(el(&buried, "button", "Buried").focused, "{said}");
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Banner hit 1"),
        "{said}"
    );
    for (role, name) in [
        ("button", "Add"),
        ("edit", "Name:"),
        ("checkbox", "Enable extra"),
        ("listitem", "Beta"),
    ] {
        clear_to_send(&d, &f);
        let r = one(&d, click_ref(&el(&s, role, name).r));
        let said = shown(&r, &[f.hwnd]);
        assert_eq!(
            (r.effect, r.detail.as_str()),
            (Effect::Confirmed, ""),
            "{said}"
        );
    }
}

/// Lets every point through and answers for the step itself with this.
struct OnlyPoints<F>(F);

impl<F: Fn() -> Result<()> + Sync> Bounds for OnlyPoints<F> {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        Ok(())
    }
    fn keyboard(&self) -> Result<()> {
        Ok(())
    }
    fn step(&self, _: &Step) -> Result<()> {
        (self.0)()
    }
}

/// Giving the focus obeys the app limit and the stop, and other steps than a
/// left click give none.
#[test]
#[ignore = "sends real mouse input to the fixture"]
fn real_focus_for_a_click_is_given_only_where_the_step_may_act() {
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let stray = el(&see_all(&d, &f), "button", "Stray").r.clone();
    let has_focus = |d: &WinDesktop| {
        let s = see_all(d, &f);
        el(&s, "button", "Stray").focused
    };
    let target = || Target::Ref(stray.clone());
    let right = Step::Click {
        target: target(),
        button: MouseButton::Right,
        count: 1,
        with: String::new(),
    };
    for step in [Step::Hover { target: target() }, right] {
        clear_to_send(&d, &f);
        let r = one(&d, step);
        let said = shown(&r, &[f.hwnd]);
        assert_eq!((r.route.as_str(), r.error), ("input", None), "{said}");
        assert!(r.detail.is_empty() && !has_focus(&d), "{said}");
    }

    clear_to_send(&d, &f);
    let outside = OnlyPoints(|| Err(Error::new(ErrorCode::OutOfScope, "not this window")));
    let r = d
        .act_within(&click_ref(&stray), &outside)
        .expect("a result");
    let said = shown(&r, &[f.hwnd]);
    assert!(
        changed_to(&r.changes, f.hwnd, "name", "Banner hit 1"),
        "{said}"
    );
    assert!(r.detail.is_empty() && !has_focus(&d), "{said}");

    clear_to_send(&d, &f);
    let stops = OnlyPoints(|| {
        d.stop("test");
        Ok(())
    });
    let r = d.act_within(&click_ref(&stray), &stops).expect("a result");
    let said = shown(&r, &[f.hwnd]);
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Stopped)),
        "{said}"
    );
    assert!(!has_focus(&d), "{said}");
}

#[test]
#[ignore = "sends a real mouse click to the canvas"]
fn real_click_on_a_picture_item() {
    if !text_can_be_read() {
        return;
    }
    let c = Fixture::canvas(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &c);
    let start = item(&s, "Start").r.clone();
    item(&s, "Count 0");

    clear_to_send(&d, &c);
    let watcher = Arc::new(Recorder::default());
    d.watch_steps(Some(watcher.clone()));
    let r = one(
        &d,
        Step::Click {
            target: Target::Ref(start.clone()),
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
    d.watch_steps(None);
    let at = item(&s, "Start").rect.center();
    assert_eq!(*watcher.clicked.lock().unwrap(), [at]);
    assert_eq!(r.route, "input", "{}", shown(&r, &[c.hwnd]));
    assert_eq!(r.step, format!("click {start}"));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[c.hwnd]));
    item(&see_all(&d, &c), "Count 1");
    eprintln!("click on a picture item: {}", shown(&r, &[c.hwnd]));
}

#[test]
#[ignore = "types real keystrokes into the canvas"]
fn real_type_into_a_picture_item() {
    if !text_can_be_read() {
        return;
    }
    let c = Fixture::canvas(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &c);
    let typed = item(&s, "Typed").r.clone();

    clear_to_send(&d, &c);
    let r = one(
        &d,
        Step::Type {
            text: "hawk".into(),
            into: Some(typed.clone()),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[c.hwnd]));
    // What a picture item is cannot be known, so the text is never echoed.
    assert_eq!(r.step, format!("type <4 chars> into {typed}"));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[c.hwnd]));
    item(&see_all(&d, &c), "hawk");
}

#[test]
#[ignore = "presses a real key in the fixture"]
fn real_key_press() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let edit = el(&s, "edit", "Name:").r.clone();

    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Type {
            text: "ab".into(),
            into: Some(edit),
        },
    );
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));

    wait_for_focus(&d, &f, "edit", "Name:");
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Key {
            chord: "backspace".into(),
        },
    );
    assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, "key backspace");
    let after = see_all(&d, &f);
    assert_eq!(el(&after, "edit", "Name:").value.as_deref(), Some("a"));

    // A chord that does not parse is refused before anything is sent.
    clear_to_send(&d, &f);
    let r = one(
        &d,
        Step::Key {
            chord: "ctrl+nosuchkey".into(),
        },
    );
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Invalid)),
        "{}",
        shown(&r, &[f.hwnd])
    );
}

#[test]
#[ignore = "pastes into the fixture over the person's clipboard"]
fn real_paste_into_the_edit() {
    let f = Fixture::start(&["--activate"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let edit = el(&s, "edit", "Name:").r.clone();
    let secret = s
        .elements
        .iter()
        .find(|e| e.password)
        .expect("the password edit")
        .r
        .clone();
    let text = "\u{4F60}\u{597D} ".repeat(1000);
    let paste = |into: &str| Step::Paste {
        text: text.clone(),
        into: Some(into.to_string()),
    };

    clear_to_send(&d, &f);
    let r = one(&d, paste(&edit));
    if r.error == Some(ErrorCode::Refused) && r.detail == deskhawk_scene::paste::NOT_WHOLE {
        panic!("copy some plain text first");
    }
    // The edit could have taken what the person copied. So its value is
    // compared before anything prints the changes, and is not printed itself.
    let after = see_all(&d, &f);
    let value = el(&after, "edit", "Name:").value.as_deref();
    let told = format!("{:?} {:?} {}", r.effect, r.error, r.detail);
    assert!(
        value == Some(text.as_str()),
        "it holds something else: {told}"
    );
    assert_eq!(r.route, "clipboard", "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
    assert_eq!(r.step, format!("paste <3000 chars> into {edit}"));

    // Nothing is pasted into a password field.
    clear_to_send(&d, &f);
    let r = one(&d, paste(&secret));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused)),
        "{}",
        r.detail
    );
}

// ---------------------------------------------------------------- timing

/// Prints medians over 20 runs. Pattern actions and posted messages only;
/// no real input. Run with `--ignored --nocapture timing_fixture`.
#[test]
#[ignore = "timing run; prints its numbers"]
fn timing_fixture() {
    const RUNS: usize = 20;
    let f = Fixture::start(&[]);
    let d = desktop();
    let first = see_all(&d, &f);
    let add = el(&first, "button", "Add").r.clone();
    let mut count = 0u32;

    // 1. `see`: a full read of the fixture. Calls are spaced out so each one
    //    asks the app again (the engine serves a tracked window from its
    //    model when the model is under 100 ms old and nothing was signalled).
    let (mut see_wall, mut see_read) = (Vec::new(), Vec::new());
    for _ in 0..RUNS {
        std::thread::sleep(Duration::from_millis(150));
        let t = Instant::now();
        let s = see_all(&d, &f);
        see_wall.push(t.elapsed().as_secs_f64() * 1000.0);
        see_read.push(s.read_ms);
    }
    let fresh_reads = see_read.iter().filter(|ms| **ms > 0.0).count();

    // 2. `Invoke` on Add including settle, and 3. how long after the call
    //    returned its change could be read from `changes_since`.
    let (mut invoke_wall, mut visible_after) = (Vec::new(), Vec::new());
    for _ in 0..RUNS {
        std::thread::sleep(Duration::from_millis(200));
        let seq0 = d.status().seq;
        count += 1;
        let want = format!("Count: {count}");
        let t = Instant::now();
        let r = one(
            &d,
            Step::Invoke {
                target: add.clone(),
            },
        );
        invoke_wall.push(t.elapsed().as_secs_f64() * 1000.0);
        let returned = Instant::now();
        assert_eq!(r.effect, Effect::Confirmed, "{}", shown(&r, &[f.hwnd]));
        loop {
            if changed_to(&d.changes_since(seq0).0, f.hwnd, "name", &want) {
                visible_after.push(returned.elapsed().as_secs_f64() * 1000.0);
                break;
            }
            assert!(
                returned.elapsed() < Duration::from_secs(3),
                "the change never became visible"
            );
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    // 4. The event path on its own: a change the engine did not make (a
    //    message posted to the fixture's checkbox), from the post to the
    //    entry being readable with `changes_since`. Nothing asks the engine
    //    to read in between.
    let mut outside = Vec::new();
    for run in 0..RUNS {
        std::thread::sleep(Duration::from_millis(300));
        let seq0 = d.status().seq;
        let on = run % 2 == 0;
        let want = if on { "checked" } else { "unchecked" };
        let t = Instant::now();
        set_check_from_outside(&f, on);
        loop {
            if changed_to(&d.changes_since(seq0).0, f.hwnd, "states", want) {
                outside.push(t.elapsed().as_secs_f64() * 1000.0);
                break;
            }
            assert!(
                t.elapsed() < Duration::from_secs(3),
                "the outside change never reached the timeline"
            );
            std::thread::sleep(Duration::from_micros(500));
        }
    }

    let spread = |v: &[f64]| {
        (
            v.iter().copied().fold(f64::INFINITY, f64::min),
            v.iter().copied().fold(0.0, f64::max),
        )
    };
    let line = |label: &str, v: &mut Vec<f64>| {
        let (lo, hi) = spread(v);
        eprintln!(
            "  {label:<52} median {:>7.2} ms   min {lo:>7.2}   max {hi:>7.2}",
            median(v)
        );
    };
    eprintln!(
        "timing_fixture: {RUNS} runs each, fixture with {} elements (debug build)",
        first.total
    );
    line("see, full read, wall clock", &mut see_wall);
    line("see, read time reported by the engine", &mut see_read);
    eprintln!("  ({fresh_reads} of {RUNS} see calls read the app again)");
    line("invoke Add including settle", &mut invoke_wall);
    line(
        "invoke returned -> change in changes_since",
        &mut visible_after,
    );
    line(
        "outside change -> entry in the timeline (event path)",
        &mut outside,
    );
}

/// The time of a click on a button, and of one on a control that something
/// else lies over. Between two of the latter the button takes the focus.
#[test]
#[ignore = "timing run with real mouse clicks; prints its numbers"]
fn timing_click() {
    const RUNS: usize = 30;
    let f = Fixture::start(&["--activate", "--misplaced"]);
    let d = guarded_desktop();
    let s = see_all(&d, &f);
    let (add, buried) = (el(&s, "button", "Add"), el(&s, "button", "Buried"));
    let stray = el(&s, "button", "Stray");
    // A native button; Chromium content: covered, corrected, corrected with
    // the focus on it, and right at once.
    let mut times: [Vec<f64>; 5] = Default::default();
    for _ in 0..RUNS {
        let targets = [
            (add, ""),
            (buried, "did not"),
            (stray, "it got"),
            (stray, "back"),
            (stray, ""),
        ];
        for (i, (target, says)) in targets.into_iter().enumerate() {
            if i == 3 {
                scroll_the_panel(&f);
            }
            clear_to_send(&d, &f);
            let r = one(&d, click_ref(&target.r));
            assert_eq!(r.route, "input", "{}", shown(&r, &[f.hwnd]));
            assert!(r.detail.contains(says), "{i}: {}", shown(&r, &[f.hwnd]));
            times[i].push(r.ms);
        }
    }
    let [mut plain, mut covered, mut corrected, mut back, mut right] = times;
    eprintln!(
        "timing_click, {RUNS} runs each, median: native button {:.1} ms, covered {:.1} ms, corrected {:.1} ms, page and back {:.1} ms, right {:.1} ms",
        median(&mut plain),
        median(&mut covered),
        median(&mut corrected),
        median(&mut back),
        median(&mut right)
    );
}

// ---------------------------------------------------------------- survey

/// Reads every window on the desktop once cold and once warm and prints
/// counts and timings. Read-only, and nothing but numbers is printed: no
/// title, no app name, no element text.
#[test]
#[ignore = "reads every window on the desktop; prints counts and timings only"]
fn survey_counts_only() {
    let d = desktop();
    let windows = d.windows().expect("windows");
    let accessible = windows.iter().filter(|w| w.accessible).count();
    eprintln!(
        "survey: {} windows listed, {} accessible, {} minimized",
        windows.len(),
        accessible,
        windows.iter().filter(|w| w.minimized).count()
    );

    let everything_in = |id: u64| Query {
        text: String::new(),
        role: None,
        window: WindowSel::Id(id),
    };
    let mut warm = Vec::new();
    let mut total = 0usize;
    let (mut failed, mut no_access) = (0usize, 0usize);
    for (i, w) in windows.iter().enumerate() {
        let t = Instant::now();
        let cold = d.find(&everything_in(w.id), usize::MAX);
        let cold_ms = t.elapsed().as_secs_f64() * 1000.0;
        std::thread::sleep(Duration::from_millis(120));
        let t = Instant::now();
        let again = d.find(&everything_in(w.id), usize::MAX);
        let warm_ms = t.elapsed().as_secs_f64() * 1000.0;
        match (&cold, &again) {
            (Ok(a), Ok(b)) => {
                eprintln!(
                    "  #{:<2} elements {:>5} then {:>5}   cold {:>7.1} ms   warm {:>7.1} ms",
                    i + 1,
                    a.len(),
                    b.len(),
                    cold_ms,
                    warm_ms
                );
                total += b.len();
                warm.push(warm_ms);
                if b.len() < 30 {
                    // A small tree: say what kinds of element it has (kinds
                    // only) and whether it grows when given more time.
                    let mut kinds: std::collections::BTreeMap<&str, usize> =
                        std::collections::BTreeMap::new();
                    for h in b {
                        *kinds.entry(h.element.role.as_str()).or_default() += 1;
                    }
                    std::thread::sleep(Duration::from_millis(1500));
                    let later = d.find(&everything_in(w.id), usize::MAX).map(|h| h.len());
                    let depth = b.iter().map(|h| h.element.depth).max().unwrap_or(0);
                    let empty = b.iter().filter(|h| h.element.rect.is_empty()).count();
                    eprintln!(
                        "      small tree: kinds {kinds:?}, depth {depth}, {empty} with no rectangle; window {}x{}, in front: {}; after 1.5 s more: {later:?} elements",
                        w.rect.w, w.rect.h, w.focused
                    );
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                if e.code == ErrorCode::NoAccess {
                    no_access += 1;
                } else {
                    failed += 1;
                }
                eprintln!(
                    "  #{:<2} not read: {:?}   cold {:>7.1} ms   warm {:>7.1} ms",
                    i + 1,
                    e.code,
                    cold_ms,
                    warm_ms
                );
            }
        }
    }
    let max = warm.iter().copied().fold(0.0, f64::max);
    eprintln!(
        "survey: {} windows read, {} elements in all, warm read median {:.1} ms, max {:.1} ms; no access {}, failed {}",
        warm.len(),
        total,
        median(&mut warm),
        max,
        no_access,
        failed
    );

    let t = Instant::now();
    let hits = d
        .find(
            &Query {
                text: String::new(),
                role: Some("window".into()),
                window: WindowSel::All,
            },
            usize::MAX,
        )
        .expect("find in all windows");
    eprintln!(
        "survey: one find over all windows: {} hits in {:.0} ms",
        hits.len(),
        t.elapsed().as_secs_f64() * 1000.0
    );
}
