//! The session loop: one realtime model, one desktop.
//!
//! What flows to the model:
//! - **Event text between frames.** A watcher follows the desktop's timeline
//!   and every change goes out as one short line. Changes within 50 ms go as
//!   one message; more than 20 become a count and the 20 most recent.
//! - **A scene digest** (the element lines of the focused window, at most 60)
//!   at the start and whenever the focused window changes.
//! - **Frames**, only when the screen changed, at most one a second, skipped
//!   when the picture is the same as the last one sent. Where the desktop
//!   can draw numbered marks, the mark list follows the frame as text.
//!
//! What flows back: speech, words, and tool calls. Engine calls run on
//! blocking threads, one at a time. An `act` is never sent to a desktop that
//! is stopped or paused, and this loop never resumes one.
//!
//! The timeline this module keeps holds kinds, counts and timings only:
//! no window title, no element name, no text from the screen.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deskhawk_core::{
    Change, ChangeKind, Desktop, Effect, Error, ErrorCode, LookTarget, Mark, RunState, Scope,
    SeeOptions, WaitUntil, WindowSel,
};
use tokio::sync::mpsc;

use crate::audio::{AudioSink, MicGate, NullSink};
use crate::backend::{BackendInfo, Event, FrameFormat, Outgoing, PilotConfig, RealtimeSession};
use crate::frames::{self, EncodedFrame};
use crate::planner::Planner;
use crate::render::{
    code_word, plain, PlainRenderer, TextRenderer, DIGEST_HEADER, MAX_DIGEST_LINES, MAX_EVENT_LINES,
};
use crate::tools::{self, MarkTable, ToolCall, FIND_MAX};

/// Changes that arrive within this long go to the model as one message.
pub const BATCH_WINDOW_MS: u64 = 50;
/// How long the watcher blocks on the timeline before it looks at the
/// engine's state again.
const WATCH_WAIT_MS: u64 = 100;
/// How often the loop asks itself whether a frame is due.
const FRAME_TICK_MS: u64 = 100;
/// How long the loop waits for the backend to confirm a close.
const CLOSE_WAIT_MS: u64 = 1000;

// ------------------------------------------------------------------ the person

/// What the person sees. The library never prints; whoever runs a session
/// decides where these lines go.
pub trait PersonUi: Send + Sync {
    /// Words the model chose to show (the `say` tool).
    fn say(&self, text: &str);
    /// The model's words as they arrive: its text, or the transcript of its speech.
    fn model_text(&self, _text: &str) {}
    /// What the provider heard the person say.
    fn heard(&self, _text: &str) {}
    /// A line from the pilot itself: the engine stopped, the connection dropped.
    fn notice(&self, text: &str);
    /// What the session is doing now. Called only when it changes.
    fn activity(&self, _activity: Activity) {}
}

/// What a session is doing, for a status display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// Connected and waiting for the person.
    Listening,
    /// The person's words or the goal went to the model; no answer yet.
    Thinking,
    /// An `act` call is running on the desktop.
    Acting,
    /// The model's speech or words are arriving.
    Speaking,
    /// The engine is paused while the person uses the mouse or keyboard.
    Paused,
    /// The engine is stopped, or the session has ended.
    Stopped,
}

/// Shows nothing.
#[derive(Debug, Default)]
pub struct QuietUi;

impl PersonUi for QuietUi {
    fn say(&self, _text: &str) {}
    fn notice(&self, _text: &str) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiKind {
    Say,
    Model,
    Heard,
    Notice,
}

/// Keeps every line, for tests and for a caller that shows them later.
#[derive(Debug, Default)]
pub struct RecordingUi {
    lines: Mutex<Vec<(UiKind, String)>>,
    activities: Mutex<Vec<Activity>>,
}

impl RecordingUi {
    pub fn new() -> Self {
        Self::default()
    }

    fn push(&self, kind: UiKind, text: &str) {
        self.lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((kind, text.to_string()));
    }

