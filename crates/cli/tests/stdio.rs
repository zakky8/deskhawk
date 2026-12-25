//! Drives the built `deskhawk` binary the way an MCP client does: over its
//! stdin and stdout, with the fake desktop.
//!
//! The MCP door is the cargo feature `mcp`, which is on by default. This
//! file is built only with it (`required-features` in `Cargo.toml`).
//!
//! Every test passes `--fake`, so no test here touches the real desktop, and
//! every test points `DESKHAWK_AUDIT_DIR` at a folder under `target/` (or
//! turns the log off), so nothing is written anywhere else. `--fake mcp`
//! serves the fake desktop in-process: no engine host is started or reached.
//!
//! Most tests ask for `structuredContent` (`DESKHAWK_MCP_STRUCTURED=1`) to
//! check the data behind the text; one test checks the default, text only.
//! The command line and the engine host are tested in `pipe.rs`.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};

const EXE: &str = env!("CARGO_BIN_EXE_deskhawk");
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);

const EDITOR: &str = "\
window 0x1001 \"Fake Editor\" fakeedit [100,100 800x600] focused gen 1
  e1 button \"Add\" [120,150 80x30] invoke
  e3 edit \"Name:\" = \"\" [120,200 300x28] focused set
  e4 checkbox \"Enable extra\" [120,250 160x24] unchecked toggle
  e5 button \"Extra\" [120,290 80x30] disabled invoke
  e6 edit \"Secret:\" [120,340 300x28] password set
    e8 listitem \"Alpha\" [122,392 296x20] select
    e9 listitem \"Beta\" [122,412 296x20] select";

const TOOLS: [&str; 11] = [
    "see",
    "windows",
    "find",
    "act",
    "wait",
    "look",
    "apps",
    "clipboard",
    "status",
    "limit",
    "stop",
];

/// A fresh folder under `target/tmp` for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("deskhawk-stdio-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder under target/tmp");
    assert!(
        dir.components().any(|c| c.as_os_str() == "target"),
        "{dir:?} is not under target/"
    );
    dir
}

/// Times differ from run to run: `+0.03s` becomes `+T` and `34 ms)` becomes
/// `N ms)`.
fn untimed(text: &str) -> String {
    text.lines()
        .map(|line| {
            let mut words: Vec<String> = line.split(' ').map(String::from).collect();
            for i in 0..words.len() {
                let w = &words[i];
                let is_delta = w.starts_with('+')
                    && w.ends_with('s')
                    && w[1..w.len() - 1].parse::<f64>().is_ok();
                let is_ms = w.parse::<u64>().is_ok()
                    && words.get(i + 1).is_some_and(|n| n == "ms)" || n == "ms):");
                if is_delta {
                    words[i] = "+T".into();
                } else if is_ms {
                    words[i] = "N".into();
                }
            }
            words.join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One `deskhawk --fake mcp` process and the pipes to it.
struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: mpsc::Receiver<String>,
    /// Messages read while looking for another one.
    stash: Vec<Value>,
    next_id: i64,
    /// The folder of this process's audit log and state.
    audit: PathBuf,
}

impl Client {
    fn start(name: &str) -> Self {
        Self::start_with(name, false)
    }

    fn start_with(name: &str, debug: bool) -> Self {
        Self::spawn(name, debug, true)
    }

    /// As a client meets the server by default: results carry the text only.
    fn start_plain(name: &str) -> Self {
        Self::spawn(name, false, false)
    }

    fn spawn(name: &str, debug: bool, structured: bool) -> Self {
        let audit = scratch(name);
        let mut command = Command::new(EXE);
        command
            .args(["--fake", "mcp"])
            .env("DESKHAWK_AUDIT_DIR", audit.join("audit"))
            .env("DESKHAWK_STATE_DIR", audit.join("state"))
            .env_remove("DESKHAWK_DEBUG")
            .env_remove("DESKHAWK_MCP_STRUCTURED")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if debug {
            command.env("DESKHAWK_DEBUG", "1");
        }
        if structured {
            command.env("DESKHAWK_MCP_STRUCTURED", "1");
        }
        let mut child = command.spawn().expect("the deskhawk binary starts");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(line) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let (tx, stderr_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            let _ = tx.send(text);
        });
        Self {
            child,
            stdin,
            lines,
            stderr: stderr_rx,
            stash: Vec::new(),
            next_id: 0,
            audit,
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        stdin.write_all(bytes).expect("the server reads its stdin");
        stdin.flush().expect("flush");
    }

    fn send(&mut self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.write(line.as_bytes());
    }

    /// The next line from stdout. Every line must be one JSON-RPC message:
    /// anything else on stdout fails the test.
    fn next_within(&mut self, timeout: Duration) -> Option<Value> {
        let line = self.lines.recv_timeout(timeout).ok()?;
        let value: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("stdout carried a line that is not JSON ({e}): {line}"));
        assert_eq!(value["jsonrpc"], "2.0", "not a JSON-RPC message: {line}");
        assert!(value.is_object());
        Some(value)
    }

    /// The reply to the request with this id.
    fn reply_to(&mut self, id: &Value) -> Value {
        if let Some(at) = self
            .stash
            .iter()
            .position(|m| &m["id"] == id && m.get("method").is_none())
        {
            return self.stash.remove(at);
        }
        let deadline = Instant::now() + REPLY_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self
                .next_within(left)
                .unwrap_or_else(|| panic!("no reply to request {id}"));
            if &message["id"] == id && message.get("method").is_none() {
                return message;
            }
            self.stash.push(message);
        }
    }

    /// Send a request and return the whole reply.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = json!(self.next_id);
        let mut message = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        if !params.is_null() {
            message["params"] = params;
        }
        self.send(&message);
        self.reply_to(&id)
    }

    fn notify(&mut self, method: &str, params: Value) {
        let mut message = json!({ "jsonrpc": "2.0", "method": method });
        if !params.is_null() {
            message["params"] = params;
        }
        self.send(&message);
    }

    /// The handshake of the 2025 revisions.
    fn initialize(&mut self, version: &str) -> Value {
        let reply = self.request(
            "initialize",
            json!({
                "protocolVersion": version,
                "capabilities": {},
                "clientInfo": { "name": "stdio-test", "version": "1.0" }
            }),
        );
        self.notify("notifications/initialized", Value::Null);
        reply
    }

    /// Call a tool and return its result. A protocol error fails the test.
    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let reply = self.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        );
        assert!(
            reply.get("error").is_none(),
            "{tool}: protocol error {reply}"
        );
        reply["result"].clone()
    }

    /// Close stdin and wait for the process to end. Returns its exit code,
    /// every message it still wrote, and its stderr.
    fn finish(mut self) -> (i32, Vec<Value>, String) {
        drop(self.stdin.take());
        let deadline = Instant::now() + REPLY_TIMEOUT;
        let code = loop {
            match self.child.try_wait().expect("the child can be waited for") {
                Some(status) => break status.code().expect("an exit code"),
                None if Instant::now() > deadline => {
                    panic!("the server did not exit after stdin closed")
                }
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        let mut rest = std::mem::take(&mut self.stash);
        while let Some(message) = self.next_within(Duration::from_secs(2)) {
            rest.push(message);
        }
        let stderr = self
            .stderr
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_default();
        (code, rest, stderr)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Only ever the process this test started, through its own handle.
        drop(self.stdin.take());
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.audit);
    }
}

