//! Google Live API backend (Gemini Live over WebSocket).
//!
//! # What the documentation said, read on 2026-12-18
//!
//! Nothing here has been run against the live service: there is no key on
//! the build machine. Every fact below comes from the pages named, and every
//! "not confirmed" item sits behind one constant or one function in this
//! file so it is easy to correct.
//!
//! Pages (the `ai.google.dev` addresses redirect to these):
//! - (G1) <https://aistudio.google.com/docs/live-api/get-started-websocket>
//! - (G2) <https://aistudio.google.com/docs/live-api/capabilities>
//! - (G3) <https://aistudio.google.com/docs/live-api/tools>
//! - (G4) <https://aistudio.google.com/docs/live-api/session-management>
//! - (G5) <https://aistudio.google.com/api-reference/live>
//! - (G6) <https://aistudio.google.com/api-reference/caching> (the shared types)
//!
//! Endpoint and key
//! - `wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key=KEY` (G1).
//!   The key travels in the address, so the address is never logged and
//!   every error passes through `redact`.
//! - Not confirmed: whether an `x-goog-api-key` header is accepted on this
//!   socket. (G1) and (G5) show only the `key` query parameter (and
//!   `access_token` for short-lived tokens). The header is not used.
//!
//! Setup
//! - First message `{"setup": {"model": "models/<id>", "generationConfig":
//!   {"responseModalities": ["AUDIO"]}, "systemInstruction": {"parts":
//!   [{"text": ...}]}, "outputAudioTranscription": {}}}` (G1). Wait for
//!   `setupComplete` before sending anything else (G5).
//! - Voice and language: `generationConfig.speechConfig.voiceConfig
//!   .prebuiltVoiceConfig.voiceName` and `speechConfig.languageCode` (G2).
//! - Native-audio models answer in `AUDIO` only; their words come from
//!   `outputAudioTranscription` (G2). Text mode therefore still asks for
//!   audio and shows the transcript.
//! - `inputAudioTranscription: {}` turns on the transcript of the person (G2).
//!
//! Audio
//! - In: 16-bit little-endian PCM, 16 kHz, `{"realtimeInput": {"audio":
//!   {"data": BASE64, "mimeType": "audio/pcm;rate=16000"}}}` (G1, G2).
//! - Out: 16-bit little-endian PCM at 24 kHz, base64 in
//!   `serverContent.modelTurn.parts[].inlineData.data` (G1, G2).
//!
//! Images
//! - `{"realtimeInput": {"video": {"data": BASE64, "mimeType": "image/jpeg"}}}`,
//!   JPEG or PNG, at most one frame per second (G1, G2).
//! - Not confirmed: a pixel or byte limit per frame. No page states one.
//!
//! Text
//! - `{"realtimeInput": {"text": "..."}}` (G1). This asks the model to answer.
//! - Context that should not start an answer goes as client content with
//!   `turnComplete: false`. The reference names the fields (`turns`,
//!   `turnComplete`) (G5) and says that on `gemini-live-1` only `user` turns
//!   are accepted (G2). Not confirmed: the outer key `clientContent`; no page
//!   read today shows the raw JSON, only SDK calls. See
//!   [`CONTEXT_TEXT_VIA_CLIENT_CONTENT`].
//!
//! Tools
//! - Declared in setup as `tools: [{"functionDeclarations": [{"name",
//!   "description", "parameters" | "parametersJsonSchema", "behavior"}]}]`
//!   (G3, G6). `behavior` is `BLOCKING` or `NON_BLOCKING` (G6).
//! - Call: `{"toolCall": {"functionCalls": [{"id", "name", "args"}]}}` (G1).
//! - Result: `{"toolResponse": {"functionResponses": [{"id", "name",
//!   "response": {...}}]}}` (G1); failures use an `"error"` key in `response`
//!   (G6). For non-blocking calls a `scheduling` of `INTERRUPT`, `WHEN_IDLE`
//!   (the default) or `SILENT` goes on the function response (G3, G6).
//! - Cancelled calls: `{"toolCallCancellation": {"ids": [...]}}` (G5).
//! - On `gemini-live-1`, calls are non-blocking unless declared `BLOCKING`,
//!   and blocking calls need the default or minimal thinking level (G3).
//!   This backend declares each tool's behaviour explicitly and sets no
//!   thinking level.
//! - Not confirmed: that `parametersJsonSchema` is accepted on this socket
//!   ((G6) documents it on the shared type). See [`PARAMETERS_FIELD`].
//!
//! Turn events
//! - `serverContent.interrupted` (the person spoke over the model),
//!   `serverContent.turnComplete`, `serverContent.generationComplete`,
//!   `serverContent.inputTranscription.text`,
//!   `serverContent.outputTranscription.text` (G2, G4, G5).
//! - End of the person's speech: the server message union lists
//!   `voiceActivity` with `type` `ACTIVITY_START` / `ACTIVITY_END` (G5).
//!   Not confirmed: that it is sent without being asked for.
//!
//! Session length
//! - Without compression: 15 minutes audio-only, 2 minutes with video.
//!   `contextWindowCompression: {"slidingWindow": {}}` lifts the limit (G4).
//!   The pilot sends frames, so this backend always turns it on.
//! - One connection lasts about 60 minutes on `gemini-live-1`; a `goAway`
//!   message with `timeLeft` (a duration string) comes first (G4, G5).
//! - Resumption: `sessionResumption` in setup; the server sends
//!   `sessionResumptionUpdate {newHandle, resumable}`; passing the handle in
//!   the next setup resumes the session (G4, G5). Not confirmed: that an
//!   empty `sessionResumption: {}` is the raw form that asks for updates (the
//!   SDK example passes a handle of `None`).
//!
//! Model ids on (G1)-(G4): `gemini-live-1` (used in every example),
//! `gemini-4-live`, `gemini-3.8-live`, `gemini-live-duplex-1` (a different
//! endpoint, not used here).

