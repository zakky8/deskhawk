//! A door's side of the engine host's pipe: find the host or start it, then
//! talk to it.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::format::plain;
use crate::pipe::{self, ConnectError, Stream};
use crate::{strict, Fail};

/// Replaces the part of the pipe name after `deskhawk-`.
pub const PIPE_VAR: &str = "DESKHAWK_PIPE";
/// Set to 1 to never start a host from a door.
pub const NO_AUTOSTART_VAR: &str = "DESKHAWK_NO_AUTOSTART";
/// How long a door waits for a host it has just started.
const START_WAIT: Duration = Duration::from_secs(5);

/// The program whose `serve` command is the engine host, when it is not
/// this program.
static HOST_PROGRAM: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Name the program to start as the engine host. The first call wins.
pub fn set_host_program(program: std::path::PathBuf) {
    let _ = HOST_PROGRAM.set(program);
}

/// The full name of the host's pipe. The fake desktop gets a name of its
/// own, so a fake host can never be mistaken for the real one.
pub fn pipe_name(fake: bool) -> Result<String, Fail> {
    let suffix = match std::env::var(PIPE_VAR) {
        Ok(v) if !v.is_empty() => {
            let ok = v.len() <= 128
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
            if !ok {
                return Err(Fail::Usage(format!(
                    "{PIPE_VAR} must be 1 to 128 letters, digits, dots, dashes or underscores"
                )));
            }
            v
        }
        _ => {
            let own = pipe::default_suffix().map_err(|e| {
                Fail::Unreachable(format!("cannot work out the engine host's pipe name: {e}"))
            })?;
            if fake {
                format!("fake-{own}")
            } else {
                own
            }
        }
    };
    pipe::name_for(&suffix)
        .map_err(|e| Fail::Unreachable(format!("cannot work out the engine host's pipe name: {e}")))
}

fn unreachable(why: &str) -> Fail {
    Fail::Unreachable(format!(
        "cannot reach the engine host ({why}). Run `deskhawk serve` in a normal terminal, leave it open, and try again."
    ))
}

/// Start `deskhawk serve` as a process of its own, with no share in this
/// program's input or output.
fn start_host(fake: bool) -> std::io::Result<()> {
    pipe::keep_std_handles_private();
    let program = match HOST_PROGRAM.get() {
        Some(program) => program.clone(),
        None => std::env::current_exe()?,
    };
    let mut command = Command::new(program);
    if fake {
        command.arg("--fake");
    }
    command
        .arg("serve")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut command);
    // The handle is dropped; the host runs on and ends by itself when idle.
    command.spawn().map(|_| ())
}

/// No console window, and a process group of its own so a Ctrl+C in this
/// terminal does not reach the host.
#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};

    command.creation_flags((DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).0);
}

/// A session of its own, so neither a Ctrl+C in this terminal nor the
/// terminal closing reaches the host.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // SAFETY: the closure runs between fork and exec and makes one call,
    // `setsid`, which is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

/// Connect to the host; when none is running, start one and wait for it.
pub fn connect_or_start(fake: bool) -> Result<Stream, Fail> {
    let name = pipe_name(fake)?;
    match pipe::connect(&name) {
        Ok(stream) => return Ok(stream),
        Err(ConnectError::Absent) => {}
        Err(ConnectError::NotOurs) => {
            return Err(unreachable(
                "a pipe with the host's name exists and belongs to another user",
            ))
        }
        Err(ConnectError::Os(e)) => return Err(unreachable(&e.to_string())),
    }
    // A named host program brings its own engine; this build only needs
    // one when it is the host itself.
    if !fake && !crate::ENGINE_BUILT && HOST_PROGRAM.get().is_none() {
        return Err(Fail::Usage(crate::NO_ENGINE.into()));
    }
    if std::env::var(NO_AUTOSTART_VAR).is_ok_and(|v| v == "1") {
        return Err(unreachable(
            "none is running and starting one is turned off",
        ));
    }
    // A host started from here would refuse to run; say why at once.
    if !fake && matches!(pipe::runs_elevated(), Ok(true)) {
        return Err(unreachable(pipe::ELEVATED));
    }
    start_host(fake).map_err(|e| unreachable(&format!("could not start one: {e}")))?;
    let begun = Instant::now();
    loop {
        match pipe::connect(&name) {
            Ok(stream) => return Ok(stream),
            Err(ConnectError::Absent) if begun.elapsed() < START_WAIT => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(ConnectError::Absent) => {
                return Err(unreachable("it was started and did not come up within 5 s"))
            }
            Err(ConnectError::NotOurs) => {
                return Err(unreachable(
                    "a pipe with the host's name exists and belongs to another user",
                ))
            }
            Err(ConnectError::Os(e)) => return Err(unreachable(&e.to_string())),
        }
    }
}

