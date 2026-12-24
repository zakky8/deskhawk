//! The session loop against the scripted backend and the fake desktop.
//! Nothing here opens a socket, a microphone or a speaker.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deskhawk_core::RunState;
use deskhawk_pilot::audio::AudioSink;
use deskhawk_pilot::backend::{BackendKind, Event, Outgoing, PilotConfig};
use deskhawk_pilot::fake::{FakeDesktop, ADD_REF, DONE_REF};
use deskhawk_pilot::mock::{press_model, Recorder, ScriptedBackend};
use deskhawk_pilot::planner::{Planner, ScriptedPlanner};
use deskhawk_pilot::render::{PlainRenderer, DIGEST_HEADER, EVENTS_HEADER, MARKS_HEADER};
use deskhawk_pilot::session::{
    self, Activity, EndReason, RecordingUi, RunOptions, SessionInput, SessionParts, SessionReport,
    UiKind,
};
use serde_json::json;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const WAIT: Duration = Duration::from_secs(5);

/// A speaker that plays nothing and remembers what it was asked to do.
#[derive(Default)]
struct TestSink {
    calls: Mutex<Vec<&'static str>>,
    samples: AtomicUsize,
    flushes: AtomicUsize,
    played_ms: AtomicU64,
}

impl AudioSink for TestSink {
    fn play(&self, pcm: &[i16], _hz: u32) {
        self.calls.lock().unwrap().push("play");
        self.samples.fetch_add(pcm.len(), Ordering::SeqCst);
    }

    fn flush(&self) -> u64 {
        self.calls.lock().unwrap().push("flush");
        self.flushes.fetch_add(1, Ordering::SeqCst);
        self.played_ms.load(Ordering::SeqCst)
    }
}

struct Harness {
    desktop: Arc<FakeDesktop>,
    ui: Arc<RecordingUi>,
    sink: Arc<TestSink>,
    rec: Recorder,
    input: mpsc::UnboundedSender<SessionInput>,
    task: JoinHandle<SessionReport>,
}

struct Setup {
    backend: ScriptedBackend,
    desktop: FakeDesktop,
    config: PilotConfig,
    options: RunOptions,
    planner: Option<Arc<dyn Planner>>,
}

impl Setup {
    fn new(backend: ScriptedBackend) -> Self {
        let mut config = PilotConfig::for_backend(BackendKind::Mock);
        config.text_only = true;
        Self {
            backend,
            desktop: FakeDesktop::new(),
            config,
            options: RunOptions {
                goal: None,
                max_duration: Some(Duration::from_secs(20)),
            },
            planner: None,
        }
    }

    fn start(self) -> Harness {
        let desktop = Arc::new(self.desktop);
        let ui = Arc::new(RecordingUi::new());
        let sink = Arc::new(TestSink::default());
        let (session, rec) = self.backend.start();
        let (input, input_rx) = mpsc::unbounded_channel();
        let parts = SessionParts {
            desktop: desktop.clone(),
            renderer: Arc::new(PlainRenderer),
            planner: self.planner,
            ui: ui.clone(),
            audio: sink.clone(),
        };
        let task = tokio::spawn(session::run(
            self.config,
            Box::new(session),
            parts,
            input_rx,
            self.options,
        ));
        Harness {
            desktop,
            ui,
            sink,
            rec,
            input,
            task,
        }
    }
}

impl Harness {
    async fn text(&self, needle: &'static str) -> String {
        let sent = self
            .rec
            .wait_for(move |m| is_text(m, needle), WAIT)
            .await
            .unwrap_or_else(|| panic!("no text containing {needle:?} was sent"));
        match sent.msg {
            Outgoing::Text { text, .. } => text,
            _ => unreachable!(),
        }
    }

    async fn ready(&self) {
        self.text(DIGEST_HEADER).await;
    }

    fn say(&self, text: &str) {
        self.input
            .send(SessionInput::PersonText(text.to_string()))
            .unwrap();
    }

    async fn result(&self, id: &'static str) -> (String, bool) {
        let sent = self
            .rec
            .wait_for(
                move |m| matches!(m, Outgoing::ToolResult { id: i, .. } if i == id),
                WAIT,
            )
            .await
            .unwrap_or_else(|| panic!("no result for call {id}"));
        match sent.msg {
            Outgoing::ToolResult { output, ok, .. } => (output, ok),
            _ => unreachable!(),
        }
    }

