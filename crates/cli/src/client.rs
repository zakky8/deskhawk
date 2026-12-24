//! A door's side of the engine host's pipe: find the host or start it, then
//! talk to it.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::format::plain;
use crate::pipe::{self, ConnectError, Stream};
use crate::Fail;

/// Replaces the part of the pipe name after `deskhawk-`.
pub const PIPE_VAR: &str = "DESKHAWK_PIPE";
/// The same for a host that a door starts, as an option of `serve`. It is
/// between the two and not in the help.
pub const PIPE_OPTION: &str = "--pipe-name";
/// Set to 1 to never start a host from a door.
pub const NO_AUTOSTART_VAR: &str = "DESKHAWK_NO_AUTOSTART";
/// How long a door waits for a host it has just started.
const START_WAIT: Duration = Duration::from_secs(5);
/// The longest line that a command or a program with a `Door` takes from a
/// host, so that one without end cannot fill the memory. It is far above the
/// longest real one: a picture has at most 2048 pixels on a side, and a list
/// at most 2000 controls, whose texts have limits of their own.
const MAX_ANSWER: usize = 512 * 1024 * 1024;
/// The same for a few words about the host itself.
const MAX_WORD: usize = crate::server::MAX_LINE;
/// The same for a line that the MCP door passes on. The longest real one is
/// the answer to `look`: 2048 by 2048 pixels of three bytes that cannot be
/// packed are 17 million letters in base64. Texts are cut short there.
#[cfg(feature = "mcp")]
const MAX_PASSED: usize = 64 * 1024 * 1024;

/// The program whose `serve` command is the engine host, when it is not
/// this program.
static HOST_PROGRAM: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Name the program to start as the engine host. The first call wins.
pub fn set_host_program(program: std::path::PathBuf) {
    let _ = HOST_PROGRAM.set(program);
}

/// The part of the pipe name that the person chose with the variable. One
/// that cannot be part of a name is a mistake in how the command was written.
pub fn chosen_suffix() -> Result<Option<String>, Fail> {
    let Some(v) = std::env::var(PIPE_VAR).ok().filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    check_suffix(PIPE_VAR, &v)?;
    Ok(Some(v))
}

/// Can `suffix`, given with `source`, be part of a pipe's name?
fn check_suffix(source: &str, suffix: &str) -> Result<(), Fail> {
    let ok = (1..=128).contains(&suffix.len())
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !ok {
        return Err(Fail::Usage(format!(
            "{source} must be 1 to 128 letters, digits, dots, dashes or underscores"
        )));
    }
    Ok(())
}

/// The full name of the host's pipe. The fake desktop gets a name of its
/// own, so a fake host can never be mistaken for the real one.
pub fn pipe_name(fake: bool) -> Result<String, Fail> {
    let suffix = match chosen_suffix()? {
        Some(chosen) => chosen,
        None => own_suffix(fake).map_err(|e| no_name(&e))?,
    };
    pipe::name_for(&suffix).map_err(|e| no_name(&e))
}

/// The full name of the pipe for the host that this process is about to be:
/// `told` with the option, else the name that a door here would look for.
///
/// From here on the variable is gone from this process. Every program that
/// the host opens gets the host's variables, and in a terminal among them
/// `deskhawk --fake` would come to this host and act on the real desktop.
/// Call it before another thread runs.
pub fn take_host_name(fake: bool, told: Option<&str>) -> Result<String, Fail> {
    let name = match told {
        Some(suffix) => {
            check_suffix(PIPE_OPTION, suffix)?;
            pipe::name_for(suffix).map_err(|e| no_name(&e))?
        }
        None => pipe_name(fake)?,
    };
    std::env::remove_var(PIPE_VAR);
    Ok(name)
}

/// The pipes other than `own` where a host of this user can listen, for
/// `deskhawk stop`, and a failure for each folder that could not be looked
/// at. Only a host that an older version or another state of the system put
/// elsewhere is found here; no other command looks for one.
#[cfg(unix)]
pub fn other_places(fake: bool, own: Option<&str>) -> Result<(Vec<String>, Vec<Fail>), Fail> {
    let places = pipe::other_places(chosen_suffix()?.as_deref(), fake, own);
    let failed = places.failed.iter().map(|(folder, e)| {
        if not_permitted(e) {
            blocked(&format!("a look into {}", folder.display()), e)
        } else {
            unreachable(&format!("{}: {e}", folder.display()))
        }
    });
    Ok((places.names, failed.collect()))
}