/// Is a host listening right now? Opens no connection and starts nothing.
pub fn host_is_up(fake: bool) -> Result<bool, Fail> {
    Ok(pipe::exists(&pipe_name(fake)?))
}

/// Why the host gave no result.
struct NoResult {
    /// The code of its error; `None` when no answer came.
    code: Option<i64>,
    message: String,
}

impl From<String> for NoResult {
    fn from(message: String) -> Self {
        Self {
            code: None,
            message,
        }
    }
}

/// Why there is no strict connection.
pub(crate) enum NotStrict {
    /// The host does not say that it is strict enough: the one line for the
    /// person.
    Laxer(String),
    /// The host does not know the task, as after it was started again.
    UnknownTask(String),
    Failed(Fail),
}

/// One conversation with the host.
pub struct Door {
    reader: BufReader<pipe::Reader>,
    writer: pipe::Writer,
    next_id: u64,
    /// What the host said about itself in answer to `deskhawk/hello`.
    pub host: Value,
}

impl Door {
    /// Connect (starting the host when needed) and say who is calling.
    pub fn open(fake: bool, client: &str) -> Result<Self, Fail> {
        Self::over(connect_or_start(fake)?, client)
    }

    /// Connect to a host that is already running, or `None`.
    pub fn existing(fake: bool, client: &str) -> Result<Option<Self>, Fail> {
        match pipe::connect(&pipe_name(fake)?) {
            Ok(stream) => Self::over(stream, client).map(Some),
            Err(ConnectError::Absent) => Ok(None),
            Err(ConnectError::NotOurs) => Err(unreachable(
                "a pipe with the host's name exists and belongs to another user",
            )),
            Err(ConnectError::Os(e)) => Err(unreachable(&e.to_string())),
        }
    }

    pub(crate) fn over(stream: Stream, client: &str) -> Result<Self, Fail> {
        let mut door = Self::on(stream)?;
        door.host = door
            // The command line prints either the text or the JSON, so it
            // takes both from the host; neither costs a model anything here.
            .request(
                "deskhawk/hello",
                json!({ "client": client, "structured": true }),
            )
            .map_err(|e| unreachable(&e))?;
        Ok(door)
    }

    /// Greet as a strict client that needs the rules `needed`, for this task
    /// when it has one. The connection is closed again unless the host says
    /// that all of it holds.
    pub(crate) fn over_strict(
        stream: Stream,
        client: &str,
        needed: &[&str],
        task: Option<&str>,
    ) -> Result<Self, NotStrict> {
        let mut door = Self::on(stream).map_err(NotStrict::Failed)?;
        let mut hello = json!({ "client": client, "structured": true, "strict": true });
        if let Some(task) = task {
            hello["task"] = json!(task);
        }
        door.host = door
            .result_of("deskhawk/hello", hello)
            .map_err(|e| match e.code {
                Some(strict::UNKNOWN_TASK) => NotStrict::UnknownTask(e.message),
                _ => NotStrict::Failed(unreachable(&e.message)),
            })?;
        strict::confirmed(&door.host, needed, task).map_err(NotStrict::Laxer)?;
        Ok(door)
    }

    /// A conversation in which nothing was said yet.
    fn on(stream: Stream) -> Result<Self, Fail> {
        let (reader, writer) = stream.split().map_err(|e| unreachable(&e.to_string()))?;
        Ok(Self {
            reader: BufReader::new(reader),
            writer,
            next_id: 0,
            host: Value::Null,
        })
    }

    /// Send one request and wait for its result. `Err` carries the message
    /// of a protocol error or of a broken connection.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.result_of(method, params).map_err(|e| e.message)
    }

    fn result_of(&mut self, method: &str, params: Value) -> Result<Value, NoResult> {
        self.next_id += 1;
        let id = self.next_id;
        let mut line =
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .map_err(|e| format!("the engine host closed the connection: {e}"))?;
        let mut text = String::new();
        loop {
            text.clear();
            let read = self
                .reader
                .read_line(&mut text)
                .map_err(|e| format!("the engine host's answer could not be read: {e}"))?;
            if read == 0 {
                return Err("the engine host closed the connection".to_string().into());
            }
            let Ok(mut message) = serde_json::from_str::<Value>(&text) else {
                return Err("the engine host sent a line that is not JSON"
                    .to_string()
                    .into());
            };
            if message["id"].as_u64() != Some(id) || message.get("method").is_some() {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(NoResult {
                    code: error["code"].as_i64(),
                    message: plain(error["message"].as_str().unwrap_or("error"), 400),
                });
            }
            return Ok(message["result"].take());
        }
    }

    /// Call a tool and return its result (content, structuredContent,
    /// isError).
    pub fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, Fail> {
        self.call_showing(tool, arguments, None)
    }

    /// Call a tool whose reply lists only the changes `changes` asks for
    /// (the value of `--changes`). Without it the host lists every change.
    pub fn call_showing(
        &mut self,
        tool: &str,
        arguments: Value,
        changes: Option<&str>,
    ) -> Result<Value, Fail> {
        let mut params = json!({ "name": tool, "arguments": arguments });
        if let Some(changes) = changes {
            params["changes"] = json!(changes);
        }
        self.request("tools/call", params)
            .map_err(|e| unreachable(&e))
    }
}

