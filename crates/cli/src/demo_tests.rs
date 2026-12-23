//! Tests of `deskhawk demo` on the fake desktop: the whole flow, and every
//! reason to end without a key.

use std::path::PathBuf;
use std::sync::Arc;

use deskhawk_core::{Desktop, Step, WindowSel};

use super::*;
use crate::audit::Audit;
use crate::fake::{FakeDesktop, EDITOR_ID};
use crate::limit::{LimitStore, Limited};
use crate::tools::{ChangeView, Session};

type Happens = Box<dyn FnOnce(&FakeDesktop)>;

/// The engine host as the demo meets it, and what may happen on the desktop
/// right before a step gets there.
struct Bench {
    desktop: Arc<FakeDesktop>,
    store: Arc<LimitStore>,
    session: Session,
    dir: PathBuf,
    /// Before the `act` with this number, counted from 0.
    before: Vec<(usize, Happens)>,
    /// Before the `see` with this number.
    before_see: Vec<(usize, Happens)>,
    /// Instead of the reply to the call of this tool with this number.
    instead: Option<(&'static str, usize, Value)>,
    /// Right after the `act` with this number.
    after: Vec<(usize, Happens)>,
    /// The steps of every `act` that was sent.
    sent: Vec<Value>,
    asked: Vec<String>,
}

impl Bench {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("deskhawk-demo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let desktop = Arc::new(FakeDesktop::new());
        let store = Arc::new(LimitStore::new(Some(dir.clone()), None));
        let limited = Arc::new(Limited::new(desktop.clone(), store.clone(), false));
        let session = Session::new(limited.clone(), Audit::off(), Instant::now());
        Self {
            desktop,
            store,
            session: session.with_limit(limited),
            dir,
            before: Vec::new(),
            before_see: Vec::new(),
            instead: None,
            after: Vec::new(),
            sent: Vec::new(),
            asked: Vec::new(),
        }
    }

    fn limit(&self, apps: &[&str]) {
        let apps = apps.iter().map(|a| a.to_string()).collect();
        self.store.save(Some(&apps)).unwrap();
    }

    fn before(&mut self, act: usize, what: impl FnOnce(&FakeDesktop) + 'static) {
        self.before.push((act, Box::new(what)));
    }

    fn after(&mut self, act: usize, what: impl FnOnce(&FakeDesktop) + 'static) {
        self.after.push((act, Box::new(what)));
    }

    /// Run the demo. Returns what was printed and how it ended.
    fn run(&mut self) -> (String, Result<(), String>) {
        let mut out = Vec::new();
        let times = Times {
            intro: Duration::ZERO,
            beat: Duration::ZERO,
            poll: Duration::from_millis(5),
            person: Duration::from_millis(400),
            window: Duration::from_millis(100),
            front: Duration::from_millis(30),
        };
        let ended = Demo {
            host: self,
            out: &mut out,
            times,
            fake: true,
            before: Vec::new(),
            seen_open: Vec::new(),
            came_up: false,
        }
        .run();
        let ended = ended.map_err(|fail| match fail {
            Fail::Runtime(why) => why,
            other => panic!("not exit code 1: {other:?}"),
        });
        (String::from_utf8(out).unwrap(), ended)
    }

