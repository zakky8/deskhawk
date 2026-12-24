//! `menu`: the menu bar of a window, opened level by level through the
//! actions its items offer. What is pressed and what is not, and how long
//! it may take, is in `deskhawk_core::menu`, the same on every system.
//! Where the menu is that an item opened, is told in `crate::menus`.
//!
//! Run for real on the classic menu bar of the test window, by
//! `tests/real_steps.rs`.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::gate::{Gate, Question};
use deskhawk_core::menu::{self, Menus, View};
use deskhawk_core::place::wait_until_back;
use deskhawk_core::{
    Bounds, Element, Error, ErrorCode, Result, Step, StepResult, WindowInfo, WindowSel,
};
use deskhawk_scene::scene::RefState;
use windows::Win32::UI::Accessibility::IUIAutomationElement;
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenu, GetMenuItemCount, GetMenuItemInfoW, GetMenuState, GetMenuStringW, HMENU,
    MENUITEMINFOW, MF_BYCOMMAND, MF_CHECKED, MIIM_ID, MIIM_SUBMENU,
};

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
    /// The step, for the watcher.
    step: &'a Step,
    began: Instant,
    levels: RefCell<Vec<Level>>,
    /// The windows read in this step that are not listed.
    popups: RefCell<Vec<u64>>,
    press_error: RefCell<Option<String>>,
    /// See [`marked`], right before the press.
    was_marked: Cell<Option<bool>>,
}

/// Has this item of the classic menu bar of a window a check mark? The
/// system keeps those itself, so no program is asked. `None` for a menu that
/// the program made in another way, and when the number of the command does
/// not tell the item from others: the system answers for the first item with
/// that number, which can be another one or a new one in its place.
fn marked(window: u64, item: &Element) -> Option<bool> {
    let command = menus::command(item)?;
    // SAFETY: accepts any handle value.
    let bar = unsafe { GetMenu(winlist::hwnd_of(window)) };
    let mut text = [0u16; 512];
    // SAFETY: both accept any handle value and send no message; the buffer
    // is a local, passed with its length.
    let (state, length) = unsafe {
        (
            GetMenuState(bar, command, MF_BYCOMMAND),
            GetMenuStringW(bar, command, Some(&mut text), MF_BYCOMMAND),
        )
    };
    let text = String::from_utf16_lossy(&text[..length.clamp(0, 512) as usize]);
    // All bits are set when there is no such menu or item.
    (state != u32::MAX && menus::fits_text(&item.name, &text) && is_only_one(bar, command))
        .then_some(state & MF_CHECKED.0 != 0)
}

