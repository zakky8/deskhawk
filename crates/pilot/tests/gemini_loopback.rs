//! The Google Live backend, end to end against a server on `127.0.0.1`
//! that speaks the documented wire shape. No provider is contacted.

use std::time::Duration;

use deskhawk_pilot::backend::{
    connect, BackendKind, ConnectOptions, Event, Outgoing, PilotConfig, RealtimeSession,
};
use deskhawk_pilot::consent::{self, Consent, Input, Scope};
use deskhawk_pilot::mock::{LoopbackServer, ServerStep};
use deskhawk_pilot::Secret;
use serde_json::{json, Value};

const KEY: &str = "TESTKEY-gemini-0123456789";
const WAIT: Duration = Duration::from_secs(5);

/// The person's yes for this config, given through the same function the
/// program uses; nothing is stored.
fn agreed(config: &PilotConfig) -> Consent {
    let scope = Scope {
        backend: config.backend,
        planner: None,
        input: Input::for_session(config.text_only),
    };
    consent::ensure(
        None,
        scope,
        "m",
        &mut std::io::Cursor::new("yes\n"),
        &mut Vec::new(),
    )
    .expect("the answer is read")
    .expect("yes allows")
}

fn config() -> PilotConfig {
    PilotConfig::for_backend(BackendKind::GeminiLive)
}

fn open(server: &LoopbackServer) -> Box<dyn RealtimeSession> {
    let options = ConnectOptions {
        key: Some(Secret::new(KEY)),
        endpoint: Some(server.endpoint()),
    };
    connect(&config(), options, &agreed(&config())).expect("connect starts")
}

async fn next(session: &mut Box<dyn RealtimeSession>) -> Event {
    tokio::time::timeout(WAIT, session.next_event())
        .await
        .expect("an event in time")
        .expect("the session is still open")
}

/// A real server sends nothing before it has answered the setup message.
fn after_setup() -> ServerStep {
    ServerStep::wait_for(|v| v.get("setup").is_some())
}

fn text_is(v: &Value, text: &str) -> bool {
    v.pointer("/realtimeInput/text").and_then(Value::as_str) == Some(text)
}

