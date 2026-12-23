//! `menu`: the menu bar of a window, opened level by level through the
//! actions its items offer. What is pressed and what is not, and how long
//! it may take, is in `deskhawk_core::menu`, the same on every system.
//! Where the menu is that an item opened, is told in `crate::menus`.
//!
//! Written from the reference of UI Automation. Not run on Windows.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::gate::{Gate, Question};
use deskhawk_core::menu::{self, Menus, View};
use deskhawk_core::place::wait_until_back;
use deskhawk_core::{Bounds, Element, Error, ErrorCode, Result, StepResult, WindowInfo, WindowSel};
use deskhawk_scene::scene::RefState;

use super::window::Placed;
use super::{Stop, CLOSE_CHORD, PLACE_DEADLINE};
use crate::engine::{lock, Engine, WindowModel};
use crate::menus::{self, Spot, Tree};
use crate::uia::MenuOp;
use crate::{uia, winlist};

/// One item of the path, and what tells its menu from others.
struct Level {
    item: String,
    /// The menus that showed before the item was opened, by their refs.
    before: HashSet<String>,
    /// The windows that were there before and could be a menu.
    windows: Vec<u64>,
    /// Where its menu is, once it was seen.
    spot: Option<Spot>,
}

/// The menu bar of one window, for one step.
struct Bar<'a> {
    engine: &'a Engine,
    bounds: &'a dyn Bounds,
    window: WindowInfo,
    began: Instant,
    levels: RefCell<Vec<Level>>,
    /// The windows read in this step that are not listed.
    popups: RefCell<Vec<u64>>,
    press_error: RefCell<Option<String>>,
}

impl Bar<'_> {
    fn read(&self, window: u64) -> Result<Tree> {
        if window != self.window.id && !self.popups.borrow().contains(&window) {
            self.popups.borrow_mut().push(window);
        }
        self.engine.force_read(window)?;
        let elements = self.engine.elements_of(window).unwrap_or_default();
        Ok(Tree { window, elements })
    }

    /// The window an item is in, as it was read last.
    fn home(&self, item: &str) -> u64 {
        match lock(&self.engine.scene).refs.lookup(item) {
            RefState::Live { window, .. } => window,
            _ => self.window.id,
        }
    }

    /// The windows this step uses, that of the item first.
    fn in_use(&self, item: &str) -> Vec<u64> {
        let mut out = vec![self.home(item)];
        let levels = self.levels.borrow();
        let spots = levels.iter().rev().filter_map(|level| level.spot.as_ref());
        for window in spots.map(|spot| spot.window).chain([self.window.id]) {
            if !out.contains(&window) {
                out.push(window);
            }
        }
        out
    }

    /// What is there before an item is opened. When it says that its menu
    /// is open already, only the menus this step knows are not that one.
    fn level(&self, item: &Element) -> Level {
        let used = self.in_use(&item.r);
        let (mut before, windows) = if menus::is(item, "expanded") {
            (HashSet::new(), used)
        } else {
            let trees = used.iter().filter_map(|w| self.engine.elements_of(*w));
            let showing = trees.flat_map(|elements| menus::showing(&elements));
            (showing.collect(), winlist::menu_windows(self.window.id))
        };
        let levels = self.levels.borrow();
        let known = levels.iter().filter_map(|level| level.spot.as_ref());
        before.extend(known.map(|spot| spot.below.clone()));
        Level {
            item: item.r.clone(),
            before,
            windows,
            spot: None,
        }
    }

    /// The menu of an item, in one of the three places it can be. The
    /// second part is what the item itself says: that its menu is open.
    fn seek(
        &self,
        item: &str,
        before: &HashSet<String>,
        windows: &[u64],
    ) -> Result<(Option<Spot>, bool)> {
        let used = self.in_use(item);
        let trees = used
            .iter()
            .filter_map(|window| self.read_if_there(*window).transpose())
            .collect::<Result<Vec<Tree>>>()?;
        let says_open = menus::says_open(item, &trees);
        if let Some(spot) = menus::in_trees(item, &trees, before)? {
            return Ok((Some(spot), says_open));
        }
        let new = winlist::menu_windows(self.window.id)
            .into_iter()
            .filter(|window| !windows.contains(window) && !used.contains(window))
            .filter_map(|window| self.read_if_there(window).transpose())
            .collect::<Result<Vec<Tree>>>()?;
        Ok((menus::in_new_windows(&new)?, says_open))
    }

    /// Read a window. One that is no menu any more, because it closed or
    /// hides, has nothing to read; the window of the step has to be there.
    fn read_if_there(&self, window: u64) -> Result<Option<Tree>> {
        if window == self.window.id {
            return self.read(window).map(Some);
        }
        if !winlist::is_shown(window) {
            return Ok(None);
        }
        match self.read(window) {
            Err(e) if e.code == ErrorCode::Timeout => Err(e),
            read => Ok(read.ok()),
        }
    }

    /// Run one of the item's own actions. Says first whether the request
    /// went out to the app, then what came of it: `Ok(true)` when the app
    /// was still busy with it when the engine stopped waiting.
    fn run(&self, item: &Element, op: MenuOp) -> (bool, Result<bool>) {
        let target = match self.engine.resolve_ref(&item.r) {
            Ok(target) => target,
            Err(e) => return (false, Err(e)),
        };
        let gate = Arc::new(Gate::default());
        let through = Arc::clone(&gate);
        let still_free = self.engine.still_free();
        let began = self.began;
        let (limit, ask_limit) = Question::new();
        // To get hold of the action takes the app some time, so all of this
        // is asked once more after that.
        let now = move || {
            ask_limit()?;
            still_free()?;
            if op != MenuOp::Collapse {
                menu::in_time(began.elapsed())?;
            }
            if through.pass() {
                Ok(())
            } else {
                Err(Error::timeout("nobody waits for this any more"))
            }
        };
        let handle = target.handle.clone();
        let seq0 = self.engine.timeline.seq();
        let pending = self.engine.pool.begin(None, move |_| {
            let element = handle;
            uia::menu_op(&element.0, op, &now)
        });
        let answer = || limit.answer(|| self.allowed());
        let done = self.engine.await_action(pending, &gate, seq0, &answer);
        self.engine.pool.dispose(target.handle);
        (gate.passed(), done)
    }

    /// The shortcuts the app tells for an item.
    fn shortcuts(&self, item: &Element) -> Result<String> {
        let handle = self.engine.resolve_ref(&item.r)?.handle;
        self.engine.pool.run(PLACE_DEADLINE, move |_| {
            let element = handle;
            uia::shortcuts(&element.0)
        })
    }
}

