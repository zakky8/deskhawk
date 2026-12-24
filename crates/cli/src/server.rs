//! The conversation between a door and the engine: newline-delimited
//! JSON-RPC 2.0, written by hand.
//!
//! The commands speak it to the engine host over the host's pipe: they say
//! who they are with `deskhawk/hello` and then make `tools/call` requests.
//! Nobody else sees that conversation.
//!
//! With the `mcp` feature, which is on by default, the same loop is also an
//! MCP server, on stdio and (through `deskhawk mcp`, a proxy) on the pipe. It then speaks both eras
//! of that protocol, as the 2026-07-28 revision describes for a "dual-era"
//! server:
//!
//! * **Handshake revisions** (`2025-06-18`, `2025-11-25`): the client opens
//!   with `initialize`; later requests carry no version.
//! * **Per-request revision** (`2026-07-28`): there is no handshake. Every
//!   request names its version in `params._meta`, `server/discover` reports
//!   what the server supports, and every result carries `resultType`.
//!
//! A reader thread parses lines and answers what needs no engine (broken
//! lines, `ping`, cancellations). One worker runs every other request in the
//! order it arrived. A `stop` of an MCP client takes effect in the reader, so
//! it never waits behind a long call. What may wait for the worker is
//! limited in number and size. The output carries JSON-RPC lines and nothing
//! else.

use std::collections::HashSet;
use std::io::{BufRead, ErrorKind, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use deskhawk_core::AppsReply;
#[cfg(feature = "mcp")]
use deskhawk_core::Desktop;
use serde_json::{json, Value};

use crate::confirm::for_caller;
use crate::format::plain;
use crate::presence::acting_as;
use crate::strict;
#[cfg(feature = "mcp")]
use crate::tools;
use crate::tools::{ChangeView, CursorSlot, Session};

/// Revisions without a handshake, newest first.
#[cfg(feature = "mcp")]
pub const MODERN_VERSIONS: [&str; 1] = ["2026-07-28"];
/// Revisions that open with `initialize`, newest first.
#[cfg(feature = "mcp")]
pub const LEGACY_VERSIONS: [&str; 2] = ["2025-11-25", "2025-06-18"];

#[cfg(feature = "mcp")]
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
#[cfg(feature = "mcp")]
const META_CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
#[cfg(feature = "mcp")]
const META_CLIENT_INFO: &str = "io.modelcontextprotocol/clientInfo";
#[cfg(feature = "mcp")]
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";
#[cfg(feature = "mcp")]
const META_SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
/// `deskhawk/shutdown` was refused: the host stays up.
const SHUTDOWN_REFUSED: i64 = -32000;
/// The request was not taken, or not run; it can be sent again. A code of
/// DeskHawk's own, so it lies outside the range that JSON-RPC and MCP
/// reserve (-32768 to -32000).
const NOT_RUN: i64 = -31010;
/// `UnsupportedProtocolVersion` of the 2026-07-28 revision.
#[cfg(feature = "mcp")]
const UNSUPPORTED_VERSION: i64 = -32022;

/// How long a client may keep `server/discover` and `tools/list`: both are
/// fixed for the life of the process.
#[cfg(feature = "mcp")]
const CACHE_TTL_MS: u64 = 300_000;
/// Longest line accepted, so a broken client cannot fill memory.
pub(crate) const MAX_LINE: usize = 4 * 1024 * 1024;
/// Most requests of one connection that wait for their turn, and most bytes
/// their lines have together.
const MAX_WAITING: usize = 64;
const MAX_WAITING_BYTES: usize = 4 * 1024 * 1024;
/// Requests to stop that still wait beyond these, each of a short line.
const STOPS_BEYOND: usize = 16;
const SHORT_LINE: usize = 4096;
/// Most `subscriptions/listen` requests open on one connection.
#[cfg(feature = "mcp")]
const MAX_SUBSCRIPTIONS: usize = 16;

#[cfg(feature = "mcp")]
fn supported() -> Vec<&'static str> {
    MODERN_VERSIONS
        .iter()
        .chain(LEGACY_VERSIONS.iter())
        .copied()
        .collect()
}

#[cfg(feature = "mcp")]
fn server_info() -> Value {
    json!({ "name": "deskhawk", "title": "DeskHawk", "version": env!("CARGO_PKG_VERSION") })
}

fn result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// An error reply. `id` is null when it could not be read, and the reply then
/// has none: JSON-RPC itself writes null there, but the schemas of MCP allow
/// only a string or an integer.
fn error(id: &Value, code: i64, message: impl Into<String>, data: Option<Value>) -> Value {
    let mut e = json!({ "code": code, "message": message.into() });
    if let Some(d) = data {
        e["data"] = d;
    }
    let mut reply = json!({ "jsonrpc": "2.0", "error": e });
    if !id.is_null() {
        reply["id"] = id.clone();
    }
    reply
}

/// The reply to a request for a method this side does not serve.
pub(crate) fn method_not_found(id: &Value, method: &str) -> Value {
    error(
        id,
        METHOD_NOT_FOUND,
        format!("Method not found: {}", plain(method, 80)),
        None,
    )
}

fn debug(text: impl FnOnce() -> String) {
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("DESKHAWK_DEBUG").is_some()) {
        crate::warn(&text());
    }
}

// ------------------------------------------------------------------ parsing

/// One line from the client, sorted.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    /// Not a usable message: answer with this error.
    Invalid(Value),
    /// A response or the like. This server never asks the client anything,
    /// so there is nothing to do with it.
    Ignore,
}

/// Can this be the id of a request? MCP takes a string or an integer. A
/// number that had more digits than were kept when it was read is none: the
/// answer has to carry the same id.
fn is_id(id: &Value) -> bool {
    const EXACT: f64 = 9_007_199_254_740_992.0; // 2^53
    match id {
        Value::String(_) => true,
        Value::Number(n) => {
            n.is_i64()
                || n.is_u64()
                || n.as_f64()
                    .is_some_and(|f| f.fract() == 0.0 && f.abs() < EXACT)
        }
        _ => false,
    }
}

pub fn classify(line: &[u8]) -> Incoming {
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        let mut finder = IdFinder::default();
        finder.feed(line);
        return Incoming::Invalid(error(
            &finder.id(),
            PARSE_ERROR,
            "Parse error: the line is not valid JSON",
            None,
        ));
    };
    let Value::Object(mut msg) = value else {
        return Incoming::Invalid(error(
            &Value::Null,
            INVALID_REQUEST,
            "Invalid Request: expected one JSON object per line (batches are not supported)",
            None,
        ));
    };
    let id = msg.remove("id");
    let usable_id = id.as_ref().is_some_and(is_id);
    let reply_id = if usable_id {
        id.clone().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Incoming::Invalid(error(
            &reply_id,
            INVALID_REQUEST,
            "Invalid Request: \"jsonrpc\" must be \"2.0\"",
            None,
        ));
    }
    let method = match msg.remove("method") {
        Some(Value::String(m)) => m,
        Some(_) => {
            return Incoming::Invalid(error(
                &reply_id,
                INVALID_REQUEST,
                "Invalid Request: \"method\" must be a string",
                None,
            ))
        }
        None if msg.contains_key("result") || msg.contains_key("error") => return Incoming::Ignore,
        None => {
            return Incoming::Invalid(error(
                &reply_id,
                INVALID_REQUEST,
                "Invalid Request: no \"method\"",
                None,
            ))
        }
    };
    let params = msg.remove("params").unwrap_or(Value::Null);
    match id {
        None => Incoming::Notification { method, params },
        Some(id) if usable_id => {
            if params.is_null() || params.is_object() {
                Incoming::Request { id, method, params }
            } else {
                Incoming::Invalid(error(
                    &id,
                    INVALID_PARAMS,
                    "Invalid params: \"params\" must be an object",
                    None,
                ))
            }
        }
        Some(_) => Incoming::Invalid(error(
            &Value::Null,
            INVALID_REQUEST,
            "Invalid Request: \"id\" must be a string or an integer",
            None,
        )),
    }
}

/// Finds the id of a message that is too long to keep or cannot be read, as
/// its bytes go by, so that its sender gets an answer it can tell apart.
/// Only a member of the outermost object counts: what a tool is given can
/// have an `id` of its own.
#[derive(Default)]
struct IdFinder {
    /// How many objects and lists are open.
    depth: usize,
    in_string: bool,
    escaped: bool,
    /// How many outermost values have begun.
    values: usize,
    /// The start of the outermost member that is being read.
    member: Vec<u8>,
    id: Value,
}

