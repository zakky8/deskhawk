//! The conversation between a door and the engine: newline-delimited
//! JSON-RPC 2.0, written by hand.
//!
//! The commands speak it to the engine host over the host's pipe: they say
//! who they are with `deskhawk/hello` and then make `tools/call` requests.
//! Nobody else sees that conversation, and it is all a default build has.
//!
//! With the `mcp` feature the same loop is also an MCP server, on stdio and
//! (through `deskhawk mcp`, a proxy) on the pipe. It then speaks both eras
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
//! order it arrived. The output carries JSON-RPC lines and nothing else.

use std::collections::HashSet;
use std::io::{BufRead, ErrorKind, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use serde_json::{json, Value};

use crate::format::plain;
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
/// `UnsupportedProtocolVersion` of the 2026-07-28 revision.
#[cfg(feature = "mcp")]
const UNSUPPORTED_VERSION: i64 = -32022;

/// How long a client may keep `server/discover` and `tools/list`: both are
/// fixed for the life of the process.
#[cfg(feature = "mcp")]
const CACHE_TTL_MS: u64 = 300_000;
/// Longest line accepted, so a broken client cannot fill memory.
pub(crate) const MAX_LINE: usize = 8 * 1024 * 1024;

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

fn error(id: &Value, code: i64, message: impl Into<String>, data: Option<Value>) -> Value {
    let mut e = json!({ "code": code, "message": message.into() });
    if let Some(d) = data {
        e["data"] = d;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": e })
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

pub fn classify(line: &[u8]) -> Incoming {
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        return Incoming::Invalid(error(
            &Value::Null,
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
    let usable_id = matches!(id, Some(Value::String(_)) | Some(Value::Number(_)));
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
            "Invalid Request: \"id\" must be a string or a number",
            None,
        )),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Ready,
    TooLong,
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
    let mut too_long = false;
    let mut any = false;
    loop {
        let buf = match input.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if buf.is_empty() {
            return Ok(match (too_long, any) {
                (true, _) => Line::TooLong,
                (false, true) => Line::Ready,
                (false, false) => Line::End,
            });
        }
        any = true;
        let (chunk, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(at) => (&buf[..at], true),
            None => (buf, false),
        };
        if !too_long {
            if line.len() + chunk.len() > max {
                too_long = true;
                line.clear();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        let used = chunk.len() + usize::from(done);
        input.consume(used);
        if done {
            return Ok(if too_long { Line::TooLong } else { Line::Ready });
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

/// Does this request ask the engine to stop? `status` with `"stop":true`,
/// or the engine's own door with the op `stop`.
fn asks_to_stop(method: &str, params: &Value) -> bool {
    match method {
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
    /// shaped like a tool result.
    fn limit(&self, _params: &Value) -> Value {
        json!({
            "content": [{ "type": "text", "text": "this engine host keeps no app limit" }],
            "structuredContent": {},
            "isError": true,
        })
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
    fn clipboard(&self) -> Value {
        crate::clipboard::failed(&deskhawk_core::Error::unsupported(
            "this engine host does not read the clipboard",
        ))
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
    host: Option<Arc<dyn HostLink>>,
    /// Tool results also carry `structuredContent`. Off unless asked for:
    /// it repeats the text, and a model pays for both.
    structured: bool,
}

impl Core {
    #[cfg(all(test, feature = "mcp"))]
    pub fn new(session: Session) -> Self {
        Self::hosted(session, None, true)
    }

    pub fn hosted(session: Session, host: Option<Arc<dyn HostLink>>, structured: bool) -> Self {
        Self {
            session,
            handshake_done: false,
            host,
            structured,
        }
    }

    /// The methods that exist on a pipe connection only.
    fn host_method(&mut self, id: &Value, method: &str, params: &Value) -> Option<Value> {
        let host = self.host.clone()?;
        match method {
            "deskhawk/hello" => {
                let name = params.get("client").and_then(Value::as_str).unwrap_or("");
                let valid = (1..=64).contains(&name.len())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
                if !valid {
                    return Some(error(
                        id,
                        INVALID_PARAMS,
                        "Invalid params: \"client\" must be 1 to 64 letters, digits, dots, dashes or underscores, for example \"cli\"",
                        None,
                    ));
                }
                let (slot, info) = host.hello(name);
                self.session.bind(slot);
                // A named client needs no further handshake.
                self.handshake_done = true;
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
            "deskhawk/limit" => Some(result(id, host.limit(params))),
            "deskhawk/apps" => Some(result(id, host.apps(params))),
            "deskhawk/clipboard" => Some(result(id, host.clipboard())),
            _ => None,
        }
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
        match self.session.call(name, arguments, &view, stop) {
            Some(mut reply) => {
                if name == "status" {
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
        Some(result(id, self.session.desktop_door(params, stop)))
    }

    fn method_not_found(id: &Value, method: &str) -> Value {
        method_not_found(id, method)
    }

    /// Without the MCP door the conversation is the commands' own: a
    /// greeting, then calls.
    #[cfg(not(feature = "mcp"))]
    pub fn handle(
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
    pub fn handle(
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
        let era = match self.era(params) {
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

    /// Which revision a request is made under.
    #[cfg(feature = "mcp")]
    fn era(&self, params: &Value) -> Result<Era, (i64, String, Option<Value>)> {
        let meta = params.get("_meta");
        match meta.and_then(|m| m.get(META_VERSION)) {
            None if self.handshake_done => Ok(Era::Legacy),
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
}

// ------------------------------------------------------------------ threads

struct Job {
    id: Value,
    method: String,
    params: Value,
}

#[derive(Default)]
struct Flags {
    /// Requests read but not yet answered.
    pending: HashSet<String>,
    /// Pending requests the client has cancelled.
    cancelled: HashSet<String>,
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

    fn is_cancelled(&self, k: &str) -> bool {
        self.flags().cancelled.contains(k)
    }
}

/// The answer to a line longer than [`MAX_LINE`].
pub(crate) fn line_too_long() -> Value {
    error(
        &Value::Null,
        PARSE_ERROR,
        "Parse error: the line is longer than 8 MiB",
        None,
    )
}

fn read_loop<R: BufRead>(mut input: R, shared: &Shared, jobs: mpsc::Sender<Job>, hosted: bool) {
    let mut line = Vec::new();
    loop {
        match read_line(&mut input, &mut line, MAX_LINE) {
            Ok(Line::End) | Err(_) => break,
            Ok(Line::TooLong) => shared.send(&line_too_long()),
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
                        shared.flags().pending.insert(key(&id));
                        if jobs.send(Job { id, method, params }).is_err() {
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
    let reader = std::thread::Builder::new()
        .name("deskhawk-reader".into())
        .spawn(move || read_loop(input, &for_reader, jobs, hosted));
    if let Err(e) = reader {
        crate::warn(&format!("cannot start the reader thread: {e}"));
        return 1;
    }

    let mut core = Core::hosted(session, host.clone(), structured);
    for job in queue {
        if shared.broken.load(Ordering::SeqCst) {
            break;
        }
        let k = key(&job.id);
        {
            // Cancelled while it waited in the queue: never started, never answered.
            let mut flags = shared.flags();
            if flags.cancelled.remove(&k) {
                flags.pending.remove(&k);
                continue;
            }
        }
        let mark = core.session.mark();
        let stop = || shared.is_cancelled(&k) || shared.eof.load(Ordering::SeqCst);
        let begun = Instant::now();
        let stopping = host.is_some() && asks_to_stop(&job.method, &job.params);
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
                shared.send(&reply);
            }
            #[cfg(feature = "mcp")]
            Ok(Outcome::Subscribed(ack)) => {
                flags.subscriptions.push(job.id.clone());
                shared.send(&ack);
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
    use deskhawk_core::Desktop;
    use std::io::Cursor;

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
    fn a_broken_line_is_a_parse_error_with_a_null_id() {
        for line in [
            "{not json",
            "",
            "\u{feff}{}",
            "{\"jsonrpc\":\"2.0\",\"id\":1,",
        ] {
            match classify(line.as_bytes()) {
                Incoming::Invalid(v) => {
                    assert_eq!(v["error"]["code"], PARSE_ERROR, "{line}");
                    assert_eq!(v["id"], Value::Null);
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
            invalid("[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]")["id"],
            Value::Null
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
            assert_eq!(v["id"], Value::Null);
        }
        // Params that are not an object.
        let v = invalid(r#"{"jsonrpc":"2.0","id":4,"method":"tools/list","params":[1]}"#);
        assert_eq!(
            (v["error"]["code"].as_i64(), v["id"].as_i64()),
            (Some(INVALID_PARAMS), Some(4))
        );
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
            classify(br#"{"jsonrpc":"2.0","id":1.5,"method":"m","params":{"a":1}}"#),
            Incoming::Request {
                id: json!(1.5),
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
                Line::TooLong => seen.push("<too long>".to_string()),
                Line::Ready => seen.push(String::from_utf8_lossy(&line).into_owned()),
            }
        }
        assert_eq!(seen, ["one\r", "", "<too long>", "three", "last"]);
        // A long line split over many small reads is still one dropped line.
        let mut input =
            std::io::BufReader::with_capacity(4, Cursor::new(b"aaaaaaaaaaaaaaaa\nok\n".to_vec()));
        assert_eq!(read_line(&mut input, &mut line, 6).unwrap(), Line::TooLong);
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
        assert_eq!(tools.len(), 6);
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
        assert_eq!(r["tools"].as_array().unwrap().len(), 6);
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
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 6);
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
        // A malformed argument is a tool result, never a protocol error.
        for arguments in [
            json!({ "steps": [{ "click": 5 }] }),
            json!("e1"),
            json!([1]),
        ] {
            let v = reply(
                &mut c,
                "tools/call",
                json!({ "name": "act", "arguments": arguments }),
            );
            assert!(v.get("error").is_none(), "{v}");
            assert_eq!(v["result"]["isError"], true);
            assert!(v["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Example: "));
        }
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
            6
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
        for method in ["deskhawk/hello", "deskhawk/shutdown", "deskhawk/options"] {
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

    fn pipe_lines_on(host: Arc<TestHost>, lines: &[&str]) -> (Vec<Value>, Arc<TestHost>) {
        let session = Session::shared(
            Arc::new(FakeDesktop::new()),
            Arc::new(Mutex::new(Audit::off())),
            Instant::now(),
            Some(7),
        );
        let sink = Sink::default();
        let input = Cursor::new(lines.join("\n").into_bytes());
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
        let (out, _) = pipe_lines(&[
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
        ]);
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
        assert_eq!(out[0]["id"], Value::Null);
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
        let (out, _) = pipe_lines(&[HELLO, too_long.as_str()]);
        let err = &by_id(&out, json!(1)).unwrap()["result"]["err"];
        assert_eq!(err["code"], "invalid", "{out:?}");
        assert_eq!(
            err["message"],
            "type: text is longer than 10000 characters; send it in several steps"
        );
        let (out, _) = pipe_lines(&[HELLO, ok.as_str()]);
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

    /// The host asks the person, so only the host's own method reads the
    /// clipboard: no tool, no op of the engine's door.
    #[test]
    fn the_clipboard_is_read_by_the_hosts_own_method_only() {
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
        for op in ["clipboard", "clipboard_text", "clipboard_mark"] {
            let v = reply(
                &mut core,
                crate::remote::METHOD,
                json!({ "op": op, "mark": 1 }),
            );
            assert_eq!(v["result"]["err"]["code"], "invalid", "{v}");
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
        assert_eq!(out[0]["id"], Value::Null);
        assert_eq!(out[1]["result"], json!({}));
    }
}
