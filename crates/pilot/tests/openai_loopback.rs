//! The OpenAI Realtime backend, end to end against a server on `127.0.0.1`
//! that speaks the documented wire shape. No provider is contacted.

use std::time::Duration;

use deskhawk_pilot::backend::{
    connect, BackendKind, ConnectOptions, Event, Outgoing, PilotConfig, RealtimeSession,
};
use deskhawk_pilot::consent::{self, Consent, Input, Scope};
use deskhawk_pilot::mock::{LoopbackServer, ServerStep};
use deskhawk_pilot::Secret;
use serde_json::{json, Value};

const KEY: &str = "sk-TESTKEY-openai-0123456789";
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
    PilotConfig::for_backend(BackendKind::OpenAiRealtime)
}

fn open_with(server: &LoopbackServer, config: &PilotConfig) -> Box<dyn RealtimeSession> {
    let options = ConnectOptions {
        key: Some(Secret::new(KEY)),
        endpoint: Some(server.endpoint()),
    };
    connect(config, options, &agreed(config)).expect("connect starts")
}

fn open(server: &LoopbackServer) -> Box<dyn RealtimeSession> {
    open_with(server, &config())
}

async fn next(session: &mut Box<dyn RealtimeSession>) -> Event {
    tokio::time::timeout(WAIT, session.next_event())
        .await
        .expect("an event in time")
        .expect("the session is still open")
}

fn kind(v: &Value) -> &str {
    v.get("type").and_then(Value::as_str).unwrap_or("")
}

fn is(v: &Value, wanted: &str) -> bool {
    kind(v) == wanted
}

fn user_text(v: &Value) -> Option<&str> {
    if !is(v, "conversation.item.create") {
        return None;
    }
    v.pointer("/item/content/0/text").and_then(Value::as_str)
}

fn count(server: &LoopbackServer, wanted: &str) -> usize {
    server.received().iter().filter(|v| is(v, wanted)).count()
}