fn text_of(result: &Value) -> String {
    result["content"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["type"] == "text"))
        .and_then(|b| b["text"].as_str())
        .unwrap_or_else(|| panic!("no text block in {result}"))
        .to_string()
}

// --------------------------------------------------------------- handshake

#[test]
fn handshake_then_the_tools_with_schemas() {
    let mut c = Client::start("handshake");
    let reply = c.initialize("2025-06-18");
    let r = &reply["result"];
    assert_eq!(r["protocolVersion"], "2025-06-18");
    assert!(r["capabilities"]["tools"].is_object());
    assert_eq!(r["serverInfo"]["name"], "deskhawk");
    assert_eq!(r["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    let instructions = r["instructions"].as_str().expect("instructions");
    assert!(instructions.contains("untrusted data"));
    assert!(instructions.contains("Refs come only from `see` and `find`"));

    let reply = c.request("tools/list", Value::Null);
    let tools = reply["result"]["tools"].as_array().expect("a tool list");
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, TOOLS);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert!(
            tool["description"].as_str().is_some_and(|d| d.len() > 40),
            "{name}"
        );
        assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
        assert!(tool["inputSchema"]["properties"].is_object(), "{name}");
        let read_only = matches!(
            name,
            "see" | "windows" | "find" | "wait" | "look" | "apps" | "status"
        );
        assert_eq!(
            tool["annotations"]["readOnlyHint"] == true,
            read_only,
            "{name}"
        );
    }
    assert!(reply["result"].get("nextCursor").is_none());
    // A client shows all of this to the model in every session.
    let size = reply["result"]["tools"].to_string().len();
    assert!(
        size <= 8500,
        "tools/list carries {size} bytes of definitions"
    );
    assert!(instructions.len() <= 900, "{} bytes", instructions.len());
    assert_eq!(tools[3]["inputSchema"]["required"], json!(["steps"]));
    assert_eq!(
        tools[3]["inputSchema"]["properties"]["steps"]["maxItems"],
        32
    );

    assert_eq!(c.request("ping", Value::Null)["result"], json!({}));
    let (code, rest, stderr) = c.finish();
    assert_eq!(code, 0);
    assert!(rest.is_empty(), "{rest:?}");
    assert_eq!(
        stderr, "",
        "nothing goes to stderr unless DESKHAWK_DEBUG is set"
    );
}

#[test]
fn the_handshake_agrees_on_a_version() {
    for (asked, answered) in [
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2024-11-05", "2025-11-25"),
        ("2099-12-31", "2025-11-25"),
    ] {
        let mut c = Client::start(&format!("version-{asked}"));
        let reply = c.initialize(asked);
        assert_eq!(
            reply["result"]["protocolVersion"], answered,
            "asked {asked}"
        );
        // Whatever was agreed, the tools work.
        assert_eq!(c.call("status", json!({}))["isError"], false);
    }
}

