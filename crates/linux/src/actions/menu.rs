//! `menu`: the menu bar of a window, opened level by level through the
//! actions its items offer. What is pressed and what is not, and how long
//! it may take, is in `deskhawk_core::menu`, the same on every system.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::closing;
use deskhawk_core::gate::{Gate, Question};
use deskhawk_core::menu::{self, Menus, View};
use deskhawk_core::place::wait_until_back;
use deskhawk_core::{Bounds, Element, Error, ErrorCode, Result, StepResult, WindowInfo, WindowSel};
use deskhawk_scene::keys;
use deskhawk_scene::rank::match_rank;

use super::window::{still_free, Placed};
use super::Stop;
use crate::engine::{lock, Engine, WindowModel, LIST_FRESH};
use crate::session::SessionKind;
use crate::system::{Handle, MenuOp};
use crate::winlog;

/// The menu bar of one window, for one step.
struct Bar<'a> {
    engine: &'a Engine,
    bounds: &'a dyn Bounds,
    window: WindowInfo,
    began: Instant,
    /// The way to the menu whose items were read last.
    read: RefCell<Vec<Element>>,
    /// The object behind the item that was pressed.
    pressed: RefCell<Option<Handle>>,
    /// It was pressed with a key.
    by_key: Cell<bool>,
}

fn another_in_front() -> Error {
    Error::refused("another window came to the front")
}

/// What to do with a key for a menu after the last look at that menu.
fn if_shown(shows: Result<bool>) -> Result<()> {
    if shows? {
        return Ok(());
    }
    Err(Error::refused("the menu closed, so no key was sent"))
}

impl Bar<'_> {
    fn handle(&self, item: &Element) -> Result<Handle> {
        Ok(self.engine.resolve_ref(&item.r)?.handle)
    }

    /// Is the program still one that may be used? This is for the last looks,
    /// after `allowed`: to find the window anew every app can be asked for its
    /// own, and in that time the menu can close.
    fn still_allowed(&self) -> Result<()> {
        self.bounds.program(&self.window.app)
    }

    /// Run one of the item's own actions. Says first whether the request
    /// went out to the app, then what came of it: `Ok(true)` when the app
    /// was still busy with it when the engine stopped waiting.
    fn run(&self, item: &Handle, op: MenuOp) -> (bool, Result<bool>) {
        let gate = Arc::new(Gate::default());
        let through = Arc::clone(&gate);
        let hub = Arc::clone(&self.engine.hub);
        let server = Arc::clone(&self.engine.sys);
        let began = self.began;
        let (limit, ask_limit) = Question::new();
        // To find out which action the item offers takes the app some time,
        // so all of this is asked once more after that.
        let now = move || {
            ask_limit()?;
            still_free(&hub, &*server)?;
            if op != MenuOp::Close {
                menu::in_time(began.elapsed())?;
            }
            if through.pass() {
                Ok(())
            } else {
                Err(Error::timeout("nobody waits for this any more"))
            }
        };
        let (sys, item) = (Arc::clone(&self.engine.sys), item.clone());
        let seq0 = self.engine.timeline.seq();
        let answer = || limit.answer(|| self.still_allowed());
        let done = self
            .engine
            .aside(&gate, seq0, &answer, move || sys.menu_op(&item, op, &now));
        (gate.passed(), done)
    }

    /// Choose the item in its menu and press Enter.
    fn press_by_key(&self, item: &Element, handle: &Handle) -> Result<bool> {
        let all = self.engine.elements_of(self.window.id).unwrap_or_default();
        let bar = menu::bar_items(&all, false)?.unwrap_or_default();
        if bar.iter().any(|e| e.r == item.r) {
            return Err(Error::refused(format!(
                "{0} {1} stands in the menu bar itself and has no menu; in this app it is used with click {0}",
                item.r,
                menu::shown(&item.name)
            )));
        }
        let front = self.has_keys()?;
        self.engine.sys.choose(handle, &|| {
            self.still_allowed()?;
            self.clear()?;
            menu::in_time(self.began.elapsed())
        })?;
        self.by_key.set(true);
        let menu = self.read.borrow().clone();
        let in_time = || menu::in_time(self.began.elapsed());
        self.key("enter", front, &menu, &in_time)
    }

    /// A key goes to the window in front, so that has to be the one with the
    /// menu. Tells what the window manager calls it. The list of windows can
    /// take its time, and with no menu open any more the key would go to the
    /// window itself: so the menu is looked at after this.
    fn has_keys(&self) -> Result<u32> {
        let front = self.engine.sys.in_front();
        let list = self.engine.windows(Duration::ZERO)?;
        if winlog::foreground(&list) != self.window.id {
            return Err(another_in_front());
        }
        Ok(front)
    }

    /// The last look at the menu that the last item of `opened` opened, right
    /// before a key goes to it.
    ///
    /// A read of the whole window takes its time, and a new list of the
    /// windows can be made after it, which can take long: the menu can close
    /// in all that time. So one of its items is asked once more, by itself,
    /// when all of that is done.
    fn still_shows(&self, opened: &[Element]) -> Result<bool> {
        let items = self.items(opened)?.unwrap_or_default();
        let Some(item) = items.first() else {
            return Ok(false);
        };
        // This can list the windows as well, so it comes before the question.
        let item = self.handle(item)?;
        match self.engine.sys.shows(&item) {
            // An item that is gone went with its menu.
            Err(e) if matches!(e.code, ErrorCode::StaleRef | ErrorCode::NotFound) => Ok(false),
            shows => shows,
        }
    }

    /// Press a key for the menu that the last item of `opened` opened, in the
    /// window `front`. `Ok(true)` when the key went out and the server did not
    /// say that it arrived.
    fn key(
        &self,
        chord: &str,
        front: u32,
        opened: &[Element],
        in_time: &dyn Fn() -> Result<()>,
    ) -> Result<bool> {
        let out = Cell::new(false);
        let now = || {
            // This look takes the app some time, so the rest comes after it.
            // Nothing of the rest asks an app or lists the windows.
            if_shown(self.still_shows(opened))?;
            if self.engine.sys.in_front() != front {
                return Err(another_in_front());
            }
            self.still_allowed()?;
            self.clear()?;
            in_time()?;
            out.set(true);
            Ok(())
        };
        match self.engine.sys.menu_key(&keys::parse_chord(chord)?, &now) {
            Err(_) if out.get() => Ok(true),
            done => done.map(|()| false),
        }
    }

    /// The pressed item as it is now, when the app tells of it no more once
    /// its menu is closed.
    fn again(&self, item: &Element, elements: &[Element]) -> Option<Element> {
        if elements.iter().any(|e| e.r == item.r) {
            return None;
        }
        let handle = self.pressed.borrow().clone()?;
        let on = self.engine.sys.is_checked(&handle, &item.name).ok()?;
        // One of a group is called selected, any other that can be checked
        // is called one or the other of the two.
        let toggles = item.states.iter().any(|s| s.ends_with("checked"));
        let is = match (toggles, on) {
            (true, true) => Some("checked"),
            (true, false) => Some("unchecked"),
            (false, on) => on.then_some("selected"),
        };
        let mut item = item.clone();
        item.states = is.map(str::to_string).into_iter().collect();
        Some(item)
    }
}