    async fn end(self) -> SessionReport {
        let _ = self.input.send(SessionInput::End);
        tokio::time::timeout(WAIT, self.task)
            .await
            .expect("the session ends")
            .expect("no panic")
    }
}

fn is_text(m: &Outgoing, needle: &str) -> bool {
    matches!(m, Outgoing::Text { text, .. } if text.contains(needle))
}

fn person_said(m: &Outgoing, words: &str) -> bool {
    matches!(m, Outgoing::Text { text, respond: true } if text == words)
}

fn call(id: &str, name: &str, args: serde_json::Value) -> Event {
    Event::ToolCall {
        id: id.to_string(),
        name: name.to_string(),
        args,
    }
}

fn count_texts(rec: &Recorder, needle: &str) -> usize {
    rec.count(|m| is_text(m, needle))
}

// ------------------------------------------------------------------ the goal

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_leads_to_a_tool_call_that_reaches_the_desktop_and_the_result_goes_back() {
    let mut setup = Setup::new(ScriptedBackend::new().reactor(press_model()));
    setup.options.goal = Some("press Add".to_string());
    let h = setup.start();
    let report = tokio::time::timeout(WAIT, h.task)
        .await
        .expect("the run ends")
        .unwrap();

    assert_eq!(report.end, EndReason::GoalDone);
    assert!(report.done);
    assert_eq!(report.report.as_deref(), Some("Pressed Add."));
    // the call reached the desktop
    assert_eq!(h.desktop.acted_refs(), vec![ADD_REF.to_string()]);
    assert_eq!(h.desktop.item_count(), 1);
    // the model was shown the scene, then given the goal
    let all = h.rec.all();
    let digest_at = all
        .iter()
        .position(|s| is_text(&s.msg, DIGEST_HEADER))
        .expect("a digest");
    let goal_at = all
        .iter()
        .position(|s| person_said(&s.msg, "press Add"))
        .expect("the goal");
    assert!(digest_at < goal_at);
    let digest = match &all[digest_at].msg {
        Outgoing::Text { text, respond } => {
            assert!(!respond, "a digest is context, not a request");
            text.clone()
        }
        _ => unreachable!(),
    };
    assert!(digest.contains("e2 button \"Add\""), "{digest}");
    // the results went back
    let results: Vec<(String, String, bool)> = all
        .iter()
        .filter_map(|s| match &s.msg {
            Outgoing::ToolResult {
                name, output, ok, ..
            } => Some((name.clone(), output.clone(), *ok)),
            _ => None,
        })
        .collect();
    assert_eq!(
        results.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        vec!["see", "find", "act", "say"]
    );
    assert!(
        results[0].1.contains("\"DeskHawk Fixture\""),
        "{}",
        results[0].1
    );
    assert!(
        results[1].1.contains("e2 button \"Add\""),
        "{}",
        results[1].1
    );
    assert!(results[2].1.contains("confirmed"), "{}", results[2].1);
    assert!(results.iter().all(|r| r.2));
    assert_eq!(h.ui.of(UiKind::Say), vec!["Pressed Add.".to_string()]);
    // the person was shown what the session did, in order
    assert_eq!(
        h.ui.activities(),
        vec![
            Activity::Listening,
            Activity::Thinking,
            Activity::Acting,
            Activity::Thinking,
            Activity::Stopped
        ]
    );
    // timing marks and counts were kept
    assert_eq!(report.tool_calls, 4);
    assert_eq!(report.turns.len(), 1);
    let turn = &report.turns[0];
    assert!(turn.speech_end_ms.is_some());
    assert!(turn.first_tool_call_ms.is_some());
    assert!(turn.action_done_ms.is_some());
    assert!(turn.first_tool_call_ms <= turn.action_done_ms);
    assert!(
        report.bytes.event_text > 0,
        "the press was seen as event text"
    );
    assert!(report.bytes.tool_results > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_record_of_a_run_holds_no_screen_text() {
    let mut setup = Setup::new(ScriptedBackend::new().reactor(press_model()));
    setup.options.goal = Some("press Add".to_string());
    let h = setup.start();
    let report = tokio::time::timeout(WAIT, h.task)
        .await
        .expect("the run ends")
        .unwrap();
    let record = format!("{}\n{}", report.timeline_text(), report.stats_block());
    for screen_text in ["Add", "Fixture", "Count", "Item", "Done", "press"] {
        assert!(
            !record.contains(screen_text),
            "{screen_text:?} leaked into:\n{record}"
        );
    }
    assert!(record.contains("tool call act (1 steps)"));
    assert!(record.contains("setup_accepted: true"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_with_no_answer_ends_at_the_timeout() {
    let mut setup = Setup::new(ScriptedBackend::new());
    setup.options = RunOptions {
        goal: Some("press Add".into()),
        max_duration: Some(Duration::from_millis(300)),
    };
    let h = setup.start();
    let report = tokio::time::timeout(WAIT, h.task)
        .await
        .expect("the run ends")
        .unwrap();
    assert_eq!(report.end, EndReason::Timeout);
    assert!(!report.done);
    assert_eq!(report.report, None);
    assert!(
        h.rec.count(|m| matches!(m, Outgoing::Close)) == 1,
        "the session closes the backend"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn say_done_without_a_goal_does_not_end_the_session() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "hello"))
        .emit(call("s1", "say", json!({"text": "Hi.", "done": true})))
        .emit(Event::TurnComplete);
    let h = Setup::new(backend).start();
    h.ready().await;
    h.say("hello");
    assert_eq!(h.result("s1").await, ("shown".to_string(), true));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!h.task.is_finished());
    let ui = h.ui.clone();
    let report = h.end().await;
    assert_eq!(report.end, EndReason::PersonEnded);
    assert_eq!(ui.of(UiKind::Say), vec!["Hi.".to_string()]);
    assert_eq!(report.turns.len(), 1);
    assert!(report.turns[0].complete_ms.is_some());
}

// ------------------------------------------------------------ event text

/// A change should be with the model within 150 ms: the 50 ms batch window and
/// 100 ms for the rest of the path. This test times the rest: from the change
/// until the watcher sees it, and from the end of the window until the message
/// is with the backend. The window is one sleep, which a busy machine can make
/// several times as long, so the whole path is held against a sleep of the same
/// length taken beside it: at most 100 ms more. The length the watcher asks for
/// has an exact test beside the watcher, in `src/session.rs`.
///
/// A busy machine only makes a sample longer, so one short sample is enough. A
/// watcher that polls makes one long only when the change comes soon after the
/// last look, so each change is made right after the message before it, and a
/// sample whose change came later than that does not count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_screen_change_can_reach_the_model_as_text_within_100_ms_and_the_batch_window() {
    const REST: Duration = Duration::from_millis(100);
    const SOON: Duration = Duration::from_millis(50);
    // Well inside the 20 s the session may last.
    const GIVE_UP: Duration = Duration::from_secs(10);
    let h = Setup::new(ScriptedBackend::new()).start();
    h.ready().await;

    let began = Instant::now();
    let mut took = Vec::new();
    let mut quick = false;
    let mut last_sent: Option<Instant> = None;
    for n in 10..50 {
        let needle = format!("note {n}");
        // A sleep as long as the window, beside it: what it costs here, now.
        let slept = tokio::task::spawn_blocking(|| {
            let began = Instant::now();
            std::thread::sleep(Duration::from_millis(50));
            began.elapsed()
        });
        let t0 = Instant::now();
        h.desktop.note(&needle);
        let soon = last_sent.is_some_and(|at| Instant::now().duration_since(at) < SOON);
        let sent = h
            .rec
            .wait_for(|m| is_text(m, &needle), WAIT)
            .await
            .expect("the change is sent");
        let whole = sent.at.duration_since(t0);
        let slept = slept.await.expect("the sleep ends");
        assert!(
            whole >= Duration::from_millis(45),
            "the 50 ms batch window was not kept: {whole:?}, before it {took:?}"
        );
        if soon {
            let (seen, read) = h.desktop.change_times();
            let read = read.expect("the watcher reads the timeline");
            // A watcher that did not wait for this change has no window to
            // leave out.
            let seen = seen.filter(|at| *at >= t0).unwrap_or(read);
            let rest = seen.duration_since(t0) + sent.at.duration_since(read);
            took.push((rest, whole, slept));
            quick = rest < REST && whole < slept + REST;
        }
        last_sent = Some(sent.at);
        match sent.msg {
            Outgoing::Text { text, respond } => {
                assert!(text.starts_with(EVENTS_HEADER), "{text}");
                assert!(!respond, "event text is context, not a request");
                assert!(text.contains(&format!("note \"{needle}\"")), "{text}");
            }
            _ => unreachable!(),
        }
        if quick || began.elapsed() > GIVE_UP {
            break;
        }
    }
    assert!(!took.is_empty(), "the machine is too slow to measure");
    assert!(
        quick,
        "no change was sent within 100 ms and the batch window; without the window, whole, and a 50 ms sleep: {took:?}"
    );
    h.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changes_close_together_go_as_one_message() {
    let h = Setup::new(ScriptedBackend::new()).start();
    h.ready().await;
    h.desktop.note("first of two");
    h.desktop.note("second of two");
    let text = h.text("second of two").await;
    assert!(text.contains("first of two"), "{text}");
    assert_eq!(text.lines().count(), 3, "header and two lines: {text}");
    assert_eq!(count_texts(&h.rec, EVENTS_HEADER), 1);
    h.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn more_than_twenty_changes_become_a_count_and_the_twenty_most_recent() {
    let h = Setup::new(ScriptedBackend::new()).start();
    h.ready().await;
    h.desktop.burst(30);
    let text = h.text("burst 30").await;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], EVENTS_HEADER);
    assert_eq!(lines[1], "30 changes; the 20 most recent:");
    assert_eq!(lines.len(), 22, "{text}");
    assert!(lines[2].contains("burst 11"), "{}", lines[2]);
    assert!(!text.contains("\"burst 10\""));
    let report = h.end().await;
    assert!(report
        .timeline_text()
        .contains("event text sent: 30 changes in 20 lines"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_focus_change_sends_a_digest_of_the_new_window() {
    let h = Setup::new(ScriptedBackend::new()).start();
    h.ready().await;
    assert_eq!(count_texts(&h.rec, DIGEST_HEADER), 1);
    h.desktop.open_dialog("Confirm delete");
    let digest = h
        .rec
        .wait_for(
            |m| is_text(m, DIGEST_HEADER) && is_text(m, "Confirm delete"),
            WAIT,
        )
        .await
        .expect("a digest of the dialog");
    let Outgoing::Text { text, respond } = digest.msg else {
        unreachable!()
    };
    assert!(!respond);
    assert!(text.contains("button \"OK\""), "{text}");
    assert!(text.contains("button \"Cancel\""), "{text}");
    assert!(
        !text.contains("button \"Add\""),
        "only the focused window: {text}"
    );
    assert!(text.lines().count() <= 62);
    // the open and the focus change also went as event lines
    let events = h.text("window focused \"Confirm delete\"").await;
    assert!(events.contains("window opened \"Confirm delete\""));
    h.end().await;
}

// ------------------------------------------------------------------ frames

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mark_number_from_the_latest_frame_is_mapped_to_its_ref() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "press mark one"))
        .emit(call(
            "m1",
            "act",
            json!({"steps": [{"op": "invoke", "target": 1}]}),
        ))
        .wait_for(|m| person_said(m, "press mark nine"))
        .emit(call(
            "m9",
            "act",
            json!({"steps": [{"op": "invoke", "target": "9"}]}),
        ));
    let h = Setup::new(backend).start();
    h.ready().await;

    // the frame, then its marks as text: number, ref, rectangle
    let frame = h
        .rec
        .wait_for(|m| matches!(m, Outgoing::Image { .. }), WAIT)
        .await
        .expect("a frame");
    let Outgoing::Image { mime, data } = &frame.msg else {
        unreachable!()
    };
    assert_eq!(mime, "image/jpeg");
    assert_eq!(&data[..2], &[0xFF, 0xD8], "a JPEG");
    let marks = h.text(MARKS_HEADER).await;
    let lines: Vec<&str> = marks.lines().collect();
    assert_eq!(lines.len(), 3, "{marks}");
    assert!(
        lines[1].starts_with(&format!("1 {ADD_REF} [")),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with(&format!("2 {DONE_REF} [")),
        "{}",
        lines[2]
    );
    assert_eq!(h.desktop.look_calls(), 0, "marks come from look_marked");

    // the model names mark 1; the desktop is given the ref behind it
    h.say("press mark one");
    let (output, ok) = h.result("m1").await;
    assert!(ok, "{output}");
    assert_eq!(h.desktop.acted_refs(), vec![ADD_REF.to_string()]);

    // a number that is not on the latest frame: an error that says to look again
    h.say("press mark nine");
    let (output, ok) = h.result("m9").await;
    assert!(!ok);
    assert!(output.contains("look again"), "{output}");
    assert_eq!(h.desktop.act_calls(), 1, "nothing ran for the unknown mark");
    h.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_marks_the_session_falls_back_to_look_and_remembers() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "press mark one"))
        .emit(call(
            "m1",
            "act",
            json!({"steps": [{"op": "invoke", "target": 1}]}),
        ));
    let mut setup = Setup::new(backend);
    setup.desktop = FakeDesktop::without_marks();
    let h = setup.start();
    h.ready().await;

    let first = h
        .rec
        .wait_for(|m| matches!(m, Outgoing::Image { .. }), WAIT)
        .await
        .expect("a frame");
    assert_eq!(h.desktop.marked_look_calls(), 1);
    assert_eq!(h.desktop.look_calls(), 1);

    // a mark number cannot be used: no frame carried marks
    h.say("press mark one");
    let (output, ok) = h.result("m1").await;
    assert!(!ok);
    assert!(output.contains("no frame with marks"), "{output}");
    assert_eq!(h.desktop.act_calls(), 0);

    // the scene changes; the next frame comes no sooner than a second later
    h.desktop.open_dialog("Second scene");
    let first_at = first.at;
    let deadline = Instant::now() + WAIT;
    while h.rec.count(|m| matches!(m, Outgoing::Image { .. })) < 2 {
        assert!(Instant::now() < deadline, "no second frame");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let images: Vec<Instant> = h
        .rec
        .all()
        .into_iter()
        .filter(|s| matches!(s.msg, Outgoing::Image { .. }))
        .map(|s| s.at)
        .collect();
    assert!(
        images[1].duration_since(first_at) >= Duration::from_millis(950),
        "more than one frame a second"
    );
    assert_eq!(
        h.desktop.marked_look_calls(),
        1,
        "look_marked is not asked again"
    );
    assert_eq!(h.desktop.look_calls(), 2);
    assert_eq!(count_texts(&h.rec, MARKS_HEADER), 0);
    h.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_with_the_same_picture_is_skipped() {
    let h = Setup::new(ScriptedBackend::new()).start();
    h.ready().await;
    h.rec
        .wait_for(|m| matches!(m, Outgoing::Image { .. }), WAIT)
        .await
        .expect("a frame");
    // a change that does not alter the picture
    h.desktop.note("nothing to see");
    tokio::time::sleep(Duration::from_millis(1400)).await;
    let rec = h.rec.clone();
    let report = h.end().await;
    assert_eq!(rec.count(|m| matches!(m, Outgoing::Image { .. })), 1);
    assert_eq!(report.bytes.frames_sent, 1);
    assert!(report.bytes.frames_skipped >= 1, "{:?}", report.bytes);
    assert!(report.bytes.frames > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_frames_are_sent_when_the_rate_is_zero() {
    let mut setup = Setup::new(ScriptedBackend::new());
    setup.config.frames_per_second = 0.0;
    let h = setup.start();
    h.ready().await;
    tokio::time::sleep(Duration::from_millis(350)).await;
    let (rec, desktop) = (h.rec.clone(), h.desktop.clone());
    h.end().await;
    assert_eq!(rec.count(|m| matches!(m, Outgoing::Image { .. })), 0);
    assert_eq!(desktop.marked_look_calls() + desktop.look_calls(), 0);
}

// ------------------------------------------------------------------- tools

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_position_is_refused_and_never_reaches_the_desktop() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "click there"))
        .emit(call("p1", "act", json!({"steps": [{"op": "click", "x": 120, "y": 96}]})))
        .emit(call("p2", "act", json!({"steps": [{"op": "invoke", "target": "e2"}, {"op": "click", "target": "120,96"}]})));
    let h = Setup::new(backend).start();
    h.ready().await;
    h.say("click there");
    for id in ["p1", "p2"] {
        let (output, ok) = h.result(id).await;
        assert!(!ok);
        assert!(output.contains("positions are not accepted"), "{output}");
    }
    assert_eq!(
        h.desktop.act_calls(),
        0,
        "a call with a position is refused whole"
    );
    let report = h.end().await;
    assert_eq!(report.tools_refused, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn find_and_see_answer_with_compact_text() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "look around"))
        .emit(call("f1", "find", json!({"query": "done"})))
        .emit(call("s1", "see", json!({"window": "*"})))
        .emit(call("s2", "see", json!({})))
        .emit(call("x1", "open_the_pod_bay_doors", json!({})));
    let h = Setup::new(backend).start();
    h.ready().await;
    h.say("look around");
    let (found, ok) = h.result("f1").await;
    assert!(ok);
    assert!(
        found.contains(&format!("{DONE_REF} checkbox \"Done\"")),
        "{found}"
    );
    let (windows, ok) = h.result("s1").await;
    assert!(ok);
    assert!(
        windows.starts_with("window 0x10 \"DeskHawk Fixture\""),
        "{windows}"
    );
    let (scene, ok) = h.result("s2").await;
    assert!(ok);
    assert!(scene.contains("e2 button \"Add\""), "{scene}");
    let (unknown, ok) = h.result("x1").await;
    assert!(!ok);
    assert!(
        unknown.contains("the tools are act, find, see, say, ask_planner"),
        "{unknown}"
    );
    h.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_planner_is_asked_with_the_scene_as_context() {
    let planner = Arc::new(ScriptedPlanner::new("Use the Add button."));
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "think"))
        .emit(call(
            "q1",
            "ask_planner",
            json!({"question": "How do I add an item?"}),
        ));
    let mut setup = Setup::new(backend);
    setup.planner = Some(planner.clone());
    let h = setup.start();
    h.ready().await;
    h.say("think");
    assert_eq!(
        h.result("q1").await,
        ("Use the Add button.".to_string(), true)
    );
    let asked = planner.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, "How do I add an item?");
    assert!(asked[0].1.starts_with(DIGEST_HEADER), "{}", asked[0].1);
    h.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_planner_the_model_is_told_so() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "think"))
        .emit(call("q1", "ask_planner", json!({"question": "How?"})));
    let h = Setup::new(backend).start();
    h.ready().await;
    h.say("think");
    let (output, ok) = h.result("q1").await;
    assert!(!ok);
    assert!(output.contains("no planner is set up"), "{output}");
    h.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_call_gets_no_result() {
    let planner =
        Arc::new(ScriptedPlanner::new("late answer").with_delay(Duration::from_millis(300)));
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "think"))
        .emit(call("q1", "ask_planner", json!({"question": "How?"})))
        .sleep_ms(50)
        .emit(Event::ToolCallCancelled {
            ids: vec!["q1".to_string(), "never-made".to_string()],
        });
    let mut setup = Setup::new(backend);
    setup.planner = Some(planner);
    let h = setup.start();
    h.ready().await;
    h.say("think");
    tokio::time::sleep(Duration::from_millis(600)).await;
    let rec = h.rec.clone();
    let report = h.end().await;
    assert_eq!(rec.count(|m| matches!(m, Outgoing::ToolResult { .. })), 0);
    assert_eq!(report.results_dropped, 1);
    assert!(report
        .timeline_text()
        .contains("1 tool calls cancelled by the model"));
}

