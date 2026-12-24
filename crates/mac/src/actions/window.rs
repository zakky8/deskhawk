//! The displays, and the steps that move, resize, maximize, minimize and
//! restore a window. What such a step may do and what its result says is in
//! `deskhawk_core::place`, the same on every system.
//!
//! macOS knows no maximized window. `maximize` gives a window the display it
//! is on, apart from the menu bar and the Dock, and `restore` gives it back
//! the place this engine took it from.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use deskhawk_core::place::{
    self, number_displays, Arrange, Display, Place, WindowState, Windowing,
};
use deskhawk_core::{
    Bounds, Change, ChangeKind, Effect, Error, Rect, Result, StepResult, WindowInfo, WindowSel,
};

use super::{Ran, Stop};
use crate::desk::{self, KeptFree};
use crate::engine::{lock, Before, Engine};
use crate::sys::{Handle, Put};
use crate::windows::AX_BACKOFF;

/// How long a window step waits for what else changes, once the window
/// itself has come to rest.
const AFTERWARDS: Duration = Duration::from_millis(500);

/// One window, for a step that places it.
pub(super) struct Placed<'a> {
    engine: &'a Engine,
    bounds: &'a dyn Bounds,
    id: u64,
    handle: Handle,
    /// When the step began.
    began: Instant,
    /// Asked for once in a step: a Dock that slides in or out meanwhile
    /// does not change what a maximized window was meant to fill.
    kept: KeptFree,
    /// The app had not answered the last request when the call gave up.
    waiting: Cell<bool>,
    /// Where the window was before this step maximized it.
    from: Cell<Option<Rect>>,
    /// Where this step asked it to go back to, and whether that is another
    /// place than the one it was maximized from.
    back: Cell<Option<(Rect, bool)>>,
    /// Why the last request did not go out.
    held_back: RefCell<Option<String>>,
}

impl<'a> Placed<'a> {
    pub fn new(
        engine: &'a Engine,
        bounds: &'a dyn Bounds,
        id: u64,
        handle: Handle,
        began: Instant,
    ) -> Self {
        Placed {
            engine,
            bounds,
            id,
            kept: engine.sys.kept_free(&handle),
            handle,
            began,
            waiting: Cell::new(false),
            from: Cell::new(None),
            back: Cell::new(None),
            held_back: RefCell::new(None),
        }
    }
}

