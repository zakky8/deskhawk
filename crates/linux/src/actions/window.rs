//! The monitors, and the steps that move, resize, maximize, minimize and
//! restore a window. What such a step may do and what its result says is in
//! `deskhawk_core::place`, the same on every system.

use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use deskhawk_core::place::{self, Arrange, Display, Place, Windowing};
use deskhawk_core::{Bounds, Error, ErrorCode, Result, StepResult, WindowInfo, WindowSel};

use super::{Ran, Stop};
use crate::engine::{Engine, Hub};
use crate::session::SessionKind;
use crate::system::System;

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
        self.engine.sys.displays()
    }

    fn place(&self) -> Result<Place> {
        self.engine.sys.place(self.id)
    }

    fn clear(&self) -> Result<()> {
        still_free(&self.engine.hub, &*self.engine.sys)?;
        place::in_time(self.began.elapsed())
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.window(self.id)
    }

    fn ask(&self, to: &Arrange) -> Result<()> {
        self.engine.sys.arrange(self.id, to)
    }

    fn patience(&self) -> Duration {
        Duration::from_millis(self.engine.cfg.settle_deadline_ms)
    }
}

/// The last look before a window or menu step acts, on whichever thread: no
/// stop, nobody at mouse or keyboard, and no mouse button down. One that is
/// held still the guard forgets after a while.
pub(super) fn still_free(hub: &Hub, sys: &dyn System) -> Result<()> {
    // The server can take a moment to answer, so that is asked first.
    let button = sys.button_down();
    hub.clear(sys.caps().guard)?;
    if button? {
        return Err(place::button_held());
    }
    Ok(())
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
    pub(crate) fn displays(&self) -> Result<Vec<Display>> {
        match self.sys.no_desk() {
            None => self.sys.displays(),
            Some(SessionKind::Wayland) => Err(Error::unsupported(
                "the monitors are read through X11; that is not built for a Wayland session",
            )),
            Some(_) => Err(Error::unsupported(
                "there is no X11 display to read the monitors from",
            )),
        }
    }

    /// The windows there are now, without those on another desktop: they are
    /// not on screen, and what is minimized there does not come back here.
    pub(super) fn on_screen(&self) -> Result<Vec<WindowInfo>> {
        let mut list = self.windows(Duration::ZERO)?;
        list.retain(|w| !self.sys.on_other_desktop(w.id));
        Ok(list)
    }

    /// Wait for the person before a window or menu step, and for the turn
    /// that it keeps like a step with real input. On a server that does not
    /// tell of their input it cannot be known whether they are at the PC, so
    /// nothing is moved or opened there.
    pub(super) fn clear_for_window(&self) -> std::result::Result<MutexGuard<'_, ()>, Stop> {
        if self.cfg.guard.watch_input && !self.sys.caps().guard {
            return Err(Stop::refused(
                ErrorCode::NoAccess,
                "the X server does not tell whether the person is using the mouse or keyboard",
            ));
        }
        self.clear_for_input()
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
        // First, so that nobody waits for a step this session cannot do.
        if let Some(kind) = self.sys.no_desk() {
            return Err(Stop::refused(
                ErrorCode::Unsupported,
                if kind == SessionKind::Wayland {
                    "Wayland lets no program move, resize, maximize or minimize the window of another program"
                } else {
                    "there is no X11 display, so no window can be moved, resized, maximized or minimized"
                },
            ));
        }
        let failed = |e: Error| Stop::from_error("window", e);
        to.check().map_err(failed)?;
        let info = self.resolve(window).map_err(failed)?;
        // A window that moves or goes away interrupts a person as much as
        // one that comes to the front.
        let turn = self.clear_for_window()?;
        result.window = Some(info.id);
        let seq0 = self.timeline.seq();
        let placed = Placed {
            engine: self,
            bounds,
            id: info.id,
            began,
        };
        let mut done = place::arrange(&placed, to).map_err(failed)?;
        drop(turn);
        place::say_last_window(&mut done, to, &info, || self.on_screen());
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
