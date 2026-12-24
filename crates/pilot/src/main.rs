//! `deskhawk-pilot`: a realtime model that sees the desktop and acts on it
//! through the engine.
//!
//! By default the desktop is the real one: the engine host of the
//! `deskhawk` program that sits next to this one, started on demand. With
//! `--desktop fake` it is a small in-memory scene instead, and no real
//! window is read or touched. With `--backend mock` nothing leaves the
//! machine. With a real backend the key is read from the environment, never
//! printed, and the person is asked for consent before the first session
//! with that provider, before anything connects.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use deskhawk_core::Desktop;
use deskhawk_overlay::{Overlay, State};
use deskhawk_pilot::audio::{AudioSink, NullSink};
use deskhawk_pilot::backend::{connect, BackendKind, ConnectOptions, PilotConfig, RealtimeSession};
use deskhawk_pilot::consent::{self, Input, Scope};
use deskhawk_pilot::fake::FakeDesktop;
use deskhawk_pilot::mock::{press_model, ScriptedBackend};
use deskhawk_pilot::planner::{self, Planner, ScriptedPlanner};
use deskhawk_pilot::pointer::{HostPointer, Pointer, PointerDesktop};
use deskhawk_pilot::session::{
    self, Activity, EndReason, PersonUi, RunOptions, SessionInput, SessionParts,
};
use deskhawk_pilot::Secret;
use tokio::sync::mpsc;

const USAGE: &str = "\
usage: deskhawk-pilot --backend google|openai|mock [--text] [--goal \"...\"] [--timeout-s N]
                       [--model ID] [--full-duplex] [--desktop real|fake] [--client NAME]
                       [--no-overlay]

  --backend     google: Google Live API (key in GEMINI_API_KEY or GOOGLE_API_KEY).
                openai: OpenAI Realtime API (key in OPENAI_API_KEY).
                mock: a scripted model inside this program, no network. It acts only
                in the window titled \"DeskHawk Fixture\" (deskhawk-fixture).
  --text        no microphone and no speaker: you type, the model's words are printed.
  --goal        give the model this goal and stop when it reports that it is done.
  --timeout-s   stop after this many seconds (default 60 with --goal, none without).
  --model       a model id other than the backend's default.
  --full-duplex keep the microphone open while the model speaks. Headphones only:
                there is no echo cancelling.
  --desktop     real (the default): this PC, through the engine of the deskhawk
                program next to this one. fake: a made-up window inside this
                program; no real window is read or touched.
  --client      the name the engine keeps this session's changes under (default pilot).
  --no-overlay  do not show the pilot's pointer and status pill. The pilot shows
                no pointer of its own while the engine host shows one (see
                \"presence\" in `deskhawk status`).
  --version     print the version and exit (also -V).

In a session without --goal, type a line to send it and `quit` to end.

Exit codes: 0 the goal was reported done, or you ended the session; 1 the
session failed (no connection, an error, the time ran out); 2 bad usage, no
API key, or no deskhawk program next to this one; 3 consent was not given
(it is asked only of a person at a terminal, never read from a pipe).";

/// How long a goal run may take unless `--timeout-s` says otherwise.
const DEFAULT_GOAL_TIMEOUT_S: u64 = 60;
/// The name the engine counts this program's changes under by default.
const DEFAULT_CLIENT: &str = "pilot";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopKind {
    Real,
    Fake,
}

struct Args {
    backend: BackendKind,
    text: bool,
    goal: Option<String>,
    timeout_s: Option<u64>,
    model: Option<String>,
    full_duplex: bool,
    desktop: DesktopKind,
    client: String,
    overlay: bool,
}

/// A client name is 1 to 64 letters, digits, dots, dashes or underscores.
fn valid_client(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut backend = None;
    let mut text = false;
    let mut goal = None;
    let mut timeout_s = None;
    let mut model = None;
    let mut full_duplex = false;
    let mut desktop = DesktopKind::Real;
    let mut client = DEFAULT_CLIENT.to_string();
    let mut overlay = true;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        // `--fake` in the place of a value means that the value was forgotten:
        // taken as the value, it would leave the pilot on the real desktop.
        let mut value = |name: &str| match it.next().map(String::as_str) {
            None => Err(format!("{name} needs a value")),
            Some("--fake") => Err(format!(
                "{name} needs a value, not --fake; the pretend desktop is --desktop fake"
            )),
            Some(v) => Ok(v.to_string()),
        };
        match arg.as_str() {
            "--backend" => {
                let v = value("--backend")?;
                backend =
                    Some(BackendKind::parse(&v).ok_or_else(|| {
                        format!("unknown backend {v:?}: use google, openai or mock")
                    })?);
            }
            "--text" => text = true,
            "--goal" => goal = Some(value("--goal")?),
            "--timeout-s" => {
                let v = value("--timeout-s")?;
                let n: u64 = v
                    .parse()
                    .map_err(|_| format!("--timeout-s needs a whole number, not {v:?}"))?;
                timeout_s = Some(n.max(1));
            }
            "--model" => model = Some(value("--model")?),
            "--full-duplex" => full_duplex = true,
            "--desktop" => {
                desktop = match value("--desktop")?.as_str() {
                    "real" => DesktopKind::Real,
                    "fake" => DesktopKind::Fake,
                    other => return Err(format!("unknown desktop {other:?}: use real or fake")),
                };
            }
            "--client" => {
                let v = value("--client")?;
                if !valid_client(&v) {
                    return Err(
                        "--client: a name is 1 to 64 letters, digits, dots, dashes or underscores"
                            .into(),
                    );
                }
                client = v;
            }
            "--no-overlay" => overlay = false,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let backend = backend.ok_or("--backend is required")?;
    Ok(Args {
        backend,
        text,
        goal,
        timeout_s,
        model,
        full_duplex,
        desktop,
        client,
        overlay,
    })
}

/// Is `--version` or `-V` among the arguments, as an option and not as the
/// value of one?
fn asks_version(args: &[String]) -> bool {
    const TAKES_VALUE: [&str; 6] = [
        "--backend",
        "--goal",
        "--timeout-s",
        "--model",
        "--desktop",
        "--client",
    ];
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--version" || arg == "-V" {
            return true;
        }
        if TAKES_VALUE.contains(&arg.as_str()) {
            it.next();
        }
    }
    false
}