use std::collections::HashSet;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::backend::{BackendInfo, ChannelSession, Event, Outgoing, PilotConfig};
use crate::redact::{percent_encode, Secret};
use crate::ws::{self, bytes_to_pcm, pcm_to_bytes, Decoded, Wire, WsTarget};

/// The date the pages above were read.
pub const DOCS_READ_ON: &str = "2026-12-18";

pub const HOST: &str = "wss://generativelanguage.googleapis.com";
pub const PATH: &str =
    "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
/// The query parameter that carries the key.
pub const KEY_PARAM: &str = "key";
/// Environment variables read for the key, in order. A choice made here, not
/// a wire fact.
pub const KEY_VARS: &[&str] = &["GEMINI_API_KEY", "GOOGLE_API_KEY"];

pub const DEFAULT_MODEL: &str = "gemini-live-1";
pub const DEFAULT_VOICE: &str = "Kore";

pub const AUDIO_IN_HZ: u32 = 16_000;
pub const AUDIO_OUT_HZ: u32 = 24_000;
pub const AUDIO_IN_MIME: &str = "audio/pcm;rate=16000";

/// Not confirmed for this socket: the field that carries a JSON Schema.
/// The other documented field is `parameters` (an OpenAPI-style schema).
pub const PARAMETERS_FIELD: &str = "parametersJsonSchema";

/// Not confirmed: the outer key of a client-content message. When this is
/// false, context text goes as `realtimeInput.text` like the person's words,
/// which is confirmed but may start an answer.
pub const CONTEXT_TEXT_VIA_CLIENT_CONTENT: bool = true;
const CLIENT_CONTENT_KEY: &str = "clientContent";

/// The scheduling sent with the result of a non-blocking call.
pub const NON_BLOCKING_SCHEDULING: &str = "WHEN_IDLE";