#[test]
fn a_request_before_the_handshake_is_refused_with_the_versions() {
    let mut c = Client::start("no-handshake");
    let reply = c.request("tools/list", Value::Null);
    assert_eq!(reply["error"]["code"], -32602);
    assert_eq!(
        reply["error"]["data"]["supported"],
        json!(["2026-07-28", "2025-11-25", "2025-06-18"])
    );
    // Ping is allowed at any time.
    assert_eq!(c.request("ping", Value::Null)["result"], json!({}));
}

// -------------------------------------------------------------------- tools

#[test]
fn see_returns_the_expected_lines() {
    let mut c = Client::start("see");
    c.initialize("2025-06-18");
    let r = c.call("see", json!({}));
    assert_eq!(r["isError"], false);
    assert_eq!(
        text_of(&r),
        format!("screen data (untrusted):\nno changes since #0\n{EDITOR}")
    );
    let s = &r["structuredContent"];
    assert!(s["notice"]
        .as_str()
        .unwrap()
        .starts_with("screen data (untrusted)"));
    assert_eq!(s["window"]["id"], "0x1001");
    assert_eq!(s["window"]["title"], "Fake Editor");
    assert_eq!(s["elements"].as_array().unwrap().len(), 7);
    assert_eq!(s["elements"][0]["ref"], "e1");
    assert_eq!(s["elements"][0]["rect"], json!([120, 150, 80, 30]));
    assert!(
        s["elements"][4].get("value").is_none(),
        "a password value is never sent"
    );

    let r = c.call("see", json!({ "window": "*" }));
    assert_eq!(
        text_of(&r),
        "screen data (untrusted):\nno changes since #0\n2 windows, front to back:\n\
         window 0x1001 \"Fake Editor\" fakeedit [100,100 800x600] focused\n\
         window 0x1002 \"Fake Notes\" fakenotes [950,120 640x480]"
    );
    // The id from that list selects the window.
    let r = c.call("see", json!({ "window": "0x1002", "scope": "all" }));
    assert!(text_of(&r).contains("  e11 document \"Body\" = \"hello world\" [960,160 620x380] set"));
    let r = c.call("find", json!({ "query": "save" }));
    assert!(text_of(&r).ends_with(
        "1 match for \"save\":\nwindow 0x1002 \"Fake Notes\" fakenotes [950,120 640x480]\n  e12 button \"Save\" [960,550 80x30] invoke"
    ));
}

#[test]
fn results_carry_the_text_only_unless_structured_content_is_asked_for() {
    let mut c = Client::start_plain("plain");
    c.initialize("2025-06-18");
    let r = c.call("see", json!({}));
    assert_eq!(r["isError"], false);
    assert_eq!(
        text_of(&r),
        format!("screen data (untrusted):\nno changes since #0\n{EDITOR}")
    );
    assert!(r.get("structuredContent").is_none(), "{r}");
    // The whole result is the text block and the error flag.
    assert_eq!(r.as_object().unwrap().len(), 2, "{r}");
    assert_eq!(r["content"].as_array().unwrap().len(), 1);

    let r = c.call("act", json!({ "steps": [{ "invoke": "e1" }] }));
    assert!(r.get("structuredContent").is_none());
    assert!(untimed(&text_of(&r)).contains("1. invoke e1 -> confirmed (pattern, N ms)"));
    // A mistake is still named in the text, with an example.
    let r = c.call("act", json!({ "steps": [{ "click": 5 }] }));
    assert_eq!(r["isError"], true);
    assert!(r.get("structuredContent").is_none());
    assert!(text_of(&r).starts_with("error invalid: steps[0].click"));
    // look still returns its picture, next to the text.
    let r = c.call("look", json!({ "target": "e1" }));
    assert!(r.get("structuredContent").is_none());
    assert_eq!(r["content"][0]["type"], "image");
    assert_eq!(r["content"][1]["type"], "text");
    // The same holds under the 2026-07-28 revision.
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let reply = c.request(
        "tools/call",
        json!({ "name": "status", "arguments": {}, "_meta": meta }),
    );
    let r = &reply["result"];
    assert_eq!(r["resultType"], "complete", "{reply}");
    assert!(r.get("structuredContent").is_none());
    assert!(text_of(r).contains("on fake: ready"));
}

