//! The scripted backend, and loopback servers that speak each provider's
//! wire shape on `127.0.0.1`.
//!
//! Nothing here leaves the machine. [`ScriptedBackend`] stands in for a
//! realtime model inside the process: it plays a script of events, can react
//! to what the session sends, and records every message with the time it
//! arrived. [`LoopbackServer`] is a small WebSocket server for the tests of
//! the two network backends.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::Message;

use crate::backend::{BackendInfo, ChannelSession, Event, Outgoing};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ------------------------------------------------------------ scripted backend

/// What the scripted backend reports about itself.
pub const MOCK_INFO: BackendInfo = BackendInfo {
    provider: "mock",
    audio_in_hz: 16_000,
    audio_out_hz: 24_000,
};

type OutgoingTest = Box<dyn Fn(&Outgoing) -> bool + Send>;

/// One step of a script.
pub enum ScriptStep {
    /// Send this event to the session.
    Emit(Event),
    /// Do nothing for this many milliseconds.
    Sleep(u64),
    /// Wait until the session has sent a message that passes the test. Each
    /// wait looks only at messages after the one the previous wait matched.
    WaitFor(OutgoingTest),
}

/// Answers a message from the session with events. Runs for every message.
pub type Reactor = Box<dyn FnMut(&Outgoing) -> Vec<Event> + Send>;

/// One message the session sent, and when it arrived.
#[derive(Clone, Debug)]
pub struct Sent {
    pub at: Instant,
    pub msg: Outgoing,
}

struct RecShared {
    sent: Mutex<Vec<Sent>>,
    notify: Notify,
}

/// Everything the session sent to the scripted backend.
#[derive(Clone)]
pub struct Recorder {
    shared: Arc<RecShared>,
}

impl Recorder {
    fn new() -> Self {
        Self {
            shared: Arc::new(RecShared {
                sent: Mutex::new(Vec::new()),
                notify: Notify::new(),
            }),
        }
    }

    fn push(&self, msg: Outgoing) {
        lock(&self.shared.sent).push(Sent {
            at: Instant::now(),
            msg,
        });
        self.shared.notify.notify_waiters();
    }

    pub fn all(&self) -> Vec<Sent> {
        lock(&self.shared.sent).clone()
    }

