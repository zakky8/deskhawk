//! The steps for one window, the monitors, the menu bar and a paste, run for
//! real on the fixture window. All of it is ignored: it shows the window,
//! takes the foreground for it and pastes over the clipboard.
//!
//! Build the fixture first, then run the tests one at a time:
//!
//! ```text
//! cargo build -p deskhawk-fixture
//! cargo test -p deskhawk-win --test real_steps -- --test-threads=1 --ignored real_
//! ```
//!
//! What a step says of itself is checked against what the system says. A
//! test notes down everything that is not as it should be and fails at its
//! end, so that one run tells all of it. Nothing here prints text from a
//! window other than the fixture's, or anything of the clipboard.

#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::place::{Arrange, Display};
use deskhawk_core::{
    Anywhere, Bounds, Desktop, Effect, Error, ErrorCode, LookTarget, Program, Rect, Result,
    RunState, Scope, SeeOptions, Snapshot, Step, StepResult, WindowSel,
};
use deskhawk_win::{WinConfig, WinDesktop};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::DataExchange::CountClipboardFormats;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetMenu, GetMenuState, GetSystemMetrics,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsZoomed, GUITHREADINFO, GUI_INMENUMODE,
    MF_BYCOMMAND, MF_CHECKED, SM_CMONITORS, SM_CXSCREEN, SM_CYSCREEN,
};

// ------------------------------------------------------------------ helpers

struct Fixture {
    child: Child,
    hwnd: u64,
    pid: u32,
}

impl Fixture {
    fn start(extra: &[&str]) -> Fixture {
        let exe = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug")
            .join("deskhawk-fixture.exe");
        assert!(
            exe.exists(),
            "the fixture is not built; run: cargo build -p deskhawk-fixture"
        );
        let mut child = Command::new(&exe)
            .args(["--timeout-s", "60"])
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the fixture starts");
        let stdout = child.stdout.take().expect("fixture stdout");
        let mut fixture = Fixture {
            child,
            hwnd: 0,
            pid: 0,
        };
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx
            .recv_timeout(Duration::from_secs(15))
            .expect("the fixture prints its ready line");
        for word in line.split_whitespace() {
            if let Some(v) = word.strip_prefix("hwnd=") {
                fixture.hwnd = v.parse().unwrap_or(0);
            } else if let Some(v) = word.strip_prefix("pid=") {
                fixture.pid = v.parse().unwrap_or(0);
            }
        }
        assert!(fixture.hwnd != 0 && fixture.pid != 0, "ready line {line:?}");
        fixture
    }

    fn sel(&self) -> WindowSel {
        WindowSel::Id(self.hwnd)
    }

    fn handle(&self) -> HWND {
        HWND(self.hwnd as usize as *mut core::ffi::c_void)
    }

    /// The rectangle of the window as the compositor draws it.
    fn rect(&self) -> Rect {
        let mut r = RECT::default();
        // SAFETY: the out pointer is a local of the size that is passed.
        unsafe {
            DwmGetWindowAttribute(
                self.handle(),
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut r as *mut RECT as *mut core::ffi::c_void,
                std::mem::size_of::<RECT>() as u32,
            )
        }
        .expect("the rectangle of the fixture");
        Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    fn is_there(&self) -> bool {
        // SAFETY: these take any handle value.
        unsafe { IsWindow(Some(self.handle())) }.as_bool()
    }

    /// "normal", "maximized" or "minimized", as the system says.
    fn state(&self) -> &'static str {
        // SAFETY: these take any handle value.
        unsafe {
            if IsIconic(self.handle()).as_bool() {
                "minimized"
            } else if IsZoomed(self.handle()).as_bool() {
                "maximized"
            } else {
                "normal"
            }
        }
    }

