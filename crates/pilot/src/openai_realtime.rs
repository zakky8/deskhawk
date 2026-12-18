//! OpenAI Realtime API backend (WebSocket).
//!
//! # What the documentation said, read on 2026-12-18
//!
//! Nothing here has been run against the live service: there is no key on
//! the build machine. Every fact below comes from the pages named, and every
//! "not confirmed" item sits behind one constant or one function in this
//! file so it is easy to correct.
//!
//! Pages (the `platform.openai.com` addresses redirect to these):
//! - (O1) <https://developers.openai.com/api/docs/guides/realtime-websocket>
//! - (O2) <https://developers.openai.com/api/docs/guides/realtime-conversations>
//! - (O3) <https://developers.openai.com/api/reference/resources/realtime>
//! - (O4) <https://developers.openai.com/api/docs/models>
//!
//! Endpoint and key
//! - `wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1` with the
//!   header `Authorization: Bearer KEY` (O1). The key is in a header, never
//!   in the address.
//! - Not confirmed: whether an `OpenAI-Beta` header is still accepted or
//!   needed. (O1) does not mention it; none is sent.
//!
//! Setup
//! - The server speaks first with `session.created`. The client then sends
//!   `{"type": "session.update", "session": {"type": "realtime", ...}}` and
//!   the server answers `session.updated` (O1, O3).
//! - Session fields used: `instructions`, `output_modalities` (`["audio"]`
//!   or `["text"]`, one of them, not both), `audio.input.format`
//!   (`{"type": "audio/pcm", "rate": 24000}`), `audio.input.turn_detection`
//!   (`server_vad` or `semantic_vad`, with `create_response` and
//!   `interrupt_response`), `audio.input.transcription` (`model`,
//!   `language`), `audio.output.format`, `audio.output.voice`, `tools`
//!   (`{"type": "function", "name", "description", "parameters"}`) and
//!   `tool_choice` (O2, O3).
//!
//! Audio
//! - In: 24 kHz mono 16-bit PCM, base64, `{"type":
//!   "input_audio_buffer.append", "audio": BASE64}`; one chunk at most
//!   15 MB (O2).
//! - Out: `response.output_audio.delta` with base64 PCM in `delta`, at the
//!   session's output format (24 kHz PCM here) (O2, O3).
//!
//! Text and images
//! - `{"type": "conversation.item.create", "item": {"type": "message",
//!   "role": "user", "content": [{"type": "input_text", "text": ...}]}}`,
//!   then `{"type": "response.create"}` to ask for an answer (O2).
//! - An image is a content part `{"type": "input_image", "image_url":
//!   "data:image/jpeg;base64,..."}`; PNG and JPEG (O2, O3).
//! - Not confirmed: a size limit for an image, and that `gpt-realtime-2.1`
//!   takes images. (O2) names `gpt-realtime-2` and `gpt-realtime` for image
//!   input; the design names 2.1.
//!
//! Tools
//! - A call arrives as `response.function_call_arguments.done` with
//!   `call_id`, `name` and `arguments` (a JSON string), and as an output item
//!   of type `function_call` in `response.output_item.done` and
//!   `response.done` (O2, O3). Both are read; a call is passed on once.
//! - The answer is `conversation.item.create` with `{"type":
//!   "function_call_output", "call_id", "output"}` followed by
//!   `response.create` (O2). A `response.create` is held back while a
//!   response is in progress or other calls of it are unanswered.
//! - No non-blocking call behaviour is offered on the pages read.
//!
//! Turn events
//! - Interruption: `input_audio_buffer.speech_started`; by default the
//!   server cancels the response, which ends with `response.done`, status
//!   `cancelled`, reason `turn_detected`. The client cuts what was not
//!   played with `conversation.item.truncate` (`item_id`, `content_index`,
//!   `audio_end_ms`) (O2, O3).
//! - End of the person's speech: `input_audio_buffer.speech_stopped` (O3).
//! - Words: `response.output_audio_transcript.delta` (speech) and
//!   `response.output_text.delta` (text mode) (O2, O3).
//! - The person's transcript:
//!   `conversation.item.input_audio_transcription.completed` with
//!   `transcript` (O3). Not confirmed: which transcription model suits a
//!   conversation session; see [`TRANSCRIBE_MODEL`]. Not confirmed: the form
//!   of `language`; a two-letter code is sent.
//! - End of turn: `response.done` with `response.status` `completed`,
//!   `cancelled`, `failed` or `incomplete` (O3).
//! - Errors: `{"type": "error", "error": {"type", "code", "message",
//!   "param", "event_id"}}` (O3).
//!
//! Session length
//! - At most 60 minutes (O2). No "ending soon" event and no resumption were
//!   found; after a reconnect the conversation starts empty.
//!
//! Model ids on (O3, O4): `gpt-realtime-2.1`, `gpt-realtime-2.1-mini`,
//! `gpt-realtime-1.5`. Voices on (O3): alloy, ash, ballad, coral, echo, sage,
//! shimmer, verse, marin, cedar (marin and cedar recommended).