// -------------------------------------------------------------------- stop

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_engine_blocks_actions_until_it_runs_again() {
    let act = || json!({"steps": [{"op": "invoke", "target": ADD_REF}]});
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "go"))
        .emit(call("a1", "act", act()))
        .wait_for(|m| person_said(m, "go again"))
        .emit(call("a2", "act", act()))
        .wait_for(|m| person_said(m, "and again"))
        .emit(call("a3", "act", act()));
    let h = Setup::new(backend).start();
    h.ready().await;

    // The person presses the stop key, and the model acts before anyone has
    // noticed: the call must not reach the desktop.
    h.desktop.set_run_state(RunState::Stopped, Some("stop key"));
    h.say("go");
    let (output, ok) = h.result("a1").await;
    assert!(!ok);
    assert!(output.contains("refused, nothing ran"), "{output}");
    assert!(output.contains("engine stopped (stop key)"), "{output}");
    assert_eq!(h.desktop.act_calls(), 0);

    // The model is told in one line, and the person is shown it.
    let line = h.text("engine stopped (stop key)").await;
    assert_eq!(line.lines().count(), 1, "{line}");
    assert!(line.contains("Only the person at the PC can resume"));
    assert!(h
        .ui
        .of(UiKind::Notice)
        .iter()
        .any(|n| n.contains("engine stopped (stop key)")));

    // Still stopped: still nothing runs, and the line is not repeated.
    h.say("go again");
    let (_, ok) = h.result("a2").await;
    assert!(!ok);
    assert_eq!(h.desktop.act_calls(), 0);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        h.rec.count(|m| matches!(m, Outgoing::Text { text, respond: false } if text.starts_with("engine stopped"))),
        1
    );

    // Only the test's hand resumes it (the person, in real life). The pilot
    // is told, and actions run again.
    h.desktop.set_run_state(RunState::Ready, None);
    h.text("engine running again").await;
    h.say("and again");
    let (output, ok) = h.result("a3").await;
    assert!(ok, "{output}");
    assert_eq!(h.desktop.act_calls(), 1);
    assert_eq!(h.desktop.item_count(), 1);
    let report = h.end().await;
    let timeline = report.timeline_text();
    assert!(timeline.contains("engine stopped"));
    assert!(timeline.contains("engine ready"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_engine_is_told_to_the_model_too() {
    let h = Setup::new(ScriptedBackend::new()).start();
    h.ready().await;
    h.desktop.set_run_state(RunState::Paused, None);
    let line = h.text("engine paused").await;
    assert!(
        line.contains("the person is using the mouse or keyboard"),
        "{line}"
    );
    h.end().await;
}

// ------------------------------------------------------------------- audio

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interruption_empties_playback_at_once() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "talk"))
        .emit(Event::AudioOut(vec![0i16; 24_000]))
        .emit(Event::TextOut("Let me tell you a long".into()))
        .sleep_ms(30)
        .emit(Event::Interrupted);
    let mut setup = Setup::new(backend);
    setup.config.text_only = false;
    let h = setup.start();
    h.sink.played_ms.store(420, Ordering::SeqCst);
    h.ready().await;
    h.say("talk");
    let stopped = h
        .rec
        .wait_for(|m| matches!(m, Outgoing::PlaybackStopped { .. }), WAIT)
        .await
        .expect("the backend is told where playback stopped");
    assert_eq!(stopped.msg, Outgoing::PlaybackStopped { played_ms: 420 });
    assert_eq!(h.sink.samples.load(Ordering::SeqCst), 24_000);
    assert_eq!(*h.sink.calls.lock().unwrap(), vec!["play", "flush"]);
    assert_eq!(
        h.ui.of(UiKind::Model),
        vec!["Let me tell you a long".to_string()]
    );
    let report = h.end().await;
    assert!(report
        .timeline_text()
        .contains("interrupted: playback emptied after 420 ms"));
    assert_eq!(report.bytes.audio_out, 48_000);
    assert!(report.turns[0].first_audio_out_ms.is_some());
    assert!(report.turns[0].first_text_out_ms.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn half_duplex_keeps_the_microphone_shut_while_the_model_speaks() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "talk"))
        .emit(Event::AudioOut(vec![0i16; 48_000])) // two seconds
        .wait_for(|m| person_said(m, "cut"))
        .emit(Event::Interrupted);
    let mut setup = Setup::new(backend);
    setup.config.text_only = false;
    let h = setup.start();
    h.ready().await;
    let mic = |h: &Harness| h.input.send(SessionInput::Mic(vec![7i16; 320])).unwrap();
    let sent_audio = |h: &Harness| h.rec.count(|m| matches!(m, Outgoing::Audio(_)));

    // nothing is playing: the microphone goes through
    mic(&h);
    h.rec
        .wait_for(|m| matches!(m, Outgoing::Audio(_)), WAIT)
        .await
        .expect("audio is sent");
    assert_eq!(sent_audio(&h), 1);

    // the model speaks: the microphone is shut
    h.say("talk");
    let deadline = Instant::now() + WAIT;
    while h.sink.samples.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    mic(&h);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        sent_audio(&h),
        1,
        "no microphone audio while the model's voice plays"
    );

    // playback is cut: still shut for 200 ms, then open
    h.say("cut");
    h.rec
        .wait_for(|m| matches!(m, Outgoing::PlaybackStopped { .. }), WAIT)
        .await
        .expect("cut");
    mic(&h);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(sent_audio(&h), 1, "the hold after the model's voice");
    tokio::time::sleep(Duration::from_millis(250)).await;
    mic(&h);
    let deadline = Instant::now() + WAIT;
    while sent_audio(&h) < 2 {
        assert!(
            Instant::now() < deadline,
            "the microphone never opened again"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let report = h.end().await;
    assert_eq!(report.bytes.audio_in, 2 * 320 * 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_duplex_sends_the_microphone_while_the_model_speaks() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "talk"))
        .emit(Event::AudioOut(vec![0i16; 48_000]));
    let mut setup = Setup::new(backend);
    setup.config.text_only = false;
    setup.config.full_duplex = true;
    let h = setup.start();
    h.ready().await;
    h.say("talk");
    let deadline = Instant::now() + WAIT;
    while h.sink.samples.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    h.input.send(SessionInput::Mic(vec![7i16; 320])).unwrap();
    h.rec
        .wait_for(|m| matches!(m, Outgoing::Audio(_)), WAIT)
        .await
        .expect("audio is sent");
    h.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_mode_plays_nothing_and_sends_no_microphone() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "talk"))
        .emit(Event::AudioOut(vec![0i16; 2400]))
        .emit(Event::TextOut("Hello.".into()))
        .emit(Event::TurnComplete);
    let h = Setup::new(backend).start(); // text_only
    h.ready().await;
    h.say("talk");
    h.input.send(SessionInput::Mic(vec![7i16; 320])).unwrap();
    let deadline = Instant::now() + WAIT;
    while h.ui.of(UiKind::Model).is_empty() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        h.sink.samples.load(Ordering::SeqCst),
        0,
        "no playback in text mode"
    );
    assert_eq!(h.rec.count(|m| matches!(m, Outgoing::Audio(_))), 0);
    assert_eq!(h.ui.of(UiKind::Model), vec!["Hello.".to_string()]);
    h.end().await;
}