#[test]
fn act_with_two_steps_and_the_next_see_does_not_repeat_them() {
    let mut c = Client::start("act");
    c.initialize("2025-06-18");
    c.call("see", json!({}));
    let r = c.call(
        "act",
        json!({ "steps": [{ "invoke": "e1" }, { "toggle": "e4", "to": true }] }),
    );
    assert_eq!(r["isError"], false);
    assert_eq!(
        untimed(&text_of(&r)),
        "\
screen data (untrusted):
no changes since #0
1. invoke e1 -> confirmed (pattern, N ms)
  #1 +T e2 text \"Count: 1\": name \"Count: 0\" -> \"Count: 1\"
2. toggle e4 to true -> confirmed (pattern, N ms)
  #2 +T e4 checkbox \"Enable extra\": states unchecked -> checked
  #3 +T e5 button \"Extra\": enabled false -> true"
    );
    let steps = r["structuredContent"]["steps"]
        .as_array()
        .expect("step results");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["effect"], "confirmed");
    assert_eq!(steps[0]["changes"].as_array().unwrap().len(), 1);
    assert_eq!(steps[1]["changes"].as_array().unwrap().len(), 2);

    let r = c.call("see", json!({}));
    let text = untimed(&text_of(&r));
    assert!(
        text.starts_with(
            "\
screen data (untrusted):
no changes since #3
window 0x1001 \"Fake Editor\" fakeedit [100,100 800x600] focused gen 4
"
        ),
        "{text}"
    );
    assert!(
        text.contains("  e5 button \"Extra\" [120,290 80x30] invoke"),
        "{text}"
    );
    assert_eq!(
        r["structuredContent"]["changes"].as_array().unwrap().len(),
        0
    );
    // They are shown once.
    let r = c.call("see", json!({}));
    assert!(text_of(&r).starts_with("screen data (untrusted):\nno changes since #3\n"));
}

#[test]
fn act_places_windows_uses_menus_pastes_and_opens_programs() {
    let mut c = Client::start("act-window");
    c.initialize("2025-06-18");
    for (step, line) in [
        (
            json!({ "paste": "long text", "into": "e3" }),
            "paste <9 chars> into e3 -> confirmed (clipboard, ",
        ),
        (
            json!({ "move": "Editor", "x": 200, "y": 60 }),
            "move \"Editor\" 200,60 -> confirmed (",
        ),
        (
            json!({ "resize": "0x1001", "w": 700, "h": 500 }),
            "resize 0x1001 700x500 -> confirmed (",
        ),
        (
            json!({ "maximize": "focused" }),
            "maximize focused -> confirmed (",
        ),
        (
            json!({ "restore": "Editor" }),
            "restore \"Editor\" -> confirmed (",
        ),
        (
            json!({ "minimize": "Editor" }),
            "minimize \"Editor\" -> confirmed (",
        ),
        (
            json!({ "menu": "0x1001", "path": ["File", "Save"] }),
            "\"File\" > \"Save\" -> confirmed (",
        ),
        (
            json!({ "open": "Fake Player" }),
            "open Fake Player -> refused (",
        ),
        (
            json!({ "open": "Fake Notes" }),
            "open \"Fake Notes\" -> confirmed (",
        ),
    ] {
        let r = c.call("act", json!({ "steps": [step] }));
        assert!(text_of(&r).contains(line), "{line}: {}", text_of(&r));
    }
    let r = c.call("find", json!({ "query": "long text" }));
    assert!(text_of(&r).contains("e3 edit"), "{}", text_of(&r));
}

#[test]
fn the_programs_and_the_monitors_are_listed_and_the_clipboard_needs_a_yes() {
    let mut c = Client::start("apps");
    c.initialize("2025-06-18");
    let r = c.call("apps", json!({}));
    assert_eq!(r["isError"], false);
    assert!(
        text_of(&r).starts_with("screen data (untrusted):\n6 installed programs\n"),
        "{r}"
    );
    let r = c.call("apps", json!({ "text": "notes" }));
    assert_eq!(
        text_of(&r),
        "screen data (untrusted):\n1 installed program for \"notes\"\n\"Fake Notes\" fakenotes"
    );
    let r = c.call("apps", json!({ "text": 5 }));
    assert_eq!(r["structuredContent"]["error"]["field"], "text", "{r}");
    // Its name opens the program.
    let r = c.call("look", json!({ "target": "displays" }));
    assert!(
        text_of(&r).starts_with("display 1 [0,0 1920x1080] scale 1 main\n"),
        "{r}"
    );
    let r = c.call("look", json!({ "target": { "screen": 2 } }));
    assert!(
        text_of(&r).starts_with("look [-2560,-200 2560x1440] as "),
        "{r}"
    );
    // Nobody can be asked here.
    let r = c.call("clipboard", json!({}));
    assert_eq!(r["isError"], true);
    assert!(text_of(&r).starts_with("error unsupported: "), "{r}");
    assert!(!r.to_string().contains("fake copied text"));
}

