//! Shows the overlay on the real desktop for a few seconds: the badge, the
//! pointer with a name, outlines and how steps ended, key caps, a field that
//! is written in, a drag, a scroll and the tray icon, and then the pilot's pill. Then
//! everything is removed and the program exits. It sends no input.
//!
//! ```text
//! cargo run --example demo
//! cargo run --example demo -- --seconds 20 --pace 3 --record
//! cargo run --example demo -- --seconds 30 --bar
//! ```
//!
//! * `--record` leaves the overlay in screen capture, for a recording.
//! * `--pace` stretches the pointer's glides.
//! * `--idle` shows the badge and the tray icon and moves nothing, to measure
//!   what the overlay costs at rest.
//! * `--acting` is the same while something acts, so that only the mark moves.
//! * `--measure` is `--idle` for the first half and `--acting` for the second.
//! * `--busy` moves the pointer all the time, to measure the most it costs.
//! * `--bar`: `Ctrl+Alt+Shift+Space` opens the input bar while the demo runs,
//!   and each line entered is printed.

use std::process::ExitCode;

/// What to play.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Play {
    #[default]
    Everything,
    Idle,
    Acting,
    Measure,
    Busy,
}

pub struct Settings {
    seconds: f64,
    pace: f32,
    record: bool,
    bar: bool,
    play: Play,
}

fn main() -> ExitCode {
    let mut settings = Settings {
        seconds: 12.0,
        pace: 1.0,
        record: false,
        bar: false,
        play: Play::Everything,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bar" => settings.bar = true,
            "--record" => settings.record = true,
            "--idle" => settings.play = Play::Idle,
            "--acting" => settings.play = Play::Acting,
            "--measure" => settings.play = Play::Measure,
            "--busy" => settings.play = Play::Busy,
            "--seconds" => match args.next().and_then(|value| value.parse::<f64>().ok()) {
                Some(value) if (1.0..=600.0).contains(&value) => settings.seconds = value,
                _ => return usage("--seconds needs a number from 1 to 600"),
            },
            "--pace" => match args.next().and_then(|value| value.parse::<f32>().ok()) {
                Some(value) if (0.1..=10.0).contains(&value) => settings.pace = value,
                _ => return usage("--pace needs a number from 0.1 to 10"),
            },
            other => return usage(&format!("unknown argument: {other}")),
        }
    }
    match demo::run(&settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("demo: {error}");
            ExitCode::FAILURE
        }
    }
}

fn usage(problem: &str) -> ExitCode {
    eprintln!("demo: {problem}");
    eprintln!(
        "usage: demo [--seconds N] [--pace N] [--record] [--bar] \
         [--idle | --acting | --measure | --busy]"
    );
    ExitCode::from(2)
}

#[cfg(not(windows))]
mod demo {
    pub fn run(_settings: &super::Settings) -> Result<(), deskhawk_overlay::Error> {
        Err(deskhawk_overlay::Error::Unsupported)
    }
}

#[cfg(windows)]
mod demo {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use deskhawk_overlay::{Badge, Bar, Error, Options, Outcome, Overlay, State, Tray};
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    use super::{Play, Settings};

    const PILL: [(State, &str); 3] = [
        (State::Listening, ""),
        (State::Thinking, "Working out where Settings is"),
        (State::Acting, "Opening Settings"),
    ];

