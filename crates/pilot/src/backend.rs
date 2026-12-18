//! The one interface every realtime backend sits behind.
//!
//! A backend is a live connection to a voice model. The session loop sends it
//! [`Outgoing`] messages and reads [`Event`]s back; it never sees a provider's
//! wire format. Three implementations exist: Google Live
//! (`gemini_live.rs`), OpenAI Realtime (`openai_realtime.rs`) and the
//! scripted one for tests and `deskhawk-pilot --backend mock` (`mock.rs`).

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;
use tokio::sync::mpsc;

use crate::consent::{Consent, Input};
use crate::redact::Secret;
use crate::{gemini_live, openai_realtime, tools};

/// Which realtime backend a session talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    /// The scripted backend. No network.
    Mock,
    /// Google Live API over WebSocket.
    GeminiLive,
    /// OpenAI Realtime API over WebSocket.
    OpenAiRealtime,
}

impl BackendKind {
    /// The name used on the command line and in the consent record.
    pub fn name(self) -> &'static str {
        match self {
            BackendKind::Mock => "mock",
            BackendKind::GeminiLive => "gemini",
            BackendKind::OpenAiRealtime => "openai",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "mock" => Some(BackendKind::Mock),
            "gemini" | "google" | "gemini-live" => Some(BackendKind::GeminiLive),
            "openai" | "openai-realtime" => Some(BackendKind::OpenAiRealtime),
            _ => None,
        }
    }

    /// The environment variables that may hold this provider's key, in order.
    pub fn key_vars(self) -> &'static [&'static str] {
        match self {
            BackendKind::Mock => &[],
            BackendKind::GeminiLive => gemini_live::KEY_VARS,
            BackendKind::OpenAiRealtime => openai_realtime::KEY_VARS,
        }
    }

    /// Who receives the audio and the frames.
    pub fn provider(self) -> &'static str {
        match self {
            BackendKind::Mock => "nobody (scripted backend, no network)",
            BackendKind::GeminiLive => "Google (Gemini Live API)",
            BackendKind::OpenAiRealtime => "OpenAI (Realtime API)",
        }
    }
}

/// One tool the model may call.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolDecl {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments (an object schema).
    pub parameters: Value,
    /// The model may keep talking while this tool runs. Used where a provider
    /// offers non-blocking calls (Google Live).
    pub non_blocking: bool,
}

/// How a frame is encoded before it is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFormat {
    Jpeg,
    Png,
}

impl FrameFormat {
    pub fn mime(self) -> &'static str {
        match self {
            FrameFormat::Jpeg => "image/jpeg",
            FrameFormat::Png => "image/png",
        }
    }
}

/// Everything a session can be told. Every value has a default.
#[derive(Clone, Debug, PartialEq)]
pub struct PilotConfig {
    pub backend: BackendKind,
    /// Model id. Empty means the backend's current default.
    pub model: String,
    /// Voice name. Empty means the backend's default.
    pub voice: String,
    pub system_prompt: String,
    pub tools: Vec<ToolDecl>,
    /// Longest side of a frame, in pixels.
    pub frame_max_px: u32,
    /// Frames per second. Values above 1 are treated as 1; 0 sends no frames.
    pub frames_per_second: f32,
    pub frame_format: FrameFormat,
    /// JPEG quality, 1 to 100.
    pub jpeg_quality: u8,
    /// BCP-47 language tag for speech, such as "en-US".
    pub language: String,
    /// No microphone and no speaker: the person types, the model's words are shown.
    pub text_only: bool,
    /// Send microphone audio while the model is speaking. Only for headphones:
    /// there is no echo cancelling.
    pub full_duplex: bool,
    /// How long `ask_planner` may take.
    pub planner_timeout_ms: u64,
}

/// The highest frame rate any backend is given.
pub const MAX_FPS: f32 = 1.0;

impl Default for PilotConfig {
    fn default() -> Self {
        Self {
            backend: BackendKind::GeminiLive,
            model: String::new(),
            voice: String::new(),
            system_prompt: tools::SYSTEM_PROMPT.to_string(),
            tools: tools::default_tools(),
            frame_max_px: 1024,
            frames_per_second: MAX_FPS,
            frame_format: FrameFormat::Jpeg,
            jpeg_quality: 70,
            language: "en-US".to_string(),
            text_only: false,
            full_duplex: false,
            planner_timeout_ms: 60_000,
        }
    }
}

