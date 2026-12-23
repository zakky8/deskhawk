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
    MouseButton, Query, Result, RunState, Scope, SeeOptions, Snapshot, Step, StepResult, Target,
    WaitUntil, WindowSel, MAX_STEPS,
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
    let r = one(
        &d,
        Step::Click {
            target: Target::Ref(start.clone()),
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        },
    );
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
        println!("skipped: copy some plain text first");
        return;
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