impl IdFinder {
    /// The longest member that is looked at.
    const LONGEST: usize = 1024;

    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.in_string {
                match b {
                    _ if self.escaped => self.escaped = false,
                    b'\\' => self.escaped = true,
                    b'"' => self.in_string = false,
                    _ => {}
                }
            } else {
                match b {
                    b'"' => self.in_string = true,
                    b'{' | b'[' => {
                        self.depth += 1;
                        if self.depth == 1 {
                            self.values += 1;
                            self.member.clear();
                            continue;
                        }
                    }
                    b'}' | b']' if self.depth == 1 => {
                        self.depth = 0;
                        self.member_read();
                        continue;
                    }
                    b'}' | b']' => self.depth = self.depth.saturating_sub(1),
                    b',' if self.depth == 1 => {
                        self.member_read();
                        continue;
                    }
                    _ => {}
                }
            }
            if self.member.len() <= Self::LONGEST {
                self.member.push(b);
            }
        }
    }

    fn member_read(&mut self) {
        if self.member.len() <= Self::LONGEST {
            let object = [b"{", self.member.as_slice(), b"}"].concat();
            if let Ok(mut read) = serde_json::from_slice::<Value>(&object) {
                if let Some(id) = read.get_mut("id").filter(|id| is_id(id)) {
                    self.id = id.take();
                }
            }
        }
        self.member.clear();
    }

    /// The id, or null when there is none that can be used or the bytes were
    /// not one whole message.
    fn id(self) -> Value {
        if self.depth == 0 && self.values == 1 {
            self.id
        } else {
            Value::Null
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Ready,
    /// With the id of the message, or null.
    TooLong(Value),
    End,
}

/// Read up to the next line feed into `line`, without the line feed. A line
/// longer than `max` is dropped whole and reported as [`Line::TooLong`].
pub(crate) fn read_line<R: BufRead>(
    input: &mut R,
    line: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<Line> {
    line.clear();
    let mut too_long: Option<IdFinder> = None;
    let mut any = false;
    loop {
        let buf = match input.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if buf.is_empty() {
            return Ok(match (too_long, any) {
                (Some(finder), _) => Line::TooLong(finder.id()),
                (None, true) => Line::Ready,
                (None, false) => Line::End,
            });
        }
        any = true;
        let (chunk, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(at) => (&buf[..at], true),
            None => (buf, false),
        };
        if let Some(finder) = &mut too_long {
            finder.feed(chunk);
        } else if line.len() + chunk.len() > max {
            let finder = too_long.insert(IdFinder::default());
            finder.feed(line);
            finder.feed(chunk);
            line.clear();
        } else {
            line.extend_from_slice(chunk);
        }
        let used = chunk.len() + usize::from(done);
        input.consume(used);
        if done {
            return Ok(match too_long {
                Some(finder) => Line::TooLong(finder.id()),
                None => Line::Ready,
            });
        }
    }
}

// ----------------------------------------------------------------- protocol

#[cfg(feature = "mcp")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Era {
    /// A handshake revision: plain results.
    Legacy,
    /// The per-request revision: results carry `resultType` and the server's
    /// name.
    Modern,
}

/// True when the request names a per-request revision this server serves.
#[cfg(feature = "mcp")]
fn declares_modern(params: &Value) -> bool {
    params
        .get("_meta")
        .and_then(|m| m.get(META_VERSION))
        .and_then(Value::as_str)
        .is_some_and(|v| MODERN_VERSIONS.contains(&v))
}

/// A `ping` that is answered at once: it needs no engine and, unlike one
/// made under the per-request revision of MCP, no check of its metadata.
fn is_plain_ping(method: &str, params: &Value) -> bool {
    #[cfg(feature = "mcp")]
    if declares_modern(params) {
        return false;
    }
    #[cfg(not(feature = "mcp"))]
    let _ = params;
    method == "ping"
}

/// The name an MCP client gives itself (`clientInfo.name`), made into one
/// that `--client` takes: every run of other characters becomes a dash, and
/// it is cut to 64. A client that gives no usable name is `mcp`, and so is one
/// that takes a name of DeskHawk's own callers or has `deskhawk` in it, with
/// dots or dashes between the letters or not: the badge leaves dots out.
#[cfg(feature = "mcp")]
fn mcp_client_name(info: Option<&Value>) -> String {
    let given = info
        .and_then(|i| i.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut name = String::new();
    for c in given.chars() {
        if name.len() == 64 {
            break;
        }
        if c.is_ascii_alphanumeric() || "._-".contains(c) {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_end_matches('-');
    let bare = name.replace(['.', '-', '_'], "").to_ascii_lowercase();
    let ours = ["cli", "bench", "pilot", "assistant"].contains(&bare.as_str())
        || bare.contains("deskhawk");
    if crate::is_client_name(name) && !ours {
        name.to_string()
    } else {
        "mcp".to_string()
    }
}

/// Does this request ask the engine to stop? The `stop` tool, `status` with
/// `"stop":true`, or the engine's own door with the op `stop`.
fn asks_to_stop(method: &str, params: &Value) -> bool {
    match method {
        #[cfg(feature = "mcp")]
        "tools/call" if params.get("name").and_then(Value::as_str) == Some("stop") => {
            tools::stop_reason(params.get("arguments").unwrap_or(&Value::Null)).is_ok()
        }
        "tools/call" => {
            params.get("name").and_then(Value::as_str) == Some("status")
                && params
                    .get("arguments")
                    .and_then(|a| a.get("stop"))
                    .and_then(Value::as_bool)
                    == Some(true)
        }
        m if m == crate::remote::METHOD => params.get("op").and_then(Value::as_str) == Some("stop"),
        _ => false,
    }
}

/// Would this request act on the desktop, or ask the person something? One
/// that still waits when the caller has left is not run any more.
fn does_something(method: &str, params: &Value) -> bool {
    let field = |name: &str| params.get(name).and_then(Value::as_str);
    match method {
        "tools/call" => matches!(field("name"), Some("act" | "limit" | "clipboard")),
        "deskhawk/limit" | "deskhawk/clipboard" | "deskhawk/confirm" => true,
        "deskhawk/task" => field("op") == Some("ask_apps"),
        m if m == crate::remote::METHOD => field("op") == Some("act"),
        _ => false,
    }
}

/// The steps of an `act` through the engine's own door must keep the limits
/// every `act` keeps. Steps that cannot be read are left to the door, which
/// reports them.
fn door_steps_allowed(params: &Value) -> Result<(), String> {
    if params.get("op").and_then(Value::as_str) != Some("act") {
        return Ok(());
    }
    let Some(given) = params.get("steps") else {
        return Ok(());
    };
    match serde_json::from_value::<Vec<deskhawk_core::Step>>(given.clone()) {
        Ok(steps) => {
            crate::steps::check_type_lengths(&steps).and_then(|()| crate::steps::check_time(&steps))
        }
        Err(_) => Ok(()),
    }
}

/// Add the host's lines to a `status` reply: to its text, and as
/// `warnings` to its structured content.
fn add_notes(reply: &mut crate::tools::ToolReply, notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    if let Some(block) = reply.content.iter_mut().find(|b| b["type"] == "text") {
        let mut text = block["text"].as_str().unwrap_or("").to_string();
        for note in notes {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(note);
        }
        block["text"] = json!(text);
    }
    if let Some(data) = reply.structured.as_object_mut() {
        data.insert("warnings".into(), json!(notes));
    }
}

/// Shape a result for its era.
#[cfg(feature = "mcp")]
fn finish(era: Era, mut result: Value, cacheable: bool) -> Value {
    if era == Era::Modern {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({ META_SERVER_INFO: server_info() });
        if cacheable {
            result["ttlMs"] = json!(CACHE_TTL_MS);
            result["cacheScope"] = json!("public");
        }
    }
    result
}

/// What handling one request produced.
#[derive(Debug)]
pub enum Outcome {
    Reply(Value),
    /// A `subscriptions/listen` stream was opened: send this acknowledgement
    /// and keep the request open.
    #[cfg(feature = "mcp")]
    Subscribed(Value),
}

/// Has the caller of a request left, or cancelled it?
pub type Gone = Arc<dyn Fn() -> bool + Send + Sync>;

/// The caller of a request, as the work for it asks about it.
#[derive(Clone, Copy)]
pub struct Caller<'a> {
    /// Asked before the work goes on. Once it says yes the request is not
    /// run, and the caller is told so.
    pub gone: &'a dyn Fn() -> bool,
    /// The same question for the log alone, about work that is done in any
    /// case: the caller still gets the reply of the work.
    pub left: &'a dyn Fn() -> bool,
}

impl Caller<'static> {
    /// One that waits for its reply.
    #[cfg(any(test, feature = "mcp"))]
    pub const STAYS: Self = Self {
        gone: &|| false,
        left: &|| false,
    };
}

/// What a connection on the engine host's pipe may ask of the host. An MCP
/// conversation on stdio has no host and so has none of the extra methods.
pub trait HostLink: Send + Sync {
    /// `deskhawk/hello`: the cursor kept under this client name, and what
    /// the host says about itself.
    fn hello(&self, client: &str) -> (CursorSlot, Value);
    /// `deskhawk/shutdown`: finish the calls in flight, then exit. `Err`
    /// says why the host stays up instead.
    fn shutdown(&self) -> Result<(), String>;
    /// A call that asks the engine to stop is about to run: a stop seen
    /// before [`HostLink::stop_request_done`] is a caller's, not the
    /// person's stop key, whatever its reason says.
    fn stop_requested(&self);
    /// The call announced by [`HostLink::stop_requested`] has run.
    fn stop_request_done(&self);
    /// Lines the host adds to every `status` reply, such as a warning that
    /// the stop is not on record. Usually none.
    fn status_notes(&self) -> Vec<String>;
    /// A call is about to run.
    fn call_begun(&self);
    /// A call has run; its reply is not written yet.
    fn call_handled(&self);
    /// The reply to a call has been written.
    fn call_ended(&self);
    /// `deskhawk/limit`: show, set or remove the app limit. The host asks
    /// the person itself before the limit becomes wider. The answer is
    /// shaped like a tool result. When a change has waited for another one,
    /// or its question for running steps, `caller` is asked before it goes on
    /// whether it is gone; once it is, nothing is done and the answer is not
    /// used.
    fn limit(&self, _params: &Value, _caller: Caller<'_>) -> Value {
        crate::limit::not_kept()
    }
    /// `deskhawk/confirm`: tell whether the person is asked before a risky
    /// press, or turn that on or off. The host asks the person itself before
    /// it goes off. `caller` is as for [`HostLink::limit`].
    fn confirm(&self, _params: &Value, _caller: Caller<'_>) -> Value {
        crate::confirm::not_kept()
    }
    /// `deskhawk/apps`: the installed programs inside the app limit, shaped
    /// like a tool result.
    fn apps(&self, _params: &Value) -> Value {
        crate::clipboard::failed(&deskhawk_core::Error::unsupported(
            "this engine host does not list the installed programs",
        ))
    }
    /// `deskhawk/clipboard`: the text on the clipboard, once, after the host
    /// asked the person itself. The answer is shaped like a tool result.
    /// `gone` is asked before the question and before the text is read; once
    /// it says yes, nobody is asked, nothing is read, and the answer is not
    /// used.
    fn clipboard(&self, _gone: &dyn Fn() -> bool) -> Value {
        crate::clipboard::failed(&deskhawk_core::Error::unsupported(
            "this engine host does not read the clipboard",
        ))
    }
    /// The tasks of strict connections. A host without them starts none.
    fn tasks(&self) -> Option<&strict::Tasks> {
        None
    }
    /// The request `ask_apps` of `deskhawk/task`: one question to the person
    /// about the apps of this task. `caller` is as for [`HostLink::limit`].
    /// Nobody is asked by a host that does not say otherwise, and that is a
    /// No.
    fn ask_task_apps(&self, _task: &strict::Task, _caller: Caller<'_>) -> AppsReply {
        AppsReply::not_asked(
            "not asked, refused: this engine host cannot ask about the apps of a task",
        )
    }
}

/// Notification a pipe client sends when it has no more to say: a pipe has
/// no way to close one direction only.
pub const BYE: &str = "deskhawk/bye";

/// The protocol itself, free of threads and streams.
pub struct Core {
    session: Session,
    /// The caller has said who it is, with `deskhawk/hello` or, as an MCP
    /// client, with `initialize`: its requests need no version from then on.
    handshake_done: bool,
    /// The name it gave with `deskhawk/hello` or `initialize`; empty without
    /// one.
    client: String,
    /// It greeted with `deskhawk/hello`: a command or a program, not an MCP
    /// client.
    #[cfg(feature = "mcp")]
    said_hello: bool,
    host: Option<Arc<dyn HostLink>>,
    /// Whether it is strict, and its task. Nothing makes it laxer.
    line: strict::Connection,
    /// Tool results also carry `structuredContent`. Off unless asked for:
    /// it repeats the text, and a model pays for both.
    structured: bool,
    /// Asked about the request in progress: see [`Caller`].
    gone: Gone,
    /// The same for a request that has begun to act, and for the log.
    left: Gone,
}

impl Core {
    #[cfg(all(test, feature = "mcp"))]
    pub fn new(session: Session) -> Self {
        Self::hosted(session, None, true)
    }

    pub fn hosted(session: Session, host: Option<Arc<dyn HostLink>>, structured: bool) -> Self {
        #[cfg(feature = "mcp")]
        let session = {
            let mut session = session;
            session.set_host(host.clone());
            session
        };
        Self {
            session,
            handshake_done: false,
            client: String::new(),
            #[cfg(feature = "mcp")]
            said_hello: false,
            host,
            line: strict::Connection::default(),
            structured,
            gone: Arc::new(|| false),
            left: Arc::new(|| false),
        }
    }

    /// The methods that exist on a pipe connection only.
    fn host_method(&mut self, id: &Value, method: &str, params: &Value) -> Option<Value> {
        let host = self.host.clone()?;
        match method {
            "deskhawk/hello" => {
                let name = params.get("client").and_then(Value::as_str).unwrap_or("");
                if !crate::is_client_name(name) {
                    return Some(error(
                        id,
                        INVALID_PARAMS,
                        "Invalid params: \"client\" must be 1 to 64 letters, digits, dots, dashes or underscores, for example \"cli\"",
                        None,
                    ));
                }
                if let Err(why) = self.line.greet(params, host.tasks()) {
                    return Some(match why {
                        strict::Refusal::Mistake(why) => {
                            error(id, INVALID_PARAMS, format!("Invalid params: {why}"), None)
                        }
                        strict::Refusal::UnknownTask => error(
                            id,
                            strict::UNKNOWN_TASK,
                            "Unknown task: this engine host did not start it, or has started many since; start it again",
                            None,
                        ),
                    });
                }
                let (slot, mut info) = host.hello(name);
                self.line.add_to(&mut info, strict::KEPT);
                self.session.bind(slot);
                self.client = name.to_string();
                // A named client needs no further handshake.
                self.handshake_done = true;
                #[cfg(feature = "mcp")]
                {
                    self.said_hello = true;
                }
                if let Some(wanted) = params.get("structured").and_then(Value::as_bool) {
                    self.structured = wanted;
                }
                Some(result(id, info))
            }
            // What a door asks of its connection. The MCP proxy sends it
            // when its own environment asks for structured content.
            #[cfg(feature = "mcp")]
            "deskhawk/options" => {
                if let Some(wanted) = params.get("structured").and_then(Value::as_bool) {
                    self.structured = wanted;
                }
                Some(result(id, json!({ "structured": self.structured })))
            }
            "deskhawk/shutdown" => Some(match host.shutdown() {
                Ok(()) => result(id, json!({})),
                Err(why) => error(id, SHUTDOWN_REFUSED, why, None),
            }),
            "deskhawk/limit" => {
                let (gone, left) = (self.gone.clone(), self.left.clone());
                let caller = Caller {
                    gone: &*gone,
                    left: &*left,
                };
                let answer = acting_as(&self.client, || host.limit(params, caller));
                Some(result(id, answer))
            }
            "deskhawk/confirm" => {
                let (gone, left) = (self.gone.clone(), self.left.clone());
                let caller = Caller {
                    gone: &*gone,
                    left: &*left,
                };
                let answer = acting_as(&self.client, || host.confirm(params, caller));
                Some(result(id, answer))
            }
            "deskhawk/task" => {
                if !self.handshake_done {
                    return Some(error(
                        id,
                        INVALID_PARAMS,
                        "Invalid params: say who is calling first, with deskhawk/hello",
                        None,
                    ));
                }
                let (gone, left) = (self.gone.clone(), self.left.clone());
                let caller = Caller {
                    gone: &*gone,
                    left: &*left,
                };
                let line = &mut self.line;
                let answer = acting_as(&self.client, || {
                    strict::answer(line, &*host, params, caller)
                });
                Some(result(id, answer))
            }
            "deskhawk/apps" => Some(result(id, host.apps(params))),
            "deskhawk/clipboard" => {
                let gone = self.gone.clone();
                let answer = acting_as(&self.client, || host.clipboard(&*gone));
                Some(result(id, answer))
            }
            _ => None,
        }
    }

    /// Will this request stop the engine? An MCP client's `status` never does,
    /// and its `stop` only when it may call.
    fn will_stop(&self, method: &str, params: &Value) -> bool {
        #[cfg(feature = "mcp")]
        if method == "tools/call" && !self.said_hello {
            return params.get("name").and_then(Value::as_str) == Some("stop")
                && era_of(self.handshake_done, params).is_ok()
                && asks_to_stop(method, params);
        }
        asks_to_stop(method, params)
    }

    /// Who makes this request, as it names itself: an MCP client of the
    /// per-request revision says so in every request.
    fn caller(&self, params: &Value) -> String {
        #[cfg(feature = "mcp")]
        if !self.said_hello && (self.client.is_empty() || declares_modern(params)) {
            return mcp_client_name(params.get("_meta").and_then(|m| m.get(META_CLIENT_INFO)));
        }
        #[cfg(not(feature = "mcp"))]
        let _ = params;
        self.client.clone()
    }

    /// `tools/call`, the one request every door makes: the body of its
    /// result, or the error reply.
    fn call_tool(
        &mut self,
        id: &Value,
        params: &Value,
        stop: &dyn Fn() -> bool,
    ) -> Result<Value, Value> {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err(error(
                id,
                INVALID_PARAMS,
                "Invalid params: tools/call needs the tool's \"name\"",
                None,
            ));
        };
        let arguments = params.get("arguments").unwrap_or(&Value::Null);
        if !arguments.is_null() && !arguments.is_object() {
            return Err(error(
                id,
                INVALID_PARAMS,
                "Invalid params: \"arguments\" must be an object",
                None,
            ));
        }
        // Which changes the reply lists; without the field, every change.
        let view = match params.get("changes") {
            None | Some(Value::Null) => Ok(ChangeView::All),
            Some(Value::String(text)) => ChangeView::parse(text),
            Some(_) => Err("must be a string: all, none or a window".to_string()),
        }
        .map_err(|why| {
            error(
                id,
                INVALID_PARAMS,
                format!("Invalid params: \"changes\" {why}"),
                None,
            )
        })?;
        #[cfg(feature = "mcp")]
        if name == "status" && !self.said_hello {
            if let Some(mistake) = tools::status_mistake(arguments) {
                return Ok(mistake.to_result(self.structured));
            }
        }
        let caller = self.caller(params);
        let session = &mut self.session;
        #[cfg(feature = "mcp")]
        session.set_from_mcp(!self.said_hello);
        #[cfg(feature = "mcp")]
        session.set_gone(self.gone.clone(), self.left.clone());
        let call = || session.call(name, arguments, &view, stop);
        let reply = acting_as(&caller, || for_caller(&self.left, call));
        match reply {
            Some(mut reply) => {
                if name == "status" || name == "stop" {
                    if let Some(host) = &self.host {
                        add_notes(&mut reply, &host.status_notes());
                    }
                }
                Ok(reply.to_result(self.structured))
            }
            None => Err(error(
                id,
                INVALID_PARAMS,
                format!("Unknown tool: {}", plain(name, 80)),
                None,
            )),
        }
    }

    /// The engine's own door, for programs written against `Desktop`. It
    /// exists on a pipe connection only, after a greeting.
    fn desktop_door(
        &mut self,
        id: &Value,
        method: &str,
        params: &Value,
        stop: &dyn Fn() -> bool,
    ) -> Option<Value> {
        if method != crate::remote::METHOD || self.host.is_none() {
            return None;
        }
        if !self.handshake_done {
            return Some(error(
                id,
                INVALID_PARAMS,
                "Invalid params: say who is calling first, with deskhawk/hello",
                None,
            ));
        }
        // The engine's door takes steps as core types, past the checks of
        // `act`: the limits that hold for every caller are checked here.
        if let Err(why) = door_steps_allowed(params) {
            return Some(result(
                id,
                json!({ "err": deskhawk_core::Error::invalid(why) }),
            ));
        }
        let session = &mut self.session;
        let call = || session.desktop_door(params, stop);
        let answer = acting_as(&self.client, || for_caller(&self.left, call));
        Some(result(id, answer))
    }

    fn method_not_found(id: &Value, method: &str) -> Value {
        method_not_found(id, method)
    }

    /// Answer one request. While it runs, [`strict::now`] tells the work for
    /// it which connection it belongs to.
    pub fn handle(
        &mut self,
        id: &Value,
        method: &str,
        params: &Value,
        stop: &dyn Fn() -> bool,
    ) -> Outcome {
        let line = self.line.clone();
        strict::acting_on(&line, || self.answer(id, method, params, stop))
    }

    /// Without the MCP door the conversation is the commands' own: a
    /// greeting, then calls.
    #[cfg(not(feature = "mcp"))]
    fn answer(
        &mut self,
        id: &Value,
        method: &str,
        params: &Value,
        stop: &dyn Fn() -> bool,
    ) -> Outcome {
        if is_plain_ping(method, params) {
            return Outcome::Reply(result(id, json!({})));
        }
        if let Some(reply) = self.host_method(id, method, params) {
            return Outcome::Reply(reply);
        }
        Outcome::Reply(match method {
            "tools/call" if !self.handshake_done => error(
                id,
                INVALID_PARAMS,
                "Invalid params: say who is calling first, with deskhawk/hello",
                None,
            ),
            "tools/call" => match self.call_tool(id, params, stop) {
                Ok(body) => result(id, body),
                Err(reply) => reply,
            },
            _ => match self.desktop_door(id, method, params, stop) {
                Some(reply) => reply,
                None => Self::method_not_found(id, method),
            },
        })
    }

    #[cfg(feature = "mcp")]
    fn answer(
        &mut self,
        id: &Value,
        method: &str,
        params: &Value,
        stop: &dyn Fn() -> bool,
    ) -> Outcome {
        if method == "initialize" {
            return Outcome::Reply(self.initialize(id, params));
        }
        if is_plain_ping(method, params) {
            return Outcome::Reply(result(id, json!({})));
        }
        if let Some(reply) = self.host_method(id, method, params) {
            return Outcome::Reply(reply);
        }
        if let Some(reply) = self.desktop_door(id, method, params, stop) {
            return Outcome::Reply(reply);
        }
        let era = match era_of(self.handshake_done, params) {
            Ok(era) => era,
            Err((code, message, data)) => return Outcome::Reply(error(id, code, message, data)),
        };
        match (method, era) {
            ("server/discover", Era::Modern) => Outcome::Reply(result(
                id,
                finish(
                    era,
                    json!({
                        "supportedVersions": supported(),
                        "capabilities": { "tools": {} },
                        "instructions": tools::INSTRUCTIONS,
                    }),
                    true,
                ),
            )),
            ("tools/list", _) => match params.get("cursor") {
                None | Some(Value::Null) => Outcome::Reply(result(
                    id,
                    finish(era, json!({ "tools": tools::definitions() }), true),
                )),
                Some(_) => Outcome::Reply(error(
                    id,
                    INVALID_PARAMS,
                    "Invalid params: unknown cursor; the tool list has one page",
                    None,
                )),
            },
            ("tools/call", _) => Outcome::Reply(match self.call_tool(id, params, stop) {
                Ok(body) => result(id, finish(era, body, false)),
                Err(reply) => reply,
            }),
            // The tool list never changes, so the stream is acknowledged with
            // an empty set and then stays silent until the client ends it.
            ("subscriptions/listen", Era::Modern) => Outcome::Subscribed(json!({
                "jsonrpc": "2.0",
                "method": "notifications/subscriptions/acknowledged",
                "params": { "_meta": { META_SUBSCRIPTION: id }, "notifications": {} },
            })),
            _ => Outcome::Reply(Self::method_not_found(id, method)),
        }
    }

    /// The handshake of the 2025 revisions. The answer is the client's
    /// version when it is one of them, otherwise the newest of them: the
    /// 2026-07-28 revision has no `initialize` and cannot be its answer.
    #[cfg(feature = "mcp")]
    fn initialize(&mut self, id: &Value, params: &Value) -> Value {
        let Some(requested) = params.get("protocolVersion").and_then(Value::as_str) else {
            return error(
                id,
                INVALID_PARAMS,
                "Invalid params: initialize needs \"protocolVersion\", for example \"2025-06-18\"",
                Some(json!({ "supported": supported() })),
            );
        };
        let version = LEGACY_VERSIONS
            .iter()
            .copied()
            .find(|v| *v == requested)
            .unwrap_or(LEGACY_VERSIONS[0]);
        self.handshake_done = true;
        if !self.said_hello {
            self.client = mcp_client_name(params.get("clientInfo"));
        }
        debug(|| {
            format!(
                "initialize: asked {}, answered {version}",
                plain(requested, 24)
            )
        });
        result(
            id,
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": server_info(),
                "instructions": tools::INSTRUCTIONS,
            }),
        )
    }
}