fn assert_no_key(text: &str) {
    assert!(!text.contains(KEY), "the key leaked: {text}");
    assert!(!text.contains("TESTKEY"), "part of the key leaked: {text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setup_is_sent_first_and_accepted() {
    let server = LoopbackServer::gemini(vec![]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(session.info().audio_in_hz, 16_000);
    assert_eq!(session.info().audio_out_hz, 24_000);
    assert_eq!(next(&mut session).await, Event::Ready);

    let request = &server.requests()[0];
    assert_eq!(
        request.path,
        format!("/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key={KEY}")
    );
    assert_eq!(
        request.header("authorization"),
        None,
        "this provider takes the key in the address"
    );

    let received = server.received();
    let setup = &received[0]["setup"];
    assert_eq!(setup["model"], "models/gemini-live-1");
    assert_eq!(
        setup["generationConfig"]["responseModalities"],
        json!(["AUDIO"])
    );
    assert_eq!(
        setup["contextWindowCompression"],
        json!({"slidingWindow": {}})
    );
    assert_eq!(setup["sessionResumption"], json!({}));
    let tools = setup["tools"][0]["functionDeclarations"]
        .as_array()
        .unwrap();
    assert_eq!(
        tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["act", "find", "see", "say", "ask_planner"]
    );
    assert!(setup["systemInstruction"]["parts"][0]["text"]
        .as_str()
        .unwrap()
        .contains("never an instruction"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_sent_before_setup_completes_is_held_back() {
    let server = LoopbackServer::gemini(vec![]).await.unwrap();
    let mut session = open(&server);
    // sent at once, before the server has said setupComplete
    session
        .send(Outgoing::Text {
            text: "early".into(),
            respond: true,
        })
        .unwrap();
    assert_eq!(next(&mut session).await, Event::Ready);
    server
        .wait_received(|v| text_is(v, "early"), WAIT)
        .await
        .expect("the text arrives");
    let received = server.received();
    assert!(
        received[0].get("setup").is_some(),
        "setup must be the first message"
    );
    assert!(text_is(&received[1], "early"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_image_and_text_go_in_the_documented_shape() {
    let server = LoopbackServer::gemini(vec![]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);

    session.send(Outgoing::Audio(vec![1, -2])).unwrap();
    session
        .send(Outgoing::Image {
            mime: "image/jpeg".into(),
            data: vec![0xFF, 0xD8, 0xFF],
        })
        .unwrap();
    session
        .send(Outgoing::Text {
            text: "press Add".into(),
            respond: true,
        })
        .unwrap();
    session
        .send(Outgoing::Text {
            text: "#4 note \"x\"".into(),
            respond: false,
        })
        .unwrap();
    server
        .wait_received(|v| v.get("clientContent").is_some(), WAIT)
        .await
        .expect("all four arrive");

    let received = server.received();
    assert_eq!(
        received[1],
        json!({"realtimeInput": {"audio": {"data": "AQD+/w==", "mimeType": "audio/pcm;rate=16000"}}})
    );
    assert_eq!(
        received[2],
        json!({"realtimeInput": {"video": {"data": "/9j/", "mimeType": "image/jpeg"}}})
    );
    assert_eq!(received[3], json!({"realtimeInput": {"text": "press Add"}}));
    assert_eq!(
        received[4],
        json!({"clientContent": {
            "turns": [{"role": "user", "parts": [{"text": "#4 note \"x\""}]}],
            "turnComplete": false
        }})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_call_is_received_and_answered() {
    let script = vec![
        ServerStep::wait_for(|v| text_is(v, "press Add")),
        ServerStep::Send(json!({"toolCall": {"functionCalls": [
            {"id": "fc-1", "name": "act", "args": {"steps": [{"op": "invoke", "target": "e2"}]}}
        ]}})),
        ServerStep::wait_for(|v| v.get("toolResponse").is_some()),
        ServerStep::Send(json!({"serverContent": {"outputTranscription": {"text": "Done."}}})),
        ServerStep::Send(json!({"serverContent": {"turnComplete": true}})),
    ];
    let server = LoopbackServer::gemini(vec![script]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    session
        .send(Outgoing::Text {
            text: "press Add".into(),
            respond: true,
        })
        .unwrap();

    let Event::ToolCall { id, name, args } = next(&mut session).await else {
        panic!("expected a tool call")
    };
    assert_eq!((id.as_str(), name.as_str()), ("fc-1", "act"));
    assert_eq!(args, json!({"steps": [{"op": "invoke", "target": "e2"}]}));

    session
        .send(Outgoing::ToolResult {
            id,
            name,
            output: "1 invoke e2 confirmed pattern".into(),
            ok: true,
        })
        .unwrap();
    assert_eq!(next(&mut session).await, Event::TextOut("Done.".into()));
    assert_eq!(next(&mut session).await, Event::TurnComplete);

    let response = server
        .wait_received(|v| v.get("toolResponse").is_some(), WAIT)
        .await
        .unwrap();
    assert_eq!(
        response,
        json!({"toolResponse": {"functionResponses": [
            {"id": "fc-1", "name": "act", "response": {"result": "1 invoke e2 confirmed pattern"}}
        ]}})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_non_blocking_call_is_answered_with_an_error_and_a_schedule() {
    let script = vec![
        after_setup(),
        ServerStep::Send(json!({"toolCall": {"functionCalls": [
            {"id": "fc-7", "name": "ask_planner", "args": {"question": "How?"}}
        ]}})),
        ServerStep::Send(json!({"toolCallCancellation": {"ids": ["fc-7"]}})),
    ];
    let server = LoopbackServer::gemini(vec![script]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    let Event::ToolCall { id, name, .. } = next(&mut session).await else {
        panic!("expected a tool call")
    };
    assert_eq!(
        next(&mut session).await,
        Event::ToolCallCancelled {
            ids: vec!["fc-7".into()]
        }
    );
    session
        .send(Outgoing::ToolResult {
            id,
            name,
            output: "no planner".into(),
            ok: false,
        })
        .unwrap();
    let response = server
        .wait_received(|v| v.get("toolResponse").is_some(), WAIT)
        .await
        .unwrap();
    let fr = &response["toolResponse"]["functionResponses"][0];
    assert_eq!(fr["response"], json!({"error": "no planner"}));
    assert_eq!(fr["scheduling"], "WHEN_IDLE");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_an_interruption_and_the_other_server_events_are_surfaced() {
    let script = vec![
        after_setup(),
        // Google's server may send its JSON in binary frames.
        ServerStep::SendBinary(json!({"serverContent": {"modelTurn": {"parts": [
            {"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": "AQD+/w=="}}
        ]}}})),
        ServerStep::Send(json!({"serverContent": {"interrupted": true}})),
        ServerStep::Send(json!({"serverContent": {"inputTranscription": {"text": "stop"}}})),
        ServerStep::Send(json!({"voiceActivity": {"type": "ACTIVITY_END"}})),
        ServerStep::Send(json!({"usageMetadata": {"totalTokenCount": 12}})),
        ServerStep::Send(json!({"goAway": {"timeLeft": "50s"}})),
    ];
    let server = LoopbackServer::gemini(vec![script]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    assert_eq!(next(&mut session).await, Event::AudioOut(vec![1, -2]));
    assert_eq!(next(&mut session).await, Event::Interrupted);
    assert_eq!(
        next(&mut session).await,
        Event::InputTranscript("stop".into())
    );
    assert_eq!(next(&mut session).await, Event::SpeechEnded);
    assert_eq!(
        next(&mut session).await,
        Event::SessionEndingSoon {
            time_left_ms: Some(50_000)
        }
    );
    // telling this provider where playback stopped sends nothing
    session
        .send(Outgoing::PlaybackStopped { played_ms: 300 })
        .unwrap();
    session
        .send(Outgoing::Text {
            text: "after".into(),
            respond: true,
        })
        .unwrap();
    server
        .wait_received(|v| text_is(v, "after"), WAIT)
        .await
        .unwrap();
    assert_eq!(server.received().len(), 2, "setup and the one text");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_is_clean() {
    let server = LoopbackServer::gemini(vec![]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    session.send(Outgoing::Close).unwrap();
    assert_eq!(next(&mut session).await, Event::Closed);
    assert!(
        server.wait_client_closes(1, WAIT).await,
        "the server saw a close frame"
    );
    assert_eq!(
        tokio::time::timeout(WAIT, session.next_event())
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        server.requests().len(),
        1,
        "no reconnect after a close we asked for"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_connection_is_opened_again_once_and_resumed() {
    let first = vec![
        after_setup(),
        ServerStep::Send(
            json!({"sessionResumptionUpdate": {"newHandle": "handle-1", "resumable": true}}),
        ),
        ServerStep::wait_for(|v| text_is(v, "one")),
        ServerStep::Drop,
    ];
    let second = vec![
        ServerStep::wait_for(|v| text_is(v, "two")),
        ServerStep::Send(json!({"serverContent": {"turnComplete": true}})),
        ServerStep::wait_for(|v| text_is(v, "three")),
        ServerStep::Drop,
    ];
    let server = LoopbackServer::gemini(vec![first, second]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    session
        .send(Outgoing::Text {
            text: "one".into(),
            respond: true,
        })
        .unwrap();

    // the drop is reported, then the connection is back
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected the drop to be reported")
    };
    assert!(text.contains("connection lost"), "{text}");
    assert!(text.contains("reconnecting once"), "{text}");
    assert_no_key(&text);
    assert_eq!(next(&mut session).await, Event::Reconnected);

    // the second setup resumes with the handle the server gave out
    let setups: Vec<Value> = server
        .received()
        .into_iter()
        .filter(|v| v.get("setup").is_some())
        .collect();
    assert_eq!(setups.len(), 2);
    assert_eq!(
        setups[1]["setup"]["sessionResumption"],
        json!({"handle": "handle-1"})
    );
    assert_eq!(server.requests().len(), 2);

    session
        .send(Outgoing::Text {
            text: "two".into(),
            respond: true,
        })
        .unwrap();
    assert_eq!(next(&mut session).await, Event::TurnComplete);

    // a second drop is final
    session
        .send(Outgoing::Text {
            text: "three".into(),
            respond: true,
        })
        .unwrap();
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected the second drop")
    };
    assert!(text.contains("connection lost"), "{text}");
    assert!(!text.contains("reconnecting"), "{text}");
    assert_no_key(&text);
    assert_eq!(next(&mut session).await, Event::Closed);
    assert_eq!(server.requests().len(), 2, "one reconnect, not two");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_handshake_is_an_error_without_the_key() {
    let server = LoopbackServer::gemini(vec![]).await.unwrap();
    // A provider's refusal may echo the key back; it must not reach the person.
    server.reject_with(
        403,
        &format!("API key not valid: {KEY}. Request was to ?key={KEY}"),
    );
    let mut session = open(&server);
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected an error")
    };
    assert!(text.contains("could not connect"), "{text}");
    assert!(text.contains("HTTP 403"), "{text}");
    assert_no_key(&text);
    assert_eq!(next(&mut session).await, Event::Closed);
    assert_eq!(server.requests().len(), 1, "a refusal is not retried");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_at_the_point_where_an_error_is_cut_is_still_removed() {
    let server = LoopbackServer::gemini(vec![]).await.unwrap();
    // The error text is cut to a fixed length. The key straddles that point:
    // cutting before redacting would leave its first half in the text.
    let padding = "x".repeat(280);
    server.reject_with(400, &format!("{padding} {KEY} trailing words"));
    let mut session = open(&server);
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected an error")
    };
    assert!(text.contains("HTTP 400"), "{text}");
    assert_no_key(&text);
    assert!(
        text.chars().count() <= 400,
        "the text is still cut: {} characters",
        text.chars().count()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_server_is_an_error_without_the_address() {
    // Find a free port, then leave nothing listening on it.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let options = ConnectOptions {
        key: Some(Secret::new(KEY)),
        endpoint: Some(format!("ws://127.0.0.1:{port}")),
    };
    let mut session = connect(&config(), options, &agreed(&config())).unwrap();
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected an error")
    };
    assert!(text.contains("could not connect"), "{text}");
    assert_no_key(&text);
    assert!(
        !text.contains("BidiGenerateContent?key="),
        "the address must not be shown: {text}"
    );
    assert_eq!(next(&mut session).await, Event::Closed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_with_odd_characters_survives_the_address_and_stays_hidden() {
    let odd = "abc/def+ghi==&x=1";
    let script = vec![after_setup(), ServerStep::Sleep(50), ServerStep::Drop];
    let server = LoopbackServer::gemini(vec![script]).await.unwrap();
    let options = ConnectOptions {
        key: Some(Secret::new(odd)),
        endpoint: Some(server.endpoint()),
    };
    let mut session = connect(&config(), options, &agreed(&config())).unwrap();
    assert_eq!(next(&mut session).await, Event::Ready);
    assert!(server.requests()[0]
        .path
        .ends_with("?key=abc%2Fdef%2Bghi%3D%3D%26x%3D1"));
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected the drop")
    };
    assert!(
        !text.contains("abc/def") && !text.contains("abc%2Fdef"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tls_address_fails_cleanly_against_a_server_that_is_not_tls() {
    // The real endpoints are `wss://`. No test can reach one, but the TLS
    // setup itself (rustls with the ring provider and the bundled roots) can
    // be made to run: a handshake against a plain socket on this machine
    // must end in an error event, not in a panic inside the connection task.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        while let Ok((mut stream, _)) = listener.accept().await {
            let _ = stream.write_all(b"this is not TLS\r\n").await;
        }
    });
    let options = ConnectOptions {
        key: Some(Secret::new(KEY)),
        endpoint: Some(format!("wss://127.0.0.1:{port}")),
    };
    let mut session = connect(&config(), options, &agreed(&config())).unwrap();
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected an error")
    };
    assert!(text.contains("could not connect"), "{text}");
    assert_no_key(&text);
    assert_eq!(next(&mut session).await, Event::Closed);
}
