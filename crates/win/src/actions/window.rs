//! The steps that move, resize, maximize, minimize and restore a window.
//! What such a step may do and what its result says is in
//! `deskhawk_core::place`, the same on every system.

use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use deskhawk_core::place::{self, Arrange, Display, Place, Windowing};
use deskhawk_core::{Bounds, Error, ErrorCode, Result, StepResult, WindowInfo, WindowSel};

use super::{Ran, Stop};
use crate::desk;
use crate::engine::Engine;
use crate::winlist;

/// How long a window step waits for what else changes, once the window
/// itself has come to rest.
const AFTERWARDS: Duration = Duration::from_millis(500);

/// One window, for a step that places it.
pub(super) struct Placed<'a> {
    pub engine: &'a Engine,
    pub bounds: &'a dyn Bounds,
    pub id: u64,
    /// When the step began.
    pub began: Instant,
}

impl Windowing for Placed<'_> {
    fn displays(&self) -> Result<Vec<Display>> {
        desk::displays()
    }

    fn place(&self) -> Result<Place> {
        desk::place(self.id)
    }

    fn clear(&self) -> Result<()> {
        let still_free = self.engine.still_free();
        still_free()?;
        place::in_time(self.began.elapsed())
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.window(self.id)
    }

    fn ask(&self, to: &Arrange) -> Result<()> {
        desk::ask(self.id, to)
    }

    fn hangs(&self) -> bool {
        desk::hangs(self.id)
    }

    fn patience(&self) -> Duration {
        Duration::from_millis(self.engine.cfg.settle_deadline_ms)
    }
}

impl Stop {
    /// Put why the step ended into its result.
    pub(super) fn tell(self, result: &mut StepResult) {
        result.effect = self.effect;
        result.error = Some(self.code);
        result.detail = self.detail;
        result.route = self.route.to_string();
    }
}

impl Engine {
    /// The last look before a window or menu step acts, on whichever thread:
    /// no stop, nobody at mouse or keyboard, and no mouse button down. One
    /// that is held still the guard forgets after a while.
    pub(super) fn still_free(&self) -> impl Fn() -> Result<()> + Send + 'static {
        let clear = self.last_look();
        move || {
            let button = deskhawk_input::no_button_down();
            clear()?;
            button.map_err(|_| place::button_held())
        }
    }

    /// The window of a window or menu step, and the turn to act on it. A
    /// person can work with it while the step waits for that turn, so it is
    /// looked at again after the wait. `what` is said of the windows that
    /// `windows` lists: no other is this step's to use.
    pub(super) fn window_for_turn(
        &self,
        window: &WindowSel,
        what: &str,
    ) -> Result<(WindowInfo, MutexGuard<'_, ()>)> {
        let usable = |info: &WindowInfo| {
            // A handle can name a control inside a window, the taskbar or a
            // window that is hidden.
            if !winlist::passes_filter(winlist::hwnd_of(info.id)) {
                return Err(Error::refused(format!(
                    "only a window that `windows` lists {what}"
                )));
            }
            if !info.accessible {
                return Err(Error::new(
                    ErrorCode::NoAccess,
                    "the window belongs to a more privileged process",
                ));
            }
            Ok(())
        };
        let thread = |info: &WindowInfo| winlist::thread_of(winlist::hwnd_of(info.id));
        let found = winlist::resolve(window)?;
        let its_thread = thread(&found);
        usable(&found)?;
        let turn = self.clear_for_input().map_err(Stop::into_error)?;
        // Once a window is closed, the system can give its handle to a new
        // one, also of another app.
        let now = winlist::resolve(&WindowSel::Id(found.id))
            .ok()
            .filter(|now| (now.pid, thread(now)) == (found.pid, its_thread))
            .ok_or_else(|| Error::not_found("the window closed"))?;
        usable(&now)?;
        Ok((now, turn))
    }

    /// A step for one window that began at `began`.
    pub(crate) fn arrange_step(
        &self,
        began: Instant,
        window: &WindowSel,
        to: &Arrange,
        bounds: &dyn Bounds,
        mut result: StepResult,
    ) -> StepResult {
        if let Err(stop) = self.try_arrange(began, window, to, bounds, &mut result) {
            stop.tell(&mut result);
        }
        result
    }

    fn try_arrange(
        &self,
        began: Instant,
        window: &WindowSel,
        to: &Arrange,
        bounds: &dyn Bounds,
        result: &mut StepResult,
    ) -> std::result::Result<(), Stop> {
        let failed = |e: Error| Stop::from_error("window", e);
        to.check().map_err(failed)?;
        // A window that moves or goes away interrupts a person as much as
        // one that comes to the front.
        let what = "can be moved, resized, maximized, minimized or restored";
        let (info, turn) = self.window_for_turn(window, what).map_err(failed)?;
        let seq0 = self.timeline.seq();
        let placed = Placed {
            engine: self,
            bounds,
            id: info.id,
            began,
        };
        let mut done = place::arrange(&placed, to).map_err(failed)?;
        drop(turn);
        place::say_last_window(&mut done, to, &info, || Ok(winlist::list_windows()));
        result.effect = done.effect;
        result.route = "window".to_string();
        result.detail = done.detail;
        let ran = Ran {
            settle: AFTERWARDS,
            ..self.input_ran(Some(info.id), seq0, false)
        };
        result.changes = self.settle(&ran).0;
        Ok(())
    }
}