/// What `--version` prints, as `deskhawk --version` does.
fn version_line() -> String {
    format!("deskhawk-pilot {}", env!("CARGO_PKG_VERSION"))
}

fn out(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
}

fn err(line: &str) {
    let _ = writeln!(io::stderr(), "{line}");
}

/// The overlay's pill state and text for what the session is doing. The
/// pill has no state of its own for speech.
fn pill(activity: Activity) -> (State, &'static str) {
    match activity {
        Activity::Listening => (State::Listening, ""),
        Activity::Thinking => (State::Thinking, ""),
        Activity::Acting => (State::Acting, ""),
        Activity::Speaking => (State::Thinking, "Speaking"),
        Activity::Paused => (State::Paused, ""),
        Activity::Stopped => (State::Stopped, ""),
    }
}

/// The overlay as the pointer of [`PointerDesktop`].
struct OverlayPointer(Arc<Overlay>);

impl Pointer for OverlayPointer {
    fn point_to(&self, x: i32, y: i32) {
        self.0.pointer_to(x, y);
    }

    fn press(&self) {
        self.0.pointer_click();
    }

    fn hide(&self) {
        self.0.pointer_hide();
    }
}

/// Prints the session to the terminal: the model's words on stdout, the
/// pilot's own notices on stderr. With an overlay, the pill shows what the
/// session is doing.
struct ConsoleUi {
    /// The model's words are streaming and the line is not ended yet.
    mid_line: Mutex<bool>,
    overlay: Option<Arc<Overlay>>,
}