impl Drop for Bar<'_> {
    fn drop(&mut self) {
        for window in self.popups.borrow_mut().drain(..) {
            self.engine.forget_window(window);
        }
    }
}

impl Menus for Bar<'_> {
    fn items(&self, opened: &[Element]) -> Result<Option<Vec<Element>>> {
        let Some(item) = opened.last() else {
            // What WPF calls its menu bar is a menu here.
            return menu::bar_items(&self.read(self.window.id)?.elements, true);
        };
        let at = self.levels.borrow().iter().position(|l| l.item == item.r);
        let at = match at {
            Some(at) => at,
            None => {
                // Asked for the first time, the item is not opened yet.
                let level = self.level(item);
                let mut levels = self.levels.borrow_mut();
                levels.push(level);
                levels.len() - 1
            }
        };
        let (spot, before, windows) = {
            let level = &self.levels.borrow()[at];
            let (before, windows) = (level.before.clone(), level.windows.clone());
            (level.spot.clone(), before, windows)
        };
        if let Some(spot) = spot {
            let tree = self.read_if_there(spot.window)?;
            return Ok(tree.and_then(|t| menu::shown_items(&t.elements, &spot.below)));
        }
        let (spot, says_open) = self.seek(&item.r, &before, &windows)?;
        let items = spot.as_ref().and_then(|spot| {
            let elements = self.engine.elements_of(spot.window)?;
            menu::shown_items(&elements, &spot.below)
        });
        self.levels.borrow_mut()[at].spot = spot;
        // Open, and nothing of it to be seen: it has to be closed again.
        Ok(items.or_else(|| says_open.then(Vec::new)))
    }

    fn shows(&self, opened: &[Element]) -> Result<bool> {
        match self.items(opened) {
            // More than one came up, so none can be used, but one is there.
            Err(e) if e.code == ErrorCode::Refused => Ok(true),
            items => Ok(items?.is_some()),
        }
    }

    fn rank(&self, item: &Element, name: &str) -> Option<u8> {
        menus::rank(item, name)
    }

    fn opens_menu(&self, item: &Element) -> Result<bool> {
        let all = self.engine.elements_of(self.home(&item.r));
        Ok(menus::expands(item) || all.is_some_and(|all| menu::has_menu_below(&all, &item.r)))
    }

    fn close_refusal(&self, item: &Element) -> Option<String> {
        let shortcuts = self.shortcuts(item);
        menus::close_refusal(item, shortcuts, &self.window, CLOSE_CHORD)
    }

    fn look(&self) -> View {
        let read = self.engine.force_read(self.window.id).is_ok();
        self.engine.view(self.window.id, read)
    }

    fn clear(&self) -> Result<()> {
        let still_free = self.engine.still_free();
        still_free()
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.window(self.window.id)
    }

    fn open(&self, item: &Element) -> Result<()> {
        let op = if menus::offers(item, "expand") {
            MenuOp::Expand
        } else {
            MenuOp::Invoke
        };
        // Whether it opened is read from the screen, whatever the app says.
        match self.run(item, op) {
            (true, _) => Ok(()),
            (false, done) => done.map(|_| ()),
        }
    }

    fn press(&self, item: &Element) -> Result<bool> {
        let op = if menus::offers(item, "invoke") {
            MenuOp::Invoke
        } else if menus::offers(item, "toggle") {
            MenuOp::Toggle
        } else if menus::offers(item, "select") {
            MenuOp::Select
        } else {
            return Err(Error::refused(format!(
                "{} has no action to press it with",
                item.r
            )));
        };
        let (out, done) = self.run(item, op);
        let (busy, error) = menus::after_press(out, done)?;
        *self.press_error.borrow_mut() = error;
        Ok(busy)
    }

    fn press_error(&self) -> Option<String> {
        self.press_error.borrow().clone()
    }

    fn close(&self, opened: &[Element], again: bool) -> Result<()> {
        let Some(item) = opened.last() else {
            return Ok(());
        };
        if !again && menus::offers(item, "expand") {
            match self.run(item, MenuOp::Collapse).1 {
                // Not every item that opens its menu can close it, and one
                // whose menu went meanwhile refuses too.
                Err(e) if e.code == ErrorCode::Refused => {}
                done => return done.map(|_| ()),
            }
        }
        // Escape closes the innermost open menu.
        let in_front = || {
            let front = winlist::foreground();
            front == self.window.id || self.popups.borrow().contains(&front)
        };
        menus::escape(self, opened, in_front, || deskhawk_input::press("escape"))
    }

    fn elapsed(&self) -> Duration {
        self.began.elapsed()
    }

    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// Lets what is in a window keep its refs until the step is over: by them