    pub fn lines(&self) -> Vec<(UiKind, String)> {
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Every line of one kind.
    pub fn of(&self, kind: UiKind) -> Vec<String> {
        self.lines()
            .into_iter()
            .filter(|(k, _)| *k == kind)
            .map(|(_, t)| t)
            .collect()
    }

    /// Every activity reported, in order.
    pub fn activities(&self) -> Vec<Activity> {
        self.activities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl PersonUi for RecordingUi {
    fn say(&self, text: &str) {
        self.push(UiKind::Say, text);
    }
    fn model_text(&self, text: &str) {
        self.push(UiKind::Model, text);
    }
    fn heard(&self, text: &str) {
        self.push(UiKind::Heard, text);
    }
    fn notice(&self, text: &str) {
        self.push(UiKind::Notice, text);
    }
    fn activity(&self, activity: Activity) {
        self.activities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(activity);
    }
}

/// What the person does during a session.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionInput {
    /// Typed words.
    PersonText(String),
    /// Microphone audio: 16-bit mono at the backend's input rate.
    Mic(Vec<i16>),
    /// End the session.
    End,
}

/// Everything a session works with besides the backend.
pub struct SessionParts {
    pub desktop: Arc<dyn Desktop>,
    pub renderer: Arc<dyn TextRenderer>,
    pub planner: Option<Arc<dyn Planner>>,
    pub ui: Arc<dyn PersonUi>,
    pub audio: Arc<dyn AudioSink>,
}

impl SessionParts {
    /// The plain renderer, no planner, nothing shown, nothing played.
    pub fn new(desktop: Arc<dyn Desktop>) -> Self {
        Self {
            desktop,
            renderer: Arc::new(PlainRenderer),
            planner: None,
            ui: Arc::new(QuietUi),
            audio: Arc::new(NullSink),
        }
    }
}

/// How one run ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOptions {
    /// A goal to give the model at the start. With a goal the run ends when
    /// the model calls `say` with `done: true`.
    pub goal: Option<String>,
    /// End the run after this long whatever happens.
    pub max_duration: Option<Duration>,
}

// -------------------------------------------------------------------- the record

/// One thing that happened. Kinds, counts and timings; never screen text.
#[derive(Clone, Debug, PartialEq)]
pub enum TimelineKind {
    Ready,
    Reconnected,
    GoalSent {
        bytes: usize,
    },
    PersonText {
        bytes: usize,
    },
    Heard {
        bytes: usize,
    },
    SpeechEnded,
    Events {
        changes: usize,
        lines: usize,
        bytes: usize,
    },
    Digest {
        lines: usize,
        bytes: usize,
    },
    Frame {
        bytes: usize,
        width: u32,
        height: u32,
        marks: usize,
    },
    FrameSkipped,
    FrameFailed {
        code: ErrorCode,
    },
    ToolCall {
        name: String,
        steps: usize,
    },
    ToolRefused {
        name: String,
        code: ErrorCode,
    },
    ToolResult {
        name: String,
        ok: bool,
        ms: u64,
        bytes: usize,
    },
    ToolResultDropped {
        name: String,
    },
    ToolCancelled {
        count: usize,
    },
    Say {
        bytes: usize,
        done: bool,
    },
    Interrupted {
        played_ms: u64,
    },
    EngineState {
        state: RunState,
    },
    TurnComplete,
    EndingSoon {
        time_left_ms: Option<u64>,
    },
    /// A failure reported by the backend, with every key removed.
    Error {
        text: String,
    },
    Closed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineEntry {
    /// Milliseconds since the session started.
    pub t_ms: u64,
    pub kind: TimelineKind,
}

fn state_word(state: RunState) -> &'static str {
    match state {
        RunState::Ready => "ready",
        RunState::Paused => "paused",
        RunState::Stopped => "stopped",
    }
}

impl TimelineEntry {
    /// One line: `+  103 ms  tool call act (1 steps)`.
    pub fn line(&self) -> String {
        let what = match &self.kind {
            TimelineKind::Ready => "ready: setup accepted".to_string(),
            TimelineKind::Reconnected => "reconnected".to_string(),
            TimelineKind::GoalSent { bytes } => format!("goal sent ({bytes} bytes)"),
            TimelineKind::PersonText { bytes } => format!("person's text sent ({bytes} bytes)"),
            TimelineKind::Heard { bytes } => format!("input transcript ({bytes} bytes)"),
            TimelineKind::SpeechEnded => "end of the person's speech".to_string(),
            TimelineKind::Events {
                changes,
                lines,
                bytes,
            } => {
                format!("event text sent: {changes} changes in {lines} lines ({bytes} bytes)")
            }
            TimelineKind::Digest { lines, bytes } => {
                format!("scene digest sent: {lines} element lines ({bytes} bytes)")
            }
            TimelineKind::Frame {
                bytes,
                width,
                height,
                marks,
            } => {
                format!("frame sent: {width}x{height}, {bytes} bytes, {marks} marks")
            }
            TimelineKind::FrameSkipped => "frame skipped: same picture as the last one".to_string(),
            TimelineKind::FrameFailed { code } => format!("frame failed: {}", code_word(*code)),
            TimelineKind::ToolCall { name, steps } => {
                if *steps > 0 {
                    format!("tool call {name} ({steps} steps)")
                } else {
                    format!("tool call {name}")
                }
            }
            TimelineKind::ToolRefused { name, code } => {
                format!("tool call {name} refused: {}", code_word(*code))
            }
            TimelineKind::ToolResult {
                name,
                ok,
                ms,
                bytes,
            } => format!(
                "tool result {name}: {} in {ms} ms ({bytes} bytes)",
                if *ok { "ok" } else { "error" }
            ),
            TimelineKind::ToolResultDropped { name } => {
                format!("tool result {name} dropped: the call was cancelled")
            }
            TimelineKind::ToolCancelled { count } => {
                format!("{count} tool calls cancelled by the model")
            }
            TimelineKind::Say { bytes, done } => {
                format!("say ({bytes} bytes){}", if *done { ", done" } else { "" })
            }
            TimelineKind::Interrupted { played_ms } => {
                format!("interrupted: playback emptied after {played_ms} ms")
            }
            TimelineKind::EngineState { state } => format!("engine {}", state_word(*state)),
            TimelineKind::TurnComplete => "turn complete".to_string(),
            TimelineKind::EndingSoon { time_left_ms } => match time_left_ms {
                Some(ms) => format!("provider will close the session in {ms} ms"),
                None => "provider will close the session soon".to_string(),
            },
            TimelineKind::Error { text } => format!("error: {text}"),
            TimelineKind::Closed => "closed".to_string(),
        };
        format!("+{:>6} ms  {}", self.t_ms, what)
    }
}

/// The timing marks of one turn, in milliseconds since the session started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnMarks {
    /// When the turn began.
    pub start_ms: u64,
    /// The end of the person's speech (or the moment their text was sent).
    pub speech_end_ms: Option<u64>,
    pub first_tool_call_ms: Option<u64>,
    /// The first `act` finished and its result was sent.
    pub action_done_ms: Option<u64>,
    pub first_audio_out_ms: Option<u64>,
    pub first_text_out_ms: Option<u64>,
    pub complete_ms: Option<u64>,
}

/// Bytes by kind. `audio_in`, `frames`, `event_text`, `other_text` and
/// `tool_results` were sent to the model; `audio_out` came from it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ByteCounts {
    pub audio_in: u64,
    pub audio_out: u64,
    pub frames: u64,
    pub frames_sent: u64,
    pub frames_skipped: u64,
    pub event_text: u64,
    /// Digests, mark lists, the goal, the person's text, engine-state lines.
    pub other_text: u64,
    pub tool_results: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    /// The model reported the goal finished (or not finishable).
    GoalDone,
    PersonEnded,
    Timeout,
    BackendClosed,
    /// The backend closed after reporting an error.
    BackendError,
}

impl EndReason {
    pub fn word(self) -> &'static str {
        match self {
            EndReason::GoalDone => "goal_done",
            EndReason::PersonEnded => "person_ended",
            EndReason::Timeout => "timeout",
            EndReason::BackendClosed => "backend_closed",
            EndReason::BackendError => "backend_error",
        }
    }
}

/// What a run leaves behind.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionReport {
    /// The model called `say` with `done: true`.
    pub done: bool,
    /// The model's one-sentence report. This is the model's own text.
    pub report: Option<String>,
    pub end: EndReason,
    /// The last error the backend reported, with every key removed.
    pub error: Option<String>,
    pub timeline: Vec<TimelineEntry>,
    pub turns: Vec<TurnMarks>,
    pub bytes: ByteCounts,
    pub elapsed_ms: u64,
    pub provider: &'static str,
    pub model: String,
    pub text_only: bool,
    /// When setup was accepted, if it was.
    pub ready_ms: Option<u64>,
    pub tool_calls: u32,
    pub tools_refused: u32,
    pub results_dropped: u32,
    pub reconnects: u32,
    pub errors: u32,
}

fn mark(value: Option<u64>, base: u64) -> String {
    match value {
        Some(v) => format!("+{}", v.saturating_sub(base)),
        None => "-".to_string(),
    }
}

