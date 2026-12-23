//! Opening one of the installed programs, as the step `open` does with a
//! target.

use std::cell::Cell;
use std::time::Instant;

use deskhawk_core::{Bounds, Effect, ErrorCode, Program, StepResult};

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
        };
        let outcome = self.start_program(program, bounds);
        let mut result = self.finish(result, outcome);
        result.ms = started.elapsed().as_secs_f64() * 1000.0;
        result
    }

    fn start_program(&self, program: &Program, bounds: &dyn Bounds) -> Outcome {
        if let Some(reason) = self.stopped() {
            return Err(Stop::refused(ErrorCode::Stopped, reason));
        }
        // Opening a program takes the keyboard focus from the person.
        let _turn = self.clear_for_input()?;
        let seq0 = Cell::new(0);
        deskhawk_input::open_program(program, &|| {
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