/// On Windows the pipe's name comes from nothing that differs between two
/// programs of a session, so there is no other place.
#[cfg(windows)]
pub fn other_places(_fake: bool, _own: Option<&str>) -> Result<(Vec<String>, Vec<Fail>), Fail> {
    Ok((Vec::new(), Vec::new()))
}

/// The variable part of the default pipe name.
#[cfg(unix)]
fn own_suffix(fake: bool) -> std::io::Result<String> {
    pipe::default_suffix(fake)
}

/// The variable part of the default pipe name.
#[cfg(windows)]
fn own_suffix(fake: bool) -> std::io::Result<String> {
    let own = pipe::default_suffix()?;
    Ok(if fake { format!("fake-{own}") } else { own })
}

/// The pipe's name could not be worked out.
fn no_name(e: &std::io::Error) -> Fail {
    if not_permitted(e) {
        return blocked("it", e);
    }
    Fail::Unreachable(format!("cannot work out the engine host's pipe name: {e}"))
}

fn unreachable(why: &str) -> Fail {
    Fail::Unreachable(format!(
        "cannot reach the engine host ({why}). Run `deskhawk serve` in a normal terminal, leave it open, and try again."
    ))
}

/// Did the system itself refuse? On macOS and Linux the socket and its
/// folder are this user's own, so no file permission stands in the way: a
/// refusal comes from a layer around this program, such as the sandbox an
/// agent program runs its commands in. An error that DeskHawk made itself
/// has no code of the system and does not count.
fn not_permitted(e: &std::io::Error) -> bool {
    cfg!(unix) && e.kind() == std::io::ErrorKind::PermissionDenied && e.raw_os_error().is_some()
}

/// The failure for that: starting a host cannot help, and DeskHawk offers no
/// other way in.
fn blocked(what: &str, e: &std::io::Error) -> Fail {
    Fail::Unreachable(format!(
        "cannot reach the engine host: the system does not permit {what} ({e}). A sandbox around this command usually does that, and `deskhawk serve` does not help. Ask the person to let this command run outside the sandbox, or to allow it in the settings of the program that runs it. Do not try another way around it."
    ))
}

/// A connection to the pipe `name` failed in the system.
fn cannot_connect(name: &str, e: &std::io::Error) -> Fail {
    if not_permitted(e) {
        blocked(&format!("a connection to {name}"), e)
    } else {
        unreachable(&e.to_string())
    }
}

/// Start `deskhawk serve` as a process of its own, with no share in this
/// program's input or output. `name` is the pipe that the door waits on.
fn start_host(fake: bool, name: &str) -> std::io::Result<()> {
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
    tell_name(&mut command, name);
    detach(&mut command);
    // The handle is dropped; the host runs on and ends by itself when idle.
    command.spawn().map(|_| ())
}

/// Tell a host that neither variable names a pipe for which one its door
/// waits on. By itself it would look for a host that runs, as the door did a
/// moment before, and could come to another name. An argument and not the
/// variable: that one would go on to what the host opens.
#[cfg(unix)]
fn tell_name(command: &mut Command, name: &str) {
    let chosen = std::env::var_os(PIPE_VAR).is_some_and(|v| !v.is_empty());
    if !chosen && pipe::told_session().is_none() {
        if let Some(suffix) = pipe::suffix_of(name) {
            command.args([PIPE_OPTION, suffix]);
        }
    }
}

/// On Windows the name depends on nothing that can change in between.
#[cfg(windows)]
fn tell_name(_command: &mut Command, _name: &str) {}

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
#[cfg(feature = "mcp")]
pub fn connect_or_start(fake: bool) -> Result<Stream, Fail> {
    reach_at(fake, &pipe_name(fake)?)
}