    /// Is a menu of the window open, as the system says?
    fn in_menu(&self) -> bool {
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the out pointer is a local whose size is set as asked for.
        unsafe {
            let thread = GetWindowThreadProcessId(self.handle(), None);
            GetGUIThreadInfo(thread, &mut info).is_ok() && info.flags.0 & GUI_INMENUMODE.0 != 0
        }
    }

    /// Does this item of the menu bar have a check mark, as the system says?
    fn is_checked(&self, id: u32) -> bool {
        // SAFETY: plain queries.
        let state = unsafe { GetMenuState(GetMenu(self.handle()), id, MF_BYCOMMAND) };
        state != u32::MAX && state & MF_CHECKED.0 != 0
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The id that the fixture gives its check item (`menu.rs` there).
const STATUS_BAR: u32 = 305;

fn desktop() -> Arc<WinDesktop> {
    WinDesktop::start(WinConfig::default()).expect("the engine starts")
}

fn see_all(d: &WinDesktop, f: &Fixture) -> Snapshot {
    let everything = SeeOptions {
        scope: Scope::All,
        max: 1000,
        offscreen: true,
    };
    d.see(&f.sel(), &everything).expect("see the fixture")
}

fn has_text(d: &WinDesktop, f: &Fixture, text: &str) -> bool {
    see_all(d, f).elements.iter().any(|e| e.name == text)
}

fn one(d: &WinDesktop, step: Step) -> StepResult {
    d.act(&[step], true).remove(0)
}

/// Where the pointer is.
fn pointer() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: the out pointer is a local.
    unsafe { GetCursorPos(&mut at) }.expect("the pointer");
    (at.x, at.y)
}

/// Nothing may be used.
struct Nowhere;

impl Bounds for Nowhere {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        Err(Error::new(ErrorCode::OutOfScope, "nothing is allowed here"))
    }
    fn keyboard(&self) -> Result<()> {
        self.points(&[])
    }
}

/// Wait until the engine would act at once. Fails, with nothing sent, when
/// the person does not pause for that long.
fn quiet(d: &WinDesktop) {
    let until = Instant::now() + Duration::from_secs(8);
    while d.status().state != RunState::Ready {
        assert!(Instant::now() < until, "paused: the person uses the PC");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What a test found, told at its end.
#[derive(Default)]
struct Notes(Vec<String>);

impl Notes {
    fn check(&mut self, ok: bool, what: impl Into<String>) {
        if !ok {
            self.0.push(what.into());
        }
    }

    /// Print the step, without the changes: those can name other windows.
    fn step(&mut self, r: &StepResult, want: (Effect, Option<ErrorCode>)) {
        let told = format!(
            "{}: {:?} {:?} route={} {:.0} ms: {}",
            r.step, r.effect, r.error, r.route, r.ms, r.detail
        );
        println!("{told}");
        assert!(r.error != Some(ErrorCode::Paused), "paused: {told}");
        self.check(
            (r.effect, r.error) == want,
            format!("{told}; wanted {want:?}"),
        );
    }

    fn end(self) {
        assert!(self.0.is_empty(), "\n  {}", self.0.join("\n  "));
    }
}

const DONE: (Effect, Option<ErrorCode>) = (Effect::Confirmed, None);
const REFUSED: (Effect, Option<ErrorCode>) = (Effect::Refused, Some(ErrorCode::Refused));

// ----------------------------------------------------------------- monitors

#[test]
#[ignore = "asks the system for the monitors; shows nothing"]
fn real_displays_are_those_of_the_system() {
    let d = desktop();
    let list = d.displays().expect("the monitors");
    // SAFETY: plain queries.
    let (count, w, h) = unsafe {
        (
            GetSystemMetrics(SM_CMONITORS),
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
        )
    };
    // Monitors that show the same picture count once here.
    assert!(!list.is_empty() && list.len() <= count as usize);
    let main = &list[0];
    assert_eq!((main.number, main.main), (1, true));
    assert_eq!(main.rect, Rect::new(0, 0, w, h));
    for (display, number) in list.iter().zip(1..) {
        assert_eq!(display.number, number);
        assert_eq!(display.main, number == 1);
        let (mut dpi, mut same) = (0, 0);
        let (x, y) = display.rect.center();
        // SAFETY: the out pointers are locals.
        unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same).expect("its scale");
        }
        assert_eq!(display.scale, f64::from(dpi) / 96.0);
    }
}