impl PilotConfig {
    pub fn for_backend(backend: BackendKind) -> Self {
        Self {
            backend,
            ..Self::default()
        }
    }

    /// The frame rate actually used: never above [`MAX_FPS`], never negative.
    pub fn fps(&self) -> f32 {
        if self.frames_per_second.is_nan() {
            return 0.0;
        }
        self.frames_per_second.clamp(0.0, MAX_FPS)
    }

    /// The model id sent to the provider.
    pub fn model_id(&self) -> &str {
        if !self.model.trim().is_empty() {
            return self.model.trim();
        }
        match self.backend {
            BackendKind::Mock => "mock",
            BackendKind::GeminiLive => gemini_live::DEFAULT_MODEL,
            BackendKind::OpenAiRealtime => openai_realtime::DEFAULT_MODEL,
        }
    }

    /// The voice name sent to the provider.
    pub fn voice_name(&self) -> &str {
        if !self.voice.trim().is_empty() {
            return self.voice.trim();
        }
        match self.backend {
            BackendKind::Mock => "none",
            BackendKind::GeminiLive => gemini_live::DEFAULT_VOICE,
            BackendKind::OpenAiRealtime => openai_realtime::DEFAULT_VOICE,
        }
    }
}

/// What the session sends to the model.
#[derive(Clone, Debug, PartialEq)]
pub enum Outgoing {
    /// Microphone audio: 16-bit mono PCM at the backend's
    /// [`BackendInfo::audio_in_hz`].
    Audio(Vec<i16>),
    /// One frame of the screen.
    Image { mime: String, data: Vec<u8> },
    /// Text. `respond` asks the model to answer now (the person's words);
    /// without it the text is context only (screen events, digests).
    Text { text: String, respond: bool },
    /// The answer to a tool call.
    ToolResult {
        id: String,
        name: String,
        output: String,
        ok: bool,
    },
    /// Playback was cut after this many milliseconds of the current reply.
    PlaybackStopped { played_ms: u64 },
    /// End the session.
    Close,
}

/// What the model (or the connection) tells the session.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Setup was accepted; input may flow.
    Ready,
    /// Model speech: 16-bit mono PCM at [`BackendInfo::audio_out_hz`].
    AudioOut(Vec<i16>),
    /// Model words: text output, or the transcript of its speech.
    TextOut(String),
    ToolCall {
        id: String,
        name: String,
        args: Value,
    },
    ToolCallCancelled {
        ids: Vec<String>,
    },
    /// The person spoke over the model; whatever is still queued for playback
    /// must be dropped.
    Interrupted,
    TurnComplete,
    /// What the provider heard the person say.
    InputTranscript(String),
    /// The person stopped speaking.
    SpeechEnded,
    /// The provider will close the connection soon.
    SessionEndingSoon {
        time_left_ms: Option<u64>,
    },
    /// The connection dropped and was opened again. The provider may have
    /// lost the conversation.
    Reconnected,
    /// A failure, with every key removed.
    Error(String),
    Closed,
}

/// Fixed facts about a backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendInfo {
    pub provider: &'static str,
    /// Sample rate the backend wants for microphone audio.
    pub audio_in_hz: u32,
    /// Sample rate of the audio it returns.
    pub audio_out_hz: u32,
}

/// The session is over; nothing more can be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionGone;

impl std::fmt::Display for SessionGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the realtime session has ended")
    }
}

impl std::error::Error for SessionGone {}

pub type EventFuture<'a> = Pin<Box<dyn Future<Output = Option<Event>> + Send + 'a>>;

/// A live realtime session.
pub trait RealtimeSession: Send {
    fn info(&self) -> BackendInfo;

    /// Queue a message. Never blocks.
    fn send(&self, msg: Outgoing) -> Result<(), SessionGone>;

    /// The next event; `None` once the session is closed and drained.
    fn next_event(&mut self) -> EventFuture<'_>;
}

/// A session made of two channels. Every backend in this crate hands one out
/// and runs its connection in a task behind it.
pub struct ChannelSession {
    info: BackendInfo,
    tx: mpsc::UnboundedSender<Outgoing>,
    rx: mpsc::UnboundedReceiver<Event>,
}

impl ChannelSession {
    /// The two ends a backend task keeps: it reads [`Outgoing`] and writes
    /// [`Event`].
    pub fn pair(
        info: BackendInfo,
    ) -> (
        Self,
        mpsc::UnboundedReceiver<Outgoing>,
        mpsc::UnboundedSender<Event>,
    ) {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        (
            Self {
                info,
                tx: out_tx,
                rx: ev_rx,
            },
            out_rx,
            ev_tx,
        )
    }
}