// -------------------------------------------------------------- connection

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backend_that_fails_ends_the_session_with_its_error() {
    let backend = ScriptedBackend::new()
        .manual_ready()
        .emit(Event::Error("mock: could not connect (HTTP 401)".into()))
        .emit(Event::Closed);
    let h = Setup::new(backend).start();
    let ui = h.ui.clone();
    let report = tokio::time::timeout(WAIT, h.task)
        .await
        .expect("the run ends")
        .unwrap();
    assert_eq!(report.end, EndReason::BackendError);
    assert_eq!(
        report.error.as_deref(),
        Some("mock: could not connect (HTTP 401)")
    );
    assert_eq!(report.ready_ms, None);
    assert!(report.stats_block().contains("setup_accepted: false"));
    assert_eq!(
        ui.of(UiKind::Notice),
        vec!["mock: could not connect (HTTP 401)".to_string()]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_reconnect_the_scene_and_the_goal_are_sent_again() {
    let backend = ScriptedBackend::new()
        .wait_for(|m| person_said(m, "tidy the list"))
        .emit(Event::Error(
            "mock: connection lost (reset); reconnecting once".into(),
        ))
        .emit(Event::Reconnected);
    let mut setup = Setup::new(backend);
    setup.options.goal = Some("tidy the list".to_string());
    let h = setup.start();
    let again = h
        .text("The connection was restored. The goal is still: tidy the list")
        .await;
    assert!(!again.is_empty());
    assert_eq!(count_texts(&h.rec, DIGEST_HEADER), 2);
    let report = h.end().await;
    assert_eq!(report.reconnects, 1);
    assert_eq!(report.errors, 1);
    assert_eq!(report.end, EndReason::PersonEnded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_about_to_be_closed_by_the_provider_is_shown_to_the_person() {
    let backend = ScriptedBackend::new().emit(Event::SessionEndingSoon {
        time_left_ms: Some(50_000),
    });
    let h = Setup::new(backend).start();
    h.ready().await;
    let deadline = Instant::now() + WAIT;
    while h.ui.of(UiKind::Notice).is_empty() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        h.ui.of(UiKind::Notice),
        vec!["the provider will close this session in about 50 s".to_string()]
    );
    h.end().await;
}