impl ConsoleUi {
    fn end_line(&self) {
        let mut mid = self.mid_line.lock().unwrap_or_else(|e| e.into_inner());
        if *mid {
            let _ = writeln!(io::stdout());
            *mid = false;
        }
    }
}

impl PersonUi for ConsoleUi {
    fn say(&self, text: &str) {
        self.end_line();
        out(&format!("pilot says: {text}"));
    }

    fn model_text(&self, text: &str) {
        let mut mid = self.mid_line.lock().unwrap_or_else(|e| e.into_inner());
        let mut stdout = io::stdout();
        if !*mid {
            let _ = write!(stdout, "model: ");
            *mid = true;
        }
        let _ = write!(stdout, "{text}");
        let _ = stdout.flush();
    }

    fn heard(&self, text: &str) {
        self.end_line();
        out(&format!("heard: {text}"));
    }

    fn notice(&self, text: &str) {
        self.end_line();
        err(&format!("[pilot] {text}"));
    }

    fn activity(&self, activity: Activity) {
        if let Some(overlay) = &self.overlay {
            let (state, text) = pill(activity);
            overlay.status(state, text);
        }
    }
}

/// Read typed lines and hand them to the session. `quit` or the end of the
/// input ends the session.
fn read_lines(tx: mpsc::UnboundedSender<SessionInput>) {
    let spawned = std::thread::Builder::new()
        .name("pilot-stdin".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                let line = line.trim().to_string();
                if line.eq_ignore_ascii_case("quit") || line.eq_ignore_ascii_case("/quit") {
                    break;
                }
                if !line.is_empty() && tx.send(SessionInput::PersonText(line)).is_err() {
                    return;
                }
            }
            let _ = tx.send(SessionInput::End);
        });
    if spawned.is_err() {
        err("[pilot] could not read from the terminal");
    }
}

/// The devices of a voice session. Kept alive until the session ends.
#[cfg(feature = "audio")]
type Devices = deskhawk_pilot::audio::AudioDevices;
/// A build without audio never has devices.
#[cfg(not(feature = "audio"))]
type Devices = std::convert::Infallible;

#[cfg(feature = "audio")]
fn open_audio(
    mic_hz: u32,
    tx: mpsc::UnboundedSender<SessionInput>,
) -> Result<(Arc<dyn AudioSink>, Option<Devices>), String> {
    let devices = deskhawk_pilot::audio::open_devices(mic_hz, move |chunk| {
        let _ = tx.send(SessionInput::Mic(chunk));
    })?;
    let sink: Arc<dyn AudioSink> = devices.sink();
    Ok((sink, Some(devices)))
}

#[cfg(not(feature = "audio"))]
fn open_audio(
    _mic_hz: u32,
    _tx: mpsc::UnboundedSender<SessionInput>,
) -> Result<(Arc<dyn AudioSink>, Option<Devices>), String> {
    Err("this build has no audio support; run with --text".to_string())
}

/// The `deskhawk` program next to this one, whose `serve` is the engine host.
fn engine_program() -> Option<PathBuf> {
    let this = std::env::current_exe().ok()?;
    let program = this.with_file_name(format!("deskhawk{}", std::env::consts::EXE_SUFFIX));
    program.is_file().then_some(program)
}

/// Connect to the engine host; `program` is started as the host when none
/// is running.
fn connect_engine(
    client: &str,
    program: PathBuf,
) -> Result<deskhawk::remote::RemoteDesktop, String> {
    deskhawk::remote::RemoteDesktop::connect(client, Some(program)).map_err(|e| e.message)
}