pub const INFO: BackendInfo = BackendInfo {
    provider: "google-live",
    audio_in_hz: AUDIO_IN_HZ,
    audio_out_hz: AUDIO_OUT_HZ,
};

/// The address to connect to. It holds the key: never log it.
pub fn url(endpoint: Option<&str>, key: &Secret) -> String {
    let base = endpoint.unwrap_or(HOST).trim_end_matches('/');
    format!("{base}{PATH}?{KEY_PARAM}={}", percent_encode(key.expose()))
}

/// The setup message. `resume_handle` resumes an earlier session.
pub fn setup_message(config: &PilotConfig, resume_handle: Option<&str>) -> Value {
    let mut speech = json!({
        "voiceConfig": {"prebuiltVoiceConfig": {"voiceName": config.voice_name()}}
    });
    if !config.language.trim().is_empty() {
        speech["languageCode"] = json!(config.language.trim());
    }
    let mut setup = json!({
        "model": format!("models/{}", config.model_id()),
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": speech
        },
        "systemInstruction": {"parts": [{"text": config.system_prompt}]},
        "inputAudioTranscription": {},
        "outputAudioTranscription": {},
        "contextWindowCompression": {"slidingWindow": {}},
    });
    setup["sessionResumption"] = match resume_handle {
        Some(h) => json!({"handle": h}),
        None => json!({}),
    };
    if !config.tools.is_empty() {
        let declarations: Vec<Value> = config
            .tools
            .iter()
            .map(|t| {
                let mut d = Map::new();
                d.insert("name".into(), json!(t.name));
                d.insert("description".into(), json!(t.description));
                d.insert(PARAMETERS_FIELD.into(), t.parameters.clone());
                d.insert(
                    "behavior".into(),
                    json!(if t.non_blocking {
                        "NON_BLOCKING"
                    } else {
                        "BLOCKING"
                    }),
                );
                Value::Object(d)
            })
            .collect();
        setup["tools"] = json!([{"functionDeclarations": declarations}]);
    }
    json!({"setup": setup})
}

/// Text that asks for an answer.
pub fn encode_text(text: &str) -> Value {
    json!({"realtimeInput": {"text": text}})
}

/// Text that is context only.
pub fn encode_context_text(text: &str) -> Value {
    if CONTEXT_TEXT_VIA_CLIENT_CONTENT {
        json!({CLIENT_CONTENT_KEY: {
            "turns": [{"role": "user", "parts": [{"text": text}]}],
            "turnComplete": false
        }})
    } else {
        encode_text(text)
    }
}

pub fn encode_audio(samples: &[i16]) -> Value {
    json!({"realtimeInput": {"audio": {
        "data": B64.encode(pcm_to_bytes(samples)),
        "mimeType": AUDIO_IN_MIME
    }}})
}

pub fn encode_image(mime: &str, data: &[u8]) -> Value {
    json!({"realtimeInput": {"video": {"data": B64.encode(data), "mimeType": mime}}})
}

pub fn encode_tool_result(
    id: &str,
    name: &str,
    output: &str,
    ok: bool,
    non_blocking: bool,
) -> Value {
    let mut response = Map::new();
    response.insert(
        if ok { "result" } else { "error" }.to_string(),
        json!(output),
    );
    let mut fr = Map::new();
    fr.insert("id".into(), json!(id));
    fr.insert("name".into(), json!(name));
    fr.insert("response".into(), Value::Object(response));
    if non_blocking {
        fr.insert("scheduling".into(), json!(NON_BLOCKING_SCHEDULING));
    }
    json!({"toolResponse": {"functionResponses": [Value::Object(fr)]}})
}

