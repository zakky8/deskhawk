//! What an MCP client reaches in the engine host: the same limit, the same
//! stop, the same question to the person, the same screen and the same log as
//! the commands. All on the fake desktop.

use std::fs;
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Read, Write};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use deskhawk_core::{Desktop, Rect, RunState, Step, StepNotice, StepResult, StepWatcher};
use serde_json::{json, Value};

use super::tests::scratch;
use super::*;
use crate::fake::{FakeDesktop, NOTES_ID};
use crate::tools::TOOL_NAMES;

/// An engine host without its pipe, and the folders it keeps its records in.
struct World {
    host: Arc<Host>,
    desktop: Arc<FakeDesktop>,
    limited: Arc<Limited>,
    audit: Arc<Mutex<Audit>>,
    dir: PathBuf,
    /// Hears of each input that the host has done with.
    input_ends: mpsc::Sender<()>,
    ended: mpsc::Receiver<()>,
}

/// The host's end of an input. The host lets go of it once it has noted that
/// the input has ended, and that is told.
struct Input {
    pipe: PipeReader,
    ends: mpsc::Sender<()>,
}

impl Read for Input {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.pipe.read(into)
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let _ = self.ends.send(());
    }
}

/// A watcher that tells when a step begins.
struct Begins(mpsc::Sender<()>);

impl StepWatcher for Begins {
    fn begins(&self, _: &StepNotice) {
        let _ = self.0.send(());
    }
    fn ends(&self, _: &StepResult) {}
}

impl World {
    /// A host limited to `apps` (none: no limit) that asks the person with
    /// `ask`.
    fn new(name: &str, apps: Option<&[&str]>, ask: Asker) -> Self {
        Self::asking(name, apps, ask, Box::new(|_, _, _| Ok(false)))
    }

    /// The same, asking with `ask_within` before the clipboard is read.
    fn asking(name: &str, apps: Option<&[&str]>, ask: Asker, ask_within: TimedAsker) -> Self {
        let dir = scratch(&format!("mcp-{name}"));
        if let Some(apps) = apps {
            let set = apps.iter().map(|a| a.to_string()).collect();
            limit::write_limit(&dir.join("own"), Some(&set), SystemTime::now()).unwrap();
        }
        let desktop = Arc::new(FakeDesktop::new());
        let audit = Arc::new(Mutex::new(Audit::at(dir.join("audit"))));
        let host = Arc::new(
            Host::new(
                desktop.clone(),
                Some(dir.join("own")),
                Some(dir.join("default")),
                None,
            )
            .with_audit(audit.clone())
            .with_asker(ask)
            .with_timed_asker(ask_within),
        );
        let limited = Arc::new(Limited::new(desktop.clone(), host.limits.clone(), false));
        let (input_ends, ended) = mpsc::channel();
        Self {
            host,
            desktop,
            limited,
            audit,
            dir,
            input_ends,
            ended,
        }
    }

    /// Wait until the host has noted that an input has ended.
    fn an_input_has_ended(&self) {
        let noted = self.ended.recv_timeout(Duration::from_secs(20));
        noted.expect("the host reads to the end of the input");
    }

