use std::sync::atomic::AtomicUsize;

use deskhawk_core::Query;

use super::*;
use crate::fake::FakeDesktop;

/// Writes down every call to the screen, one line each.
#[derive(Clone, Default)]
pub struct Recording {
    calls: Arc<Mutex<Vec<String>>>,
    /// What the pointer says it still needs.
    eta_ms: u64,
    /// Can a picture of the screen contain the drawing?
    in_capture: Arc<AtomicBool>,
    /// Has the drawing stopped working?
    dead: Arc<AtomicBool>,
    /// The drawing thread panics when it is asked something.
    panics: bool,
    /// The area of all monitors, when it is known.
    area: Option<Rect>,
    /// Looked at when the screen is cleared.
    desktop: Option<Arc<FakeDesktop>>,
    /// While a test holds this, the badge does not return.
    hangs: Arc<Mutex<()>>,
}

impl Recording {
    /// From now on the drawing has stopped working.
    pub fn fail(&self) {
        self.dead.store(true, Ordering::Relaxed);
    }

    /// One that also writes down, when it is cleared, that the input of this
    /// desktop has ended by then.
    pub fn over(desktop: Arc<FakeDesktop>) -> Self {
        Self {
            desktop: Some(desktop),
            ..Self::default()
        }
    }

    fn add(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    /// The calls since the last look.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }

    /// The calls so far.
    pub fn all(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// Wait until a call contains this; the drawing has its own thread.
    pub fn wait_for(&self, part: &str) {
        let until = Instant::now() + Duration::from_secs(20);
        while !self.all().iter().any(|call| call.contains(part)) {
            assert!(Instant::now() < until, "no {part:?} in {:#?}", self.all());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn starter(&self) -> Starter {
        let screen = self.clone();
        Box::new(move |_, _| Ok(Box::new(screen)))
    }
}

impl Screen for Recording {
    fn badge(&self, b: Badge) {
        drop(self.hangs.lock().unwrap());
        self.add(format!(
            "badge {:?} [{}] {} | {} | {}",
            b.state, b.who, b.text, b.note, b.stop_hint
        ));
    }
    fn badge_hide(&self) {
        self.add("badge hide".into());
    }
    fn outline(&self, r: Rect) {
        self.add(format!("outline {},{},{},{}", r.x, r.y, r.w, r.h));
    }
    fn outline_end(&self, outcome: Outcome) {
        self.add(format!("outline end {outcome:?}"));
    }
    fn outline_hide(&self) {
        self.add("outline hide".into());
    }
    fn keys(&self, chord: &str) {
        self.add(format!("keys {chord}"));
    }
    fn keys_hide(&self) {
        self.add("keys hide".into());
    }
    fn pointer_label(&self, who: &str) {
        self.add(format!("label {who}"));
    }
    fn pointer_to(&self, x: i32, y: i32) {
        self.add(format!("pointer {x},{y}"));
    }
    fn pointer_clicks(&self, count: u32, right: bool) {
        let button = if right { " right" } else { "" };
        self.add(format!("click {count}{button}"));
    }
    fn pointer_drag_to(&self, x: i32, y: i32) {
        self.add(format!("drag {x},{y}"));
    }
    fn pointer_scroll(&self, dx: i32, dy: i32) {
        self.add(format!("scroll {dx},{dy}"));
    }
    fn pointer_hide(&self) {
        self.add("pointer hide".into());
    }
    fn pointer_writing(&self, on: bool) {
        self.add(format!("writing {on}"));
    }
    fn pointer_eta_ms(&self) -> u64 {
        assert!(!self.panics, "asked to panic");
        self.eta_ms
    }
    fn tray(&self, icon: Option<(State, String)>) {
        self.add(match icon {
            Some((state, tip)) => format!("tray {state:?} {tip}"),
            None => "tray none".into(),
        });
    }
    fn clear(&self) {
        let ended = self.desktop.as_ref().and_then(|d| d.input_ended());
        if ended.is_some() {
            self.add("input has ended".into());
        }
        self.add("clear".into());
    }
    fn area(&self) -> Option<Rect> {
        self.area
    }
    fn alive(&self) -> bool {
        !self.dead.load(Ordering::Relaxed)
    }
    fn in_capture(&self) -> bool {
        self.in_capture.load(Ordering::Relaxed)
    }
}

pub fn settings(mode: &str, pace: &str) -> Settings {
    Settings::read(Some(mode), Some(pace), None, None)
        .unwrap()
        .0
}

fn show() -> (Show, Recording) {
    let recording = Recording::default();
    let show = Show::new(
        Box::new(recording.clone()),
        Box::new(|| None),
        Box::new(|| "Ctrl+Alt+Shift+X stops".into()),
        false,
    );
    assert_eq!(recording.take(), ["tray Idle DeskHawk: idle"]);
    (show, recording)
}

fn me() -> ThreadId {
    std::thread::current().id()
}

const HERE: Rect = Rect {
    x: 100,
    y: 200,
    w: 80,
    h: 30,
};

/// A notice for a step on the control of this role and name.
fn notice(step: Step, role: &str, name: &str) -> StepNotice {
    StepNotice {
        place: Some(HERE),
        role: role.into(),
        name: name.into(),
        ..StepNotice::new(&step, false, false)
    }
}

fn on(r: &str) -> Target {
    Target::Ref(r.into())
}

fn click(target: Target, button: MouseButton, count: u8, with: &str) -> Step {
    Step::Click {
        target,
        button,
        count,
        with: with.into(),
    }
}

fn typed(text: &str, into: Option<&str>) -> Step {
    Step::Type {
        text: text.into(),
        into: into.map(String::from),
    }
}

fn set(target: &str, text: &str) -> Step {
    Step::Set {
        target: target.into(),
        text: text.into(),
    }
}

fn key(chord: &str) -> Step {
    Step::Key {
        chord: chord.into(),
    }
}

fn hold(chord: &str) -> Step {
    Step::Hold {
        chord: chord.into(),
        ms: 300,
    }
}

fn open(target: &str) -> Step {
    Step::Open {
        target: target.into(),
    }
}

fn wait_for(until: WaitUntil) -> Step {
    Step::WaitFor {
        until,
        timeout_ms: 1000,
    }
}

fn ended(effect: Effect, error: Option<ErrorCode>) -> Ending {
    let result = StepResult {
        error,
        ..result("", effect, "")
    };
    Ending::of(&result, None)
}

/// A result of the engine, with this echo of the step and this detail.
fn result(step: &str, effect: Effect, detail: &str) -> StepResult {
    StepResult {
        index: 0,
        step: step.into(),
        effect,
        route: "none".into(),
        detail: detail.into(),
        error: None,
        changes: Vec::new(),
        ms: 1.0,
        window: None,
    }
}

/// The engine refused this step with this detail.
fn refused(step: &str, detail: &str) -> Ending {
    let result = StepResult {
        error: Some(ErrorCode::Refused),
        ..result(step, Effect::Refused, detail)
    };
    Ending::of(&result, None)
}

/// A change of this field of a control.
fn changed(r: &str, name: &str, field: &str, to: &str) -> Change {
    Change {
        seq: 1,
        t_ms: 0,
        window: 1,
        kind: ChangeKind::ElementChanged {
            r: r.into(),
            role: "edit".into(),
            name: name.into(),
            field: field.into(),
            from: String::new(),
            to: to.into(),
        },
    }
}

/// The end of a step on `e3` whose engine read these values, by ref.
fn read_back(values: &[(&str, &str)]) -> Ending {
    let change = |(r, value): &(&str, &str)| changed(r, "", "value", value);
    let result = StepResult {
        changes: values.iter().map(change).collect(),
        ..result("set e3 <4 chars>", Effect::Confirmed, "")
    };
    Ending::of(&result, Some("e3"))
}

// --------------------------------------------------- the line of a step

#[test]
fn every_kind_of_step_has_its_line() {
    use MouseButton::{Left, Middle, Right};
    let button = |step, name| notice(step, "button", name);
    let point = Target::Point { x: 640, y: 360 };
    let at_point = |step| StepNotice {
        place: Some(Rect::new(640, 360, 1, 1)),
        ..StepNotice::new(&step, false, true)
    };
    let bare = |step: Step| StepNotice::new(&step, false, true);
    let r = || "e1".to_string();
    let toggle = |to| Step::Toggle { target: r(), to };
    let expand = |open| Step::Expand { target: r(), open };
    let scroll = |target| Step::Scroll {
        target,
        dx: 0,
        dy: 3,
    };
    let drag = |from| Step::Drag {
        from,
        to: Target::Point { x: 300, y: 500 },
        via: vec![],
        button: Left,
    };
    let to = |notice: StepNotice| StepNotice {
        to: Some(Rect::new(300, 500, 1, 1)),
        ..notice
    };
    let query = |text: &str, role: Option<&str>| Query {
        text: text.into(),
        role: role.map(String::from),
        window: WindowSel::Focused,
    };
    let table = [
        (
            button(click(on("e1"), Left, 1, ""), "Save"),
            r#"Clicking "Save""#,
        ),
        (
            button(click(on("e1"), Left, 2, ""), "notes.txt"),
            r#"Double-clicking "notes.txt""#,
        ),
        (
            button(click(on("e1"), Left, 3, ""), "Text"),
            r#"Triple-clicking "Text""#,
        ),
        (
            button(click(on("e1"), Middle, 1, ""), "Tab"),
            r#"Middle-clicking "Tab""#,
        ),
        (
            at_point(click(point.clone(), Right, 1, "")),
            "Right-clicking at 640,360",
        ),
        (
            button(click(on("e1"), Left, 1, "ctrl+shift"), "Row"),
            r#"Clicking "Row" with Ctrl+Shift"#,
        ),
        (
            button(click(on("e1"), Left, 1, ""), ""),
            r#"Clicking a "button""#,
        ),
        (
            button(Step::Hover { target: on("e1") }, "File"),
            r#"Hovering over "File""#,
        ),
        (
            at_point(Step::Hover {
                target: point.clone(),
            }),
            "Hovering at 640,360",
        ),
        (
            to(button(drag(on("e1")), "Card")),
            r#"Dragging "Card" to 300,500"#,
        ),
        (
            StepNotice {
                to_role: "button".into(),
                to_name: "Done".into(),
                ..to(button(drag(on("e1")), "Card"))
            },
            r#"Dragging "Card" to "Done""#,
        ),
        (
            StepNotice {
                to_role: "list item".into(),
                ..to(button(drag(on("e1")), "Card"))
            },
            r#"Dragging "Card" to a "list item""#,
        ),
        (
            to(at_point(drag(point.clone()))),
            "Dragging from 640,360 to 300,500",
        ),
        (bare(hold("shift")), "Holding Shift"),
        (bare(hold("a")), "Pressing a key"),
        (
            button(Step::Invoke { target: r() }, "Save"),
            r#"Pressing "Save""#,
        ),
        (button(set("e1", "x"), "Name:"), r#"Setting "Name""#),
        (
            button(typed("x", Some("e1")), "File name:"),
            r#"Typing in "File name""#,
        ),
        (bare(typed("x", None)), "Typing"),
        (bare(key("ctrl+s")), "Ctrl+S"),
        (bare(key("s")), "Pressing a key"),
        (
            button(scroll(on("e1")), "Messages"),
            r#"Scrolling "Messages""#,
        ),
        (at_point(scroll(point.clone())), "Scrolling at 640,360"),
        (
            button(toggle(Some(true)), "Enable extra"),
            r#"Ticking "Enable extra""#,
        ),
        (
            button(toggle(Some(false)), "Enable extra"),
            r#"Unticking "Enable extra""#,
        ),
        (
            button(toggle(None), "Enable extra"),
            r#"Toggling "Enable extra""#,
        ),
        (
            button(Step::Select { target: r() }, "Beta"),
            r#"Selecting "Beta""#,
        ),
        (button(expand(true), "Options"), r#"Expanding "Options""#),
        (button(expand(false), "Options"), r#"Collapsing "Options""#),
        (
            bare(Step::Focus {
                window: WindowSel::Title("Notepad".into()),
            }),
            r#"Bringing "Notepad" to the front"#,
        ),
        (
            bare(Step::Focus {
                window: WindowSel::Focused,
            }),
            "Bringing a window to the front",
        ),
        (bare(open("notepad")), "Opening notepad"),
        (bare(Step::Wait { ms: 500 }), "Waiting 500 ms"),
        (bare(Step::Wait { ms: 2_000 }), "Waiting 2 s"),
        (bare(wait_for(WaitUntil::AnyChange)), "Waiting for a change"),
        (
            bare(wait_for(WaitUntil::Quiet { ms: 200 })),
            "Waiting for the screen to settle",
        ),
        (
            bare(wait_for(WaitUntil::Element {
                query: query("OK", None),
                present: true,
            })),
            r#"Waiting for "OK""#,
        ),
        (
            bare(wait_for(WaitUntil::Element {
                query: query("", Some("dialog")),
                present: false,
            })),
            r#"Waiting for a "dialog" to go"#,
        ),
        (
            bare(wait_for(WaitUntil::Window {
                title_contains: "Save As".into(),
                present: true,
            })),
            r#"Waiting for "Save As""#,
        ),
        (
            bare(wait_for(WaitUntil::Text {
                contains: "Done".into(),
                window: WindowSel::Focused,
            })),
            r#"Waiting for "Done""#,
        ),
    ];
    for (notice, text) in &table {
        assert_eq!(line_of(notice), *text);
        // Every kind has a word of its own for what is done.
        let past = View::of(notice).past;
        let verb = text.split(' ').next().unwrap();
        if caps(verb).is_some() {
            assert_eq!(past, format!("pressed {text}"));
        } else {
            assert!(!past.contains("ing "), "{past}");
            assert!(VERBS.iter().any(|(now, _)| *now == verb), "{text}");
        }
        let waits = matches!(notice.step, Step::Wait { .. } | Step::WaitFor { .. });
        let state = if waits { State::Waiting } else { State::Acting };
        assert_eq!(View::of(notice).state, state, "{text}");
    }
}

#[test]
fn open_names_only_the_last_part() {
    for (target, text) in [
        ("notepad", "Opening notepad"),
        ("notepad.exe", "Opening notepad.exe"),
        (
            r"C:\Users\someone\private\notes.txt",
            r#"Opening "notes.txt""#,
        ),
        (r#""C:\My files\a b.txt""#, r#"Opening "a b.txt""#),
        (r"C:\work\C#\notes.txt", r#"Opening "notes.txt""#),
        (
            r"C:\work\report (final), v2.txt",
            r#"Opening "report (final), v2.txt""#,
        ),
        ("Visual Studio Code", r#"Opening "Visual Studio Code""#),
        // It could be an address of the own network as well as a path, and
        // `open` takes it for a path.
        ("docs/notes.txt", "Opening a file"),
        ("localhost/reset/hunter2", "Opening a file"),
        ("LOCALHOST/hunter2", "Opening a file"),
        ("localhost:8080/reset/hunter2", "Opening something"),
        ("intranet/reset/hunter2", "Opening a file"),
        (r"intranet\hunter2", "Opening a file"),
        ("[::1]/hunter2", "Opening a file"),
        ("[::1]:8080/hunter2", "Opening a file"),
        ("[fe80::1.2.3.4]/hunter2", "Opening a file"),
        // More than a name.
        ("example.com;hunter2", "Opening a file"),
        ("example.com,hunter2", "Opening a file"),
        ("C:hunter2", "Opening a file"),
        (r"C:\docs\a.txt:hunter2", "Opening a file"),
        (r"C:\docs\a.txt;hunter2", "Opening a file"),
        // A program and what it is told.
        ("tool.exe --password hunter2", "Opening a file"),
        ("tool --password hunter2", "Opening a file"),
        ("tool.exe hunter2", "Opening a file"),
        ("tool.exe /p:hunter2", "Opening a file"),
        ("tool.exe /p/hunter2", "Opening a file"),
        ("script.py hunter2", "Opening a file"),
        ("my script.py hunter2", "Opening a file"),
        (r"C:\work\script.py hunter2", "Opening a file"),
        // A second path, and a quote in the middle.
        (r"C:\bin\tool C:\docs\hunter2", "Opening a file"),
        (r#"C:\bin\tool "docs\hunter2"#, "Opening a file"),
        // A version is no ending.
        ("Tool 2.0 beta", r#"Opening "Tool 2.0 beta""#),
        // A folder with a dot in its name, and no host.
        (r"my.folder\report.txt", r#"Opening "report.txt""#),
        (r"John.Smith\report.docx", r#"Opening "report.docx""#),
        (r"payroll.2026\bob.xlsx", r#"Opening "bob.xlsx""#),
        (r"example.com\reset\hunter2", "Opening a file"),
        (r"C:\bin\tool.exe -p hunter2", "Opening a file"),
        (r"C:\bin\tool.exe C:\docs\hunter2", "Opening a file"),
        (r#""C:\bin\tool.exe" hunter2"#, "Opening a file"),
        ("notepad docs/hunter2", "Opening a file"),
        (r"notepad C:\docs\hunter2", "Opening a file"),
        ("docs/notes.txt?token=hunter2", "Opening a file"),
        (r"C:\docs\page.html#access_token=hunter2", "Opening a file"),
        (r"C:\docs\someone@hunter2", "Opening a file"),
        (r"C:\docs\a%20hunter2", "Opening a file"),
        ("example.com/reset/hunter2", "Opening example.com"),
        ("example.com:8443/reset/hunter2", "Opening something"),
        ("someone@example.com/hunter2", "Opening a web page"),
        (r".\sub\notes.txt", r#"Opening "notes.txt""#),
        (r"..\sub\notes.txt", r#"Opening "notes.txt""#),
        ("https://user:hunter2/ss@host/", "Opening a web page"),
        ("https://user:hunter2#ss@host", "Opening a web page"),
        ("https://user:hunter2@host", "Opening a web page"),
        // What stands before the first slash is no host here.
        ("https://user:1234/hunter2@host", "Opening a web page"),
        ("http://john:12/34@host.com", "Opening a web page"),
        ("https://a.com:x | Stopped by you", "Opening a web page"),
        ("https://a.com:/x", "Opening a web page"),
        ("https://a.com | Stopped by you", "Opening a web page"),
        ("https://\u{430}pple.com/", "Opening a web page"),
        ("https://example.com:8443/x", "Opening example.com:8443"),
        (
            "https://example.com/reset?token=hunter2#hunter2",
            "Opening example.com",
        ),
        ("HTTPS://example.com?token=hunter2", "Opening example.com"),
        ("www.example.com/reset/hunter2", "Opening www.example.com"),
        // The end of a host is the site it belongs to.
        (
            "https://www.yourbank.com.login.secure.session.evil.example/x",
            "Opening …com.login.secure.session.evil.example",
        ),
        (
            "www.yourbank.com.login.secure.session.evil.example:8443/x",
            "Opening something",
        ),
        (
            "https://www.yourbank.com.login.secure.session.evil.example:8443/x",
            "Opening …com.login.secure.session.evil.example:8443",
        ),
        (
            "https://evil.test:0000000000000000000000000000000000000080",
            "Opening evil.test:80",
        ),
        (
            "https://evil.test:1111111111111111111111111111111111111111/x",
            "Opening evil.test",
        ),
        ("https://evil.test:65536/", "Opening evil.test"),
        (
            "https://a-name-so-long-that-it-does-not-fit-in-one.example/x",
            "Opening …long-that-it-does-not-fit-in-one.example",
        ),
        // Of an ending such as `co.uk` nobody is the owner.
        (
            &format!("http://{}.co.uk/login", "a".repeat(45)),
            &format!("Opening …{}.co.uk", "a".repeat(34)),
        ),
        (
            &format!("http://{}.shop.co.uk/login", "a".repeat(45)),
            "Opening …shop.co.uk",
        ),
        ("mailto:a@b.c?body=hunter2", r#"Opening a "mailto" link"#),
        ("", "Opening something"),
    ] {
        let step = open(target);
        let shown = View::of(&StepNotice::new(&step, false, false));
        assert_eq!(shown.text, text, "{target}");
        assert_eq!((shown.at, shown.keys), (None, None));
        assert!(!text.contains("hunter2") && !text.contains("private"));
    }
}

#[test]
fn names_from_other_programs_are_cleaned_and_stay_in_quotes() {
    let shown = |name: &str| {
        line_of(&notice(
            Step::Invoke {
                target: "e1".into(),
            },
            "",
            name,
        ))
    };
    assert_eq!(shown("Save\r\n\t  as"), r#"Pressing "Save as""#);
    // A name cannot close its quotes and go on in the tool's voice.
    assert_eq!(
        shown("OK\" | DeskHawk: stopped \u{201D}"),
        r#"Pressing "OK' | DeskHawk: stopped '""#
    );
    // Direction overrides, zero-width characters and controls are dropped.
    assert_eq!(
        shown("a\u{202E}b\u{200B}c\u{2066}d\u{7}e\u{FEFF}"),
        r#"Pressing "abcd e""#
    );
    // Nothing that can be shown: the place says it.
    assert_eq!(shown("\u{200B}\u{202E} "), "Pressing at 140,215");
    for unseen in [
        '\u{34F}',
        '\u{17B4}',
        '\u{17B5}',
        '\u{2800}',
        '\u{1BCA0}',
        '\u{1BCA3}',
        '\u{1D173}',
        '\u{1D17A}',
    ] {
        let name = format!("Sa{unseen}ve");
        assert_eq!(shown(&name), r#"Pressing "Save""#, "{name:?}");
    }
    // Quotes that only look like one.
    for quote in [
        '\u{3003}', '\u{5F4}', '\u{2BA}', '\u{1CD3}', '\u{5F2}', '\u{2BE}', '\u{2BF}', '\u{FF9E}',
        '\u{A8}', '\u{385}', '\u{1FED}', '\u{1FEE}',
    ] {
        assert_eq!(shown(&format!("a{quote}b")), r#"Pressing "a'b""#);
    }
    // Marks on no letter could stand for one too.
    for (name, clean) in [
        ("Save\u{2EE} x", "Save' x"),
        ("Save\u{2DD} x", "Save' x"),
        ("Save\u{2F6} x", "Save' x"),
        ("Save\u{2057} x", "Save' x"),
        ("Save\u{309B} x", "Save' x"),
        ("Save\u{1F676} x", "Save' x"),
        ("Save\u{1F677} x", "Save' x"),
        ("Save\u{1F678} x", "Save' x"),
        ("Save \u{30B}x", "Save x"),
        ("Save \u{30E}x", "Save x"),
        ("Save\"\u{30B} x", "Save' x"),
        ("\u{30B}Save", "Save"),
        // Two single ones read as the one that ends a name.
        (
            "Save\"\" Refused: outside the app limit",
            "Save' Refused: outside the app limit",
        ),
        ("Save'' x", "Save' x"),
        ("Save`\u{B4}\u{2019}\u{200B}\u{2032}' x", "Save' x"),
        ("Don\u{2019}t", "Don't"),
    ] {
        assert_eq!(shown(name), format!("Pressing \"{clean}\""), "{name:?}");
    }
    // Two marks in a row can be a letter of some language; a pile is none.
    assert_eq!(shown("e\u{323}\u{302}"), "Pressing \"e\u{323}\u{302}\"");
    assert_eq!(
        shown(&format!("e{}x", "\u{301}".repeat(30))),
        "Pressing \"e\u{301}\u{301}x\""
    );
    for mark in [
        '\u{5BF}',
        '\u{6D6}',
        '\u{730}',
        '\u{7EB}',
        '\u{8E4}',
        '\u{951}',
        '\u{F90}',
        '\u{1CD0}',
        '\u{A8E0}',
        '\u{1E8D0}',
    ] {
        let pile = String::from(mark).repeat(30);
        let two = String::from(mark).repeat(2);
        assert_eq!(shown(&format!("e{pile}x")), format!("Pressing \"e{two}x\""));
    }
    // Words that need their marks: Hebrew, Arabic, Hindi and Thai.
    for word in [
        "\u{5E9}\u{5C1}\u{5B8}\u{5DC}\u{5D5}\u{5B9}\u{5DD}",
        "\u{645}\u{64F}\u{62D}\u{64E}\u{645}\u{651}\u{64E}\u{62F}",
        "\u{939}\u{93F}\u{928}\u{94D}\u{926}\u{940}",
        "\u{917}\u{94B}\u{902}\u{926}",
        "\u{E17}\u{E35}\u{E48}\u{E19}\u{E31}\u{E48}\u{E07}",
    ] {
        assert_eq!(shown(word), format!("Pressing \"{word}\""));
    }
    let long = shown(&"x".repeat(500));
    assert_eq!(long, format!("Pressing \"{}…\"", "x".repeat(NAME_CHARS)));
    // A role comes from the program too.
    let role = line_of(&notice(
        Step::Invoke {
            target: "e1".into(),
        },
        "but\"ton\n",
        "",
    ));
    assert_eq!(role, r#"Pressing a "but'ton""#);
}

#[test]
fn the_colon_of_a_label_is_no_part_of_a_name() {
    for (name, shown) in [
        ("Name:", r#"Setting "Name""#),
        ("Name\u{FF1A}", r#"Setting "Name""#),
        ("Name: \u{200B}", r#"Setting "Name""#),
        ("Name::", r#"Setting "Name:""#),
        ("Ratio 4:3", r#"Setting "Ratio 4:3""#),
        // Nothing is left of these.
        (":", r#"Setting a "edit""#),
        ("\u{FF1A}", r#"Setting a "edit""#),
    ] {
        assert_eq!(line_of(&notice(set("e1", "x"), "edit", name)), shown);
    }
    // Only a colon that ends the whole name, and not one a cut lays bare.
    let long = format!("{}:{}", "x".repeat(NAME_CHARS - 1), "y".repeat(9));
    let cut = format!("Setting \"{}:…\"", "x".repeat(NAME_CHARS - 1));
    assert_eq!(line_of(&notice(set("e1", "x"), "edit", &long)), cut);
}

// -------------------------------------------------------------------- keys

#[test]
fn caps_show_only_keys_that_cannot_be_text() {
    for (chord, shown) in [
        ("ctrl+s", Some("Ctrl+S")),
        ("Control + Shift + s", Some("Ctrl+Shift+S")),
        ("alt+f4", Some("Alt+F4")),
        ("alt+a", Some("Alt+A")),
        ("win+r", Some("Win+R")),
        ("cmd+1", Some("Win+1")),
        ("ctrl+plus", Some("Ctrl+Plus")),
        ("ctrl++", Some("Ctrl+Plus")),
        ("ctrl+-", Some("Ctrl+-")),
        ("ctrl+space", Some("Ctrl+Space")),
        ("enter", Some("Enter")),
        ("shift+tab", Some("Shift+Tab")),
        ("esc", Some("Esc")),
        ("pgdn", Some("Page Down")),
        ("shift+left", Some("Shift+Left")),
        ("f1", Some("F1")),
        ("f24", Some("F24")),
        ("shift", Some("Shift")),
        ("ctrl+alt+delete", Some("Ctrl+Alt+Delete")),
        ("ctrl+alt+win+q", Some("Ctrl+Alt+Win+Q")),
        // Part of a text, or possibly so.
        ("a", None),
        ("A", None),
        ("shift+a", None),
        ("7", None),
        ("shift+7", None),
        (";", None),
        ("+", None),
        ("plus", None),
        ("minus", None),
        ("space", None),
        ("shift+space", None),
        // AltGr on many keyboards.
        ("ctrl+alt+q", None),
        ("ctrl+alt+shift+q", None),
        // Not a key.
        ("", None),
        ("hunter2", None),
        ("ctrl+hunter2", None),
        ("f25", None),
        ("f01", None),
        ("é", None),
    ] {
        assert_eq!(caps(chord).as_deref(), shown, "{chord:?}");
        let view = View::of(&StepNotice::new(&key(chord), false, true));
        match shown {
            Some(caps) => {
                assert_eq!(view.text, caps);
                assert_eq!(view.keys.as_deref(), Some(caps));
            }
            None => {
                assert_eq!(view.text, "Pressing a key");
                assert_eq!(view.keys, None);
            }
        }
    }
}

#[test]
fn the_log_names_only_keys_that_cannot_be_text() {
    let one = Err("<1 key>".to_string());
    let length = |n: usize| Err(format!("<{n} chars>"));
    for (chord, elsewhere, on_a_mac) in [
        ("enter", Ok(()), Ok(())),
        ("shift+tab", Ok(()), Ok(())),
        ("esc", Ok(()), Ok(())),
        ("up", Ok(()), Ok(())),
        ("backspace", Ok(()), Ok(())),
        ("f5", Ok(()), Ok(())),
        ("shift", Ok(()), Ok(())),
        ("ctrl+s", Ok(()), Ok(())),
        ("ctrl++", Ok(()), Ok(())),
        ("win+r", Ok(()), Ok(())),
        ("alt+f4", Ok(()), Ok(())),
        ("cmd+alt+q", Ok(()), Ok(())),
        ("a", one.clone(), one.clone()),
        ("A", one.clone(), one.clone()),
        ("7", one.clone(), one.clone()),
        ("shift+7", one.clone(), one.clone()),
        ("+", one.clone(), one.clone()),
        ("minus", one.clone(), one.clone()),
        ("space", one.clone(), one.clone()),
        // AltGr on many keyboards.
        ("ctrl+alt+q", one.clone(), one.clone()),
        // Option types characters on a Mac. Alt opens menus elsewhere.
        ("alt+a", Ok(()), one.clone()),
        ("shift+alt+a", Ok(()), one.clone()),
        ("option+a", length(8), one.clone()),
        ("opt+a", length(5), one.clone()),
        ("option+left", length(11), Ok(())),
        ("opt+left", length(8), Ok(())),
        ("command+s", length(9), Ok(())),
        // No chord, so perhaps a text.
        ("hunter2", length(7), length(7)),
        ("ctrl+hunter2", length(12), length(12)),
        ("a+b", length(3), length(3)),
        ("\u{e9}", length(1), length(1)),
        ("", length(0), length(0)),
    ] {
        assert_eq!(key_for_log(chord, false), elsewhere, "{chord:?}");
        assert_eq!(key_for_log(chord, true), on_a_mac, "{chord:?} on a Mac");
    }
}

#[test]
fn presence_knows_the_key_names_the_engines_know() {
    use deskhawk_scene::keys::parse_chord;
    let mut names: Vec<String> = "ctrl control shift alt win meta cmd enter return esc escape tab \
        space backspace delete del insert home end pageup pgup pagedown pgdn up down left right \
        plus minus = - [ ] \\ ; ' , . / `"
        .split_whitespace()
        .map(String::from)
        .collect();
    names.extend((1..=24).map(|n| format!("f{n}")));
    names.extend(('a'..='z').chain('0'..='9').map(String::from));
    for name in &names {
        // With Win in it, every key has caps.
        let chord = format!("win+{name}");
        assert!(parse_chord(name).is_ok(), "{name}");
        assert!(caps(&chord).is_some(), "{name}");
    }
    // And no more than those.
    let others = [
        "f0",
        "f25",
        "f01",
        "f+1",
        "printscreen",
        "x1",
        "hunter2",
        "_",
        "!",
        "é",
    ];
    for name in others {
        assert!(parse_chord(name).is_err(), "{name}");
        assert!(caps(&format!("win+{name}")).is_none(), "{name}");
    }
}

#[test]
fn the_caps_of_a_key_go_when_a_step_without_one_begins() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let steps = [
        (notice(key("enter"), "", ""), Some("keys Enter")),
        (
            notice(typed("sent", Some("e3")), "edit", "Name"),
            Some("keys hide"),
        ),
        (notice(set("e3", "sent"), "edit", "Name"), None),
    ];
    for (step, call) in steps {
        show.begin(me(), "a".into(), View::of(&step), now);
        let calls = screen.take();
        let keys = calls.iter().find(|c| c.starts_with("keys"));
        assert_eq!(keys.map(String::as_str), call, "{calls:?}");
        show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    }
}

#[test]
fn a_secret_key_shows_no_caps() {
    for step in [key("ctrl+s"), hold("shift"), key("p")] {
        // Also when a backend forgot to blank the chord.
        let told = StepNotice {
            step: step.clone(),
            ..StepNotice::new(&step, true, true)
        };
        let view = View::of(&told);
        assert_eq!(view.text, "Pressing a key");
        assert_eq!(view.keys, None);
    }
}

/// The words of `open`, waits and lines for a step that has ended.
#[test]
fn a_step_that_ended_is_told_in_the_past() {
    for (line, done) in [
        (r#"Clicking "Save""#, r#"clicked "Save""#),
        (
            r#"Double-clicking "a" with Ctrl"#,
            r#"double-clicked "a" with Ctrl"#,
        ),
        ("Hovering at 640,360", "hovered at 640,360"),
        (
            r#"Dragging "Card" to "Done""#,
            r#"dragged "Card" to "Done""#,
        ),
        ("Ctrl+A", "pressed Ctrl+A"),
        ("Pressing a key", "pressed a key"),
        ("Holding Shift", "held Shift"),
        (r#"Setting "Name""#, r#"set "Name""#),
        ("Typing", "typed"),
        (r#"Typing in "File name""#, r#"typed in "File name""#),
        (r#"Unticking "Extra""#, r#"unticked "Extra""#),
        (
            r#"Bringing "Notepad" to the front"#,
            r#"brought "Notepad" to the front"#,
        ),
        ("Opening notepad", "opened notepad"),
        ("Waiting 2 s", "waited 2 s"),
        (r#"Waiting for "Save As""#, r#"waited for "Save As""#),
        (r#"Waiting for "OK" to go"#, r#"waited for "OK" to go"#),
    ] {
        assert_eq!(past(line), done);
    }
}

#[test]
fn a_wait_says_how_long_it_really_is() {
    for (ms, text) in [
        (0, "Waiting 0 ms"),
        (999, "Waiting 999 ms"),
        (1_000, "Waiting 1 s"),
        (1_500, "Waiting 1.5 s"),
        (1_980, "Waiting 2 s"),
        (2_000, "Waiting 2 s"),
        (45_000, "Waiting 45 s"),
        (45_001, "Waiting 45 s"),
        (u64::MAX, "Waiting 45 s"),
    ] {
        let notice = StepNotice::new(&Step::Wait { ms }, false, false);
        assert_eq!(line_of(&notice), text);
    }
}

// ------------------------------------------------------------------ typing

#[test]
fn typed_text_is_shown_only_once_it_was_read_back() {
    for step in [typed("sent text", Some("e3")), set("e3", "sent text")] {
        let (mut show, screen) = show();
        let now = Instant::now();
        let view = View::of(&notice(step, "edit", "Name:"));
        show.begin(me(), "claude".into(), view, now);
        let begun = screen.take();
        let named = |c: &String| c.contains(r#"ing in "Name" |"#) || c.contains(r#"ting "Name" |"#);
        assert!(begun.iter().any(named), "{begun:?}");
        let values = [("e9", "another control"), ("e3", "read\nback"), ("e2", "x")];
        show.end(me(), "claude".into(), read_back(&values), now);
        let mut ended = screen.take();
        assert_eq!(ended, ["writing false", "outline end Confirmed"]);
        show.tick(now + GRACE);
        ended.extend(badges(&screen));
        let line = r#"badge Idle [claude] Confirmed: "Name" is "read back" |"#;
        assert!(ended[2].starts_with(line), "{ended:?}");
        assert!(!format!("{begun:?}{ended:?}").contains("sent"));
    }
}

#[test]
fn without_a_value_read_back_no_text_is_shown() {
    let now = Instant::now();
    let secret = |step: Step| StepNotice {
        // As if a backend had forgotten to blank the text.
        step: step.clone(),
        place: Some(HERE),
        ..StepNotice::new(&step, true, true)
    };
    for (notice, values) in [
        // No value, and the value of another control only.
        (notice(typed("sent", Some("e3")), "edit", ""), vec![]),
        (notice(set("e3", "sent"), "edit", ""), vec![("e4", "other")]),
        // Which control was typed into is not known.
        (notice(typed("sent", None), "", ""), vec![("e3", "other")]),
        // Nothing left to show.
        (
            notice(set("e3", "sent"), "edit", ""),
            vec![("e3", "\u{200B}")],
        ),
        // A secret step, whatever the result says.
        (secret(typed("sent", Some("e3"))), vec![("e3", "sent")]),
        (secret(set("e3", "sent")), vec![("e3", "sent")]),
    ] {
        let (mut show, screen) = show();
        show.begin(me(), "claude".into(), View::of(&notice), now);
        show.end(me(), "claude".into(), read_back(&values), now);
        show.tick(now + GRACE);
        let calls = screen.all();
        let done = |c: &String| c.contains("Confirmed: typed") || c.contains("Confirmed: set");
        assert!(calls.iter().any(done), "{calls:?}");
        let all = format!("{calls:?}");
        assert!(!all.contains("sent") && !all.contains("other"), "{all}");
    }
}

#[test]
fn a_name_that_says_it_holds_a_secret_is_known() {
    for name in [
        "PIN",
        "Enter your PIN:",
        "API key",
        "One-time code",
        "Password (again)",
        "Security code",
        "passwd",
        "PWD",
        "Passcode",
        "passphrase",
        "OTP",
        "Client secret",
        "access_token",
        "CVV",
        "cvc",
        "CVN",
        "2FA",
        "MFA code",
        "Verification code",
        "Access code",
        "Recovery\ncode",
        "Private key",
        "Secret key",
        // Characters that are not seen do not hide the word.
        "P\u{200B}IN",
        "Pass\u{34F}word",
        "P\u{336}I\u{336}N\u{336}",
        // Written together with something else.
        "txtPassword",
        "ConfirmPassword",
        "NewPassword",
        "Password2",
        "Passwords",
        "CVV2",
        "CVC2",
        "PIN1",
        "PINs",
        "Passkey",
        "apikey",
        "ApiKey",
        "SecurityCode",
        "securitycode",
        "txtPin",
        "PINCode",
        "PIN2Confirm",
        "Login2FA",
        "smsOtp",
        "Tokenizer",
        // Letters that only look like these, or are as wide as Chinese ones.
        "P\u{430}ssword",
        "\u{420}IN",
        "\u{3A1}IN",
        "\u{FF30}\u{FF29}\u{FF2E}",
        "\u{FF50}\u{FF49}\u{FF4E}",
        "\u{1D40F}\u{1D408}\u{1D40D}",
        "p\u{E1}ssword",
        "pa\u{301}ssword",
        "P\u{C1}SSWORD",
        "P\u{ED}n",
        "Pass\u{2011}word",
        "P\u{2011}IN",
        "user\u{2010}pin",
        "PIN\u{2011}code",
        // A short word inside one without capitals.
        "txtpin",
        "mypin",
        "mypins",
        "userpwd",
        "newpwd",
        "cardcvv",
        "enterpin",
        "pincode",
        "pincode2",
        "pinentry",
        "USERPIN",
        "otpcode",
        "onetimecode",
        // In two words.
        "Pass phrase",
        "Pass word",
        "Pass code",
        "pass_code",
        "Pass",
        "user_pass",
        "userpass",
        "txtPass",
        "Access key",
        "Login code",
        "Auth code",
        "Authentication code",
        "Backup code",
        "SMS code",
        "Seed phrase",
        "Recovery phrase",
        "Encryption key",
        "Card number",
        "SSN",
        "CSC",
        // Letter by letter.
        "P I N",
        "P.I.N.",
        "Enter P-I-N",
        "p a s s w o r d",
        "C V V 2",
        // Capitals, and small letters right after them.
        "PINcode",
        "OTPcode",
        "CVVcode",
        "SSNfield",
        "PWDfield",
        "PWDbox",
        "PINinput",
        "PINentry",
        "PINnumber",
        "PINpad",
        "MFAcode",
        "2FAcode",
        "userPINcode",
        "edtPINcode",
        "ATMPINcode",
        "enterPINhere",
        "txtPINbox",
        "PINCODE",
        "PIN_code",
        "2FACode",
        "pInCode",
        "Security answer",
        "SecurityAnswer",
        "Security question",
        "Credit card",
        "creditCardNo",
        "License key",
        "LICENCE KEY",
        "Secret answer",
        "Signing key",
        "SSH key",
        "sshKey",
        "Master key",
        // The common words for a password in five more languages.
        "Passwort",
        "Neues Passwort:",
        "txtPasswort2",
        "P\u{E4}sswort",
        "Pa\u{DF}wort",
        "P\u{430}sswort",
        "Kennwort",
        "Kenn-Wort",
        "Geheimzahl",
        "Geheime code",
        "Contrase\u{F1}a",
        "CONTRASE\u{D1}A",
        "Contrasen\u{303}a:",
        "contrasena",
        "nuevaContrase\u{F1}a",
        "Clave de acceso",
        "Mot de passe",
        "mot_de_passe",
        "MotDePasse",
        "Mots de passe",
        "Senha",
        "Confirmar senha",
        "Palavra-passe",
        "Palavras-passe",
        "Wachtwoord",
        "Wacht woord",
        "nieuwWachtwoord",
    ] {
        assert!(names_a_secret(name), "{name:?}");
    }
    for name in [
        "Shipping address",
        "Opinion",
        "Spinner",
        "Pinterest",
        "ShippingAddress2",
        "Spinner2",
        "TopInfo",
        "Name:",
        "File name:",
        "Code",
        "Key",
        "Code security",
        "Zip code",
        "",
        "Search",
        "File name",
        "Spin",
        "Spins",
        "Pink",
        "Ping",
        "Compass",
        "Passenger",
        "Shopping cart",
        "Gr\u{F6}\u{DF}e",
        "Pr\u{E9}nom",
        "\u{418}\u{43C}\u{44F}",
        "\u{540D}\u{524D}",
        "Plan B 2",
        "Pinned",
        "PinnedItems",
        "Shipping",
        "Mapping",
        "Pinpoint",
        "SpinBox",
        "HTMLView",
        "XMLSpinner",
        "URLbox",
        "Master volume",
        // What the pages say is not recognised.
        "\u{41F}\u{418}\u{41D}",
        "P1N",
        "Passw0rd",
        "\u{41F}\u{430}\u{440}\u{43E}\u{43B}\u{44C}",
        "\u{30D1}\u{30B9}\u{30EF}\u{30FC}\u{30C9}",
        "Has\u{142}o",
        "PUK",
        // Ordinary words of those languages that begin or end like them.
        "Kennung",
        "Kennzeichen",
        "Stichwort",
        "Passagier",
        "Gehe zu",
        "Contrato",
        "Contraste",
        "Clavier",
        "Mot cl\u{E9}",
        "Passeport",
        "Nom du passager",
        "Palavra",
        "Sender",
        "Wachtlijst",
        "Trefwoord",
        "Credit",
        "Credit limit",
        "License",
        "Question",
    ] {
        assert!(!names_a_secret(name), "{name:?}");
    }
}

#[test]
fn the_line_says_not_read_only_of_a_field_that_is_not() {
    let says = |notice: StepNotice| {
        let (mut show, screen) = show();
        show.begin(me(), "a".into(), View::of(&notice), Instant::now());
        badges(&screen).remove(0)
    };
    let says = |notice| {
        let badge = says(notice);
        badge.split(" |").next().unwrap().to_string()
    };
    let password = StepNotice {
        name: "Password".into(),
        ..StepNotice::new(&set("e3", "sent"), true, true)
    };
    assert_eq!(
        says(password),
        r#"badge Acting [a] Setting "Password", not read, not shown"#
    );
    // The engine reads this one like any other. Only presence leaves it out.
    let pin = notice(set("e3", "sent"), "edit", "PIN");
    assert_eq!(says(pin), r#"badge Acting [a] Setting "PIN""#);
    let bare = StepNotice::new(&typed("sent", None), false, true);
    assert_eq!(says(bare), "badge Acting [a] Typing");
}

#[test]
fn the_line_of_a_step_that_writes_says_when_the_text_is_not_read() {
    let secret = |step: Step, name: &str| StepNotice {
        name: name.into(),
        ..StepNotice::new(&step, true, true)
    };
    for (told, line, past) in [
        (
            secret(typed("sent", Some("e3")), "Password:"),
            r#"Typing in "Password", not read, not shown"#,
            r#"typed in "Password", not read, not shown"#,
        ),
        (
            secret(set("e3", "sent"), "Password:"),
            r#"Setting "Password", not read, not shown"#,
            r#"set "Password", not read, not shown"#,
        ),
        // The name gives way, not the words after it.
        (
            secret(typed("sent", Some("e3")), &"n".repeat(99)),
            r#"Typing in "nnnnnnnnnnnnnnnn…", not read, not shown"#,
            r#"typed in "nnnnnnnnnnnnnnnn…", not read, not shown"#,
        ),
        // Where the text goes is not known.
        (
            secret(typed("sent", None), ""),
            "Typing, not read, not shown",
            "typed, not read, not shown",
        ),
        (
            notice(typed("sent", Some("e3")), "edit", "File name"),
            r#"Typing in "File name""#,
            r#"typed in "File name""#,
        ),
    ] {
        let recording = Recording::default();
        let limit = || Some("Chrome only".to_string());
        let hint = Box::new(|| "x stops".to_string());
        let mut show = Show::new(Box::new(recording.clone()), Box::new(limit), hint, false);
        let now = Instant::now();
        show.begin(me(), "a".into(), View::of(&told), now);
        // The app limit leaves its room to the words that may not be cut.
        let note = if told.secret { "" } else { "Chrome only" };
        let badge = format!("badge Acting [a] {line} | {note} | x stops");
        let calls = recording.take();
        assert!(calls.contains(&badge), "{badge}: {calls:?}");
        show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
        show.tick(now + GRACE);
        let badge = format!("badge Idle [a] Confirmed: {past} | {note} | x stops");
        let calls = recording.take();
        assert!(calls.contains(&badge), "{badge}: {calls:?}");
    }
}

/// The overlay keeps these words whole, and shortens the name before them,
/// only when the text of the badge ends with exactly them.
#[test]
fn nothing_follows_the_words_that_a_text_is_not_read() {
    let now = Instant::now();
    let other = another();
    let names = [
        "",
        "Password",
        "Password:",
        "a \"quote\" and more of it",
        &"n".repeat(99),
    ];
    for step in [
        typed("sent", Some("e3")),
        typed("sent", None),
        set("e3", "sent"),
    ] {
        for name in names {
            for role in ["", "edit"] {
                let recording = Recording::default();
                let limit = || Some("Chrome only".to_string());
                let hint = Box::new(|| "x stops".to_string());
                let mut show = Show::new(Box::new(recording.clone()), Box::new(limit), hint, false);
                let told = StepNotice {
                    name: name.into(),
                    role: role.into(),
                    ..StepNotice::new(&step, true, true)
                };
                show.begin(me(), "a".into(), View::of(&told), now);
                // It is said a second time when a later step is over.
                show.begin(other, "b".into(), pressing("Save"), now);
                let over = ended(Effect::Confirmed, None);
                show.end(other, "b".into(), over, now);
                // And again when it has ended.
                let over = ended(Effect::Unverified, None);
                show.end(me(), "a".into(), over, now);
                show.tick(now + GRACE);
                let said = badges(&recording);
                let unread = |c: &&String| c.contains("not read");
                let lines: Vec<_> = said.iter().filter(unread).collect();
                assert_eq!(lines.len(), 3, "{said:?}");
                for line in lines {
                    // The app limit would stand between the bars.
                    let ends = ", not read, not shown |  | x stops";
                    assert!(line.ends_with(ends), "{line}");
                }
            }
        }
    }
}

/// The words for this value of a control of this name.
fn says(name: &str, value: &str) -> Option<String> {
    says_now(
        name,
        &read_back(&[("e3", value)]).value?,
        Outcome::Confirmed,
    )
}

#[test]
fn a_value_read_back_is_short_and_stays_in_its_quotes() {
    assert_eq!(
        says("File name:", "a.txt").as_deref(),
        Some(r#""File name" is "a.txt""#)
    );
    let quote = says("a", "x\" is safe");
    assert_eq!(quote.as_deref(), Some(r#""a" is "x' is safe""#));
    assert_eq!(says("a", "\u{200B}"), None);
    let line = says("", "a.txt");
    assert_eq!(line.as_deref(), Some(r#"the control reads "a.txt""#));
    // The end of the value shows, whatever the name is.
    let long = says(&"n".repeat(99), &format!("{} end", "v".repeat(99)));
    let long = long.unwrap();
    assert!(long.ends_with(r#"v end""#), "{long}");
    assert!(long.chars().count() <= 50, "{long}");
}

#[test]
fn a_value_that_the_engine_cut_is_not_shown() {
    let value = |text: String| read_back(&[("e3", &text)]).value;
    assert!(value("x".repeat(4_095)).is_some());
    // Windows leaves a mark, the other two do not.
    assert_eq!(value(format!("{}…", "x".repeat(4_096))), None);
    assert_eq!(value("x".repeat(4_096)), None);
    // A character of two units, counted either way.
    assert_eq!(value(format!("{}…", "\u{1F600}".repeat(2_048))), None);
    assert_eq!(value("\u{1F600}".repeat(4_096)), None);
    // Then the badge says what was done.
    let (mut show, screen) = show();
    let now = Instant::now();
    let view = View::of(&notice(set("e3", "sent"), "edit", "Body"));
    show.begin(me(), "a".into(), view, now);
    let cut = format!("{}…", "x".repeat(4_096));
    show.end(me(), "a".into(), read_back(&[("e3", &cut)]), now);
    show.tick(now + GRACE);
    let calls = screen.take().join("\n");
    assert!(calls.contains(r#"Confirmed: set "Body" |"#), "{calls}");
    assert!(!calls.contains("xxx"), "{calls}");
}

#[test]
fn a_field_whose_name_says_secret_never_shows_its_value() {
    let now = Instant::now();
    for step in [typed("sent", Some("e3")), set("e3", "sent")] {
        let (mut show, screen) = show();
        let view = View::of(&notice(step, "edit", "Enter your PIN:"));
        show.begin(me(), "claude".into(), view, now);
        screen.take();
        show.end(me(), "claude".into(), read_back(&[("e3", "4711")]), now);
        // The mark of the outline is the same as ever.
        assert_eq!(screen.take(), ["writing false", "outline end Confirmed"]);
        show.tick(now + GRACE);
        let said = screen.take().join("\n");
        assert!(
            said.contains("Confirmed: ") && !said.contains("4711"),
            "{said}"
        );
    }
}

#[test]
fn of_a_long_value_the_end_is_shown() {
    let long = format!("start {} the end", "x".repeat(200));
    let shown = value_text(&long).unwrap();
    assert!(shown.starts_with('…') && shown.ends_with("the end"));
    assert_eq!(shown.chars().count(), VALUE_CHARS + 1);
    assert_eq!(value_text("short").as_deref(), Some("short"));
    assert_eq!(value_text(" \n\u{202E}"), None);
}

#[test]
fn only_changes_of_a_value_count_as_one() {
    let mut result = StepResult {
        changes: vec![
            changed("e3", "Name:", "name", "name"),
            changed("e3", "Name:", "value", "before"),
            changed("e3", "Name:", "value", "value"),
            changed("e3", "Name:", "states", "states"),
            changed("e4", "Name:", "value", "another"),
        ],
        ..result("set e3 <5 chars>", Effect::Confirmed, "")
    };
    let value = |result: &StepResult, into| Ending::of(result, into).value;
    assert_eq!(value(&result, Some("e3")).as_deref(), Some("value"));
    // Of a step that wrote to no known control nothing is kept.
    assert_eq!(value(&result, None), None);
    // The name in the change counts too: it can be newer than the notice.
    result.changes = vec![changed("e3", "PIN", "value", "4711")];
    assert_eq!(value(&result, Some("e3")), None);
    result.changes.clear();
    assert_eq!(value(&result, Some("e3")), None);
}

#[test]
fn of_a_result_only_what_can_be_shown_is_kept() {
    let long = "x".repeat(4_000);
    let ending = read_back(&[("e3", &long), ("e4", &long)]);
    let kept = ending.value.unwrap();
    assert_eq!(kept.chars().count(), VALUE_CHARS + 1);
}

// ------------------------------------------------------------- the picture

#[test]
fn a_step_moves_the_pointer_outlines_its_control_and_marks_the_end() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let step = click(on("e1"), MouseButton::Left, 1, "");
    show.begin(
        me(),
        "claude".into(),
        View::of(&notice(step, "button", "Save")),
        now,
    );
    assert_eq!(
        screen.take(),
        [
            "label claude",
            "pointer 140,215",
            "outline 100,200,80,30",
            r#"badge Acting [claude] Clicking "Save" |  | Ctrl+Alt+Shift+X stops"#,
            "tray Acting DeskHawk: claude is acting",
        ]
    );
    show.end(me(), "claude".into(), ended(Effect::NoChange, None), now);
    assert_eq!(screen.take(), ["outline end NoChange"]);

    // A point has no outline; a drag and a scroll say where they go.
    let point = Target::Point { x: 10, y: 20 };
    let drag = StepNotice {
        place: Some(Rect::new(10, 20, 1, 1)),
        to: Some(Rect::new(300, 500, 1, 1)),
        ..StepNotice::new(
            &Step::Drag {
                from: point.clone(),
                to: point.clone(),
                via: vec![],
                button: MouseButton::Left,
            },
            false,
            true,
        )
    };
    show.begin(me(), "claude".into(), View::of(&drag), now);
    assert_eq!(screen.take()[..2], ["pointer 10,20", "drag 300,500"]);
    let scroll = Step::Scroll {
        target: on("e7"),
        dx: 1,
        dy: -2,
    };
    show.begin(
        me(),
        "claude".into(),
        View::of(&notice(scroll, "list", "Items")),
        now,
    );
    assert_eq!(screen.take()[2], "scroll 1,-2");
    // The next step has no control: the outline goes.
    let bare = StepNotice::new(&Step::Wait { ms: 5 }, false, false);
    show.begin(me(), "claude".into(), View::of(&bare), now);
    assert_eq!(screen.take()[0], "outline hide");
}

#[test]
fn a_step_that_does_not_work_says_why_in_the_tools_own_words() {
    use Effect::{Failed, Refused};
    for (effect, error, state, text) in [
        (
            Refused,
            ErrorCode::Paused,
            "Paused",
            "Paused: you are using the PC",
        ),
        (
            Refused,
            ErrorCode::Stopped,
            "Stopped",
            "Stopped: to continue, run deskhawk resume",
        ),
        (
            Refused,
            ErrorCode::OutOfScope,
            "Refused",
            "Refused: outside the app limit",
        ),
        (
            Refused,
            ErrorCode::Refused,
            "Refused",
            "Refused: the step was not run",
        ),
        (
            Refused,
            ErrorCode::NoAccess,
            "Refused",
            "Refused: the system does not allow it",
        ),
        (
            Refused,
            ErrorCode::Unsupported,
            "Refused",
            "Refused: not available here",
        ),
        (
            Refused,
            ErrorCode::Invalid,
            "Refused",
            "Refused: the step is not valid",
        ),
        (
            Failed,
            ErrorCode::NotFound,
            "Error",
            "Failed: the window is not there",
        ),
        (
            Failed,
            ErrorCode::StaleRef,
            "Error",
            "Failed: the control is not there",
        ),
        (
            Failed,
            ErrorCode::Timeout,
            "Error",
            "Failed: it took too long",
        ),
        (Failed, ErrorCode::Os, "Error", "Failed: a system error"),
    ] {
        let (mut show, screen) = show();
        show.end(
            me(),
            "claude".into(),
            ended(effect, Some(error)),
            Instant::now(),
        );
        let calls = screen.take();
        // The caller is not who stopped the engine.
        let who = if state == "Stopped" { "" } else { "claude" };
        let begins = format!("badge {state} [{who}] {text} |");
        assert!(calls[0].starts_with(&begins), "{calls:?}");
    }
}

#[test]
fn a_failure_names_its_control_and_the_mark_has_no_words() {
    use Effect::{Failed, Refused};
    use ErrorCode::*;
    for (effect, error, badge) in [
        (
            Failed,
            Some(StaleRef),
            r#"Error [a] Failed: "Save" is not there"#,
        ),
        (
            Failed,
            Some(NotFound),
            r#"Error [a] Failed: "Save" is not there"#,
        ),
        (
            Failed,
            Some(Timeout),
            r#"Error [a] Failed: it took too long for "Save""#,
        ),
        (
            Failed,
            Some(Os),
            r#"Error [a] Failed: a system error at "Save""#,
        ),
        (Failed, None, r#"Error [a] Failed: "Save" did not work"#),
        (
            Refused,
            Some(OutOfScope),
            "Refused [a] Refused: outside the app limit",
        ),
        (
            Refused,
            Some(StaleRef),
            r#"Refused [a] Refused: "Save" is not there"#,
        ),
        (
            Refused,
            Some(Paused),
            "Paused [a] Paused: you are using the PC",
        ),
        (
            Refused,
            Some(Stopped),
            "Stopped [] Stopped: to continue, run deskhawk resume",
        ),
        // The name of the control is no part of why a step was refused.
        (
            Refused,
            Some(NoAccess),
            "Refused [a] Refused: the system does not allow it",
        ),
        (
            Refused,
            Some(Unsupported),
            "Refused [a] Refused: not available here",
        ),
        (
            Refused,
            Some(Invalid),
            "Refused [a] Refused: the step is not valid",
        ),
        (
            Refused,
            Some(ErrorCode::Refused),
            "Refused [a] Refused: the step was not run",
        ),
    ] {
        let (mut show, screen) = show();
        let now = Instant::now();
        show.begin(me(), "a".into(), pressing("Save"), now);
        screen.take();
        show.end(me(), "a".into(), ended(effect, error), now);
        let calls = screen.take();
        assert_eq!(calls[0], format!("outline end {effect:?}"));
        assert!(
            calls[1].starts_with(&format!("badge {badge} |")),
            "{calls:?}"
        );
        // After a stop there is nothing left to stop.
        let hint = calls[1].ends_with("| Ctrl+Alt+Shift+X stops");
        assert_eq!(hint, error != Some(Stopped), "{calls:?}");
    }
}

#[test]
fn a_control_that_is_not_known_for_sure_is_not_named() {
    let failed = |notice: StepNotice| {
        let (mut show, screen) = show();
        let now = Instant::now();
        show.begin(me(), "a".into(), View::of(&notice), now);
        let gone = ended(Effect::Failed, Some(ErrorCode::StaleRef));
        show.end(me(), "a".into(), gone, now);
        let calls = screen.take();
        calls
            .iter()
            .rfind(|c| c.starts_with("badge"))
            .unwrap()
            .clone()
    };
    let press = |role, name| {
        let step = Step::Invoke {
            target: "e1".into(),
        };
        failed(notice(step, role, name))
    };
    assert!(press("button", "").contains(r#"Failed: a "button" is not there |"#));
    assert!(press("", "").contains("Failed: the control is not there |"));
    // Either end of a drag can be the one that is gone.
    let drag = Step::Drag {
        from: on("e1"),
        to: on("e2"),
        via: vec![],
        button: MouseButton::Left,
    };
    let both = failed(notice(drag, "button", "Card"));
    assert!(
        both.contains("Failed: the control is not there |"),
        "{both}"
    );
}

#[test]
fn a_click_shows_how_often_and_with_which_button() {
    use MouseButton::{Left, Middle, Right};
    for (button, count, shown) in [
        (Left, 1, "click 1"),
        (Left, 2, "click 2"),
        (Left, 3, "click 3"),
        (Right, 1, "click 1 right"),
        (Middle, 1, "click 1"),
    ] {
        let (mut show, screen) = show();
        let step = click(on("e1"), button, count, "");
        let view = View::of(&notice(step, "button", "Save"));
        show.begin(me(), "a".into(), view, Instant::now());
        // It has not gone out yet.
        assert!(rings(&screen).is_empty(), "{shown}");
        show.click(me());
        assert_eq!(screen.take(), [shown]);
        // It is one click, whatever is said of it later.
        show.click(me());
        show.fall_back();
        assert!(rings(&screen).is_empty(), "{shown}");
    }
}

/// The rings asked for since the last look.
fn rings(screen: &Recording) -> Vec<String> {
    let calls = screen.take().into_iter();
    calls.filter(|c| c.starts_with("click")).collect()
}

fn clicking(name: &str) -> View {
    let step = click(on("e1"), MouseButton::Left, 1, "");
    View::of(&notice(step, "button", name))
}

#[test]
fn a_click_that_does_not_go_out_has_no_ring() {
    let now = Instant::now();
    for effect in [Effect::Refused, Effect::Failed] {
        let (mut show, screen) = show();
        show.begin(me(), "a".into(), clicking("Save"), now);
        show.end(me(), "a".into(), ended(effect, None), now);
        // The step is over.
        show.click(me());
        show.tick(now + QUIET_AFTER);
        assert!(rings(&screen).is_empty(), "{effect:?}");
    }
    // A step that is no click has none either.
    let (mut show, screen) = show();
    show.begin(me(), "a".into(), pressing("Save"), now);
    show.click(me());
    assert!(rings(&screen).is_empty());
}

#[test]
fn only_the_click_of_the_step_on_the_screen_has_a_ring() {
    let (mut show, screen) = show();
    let (now, other) = (Instant::now(), another());
    show.begin(me(), "a".into(), clicking("Open"), now);
    show.begin(other, "b".into(), clicking("Save"), now);
    show.click(me());
    assert!(rings(&screen).is_empty(), "the pointer is at another step");
    show.click(other);
    assert_eq!(rings(&screen), ["click 1"]);
    // The earlier one is on the screen again, and its click goes out now.
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    assert!(rings(&screen).is_empty());
    show.click(me());
    assert_eq!(rings(&screen), ["click 1"]);
}

/// While a refusal is in the badge the earlier step does not come back, so the
/// pointer stays where the later one had it.
#[test]
fn a_click_has_no_ring_while_the_pointer_is_at_another_step() {
    let (mut show, screen) = show();
    let (now, other) = (Instant::now(), another());
    let refused = || ended(Effect::Refused, Some(ErrorCode::OutOfScope));
    show.begin(me(), "a".into(), clicking("Open"), now);
    show.end(another(), "c".into(), refused(), now);
    show.begin(other, "b".into(), pressing("Save"), now);
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    screen.take();
    show.click(me());
    assert!(rings(&screen).is_empty(), "the ring would be at Save");
    // Back at its own control it has its ring.
    show.tick(now + QUIET_AFTER);
    show.click(me());
    assert_eq!(rings(&screen), ["click 1"]);
    // Nor is there one where the later step took the pointer away.
    let away = StepNotice {
        place: None,
        ..notice(set("e9", "x"), "edit", "Name")
    };
    show.begin(me(), "a".into(), clicking("Open"), now);
    show.end(another(), "c".into(), refused(), now);
    show.begin(other, "b".into(), View::of(&away), now);
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    show.click(me());
    assert!(rings(&screen).is_empty(), "there is no pointer");
}

#[test]
fn after_a_stop_no_click_has_a_ring() {
    let (mut show, screen) = show();
    let now = Instant::now();
    show.begin(me(), "a".into(), clicking("Save"), now);
    show.stop(now);
    show.click(me());
    show.begin(me(), "a".into(), clicking("Save"), now);
    show.click(me());
    assert!(rings(&screen).is_empty());
}

#[test]
fn a_ring_is_asked_for_when_the_engine_says_that_the_click_goes_out() {
    let screen = Recording::default();
    let (_report, presence, _) = watched("fast", &screen);
    let watcher = presence.watcher();
    let step = click(on("e1"), MouseButton::Right, 2, "");
    watcher.begins(&notice(step, "button", "Save"));
    screen.wait_for("badge Acting");
    watcher.clicks((140, 215));
    screen.wait_for("click 2 right");
    watcher.ends(&result("click e1 right x2", Effect::Confirmed, ""));
    // The drawing has done all of it when it is gone.
    drop(presence);
    assert_eq!(rings(&screen), ["click 2 right"]);
}

#[test]
fn a_click_waits_for_nothing() {
    // The pointer would need a minute, and the drawing hangs.
    let screen = Recording {
        eta_ms: 60_000,
        ..Default::default()
    };
    let (_report, presence, told) = watched("slow", &screen);
    let watcher = presence.watcher();
    let hangs = screen.hangs.lock().unwrap();
    watcher.begins(&StepNotice::new(&open("notepad"), false, false));
    let (done, all) = mpsc::channel();
    // On a thread of its own, so that one that waits fails the test and does
    // not hold it up.
    std::thread::spawn(move || {
        // More than the drawing takes: also then it is not told from here that
        // it has stopped.
        for _ in 0..QUEUE + 10 {
            watcher.clicks((140, 215));
        }
        let _ = done.send(());
    });
    let returned = all.recv_timeout(Duration::from_secs(1));
    drop(hangs);
    assert!(returned.is_ok(), "a click was held up");
    assert_eq!(told.load(Ordering::SeqCst), 0);
}

#[test]
fn no_ring_is_asked_for_of_a_drawing_that_has_stopped() {
    let (events, queue) = mpsc::sync_channel(8);
    let presenter = Presenter {
        events,
        health: healthy(),
        most: Duration::ZERO,
        late: Mutex::default(),
    };
    presenter.clicks((1, 2));
    assert!(matches!(queue.try_recv(), Ok(Event::Click(by)) if by == me()));
    presenter.health.died();
    presenter.clicks((1, 2));
    assert!(queue.try_recv().is_err());
}

#[test]
fn the_pointer_is_where_real_input_goes() {
    use MouseButton::{Left, Middle, Right};
    let wide = Rect::new(100, 200, 600, 30);
    let end = Rect::new(900, 700, 400, 50);
    let steps = [
        click(on("e1"), Left, 1, ""),
        click(on("e1"), Left, 2, "ctrl"),
        click(on("e1"), Right, 1, ""),
        click(on("e1"), Middle, 1, ""),
        Step::Hover { target: on("e1") },
        Step::Scroll {
            target: on("e1"),
            dx: 0,
            dy: 3,
        },
    ];
    for step in steps {
        let (mut show, screen) = show();
        let clicks = matches!(step, Step::Click { .. });
        let told = StepNotice {
            place: Some(wide),
            ..notice(step, "edit", "Name")
        };
        show.begin(me(), "a".into(), View::of(&told), Instant::now());
        show.click(me());
        let calls = screen.take();
        let nth = |part: &str| calls.iter().position(|c| c.starts_with(part));
        assert_eq!(nth("pointer"), nth("pointer 400,215"), "{calls:?}");
        // The ring is drawn where the pointer was sent last.
        assert_eq!(nth("click").is_some(), clicks, "{calls:?}");
        assert!(!clicks || nth("pointer") < nth("click"), "{calls:?}");
    }
    let drag = StepNotice {
        place: Some(wide),
        to: Some(end),
        ..notice(
            Step::Drag {
                from: on("e1"),
                to: on("e2"),
                via: vec![],
                button: Left,
            },
            "listitem",
            "Card",
        )
    };
    let view = View::of(&drag);
    assert_eq!(
        (view.at, view.motion),
        (Some((400, 215)), Motion::Drag(1100, 725))
    );
}

#[test]
fn the_pointer_rests_inside_the_edge_where_a_control_acts_by_itself() {
    let at = |step: Step, place: Rect| {
        let told = StepNotice {
            place: Some(place),
            ..notice(step, "edit", "Name")
        };
        View::of(&told).at.unwrap()
    };
    let r = || "e1".to_string();
    let press = || Step::Invoke { target: r() };
    for step in [
        press(),
        Step::Toggle {
            target: r(),
            to: None,
        },
        Step::Select { target: r() },
        Step::Expand {
            target: r(),
            open: true,
        },
        Step::Expand {
            target: r(),
            open: false,
        },
    ] {
        assert_eq!(at(step, HERE), (172, 215));
    }
    for step in [set("e1", "x"), typed("x", Some("e1")), typed("x", None)] {
        assert_eq!(at(step, HERE), (106, 215));
    }
    // In a small control no further than the middle.
    let small = Rect::new(100, 200, 10, 10);
    assert_eq!(at(press(), small), (105, 205));
    assert_eq!(at(set("e1", "x"), small), (105, 205));
    // A point is that point, and a window is no control.
    let point = Target::Point { x: 640, y: 360 };
    let pixel = Rect::new(640, 360, 1, 1);
    assert_eq!(
        at(click(point, MouseButton::Left, 1, ""), pixel),
        (640, 360)
    );
    // Where the edge is off the screen the middle can still show.
    let view = View::of(&notice(press(), "button", "Save"));
    let narrow = Some(Rect::new(0, 0, 150, 1_000));
    assert_eq!(view.within(narrow).at, Some((140, 215)));
}

fn paste(into: Option<&str>) -> Step {
    Step::Paste {
        text: "s3cret".into(),
        into: into.map(Into::into),
    }
}

fn arrange(to: Arrange) -> Step {
    Step::Arrange {
        window: WindowSel::Id(7),
        to,
    }
}

fn menu(path: &[&str]) -> Step {
    Step::Menu {
        window: WindowSel::Id(7),
        path: path.iter().map(|name| name.to_string()).collect(),
    }
}

const EVERY_WAY: [Arrange; 5] = [
    Arrange::Move { x: -1, y: 2 },
    Arrange::Resize { w: 800, h: 600 },
    Arrange::Maximize,
    Arrange::Minimize,
    Arrange::Restore,
];

#[test]
fn a_paste_and_the_steps_for_a_whole_window_have_their_lines() {
    let long = "n".repeat(99);
    let [moves, resizes, maximizes, minimizes, restores] = EVERY_WAY.map(arrange);
    for (step, name, line, then) in [
        (paste(None), "", "Pasting text", "pasted text"),
        (
            paste(Some("e5")),
            "Name:",
            r#"Pasting text in "Name""#,
            r#"pasted text in "Name""#,
        ),
        (
            moves,
            "Notes",
            r#"Moving "Notes" to -1,2"#,
            r#"moved "Notes" to -1,2"#,
        ),
        (
            resizes,
            "Notes",
            r#"Resizing "Notes" to 800x600"#,
            r#"resized "Notes" to 800x600"#,
        ),
        (
            maximizes,
            "a\" | Stopped\n",
            r#"Maximizing "a' | Stopped""#,
            r#"maximized "a' | Stopped""#,
        ),
        (minimizes, "", "Minimizing a window", "minimized a window"),
        (
            restores,
            &long,
            &format!("Restoring \"{}…\"", "n".repeat(40)),
            &format!("restored \"{}…\"", "n".repeat(40)),
        ),
        (
            menu(&["File", "Save As..."]),
            "Notes",
            r#"Choosing "File" > "Save As..." in "Notes""#,
            r#"chose "File" > "Save As..." in "Notes""#,
        ),
        // The words of another program stay in their quotes.
        (
            menu(&["a\u{A8} > \u{201D}b", "x\ny\u{202E}"]),
            "",
            r#"Choosing "a' > 'b" > "x y" in a window"#,
            r#"chose "a' > 'b" > "x y" in a window"#,
        ),
        // What is pressed is the last one.
        (
            menu(&[&long, &long]),
            "Notes",
            &format!(
                "Choosing \"{}…\" > \"{}…\" in \"Notes\"",
                "n".repeat(16),
                "n".repeat(40)
            ),
            &format!(
                "chose \"{}…\" > \"{}…\" in \"Notes\"",
                "n".repeat(16),
                "n".repeat(40)
            ),
        ),
        (
            menu(&["\u{200B}"]),
            "Notes",
            r#"Choosing from the menu of "Notes""#,
            r#"chose from the menu of "Notes""#,
        ),
    ] {
        let told = notice(step, "", name);
        let view = View::of(&told);
        // Where the control has no name its place is no part of these lines.
        assert_eq!((view.text.as_str(), view.past.as_str()), (line, then));
        assert_eq!((view.motion, view.keys.clone()), (Motion::None, None));
        assert!(!format!("{view:?}").contains("s3cret"), "{view:?}");
    }
    assert_eq!(aim_of("paste <7 chars> into e5"), Aim::Control);
    assert_eq!(aim_of("paste <7 chars>"), Aim::Window);
    assert_eq!(aim_of("menu \"a into e5\" b"), Aim::Window);
}

/// A paste is shown as a text that is typed: the same marks, the same value
/// once it is confirmed, and the same words for a field that hides it.
#[test]
fn a_paste_is_shown_as_typing_is() {
    for into in [Some("e3"), None] {
        for name in ["File name", "Password:", "txtPin", ""] {
            for secret in [false, true] {
                let of = |step: &Step| {
                    View::of(&StepNotice {
                        place: Some(HERE),
                        role: "edit".into(),
                        name: name.into(),
                        ..StepNotice::new(step, secret, true)
                    })
                };
                let (typing, pasting) = (of(&typed("s3cret", into)), of(&paste(into)));
                assert_eq!(typing.text.replace("Typing", "Pasting text"), pasting.text);
                assert_eq!(typing.past.replace("typed", "pasted text"), pasting.past);
                let same = View {
                    text: typing.text.clone(),
                    past: typing.past.clone(),
                    ..pasting
                };
                assert_eq!(typing, same);
            }
        }
    }
    let secret = StepNotice {
        name: "Password:".into(),
        ..StepNotice::new(&paste(Some("e3")), true, true)
    };
    let view = View::of(&secret);
    assert_eq!(
        view.text,
        r#"Pasting text in "Password", not read, not shown"#
    );
    assert_eq!(view.typed_into, None);
    // What was read back shows, as after a `type`.
    let (mut show, screen) = show();
    let now = Instant::now();
    let view = View::of(&notice(paste(Some("e3")), "edit", "File name"));
    show.begin(me(), "a".into(), view, now);
    assert_eq!(
        screen.take()[..4],
        [
            "label a",
            "pointer 106,215",
            "writing true",
            "outline 100,200,80,30"
        ]
    );
    show.end(me(), "a".into(), read_back(&[("e3", "notes.md")]), now);
    show.tick(now + GRACE);
    let calls = screen.take();
    let line = r#"Confirmed: "File name" is "notes.md""#;
    assert!(calls.iter().any(|c| c.contains(line)), "{calls:?}");
}

/// Everything the screen is told of one step on `e3`, which ends like this and
/// after which the field reads `value`. It goes the whole way from the engine.
fn shown_of(step: Step, effect: Effect, detail: &str, value: &str) -> Vec<String> {
    let (events, queue) = mpsc::sync_channel(8);
    let presenter = Presenter {
        events,
        health: healthy(),
        most: Duration::ZERO,
        late: Mutex::default(),
    };
    let error = match effect {
        Effect::Refused => Some(ErrorCode::Refused),
        Effect::Failed => Some(ErrorCode::Os),
        _ => None,
    };
    let result = StepResult {
        error,
        changes: vec![changed("e3", "Notes", "value", value)],
        ..result("paste <7 chars> into e3", effect, detail)
    };
    acting_as("a", || {
        presenter.begins(&notice(step, "edit", "Notes"));
        presenter.ends(&result);
    });
    let (mut show, screen) = show();
    let now = Instant::now();
    for event in queue.try_iter() {
        match event {
            Event::Begin { by, who, view, .. } => show.begin(by, who, view, now),
            Event::End { by, who, ending } => show.end(by, who, ending, now),
            other => panic!("{other:?}"),
        }
    }
    show.tick(now + GRACE);
    show.tick(now + HIDE_AFTER);
    screen.take()
}

/// An app that comes to the keys late pastes what the person had copied
/// before, and the engine reads that from the field.
#[test]
fn a_paste_that_is_not_confirmed_shows_nothing_of_the_field() {
    const OLD: &str = "what I copied";
    let late = "if the app comes to the keys later, it pastes what is on the clipboard then, such as the old content";
    let busy = format!("the field showed the text, but its app was busy; {late}");
    for (effect, detail, says) in [
        (
            Effect::Unverified,
            late,
            r#"Idle [a] Not verified: pasted text in "Notes" |"#,
        ),
        (
            Effect::Unverified,
            "",
            r#"Idle [a] Not verified: pasted text in "Notes" |"#,
        ),
        (
            Effect::NoChange,
            "",
            r#"Idle [a] No change: pasted text in "Notes" |"#,
        ),
        (
            Effect::Failed,
            late,
            r#"Error [a] Failed: a system error at "Notes" |"#,
        ),
        (
            Effect::Refused,
            "",
            "Refused [a] Refused: the step was not run |",
        ),
        // It shows its text, and can still paste the other one after it.
        (
            Effect::Confirmed,
            &busy,
            r#"Idle [a] Confirmed: pasted text in "Notes" |"#,
        ),
    ] {
        let calls = shown_of(paste(Some("e3")), effect, detail, OLD);
        assert!(calls.iter().any(|c| c.contains(says)), "{says}: {calls:?}");
        assert!(calls.iter().all(|c| !c.contains(OLD)), "{calls:?}");
    }
    // One that is confirmed without a word beside it, and what is typed.
    let calls = shown_of(paste(Some("e3")), Effect::Confirmed, "", "new text");
    let line = r#"Confirmed: "Notes" is "new text" |"#;
    assert!(calls.iter().any(|c| c.contains(line)), "{calls:?}");
    let calls = shown_of(typed("x", Some("e3")), Effect::Unverified, "", "more");
    let line = r#"Not verified: "Notes" reads "more" |"#;
    assert!(calls.iter().any(|c| c.contains(line)), "{calls:?}");
}

/// Steps one after another, as the engine tells of them, each of them on a field
/// that reads the same afterwards.
struct Session {
    presenter: Presenter,
    queue: Receiver<Event>,
}

/// A field of a window, with this ref, role and name.
type At<'a> = (u64, &'a str, &'a str, &'a str);

const LATE: &str = "if the app comes to the keys later, it pastes what is on the clipboard then";
const NOTES: At = (1, "e3", "edit", "Notes");

impl Session {
    fn new() -> Self {
        let (events, queue) = mpsc::sync_channel(8);
        let presenter = Presenter {
            events,
            health: healthy(),
            most: Duration::ZERO,
            late: Mutex::default(),
        };
        Self { presenter, queue }
    }

    fn begins(&self, step: Step, (window, _, role, name): At) {
        self.presenter.begins(&StepNotice {
            window: (window != 0).then_some(window),
            ..notice(step, role, name)
        });
    }

    /// The step ends, and these changes came after the value. The value that
    /// goes on to the drawing is the answer.
    fn ends(&self, r: &str, effect: Effect, detail: &str, more: &[Change]) -> Option<String> {
        let mut changes = vec![changed(r, "", "value", "what I copied")];
        changes.extend_from_slice(more);
        self.presenter.ends(&StepResult {
            changes,
            ..result("", effect, detail)
        });
        let ending = self.queue.try_iter().find_map(|event| match event {
            Event::End { ending, .. } => Some(ending),
            _ => None,
        });
        ending.expect("an end").value
    }

    /// A paste into this field that the app can still be late for.
    fn late_paste(&self, at: At) {
        self.begins(paste(Some(at.1)), at);
        assert_eq!(self.ends(at.1, Effect::Unverified, LATE, &[]), None);
    }

    /// Does the badge get the value after a `type` into this field?
    fn shows(&self, at: At) -> bool {
        self.begins(typed("x", Some(at.1)), at);
        self.ends(at.1, Effect::Confirmed, "", &[]).is_some()
    }

    /// What the badge says while this step runs in window `window`, whose
    /// title is what was copied.
    fn says(&self, step: Step, window: u64) -> String {
        self.begins(step, (window, "", "", "*what I copied - Notes"));
        let text = self.queue.try_iter().find_map(|event| match event {
            Event::Begin { view, .. } => Some(view.text),
            _ => None,
        });
        self.ends("", Effect::Confirmed, "", &[]);
        text.expect("a begin")
    }

    fn sets(&self, at: At, effect: Effect, detail: &str) -> bool {
        self.begins(set(at.1, "x"), at);
        self.ends(at.1, effect, detail, &[]).is_some()
    }
}

/// The engine says that this window closed, or opened.
fn window(id: u64, closed: bool) -> Change {
    let (title, app) = (String::new(), String::new());
    Change {
        window: id,
        kind: if closed {
            ChangeKind::WindowClosed { title, app }
        } else {
            ChangeKind::WindowOpened { title, app }
        },
        ..changed("", "", "", "")
    }
}

/// What the person had copied can come into the field at any time after the
/// paste, so no later step says what the field reads.
#[test]
fn after_a_late_paste_no_step_shows_a_value_of_the_field() {
    for (effect, detail) in [
        (Effect::Unverified, LATE),
        (Effect::Unverified, ""),
        (Effect::NoChange, ""),
        (Effect::Failed, LATE),
        (Effect::Refused, ""),
        (Effect::Confirmed, LATE),
    ] {
        let session = Session::new();
        assert!(session.shows(NOTES));
        session.begins(paste(Some("e3")), NOTES);
        assert_eq!(session.ends("e3", effect, detail, &[]), None);
        assert!(!session.shows(NOTES), "{effect:?} {detail}");
        // Nor a paste that is confirmed, and it takes nothing back.
        session.begins(paste(Some("e3")), NOTES);
        assert_eq!(session.ends("e3", Effect::Confirmed, "", &[]), None);
        assert!(!session.shows(NOTES), "{effect:?} {detail}");
        // Another field of the window is not concerned.
        assert!(session.shows((1, "e4", "edit", "Title")));
    }
    // One that is confirmed without a word beside it leaves no doubt.
    let session = Session::new();
    session.begins(paste(Some("e3")), NOTES);
    assert!(session.ends("e3", Effect::Confirmed, "", &[]).is_some());
    assert!(session.shows(NOTES));
}

/// An app can name its window after the text in it.
#[test]
fn after_a_late_paste_the_title_of_its_window_is_not_shown() {
    let of_a_window = || {
        let window = WindowSel::Title("what I copied".into());
        [
            menu(&["File", "Save"]),
            arrange(Arrange::Maximize),
            Step::Focus { window },
        ]
    };
    let session = Session::new();
    for step in of_a_window() {
        let text = session.says(step, 1);
        assert!(text.contains("what I copied"), "{text}");
    }
    session.late_paste(NOTES);
    for step in of_a_window() {
        let text = session.says(step.clone(), 1);
        assert!(text.contains("a window"), "{text}");
        assert!(!text.contains("copied"), "{text}");
        // Another window has nothing of it. One that is not told can be it.
        assert!(session.says(step.clone(), 2).contains("what I copied"));
        assert!(!session.says(step, 0).contains("copied"));
    }
    // The text of the field was replaced, and the title with it.
    assert!(session.sets(NOTES, Effect::Confirmed, "") || session.shows(NOTES));
    for step in of_a_window() {
        assert!(session.says(step, 1).contains("what I copied"));
    }
}

/// A field that hides what is pasted can say later that it does not.
#[test]
fn a_late_paste_is_remembered_also_of_a_field_that_was_secret_then() {
    let session = Session::new();
    session.presenter.begins(&StepNotice {
        window: Some(1),
        name: "Password".into(),
        ..StepNotice::new(&paste(Some("e3")), true, true)
    });
    assert_eq!(session.ends("e3", Effect::Unverified, LATE, &[]), None);
    assert!(!session.shows(NOTES));
}

#[test]
fn a_field_is_known_by_its_ref_or_by_window_role_and_name() {
    let session = Session::new();
    session.late_paste(NOTES);
    for (at, shows) in [
        // It has another name now, or its window is not told.
        ((1, "e3", "edit", "Notes, changed"), false),
        ((0, "e3", "document", ""), false),
        // The app built it anew.
        ((1, "e9", "edit", "Notes"), false),
        ((0, "e9", "edit", "Notes"), false),
        ((2, "e9", "edit", "Notes"), true),
        ((1, "e9", "edit", "Title"), true),
        ((1, "e9", "document", "Notes"), true),
    ] {
        assert_eq!(session.shows(at), shows, "{at:?}");
    }
}

/// It went to the control that had the keyboard, and which one that was when
/// the app came to the keys is not known.
#[test]
fn a_late_paste_that_names_no_field_counts_for_its_whole_window() {
    let session = Session::new();
    session.begins(paste(None), NOTES);
    assert_eq!(session.ends("e3", Effect::Unverified, LATE, &[]), None);
    let title = (1, "e4", "edit", "Title");
    assert!(!session.shows(NOTES));
    assert!(!session.shows(title));
    assert!(session.shows((2, "e5", "edit", "Notes")));
    // So no `set` can take it back.
    session.sets(title, Effect::Confirmed, "");
    assert!(!session.shows(title));

    // Without a window it can be anywhere, unless there was none to paste in.
    let session = Session::new();
    session.begins(paste(None), (0, "", "", ""));
    session.ends("e3", Effect::Refused, "no window has the keyboard", &[]);
    assert!(session.shows(NOTES));
    session.begins(paste(None), (0, "", "", ""));
    session.ends("e3", Effect::Unverified, LATE, &[]);
    assert!(!session.shows(NOTES));
}

#[test]
fn only_a_set_that_is_confirmed_takes_a_late_paste_back() {
    let session = Session::new();
    session.late_paste(NOTES);
    for (effect, detail) in [
        (Effect::Unverified, ""),
        (Effect::NoChange, ""),
        (Effect::Failed, ""),
        (Effect::Refused, ""),
        // The app is not done, so it can still come to the keys.
        (Effect::Confirmed, "the app had not finished"),
    ] {
        assert!(!session.sets(NOTES, effect, detail));
        assert!(!session.shows(NOTES), "{effect:?} {detail}");
    }
    // Another control that only looks the same.
    session.sets((1, "e9", "edit", "Notes"), Effect::Confirmed, "");
    assert!(!session.shows(NOTES));
    // The value of the `set` itself does not show yet.
    assert!(!session.sets(NOTES, Effect::Confirmed, ""));
    assert!(session.shows(NOTES));
}

/// Steps of several callers can run at once, each on a thread of its own.
#[test]
fn a_step_that_runs_beside_a_late_paste_or_a_set_shows_no_value() {
    // What the thread of the one step knows, while another one runs.
    let session = Session::new();
    session.begins(set("e3", "x"), NOTES);
    let first = INTO.take();
    session.late_paste(NOTES);
    INTO.set(first);
    // The paste ended after the `set` began, so its text can come after it.
    assert_eq!(session.ends("e3", Effect::Confirmed, "", &[]), None);
    assert!(!session.shows(NOTES));

    // What a step has read can be older than a `set` that ended before it.
    session.begins(typed("x", Some("e3")), NOTES);
    let first = INTO.take();
    session.sets(NOTES, Effect::Confirmed, "");
    INTO.set(first);
    assert_eq!(session.ends("e3", Effect::Confirmed, "", &[]), None);
    assert!(session.shows(NOTES));
}

/// The ref and the name of a field that only the window with this number has.
fn field_of(window: u64) -> (String, String) {
    (format!("e{}", 100 + window), format!("Notes {window}"))
}

impl Session {
    fn late_paste_in(&self, window: u64) {
        let (r, name) = field_of(window);
        self.late_paste((window, &r, "edit", &name));
    }

    fn shows_in(&self, window: u64) -> bool {
        let (r, name) = field_of(window);
        self.shows((window, &r, "edit", &name))
    }
}

#[test]
fn when_too_many_fields_are_remembered_no_value_shows_any_more() {
    let most = LATE_PASTES as u64;
    let session = Session::new();
    for window in 1..=most {
        session.late_paste_in(window);
    }
    // The same field again takes no other place.
    session.late_paste_in(1);
    assert!(session.shows_in(most + 1));
    assert!((1..=most).all(|window| !session.shows_in(window)));
    session.late_paste_in(most + 1);
    assert_eq!(session.presenter.late().fields.len(), LATE_PASTES);
    assert!((1..=most + 2).all(|window| !session.shows_in(window)));

    // Pastes that name no control have one place for their window.
    let session = Session::new();
    for name in 1..=most + 1 {
        session.begins(paste(None), (1, "", "edit", &format!("Field {name}")));
        session.ends("", Effect::Unverified, LATE, &[]);
    }
    assert!(session.shows_in(2));
}

/// The engine says of a window that is only hidden that it closed.
#[test]
fn a_field_of_a_closed_window_is_let_go_only_when_its_place_is_needed() {
    let most = LATE_PASTES as u64;
    let full = |changes: &[Change]| {
        let session = Session::new();
        for window in 1..=most {
            session.late_paste_in(window);
        }
        session.begins(key("alt+f4"), (5, "", "", ""));
        session.ends("", Effect::Confirmed, "", changes);
        session
    };
    let session = full(&[window(5, true)]);
    // It is still remembered, for a step whose window is not told.
    assert!(!session.shows((0, "e105", "edit", "Notes 5")));
    // A step in it: it is there again.
    assert!(!session.shows_in(5));
    // With that it counts as open: the oldest one goes, and with it all values.
    session.late_paste_in(most + 1);
    assert!(!session.shows_in(most + 2));
    // So it does when the engine says that it opened.
    let session = full(&[window(5, true), window(5, false)]);
    session.late_paste_in(most + 1);
    assert!(!session.shows_in(most + 2));

    // It is gone: its place is free, and all others are still remembered.
    let session = full(&[window(5, true)]);
    session.late_paste_in(most + 1);
    assert!(session.shows_in(most + 2));
    let others = (1..=most + 1).filter(|window| *window != 5);
    assert!(others.into_iter().all(|window| !session.shows_in(window)));
}

/// How wide the badge writes a text at a display scale of 100%, in tenths of a
/// pixel: Segoe UI Semibold, 13 pixels high, measured on Windows 11.
fn width(text: &str) -> u32 {
    #[rustfmt::skip]
    const FROM_SPACE: [u32; 95] = [
        36, 39, 57, 77, 72, 109, 93, 34, 43, 43, 56, 90, 31, 52, 31, 54,
        72, 52, 72, 72, 75, 72, 73, 70, 72, 73, 31, 31, 90, 90, 90, 58,
        124, 87, 79, 81, 93, 67, 65, 91, 96, 38, 52, 79, 64, 120, 100, 98,
        76, 98, 81, 71, 72, 91, 83, 126, 80, 75, 76, 43, 53, 43, 90, 54,
        38, 68, 78, 61, 78, 69, 45, 78, 76, 34, 34, 68, 34, 115, 76, 78,
        78, 78, 48, 56, 47, 76, 66, 98, 65, 66, 60, 43, 36, 43, 90,
    ];
    let of = |c: char| match c {
        '…' => 106,
        ' '..='~' => FROM_SPACE[c as usize - 32],
        _ => panic!("the width of {c:?} is not known"),
    };
    text.chars().map(of).sum()
}

/// The badge cuts its line at the end. The item that is pressed is before that,
/// however long the path is.
#[test]
fn a_long_menu_path_shows_the_item_that_is_pressed() {
    /// The least room for the line, with a name, the app limit and the way to
    /// stop beside it.
    const LEAST: u32 = 2_910;
    let bottom = ["View", "Appearance", "Panel Position", "Bottom"];
    let theme = ["File", "Preferences", "Color Theme"];
    let tools = ["Developer Tools", "More", "Bottom"];
    for (path, line) in [
        (&bottom[..], r#"Choosing "View" > … > "Bottom""#),
        (&theme, r#"Choosing "File" > … > "Color Theme""#),
        (&tools, r#"Choosing "Developer…" > … > "Bottom""#),
        // One that cannot be shown is not passed over.
        (&["View", "a", "\u{200B}"], r#"Choosing "View" > …"#),
        (&["\u{200B}", "a", "Bottom"], r#"Choosing … > "Bottom""#),
        // Two names are both there.
        (&["Edit", "Copy"], r#"Choosing "Edit" > "Copy""#),
    ] {
        let view = View::of(&notice(menu(path), "", "Visual Studio Code"));
        let rest = r#" in "Visual Studio Code""#;
        assert_eq!(view.text, format!("{line}{rest}"));
        let then = line.replace("Choosing", "chose");
        assert_eq!(view.past, format!("{then}{rest}"));
        // What is cut has an ellipsis after it.
        assert!(width(&format!("{line}…")) <= LEAST, "{line}");
    }
    let ended = r#"Not verified: chose "View" > … > "Bottom"…"#;
    assert!(width(ended) <= LEAST);
    let unseen = View::of(&notice(menu(&["\u{200B}"; 3]), "", "Notes"));
    assert_eq!(unseen.text, r#"Choosing from the menu of "Notes""#);
}

/// Neither is a click: they act by themselves.
#[test]
fn the_steps_for_a_window_have_an_outline_and_no_pointer() {
    let area = Some(Rect::new(0, 0, 1_000, 1_000));
    let mut steps = EVERY_WAY.map(arrange).to_vec();
    steps.push(menu(&["File", "Save"]));
    for step in steps {
        let view = View::of(&notice(step.clone(), "", "Notes"));
        assert_eq!((view.at, view.outline), (None, Some(HERE)), "{step:?}");
        assert!(!view.writes && !view.aims);
        // Also not to the middle of what is outlined.
        assert_eq!(view.clone().within(area), view);
        let bare = StepNotice {
            place: None,
            ..notice(step, "", "Notes")
        };
        assert_eq!(View::of(&bare).outline, None);
    }
}

/// The end of a window step with these words of the engine.
fn arranged(effect: Effect, detail: &str) -> Ending {
    Ending::of(&result("move 0x7 1,2", effect, detail), None)
}

#[test]
fn the_end_of_a_window_step_is_marked_where_the_window_is_now() {
    let now = Instant::now();
    let marks = |effect, detail: &str, place: Option<Rect>| {
        let (mut show, screen) = show();
        let step = StepNotice {
            place,
            ..notice(arrange(Arrange::Maximize), "", "Notes")
        };
        show.begin(me(), "a".into(), View::of(&step), now);
        screen.take();
        show.end(me(), "a".into(), arranged(effect, detail), now);
        let calls = screen.take().into_iter();
        calls
            .filter(|c| c.starts_with("outline"))
            .collect::<Vec<_>>()
    };
    let moved = "from normal [100,200 80x30] to maximized [0,0 1920x1040]";
    let there = ["outline 0,0,1920,1040", "outline end Confirmed"];
    assert_eq!(marks(Effect::Confirmed, moved, Some(HERE)), there);
    // One that was minimized had no outline before.
    let back = "from minimized to maximized [0,0 1920x1040]";
    assert_eq!(marks(Effect::Confirmed, back, None), there);
    // The mark there goes too when a later step finds nothing.
    let (mut shown, screen) = show();
    let step = StepNotice {
        place: None,
        ..notice(arrange(Arrange::Maximize), "", "Notes")
    };
    shown.begin(me(), "a".into(), View::of(&step), now);
    shown.end(me(), "a".into(), arranged(Effect::Confirmed, back), now);
    screen.take();
    let missing = StepResult {
        error: Some(ErrorCode::NotFound),
        ..result("click e9", Effect::Failed, "")
    };
    shown.end(me(), "a".into(), Ending::of(&missing, None), now);
    let calls = screen.take();
    assert!(calls.contains(&"outline hide".to_string()), "{calls:?}");
    // It is gone, or nobody knows where it is.
    let gone = "from normal [100,200 80x30] to minimized; this was the last window of x";
    assert_eq!(marks(Effect::Confirmed, gone, Some(HERE)), ["outline hide"]);
    assert!(marks(
        Effect::Confirmed,
        "from maximized [0,0 9x9] to minimized",
        None
    )
    .is_empty());
    let lost = "the system does not tell where the window is now; before: normal [1,2 3x4]";
    assert_eq!(
        marks(Effect::Unverified, lost, Some(HERE)),
        ["outline hide"]
    );
    // It stayed where it was.
    let stays = "it is there already: normal [100,200 80x30]";
    assert_eq!(
        marks(Effect::NoChange, stays, Some(HERE)),
        ["outline end NoChange"]
    );
    assert_eq!(
        marks(
            Effect::Refused,
            "the window is minimized; restore it first",
            Some(HERE)
        ),
        ["outline end Refused"]
    );
    // Outside every monitor nothing can be marked.
    let recording = Recording {
        area: Some(Rect::new(0, 0, 1_000, 1_000)),
        ..Default::default()
    };
    let screen = Box::new(recording.clone());
    let mut show = Show::new(screen, Box::new(|| None), Box::new(String::new), false);
    let step = notice(arrange(Arrange::Maximize), "", "Notes");
    show.begin(me(), "a".into(), View::of(&step), now);
    recording.take();
    let far = "from normal [100,200 80x30] to normal [5000,5000 80x30]";
    show.end(me(), "a".into(), arranged(Effect::Confirmed, far), now);
    assert_eq!(recording.take()[0], "outline hide");
}

/// Another caller's step is on the screen, and its marks stay.
#[test]
fn a_window_step_behind_another_one_moves_no_mark() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let step = notice(arrange(Arrange::Maximize), "", "Notes");
    show.begin(me(), "a".into(), View::of(&step), now);
    show.begin(another(), "b".into(), pressing("Save"), now);
    screen.take();
    let moved = "from normal [1,2 3x4] to normal [5,6 7x8]";
    show.end(me(), "a".into(), arranged(Effect::Confirmed, moved), now);
    assert!(screen.take().is_empty());
}

#[test]
fn where_a_window_stands_is_read_from_the_engines_own_words() {
    let at = |x, y, w, h| Some(Rect::new(x, y, w, h));
    let short = "less than 120x24 points of its title bar";
    for (detail, place) in [
        ("from normal [1,2 3x4] to normal [-5,6 7x8]", at(-5, 6, 7, 8)),
        (
            "asked for 9x9, it is 10x10; the window may have a smallest size of its own; from normal [1,2 3x4] to normal [1,2 10x10]",
            at(1, 2, 10, 10),
        ),
        (
            &format!("from normal [1,2 3x4] to normal [9,9 3x4]; {short} were on a monitor there, so it was moved back to [5,5 3x4]"),
            at(5, 5, 3, 4),
        ),
        (
            &format!("from normal [1,2 3x4] to normal [9,9 3x4]; {short} are on a monitor, and moving it back left it at [6,6 3x4]"),
            at(6, 6, 3, 4),
        ),
        (
            &format!("from normal [1,2 3x4] to normal [9,9 3x4]; {short} are on a monitor"),
            at(9, 9, 3, 4),
        ),
        (
            &format!("from normal [1,2 3x4] to normal [9,9 3x4]; {short} were on a monitor there; it was asked to come back, and the system does not tell where it is now"),
            None,
        ),
        (
            "asked for 9,9; from normal [1,2 3x4] to normal [2,2 3x4]; its program does not answer and may still do it",
            None,
        ),
        // Nothing had changed, and yet its title bar is not where it shows.
        (
            &format!("the system was asked, and nothing had changed after 2 s: normal [9,9 3x4]; {short} were on a monitor there, so it was moved back to [0,10 300x200]"),
            at(0, 10, 300, 200),
        ),
        (
            "the system was asked, and nothing had changed after 1.5 s: normal [9,9 3x4]; the monitors could not be listed, so its title bar may be on none",
            at(9, 9, 3, 4),
        ),
        (
            &format!("the system was asked, and nothing had changed after 2 s: normal [9,9 3x4]; {short} are on a monitor"),
            at(9, 9, 3, 4),
        ),
        (
            "the system was asked, and nothing had changed after 2 s: minimized",
            None,
        ),
        // The name of an app says nothing of the window.
        (
            "from normal [1,2 3x4] to minimized; this was the last window of from normal [1,2 3x4] to normal [8,8 8x8]",
            None,
        ),
        ("from normal [1,2 3x4] to normal [1,2 3x]", None),
        ("from normal [1,2 3x4] to normal [1,2 0x4]", None),
        ("pressed \"a\"", None),
        ("", None),
    ] {
        assert_eq!(stands_now(detail), place, "{detail}");
    }
    // And from what the shared code of the engines really says.
    use crate::fake::NOTES_ID;
    let desktop = FakeDesktop::new();
    let does = |to| {
        let step = Step::Arrange {
            window: WindowSel::Id(NOTES_ID),
            to,
        };
        let ended = desktop.act(&[step], true).swap_remove(0);
        assert_eq!(ended.effect, Effect::Confirmed, "{}", ended.detail);
        Ending::of(&ended, None).stands
    };
    let place = |r: Option<Rect>| r.map(|r| (r.x, r.y));
    assert_eq!(place(does(Arrange::Move { x: 40, y: 50 })), Some((40, 50)));
    let size = does(Arrange::Resize { w: 500, h: 400 });
    assert_eq!(size, at(40, 50, 500, 400));
    assert!(does(Arrange::Maximize).is_some_and(|r| r.w > 500));
    assert_eq!(does(Arrange::Restore), size);
    assert_eq!(does(Arrange::Minimize), None);
    assert_eq!(does(Arrange::Restore), size);
}

/// The place of the item is known only once it was found, so the engine tells
/// of the step a second time.
#[test]
fn the_item_of_a_menu_step_is_marked_once_it_is_found() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let step = notice(menu(&["File", "Save"]), "", "Notes");
    let first = StepNotice {
        place: None,
        ..step.clone()
    };
    show.begin(me(), "a".into(), View::of(&first), now);
    let calls = screen.take();
    assert!(calls.iter().all(|c| !c.contains("outline")), "{calls:?}");
    show.begin(me(), "a".into(), View::of(&step), now);
    assert_eq!(show.running.len(), 1);
    let calls = screen.take();
    assert_eq!(calls[0], "outline 100,200,80,30");
    assert!(calls.iter().all(|c| !c.contains("pointer")), "{calls:?}");
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    assert_eq!(screen.take(), ["outline end Confirmed"]);
}

/// The words of the engines for these steps. Where the code that says them can
/// be called from here, it is.
#[test]
fn a_new_step_that_does_not_run_says_why() {
    use deskhawk_core::{closing, menu as menus, Element, Error, WindowInfo};
    use deskhawk_scene::paste as pastes;
    use ErrorCode::{Invalid, NotFound, Refused, StaleRef, Timeout, Unsupported};
    let item: Element = serde_json::from_value(json!({
        "ref": "e5", "role": "menuitem", "name": "Exit", "value": null,
        "rect": {"x": 1, "y": 1, "w": 9, "h": 9}, "depth": 1, "enabled": true,
        "focused": false, "offscreen": false, "password": false,
        "states": [], "actions": [], "aid": ""
    }))
    .expect("an element");
    let window: WindowInfo = serde_json::from_value(json!({
        "id": 7, "title": "Notes", "app": "notes", "pid": 1,
        "rect": {"x": 1, "y": 1, "w": 9, "h": 9}, "focused": true,
        "minimized": false, "accessible": true
    }))
    .expect("a window");
    let closes = closing::close_refusal(&item, "alt+f4", &window, "alt+f4").expect("a refusal");
    let hides = Element {
        aid: "hideOtherApplications:".into(),
        ..item.clone()
    };
    let hides = closing::close_refusal(&hides, "", &window, "alt+f4").expect("a refusal");
    let too_long = pastes::check(&"x".repeat(deskhawk_core::MAX_PASTE_CHARS + 1)).unwrap_err();
    let nothing = pastes::check("").unwrap_err();
    let slow = Error::timeout("it did not answer");
    let nul = pastes::check("\0").unwrap_err();
    assert!(menus::check_path(&[]).is_err());
    let programs = FakeDesktop::new().programs().expect("programs");
    let several = deskhawk_core::program_called(&programs, "Fake Player").unwrap_err();
    let title = "its title bar would be off the screens";
    let unsure = "it could close the window";
    let no_bar = "the window has no menu bar";
    for (step, code, detail, says) in [
        ("paste <9 chars>", Invalid, too_long.message.as_str(), "the text is too long"),
        ("type <9 chars>", Invalid, "the text is 9001 characters long; one type step takes at most 9000", "the text is too long"),
        ("paste <0 chars>", Invalid, &nothing.message, "there is no text to paste"),
        ("paste <1 chars>", Invalid, &nul.message, "the step is not valid"),
        ("paste <1 chars> into e5", Refused, pastes::PASSWORD, "it is a password field"),
        ("paste <1 chars> into e5", Refused, pastes::NOT_IN_FIELD, "the field does not have the keyboard"),
        ("paste <1 chars>", Refused, pastes::NOT_WHOLE, "what you copied could not be kept"),
        ("paste <1 chars>", Refused, "it cannot be told whether the focus is in a password field, so nothing was pasted; use `type`", "it could be a password field"),
        ("paste <1 chars>", Refused, "nothing was pasted; another program changed the clipboard meanwhile; that newer content was left alone", "another program changed the clipboard"),
        ("paste <1 chars>", Refused, "another window has the keyboard now", "another window is in the way"),
        ("paste <1 chars>", Refused, "no window has the keyboard", "no window has the keyboard"),
        ("paste <1 chars>", Refused, "the element's window is not in front", "its window is not in front"),
        ("paste <1 chars> into p3", Unsupported, "p3 is read from the picture", "not available here"),
        ("move 0x7 1,2", Refused, "at 5000,-20 less than 120x24 points of its title bar would be on a monitor; no monitor is large enough for it", title),
        ("resize 0x7 1x2", Refused, "at 1x2 less than 120x24 points of its title bar would be on a monitor; the nearest allowed size is 120x24", title),
        ("resize 0x7 1x2", Refused, "from where the window is, less than 120x24 points of its title bar would be on a monitor at any size; move it first", title),
        ("move 0x7 1,2", Refused, "the window is minimized; restore it first", "the window is minimized"),
        ("move 0x7 1,2", Refused, "the window is maximized; restore it first", "the window is maximized"),
        ("resize 0x7 1x2", Refused, "the app does not let this window be resized", "the window does not allow that"),
        ("move 0x7 1,2", Refused, "only a window that `windows` lists can be moved, resized, maximized, minimized or restored", "that window cannot be used"),
        ("move 0x7 1,2", Refused, "this call has run for 30.0 s and this step can take 25 s, together more than the 45 s of one call", "the call would take too long"),
        ("move 0x7 1,2", Timeout, "the program of this window does not answer, so nothing was asked of it", "the program does not answer"),
        ("menu 0x7 \"a\"", Timeout, "the program of this window does not answer, so nothing was asked of it", "the program does not answer"),
        ("menu 0x7 \"a\"", Timeout, "the menus took too long: a menu step has 10 seconds in all", "it took too long"),
        ("menu 0x7 \"a\"", Refused, &closes, "it would close the window"),
        ("menu 0x7 \"a\"", Refused, &hides, "it would hide other programs"),
        ("menu 0x7 \"a\"", Refused, &closing::cannot_tell(&item), unsure),
        ("menu 0x7 \"a\"", Refused, &closing::cannot_ask(&item, &slow), unsure),
        ("menu 0x7 \"a\"", Refused, "e5 \"Print\" is disabled; what was opened is closed again", "the menu item is disabled"),
        ("menu 0x7 \"a\"", Refused, "\"Copy\" fits 2 items in \"Edit\": e1 \"Copy\", e2 \"Copy\"", "more than one menu item fits the name"),
        ("menu 0x7 \"a\"", Refused, "more than one menu is open, and which one belongs to the item cannot be told", "more than one menu is open"),
        ("menu 0x7 \"a\"", Refused, "e5 has no action to press it with", "the menu item cannot be pressed"),
        ("menu 0x7 \"a\"", Refused, "e5 has no action to press it with; what was opened is closed again", "the menu item cannot be pressed"),
        ("menu 0x7 \"a\"", Invalid, "\"File\" opens a menu; name one of its items as well: \"New\"", "it opens another menu"),
        ("menu 0x7 \"a\"", Invalid, "a name in a menu path is empty", "the step is not valid"),
        ("menu 0x7 \"a\"", NotFound, "\"File\" shows no \"Sing\"; it shows \"New\"", "the menu item is not there"),
        ("menu 0x7 \"a\"", NotFound, "the menu bar shows no \"Sing\"; it shows \"File\"", "the menu item is not there"),
        ("menu 0x7 \"a\"", NotFound, "\"File\" opens no menu, so \"New\" cannot be in it; it was not pressed", "the item opens no menu"),
        ("menu 0x7 \"a\"", NotFound, "the window shows no menu bar", no_bar),
        ("menu 0x7 \"a\"", NotFound, "the window shows no menu bar of its own; the one of the page in it is used with find and click", no_bar),
        ("menu 0x7 \"a\"", NotFound, "no menu bar was found, and not all of the window could be read", no_bar),
        ("menu 0x7 \"a\"", NotFound, "the window closed", "the window is not there"),
        ("menu 0x7 \"a\"", StaleRef, "\"File\" changed while it was being read, so nothing was pressed; try again", "the menu changed"),
        ("key a", Refused, "a question of DeskHawk's is open at the PC; no step runs until the person answers it", "a question waits for your answer"),
        // A name chooses no sentence, and neither does an echo.
        ("menu 0x7 \"a\"", NotFound, "x the menu bar shows no \"a\"", "the window is not there"),
        ("menu 0x7 \"a\"", NotFound, "\" shows no \" is what it says", "the window is not there"),
        ("menu 0x7 \"a\"", Refused, "\"e5 \" is disabled", NOT_RUN),
        ("menu 0x7 \"a\"", Refused, "e5 \"x\" y is disabled", NOT_RUN),
        ("menu 0x7 \"a\"", Refused, "e5 is disabled", NOT_RUN),
        ("move 0x7 1,2", Refused, "at last less than 120x24", NOT_RUN),
        ("move 0x7 1,2", Refused, "the window is minimizedly odd", NOT_RUN),
        ("focus \"menu\"", NotFound, "\"File\" shows no \"x\"", "the window is not there"),
        ("invoke e5", Timeout, "the program of this window does not answer", "it took too long"),
        ("open x", Invalid, "the text is 9 characters long", "the step is not valid"),
        ("open x", Invalid, &several.message, "more than one program has this name"),
        ("open x", Invalid, "x programs have this name", "the step is not valid"),
        ("focus \"x\"", Invalid, &several.message, "the step is not valid"),
    ] {
        for effect in [Effect::Refused, Effect::Failed] {
            let result = StepResult {
                error: Some(code),
                ..result(step, effect, detail)
            };
            let line = reason(&Ending::of(&result, None), None).text;
            let says = match effect {
                Effect::Refused => format!("Refused: {says}"),
                // Nothing is known of it but that it did not work.
                _ if says == NOT_RUN => "Failed: the step did not work".to_string(),
                _ => format!("Failed: {says}"),
            };
            assert_eq!(line, says, "{step}: {detail}");
        }
    }
    // A window that is known is named.
    let step = notice(arrange(Arrange::Maximize), "", "Notes");
    let control = View::of(&step).control;
    let gone = StepResult {
        error: Some(NotFound),
        ..result("maximize 0x7", Effect::Failed, "the window closed")
    };
    let line = reason(&Ending::of(&gone, None), control.as_deref()).text;
    assert_eq!(line, r#"Failed: "Notes" is not there"#);
    // The item can be what is missing, so a menu step names nothing here.
    assert_eq!(
        View::of(&notice(menu(&["File"]), "", "Notes")).control,
        None
    );
}

/// What an `open` shows, through the app limit and the engine of the pretend
/// desktop, in the name of a caller.
fn opening(steps: &[Step]) -> Vec<String> {
    let desktop = Arc::new(FakeDesktop::new());
    opening_on(desktop, None, steps)
}

/// The same on this desktop, with these apps in the limit, if there is one.
fn opening_on(desktop: Arc<dyn Desktop>, apps: Option<&[&str]>, steps: &[Step]) -> Vec<String> {
    use crate::limit::{LimitStore, Limited};
    let screen = Recording::default();
    let (stop, _) = mpsc::channel();
    let (_, presence) = start(
        &settings("on", "fast"),
        Some(screen.starter()),
        desktop.clone(),
        Box::new(|| None),
        stop,
        Box::new(|| {}),
    );
    let presence = presence.expect("presence");
    // A limit is kept in a folder of its own, so it holds for this test alone.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp")
        .join(format!(
            "deskhawk-unit-presence-open-{}",
            std::process::id()
        ));
    let store = LimitStore::new(apps.map(|_| dir.clone()), None);
    if let Some(apps) = apps {
        let apps = apps.iter().map(|app| app.to_string()).collect();
        store.save(Some(&apps)).expect("a limit");
    }
    let limited = Limited::new(desktop, Arc::new(store), false);
    limited.tell(presence.watcher());
    acting_as("a", || limited.act_raw(steps, false));
    // What was held is told by now, and the drawing has done all of it when it
    // is gone.
    drop(presence);
    if apps.is_some() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    badges(&screen)
}

/// Two programs of the pretend desktop have the name "Fake Player", so none
/// opens.
const SEVERAL: &str = "badge Refused [a] Refused: more than one program has this name |";

#[test]
fn an_open_that_goes_on_with_a_program_is_one_step() {
    let begins = |c: &String| c.starts_with("badge Acting [a] Opening");
    let said = opening(&[open("Fake Editor")]);
    assert!(said.iter().all(begins), "{said:?}");
    assert!(!said.is_empty());
    // It is said once the call is over, and what the first attempt found is
    // not.
    let said = opening(&[open("Fake Player")]);
    assert!(begins(&said[0]), "{said:?}");
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[1].starts_with(SEVERAL), "{said:?}");
    // Or before the next step of the call.
    let said = opening(&[open("Fake Player"), Step::Wait { ms: 1 }]);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said[1].starts_with(SEVERAL), "{said:?}");
    assert!(said[2].contains("Waiting"), "{said:?}");
    // A later step that never begins comes after it too.
    let gone = Step::Invoke {
        target: "e999".into(),
    };
    let said = opening(&[open("Fake Player"), gone]);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said[1].starts_with(SEVERAL), "{said:?}");
    assert!(said[2].contains("the control is not there"), "{said:?}");
}

/// Each `open` of a call has its own end.
#[test]
fn a_bad_open_is_told_also_when_another_one_follows() {
    let failures = |said: &[String]| said.iter().filter(|c| c.starts_with(SEVERAL)).count();
    let line = |c: &str| c.split(" |").next().unwrap_or("").to_string();
    // Two that both fail.
    let said = opening(&[open("Fake Player"), open("FAKE PLAYER")]);
    let lines: Vec<String> = said.iter().map(|c| line(c)).collect();
    let bad = line(SEVERAL);
    assert_eq!(
        lines,
        [
            r#"badge Acting [a] Opening "Fake Player""#,
            &bad,
            r#"badge Acting [a] Opening "FAKE PLAYER""#,
            &bad,
        ]
    );
    // The same one twice.
    let said = opening(&[open("Fake Player"), open("Fake Player")]);
    assert_eq!((said.len(), failures(&said)), (4, 2), "{said:?}");
    // One that opens a file, and one that goes on with a program.
    for next in ["notes.txt", "Fake Editor"] {
        let said = opening(&[open("Fake Player"), open(next)]);
        assert_eq!(failures(&said), 1, "{said:?}");
        assert!(said[1].starts_with(SEVERAL), "{said:?}");
        assert!(said.last().is_some_and(|c| c.contains("Opening")));
    }
    // With a limit the engine does not see the first attempt of the second
    // one. What waits then is the end of the first one all the same.
    let steps = [open("Fake Player"), open("Fake Editor")];
    let desktop = Arc::new(FakeDesktop::new());
    let said = opening_on(desktop, Some(&["fakeplayer", "fakeedit"]), &steps);
    assert_eq!((said.len(), failures(&said)), (2, 1), "{said:?}");
    assert!(said[1].contains("Opening"), "{said:?}");
}

/// A desktop on which `open` finds nothing, and a program that is found
/// cannot be opened. It says nothing of that to the watcher.
struct OpensNothing(FakeDesktop);

impl Desktop for OpensNothing {
    fn status(&self) -> deskhawk_core::Status {
        self.0.status()
    }
    fn windows(&self) -> deskhawk_core::Result<Vec<deskhawk_core::WindowInfo>> {
        self.0.windows()
    }
    fn see(
        &self,
        window: &WindowSel,
        opts: &deskhawk_core::SeeOptions,
    ) -> deskhawk_core::Result<deskhawk_core::Snapshot> {
        self.0.see(window, opts)
    }
    fn find(
        &self,
        query: &Query,
        max: usize,
    ) -> deskhawk_core::Result<Vec<deskhawk_core::FindHit>> {
        self.0.find(query, max)
    }
    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.0.act(steps, stop_on_error)
    }
    fn act_within(
        &self,
        step: &Step,
        bounds: &dyn deskhawk_core::Bounds,
    ) -> deskhawk_core::Result<StepResult> {
        self.0.act_within(step, bounds)
    }
    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        self.0.changes_since(since)
    }
    fn wait(
        &self,
        since: u64,
        until: &WaitUntil,
        timeout_ms: u64,
    ) -> deskhawk_core::Result<deskhawk_core::WaitResult> {
        self.0.wait(since, until, timeout_ms)
    }
    fn look(
        &self,
        target: &deskhawk_core::LookTarget,
        max_px: u32,
    ) -> deskhawk_core::Result<deskhawk_core::Look> {
        self.0.look(target, max_px)
    }
    fn stop(&self, reason: &str) {
        self.0.stop(reason)
    }
    fn watch_steps(&self, watcher: Option<Arc<dyn StepWatcher>>) -> bool {
        self.0.watch_steps(watcher)
    }
    fn programs(&self) -> deskhawk_core::Result<Vec<deskhawk_core::Program>> {
        self.0.programs()
    }
}

/// The agent gets the error of the second attempt, and so does the person.
#[test]
fn a_program_that_cannot_be_opened_has_its_own_end() {
    let desktop = Arc::new(OpensNothing(FakeDesktop::new()));
    let said = opening_on(desktop, None, &[open("Fake Editor")]);
    assert_eq!(said.len(), 2, "{said:?}");
    let line = "badge Refused [a] Refused: not available here |";
    assert!(said[1].starts_with(line), "{said:?}");
}

/// Only a call of a client can go on, and only after some errors.
#[test]
fn a_bad_end_is_held_only_for_an_open_that_can_go_on() {
    let ends = |step: &str, error, effect| {
        let (events, queue) = mpsc::sync_channel(8);
        let presenter = Presenter {
            events,
            health: healthy(),
            most: Duration::ZERO,
            late: Mutex::default(),
        };
        let result = StepResult {
            error,
            ..result(step, effect, "")
        };
        let told = || queue.try_recv().is_ok();
        presenter.ends(&result);
        assert!(told(), "outside of a call: {step}");
        let now = acting_as("a", || {
            presenter.ends(&result);
            told()
        });
        assert_eq!(told(), !now, "at the end of the call: {step}");
        now
    };
    use ErrorCode::*;
    for error in [NotFound, Refused, Invalid, OutOfScope] {
        assert!(!ends("open x", Some(error), Effect::Failed), "{error:?}");
        assert!(ends("click e1", Some(error), Effect::Failed), "{error:?}");
    }
    for error in [Stopped, Paused, Timeout, NoAccess, Os, Unsupported] {
        assert!(ends("open x", Some(error), Effect::Failed), "{error:?}");
    }
    assert!(ends("open x", None, Effect::Confirmed));
    // Only the host knows that the next end is of the same step. It can come
    // without a word that the second attempt began.
    for (goes_on, told) in [(true, 1), (false, 2)] {
        let (events, queue) = mpsc::sync_channel(8);
        let presenter = Presenter {
            events,
            health: healthy(),
            most: Duration::ZERO,
            late: Mutex::default(),
        };
        acting_as("a", || {
            let first = StepResult {
                error: Some(NotFound),
                ..result("open x", Effect::Failed, "")
            };
            presenter.ends(&first);
            if goes_on {
                open_goes_on();
            }
            presenter.ends(&result("open x", Effect::Confirmed, ""));
        });
        assert_eq!(queue.try_iter().count(), told);
    }
}

#[test]
fn bringing_a_window_to_the_front_marks_nothing_in_it() {
    let (mut show, screen) = show();
    let focus = Step::Focus {
        window: WindowSel::Focused,
    };
    let view = View::of(&notice(focus, "window", "Notepad"));
    show.begin(me(), "a".into(), view, Instant::now());
    assert_eq!(
        screen.take(),
        [
            r#"badge Acting [a] Bringing "Notepad" to the front |  | Ctrl+Alt+Shift+X stops"#,
            "tray Acting DeskHawk: a is acting",
        ]
    );
}

/// What nothing checks is one plain word also in the tip of the tray icon.
#[cfg(feature = "engine")]
#[test]
fn the_tip_of_the_tray_icon_has_the_plain_name() {
    let (mut show, screen) = show();
    let who = acting_as("Claude: stopped | x", who_now);
    show.begin(me(), who, pressing("Save"), Instant::now());
    let tip = "tray Acting DeskHawk: Claudestoppedx is acting".to_string();
    assert!(screen.take().contains(&tip));
}

/// Nothing changes its meaning on the way to the overlay.
#[cfg(feature = "engine")]
#[test]
fn the_overlay_is_told_what_the_host_means() {
    use deskhawk_overlay::{Capabilities, Outcome as Mark, State as Drawn};
    for (state, drawn) in [
        (State::Idle, Drawn::Idle),
        (State::Acting, Drawn::Acting),
        (State::Waiting, Drawn::Waiting),
        (State::Paused, Drawn::Paused),
        (State::Stopped, Drawn::Stopped),
        (State::Error, Drawn::Error),
        (State::Refused, Drawn::Refused),
    ] {
        assert_eq!(Drawn::from(state), drawn);
    }
    for (outcome, mark) in [
        (Outcome::Confirmed, Mark::Confirmed),
        (Outcome::NoChange, Mark::NoChange),
        (Outcome::Unverified, Mark::Unverified),
        (Outcome::Refused, Mark::Refused),
        (Outcome::Failed, Mark::Failed),
    ] {
        assert_eq!(Mark::from(outcome), mark);
    }
    assert_eq!(corner_and_size(Rect::new(1, 2, 3, 4)), (1, 2, 3, 4));
    let badge = deskhawk_overlay::Badge::from(Badge {
        state: State::Refused,
        who: "a".into(),
        text: "b".into(),
        note: "c".into(),
        stop_hint: "d".into(),
    });
    assert_eq!(badge.state, Drawn::Refused);
    let words = [badge.who, badge.text, badge.note, badge.stop_hint];
    assert_eq!(words, ["a", "b", "c", "d"]);
    for left_out in [true, false] {
        let can = Capabilities {
            capture_exclusion: left_out,
            per_monitor_dpi: true,
            bar_hotkey: false,
        };
        assert_eq!(seen_in_capture(&can), !left_out);
    }
}

#[test]
fn every_effect_has_its_own_mark() {
    for (effect, mark, word) in [
        (Effect::Confirmed, "Confirmed", "Idle [a] Confirmed: "),
        (Effect::NoChange, "NoChange", "Idle [a] No change: "),
        (Effect::Unverified, "Unverified", "Idle [a] Not verified: "),
        (Effect::Refused, "Refused", "Refused [a] Refused: "),
        (Effect::Failed, "Failed", "Error [a] Failed: "),
    ] {
        let (mut show, screen) = show();
        let now = Instant::now();
        show.begin(me(), "a".into(), pressing("Save"), now);
        screen.take();
        show.end(me(), "a".into(), ended(effect, None), now);
        show.tick(now + GRACE);
        let calls = screen.take();
        assert_eq!(calls[0], format!("outline end {mark}"));
        assert!(calls[1].starts_with(&format!("badge {word}")), "{calls:?}");
    }
    assert_eq!(outcome_of(Effect::Skipped), None);
}

#[test]
fn after_the_last_step_the_screen_empties_in_two_goes() {
    let (mut show, screen) = show();
    let start = Instant::now();
    assert_eq!(show.due(start), None, "nothing to do while idle");
    let step = notice(key("ctrl+s"), "", "");
    show.begin(me(), "claude".into(), View::of(&step), start);
    screen.take();
    // While a step runs nothing goes, however long it takes.
    show.tick(start + Duration::from_secs(60));
    assert!(screen.take().is_empty());
    let end = start + Duration::from_secs(61);
    show.end(me(), "claude".into(), ended(Effect::Confirmed, None), end);
    // First the badge says how it ended.
    assert_eq!(show.due(end), Some(GRACE));
    show.tick(end + GRACE - Duration::from_millis(1));
    assert!(screen.take().is_empty());
    show.tick(end + GRACE);
    assert_eq!(
        screen.take(),
        [
            "badge Idle [claude] Confirmed: pressed Ctrl+S |  | Ctrl+Alt+Shift+X stops",
            "tray Idle DeskHawk: idle",
        ]
    );
    assert_eq!(show.due(end), Some(QUIET_AFTER));
    show.tick(end + QUIET_AFTER - Duration::from_millis(1));
    assert!(screen.take().is_empty());
    show.tick(end + QUIET_AFTER);
    assert_eq!(
        screen.take(),
        [
            "pointer hide",
            "outline hide",
            "keys hide",
            "badge Idle [claude] Ready |  | Ctrl+Alt+Shift+X stops",
        ]
    );
    assert_eq!(show.due(end + QUIET_AFTER), Some(HIDE_AFTER - QUIET_AFTER));
    show.tick(end + HIDE_AFTER);
    // The tray icon stays.
    assert_eq!(screen.take(), ["badge hide"]);
    assert_eq!(show.due(end + HIDE_AFTER), None);
}

#[test]
fn a_step_whose_end_is_never_told_does_not_stay_for_ever() {
    let (mut show, screen) = show();
    let start = Instant::now();
    show.begin(
        me(),
        "a".into(),
        View::of(&notice(key("tab"), "", "")),
        start,
    );
    screen.take();
    assert_eq!(show.due(start), Some(LOST_AFTER));
    show.tick(start + LOST_AFTER);
    assert!(screen.take().contains(&"badge hide".to_string()));
}

#[test]
fn a_stop_stays_in_the_tray_until_the_host_ends() {
    let (mut show, screen) = show();
    let start = Instant::now();
    show.stop(start);
    let calls = screen.take();
    assert!(
        calls.contains(&"badge Stopped [] Stopped: to continue, run deskhawk resume |  | ".into()),
        "{calls:?}"
    );
    assert!(calls.contains(&"tray Stopped DeskHawk: stopped".to_string()));
    // Said again it changes nothing.
    show.stop(start);
    assert!(screen.take().is_empty());
    show.tick(start + HIDE_AFTER);
    assert_eq!(screen.take(), ["badge hide"]);
}

const STOP_LINE: &str = "Stopped: to continue, run deskhawk resume |  | ";

#[test]
fn after_a_stop_nothing_else_is_said_or_marked() {
    let (mut show, screen) = show();
    let now = Instant::now();
    show.begin(me(), "a".into(), pressing("Save"), now);
    // A refusal waits for its time to be over, and another step runs.
    let refused = ended(Effect::Refused, Some(ErrorCode::OutOfScope));
    show.end(another(), "b".into(), refused, now);
    show.stop(now);
    let calls = screen.take();
    assert_eq!(
        calls[calls.len() - 2..],
        [
            format!("badge Stopped [] {STOP_LINE}"),
            "tray Stopped DeskHawk: stopped".into()
        ]
    );
    // Neither of them comes back.
    show.tick(now + QUIET_AFTER);
    assert!(screen.take().is_empty());
    let late = ended(Effect::Failed, Some(ErrorCode::Timeout));
    show.end(me(), "a".into(), late, now);
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    show.begin(me(), "a".into(), pressing("Save"), now);
    show.tick(now + QUIET_AFTER);
    assert!(screen.take().is_empty());
    show.tick(now + HIDE_AFTER);
    assert_eq!(screen.take(), ["badge hide"]);
}

#[test]
fn a_stop_wins_over_every_other_state() {
    let recording = Recording::default();
    let hint = Box::new(|| "x stops".to_string());
    let mut show = Show::new(Box::new(recording.clone()), Box::new(|| None), hint, true);
    assert_eq!(recording.take(), ["tray Stopped DeskHawk: stopped"]);
    show.icon(State::Acting);
    assert!(recording.take().is_empty());
    show.badge(State::Acting, "Pressing".into());
    assert_eq!(recording.take(), [format!("badge Stopped [] {STOP_LINE}")]);
}

#[test]
fn a_host_that_starts_while_stopped_says_so_once() {
    let screen = Recording::default();
    let desktop = Arc::new(FakeDesktop::new());
    desktop.stop("before");
    let (stop, _) = mpsc::channel();
    let (_, presence) = start(
        &settings("on", "fast"),
        Some(screen.starter()),
        desktop,
        Box::new(|| None),
        stop,
        Box::new(|| {}),
    );
    let presence = presence.expect("presence");
    screen.wait_for("badge Stopped");
    // The host tells of the stop too, and steps are refused.
    presence.stopped();
    let watcher = presence.watcher();
    watcher.begins(&notice(key("tab"), "", ""));
    watcher.ends(&result("key tab", Effect::Refused, "stopped"));
    drop(presence);
    assert_eq!(badges(&screen), [format!("badge Stopped [] {STOP_LINE}")]);
}

#[test]
fn the_stop_line_of_the_start_goes_like_every_other() {
    let recording = Recording::default();
    let boxed = Box::new(recording.clone());
    let mut show = Show::new(
        boxed,
        Box::new(|| None),
        Box::new(|| "x stops".into()),
        true,
    );
    let now = Instant::now();
    show.say_stopped(now);
    assert_eq!(
        badges(&recording),
        [format!("badge Stopped [] {STOP_LINE}")]
    );
    assert_eq!(show.due(now), Some(HIDE_AFTER));
    show.tick(now + HIDE_AFTER);
    assert_eq!(recording.take(), ["badge hide"]);
    assert_eq!(show.due(now + HIDE_AFTER), None);
}

#[test]
fn a_stop_forgets_the_steps_that_ran_and_the_refusal() {
    let (mut show, _) = show();
    let now = Instant::now();
    show.begin(me(), "a".into(), pressing("Save"), now);
    let refused = ended(Effect::Refused, Some(ErrorCode::OutOfScope));
    show.end(another(), "b".into(), refused, now);
    show.stop(now);
    assert!(show.running.is_empty() && show.told.is_none());
    assert_eq!(show.due(now), Some(HIDE_AFTER));
    // Nor is it told how the last one ended.
    let (mut show, _) = self::show();
    show.begin(me(), "a".into(), pressing("Save"), now);
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    assert!(show.done.is_some());
    show.stop(now);
    assert!(show.done.is_none());
}

#[test]
fn a_step_whose_place_is_not_known_takes_the_pointer_away() {
    let unplaced = |step: Step, name: &str| {
        View::of(&StepNotice {
            place: None,
            ..notice(step, "button", name)
        })
    };
    let press = || click(on("e2"), MouseButton::Left, 1, "");
    let point = Target::Point { x: 1, y: 2 };
    for (step, name) in [
        (press(), "Delete"),
        (click(point, MouseButton::Left, 1, ""), ""),
        (typed("sent", Some("e2")), "Name"),
        (typed("sent", None), ""),
        (set("e2", "sent"), "Name"),
    ] {
        // One's own pointer, during the step before and after it.
        for ends in [false, true] {
            let (mut show, screen) = show();
            let now = Instant::now();
            let cancel = View::of(&notice(press(), "button", "Cancel"));
            show.begin(me(), "a".into(), cancel, now);
            if ends {
                show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
            }
            screen.take();
            show.begin(me(), "a".into(), unplaced(step.clone(), name), now);
            let calls = screen.take();
            assert_eq!(calls[..2], ["pointer hide", "outline hide"], "{step:?}");
            let marks = ["pointer ", "outline ", "click", "writing", "label"];
            let marked = |c: &String| marks.iter().any(|m| c.starts_with(m));
            assert!(!calls[2..].iter().any(marked), "{calls:?}");
        }
    }
    // A step that acts on no control leaves its own pointer where it is.
    let (mut show, screen) = show();
    let now = Instant::now();
    show.begin(me(), "a".into(), pressing("Save"), now);
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    screen.take();
    show.begin(me(), "a".into(), unplaced(key("ctrl+s"), ""), now);
    assert!(!screen.take().iter().any(|c| c.contains("hide")));
}

#[test]
fn the_pointer_never_has_the_name_of_a_caller_that_did_not_move_it() {
    let place = |step: Step| View::of(&notice(step, "edit", "Name"));
    let none = |step: Step| View::of(&StepNotice::new(&step, false, false));
    for step in [
        open("notepad"),
        typed("sent", None),
        key("ctrl+s"),
        Step::Wait { ms: 1 },
    ] {
        let (mut show, screen) = show();
        let now = Instant::now();
        show.begin(me(), "a".into(), place(set("e1", "x")), now);
        screen.take();
        show.begin(another(), "b".into(), none(step.clone()), now);
        let calls = screen.take();
        assert_eq!(calls[..2], ["writing false", "pointer hide"], "{step:?}");
        let named = |c: &String| c.starts_with("label") || c == "writing true";
        assert!(!calls.iter().any(named), "{calls:?}");
        // Back at the step of a, with its form and the name it still has.
        show.end(another(), "b".into(), ended(Effect::Confirmed, None), now);
        show.fall_back();
        let b = show.running.last().unwrap().by;
        show.end(b, "b".into(), ended(Effect::Confirmed, None), now);
        let calls = screen.take();
        assert!(!calls.iter().any(|c| c.starts_with("label")), "{calls:?}");
        let nth = |part: &str| calls.iter().position(|c| c == part);
        let there = nth("pointer 106,215");
        assert!(there.is_some() && there < nth("writing true"), "{calls:?}");
    }
}

#[test]
fn the_writing_form_goes_with_its_step_also_when_a_later_one_covers_it() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let writes = View::of(&notice(set("e3", "sent"), "edit", "Name"));
    show.begin(me(), "a".into(), writes, now);
    // Another command of the same caller, that leaves the pointer there.
    let wait = View::of(&StepNotice::new(&Step::Wait { ms: 9 }, false, false));
    show.begin(another(), "a".into(), wait, now);
    assert_eq!(forms(&screen.take()), ["writing true"]);
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    assert_eq!(forms(&screen.take()), ["writing false"]);
}

#[test]
fn a_drag_that_comes_back_has_its_pointer_at_the_end() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let drag = Step::Drag {
        from: on("e1"),
        to: on("e2"),
        via: vec![],
        button: MouseButton::Left,
    };
    let drag = StepNotice {
        to: Some(Rect::new(900, 700, 40, 20)),
        ..notice(drag, "listitem", "Card")
    };
    show.begin(me(), "a".into(), View::of(&drag), now);
    let other = another();
    show.begin(other, "b".into(), pressing("Save"), now);
    screen.take();
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    let calls = screen.take();
    let to = |c: &&String| c.starts_with("pointer") || c.starts_with("drag");
    let to: Vec<&String> = calls.iter().filter(to).collect();
    assert_eq!(to, ["pointer 920,710"], "{calls:?}");
}

#[test]
fn a_caller_has_one_step_at_a_time() {
    let (mut show, screen) = show();
    let now = Instant::now();
    // The end of the first one was never told.
    show.begin(me(), "a".into(), pressing("Open"), now);
    show.begin(me(), "a".into(), pressing("Save"), now);
    assert_eq!(show.running.len(), 1);
    screen.take();
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    assert_eq!(screen.take(), ["outline end Confirmed"]);
}

#[test]
fn while_a_refusal_shows_no_other_step_comes_back() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let other = another();
    show.begin(me(), "a".into(), pressing("Open"), now);
    show.begin(other, "b".into(), pressing("Save"), now);
    let refused = ended(Effect::Refused, Some(ErrorCode::OutOfScope));
    show.end(another(), "c".into(), refused, now);
    screen.take();
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    assert_eq!(screen.take(), ["outline end Confirmed"]);
    show.tick(now + QUIET_AFTER);
    let calls = screen.take().join("\n");
    assert!(calls.contains(r#"badge Acting [a] Pressing "Open""#));
}

// ---------------------------------------------------- how the last one ended

fn badges(screen: &Recording) -> Vec<String> {
    let calls = screen.take().into_iter();
    calls.filter(|c| c.starts_with("badge")).collect()
}

#[test]
fn the_badge_says_how_the_last_step_ended() {
    let bare = |step: Step| StepNotice::new(&step, false, true);
    let save_as = WaitUntil::Window {
        title_contains: "Save As".into(),
        present: true,
    };
    let typing = || notice(typed("sent", Some("e3")), "edit", "File name:");
    let press = click(on("e1"), MouseButton::Left, 1, "");
    let done = |effect| ended(effect, None);
    for (told, ending, line) in [
        (
            notice(press, "button", "Save"),
            done(Effect::Confirmed),
            r#"Confirmed: clicked "Save""#,
        ),
        (
            bare(key("ctrl+a")),
            done(Effect::NoChange),
            "No change: pressed Ctrl+A",
        ),
        (
            typing(),
            done(Effect::Unverified),
            r#"Not verified: typed in "File name""#,
        ),
        (
            bare(wait_for(save_as)),
            done(Effect::Confirmed),
            r#"Confirmed: waited for "Save As""#,
        ),
        (
            typing(),
            read_back(&[("e3", "notes.md")]),
            r#"Confirmed: "File name" is "notes.md""#,
        ),
        // It shows also when the step is not confirmed: the badge is the only
        // place for it.
        (
            typing(),
            Ending {
                effect: Effect::Unverified,
                ..read_back(&[("e3", "notes.md")])
            },
            r#"Not verified: "File name" reads "notes.md""#,
        ),
        (
            typing(),
            Ending {
                effect: Effect::NoChange,
                ..read_back(&[("e3", "notes.md")])
            },
            r#"No change: "File name" reads "notes.md""#,
        ),
    ] {
        let (mut show, screen) = show();
        let now = Instant::now();
        show.begin(me(), "a".into(), View::of(&told), now);
        screen.take();
        show.end(me(), "a".into(), ending, now);
        assert!(badges(&screen).is_empty(), "it waits a moment");
        assert_eq!(show.due(now), Some(GRACE));
        show.tick(now + GRACE);
        let calls = screen.take();
        let badge = format!("badge Idle [a] {line} |  | Ctrl+Alt+Shift+X stops");
        assert_eq!(calls, [badge, "tray Idle DeskHawk: idle".into()]);
        // Then it is as if nothing had been.
        show.tick(now + QUIET_AFTER);
        assert!(badges(&screen)[0].starts_with("badge Idle [a] Ready"));
    }
}

#[test]
fn a_step_that_follows_at_once_leaves_no_word_of_the_one_before() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let soon = now + GRACE - Duration::from_millis(1);
    show.begin(me(), "a".into(), pressing("Open"), now);
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    show.begin(me(), "a".into(), pressing("Save"), soon);
    assert!(show.done.is_none());
    show.tick(now + GRACE);
    let said = badges(&screen);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said.iter().all(|c| c.starts_with("badge Acting")));
    // Nor does a refusal give way to it.
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), soon);
    let refused = ended(Effect::Refused, Some(ErrorCode::OutOfScope));
    show.end(another(), "b".into(), refused, soon);
    show.tick(soon + GRACE);
    let said = badges(&screen);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("badge Refused [b]"));
}

#[test]
fn while_another_step_runs_the_end_of_one_is_not_said() {
    for later_ends in [true, false] {
        let (mut show, screen) = show();
        let now = Instant::now();
        let other = another();
        show.begin(me(), "a".into(), pressing("Open"), now);
        show.begin(other, "b".into(), pressing("Save"), now);
        let (by, who) = if later_ends {
            (other, "b")
        } else {
            (me(), "a")
        };
        show.end(by, who.into(), ended(Effect::Confirmed, None), now);
        show.tick(now + GRACE);
        let said = badges(&screen);
        assert!(said.iter().all(|c| c.starts_with("badge Acting")));
        // Nor later, when the other one has gone without an end.
        assert!(show.done.is_none());
    }
}

#[test]
fn how_a_step_ended_is_said_after_a_refusal_has_had_its_time() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    let refused = ended(Effect::Refused, Some(ErrorCode::OutOfScope));
    show.end(another(), "b".into(), refused, now);
    show.begin(me(), "a".into(), pressing("Save"), at(100));
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), at(2_000));
    screen.take();
    show.tick(at(2_400));
    assert!(badges(&screen).is_empty());
    assert_eq!(show.due(at(2_400)), Some(Duration::from_millis(100)));
    show.tick(at(2_500));
    let said = badges(&screen);
    assert!(said[0].starts_with(r#"badge Idle [a] Confirmed: pressed "Save""#));
    // It has as long as any other line, though the step ended before.
    let quiet = at(2_500) + QUIET_AFTER;
    assert_eq!(show.due(at(2_500)), Some(QUIET_AFTER));
    show.tick(quiet - Duration::from_millis(1));
    assert!(badges(&screen).is_empty());
    show.tick(quiet);
    assert!(badges(&screen)[0].starts_with("badge Idle [a] Ready"));
}

#[test]
fn a_line_that_was_not_put_off_moves_no_other_time() {
    assert_eq!(GRACE, Duration::from_millis(150));
    let (mut show, screen) = show();
    let now = Instant::now();
    show.begin(me(), "a".into(), pressing("Save"), now);
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    show.tick(now + GRACE);
    screen.take();
    assert_eq!(show.due(now), Some(QUIET_AFTER));
}

// ----------------------------------------------- a step that does not begin

#[test]
fn a_step_that_never_began_leaves_no_mark_at_another_place() {
    for (step, goes) in [
        ("click e5", true),
        ("click 640,360 x2", true),
        ("invoke p3", true),
        ("type <4 chars> into e7", true),
        ("type <4 chars>", false),
        ("key ctrl+s", false),
        ("open notepad", false),
    ] {
        let (mut show, screen) = show();
        let now = Instant::now();
        show.begin(me(), "a".into(), pressing("Open"), now);
        show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
        screen.take();
        show.end(me(), "a".into(), refused(step, "why"), now);
        let calls = screen.take();
        let marks = if goes { 2 } else { 0 };
        assert_eq!(
            calls[..marks],
            ["pointer hide", "outline hide"][..marks],
            "{step}"
        );
        assert_eq!(
            calls[marks..],
            [
                "badge Refused [a] Refused: the step was not run |  | Ctrl+Alt+Shift+X stops",
                "tray Refused DeskHawk: a step was refused",
            ],
            "{step}"
        );
        // The marks of a step that still runs are its own.
        show.begin(another(), "b".into(), pressing("Save"), now);
        screen.take();
        show.end(me(), "a".into(), refused(step, "why"), now);
        assert!(!screen.take().iter().any(|c| c.contains("hide")));
    }
}

#[test]
fn what_a_step_acts_on_is_read_from_its_echo() {
    for (echo, aim) in [
        ("click e12 right x2", Aim::Control),
        ("click p3", Aim::Control),
        ("click 640,360", Aim::Point),
        ("click -640,-1 with ctrl", Aim::Point),
        ("hover 1,2", Aim::Point),
        ("drag e1 to 3,4", Aim::Control),
        ("scroll 1,2 dy=3", Aim::Point),
        ("invoke e1", Aim::Control),
        ("set e1 <3 chars>", Aim::Control),
        ("toggle e1 to on", Aim::Control),
        ("select e1", Aim::Control),
        ("expand e1", Aim::Control),
        ("collapse e1", Aim::Control),
        ("type \"a into b\" into e1", Aim::Control),
        ("type \"walk into e1\"", Aim::Window),
        ("type <3 chars>", Aim::Window),
        ("key ctrl+s", Aim::Window),
        ("hold shift 300ms", Aim::Window),
        ("focus \"click e1\"", Aim::Window),
        ("open click e1", Aim::Opened),
        ("wait 5ms", Aim::Window),
        ("wait_for window \"x\" present 5ms", Aim::Window),
        ("", Aim::Window),
    ] {
        assert_eq!(aim_of(echo), aim, "{echo}");
    }
}

#[test]
fn what_is_not_there_is_said_of_every_step() {
    for (step, error, line) in [
        ("click e9", ErrorCode::NotFound, "the control is not there"),
        ("click e9", ErrorCode::StaleRef, "the control is not there"),
        (
            "focus \"x\"",
            ErrorCode::NotFound,
            "the window is not there",
        ),
        (
            "wait_for quiet",
            ErrorCode::NotFound,
            "the window is not there",
        ),
        ("open x", ErrorCode::NotFound, "what it opens is not there"),
    ] {
        let result = StepResult {
            error: Some(error),
            ..result(step, Effect::Failed, "detail")
        };
        let says = reason(&Ending::of(&result, None), None);
        assert_eq!(says.text, format!("Failed: {line}"), "{step}");
    }
    let bare = reason(&ended(Effect::Failed, None), None);
    assert_eq!(bare.text, "Failed: the step did not work");
}

/// The words of the engines, copied. They are in crates/win/src/actions.rs,
/// crates/mac/src/actions.rs, crates/linux/src/actions.rs and
/// crates/scene/src/held.rs.
#[test]
fn a_refusal_of_the_engine_is_told_in_the_tools_words() {
    const CLOSES: &str = "it would close the window";
    const COVERED: &str = "another window is in the way";
    const HIDDEN: &str = "the control is not on screen";
    const CANNOT: &str = "the control cannot do that";
    const OWN: &str = "DeskHawk's own window is there";
    let close = |what| deskhawk_scene::scene::close_note(what, 0x10, "alt+f4");
    for (detail, says) in [
        (close("e12").as_str(), CLOSES),
        (close("p3").as_str(), CLOSES),
        (close("that point").as_str(), CLOSES),
        (close("-10,20").as_str(), CLOSES),
        ("another window came to that point", COVERED),
        ("another window came to the front", COVERED),
        ("another window came over e5", COVERED),
        ("another window came over it", COVERED),
        ("another window came over its end", COVERED),
        ("another window covers e5", COVERED),
        ("e5 has no rectangle on screen", HIDDEN),
        ("e5 has no invoke action", CANNOT),
        ("p3 has no expand action", CANNOT),
        ("a window of DeskHawk itself is at that point", OWN),
        (
            "a window of DeskHawk itself has the keyboard; focus the window that is meant",
            OWN,
        ),
        // A name from the screen chooses nothing.
        (
            r#"another window covers "x closes the whole window; ""#,
            COVERED,
        ),
        (r#""e1 closes the whole window; " is not there"#, NOT_RUN),
        ("Save closes the whole window; x", NOT_RUN),
        ("e1 is \"x\" closes the whole window; ", NOT_RUN),
        ("\"another window \" is busy", NOT_RUN),
        ("e5 has no rectangle on screen, says it", NOT_RUN),
        ("Save has no rectangle on screen", NOT_RUN),
        ("e5 has no invoke action, says it", NOT_RUN),
        ("e5 has no big red action", NOT_RUN),
        ("e5 has no  action", NOT_RUN),
        ("e has no invoke action", NOT_RUN),
        (r#"e1 "a window of DeskHawk itself " x"#, NOT_RUN),
        ("e5x has no invoke action", NOT_RUN),
        ("the app did not answer", NOT_RUN),
        ("", NOT_RUN),
    ] {
        let ending = refused("click e1", detail);
        let line = reason(&ending, None).text;
        assert_eq!(line, format!("Refused: {says}"), "{detail}");
        // With the control known the words are the same.
        assert_eq!(reason(&ending, Some("\"Save\"")).text, line);
        // Another code says what it always does.
        let other = Ending {
            error: Some(ErrorCode::OutOfScope),
            ..ending
        };
        let line = reason(&other, None).text;
        assert_eq!(line, "Refused: outside the app limit");
    }
    // A step that had begun can end so too.
    let late = Ending {
        effect: Effect::Failed,
        ..refused("drag e1 to e2", "another window came over its end")
    };
    let line = reason(&late, Some("\"Card\"")).text;
    assert_eq!(line, "Failed: another window is in the way");
}

#[test]
fn a_refusal_after_the_step_began_keeps_its_marks() {
    let (mut show, screen) = show();
    let now = Instant::now();
    show.begin(me(), "a".into(), pressing("Save"), now);
    screen.take();
    let covered = refused("invoke e1", "another window covers e1");
    show.end(me(), "a".into(), covered, now);
    let calls = screen.take();
    assert_eq!(calls[0], "outline end Refused");
    assert!(calls[1].starts_with("badge Refused [a] Refused: another window is in the way |"));
    assert!(!calls.iter().any(|c| c.contains("hide")), "{calls:?}");
}

#[test]
fn the_end_of_another_callers_step_leaves_the_running_one_alone() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let other = another();
    let step = notice(
        Step::Invoke {
            target: "e1".into(),
        },
        "button",
        "Save",
    );
    show.begin(me(), "a".into(), View::of(&step), now);
    screen.take();
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    assert!(screen.take().is_empty());
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    assert_eq!(screen.take(), ["outline end Confirmed"]);
}

/// The id of a thread that is none of the test's own.
fn another() -> ThreadId {
    std::thread::spawn(me).join().unwrap()
}

fn pressing(name: &str) -> View {
    let step = Step::Invoke {
        target: "e1".into(),
    };
    View::of(&notice(step, "button", name))
}

#[test]
fn of_two_steps_the_one_still_running_comes_back_when_the_later_one_ends() {
    let (mut show, screen) = show();
    let start = Instant::now();
    let long = View::of(&notice(typed("sent", Some("e3")), "edit", "Name:"));
    let other = another();
    show.begin(me(), "a".into(), long, start);
    show.begin(other, "b".into(), pressing("Save"), start);
    screen.take();
    show.end(other, "b".into(), ended(Effect::Confirmed, None), start);
    assert_eq!(
        screen.take(),
        [
            "outline end Confirmed",
            "label a",
            "pointer 106,215",
            "writing true",
            "outline 100,200,80,30",
            r#"badge Acting [a] Typing in "Name" |  | Ctrl+Alt+Shift+X stops"#,
            "tray Acting DeskHawk: a is acting",
        ]
    );
    // It is not idle, however long the first one takes.
    show.tick(start + Duration::from_secs(60));
    assert!(screen.take().is_empty());
    assert_eq!(show.due(start), Some(LOST_AFTER));
    // Now nothing runs, and its value shows as ever.
    let end = start + Duration::from_secs(61);
    show.end(me(), "a".into(), read_back(&[("e3", "Ada")]), end);
    assert_eq!(screen.take(), ["writing false", "outline end Confirmed"]);
    show.tick(end + GRACE);
    let said = screen.take();
    assert!(said[0].starts_with(r#"badge Idle [a] Confirmed: "Name" is "Ada" |"#));
    assert_eq!(said[1], "tray Idle DeskHawk: idle");
    show.tick(end + QUIET_AFTER);
    assert!(badges(&screen)[0].starts_with("badge Idle [a] Ready"));
}

#[test]
fn when_the_earlier_of_two_steps_ends_the_later_one_stays() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let other = another();
    show.begin(me(), "a".into(), pressing("Open"), now);
    show.begin(other, "b".into(), pressing("Save"), now);
    screen.take();
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    assert!(screen.take().is_empty());
    show.tick(now + HIDE_AFTER);
    assert!(screen.take().is_empty());
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    assert_eq!(screen.take(), ["outline end Confirmed"]);
}

#[test]
fn a_refusal_shows_while_another_callers_step_runs_and_then_gives_way() {
    let (mut show, screen) = show();
    let now = Instant::now();
    show.begin(me(), "a".into(), pressing("Save"), now);
    screen.take();
    let refused = ended(Effect::Refused, Some(ErrorCode::OutOfScope));
    show.end(another(), "b".into(), refused, now);
    assert_eq!(
        screen.take(),
        // The pointer is where the step of a is, and keeps that name.
        [
            "badge Refused [b] Refused: outside the app limit |  | Ctrl+Alt+Shift+X stops",
            "tray Refused DeskHawk: a step was refused",
        ]
    );
    // It can be read for a while.
    assert_eq!(show.due(now), Some(QUIET_AFTER));
    show.tick(now + QUIET_AFTER - Duration::from_millis(1));
    assert!(screen.take().is_empty());
    show.tick(now + QUIET_AFTER);
    let calls = screen.take();
    let named = |c: &String| c.starts_with("label");
    assert!(!calls.iter().any(named), "{calls:?}");
    assert!(calls.contains(&"tray Acting DeskHawk: a is acting".to_string()));
    assert!(
        !calls.iter().any(|c| c.starts_with("click")),
        "pressed once only"
    );
    assert_eq!(show.due(now), Some(LOST_AFTER));
}

#[test]
fn a_refusal_stays_when_another_caller_begins_a_step() {
    for ends_meanwhile in [false, true] {
        let (mut show, screen) = show();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let other = another();
        show.begin(me(), "a".into(), pressing("Delete"), start);
        let refused = ended(Effect::Refused, Some(ErrorCode::OutOfScope));
        show.end(me(), "a".into(), refused, start);
        screen.take();
        show.begin(other, "b".into(), pressing("Save"), at(100));
        let calls = screen.take();
        // It shows where the new step acts, and the words stay.
        for shown in ["label b", "pointer 172,215", "outline 100,200,80,30"] {
            assert!(calls.contains(&shown.to_string()), "{shown}: {calls:?}");
        }
        let covers = |c: &String| c.starts_with("badge") || c.starts_with("tray");
        assert!(!calls.iter().any(covers), "{calls:?}");
        if ends_meanwhile {
            show.end(other, "b".into(), ended(Effect::Confirmed, None), at(200));
            assert_eq!(screen.take(), ["outline end Confirmed"]);
            // How it ended waits for the refusal to have its time.
            assert_eq!(show.due(start), Some(QUIET_AFTER));
            show.tick(at(200) + GRACE);
            assert!(screen.take().is_empty());
            show.begin(other, "b".into(), pressing("Save"), at(300));
            assert!(!screen.take().iter().any(covers));
        }
        assert_eq!(show.due(start), Some(QUIET_AFTER));
        show.tick(start + QUIET_AFTER - Duration::from_millis(1));
        assert!(screen.take().is_empty());
        // Then the badge says what the new step does.
        show.tick(start + QUIET_AFTER);
        let calls = screen.take();
        let says = r#"badge Acting [b] Pressing "Save" |  | Ctrl+Alt+Shift+X stops"#;
        assert!(calls.contains(&says.to_string()), "{calls:?}");
        assert!(!calls.iter().any(|c| c.starts_with("click")));
    }
}

#[test]
fn the_next_step_of_the_refused_caller_shows_at_once() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let refused = ended(Effect::Refused, Some(ErrorCode::OutOfScope));
    show.begin(me(), "a".into(), pressing("Delete"), now);
    show.end(me(), "a".into(), refused, now);
    screen.take();
    // Another caller does not take the words away. The same one does, also
    // when it is a new command with a connection and a thread of its own.
    let covers = |c: &String| c.starts_with("badge");
    show.begin(another(), "b".into(), pressing("Open"), now);
    assert!(!screen.take().iter().any(covers));
    show.begin(another(), "a".into(), pressing("Save"), now);
    let calls = screen.take().join("\n");
    assert!(
        calls.contains(r#"badge Acting [a] Pressing "Save""#),
        "{calls}"
    );
}

/// The changes of the pointer's form among these calls.
fn forms(calls: &[String]) -> Vec<&str> {
    let form = |c: &&String| c.starts_with("writing");
    calls.iter().filter(form).map(String::as_str).collect()
}

#[test]
fn the_pointer_writes_while_a_step_puts_text_in_and_not_longer() {
    let now = Instant::now();
    let steps = [
        typed("sent", Some("e3")),
        typed("sent", None),
        set("e3", "sent"),
    ];
    for step in steps {
        for effect in [
            Effect::Confirmed,
            Effect::NoChange,
            Effect::Unverified,
            Effect::Refused,
            Effect::Failed,
            Effect::Skipped,
        ] {
            let (mut show, screen) = show();
            let view = View::of(&notice(step.clone(), "edit", "Name:"));
            show.begin(me(), "a".into(), view, now);
            let calls = screen.take();
            assert_eq!(forms(&calls), ["writing true"], "{calls:?}");
            let nth = |part: &str| calls.iter().position(|c| c.starts_with(part));
            assert!(nth("pointer") < nth("writing"), "{calls:?}");
            assert!(!format!("{calls:?}").contains("sent"));
            show.end(me(), "a".into(), ended(effect, None), now);
            assert_eq!(forms(&screen.take()), ["writing false"], "{effect:?}");
        }
    }
    // No other step writes.
    for step in [
        key("a"),
        hold("ctrl"),
        click(on("e3"), MouseButton::Left, 1, ""),
        Step::Invoke {
            target: "e1".into(),
        },
        open("notepad"),
        Step::Wait { ms: 1 },
    ] {
        let (mut show, screen) = show();
        show.begin(me(), "a".into(), View::of(&notice(step, "", "")), now);
        show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
        show.tick(now + QUIET_AFTER);
        assert!(forms(&screen.take()).is_empty());
    }
}

/// The overlay takes the pointer off the text only when the calls come in this
/// order and the pointer was sent into the control. Every name it is told
/// counts as new, and then stays at the control for longer.
#[test]
fn a_step_that_writes_sends_pointer_form_and_outline_in_this_order() {
    let now = Instant::now();
    let b = another();
    // Everything that says where the step is, in the order of the calls.
    let places = |screen: &Recording| -> Vec<String> {
        let parts = ["label", "pointer", "writing", "outline"];
        let place = |c: &String| parts.iter().any(|part| c.starts_with(part));
        screen.take().into_iter().filter(place).collect()
    };
    let end = |show: &mut Show, by, who: &str| {
        show.end(by, who.into(), ended(Effect::Confirmed, None), now);
    };
    let tiny = Rect::new(500, 600, 3, 2);
    for step in [typed("sent", Some("e3")), set("e3", "sent")] {
        let view = |place: Rect| {
            let notice = StepNotice {
                place: Some(place),
                ..notice(step.clone(), "edit", "Name")
            };
            let view = View::of(&notice);
            let (x, y) = view.at.unwrap();
            assert!(place.contains(x, y), "{x},{y} is not in {place:?}");
            view
        };
        let (mut show, screen) = show();
        show.begin(me(), "a".into(), view(HERE), now);
        let first = [
            "label a",
            "pointer 106,215",
            "writing true",
            "outline 100,200,80,30",
        ];
        assert_eq!(places(&screen), first);
        end(&mut show, me(), "a");
        assert_eq!(places(&screen), ["writing false", "outline end Confirmed"]);
        // The next one of the same caller has no name.
        show.begin(me(), "a".into(), view(tiny), now);
        let next = ["pointer 501,601", "writing true", "outline 500,600,3,2"];
        assert_eq!(places(&screen), next);
        // One of another caller begins while it writes: the form stays.
        show.begin(b, "b".into(), view(HERE), now);
        let other = ["label b", "pointer 106,215", "outline 100,200,80,30"];
        assert_eq!(places(&screen), other);
        // The one before comes back in the same order.
        end(&mut show, b, "b");
        let back = [
            "writing false",
            "outline end Confirmed",
            "label a",
            "pointer 501,601",
            "writing true",
            "outline 500,600,3,2",
        ];
        assert_eq!(places(&screen), back);
        // Neither does a pause make the caller another one.
        end(&mut show, me(), "a");
        show.tick(now + QUIET_AFTER);
        screen.take();
        show.begin(me(), "a".into(), view(HERE), now + QUIET_AFTER);
        assert_eq!(places(&screen), first[1..]);
    }
}

#[test]
fn the_writing_form_ends_with_a_stop_a_lost_step_and_a_refusal_before_the_step() {
    let now = Instant::now();
    let writes = || View::of(&notice(set("e3", "sent"), "edit", "Name:"));
    let refused = || ended(Effect::Refused, Some(ErrorCode::Paused));

    let (mut stopped, screen) = show();
    stopped.begin(me(), "a".into(), writes(), now);
    stopped.stop(now);
    stopped.end(me(), "a".into(), refused(), now);
    assert_eq!(forms(&screen.take()), ["writing true", "writing false"]);

    let (mut lost, screen) = show();
    lost.begin(me(), "a".into(), writes(), now);
    lost.tick(now + LOST_AFTER);
    assert_eq!(forms(&screen.take()), ["writing true", "writing false"]);

    // A step that never began has no form, also right after one that had.
    let (mut never, screen) = show();
    never.end(me(), "a".into(), refused(), now);
    assert!(forms(&screen.take()).is_empty());
    never.begin(me(), "a".into(), writes(), now);
    never.end(me(), "a".into(), read_back(&[]), now);
    never.end(me(), "a".into(), refused(), now);
    assert_eq!(forms(&screen.take()), ["writing true", "writing false"]);
}

#[test]
fn the_writing_form_belongs_to_the_step_on_the_screen() {
    let now = Instant::now();
    let other = another();
    let (mut show, screen) = show();
    let writes = View::of(&notice(set("e3", "sent"), "edit", "Name:"));
    show.begin(me(), "a".into(), writes, now);
    show.begin(other, "b".into(), pressing("Save"), now);
    assert_eq!(forms(&screen.take()), ["writing true", "writing false"]);
    // The one that writes comes back, and ends.
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    assert_eq!(forms(&screen.take()), ["writing true"]);
    show.end(other, "b".into(), ended(Effect::Confirmed, None), now);
    assert!(forms(&screen.take()).is_empty(), "not its step");
    show.end(me(), "a".into(), ended(Effect::Confirmed, None), now);
    assert_eq!(forms(&screen.take()), ["writing false"]);
}

#[test]
fn the_writing_form_is_gone_when_the_host_ends_during_a_step() {
    let screen = Recording::default();
    let (stop, _) = mpsc::channel();
    let desktop = Arc::new(FakeDesktop::new());
    let starter = Some(screen.starter());
    let settings = settings("on", "fast");
    let (_, presence) = start(
        &settings,
        starter,
        desktop,
        Box::new(|| None),
        stop,
        Box::new(|| {}),
    );
    let presence = presence.expect("presence");
    let step = notice(set("e3", "sent"), "edit", "Name:");
    presence.watcher().begins(&step);
    drop(presence);
    let calls = screen.take();
    assert_eq!(forms(&calls), ["writing true", "writing false"]);
    let nth = |part: &str| calls.iter().position(|c| c == part);
    assert!(nth("writing false") < nth("clear"), "{calls:?}");
}

#[test]
fn a_place_outside_the_screen_never_reaches_the_drawing() {
    let recording = Recording {
        area: Some(Rect::new(-1920, 0, 3840, 1080)),
        ..Recording::default()
    };
    let mut show = Show::new(
        Box::new(recording.clone()),
        Box::new(|| None),
        Box::new(String::new),
        false,
    );
    let now = Instant::now();
    let far = [
        Rect::new(1_000_000, 1_000_000, 1, 1),
        Rect::new(100, 5_000, 80, 30),
        Rect::new(i32::MIN, i32::MIN, 10, 10),
        Rect::new(i32::MAX, i32::MAX, i32::MAX, i32::MAX),
        Rect::new(1920, 0, 10, 10),
    ];
    let drag = Step::Drag {
        from: on("e1"),
        to: Target::Point { x: 3, y: 4 },
        via: vec![],
        button: MouseButton::Left,
    };
    let press = click(on("e1"), MouseButton::Left, 1, "");
    let draws = |calls: &[String]| {
        let words = ["pointer", "outline 1", "outline -", "drag", "click"];
        let hit = |c: &&String| words.iter().any(|w| c.starts_with(w)) && !c.ends_with("hide");
        calls.iter().filter(hit).cloned().collect::<Vec<_>>()
    };
    for place in far {
        let bad = [
            StepNotice {
                place: Some(place),
                ..notice(press.clone(), "button", "Save")
            },
            StepNotice {
                place: Some(place),
                to: Some(Rect::new(3, 4, 1, 1)),
                ..notice(drag.clone(), "button", "Save")
            },
        ];
        for n in bad {
            show.begin(me(), "a".into(), View::of(&n), now);
            show.click(me());
            assert!(draws(&recording.take()).is_empty(), "{place:?}");
            // Nor when the step comes back after another one.
            show.fall_back();
            assert!(draws(&recording.take()).is_empty(), "{place:?}");
        }
        let half = StepNotice {
            to: Some(place),
            ..notice(drag.clone(), "button", "Save")
        };
        show.begin(me(), "a".into(), View::of(&half), now);
        assert_eq!(
            draws(&recording.take()),
            ["pointer 140,215", "outline 100,200,80,30"],
            "{place:?}"
        );
    }
    // On a screen to the left of the first one.
    let left = StepNotice {
        place: Some(Rect::new(-500, 10, 20, 20)),
        ..notice(press, "button", "Save")
    };
    show.begin(me(), "a".into(), View::of(&left), now);
    assert_eq!(
        draws(&recording.take()),
        ["pointer -490,20", "outline -500,10,20,20"]
    );
    show.click(me());
    assert_eq!(rings(&recording), ["click 1"]);
}

#[test]
fn a_refused_step_that_began_last_shows_before_the_other_comes_back() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let other = another();
    show.begin(me(), "a".into(), pressing("Open"), now);
    show.begin(other, "b".into(), pressing("Save"), now);
    screen.take();
    let failed = ended(Effect::Failed, Some(ErrorCode::StaleRef));
    show.end(other, "b".into(), failed, now);
    let calls = screen.take();
    let last = calls.iter().rfind(|c| c.starts_with("badge")).unwrap();
    assert!(last.starts_with(r#"badge Error [b] Failed: "Save" is not there"#));
    show.tick(now + QUIET_AFTER);
    let calls = screen.take().join("\n");
    assert!(
        calls.contains(r#"badge Acting [a] Pressing "Open""#),
        "{calls}"
    );
}

#[test]
fn a_lost_step_uncovers_nothing_and_hides_no_other() {
    let (mut show, screen) = show();
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    show.begin(me(), "a".into(), pressing("Open"), now);
    show.begin(another(), "b".into(), pressing("Save"), later);
    screen.take();
    show.tick(now + LOST_AFTER);
    assert!(screen.take().is_empty(), "the later one stays as it is");
    show.tick(later + LOST_AFTER);
    assert!(screen.take().contains(&"badge hide".to_string()));
}

// ------------------------------------------------------------- who and note

#[test]
fn who_is_the_clients_name_or_agent() {
    assert_eq!(who_now(), "agent");
    assert_eq!(acting_as("claude", who_now), "claude");
    assert_eq!(acting_as("cli", who_now), "agent");
    // One word, in a build that draws.
    let (parts, cut) = if cfg!(feature = "engine") {
        ("abc", "")
    } else {
        ("ab c", "…")
    };
    assert_eq!(acting_as("a\u{202E}b\nc", who_now), parts);
    let long = acting_as(&"n".repeat(64), who_now);
    assert_eq!(long, format!("{}{cut}", "n".repeat(WHO_CHARS)));
    // The name of before comes back, also after a panic.
    acting_as("outer", || {
        let inner = std::panic::catch_unwind(|| {
            acting_as("inner", || {
                std::panic::resume_unwind(Box::new("a test panic"))
            })
        });
        assert!(inner.is_err());
        assert_eq!(who_now(), "outer");
    });
    assert_eq!(who_now(), "agent");
}

#[test]
fn the_note_names_the_app_limit() {
    let apps = |list: &[&str]| Allowed::Apps(list.iter().map(|a| a.to_string()).collect());
    assert_eq!(limit_note(&Allowed::Every), None);
    assert_eq!(limit_note(&apps(&["chrome"])).unwrap(), "Chrome only");
    assert_eq!(
        limit_note(&apps(&["notepad", "chrome"])).unwrap(),
        "Chrome and Notepad only"
    );
    assert_eq!(limit_note(&apps(&["a", "b", "c"])).unwrap(), "3 apps only");
    assert_eq!(limit_note(&apps(&[])).unwrap(), "No app allowed");
    // A name that is more than one plain word stands in quotes, as it is.
    for (name, note) in [
        ("every app, not chrome", r#""every app, not chrome" only"#),
        ("no limit. not chrome", r#""no limit. not chrome" only"#),
        ("ctrl+alt+del stops,", r#""ctrl+alt+del stops," only"#),
        (
            "stopped. press enter to go on,",
            r#""stopped. press enter to…" only"#,
        ),
        ("b\u{FC}ro", "\"b\u{FC}ro\" only"),
        ("a\"b", r#""a'b" only"#),
        ("\u{200B}", "an app only"),
        ("7-zip_file.manager", "7-zip_file.manager only"),
    ] {
        assert_eq!(limit_note(&apps(&[name])).unwrap(), note);
    }
    assert_eq!(
        limit_note(&apps(&["no limit", "chrome"])).unwrap(),
        r#"Chrome and "no limit" only"#
    );
    let unreadable = Allowed::Unreadable("why".into());
    assert_eq!(limit_note(&unreadable).unwrap(), "No app allowed");
}

#[test]
fn the_stop_hint_names_a_way_that_works() {
    assert_eq!(stop_hint(true), "Ctrl+Alt+Shift+X stops");
    assert_eq!(stop_hint(false), "Stop: tray icon");
}

/// The key named on screen is the one the engine registers.
#[cfg(all(windows, feature = "engine"))]
#[test]
fn the_stop_key_shown_is_the_one_the_engine_registers() {
    let config = deskhawk_win::WinConfig::default();
    assert!(format::STOP_KEY.eq_ignore_ascii_case(&config.guard.stop_hotkey));
}

// --------------------------------------------------------------- settings

#[test]
fn a_flag_wins_over_the_environment_and_the_defaults_are_on_and_fast() {
    let read = |mode_flag, pace_flag, mode_var, pace_var| {
        let (s, warnings) = Settings::read(mode_flag, pace_flag, mode_var, pace_var).unwrap();
        (s.mode, s.pace, s.source, warnings.len())
    };
    let var = MODE_VAR;
    assert_eq!(read(None, None, None, None), (Mode::On, Pace::Fast, var, 0));
    assert_eq!(
        read(None, None, Some(" OFF "), Some("Slow")),
        (Mode::Off, Pace::Slow, var, 0)
    );
    assert_eq!(
        read(Some("record"), Some("follow"), Some("off"), Some("slow")),
        (Mode::Record, Pace::Follow, "--presence", 0)
    );
    // An empty variable is as good as none.
    assert_eq!(
        read(None, None, Some(""), Some(" ")),
        (Mode::On, Pace::Fast, var, 0)
    );
    // An unknown value: a warning for a variable, an error for a flag.
    assert_eq!(
        read(None, None, Some("no"), Some("5")),
        (Mode::On, Pace::Fast, var, 2)
    );
    let (_, warnings) = Settings::read(None, None, Some("no"), None).unwrap();
    assert_eq!(
        warnings,
        ["DESKHAWK_PRESENCE is ignored: it must be one of on, off, record"]
    );
    assert_eq!(
        Settings::read(Some("no"), None, None, None).unwrap_err(),
        "--presence: must be one of on, off, record"
    );
    assert_eq!(
        Settings::read(None, Some(""), None, None).unwrap_err(),
        "--pace: must be one of fast, follow, slow"
    );
}

fn started(settings: &Settings, starter: Option<Starter>) -> (Report, Option<Presence>) {
    let desktop = Arc::new(FakeDesktop::new());
    let (stop, _) = mpsc::channel();
    start(
        settings,
        starter,
        desktop,
        Box::new(|| None),
        stop,
        Box::new(|| {}),
    )
}

#[test]
fn the_report_says_what_is_shown_and_why_not() {
    let screen = Recording::default();
    let line = |mode: &str, pace: &str| {
        let (report, presence) = started(&settings(mode, pace), Some(screen.starter()));
        assert_eq!(presence.is_some(), mode != "off");
        (report.word, report.line())
    };
    assert_eq!(
        line("on", "fast"),
        ("on", "presence: on (overlay, tray icon)".into())
    );
    assert_eq!(
        line("on", "slow"),
        ("on", "presence: on (overlay, tray icon; pace slow)".into())
    );
    assert_eq!(
        line("record", "fast"),
        (
            "record",
            "presence: record (overlay, tray icon; screen recordings show it too)".into()
        )
    );
    assert_eq!(
        line("off", "fast"),
        ("off", "presence: off (--presence)".into())
    );
    // Where the system does not leave the windows out of screen capture.
    screen.in_capture.store(true, Ordering::Relaxed);
    let seen = "presence: on (overlay, tray icon; visible to screen capture)";
    assert_eq!(line("on", "fast"), ("on", seen.into()));
    assert_eq!(
        line("record", "fast").1,
        "presence: record (overlay, tray icon; screen recordings show it too)"
    );
    screen.in_capture.store(false, Ordering::Relaxed);
    let (by_var, _) = Settings::read(None, None, Some("off"), None).unwrap();
    let (report, _) = started(&by_var, Some(screen.starter()));
    assert_eq!(report.line(), "presence: off (DESKHAWK_PRESENCE)");
    let (report, _) = started(&settings("on", "fast"), None);
    assert_eq!(report.line(), "presence: off (fake desktop)");

    let without = |why: NoScreen| {
        let (report, presence) = started(
            &settings("on", "fast"),
            Some(Box::new(move |_, _| Err(why))),
        );
        assert!(presence.is_none());
        assert_eq!(report.word, "unavailable");
        report.line()
    };
    assert_eq!(
        without(NoScreen::Unsupported),
        "presence: not available on this system"
    );
    assert_eq!(
        without(NoScreen::Failed("no desktop".into())),
        "presence: not available (no desktop)"
    );
}

// -------------------------------------------------------------- the engine

#[test]
fn only_the_asked_pace_holds_a_step_up_and_never_for_long() {
    // The pointer says it needs a minute.
    for (pace, most) in [("fast", 0), ("follow", 250), ("slow", 1_200)] {
        let screen = Recording {
            eta_ms: 60_000,
            ..Default::default()
        };
        let desktop = Arc::new(FakeDesktop::new());
        let (stop, _) = mpsc::channel();
        let (_, presence) = start(
            &settings("on", pace),
            Some(screen.starter()),
            desktop,
            Box::new(|| None),
            stop,
            Box::new(|| {}),
        );
        let presence = presence.unwrap();
        let begins = |notice: &StepNotice| {
            let begun = Instant::now();
            presence.watcher.begins(notice);
            begun.elapsed()
        };
        let pointed = notice(
            Step::Invoke {
                target: "e1".into(),
            },
            "button",
            "Add",
        );
        let took = begins(&pointed);
        assert!(took >= Duration::from_millis(most), "{pace}: {took:?}");
        // Room for a busy machine, far below what the pointer asked for.
        assert!(
            took < Duration::from_millis(most + 5_000),
            "{pace}: {took:?}"
        );
    }
}

#[test]
fn the_time_the_drawing_took_to_answer_is_part_of_the_wait() {
    let (events, queue) = mpsc::sync_channel(8);
    let presenter = Presenter {
        events,
        health: healthy(),
        most: Duration::from_millis(2_000),
        late: Mutex::default(),
    };
    let slow = std::thread::spawn(move || {
        let Ok(Event::Begin { answer, .. }) = queue.recv() else {
            panic!("no step began");
        };
        std::thread::sleep(Duration::from_millis(1_500));
        let _ = answer.unwrap().send(Duration::from_secs(60));
    });
    let step = Step::Invoke {
        target: "e1".into(),
    };
    let begun = Instant::now();
    presenter.begins(&notice(step, "button", "Add"));
    let took = begun.elapsed();
    slow.join().unwrap();
    assert!(took >= Duration::from_millis(1_990), "{took:?}");
    assert!(took < Duration::from_millis(3_000), "{took:?}");
}

/// What decides whether a step waits is whether it asks for an answer.
#[test]
fn a_step_waits_for_the_pointer_only_with_a_place_and_a_pace() {
    let step = Step::Invoke {
        target: "e1".into(),
    };
    let placed = notice(step.clone(), "button", "Add");
    let bare = StepNotice::new(&step, false, false);
    // These have a place, and are not held up for the drawing.
    let pasting = notice(paste(Some("e1")), "edit", "Name");
    let window = notice(arrange(Arrange::Maximize), "", "Notes");
    let item = notice(menu(&["File"]), "", "Notes");
    for (most, notice, waits) in [
        (0, &placed, false),
        (1, &bare, false),
        (1, &placed, true),
        (1, &pasting, false),
        (1, &window, false),
        (1, &item, false),
    ] {
        let (events, queue) = mpsc::sync_channel(8);
        let most = Duration::from_millis(most);
        let health = healthy();
        Presenter {
            events,
            health,
            most,
            late: Mutex::default(),
        }
        .begins(notice);
        let Ok(Event::Begin { answer, .. }) = queue.recv() else {
            panic!("no step began");
        };
        assert_eq!(answer.is_some(), waits, "{most:?}");
    }
}

#[test]
fn the_report_follows_what_the_screen_says_later() {
    let screen = Recording::default();
    let desktop = Arc::new(FakeDesktop::new());
    let (stop, _) = mpsc::channel();
    let settings = settings("on", "fast");
    let starter = Some(screen.starter());
    let (report, _presence) = start(
        &settings,
        starter,
        desktop.clone(),
        Box::new(|| None),
        stop,
        Box::new(|| {}),
    );
    let fields = || {
        let mut status = Map::new();
        report.add_to(&mut status);
        Value::Object(status)
    };
    assert_eq!(
        fields(),
        json!({ "presence": "on", "presence_in_capture": false })
    );
    // The first window that is made shows that the system does not do it. No
    // step begins or ends after that.
    screen.in_capture.store(true, Ordering::Relaxed);
    assert_eq!(fields()["presence_in_capture"], true);
    assert!(report.line().ends_with("; visible to screen capture)"));
    let mut off = Map::new();
    Report::off("test").add_to(&mut off);
    assert_eq!(Value::Object(off), json!({ "presence": "off" }));
}

#[test]
fn a_status_does_not_wait_for_a_screen_that_hangs() {
    let (events, _queue) = mpsc::sync_channel(8);
    let health = Arc::new(Health::new(true, Box::new(|| {})));
    let drawing = Drawing {
        events,
        health: health.clone(),
    };
    let report = Report::shown(&settings("on", "fast"), drawing, key_works());
    let begun = Instant::now();
    // Nobody reads the queue: what was known last is the answer.
    assert!(report.line().ends_with("; visible to screen capture)"));
    assert!(begun.elapsed() < Duration::from_secs(5));
    // One that is known to have stopped goes on being so.
    health.died();
    assert!(report.line().contains("the drawing has stopped"));
}

/// Presence on this screen, and how often it said that the drawing stopped.
fn watched(pace: &str, screen: &Recording) -> (Report, Presence, Arc<AtomicUsize>) {
    let told = Arc::new(AtomicUsize::new(0));
    let count = told.clone();
    let (stop, _) = mpsc::channel();
    let (report, presence) = start(
        &settings("on", pace),
        Some(screen.starter()),
        Arc::new(FakeDesktop::new()),
        Box::new(|| None),
        stop,
        Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }),
    );
    (report, presence.expect("presence"), told)
}

fn key_works() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(true))
}

/// The engine takes the stop key later than at its start when another program
/// lets it go then.
#[test]
fn a_stop_key_that_comes_or_goes_changes_what_is_said() {
    let screen = Recording::default();
    let (report, presence, _) = watched("fast", &screen);
    let engine = |keys: &[&str]| deskhawk_core::Status {
        platform: "windows".into(),
        capabilities: keys.iter().map(|k| k.to_string()).collect(),
        ..FakeDesktop::new().status()
    };
    let badge = || {
        let step = StepNotice::new(&open("notepad"), false, false);
        presence.watcher().begins(&step);
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let calls = screen.take();
            if let Some(call) = calls.iter().rev().find(|c| c.starts_with("badge ")) {
                return call.clone();
            }
            assert!(Instant::now() < until, "no badge");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    presence.follow(&engine(&["see"]));
    assert!(badge().ends_with("| Stop: tray icon"));
    presence.follow(&engine(&["see", "stop_key"]));
    assert!(badge().ends_with("| Ctrl+Alt+Shift+X stops"));
    screen.fail();
    assert_eq!(report.line(), STOPPED_LINE);
    presence.follow(&engine(&["see"]));
    assert!(report.line().ends_with(r#"(stop with "deskhawk stop")"#));
}

fn fields(report: &Report) -> Value {
    let mut status = Map::new();
    report.add_to(&mut status);
    Value::Object(status)
}

const STOPPED_LINE: &str = "presence: on, but the drawing has stopped: restart the engine host \
                            to get it back (the stop key still works)";

#[test]
fn a_status_says_when_the_drawing_has_stopped_and_goes_on_saying_so() {
    let screen = Recording::default();
    let (report, presence, told) = watched("fast", &screen);
    assert_eq!(report.line(), "presence: on (overlay, tray icon)");
    let well = json!({ "presence": "on", "presence_in_capture": false });
    assert_eq!(fields(&report), well);
    assert_eq!(told.load(Ordering::SeqCst), 0);

    let stopped = json!({
        "presence": "on",
        "presence_in_capture": false,
        "presence_alive": false,
    });
    screen.fail();
    assert_eq!(report.line(), STOPPED_LINE);
    assert_eq!(fields(&report), stopped);
    screen.dead.store(false, Ordering::Relaxed);
    assert_eq!(report.clone().line(), STOPPED_LINE);
    assert_eq!(fields(&report), stopped);
    let step = notice(set("e3", "sent"), "edit", "Name:");
    presence.watcher().begins(&step);
    assert_eq!(report.line(), STOPPED_LINE);
    assert_eq!(told.load(Ordering::SeqCst), 1, "it is said once");

    // Where the stop key does not work, the line does not say that it does.
    let no_key = Report {
        stop_key: Arc::default(),
        ..report
    };
    assert!(no_key.line().ends_with(r#"(stop with "deskhawk stop")"#));
}

#[test]
fn a_drawing_that_takes_no_more_events_has_stopped() {
    let screen = Recording::default();
    let (report, presence, told) = watched("slow", &screen);
    let watcher = presence.watcher();
    let hangs = screen.hangs.lock().unwrap();
    // Without a place no step waits for the pointer.
    let step = StepNotice::new(&open("notepad"), false, false);
    let ending = result("open notepad", Effect::Confirmed, "");
    let begun = Instant::now();
    for _ in 0..QUEUE {
        watcher.begins(&step);
        watcher.ends(&ending);
    }
    assert!(begun.elapsed() < Duration::from_secs(5), "a step was held");
    assert_eq!(report.line(), STOPPED_LINE);
    assert_eq!(watcher.holds_at_most(), Duration::ZERO);
    assert_eq!(told.load(Ordering::SeqCst), 1);
    drop(hangs);
    // Nothing is left behind also after that.
    drop(presence);
    assert!(screen.all().contains(&"tray none".to_string()));
}

#[test]
fn a_drawing_that_is_busy_for_seconds_has_stopped() {
    let begun_ago = |ago: Duration| Health {
        since: Instant::now().checked_sub(ago).unwrap(),
        busy: AtomicU64::new(1),
        ..Health::new(false, Box::new(|| {}))
    };
    let step = StepNotice::new(&open("notepad"), false, false);
    for (ago, alive) in [
        (HUNG_AFTER / 5, true),
        (HUNG_AFTER + Duration::from_secs(1), false),
    ] {
        let (events, _queue) = mpsc::sync_channel(8);
        // A step finds out,
        let health = Arc::new(begun_ago(ago));
        let presenter = Presenter {
            events: events.clone(),
            health: health.clone(),
            most: Duration::from_millis(100),
            late: Mutex::default(),
        };
        presenter.begins(&step);
        assert_eq!(health.alive(), alive);
        assert_eq!(presenter.holds_at_most().is_zero(), !alive);
        // and so does a status.
        let health = Arc::new(begun_ago(ago));
        let drawing = Drawing { events, health };
        let report = Report::shown(&settings("on", "fast"), drawing, key_works());
        assert_eq!(report.line() == STOPPED_LINE, !alive);
    }
    // One that waits for something to do is never busy.
    let health = begun_ago(HUNG_AFTER * 2);
    health.busy(false);
    let (events, _queue) = mpsc::sync_channel(8);
    assert!(health.send(&events, Event::Stopped) && health.alive());
}

#[test]
fn the_drawing_says_while_it_is_at_work() {
    let screen = Recording::default();
    let (_report, presence, _) = watched("fast", &screen);
    let busy = || presence.watcher.health.busy.load(Ordering::SeqCst) > 0;
    let wait_until = |on: bool| {
        let until = Instant::now() + Duration::from_secs(20);
        while busy() != on {
            assert!(Instant::now() < until, "busy: {}", busy());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_until(false);
    let hangs = screen.hangs.lock().unwrap();
    let step = StepNotice::new(&open("notepad"), false, false);
    presence.watcher.begins(&step);
    wait_until(true);
    drop(hangs);
    wait_until(false);
}

#[test]
fn a_step_finds_out_that_the_drawing_has_stopped() {
    let screen = Recording::default();
    let (_report, presence, told) = watched("fast", &screen);
    screen.fail();
    let watcher = presence.watcher();
    for _ in 0..3 {
        watcher.begins(&notice(set("e3", "sent"), "edit", "Name:"));
    }
    let until = Instant::now() + Duration::from_secs(20);
    while told.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < until, "nobody was told");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(presence);
    assert_eq!(told.load(Ordering::SeqCst), 1);
}

#[test]
fn no_step_is_held_for_a_drawing_that_has_stopped() {
    // The pointer says it needs a minute.
    let screen = Recording {
        eta_ms: 60_000,
        ..Default::default()
    };
    let (_report, presence, _) = watched("slow", &screen);
    let watcher = presence.watcher();
    let step = notice(set("e3", "sent"), "edit", "Name:");
    let most = Duration::from_millis(1_200);
    assert_eq!(watcher.holds_at_most(), most);
    screen.fail();
    // The first one finds out, the second one knows.
    for _ in 0..2 {
        let begun = Instant::now();
        watcher.begins(&step);
        let took = begun.elapsed();
        assert!(took < most, "{took:?}");
        assert_eq!(watcher.holds_at_most(), Duration::ZERO);
    }
}

#[test]
fn a_drawing_thread_that_panicked_has_stopped() {
    let screen = Recording {
        panics: true,
        ..Default::default()
    };
    let (report, presence, told) = watched("slow", &screen);
    presence
        .watcher()
        .begins(&notice(set("e3", "sent"), "edit", "Name:"));
    assert_eq!(report.line(), STOPPED_LINE);
    assert_eq!(fields(&report)["presence_alive"], false);
    assert_eq!(told.load(Ordering::SeqCst), 1);
}

#[test]
fn a_drawing_that_ended_with_its_host_has_not_failed() {
    let screen = Recording::default();
    let (report, presence, told) = watched("fast", &screen);
    let watcher = presence.watcher();
    drop(presence);
    // A connection can still ask, and a step can still end.
    watcher.begins(&notice(set("e3", "sent"), "edit", "Name:"));
    assert_eq!(report.line(), "presence: on (overlay, tray icon)");
    assert_eq!(told.load(Ordering::SeqCst), 0);
}

fn healthy() -> Arc<Health> {
    Arc::new(Health::new(false, Box::new(|| {})))
}

#[test]
fn a_step_does_not_wait_for_a_screen_that_hangs() {
    let (events, _queue) = mpsc::sync_channel(8);
    let presenter = Presenter {
        events,
        health: healthy(),
        most: Duration::from_millis(100),
        late: Mutex::default(),
    };
    let begun = Instant::now();
    // Nobody reads the queue.
    presenter.begins(&notice(
        Step::Invoke {
            target: "e1".into(),
        },
        "",
        "",
    ));
    let took = begun.elapsed();
    assert!(took >= Duration::from_millis(100) && took < Duration::from_secs(1));
}

#[test]
fn a_step_that_finds_out_that_the_drawing_hangs_does_not_wait_for_it() {
    let hangs = Health {
        since: Instant::now().checked_sub(HUNG_AFTER * 2).unwrap(),
        busy: AtomicU64::new(1),
        ..Health::new(false, Box::new(|| {}))
    };
    let (events, _queue) = mpsc::sync_channel(8);
    let presenter = Presenter {
        events,
        health: Arc::new(hangs),
        most: Duration::from_secs(2),
        late: Mutex::default(),
    };
    let begun = Instant::now();
    presenter.begins(&notice(set("e3", "sent"), "edit", "Name:"));
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
}

#[test]
fn no_step_waits_for_the_pointer_after_a_stop() {
    let screen = Recording {
        eta_ms: 60_000,
        ..Default::default()
    };
    let (_report, presence, _) = watched("slow", &screen);
    presence.stopped();
    let begun = Instant::now();
    presence
        .watcher()
        .begins(&notice(set("e3", "sent"), "edit", "Name:"));
    let took = begun.elapsed();
    assert!(took < Duration::from_millis(1_000), "{took:?}");
}

#[test]
fn a_step_at_a_point_names_no_control() {
    let point = Target::Point { x: 140, y: 215 };
    let step = click(point, MouseButton::Left, 1, "");
    assert_eq!(View::of(&notice(step, "button", "Save")).control, None);
    assert_eq!(clicking("Save").control.as_deref(), Some(r#""Save""#));
}

#[test]
fn when_presence_ends_the_engine_forgets_it_and_the_icon_goes() {
    let screen = Recording::default();
    let desktop = Arc::new(FakeDesktop::new());
    let (stop, _) = mpsc::channel();
    let (_, presence) = start(
        &settings("on", "fast"),
        Some(screen.starter()),
        desktop.clone(),
        Box::new(|| None),
        stop,
        Box::new(|| {}),
    );
    // The engine holds the watcher too, until it is told to forget it.
    let watcher = Arc::downgrade(&presence.as_ref().unwrap().watcher);
    drop(presence);
    assert!(watcher.upgrade().is_none(), "the engine still has it");
    let calls = screen.take();
    assert_eq!(calls[calls.len() - 2..], ["clear", "tray none"]);
}