/// Has exactly one item of this menu and the menus below it this number?
fn is_only_one(bar: HMENU, command: u32) -> bool {
    /// No menu has as many. It ends the search in one that holds itself.
    const MOST: i32 = 10_000;
    let (mut found, mut looked) = (0, 0);
    let mut menus = vec![bar];
    while let Some(menu) = menus.pop() {
        // SAFETY: accepts any handle value; -1 when it is no menu.
        let count = unsafe { GetMenuItemCount(Some(menu)) }.max(0);
        looked += count + 1;
        if looked > MOST {
            return false;
        }
        for at in 0..count {
            let mut info = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_ID | MIIM_SUBMENU,
                ..Default::default()
            };
            // SAFETY: the out pointer is a local whose size is set as asked for.
            if unsafe { GetMenuItemInfoW(menu, at as u32, true, &mut info) }.is_err() {
                // It changes right now.
                return false;
            }
            found += i32::from(info.wID == command);
            if !info.hSubMenu.is_invalid() {
                menus.push(info.hSubMenu);
            }
        }
    }
    found == 1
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
        self.run_by(item, op, uia::menu_op)
    }

    /// The same, where `act` does it. It asks the question it is given right
    /// before the request goes out.
    fn run_by(
        &self,
        item: &Element,
        op: MenuOp,
        act: impl FnOnce(&IUIAutomationElement, MenuOp, &dyn Fn() -> Result<()>) -> Result<()>
            + Send
            + 'static,
    ) -> (bool, Result<bool>) {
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
            act(&element.0, op, &now)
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

    /// Tell the watcher, unless something speaks against the press by now.
    fn about_to_press(&self, item: &Element) -> bool {
        let still = self.allowed().and_then(|()| self.clear());
        still.is_ok() && self.engine.tell_of_item(self.step, self.window.id, item)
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

    fn may_press(&self, item: &Element) -> Result<()> {
        self.bounds.item(self.window.id, item)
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
        self.was_marked.set(marked(self.window.id, item));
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
        let halted = Arc::clone(&self.halted);
        #[cfg(test)]
        let active = Arc::clone(&self.stand_in.active);
        move || match &guard {
            // Without a guard the engine keeps a stop by itself.
            None if lock(&halted).is_some() => Err(Error::new(
                ErrorCode::Stopped,
                lock(&halted).clone().unwrap_or_default(),
            )),
            #[cfg(test)]
            None if active.load(std::sync::atomic::Ordering::SeqCst) => {
                Err(Error::new(ErrorCode::Paused, "a stand-in"))
            }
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
        let step = Step::Menu {
            window: window.clone(),
            path: path.to_vec(),
        };
        let (info, turn) = self.window_for_turn(&step, window, what).map_err(failed)?;
        result.window = Some(info.id);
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
            step: &step,
            began,
            levels: RefCell::new(Vec::new()),
            popups: RefCell::new(Vec::new()),
            press_error: RefCell::new(None),
            was_marked: Cell::new(None),
        };
        let held = Held::new(self, id);
        let walked = menu::walk(&bar, path);
        drop(held);
        let was_marked = bar.was_marked.get();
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
        let marks = (was_marked, marked(id, &pressed.item));
        let on_screen = || Ok(winlist::list_windows());
        (result.effect, result.detail) =
            menus::came_of_it(&info, pressed, &closed, after, marks, on_screen);
        result.route = "pattern".to_string();
        result.changes = changes;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{put_control, the_desktop};
    use super::super::window::tests::{held_up, Only};
    use super::*;
    use deskhawk_core::{Anywhere, Effect, Rect, StepNotice, StepWatcher};
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::*;

    #[derive(Default)]
    struct Places(std::sync::Mutex<Vec<Option<Rect>>>);

    impl StepWatcher for Places {
        fn begins(&self, notice: &StepNotice) {
            lock(&self.0).push(notice.place);
        }
        fn ends(&self, _: &StepResult) {}
    }

    /// No window has this item, so nothing can be pressed.
    fn item(rect: Rect) -> Element {
        Element {
            r: "e999".into(),
            role: "menuitem".into(),
            name: "Save".into(),
            value: None,
            rect,
            depth: 1,
            enabled: true,
            focused: false,
            offscreen: false,
            password: false,
            states: Vec::new(),
            actions: vec!["invoke".into()],
            aid: String::new(),
        }
    }

    fn bar<'a>(engine: &'a Engine, step: &'a Step, id: u64) -> Bar<'a> {
        Bar {
            engine,
            bounds: &Anywhere,
            window: WindowInfo {
                id,
                title: "Notes".into(),
                app: "notes".into(),
                pid: 1,
                rect: Rect::new(1, 1, 9, 9),
                focused: false,
                minimized: false,
                accessible: true,
            },
            step,
            began: Instant::now(),
            levels: RefCell::default(),
            popups: RefCell::default(),
            press_error: RefCell::default(),
            was_marked: Cell::default(),
        }
    }

    /// Ask again while the person at this PC happens to hold a mouse button.
    fn hands_off<T>(ask: impl Fn() -> T) -> T {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let before = deskhawk_input::no_button_down().is_ok();
            let told = ask();
            let free = before && deskhawk_input::no_button_down().is_ok();
            if free || Instant::now() >= until {
                return told;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_menu_step_asks_the_limit_about_its_own_window() {
        let engine = Engine::bare();
        let step = Step::Wait { ms: 1 };
        let asked = |id| {
            let mut bar = bar(&engine, &step, id);
            bar.bounds = &Only(7);
            bar.allowed().map_err(|e| e.code)
        };
        assert_eq!(asked(7), Ok(()));
        assert_eq!(asked(8), Err(ErrorCode::OutOfScope));
    }

    /// The item is the desktop, and nothing is asked of it: what would press
    /// it only asks the last question and notes that it may.
    #[test]
    fn the_last_look_before_an_action_asks_the_limit_the_stop_the_person_and_the_time() {
        // SAFETY: a plain question.
        let there = winlist::id_of(unsafe { GetDesktopWindow() });
        let step = Step::Wait { ms: 1 };
        let run = |engine: &Engine, bounds: &dyn Bounds, op, late: Duration| {
            let r = put_control(engine, there, false, vec![the_desktop(engine)]);
            let item = Element {
                r,
                ..item(Rect::new(1, 1, 9, 9))
            };
            let mut bar = bar(engine, &step, there);
            bar.bounds = bounds;
            bar.began = Instant::now().checked_sub(late).expect("a moment ago");
            let went = Arc::new(AtomicBool::new(false));
            let goes = Arc::clone(&went);
            let (out, done) = bar.run_by(&item, op, move |_, _, now| {
                now()?;
                goes.store(true, Ordering::SeqCst);
                Ok(())
            });
            assert_eq!(out, went.load(Ordering::SeqCst));
            (out, done.map_err(|e| e.code))
        };
        let (invoke, soon) = (MenuOp::Invoke, Duration::ZERO);
        let engine = Engine::bare();
        let free = hands_off(|| run(&engine, &Only(there), invoke, soon));
        assert_eq!(free, (true, Ok(false)));
        let outside = run(&engine, &Only(there + 1), invoke, soon);
        assert_eq!(outside, (false, Err(ErrorCode::OutOfScope)));
        let late = hands_off(|| run(&engine, &Anywhere, invoke, menu::TIME));
        assert_eq!(late, (false, Err(ErrorCode::Timeout)));
        // What was opened is closed again, however late it is.
        let closes = hands_off(|| run(&engine, &Anywhere, MenuOp::Collapse, menu::TIME));
        assert_eq!(closes, (true, Ok(false)));

        engine.stand_in.active.store(true, Ordering::SeqCst);
        let person = run(&engine, &Anywhere, invoke, soon);
        assert_eq!(person, (false, Err(ErrorCode::Paused)));
        engine.stop("a test");
        let stopped = run(&engine, &Anywhere, invoke, soon);
        assert_eq!(stopped, (false, Err(ErrorCode::Stopped)));
    }

    /// This thread made the window and answers for it only while it waits for
    /// nothing else. The limit is the next to say no, so nothing is asked of
    /// the window in any case.
    #[test]
    fn a_window_whose_program_hangs_is_not_asked_to_the_front() {
        deskhawk_input::ensure_dpi_aware();
        let made = winlist::tests::far_window(w!("DhHangTest"), WINDOW_EX_STYLE(0), 28_650);
        let window = WindowSel::Id(winlist::id_of(made.0));
        let engine = Engine::bare();
        let step = || {
            let result = StepResult {
                index: 0,
                step: String::new(),
                effect: Effect::NoChange,
                route: String::new(),
                detail: String::new(),
                error: None,
                changes: Vec::new(),
                ms: 0.0,
                window: None,
            };
            let path = ["Save".to_string()];
            engine.menu_step(Instant::now(), &window, &path, &Only(0), result)
        };
        let r = step();
        assert_eq!(r.error, Some(ErrorCode::OutOfScope), "{}", r.detail);
        assert_eq!(r.window, Some(winlist::id_of(made.0)), "for the log");
        let r = std::thread::scope(|s| s.spawn(step).join()).expect("a result");
        assert_eq!(r.error, Some(ErrorCode::Timeout), "{}", r.detail);
        assert!(r.detail.contains("does not answer"), "{}", r.detail);
    }

    #[test]
    fn the_place_of_an_item_is_told_before_it_is_pressed() {
        let engine = Engine::bare();
        let watcher = Arc::new(Places::default());
        engine.watcher.set(Some(watcher.clone()));
        let rect = Rect::new(1, 1, 9, 9);
        let item = item(rect);
        let step = Step::Menu {
            window: WindowSel::Id(7),
            path: vec!["Save".into()],
        };
        let mut bar = bar(&engine, &step, 7);
        // Not of one that something speaks against.
        bar.bounds = &Only(8);
        assert!(!bar.about_to_press(&item));
        assert!(lock(&watcher.0).is_empty());
        bar.bounds = &Only(7);
        assert!(hands_off(|| bar.about_to_press(&item)));
        let told = lock(&watcher.0).clone();
        assert!(!told.is_empty() && told.iter().all(|place| *place == Some(rect)));
        // The press comes right after the last read, with no wait between.
        assert!(bar.press(&item).is_err());
        assert_eq!(lock(&watcher.0).len(), told.len());
        engine.stop("a test");
        assert!(!bar.about_to_press(&item));
        assert_eq!(lock(&watcher.0).len(), told.len());
    }

    /// The menu is a real one, on a window far from every screen, and is
    /// never opened. The item loses its mark while the watcher holds the step.
    #[test]
    fn the_mark_of_an_item_is_read_after_the_watcher_held_the_step() {
        // Before the window is made, or it is not where it says once another
        // test does this.
        deskhawk_input::ensure_dpi_aware();
        let made = winlist::tests::far_window(w!("DhMarkTest"), WINDOW_EX_STYLE(0), 28_600);
        let id = winlist::id_of(made.0);
        // SAFETY: a new menu, which goes with the window of this thread.
        let menu = unsafe {
            let menu = CreateMenu().expect("a menu");
            AppendMenuW(menu, MF_STRING | MF_CHECKED, 305, w!("Save")).expect("an item");
            SetMenu(made.0, Some(menu)).expect("a menu bar");
            menu.0 as usize
        };
        let item = Element {
            aid: "305".into(),
            ..item(Rect::new(1, 1, 9, 9))
        };
        let step = Step::Menu {
            window: WindowSel::Id(id),
            path: vec!["Save".into()],
        };
        let pressed = |engine: &Engine| {
            let bar = bar(engine, &step, id);
            let told = hands_off(|| bar.about_to_press(&item));
            assert_eq!(told, engine.watcher.is_set());
            assert!(bar.press(&item).is_err());
            bar.was_marked.get()
        };
        assert_eq!(pressed(&Engine::bare()), Some(true));
        let held = held_up(move |_| {
            // SAFETY: the menu lives until the end of the test.
            unsafe { CheckMenuItem(HMENU(menu as *mut _), 305, MF_UNCHECKED.0) };
        });
        assert_eq!(pressed(&held), Some(false));
        let other = Element {
            aid: "306".into(),
            ..item.clone()
        };
        assert_eq!(marked(id, &other), None);
    }

    /// A real menu again, never opened, on a window far from every screen.
    #[test]
    fn a_mark_is_told_only_of_the_item_that_has_the_name_and_the_number_alone() {
        deskhawk_input::ensure_dpi_aware();
        let made = winlist::tests::far_window(w!("DhMarksTest"), WINDOW_EX_STYLE(0), 28_620);
        let id = winlist::id_of(made.0);
        type Items = [(u32, PCWSTR, bool)];
        // Two menus in the bar, with these items.
        let show = |first: &Items, second: &Items| {
            // SAFETY: new menus, which go with the window of this thread or
            // are destroyed once another bar took their place.
            unsafe {
                let old = GetMenu(made.0);
                let bar = CreateMenu().expect("a menu");
                for items in [first, second] {
                    let menu = CreatePopupMenu().expect("a menu");
                    for (number, text, on) in items {
                        let mark = if *on { MF_CHECKED } else { MF_UNCHECKED };
                        AppendMenuW(menu, MF_STRING | mark, *number as usize, *text)
                            .expect("an item");
                    }
                    AppendMenuW(bar, MF_POPUP, menu.0 as usize, w!("&Menu")).expect("a menu");
                }
                SetMenu(made.0, Some(bar)).expect("a menu bar");
                let _ = DestroyMenu(old);
            }
        };
        let mark = |name: &str| {
            let item = Element {
                aid: "305".into(),
                name: name.into(),
                ..item(Rect::new(1, 1, 9, 9))
            };
            marked(id, &item)
        };
        let (grid, ruler) = (w!("&Grid\tCtrl+G"), w!("&Ruler"));
        show(&[(304, ruler, false)], &[(305, grid, true)]);
        assert_eq!(mark("Grid"), Some(true));
        assert_eq!(mark("Grid\tCtrl+G"), Some(true));
        assert_eq!(mark("Ruler"), None, "it has another number");
        // Two items have the number, with two names and with one.
        show(&[(305, grid, false)], &[(305, ruler, true)]);
        assert_eq!((mark("Grid"), mark("Ruler")), (None, None));
        show(&[(305, grid, false)], &[(305, grid, true)]);
        assert_eq!(mark("Grid"), None);
        // Another item took the number after the press.
        show(&[(305, w!("Other"), true)], &[]);
        assert_eq!((mark("Grid"), mark("Other")), (None, Some(true)));
    }
}