/// The list names the person's programs, so only counts are told, and none
/// of them is opened.
#[test]
#[ignore = "lists the programs of this PC; prints their number"]
fn real_programs_are_listed_and_a_made_up_one_does_not_open() {
    let d = desktop();
    let began = Instant::now();
    let list = d.programs().expect("the programs");
    let known = list.iter().filter(|p| !p.app.is_empty()).count();
    let took = began.elapsed().as_millis();
    println!(
        "{} programs, {known} with a known app, {took} ms",
        list.len()
    );
    assert!(known > 0);
    let named = |p: &Program| !p.name.trim().is_empty() && !p.id.is_empty();
    assert!(list.iter().all(named), "an entry without a name or an id");
    let mut ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), list.len(), "two entries have the same id");

    let made_up = Program {
        name: "DeskHawk made up".into(),
        app: "deskhawk-made-up".into(),
        id: "deskhawk.made.up.entry".into(),
    };
    quiet(&d);
    let r = d.open_program(&made_up, &Anywhere).expect("a result");
    println!("{:?} {:?} {}", r.effect, r.error, r.detail);
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::NotFound))
    );
}

/// The picture shows the person's windows: only its size is looked at, and
/// the file is gone before anything can fail.
#[test]
#[ignore = "takes a picture of each monitor and deletes it"]
fn real_look_at_a_monitor_has_its_size() {
    let d = desktop();
    for display in d.displays().expect("the monitors") {
        let target = LookTarget::Display(display.number);
        let full = d.look(&target, u32::MAX).expect("a picture");
        assert_eq!(full.rect, display.rect);
        let size = (display.rect.w as u32, display.rect.h as u32);
        assert_eq!((full.width, full.height), size);

        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("monitor-{}.png", std::process::id()));
        let wrote = std::fs::write(&file, &full.png);
        let read = std::fs::File::open(&file).ok().and_then(|f| {
            let reader = png::Decoder::new(BufReader::new(f)).read_info().ok()?;
            Some((reader.info().width, reader.info().height))
        });
        let gone = std::fs::remove_file(&file);
        assert!(wrote.is_ok() && gone.is_ok() && !file.exists());
        assert_eq!(read, Some(size), "the size in the file");

        let small = d.look(&target, 640).expect("a small picture");
        assert_eq!(small.rect, display.rect);
        assert_eq!(small.width.max(small.height), 640.min(size.0.max(size.1)));
    }
    let none = d.look(&LookTarget::Display(99), 640);
    assert_eq!(none.expect_err("no such monitor").code, ErrorCode::NotFound);
}

// ----------------------------------------------------------- one window