    type Step<'a> = (f64, Box<dyn Fn(&Overlay) + 'a>);

    fn badge(state: State, text: &str) -> Badge {
        Badge {
            state,
            who: "claude".into(),
            text: text.into(),
            note: "Demo".into(),
            stop_hint: "Stop: Ctrl+Alt+Shift+X".into(),
        }
    }

    /// The steps and their moments, as fractions of the whole run.
    fn everything<'a>(width: i32, height: i32) -> Vec<Step<'a>> {
        let at = move |fx: f64, fy: f64| ((width as f64 * fx) as i32, (height as f64 * fy) as i32);
        let mut steps: Vec<Step<'a>> = Vec::new();
        let mut add = |moment: f64, step: Box<dyn Fn(&Overlay) + 'a>| steps.push((moment, step));

        // Each outcome once, at a place of its own.
        let outcomes = [
            (Outcome::Confirmed, 0.30, 0.35, "Clicking Save", ""),
            (Outcome::NoChange, 0.62, 0.35, "Clicking Refresh", ""),
            (Outcome::Unverified, 0.62, 0.60, "Clicking Send", ""),
            (Outcome::Refused, 0.30, 0.60, "Clicking Delete", "app limit"),
            (
                Outcome::Failed,
                0.46,
                0.47,
                "Clicking Next",
                "Next is not there",
            ),
        ];
        for (i, (outcome, fx, fy, text, note)) in outcomes.into_iter().enumerate() {
            let start = 0.02 + 0.09 * i as f64;
            let (x, y) = at(fx, fy);
            add(
                start,
                Box::new(move |o| {
                    o.badge(badge(State::Acting, text));
                    o.outline(x - 90, y - 24, 180, 48);
                    o.pointer_to(x, y);
                }),
            );
            // The second is a double click, the third one with the right button.
            let (count, right) = (1 + u32::from(i == 1), i == 2);
            add(
                start + 0.035,
                Box::new(move |o| o.pointer_clicks(count, right)),
            );
            add(
                start + 0.06,
                Box::new(move |o| o.outline_end_with(outcome, note)),
            );
        }

        add(
            0.48,
            Box::new(move |o| {
                let (x, y) = at(0.40, 0.45);
                o.badge(badge(State::Acting, "Typing in Name"));
                o.outline(x - 160, y - 26, 320, 52);
                o.pointer_to(x, y);
                o.pointer_writing(true);
            }),
        );
        add(
            0.57,
            Box::new(|o| {
                o.badge(badge(State::Acting, "Typed 16 characters in Name"));
                o.outline_end(Outcome::Confirmed);
                o.pointer_writing(false);
            }),
        );
        add(
            0.64,
            Box::new(|o| {
                o.badge(badge(State::Acting, "Pressing Ctrl+S"));
                o.keys("ctrl+s");
            }),
        );
        add(
            0.70,
            Box::new(move |o| {
                let (x, y) = at(0.70, 0.65);
                o.caption_hide();
                o.badge(badge(State::Acting, "Dragging report.pdf to Archive"));
                o.pointer_drag_to(x, y);
            }),
        );
        add(
            0.78,
            Box::new(|o| {
                o.badge(badge(State::Acting, "Scrolling down"));
                o.pointer_scroll(0, 3);
            }),
        );
        for (moment, state, text) in [
            (0.84, State::Waiting, "Waiting for the window to open"),
            (0.87, State::Paused, "Paused: you are using the mouse"),
            (0.90, State::Refused, "Refused: outside the app limit"),
            (0.93, State::Stopped, "Stopped"),
        ] {
            add(
                moment,
                Box::new(move |o| {
                    o.badge(badge(state, text));
                    o.tray(Some(tray(state)));
                }),
            );
        }
        for (i, (state, text)) in PILL.into_iter().enumerate() {
            let moment = 0.86 + 0.04 * i as f64;
            add(moment, Box::new(move |o| o.status(state, text)));
        }
        steps
    }

    fn acting<'a>(moment: f64) -> Step<'a> {
        (
            moment,
            Box::new(|o| o.badge(badge(State::Acting, "Clicking Save"))),
        )
    }

    fn busy<'a>(seconds: f64, width: i32, height: i32) -> Vec<Step<'a>> {
        let hops = (seconds / 0.17) as usize;
        (0..hops)
            .map(|i| {
                let turn = i as f64 * 2.4;
                let x = (width as f64 * (0.5 + 0.3 * turn.cos())) as i32;
                let y = (height as f64 * (0.5 + 0.3 * turn.sin())) as i32;
                let step: Box<dyn Fn(&Overlay)> = Box::new(move |o| {
                    o.pointer_to(x, y);
                    o.pointer_click();
                });
                (i as f64 / hops as f64, step)
            })
            .collect()
    }

    fn tray(state: State) -> Tray {
        Tray {
            state,
            tip: format!("DeskHawk demo: {}", state.label()),
        }
    }

    pub fn run(settings: &Settings) -> Result<(), Error> {
        // The overlay works in physical pixels; make this process measure
        // the screen the same way. It fails when already set, which is fine.
        // SAFETY: called once, before any window exists.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        // SAFETY: plain queries.
        let (width, height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };

        let (lines, entered) = mpsc::channel();
        let (on_stop, stop) = mpsc::channel();
        let overlay = Overlay::start(Options {
            exclude_from_capture: !settings.record,
            bar: settings.bar.then_some(Bar {
                lines,
                hotkey: true,
            }),
            pace: settings.pace,
            on_stop: Some(on_stop),
        })?;
        println!("{:?}", overlay.capabilities());

        overlay.pointer_label("claude");
        overlay.tray(Some(tray(State::Acting)));
        overlay.badge(badge(State::Idle, "Ready"));
        let steps = match settings.play {
            Play::Everything => everything(width, height),
            Play::Idle => Vec::new(),
            Play::Acting => vec![acting(0.0)],
            Play::Measure => vec![acting(0.5)],
            Play::Busy => busy(settings.seconds, width, height),
        };

        let started = Instant::now();
        // False once "Stop" is chosen in the tray icon's menu.
        let wait_until = |moment: f64| {
            let due = Duration::from_secs_f64(settings.seconds * moment);
            while let Some(left) = due.checked_sub(started.elapsed()) {
                if stop.try_recv().is_ok() {
                    println!("stopped from the tray icon");
                    return false;
                }
                let nap = left.min(Duration::from_millis(200));
                // Lines from the bar are printed as they come.
                match entered.recv_timeout(nap) {
                    Ok(line) => println!("bar: {line}"),
                    Err(RecvTimeoutError::Timeout) => {}
                    // No bar: nothing will ever come, so just wait.
                    Err(RecvTimeoutError::Disconnected) => std::thread::sleep(nap),
                }
            }
            true
        };
        let mut steps = steps;
        steps.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (moment, step) in &steps {
            if !wait_until(*moment) {
                return Ok(());
            }
            step(&overlay);
        }
        wait_until(1.0);
        overlay.clear();
        std::thread::sleep(Duration::from_millis(200));
        Ok(())
    }
}