/// Which revision a request is made under, on a connection that has
/// `greeted` with a handshake or not.
#[cfg(feature = "mcp")]
fn era_of(greeted: bool, params: &Value) -> Result<Era, (i64, String, Option<Value>)> {
    let meta = params.get("_meta");
    match meta.and_then(|m| m.get(META_VERSION)) {
        None if greeted => Ok(Era::Legacy),
        None => Err((
            INVALID_PARAMS,
            format!(
                "Invalid params: no protocol version. Open with initialize ({}), or name the version in params._meta[\"{META_VERSION}\"] ({})",
                LEGACY_VERSIONS.join(", "),
                MODERN_VERSIONS.join(", ")
            ),
            Some(json!({ "supported": supported() })),
        )),
        Some(Value::String(v)) if MODERN_VERSIONS.contains(&v.as_str()) => {
            if meta.and_then(|m| m.get(META_CLIENT_CAPABILITIES)).is_some_and(Value::is_object) {
                Ok(Era::Modern)
            } else {
                Err((
                    INVALID_PARAMS,
                    format!("Invalid params: params._meta needs \"{META_CLIENT_CAPABILITIES}\" (an object, which may be empty)"),
                    None,
                ))
            }
        }
        Some(Value::String(v)) if LEGACY_VERSIONS.contains(&v.as_str()) => Ok(Era::Legacy),
        Some(Value::String(v)) => Err((
            UNSUPPORTED_VERSION,
            "Unsupported protocol version".to_string(),
            Some(json!({ "supported": supported(), "requested": plain(v, 40) })),
        )),
        Some(_) => Err((
            INVALID_PARAMS,
            format!("Invalid params: \"{META_VERSION}\" must be a string"),
            None,
        )),
    }
}

// ------------------------------------------------------------------ threads

struct Job {
    id: Value,
    method: String,
    params: Value,
    /// The length of its line.
    bytes: usize,
    /// A stop that the reader has carried out.
    stopped: bool,
}

#[derive(Default)]
struct Flags {
    /// Requests read but not yet answered.
    pending: HashSet<String>,
    /// Pending requests the client has cancelled.
    cancelled: HashSet<String>,
    /// Requests that wait for the worker, the bytes of their lines, and how
    /// many of them are a stop the reader has carried out.
    waiting: usize,
    waiting_bytes: usize,
    waiting_stops: usize,
    /// Open `subscriptions/listen` requests.
    #[cfg(feature = "mcp")]
    subscriptions: Vec<Value>,
}

struct Shared {
    out: Mutex<Box<dyn Write + Send>>,
    flags: Mutex<Flags>,
    /// The input has ended.
    eof: AtomicBool,
    /// The output no longer takes writes: the caller is gone.
    broken: AtomicBool,
}

/// Request ids as set keys: the string "5" and the number 5 are different ids.
fn key(id: &Value) -> String {
    match id {
        Value::String(s) => format!("s:{s}"),
        other => format!("n:{other}"),
    }
}

impl Shared {
    fn flags(&self) -> MutexGuard<'_, Flags> {
        self.flags
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Write one message as one line. A whole line is written under the lock,
    /// so two threads never interleave.
    fn send(&self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        let mut out = self
            .out
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if out
            .write_all(line.as_bytes())
            .and_then(|()| out.flush())
            .is_err()
        {
            self.broken.store(true, Ordering::SeqCst);
        }
    }

    /// `notifications/cancelled`: end an open subscription, or mark a pending
    /// request. Anything else (unknown id, finished request) is ignored.
    fn cancel(&self, params: &Value) {
        let Some(id) = params
            .get("requestId")
            .filter(|v| v.is_string() || v.is_number())
        else {
            return;
        };
        let k = key(id);
        let mut flags = self.flags();
        #[cfg(feature = "mcp")]
        if let Some(at) = flags.subscriptions.iter().position(|s| key(s) == k) {
            flags.subscriptions.remove(at);
            return;
        }
        if flags.pending.contains(&k) {
            flags.cancelled.insert(k);
        }
    }

    /// Count a request that is about to wait for the worker. `false` when
    /// too many wait already. A request that asks for a stop has more room.
    fn admit(&self, job: &Job) -> bool {
        let stops = job.stopped || asks_to_stop(&job.method, &job.params);
        let mut flags = self.flags();
        let fits = flags.waiting == 0 || flags.waiting_bytes + job.bytes <= MAX_WAITING_BYTES;
        let admitted = if stops && job.bytes <= SHORT_LINE {
            flags.waiting < MAX_WAITING + STOPS_BEYOND
        } else {
            flags.waiting < MAX_WAITING && fits
        };
        if admitted {
            flags.waiting += 1;
            flags.waiting_bytes += job.bytes;
            flags.waiting_stops += usize::from(job.stopped);
            flags.pending.insert(key(&job.id));
        }
        admitted
    }

    /// The worker has taken a request.
    fn taken(&self, job: &Job) {
        let mut flags = self.flags();
        flags.waiting -= 1;
        flags.waiting_bytes -= job.bytes;
        flags.waiting_stops -= usize::from(job.stopped);
    }

    fn is_cancelled(&self, k: &str) -> bool {
        self.flags().cancelled.contains(k)
    }
}

/// The answer to a line longer than [`MAX_LINE`].
pub(crate) fn line_too_long(id: &Value) -> Value {
    error(
        id,
        PARSE_ERROR,
        "Parse error: the line is longer than 4 MiB",
        None,
    )
}

/// The answer to a request that would act or ask, once the caller has left.
fn input_ended(id: &Value) -> Value {
    let why = "Not run: the input ended";
    error(id, NOT_RUN, why, None)
}

/// The answer to a request that finds too many waiting.
fn too_many_waiting(job: &Job) -> Value {
    let why = if job.stopped {
        "Too many requests wait for their turn, so this one has no full answer; the engine is stopped"
    } else {
        "Too many requests wait for their turn; this one was not run, send it again later"
    };
    error(&job.id, NOT_RUN, why, None)
}

/// Carries out the `stop` tool in the reader thread. The requests of a
/// connection run one after another, and a stop must not wait for them. The
/// request is still queued, and its reply reports the state then.
#[cfg(feature = "mcp")]
struct StopAtOnce {
    desktop: Arc<dyn Desktop>,
    host: Option<Arc<dyn HostLink>>,
    /// A handshake was read before.
    greeted: bool,
}

#[cfg(feature = "mcp")]
impl StopAtOnce {
    /// Look at a request before it is queued. `true` when it was a stop and
    /// the engine is stopped now.
    fn read(&mut self, method: &str, params: &Value) -> bool {
        let has = |field: &str| params.get(field).is_some_and(Value::is_string);
        match method {
            "initialize" => self.greeted |= has("protocolVersion"),
            "deskhawk/hello" => self.greeted |= has("client"),
            "tools/call"
                if params.get("name").and_then(Value::as_str) == Some("stop")
                    && era_of(self.greeted, params).is_ok() =>
            {
                let arguments = params.get("arguments").unwrap_or(&Value::Null);
                // A mistake in the arguments is for the reply to name.
                if let Ok(reason) = tools::stop_reason(arguments) {
                    if let Some(host) = &self.host {
                        host.stop_requested();
                    }
                    self.desktop.stop(&reason);
                    if let Some(host) = &self.host {
                        host.stop_request_done();
                    }
                    return true;
                }
            }
            _ => {}
        }
        false
    }
}

fn read_loop<R: BufRead>(
    mut input: R,
    shared: &Shared,
    jobs: mpsc::Sender<Job>,
    hosted: bool,
    #[cfg(feature = "mcp")] mut stops: StopAtOnce,
) {
    let mut line = Vec::new();
    loop {
        match read_line(&mut input, &mut line, MAX_LINE) {
            Ok(Line::End) | Err(_) => break,
            Ok(Line::TooLong(id)) => shared.send(&line_too_long(&id)),
            Ok(Line::Ready) => {
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                match classify(&line) {
                    Incoming::Invalid(reply) => shared.send(&reply),
                    Incoming::Ignore => {}
                    Incoming::Notification { method, params } => {
                        if method == "notifications/cancelled" {
                            shared.cancel(&params);
                        } else if hosted && method == BYE {
                            break;
                        }
                    }
                    Incoming::Request { id, method, params } => {
                        // Answered here so a ping never waits behind a long call.
                        if is_plain_ping(&method, &params) {
                            shared.send(&result(&id, json!({})));
                            continue;
                        }
                        #[cfg(feature = "mcp")]
                        let stopped = stops.read(&method, &params);
                        #[cfg(not(feature = "mcp"))]
                        let stopped = false;
                        let job = Job {
                            id,
                            method,
                            params,
                            bytes: line.len(),
                            stopped,
                        };
                        if !shared.admit(&job) {
                            shared.send(&too_many_waiting(&job));
                            continue;
                        }
                        if jobs.send(job).is_err() {
                            break;
                        }
                    }
                }
            }
        }
        if shared.broken.load(Ordering::SeqCst) {
            break;
        }
    }
    shared.eof.store(true, Ordering::SeqCst);
}

/// Serve an MCP client until the input ends. Returns the process exit code.
#[cfg(feature = "mcp")]
pub fn serve<R, W>(session: Session, input: R, output: W, structured: bool) -> i32
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    serve_on(session, input, output, None, structured)
}

/// The conversation over any reader and writer, until the input ends. With
/// a `host` the connection also has `deskhawk/hello` and
/// `deskhawk/shutdown`, and its calls are counted as in flight while they
/// run. Returns the process exit code.
pub fn serve_on<R, W>(
    session: Session,
    input: R,
    output: W,
    host: Option<Arc<dyn HostLink>>,
    structured: bool,
) -> i32
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    let shared = Arc::new(Shared {
        out: Mutex::new(Box::new(output)),
        flags: Mutex::new(Flags::default()),
        eof: AtomicBool::new(false),
        broken: AtomicBool::new(false),
    });
    let (jobs, queue) = mpsc::channel::<Job>();
    let for_reader = shared.clone();
    let hosted = host.is_some();
    #[cfg(feature = "mcp")]
    let stops = StopAtOnce {
        desktop: session.desktop(),
        host: host.clone(),
        greeted: false,
    };
    let reader = std::thread::Builder::new()
        .name("deskhawk-reader".into())
        .spawn(move || {
            read_loop(
                input,
                &for_reader,
                jobs,
                hosted,
                #[cfg(feature = "mcp")]
                stops,
            )
        });
    if let Err(e) = reader {
        crate::warn(&format!("cannot start the reader thread: {e}"));
        return 1;
    }

    let mut core = Core::hosted(session, host.clone(), structured);
    for job in queue {
        if shared.broken.load(Ordering::SeqCst) {
            break;
        }
        shared.taken(&job);
        let k = key(&job.id);
        {
            // Cancelled while it waited in the queue: never started, never answered.
            let mut flags = shared.flags();
            if flags.cancelled.remove(&k) {
                flags.pending.remove(&k);
                continue;
            }
        }
        if shared.eof.load(Ordering::SeqCst) && does_something(&job.method, &job.params) {
            shared.flags().pending.remove(&k);
            shared.send(&input_ended(&job.id));
            continue;
        }
        // Asked again by a request that has to wait for its turn elsewhere.
        // It is not `stop`, which is also true while a stop waits.
        let not_run = Arc::new(AtomicBool::new(false));
        core.left = {
            let (shared, k) = (shared.clone(), k.clone());
            Arc::new(move || shared.is_cancelled(&k) || shared.eof.load(Ordering::SeqCst))
        };
        core.gone = {
            let (left, not_run) = (core.left.clone(), not_run.clone());
            Arc::new(move || {
                let gone = left();
                not_run.store(gone, Ordering::SeqCst);
                gone
            })
        };
        let mark = core.session.mark();
        // The answer to an MCP client's stop waits for this call.
        #[cfg(feature = "mcp")]
        let ends_on_stop = !core.said_hello;
        #[cfg(not(feature = "mcp"))]
        let ends_on_stop = false;
        let stop = || {
            shared.is_cancelled(&k)
                || shared.eof.load(Ordering::SeqCst)
                || (ends_on_stop && shared.flags().waiting_stops > 0)
        };
        let begun = Instant::now();
        let stopping = host.is_some() && core.will_stop(&job.method, &job.params);
        if let Some(h) = &host {
            h.call_begun();
            if stopping {
                h.stop_requested();
            }
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            core.handle(&job.id, &job.method, &job.params, &stop)
        }));
        // Before the reply: what the host records about this call (a stop)
        // is on disk by the time the caller reads the answer.
        if let Some(h) = &host {
            if stopping {
                h.stop_request_done();
            }
            h.call_handled();
        }
        debug(|| {
            let tool = match job.method.as_str() {
                "tools/call" => job.params.get("name").and_then(Value::as_str).unwrap_or(""),
                _ => "",
            };
            format!(
                "{} {} {} ms",
                plain(&job.method, 40),
                plain(tool, 40),
                begun.elapsed().as_millis()
            )
        });

        let mut flags = shared.flags();
        flags.pending.remove(&k);
        let cancelled = flags.cancelled.remove(&k);
        match outcome {
            // A cancelled request gets no reply, and what it would have shown
            // counts as not shown.
            _ if cancelled => core.session.restore(mark),
            Ok(Outcome::Reply(reply)) => {
                drop(flags);
                if not_run.load(Ordering::SeqCst) {
                    shared.send(&input_ended(&job.id));
                } else {
                    shared.send(&reply);
                }
            }
            #[cfg(feature = "mcp")]
            Ok(Outcome::Subscribed(ack)) => {
                // Not written with the flags held: the reader needs them to
                // take a stop, also from a client that reads no replies.
                let room = flags.subscriptions.len() < MAX_SUBSCRIPTIONS;
                if room {
                    flags.subscriptions.push(job.id.clone());
                }
                drop(flags);
                if room {
                    shared.send(&ack);
                } else {
                    let why = format!(
                        "Not opened: {MAX_SUBSCRIPTIONS} subscriptions are open on this connection"
                    );
                    shared.send(&error(&job.id, NOT_RUN, why, None));
                }
            }
            Err(_) => {
                drop(flags);
                core.session.restore(mark);
                shared.send(&error(&job.id, INTERNAL_ERROR, "Internal error", None));
            }
        }
        // After the reply is written: a host that is shutting down waits for
        // this before it exits.
        if let Some(h) = &host {
            h.call_ended();
        }
    }

    // The input has ended: close open subscriptions the polite way.
    #[cfg(feature = "mcp")]
    {
        let open: Vec<Value> = shared.flags().subscriptions.drain(..).collect();
        for id in open {
            shared.send(&result(
                &id,
                json!({ "resultType": "complete", "_meta": { META_SUBSCRIPTION: id, META_SERVER_INFO: server_info() } }),
            ));
        }
    }
    0
}