impl Menus for Bar<'_> {
    fn items(&self, opened: &[Element]) -> Result<Option<Vec<Element>>> {
        *self.read.borrow_mut() = opened.to_vec();
        self.engine.force_read(self.window.id)?;
        let all = self.engine.elements_of(self.window.id).unwrap_or_default();
        match opened.last() {
            Some(item) => Ok(menu::shown_items(&all, &item.r)),
            None => menu::bar_items(&all, false),
        }
    }

    fn rank(&self, item: &Element, name: &str) -> Option<u8> {
        match_rank(item, &name.to_lowercase(), None)
    }

    fn opens_menu(&self, item: &Element) -> Result<bool> {
        let all = self.engine.elements_of(self.window.id).unwrap_or_default();
        if menu::has_menu_below(&all, &item.r) {
            return Ok(true);
        }
        self.engine.sys.opens_menu(&self.handle(item)?)
    }

    fn close_refusal(&self, item: &Element) -> Option<String> {
        let shortcuts = self
            .handle(item)
            .and_then(|item| self.engine.sys.shortcuts(&item));
        // It may be the shortcut that tells that the item ends the app, so
        // an item whose shortcut could not be told is refused as well.
        match shortcuts {
            Ok(shortcuts) => closing::close_refusal(item, &shortcuts, &self.window, "alt+f4"),
            Err(e) if e.code == ErrorCode::Timeout => Some(closing::cannot_tell(item)),
            Err(e) => Some(closing::cannot_ask(item, &e)),
        }
    }

    fn look(&self) -> View {
        let read = self.engine.force_read(self.window.id);
        self.engine
            .view(self.window.id, read.is_ok_and(|read| read.has_tree))
    }

    fn clear(&self) -> Result<()> {
        still_free(&self.engine.hub, &*self.engine.sys)
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.window(self.window.id)
    }

    fn may_press(&self, item: &Element) -> Result<()> {
        self.bounds.item(self.window.id, item)
    }

    fn open(&self, item: &Element) -> Result<()> {
        // Whether it opened is read from the window, whatever the app says.
        match self.run(&self.handle(item)?, MenuOp::Open) {
            (true, _) => Ok(()),
            (false, Err(e)) if e.code == ErrorCode::Refused => Err(Error::unsupported(format!(
                "{} {} has a menu, but the app offers no action that opens it",
                item.r,
                menu::shown(&item.name)
            ))),
            (false, done) => done.map(|_| ()),
        }
    }

    fn press(&self, item: &Element) -> Result<bool> {
        let handle = self.handle(item)?;
        *self.pressed.borrow_mut() = Some(handle.clone());
        if self.engine.sys.pressed_by_key(&handle)? {
            return self.press_by_key(item, &handle);
        }
        match self.run(&handle, MenuOp::Press) {
            // An app that did not answer in time may be running the command,
            // and one that is gone has most likely run it.
            (true, Err(e)) if e.code != ErrorCode::Refused => Ok(true),
            (_, done) => done,
        }
    }

    fn close(&self, opened: &[Element], again: bool) -> Result<()> {
        let Some(item) = opened.last() else {
            return Ok(());
        };
        if !again {
            match self.run(&self.handle(item)?, MenuOp::Close).1 {
                // An app that offers no action for it closes its innermost
                // menu on Escape.
                Err(e) if e.code == ErrorCode::Refused => {}
                done => return done.map(|_| ()),
            }
        }
        let front = self.has_keys()?;
        if !self.shows(opened)? {
            return Ok(());
        }
        self.key("escape", front, opened, &|| Ok(())).map(|_| ())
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
        // A window that closed meanwhile does not come back.
        if let (Some(now), Some(before)) = (scene.models.get_mut(&self.window), self.before.take())
        {
            *now = before;
        }
        drop(scene);
        self.engine.signals.mark(self.window);
    }
}