    fn keys_sent(&self) -> usize {
        let keys = |s: &&Value| s.get("type").is_some() || s.get("key").is_some();
        self.sent.iter().filter(keys).count()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn due(list: &mut Vec<(usize, Happens)>, act: usize, desktop: &FakeDesktop) {
    while let Some(at) = list.iter().position(|(n, _)| *n == act) {
        (list.remove(at).1)(desktop);
    }
}

impl Host for Bench {
    fn tool(&mut self, name: &str, arguments: Value) -> Result<Value, Fail> {
        let number = self.asked.iter().filter(|t| *t == name).count();
        self.asked.push(name.to_string());
        let act = self.sent.len();
        if name == "act" {
            let steps = arguments["steps"].as_array().unwrap();
            assert_eq!(steps.len(), 1, "one step at a time");
            self.sent.push(steps[0].clone());
            due(&mut self.before, act, &self.desktop);
        }
        if name == "see" {
            due(&mut self.before_see, number, &self.desktop);
        }
        if let Some((_, _, reply)) = self
            .instead
            .take_if(|(tool, n, _)| *tool == name && *n == number)
        {
            return Ok(reply);
        }
        let reply = self
            .session
            .call(name, &arguments, &ChangeView::All, &|| false)
            .expect("a tool");
        if name == "act" {
            due(&mut self.after, act, &self.desktop);
        }
        Ok(reply.to_result(true))
    }

    fn programs(&mut self, text: &str) -> Result<Value, Fail> {
        self.asked.push("apps".into());
        let limited = Limited::new(self.desktop.clone(), self.store.clone(), false);
        Ok(crate::apps::answer(&limited, &json!({ "text": text })))
    }
}

fn open_calculator(desktop: &FakeDesktop) {
    desktop.act(
        &[Step::Open {
            target: "calc".into(),
        }],
        true,
    );
}

fn focus_the_editor(desktop: &FakeDesktop) {
    desktop.act(
        &[Step::Focus {
            window: WindowSel::Id(EDITOR_ID),
        }],
        true,
    );
}

/// Type into the Calculator in front.
fn type_there(desktop: &FakeDesktop, text: &str) {
    let text = text.into();
    desktop.act(&[Step::Type { text, into: None }], true);
}

fn calculators(desktop: &FakeDesktop) -> usize {
    let windows = desktop.windows().unwrap();
    windows.iter().filter(|w| w.app == "calculatorapp").count()
}

#[test]
fn the_whole_demo() {
    let mut bench = Bench::new("whole");
    let (out, ended) = bench.run();
    assert_eq!(ended, Ok(()), "{out}");
    assert_eq!(
        bench.sent,
        [
            json!({ "open": "calc" }),
            // Bound to the display, and no Enter.
            json!({ "type": "12*12=", "into": "e8195" }),
        ]
    );
    // Each command as a person types it, in this order, with its reply.
    let mut rest = out.as_str();
    for part in [
        "pretend Calculator",
        "\n> deskhawk --fake act open calc\n  1. open \"calc\" -> confirmed",
        "window opened \"Calculator\" (calculatorapp)",
        "\n> deskhawk --fake wait element CalculatorResults --window 0x1003 --timeout 10000\n  condition met",
        "\n> deskhawk --fake find CalculatorResults --window 0x1003\n  1 match",
        "\n> deskhawk --fake act type \"12*12=\" --into e8195\n  1. type \"12*12=\" into e8195 -> confirmed",
        "\n> deskhawk --fake wait text 144 --window 0x1003 --timeout 5000\n  condition met",
        "\n> deskhawk --fake find CalculatorResults --window 0x1003\n  1 match",
        "\nDeskHawk read from Calculator: \"Display is 144\"\n",
        "stays open",
        "deskhawk skill --install claude",
        "mcp.html",
        "commands.html",
    ] {
        let at = rest.find(part).unwrap_or_else(|| panic!("no {part:?} in {rest}"));
        rest = &rest[at + part.len()..];
    }
    assert!(out.lines().count() <= 45, "it stays short: {out}");
    // It closed nothing, and asked for nothing but these.
    assert_eq!(calculators(&bench.desktop), 1);
    for tool in &bench.asked {
        assert!(
            ["status", "see", "act", "wait", "find"].contains(&tool.as_str()),
            "{tool}"
        );
    }
}

#[test]
fn the_first_lines_say_how_to_stop() {
    let with = |capabilities: Value| {
        intro(&json!({ "platform": "windows", "capabilities": capabilities }))
    };
    let text = with(json!(["act", "stop_key"]));
    assert!(text.contains("Windows Calculator") && text.contains("Ctrl+Alt+Shift+X"));
    let text = with(json!(["act"]));
    assert!(text.contains("`deskhawk stop`") && !text.contains("Ctrl+Alt"));
}

#[test]
fn a_limit_without_calculator_ends_it_before_anything() {
    for apps in [&["fakeedit"][..], &["calc"], &[]] {
        let mut bench = Bench::new("limit");
        bench.limit(apps);
        let (out, ended) = bench.run();
        assert_eq!(out, "");
        assert!(ended.unwrap_err().contains("leaves Calculator out"));
        assert!(bench.sent.is_empty());
        assert_eq!(bench.asked, ["status"]);
    }
}

#[test]
fn a_limit_with_calculator_opens_it_by_its_name() {
    let mut bench = Bench::new("inside");
    bench.limit(&["calculatorapp"]);
    let (out, ended) = bench.run();
    assert_eq!(ended, Ok(()), "{out}");
    assert_eq!(bench.sent[0], json!({ "open": "Fake Calculator" }));
    assert!(out.contains("> deskhawk --fake act open \"Fake Calculator\"\n"));
    let mut bench = Bench::new("both");
    bench.limit(&["calc", "calculatorapp"]);
    assert_eq!(bench.run().1, Ok(()));
    assert_eq!(bench.sent[0], json!({ "open": "calc" }));
}

#[test]
fn a_stopped_engine_ends_it_with_how_to_resume() {
    let mut bench = Bench::new("stopped");
    bench.desktop.stop("stop key");
    let (out, ended) = bench.run();
    let why = ended.unwrap_err();
    assert!(why.contains("stopped (stop key)") && why.contains("`deskhawk --fake resume`"));
    assert_eq!(out, "");
    assert!(bench.sent.is_empty());
}

#[test]
fn a_stop_on_the_way_ends_it() {
    // Between two steps, and as a step gets there.
    let mut bench = Bench::new("stop-after");
    bench.after(0, |desktop| desktop.stop("stop key"));
    let why = bench.run().1.unwrap_err();
    assert!(why.contains("`deskhawk --fake resume`"), "{why}");
    assert_eq!(bench.keys_sent(), 0);

    let mut bench = Bench::new("stop-before");
    bench.before(1, |desktop| desktop.stop("stop key"));
    let (out, ended) = bench.run();
    assert!(ended.unwrap_err().contains("`deskhawk --fake resume`"));
    assert!(out.contains("into e8195 -> refused"), "{out}");
}

#[test]
fn it_waits_for_the_person_and_says_so() {
    let mut bench = Bench::new("person");
    bench.desktop.busy_for(Duration::from_millis(60));
    let (out, ended) = bench.run();
    assert_eq!(ended, Ok(()), "{out}");
    assert_eq!(out.matches("the demo waits until you let go").count(), 1);
    // Nothing was even tried meanwhile.
    assert_eq!(bench.sent.len(), 2);
}

#[test]
fn a_step_refused_for_the_person_is_sent_again_and_counts_once() {
    let mut bench = Bench::new("again");
    bench.before(1, |desktop| desktop.busy_for(Duration::from_millis(60)));
    let (out, ended) = bench.run();
    assert_eq!(ended, Ok(()), "{out}");
    assert_eq!(bench.sent[1], bench.sent[2]);
    assert_eq!(bench.sent.len(), 3);
    assert_eq!(out.matches("the demo waits until you let go").count(), 1);
}

#[test]
fn a_step_that_was_cut_short_is_not_sent_again() {
    let mut bench = Bench::new("cut");
    let text =
        "1. type \"12*12=\" into e8195 -> failed (input, 9 ms): paused: 2 of 6 characters had been typed";
    bench.instead = Some((
        "act",
        1,
        json!({
            "content": [{ "type": "text", "text": text }],
            "structuredContent": { "steps": [{ "effect": "failed", "error": "paused" }] },
            "isError": true,
        }),
    ));
    let (out, ended) = bench.run();
    assert!(ended.unwrap_err().contains("did not go through"));
    assert!(out.contains("2 of 6 characters"));
    assert_eq!(bench.keys_sent(), 1);
}

#[test]
fn a_person_who_stays_ends_it() {
    let mut bench = Bench::new("stays");
    bench.desktop.busy_for(Duration::from_secs(60));
    let why = bench.run().1.unwrap_err();
    assert!(why.contains("still using the mouse or keyboard"), "{why}");
    assert!(bench.sent.is_empty());
}

#[test]
fn no_key_goes_out_while_another_window_is_in_front() {
    // Before the first key.
    let mut bench = Bench::new("front");
    bench.after(0, focus_the_editor);
    let why = bench.run().1.unwrap_err();
    assert!(why.contains("not the window in front"), "{why}");
    assert_eq!(bench.keys_sent(), 0);
    // While the sum waits for the person, who takes another window.
    let mut bench = Bench::new("front-waiting");
    bench.before(1, |desktop| {
        focus_the_editor(desktop);
        desktop.busy_for(Duration::from_millis(40));
    });
    let (out, ended) = bench.run();
    let why = ended.unwrap_err();
    assert!(why.contains("not the window in front"), "{why}");
    assert_eq!(bench.keys_sent(), 1, "refused, and not sent again: {out}");
    // Another Calculator is another window.
    let mut bench = Bench::new("front-second");
    bench.before(1, |desktop| {
        open_calculator(desktop);
        desktop.busy_for(Duration::from_millis(40));
    });
    let (out, ended) = bench.run();
    let why = ended.unwrap_err();
    assert!(why.contains("not the window in front"), "{why}");
    assert_eq!(bench.keys_sent(), 1, "refused, and not sent again: {out}");
    // A window that is in no list, such as a prompt of the system.
    let mut bench = Bench::new("front-unlisted");
    bench.after(0, |desktop| desktop.cover(0x9999));
    assert!(bench.run().1.is_err());
    assert_eq!(bench.keys_sent(), 0);
}

#[test]
fn a_calculator_that_is_open_already_is_left_alone() {
    let mut bench = Bench::new("open");
    open_calculator(&bench.desktop);
    let (out, ended) = bench.run();
    assert!(ended.unwrap_err().contains("Calculator is open already"));
    assert_eq!(out, "");
    assert!(bench.sent.is_empty());
}

#[test]
fn a_calculator_opened_while_the_demo_waits_is_left_alone() {
    let mut bench = Bench::new("open-later");
    // The first try is refused for the person, who opens one meanwhile.
    bench.before(0, |desktop| {
        open_calculator(desktop);
        desktop.busy_for(Duration::from_millis(40));
    });
    assert!(bench.run().1.unwrap_err().contains("open already"));
    assert_eq!(bench.sent.len(), 1);
    assert_eq!(calculators(&bench.desktop), 1);
}

/// Windows tells a minimized Calculator by the name of another program, and
/// `open` may bring that one back in place of a new one.
#[test]
fn a_calculator_that_was_there_under_another_name_is_left_alone() {
    let mut bench = Bench::new("minimized");
    bench.desktop.reuse(0x55, "applicationframehost");
    bench.after(0, |desktop| {
        let id = desktop.front().unwrap();
        desktop.close(id, "calculatorapp");
        desktop.close(0x55, "applicationframehost");
        desktop.calculator_shows_up(0x55);
    });
    assert!(bench.run().1.unwrap_err().contains("open already"));
    assert_eq!(bench.keys_sent(), 0);
}

/// Under a limit that window is in no list before, so its id tells nothing.
/// But the host does not tell of it as opened.
#[test]
fn a_calculator_that_a_limit_kept_out_of_the_list_is_left_alone() {
    for opened_meanwhile in [false, true] {
        let mut bench = Bench::new("minimized-limit");
        bench.limit(&["calculatorapp"]);
        // There from the start, or opened and minimized during the first
        // lines, before the last look.
        let minimized = move |desktop: &FakeDesktop| {
            if opened_meanwhile {
                desktop.calculator_shows_up(0x55);
                desktop.close(0x55, "calculatorapp");
            }
            desktop.reuse(0x55, "applicationframehost");
        };
        bench.before_see.push((1, Box::new(minimized)));
        bench.after(0, |desktop| {
            let id = desktop.front().unwrap();
            desktop.close(id, "calculatorapp");
            desktop.close(0x55, "applicationframehost");
            desktop.reuse(0x55, "calculatorapp");
        });
        let (out, ended) = bench.run();
        assert!(ended.unwrap_err().contains("open already"), "{out}");
        assert!(!out.contains("0x55"), "not even read: {out}");
        assert_eq!(bench.keys_sent(), 0);
    }
}

/// One that comes back from another virtual desktop was in no list, and the
/// host tells of it as opened.
#[test]
fn a_calculator_that_does_not_read_0_gets_no_key() {
    for typed in ["7", "10", "0*5"] {
        let mut bench = Bench::new("not-0");
        bench.after(0, move |desktop| type_there(desktop, typed));
        let why = bench.run().1.unwrap_err();
        assert!(why.contains("not 0 as a new one does"), "{why}");
        assert_eq!(bench.keys_sent(), 0);
    }
}

#[test]
fn no_display_no_key() {
    let mut bench = Bench::new("no-display");
    let text = "condition not met after 10000 ms";
    bench.instead = Some((
        "wait",
        0,
        json!({
            "content": [{ "type": "text", "text": text }],
            "structuredContent": { "met": false },
            "isError": false,
        }),
    ));
    let (out, ended) = bench.run();
    assert!(ended.unwrap_err().contains("did not show"));
    assert!(out.contains(text));
    assert_eq!(bench.keys_sent(), 0);
}

#[test]
fn a_list_that_fails_ends_it() {
    // Before `open`, and before the sum.
    for (number, acts) in [(0, 0), (1, 0), (5, 1)] {
        let mut bench = Bench::new("list");
        bench.instead = Some((
            "see",
            number,
            json!({
                "content": [{ "type": "text", "text": "error internal: no answer" }],
                "structuredContent": { "windows": [] },
                "isError": true,
            }),
        ));
        let why = bench.run().1.unwrap_err();
        assert!(why.contains("could not be listed"), "{why}");
        assert!(why.contains("no answer"), "{why}");
        assert_eq!(bench.sent.len(), acts);
    }
}

#[test]
fn it_waits_for_its_window_to_come_to_the_front() {
    let mut bench = Bench::new("front-late");
    bench.after(0, focus_the_editor);
    let calculator = 0x1003;
    // Two before `open`, one that finds the window, one that sees the editor.
    bench.before_see.push((
        4,
        Box::new(move |desktop| {
            let window = WindowSel::Id(calculator);
            desktop.act(&[Step::Focus { window }], true);
        }),
    ));
    let (out, ended) = bench.run();
    assert_eq!(ended, Ok(()), "{out}");
}

#[test]
fn two_new_calculators_cannot_be_told_apart() {
    let mut bench = Bench::new("two");
    bench.after(0, open_calculator);
    assert!(bench.run().1.unwrap_err().contains("more than one"));
    assert_eq!(bench.keys_sent(), 0);
}

#[test]
fn a_window_that_never_comes_ends_it() {
    let mut bench = Bench::new("never");
    bench.after(0, |desktop| {
        let id = desktop.front().unwrap();
        desktop.close(id, "calculatorapp");
    });
    assert!(bench.run().1.unwrap_err().contains("no Calculator window"));
    assert_eq!(bench.keys_sent(), 0);
}

#[test]
fn another_result_is_printed_and_is_an_error() {
    let mut bench = Bench::new("result");
    bench.after(1, |desktop| type_there(desktop, "1440"));
    let (out, ended) = bench.run();
    assert!(out.contains("read from Calculator: \"Display is 1440\""));
    assert!(ended.unwrap_err().contains("expected 144"));
}

#[test]
fn a_result_after_the_wait_is_an_error() {
    let mut bench = Bench::new("late");
    bench.instead = Some((
        "wait",
        1,
        json!({
            "content": [{ "type": "text", "text": "condition not met after 5000 ms" }],
            "structuredContent": { "met": false },
            "isError": false,
        }),
    ));
    let (out, ended) = bench.run();
    assert!(out.contains("\"Display is 144\""));
    assert!(ended.unwrap_err().contains("only after the wait"));
}

/// The next run would refuse that Calculator as open already.
#[test]
fn an_early_end_says_that_calculator_can_still_be_open() {
    type Plan = fn(&mut Bench);
    let ends = |name: &str, plan: Plan| {
        let mut bench = Bench::new(name);
        plan(&mut bench);
        bench.run().1.unwrap_err()
    };
    let after: [(&str, Plan); 4] = [
        ("open-front", |b| b.after(0, focus_the_editor)),
        ("open-stop", |b| b.after(0, |d| d.stop("stop key"))),
        ("open-read", |b| b.after(0, |d| type_there(d, "7"))),
        ("open-result", |b| b.after(1, |d| type_there(d, "1440"))),
    ];
    for (name, plan) in after {
        let why = ends(name, plan);
        assert!(why.ends_with(&format!(". {LEFT_OPEN}")), "{why}");
        assert!(!why.contains(".."), "{why}");
    }
    // Not where the demo saw no Calculator of its own.
    let before: [(&str, Plan); 3] = [
        ("shut-stop", |b| b.desktop.stop("stop key")),
        ("shut-already", |b| open_calculator(&b.desktop)),
        ("shut-two", |b| b.after(0, open_calculator)),
    ];
    for (name, plan) in before {
        let why = ends(name, plan);
        assert!(!why.contains(LEFT_OPEN), "{why}");
    }
}

/// Outside the pretend desktop the commands are those of the real one.
#[test]
fn only_the_pretend_demo_names_the_pretend_desktop() {
    let mut bench = Bench::new("plain");
    let mut out = Vec::new();
    let mut demo = Demo {
        host: &mut bench,
        out: &mut out,
        times: Times::new(true),
        fake: false,
        before: Vec::new(),
        seen_open: Vec::new(),
        came_up: false,
    };
    demo.command("act", &["type", TYPED, "--into", "e5"]);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\n> deskhawk act type \"12*12=\" --into e5\n"
    );
}

#[test]
fn a_display_reads_one_number() {
    assert!(reads("Display is 0", "0") && reads("0", "0"));
    for other in ["Display is 10", "Display is 0.5", "0 0", "Display is", ""] {
        assert!(!reads(other, "0"), "{other}");
    }
}
