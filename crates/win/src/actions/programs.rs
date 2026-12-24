//! Opening one of the installed programs, as the step `open` does with a
//! target.

use std::cell::Cell;
use std::time::{Duration, Instant};

use deskhawk_core::{Bounds, Effect, ErrorCode, Program, Result, Step, StepNotice, StepResult};

use super::{clip, Outcome, Ran, Stop, OPEN_SETTLE};
use crate::engine::Engine;

impl Engine {
    pub fn open_program(&self, program: &Program, bounds: &dyn Bounds) -> StepResult {
        let started = Instant::now();
        let result = StepResult {
            index: 0,
            step: format!("open {}", clip(&program.name)),
            effect: Effect::Failed,
            route: "none".to_string(),
            detail: String::new(),
            error: None,
            changes: Vec::new(),
            ms: 0.0,
            window: None,
        };
        let outcome = self.start_program(program, bounds, deskhawk_input::open_program);
        let mut result = self.finish(result, outcome);
        result.ms = started.elapsed().as_secs_f64() * 1000.0;
        self.watcher.ends(&result);
        result
    }

    /// Start it with `open`, which asks the question it is given right before
    /// the program starts.
    fn start_program(
        &self,
        program: &Program,
        bounds: &dyn Bounds,
        open: impl FnOnce(&Program, &dyn Fn() -> Result<()>) -> Result<()>,
    ) -> Outcome {
        if let Some(reason) = self.stopped() {
            return Err(Stop::refused(ErrorCode::Stopped, reason));
        }
        // Opening a program takes the keyboard focus from the person.
        let _turn = self.clear_for_input(None, Duration::ZERO)?;
        // It may take its time. The limit, the stop and the person are asked
        // about after this, right before the program starts.
        let step = Step::Open {
            target: program.name.clone(),
        };
        self.watcher.begins(&StepNotice::new(&step, false, false));
        self.still_clear()?;
        let seq0 = Cell::new(0);
        open(program, &|| {
            // Finding it took a while.
            bounds.program(&program.app)?;
            self.still_clear().map_err(Stop::into_error)?;
            seq0.set(self.timeline.seq());
            Ok(())
        })
        .map_err(|e| Stop::from_error("shell", e))?;
        Ok(Ran {
            route: "shell",
            settle: OPEN_SETTLE,
            await_window: true,
            blind: false,
            ..self.input_ran(None, seq0.get(), false)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::window::tests::held_up;
    use super::*;
    use deskhawk_core::{Anywhere, Error};

    /// No program may start. Everything else is allowed.
    struct NoProgram;

    impl Bounds for NoProgram {
        fn points(&self, _: &[(i32, i32)]) -> Result<()> {
            Ok(())
        }
        fn keyboard(&self) -> Result<()> {
            Ok(())
        }
        fn program(&self, app: &str) -> Result<()> {
            assert_eq!(app, "pretend");
            Err(Error::new(ErrorCode::OutOfScope, "outside"))
        }
        fn window(&self, _: u64) -> Result<()> {
            Ok(())
        }
        fn step(&self, _: &Step) -> Result<()> {
            Ok(())
        }
    }

    /// Nothing real is found or started here.
    #[test]
    fn a_program_starts_only_when_the_last_look_allows_it() {
        let program = Program {
            name: "Pretend".into(),
            app: "pretend".into(),
            id: "pretend".into(),
        };
        // Was it looked for, did it start, and why not. With `during` the
        // engine is stopped while the program is looked for.
        let start = |engine: &Engine, bounds: &dyn Bounds, during: bool| {
            let (sought, started) = (Cell::new(false), Cell::new(false));
            let outcome = engine.start_program(&program, bounds, |_, ready| {
                sought.set(true);
                if during {
                    engine.stop("a test");
                }
                ready()?;
                started.set(true);
                Ok(())
            });
            let code = outcome.err().map(|stop| stop.code);
            (sought.get(), started.get(), code)
        };
        let engine = Engine::bare();
        assert_eq!(start(&engine, &Anywhere, false), (true, true, None));
        let outside = Some(ErrorCode::OutOfScope);
        assert_eq!(start(&engine, &NoProgram, false), (true, false, outside));
        let stopped = Some(ErrorCode::Stopped);
        assert_eq!(start(&engine, &Anywhere, true), (true, false, stopped));
        // A stop while the watcher holds the step.
        let held = held_up(|engine| engine.stop("a test"));
        assert_eq!(start(&held, &Anywhere, false), (false, false, stopped));
    }
}