use std::collections::HashSet;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Value};

use crate::backend::{BackendInfo, ChannelSession, Event, Outgoing, PilotConfig};
use crate::redact::{percent_encode, Secret};
use crate::ws::{self, bytes_to_pcm, pcm_to_bytes, Decoded, Wire, WsTarget};

/// The date the pages above were read.
pub const DOCS_READ_ON: &str = "2026-12-18";

pub const HOST: &str = "wss://api.openai.com";
pub const PATH: &str = "/v1/realtime";
/// Environment variables read for the key, in order.
pub const KEY_VARS: &[&str] = &["OPENAI_API_KEY"];

pub const DEFAULT_MODEL: &str = "gpt-realtime-2.1";
pub const DEFAULT_VOICE: &str = "marin";

pub const AUDIO_HZ: u32 = 24_000;

/// Not confirmed as the right choice for a conversation session. The other
/// ids on (O3): `gpt-live-transcribe`, `gpt-realtime-whisper`, `whisper-1`.
pub const TRANSCRIBE_MODEL: &str = "gpt-transcribe";

/// Voice activity detection mode: `semantic_vad` or `server_vad` (O3).
pub const TURN_DETECTION: &str = "semantic_vad";

pub const INFO: BackendInfo = BackendInfo {
    provider: "openai-realtime",
    audio_in_hz: AUDIO_HZ,
    audio_out_hz: AUDIO_HZ,
};

/// The address to connect to. It carries the model id and no key.
pub fn url(endpoint: Option<&str>, model: &str) -> String {
    let base = endpoint.unwrap_or(HOST).trim_end_matches('/');
    format!("{base}{PATH}?model={}", percent_encode(model))
}

/// The value of the `Authorization` header. It holds the key: never log it.
pub fn authorization(key: &Secret) -> String {
    format!("Bearer {}", key.expose())
}

/// The language as sent to the transcriber: the part before the first `-`.
fn short_language(tag: &str) -> String {
    tag.trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// The `session.update` that configures a session.
pub fn session_update(config: &PilotConfig) -> Value {
    let mut session = json!({
        "type": "realtime",
        "instructions": config.system_prompt,
        "output_modalities": [if config.text_only { "text" } else { "audio" }],
        "tool_choice": "auto",
    });
    if !config.text_only {
        let mut transcription = json!({"model": TRANSCRIBE_MODEL});
        let language = short_language(&config.language);
        if !language.is_empty() {
            transcription["language"] = json!(language);
        }
        session["audio"] = json!({
            "input": {
                "format": {"type": "audio/pcm", "rate": AUDIO_HZ},
                "transcription": transcription,
                "turn_detection": {
                    "type": TURN_DETECTION,
                    "create_response": true,
                    "interrupt_response": true
                }
            },
            "output": {
                "format": {"type": "audio/pcm", "rate": AUDIO_HZ},
                "voice": config.voice_name()
            }
        });
    }
    let tools: Vec<Value> = config
        .tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters
            })
        })
        .collect();
    session["tools"] = Value::Array(tools);
    json!({"type": "session.update", "session": session})
}

/// What the client must remember between messages.
#[derive(Debug, Default)]
pub struct OpenAiState {
    /// A response is being generated (or was just asked for).
    response_active: bool,
    /// `response.create` was sent and `response.created` has not come back.
    awaiting_created: bool,
    /// A `response.create` is owed once the current response is done and
    /// every call of it is answered.
    need_response: bool,
    /// Calls passed on and not yet answered.
    pending_calls: HashSet<String>,
    /// Calls already passed on, so the same call is not passed on twice.
    seen_calls: HashSet<String>,
    /// The response in progress contained at least one tool call.
    calls_in_response: bool,
    /// `Interrupted` was already reported for the response in progress.
    interrupted: bool,
    /// The item whose audio is being played: id and content index.
    audio_item: Option<(String, u64)>,
}