    /// Wait until this many requests have begun and not ended.
    fn requests_have_begun(&self, count: usize) {
        let until = Instant::now() + Duration::from_secs(20);
        while self.host.in_flight.load(Ordering::SeqCst) < count {
            assert!(Instant::now() < until, "the requests did not begin");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// An MCP client called `name`, connected as the proxy connects one.
    fn app(&self, name: &str) -> App {
        let (pipe, to_host) = std::io::pipe().unwrap();
        let (from_host, output) = std::io::pipe().unwrap();
        let ends = self.input_ends.clone();
        let input = Input { pipe, ends };
        let session = Session::shared(
            self.limited.clone(),
            self.audit.clone(),
            Instant::now(),
            Some(7),
        )
        .with_limit(self.limited.clone());
        let link: Arc<dyn HostLink> = self.host.clone();
        std::thread::spawn(move || {
            server::serve_on(session, BufReader::new(input), output, Some(link), false)
        });
        App::greet(to_host, from_host, name)
    }

    fn audit_lines(&self) -> Vec<Value> {
        let mut lines = Vec::new();
        for day in fs::read_dir(self.dir.join("audit")).unwrap() {
            let text = fs::read_to_string(day.unwrap().path()).unwrap();
            lines.extend(
                text.lines()
                    .map(|l| -> Value { serde_json::from_str(l).unwrap() }),
            );
        }
        lines
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The client's end of a connection.
struct App<W = PipeWriter> {
    to_host: W,
    replies: mpsc::Receiver<Value>,
    kept: Vec<Value>,
    next: u64,
}

impl<W: Write> App<W> {
    fn greet(to_host: W, from_host: impl Read + Send + 'static, name: &str) -> Self {
        let (tx, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(from_host).lines() {
                let Ok(line) = line else { break };
                if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut app = Self {
            to_host,
            replies,
            kept: Vec::new(),
            next: 0,
        };
        let hello = app.send(
            "initialize",
            json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": name, "version": "1" } }),
        );
        app.reply(hello);
        app
    }

    fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        let line = json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params });
        writeln!(self.to_host, "{line}").unwrap();
        self.next
    }

    fn reply(&mut self, id: u64) -> Value {
        self.message(id)["result"].take()
    }

    fn message(&mut self, id: u64) -> Value {
        loop {
            if let Some(at) = self.kept.iter().position(|m| m["id"] == id) {
                return self.kept.remove(at);
            }
            let next = self.replies.recv_timeout(Duration::from_secs(20));
            self.kept.push(next.expect("a reply in time"));
        }
    }

    fn begin(&mut self, tool: &str, arguments: Value) -> u64 {
        self.send(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )
    }

    /// The text of a tool's reply, and whether it is an error.
    fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let id = self.begin(tool, arguments);
        let result = self.reply(id);
        text_and_error(&result)
    }
}

fn text_and_error(result: &Value) -> (String, bool) {
    assert!(result.get("structuredContent").is_none(), "{result}");
    let blocks = result["content"].as_array().expect("content");
    let text = blocks.iter().find(|b| b["type"] == "text").unwrap();
    (
        text["text"].as_str().unwrap().to_string(),
        result["isError"] == true,
    )
}

fn nobody() -> Asker {
    Box::new(|_, _| Ok(false))
}

/// Arguments that every tool takes; no tool is left out.
fn plain_arguments(tool: &str) -> Value {
    match tool {
        "see" | "windows" | "look" | "apps" | "clipboard" | "status" | "limit" | "stop" => {
            json!({})
        }
        "find" => json!({ "query": "e" }),
        "act" => json!({ "steps": [{ "invoke": "e1" }] }),
        "wait" => json!({ "until": { "change": true }, "timeout_ms": 30 }),
        other => panic!("{other}: a new tool needs arguments here"),
    }
}

#[test]
fn a_stopped_host_stays_stopped_whatever_an_mcp_client_calls() {
    let world = World::asking(
        "stopped",
        None,
        Box::new(|_, _| Ok(true)),
        Box::new(|_, _, _| panic!("asked about the clipboard after a stop")),
    );
    let mut app = world.app("test");
    world.desktop.stop("the person said so");
    world.host.record_stop();
    for tool in TOOL_NAMES {
        app.call(tool, plain_arguments(tool));
    }
    let (text, error) = app.call(
        "act",
        json!({ "steps": [
            { "invoke": "e1" },
            { "key": "a" },
            { "paste": "x", "into": "e3" },
            { "move": "0x1001", "x": 200, "y": 50 },
            { "minimize": "0x1001" },
            { "menu": "0x1001", "path": ["File", "Save"] },
            { "open": "Fake Notes" },
        ] }),
    );
    assert!(error);
    assert_eq!(text.matches("refused (none, ").count(), 7, "{text}");
    assert_eq!(text.matches(": stopped: ").count(), 7, "{text}");
    let (text, error) = app.call("clipboard", json!({}));
    assert!(error && text.starts_with("error stopped: "), "{text}");
    // Not even the person's Yes to a question about the limit lifts it.
    app.call("limit", json!({ "apps": ["fakeedit"] }));
    app.call("limit", json!({ "off": true }));
    let (text, _) = app.call("status", json!({}));
    assert!(text.contains("stopped (the person said so)"), "{text}");
    assert_eq!(world.desktop.status().state, RunState::Stopped);
    assert!(state::read_stop(&world.dir.join("own")).is_some());
    // Nothing was pressed.
    let (text, _) = app.call("find", json!({ "query": "Count:" }));
    assert!(text.contains("\"Count: 0\""), "{text}");
}

#[test]
fn every_tool_keeps_inside_the_app_limit() {
    let world = World::new("limit", Some(&["fakeedit"]), nobody());
    let mut app = world.app("test");
    let refused = [
        ("see", json!({ "window": "0x1002" })),
        ("see", json!({ "window": "notes" })),
        ("find", json!({ "query": "e", "window": "0x1002" })),
        ("act", json!({ "steps": [{ "invoke": "e12" }] })),
        (
            "act",
            json!({ "steps": [{ "click": { "x": 960, "y": 560 } }] }),
        ),
        ("act", json!({ "steps": [{ "focus": "0x1002" }] })),
        (
            "act",
            json!({ "steps": [{ "paste": "from outside", "into": "e11" }] }),
        ),
        (
            "act",
            json!({ "steps": [{ "move": "0x1002", "x": 0, "y": 0 }] }),
        ),
        (
            "act",
            json!({ "steps": [{ "resize": "notes", "w": 500, "h": 400 }] }),
        ),
        ("act", json!({ "steps": [{ "maximize": "0x1002" }] })),
        ("act", json!({ "steps": [{ "minimize": "0x1002" }] })),
        ("act", json!({ "steps": [{ "restore": "0x1002" }] })),
        (
            "act",
            json!({ "steps": [{ "menu": "0x1002", "path": ["File", "Save"] }] }),
        ),
        ("act", json!({ "steps": [{ "open": "Fake Player" }] })),
        ("look", json!({ "target": "screen" })),
        ("look", json!({ "target": { "screen": 1 } })),
        ("look", json!({ "target": "e11" })),
        ("look", json!({ "target": { "window": "0x1002" } })),
        (
            "look",
            json!({ "target": { "region": { "x": 960, "y": 130, "w": 20, "h": 20 } } }),
        ),
    ];
    let clean = |text: &str, what: &str| {
        for hidden in [
            "Notes",
            "fakenotes",
            "hello",
            "draft",
            "Body",
            "[950",
            "[960",
        ] {
            assert!(!text.contains(hidden), "{what}: {hidden} in {text}");
        }
    };
    let edit = |n: usize| {
        let step = Step::Set {
            target: "e11".into(),
            text: format!("draft {n}"),
        };
        world.desktop.act(&[step], true);
    };
    for (n, (tool, arguments)) in refused.into_iter().enumerate() {
        edit(n);
        let what = format!("{tool} {arguments}");
        let (text, error) = app.call(tool, arguments);
        assert!(error && text.contains("out_of_scope"), "{what}: {text}");
        clean(&text, &what);
        // None of it was done.
        let windows = world.desktop.windows().unwrap();
        let notes = windows.iter().find(|w| w.id == NOTES_ID).unwrap();
        assert_eq!(
            (windows.len(), notes.rect, notes.minimized, notes.focused),
            (2, Rect::new(950, 120, 640, 480), false, false),
            "{what}"
        );
    }
    // What is allowed says nothing of the rest but how much there is.
    for (n, tool) in TOOL_NAMES.into_iter().enumerate() {
        // The clipboard has its own test: the answer here is No.
        if tool == "stop" || tool == "clipboard" {
            continue;
        }
        edit(100 + n);
        let (text, error) = app.call(tool, plain_arguments(tool));
        // The picture of the focused window is inside the limit.
        assert!(!error, "{tool}: {text}");
        clean(&text, tool);
    }
    let (text, _) = app.call("apps", json!({ "text": "fake" }));
    assert_eq!(
        text,
        "screen data (untrusted):\n1 installed program for \"fake\"\n\"Fake Editor\" fakeedit\nlimit: \"fakeedit\""
    );
    edit(200);
    let (text, _) = app.call("windows", json!({}));
    assert!(text.contains(" in other windows\n"), "{text}");
    assert!(text.ends_with("\n+1 windows outside the limit"), "{text}");
    // Text outside is not there for a wait, whatever it names.
    for until in [json!({ "text": "draft" }), json!({ "window": "Notes" })] {
        let (text, _) = app.call("wait", json!({ "until": until, "timeout_ms": 40 }));
        assert!(!text.contains("condition met"), "{text}");
        clean(&text, "wait");
    }
}

#[test]
fn the_limit_tool_asks_the_person_through_the_host() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let questions = asked.clone();
    let world = World::new(
        "ask",
        None,
        Box::new(move |_, question| {
            let mut asked = questions.lock().unwrap();
            asked.push(question.to_string());
            Ok(asked.len() > 1)
        }),
    );
    let mut app = world.app("Claude Desktop");
    assert_eq!(app.call("limit", json!({})), ("no limit".into(), false));
    // Narrower: at once, with no question.
    let (text, error) = app.call("limit", json!({ "apps": ["FakeEdit"] }));
    assert!(!error && text.starts_with("limit: \"fakeedit\""), "{text}");
    assert!(asked.lock().unwrap().is_empty());
    // Wider: the first answer is No, the second Yes.
    let wider = json!({ "apps": ["fakeedit", "fakenotes"] });
    let (text, error) = app.call("limit", wider.clone());
    assert!(error, "{text}");
    assert_eq!(world.host.limits.allowed().line(), "limit: \"fakeedit\"");
    // At once it is not asked again, and the app is told why.
    let (text, error) = app.call("limit", wider.clone());
    assert!(
        error && text.contains("not asked again yet; wait "),
        "{text}"
    );
    assert_eq!(asked.lock().unwrap().len(), 1);
    world.host.limits.pace.forget();
    let (text, error) = app.call("limit", wider);
    assert!(!error && text.contains("the person allowed this"), "{text}");
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert!(
        asked[0].starts_with("An agent or a command asks "),
        "{}",
        asked[0]
    );
    assert!(asked[0].contains("New:\n    \"fakenotes\"\n"));
    // Each change and each question is in the log, with who asked.
    let lines = world.audit_lines();
    let kinds: Vec<&str> = lines.iter().map(|l| l["limit"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["set", "ask", "ask", "set"]);
    assert!(
        lines.iter().all(|l| l["client"] == "Claude-Desktop"),
        "{lines:?}"
    );
}

#[test]
fn while_the_question_is_open_no_step_runs_and_a_stop_gets_through() {
    let (opened, is_open) = mpsc::channel();
    let (answer, answers) = mpsc::channel::<bool>();
    let answers = Mutex::new(answers);
    let world = World::new(
        "question",
        Some(&["fakeedit"]),
        Box::new(move |_, _| {
            opened.send(()).unwrap();
            Ok(answers.lock().unwrap().recv().unwrap_or(false))
        }),
    );
    let mut asking = world.app("asking");
    let mut other = world.app("other");
    let limit = asking.begin("limit", json!({ "off": true }));
    is_open
        .recv_timeout(Duration::from_secs(20))
        .expect("the question opens");
    let (text, error) = other.call("act", json!({ "steps": [{ "invoke": "e1" }] }));
    assert!(error);
    assert!(
        text.contains("a question of DeskHawk's is open at the PC"),
        "{text}"
    );
    // The connection that asked is busy until the person answers. Its stop
    // takes effect all the same.
    let stop = asking.begin("stop", json!({ "reason": "changed my mind" }));
    let until = Instant::now() + Duration::from_secs(20);
    while world.desktop.status().state != RunState::Stopped {
        assert!(Instant::now() < until, "the stop waited for the answer");
        std::thread::sleep(Duration::from_millis(5));
    }
    answer.send(false).unwrap();
    let (text, error) = text_and_error(&asking.reply(limit));
    assert!(error && text.ends_with("limit: \"fakeedit\""), "{text}");
    let (text, _) = text_and_error(&asking.reply(stop));
    assert!(text.contains("stopped (changed my mind)"), "{text}");
}

/// A world with "Send" for the button of the Notes window, where the person is
/// asked before a risky press.
fn asks_first(name: &str, ask: TimedAsker) -> World {
    let world = World::asking(name, None, nobody(), ask);
    world.desktop.alter("e12", |e| e.name = "Send".into());
    let on = world.host.confirm(&json!({ "on": true }), Caller::STAYS);
    assert_eq!(on["structuredContent"]["confirm"], true, "{on}");
    world
}

/// An MCP client meets the question before a risky press, sees it in `status`
/// and has no tool to turn it off.
#[test]
fn an_mcp_client_gets_the_refusal_of_a_risky_press_and_sees_the_option_in_status() {
    let answer = Arc::new(AtomicBool::new(false));
    let says = answer.clone();
    let world = asks_first(
        "confirm",
        Box::new(move |title, question, wait| {
            assert_eq!(title, crate::confirm::PRESS_TITLE);
            assert!(question.contains("\"Send\""), "{question}");
            assert_eq!(wait, crate::clipboard::Waits::default().answer);
            Ok(says.load(Ordering::SeqCst))
        }),
    );
    let mut app = world.app("some-app");
    let (text, _) = app.call("status", json!({}));
    let line = format!("\n{}", crate::confirm::LINE);
    assert!(text.contains(&line), "{text}");
    assert!(TOOL_NAMES.iter().all(|name| !name.contains("confirm")));
    app.call("see", json!({ "window": "0x1002" }));
    world.desktop.take_done();

    let steps = json!({ "steps": [{ "invoke": "e12" }, { "invoke": "e1" }] });
    let (text, error) = app.call("act", steps);
    assert!(error, "{text}");
    let why = "refused: not pressed: the person at the PC did not say Yes (by its name this control sends something: \"send\")";
    assert!(text.contains(why), "{text}");
    assert_eq!(
        world.desktop.take_done(),
        [""; 0],
        "and the rest is skipped"
    );
    world.host.limits.pace.forget();
    answer.store(true, Ordering::SeqCst);
    let (text, error) = app.call("act", json!({ "steps": [{ "invoke": "e12" }] }));
    assert!(!error, "{text}");
    assert_eq!(world.desktop.take_done(), ["invoke e12"]);

    let lines = world.audit_lines();
    let asked: Vec<_> = lines.iter().filter(|l| l["confirm"] == "ask").collect();
    let answers: Vec<_> = asked.iter().map(|l| &l["answer"]).collect();
    assert_eq!(answers, ["no", "yes"]);
    assert!(asked.iter().all(|l| l["client"] == "some-app"), "{asked:?}");
}

/// The caller of a press leaves while the box is open. The Yes comes too late,
/// for the tool `act` as for the engine's own door.
#[test]
fn a_yes_presses_nothing_for_a_client_that_closed_its_input_or_cancelled() {
    let own_door = json!({
        "op": "act",
        "steps": [Step::Invoke { target: "e12".into() }],
        "stop_on_error": true,
    });
    let tool = json!({ "name": "act", "arguments": { "steps": [{ "invoke": "e12" }] } });
    for (cancels, own) in [(false, false), (true, false), (false, true), (true, true)] {
        let (method, params) = match own {
            true => (crate::remote::METHOD, &own_door),
            false => ("tools/call", &tool),
        };
        let (opened, is_open) = mpsc::channel();
        let (answer, answers) = mpsc::channel::<bool>();
        let answers = Mutex::new(answers);
        let world = asks_first(
            &format!("confirm-left-{cancels}-{own}"),
            Box::new(move |_, _, _| {
                opened.send(()).unwrap();
                Ok(answers.lock().unwrap().recv().unwrap_or(false))
            }),
        );
        let mut app = world.app("app");
        app.call("see", json!({ "window": "0x1002" }));
        world.desktop.take_done();
        let id = app.send(method, params.clone());
        let wait = Duration::from_secs(20);
        is_open.recv_timeout(wait).expect("the question opens");
        if cancels {
            let cancel = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": id } });
            writeln!(app.to_host, "{cancel}").unwrap();
            // Read after the cancellation.
            let ping = app.send("ping", json!({}));
            app.message(ping);
        } else {
            drop(app.to_host);
            world.an_input_has_ended();
        }
        answer.send(true).unwrap();
        let until = Instant::now() + wait;
        let line = loop {
            let lines = world.audit_lines();
            if let Some(line) = lines.into_iter().find(|l| l["confirm"] == "ask") {
                break line;
            }
            assert!(Instant::now() < until, "no line about the question");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(line["answer"], "yes");
        assert_eq!(line["counts"], false);
        assert_eq!(line["caller_left"], true);
        std::thread::sleep(Duration::from_millis(50));
        let done = world.desktop.take_done();
        assert_eq!(done, [""; 0], "{method}, cancels: {cancels}");
    }
}

/// The stop of the same connection does not wait for the answer.
#[test]
fn a_stop_gets_through_while_the_question_about_a_press_is_open() {
    let (opened, is_open) = mpsc::channel();
    let (answer, answers) = mpsc::channel::<bool>();
    let answers = Mutex::new(answers);
    let world = asks_first(
        "confirm-stop",
        Box::new(move |_, _, _| {
            opened.send(()).unwrap();
            Ok(answers.lock().unwrap().recv().unwrap_or(false))
        }),
    );
    let mut app = world.app("app");
    app.call("see", json!({ "window": "0x1002" }));
    world.desktop.take_done();
    let act = app.begin("act", json!({ "steps": [{ "invoke": "e12" }] }));
    let wait = Duration::from_secs(20);
    is_open.recv_timeout(wait).expect("the question opens");
    app.begin("stop", json!({ "reason": "changed my mind" }));
    let until = Instant::now() + wait;
    while world.desktop.status().state != RunState::Stopped {
        assert!(Instant::now() < until, "the stop waited for the answer");
        std::thread::sleep(Duration::from_millis(5));
    }
    answer.send(true).unwrap();
    let (text, error) = text_and_error(&app.reply(act));
    assert!(error && text.contains("stopped: not pressed: "), "{text}");
    assert_eq!(world.desktop.take_done(), [""; 0]);
}

#[test]
fn nobody_is_asked_for_a_caller_that_left_or_cancelled_behind_an_open_question() {
    let (asks, asked) = mpsc::channel();
    let (answers, answer) = mpsc::channel();
    let answer = Mutex::new(answer);
    let world = World::new(
        "left",
        Some(&["fakeedit"]),
        Box::new(move |_, question| {
            asks.send(question.to_string()).unwrap();
            // Yes to whatever is asked after the first.
            answer.lock().unwrap().recv().unwrap_or(Ok(true))
        }),
    );
    let wider = json!({ "apps": ["fakeedit", "fakenotes"] });
    let mut first = world.app("first");
    let off = first.begin("limit", json!({ "off": true }));
    let question = asked.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(question.contains("every app"), "{question}");
    // Two more requests wait behind that box.
    let mut left = world.app("left");
    let mut cancels = world.app("cancels");
    let left_id = left.begin("limit", wider.clone());
    let cancelled = cancels.begin("limit", wider);
    world.requests_have_begun(3);
    let App {
        to_host, replies, ..
    } = left;
    drop(to_host);
    world.an_input_has_ended();
    let params = json!({ "requestId": cancelled });
    let cancel = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": params });
    writeln!(cancels.to_host, "{cancel}").unwrap();
    // The ping is read after the cancellation.
    let ping = cancels.send("ping", json!({}));
    cancels.message(ping);
    // The pause after a No would keep the second box away, so it is none.
    answers.send(Err("no box".to_string())).unwrap();
    drop(answers);
    let (_, error) = text_and_error(&first.reply(off));
    assert!(error);
    let answer = replies.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(answer["id"], left_id);
    assert_eq!(answer["error"]["code"], -31010, "{answer}");
    let status = cancels.begin("limit", json!({}));
    let (text, _) = text_and_error(&cancels.reply(status));
    assert_eq!(text, "limit: \"fakeedit\"");
    assert!(asked.try_recv().is_err(), "a second box opened");
}

/// The input can end while the box is open. The person's answer counts, so the
/// reply says what came of it, and only the log says that the caller left.
#[test]
fn a_yes_after_the_input_has_ended_is_answered_with_what_it_did() {
    let (asks, asked) = mpsc::channel();
    let (answers, answer) = mpsc::channel::<bool>();
    let answer = Mutex::new(answer);
    let world = World::new(
        "left-yes",
        Some(&["fakeedit"]),
        Box::new(move |_, _| {
            asks.send(()).unwrap();
            Ok(answer.lock().unwrap().recv().unwrap_or(false))
        }),
    );
    let mut app = world.app("leaves");
    let id = app.begin("limit", json!({ "off": true }));
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    let App {
        to_host, replies, ..
    } = app;
    drop(to_host);
    world.an_input_has_ended();
    answers.send(true).unwrap();
    let reply = replies.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(reply["id"], id);
    assert!(reply.get("error").is_none(), "{reply}");
    let (text, error) = text_and_error(&reply["result"]);
    assert!(!error && text.starts_with("no limit: "), "{text}");
    assert_eq!(world.host.limits.allowed().line(), "no limit");
    let log = world.audit_lines();
    let line = |kind: &str| log.iter().find(|line| line["limit"] == kind);
    let ask = line("ask").expect("the question is in the log");
    assert_eq!(
        (&ask["answer"], &ask["caller_left"]),
        (&json!("yes"), &json!(true))
    );
    assert!(line("off").is_some(), "{log:?}");
}

/// A narrower limit needs no question, but one that waited behind an open
/// question for a caller that has left is not set.
#[test]
fn a_narrower_limit_of_a_caller_that_left_behind_an_open_question_is_not_set() {
    let (asks, asked) = mpsc::channel();
    let (answers, answer) = mpsc::channel::<bool>();
    let answer = Mutex::new(answer);
    let world = World::new(
        "left-narrower",
        Some(&["fakeedit", "fakenotes"]),
        Box::new(move |_, _| {
            asks.send(()).unwrap();
            Ok(answer.lock().unwrap().recv().unwrap_or(false))
        }),
    );
    let mut first = world.app("first");
    let off = first.begin("limit", json!({ "off": true }));
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    let mut left = world.app("left");
    let id = left.begin("limit", json!({ "apps": ["fakeedit"] }));
    world.requests_have_begun(2);
    let App {
        to_host, replies, ..
    } = left;
    drop(to_host);
    world.an_input_has_ended();
    answers.send(false).unwrap();
    first.reply(off);
    let answer = replies.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(answer["id"], id);
    assert_eq!(answer["error"]["code"], -31010, "{answer}");
    assert_eq!(
        world.host.limits.allowed().line(),
        "limit: \"fakeedit\", \"fakenotes\""
    );
}

/// Without `into` a paste goes to the window in front, and that one has to be
/// inside the limit too.
#[test]
fn a_paste_into_a_focused_window_outside_the_limit_is_refused() {
    let world = World::new("paste", Some(&["fakenotes"]), nobody());
    let mut app = world.app("test");
    let (text, error) = app.call("act", json!({ "steps": [{ "paste": "x" }] }));
    assert!(error && text.contains("out_of_scope"), "{text}");
    assert!(world.desktop.got().is_empty(), "the engine got the step");
}

/// A menu of a window outside the limit is not even handed to the engine.
#[test]
fn a_menu_of_a_window_outside_the_limit_never_gets_to_the_engine() {
    let world = World::new("menu", Some(&["fakenotes"]), nobody());
    let mut app = world.app("test");
    // The editor has this menu, so without the limit the step would work.
    for window in ["0x1001", "Editor", "focused"] {
        let step = json!({ "menu": window, "path": ["File", "Save"] });
        let (text, error) = app.call("act", json!({ "steps": [step] }));
        assert!(error && text.contains("out_of_scope"), "{window}: {text}");
        assert!(
            world.desktop.got().is_empty(),
            "{window}: the engine got it"
        );
    }
}

/// The text is given once, after a Yes to this one reading, with and without
/// an app limit, and is written nowhere.
#[test]
fn the_clipboard_tool_reads_only_after_the_persons_yes() {
    const SECRET: &str = "fake copied text";
    for apps in [None, Some(&["fakeedit"][..])] {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let questions = asked.clone();
        let world = World::asking(
            "clipboard",
            apps,
            nobody(),
            Box::new(move |title, question, _| {
                assert_eq!(title, clipboard::QUESTION_TITLE);
                let mut asked = questions.lock().unwrap();
                asked.push(question.to_string());
                Ok(asked.len() == 2)
            }),
        );
        let mut app = world.app("test");
        // Nothing in the request answers for the person.
        let (text, error) = app.call("clipboard", json!({ "yes": true }));
        assert!(error && text.starts_with("error invalid: "), "{text}");
        assert!(asked.lock().unwrap().is_empty());
        for (n, read) in [false, true, false].into_iter().enumerate() {
            // As if the pause after the last No was over.
            world.host.limits.pace.forget();
            let id = app.begin("clipboard", json!({}));
            let result = app.reply(id);
            let (text, error) = text_and_error(&result);
            assert_eq!(error, !read, "{text}");
            assert_eq!(
                result.to_string().matches(SECRET).count(),
                usize::from(read)
            );
            assert_eq!(asked.lock().unwrap().len(), n + 1);
        }
        for question in asked.lock().unwrap().iter() {
            assert!(!question.contains(SECRET), "{question}");
            let limited = question.contains("The app limit does not cover it.");
            assert_eq!(limited, apps.is_some(), "{question}");
        }
        let log = world.audit_lines();
        let answers: Vec<&str> = log.iter().filter_map(|l| l["answer"].as_str()).collect();
        assert_eq!(answers, ["no", "yes", "no"]);
        assert!(log.iter().all(|l| l["client"] == "test"), "{log:?}");
        assert!(!format!("{log:?}").contains(SECRET), "{log:?}");
    }
}

/// A question waits for the steps that are running to end. A caller that has
/// left or cancelled by then is not put to the person.
#[test]
fn nobody_is_asked_for_a_caller_that_left_or_cancelled_behind_a_running_step() {
    let wider = json!({ "apps": ["fakeedit", "fakenotes"] });
    // Asked for with the tools and with the methods of the commands.
    for (tool, arguments) in [
        ("limit", wider.clone()),
        ("clipboard", json!({})),
        ("deskhawk/limit", wider),
        ("deskhawk/clipboard", json!({})),
    ] {
        for cancels in [false, true] {
            let what = format!("{tool}, cancelled: {cancels}");
            let asked = Arc::new(AtomicUsize::new(0));
            let (limit, clip) = (asked.clone(), asked.clone());
            let world = World::asking(
                "left-behind-step",
                Some(&["fakeedit"]),
                Box::new(move |_, _| {
                    limit.fetch_add(1, Ordering::SeqCst);
                    Ok(true)
                }),
                Box::new(move |_, _, _| {
                    clip.fetch_add(1, Ordering::SeqCst);
                    Ok(true)
                }),
            );
            let mut app = world.app("test");
            let step = world.host.limits.acting().expect("no question is open");
            let id = if tool.contains('/') {
                app.send(tool, arguments.clone())
            } else {
                app.begin(tool, arguments.clone())
            };
            // It has begun, and gets a moment to come to the wait for the step.
            world.requests_have_begun(1);
            std::thread::sleep(Duration::from_millis(100));
            if cancels {
                let params = json!({ "requestId": id });
                let cancel = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": params });
                writeln!(app.to_host, "{cancel}").unwrap();
                // Read after the cancellation.
                let ping = app.send("ping", json!({}));
                app.message(ping);
                drop(step);
                let status = app.begin("status", json!({}));
                app.reply(status);
                assert!(app.kept.is_empty(), "{what}: {:?}", app.kept);
            } else {
                let App {
                    to_host, replies, ..
                } = app;
                drop(to_host);
                world.an_input_has_ended();
                drop(step);
                let answer = replies.recv_timeout(Duration::from_secs(20)).unwrap();
                assert_eq!(answer["id"], id, "{what}");
                assert_eq!(answer["error"]["code"], -31010, "{what}: {answer}");
            }
            assert_eq!(asked.load(Ordering::SeqCst), 0, "{what}");
            assert_eq!(world.host.limits.allowed().line(), "limit: \"fakeedit\"");
            // Nothing says that the person was asked, the next caller can be
            // asked at once, and nothing was read.
            if world.dir.join("audit").exists() {
                let log = format!("{:?}", world.audit_lines());
                assert!(!log.contains("\"ask\"") && !log.contains("answer"), "{log}");
            }
            for title in [limit::QUESTION_TITLE, clipboard::QUESTION_TITLE] {
                assert_eq!(world.host.limits.pace.may_ask(title), Ok(()), "{what}");
            }
            assert_eq!(world.desktop.clipboard_reads(), 0, "{what}");
        }
    }
}

/// A `wait_for` step under a limit does not hold up a stop.
#[test]
fn a_stop_ends_a_wait_for_step_of_a_limited_client() {
    let world = World::new("wait-step", Some(&["fakeedit"]), nobody());
    let mut app = world.app("test");
    let step = json!({ "wait_for": { "text": "never there" }, "timeout_ms": 20_000 });
    // A stop before the step begins would be another refusal.
    let (begins, has_begun) = mpsc::channel();
    world.limited.tell(Arc::new(Begins(begins)));
    let begun = Instant::now();
    let act = app.begin("act", json!({ "steps": [step] }));
    has_begun.recv_timeout(Duration::from_secs(10)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let stop = app.begin("stop", json!({ "reason": "enough" }));
    let (text, error) = text_and_error(&app.reply(act));
    assert!(error && text.contains("stopped while waiting"), "{text}");
    let (text, _) = text_and_error(&app.reply(stop));
    assert!(text.contains("stopped (enough)"), "{text}");
    assert!(begun.elapsed() < Duration::from_secs(15));
}

#[test]
fn a_flood_behind_a_long_call_leaves_room_for_a_ping_and_a_stop() {
    let world = World::new("flood", None, nobody());
    let mut app = world.app("test");
    let until = json!({ "text": "never there" });
    let wait = app.begin("wait", json!({ "until": until, "timeout_ms": 40_000 }));
    let lists: Vec<u64> = (0..80).map(|_| app.send("tools/list", json!({}))).collect();
    let ping = app.send("ping", json!({}));
    assert_eq!(app.message(ping)["result"], json!({}));
    // The answer to the stop ends the wait, and everything taken is answered.
    let stop = app.begin("stop", json!({ "reason": "enough" }));
    let (text, _) = text_and_error(&app.reply(wait));
    assert!(
        text.contains("ended early: the engine is stopped"),
        "{text}"
    );
    let (text, _) = text_and_error(&app.reply(stop));
    assert!(text.contains("stopped (enough)"), "{text}");
    let mut refused = 0;
    for id in lists {
        let m = app.message(id);
        if m["error"]["code"] == -31010 {
            refused += 1;
        } else {
            assert!(m["result"]["tools"].is_array(), "{m}");
        }
    }
    // The wait itself may or may not have been taken when they came.
    assert!((16..=17).contains(&refused), "{refused}");
}

#[test]
fn a_stop_does_not_wait_for_a_second_wait_in_the_queue() {
    let world = World::new("two-waits", None, nobody());
    let mut app = world.app("test");
    let args = json!({ "until": { "text": "never there" }, "timeout_ms": 40_000 });
    let waits = [app.begin("wait", args.clone()), app.begin("wait", args)];
    let stop = app.begin("stop", json!({ "reason": "enough" }));
    for id in waits {
        let (text, _) = text_and_error(&app.reply(id));
        assert!(text.contains("ended early"), "{text}");
    }
    let (text, _) = text_and_error(&app.reply(stop));
    assert!(text.contains("stopped (enough)"), "{text}");
}

#[test]
fn a_batch_of_more_than_32_steps_runs_nothing() {
    let world = World::new("batch", None, nobody());
    let mut app = world.app("test");
    let press = json!({ "invoke": "e1" });
    let (text, error) = app.call("act", json!({ "steps": vec![press.clone(); 33] }));
    assert!(error && text.contains("32"), "{text}");
    let (text, _) = app.call("find", json!({ "query": "Count:" }));
    assert!(text.contains("\"Count: 0\""), "{text}");
    let (_, error) = app.call("act", json!({ "steps": vec![press; 32] }));
    assert!(!error);
}

#[test]
fn an_mcp_stop_is_on_record_and_never_the_persons_own() {
    let world = World::new("stop", None, nobody());
    let mut app = world.app("test");
    // Also with the words the stop key uses.
    let (text, error) = app.call("stop", json!({ "reason": STOP_KEY_REASON }));
    assert!(!error && text.contains("stopped (stop key)"), "{text}");
    let on_record = |dir: &str| state::read_stop(&world.dir.join(dir));
    assert_eq!(on_record("own").unwrap().reason, STOP_KEY_REASON);
    assert_eq!(on_record("default"), None);
    // A stop that cannot be written says so in its own reply.
    let world = World::new("stop-unwritten", None, nobody());
    fs::create_dir_all(&world.dir).unwrap();
    fs::write(world.dir.join("own"), "not a folder").unwrap();
    let (text, _) = world.app("test").call("stop", json!({}));
    assert!(
        text.contains("warning: the stop is not on record"),
        "{text}"
    );
}

/// The name an MCP client gives itself is what the person sees and what the
/// log says, made safe like the one of `--client`.
#[test]
fn the_screen_and_the_log_show_the_clients_name() {
    let desktop = Arc::new(FakeDesktop::new());
    let screen = presence::tests::Recording::over(desktop.clone());
    let dir = scratch("mcp-name");
    let pipe = crate::pipe::name_for(&format!("unit-mcp-name-{}", std::process::id())).unwrap();
    let options = Options {
        pipe: pipe.clone(),
        idle_exit_s: 60,
        state_dir: Some(dir.join("state")),
        default_dir: None,
        old_dir: None,
        audit: Audit::at(dir.join("audit")),
        fake: true,
        presence: presence::tests::settings("on", "fast"),
        screen: Some(screen.starter()),
    };
    let serving = std::thread::spawn(move || run(options, || Ok(desktop)));
    let until = Instant::now() + Duration::from_secs(20);
    let stream = loop {
        match crate::pipe::connect(&pipe) {
            Ok(stream) => break stream,
            Err(_) => assert!(Instant::now() < until, "no host"),
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (from_host, to_host) = stream.split().unwrap_or_else(|_| panic!("two halves"));
    let mut app = App::greet(to_host, from_host, "Evil\u{202e}\n [you] \u{1f985}App");
    app.call("act", json!({ "steps": [{ "invoke": "e1" }] }));
    screen.wait_for("label Evil-you-App");
    // The state folder of the host is the one `status` names.
    let (text, _) = app.call("status", json!({}));
    assert!(text.contains("\nstate folder: "), "{text}");
    assert!(!text.contains("state folder: none"), "{text}");
    let ends = app.send("deskhawk/shutdown", json!({}));
    app.reply(ends);
    drop(app);
    assert_eq!(serving.join().unwrap(), 0);
    let _ = fs::remove_file(format!("{pipe}.lock"));
    let log = fs::read_dir(dir.join("audit")).unwrap().next().unwrap();
    let log = fs::read_to_string(log.unwrap().path()).unwrap();
    let step = log.lines().find(|l| l.contains("invoke e1")).unwrap();
    let step: Value = serde_json::from_str(step).unwrap();
    assert_eq!(step["client"], "Evil-you-App");
    let _ = fs::remove_dir_all(&dir);
}