impl Placed<'_> {
    /// The display a window at `rect` is on, and the part of it that a
    /// maximized window fills.
    fn room(&self, rect: &Rect) -> Result<(Rect, Rect)> {
        let displays = self.engine.displays()?;
        let display = desk::display_of(rect, &displays)
            .ok_or_else(|| Error::refused("the system lists no monitor"))?;
        Ok((display, desk::room(&display, &self.kept)))
    }

    /// The part of a display that a maximized window fills, or the whole of
    /// it: is it filled by a window at `rect`?
    fn fills(&self, rect: &Rect) -> bool {
        let room = self.room(rect);
        room.is_ok_and(|(display, room)| desk::fills(rect, &room, &display))
    }

    fn put(&self, to: Put) -> Result<()> {
        // The app was asked where the window is by then, which takes its time.
        let now = || {
            self.allowed()
                .and_then(|()| self.clear())
                .inspect_err(|why| {
                    *self.held_back.borrow_mut() = Some(why.message.clone());
                })
        };
        let waiting = self.engine.sys.put(&self.handle, &to, &now)?;
        self.waiting.set(waiting);
        Ok(())
    }

    fn maximize(&self) -> Result<()> {
        let (rect, minimized) = self.engine.sys.window_place(&self.handle)?;
        let (_, room) = self.room(&rect)?;
        if self.kept.menu_bar.is_none() {
            return Err(Error::refused(
                "no app tells how high the menu bar is, so it is not known which part of the monitor is free; use move and resize",
            ));
        }
        if minimized {
            self.put(Put::Minimized(false))?;
        }
        let asked = self.put(Put::Over(room));
        // One that filled the display before went into the Dock like that,
        // and what is known of it is where it was before that.
        if asked.is_ok() && !self.fills(&rect) {
            self.from.set(Some(rect));
        }
        // A window that came out of the Dock was changed, whatever became
        // of the rest: the look at it afterwards tells.
        match asked {
            Err(why) if minimized => {
                *self.held_back.borrow_mut() = Some(why.message);
                Ok(())
            }
            asked => asked,
        }
    }

    fn restore(&self) -> Result<()> {
        let (now, minimized) = self.engine.sys.window_place(&self.handle)?;
        if minimized {
            return self.put(Put::Minimized(false));
        }
        let before = lock(&self.engine.scene)
            .before_maximized
            .get(&self.id)
            .cloned();
        // One that was elsewhere since then was not maximized from there.
        let before = before.filter(|before| !self.was_elsewhere(before));
        let Some(Before { rect, .. }) = before else {
            return Err(Error::refused(
                "macOS does not tell where the window was before it filled the monitor; give it a size and a place with resize and move",
            ));
        };
        // The monitor it was on can be gone by now: then it stays on the one
        // it fills.
        let displays = self.engine.displays()?;
        let there = place::title_shows(&rect, &displays, self.in_pixels());
        let to = if there {
            rect
        } else {
            desk::moved_into(&rect, &self.room(&now)?.1)
        };
        self.back.set(Some((to, !there)));
        self.put(Put::Over(to))
    }

    /// Was the window seen since then at a place where it fills no display?
    /// Also when the engine no longer knows, as it keeps so many changes only.
    fn was_elsewhere(&self, before: &Before) -> bool {
        let (changes, _) = self.engine.timeline.changes_since(before.since);
        let forgotten = changes.first().is_some_and(|c| c.seq > before.since + 1);
        let elsewhere = |change: &Change| match &change.kind {
            ChangeKind::WindowMoved { rect } => !self.fills(rect),
            // This is another one, which got its number.
            ChangeKind::WindowClosed { .. } => !before.out_of_sight.contains(&change.seq),
            _ => false,
        };
        let mut own = changes.iter().filter(|change| change.window == self.id);
        let came_back = |rect: &Rect| !self.fills(rect);
        forgotten || own.any(elsewhere) || before.back_at.iter().any(came_back)
    }
}