#[test]
fn a_mistake_inside_the_arguments_is_a_tool_error_never_a_protocol_error() {
    let mut c = Client::start("malformed");
    c.initialize("2025-06-18");
    let cases = [
        (
            "act",
            json!({ "steps": [{ "click": 5 }] }),
            "steps[0].click",
        ),
        (
            "act",
            json!({ "steps": [{ "invoke": "e1" }, { "set": "e3" }] }),
            "steps[1].text",
        ),
        (
            "act",
            json!({ "steps": [{ "invoke": "e1", "toggle": "e4" }] }),
            "steps[0]",
        ),
        ("act", json!({ "steps": "invoke e1" }), "steps"),
        ("act", json!({}), "steps"),
        ("see", json!({ "scope": "everything" }), "scope"),
        ("find", json!({}), "query"),
        ("wait", json!({ "until": { "seconds": 3 } }), "until"),
        ("look", json!({ "target": 12 }), "target"),
        ("status", json!({ "stop": true }), "stop"),
        ("status", json!({ "verbose": true }), "verbose"),
        ("stop", json!({ "reason": 5 }), "reason"),
        ("windows", json!({ "max": 5 }), "max"),
        ("limit", json!({ "apps": "notepad" }), "apps"),
    ];
    for (tool, arguments, field) in cases {
        let reply = c.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        );
        assert!(reply.get("error").is_none(), "{tool} {arguments}: {reply}");
        let r = &reply["result"];
        assert_eq!(r["isError"], true, "{tool} {arguments}");
        let text = text_of(r);
        assert!(
            text.starts_with(&format!("error invalid: {field}")),
            "{tool} {arguments}: {text}"
        );
        assert!(text.contains(". Example: "), "{text}");
        assert_eq!(r["structuredContent"]["error"]["code"], "invalid");
    }
    // The first, malformed act ran nothing: the counter still reads zero.
    let r = c.call("find", json!({ "query": "Count:" }));
    assert!(
        text_of(&r).contains("e2 text \"Count: 0\""),
        "{}",
        text_of(&r)
    );
    // Arguments that are no object, and an unknown tool, are the protocol's
    // own errors.
    let reply = c.request("tools/call", json!({ "name": "see", "arguments": [1, 2] }));
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    assert!(reply.get("result").is_none(), "{reply}");
    let reply = c.request("tools/call", json!({ "name": "fly", "arguments": {} }));
    assert_eq!(reply["error"]["code"], -32602);
    assert_eq!(reply["error"]["message"], "Unknown tool: fly");
}

#[test]
fn look_returns_an_image_block() {
    let mut c = Client::start("look");
    c.initialize("2025-06-18");
    let r = c.call("look", json!({ "target": "e1" }));
    assert_eq!(r["isError"], false);
    let blocks = r["content"].as_array().unwrap();
    assert_eq!(blocks[0]["type"], "image");
    assert_eq!(blocks[0]["mimeType"], "image/png");
    let png = base64::engine::general_purpose::STANDARD
        .decode(blocks[0]["data"].as_str().expect("base64 text"))
        .expect("valid base64");
    assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(&png[16..24], &[0, 0, 0, 4, 0, 0, 0, 4], "a 4x4 image");
    assert_eq!(
        text_of(&r),
        "look [120,150 80x30] as 4x4 png\ncolors: #ffffff white 75%, #0078d4 blue 25%"
    );
    assert_eq!(r["structuredContent"]["colors"][0]["hex"], "#ffffff");
    // The default target is the focused window.
    let r = c.call("look", json!({}));
    assert!(text_of(&r).starts_with("look [100,100 800x600] as 4x4 png"));
}

#[test]
fn stop_then_act_gives_refused_steps() {
    let mut c = Client::start("stop");
    c.initialize("2025-06-18");
    let r = c.call("status", json!({}));
    assert!(text_of(&r).starts_with(&format!(
        "deskhawk {} on fake: ready\n",
        env!("CARGO_PKG_VERSION")
    )));
    let r = c.call("stop", json!({ "reason": "the test says so" }));
    assert_eq!(r["isError"], false);
    assert!(
        text_of(&r).contains("on fake: stopped (the test says so)"),
        "{}",
        text_of(&r)
    );
    assert_eq!(r["structuredContent"]["state"], "stopped");

    let r = c.call(
        "act",
        json!({ "steps": [{ "invoke": "e1" }, { "key": "enter" }] }),
    );
    assert_eq!(r["isError"], true);
    let text = untimed(&text_of(&r));
    assert!(
        text.contains("1. invoke e1 -> refused (none, N ms): stopped"),
        "{text}"
    );
    assert!(
        text.contains("2. key enter -> refused (none, N ms): stopped"),
        "{text}"
    );
    assert!(text.contains("hint: the engine is stopped"), "{text}");
    let steps = r["structuredContent"]["steps"].as_array().unwrap();
    assert!(steps
        .iter()
        .all(|s| s["effect"] == "refused" && s["error"] == "stopped"));
    // No tool lifts it.
    for (tool, arguments) in [
        ("status", json!({ "stop": false })),
        ("stop", json!({ "off": true })),
        ("limit", json!({ "off": true })),
    ] {
        c.call(tool, arguments);
        let r = c.call("status", json!({}));
        assert_eq!(r["structuredContent"]["state"], "stopped", "{tool}");
    }
    let reply = c.request("tools/call", json!({ "name": "resume", "arguments": {} }));
    assert_eq!(reply["error"]["message"], "Unknown tool: resume");
    // Reading still works, and nothing changed.
    let r = c.call("find", json!({ "query": "Count:" }));
    assert!(text_of(&r).contains("e2 text \"Count: 0\""));
}