impl OpenAiState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask for a response now, or note that one is owed.
    fn request_response(&mut self, out: &mut Vec<Value>) {
        if self.response_active || !self.pending_calls.is_empty() {
            self.need_response = true;
            return;
        }
        self.need_response = false;
        self.response_active = true;
        self.awaiting_created = true;
        out.push(json!({"type": "response.create"}));
    }

    fn tool_call(&mut self, call_id: &str, name: &str, arguments: &str, events: &mut Vec<Event>) {
        if call_id.is_empty() || !self.seen_calls.insert(call_id.to_string()) {
            return;
        }
        self.pending_calls.insert(call_id.to_string());
        self.calls_in_response = true;
        let args = if arguments.trim().is_empty() {
            json!({})
        } else {
            // Arguments that are not JSON go on as text; the tool layer
            // answers the model with a clear error.
            serde_json::from_str(arguments).unwrap_or_else(|_| Value::String(arguments.to_string()))
        };
        events.push(Event::ToolCall {
            id: call_id.to_string(),
            name: name.to_string(),
            args,
        });
    }
}

fn user_item(content: Value) -> Value {
    json!({
        "type": "conversation.item.create",
        "item": {"type": "message", "role": "user", "content": [content]}
    })
}

pub fn encode_audio(samples: &[i16]) -> Value {
    json!({"type": "input_audio_buffer.append", "audio": B64.encode(pcm_to_bytes(samples))})
}

pub fn encode_image(mime: &str, data: &[u8]) -> Value {
    user_item(json!({
        "type": "input_image",
        "image_url": format!("data:{mime};base64,{}", B64.encode(data))
    }))
}

pub fn encode_text(text: &str) -> Value {
    user_item(json!({"type": "input_text", "text": text}))
}

pub fn encode_tool_result(call_id: &str, output: &str) -> Value {
    json!({
        "type": "conversation.item.create",
        "item": {"type": "function_call_output", "call_id": call_id, "output": output}
    })
}

/// Everything one [`Outgoing`] becomes on this wire.
pub fn encode_outgoing(msg: &Outgoing, state: &mut OpenAiState) -> Vec<Value> {
    let mut out = Vec::new();
    match msg {
        Outgoing::Audio(samples) => out.push(encode_audio(samples)),
        Outgoing::Image { mime, data } => out.push(encode_image(mime, data)),
        Outgoing::Text { text, respond } => {
            out.push(encode_text(text));
            if *respond {
                state.request_response(&mut out);
            }
        }
        Outgoing::ToolResult { id, output, .. } => {
            out.push(encode_tool_result(id, output));
            state.pending_calls.remove(id);
            state.request_response(&mut out);
        }
        Outgoing::PlaybackStopped { played_ms } => {
            if let Some((item_id, content_index)) = state.audio_item.take() {
                out.push(json!({
                    "type": "conversation.item.truncate",
                    "item_id": item_id,
                    "content_index": content_index,
                    "audio_end_ms": played_ms
                }));
            }
        }
        Outgoing::Close => {}
    }
    out
}

