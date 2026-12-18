//! Shows the overlay on the real desktop for a few seconds: the pointer
//! visits four points, clicking at each, while the pill goes through its six
//! states. Then everything is removed and the program exits.
//!
//! ```text
//! cargo run --example demo -- --seconds 6
//! cargo run --example demo -- --seconds 30 --bar
//! ```
//!
//! With `--bar`, `Ctrl+Alt+Shift+Space` opens the input bar while the demo
//! runs, and each line entered is printed.

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut seconds = 6.0_f64;
    let mut bar = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bar" => bar = true,
            "--seconds" => match args.next().and_then(|value| value.parse::<f64>().ok()) {
                Some(value) if (1.0..=600.0).contains(&value) => seconds = value,
                _ => return usage("--seconds needs a number from 1 to 600"),
            },
            other => return usage(&format!("unknown argument: {other}")),
        }
    }
    match demo::run(seconds, bar) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("demo: {error}");
            ExitCode::FAILURE
        }
    }
}

fn usage(problem: &str) -> ExitCode {
    eprintln!("demo: {problem}");
    eprintln!("usage: demo [--seconds N] [--bar]");
    ExitCode::from(2)
}

#[cfg(not(windows))]
mod demo {
    pub fn run(_seconds: f64, _bar: bool) -> Result<(), deskhawk_overlay::Error> {
        Err(deskhawk_overlay::Error::Unsupported)
    }
}

#[cfg(windows)]
mod demo {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use deskhawk_overlay::{Bar, Error, Options, Overlay, State};
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    const STATES: [(State, &str); 6] = [
        (State::Listening, ""),
        (State::Thinking, "Working out where Settings is"),
        (State::Acting, "Opening Settings"),
        (State::Paused, "Paused while you use the mouse"),
        (State::Stopped, "Stopped. Only you can resume."),
        (State::Error, "The model did not answer"),
    ];

    /// Corners of a rectangle in the middle of the screen, as fractions of it.
    const POINTS: [(f64, f64); 4] = [(0.3, 0.35), (0.7, 0.35), (0.7, 0.65), (0.3, 0.65)];

    enum Step {
        Status(State, &'static str),
        Move(i32, i32),
        Click,
    }

    pub fn run(seconds: f64, bar: bool) -> Result<(), Error> {
        // The overlay works in physical pixels; make this process measure
        // the screen the same way. It fails when already set, which is fine.
        // SAFETY: called once, before any window exists.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        // SAFETY: plain queries.
        let (width, height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };

        let (lines, entered) = mpsc::channel();
        let overlay = Overlay::start(Options {
            bar: bar.then_some(Bar {
                lines,
                hotkey: true,
            }),
            ..Options::default()
        })?;
        println!("{:?}", overlay.capabilities());

        // Each step with its moment, as a fraction of the whole run.
        let mut steps: Vec<(f64, Step)> = Vec::new();
        for (i, (state, text)) in STATES.into_iter().enumerate() {
            steps.push((i as f64 / STATES.len() as f64, Step::Status(state, text)));
        }
        for (i, (fx, fy)) in POINTS.into_iter().enumerate() {
            let at = (i as f64 + 0.25) / POINTS.len() as f64;
            steps.push((
                at,
                Step::Move((width as f64 * fx) as i32, (height as f64 * fy) as i32),
            ));
            steps.push((at + 0.08, Step::Click));
        }
        steps.sort_by(|a, b| a.0.total_cmp(&b.0));

        let started = Instant::now();
        let wait_until = |moment: f64| {
            let due = Duration::from_secs_f64(seconds * moment);
            while let Some(left) = due.checked_sub(started.elapsed()) {
                let nap = left.min(Duration::from_millis(50));
                // Lines from the bar are printed as they come.
                match entered.recv_timeout(nap) {
                    Ok(line) => println!("bar: {line}"),
                    Err(RecvTimeoutError::Timeout) => {}
                    // No bar: nothing will ever come, so just wait.
                    Err(RecvTimeoutError::Disconnected) => std::thread::sleep(nap),
                }
            }
        };
        for (moment, step) in steps {
            wait_until(moment);
            match step {
                Step::Status(state, text) => overlay.status(state, text),
                Step::Move(x, y) => overlay.pointer_to(x, y),
                Step::Click => overlay.pointer_click(),
            }
        }
        wait_until(1.0);

        overlay.pointer_hide();
        overlay.status_hide();
        std::thread::sleep(Duration::from_millis(200));
        Ok(())
    }
}