impl Engine {
    /// The elements of a window as they were read last.
    fn elements_of(&self, window: u64) -> Option<Vec<Element>> {
        let scene = lock(&self.scene);
        scene.models.get(&window).map(|m| m.elements.clone())
    }

    /// What there is to see of a window that was just read, `readable` being
    /// whether that read found anything. That an app which does not answer
    /// any more has no new window is no sign that none opened.
    fn view(&self, window: u64, readable: bool) -> View {
        let windows = self.windows(LIST_FRESH).ok();
        let scene = lock(&self.scene);
        let model = scene.models.get(&window).filter(|_| readable);
        let cut = model.is_some_and(|m| m.truncated);
        View {
            elements: model.map(|m| m.elements.clone()),
            partial: cut || self.sys.is_silent(window),
            windows,
        }
    }

    /// A menu step that began at `began`.
    pub(crate) fn menu_step(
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
        // First, so that nobody waits for a step this session cannot do.
        if let Some(kind) = self.sys.no_desk() {
            return Err(Stop::refused(
                ErrorCode::Unsupported,
                if kind == SessionKind::Wayland {
                    "an open menu takes the mouse and the keyboard, and Wayland does not tell whether the person is using them"
                } else {
                    "an open menu takes the mouse and the keyboard, and without an X11 display it cannot be told whether the person is using them"
                },
            ));
        }
        // Some apps take a menu item only from the keyboard, and only a key
        // closes their menus.
        if !self.sys.caps().input {
            return Err(Stop::refused(
                ErrorCode::Unsupported,
                self.sys.why_no_input(),
            ));
        }
        let failed = |e: Error| Stop::from_error("input", e);
        menu::check_path(path).map_err(failed)?;
        let info = self.resolve(window).map_err(failed)?;
        let turn = self.clear_for_window()?;
        result.window = Some(info.id);
        let id = info.id;
        let seq0 = self.timeline.seq();
        self.front_once(id, &|| {
            bounds.window(id)?;
            // The waits are part of the step's time.
            menu::in_time(began.elapsed())?;
            still_free(&self.hub, &*self.sys)
        })?;
        if info.minimized {
            wait_until_back(&Placed {
                engine: self,
                bounds,
                id,
                began,
            });
            // A list made on the way tells where it was then.
            self.hub.windows_dirty();
        }
        let _refs = SameRefs::new(self, id);
        let readable = self.force_read(id).is_ok_and(|read| read.has_tree);
        self.track(id);
        let closed = self.view(id, readable);
        let bar = Bar {
            engine: self,
            bounds,
            window: info,
            began,
            read: RefCell::default(),
            pressed: RefCell::new(None),
            by_key: Cell::new(false),
        };
        let held = Held::new(self, id);
        let walked = menu::walk(&bar, path);
        drop(held);
        drop(turn);
        let pressed = walked.map_err(|why| Stop {
            effect: why.effect,
            code: why.code,
            detail: why.detail,
            route: "pattern",
        })?;
        let (changes, readable) = self.settle(&self.input_ran(Some(id), seq0, false));
        let mut after = self.view(id, readable);
        if let Some(elements) = &mut after.elements {
            elements.extend(bar.again(&pressed.item, elements));
        }
        (result.effect, result.detail) =
            menu::verdict(&bar.window, &pressed, &closed, &after, || self.on_screen());
        let route = if bar.by_key.get() { "input" } else { "pattern" };
        result.route = route.to_string();
        result.changes = changes;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_for_a_menu_that_was_just_seen_open() {
        assert_eq!(if_shown(Ok(true)), Ok(()));
        let e = if_shown(Ok(false)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused);
        assert!(e.message.contains("no key was sent"));
        // An app that does not say so gets no key either.
        let mute = Error::timeout("the app did not answer");
        assert_eq!(if_shown(Err(mute.clone())), Err(mute));
    }
}