/// What the program prints about the desktop after a run: counts only.
fn desktop_line(desktop: &PointerDesktop, fake: Option<&FakeDesktop>) -> String {
    match fake {
        Some(fake) => format!(
            "fake desktop: {} act calls, {} steps run, {} items in the list",
            fake.act_calls(),
            fake.steps_run(),
            fake.item_count()
        ),
        None => format!(
            "engine: {} act calls, {} steps",
            desktop.act_calls(),
            desktop.steps_run()
        ),
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if asks_version(&raw) {
        out(&version_line());
        return ExitCode::SUCCESS;
    }
    if raw.is_empty() || raw.iter().any(|a| a == "--help" || a == "-h") {
        out(USAGE);
        return if raw.is_empty() {
            ExitCode::from(2)
        } else {
            ExitCode::SUCCESS
        };
    }
    let args = match parse_args(&raw) {
        Ok(a) => a,
        Err(e) => {
            err(&format!("deskhawk-pilot: {e}\n\n{USAGE}"));
            return ExitCode::from(2);
        }
    };

    let mut config = PilotConfig::for_backend(args.backend);
    config.text_only = args.text;
    config.full_duplex = args.full_duplex;
    if let Some(model) = &args.model {
        config.model = model.clone();
    }

    // The key comes from the environment and goes nowhere but the connection.
    let key = args
        .backend
        .key_vars()
        .iter()
        .find_map(|var| Secret::from_env(var));
    if args.backend != BackendKind::Mock && key.is_none() {
        err(&format!(
            "deskhawk-pilot: no API key. Set {} in the environment and run again.",
            args.backend.key_vars().join(" or ")
        ));
        return ExitCode::from(2);
    }

    let engine = match args.desktop {
        DesktopKind::Fake => None,
        DesktopKind::Real => match engine_program() {
            Some(program) => Some(program),
            None => {
                err("deskhawk-pilot: the deskhawk program is not next to this one, so there is no engine to use (or run with --desktop fake).");
                return ExitCode::from(2);
            }
        },
    };

    // Asked before anything connects: the engine, the provider, the planner.
    // The question names every provider that would receive data.
    let scope = Scope {
        backend: args.backend,
        planner: match args.backend {
            BackendKind::Mock => None,
            _ => planner::choice_from_env(),
        },
        input: Input::for_session(config.text_only),
    };
    let consent = match consent::ensure_at_terminal(
        deskhawk::state_dir().as_deref(),
        scope,
        config.model_id(),
    ) {
        Ok(consent) => consent,
        Err(refusal) => {
            err(&format!("deskhawk-pilot: {refusal}"));
            return ExitCode::from(3);
        }
    };
    let planner: Option<Arc<dyn Planner>> = match args.backend {
        BackendKind::Mock => Some(Arc::new(ScriptedPlanner::new(
            "No plan is needed for this.",
        ))),
        _ => planner::from_consent(&consent).map(Arc::from),
    };

    let mut host = None;
    let (inner, fake): (Arc<dyn Desktop>, Option<Arc<FakeDesktop>>) = match engine {
        None => {
            let fake = Arc::new(FakeDesktop::new());
            (fake.clone(), Some(fake))
        }
        Some(program) => match connect_engine(&args.client, program) {
            Ok(remote) => {
                let remote = Arc::new(remote);
                host = Some(remote.clone());
                (remote, None)
            }
            Err(e) => {
                err(&format!("deskhawk-pilot: cannot reach the engine: {e}"));
                return ExitCode::from(1);
            }
        },
    };

    // Decoration only: without it the session runs the same.
    let overlay = if fake.is_none() && args.overlay {
        match Overlay::start(deskhawk_overlay::Options::default()) {
            Ok(overlay) => Some(Arc::new(overlay)),
            Err(e) => {
                err(&format!("[pilot] no pointer or status pill: {e}"));
                None
            }
        }
    } else {
        None
    };
    let pointer = overlay.as_ref().zip(host).map(|(overlay, host)| {
        let same = host.clone();
        let pointer = HostPointer::new(
            OverlayPointer(overlay.clone()),
            move || host.connections(),
            move || same.presence().ok(),
        );
        Arc::new(pointer) as Arc<dyn Pointer>
    });
    let desktop = Arc::new(PointerDesktop::new(inner, pointer));

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            err(&format!("deskhawk-pilot: could not start: {e}"));
            return ExitCode::from(1);
        }
    };

    let ui = Arc::new(ConsoleUi {
        mid_line: Mutex::new(false),
        overlay: overlay.clone(),
    });
    let timeout_s = args
        .timeout_s
        .or(args.goal.as_ref().map(|_| DEFAULT_GOAL_TIMEOUT_S));
    let options = RunOptions {
        goal: args.goal.clone(),
        max_duration: timeout_s.map(Duration::from_secs),
    };

    let report = runtime.block_on(async {
        let backend: Box<dyn RealtimeSession> = match args.backend {
            BackendKind::Mock => {
                let (session, _recorder) = ScriptedBackend::new().reactor(press_model()).start();
                Box::new(session)
            }
            _ => connect(&config, ConnectOptions { key, endpoint: None }, &consent)?,
        };

        let (input_tx, input_rx) = mpsc::unbounded_channel();
        // Held until the session has ended: letting go of it closes the
        // microphone and the speaker.
        let mut _devices: Option<Devices> = None;
        let mut sink: Arc<dyn AudioSink> = Arc::new(NullSink);
        if !config.text_only {
            let (s, d) = open_audio(backend.info().audio_in_hz, input_tx.clone())?;
            sink = s;
            _devices = d;
            if config.full_duplex {
                err("[pilot] the microphone is open, also while the model speaks. Use headphones.");
            } else {
                err("[pilot] the microphone is open. Half-duplex: it is shut while the model speaks.");
            }
        }
        if args.goal.is_none() {
            err("[pilot] type a line to send it; type quit to end.");
            read_lines(input_tx.clone());
        }
        drop(input_tx);

        let parts = SessionParts {
            desktop: desktop.clone(),
            renderer: Arc::new(deskhawk_pilot::render::PlainRenderer),
            planner,
            ui: ui.clone(),
            audio: sink,
        };
        Ok::<_, String>(session::run(config, backend, parts, input_rx, options).await)
    });
    // A thread may still be blocked reading the terminal; do not wait for it.
    runtime.shutdown_background();

    let desktop_summary = desktop_line(&desktop, fake.as_deref());
    if let Some(overlay) = &overlay {
        overlay.pointer_hide();
        overlay.status_hide();
    }
    // The last holders of the overlay: dropping them removes it from the screen.
    drop(ui);
    drop(desktop);
    drop(overlay);

    let report = match report {
        Ok(r) => r,
        Err(e) => {
            err(&format!("deskhawk-pilot: {e}"));
            return ExitCode::from(1);
        }
    };

    out("");
    match &report.report {
        Some(text) => out(&format!("report: {text}")),
        None => out("report: none (the model did not report that it was done)"),
    }
    if let Some(e) = &report.error {
        out(&format!("last error: {e}"));
    }
    out(&desktop_summary);
    out("");
    out("timeline:");
    out(&report.timeline_text());
    out("");
    out(&report.stats_block());

    let good = match report.end {
        EndReason::GoalDone | EndReason::PersonEnded => true,
        EndReason::Timeout | EndReason::BackendClosed | EndReason::BackendError => false,
    };
    if good {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse_args(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn the_documented_command_line_parses() {
        let a = args(&[
            "--backend",
            "mock",
            "--text",
            "--goal",
            "press Add",
            "--timeout-s",
            "20",
        ])
        .unwrap();
        assert_eq!(a.backend, BackendKind::Mock);
        assert!(a.text);
        assert_eq!(a.goal.as_deref(), Some("press Add"));
        assert_eq!(a.timeout_s, Some(20));
        assert_eq!(a.model, None);
        assert_eq!(
            a.desktop,
            DesktopKind::Real,
            "the real desktop unless asked"
        );
        assert_eq!(a.client, "pilot");
        assert!(a.overlay, "the overlay is on unless asked");
        let a = args(&["--backend", "google", "--model", "gemini-4-live"]).unwrap();
        assert_eq!(a.backend, BackendKind::GeminiLive);
        assert!(!a.text);
        assert_eq!(a.model.as_deref(), Some("gemini-4-live"));
        assert!(!a.full_duplex, "half-duplex unless asked");
        assert!(
            args(&["--backend", "openai", "--full-duplex"])
                .unwrap()
                .full_duplex
        );
        let a = args(&[
            "--backend",
            "mock",
            "--desktop",
            "fake",
            "--client",
            "pilot.test-1",
            "--no-overlay",
        ])
        .unwrap();
        assert_eq!(a.desktop, DesktopKind::Fake);
        assert_eq!(a.client, "pilot.test-1");
        assert!(!a.overlay);
    }

    #[test]
    fn the_version_is_asked_for_and_printed() {
        let asked =
            |list: &[&str]| asks_version(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(asked(&["--version"]));
        assert!(asked(&["-V"]));
        assert!(asked(&["--backend", "mock", "--version"]));
        assert!(!asked(&["--backend", "mock"]));
        assert!(!asked(&["--goal", "--version"]));
        assert_eq!(
            version_line(),
            format!("deskhawk-pilot {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn mistakes_are_named() {
        assert_eq!(args(&["--text"]).err().unwrap(), "--backend is required");
        assert!(args(&["--backend", "claude"])
            .err()
            .unwrap()
            .contains("unknown backend"));
        assert!(args(&["--backend"])
            .err()
            .unwrap()
            .contains("needs a value"));
        assert!(args(&["--backend", "mock", "--timeout-s", "soon"])
            .err()
            .unwrap()
            .contains("whole number"));
        assert!(args(&["--backend", "mock", "--verbose"])
            .err()
            .unwrap()
            .contains("unknown argument"));
        assert!(args(&["--backend", "mock", "--desktop", "mine"])
            .err()
            .unwrap()
            .contains("unknown desktop"));
        assert!(args(&["--backend", "mock", "--client", "two words"])
            .err()
            .unwrap()
            .contains("--client"));
        assert!(args(&["--backend", "mock", "--client", &"x".repeat(65)]).is_err());
    }

    /// `--fake` is the pretend desktop of the `deskhawk` command. Taken as a
    /// forgotten value, it would leave the pilot on the real desktop.
    #[test]
    fn a_fake_in_the_place_of_a_value_is_a_mistake() {
        let mut wrong = Vec::new();
        for option in [
            "--backend",
            "--goal",
            "--timeout-s",
            "--model",
            "--desktop",
            "--client",
        ] {
            let want = format!(
                "{option} needs a value, not --fake; the pretend desktop is --desktop fake"
            );
            for list in [
                &["--backend", "mock", option, "--fake"][..],
                &[option, "--fake", "--backend", "mock", "--text"],
            ] {
                let got = args(list).err();
                if got.as_ref() != Some(&want) {
                    wrong.push(format!("{list:?}: {got:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));

        // As an option of its own it is unknown, also after a whole pair.
        for list in [
            &["--backend", "mock", "--fake"][..],
            &["--backend", "mock", "--goal", "press Add", "--fake"],
        ] {
            assert_eq!(args(list).err().unwrap(), "unknown argument \"--fake\"");
        }
        // Only the bare word is refused: a goal may speak of it.
        let goal = "run deskhawk --fake status";
        let a = args(&["--backend", "mock", "--goal", goal]).unwrap();
        assert_eq!(a.goal.as_deref(), Some(goal));
    }

    #[test]
    fn the_usage_text_names_every_option_and_exit_code() {
        for option in [
            "--backend",
            "--text",
            "--goal",
            "--timeout-s",
            "--model",
            "--full-duplex",
            "--desktop",
            "--client",
            "--no-overlay",
        ] {
            assert!(USAGE.contains(option), "{option}");
        }
        for code in ["0 the goal", "1 the", "2 bad usage", "3 consent"] {
            assert!(USAGE.contains(code), "{code}");
        }
    }

    #[test]
    fn every_activity_has_a_pill() {
        assert_eq!(pill(Activity::Acting), (State::Acting, ""));
        assert_eq!(pill(Activity::Speaking), (State::Thinking, "Speaking"));
        assert_eq!(pill(Activity::Stopped).0, State::Stopped);
    }
}