    pub fn len(&self) -> usize {
        lock(&self.shared.sent).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every text message, in order.
    pub fn texts(&self) -> Vec<String> {
        self.all()
            .into_iter()
            .filter_map(|s| match s.msg {
                Outgoing::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    pub fn count(&self, test: impl Fn(&Outgoing) -> bool) -> usize {
        lock(&self.shared.sent)
            .iter()
            .filter(|s| test(&s.msg))
            .count()
    }

    /// The first message at or after position `from` that passes the test,
    /// with its position.
    fn find_from(&self, from: usize, test: &dyn Fn(&Outgoing) -> bool) -> Option<(usize, Sent)> {
        let sent = lock(&self.shared.sent);
        sent.iter()
            .enumerate()
            .skip(from)
            .find(|(_, s)| test(&s.msg))
            .map(|(i, s)| (i, s.clone()))
    }

    async fn wait_from(
        &self,
        from: usize,
        test: &(dyn Fn(&Outgoing) -> bool + Send + Sync),
        timeout: Option<Duration>,
    ) -> Option<(usize, Sent)> {
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            if let Some(hit) = self.find_from(from, test) {
                return Some(hit);
            }
            if let Some(d) = deadline {
                if Instant::now() >= d {
                    return None;
                }
            }
            // The short sleep covers a wake-up that raced the check above.
            tokio::select! {
                _ = self.shared.notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
    }

    /// Wait for a message that passes the test; `None` when the time runs out.
    pub async fn wait_for(
        &self,
        test: impl Fn(&Outgoing) -> bool + Send + Sync,
        timeout: Duration,
    ) -> Option<Sent> {
        self.wait_from(0, &test, Some(timeout))
            .await
            .map(|(_, s)| s)
    }
}

/// A realtime model played from a script. No network.
pub struct ScriptedBackend {
    info: BackendInfo,
    steps: Vec<ScriptStep>,
    reactor: Option<Reactor>,
    auto_ready: bool,
}

impl Default for ScriptedBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptedBackend {
    pub fn new() -> Self {
        Self {
            info: MOCK_INFO,
            steps: Vec::new(),
            reactor: None,
            auto_ready: true,
        }
    }

    /// Do not send [`Event::Ready`] by itself; the script does it.
    pub fn manual_ready(mut self) -> Self {
        self.auto_ready = false;
        self
    }

    pub fn emit(mut self, event: Event) -> Self {
        self.steps.push(ScriptStep::Emit(event));
        self
    }

    pub fn sleep_ms(mut self, ms: u64) -> Self {
        self.steps.push(ScriptStep::Sleep(ms));
        self
    }

    pub fn wait_for(mut self, test: impl Fn(&Outgoing) -> bool + Send + 'static) -> Self {
        self.steps.push(ScriptStep::WaitFor(Box::new(test)));
        self
    }

    pub fn reactor(mut self, reactor: Reactor) -> Self {
        self.reactor = Some(reactor);
        self
    }

    /// Start the backend. Must be called inside a tokio runtime.
    pub fn start(self) -> (ChannelSession, Recorder) {
        let (session, mut out_rx, ev_tx) = ChannelSession::pair(self.info);
        let recorder = Recorder::new();

        if self.auto_ready {
            let _ = ev_tx.send(Event::Ready);
        }

        // Everything the session sends: record it, let the reactor answer.
        let rec = recorder.clone();
        let tx = ev_tx.clone();
        let mut reactor = self.reactor;
        tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                let closing = matches!(msg, Outgoing::Close);
                let answers = match reactor.as_mut() {
                    Some(r) => r(&msg),
                    None => Vec::new(),
                };
                rec.push(msg);
                for event in answers {
                    if tx.send(event).is_err() {
                        return;
                    }
                }
                if closing {
                    let _ = tx.send(Event::Closed);
                    return;
                }
            }
        });

        // The script.
        let rec = recorder.clone();
        let steps = self.steps;
        tokio::spawn(async move {
            let mut cursor = 0usize;
            for step in steps {
                match step {
                    ScriptStep::Emit(event) => {
                        if ev_tx.send(event).is_err() {
                            return;
                        }
                    }
                    ScriptStep::Sleep(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
                    ScriptStep::WaitFor(test) => {
                        let found = loop {
                            if let Some((i, _)) = rec.find_from(cursor, &*test) {
                                break Some(i);
                            }
                            if ev_tx.is_closed() {
                                break None;
                            }
                            tokio::select! {
                                _ = rec.shared.notify.notified() => {}
                                _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                            }
                        };
                        match found {
                            Some(i) => cursor = i + 1,
                            None => return,
                        }
                    }
                }
            }
        });

        (session, recorder)
    }
}

/// The first ref (`e12`, `p3`) that starts a line of tool output.
pub fn first_ref(text: &str) -> Option<String> {
    for line in text.lines() {
        let word = line.split_whitespace().next().unwrap_or("");
        let mut chars = word.chars();
        let head = chars.next();
        let digits: String = chars.collect();
        if matches!(head, Some('e') | Some('p'))
            && !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
        {
            return Some(word.to_string());
        }
    }
    None
}

/// What to press, from a goal such as `press Add` or `Press the "Add" button.`
pub fn press_target(goal: &str) -> String {
    let lower = goal.to_lowercase();
    let rest = match lower.find("press") {
        Some(i) => &goal[i + "press".len()..],
        None => goal,
    };
    let mut name = rest.trim().trim_end_matches(['.', '!']).trim();
    for lead in ["the ", "on ", "The "] {
        name = name.strip_prefix(lead).unwrap_or(name);
    }
    for tail in [" button", " key"] {
        name = name.strip_suffix(tail).unwrap_or(name);
    }
    name.trim_matches(['"', '\'', ' ']).to_string()
}

/// The title of the test window, `deskhawk-fixture`. The scripted model
/// acts inside this window and nowhere else.
pub const FIXTURE_TITLE: &str = "DeskHawk Fixture";

/// The id of the window titled exactly [`FIXTURE_TITLE`] in a window list
/// such as `window 0x2a0f1c "DeskHawk Fixture" fixture [...]`.
pub fn fixture_window(list: &str) -> Option<String> {
    let quoted = crate::render::quote(FIXTURE_TITLE);
    list.lines().find_map(|line| {
        let rest = line.strip_prefix("window ")?;
        let (id, rest) = rest.split_once(' ')?;
        let is_id = id
            .strip_prefix("0x")
            .is_some_and(|hex| !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()));
        (is_id && rest.starts_with(&format!("{quoted} "))).then(|| id.to_string())
    })
}

/// The first element ref listed under the window line of `window` in a
/// search result; refs under any other window are passed over.
pub fn first_ref_in(hits: &str, window: &str) -> Option<String> {
    let header = format!("window {window} ");
    let mut inside = false;
    for line in hits.lines() {
        if line.starts_with("window ") {
            inside = line.starts_with(&header);
            continue;
        }
        if inside {
            if let Some(r) = first_ref(line) {
                return Some(r);
            }
        }
    }
    None
}

/// The arguments of a final `say`.
fn done(text: String) -> Value {
    json!({"text": text, "done": true})
}

/// A stand-in model that knows one trick, and only inside the window titled
/// [`FIXTURE_TITLE`]: given a goal "press NAME" it lists the windows, finds
/// NAME in that window, invokes it, waits until the screen events say that
/// something changed, and reports. When that window is not open it says so
/// and does nothing. `deskhawk-pilot --backend mock` runs against it.
pub fn press_model() -> Reactor {
    let mut name = String::new();
    let mut window = String::new();
    let mut calls = 0u32;
    // The press was confirmed; the report waits for the event text.
    let mut awaiting_events = false;
    Box::new(move |msg: &Outgoing| -> Vec<Event> {
        let mut call = |tool: &str, args: Value| {
            calls += 1;
            Event::ToolCall {
                id: format!("mock-{calls}"),
                name: tool.to_string(),
                args,
            }
        };
        match msg {
            Outgoing::Text {
                text,
                respond: true,
            } => {
                name = press_target(text);
                window.clear();
                awaiting_events = false;
                vec![call("see", json!({"window": "*"}))]
            }
            Outgoing::Text {
                text,
                respond: false,
            } if awaiting_events && text.starts_with(crate::render::EVENTS_HEADER) => {
                awaiting_events = false;
                vec![call("say", done(format!("Pressed {name}.")))]
            }
            Outgoing::ToolResult {
                name: tool,
                output,
                ok,
                ..
            } => match tool.as_str() {
                "see" => match (ok, fixture_window(output)) {
                    (true, Some(id)) => {
                        window = id;
                        vec![call("find", json!({"query": name, "window": window}))]
                    }
                    _ => vec![call(
                        "say",
                        done(format!(
                            "The {FIXTURE_TITLE} window is not open, so I did nothing."
                        )),
                    )],
                },
                "find" => match (ok, first_ref_in(output, &window)) {
                    (true, Some(r)) => {
                        vec![call(
                            "act",
                            json!({"steps": [{"op": "invoke", "target": r}]}),
                        )]
                    }
                    _ => vec![call(
                        "say",
                        done(format!(
                            "I could not find {name} in the {FIXTURE_TITLE} window."
                        )),
                    )],
                },
                "act" => {
                    if *ok && output.contains("confirmed") {
                        awaiting_events = true;
                        Vec::new()
                    } else {
                        vec![call("say", done(format!("I could not press {name}.")))]
                    }
                }
                _ => vec![Event::TurnComplete],
            },
            _ => Vec::new(),
        }
    })
}

// ------------------------------------------------------------ loopback servers

type JsonTest = Box<dyn Fn(&Value) -> bool + Send + Sync>;

/// One step of what a loopback server does on one connection.
pub enum ServerStep {
    /// Send this JSON in a text frame.
    Send(Value),
    /// Send this JSON in a binary frame, as Google's server may.
    SendBinary(Value),
    /// Wait for a client message on this connection that passes the test.
    /// Each wait looks only at messages after the previous wait's match.
    WaitFor(JsonTest),
    Sleep(u64),
    /// Cut the connection without a closing handshake.
    Drop,
    /// Close the connection properly.
    Close,
}

impl ServerStep {
    pub fn wait_for(test: impl Fn(&Value) -> bool + Send + Sync + 'static) -> Self {
        ServerStep::WaitFor(Box::new(test))
    }
}

/// The request that opened one connection.
#[derive(Clone, Debug)]
pub struct RequestSeen {
    /// Path and query, such as `/v1/realtime?model=x`.
    pub path: String,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
}

impl RequestSeen {
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavor {
    Gemini,
    OpenAi,
}

struct ServerShared {
    flavor: Flavor,
    requests: Mutex<Vec<RequestSeen>>,
    /// Connection index and message.
    received: Mutex<Vec<(usize, Value)>>,
    notify: Notify,
    client_closes: AtomicUsize,
    /// Refuse the handshake with this status and body.
    reject: Mutex<Option<(u16, String)>>,
    /// Whether setup is answered without a script step.
    auto_setup: AtomicBool,
}

/// A WebSocket server on `127.0.0.1` that speaks one provider's shape.
pub struct LoopbackServer {
    addr: SocketAddr,
    shared: Arc<ServerShared>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

enum WriterCmd {
    Text(String),
    Binary(Vec<u8>),
    Close,
    Drop,
}

impl LoopbackServer {
    /// A server that answers `setup` with `setupComplete`, and runs the
    /// script of each connection (the first connection gets the first
    /// script). A script runs from the moment the connection opens: one
    /// that sends content should first wait for the client's `setup`, as a
    /// real server would.
    pub async fn gemini(scripts: Vec<Vec<ServerStep>>) -> std::io::Result<Self> {
        Self::start(Flavor::Gemini, scripts).await
    }

    /// A server that greets with `session.created`, answers `session.update`
    /// with `session.updated`, then runs the script of each connection.
    pub async fn openai(scripts: Vec<Vec<ServerStep>>) -> std::io::Result<Self> {
        Self::start(Flavor::OpenAi, scripts).await
    }

    async fn start(flavor: Flavor, scripts: Vec<Vec<ServerStep>>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(ServerShared {
            flavor,
            requests: Mutex::new(Vec::new()),
            received: Mutex::new(Vec::new()),
            notify: Notify::new(),
            client_closes: AtomicUsize::new(0),
            reject: Mutex::new(None),
            auto_setup: AtomicBool::new(true),
        });
        let sh = shared.clone();
        let task = tokio::spawn(async move {
            let mut scripts = scripts.into_iter();
            let mut index = 0usize;
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let script = scripts.next().unwrap_or_default();
                tokio::spawn(serve(stream, sh.clone(), script, index));
                index += 1;
            }
        });
        Ok(Self { addr, shared, task })
    }

    /// The address to hand a backend as its endpoint.
    pub fn endpoint(&self) -> String {
        format!("ws://{}", self.addr)
    }

    /// Refuse every handshake with this HTTP status and body.
    pub fn reject_with(&self, status: u16, body: &str) {
        *lock(&self.shared.reject) = Some((status, body.to_string()));
    }

    /// Never answer setup: the client must give up by itself.
    pub fn ignore_setup(&self) {
        self.shared.auto_setup.store(false, Ordering::SeqCst);
    }

    pub fn requests(&self) -> Vec<RequestSeen> {
        lock(&self.shared.requests).clone()
    }

    /// Every JSON message any client sent, in order.
    pub fn received(&self) -> Vec<Value> {
        lock(&self.shared.received)
            .iter()
            .map(|(_, v)| v.clone())
            .collect()
    }

    /// How many clients ended with a proper close frame.
    pub fn client_closes(&self) -> usize {
        self.shared.client_closes.load(Ordering::SeqCst)
    }

    /// Wait for a client message that passes the test.
    pub async fn wait_received(
        &self,
        test: impl Fn(&Value) -> bool,
        timeout: Duration,
    ) -> Option<Value> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(v) = lock(&self.shared.received)
                .iter()
                .map(|(_, v)| v)
                .find(|v| test(v))
            {
                return Some(v.clone());
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Wait until this many clients have closed properly.
    pub async fn wait_client_closes(&self, n: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while self.client_closes() < n {
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        true
    }
}

async fn serve(
    stream: TcpStream,
    shared: Arc<ServerShared>,
    script: Vec<ServerStep>,
    index: usize,
) {
    let sh = shared.clone();
    // The handshake callback must hand back one fixed type; the response it
    // may refuse with is large, and that is the library's own signature.
    #[allow(clippy::result_large_err)]
    let callback = move |request: &Request,
                         response: Response|
          -> Result<Response, ErrorResponse> {
        let path = request
            .uri()
            .path_and_query()
            .map(|p| p.as_str().to_string())
            .unwrap_or_else(|| request.uri().path().to_string());
        let headers = request
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_ascii_lowercase(),
                    v.to_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        lock(&sh.requests).push(RequestSeen { path, headers });
        if let Some((status, body)) = lock(&sh.reject).clone() {
            let mut refusal = ErrorResponse::new(Some(body));
            *refusal.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
            return Err(refusal);
        }
        Ok(response)
    };
    let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
        return;
    };
    let (mut sink, mut source) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<WriterCmd>();
    let gone = Arc::new(Notify::new());

    let gone_w = gone.clone();
    let writer = tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            match cmd {
                WriterCmd::Text(t) => {
                    if sink.send(Message::text(t)).await.is_err() {
                        break;
                    }
                }
                WriterCmd::Binary(b) => {
                    if sink.send(Message::Binary(b.into())).await.is_err() {
                        break;
                    }
                }
                WriterCmd::Close => {
                    let _ = sink.send(Message::Close(None)).await;
                    break;
                }
                WriterCmd::Drop => {
                    gone_w.notify_one();
                    break;
                }
            }
        }
    });

    // The greeting goes out before anything the script sends.
    if shared.flavor == Flavor::OpenAi {
        let _ = tx.send(WriterCmd::Text(
            json!({"type": "session.created", "session": {"id": "sess_loopback", "type": "realtime"}})
                .to_string(),
        ));
    }
    let script_task = tokio::spawn(run_script(script, tx.clone(), shared.clone(), index));

    loop {
        let frame = tokio::select! {
            f = source.next() => f,
            _ = gone.notified() => break,
        };
        let text = match frame {
            None | Some(Err(_)) => break,
            Some(Ok(Message::Text(t))) => t.as_str().to_string(),
            Some(Ok(Message::Binary(b))) => String::from_utf8_lossy(&b).into_owned(),
            Some(Ok(Message::Close(_))) => {
                shared.client_closes.fetch_add(1, Ordering::SeqCst);
                break;
            }
            Some(Ok(_)) => continue,
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if shared.auto_setup.load(Ordering::SeqCst) {
            match shared.flavor {
                Flavor::Gemini if value.get("setup").is_some() => {
                    let _ = tx.send(WriterCmd::Text(json!({"setupComplete": {}}).to_string()));
                }
                Flavor::OpenAi
                    if value.get("type").and_then(Value::as_str) == Some("session.update") =>
                {
                    let _ = tx.send(WriterCmd::Text(
                        json!({"type": "session.updated", "session": {"type": "realtime"}})
                            .to_string(),
                    ));
                }
                _ => {}
            }
        }
        lock(&shared.received).push((index, value));
        shared.notify.notify_waiters();
    }
    script_task.abort();
    drop(tx);
    let _ = writer.await;
}

async fn run_script(
    script: Vec<ServerStep>,
    tx: mpsc::UnboundedSender<WriterCmd>,
    shared: Arc<ServerShared>,
    index: usize,
) {
    let mut cursor = 0usize;
    for step in script {
        match step {
            ServerStep::Send(v) => {
                if tx.send(WriterCmd::Text(v.to_string())).is_err() {
                    return;
                }
            }
            ServerStep::SendBinary(v) => {
                if tx
                    .send(WriterCmd::Binary(v.to_string().into_bytes()))
                    .is_err()
                {
                    return;
                }
            }
            ServerStep::Sleep(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
            ServerStep::Drop => {
                let _ = tx.send(WriterCmd::Drop);
                return;
            }
            ServerStep::Close => {
                let _ = tx.send(WriterCmd::Close);
                return;
            }
            ServerStep::WaitFor(test) => loop {
                let hit = {
                    let received = lock(&shared.received);
                    received
                        .iter()
                        .enumerate()
                        .skip(cursor)
                        .find(|(_, (conn, v))| *conn == index && test(v))
                        .map(|(i, _)| i)
                };
                if let Some(i) = hit {
                    cursor = i + 1;
                    break;
                }
                if tx.is_closed() {
                    return;
                }
                tokio::select! {
                    _ = shared.notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::RealtimeSession;

    #[test]
    fn refs_are_read_from_the_start_of_a_line() {
        let out =
            "window 0x10 \"Fixture\" fixture [0,0 640x480] focused\n  e2 button \"Add\" invoke";
        assert_eq!(first_ref(out).as_deref(), Some("e2"));
        assert_eq!(first_ref("no match"), None);
        assert_eq!(first_ref("  p14 pane \"x\""), Some("p14".to_string()));
        assert_eq!(first_ref("element e9 is here"), None);
    }

    #[test]
    fn goals_give_up_their_target() {
        assert_eq!(press_target("press Add"), "Add");
        assert_eq!(press_target("Press the \"Add\" button."), "Add");
        assert_eq!(press_target("please press Done"), "Done");
    }

    #[tokio::test]
    async fn script_plays_and_records() {
        let (mut session, rec) = ScriptedBackend::new()
            .wait_for(|m| matches!(m, Outgoing::Text { respond: true, .. }))
            .emit(Event::TextOut("hello".into()))
            .emit(Event::TurnComplete)
            .start();
        assert_eq!(session.next_event().await, Some(Event::Ready));
        session
            .send(Outgoing::Text {
                text: "hi".into(),
                respond: true,
            })
            .unwrap();
        assert_eq!(
            session.next_event().await,
            Some(Event::TextOut("hello".into()))
        );
        assert_eq!(session.next_event().await, Some(Event::TurnComplete));
        session.send(Outgoing::Close).unwrap();
        assert_eq!(session.next_event().await, Some(Event::Closed));
        assert_eq!(rec.texts(), vec!["hi".to_string()]);
        assert_eq!(rec.len(), 2);
    }

    #[test]
    fn the_fixture_window_is_found_by_its_exact_title() {
        let list = "window 0x10 \"Notes - DeskHawk Fixture plan\" notepad [0,0 10x10]\n\
                    window 0x2a0f1c \"DeskHawk Fixture\" fixture [40,40 400x400] focused";
        assert_eq!(fixture_window(list).as_deref(), Some("0x2a0f1c"));
        assert_eq!(
            fixture_window("window 0x10 \"DeskHawk Fixture 2\" x [0,0 1x1]"),
            None
        );
        assert_eq!(fixture_window("no windows"), None);
    }

    #[test]
    fn refs_under_another_window_are_passed_over() {
        let hits = "window 0x10 \"Other\" x [0,0 1x1]\n  e7 button \"Add\" invoke\n\
                    window 0x2a \"DeskHawk Fixture\" fixture [0,0 1x1]\n  e2 button \"Add\" invoke";
        assert_eq!(first_ref_in(hits, "0x2a").as_deref(), Some("e2"));
        assert_eq!(first_ref_in(hits, "0x99"), None);
    }

    fn next_call(event: Option<Event>) -> (String, String, Value) {
        match event {
            Some(Event::ToolCall { id, name, args }) => (id, name, args),
            other => panic!("expected a tool call, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_press_model_finds_acts_and_reports_inside_the_fixture_only() {
        let (mut session, _rec) = ScriptedBackend::new().reactor(press_model()).start();
        assert_eq!(session.next_event().await, Some(Event::Ready));
        session
            .send(Outgoing::Text {
                text: "press Add".into(),
                respond: true,
            })
            .unwrap();
        let (id, name, args) = next_call(session.next_event().await);
        assert_eq!((name.as_str(), &args), ("see", &json!({"window": "*"})));
        let list = "window 0x10 \"Mail\" mail [0,0 9x9] focused\nwindow 0x2a \"DeskHawk Fixture\" fixture [0,0 9x9]";
        session
            .send(Outgoing::ToolResult {
                id,
                name,
                output: list.into(),
                ok: true,
            })
            .unwrap();
        let (id, name, args) = next_call(session.next_event().await);
        assert_eq!(name, "find");
        assert_eq!(args, json!({"query": "Add", "window": "0x2a"}));
        let hits = "window 0x2a \"DeskHawk Fixture\" fixture [0,0 9x9]\n  e2 button \"Add\" invoke";
        session
            .send(Outgoing::ToolResult {
                id,
                name,
                output: hits.into(),
                ok: true,
            })
            .unwrap();
        let (id, name, args) = next_call(session.next_event().await);
        assert_eq!(name, "act");
        assert_eq!(args, json!({"steps": [{"op": "invoke", "target": "e2"}]}));
        session
            .send(Outgoing::ToolResult {
                id,
                name,
                output: "1 invoke e2 confirmed pattern".into(),
                ok: true,
            })
            .unwrap();
        // it reports only once the screen events have arrived
        let events = format!(
            "{}\n#1 added e6 listitem \"Item 1\"",
            crate::render::EVENTS_HEADER
        );
        session
            .send(Outgoing::Text {
                text: events,
                respond: false,
            })
            .unwrap();
        let (_, name, args) = next_call(session.next_event().await);
        assert_eq!(name, "say");
        assert_eq!(args, json!({"text": "Pressed Add.", "done": true}));
    }

    #[tokio::test]
    async fn without_the_fixture_window_the_press_model_does_nothing() {
        let (mut session, rec) = ScriptedBackend::new().reactor(press_model()).start();
        assert_eq!(session.next_event().await, Some(Event::Ready));
        session
            .send(Outgoing::Text {
                text: "press Add".into(),
                respond: true,
            })
            .unwrap();
        let (id, name, _) = next_call(session.next_event().await);
        let list = "window 0x10 \"Mail\" mail [0,0 9x9] focused";
        session
            .send(Outgoing::ToolResult {
                id,
                name,
                output: list.into(),
                ok: true,
            })
            .unwrap();
        let (_, name, args) = next_call(session.next_event().await);
        assert_eq!(name, "say");
        assert_eq!(args["done"], true);
        assert!(args["text"]
            .as_str()
            .unwrap()
            .contains("DeskHawk Fixture window is not open"));
        // a find whose hits are in another window does not act either
        let (mut session, _rec2) = ScriptedBackend::new().reactor(press_model()).start();
        assert_eq!(session.next_event().await, Some(Event::Ready));
        session
            .send(Outgoing::Text {
                text: "press Add".into(),
                respond: true,
            })
            .unwrap();
        let (id, name, _) = next_call(session.next_event().await);
        let list = "window 0x2a \"DeskHawk Fixture\" fixture [0,0 9x9]";
        session
            .send(Outgoing::ToolResult {
                id,
                name,
                output: list.into(),
                ok: true,
            })
            .unwrap();
        let (id, name, _) = next_call(session.next_event().await);
        let hits = "window 0x10 \"Mail\" mail [0,0 9x9]\n  e7 button \"Add\" invoke";
        session
            .send(Outgoing::ToolResult {
                id,
                name,
                output: hits.into(),
                ok: true,
            })
            .unwrap();
        let (_, name, args) = next_call(session.next_event().await);
        assert_eq!(name, "say");
        assert!(args["text"]
            .as_str()
            .unwrap()
            .starts_with("I could not find Add"));
        assert_eq!(
            rec.count(|m| matches!(m, Outgoing::ToolResult { name, .. } if name == "act")),
            0
        );
    }
}