/// The two numbers behind the last space of a refusal that names an allowed
/// value: "... the nearest allowed position is 12,34".
fn named(detail: &str, between: char) -> Option<(i32, i32)> {
    let (a, b) = detail.rsplit(' ').next()?.split_once(between)?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn shows_title(rect: &Rect, on: &Display) -> bool {
    let right = (rect.x + rect.w).min(on.rect.x + on.rect.w);
    let wide = (120.0 * on.scale) as i32;
    right - rect.x.max(on.rect.x) >= wide && rect.y >= on.rect.y
}

#[test]
#[ignore = "moves, maximizes and minimizes the fixture window"]
fn real_window_steps_change_the_window() {
    let f = Fixture::start(&["--menu"]);
    let d = desktop();
    let mut notes = Notes::default();
    let arrange = |to: Arrange| {
        quiet(&d);
        let window = f.sel();
        one(&d, Step::Arrange { window, to })
    };
    let first = f.rect();
    assert_eq!(f.state(), "normal");

    let (x, y) = (first.x - 60, first.y - 40);
    notes.step(&arrange(Arrange::Move { x, y }), DONE);
    let want = Rect::new(x, y, first.w, first.h);
    notes.check(f.rect() == want, format!("moved to {:?}", f.rect()));
    let there = (Effect::NoChange, None);
    notes.step(&arrange(Arrange::Move { x, y }), there);

    let (w, h) = (first.w + 30, first.h - 20);
    notes.step(&arrange(Arrange::Resize { w, h }), DONE);
    let placed = Rect::new(x, y, w, h);
    notes.check(f.rect() == placed, format!("sized to {:?}", f.rect()));

    // Off the right edge of the last monitor, and above the first.
    let displays = d.displays().expect("the monitors");
    let edge = displays.iter().map(|m| m.rect.x + m.rect.w).max().unwrap();
    let r = arrange(Arrange::Move { x: edge - 5, y });
    notes.step(&r, REFUSED);
    notes.check(f.rect() == placed, "a refused move moved the window");
    match named(&r.detail, ',') {
        Some((x, y)) => {
            // The place that the refusal names is one that is allowed.
            notes.step(&arrange(Arrange::Move { x, y }), DONE);
            let now = f.rect();
            notes.check((now.x, now.y) == (x, y), format!("moved to {now:?}"));
            let shows = displays.iter().any(|on| shows_title(&now, on));
            notes.check(shows, format!("no title bar to take it by at {now:?}"));
            notes.step(
                &arrange(Arrange::Move {
                    x: placed.x,
                    y: placed.y,
                }),
                DONE,
            );
            notes.check(f.rect() == placed, format!("back at {:?}", f.rect()));
        }
        None => notes.check(false, "no allowed place is named"),
    }

    notes.step(&arrange(Arrange::Maximize), DONE);
    notes.check(f.state() == "maximized", "not maximized");
    let r = arrange(Arrange::Resize { w: 400, h: 300 });
    notes.step(&r, REFUSED);
    notes.step(&arrange(Arrange::Restore), DONE);
    notes.check(f.state() == "normal", "not restored");
    notes.check(f.rect() == placed, format!("restored to {:?}", f.rect()));

    notes.step(&arrange(Arrange::Minimize), DONE);
    notes.check(f.state() == "minimized", "not minimized");
    notes.step(&arrange(Arrange::Move { x, y }), REFUSED);
    notes.step(&arrange(Arrange::Restore), DONE);
    notes.check(f.state() == "normal", "not back");
    notes.check(f.rect() == placed, format!("back at {:?}", f.rect()));

    // Outside the app limit nothing is asked of the window.
    quiet(&d);
    let step = Step::Arrange {
        window: f.sel(),
        to: Arrange::Minimize,
    };
    let r = d.act_within(&step, &Nowhere).expect("a result");
    notes.check(r.effect == Effect::Refused, "minimized outside the limit");
    notes.check(f.state() == "normal", "minimized outside the limit");
    drop(f);

    // Without `--menu` the window has neither borders to size it by nor a
    // box to maximize it.
    let f = Fixture::start(&[]);
    let before = f.rect();
    for to in [Arrange::Resize { w: 700, h: 600 }, Arrange::Maximize] {
        quiet(&d);
        let window = f.sel();
        notes.step(&one(&d, Step::Arrange { window, to }), REFUSED);
    }
    notes.check(f.rect() == before && f.state() == "normal", "it changed");
    notes.end();
}

// --------------------------------------------------------------------- menu

#[test]
#[ignore = "opens the menus of the fixture window"]
fn real_menu_presses_what_the_path_names() {
    let f = Fixture::start(&["--menu", "--activate"]);
    let d = desktop();
    let mut notes = Notes::default();
    let menu = |path: &[&str]| {
        quiet(&d);
        let path = path.iter().map(|name| name.to_string()).collect();
        let window = f.sel();
        let r = one(&d, Step::Menu { window, path });
        // The menus go a moment after the step at most.
        std::thread::sleep(Duration::from_millis(100));
        r
    };

    let pointer_at = pointer();
    // It could be a clock, so a number alone confirms nothing.
    let counted = (Effect::Unverified, None);
    notes.step(&menu(&["File", "Add one"]), counted);
    notes.check(has_text(&d, &f, "Count: 1"), "File > Add one did nothing");
    notes.check(!f.in_menu(), "a menu is open after File > Add one");

    for on in [true, false] {
        notes.step(&menu(&["View", "Status bar"]), DONE);
        notes.check(
            f.is_checked(STATUS_BAR) == on,
            format!("the mark is not {on}"),
        );
        notes.check(!f.in_menu(), "a menu is open after View > Status bar");
    }

    notes.step(&menu(&["View", "Zoom", "Larger"]), DONE);
    notes.check(has_text(&d, &f, "Extra: larger"), "Larger did nothing");
    notes.step(&menu(&["View", "Zoom", "More", "Largest"]), DONE);
    notes.check(has_text(&d, &f, "Extra: largest"), "Largest did nothing");
    notes.check(!f.in_menu(), "a menu is open after four levels");

    for (path, want, says) in [
        (&["View", "Locked"][..], REFUSED, "disabled"),
        (&["File", "Exit"], REFUSED, "close the whole window"),
        (&["File", "Leave"], REFUSED, "shortcut"),
        (&["File", "Close"], REFUSED, "going by its id"),
        (
            &["View", "Nothing"],
            (Effect::Failed, Some(ErrorCode::NotFound)),
            "Status bar",
        ),
        (
            &["View", "Zoom"],
            (Effect::Refused, Some(ErrorCode::Invalid)),
            "Larger",
        ),
    ] {
        let r = menu(path);
        notes.step(&r, want);
        notes.check(
            r.detail.contains(says),
            format!("{path:?} does not say {says}"),
        );
        notes.check(!f.in_menu(), format!("a menu is open after {path:?}"));
        if !f.is_there() {
            notes.check(false, format!("{path:?} closed the window"));
            return notes.end();
        }
    }

    notes.check(pointer() == pointer_at, "the menus moved the pointer");

    // Outside the app limit no menu opens.
    quiet(&d);
    let step = Step::Menu {
        window: f.sel(),
        path: vec!["File".into(), "Add one".into()],
    };
    let r = d.act_within(&step, &Nowhere).expect("a result");
    notes.check(r.effect == Effect::Refused, "a menu outside the limit");
    notes.check(!has_text(&d, &f, "Count: 2"), "pressed outside the limit");

    // A minimized window comes back for it.
    quiet(&d);
    let step = Step::Arrange {
        window: f.sel(),
        to: Arrange::Minimize,
    };
    notes.step(&one(&d, step), DONE);
    notes.step(&menu(&["File", "Add one"]), counted);
    notes.check(
        has_text(&d, &f, "Count: 2"),
        "nothing pressed after coming back",
    );
    notes.check(f.state() == "normal", "it did not come back");

    // An item that opens a dialog: the program is busy with it until the
    // dialog closes.
    let r = menu(&["File", "Ask"]);
    notes.step(&r, DONE);
    let all = d.windows().expect("windows");
    match all.iter().find(|w| w.pid == f.pid && w.id != f.hwnd) {
        Some(dialog) => {
            let s = d.see(&WindowSel::Id(dialog.id), &SeeOptions::default());
            let ok = s.expect("see the dialog").elements.into_iter();
            let ok = ok.filter(|e| e.role == "button" && e.enabled);
            let ok = ok.filter(|e| !e.states.iter().any(|s| s == "closes_window"));
            let target = ok.map(|e| e.r).next().expect("the button of the dialog");
            quiet(&d);
            let step = Step::Invoke { target };
            let r = d.act_within(&step, &Anywhere).expect("a result");
            notes.check(r.error.is_none(), "the dialog did not close");
        }
        None => notes.check(false, "File > Ask opened no dialog"),
    }
    notes.end();
}

// -------------------------------------------------------------------- paste

/// The keyboard may be used so many times, and then no more.
struct KeysFor(AtomicUsize);

impl Bounds for KeysFor {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        Ok(())
    }
    fn keyboard(&self) -> Result<()> {
        let left = self
            .0
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
        let outside = |_| Error::new(ErrorCode::OutOfScope, "no more keys");
        left.map(drop).map_err(outside)
    }
    fn window(&self, _: u64) -> Result<()> {
        Ok(())
    }
}