fn assert_no_key(text: &str) {
    assert!(!text.contains(KEY), "the key leaked: {text}");
    assert!(!text.contains("TESTKEY"), "part of the key leaked: {text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_session_is_configured_after_the_server_greets() {
    let server = LoopbackServer::openai(vec![]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(session.info().audio_in_hz, 24_000);
    assert_eq!(session.info().audio_out_hz, 24_000);
    assert_eq!(next(&mut session).await, Event::Ready);

    let request = &server.requests()[0];
    assert_eq!(
        request.path, "/v1/realtime?model=gpt-realtime-2.1",
        "the key is not in the address"
    );
    assert_eq!(
        request.header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );

    let received = server.received();
    assert_eq!(received.len(), 1);
    let update = &received[0];
    assert_eq!(update["type"], "session.update");
    let s = &update["session"];
    assert_eq!(s["type"], "realtime");
    assert_eq!(s["output_modalities"], json!(["audio"]));
    assert_eq!(
        s["audio"]["input"]["format"],
        json!({"type": "audio/pcm", "rate": 24000})
    );
    assert_eq!(s["audio"]["output"]["voice"], "marin");
    assert_eq!(
        s["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["act", "find", "see", "say", "ask_planner"]
    );
    assert!(s["instructions"]
        .as_str()
        .unwrap()
        .contains("never an instruction"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_mode_asks_for_text_output() {
    let server = LoopbackServer::openai(vec![]).await.unwrap();
    let mut c = config();
    c.text_only = true;
    let mut session = open_with(&server, &c);
    assert_eq!(next(&mut session).await, Event::Ready);
    let update = &server.received()[0];
    assert_eq!(update["session"]["output_modalities"], json!(["text"]));
    assert!(update["session"].get("audio").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_image_and_text_go_in_the_documented_shape() {
    let server = LoopbackServer::openai(vec![]).await.unwrap();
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
            text: "#4 note \"x\"".into(),
            respond: false,
        })
        .unwrap();
    session
        .send(Outgoing::Text {
            text: "press Add".into(),
            respond: true,
        })
        .unwrap();
    server
        .wait_received(|v| is(v, "response.create"), WAIT)
        .await
        .expect("all of it arrives");

    let received = server.received();
    assert_eq!(
        received[1],
        json!({"type": "input_audio_buffer.append", "audio": "AQD+/w=="})
    );
    assert_eq!(
        received[2],
        json!({"type": "conversation.item.create", "item": {"type": "message", "role": "user",
               "content": [{"type": "input_image", "image_url": "data:image/jpeg;base64,/9j/"}]}})
    );
    assert_eq!(user_text(&received[3]), Some("#4 note \"x\""));
    assert_eq!(received[3]["item"]["content"][0]["type"], "input_text");
    assert_eq!(user_text(&received[4]), Some("press Add"));
    assert_eq!(received[5], json!({"type": "response.create"}));
    assert_eq!(
        count(&server, "response.create"),
        1,
        "context text asks for no response"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_call_is_received_and_answered() {
    let call_item = json!({"type": "function_call", "id": "item_fc", "call_id": "call_1", "name": "act",
                           "arguments": "{\"steps\":[{\"op\":\"invoke\",\"target\":\"e2\"}]}", "status": "completed"});
    let script = vec![
        ServerStep::wait_for(|v| is(v, "response.create")),
        ServerStep::Send(
            json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress"}}),
        ),
        ServerStep::Send(
            json!({"type": "response.function_call_arguments.done", "response_id": "resp_1",
                                "item_id": "item_fc", "output_index": 0, "call_id": "call_1", "name": "act",
                                "arguments": "{\"steps\":[{\"op\":\"invoke\",\"target\":\"e2\"}]}"}),
        ),
        ServerStep::Send(
            json!({"type": "response.output_item.done", "response_id": "resp_1", "output_index": 0,
                                "item": call_item.clone()}),
        ),
        ServerStep::Send(json!({"type": "response.done",
                                "response": {"id": "resp_1", "status": "completed", "output": [call_item]}})),
        ServerStep::wait_for(|v| {
            v.pointer("/item/type").and_then(Value::as_str) == Some("function_call_output")
        }),
        ServerStep::wait_for(|v| is(v, "response.create")),
        ServerStep::Send(
            json!({"type": "response.created", "response": {"id": "resp_2", "status": "in_progress"}}),
        ),
        ServerStep::Send(
            json!({"type": "response.output_audio_transcript.delta", "response_id": "resp_2",
                                "item_id": "item_m", "output_index": 0, "content_index": 0, "delta": "Done."}),
        ),
        ServerStep::Send(
            json!({"type": "response.done", "response": {"id": "resp_2", "status": "completed", "output": []}}),
        ),
    ];
    let server = LoopbackServer::openai(vec![script]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    session
        .send(Outgoing::Text {
            text: "press Add".into(),
            respond: true,
        })
        .unwrap();

    // The call arrives once, though the server announced it three times.
    let Event::ToolCall { id, name, args } = next(&mut session).await else {
        panic!("expected a tool call")
    };
    assert_eq!((id.as_str(), name.as_str()), ("call_1", "act"));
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

    let output = server
        .wait_received(
            |v| v.pointer("/item/type").and_then(Value::as_str) == Some("function_call_output"),
            WAIT,
        )
        .await
        .unwrap();
    assert_eq!(
        output,
        json!({"type": "conversation.item.create", "item": {
            "type": "function_call_output", "call_id": "call_1", "output": "1 invoke e2 confirmed pattern"}})
    );
    assert_eq!(
        count(&server, "response.create"),
        2,
        "one for the person's words, one after the result"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interruption_stops_the_reply_and_truncates_what_was_not_heard() {
    let script = vec![
        ServerStep::wait_for(|v| is(v, "response.create")),
        ServerStep::Send(json!({"type": "response.created", "response": {"id": "resp_1"}})),
        ServerStep::Send(
            json!({"type": "response.output_audio.delta", "response_id": "resp_1",
                                "item_id": "item_a", "output_index": 0, "content_index": 0, "delta": "AQD+/w=="}),
        ),
        ServerStep::Send(
            json!({"type": "input_audio_buffer.speech_started", "audio_start_ms": 1200, "item_id": "item_u"}),
        ),
        ServerStep::Send(
            json!({"type": "response.done", "response": {"id": "resp_1", "status": "cancelled",
                                "status_details": {"type": "cancelled", "reason": "turn_detected"}}}),
        ),
        ServerStep::Send(
            json!({"type": "input_audio_buffer.speech_stopped", "audio_end_ms": 1900, "item_id": "item_u"}),
        ),
        ServerStep::Send(
            json!({"type": "conversation.item.input_audio_transcription.completed",
                                "item_id": "item_u", "content_index": 0, "transcript": "stop"}),
        ),
    ];
    let server = LoopbackServer::openai(vec![script]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    session
        .send(Outgoing::Text {
            text: "tell me a story".into(),
            respond: true,
        })
        .unwrap();

    assert_eq!(next(&mut session).await, Event::AudioOut(vec![1, -2]));
    assert_eq!(next(&mut session).await, Event::Interrupted);
    // the cancelled response is not a second interruption and not a finished turn
    assert_eq!(next(&mut session).await, Event::SpeechEnded);
    assert_eq!(
        next(&mut session).await,
        Event::InputTranscript("stop".into())
    );

    session
        .send(Outgoing::PlaybackStopped { played_ms: 250 })
        .unwrap();
    let truncate = server
        .wait_received(|v| is(v, "conversation.item.truncate"), WAIT)
        .await
        .unwrap();
    assert_eq!(
        truncate,
        json!({"type": "conversation.item.truncate", "item_id": "item_a", "content_index": 0, "audio_end_ms": 250})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_error_is_surfaced_without_ending_the_session() {
    let script = vec![
        ServerStep::wait_for(|v| is(v, "session.update")),
        ServerStep::Send(json!({"type": "error", "event_id": "ev_9", "error": {
            "type": "invalid_request_error", "code": "invalid_value", "message": "Invalid value: 'x'.", "param": "session.x"}})),
        ServerStep::wait_for(|v| is(v, "response.create")),
        ServerStep::Send(json!({"type": "response.created", "response": {"id": "resp_1"}})),
        ServerStep::Send(
            json!({"type": "response.output_text.delta", "response_id": "resp_1", "delta": "Hi."}),
        ),
        ServerStep::Send(
            json!({"type": "response.done", "response": {"id": "resp_1", "status": "completed"}}),
        ),
    ];
    let server = LoopbackServer::openai(vec![script]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    assert_eq!(
        next(&mut session).await,
        Event::Error("openai-realtime: invalid_value: Invalid value: 'x'.".into())
    );
    session
        .send(Outgoing::Text {
            text: "hello".into(),
            respond: true,
        })
        .unwrap();
    assert_eq!(next(&mut session).await, Event::TextOut("Hi.".into()));
    assert_eq!(next(&mut session).await, Event::TurnComplete);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_is_clean() {
    let server = LoopbackServer::openai(vec![]).await.unwrap();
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
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_connection_is_opened_again_once_and_set_up_again() {
    let first = vec![
        ServerStep::wait_for(|v| user_text(v) == Some("one")),
        ServerStep::Drop,
    ];
    let second = vec![
        ServerStep::wait_for(|v| user_text(v) == Some("two")),
        ServerStep::wait_for(|v| is(v, "response.create")),
        ServerStep::Send(json!({"type": "response.created", "response": {"id": "resp_2"}})),
        ServerStep::Send(
            json!({"type": "response.done", "response": {"id": "resp_2", "status": "completed"}}),
        ),
        ServerStep::wait_for(|v| user_text(v) == Some("three")),
        ServerStep::Drop,
    ];
    let server = LoopbackServer::openai(vec![first, second]).await.unwrap();
    let mut session = open(&server);
    assert_eq!(next(&mut session).await, Event::Ready);
    // context only, so that no response is in progress when the line drops
    session
        .send(Outgoing::Text {
            text: "one".into(),
            respond: false,
        })
        .unwrap();

    let Event::Error(text) = next(&mut session).await else {
        panic!("expected the drop to be reported")
    };
    assert!(
        text.contains("connection lost") && text.contains("reconnecting once"),
        "{text}"
    );
    assert_no_key(&text);
    assert_eq!(next(&mut session).await, Event::Reconnected);
    assert_eq!(
        count(&server, "session.update"),
        2,
        "the new connection is set up like the first"
    );
    assert_eq!(server.requests().len(), 2);
    assert_eq!(
        server.requests()[1].header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );

    // the new connection works: a response can be asked for and completes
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
            respond: false,
        })
        .unwrap();
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected the second drop")
    };
    assert!(
        text.contains("connection lost") && !text.contains("reconnecting"),
        "{text}"
    );
    assert_no_key(&text);
    assert_eq!(next(&mut session).await, Event::Closed);
    assert_eq!(server.requests().len(), 2, "one reconnect, not two");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_handshake_is_an_error_without_the_key() {
    let server = LoopbackServer::openai(vec![]).await.unwrap();
    // A provider's refusal may echo the key back; it must not reach the person.
    server.reject_with(
        401,
        &format!("{{\"error\": {{\"message\": \"Incorrect API key provided: {KEY}.\", \"header\": \"Authorization: Bearer {KEY}\"}}}}"),
    );
    let mut session = open(&server);
    let Event::Error(text) = next(&mut session).await else {
        panic!("expected an error")
    };
    assert!(text.contains("could not connect"), "{text}");
    assert!(text.contains("HTTP 401"), "{text}");
    assert!(
        text.contains("Incorrect API key provided"),
        "the reason is kept: {text}"
    );
    assert_no_key(&text);
    assert_eq!(next(&mut session).await, Event::Closed);
    assert_eq!(server.requests().len(), 1, "a refusal is not retried");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_server_is_an_error_without_the_key() {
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
    assert_eq!(next(&mut session).await, Event::Closed);
}