impl RealtimeSession for ChannelSession {
    fn info(&self) -> BackendInfo {
        self.info
    }

    fn send(&self, msg: Outgoing) -> Result<(), SessionGone> {
        self.tx.send(msg).map_err(|_| SessionGone)
    }

    fn next_event(&mut self) -> EventFuture<'_> {
        Box::pin(self.rx.recv())
    }
}

/// Where and how to connect. Kept apart from [`PilotConfig`] so that a config
/// can be printed and a key cannot.
#[derive(Clone, Debug, Default)]
pub struct ConnectOptions {
    /// The provider's key. Required for the two network backends.
    pub key: Option<Secret>,
    /// Replace the provider's address: `wss://` anywhere, or `ws://` on this
    /// machine only (`127.0.0.1`, `::1`, `localhost`), for tests.
    pub endpoint: Option<String>,
}

/// Is this endpoint one a key may be sent to? `wss://` always; `ws://`,
/// which is not encrypted, only to this machine.
pub fn endpoint_allowed(endpoint: &str) -> bool {
    let lower = endpoint.trim().to_ascii_lowercase();
    if lower.starts_with("wss://") {
        return true;
    }
    let Some(rest) = lower.strip_prefix("ws://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // A user part would let `ws://localhost@host` reach another host.
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((host, after)) if after.is_empty() || after.starts_with(':') => host,
            _ => return false,
        },
        None => authority.split(':').next().unwrap_or(""),
    };
    matches!(host, "127.0.0.1" | "::1" | "localhost")
}