/// The keyboard may be used only while this window is the one in front, so
/// that one the person clicked into meanwhile gets nothing.
struct KeysIn(u64);

impl Bounds for KeysIn {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        Nowhere.points(&[])
    }
    fn keyboard(&self) -> Result<()> {
        // SAFETY: a plain query.
        let front = unsafe { GetForegroundWindow() };
        if front.0 as usize as u64 == self.0 {
            Ok(())
        } else {
            Err(Error::new(
                ErrorCode::OutOfScope,
                "the fixture is not in front",
            ))
        }
    }
}

/// How many formats the clipboard has. That opens and reads nothing of it.
fn formats() -> i32 {
    // SAFETY: a plain query.
    unsafe { CountClipboardFormats() }
}

/// The parts that `real_paste_into_the_edit` in `fixture.rs` leaves out: a
/// limit that says no before and after the clipboard is lent, and a paste
/// that names no field. What the person copied is never read here. That it
/// came back is told by the step, and by the number of its formats.
#[test]
#[ignore = "pastes into the fixture over the person's clipboard"]
fn real_paste_gives_the_clipboard_back() {
    let f = Fixture::start(&["--activate"]);
    let d = desktop();
    let mut notes = Notes::default();
    let edit = |d: &WinDesktop| {
        let all = see_all(d, &f).elements;
        let found = all.into_iter().find(|e| e.role == "edit" && !e.password);
        found.expect("the edit")
    };
    let into = Some(edit(&d).r);
    let paste = |text: &str, into: &Option<String>, bounds: &dyn Bounds| {
        quiet(&d);
        let (text, into) = (text.to_string(), into.clone());
        d.act_within(&Step::Paste { text, into }, bounds)
            .expect("a result")
    };
    let outside = (Effect::Refused, Some(ErrorCode::OutOfScope));
    let had = formats();
    let mark = d.clipboard_mark().expect("its number");

    let r = paste("one", &into, &KeysFor(AtomicUsize::new(0)));
    notes.step(&r, outside);
    let same = d.clipboard_mark().expect("its number") == mark;
    notes.check(
        same,
        "the clipboard was changed for a paste outside the limit",
    );

    let r = paste("one", &into, &KeysFor(AtomicUsize::new(1)));
    if r.detail == deskhawk_scene::paste::NOT_WHOLE {
        panic!("copy some plain text first");
    }
    notes.step(&r, outside);
    let lent = d.clipboard_mark().expect("its number") != mark;
    notes.check(lent, "the second look came before the clipboard was lent");
    notes.check(
        r.detail == "no more keys",
        "the old content may not be back",
    );
    notes.check(formats() == had, "another number of formats is back");

    // The value could be what the person copied, so it is not printed.
    let holds = |text: &str| edit(&d).value.as_deref() == Some(text);
    notes.check(holds(""), "something was pasted all the same");
    notes.step(&paste("one ", &into, &Anywhere), DONE);
    notes.check(holds("one "), "the field holds something else");
    notes.check(formats() == had, "another number of formats is back");
    notes.step(&paste("two", &None, &KeysIn(f.hwnd)), DONE);
    notes.check(holds("one two"), "the field holds something else");
    notes.check(formats() == had, "another number of formats is back");
    notes.end();
}