/// The same for the host on the pipe `name`.
fn reach_at(fake: bool, name: &str) -> Result<Stream, Fail> {
    match pipe::connect(name) {
        Ok(stream) => return Ok(stream),
        Err(ConnectError::Absent) => {}
        Err(ConnectError::NotOurs) => {
            return Err(unreachable(
                "a pipe with the host's name exists and belongs to another user",
            ))
        }
        Err(ConnectError::Os(e)) => return Err(cannot_connect(name, &e)),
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
    start_host(fake, name).map_err(|e| unreachable(&format!("could not start one: {e}")))?;
    let begun = Instant::now();
    loop {
        match pipe::connect(name) {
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
            Err(ConnectError::Os(e)) => return Err(cannot_connect(name, &e)),
        }
    }
}

/// One conversation with the host.
pub struct Door {
    reader: BufReader<pipe::Reader>,
    writer: pipe::Writer,
    next_id: u64,
    /// What the host said about itself in answer to `deskhawk/hello`.
    pub host: Value,
    /// The name of the pipe that the host was reached on; empty for a
    /// connection that was made elsewhere.
    pub place: String,
}

impl Door {
    /// Connect (starting the host when needed) and say who is calling.
    pub fn open(fake: bool, client: &str) -> Result<Self, Fail> {
        Self::open_at(fake, client, pipe_name(fake)?)
    }

    /// The same with the host on the pipe `place`, whichever name this
    /// process would work out now.
    pub fn open_at(fake: bool, client: &str, place: String) -> Result<Self, Fail> {
        let mut door = Self::over(reach_at(fake, &place)?, client)?;
        door.place = place;
        Ok(door)
    }

    /// Connect to a host that is already running, or `None`.
    pub fn existing(fake: bool, client: &str) -> Result<Option<Self>, Fail> {
        Self::existing_at(client, &pipe_name(fake)?)
    }

    /// The same for the host on the pipe `place`.
    pub fn existing_at(client: &str, place: &str) -> Result<Option<Self>, Fail> {
        Self::met(pipe::connect(place), client, place)
    }

    /// The same for one of [`other_places`]. What is not this user's there
    /// is nothing that a command would use, so it counts as nobody.
    pub fn existing_elsewhere(client: &str, place: &str) -> Result<Option<Self>, Fail> {
        match pipe::connect(place) {
            Err(ConnectError::NotOurs) => Ok(None),
            met => Self::met(met, client, place),
        }
    }

    fn met(
        met: Result<Stream, ConnectError>,
        client: &str,
        place: &str,
    ) -> Result<Option<Self>, Fail> {
        match met {
            Ok(stream) => {
                let mut door = Self::over(stream, client)?;
                door.place = place.to_string();
                Ok(Some(door))
            }
            Err(ConnectError::Absent) => Ok(None),
            Err(ConnectError::NotOurs) => Err(unreachable(
                "a pipe with the host's name exists and belongs to another user",
            )),
            Err(ConnectError::Os(e)) => Err(cannot_connect(place, &e)),
        }
    }

    pub(crate) fn over(stream: Stream, client: &str) -> Result<Self, Fail> {
        let (reader, writer) = stream.split().map_err(|e| unreachable(&e.to_string()))?;
        let mut door = Self {
            reader: BufReader::new(reader),
            writer,
            next_id: 0,
            host: Value::Null,
            place: String::new(),
        };
        door.host = door
            // The command line prints either the text or the JSON, so it
            // takes both from the host; neither costs a model anything here.
            .request_up_to(
                MAX_WORD,
                "deskhawk/hello",
                json!({ "client": client, "structured": true }),
            )
            .map_err(|e| unreachable(&e))?;
        Ok(door)
    }

    /// Tell the host to stop, and return its result when that says that the
    /// engine is stopped. Every version gives its state there. Any other
    /// answer is a failure, like none at all: whoever gave it, no engine is
    /// known to have stopped.
    pub fn stop(&mut self, reason: &str) -> Result<Value, Fail> {
        let mut arguments = json!({ "stop": true });
        if !reason.is_empty() {
            arguments["reason"] = json!(reason);
        }
        let params = json!({ "name": "status", "arguments": arguments });
        let result = self
            .request_up_to(MAX_WORD, "tools/call", params)
            .map_err(|e| unreachable(&e))?;
        let no_error = matches!(result.get("isError"), None | Some(Value::Bool(false)));
        if no_error && result["structuredContent"]["state"] == "stopped" {
            return Ok(result);
        }
        Err(Fail::Unreachable(format!(
            "the program on {} did not answer that its engine is stopped",
            self.place
        )))
    }

    /// Send one request and wait for its result. `Err` carries the message
    /// of a protocol error or of a broken connection.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.request_up_to(MAX_ANSWER, method, params)
    }

    /// The same, where no line of the host may be longer than `max` bytes.
    fn request_up_to(&mut self, max: usize, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let mut line =
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .map_err(|e| format!("the engine host closed the connection: {e}"))?;
        let mut text = Vec::new();
        loop {
            host_line(&mut self.reader, &mut text, max).map_err(|e| e.to_string())?;
            let Ok(mut message) = serde_json::from_slice::<Value>(&text) else {
                return Err("the engine host sent a line that is not JSON".into());
            };
            if message["id"].as_u64() != Some(id) || message.get("method").is_some() {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(plain(error["message"].as_str().unwrap_or("error"), 400));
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

/// Why there is no line from a host.
enum NoLine {
    Closed,
    Broken(std::io::Error),
    /// It has more bytes than this.
    TooLong(usize),
}

impl std::fmt::Display for NoLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => f.write_str("the engine host closed the connection"),
            Self::Broken(e) => write!(f, "the engine host's answer could not be read: {e}"),
            Self::TooLong(max) => {
                write!(f, "the engine host sent a line of more than {max} bytes")
            }
        }
    }
}

/// Read the next line of a host into `line`, with its line feed. No more
/// than `max` bytes are taken, the line feed among them.
fn host_line(from: &mut impl BufRead, line: &mut Vec<u8>, max: usize) -> Result<(), NoLine> {
    line.clear();
    let read = from
        .take(max as u64)
        .read_until(b'\n', line)
        .map_err(NoLine::Broken)?;
    match read {
        0 => Err(NoLine::Closed),
        _ if read == max && !line.ends_with(b"\n") => Err(NoLine::TooLong(max)),
        _ => Ok(()),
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use crate::server::{line_too_long, read_line, Line, BYE, MAX_LINE};

    let stream = connect_or_start(fake)?;
    let (from_host, mut to_host) = stream.split().map_err(|e| unreachable(&e.to_string()))?;
    let mut from_host = BufReader::new(from_host);
    let mut line = Vec::new();
    if crate::mcp_structured() {
        // The host knows nothing of this process's environment: tell it,
        // and keep its one-line answer out of the client's sight.
        let ask = json!({ "jsonrpc": "2.0", "id": "deskhawk-proxy", "method": "deskhawk/options", "params": { "structured": true } });
        to_host
            .write_all(format!("{ask}\n").as_bytes())
            .map_err(|e| unreachable(&e.to_string()))?;
        host_line(&mut from_host, &mut line, MAX_WORD).map_err(|e| unreachable(&e.to_string()))?;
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
    loop {
        match host_line(&mut from_host, &mut line, MAX_PASSED) {
            Err(NoLine::Closed | NoLine::Broken(_)) => break,
            // Nothing of it was passed on, and what follows is its rest.
            Err(e @ NoLine::TooLong(_)) => return Err(Fail::Unreachable(e.to_string())),
            Ok(()) => {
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

#[cfg(all(test, unix))]
mod refusal_tests {
    use super::*;

    fn text_of(fail: Fail) -> String {
        match fail {
            Fail::Unreachable(text) => text,
            _ => panic!("not the failure of a host that cannot be reached"),
        }
    }

    #[test]
    fn a_connection_that_the_system_refuses_is_not_answered_with_serve() {
        let name = "/run/user/1000/deskhawk-1000/session-7.sock";
        for code in [libc::EPERM, libc::EACCES] {
            let e = std::io::Error::from_raw_os_error(code);
            let text = text_of(cannot_connect(name, &e));
            assert!(
                text.starts_with(&format!(
                    "cannot reach the engine host: the system does not permit a connection to {name} ("
                )),
                "{text}"
            );
            assert!(text.contains("A sandbox around this command usually does that"));
            assert!(text.contains("`deskhawk serve` does not help"));
            assert!(text.ends_with("Do not try another way around it."));
            assert!(!text.contains("Run `deskhawk serve`"), "{text}");

            // The same when the name could not even be worked out.
            let text = text_of(no_name(&e));
            assert!(
                text.starts_with("cannot reach the engine host: the system does not permit it ("),
                "{text}"
            );
        }
    }

    #[test]
    fn every_other_failure_keeps_its_own_advice() {
        let reset = std::io::Error::from_raw_os_error(libc::ECONNRESET);
        let text = text_of(cannot_connect("/tmp/deskhawk-1/main.sock", &reset));
        assert!(text.starts_with("cannot reach the engine host ("), "{text}");
        assert!(text.contains("Run `deskhawk serve` in a normal terminal"));
        assert!(!text.contains("sandbox"));

        // A refusal that DeskHawk made itself is not the system's: a socket
        // folder that is open to others is no sandbox.
        let own = std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "/tmp/deskhawk-1 is not a private folder of this user",
        );
        assert!(!not_permitted(&own));
        assert_eq!(
            text_of(no_name(&own)),
            "cannot work out the engine host's pipe name: /tmp/deskhawk-1 is not a private folder of this user"
        );
        let full = std::io::Error::from_raw_os_error(libc::ENOSPC);
        assert!(
            text_of(no_name(&full)).starts_with("cannot work out the engine host's pipe name: ")
        );
    }
}

#[cfg(all(test, unix))]
mod elsewhere {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// What is not this user's is an error at the place that a command would
    /// use, and nobody in the other folders that only a stop asks.
    #[test]
    fn what_is_not_this_users_counts_as_nobody_in_another_folder() {
        let dir = std::env::temp_dir().join(format!("deskhawk-foreign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let socket = dir.join("main.sock");
        let host = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        host.set_nonblocking(true).unwrap();
        let place = socket.to_str().unwrap();
        assert!(matches!(Door::existing_elsewhere("test", place), Ok(None)));
        assert!(matches!(
            Door::existing_at("test", place),
            Err(Fail::Unreachable(_))
        ));
        assert!(host.accept().is_err(), "nothing was sent there");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod long_lines {
    use super::*;

    /// A program that sends one line without end must not fill the memory,
    /// and a real picture must still get through.
    #[test]
    fn a_line_from_a_host_has_a_limit_that_fits_what_it_is() {
        let name = pipe::name_for(&format!("test-long-{}", std::process::id())).unwrap();
        let mut listener = pipe::Listener::bind(&name).unwrap();
        let long = "x".repeat(MAX_WORD + 1024);
        let host = std::thread::spawn(move || {
            // The first client gets the long line at once, the second one
            // only after it was greeted.
            for greets in [false, true] {
                let stream = listener.accept(20_000).unwrap().expect("a client");
                let (reader, mut writer) = stream.split().unwrap();
                for line in BufReader::new(reader).lines().map_while(Result::ok) {
                    let ask: Value = serde_json::from_str(&line).unwrap();
                    let hello = ask["method"] == "deskhawk/hello";
                    let result = if hello && greets { "" } else { long.as_str() };
                    let reply = json!({ "jsonrpc": "2.0", "id": ask["id"], "result": result });
                    let _ = writer.write_all(format!("{reply}\n").as_bytes());
                }
            }
        });
        let Err(Fail::Unreachable(why)) = Door::existing_at("test", &name) else {
            panic!("a greeting of {MAX_WORD} bytes and more was taken");
        };
        let says = format!("sent a line of more than {MAX_WORD} bytes");
        assert!(why.contains(&says), "{why}");

        let mut door = Door::existing_at("test", &name).ok().flatten().unwrap();
        let picture = door.request("look", json!({})).unwrap();
        assert_eq!(picture.as_str().unwrap().len(), MAX_WORD + 1024);
        let Err(Fail::Unreachable(why)) = door.stop("") else {
            panic!("an answer to a stop of {MAX_WORD} bytes and more was taken");
        };
        assert!(why.contains(&says), "{why}");
        drop(door);
        host.join().unwrap();
    }
}

#[cfg(all(test, feature = "mcp"))]
mod long_lines_to_mcp {
    use super::*;

    const THIS: &str =
        "client::long_lines_to_mcp::the_mcp_door_takes_a_picture_and_no_endless_line";
    /// Set in the process that is the door.
    const AGAIN: &str = "DESKHAWK_TEST_MCP_DOOR";

    /// `deskhawk mcp` in a process of its own, because it reads that
    /// process's input and variables, in front of a stand-in for a host.
    #[test]
    fn the_mcp_door_takes_a_picture_and_no_endless_line() {
        if std::env::var_os(AGAIN).is_some() {
            let code = match proxy(true) {
                Ok(code) => code,
                Err(Fail::Unreachable(why)) => {
                    eprintln!("{why}");
                    3
                }
                Err(_) => 9,
            };
            std::process::exit(code);
        }
        // The largest picture there is, when it cannot be packed.
        let side = crate::tools::LOOK_PX_CAP as usize;
        let data = "A".repeat((side * side * 3 + side + 1024).div_ceil(3) * 4);
        let content = json!([{ "type": "image", "data": data, "mimeType": "image/png" }]);
        let picture =
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "content": content } }).to_string();

        // With the variable, the first line of the host answers the door.
        for (structured, max) in [("0", MAX_PASSED), ("1", MAX_WORD)] {
            let suffix = format!("test-mcp-long-{structured}-{}", std::process::id());
            let mut listener = pipe::Listener::bind(&pipe::name_for(&suffix).unwrap()).unwrap();
            let mut door = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", THIS, "--nocapture"])
                .env(AGAIN, "1")
                .env(PIPE_VAR, &suffix)
                .env(NO_AUTOSTART_VAR, "1")
                .env(crate::MCP_STRUCTURED_VAR, structured)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let (ended, wait) = std::sync::mpsc::channel::<()>();
            let first = (structured == "0").then(|| format!("{picture}\n"));
            let host = std::thread::spawn(move || {
                let stream = listener.accept(20_000).unwrap().expect("the door");
                let (_reader, mut writer) = stream.split().unwrap();
                if let Some(first) = first {
                    writer.write_all(first.as_bytes()).unwrap();
                }
                // Half as much again as the door may take, and no line feed.
                let part = vec![b'x'; 1024 * 1024];
                for _ in 0..max / part.len() * 3 / 2 {
                    if writer.write_all(&part).is_err() {
                        break;
                    }
                }
                // The connection stays open: only the limit can end the door.
                let _ = wait.recv_timeout(Duration::from_secs(60));
            });
            let mut stdout = door.stdout.take().unwrap();
            let said = std::thread::spawn(move || {
                let mut said = Vec::new();
                let _ = stdout.read_to_end(&mut said);
                said
            });
            let begun = Instant::now();
            let code = loop {
                if let Some(status) = door.try_wait().unwrap() {
                    break status.code();
                }
                if begun.elapsed() > Duration::from_secs(40) {
                    // This test's own child, through its handle.
                    let _ = door.kill();
                    let _ = door.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            let _ = ended.send(());
            host.join().unwrap();
            assert_eq!(code, Some(3), "the door did not give up by itself");
            let mut why = String::new();
            door.stderr
                .take()
                .unwrap()
                .read_to_string(&mut why)
                .unwrap();
            let says = format!("the engine host sent a line of more than {max} bytes");
            assert!(why.contains(&says), "{why}");
            // The picture came through whole, and nothing of the long line.
            let said = String::from_utf8(said.join().unwrap()).unwrap();
            assert_eq!(said.contains(&picture), structured == "0");
            assert!(!said.contains("xxxx"), "a part of the long line");
        }
    }
}

#[cfg(all(test, unix))]
mod host_name {
    use super::*;

    /// In a process of its own, because the variables belong to the whole
    /// process.
    #[test]
    fn what_a_host_opens_is_not_told_the_hosts_name() {
        const AGAIN: &str = "DESKHAWK_TEST_HOST_NAME";
        if std::env::var_os(AGAIN).is_none() {
            let done = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "client::host_name::what_a_host_opens_is_not_told_the_hosts_name",
                ])
                .env(AGAIN, "1")
                .env(PIPE_VAR, "chosen")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&done.stdout);
            assert!(done.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        // A name that cannot be used is a mistake, and leaves all as it was.
        for bad in ["", "a/b", "a b", &"x".repeat(129)] {
            let Err(Fail::Usage(why)) = take_host_name(true, Some(bad)) else {
                panic!("{bad:?} was taken");
            };
            assert!(why.starts_with("--pipe-name must be 1 to 128 "), "{why}");
        }
        let told = take_host_name(true, Some("told")).ok().unwrap();
        assert!(told.ends_with("/told.sock"), "{told}");

        // The variable takes the same names, for a host and for a door.
        for bad in ["a/b", "../main", "a b", &"x".repeat(129)] {
            std::env::set_var(PIPE_VAR, bad);
            for refused in [take_host_name(true, None), pipe_name(true)] {
                let Err(Fail::Usage(why)) = refused else {
                    panic!("{bad:?} was taken");
                };
                assert!(why.starts_with("DESKHAWK_PIPE must be 1 to 128 "), "{why}");
            }
        }

        std::env::set_var(PIPE_VAR, "chosen");
        let chosen = take_host_name(true, None).ok().unwrap();
        assert!(chosen.ends_with("/chosen.sock"), "{chosen}");
        let opened = Command::new("env").output().unwrap();
        let variables = String::from_utf8_lossy(&opened.stdout);
        assert!(variables.contains(AGAIN), "{variables}");
        assert!(!variables.contains(PIPE_VAR), "{variables}");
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