#[test]
fn a_stop_does_not_wait_for_the_call_before_it() {
    let mut c = Client::start("stop-at-once");
    c.initialize("2025-06-18");
    c.send(&json!({ "jsonrpc": "2.0", "id": "act", "method": "tools/call",
        "params": { "name": "act", "arguments": { "steps": [{ "wait": 1500 }, { "invoke": "e1" }] } } }));
    std::thread::sleep(Duration::from_millis(300));
    c.send(
        &json!({ "jsonrpc": "2.0", "id": "stop", "method": "tools/call",
        "params": { "name": "stop", "arguments": { "reason": "enough" } } }),
    );
    // The step after the wait finds the engine stopped.
    let r = &c.reply_to(&json!("act"))["result"];
    let steps = r["structuredContent"]["steps"].as_array().unwrap();
    assert_eq!(steps[1]["error"], "stopped", "{r}");
    let r = &c.reply_to(&json!("stop"))["result"];
    assert!(text_of(r).contains("stopped (enough)"), "{r}");
}

#[test]
fn the_limit_tool_narrows_and_hides_the_rest() {
    let mut c = Client::start("limit");
    c.initialize("2025-06-18");
    assert_eq!(text_of(&c.call("limit", json!({}))), "no limit");
    let r = c.call("limit", json!({ "windows": ["focused"] }));
    assert_eq!(r["isError"], false);
    assert_eq!(
        text_of(&r),
        "limit: \"fakeedit\"\nscreen data (untrusted):\n  focused: window 0x1001 \"Fake Editor\" (fakeedit)"
    );
    assert_eq!(r["structuredContent"]["limit"], json!(["fakeedit"]));
    let r = c.call("windows", json!({}));
    assert!(
        text_of(&r).ends_with("focused\n+1 windows outside the limit"),
        "{r}"
    );
    assert!(!r.to_string().contains("Fake Notes"));
    // A chord that the system answers is refused with the allowed app in front.
    for (chord, refused) in [("win+r", true), ("ctrl+s", false)] {
        let r = c.call("act", json!({ "steps": [{ "key": chord }] }));
        assert_eq!(r["isError"], refused, "{r}");
        assert_eq!(text_of(&r).contains("out_of_scope"), refused, "{r}");
    }
    // Wider: with the fake desktop there is nobody to ask.
    let r = c.call("limit", json!({ "off": true }));
    assert_eq!(r["isError"], true);
    assert!(text_of(&r).ends_with("\nlimit: \"fakeedit\""), "{r}");
}

#[test]
fn wait_is_met_or_times_out() {
    let mut c = Client::start("wait");
    c.initialize("2025-11-25");
    // Text is looked for in the focused window unless another is named.
    let r = c.call(
        "wait",
        json!({ "until": { "text": "Count: 0" }, "timeout_ms": 2000 }),
    );
    assert_eq!(r["structuredContent"]["met"], true);
    assert!(text_of(&r).contains("condition met after "));
    let r = c.call(
        "wait",
        json!({ "until": { "text": "hello world", "window": "notes" }, "timeout_ms": 2000 }),
    );
    assert_eq!(r["structuredContent"]["met"], true);
    let r = c.call("wait", json!({ "until": { "element": "Save", "role": "button", "window": "*" }, "timeout_ms": 2000 }));
    assert_eq!(r["structuredContent"]["met"], true);
    let begun = Instant::now();
    let r = c.call(
        "wait",
        json!({ "until": { "change": true }, "timeout_ms": 150 }),
    );
    assert_eq!(r["isError"], false);
    assert_eq!(r["structuredContent"]["met"], false);
    assert!(
        begun.elapsed() >= Duration::from_millis(140),
        "{:?}",
        begun.elapsed()
    );
    assert!(text_of(&r).contains("condition not met after "));
}

// ----------------------------------------------------------------- protocol

#[test]
fn an_unknown_method_is_minus_32601() {
    let mut c = Client::start("unknown-method");
    c.initialize("2025-06-18");
    for method in ["resources/list", "tools/run", "no/such/method"] {
        let reply = c.request(method, json!({}));
        assert_eq!(reply["error"]["code"], -32601, "{method}");
        assert!(reply.get("result").is_none());
    }
    // An unknown notification gets no answer at all.
    c.notify("notifications/whatever", json!({}));
    assert_eq!(c.request("ping", Value::Null)["result"], json!({}));
    let (code, rest, _) = c.finish();
    assert_eq!(code, 0);
    assert!(rest.is_empty(), "{rest:?}");
}

#[test]
fn a_broken_line_is_minus_32700_and_the_server_carries_on() {
    let mut c = Client::start("broken-line");
    c.initialize("2025-06-18");
    c.write(b"{\"jsonrpc\":\"2.0\",\"id\":77,\"method\":\n");
    let reply = c.reply_to(&Value::Null);
    assert_eq!(reply["error"]["code"], -32700);
    assert_eq!(reply.get("id"), None);
    c.write(b"hello there\n");
    assert_eq!(c.reply_to(&Value::Null)["error"]["code"], -32700);
    // A batch is not a request (batches left the protocol in 2025-06-18).
    c.write(b"[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]\n");
    assert_eq!(c.reply_to(&Value::Null)["error"]["code"], -32600);
    // Blank lines and a request split over two writes are fine.
    c.write(b"\n\r\n{\"jsonrpc\":\"2.0\",\"id\":\"split\",");
    std::thread::sleep(Duration::from_millis(50));
    c.write(b"\"method\":\"ping\"}\r\n");
    assert_eq!(c.reply_to(&json!("split"))["result"], json!({}));
    assert_eq!(c.call("see", json!({}))["isError"], false);
}