/// Everything one [`Outgoing`] becomes on this wire.
pub fn encode_outgoing(msg: &Outgoing, non_blocking: &HashSet<String>) -> Vec<Value> {
    match msg {
        Outgoing::Audio(samples) => vec![encode_audio(samples)],
        Outgoing::Image { mime, data } => vec![encode_image(mime, data)],
        Outgoing::Text {
            text,
            respond: true,
        } => vec![encode_text(text)],
        Outgoing::Text {
            text,
            respond: false,
        } => vec![encode_context_text(text)],
        Outgoing::ToolResult {
            id,
            name,
            output,
            ok,
        } => {
            vec![encode_tool_result(
                id,
                name,
                output,
                *ok,
                non_blocking.contains(name),
            )]
        }
        // The server tracks what was played on its own; nothing to send.
        Outgoing::PlaybackStopped { .. } => Vec::new(),
        Outgoing::Close => Vec::new(),
    }
}

/// A protobuf duration as JSON (`"50s"`, `"49.5s"`) in milliseconds.
pub fn parse_duration_ms(text: &str) -> Option<u64> {
    let t = text.trim();
    let number = t.strip_suffix('s').unwrap_or(t);
    let secs: f64 = number.parse().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    Some((secs * 1000.0).round() as u64)
}

/// What one server message means. `resume_handle` is updated when the server
/// hands out a new one. Returns the events and whether setup just completed.
pub fn decode_server(text: &str, resume_handle: &mut Option<String>) -> (Vec<Event>, bool) {
    let mut events = Vec::new();
    let v: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return (events, false),
    };
    let ready = v.get("setupComplete").is_some();

    if let Some(sc) = v.get("serverContent") {
        if let Some(parts) = sc.pointer("/modelTurn/parts").and_then(Value::as_array) {
            for part in parts {
                if let Some(inline) = part.get("inlineData") {
                    let is_audio = inline
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .map(|m| m.starts_with("audio/pcm"))
                        .unwrap_or(true);
                    if let (true, Some(data)) =
                        (is_audio, inline.get("data").and_then(Value::as_str))
                    {
                        if let Ok(bytes) = B64.decode(data) {
                            if !bytes.is_empty() {
                                events.push(Event::AudioOut(bytes_to_pcm(&bytes)));
                            }
                        }
                    }
                }
                if let Some(t) = part.get("text").and_then(Value::as_str) {
                    if !t.is_empty() {
                        events.push(Event::TextOut(t.to_string()));
                    }
                }
            }
        }
        if let Some(t) = sc
            .pointer("/outputTranscription/text")
            .and_then(Value::as_str)
        {
            if !t.is_empty() {
                events.push(Event::TextOut(t.to_string()));
            }
        }
        if let Some(t) = sc
            .pointer("/inputTranscription/text")
            .and_then(Value::as_str)
        {
            if !t.is_empty() {
                events.push(Event::InputTranscript(t.to_string()));
            }
        }
        if sc.get("interrupted").and_then(Value::as_bool) == Some(true) {
            events.push(Event::Interrupted);
        }
        if sc.get("turnComplete").and_then(Value::as_bool) == Some(true) {
            events.push(Event::TurnComplete);
        }
    }

    if let Some(calls) = v
        .pointer("/toolCall/functionCalls")
        .and_then(Value::as_array)
    {
        for call in calls {
            let name = call
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            // The id is optional in the shared type; without one the name stands in.
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(name.as_str())
                .to_string();
            let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
            events.push(Event::ToolCall { id, name, args });
        }
    }

    if let Some(ids) = v
        .pointer("/toolCallCancellation/ids")
        .and_then(Value::as_array)
    {
        let ids: Vec<String> = ids
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if !ids.is_empty() {
            events.push(Event::ToolCallCancelled { ids });
        }
    }

    if let Some(go) = v.get("goAway") {
        let time_left_ms = go
            .get("timeLeft")
            .and_then(Value::as_str)
            .and_then(parse_duration_ms);
        events.push(Event::SessionEndingSoon { time_left_ms });
    }

    if let Some(update) = v.get("sessionResumptionUpdate") {
        // Store a handle only when the server says the session can be resumed
        // from it (G4); the last good handle is kept otherwise.
        let resumable = update
            .get("resumable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(h) = update.get("newHandle").and_then(Value::as_str) {
            if resumable && !h.is_empty() {
                *resume_handle = Some(h.to_string());
            }
        }
    }

    if v.pointer("/voiceActivity/type").and_then(Value::as_str) == Some("ACTIVITY_END") {
        events.push(Event::SpeechEnded);
    }

    (events, ready)
}