/// What the MCP proxy does with one line from its client.
#[cfg(feature = "mcp")]
#[derive(Debug, PartialEq)]
enum Passage {
    /// Pass it to the host as it is.
    Forward,
    /// Answer it here, and pass nothing on.
    Answer(Value),
    /// Neither: a blank line, a response, a notification it does not pass.
    Drop,
}

/// The methods of MCP the proxy passes on. Nothing else reaches the host
/// through it, so an MCP client cannot use the host's own methods
/// (`deskhawk/shutdown`, the engine's door) or anything added later.
#[cfg(feature = "mcp")]
fn passes(method: &str) -> bool {
    matches!(
        method,
        "initialize"
            | "ping"
            | "server/discover"
            | "subscriptions/listen"
            | "tools/list"
            | "tools/call"
    ) || method.starts_with("notifications/")
}

/// Sort one line from the MCP client.
#[cfg(feature = "mcp")]
fn passage(line: &[u8]) -> Passage {
    use crate::server::{classify, method_not_found, Incoming};

    if line.iter().all(u8::is_ascii_whitespace) {
        return Passage::Drop;
    }
    match classify(line) {
        Incoming::Request { method, .. } | Incoming::Notification { method, .. }
            if passes(&method) =>
        {
            Passage::Forward
        }
        Incoming::Request { id, method, .. } => Passage::Answer(method_not_found(&id, &method)),
        // A broken line gets the error the host would give it.
        Incoming::Invalid(reply) => Passage::Answer(reply),
        Incoming::Notification { .. } | Incoming::Ignore => Passage::Drop,
    }
}

/// Write one whole line to stdout, so lines from two threads never mix.
#[cfg(feature = "mcp")]
fn put_line(line: &[u8]) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(line)?;
    if !line.ends_with(b"\n") {
        out.write_all(b"\n")?;
    }
    out.flush()
}

/// `deskhawk mcp` with the real engine: pass the client's MCP requests to
/// the host and the host's answers to stdout until either side closes. Lines
/// that are not MCP are answered here and never reach the host. Returns the
/// exit code.
#[cfg(feature = "mcp")]
pub fn proxy(fake: bool) -> Result<i32, Fail> {
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use crate::server::{line_too_long, read_line, Line, BYE, MAX_LINE};

    let stream = connect_or_start(fake)?;
    let (mut from_host, mut to_host) = stream.split().map_err(|e| unreachable(&e.to_string()))?;
    if crate::mcp_structured() {
        // The host knows nothing of this process's environment: tell it,
        // and keep its one-line answer out of the client's sight.
        let ask = json!({ "jsonrpc": "2.0", "id": "deskhawk-proxy", "method": "deskhawk/options", "params": { "structured": true } });
        to_host
            .write_all(format!("{ask}\n").as_bytes())
            .map_err(|e| unreachable(&e.to_string()))?;
        let mut byte = [0_u8; 1];
        loop {
            match from_host.read(&mut byte) {
                Ok(1) if byte[0] == b'\n' => break,
                Ok(1) => {}
                _ => return Err(unreachable("it closed the connection")),
            }
        }
    }
    let input_ended = Arc::new(AtomicBool::new(false));
    let ended = input_ended.clone();
    let pump = std::thread::Builder::new()
        .name("deskhawk-stdin".into())
        .spawn(move || {
            let mut stdin = std::io::stdin().lock();
            let mut line = Vec::new();
            loop {
                match read_line(&mut stdin, &mut line, MAX_LINE) {
                    Ok(Line::End) | Err(_) => break,
                    Ok(Line::TooLong(id)) => {
                        let _ = put_line(line_too_long(&id).to_string().as_bytes());
                    }
                    Ok(Line::Ready) => match passage(&line) {
                        Passage::Forward => {
                            line.push(b'\n');
                            if to_host.write_all(&line).is_err() {
                                return;
                            }
                        }
                        Passage::Answer(reply) => {
                            let _ = put_line(reply.to_string().as_bytes());
                        }
                        Passage::Drop => {}
                    },
                }
            }
            // The client has no more to say. A pipe cannot close one
            // direction only, so say so in words; the host then answers
            // what is still in flight and closes its end.
            ended.store(true, Ordering::SeqCst);
            let bye = format!("\n{}\n", json!({ "jsonrpc": "2.0", "method": BYE }));
            let _ = to_host.write_all(bye.as_bytes());
        });
    if pump.is_err() {
        return Err(Fail::Runtime("cannot start the input thread".into()));
    }
    // Whole lines, so an answer the proxy gives itself never lands inside
    // one of the host's.
    let mut from_host = BufReader::new(from_host);
    let mut line = Vec::new();
    loop {
        line.clear();
        match from_host.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if put_line(&line).is_err() {
                    // The client has gone: nothing more to do.
                    return Ok(0);
                }
            }
        }
    }
    if input_ended.load(Ordering::SeqCst) {
        Ok(0)
    } else {
        Err(Fail::Unreachable(
            "the engine host closed the connection".into(),
        ))
    }
}