impl SessionReport {
    /// The timing marks and byte counts as one block that can be pasted into
    /// a report. It holds no text from the screen and no key.
    pub fn stats_block(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "--- pilot session stats (counts and timings only) ---");
        let _ = writeln!(
            s,
            "backend: {}  model: {}  mode: {}",
            self.provider,
            plain(&self.model, 60),
            if self.text_only { "text" } else { "voice" }
        );
        let _ = writeln!(
            s,
            "setup_accepted: {}  ready_ms: {}",
            self.ready_ms.is_some(),
            self.ready_ms
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string())
        );
        let _ = writeln!(
            s,
            "end: {}  done: {}  elapsed_ms: {}",
            self.end.word(),
            self.done,
            self.elapsed_ms
        );
        let _ = writeln!(
            s,
            "tool_calls: {}  refused: {}  results_dropped: {}  errors: {}  reconnects: {}",
            self.tool_calls, self.tools_refused, self.results_dropped, self.errors, self.reconnects
        );
        let _ = writeln!(
            s,
            "turns: {} (marks in ms after the turn began)",
            self.turns.len()
        );
        for (n, t) in self.turns.iter().enumerate() {
            let _ = writeln!(
                s,
                "turn {}: began_ms={} speech_end={} first_tool_call={} action_done={} first_audio_out={} first_text_out={} complete={}",
                n + 1,
                t.start_ms,
                mark(t.speech_end_ms, t.start_ms),
                mark(t.first_tool_call_ms, t.start_ms),
                mark(t.action_done_ms, t.start_ms),
                mark(t.first_audio_out_ms, t.start_ms),
                mark(t.first_text_out_ms, t.start_ms),
                mark(t.complete_ms, t.start_ms),
            );
        }
        let b = &self.bytes;
        let _ = writeln!(
            s,
            "bytes_sent: audio={} frames={} event_text={} other_text={} tool_results={}",
            b.audio_in, b.frames, b.event_text, b.other_text, b.tool_results
        );
        let _ = writeln!(
            s,
            "bytes_received: audio={}  frames_sent: {}  frames_skipped: {}",
            b.audio_out, b.frames_sent, b.frames_skipped
        );
        s.push_str("--- end ---");
        s
    }

    /// The timeline, one line per entry.
    pub fn timeline_text(&self) -> String {
        self.timeline
            .iter()
            .map(TimelineEntry::line)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// ------------------------------------------------------------------ inner parts

enum Watch {
    Changes(Vec<Change>),
    State(RunState, Option<String>),
}

struct Captured {
    marks_supported: Option<bool>,
    /// `Ok(None)`: the same picture as the last one sent.
    outcome: Result<Option<NewFrame>, Error>,
}

struct NewFrame {
    hash: u64,
    frame: EncodedFrame,
    /// `None` when the desktop cannot draw marks.
    marks: Option<Vec<Mark>>,
}

struct Job {
    id: String,
    name: String,
    call: ToolCall,
}

struct ToolDone {
    id: String,
    name: String,
    output: String,
    ok: bool,
    ms: u64,
    is_act: bool,
    /// The engine was found stopped or paused.
    blocked: Option<(RunState, Option<String>)>,
}

enum Internal {
    Watch(Watch),
    Digest(Option<(String, usize)>),
    Frame(Captured),
    ToolDone(ToolDone),
}

fn activity_for(state: RunState) -> Activity {
    match state {
        RunState::Ready => Activity::Listening,
        RunState::Paused => Activity::Paused,
        RunState::Stopped => Activity::Stopped,
    }
}

fn debug_on() -> bool {
    std::env::var_os("DESKHAWK_DEBUG").is_some_and(|v| !v.is_empty())
}

/// Follow the timeline and the engine's state until told to stop.
///
/// `since` and `state` are what the session knew when it asked for the
/// watcher. They are read there, not here: this thread starts a moment
/// later, and a change made in that moment must not be lost.
///
/// Every pause goes through `nap`, so that a test can keep the time itself.
fn watch_loop(
    desktop: Arc<dyn Desktop>,
    tx: mpsc::UnboundedSender<Internal>,
    stop: Arc<AtomicBool>,
    mut since: u64,
    mut state: RunState,
    nap: impl Fn(Duration),
) {
    while !stop.load(Ordering::SeqCst) {
        let status = desktop.status();
        if status.state != state {
            state = status.state;
            if tx
                .send(Internal::Watch(Watch::State(status.state, status.reason)))
                .is_err()
            {
                return;
            }
        }
        match desktop.wait(since, &WaitUntil::AnyChange, WATCH_WAIT_MS) {
            Ok(result) if !result.changes.is_empty() => {
                // Let the rest of a burst arrive, then send it as one message.
                nap(Duration::from_millis(BATCH_WINDOW_MS));
                let (changes, seq) = desktop.changes_since(since);
                since = seq.max(since);
                if !changes.is_empty() && tx.send(Internal::Watch(Watch::Changes(changes))).is_err()
                {
                    return;
                }
            }
            Ok(_) => {}
            // A desktop that cannot wait is asked again a little later.
            Err(_) => nap(Duration::from_millis(WATCH_WAIT_MS)),
        }
    }
}

fn capture(
    desktop: &dyn Desktop,
    supported: Option<bool>,
    last_hash: Option<u64>,
    max_px: u32,
    format: FrameFormat,
    quality: u8,
) -> Captured {
    let target = LookTarget::Window(WindowSel::Focused);
    let mut supported = supported;
    let mut marks = None;
    let look = if supported == Some(false) {
        desktop.look(&target, max_px)
    } else {
        match desktop.look_marked(&target, max_px) {
            Ok(marked) => {
                supported = Some(true);
                marks = Some(marked.marks);
                Ok(marked.look)
            }
            Err(e) if e.code == ErrorCode::Unsupported => {
                // Remembered for the rest of the session.
                supported = Some(false);
                desktop.look(&target, max_px)
            }
            Err(e) => Err(e),
        }
    };
    let outcome = look.and_then(|look| {
        let hash = frames::hash_bytes(&look.png);
        if last_hash == Some(hash) {
            return Ok(None);
        }
        let frame = frames::prepare(&look.png, max_px, format, quality).map_err(Error::os)?;
        Ok(Some(NewFrame { hash, frame, marks }))
    });
    Captured {
        marks_supported: supported,
        outcome,
    }
}

fn execute(
    desktop: &dyn Desktop,
    renderer: &dyn TextRenderer,
    call: ToolCall,
) -> (String, bool, Option<(RunState, Option<String>)>) {
    match call {
        ToolCall::Act {
            steps,
            stop_on_error,
        } => {
            let status = desktop.status();
            if status.state != RunState::Ready {
                let line = renderer.engine_state(status.state, status.reason.as_deref());
                return (
                    format!("refused, nothing ran: {line}"),
                    false,
                    Some((status.state, status.reason)),
                );
            }
            let results = desktop.act(&steps, stop_on_error);
            let ok = !results
                .iter()
                .any(|r| matches!(r.effect, Effect::Refused | Effect::Failed));
            let after = desktop.status();
            let blocked = (after.state != RunState::Ready).then_some((after.state, after.reason));
            (renderer.step_results(&results), ok, blocked)
        }
        ToolCall::Find { query } => match desktop.search(&query, FIND_MAX) {
            Ok(found) => (renderer.found(&found), true, None),
            Err(e) => (renderer.error(&e), false, None),
        },
        ToolCall::See { window: None, .. } => match desktop.windows() {
            Ok(windows) => (renderer.windows(&windows), true, None),
            Err(e) => (renderer.error(&e), false, None),
        },
        ToolCall::See {
            window: Some(sel),
            opts,
        } => match desktop.see(&sel, &opts) {
            Ok(snapshot) => (renderer.digest(&snapshot, opts.max), true, None),
            Err(e) => (renderer.error(&e), false, None),
        },
        ToolCall::Say { .. } | ToolCall::AskPlanner { .. } => (
            "this tool does not run on the engine".to_string(),
            false,
            None,
        ),
    }
}

/// Engine calls, one at a time, each on a blocking thread.
async fn engine_worker(
    desktop: Arc<dyn Desktop>,
    renderer: Arc<dyn TextRenderer>,
    mut jobs: mpsc::UnboundedReceiver<Job>,
    tx: mpsc::UnboundedSender<Internal>,
) {
    while let Some(job) = jobs.recv().await {
        let Job { id, name, call } = job;
        let is_act = matches!(call, ToolCall::Act { .. });
        let started = Instant::now();
        let (d, r) = (desktop.clone(), renderer.clone());
        let ran = tokio::task::spawn_blocking(move || execute(&*d, &*r, call)).await;
        let (output, ok, blocked) = match ran {
            Ok(result) => result,
            Err(_) => (
                "error os: the engine call did not finish".to_string(),
                false,
                None,
            ),
        };
        let done = ToolDone {
            id,
            name,
            output,
            ok,
            ms: started.elapsed().as_millis() as u64,
            is_act,
            blocked,
        };
        if tx.send(Internal::ToolDone(done)).is_err() {
            return;
        }
    }
}

struct State {
    config: PilotConfig,
    desktop: Arc<dyn Desktop>,
    renderer: Arc<dyn TextRenderer>,
    planner: Option<Arc<dyn Planner>>,
    ui: Arc<dyn PersonUi>,
    audio: Arc<dyn AudioSink>,
    info: BackendInfo,
    started: Instant,
    debug: bool,
    int_tx: mpsc::UnboundedSender<Internal>,
    job_tx: mpsc::UnboundedSender<Job>,

    ready: bool,
    ready_ms: Option<u64>,
    /// The goal of this run, kept for a reconnect.
    goal: Option<String>,
    /// Text to send, asking for an answer, once the next digest has gone out.
    goal_to_send: Option<String>,
    engine_state: RunState,
    /// The last activity shown to the person.
    activity: Option<Activity>,
    marks: MarkTable,
    /// Whether the desktop can draw marks; learnt once per session.
    marks_supported: Option<bool>,
    last_frame_hash: Option<u64>,
    last_capture_at: Option<Instant>,
    dirty: bool,
    capture_in_flight: bool,
    digest_in_flight: bool,
    digest_again: bool,
    last_digest: String,
    /// Calls the model made that have no result yet: id to name.
    open_calls: HashMap<String, String>,
    cancelled: HashSet<String>,
    gate: MicGate,
    watcher: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>,

    timeline: Vec<TimelineEntry>,
    turn: Option<TurnMarks>,
    turns: Vec<TurnMarks>,
    bytes: ByteCounts,
    tool_calls: u32,
    tools_refused: u32,
    results_dropped: u32,
    reconnects: u32,
    errors: u32,
    last_error: Option<String>,
    report: Option<String>,
    done: bool,
    finish: Option<EndReason>,
}

impl State {
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn log(&mut self, kind: TimelineKind) {
        let entry = TimelineEntry {
            t_ms: self.now_ms(),
            kind,
        };
        if self.debug {
            // Kinds, counts and timings only.
            let _ = writeln!(std::io::stderr(), "pilot {}", entry.line());
        }
        self.timeline.push(entry);
    }

    /// Tell the person what the session is doing, once per change. While
    /// the engine is paused or stopped, that is what is shown.
    fn set_activity(&mut self, activity: Activity) {
        let held = self.engine_state != RunState::Ready
            && !matches!(activity, Activity::Paused | Activity::Stopped);
        if held || self.activity == Some(activity) {
            return;
        }
        self.activity = Some(activity);
        self.ui.activity(activity);
    }

    fn end(&mut self, reason: EndReason) {
        if self.finish.is_none() {
            self.finish = Some(reason);
        }
    }

    fn send(&mut self, out: &dyn RealtimeSession, msg: Outgoing) {
        if out.send(msg).is_err() {
            self.end(EndReason::BackendClosed);
        }
    }

    /// Text that is context for the model, not a request to answer.
    fn send_context(&mut self, out: &dyn RealtimeSession, text: String) {
        self.bytes.other_text += text.len() as u64;
        self.send(
            out,
            Outgoing::Text {
                text,
                respond: false,
            },
        );
    }

    fn begin_turn(&mut self, speech_ended: bool) {
        if let Some(open) = self.turn.take() {
            self.turns.push(open);
        }
        let now = self.now_ms();
        self.turn = Some(TurnMarks {
            start_ms: now,
            speech_end_ms: speech_ended.then_some(now),
            ..TurnMarks::default()
        });
    }

    fn turn_mut(&mut self) -> &mut TurnMarks {
        let now = self.now_ms();
        self.turn.get_or_insert_with(|| TurnMarks {
            start_ms: now,
            ..TurnMarks::default()
        })
    }

    // ------------------------------------------------------------ digests

    fn request_digest(&mut self) {
        if self.digest_in_flight {
            self.digest_again = true;
            return;
        }
        self.digest_in_flight = true;
        let (desktop, renderer, tx) = (
            self.desktop.clone(),
            self.renderer.clone(),
            self.int_tx.clone(),
        );
        tokio::task::spawn_blocking(move || {
            let opts = SeeOptions {
                scope: Scope::Interactive,
                max: MAX_DIGEST_LINES,
                offscreen: false,
            };
            let digest = desktop
                .see(&WindowSel::Focused, &opts)
                .ok()
                .map(|snapshot| {
                    let lines = snapshot.elements.len().min(MAX_DIGEST_LINES);
                    (renderer.digest(&snapshot, MAX_DIGEST_LINES), lines)
                });
            let _ = tx.send(Internal::Digest(digest));
        });
    }

    fn on_digest(&mut self, out: &dyn RealtimeSession, digest: Option<(String, usize)>) {
        self.digest_in_flight = false;
        if let Some((body, lines)) = digest {
            let text = format!("{DIGEST_HEADER}\n{body}");
            self.log(TimelineKind::Digest {
                lines,
                bytes: text.len(),
            });
            self.last_digest = text.clone();
            self.send_context(out, text);
        }
        if let Some(goal) = self.goal_to_send.take() {
            self.begin_turn(true);
            self.log(TimelineKind::GoalSent { bytes: goal.len() });
            self.set_activity(Activity::Thinking);
            self.bytes.other_text += goal.len() as u64;
            self.send(
                out,
                Outgoing::Text {
                    text: goal,
                    respond: true,
                },
            );
        }
        if self.digest_again {
            self.digest_again = false;
            self.request_digest();
        }
    }

    // ------------------------------------------------------------- frames

    fn maybe_capture(&mut self, now: Instant) {
        let fps = self.config.fps();
        if !self.ready || fps <= 0.0 || !self.dirty || self.capture_in_flight {
            return;
        }
        let gap = Duration::from_secs_f32(1.0 / fps);
        if self
            .last_capture_at
            .is_some_and(|at| now.duration_since(at) < gap)
        {
            return;
        }
        self.dirty = false;
        self.capture_in_flight = true;
        self.last_capture_at = Some(now);
        let (desktop, tx) = (self.desktop.clone(), self.int_tx.clone());
        let (supported, last_hash) = (self.marks_supported, self.last_frame_hash);
        let (max_px, format, quality) = (
            self.config.frame_max_px,
            self.config.frame_format,
            self.config.jpeg_quality,
        );
        tokio::task::spawn_blocking(move || {
            let captured = capture(&*desktop, supported, last_hash, max_px, format, quality);
            let _ = tx.send(Internal::Frame(captured));
        });
    }

    fn on_frame(&mut self, out: &dyn RealtimeSession, captured: Captured) {
        self.capture_in_flight = false;
        self.marks_supported = captured.marks_supported;
        match captured.outcome {
            Err(e) => self.log(TimelineKind::FrameFailed { code: e.code }),
            Ok(None) => {
                self.bytes.frames_skipped += 1;
                self.log(TimelineKind::FrameSkipped);
            }
            Ok(Some(new)) => {
                self.last_frame_hash = Some(new.hash);
                let EncodedFrame {
                    mime,
                    data,
                    width,
                    height,
                } = new.frame;
                self.bytes.frames += data.len() as u64;
                self.bytes.frames_sent += 1;
                let mark_count = new.marks.as_ref().map_or(0, Vec::len);
                self.log(TimelineKind::Frame {
                    bytes: data.len(),
                    width,
                    height,
                    marks: mark_count,
                });
                self.send(
                    out,
                    Outgoing::Image {
                        mime: mime.to_string(),
                        data,
                    },
                );
                if let Some(marks) = new.marks {
                    // The numbers of an older frame must not resolve any more.
                    self.marks.replace(marks.iter().map(|m| (m.n, m.r.clone())));
                    if !marks.is_empty() {
                        let text = self.renderer.marks(&marks);
                        self.send_context(out, text);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------- engine

    fn engine_state_changed(
        &mut self,
        out: &dyn RealtimeSession,
        state: RunState,
        reason: Option<String>,
    ) {
        if state == self.engine_state {
            return;
        }
        self.engine_state = state;
        self.set_activity(activity_for(state));
        let line = self.renderer.engine_state(state, reason.as_deref());
        self.log(TimelineKind::EngineState { state });
        self.ui.notice(&line);
        self.send_context(out, line);
    }

    fn on_changes(&mut self, out: &dyn RealtimeSession, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        self.dirty = true;
        let text = self.renderer.events(&changes);
        self.bytes.event_text += text.len() as u64;
        self.log(TimelineKind::Events {
            changes: changes.len(),
            lines: changes.len().min(MAX_EVENT_LINES),
            bytes: text.len(),
        });
        self.send(
            out,
            Outgoing::Text {
                text,
                respond: false,
            },
        );
        if changes
            .iter()
            .any(|c| matches!(c.kind, ChangeKind::WindowFocused { .. }))
        {
            self.request_digest();
        }
    }

    // -------------------------------------------------------------- tools

    fn tool_result(
        &mut self,
        out: &dyn RealtimeSession,
        id: String,
        name: String,
        output: String,
        ok: bool,
    ) {
        self.open_calls.remove(&id);
        self.bytes.tool_results += output.len() as u64;
        self.send(
            out,
            Outgoing::ToolResult {
                id,
                name,
                output,
                ok,
            },
        );
    }

    fn on_tool_call(
        &mut self,
        out: &dyn RealtimeSession,
        id: String,
        name: String,
        args: serde_json::Value,
    ) {
        self.tool_calls += 1;
        let now = self.now_ms();
        self.turn_mut().first_tool_call_ms.get_or_insert(now);
        let shown = plain(&name, 24);
        let call = match tools::parse(&name, &args, &self.marks) {
            Ok(call) => call,
            Err(e) => {
                self.tools_refused += 1;
                self.log(TimelineKind::ToolRefused {
                    name: shown,
                    code: e.code,
                });
                let output = self.renderer.error(&e);
                self.tool_result(out, id, name, output, false);
                return;
            }
        };
        let steps = match &call {
            ToolCall::Act { steps, .. } => steps.len(),
            _ => 0,
        };
        self.log(TimelineKind::ToolCall {
            name: shown.clone(),
            steps,
        });
        match call {
            ToolCall::Say { text, done } => {
                self.ui.say(&text);
                self.log(TimelineKind::Say {
                    bytes: text.len(),
                    done,
                });
                self.tool_result(out, id, name, "shown".to_string(), true);
                if done {
                    self.done = true;
                    self.report = Some(text);
                    if self.goal.is_some() {
                        self.end(EndReason::GoalDone);
                    }
                }
            }
            ToolCall::AskPlanner { question } => {
                let Some(planner) = self.planner.clone() else {
                    self.tools_refused += 1;
                    self.log(TimelineKind::ToolRefused {
                        name: shown,
                        code: ErrorCode::Unsupported,
                    });
                    let output =
                        "error unsupported: no planner is set up on this PC; go on without it"
                            .to_string();
                    self.tool_result(out, id, name, output, false);
                    return;
                };
                self.open_calls.insert(id.clone(), name.clone());
                let context = self.last_digest.clone();
                let timeout = Duration::from_millis(self.config.planner_timeout_ms.max(1));
                let tx = self.int_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let started = Instant::now();
                    let (output, ok) = match planner.ask(&question, &context, timeout) {
                        Ok(answer) => (answer, true),
                        Err(e) => (format!("error: {e}"), false),
                    };
                    let ms = started.elapsed().as_millis() as u64;
                    let _ = tx.send(Internal::ToolDone(ToolDone {
                        id,
                        name,
                        output,
                        ok,
                        ms,
                        is_act: false,
                        blocked: None,
                    }));
                });
            }
            call => {
                if matches!(call, ToolCall::Act { .. }) {
                    self.set_activity(Activity::Acting);
                }
                self.open_calls.insert(id.clone(), name.clone());
                if self
                    .job_tx
                    .send(Job {
                        id: id.clone(),
                        name: name.clone(),
                        call,
                    })
                    .is_err()
                {
                    self.tool_result(
                        out,
                        id,
                        name,
                        "error os: the engine worker has ended".to_string(),
                        false,
                    );
                }
            }
        }
    }

    fn on_tool_done(&mut self, out: &dyn RealtimeSession, done: ToolDone) {
        if let Some((state, reason)) = done.blocked.clone() {
            self.engine_state_changed(out, state, reason);
        }
        let shown = plain(&done.name, 24);
        if self.cancelled.remove(&done.id) {
            self.open_calls.remove(&done.id);
            self.results_dropped += 1;
            self.log(TimelineKind::ToolResultDropped { name: shown });
            return;
        }
        self.log(TimelineKind::ToolResult {
            name: shown,
            ok: done.ok,
            ms: done.ms,
            bytes: done.output.len(),
        });
        if done.is_act {
            self.set_activity(Activity::Thinking);
            // The scene very likely changed; the watcher will say how.
            self.dirty = true;
            let now = self.now_ms();
            self.turn_mut().action_done_ms.get_or_insert(now);
        }
        self.tool_result(out, done.id, done.name, done.output, done.ok);
    }

    // ------------------------------------------------------------- events

    /// Start following the timeline from position `since`.
    fn start_watcher(&mut self, since: u64, state: RunState) {
        if self.watcher.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (desktop, tx, flag) = (self.desktop.clone(), self.int_tx.clone(), stop.clone());
        let spawned = std::thread::Builder::new()
            .name("pilot-watch".into())
            .spawn(move || watch_loop(desktop, tx, flag, since, state, std::thread::sleep));
        match spawned {
            Ok(handle) => self.watcher = Some((stop, handle)),
            Err(_) => self
                .ui
                .notice("the pilot could not start watching the screen; it will act blind"),
        }
    }

    fn on_ready(&mut self, out: &dyn RealtimeSession, reconnected: bool) {
        self.ready = true;
        if reconnected {
            self.reconnects += 1;
            self.log(TimelineKind::Reconnected);
            self.ui
                .notice("the connection to the model dropped and was opened again");
            // The provider may have lost everything: show it the scene again.
            self.last_frame_hash = None;
            if let Some(goal) = &self.goal {
                if !self.done {
                    self.goal_to_send = Some(format!(
                        "The connection was restored. The goal is still: {goal}"
                    ));
                }
            }
        } else {
            self.ready_ms = Some(self.now_ms());
            self.log(TimelineKind::Ready);
            self.goal_to_send = self.goal.clone();
        }
        let status = self.desktop.status();
        self.set_activity(Activity::Listening);
        if status.state != RunState::Ready || reconnected {
            let line = self
                .renderer
                .engine_state(status.state, status.reason.as_deref());
            if status.state != self.engine_state {
                self.engine_state = status.state;
                self.set_activity(activity_for(status.state));
                self.log(TimelineKind::EngineState {
                    state: status.state,
                });
                self.ui.notice(&line);
            }
            if status.state != RunState::Ready {
                self.send_context(out, line);
            }
        }
        self.dirty = true;
        // The timeline is followed from the position read above, before the
        // digest is taken: a change in between shows up in both, never in neither.
        self.start_watcher(status.seq, status.state);
        self.request_digest();
    }

    fn on_event(&mut self, out: &dyn RealtimeSession, event: Event) {
        match event {
            Event::Ready => self.on_ready(out, false),
            Event::Reconnected => self.on_ready(out, true),
            Event::AudioOut(pcm) => {
                self.bytes.audio_out += pcm.len() as u64 * 2;
                let now_ms = self.now_ms();
                self.turn_mut().first_audio_out_ms.get_or_insert(now_ms);
                self.set_activity(Activity::Speaking);
                if !self.config.text_only {
                    self.gate
                        .model_audio(Instant::now(), pcm.len(), self.info.audio_out_hz);
                    self.audio.play(&pcm, self.info.audio_out_hz);
                }
            }
            Event::TextOut(text) => {
                let now_ms = self.now_ms();
                self.turn_mut().first_text_out_ms.get_or_insert(now_ms);
                self.set_activity(Activity::Speaking);
                self.ui.model_text(&text);
            }
            Event::ToolCall { id, name, args } => self.on_tool_call(out, id, name, args),
            Event::ToolCallCancelled { ids } => {
                let mut count = 0;
                for id in ids {
                    if self.open_calls.contains_key(&id) {
                        self.cancelled.insert(id);
                        count += 1;
                    }
                }
                self.log(TimelineKind::ToolCancelled { count });
            }
            Event::Interrupted => {
                // Empty the speaker first; everything else can wait.
                let played_ms = self.audio.flush();
                self.gate.playback_cut(Instant::now());
                self.log(TimelineKind::Interrupted { played_ms });
                self.send(out, Outgoing::PlaybackStopped { played_ms });
            }
            Event::TurnComplete => {
                self.audio.reply_done();
                self.log(TimelineKind::TurnComplete);
                self.set_activity(Activity::Listening);
                if let Some(mut turn) = self.turn.take() {
                    turn.complete_ms = Some(self.now_ms());
                    self.turns.push(turn);
                }
            }
            Event::InputTranscript(text) => {
                if self.turn.is_none() {
                    self.begin_turn(false);
                }
                self.log(TimelineKind::Heard { bytes: text.len() });
                self.ui.heard(&text);
            }
            Event::SpeechEnded => {
                self.begin_turn(true);
                self.log(TimelineKind::SpeechEnded);
                self.set_activity(Activity::Thinking);
            }
            Event::SessionEndingSoon { time_left_ms } => {
                self.log(TimelineKind::EndingSoon { time_left_ms });
                let line = match time_left_ms {
                    Some(ms) => format!(
                        "the provider will close this session in about {} s",
                        ms / 1000
                    ),
                    None => "the provider will close this session soon".to_string(),
                };
                self.ui.notice(&line);
            }
            Event::Error(text) => {
                self.errors += 1;
                let text = plain(&text, 300);
                self.log(TimelineKind::Error { text: text.clone() });
                self.ui.notice(&text);
                self.last_error = Some(text);
            }
            Event::Closed => {
                self.log(TimelineKind::Closed);
                let reason = if self.last_error.is_some() {
                    EndReason::BackendError
                } else {
                    EndReason::BackendClosed
                };
                self.end(reason);
            }
        }
    }

    fn on_input(&mut self, out: &dyn RealtimeSession, input: SessionInput) {
        match input {
            SessionInput::PersonText(text) => {
                if text.trim().is_empty() {
                    return;
                }
                self.begin_turn(true);
                self.log(TimelineKind::PersonText { bytes: text.len() });
                self.set_activity(Activity::Thinking);
                self.bytes.other_text += text.len() as u64;
                self.send(
                    out,
                    Outgoing::Text {
                        text,
                        respond: true,
                    },
                );
            }
            SessionInput::Mic(samples) => {
                if self.config.text_only || !self.ready || samples.is_empty() {
                    return;
                }
                // Half-duplex: the model must not hear its own voice.
                if !self.gate.open(Instant::now()) {
                    return;
                }
                self.bytes.audio_in += samples.len() as u64 * 2;
                self.send(out, Outgoing::Audio(samples));
            }
            SessionInput::End => self.end(EndReason::PersonEnded),
        }
    }

    fn on_internal(&mut self, out: &dyn RealtimeSession, internal: Internal) {
        match internal {
            Internal::Watch(Watch::Changes(changes)) => self.on_changes(out, changes),
            Internal::Watch(Watch::State(state, reason)) => {
                self.engine_state_changed(out, state, reason)
            }
            Internal::Digest(digest) => self.on_digest(out, digest),
            Internal::Frame(captured) => self.on_frame(out, captured),
            Internal::ToolDone(done) => self.on_tool_done(out, done),
        }
    }

    fn into_report(mut self) -> SessionReport {
        if let Some(open) = self.turn.take() {
            self.turns.push(open);
        }
        SessionReport {
            done: self.done,
            report: self.report,
            end: self.finish.unwrap_or(EndReason::BackendClosed),
            error: self.last_error,
            timeline: self.timeline,
            turns: self.turns,
            bytes: self.bytes,
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            provider: self.info.provider,
            model: self.config.model_id().to_string(),
            text_only: self.config.text_only,
            ready_ms: self.ready_ms,
            tool_calls: self.tool_calls,
            tools_refused: self.tools_refused,
            results_dropped: self.results_dropped,
            reconnects: self.reconnects,
            errors: self.errors,
        }
    }
}

/// Run one session to its end.
///
/// `backend` is already connecting (or is a scripted one). `input` carries
/// what the person does; when its sender is dropped the session goes on
/// without input. The returned report is the only record: nothing is saved.
///
/// The backend's `next_event` must be safe to drop and call again, as the
/// one in this crate is.
pub async fn run(
    config: PilotConfig,
    mut backend: Box<dyn RealtimeSession>,
    parts: SessionParts,
    mut input: mpsc::UnboundedReceiver<SessionInput>,
    options: RunOptions,
) -> SessionReport {
    let (int_tx, mut int_rx) = mpsc::unbounded_channel();
    let (job_tx, job_rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(engine_worker(
        parts.desktop.clone(),
        parts.renderer.clone(),
        job_rx,
        int_tx.clone(),
    ));

    let gate = MicGate::new(config.full_duplex);
    let goal = options.goal.clone().filter(|g| !g.trim().is_empty());
    let mut state = State {
        info: backend.info(),
        config,
        desktop: parts.desktop,
        renderer: parts.renderer,
        planner: parts.planner,
        ui: parts.ui,
        audio: parts.audio,
        started: Instant::now(),
        debug: debug_on(),
        int_tx,
        job_tx,
        ready: false,
        ready_ms: None,
        goal,
        goal_to_send: None,
        engine_state: RunState::Ready,
        activity: None,
        marks: MarkTable::new(),
        marks_supported: None,
        last_frame_hash: None,
        last_capture_at: None,
        dirty: false,
        capture_in_flight: false,
        digest_in_flight: false,
        digest_again: false,
        last_digest: String::new(),
        open_calls: HashMap::new(),
        cancelled: HashSet::new(),
        gate,
        watcher: None,
        timeline: Vec::new(),
        turn: None,
        turns: Vec::new(),
        bytes: ByteCounts::default(),
        tool_calls: 0,
        tools_refused: 0,
        results_dropped: 0,
        reconnects: 0,
        errors: 0,
        last_error: None,
        report: None,
        done: false,
        finish: None,
    };

    let deadline = options
        .max_duration
        .map(|d| tokio::time::Instant::now() + d);
    let mut tick = tokio::time::interval(Duration::from_millis(FRAME_TICK_MS));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut input_open = true;

    while state.finish.is_none() {
        let timed_out = async {
            match deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            event = backend.next_event() => match event {
                Some(event) => state.on_event(&*backend, event),
                None => state.end(EndReason::BackendClosed),
            },
            message = input.recv(), if input_open => match message {
                Some(message) => state.on_input(&*backend, message),
                None => input_open = false,
            },
            Some(internal) = int_rx.recv() => state.on_internal(&*backend, internal),
            _ = tick.tick() => state.maybe_capture(Instant::now()),
            _ = timed_out => state.end(EndReason::Timeout),
        }
    }

    // Close the connection and wait a moment for the backend to confirm.
    let closed_already = state
        .timeline
        .iter()
        .any(|e| e.kind == TimelineKind::Closed);
    if !closed_already && backend.send(Outgoing::Close).is_ok() {
        let confirmed = tokio::time::timeout(Duration::from_millis(CLOSE_WAIT_MS), async {
            loop {
                match backend.next_event().await {
                    None | Some(Event::Closed) => break,
                    Some(_) => {}
                }
            }
        })
        .await;
        if confirmed.is_ok() {
            state.log(TimelineKind::Closed);
        }
    }
    state.audio.flush();
    if let Some((stop, handle)) = state.watcher.take() {
        stop.store(true, Ordering::SeqCst);
        let _ = tokio::task::spawn_blocking(move || handle.join()).await;
    }
    worker.abort();
    state.set_activity(Activity::Stopped);
    state.into_report()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDesktop;
    use std::sync::atomic::AtomicUsize;

    use deskhawk_core::{
        FindHit, Look, Query, Result, Snapshot, Status, Step, StepResult, WaitResult, WindowInfo,
    };

    /// A desktop with a clock of its own, in milliseconds. Time passes only
    /// while the watcher waits or naps, so how fast this machine is does not
    /// matter.
    struct ClockDesktop {
        now: Mutex<u64>,
        /// Looks at the state since time last passed.
        looks: AtomicUsize,
        /// When each change is made, in order.
        changes_at: Vec<u64>,
        /// The engine is stopped from this moment on.
        stopped_at: u64,
        /// The watcher is told to end at this moment.
        end_at: u64,
        stop: Arc<AtomicBool>,
        sent: Mutex<mpsc::UnboundedReceiver<Internal>>,
        /// What the watcher sent, and when.
        log: Mutex<Vec<(u64, String)>>,
    }

    impl ClockDesktop {
        fn collect(&self, now: u64) {
            while let Ok(message) = self.sent.lock().unwrap().try_recv() {
                let what = match message {
                    Internal::Watch(Watch::Changes(c)) => {
                        format!("changes {:?}", c.iter().map(|c| c.seq).collect::<Vec<_>>())
                    }
                    Internal::Watch(Watch::State(state, _)) => format!("state {state:?}"),
                    _ => "something else".to_string(),
                };
                self.log.lock().unwrap().push((now, what));
            }
        }

        fn pass(&self, ms: u64) {
            let mut now = self.now.lock().unwrap();
            self.collect(*now);
            *now += ms;
            if ms > 0 {
                self.looks.store(0, Ordering::SeqCst);
            }
            if *now >= self.end_at {
                self.stop.store(true, Ordering::SeqCst);
            }
        }
    }

    impl Desktop for ClockDesktop {
        fn status(&self) -> Status {
            let looks = self.looks.fetch_add(1, Ordering::SeqCst);
            assert!(looks < 3, "the watcher goes round without this clock");
            let mut status = FakeDesktop::new().status();
            if *self.now.lock().unwrap() >= self.stopped_at {
                status.state = RunState::Stopped;
            }
            status
        }

        fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
            let now = *self.now.lock().unwrap();
            let made = self.changes_at.iter().filter(|at| **at <= now).count() as u64;
            let new = (since + 1..=made).map(|seq| Change {
                seq,
                t_ms: self.changes_at[seq as usize - 1],
                window: 1,
                kind: ChangeKind::Note {
                    text: format!("note {seq}"),
                },
            });
            (new.collect(), made)
        }

        fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
            assert!(matches!(until, WaitUntil::AnyChange));
            assert!(timeout_ms > 0, "the watcher would spin");
            let now = *self.now.lock().unwrap();
            let waited_ms = match self.changes_at.get(since as usize) {
                Some(at) => at.saturating_sub(now).min(timeout_ms),
                None => timeout_ms,
            };
            self.pass(waited_ms);
            let (changes, seq) = self.changes_since(since);
            Ok(WaitResult {
                met: !changes.is_empty(),
                changes,
                seq,
                waited_ms,
            })
        }

        fn windows(&self) -> Result<Vec<WindowInfo>> {
            unreachable!()
        }
        fn see(&self, _: &WindowSel, _: &SeeOptions) -> Result<Snapshot> {
            unreachable!()
        }
        fn find(&self, _: &Query, _: usize) -> Result<Vec<FindHit>> {
            unreachable!()
        }
        fn act(&self, _: &[Step], _: bool) -> Vec<StepResult> {
            unreachable!()
        }
        fn look(&self, _: &LookTarget, _: u32) -> Result<Look> {
            unreachable!()
        }
        fn stop(&self, _: &str) {
            unreachable!()
        }
    }

    /// The pauses the watcher takes by design, to the millisecond. The numbers
    /// are written out and not taken from the constants, so that a constant
    /// that grows fails here.
    /// The stop here has no change beside it. One that has is noticed
    /// after the window of that change.
    #[test]
    fn the_watcher_sends_a_change_50_ms_after_it_is_made_and_a_stop_within_100_ms() {
        let (tx, rx) = mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let desktop = Arc::new(ClockDesktop {
            now: Mutex::new(0),
            looks: AtomicUsize::new(0),
            // Two in one window, one after a pause, one right after the
            // message before it, one after a wait that ran out.
            changes_at: vec![5, 35, 120, 171, 333],
            // Right after the look at the state that follows the last message.
            stopped_at: 384,
            end_at: 1_500,
            stop: stop.clone(),
            sent: Mutex::new(rx),
            log: Mutex::new(Vec::new()),
        });
        let clock = desktop.clone();
        watch_loop(desktop.clone(), tx, stop, 0, RunState::Ready, move |nap| {
            clock.pass(nap.as_millis() as u64)
        });
        let expected = [
            (55, "changes [1, 2]"),
            (170, "changes [3]"),
            (221, "changes [4]"),
            (383, "changes [5]"),
            (483, "state Stopped"),
        ];
        let log = desktop.log.lock().unwrap();
        let log: Vec<(u64, &str)> = log.iter().map(|(at, what)| (*at, what.as_str())).collect();
        assert_eq!(log, expected);
    }

    fn report() -> SessionReport {
        SessionReport {
            done: true,
            report: Some("Pressed Add.".into()),
            end: EndReason::GoalDone,
            error: None,
            timeline: vec![
                TimelineEntry {
                    t_ms: 3,
                    kind: TimelineKind::Ready,
                },
                TimelineEntry {
                    t_ms: 40,
                    kind: TimelineKind::ToolCall {
                        name: "act".into(),
                        steps: 1,
                    },
                },
                TimelineEntry {
                    t_ms: 61,
                    kind: TimelineKind::Events {
                        changes: 2,
                        lines: 2,
                        bytes: 120,
                    },
                },
            ],
            turns: vec![TurnMarks {
                start_ms: 10,
                speech_end_ms: Some(10),
                first_tool_call_ms: Some(12),
                action_done_ms: Some(45),
                first_audio_out_ms: None,
                first_text_out_ms: None,
                complete_ms: Some(70),
            }],
            bytes: ByteCounts {
                frames: 900,
                frames_sent: 1,
                event_text: 120,
                other_text: 300,
                tool_results: 80,
                ..ByteCounts::default()
            },
            elapsed_ms: 75,
            provider: "mock",
            model: "mock".into(),
            text_only: true,
            ready_ms: Some(3),
            tool_calls: 3,
            tools_refused: 0,
            results_dropped: 0,
            reconnects: 0,
            errors: 0,
        }
    }

    #[test]
    fn the_stats_block_is_compact_and_holds_no_report_text() {
        let block = report().stats_block();
        assert!(block.starts_with("--- pilot session stats"));
        assert!(block.ends_with("--- end ---"));
        assert!(block.contains("backend: mock  model: mock  mode: text"));
        assert!(block.contains("setup_accepted: true  ready_ms: 3"));
        assert!(block.contains("end: goal_done  done: true  elapsed_ms: 75"));
        assert!(block.contains(
            "turn 1: began_ms=10 speech_end=+0 first_tool_call=+2 action_done=+35 first_audio_out=- first_text_out=- complete=+60"
        ));
        assert!(block.contains(
            "bytes_sent: audio=0 frames=900 event_text=120 other_text=300 tool_results=80"
        ));
        assert!(block.contains("frames_sent: 1  frames_skipped: 0"));
        assert!(
            !block.contains("Pressed Add"),
            "the model's words are not statistics"
        );
        assert!(block.lines().count() <= 10);
    }

    #[test]
    fn timeline_lines_hold_counts_only() {
        let text = report().timeline_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "+     3 ms  ready: setup accepted");
        assert_eq!(lines[1], "+    40 ms  tool call act (1 steps)");
        assert_eq!(
            lines[2],
            "+    61 ms  event text sent: 2 changes in 2 lines (120 bytes)"
        );
    }

    #[test]
    fn a_report_without_setup_says_so() {
        let mut r = report();
        r.ready_ms = None;
        r.end = EndReason::BackendError;
        r.done = false;
        let block = r.stats_block();
        assert!(block.contains("setup_accepted: false  ready_ms: -"));
        assert!(block.contains("end: backend_error  done: false"));
    }
}