/// the looks before and after are compared.
struct SameRefs<'a>(&'a Engine, u64);

impl<'a> SameRefs<'a> {
    fn new(engine: &'a Engine, window: u64) -> Self {
        lock(&engine.scene).refs.hold(window);
        SameRefs(engine, window)
    }
}

impl Drop for SameRefs<'_> {
    fn drop(&mut self) {
        lock(&self.0.scene).refs.release(self.1);
    }
}

/// Keeps the menus of a step out of the timeline.
///
/// While it lives, reads of the window are not compared with each other.
/// When it is dropped the model is put back as it was before the first menu
/// opened, so the next read finds what is really different by then.
struct Held<'a> {
    engine: &'a Engine,
    window: u64,
    before: Option<WindowModel>,
}

impl<'a> Held<'a> {
    fn new(engine: &'a Engine, window: u64) -> Self {
        let mut scene = lock(&engine.scene);
        scene.held.push(window);
        let before = scene.models.get(&window).cloned();
        Held {
            engine,
            window,
            before,
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut scene = lock(&self.engine.scene);
        if let Some(at) = scene.held.iter().position(|w| *w == self.window) {
            scene.held.swap_remove(at);
        }
        let unused = match (scene.models.get_mut(&self.window), self.before.take()) {
            (Some(now), Some(before)) => Some(std::mem::replace(now, before)),
            // A window that closed meanwhile does not come back.
            (None, before) => before,
            (Some(_), None) => None,
        };
        drop(scene);
        if let Some(model) = unused {
            self.engine.pool.dispose(model.handles);
        }
        self.engine.signals.mark(self.window);
    }
}

impl Engine {
    /// The same question as `still_clear`, for a thread of the pool.
    pub(super) fn last_look(&self) -> impl Fn() -> Result<()> + Send + 'static {
        let guard = self.guard.clone();
        let pause_ms = self.cfg.guard.pause_ms;
        move || match &guard {
            Some(guard) if guard.stopped() => Err(Error::new(
                ErrorCode::Stopped,
                guard.stop_reason().unwrap_or_else(|| "stopped".to_string()),
            )),
            Some(guard) if guard.user_active_within(pause_ms) => Err(Error::new(
                ErrorCode::Paused,
                "the person started using the mouse or keyboard",
            )),
            _ => Ok(()),
        }
    }