/// What one server event means: the events for the session, the messages to
/// send back at once, and whether setup just completed.
pub fn decode_server(
    text: &str,
    state: &mut OpenAiState,
    config: &PilotConfig,
) -> (Vec<Event>, Vec<Value>, bool) {
    let mut events = Vec::new();
    let mut send = Vec::new();
    let mut ready = false;
    let v: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return (events, send, ready),
    };
    let kind = v.get("type").and_then(Value::as_str).unwrap_or_default();
    let text_of = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default();
    match kind {
        "session.created" => send.push(session_update(config)),
        "session.updated" => ready = true,
        "response.created" => {
            state.response_active = true;
            state.awaiting_created = false;
            state.calls_in_response = false;
            state.interrupted = false;
        }
        "response.output_audio.delta" => {
            if let Ok(bytes) = B64.decode(text_of("delta")) {
                if !bytes.is_empty() {
                    let item = text_of("item_id");
                    if !item.is_empty() {
                        let index = v.get("content_index").and_then(Value::as_u64).unwrap_or(0);
                        state.audio_item = Some((item.to_string(), index));
                    }
                    events.push(Event::AudioOut(bytes_to_pcm(&bytes)));
                }
            }
        }
        "response.output_audio_transcript.delta" | "response.output_text.delta" => {
            let delta = text_of("delta");
            if !delta.is_empty() {
                events.push(Event::TextOut(delta.to_string()));
            }
        }
        "response.function_call_arguments.done" => {
            state.tool_call(
                text_of("call_id"),
                text_of("name"),
                text_of("arguments"),
                &mut events,
            );
        }
        "response.output_item.done" => {
            if let Some(item) = v.get("item") {
                read_call_item(item, state, &mut events);
            }
        }
        "response.done" => {
            state.response_active = false;
            state.awaiting_created = false;
            let response = v.get("response").cloned().unwrap_or(Value::Null);
            if let Some(items) = response.get("output").and_then(Value::as_array) {
                for item in items {
                    read_call_item(item, state, &mut events);
                }
            }
            match response
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("completed")
            {
                "cancelled" => {
                    let reason = response
                        .pointer("/status_details/reason")
                        .and_then(Value::as_str);
                    if reason != Some("client_cancelled") && !state.interrupted {
                        state.interrupted = true;
                        events.push(Event::Interrupted);
                    }
                }
                "failed" => {
                    let message = response
                        .pointer("/status_details/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("the response failed");
                    events.push(Event::Error(format!("openai-realtime: {message}")));
                }
                _ => {
                    if !state.calls_in_response {
                        events.push(Event::TurnComplete);
                    }
                }
            }
            if state.need_response && state.pending_calls.is_empty() {
                state.request_response(&mut send);
            }
        }
        // Speech while nothing is being said or played is not an interruption.
        "input_audio_buffer.speech_started"
            if (state.response_active || state.audio_item.is_some()) && !state.interrupted =>
        {
            state.interrupted = true;
            events.push(Event::Interrupted);
        }
        "input_audio_buffer.speech_stopped" => events.push(Event::SpeechEnded),
        "conversation.item.input_audio_transcription.completed" => {
            let transcript = text_of("transcript");
            if !transcript.trim().is_empty() {
                events.push(Event::InputTranscript(transcript.to_string()));
            }
        }
        "error" => {
            let code = v
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("");
            let message = v
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            let text = if code.is_empty() {
                format!("openai-realtime: {message}")
            } else {
                format!("openai-realtime: {code}: {message}")
            };
            events.push(Event::Error(text));
            if state.awaiting_created {
                // The response we asked for was refused: nothing is in progress.
                state.awaiting_created = false;
                state.response_active = false;
            }
        }
        _ => {}
    }
    (events, send, ready)
}

fn read_call_item(item: &Value, state: &mut OpenAiState, events: &mut Vec<Event>) {
    if item.get("type").and_then(Value::as_str) != Some("function_call") {
        return;
    }
    let get = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default();
    state.tool_call(get("call_id"), get("name"), get("arguments"), events);
}

struct OpenAiWire {
    config: PilotConfig,
    key: Secret,
    endpoint: Option<String>,
    state: OpenAiState,
}

impl Wire for OpenAiWire {
    fn info(&self) -> BackendInfo {
        INFO
    }

    fn target(&self) -> WsTarget {
        WsTarget {
            url: url(self.endpoint.as_deref(), self.config.model_id()),
            headers: vec![("Authorization", authorization(&self.key))],
        }
    }

    fn secrets(&self) -> Vec<Secret> {
        vec![self.key.clone()]
    }

    fn on_open(&mut self, _reconnect: bool) -> Vec<String> {
        // A new connection is a new conversation: nothing is in progress.
        self.state = OpenAiState::new();
        Vec::new()
    }

    fn encode(&mut self, msg: &Outgoing) -> Vec<String> {
        encode_outgoing(msg, &mut self.state)
            .into_iter()
            .map(|v| v.to_string())
            .collect()
    }

    fn decode(&mut self, text: &str) -> Decoded {
        let (events, send, ready) = decode_server(text, &mut self.state, &self.config);
        Decoded {
            events,
            send: send.into_iter().map(|v| v.to_string()).collect(),
            ready,
        }
    }
}