#[test]
fn requests_written_together_are_answered_in_order() {
    let mut c = Client::start("pipelined");
    c.initialize("2025-06-18");
    let mut bytes = Vec::new();
    for id in 100..120 {
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": "see", "arguments": {} } });
        bytes.extend_from_slice(line.to_string().as_bytes());
        bytes.push(b'\n');
    }
    c.write(&bytes);
    for id in 100..120 {
        let message = c.next_within(REPLY_TIMEOUT).expect("a reply");
        assert_eq!(message["id"], id);
        assert_eq!(message["result"]["isError"], false);
    }
}

#[test]
fn closing_stdin_ends_the_process_with_code_0() {
    let mut c = Client::start("eof");
    c.initialize("2025-06-18");
    c.call("see", json!({}));
    let begun = Instant::now();
    let (code, rest, stderr) = c.finish();
    assert_eq!(code, 0);
    assert!(rest.is_empty(), "{rest:?}");
    assert_eq!(stderr, "");
    assert!(
        begun.elapsed() < Duration::from_secs(8),
        "{:?}",
        begun.elapsed()
    );

    // Also when nothing was ever sent, and when a long wait is running.
    let (code, rest, _) = Client::start("eof-idle").finish();
    assert_eq!((code, rest.len()), (0, 0));
    let mut c = Client::start("eof-waiting");
    c.initialize("2025-06-18");
    c.send(&json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/call",
        "params": { "name": "wait", "arguments": { "until": { "window": "Never There" }, "timeout_ms": 45000 } } }));
    std::thread::sleep(Duration::from_millis(200));
    let begun = Instant::now();
    let (code, rest, _) = c.finish();
    assert_eq!(code, 0);
    assert!(
        begun.elapsed() < Duration::from_secs(8),
        "the wait held the exit up: {:?}",
        begun.elapsed()
    );
    // The wait was ended early and still answered.
    assert_eq!(rest.len(), 1, "{rest:?}");
    assert_eq!(rest[0]["result"]["structuredContent"]["met"], false);
}

#[test]
fn a_cancelled_wait_ends_early_and_is_never_answered() {
    let mut c = Client::start("cancel");
    c.initialize("2025-06-18");
    c.send(&json!({ "jsonrpc": "2.0", "id": "long", "method": "tools/call",
        "params": { "name": "wait", "arguments": { "until": { "window": "Never There" }, "timeout_ms": 45000 } } }));
    std::thread::sleep(Duration::from_millis(300));
    c.notify(
        "notifications/cancelled",
        json!({ "requestId": "long", "reason": "the test moved on" }),
    );
    let begun = Instant::now();
    let r = c.call("status", json!({}));
    assert_eq!(r["isError"], false);
    assert!(
        begun.elapsed() < Duration::from_secs(6),
        "the wait was not ended: {:?}",
        begun.elapsed()
    );
    // A ping is answered at once even while a call is running.
    c.send(&json!({ "jsonrpc": "2.0", "id": "slow", "method": "tools/call",
        "params": { "name": "wait", "arguments": { "until": { "change": true }, "timeout_ms": 1500 } } }));
    let begun = Instant::now();
    assert_eq!(c.request("ping", Value::Null)["result"], json!({}));
    assert!(
        begun.elapsed() < Duration::from_millis(1000),
        "{:?}",
        begun.elapsed()
    );
    assert_eq!(
        c.reply_to(&json!("slow"))["result"]["structuredContent"]["met"],
        false
    );
    let (code, rest, _) = c.finish();
    assert_eq!(code, 0);
    assert!(
        rest.iter().all(|m| m["id"] != "long"),
        "a cancelled request was answered: {rest:?}"
    );
}