    /// The elements of a window as they were read last.
    fn elements_of(&self, window: u64) -> Option<Vec<Element>> {
        let scene = lock(&self.scene);
        scene.models.get(&window).map(|m| m.elements.clone())
    }

    /// What there is to see of a window that was just read, `read` being
    /// whether that worked. Of one whose tree says nothing worth using only
    /// its picture could tell what a menu item did.
    fn view(&self, window: u64, read: bool) -> View {
        let (elements, partial) = {
            let scene = lock(&self.scene);
            let model = scene.models.get(&window).filter(|m| read && m.has_tree);
            (
                model.map(|m| m.elements.clone()),
                model.is_some_and(|m| m.truncated),
            )
        };
        View {
            elements,
            partial,
            windows: Some(winlist::list_windows()),
        }
    }

    /// A menu step that began at `began`.
    pub(super) fn menu_step(
        &self,
        began: Instant,
        window: &WindowSel,
        path: &[String],
        bounds: &dyn Bounds,
        mut result: StepResult,
    ) -> StepResult {
        if let Err(stop) = self.try_menu(began, window, path, bounds, &mut result) {
            stop.tell(&mut result);
        }
        result
    }

    fn try_menu(
        &self,
        began: Instant,
        window: &WindowSel,
        path: &[String],
        bounds: &dyn Bounds,
        result: &mut StepResult,
    ) -> std::result::Result<(), Stop> {
        let failed = |e: Error| Stop::from_error("input", e);
        menu::check_path(path).map_err(failed)?;
        let what = "can be used for `menu`";
        let (info, turn) = self.window_for_turn(window, what).map_err(failed)?;
        let id = info.id;
        // A program that hangs would bring its window back when it wakes up,
        // which can be long after this step and after a stop. One whose
        // window is in front is asked for nothing here, and is waited for.
        let asks = winlist::is_minimized(id) || winlist::foreground() != id;
        if asks && crate::desk::hangs(id) {
            return Err(failed(Error::timeout(
                "the program of this window does not answer, so nothing was asked of it: it would do it only when it wakes up",
            )));
        }
        let seq0 = self.timeline.seq();
        let still_free = self.still_free();
        let (limit, ask_limit) = Question::new();
        let look = move || {
            ask_limit()?;
            // The waits are part of the step's time.
            menu::in_time(began.elapsed())?;
            still_free()
        };
        self.front_once(id, look, &|| limit.answer(|| bounds.window(id)))?;
        if info.minimized {
            wait_until_back(&Placed {
                engine: self,
                bounds,
                id,
                began,
            });
        }
        let _refs = SameRefs::new(self, id);
        let read = self.force_read(id).is_ok();
        self.track(id);
        let closed = self.view(id, read);
        let bar = Bar {
            engine: self,
            bounds,
            window: info.clone(),
            began,
            levels: RefCell::new(Vec::new()),
            popups: RefCell::new(Vec::new()),
            press_error: RefCell::new(None),
        };
        let held = Held::new(self, id);
        let walked = menu::walk(&bar, path);
        drop(held);
        drop(bar);
        let pressed = walked.map_err(|why| Stop {
            effect: why.effect,
            code: why.code,
            detail: why.detail,
            route: "pattern",
        })?;
        drop(turn);
        let (changes, read) = self.settle(&self.input_ran(Some(id), seq0, false));
        // An app can answer once more and then be busy with what the item
        // does, and that answer says nothing of what came of it.
        let current = !winlist::exists(id) || {
            let info = winlist::window_info_one(winlist::hwnd_of(id));
            self.ensure_current(&info).is_ok()
        };
        let mut after = self.view(id, read);
        after.partial |= !current;
        let on_screen = || Ok(winlist::list_windows());
        (result.effect, result.detail) = menu::verdict(&info, &pressed, &closed, &after, on_screen);
        result.route = "pattern".to_string();
        result.changes = changes;
        Ok(())
    }
}