/// Open a session with one of the two network backends. Must be called
/// inside a tokio runtime. `consent` is the person's agreement to this
/// backend and this input (see [`crate::consent`]). A connection failure
/// arrives as an [`Event::Error`] followed by [`Event::Closed`], not as an
/// `Err` here.
pub fn connect(
    config: &PilotConfig,
    options: ConnectOptions,
    consent: &Consent,
) -> Result<Box<dyn RealtimeSession>, String> {
    if config.backend == BackendKind::Mock {
        return Err(
            "the mock backend is built with mock::ScriptedBackend, not connect()".to_string(),
        );
    }
    if consent.backend() != config.backend
        || consent.input() != Input::for_session(config.text_only)
    {
        return Err(
            "the person's consent does not cover this session: another provider, or the microphone instead of typing"
                .to_string(),
        );
    }
    if let Some(endpoint) = &options.endpoint {
        if !endpoint_allowed(endpoint) {
            return Err("refused endpoint: it must start with wss://, or with ws:// only for 127.0.0.1, ::1 or localhost"
                .to_string());
        }
    }
    let key = match &options.key {
        Some(k) if !k.is_empty() => k.clone(),
        _ => {
            return Err(format!(
                "no API key: set {} in the environment",
                config.backend.key_vars().join(" or ")
            ))
        }
    };
    match config.backend {
        BackendKind::GeminiLive => Ok(Box::new(gemini_live::connect(
            config,
            key,
            options.endpoint,
        ))),
        BackendKind::OpenAiRealtime => Ok(Box::new(openai_realtime::connect(
            config,
            key,
            options.endpoint,
        ))),
        BackendKind::Mock => Err("unreachable: handled above".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_config_value_has_a_default() {
        let c = PilotConfig::default();
        assert_eq!(c.backend, BackendKind::GeminiLive);
        assert_eq!(c.model_id(), gemini_live::DEFAULT_MODEL);
        assert_eq!(c.voice_name(), gemini_live::DEFAULT_VOICE);
        assert!(!c.system_prompt.is_empty());
        assert_eq!(c.tools.len(), 5);
        assert!(c.frame_max_px > 0);
        assert_eq!(c.fps(), 1.0);
        assert_eq!(c.language, "en-US");
        assert!(!c.full_duplex, "half-duplex is the default");
    }

    #[test]
    fn frame_rate_is_never_above_one() {
        let with = |frames_per_second: f32| PilotConfig {
            frames_per_second,
            ..PilotConfig::default()
        };
        assert_eq!(with(30.0).fps(), 1.0);
        assert_eq!(with(-2.0).fps(), 0.0);
        assert_eq!(with(f32::NAN).fps(), 0.0);
        assert_eq!(with(0.5).fps(), 0.5);
    }

    #[test]
    fn model_and_voice_follow_the_backend() {
        let c = PilotConfig::for_backend(BackendKind::OpenAiRealtime);
        assert_eq!(c.model_id(), openai_realtime::DEFAULT_MODEL);
        assert_eq!(c.voice_name(), openai_realtime::DEFAULT_VOICE);
        let mut c = c;
        c.model = "some-other-model".into();
        assert_eq!(c.model_id(), "some-other-model");
    }

    #[test]
    fn backend_names_round_trip() {
        for k in [
            BackendKind::Mock,
            BackendKind::GeminiLive,
            BackendKind::OpenAiRealtime,
        ] {
            assert_eq!(BackendKind::parse(k.name()), Some(k));
        }
        assert_eq!(BackendKind::parse("claude"), None);
    }

    /// The person's yes, given through the same function the program uses.
    fn agreed(backend: BackendKind, input: Input) -> Consent {
        let scope = crate::consent::Scope {
            backend,
            planner: None,
            input,
        };
        crate::consent::ensure(
            None,
            scope,
            "m",
            &mut std::io::Cursor::new("yes\n"),
            &mut Vec::new(),
        )
        .unwrap()
        .unwrap()
    }

    fn refusal(c: &PilotConfig, options: ConnectOptions, consent: &Consent) -> String {
        match connect(c, options, consent) {
            Err(e) => e,
            Ok(_) => panic!("connect must refuse"),
        }
    }

    #[test]
    fn connect_without_a_key_names_the_variable_and_no_key() {
        let mut c = PilotConfig::for_backend(BackendKind::OpenAiRealtime);
        c.text_only = true;
        let err = refusal(
            &c,
            ConnectOptions::default(),
            &agreed(BackendKind::OpenAiRealtime, Input::Text),
        );
        assert!(err.contains("OPENAI_API_KEY"), "{err}");
    }

    #[test]
    fn connect_needs_consent_for_this_provider_and_this_input() {
        let key = || ConnectOptions {
            key: Some(Secret::new("sk-THISMUSTNOTSHOW")),
            endpoint: None,
        };
        let mut c = PilotConfig::for_backend(BackendKind::OpenAiRealtime);
        c.text_only = false;
        // a yes for typing does not open the microphone
        let err = refusal(&c, key(), &agreed(BackendKind::OpenAiRealtime, Input::Text));
        assert!(err.contains("consent does not cover"), "{err}");
        // a yes for another provider does not reach this one
        let err = refusal(
            &c,
            key(),
            &agreed(BackendKind::GeminiLive, Input::Microphone),
        );
        assert!(err.contains("consent does not cover"), "{err}");
        assert!(!err.contains("THISMUSTNOTSHOW"));
    }

    #[test]
    fn only_loopback_may_use_plain_ws() {
        for ok in [
            "wss://generativelanguage.googleapis.com",
            "wss://127.0.0.1:9",
            "ws://127.0.0.1:4000",
            "ws://127.0.0.1",
            "ws://localhost:80/path",
            "WS://LOCALHOST:1",
            "ws://[::1]:5000/x",
        ] {
            assert!(endpoint_allowed(ok), "{ok}");
        }
        for bad in [
            "ws://example.com",
            "ws://127.0.0.1.example.com:80",
            "ws://localhost.evil.net",
            "ws://localhost@evil.net",
            "ws://[::1].evil.net",
            "ws://10.0.0.1:80",
            "http://127.0.0.1",
            "https://example.com",
            "",
        ] {
            assert!(!endpoint_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn a_refused_endpoint_is_a_clear_error_without_the_key() {
        let c = PilotConfig::for_backend(BackendKind::GeminiLive);
        let options = ConnectOptions {
            key: Some(Secret::new("sk-THISMUSTNOTSHOW")),
            endpoint: Some("ws://example.com/sk-THISMUSTNOTSHOW".into()),
        };
        let err = refusal(
            &c,
            options,
            &agreed(BackendKind::GeminiLive, Input::Microphone),
        );
        assert!(err.starts_with("refused endpoint"), "{err}");
        assert!(!err.contains("THISMUSTNOTSHOW"), "{err}");
    }

    #[test]
    fn connect_options_debug_hides_the_key() {
        let o = ConnectOptions {
            key: Some(Secret::new("sk-THISMUSTNOTSHOW")),
            endpoint: None,
        };
        assert!(!format!("{o:?}").contains("THISMUSTNOTSHOW"));
    }
}