#[cfg(all(test, feature = "mcp"))]
mod tests {
    use super::*;

    fn line(text: &str) -> Passage {
        passage(text.as_bytes())
    }

    #[test]
    fn the_proxy_passes_mcp_methods_only() {
        for text in [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":"x","method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"server/discover"}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"subscriptions/listen"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"see","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}"#,
        ] {
            assert_eq!(line(text), Passage::Forward, "{text}");
        }
    }

    #[test]
    fn the_hosts_own_methods_are_answered_here_and_never_passed_on() {
        for (text, method) in [
            (
                r#"{"jsonrpc":"2.0","id":1,"method":"deskhawk/shutdown"}"#,
                "deskhawk/shutdown",
            ),
            (
                r#"{"jsonrpc":"2.0","id":2,"method":"deskhawk/hello","params":{"client":"x"}}"#,
                "deskhawk/hello",
            ),
            (
                r#"{"jsonrpc":"2.0","id":3,"method":"deskhawk/desktop","params":{"op":"stop"}}"#,
                "deskhawk/desktop",
            ),
            (
                r#"{"jsonrpc":"2.0","id":4,"method":"deskhawk/options","params":{}}"#,
                "deskhawk/options",
            ),
            (
                r#"{"jsonrpc":"2.0","id":9,"method":"deskhawk/task","params":{"op":"start","excluded":null}}"#,
                "deskhawk/task",
            ),
            (
                r#"{"jsonrpc":"2.0","id":5,"method":"resources/list"}"#,
                "resources/list",
            ),
            (
                r#"{"jsonrpc":"2.0","id":6,"method":"server/other"}"#,
                "server/other",
            ),
            (
                r#"{"jsonrpc":"2.0","id":7,"method":"Tools/call"}"#,
                "Tools/call",
            ),
            (
                r#"{"jsonrpc":"2.0","id":8,"method":"notifications"}"#,
                "notifications",
            ),
        ] {
            match line(text) {
                Passage::Answer(reply) => {
                    assert_eq!(reply["error"]["code"], -32601, "{text}");
                    assert_eq!(
                        reply["error"]["message"],
                        format!("Method not found: {method}")
                    );
                    assert_eq!(
                        reply["id"],
                        serde_json::from_str::<Value>(text).unwrap()["id"]
                    );
                }
                other => panic!("{text}: {other:?}"),
            }
        }
        // Notifications that are not MCP's, such as the host's own goodbye,
        // are dropped: a notification gets no answer.
        assert_eq!(
            line(r#"{"jsonrpc":"2.0","method":"deskhawk/bye"}"#),
            Passage::Drop
        );
        assert_eq!(line(r#"{"jsonrpc":"2.0","method":"exit"}"#), Passage::Drop);
    }

    #[test]
    fn the_hosts_limit_method_is_not_passed_on() {
        // An MCP client has the `limit` tool, whose arguments are checked.
        match line(r#"{"jsonrpc":"2.0","id":1,"method":"deskhawk/limit","params":{"off":true}}"#) {
            Passage::Answer(reply) => assert_eq!(reply["error"]["code"], -32601),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn broken_lines_are_answered_here_and_the_rest_dropped() {
        match line("this is not json") {
            Passage::Answer(reply) => assert_eq!(reply["error"]["code"], -32700),
            other => panic!("{other:?}"),
        }
        match line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":[1]}"#) {
            Passage::Answer(reply) => assert_eq!(reply["error"]["code"], -32602),
            other => panic!("{other:?}"),
        }
        assert_eq!(line(""), Passage::Drop);
        assert_eq!(line("  \r"), Passage::Drop);
        assert_eq!(
            line(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#),
            Passage::Drop
        );
    }
}