impl Windowing for Placed<'_> {
    fn displays(&self) -> Result<Vec<Display>> {
        self.engine.displays()
    }

    fn place(&self) -> Result<Place> {
        let (rect, minimized) = self.engine.sys.window_place(&self.handle)?;
        let state = if minimized {
            WindowState::Minimized
        } else if self.fills(&rect) {
            WindowState::Maximized
        } else {
            WindowState::Normal
        };
        // The rectangle of a Mac window holds its title bar.
        Ok(Place::new(state, rect))
    }

    fn clear(&self) -> Result<()> {
        self.engine.still_free()?;
        place::in_time(self.began.elapsed())
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.window(self.id)
    }

    fn back_to(&self) -> Option<Rect> {
        self.back.get().map(|(rect, _)| rect)
    }

    fn ask(&self, to: &Arrange) -> Result<()> {
        match *to {
            Arrange::Resize { w, h } => self.put(Put::Size(w, h)),
            Arrange::Move { x, y } => self.put(Put::At(x, y)),
            Arrange::Maximize => self.maximize(),
            Arrange::Minimize => self.put(Put::Minimized(true)),
            Arrange::Restore => self.restore(),
        }
    }

    /// The app itself makes the change. One that did not answer the request
    /// can still do it later.
    fn hangs(&self) -> bool {
        self.waiting.get()
    }

    fn falls_short(&self, now: &Place) -> bool {
        let room = self.room(&now.rect);
        now.state == WindowState::Maximized
            && room.is_ok_and(|(_, room)| desk::falls_short(&now.rect, &room))
    }

    /// Screen coordinates are points on macOS.
    fn in_pixels(&self) -> bool {
        false
    }

    /// Filling a display is a size like any other.
    fn movable(&self, state: WindowState) -> bool {
        state != WindowState::Minimized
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
    pub(crate) fn displays(&self) -> Result<Vec<Display>> {
        let list = number_displays(self.sys.displays());
        if list.is_empty() {
            return Err(Error::os("the system lists no monitor"));
        }
        Ok(list)
    }

    /// The last look before a window or menu step acts: no stop, nobody at
    /// mouse or keyboard, and no mouse button down. One that is held still
    /// the guard forgets after a while.
    pub(super) fn still_free(&self) -> Result<()> {
        let button = self.sys.button_down();
        self.still_clear().map_err(Stop::into_error)?;
        if button {
            return Err(place::button_held());
        }
        Ok(())
    }

    /// The window with this id as it is listed now, and its live element.
    /// Found once the person was waited for: they can have moved it, and
    /// another window can be where it was. `Refused` when it cannot be told
    /// from another one.
    pub(super) fn live_window(&self, id: u64) -> Result<(WindowInfo, Handle)> {
        let gone = || Error::not_found("the window is gone: it was closed or hidden");
        let mut list = self.windows()?;
        let shown = list.iter().find(|w| w.id == id).ok_or_else(gone)?;
        // Without the app's word one on another desktop is listed as
        // minimized, and one that is in the Dock may not be listed at all.
        if shown.minimized {
            list = self.sys.windows_told_by(shown.pid).ok_or_else(|| {
                Error::timeout(format!(
                    "the app did not say which of its windows are in the Dock, so nothing was asked of it; it is not asked again for a while, so try again in {} seconds",
                    AX_BACKOFF.as_secs()
                ))
            })?;
        }
        let info = list.iter().find(|w| w.id == id).ok_or_else(gone)?;
        Ok((info.clone(), self.sys.window_handle(info, &list)?))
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
        let info = self.resolve(window).map_err(failed)?;
        // A window that moves or goes away interrupts a person as much as
        // one that comes to the front.
        let turn = self.clear_for_input()?;
        result.window = Some(info.id);
        let seq0 = self.timeline.seq();
        let (info, handle) = self.live_window(info.id).map_err(failed)?;
        let placed = Placed::new(self, bounds, info.id, handle, began);
        let mut done = place::arrange(&placed, to).map_err(failed)?;
        drop(turn);
        if let Some((_, true)) = placed.back.get() {
            done.detail.push_str(
                "; the monitor it was maximized from is gone, so this is not its old place",
            );
        }
        let held_back = placed.held_back.take();
        if let Some(why) = held_back.filter(|_| done.effect != Effect::Confirmed) {
            done.detail.push_str("; no more was asked of it: ");
            done.detail.push_str(&why);
        }
        let mut from = placed.from.take();
        if done.now.is_some_and(|p| p.state == WindowState::Normal) {
            // Should it fill a monitor again, then not through this engine.
            lock(&self.scene).before_maximized.remove(&info.id);
            from = None;
        }
        place::say_last_window(&mut done, to, &info, || self.windows());
        result.effect = done.effect;
        result.route = "window".to_string();
        result.detail = done.detail;
        let ran = Ran {
            settle: AFTERWARDS,
            ..self.input_ran(Some(info.id), seq0, false)
        };
        result.changes = self.settle(&ran).0;
        if let Some(from) = from {
            // From now on: on its way here the window was seen at places
            // where it does not fill the monitor yet.
            let since = self.timeline.seq();
            let mut scene = lock(&self.scene);
            let before = Before {
                rect: from,
                since,
                out_of_sight: Vec::new(),
                back_at: Vec::new(),
            };
            scene.before_maximized.insert(info.id, before);
        }
        Ok(())
    }
}