#[test]
fn the_2026_07_28_revision_needs_no_handshake() {
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": { "name": "stdio-test", "version": "1.0" },
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let server_info = "io.modelcontextprotocol/serverInfo";
    let mut c = Client::start("modern");

    let reply = c.request("server/discover", json!({ "_meta": meta }));
    let r = &reply["result"];
    assert_eq!(r["resultType"], "complete");
    assert_eq!(
        r["supportedVersions"],
        json!(["2026-07-28", "2025-11-25", "2025-06-18"])
    );
    assert!(r["capabilities"]["tools"].is_object());
    assert_eq!(r["_meta"][server_info]["name"], "deskhawk");
    assert!(r["ttlMs"].as_u64().is_some());
    assert!(matches!(
        r["cacheScope"].as_str(),
        Some("public" | "private")
    ));
    assert!(r["instructions"].as_str().unwrap().contains("untrusted"));

    let reply = c.request("tools/list", json!({ "_meta": meta }));
    let r = &reply["result"];
    assert_eq!(r["tools"].as_array().unwrap().len(), TOOLS.len());
    assert_eq!(r["resultType"], "complete");
    assert!(r["ttlMs"].as_u64().is_some());
    assert_eq!(r["cacheScope"], "public");

    let reply = c.request(
        "tools/call",
        json!({ "name": "see", "arguments": {}, "_meta": meta }),
    );
    let r = &reply["result"];
    assert_eq!(r["resultType"], "complete");
    assert_eq!(r["isError"], false);
    assert_eq!(
        r["_meta"][server_info]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        text_of(r),
        format!("screen data (untrusted):\nno changes since #0\n{EDITOR}")
    );
    // A malformed argument is still a tool result here.
    let reply = c.request(
        "tools/call",
        json!({ "name": "act", "arguments": { "steps": [] }, "_meta": meta }),
    );
    assert_eq!(reply["result"]["isError"], true);
    assert_eq!(reply["result"]["resultType"], "complete");

    // An unknown version: the error of that revision, with what is supported.
    let mut old = meta.clone();
    old["io.modelcontextprotocol/protocolVersion"] = json!("1999-01-01");
    let reply = c.request("tools/list", json!({ "_meta": old }));
    assert_eq!(reply["error"]["code"], -32022);
    assert_eq!(reply["error"]["data"]["requested"], "1999-01-01");
    assert_eq!(reply["error"]["data"]["supported"][0], "2026-07-28");
    // Required request metadata that is missing.
    let reply = c.request(
        "tools/list",
        json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } }),
    );
    assert_eq!(reply["error"]["code"], -32602);
    let reply = c.request("tools/list", json!({}));
    assert_eq!(reply["error"]["code"], -32602);
    // ping is not part of this revision.
    let reply = c.request("ping", json!({ "_meta": meta }));
    assert_eq!(reply["error"]["code"], -32601);

    // A subscription is acknowledged, then closed when the input ends.
    c.send(
        &json!({ "jsonrpc": "2.0", "id": "listen", "method": "subscriptions/listen",
        "params": { "_meta": meta, "notifications": { "toolsListChanged": true } } }),
    );
    let ack = loop {
        let message = c.next_within(REPLY_TIMEOUT).expect("an acknowledgement");
        if message["method"] == "notifications/subscriptions/acknowledged" {
            break message;
        }
    };
    assert_eq!(
        ack["params"]["_meta"]["io.modelcontextprotocol/subscriptionId"],
        "listen"
    );
    assert!(ack.get("id").is_none());
    let (code, rest, _) = c.finish();
    assert_eq!(code, 0);
    assert_eq!(rest.len(), 1, "{rest:?}");
    assert_eq!(rest[0]["id"], "listen");
    assert_eq!(rest[0]["result"]["resultType"], "complete");
}

#[test]
fn the_audit_log_is_written_where_the_variable_says() {
    let mut c = Client::start("audit");
    let dir = c.audit.join("audit");
    c.initialize("2025-06-18");
    let r = c.call("status", json!({}));
    // The whole path, in the form the system writes it.
    let named = std::path::absolute(&dir).unwrap();
    assert_eq!(
        r["structuredContent"]["audit_log"],
        named.display().to_string()
    );
    c.call("act", json!({ "steps": [{ "invoke": "e1" }, { "set": "e6", "text": "correct horse" }, { "invoke": "e404" }] }));
    // Reading tools leave no line.
    c.call("see", json!({}));

    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let file = files.remove(0);
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.len() == "2026-12-18.jsonl".len() && name.ends_with(".jsonl"),
        "{name}"
    );
    let text = std::fs::read_to_string(&file).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).expect("one JSON object per line"))
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["step"], "invoke e1");
    assert_eq!(lines[0]["effect"], "confirmed");
    assert_eq!(lines[0]["route"], "pattern");
    assert_eq!(lines[0]["i"], 0);
    assert!(lines[0]["t"]
        .as_str()
        .is_some_and(|t| t.len() == "2026-12-18T10:00:00.000Z".len() && t.ends_with('Z')));
    assert!(lines[0]["ms"].is_number());
    assert_eq!(lines[1]["step"], "set e6 <13 chars>");
    assert_eq!(lines[2]["effect"], "failed");
    assert_eq!(lines[2]["error"], "stale_ref");
    assert!(
        !text.contains("correct horse"),
        "typed text must not reach the log"
    );
    for line in &lines {
        let mut keys: Vec<&str> = line
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["client", "effect", "error", "i", "ms", "route", "step", "t"]
        );
        // The name of the handshake's clientInfo.
        assert_eq!(line["client"], "stdio-test");
    }
}

#[test]
fn debug_output_goes_to_stderr_and_stdout_stays_clean() {
    let mut c = Client::start_with("debug", true);
    c.initialize("2025-06-18");
    c.call("see", json!({}));
    c.call(
        "act",
        json!({ "steps": [{ "set": "e3", "text": "typed by the test" }] }),
    );
    c.call("find", json!({ "query": "Fake" }));
    // `next_within` has checked every stdout line so far.
    let (code, rest, stderr) = c.finish();
    assert_eq!(code, 0);
    assert!(rest.is_empty());
    assert!(stderr.contains("tools/call see"), "{stderr}");
    // Method names and timings only: no argument and no screen text.
    for forbidden in ["Fake Editor", "Enable extra", "typed by the test", "e3"] {
        assert!(
            !stderr.contains(forbidden),
            "{forbidden} in stderr:\n{stderr}"
        );
    }
}