struct GeminiWire {
    config: PilotConfig,
    key: Secret,
    endpoint: Option<String>,
    resume_handle: Option<String>,
    non_blocking: HashSet<String>,
}

impl Wire for GeminiWire {
    fn info(&self) -> BackendInfo {
        INFO
    }

    fn target(&self) -> WsTarget {
        WsTarget {
            url: url(self.endpoint.as_deref(), &self.key),
            headers: Vec::new(),
        }
    }

    fn secrets(&self) -> Vec<Secret> {
        vec![self.key.clone()]
    }

    fn on_open(&mut self, _reconnect: bool) -> Vec<String> {
        vec![setup_message(&self.config, self.resume_handle.as_deref()).to_string()]
    }

    fn encode(&mut self, msg: &Outgoing) -> Vec<String> {
        encode_outgoing(msg, &self.non_blocking)
            .into_iter()
            .map(|v| v.to_string())
            .collect()
    }

    fn decode(&mut self, text: &str) -> Decoded {
        let (events, ready) = decode_server(text, &mut self.resume_handle);
        Decoded {
            events,
            send: Vec::new(),
            ready,
        }
    }
}

/// Open a session. Must be called inside a tokio runtime. `endpoint`
/// replaces the host for tests (`ws://127.0.0.1:PORT`).
pub fn connect(config: &PilotConfig, key: Secret, endpoint: Option<String>) -> ChannelSession {
    let non_blocking = config
        .tools
        .iter()
        .filter(|t| t.non_blocking)
        .map(|t| t.name.clone())
        .collect();
    ws::spawn(GeminiWire {
        config: config.clone(),
        key,
        endpoint,
        resume_handle: None,
        non_blocking,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendKind;

    fn config() -> PilotConfig {
        PilotConfig::for_backend(BackendKind::GeminiLive)
    }

    #[test]
    fn url_carries_the_key_as_a_query_parameter() {
        let u = url(None, &Secret::new("AIza-test_KEY"));
        assert_eq!(
            u,
            "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key=AIza-test_KEY"
        );
        let u = url(Some("ws://127.0.0.1:9000/"), &Secret::new("a b"));
        assert!(u.starts_with("ws://127.0.0.1:9000/ws/google.ai."));
        assert!(u.ends_with("?key=a%20b"));
    }

    #[test]
    fn setup_matches_the_documented_shape() {
        let v = setup_message(&config(), None);
        let s = &v["setup"];
        assert_eq!(s["model"], "models/gemini-live-1");
        assert_eq!(
            s["generationConfig"]["responseModalities"],
            json!(["AUDIO"])
        );
        assert_eq!(
            s["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]
                ["voiceName"],
            "Kore"
        );
        assert_eq!(
            s["generationConfig"]["speechConfig"]["languageCode"],
            "en-US"
        );
        assert!(s["systemInstruction"]["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("data"));
        assert_eq!(s["outputAudioTranscription"], json!({}));
        assert_eq!(s["inputAudioTranscription"], json!({}));
        assert_eq!(s["contextWindowCompression"], json!({"slidingWindow": {}}));
        assert_eq!(s["sessionResumption"], json!({}));
        let decls = s["tools"][0]["functionDeclarations"].as_array().unwrap();
        assert_eq!(decls.len(), 5);
        assert_eq!(decls[0]["name"], "act");
        assert_eq!(decls[0]["behavior"], "BLOCKING");
        assert_eq!(decls[0][PARAMETERS_FIELD]["type"], "object");
        assert_eq!(decls[4]["name"], "ask_planner");
        assert_eq!(decls[4]["behavior"], "NON_BLOCKING");
        // exactly one top-level key
        assert_eq!(v.as_object().unwrap().len(), 1);
    }

    #[test]
    fn setup_resumes_with_a_handle() {
        let v = setup_message(&config(), Some("handle-123"));
        assert_eq!(
            v["setup"]["sessionResumption"],
            json!({"handle": "handle-123"})
        );
    }

    #[test]
    fn audio_goes_as_base64_pcm_at_16k() {
        let v = encode_audio(&[1, -2]);
        assert_eq!(
            v["realtimeInput"]["audio"]["mimeType"],
            "audio/pcm;rate=16000"
        );
        // 01 00 FE FF
        assert_eq!(v["realtimeInput"]["audio"]["data"], "AQD+/w==");
    }

    #[test]
    fn image_goes_as_a_video_blob() {
        let v = encode_image("image/jpeg", &[0xFF, 0xD8, 0xFF]);
        assert_eq!(
            v,
            json!({"realtimeInput": {"video": {"data": "/9j/", "mimeType": "image/jpeg"}}})
        );
    }

    #[test]
    fn text_shapes() {
        assert_eq!(
            encode_text("Hello, how are you?"),
            json!({"realtimeInput": {"text": "Hello, how are you?"}})
        );
        let ctx = encode_context_text("#1 note");
        assert_eq!(
            ctx,
            json!({"clientContent": {
                "turns": [{"role": "user", "parts": [{"text": "#1 note"}]}],
                "turnComplete": false
            }})
        );
    }

    #[test]
    fn tool_results_match_the_documented_shape() {
        let v = encode_tool_result(
            "call-1",
            "act",
            "1 invoke e2 confirmed pattern",
            true,
            false,
        );
        assert_eq!(
            v,
            json!({"toolResponse": {"functionResponses": [
                {"id": "call-1", "name": "act", "response": {"result": "1 invoke e2 confirmed pattern"}}
            ]}})
        );
        let v = encode_tool_result("call-2", "ask_planner", "no planner", false, true);
        let fr = &v["toolResponse"]["functionResponses"][0];
        assert_eq!(fr["response"], json!({"error": "no planner"}));
        assert_eq!(fr["scheduling"], "WHEN_IDLE");
    }

    #[test]
    fn outgoing_maps_to_wire_messages() {
        let nb: HashSet<String> = ["ask_planner".to_string()].into_iter().collect();
        assert_eq!(encode_outgoing(&Outgoing::Close, &nb).len(), 0);
        assert_eq!(
            encode_outgoing(&Outgoing::PlaybackStopped { played_ms: 5 }, &nb).len(),
            0
        );
        let v = encode_outgoing(
            &Outgoing::ToolResult {
                id: "x".into(),
                name: "ask_planner".into(),
                output: "ok".into(),
                ok: true,
            },
            &nb,
        );
        assert_eq!(
            v[0]["toolResponse"]["functionResponses"][0]["scheduling"],
            "WHEN_IDLE"
        );
        let v = encode_outgoing(
            &Outgoing::Text {
                text: "hi".into(),
                respond: true,
            },
            &nb,
        );
        assert_eq!(v[0], json!({"realtimeInput": {"text": "hi"}}));
    }

    #[test]
    fn decodes_setup_complete() {
        let mut h = None;
        let (events, ready) = decode_server(r#"{"setupComplete": {}}"#, &mut h);
        assert!(ready);
        assert!(events.is_empty());
    }

    #[test]
    fn decodes_audio_text_and_turn_events() {
        let mut h = None;
        let msg = json!({"serverContent": {
            "modelTurn": {"parts": [{"inlineData": {"data": "AQD+/w=="}}]},
            "outputTranscription": {"text": "Pressing Add."}
        }});
        let (events, ready) = decode_server(&msg.to_string(), &mut h);
        assert!(!ready);
        assert_eq!(
            events,
            vec![
                Event::AudioOut(vec![1, -2]),
                Event::TextOut("Pressing Add.".into())
            ]
        );

        let msg = json!({"serverContent": {"inputTranscription": {"text": "press add"}}});
        assert_eq!(
            decode_server(&msg.to_string(), &mut h).0,
            vec![Event::InputTranscript("press add".into())]
        );
        let msg = json!({"serverContent": {"interrupted": true}});
        assert_eq!(
            decode_server(&msg.to_string(), &mut h).0,
            vec![Event::Interrupted]
        );
        let msg = json!({"serverContent": {"turnComplete": true, "generationComplete": true}});
        assert_eq!(
            decode_server(&msg.to_string(), &mut h).0,
            vec![Event::TurnComplete]
        );
    }

    #[test]
    fn decodes_tool_calls_and_cancellations() {
        let mut h = None;
        let msg = json!({"toolCall": {"functionCalls": [
            {"name": "act", "id": "fc-1", "args": {"steps": [{"op": "invoke", "target": "e2"}]}},
            {"name": "see", "id": "fc-2"}
        ]}});
        let (events, _) = decode_server(&msg.to_string(), &mut h);
        assert_eq!(
            events,
            vec![
                Event::ToolCall {
                    id: "fc-1".into(),
                    name: "act".into(),
                    args: json!({"steps": [{"op": "invoke", "target": "e2"}]})
                },
                Event::ToolCall {
                    id: "fc-2".into(),
                    name: "see".into(),
                    args: json!({})
                },
            ]
        );
        let msg = json!({"toolCallCancellation": {"ids": ["fc-1"]}});
        assert_eq!(
            decode_server(&msg.to_string(), &mut h).0,
            vec![Event::ToolCallCancelled {
                ids: vec!["fc-1".into()]
            }]
        );
    }

    #[test]
    fn decodes_go_away_resumption_and_voice_activity() {
        let mut h = None;
        let (events, _) = decode_server(r#"{"goAway": {"timeLeft": "49.5s"}}"#, &mut h);
        assert_eq!(
            events,
            vec![Event::SessionEndingSoon {
                time_left_ms: Some(49_500)
            }]
        );
        let (events, _) = decode_server(r#"{"goAway": {}}"#, &mut h);
        assert_eq!(
            events,
            vec![Event::SessionEndingSoon { time_left_ms: None }]
        );

        let (events, _) = decode_server(
            r#"{"sessionResumptionUpdate": {"newHandle": "abc", "resumable": true}}"#,
            &mut h,
        );
        assert!(events.is_empty());
        assert_eq!(h.as_deref(), Some("abc"));
        decode_server(
            r#"{"sessionResumptionUpdate": {"newHandle": "", "resumable": false}}"#,
            &mut h,
        );
        assert_eq!(h.as_deref(), Some("abc"), "the last good handle is kept");

        let (events, _) = decode_server(r#"{"voiceActivity": {"type": "ACTIVITY_END"}}"#, &mut h);
        assert_eq!(events, vec![Event::SpeechEnded]);
        let (events, _) = decode_server(r#"{"voiceActivity": {"type": "ACTIVITY_START"}}"#, &mut h);
        assert!(events.is_empty());
    }

    #[test]
    fn unknown_and_broken_messages_are_ignored() {
        let mut h = None;
        assert_eq!(decode_server("not json", &mut h), (vec![], false));
        assert_eq!(
            decode_server(r#"{"usageMetadata": {"totalTokenCount": 9}}"#, &mut h),
            (vec![], false)
        );
        assert_eq!(
            decode_server(r#"{"somethingNew": true}"#, &mut h),
            (vec![], false)
        );
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration_ms("50s"), Some(50_000));
        assert_eq!(parse_duration_ms("0.25s"), Some(250));
        assert_eq!(parse_duration_ms("12"), Some(12_000));
        assert_eq!(parse_duration_ms("soon"), None);
        assert_eq!(parse_duration_ms("-1s"), None);
    }
}
