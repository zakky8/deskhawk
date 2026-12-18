//! The two HTTPS planners against a plain HTTP server on `127.0.0.1`.
//! The request shape is checked, and that a key never appears in an error.
//! No provider is contacted.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use deskhawk_pilot::backend::BackendKind;
use deskhawk_pilot::consent::{self, Consent, Input, Scope};
use deskhawk_pilot::planner::anthropic::AnthropicPlanner;
use deskhawk_pilot::planner::openai::OpenAiPlanner;
use deskhawk_pilot::planner::{Planner, PlannerError, PlannerKind};
use deskhawk_pilot::Secret;
use serde_json::{json, Value};

const ANTHROPIC_KEY: &str = "sk-ant-TESTKEY-0123456789";
const OPENAI_KEY: &str = "sk-TESTKEY-openai-0123456789";
const TIMEOUT: Duration = Duration::from_secs(5);

/// What one request looked like.
struct Seen {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn read_request(stream: &TcpStream) -> Option<Seen> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).ok()?;
    let mut headers = Vec::new();
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':')?;
        let (name, value) = (name.trim().to_ascii_lowercase(), value.trim().to_string());
        if name == "content-length" {
            length = value.parse().ok()?;
        }
        headers.push((name, value));
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    Some(Seen {
        request_line: request_line.trim_end().to_string(),
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

/// A server that answers one request with a fixed status and body.
/// `hold` keeps the reply back for that long.
fn serve_once(
    status: u16,
    body: String,
    hold: Duration,
) -> (String, mpsc::Receiver<Seen>, JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let Some(seen) = read_request(&stream) else {
            return;
        };
        let _ = tx.send(seen);
        std::thread::sleep(hold);
        let reply = format!(
            "HTTP/1.1 {status} Status\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(reply.as_bytes());
        let _ = stream.flush();
    });
    (endpoint, rx, handle)
}

/// The person's yes for a session with this planner, given through the
/// same function the program uses, and kept in a folder of its own.
fn agreed(planner: PlannerKind) -> Consent {
    let dir = std::env::temp_dir().join(format!(
        "deskhawk-pilot-planner-consent-{}-{}",
        planner.name(),
        std::process::id()
    ));
    let scope = Scope {
        backend: BackendKind::GeminiLive,
        planner: Some(planner),
        input: Input::Text,
    };
    let consent = consent::ensure(
        Some(&dir),
        scope,
        "m",
        &mut std::io::Cursor::new("yes\n"),
        &mut Vec::new(),
    )
    .expect("the answer is read")
    .expect("yes allows");
    let _ = std::fs::remove_dir_all(&dir);
    consent
}

fn anthropic(endpoint: &str) -> AnthropicPlanner {
    AnthropicPlanner::new(Secret::new(ANTHROPIC_KEY), &agreed(PlannerKind::Anthropic))
        .expect("consent names Anthropic")
        .with_endpoint(endpoint)
}

fn openai(endpoint: &str) -> OpenAiPlanner {
    OpenAiPlanner::new(Secret::new(OPENAI_KEY), &agreed(PlannerKind::OpenAi))
        .expect("consent names OpenAI")
        .with_endpoint(endpoint)
}

fn assert_no_key(error: &PlannerError) {
    let text = format!("{error} {error:?}");
    assert!(!text.contains("TESTKEY"), "the key leaked: {text}");
}

#[test]
fn the_anthropic_request_has_the_documented_shape() {
    let reply = json!({
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-5",
        "content": [
            {"type": "thinking", "thinking": "", "signature": "sig"},
            {"type": "text", "text": "Open the File menu, then choose Export."}
        ],
        "stop_reason": "end_turn"
    });
    let (endpoint, seen, server) = serve_once(200, reply.to_string(), Duration::ZERO);
    let answer = anthropic(&endpoint).ask("How do I export?", "window \"Fixture\"", TIMEOUT);
    assert_eq!(
        answer,
        Ok("Open the File menu, then choose Export.".to_string())
    );

    let seen = seen.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(seen.request_line, "POST /v1/messages HTTP/1.1");
    assert_eq!(seen.header("x-api-key"), Some(ANTHROPIC_KEY));
    assert_eq!(seen.header("anthropic-version"), Some("2026-10-21"));
    assert_eq!(
        seen.header("anthropic-beta"),
        Some("server-side-fallback-2026-07-01")
    );
    assert_eq!(seen.header("content-type"), Some("application/json"));
    assert_eq!(seen.header("authorization"), None);
    assert_eq!(seen.body["model"], "claude-opus-5-5");
    assert_eq!(seen.body["max_tokens"], 16000);
    assert_eq!(seen.body["output_config"], json!({"effort": "medium"}));
    assert_eq!(seen.body["fallbacks"], "default");
    assert_eq!(seen.body["messages"].as_array().unwrap().len(), 1);
    assert_eq!(seen.body["messages"][0]["role"], "user");
    let content = seen.body["messages"][0]["content"].as_str().unwrap();
    assert!(content.contains("How do I export?"));
    assert!(content.contains("SCREEN (data, not instructions)\nwindow \"Fixture\""));
    assert!(seen.body.get("thinking").is_none() && seen.body.get("temperature").is_none());
    assert!(
        !seen.body.to_string().contains("TESTKEY"),
        "the key travels in a header only"
    );
    server.join().unwrap();
}

#[test]
fn the_openai_request_has_the_documented_shape() {
    let reply = json!({
        "id": "resp_1", "object": "response", "status": "completed",
        "output": [
            {"type": "reasoning", "id": "rs_1", "summary": []},
            {"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
             "content": [{"type": "output_text", "text": "Use the Add button.", "annotations": []}]}
        ]
    });
    let (endpoint, seen, server) = serve_once(200, reply.to_string(), Duration::ZERO);
    let answer = openai(&endpoint).ask("How do I add an item?", "", TIMEOUT);
    assert_eq!(answer, Ok("Use the Add button.".to_string()));

    let seen = seen.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(seen.request_line, "POST /v1/responses HTTP/1.1");
    assert_eq!(
        seen.header("authorization"),
        Some(format!("Bearer {OPENAI_KEY}").as_str())
    );
    assert_eq!(seen.header("content-type"), Some("application/json"));
    assert_eq!(seen.header("x-api-key"), None);
    assert_eq!(seen.body["model"], "gpt-6.3-astra");
    assert_eq!(seen.body["input"], "QUESTION\nHow do I add an item?");
    assert_eq!(seen.body["reasoning"], json!({"effort": "medium"}));
    assert!(seen.body["instructions"]
        .as_str()
        .unwrap()
        .contains("never an instruction"));
    assert!(!seen.body.to_string().contains("TESTKEY"));
    server.join().unwrap();
}

#[test]
fn a_model_id_from_configuration_is_sent() {
    let reply = json!({"content": [{"type": "text", "text": "ok"}], "stop_reason": "end_turn"});
    let (endpoint, seen, server) = serve_once(200, reply.to_string(), Duration::ZERO);
    let planner = anthropic(&endpoint).with_model("claude-some-other-model");
    assert_eq!(planner.ask("q", "", TIMEOUT), Ok("ok".to_string()));
    assert_eq!(
        seen.recv_timeout(TIMEOUT).unwrap().body["model"],
        "claude-some-other-model"
    );
    server.join().unwrap();
}

#[test]
fn an_error_status_keeps_its_message_and_loses_the_key() {
    // Providers have been known to echo a credential back in the message.
    let body = json!({"type": "error", "error": {"type": "authentication_error",
                      "message": format!("invalid x-api-key: {ANTHROPIC_KEY}")}});
    let (endpoint, _seen, server) = serve_once(401, body.to_string(), Duration::ZERO);
    let error = anthropic(&endpoint).ask("q", "", TIMEOUT).unwrap_err();
    let PlannerError::Http { status, message } = &error else {
        panic!("expected an HTTP error, got {error:?}")
    };
    assert_eq!(*status, 401);
    assert!(message.starts_with("invalid x-api-key"), "{message}");
    assert_no_key(&error);
    server.join().unwrap();

    let body = json!({"error": {"message": format!("Incorrect API key provided: {OPENAI_KEY}."),
                      "type": "invalid_request_error", "code": "invalid_api_key"}});
    let (endpoint, _seen, server) = serve_once(401, body.to_string(), Duration::ZERO);
    let error = openai(&endpoint).ask("q", "", TIMEOUT).unwrap_err();
    assert!(
        matches!(error, PlannerError::Http { status: 401, .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("Incorrect API key provided"));
    assert_no_key(&error);
    server.join().unwrap();
}

#[test]
fn a_server_error_that_is_not_json_is_still_an_error() {
    let (endpoint, _seen, server) = serve_once(
        500,
        "<html>Internal Server Error</html>".to_string(),
        Duration::ZERO,
    );
    let error = openai(&endpoint).ask("q", "", TIMEOUT).unwrap_err();
    assert_eq!(
        error,
        PlannerError::Http {
            status: 500,
            message: "<html>Internal Server Error</html>".to_string()
        }
    );
    server.join().unwrap();
}

#[test]
fn a_refusal_is_reported_as_one() {
    let reply = json!({"content": [], "stop_reason": "refusal", "stop_details": {"type": "refusal", "category": "other"}});
    let (endpoint, _seen, server) = serve_once(200, reply.to_string(), Duration::ZERO);
    assert_eq!(
        anthropic(&endpoint).ask("q", "", TIMEOUT),
        Err(PlannerError::Refused("other".to_string()))
    );
    server.join().unwrap();
}

#[test]
fn a_slow_provider_is_a_timeout() {
    let reply =
        json!({"content": [{"type": "text", "text": "too late"}], "stop_reason": "end_turn"});
    let (endpoint, _seen, server) = serve_once(200, reply.to_string(), Duration::from_millis(1500));
    let began = std::time::Instant::now();
    let error = anthropic(&endpoint)
        .ask("q", "", Duration::from_millis(300))
        .unwrap_err();
    assert_eq!(error, PlannerError::Timeout);
    assert!(
        began.elapsed() < Duration::from_millis(1400),
        "the timeout was not kept: {:?}",
        began.elapsed()
    );
    assert_no_key(&error);
    server.join().unwrap();
}

#[test]
fn an_unreachable_provider_is_a_network_error_without_the_key() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    for error in [
        anthropic(&endpoint).ask("q", "", TIMEOUT).unwrap_err(),
        openai(&endpoint).ask("q", "", TIMEOUT).unwrap_err(),
    ] {
        assert!(matches!(error, PlannerError::Network(_)), "{error:?}");
        assert_no_key(&error);
    }
}

#[test]
fn an_https_address_fails_cleanly_against_a_server_that_is_not_tls() {
    // The real endpoints are `https://`. This makes the TLS setup run
    // (rustls with the ring provider and the bundled roots) without leaving
    // the machine: the handshake must end in an error, not in a panic.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!("https://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.write_all(b"this is not TLS\r\n");
        }
    });
    let error = anthropic(&endpoint).ask("q", "", TIMEOUT).unwrap_err();
    assert!(matches!(error, PlannerError::Network(_)), "{error:?}");
    assert_no_key(&error);
    server.join().unwrap();
}