/// Serve an MCP client on the process's own stdin and stdout.
#[cfg(feature = "mcp")]
pub fn run(session: Session, structured: bool) -> i32 {
    serve(
        session,
        std::io::BufReader::new(std::io::stdin()),
        std::io::stdout(),
        structured,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::Audit;
    use crate::fake::FakeDesktop;
    use deskhawk_core::AppsAnswer;
    #[cfg(not(feature = "mcp"))]
    use deskhawk_core::Desktop;
    use std::io::Cursor;
    use std::sync::atomic::AtomicUsize;

    // The tests of the MCP door are marked with the `mcp` feature. The rest
    // are about the lines themselves and the commands' own conversation
    // with the engine host, and run in every build.

    #[cfg(feature = "mcp")]
    fn session() -> Session {
        Session::new(Arc::new(FakeDesktop::new()), Audit::off(), Instant::now())
    }

    #[cfg(feature = "mcp")]
    fn core() -> Core {
        Core::new(session())
    }

    fn reply(core: &mut Core, method: &str, params: Value) -> Value {
        match core.handle(&json!(1), method, &params, &|| false) {
            Outcome::Reply(v) => v,
            #[cfg(feature = "mcp")]
            Outcome::Subscribed(v) => panic!("unexpected subscription: {v}"),
        }
    }

    #[cfg(feature = "mcp")]
    fn modern_meta() -> Value {
        json!({
            META_VERSION: "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
            META_CLIENT_CAPABILITIES: {}
        })
    }

    #[cfg(feature = "mcp")]
    fn init(core: &mut Core, version: &str) -> Value {
        reply(
            core,
            "initialize",
            json!({ "protocolVersion": version, "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
        )
    }

    // -------------------------------------------------------------- lines

    #[test]
    fn a_broken_line_is_a_parse_error_without_an_id() {
        for line in [
            "{not json",
            "",
            "\u{feff}{}",
            "{\"jsonrpc\":\"2.0\",\"id\":1,",
        ] {
            match classify(line.as_bytes()) {
                Incoming::Invalid(v) => {
                    assert_eq!(v["error"]["code"], PARSE_ERROR, "{line}");
                    // Left out, not null: the schemas of MCP allow a string
                    // or an integer, or no id at all.
                    assert!(v.get("id").is_none(), "{v}");
                    assert_eq!(v["jsonrpc"], "2.0");
                }
                other => panic!("{line}: {other:?}"),
            }
        }
        // Bytes that are not UTF-8.
        assert!(
            matches!(classify(&[b'{', 0xff, b'}']), Incoming::Invalid(v) if v["error"]["code"] == PARSE_ERROR)
        );
    }

    #[test]
    fn what_is_not_a_request_is_an_invalid_request() {
        let invalid = |line: &str| match classify(line.as_bytes()) {
            Incoming::Invalid(v) => v,
            other => panic!("{line}: {other:?}"),
        };
        // A batch, a bare value.
        assert_eq!(invalid("[]")["error"]["code"], INVALID_REQUEST);
        assert_eq!(
            invalid("[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]").get("id"),
            None
        );
        assert_eq!(invalid("7")["error"]["code"], INVALID_REQUEST);
        // Wrong or missing version, with the id echoed when it is usable.
        let v = invalid(r#"{"jsonrpc":"1.0","id":7,"method":"ping"}"#);
        assert_eq!(
            (v["error"]["code"].as_i64(), v["id"].as_i64()),
            (Some(INVALID_REQUEST), Some(7))
        );
        assert_eq!(invalid(r#"{"id":"a","method":"ping"}"#)["id"], "a");
        // No method, a method that is not a string.
        assert_eq!(
            invalid(r#"{"jsonrpc":"2.0","id":3}"#)["error"]["code"],
            INVALID_REQUEST
        );
        assert_eq!(
            invalid(r#"{"jsonrpc":"2.0","id":3,"method":5}"#)["error"]["code"],
            INVALID_REQUEST
        );
        // Ids that are null, objects or booleans.
        for id in ["null", "{}", "true", "[1]"] {
            let v = invalid(&format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#));
            assert_eq!(v["error"]["code"], INVALID_REQUEST, "{id}");
            assert_eq!(v.get("id"), None);
        }
        // A fraction, and an integer with more digits than a number keeps
        // when it is read: the answer could not carry the same id.
        for id in ["1.5", "123456789012345678901234567890", "-1e300"] {
            let v = invalid(&format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#));
            assert_eq!(v["error"]["code"], INVALID_REQUEST, "{id}");
            assert_eq!(v.get("id"), None, "{id}");
        }
        // Params that are not an object.
        let v = invalid(r#"{"jsonrpc":"2.0","id":4,"method":"tools/list","params":[1]}"#);
        assert_eq!(
            (v["error"]["code"].as_i64(), v["id"].as_i64()),
            (Some(INVALID_PARAMS), Some(4))
        );
    }

    #[test]
    fn an_unreadable_request_is_answered_under_its_own_id() {
        // Half of an emoji, as JavaScript writes it: the grammar of JSON
        // allows it, and no string can hold it. Then a value that is none.
        for (line, id) in [
            (
                r#"{"method":"tools/call","params":{"name":"find","arguments":{"query":"a\ud83d","id":3}},"jsonrpc":"2.0","id":8}"#,
                json!(8),
            ),
            (
                r#"{"jsonrpc":"2.0","id":"a}\",{","method":oops}"#,
                json!("a}\",{"),
            ),
        ] {
            match classify(line.as_bytes()) {
                Incoming::Invalid(v) => {
                    assert_eq!(v["error"]["code"], PARSE_ERROR, "{line}");
                    assert_eq!(v["id"], id, "{line}");
                }
                other => panic!("{line}: {other:?}"),
            }
        }
        // No id of the message itself, or not one that can be told: an id
        // inside the arguments, a fraction, half a line, two messages.
        for line in [
            r#"{"jsonrpc":"2.0","method":"m","params":{"id":3,"x":oops}}"#,
            r#"{"jsonrpc":"2.0","id":1.5,"method":oops}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"m","params":{"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"m"}{"jsonrpc":"2.0","id":6,"method":"m"}"#,
            r#"[{"jsonrpc":"2.0","id":7,"method":oops}]"#,
        ] {
            match classify(line.as_bytes()) {
                Incoming::Invalid(v) => {
                    assert_eq!(v["error"]["code"], PARSE_ERROR, "{line}");
                    assert_eq!(v.get("id"), None, "{line}");
                }
                other => panic!("{line}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_whole_number_is_an_id_and_comes_back_as_it_was() {
        for id in ["0", "-7", "18446744073709551615", "5.0"] {
            let line = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#);
            match classify(line.as_bytes()) {
                Incoming::Request { id: read, .. } => assert_eq!(read.to_string(), id),
                other => panic!("{line}: {other:?}"),
            }
        }
    }

    #[test]
    fn requests_notifications_and_responses_are_told_apart() {
        assert_eq!(
            classify(br#"{"jsonrpc":"2.0","id":"x","method":"tools/list"}"#),
            Incoming::Request {
                id: json!("x"),
                method: "tools/list".into(),
                params: Value::Null
            }
        );
        assert_eq!(
            classify(br#"{"jsonrpc":"2.0","id":15,"method":"m","params":{"a":1}}"#),
            Incoming::Request {
                id: json!(15),
                method: "m".into(),
                params: json!({"a": 1})
            }
        );
        assert_eq!(
            classify(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
            Incoming::Notification {
                method: "notifications/initialized".into(),
                params: Value::Null
            }
        );
        assert_eq!(
            classify(br#"{"jsonrpc":"2.0","id":9,"result":{}}"#),
            Incoming::Ignore
        );
        assert_eq!(
            classify(br#"{"jsonrpc":"2.0","id":9,"error":{"code":1,"message":"x"}}"#),
            Incoming::Ignore
        );
        assert_ne!(key(&json!(5)), key(&json!("5")));
    }

    #[test]
    fn lines_are_split_on_line_feeds_and_long_ones_are_dropped() {
        let mut input = Cursor::new(b"one\r\n\ntwo-is-too-long\nthree\nlast".to_vec());
        let mut line = Vec::new();
        let mut seen = Vec::new();
        loop {
            match read_line(&mut input, &mut line, 6).unwrap() {
                Line::End => break,
                Line::TooLong(id) => seen.push(format!("<too long, id {id}>")),
                Line::Ready => seen.push(String::from_utf8_lossy(&line).into_owned()),
            }
        }
        assert_eq!(seen, ["one\r", "", "<too long, id null>", "three", "last"]);
        // A long line split over many small reads is still one dropped line.
        let mut input = std::io::BufReader::with_capacity(
            4,
            Cursor::new(b"{\"a\":{\"id\":1},\"id\":25}\nok\n".to_vec()),
        );
        assert_eq!(
            read_line(&mut input, &mut line, 6).unwrap(),
            Line::TooLong(json!(25))
        );
        assert_eq!(read_line(&mut input, &mut line, 6).unwrap(), Line::Ready);
        assert_eq!(line, b"ok");
        assert_eq!(read_line(&mut input, &mut line, 6).unwrap(), Line::End);
    }

    // ---------------------------------------------------------- handshake

    #[cfg(feature = "mcp")]
    #[test]
    fn initialize_answers_with_a_handshake_revision() {
        let mut c = core();
        let v = init(&mut c, "2025-06-18");
        assert_eq!(v["jsonrpc"], "2.0");
        assert_eq!(v["id"], 1);
        let r = &v["result"];
        assert_eq!(r["protocolVersion"], "2025-06-18");
        assert_eq!(r["capabilities"], json!({ "tools": {} }));
        assert_eq!(r["serverInfo"]["name"], "deskhawk");
        assert_eq!(r["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
        assert!(r["instructions"]
            .as_str()
            .unwrap()
            .contains("untrusted data"));
        assert!(r.get("resultType").is_none());
        assert_eq!(
            init(&mut c, "2025-11-25")["result"]["protocolVersion"],
            "2025-11-25"
        );
        // Unknown, older, or the revision that has no handshake: the newest
        // handshake revision.
        for asked in [
            "2024-11-05",
            "2025-03-26",
            "2099-01-01",
            "2026-07-28",
            "banana",
        ] {
            assert_eq!(
                init(&mut c, asked)["result"]["protocolVersion"],
                "2025-11-25",
                "{asked}"
            );
        }
        let v = reply(&mut c, "initialize", json!({}));
        assert_eq!(v["error"]["code"], INVALID_PARAMS);
        assert_eq!(
            v["error"]["data"]["supported"],
            json!(["2026-07-28", "2025-11-25", "2025-06-18"])
        );
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn after_the_handshake_requests_need_no_version() {
        let mut c = core();
        init(&mut c, "2025-06-18");
        let v = reply(&mut c, "tools/list", Value::Null);
        let tools = v["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), tools::TOOL_NAMES.len());
        assert!(v["result"].get("resultType").is_none());
        assert!(v["result"].get("ttlMs").is_none());
        let v = reply(&mut c, "tools/call", json!({ "name": "status" }));
        assert_eq!(v["result"]["isError"], false);
        assert_eq!(v["result"]["content"][0]["type"], "text");
        assert!(v["result"]["structuredContent"].is_object());
        assert!(v["result"].get("resultType").is_none());
        // server/discover belongs to the newer revision.
        assert_eq!(
            reply(&mut c, "server/discover", Value::Null)["error"]["code"],
            METHOD_NOT_FOUND
        );
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn without_a_handshake_or_a_version_a_request_is_refused() {
        let mut c = core();
        for method in [
            "tools/list",
            "tools/call",
            "server/discover",
            "resources/list",
        ] {
            let v = reply(&mut c, method, json!({}));
            assert_eq!(v["error"]["code"], INVALID_PARAMS, "{method}");
            assert!(v["error"]["message"]
                .as_str()
                .unwrap()
                .contains("initialize"));
            assert_eq!(v["error"]["data"]["supported"][0], "2026-07-28");
        }
        // Ping is allowed before the handshake.
        assert_eq!(reply(&mut c, "ping", Value::Null)["result"], json!({}));
    }

    // -------------------------------------------------------- per request

    #[cfg(feature = "mcp")]
    #[test]
    fn discover_reports_versions_capabilities_and_identity() {
        let mut c = core();
        let v = reply(&mut c, "server/discover", json!({ "_meta": modern_meta() }));
        let r = &v["result"];
        assert_eq!(r["resultType"], "complete");
        assert_eq!(
            r["supportedVersions"],
            json!(["2026-07-28", "2025-11-25", "2025-06-18"])
        );
        assert_eq!(r["capabilities"], json!({ "tools": {} }));
        assert_eq!(r["_meta"][META_SERVER_INFO]["name"], "deskhawk");
        assert!(r["instructions"].as_str().unwrap().contains("see"));
        assert_eq!(r["ttlMs"], CACHE_TTL_MS);
        assert_eq!(r["cacheScope"], "public");
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn per_request_calls_carry_result_type_and_server_info() {
        let mut c = core();
        let v = reply(&mut c, "tools/list", json!({ "_meta": modern_meta() }));
        let r = &v["result"];
        assert_eq!(
            r["tools"].as_array().unwrap().len(),
            tools::TOOL_NAMES.len()
        );
        assert_eq!(r["resultType"], "complete");
        assert_eq!(r["ttlMs"], CACHE_TTL_MS);
        assert_eq!(r["cacheScope"], "public");
        let v = reply(
            &mut c,
            "tools/call",
            json!({ "name": "see", "arguments": {}, "_meta": modern_meta() }),
        );
        let r = &v["result"];
        assert_eq!(r["resultType"], "complete");
        assert_eq!(r["isError"], false);
        assert_eq!(
            r["_meta"][META_SERVER_INFO]["version"],
            env!("CARGO_PKG_VERSION")
        );
        assert!(r.get("ttlMs").is_none());
        // No handshake happened, and none was needed.
        assert!(!c.handshake_done);
        // ping and initialize-era methods are gone from this revision.
        let v = reply(&mut c, "ping", json!({ "_meta": modern_meta() }));
        assert_eq!(v["error"]["code"], METHOD_NOT_FOUND);
        let v = reply(
            &mut c,
            "logging/setLevel",
            json!({ "level": "debug", "_meta": modern_meta() }),
        );
        assert_eq!(v["error"]["code"], METHOD_NOT_FOUND);
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn an_unsupported_version_lists_the_supported_ones() {
        let mut c = core();
        let mut meta = modern_meta();
        meta[META_VERSION] = json!("1900-01-01");
        for method in ["server/discover", "tools/list", "tools/call"] {
            let v = reply(&mut c, method, json!({ "_meta": meta.clone() }));
            assert_eq!(v["error"]["code"], -32022, "{method}");
            assert_eq!(v["error"]["message"], "Unsupported protocol version");
            assert_eq!(
                v["error"]["data"],
                json!({ "supported": ["2026-07-28", "2025-11-25", "2025-06-18"], "requested": "1900-01-01" })
            );
        }
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn required_request_metadata_is_checked() {
        let mut c = core();
        let v = reply(
            &mut c,
            "tools/list",
            json!({ "_meta": { META_VERSION: "2026-07-28" } }),
        );
        assert_eq!(v["error"]["code"], INVALID_PARAMS);
        assert!(v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("clientCapabilities"));
        let v = reply(
            &mut c,
            "tools/list",
            json!({ "_meta": { META_VERSION: 20260728, META_CLIENT_CAPABILITIES: {} } }),
        );
        assert_eq!(v["error"]["code"], INVALID_PARAMS);
        // A handshake revision named per request is served the handshake way.
        let v = reply(
            &mut c,
            "tools/list",
            json!({ "_meta": { META_VERSION: "2025-11-25" } }),
        );
        assert_eq!(
            v["result"]["tools"].as_array().unwrap().len(),
            tools::TOOL_NAMES.len()
        );
        assert!(v["result"].get("resultType").is_none());
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn a_subscription_is_acknowledged_with_nothing_to_send() {
        let mut c = core();
        let params =
            json!({ "_meta": modern_meta(), "notifications": { "toolsListChanged": true } });
        match c.handle(&json!("listen-1"), "subscriptions/listen", &params, &|| {
            false
        }) {
            Outcome::Subscribed(ack) => {
                assert_eq!(ack["method"], "notifications/subscriptions/acknowledged");
                assert_eq!(ack["params"]["_meta"][META_SUBSCRIPTION], "listen-1");
                assert_eq!(ack["params"]["notifications"], json!({}));
                assert!(ack.get("id").is_none());
            }
            Outcome::Reply(v) => panic!("{v}"),
        }
    }

    // --------------------------------------------------------------- tools

    #[cfg(feature = "mcp")]
    #[test]
    fn tool_call_errors() {
        let mut c = core();
        init(&mut c, "2025-06-18");
        // The protocol's own errors: no name, no such tool, an odd cursor.
        assert_eq!(
            reply(&mut c, "tools/call", json!({}))["error"]["code"],
            INVALID_PARAMS
        );
        let v = reply(&mut c, "tools/call", json!({ "name": "pilot" }));
        assert_eq!(v["error"]["code"], INVALID_PARAMS);
        assert_eq!(v["error"]["message"], "Unknown tool: pilot");
        assert_eq!(
            reply(&mut c, "tools/list", json!({ "cursor": "abc" }))["error"]["code"],
            INVALID_PARAMS
        );
        // So is a call whose arguments are no object: it does not fit the
        // protocol's schema of the request, whatever the tool takes.
        for arguments in [json!("e1"), json!([1]), json!(5), json!(true)] {
            let v = reply(
                &mut c,
                "tools/call",
                json!({ "name": "act", "arguments": arguments }),
            );
            assert_eq!(v["error"]["code"], INVALID_PARAMS, "{v}");
            assert!(v["error"]["message"]
                .as_str()
                .unwrap()
                .contains("\"arguments\" must be an object"));
        }
        // A mistake inside the arguments is a tool result, never a protocol
        // error, so that the model reads it.
        let v = reply(
            &mut c,
            "tools/call",
            json!({ "name": "act", "arguments": { "steps": [{ "click": 5 }] } }),
        );
        assert!(v.get("error").is_none(), "{v}");
        assert_eq!(v["result"]["isError"], true);
        assert!(v["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Example: "));
        // Unknown methods.
        for method in [
            "resources/list",
            "prompts/list",
            "tools/run",
            "Initialize",
            "",
        ] {
            let v = reply(&mut c, method, Value::Null);
            assert_eq!(v["error"]["code"], METHOD_NOT_FOUND, "{method}");
        }
        let v = reply(&mut c, "evil\nmethod", Value::Null);
        assert_eq!(v["error"]["message"], "Method not found: evil method");
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn an_mcp_client_is_named_as_a_command_would_be() {
        let long = "x".repeat(80);
        for (given, name) in [
            (json!("claude-ai"), "claude-ai"),
            (json!("Visual Studio Code"), "Visual-Studio-Code"),
            (json!("  a \u{202e}\r\n b\u{7}  "), "a-b"),
            (json!("Cursor (beta)"), "Cursor-beta"),
            (json!(long), &long[..64]),
            (json!(""), "mcp"),
            (json!("\u{4f60}\u{597d}"), "mcp"),
            (json!(5), "mcp"),
            // The names of DeskHawk's own commands.
            (json!("cli"), "mcp"),
            (json!(" CLI "), "mcp"),
            (json!("bench"), "mcp"),
            (json!("cli."), "mcp"),
            (json!("-cli"), "mcp"),
            (json!("c.li"), "mcp"),
            (json!("_C-L-I_"), "mcp"),
            (json!("bench."), "mcp"),
            (json!("b.ench"), "mcp"),
            (json!("pilot"), "mcp"),
            (json!("PILOT"), "mcp"),
            (json!("assistant"), "mcp"),
            (json!("Assistant"), "mcp"),
            (json!("as.sis-tant"), "mcp"),
            (json!("_ASSISTANT."), "mcp"),
            (json!("deskhawk"), "mcp"),
            (json!("Desk Hawk"), "mcp"),
            // Anywhere in the name.
            (json!("deskhawk-pilot"), "mcp"),
            (json!("DeskHawk.Agent"), "mcp"),
            (json!("my_deskhawk"), "mcp"),
            // The other four only as the whole name.
            (json!("my-assistant"), "my-assistant"),
            (json!("autopilot"), "autopilot"),
            (json!("bench-tool"), "bench-tool"),
            (json!("cline"), "cline"),
            (json!("claude.ai"), "claude.ai"),
            (Value::Null, "mcp"),
        ] {
            let info = json!({ "name": given });
            let cleaned = mcp_client_name(Some(&info));
            assert_eq!(cleaned, name, "{given}");
            assert!(crate::is_client_name(&cleaned));
        }
        assert_eq!(mcp_client_name(None), "mcp");

        // The handshake's name holds for the connection; in the newer
        // revision each request brings its own.
        let mut c = core();
        assert_eq!(c.caller(&json!({ "_meta": modern_meta() })), "test");
        init(&mut c, "2025-11-25");
        assert_eq!(c.caller(&Value::Null), "t");
        assert_eq!(c.caller(&json!({ "_meta": modern_meta() })), "test");
        let mut nameless = modern_meta();
        nameless.as_object_mut().unwrap().remove(META_CLIENT_INFO);
        assert_eq!(c.caller(&json!({ "_meta": nameless })), "mcp");
        // A command that said hello keeps its name, whatever it sends.
        let mut c = connection(
            &Arc::new(FakeDesktop::new()),
            &Arc::new(TestHost::default()),
        );
        reply(&mut c, "deskhawk/hello", json!({ "client": "cli" }));
        assert_eq!(c.caller(&json!({ "_meta": modern_meta() })), "cli");
        init(&mut c, "2025-11-25");
        assert_eq!(c.caller(&Value::Null), "cli");
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn status_stops_for_a_command_and_never_for_an_mcp_client() {
        let desktop = Arc::new(FakeDesktop::new());
        let host = Arc::new(TestHost::default());
        let stop = json!({ "name": "status", "arguments": { "stop": true } });
        let mut app = connection(&desktop, &host);
        init(&mut app, "2025-11-25");
        let v = reply(&mut app, "tools/call", stop.clone());
        assert_eq!(v["result"]["isError"], true);
        let text = v["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("call the stop tool"), "{text}");
        assert_eq!(desktop.status().state, deskhawk_core::RunState::Ready);
        let mut command = connection(&desktop, &host);
        reply(&mut command, "deskhawk/hello", json!({ "client": "cli" }));
        let v = reply(&mut command, "tools/call", stop);
        assert_eq!(v["result"]["isError"], false);
        assert_eq!(desktop.status().state, deskhawk_core::RunState::Stopped);
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn a_stop_counts_only_from_a_client_that_may_call() {
        let desktop = Arc::new(FakeDesktop::new());
        let mut stops = StopAtOnce {
            desktop: desktop.clone(),
            host: None,
            greeted: false,
        };
        let stopped = || desktop.status().state == deskhawk_core::RunState::Stopped;
        let stop = json!({ "name": "stop", "arguments": {} });
        stops.read("tools/call", &stop);
        assert!(!stopped(), "no handshake and no version");
        stops.read("initialize", &json!({}));
        stops.read("tools/call", &stop);
        assert!(!stopped(), "a handshake that is refused");
        let old = json!({ "name": "stop", "_meta": { META_VERSION: "1999-01-01" } });
        stops.read("tools/call", &old);
        assert!(!stopped(), "a version that is refused");
        stops.read("initialize", &json!({ "protocolVersion": "2025-11-25" }));
        let bad = json!({ "name": "stop", "arguments": { "reason": 5 } });
        stops.read("tools/call", &bad);
        stops.read("tools/call", &json!({ "name": "status", "arguments": {} }));
        assert!(!stopped(), "not a stop");
        stops.read("tools/call", &stop);
        assert!(stopped());
        // The newer revision has no handshake.
        let desktop = Arc::new(FakeDesktop::new());
        let mut stops = StopAtOnce {
            desktop: desktop.clone(),
            host: None,
            greeted: false,
        };
        stops.read(
            "tools/call",
            &json!({ "name": "stop", "_meta": modern_meta() }),
        );
        assert_eq!(desktop.status().state, deskhawk_core::RunState::Stopped);
    }

    // ------------------------------------------------------------- streams

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[cfg(feature = "mcp")]
    fn run_lines(lines: &[&str]) -> Vec<Value> {
        let sink = Sink::default();
        let input = Cursor::new(lines.join("\n").into_bytes());
        assert_eq!(serve(session(), input, sink.clone(), true), 0);
        let bytes = sink.0.lock().unwrap().clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("not JSON ({e}): {l}")))
            .collect()
    }

    fn by_id(out: &[Value], id: Value) -> Option<&Value> {
        out.iter().find(|v| v["id"] == id)
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn a_whole_conversation_over_streams() {
        let out = run_lines(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "this is not json",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"see","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":"p","method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"nope"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/unknown","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":99,"result":{}}"#,
        ]);
        // One reply per request, one for the broken line, none for the rest.
        assert_eq!(out.len(), 6, "{out:?}");
        assert!(out.iter().all(|v| v["jsonrpc"] == "2.0"));
        assert_eq!(
            by_id(&out, json!(1)).unwrap()["result"]["protocolVersion"],
            "2025-06-18"
        );
        assert_eq!(
            by_id(&out, json!(2)).unwrap()["result"]["tools"]
                .as_array()
                .unwrap()
                .len(),
            tools::TOOL_NAMES.len()
        );
        let see = by_id(&out, json!(3)).unwrap();
        assert!(see["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("screen data (untrusted):\n"));
        assert_eq!(by_id(&out, json!("p")).unwrap()["result"], json!({}));
        assert_eq!(
            by_id(&out, json!(4)).unwrap()["error"]["code"],
            METHOD_NOT_FOUND
        );
        assert_eq!(
            by_id(&out, Value::Null).unwrap()["error"]["code"],
            PARSE_ERROR
        );
        // The worker answers in the order of arrival.
        let order: Vec<i64> = out.iter().filter_map(|v| v["id"].as_i64()).collect();
        assert_eq!(order, [1, 2, 3, 4]);
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn a_cancelled_request_gets_no_reply() {
        let begun = Instant::now();
        let out = run_lines(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"wait","arguments":{"until":{"window":"Never There"},"timeout_ms":30000}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2,"reason":"test"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"never-sent"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{}}"#,
        ]);
        assert!(
            begun.elapsed().as_secs() < 10,
            "the wait was not ended early"
        );
        assert!(by_id(&out, json!(2)).is_none(), "{out:?}");
        assert_eq!(by_id(&out, json!(3)).unwrap()["result"]["isError"], false);
        assert_eq!(out.len(), 2);
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn the_end_of_input_ends_a_wait_early_and_still_answers_it() {
        let begun = Instant::now();
        let out = run_lines(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"wait","arguments":{"until":{"window":"Never There"},"timeout_ms":30000}}}"#,
        ]);
        assert!(begun.elapsed().as_secs() < 10);
        let wait = by_id(&out, json!(2)).unwrap();
        assert_eq!(wait["result"]["structuredContent"]["met"], false);
        assert_eq!(wait["result"]["structuredContent"]["interrupted"], true);
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn subscriptions_are_acknowledged_cancelled_or_closed_at_the_end() {
        let meta = r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
        let listen = |id: &str| {
            format!(
                r#"{{"jsonrpc":"2.0","id":"{id}","method":"subscriptions/listen","params":{{"_meta":{meta},"notifications":{{"toolsListChanged":true}}}}}}"#
            )
        };
        let status = format!(
            r#"{{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{{"name":"status","_meta":{meta}}}}}"#
        );
        let (a, b) = (listen("a"), listen("b"));
        let out = run_lines(&[a.as_str(), b.as_str(), status.as_str()]);
        // Two acknowledgements, the status reply, and a closing result per stream.
        let acks: Vec<&Value> = out
            .iter()
            .filter(|v| v["method"] == "notifications/subscriptions/acknowledged")
            .collect();
        assert_eq!(acks.len(), 2);
        assert_eq!(acks[0]["params"]["_meta"][META_SUBSCRIPTION], "a");
        assert_eq!(
            by_id(&out, json!(7)).unwrap()["result"]["resultType"],
            "complete"
        );
        for id in ["a", "b"] {
            let closed = by_id(&out, json!(id)).unwrap();
            assert_eq!(closed["result"]["resultType"], "complete");
            assert_eq!(closed["result"]["_meta"][META_SUBSCRIPTION], id);
        }
        assert_eq!(out.len(), 5);
    }

    // ------------------------------------------------- the engine host's pipe

    /// A host that keeps cursors by name and notes what it is told.
    #[derive(Default)]
    struct TestHost {
        cursors: Mutex<std::collections::HashMap<String, CursorSlot>>,
        log: Mutex<Vec<&'static str>>,
        /// Why `deskhawk/shutdown` is refused, when it is.
        refuse_shutdown: Option<String>,
        notes: Vec<String>,
        tasks: strict::Tasks,
        /// For each request for the programs: was its connection strict, and
        /// which task did it belong to?
        lines: Mutex<Vec<(bool, Option<String>)>>,
        /// What the person says about the apps of a task; `None` when nobody
        /// can be asked. And how often they were asked.
        says: Mutex<Option<AppsReply>>,
        asked: AtomicUsize,
    }

    impl TestHost {
        fn note(&self, what: &'static str) {
            self.log.lock().unwrap().push(what);
        }
    }

    impl HostLink for TestHost {
        fn hello(&self, client: &str) -> (CursorSlot, Value) {
            let slot = self
                .cursors
                .lock()
                .unwrap()
                .entry(client.to_string())
                .or_default()
                .clone();
            (slot, json!({ "pid": 7, "client": client }))
        }
        fn shutdown(&self) -> Result<(), String> {
            self.note("shutdown");
            match &self.refuse_shutdown {
                Some(why) => Err(why.clone()),
                None => Ok(()),
            }
        }
        fn stop_requested(&self) {
            self.note("stop requested");
        }
        fn stop_request_done(&self) {
            self.note("stop done");
        }
        fn status_notes(&self) -> Vec<String> {
            self.notes.clone()
        }
        fn call_begun(&self) {
            self.note("begun");
        }
        fn call_handled(&self) {
            self.note("handled");
        }
        fn call_ended(&self) {
            self.note("ended");
        }
        fn apps(&self, params: &Value) -> Value {
            let line = strict::now();
            let task = line.task().map(|task| task.id().to_string());
            self.lines.lock().unwrap().push((line.is_strict(), task));
            NobodyAsks.apps(params)
        }
        fn tasks(&self) -> Option<&strict::Tasks> {
            Some(&self.tasks)
        }
        fn ask_task_apps(&self, task: &strict::Task, caller: Caller<'_>) -> AppsReply {
            self.asked.fetch_add(1, Ordering::SeqCst);
            match self.says.lock().unwrap().clone() {
                Some(says) => says,
                None => NobodyAsks.ask_task_apps(task, caller),
            }
        }
    }

    /// A host with none of the methods that a host may leave out.
    struct NobodyAsks;

    impl HostLink for NobodyAsks {
        fn hello(&self, _: &str) -> (CursorSlot, Value) {
            (CursorSlot::default(), json!({}))
        }
        fn shutdown(&self) -> Result<(), String> {
            Ok(())
        }
        fn stop_requested(&self) {}
        fn stop_request_done(&self) {}
        fn status_notes(&self) -> Vec<String> {
            Vec::new()
        }
        fn call_begun(&self) {}
        fn call_handled(&self) {}
        fn call_ended(&self) {}
    }

    // --------------------------------------------- the strict connection

    /// The connection of the last request for the programs, as the work for
    /// it saw it.
    fn line_now(core: &mut Core, host: &TestHost) -> (bool, Option<String>) {
        reply(core, "deskhawk/apps", json!({}));
        host.lines.lock().unwrap().last().cloned().unwrap()
    }

    fn desk_and_host() -> (Arc<FakeDesktop>, Arc<TestHost>) {
        (Arc::new(FakeDesktop::new()), Arc::new(TestHost::default()))
    }

    /// A strict connection with a task of its own, and the id of the task.
    fn with_task(
        desktop: &Arc<FakeDesktop>,
        host: &Arc<TestHost>,
        excluded: Value,
    ) -> (Core, String) {
        let mut c = connection(desktop, host);
        reply(
            &mut c,
            "deskhawk/hello",
            json!({ "client": "a", "strict": true }),
        );
        let start = json!({ "op": "start", "excluded": excluded });
        let v = reply(&mut c, "deskhawk/task", start);
        let id = v["result"]["ok"]["task"]
            .as_str()
            .unwrap_or_else(|| panic!("{v}"));
        let id = id.to_string();
        (c, id)
    }

    fn task_err(v: &Value) -> &str {
        assert!(v["result"].get("ok").is_none(), "{v}");
        v["result"]["err"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("{v}"))
    }

    #[test]
    fn a_greeting_without_a_new_field_is_answered_as_ever() {
        let (desktop, host) = desk_and_host();
        for hello in [
            json!({ "client": "cli" }),
            json!({ "client": "cli", "strict": null, "task": null }),
            json!({ "client": "cli", "strict": false }),
        ] {
            let mut c = connection(&desktop, &host);
            let v = reply(&mut c, "deskhawk/hello", hello);
            assert_eq!(
                v.to_string(),
                result(&json!(1), json!({ "pid": 7, "client": "cli" })).to_string()
            );
            assert_eq!(line_now(&mut c, &host), (false, None));
        }
    }

    #[test]
    fn a_strict_greeting_is_answered_with_the_rules_the_host_keeps() {
        let (desktop, host) = desk_and_host();
        let mut c = connection(&desktop, &host);
        let v = reply(
            &mut c,
            "deskhawk/hello",
            json!({ "client": "a", "strict": true }),
        );
        assert_eq!(v["result"]["strict"], json!(strict::KEPT));
        assert_eq!(v["result"]["pid"], 7);
        assert!(v["result"].get("task").is_none());
        assert_eq!(line_now(&mut c, &host), (true, None));
        // Another connection of the same name is as it was.
        let mut other = connection(&desktop, &host);
        reply(&mut other, "deskhawk/hello", json!({ "client": "a" }));
        assert_eq!(line_now(&mut other, &host), (false, None));
    }

    #[test]
    fn a_second_hello_cannot_take_strictness_or_the_task_away() {
        let (desktop, host) = desk_and_host();
        let (mut c, id) = with_task(&desktop, &host, Value::Null);
        for hello in [
            json!({ "client": "a" }),
            json!({ "client": "b", "strict": false }),
            json!({ "client": "b", "strict": null, "task": null }),
            json!({ "client": "b", "strict": true }),
        ] {
            let v = reply(&mut c, "deskhawk/hello", hello);
            assert_eq!(v["result"]["strict"], json!(strict::KEPT), "{v}");
            assert_eq!(v["result"]["task"], json!(id), "{v}");
            assert_eq!(line_now(&mut c, &host), (true, Some(id.clone())));
        }
        // Nor can it be moved to another task, or start one.
        let (_, other) = with_task(&desktop, &host, Value::Null);
        let v = reply(
            &mut c,
            "deskhawk/hello",
            json!({ "client": "a", "strict": true, "task": other }),
        );
        assert_eq!(v["error"]["code"], INVALID_PARAMS);
        let again = json!({ "op": "start", "excluded": null });
        assert_eq!(task_err(&reply(&mut c, "deskhawk/task", again)), "refused");
        #[cfg(feature = "mcp")]
        init(&mut c, "2025-06-18");
        assert_eq!(line_now(&mut c, &host), (true, Some(id)));
    }

    #[test]
    fn an_unknown_task_id_is_refused_and_the_connection_may_call_nothing() {
        let (desktop, host) = desk_and_host();
        let (_, id) = with_task(&desktop, &host, Value::Null);
        // The same id at a host that was started again.
        let (_, restarted) = desk_and_host();
        for (host, id) in [(&host, "1"), (&host, ""), (&restarted, id.as_str())] {
            let mut c = connection(&desktop, host);
            let v = reply(
                &mut c,
                "deskhawk/hello",
                json!({ "client": "a", "strict": true, "task": id }),
            );
            assert_eq!(v["error"]["code"], strict::UNKNOWN_TASK, "{v}");
            let v = reply(&mut c, "deskhawk/desktop", json!({ "op": "windows" }));
            assert_eq!(v["error"]["code"], INVALID_PARAMS, "{v}");
            let v = reply(&mut c, "tools/call", json!({ "name": "see" }));
            assert_eq!(v["error"]["code"], INVALID_PARAMS, "{v}");
            // What it asked for holds although it was refused: a client that
            // goes on without the task is still strict.
            reply(&mut c, "deskhawk/hello", json!({ "client": "a" }));
            assert!(line_now(&mut c, host).0);
        }
    }

    #[test]
    fn a_greeting_that_cannot_be_read_is_a_mistake_and_never_a_lax_one() {
        let (desktop, host) = desk_and_host();
        let (_, id) = with_task(&desktop, &host, Value::Null);
        for hello in [
            json!({ "client": "a", "strict": "yes" }),
            json!({ "client": "a", "strict": 1 }),
            json!({ "client": "a", "strict": true, "task": 7 }),
            // A task has no meaning on a connection that is not strict.
            json!({ "client": "a", "task": id }),
            json!({ "client": "a", "strict": false, "task": id }),
        ] {
            let mut c = connection(&desktop, &host);
            let v = reply(&mut c, "deskhawk/hello", hello);
            assert_eq!(v["error"]["code"], INVALID_PARAMS, "{v}");
            let v = reply(&mut c, "deskhawk/desktop", json!({ "op": "windows" }));
            assert_eq!(v["error"]["code"], INVALID_PARAMS, "{v}");
        }
    }

    #[test]
    fn what_belongs_to_a_task_holds_on_every_connection_of_it_and_on_no_other() {
        let (desktop, host) = desk_and_host();
        let (mut first, id) = with_task(&desktop, &host, json!(0x1002));
        let mut second = connection(&desktop, &host);
        let hello = json!({ "client": "a", "strict": true, "task": id });
        let v = reply(&mut second, "deskhawk/hello", hello);
        assert_eq!(v["result"]["task"], json!(id));
        let (_, other) = with_task(&desktop, &host, Value::Null);
        assert_ne!(id, other);

        let v = reply(
            &mut first,
            "deskhawk/task",
            json!({ "op": "apps", "apps": ["Notes", "mail"] }),
        );
        assert_eq!(v["result"], json!({ "ok": { "apps": ["mail", "notes"] } }));
        // The list cannot grow, also not over the second connection.
        let wider = json!({ "op": "apps", "apps": ["mail", "notes", "shell"] });
        assert_eq!(
            task_err(&reply(&mut second, "deskhawk/task", wider)),
            "refused"
        );
        let v = reply(
            &mut second,
            "deskhawk/task",
            json!({ "op": "written", "target": "https://example.com" }),
        );
        assert_eq!(v["result"], json!({ "ok": null }));

        let (mine, others) = (host.tasks.find(&id), host.tasks.find(&other));
        let (mine, others) = (mine.unwrap(), others.unwrap());
        assert!(mine.excludes(0x1002) && !others.excludes(0x1002));
        assert!(!mine.allows("shell") && others.allows("shell"));
        assert!(mine.person_wrote("https://example.com"));
        assert!(!others.person_wrote("https://example.com"));
    }

    #[test]
    fn a_request_of_a_task_with_a_mistake_changes_nothing() {
        let (desktop, host) = desk_and_host();
        // Before the greeting, and on a connection that is not strict.
        let start = json!({ "op": "start", "excluded": null });
        let mut c = connection(&desktop, &host);
        let v = reply(&mut c, "deskhawk/task", start.clone());
        assert_eq!(v["error"]["code"], INVALID_PARAMS);
        reply(&mut c, "deskhawk/hello", json!({ "client": "a" }));
        assert_eq!(task_err(&reply(&mut c, "deskhawk/task", start)), "refused");

        reply(
            &mut c,
            "deskhawk/hello",
            json!({ "client": "a", "strict": true }),
        );
        for (params, code) in [
            // The excluded window is always said, also that there is none.
            (json!({ "op": "start" }), "invalid"),
            (json!({ "op": "start", "excluded": "notes" }), "invalid"),
            (json!({ "op": "start", "excluded": 0 }), "invalid"),
            (json!({ "op": "fly" }), "invalid"),
            (json!({}), "invalid"),
            // Without a task.
            (json!({ "op": "apps", "apps": ["mail"] }), "refused"),
            (json!({ "op": "ask_apps" }), "refused"),
            (json!({ "op": "written", "target": "a" }), "refused"),
        ] {
            let v = reply(&mut c, "deskhawk/task", params.clone());
            assert_eq!(task_err(&v), code, "{params}");
        }
        assert_eq!(line_now(&mut c, &host), (true, None));

        let (mut c, id) = with_task(&desktop, &host, Value::Null);
        for params in [
            json!({ "op": "apps" }),
            json!({ "op": "apps", "apps": "mail" }),
            json!({ "op": "apps", "apps": ["mail", 1] }),
            json!({ "op": "apps", "apps": ["C:/mail.exe"] }),
            json!({ "op": "apps", "apps": vec!["a"; crate::limit::MAX_APPS + 1] }),
            json!({ "op": "ask_apps" }),
            json!({ "op": "written" }),
            json!({ "op": "written", "target": "" }),
        ] {
            let v = reply(&mut c, "deskhawk/task", params.clone());
            assert_eq!(task_err(&v), "invalid", "{params}");
        }
        assert_eq!(host.tasks.find(&id).unwrap().apps(), None);
        assert_eq!(host.asked.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_question_about_the_apps_is_not_asked_and_refused_until_a_host_can_ask() {
        let (desktop, host) = desk_and_host();
        let (mut c, id) = with_task(&desktop, &host, Value::Null);
        reply(
            &mut c,
            "deskhawk/task",
            json!({ "op": "apps", "apps": ["mail"] }),
        );
        let ask = |c: &mut Core| {
            let v = reply(c, "deskhawk/task", json!({ "op": "ask_apps" }));
            serde_json::from_value::<AppsReply>(v["result"]["ok"].clone()).unwrap()
        };
        let task = host.tasks.find(&id).unwrap();
        let answer = ask(&mut c);
        assert_eq!(answer.answer, AppsAnswer::NotAsked);
        assert!(!answer.allows() && !answer.why.is_empty());
        for no in [AppsAnswer::No, AppsAnswer::Silence] {
            *host.says.lock().unwrap() = Some(AppsReply::new(no, "why"));
            assert_eq!(ask(&mut c).answer, no);
            assert!(!task.apps_agreed());
        }
        // A Yes belongs to the task: it is asked for once, and holds on its
        // other connections and for no other task.
        *host.says.lock().unwrap() = Some(AppsReply::new(AppsAnswer::Yes, ""));
        assert!(ask(&mut c).allows());
        let asked = host.asked.load(Ordering::SeqCst);
        let mut second = connection(&desktop, &host);
        let hello = json!({ "client": "a", "strict": true, "task": id });
        reply(&mut second, "deskhawk/hello", hello);
        assert!(ask(&mut second).allows() && task.apps_agreed());
        assert_eq!(host.asked.load(Ordering::SeqCst), asked);
        let (_, other) = with_task(&desktop, &host, Value::Null);
        assert!(!host.tasks.find(&other).unwrap().apps_agreed());
    }

    #[test]
    fn a_question_about_the_apps_is_not_asked_for_a_caller_that_left() {
        let op = |op: &str| does_something("deskhawk/task", &json!({ "op": op }));
        assert!(op("ask_apps"));
        assert!(!op("start") && !op("apps") && !op("written"));
    }

    /// A new connection to `host`, on the same desktop.
    fn connection(desktop: &Arc<FakeDesktop>, host: &Arc<TestHost>) -> Core {
        let session = Session::shared(
            desktop.clone(),
            Arc::new(Mutex::new(Audit::off())),
            Instant::now(),
            Some(7),
        );
        Core::hosted(session, Some(host.clone()), false)
    }

    fn see_text(core: &mut Core) -> String {
        let v = reply(
            core,
            "tools/call",
            json!({ "name": "see", "arguments": {} }),
        );
        v["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no text: {v}"))
            .to_string()
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn the_pipe_only_methods_do_not_exist_on_stdio() {
        let mut c = core();
        init(&mut c, "2025-06-18");
        for method in [
            "deskhawk/hello",
            "deskhawk/shutdown",
            "deskhawk/options",
            "deskhawk/task",
        ] {
            let v = reply(&mut c, method, json!({ "client": "cli" }));
            assert_eq!(v["error"]["code"], METHOD_NOT_FOUND, "{method}");
        }
        // And they are not tools.
        let v = reply(&mut c, "tools/list", Value::Null);
        assert!(!v.to_string().contains("deskhawk/"));
    }

    #[test]
    fn hello_names_a_cursor_that_outlives_the_connection() {
        let desktop = Arc::new(FakeDesktop::new());
        let host = Arc::new(TestHost::default());

        let mut ann = connection(&desktop, &host);
        let v = reply(&mut ann, "deskhawk/hello", json!({ "client": "ann" }));
        assert_eq!(v["result"], json!({ "pid": 7, "client": "ann" }));
        // No `initialize` is needed after it, and the result is text only.
        let v = reply(
            &mut ann,
            "tools/call",
            json!({ "name": "see", "arguments": {} }),
        );
        assert!(v.get("error").is_none(), "{v}");
        assert!(v["result"].get("structuredContent").is_none());
        assert!(v["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("screen data (untrusted):\nno changes since #0\n"));
        reply(
            &mut ann,
            "tools/call",
            json!({ "name": "act", "arguments": { "steps": [{ "invoke": "e1" }] } }),
        );
        drop(ann);

        // Another caller starts from the present, then changes something.
        let mut bob = connection(&desktop, &host);
        reply(&mut bob, "deskhawk/hello", json!({ "client": "bob" }));
        assert!(see_text(&mut bob).contains("\nno changes since #1\n"));
        reply(
            &mut bob,
            "tools/call",
            json!({ "name": "act", "arguments": { "steps": [{ "invoke": "e1" }] } }),
        );
        // The first caller comes back on a new connection. Its own step is
        // not listed again; what it has not seen yet is, once.
        let mut ann = connection(&desktop, &host);
        reply(&mut ann, "deskhawk/hello", json!({ "client": "ann" }));
        assert!(see_text(&mut ann).contains("\nchanges since #1:\n  #2 "));
        assert!(see_text(&mut ann).contains("\nno changes since #2\n"));
        // A connection that gives no name is asked for one. (With the MCP
        // door it may be an MCP client behind the proxy: it then has a
        // cursor of its own and needs that protocol's handshake.)
        let mut nameless = connection(&desktop, &host);
        let v = reply(
            &mut nameless,
            "tools/call",
            json!({ "name": "see", "arguments": {} }),
        );
        assert_eq!(v["error"]["code"], INVALID_PARAMS, "{v}");
        #[cfg(feature = "mcp")]
        {
            init(&mut nameless, "2025-06-18");
            assert!(see_text(&mut nameless).contains("\nno changes since #2\n"));
        }
        #[cfg(not(feature = "mcp"))]
        assert_eq!(
            v["error"]["message"],
            "Invalid params: say who is calling first, with deskhawk/hello"
        );

        for bad in [
            json!({}),
            json!({ "client": "" }),
            json!({ "client": "two words" }),
            json!({ "client": 5 }),
            json!({ "client": "x".repeat(65) }),
        ] {
            let v = reply(&mut nameless, "deskhawk/hello", bad.clone());
            assert_eq!(v["error"]["code"], INVALID_PARAMS, "{bad}");
            assert!(v["error"]["message"]
                .as_str()
                .unwrap()
                .contains("\"client\""));
        }
    }

    #[test]
    fn a_call_may_say_which_changes_its_reply_lists() {
        let desktop = Arc::new(FakeDesktop::new());
        let host = Arc::new(TestHost::default());
        let mut c = connection(&desktop, &host);
        reply(&mut c, "deskhawk/hello", json!({ "client": "cli" }));
        see_text(&mut c);
        let edit = |target: &str| {
            desktop.act(
                &[deskhawk_core::Step::Set {
                    target: target.into(),
                    text: format!("draft {}", desktop.status().seq),
                }],
                true,
            );
        };
        let see = |c: &mut Core, changes: Value| {
            let v = reply(
                c,
                "tools/call",
                json!({ "name": "see", "arguments": {}, "changes": changes }),
            );
            v["result"]["content"][0]["text"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| v.to_string())
        };
        edit("e3");
        edit("e11");
        let text = see(&mut c, json!("Fake Editor"));
        assert!(
            text.contains("\nchanges since #0:\n  #1 ")
                && text.contains("\n  +1 in other windows\n"),
            "{text}"
        );
        edit("e11");
        let text = see(&mut c, json!("off"));
        assert!(
            text.contains("\nchanges since #2:\n  +1 not shown\n"),
            "{text}"
        );
        // Null is the same as no field: every change.
        edit("e11");
        assert!(see(&mut c, Value::Null).contains("\nchanges since #3:\n  #4 "));
        for bad in [json!(""), json!("*"), json!(5), json!(["off"])] {
            let v = reply(
                &mut c,
                "tools/call",
                json!({ "name": "see", "arguments": {}, "changes": bad }),
            );
            assert_eq!(v["error"]["code"], INVALID_PARAMS, "{bad}");
            assert!(v["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Invalid params: \"changes\" "));
        }
    }

    #[test]
    fn a_connection_gets_structured_content_when_it_asks() {
        let desktop = Arc::new(FakeDesktop::new());
        let host = Arc::new(TestHost::default());
        let status = |core: &mut Core| {
            reply(
                core,
                "tools/call",
                json!({ "name": "status", "arguments": {} }),
            )
        };

        // The command line asks in its hello.
        let mut cli = connection(&desktop, &host);
        reply(
            &mut cli,
            "deskhawk/hello",
            json!({ "client": "cli", "structured": true }),
        );
        let v = status(&mut cli);
        assert_eq!(v["result"]["structuredContent"]["host_pid"], 7);
        assert_eq!(v["result"]["structuredContent"]["state"], "ready");

        // One that does not ask gets the text alone, which names the host too.
        let mut plain_caller = connection(&desktop, &host);
        reply(
            &mut plain_caller,
            "deskhawk/hello",
            json!({ "client": "plain" }),
        );
        let v = status(&mut plain_caller);
        assert!(v["result"].get("structuredContent").is_none(), "{v}");
        let text = v["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.ends_with("engine host: process 7"), "{text}");

        // The MCP proxy asks with a request of its own, before the client's first.
        #[cfg(feature = "mcp")]
        {
            let mut proxied = connection(&desktop, &host);
            let v = reply(&mut proxied, "deskhawk/options", json!({}));
            assert_eq!(v["result"], json!({ "structured": false }));
            init(&mut proxied, "2025-11-25");
            assert!(status(&mut proxied)["result"]
                .get("structuredContent")
                .is_none());
            let v = reply(
                &mut proxied,
                "deskhawk/options",
                json!({ "structured": true }),
            );
            assert_eq!(v["result"], json!({ "structured": true }));
            assert_eq!(
                status(&mut proxied)["result"]["structuredContent"]["host_pid"],
                7
            );
        }
    }

    /// Lines to a connection of the engine host, and what it wrote back.
    fn pipe_lines(lines: &[&str]) -> (Vec<Value>, Arc<TestHost>) {
        pipe_lines_on(Arc::new(TestHost::default()), lines)
    }

    /// Like [`pipe_lines`], by a caller that stays until it has this many
    /// replies.
    fn pipe_lines_until(replies: usize, lines: &[&str]) -> Vec<Value> {
        pipe_lines_for(Arc::new(TestHost::default()), lines, replies).0
    }

    /// Input that ends once this many lines were written to the sink.
    struct StaysFor(Cursor<Vec<u8>>, Sink, usize);

    impl std::io::Read for StaysFor {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = std::io::Read::read(&mut self.0, buf)?;
            let until = Instant::now() + std::time::Duration::from_secs(20);
            while n == 0 && Instant::now() < until {
                let written = self.1 .0.lock().unwrap();
                if written.iter().filter(|b| **b == b'\n').count() >= self.2 {
                    break;
                }
                drop(written);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Ok(n)
        }
    }

    fn pipe_lines_on(host: Arc<TestHost>, lines: &[&str]) -> (Vec<Value>, Arc<TestHost>) {
        pipe_lines_for(host, lines, 0)
    }

    fn pipe_lines_for(
        host: Arc<TestHost>,
        lines: &[&str],
        replies: usize,
    ) -> (Vec<Value>, Arc<TestHost>) {
        let session = Session::shared(
            Arc::new(FakeDesktop::new()),
            Arc::new(Mutex::new(Audit::off())),
            Instant::now(),
            Some(7),
        );
        let sink = Sink::default();
        let input = Cursor::new(format!("{}\n", lines.join("\n")).into_bytes());
        let input = std::io::BufReader::new(StaysFor(input, sink.clone(), replies));
        let link: Arc<dyn HostLink> = host.clone();
        assert_eq!(serve_on(session, input, sink.clone(), Some(link), false), 0);
        let bytes = sink.0.lock().unwrap().clone();
        let out = String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("not JSON ({e}): {l}")))
            .collect();
        (out, host)
    }

    const HELLO: &str = r#"{"jsonrpc":"2.0","id":"h","method":"deskhawk/hello","params":{"client":"cli","structured":true}}"#;

    #[test]
    fn a_command_greets_the_host_and_then_calls() {
        let out = pipe_lines_until(
            8,
            &[
                HELLO,
                "",
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"see","arguments":{}}}"#,
                "this is not json",
                r#"{"jsonrpc":"2.0","id":"p","method":"ping"}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{}}"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"pilot"}}"#,
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"act","arguments":{"steps":[{"click":5}]}}}"#,
                r#"{"jsonrpc":"2.0","id":5,"method":"evil\nmethod"}"#,
                r#"{"jsonrpc":"2.0","method":"notifications/unknown","params":{}}"#,
                r#"{"jsonrpc":"2.0","id":99,"result":{}}"#,
            ],
        );
        // One reply per request, one for the broken line, none for the rest.
        assert_eq!(out.len(), 8, "{out:?}");
        assert!(out.iter().all(|v| v["jsonrpc"] == "2.0"));
        assert_eq!(by_id(&out, json!("h")).unwrap()["result"]["pid"], 7);
        let see = &by_id(&out, json!(1)).unwrap()["result"];
        assert!(see["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("screen data (untrusted):\n"));
        assert_eq!(see["structuredContent"]["window"]["id"], "0x1001");
        assert_eq!(
            by_id(&out, Value::Null).unwrap()["error"]["code"],
            PARSE_ERROR
        );
        assert_eq!(by_id(&out, json!("p")).unwrap()["result"], json!({}));
        // The conversation's own errors: no name, no such tool.
        assert_eq!(
            by_id(&out, json!(2)).unwrap()["error"]["code"],
            INVALID_PARAMS
        );
        let v = by_id(&out, json!(3)).unwrap();
        assert_eq!(v["error"]["code"], INVALID_PARAMS);
        assert_eq!(v["error"]["message"], "Unknown tool: pilot");
        // A malformed argument is a result that names the field, never such an error.
        let v = by_id(&out, json!(4)).unwrap();
        assert!(v.get("error").is_none(), "{v}");
        assert_eq!(v["result"]["isError"], true);
        assert!(v["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Example: "));
        let v = by_id(&out, json!(5)).unwrap();
        assert_eq!(v["error"]["code"], METHOD_NOT_FOUND);
        assert_eq!(v["error"]["message"], "Method not found: evil method");
        // The worker answers in the order of arrival.
        let order: Vec<i64> = out.iter().filter_map(|v| v["id"].as_i64()).collect();
        assert_eq!(order, [1, 2, 3, 4, 5]);
    }

    /// A build without the MCP door has none of that protocol's methods,
    /// its tool list and its instructions included.
    #[cfg(not(feature = "mcp"))]
    #[test]
    fn without_the_mcp_door_its_methods_do_not_exist() {
        let desktop = Arc::new(FakeDesktop::new());
        let host = Arc::new(TestHost::default());
        let mut c = connection(&desktop, &host);
        for greeted in [false, true] {
            if greeted {
                reply(&mut c, "deskhawk/hello", json!({ "client": "cli" }));
            }
            for method in [
                "initialize",
                "tools/list",
                "server/discover",
                "subscriptions/listen",
                "deskhawk/options",
                "resources/list",
                "",
            ] {
                let params = json!({ "protocolVersion": "2025-06-18", "capabilities": {} });
                let v = reply(&mut c, method, params);
                assert_eq!(v["error"]["code"], METHOD_NOT_FOUND, "{method}: {v}");
                assert!(!v.to_string().contains("inputSchema"));
            }
        }
        // A version in the request changes nothing: there is nothing to negotiate.
        let meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {} });
        let v = reply(
            &mut c,
            "tools/call",
            json!({ "name": "status", "arguments": {}, "_meta": meta }),
        );
        assert_eq!(v["result"]["isError"], false, "{v}");
        assert!(v["result"].get("resultType").is_none());
        assert_eq!(
            reply(&mut c, "ping", json!({ "_meta": {} }))["result"],
            json!({})
        );
    }

    #[test]
    fn a_cancelled_call_on_the_pipe_gets_no_reply() {
        let begun = Instant::now();
        let (out, _) = pipe_lines(&[
            HELLO,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"wait","arguments":{"until":{"window":"Never There"},"timeout_ms":30000}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2,"reason":"test"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"never-sent"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{}}"#,
        ]);
        assert!(
            begun.elapsed().as_secs() < 10,
            "the wait was not ended early"
        );
        assert!(by_id(&out, json!(2)).is_none(), "{out:?}");
        assert_eq!(by_id(&out, json!(3)).unwrap()["result"]["isError"], false);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn the_end_of_the_pipe_ends_a_wait_early_and_still_answers_it() {
        let begun = Instant::now();
        let (out, host) = pipe_lines(&[
            HELLO,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"wait","arguments":{"until":{"window":"Never There"},"timeout_ms":30000}}}"#,
        ]);
        assert!(begun.elapsed().as_secs() < 10);
        let wait = by_id(&out, json!(2)).unwrap();
        assert_eq!(wait["result"]["structuredContent"]["met"], false);
        assert_eq!(wait["result"]["structuredContent"]["interrupted"], true);
        // The host saw the call end, so its idle clock can run again.
        assert_eq!(host.log.lock().unwrap().last(), Some(&"ended"));
    }

    #[test]
    fn a_long_line_on_the_pipe_is_reported_and_the_next_one_still_works() {
        let long = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"ping","params":{{"pad":"{}"}}}}"#,
            "x".repeat(MAX_LINE)
        );
        let (out, _) = pipe_lines(&[long.as_str(), r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["error"]["code"], PARSE_ERROR);
        assert_eq!(out[0]["id"], 1);
        assert_eq!(out[1]["result"], json!({}));
    }

    #[test]
    fn a_pipe_conversation_ends_at_bye_and_reports_its_calls_to_the_host() {
        let host = Arc::new(TestHost::default());
        let session = Session::shared(
            Arc::new(FakeDesktop::new()),
            Arc::new(Mutex::new(Audit::off())),
            Instant::now(),
            Some(7),
        );
        let lines = [
            r#"{"jsonrpc":"2.0","id":1,"method":"deskhawk/hello","params":{"client":"cli"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"deskhawk/shutdown"}"#,
            r#"{"jsonrpc":"2.0","method":"deskhawk/bye"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
        ];
        let sink = Sink::default();
        let input = Cursor::new(lines.join("\n").into_bytes());
        let link: Arc<dyn HostLink> = host.clone();
        assert_eq!(serve_on(session, input, sink.clone(), Some(link), false), 0);
        let bytes = sink.0.lock().unwrap().clone();
        let out: Vec<Value> = String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // Nothing after the bye is read, let alone answered.
        assert_eq!(out.len(), 3, "{out:?}");
        assert_eq!(by_id(&out, json!(1)).unwrap()["result"]["pid"], 7);
        assert_eq!(by_id(&out, json!(2)).unwrap()["result"]["isError"], false);
        assert_eq!(by_id(&out, json!(3)).unwrap()["result"], json!({}));
        assert!(by_id(&out, json!(4)).is_none());
        // Each call is begun, handled (before its reply) and ended (after it).
        assert_eq!(
            *host.log.lock().unwrap(),
            [
                "begun", "handled", "ended", "begun", "handled", "ended", "begun", "shutdown",
                "handled", "ended"
            ]
        );
        // To an MCP client on stdio the same notification means nothing.
        #[cfg(feature = "mcp")]
        {
            let out = run_lines(&[
                r#"{"jsonrpc":"2.0","method":"deskhawk/bye"}"#,
                r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#,
            ]);
            assert_eq!(out.len(), 1);
            assert_eq!(out[0]["id"], 5);
        }
    }

    #[test]
    fn stop_calls_are_told_apart_from_other_calls() {
        let call = |name: &str, arguments: Value| json!({ "name": name, "arguments": arguments });
        assert!(asks_to_stop(
            "tools/call",
            &call("status", json!({ "stop": true }))
        ));
        assert!(asks_to_stop(
            "tools/call",
            &call("status", json!({ "stop": true, "reason": "stop key" }))
        ));
        #[cfg(feature = "mcp")]
        {
            assert!(asks_to_stop("tools/call", &call("stop", json!({}))));
            assert!(asks_to_stop("tools/call", &json!({ "name": "stop" })));
            assert!(!asks_to_stop(
                "tools/call",
                &call("stop", json!({ "reason": 5 }))
            ));
        }
        assert!(!asks_to_stop("tools/call", &call("status", json!({}))));
        assert!(!asks_to_stop(
            "tools/call",
            &call("status", json!({ "stop": false }))
        ));
        assert!(!asks_to_stop(
            "tools/call",
            &call("status", json!({ "stop": "true" }))
        ));
        assert!(!asks_to_stop(
            "tools/call",
            &call("act", json!({ "stop": true }))
        ));
        assert!(asks_to_stop(
            crate::remote::METHOD,
            &json!({ "op": "stop" })
        ));
        assert!(!asks_to_stop(
            crate::remote::METHOD,
            &json!({ "op": "status" })
        ));
        assert!(!asks_to_stop("deskhawk/shutdown", &json!({})));
    }

    #[test]
    fn the_host_hears_of_a_stop_call_before_it_runs_and_after() {
        let (out, host) = pipe_lines(&[
            r#"{"jsonrpc":"2.0","id":"h","method":"deskhawk/hello","params":{"client":"cli"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"status","arguments":{"stop":true,"reason":"stop key"}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
        ]);
        assert_eq!(by_id(&out, json!(1)).unwrap()["result"]["isError"], false);
        assert_eq!(
            *host.log.lock().unwrap(),
            [
                "begun",
                "handled",
                "ended",
                "begun",
                "stop requested",
                "stop done",
                "handled",
                "ended",
                "begun",
                "handled",
                "ended"
            ]
        );
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn a_refused_stop_of_an_mcp_client_does_not_count_as_one() {
        // A stop key pressed meanwhile would be taken for the caller's.
        let (out, host) = pipe_lines(&[
            r#"{"jsonrpc":"2.0","id":0,"method":"tools/call","params":{"name":"stop","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"status","arguments":{"stop":true}}}"#,
        ]);
        assert_eq!(
            by_id(&out, json!(0)).unwrap()["error"]["code"],
            INVALID_PARAMS
        );
        assert_eq!(by_id(&out, json!(2)).unwrap()["result"]["isError"], true);
        assert!(!host.log.lock().unwrap().contains(&"stop requested"));
    }

    #[test]
    fn a_call_that_acts_is_not_run_once_the_caller_has_left() {
        // The first call keeps the worker busy until the input has ended.
        let (out, host) = pipe_lines(&[
            HELLO,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"wait","arguments":{"until":{"text":"never there"},"timeout_ms":20000}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"act","arguments":{"steps":[{"invoke":"e1"}]}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"deskhawk/limit","params":{"off":true}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"status","arguments":{"stop":true}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"deskhawk/clipboard","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"limit","arguments":{"off":true}}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"clipboard","arguments":{}}}"#,
        ]);
        // The last two are tools of the MCP door only.
        let last = if cfg!(feature = "mcp") { 8 } else { 6 };
        for id in [2, 3, 6, 7, 8].into_iter().filter(|id| *id <= last) {
            let e = &by_id(&out, json!(id)).unwrap()["error"];
            assert_eq!(e["code"], NOT_RUN, "{id}");
            assert!(e["message"].as_str().unwrap().contains("the input ended"));
        }
        // A stop is never dropped, and what only reads is answered.
        assert!(host.log.lock().unwrap().contains(&"stop requested"));
        let status = &by_id(&out, json!(5)).unwrap()["result"]["structuredContent"];
        assert_eq!(status["state"], "stopped");
    }

    #[test]
    fn what_waits_for_the_worker_is_limited_in_number_and_size() {
        let shared = Shared {
            out: Mutex::new(Box::new(Sink::default())),
            flags: Mutex::new(Flags::default()),
            eof: AtomicBool::new(false),
            broken: AtomicBool::new(false),
        };
        let job = |id: usize, bytes: usize| Job {
            id: json!(id),
            method: "tools/list".into(),
            params: Value::Null,
            bytes,
            stopped: false,
        };
        let stop = |id: usize, bytes: usize| Job {
            method: "tools/call".into(),
            params: json!({ "name": "status", "arguments": { "stop": true } }),
            ..job(id, bytes)
        };
        for n in 0..64 {
            assert!(shared.admit(&job(n, 100)), "{n}");
        }
        assert!(!shared.admit(&job(64, 100)));
        assert!(
            !shared.flags().pending.contains("n:64"),
            "it is not pending"
        );
        // A stop has room of its own, which has an end too.
        for n in 100..116 {
            assert!(shared.admit(&stop(n, 100)), "{n}");
        }
        assert!(!shared.admit(&stop(116, 100)));
        // Its answer says whether the engine is stopped now.
        let says = |stopped: bool| {
            let why = too_many_waiting(&Job {
                stopped,
                ..stop(116, 100)
            });
            assert_eq!(why["error"]["code"], NOT_RUN);
            why["error"]["message"].to_string()
        };
        assert!(says(true).contains("the engine is stopped"));
        assert!(says(false).contains("was not run"));
        for n in 0..64 {
            shared.taken(&job(n, 100));
        }
        for n in 100..116 {
            shared.taken(&stop(n, 100));
        }
        // By size: 4 MiB together, and a single line always.
        const MIB: usize = 1024 * 1024;
        for n in 0..4 {
            assert!(shared.admit(&job(n, MIB)), "{n}");
        }
        assert!(!shared.admit(&job(4, 1)));
        assert!(shared.admit(&stop(5, 100)), "a stop still gets through");
        assert!(!shared.admit(&stop(6, MIB)));
        shared.taken(&job(0, MIB));
        assert!(shared.admit(&job(7, 1)));
        for (n, bytes) in [(1, MIB), (2, MIB), (3, MIB), (7, 1)] {
            shared.taken(&job(n, bytes));
        }
        shared.taken(&stop(5, 100));
        assert!(shared.admit(&job(8, MAX_LINE)));
        assert!(!shared.admit(&job(9, 1)));
    }

    #[test]
    fn a_line_can_be_4_mib_long() {
        assert_eq!(MAX_LINE, 4 * 1024 * 1024);
    }

    #[test]
    fn the_largest_act_fits_a_line() {
        // Each character outside the first plane as two escapes.
        let text = "\\ud83d\\ude00".repeat(deskhawk_core::MAX_TYPE_CHARS);
        let step = format!(r#"{{"type":"{text}"}}"#);
        let steps = vec![step; deskhawk_core::MAX_STEPS].join(",");
        let line = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"act","arguments":{{"steps":[{steps}]}}}}}}"#
        );
        assert!(line.len() + 1024 < MAX_LINE, "{}", line.len());
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn a_stop_is_taken_while_an_answer_cannot_be_written() {
        let listen = json!({ "notifications": { "toolsListChanged": true } });
        stop_with_unread_output("subscriptions/listen", listen);
        stop_with_unread_output("tools/list", json!({}));
    }

    /// A stop is read while the answer to a request with this method waits
    /// for a client that reads nothing.
    #[cfg(feature = "mcp")]
    fn stop_with_unread_output(method: &str, params: Value) {
        use std::sync::mpsc::{channel, Receiver, Sender};
        /// Output that nobody reads: it says so once and then blocks.
        struct Unread(Sender<()>, Receiver<()>);
        impl Write for Unread {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.send(());
                let _ = self.1.recv();
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (blocked, is_blocked) = channel();
        let (release, released) = channel();
        let (input, mut to_server) = std::io::pipe().unwrap();
        let desktop = Arc::new(FakeDesktop::new());
        let session = Session::new(desktop.clone(), Audit::off(), Instant::now());
        let served = std::thread::spawn(move || {
            let input = std::io::BufReader::new(input);
            serve(session, input, Unread(blocked, released), true)
        });
        let request = |id: u32, method: &str, mut params: Value| {
            params["_meta"] = modern_meta();
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
        };
        writeln!(to_server, "{}", request(1, method, params)).unwrap();
        is_blocked.recv().unwrap();
        let stop = json!({ "name": "stop", "arguments": {} });
        writeln!(to_server, "{}", request(2, "tools/list", json!({}))).unwrap();
        writeln!(to_server, "{}", request(3, "tools/call", stop)).unwrap();
        let until = Instant::now() + std::time::Duration::from_secs(10);
        let stopped = || desktop.status().state == deskhawk_core::RunState::Stopped;
        while !stopped() && Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let taken = stopped();
        drop(release);
        drop(to_server);
        served.join().unwrap();
        assert!(taken, "{method}");
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn open_subscriptions_are_limited() {
        let meta = modern_meta().to_string();
        let lines: Vec<String> = (0..17)
            .map(|id| {
                format!(
                    r#"{{"jsonrpc":"2.0","id":{id},"method":"subscriptions/listen","params":{{"_meta":{meta},"notifications":{{"toolsListChanged":true}}}}}}"#
                )
            })
            .collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let out = run_lines(&lines);
        let refused: Vec<&Value> = out.iter().filter(|v| v.get("error").is_some()).collect();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0]["id"], 16);
        assert_eq!(refused[0]["error"]["code"], NOT_RUN);
        // The others are closed at the end.
        assert_eq!(out.iter().filter(|v| v.get("result").is_some()).count(), 16);
    }

    #[test]
    fn the_code_for_a_request_that_was_not_run_is_outside_the_reserved_range() {
        // MCP 2026-07-28, Overview, Error Codes: no new code may come from
        // -32019 to -32000, the codes from -32099 to -32020 are the
        // protocol's own, and other new codes belong outside the range that
        // JSON-RPC reserves.
        let job = Job {
            id: json!(1),
            method: "tools/list".into(),
            params: Value::Null,
            bytes: 1,
            stopped: false,
        };
        for answer in [input_ended(&json!(1)), too_many_waiting(&job)] {
            let code = answer["error"]["code"].as_i64().unwrap();
            assert!(!(-32768..=-32000).contains(&code), "{answer}");
        }
    }

    #[test]
    fn the_hosts_notes_end_a_status_reply() {
        let host = Arc::new(TestHost {
            notes: vec!["warning: the stop is not on record".into()],
            ..TestHost::default()
        });
        let (out, _) = pipe_lines_on(
            host,
            &[
                HELLO,
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"see","arguments":{}}}"#,
            ],
        );
        let status = &by_id(&out, json!(1)).unwrap()["result"];
        let text = status["content"][0]["text"].as_str().unwrap();
        assert!(
            text.ends_with("engine host: process 7\nwarning: the stop is not on record"),
            "{text}"
        );
        assert_eq!(
            status["structuredContent"]["warnings"],
            json!(["warning: the stop is not on record"])
        );
        // Only status carries them.
        let see = &by_id(&out, json!(2)).unwrap()["result"];
        assert!(!see.to_string().contains("not on record"));
        // Without notes nothing is added.
        let (out, _) = pipe_lines(&[
            HELLO,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
        ]);
        let status = &by_id(&out, json!(1)).unwrap()["result"];
        assert!(status["structuredContent"].get("warnings").is_none());
        assert!(status["content"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("engine host: process 7"));
    }

    #[test]
    fn a_refused_shutdown_is_an_error_with_the_hosts_reason() {
        let host = Arc::new(TestHost {
            refuse_shutdown: Some("the stop could not be recorded in D:\\state".into()),
            ..TestHost::default()
        });
        let (out, host) = pipe_lines_on(
            host,
            &[r#"{"jsonrpc":"2.0","id":1,"method":"deskhawk/shutdown"}"#],
        );
        let v = by_id(&out, json!(1)).unwrap();
        assert_eq!(v["error"]["code"], SHUTDOWN_REFUSED);
        assert_eq!(
            v["error"]["message"],
            "the stop could not be recorded in D:\\state"
        );
        assert!(host.log.lock().unwrap().contains(&"shutdown"));
    }

    #[test]
    fn the_engines_door_keeps_the_type_limit() {
        let long = "a".repeat(deskhawk_core::MAX_TYPE_CHARS + 1);
        let act = |text: &str| {
            json!({
                "jsonrpc": "2.0", "id": 1, "method": crate::remote::METHOD,
                "params": { "op": "act", "stop_on_error": true, "steps": [{ "type": { "text": text, "into": null } }] }
            })
            .to_string()
        };
        let (too_long, ok) = (act(&long), act("hi"));
        let out = pipe_lines_until(2, &[HELLO, too_long.as_str()]);
        let err = &by_id(&out, json!(1)).unwrap()["result"]["err"];
        assert_eq!(err["code"], "invalid", "{out:?}");
        assert_eq!(
            err["message"],
            "type: text is longer than 10000 characters; send it in several steps"
        );
        let out = pipe_lines_until(2, &[HELLO, ok.as_str()]);
        assert!(
            by_id(&out, json!(1)).unwrap()["result"].get("ok").is_some(),
            "{out:?}"
        );
        // Other ops and steps that cannot be read are the door's own business.
        assert_eq!(door_steps_allowed(&json!({ "op": "status" })), Ok(()));
        assert_eq!(
            door_steps_allowed(&json!({ "op": "act", "steps": 5 })),
            Ok(())
        );
        assert_eq!(door_steps_allowed(&json!({ "op": "act" })), Ok(()));
        // Nor does it let one call hold keys for longer than 45 seconds.
        let holds = |n: usize| {
            let hold = json!({ "hold": { "chord": "a", "ms": 10_000 } });
            door_steps_allowed(&json!({ "op": "act", "steps": vec![hold; n] }))
        };
        assert_eq!(holds(4), Ok(()));
        assert!(holds(5).unwrap_err().contains("not 50000"));
    }

    #[test]
    fn the_engines_door_keeps_the_time_of_one_call() {
        let pastes = |n: usize| {
            let paste = json!({ "paste": { "text": "x", "into": null } });
            door_steps_allowed(&json!({ "op": "act", "steps": vec![paste; n] }))
        };
        assert_eq!(pastes(5), Ok(()));
        let why = pastes(6).unwrap_err();
        assert!(why.contains("several calls"), "{why}");
        let long = "x".repeat(deskhawk_core::MAX_PASTE_CHARS + 1);
        let paste = json!({ "paste": { "text": long, "into": null } });
        assert!(door_steps_allowed(&json!({ "op": "act", "steps": [paste] })).is_err());
    }

    /// The host asks the person, so only the host itself reads the clipboard:
    /// no op of the engine's door does.
    #[test]
    fn the_clipboard_is_read_by_the_host_only() {
        let desktop = Arc::new(FakeDesktop::new());
        let mut core = connection(&desktop, &Arc::new(TestHost::default()));
        reply(&mut core, "deskhawk/hello", json!({ "client": "cli" }));
        // A host that has not said how it asks answers with an error.
        for method in ["deskhawk/apps", "deskhawk/clipboard"] {
            let v = reply(&mut core, method, json!({}));
            assert_eq!(v["result"]["isError"], true, "{v}");
            assert_eq!(
                v["result"]["structuredContent"]["error"]["code"],
                "unsupported"
            );
        }
        // The tool of that name asks the same host.
        #[cfg(feature = "mcp")]
        {
            let params = json!({ "name": "clipboard", "arguments": {} });
            let v = reply(&mut core, "tools/call", params);
            let text = v["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.starts_with("error unsupported: "), "{v}");
        }
        for op in ["clipboard", "clipboard_text", "clipboard_mark"] {
            let v = reply(
                &mut core,
                crate::remote::METHOD,
                json!({ "op": op, "mark": 1 }),
            );
            assert_eq!(v["result"]["err"]["code"], "invalid", "{v}");
            if cfg!(feature = "mcp") && op == "clipboard" {
                continue;
            }
            let v = reply(
                &mut core,
                "tools/call",
                json!({ "name": op, "arguments": {} }),
            );
            assert!(v.get("error").is_some(), "{v}");
        }
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn a_long_line_is_reported_and_the_next_one_still_works() {
        let long = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"ping","params":{{"pad":"{}"}}}}"#,
            "x".repeat(MAX_LINE)
        );
        let out = run_lines(&[long.as_str(), r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["error"]["code"], PARSE_ERROR);
        assert_eq!(out[0]["id"], 1);
        assert_eq!(out[1]["result"], json!({}));
    }
}