/// Open a session. Must be called inside a tokio runtime. `endpoint`
/// replaces the host for tests (`ws://127.0.0.1:PORT`).
pub fn connect(config: &PilotConfig, key: Secret, endpoint: Option<String>) -> ChannelSession {
    ws::spawn(OpenAiWire {
        config: config.clone(),
        key,
        endpoint,
        state: OpenAiState::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendKind;

    fn config() -> PilotConfig {
        PilotConfig::for_backend(BackendKind::OpenAiRealtime)
    }

    fn feed(state: &mut OpenAiState, msg: Value) -> (Vec<Event>, Vec<Value>, bool) {
        decode_server(&msg.to_string(), state, &config())
    }

    #[test]
    fn url_and_header() {
        assert_eq!(
            url(None, DEFAULT_MODEL),
            "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1"
        );
        assert_eq!(
            url(Some("ws://127.0.0.1:7/"), "m x"),
            "ws://127.0.0.1:7/v1/realtime?model=m%20x"
        );
        assert_eq!(authorization(&Secret::new("sk-abc")), "Bearer sk-abc");
    }

    #[test]
    fn session_update_matches_the_documented_shape() {
        let v = session_update(&config());
        assert_eq!(v["type"], "session.update");
        let s = &v["session"];
        assert_eq!(s["type"], "realtime");
        assert_eq!(s["output_modalities"], json!(["audio"]));
        assert_eq!(
            s["audio"]["input"]["format"],
            json!({"type": "audio/pcm", "rate": 24000})
        );
        assert_eq!(
            s["audio"]["input"]["turn_detection"]["type"],
            "semantic_vad"
        );
        assert_eq!(s["audio"]["input"]["transcription"]["language"], "en");
        assert_eq!(
            s["audio"]["output"]["format"],
            json!({"type": "audio/pcm", "rate": 24000})
        );
        assert_eq!(s["audio"]["output"]["voice"], "marin");
        assert_eq!(s["tool_choice"], "auto");
        assert!(s["instructions"].as_str().unwrap().contains("data"));
        let tools = s["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["name"], "act");
        assert_eq!(tools[0]["parameters"]["type"], "object");
        // the model id travels in the address, not here
        assert!(s.get("model").is_none());
    }

    #[test]
    fn text_mode_asks_for_text_and_no_audio() {
        let mut c = config();
        c.text_only = true;
        let v = session_update(&c);
        assert_eq!(v["session"]["output_modalities"], json!(["text"]));
        assert!(v["session"].get("audio").is_none());
    }

    #[test]
    fn audio_text_and_image_shapes() {
        assert_eq!(
            encode_audio(&[1, -2]),
            json!({"type": "input_audio_buffer.append", "audio": "AQD+/w=="})
        );
        assert_eq!(
            encode_text("hello"),
            json!({"type": "conversation.item.create", "item": {
                "type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "hello"}]}})
        );
        assert_eq!(
            encode_image("image/jpeg", &[0xFF, 0xD8, 0xFF]),
            json!({"type": "conversation.item.create", "item": {
                "type": "message", "role": "user",
                "content": [{"type": "input_image", "image_url": "data:image/jpeg;base64,/9j/"}]}})
        );
    }

    #[test]
    fn the_persons_text_asks_for_a_response_and_context_does_not() {
        let mut s = OpenAiState::new();
        let out = encode_outgoing(
            &Outgoing::Text {
                text: "press Add".into(),
                respond: true,
            },
            &mut s,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[1], json!({"type": "response.create"}));

        let mut s = OpenAiState::new();
        let out = encode_outgoing(
            &Outgoing::Text {
                text: "#1 note".into(),
                respond: false,
            },
            &mut s,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["item"]["content"][0]["type"], "input_text");
    }

    #[test]
    fn session_created_is_answered_with_the_update() {
        let mut s = OpenAiState::new();
        let (events, send, ready) = feed(
            &mut s,
            json!({"type": "session.created", "session": {"id": "sess_1"}}),
        );
        assert!(events.is_empty());
        assert!(!ready);
        assert_eq!(send.len(), 1);
        assert_eq!(send[0]["type"], "session.update");
        let (_, send, ready) = feed(&mut s, json!({"type": "session.updated", "session": {}}));
        assert!(ready);
        assert!(send.is_empty());
    }

    #[test]
    fn output_deltas_decode() {
        let mut s = OpenAiState::new();
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "response.output_audio.delta", "delta": "AQD+/w==",
                   "item_id": "item_1", "content_index": 0, "output_index": 0, "response_id": "resp_1"}),
        );
        assert_eq!(events, vec![Event::AudioOut(vec![1, -2])]);
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "response.output_audio_transcript.delta", "delta": "Pressing"}),
        );
        assert_eq!(events, vec![Event::TextOut("Pressing".into())]);
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "response.output_text.delta", "delta": " Add"}),
        );
        assert_eq!(events, vec![Event::TextOut(" Add".into())]);
    }

    #[test]
    fn a_tool_call_is_passed_on_once_and_answered_after_the_response() {
        let mut s = OpenAiState::new();
        feed(
            &mut s,
            json!({"type": "response.created", "response": {"id": "resp_1"}}),
        );
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "response.function_call_arguments.done", "call_id": "call_1",
                   "name": "act", "arguments": "{\"steps\":[{\"op\":\"invoke\",\"target\":\"e2\"}]}",
                   "item_id": "item_9", "output_index": 0, "response_id": "resp_1"}),
        );
        assert_eq!(
            events,
            vec![Event::ToolCall {
                id: "call_1".into(),
                name: "act".into(),
                args: json!({"steps": [{"op": "invoke", "target": "e2"}]})
            }]
        );
        // the same call again, as an output item: not passed on twice
        let item = json!({"type": "function_call", "call_id": "call_1", "name": "act",
                          "arguments": "{}", "status": "completed"});
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "response.output_item.done", "item": item}),
        );
        assert!(events.is_empty());

        // the result arrives while the response is still in progress: no response.create yet
        let out = encode_outgoing(
            &Outgoing::ToolResult {
                id: "call_1".into(),
                name: "act".into(),
                output: "1 invoke e2 confirmed".into(),
                ok: true,
            },
            &mut s,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0],
            json!({"type": "conversation.item.create", "item": {
                "type": "function_call_output", "call_id": "call_1", "output": "1 invoke e2 confirmed"}})
        );

        // response.done releases the owed response.create, and is not a finished turn
        let (events, send, _) = feed(
            &mut s,
            json!({"type": "response.done", "response": {"status": "completed", "output": [item]}}),
        );
        assert!(events.is_empty(), "{events:?}");
        assert_eq!(send, vec![json!({"type": "response.create"})]);
    }

    #[test]
    fn a_result_after_the_response_ended_asks_at_once() {
        let mut s = OpenAiState::new();
        feed(&mut s, json!({"type": "response.created"}));
        feed(
            &mut s,
            json!({"type": "response.function_call_arguments.done", "call_id": "c1", "name": "see", "arguments": ""}),
        );
        feed(
            &mut s,
            json!({"type": "response.done", "response": {"status": "completed"}}),
        );
        let out = encode_outgoing(
            &Outgoing::ToolResult {
                id: "c1".into(),
                name: "see".into(),
                output: "window".into(),
                ok: true,
            },
            &mut s,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[1], json!({"type": "response.create"}));
    }

    #[test]
    fn two_calls_get_one_response_after_both_answers() {
        let mut s = OpenAiState::new();
        feed(&mut s, json!({"type": "response.created"}));
        for id in ["c1", "c2"] {
            feed(
                &mut s,
                json!({"type": "response.function_call_arguments.done", "call_id": id, "name": "find", "arguments": "{\"query\":\"x\"}"}),
            );
        }
        feed(
            &mut s,
            json!({"type": "response.done", "response": {"status": "completed"}}),
        );
        let first = encode_outgoing(
            &Outgoing::ToolResult {
                id: "c1".into(),
                name: "find".into(),
                output: "a".into(),
                ok: true,
            },
            &mut s,
        );
        assert_eq!(first.len(), 1, "one call is still unanswered");
        let second = encode_outgoing(
            &Outgoing::ToolResult {
                id: "c2".into(),
                name: "find".into(),
                output: "b".into(),
                ok: true,
            },
            &mut s,
        );
        assert_eq!(second.len(), 2);
        assert_eq!(second[1]["type"], "response.create");
    }

    #[test]
    fn turn_complete_only_without_calls() {
        let mut s = OpenAiState::new();
        feed(&mut s, json!({"type": "response.created"}));
        let (events, send, _) = feed(
            &mut s,
            json!({"type": "response.done", "response": {"status": "completed"}}),
        );
        assert_eq!(events, vec![Event::TurnComplete]);
        assert!(send.is_empty());
    }

    #[test]
    fn interruption_is_reported_once_and_truncates() {
        let mut s = OpenAiState::new();
        feed(&mut s, json!({"type": "response.created"}));
        feed(
            &mut s,
            json!({"type": "response.output_audio.delta", "delta": "AQD+/w==", "item_id": "item_7", "content_index": 0}),
        );
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "input_audio_buffer.speech_started", "audio_start_ms": 900}),
        );
        assert_eq!(events, vec![Event::Interrupted]);
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "response.done", "response": {"status": "cancelled",
                   "status_details": {"type": "cancelled", "reason": "turn_detected"}}}),
        );
        assert!(events.is_empty(), "already reported: {events:?}");
        let out = encode_outgoing(&Outgoing::PlaybackStopped { played_ms: 420 }, &mut s);
        assert_eq!(
            out,
            vec![
                json!({"type": "conversation.item.truncate", "item_id": "item_7",
                        "content_index": 0, "audio_end_ms": 420})
            ]
        );
        // nothing left to truncate
        assert!(encode_outgoing(&Outgoing::PlaybackStopped { played_ms: 1 }, &mut s).is_empty());
    }

    #[test]
    fn speech_while_idle_is_not_an_interruption() {
        let mut s = OpenAiState::new();
        let (events, _, _) = feed(&mut s, json!({"type": "input_audio_buffer.speech_started"}));
        assert!(events.is_empty());
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "input_audio_buffer.speech_stopped", "audio_end_ms": 1500}),
        );
        assert_eq!(events, vec![Event::SpeechEnded]);
    }

    #[test]
    fn transcript_error_and_failure_decode() {
        let mut s = OpenAiState::new();
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "conversation.item.input_audio_transcription.completed",
                   "item_id": "item_2", "content_index": 0, "transcript": "press add"}),
        );
        assert_eq!(events, vec![Event::InputTranscript("press add".into())]);
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "error", "error": {"type": "invalid_request_error", "code": "invalid_value",
                   "message": "bad field", "param": "session.x", "event_id": "ev_1"}}),
        );
        assert_eq!(
            events,
            vec![Event::Error(
                "openai-realtime: invalid_value: bad field".into()
            )]
        );
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "response.done", "response": {"status": "failed",
                   "status_details": {"type": "failed", "error": {"code": "x", "message": "server trouble", "type": "server_error"}}}}),
        );
        assert_eq!(
            events,
            vec![Event::Error("openai-realtime: server trouble".into())]
        );
    }

    #[test]
    fn a_refused_response_create_does_not_block_the_next_one() {
        let mut s = OpenAiState::new();
        let out = encode_outgoing(
            &Outgoing::Text {
                text: "a".into(),
                respond: true,
            },
            &mut s,
        );
        assert_eq!(out.len(), 2);
        feed(
            &mut s,
            json!({"type": "error", "error": {"code": "rate_limit", "message": "slow down"}}),
        );
        let out = encode_outgoing(
            &Outgoing::Text {
                text: "b".into(),
                respond: true,
            },
            &mut s,
        );
        assert_eq!(out.len(), 2, "the next request must go out");
    }

    #[test]
    fn arguments_that_are_not_json_go_on_as_text() {
        let mut s = OpenAiState::new();
        let (events, _, _) = feed(
            &mut s,
            json!({"type": "response.function_call_arguments.done", "call_id": "c9", "name": "act", "arguments": "{not json"}),
        );
        assert_eq!(
            events,
            vec![Event::ToolCall {
                id: "c9".into(),
                name: "act".into(),
                args: Value::String("{not json".into())
            }]
        );
    }

    #[test]
    fn unknown_and_broken_messages_are_ignored() {
        let mut s = OpenAiState::new();
        assert_eq!(
            decode_server("nope", &mut s, &config()),
            (vec![], vec![], false)
        );
        let (events, send, ready) = feed(
            &mut s,
            json!({"type": "rate_limits.updated", "rate_limits": []}),
        );
        assert!(events.is_empty() && send.is_empty() && !ready);
    }
}
