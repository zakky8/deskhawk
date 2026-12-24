//! `menu`: the menu bar of a window's app, opened level by level through the
//! actions its items offer. What is pressed and what is not, and how long it
//! may take, is in `deskhawk_core::menu`, the same on every system.
//!
//! The menu bar of a Mac belongs to the app and is in no window's tree, so
//! its items are read here and not by the engine's reader. Each menu is
//! really opened: only then does an app check which of its items can be used
//! (`menuNeedsUpdate` and `performActionForItem(at:)` in Apple's
//! documentation, read 2026-12-22), and a disabled item must not be pressed.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use deskhawk_core::closing;
use deskhawk_core::menu::{self, Menus, View, MAX_LEVELS};
use deskhawk_core::place::wait_until_back;
use deskhawk_core::{Bounds, Element, Error, ErrorCode, Result, StepResult, WindowInfo, WindowSel};
use deskhawk_scene::scene::{self, RawNode};

use super::window::Placed;
use super::{told_where, Behind, Stop, CAME_TO_FRONT, CLOSE_CHORD};
use crate::engine::{lock, Engine};
use crate::find::match_rank;
use crate::sys::{Handle, MenuNode, MenuOp};
use crate::{keycodes, plan};

/// The refs of the items at one level of a window's menus. They tell equal
/// names apart in a reply and are gone when the step ends. No window has
/// such an id: a real one fits in 32 bits.
fn refs_of_level(window: u64, level: usize) -> u64 {
    ((level as u64 + 1) << 32) | (window & u64::from(u32::MAX))
}

/// A list of the windows that took longer than this may have waited for an app.
/// A menu that was seen open before that is looked at again.
const LISTED_AT_ONCE: Duration = Duration::from_millis(100);
/// So often is a menu looked at before one Escape.
const LOOKS: usize = 3;

/// A step's hold on its window. Until it ends every look at the window is
/// one at this live element: once it is out of the Dock, another window of
/// the app can be like it in all that a list tells. And what is in the window
/// keeps its refs, by which the looks are compared.
struct Held<'a>(&'a Engine, u64);

impl<'a> Held<'a> {
    fn new(engine: &'a Engine, window: u64, element: Handle) -> Self {
        engine.sys.hold_window(window, Some(element));
        lock(&engine.scene).refs.hold(window);
        Held(engine, window)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.sys.hold_window(self.1, None);
        lock(&self.0.scene).refs.release(self.1);
    }
}

/// The refs that a step gives to the items of its window's menus. They are
/// forgotten before the step gives up its turn: the next one can use the same
/// menus, and its refs are kept under the same numbers.
struct Levels<'a>(&'a Engine, u64);

impl Drop for Levels<'_> {
    fn drop(&mut self) {
        let mut scene = lock(&self.0.scene);
        for level in 0..=MAX_LEVELS {
            scene.refs.forget_window(refs_of_level(self.1, level));
        }
    }
}

/// The menu bar of one window's app, for one step.
struct Bar<'a> {
    engine: &'a Engine,
    bounds: &'a dyn Bounds,
    window: WindowInfo,
    began: Instant,
    /// Every item read in this step, by its ref.
    known: RefCell<HashMap<String, MenuNode>>,
}

impl Bar<'_> {
    fn handle(&self, item: &Element) -> Result<Handle> {
        let known = self.known.borrow();
        let found = known.get(&item.r).map(|known| known.handle.clone());
        found.ok_or_else(|| Error::stale(format!("{} is gone", item.r)))
    }

    /// Is the program still one that may be used? This is for the last looks,
    /// after `allowed`: to find the window anew, apps can be asked for theirs,
    /// and in that time the menu can close.
    fn still_allowed(&self) -> Result<()> {
        self.bounds.program(&self.window.app)
    }

    /// The menu bar on screen is that of the app in front, and its commands
    /// go to the window in front: that has to be the one of this step.
    fn in_front(&self) -> std::result::Result<(), Behind> {
        let (id, pid) = (self.window.id, self.window.pid);
        self.engine.in_front_itself(id, pid)
    }

    /// The same as an error. When the system names no window, or this one
    /// all the same, no other one came.
    fn told(&self, front: std::result::Result<(), Behind>) -> Result<()> {
        front.map_err(|why| {
            let now = self.engine.foreground();
            why.error(if now == 0 || now == self.window.id {
                "the window is not in front any more"
            } else {
                CAME_TO_FRONT
            })
        })
    }

    /// An app can change its menus while it is busy.
    fn unchanged(&self, item: &Element) -> Result<()> {
        let now = self.again(item);
        if now.is_some_and(|now| now.name == item.name && now.enabled == item.enabled) {
            return Ok(());
        }
        Err(Error::stale(
            "the app was busy, and the item is not seen to be as it was before; try again",
        ))
    }

    /// Run one of the item's own actions. Says first whether the request
    /// went out to the app, then what came of it: `Ok(true)` when the app
    /// had not answered when the call gave up.
    fn run(&self, item: &Element, op: MenuOp) -> (bool, Result<bool>) {
        let out = Cell::new(false);
        // To find out what the item offers takes the app some time, so all
        // of this is asked once more after that.
        let now = || {
            if op != MenuOp::Close {
                // An app that is busy is asked again while there is time. Its
                // menus can change meanwhile, so the item is looked at again.
                // That is one more question to the app, and another window can
                // come to the front until it is answered: so the look at the
                // window is always the last of them.
                loop {
                    let waited = Cell::new(false);
                    let going = || {
                        waited.set(true);
                        menu::in_time(self.began.elapsed())?;
                        self.clear()
                    };
                    self.told(told_where(|| self.in_front(), &going)?)?;
                    if !waited.get() {
                        break;
                    }
                    self.unchanged(item)?;
                }
            }
            self.still_allowed()?;
            if op != MenuOp::Close {
                menu::in_time(self.began.elapsed())?;
            }
            self.clear()?;
            out.set(true);
            Ok(())
        };
        let done = self
            .handle(item)
            .and_then(|item| self.engine.sys.menu_op(&item, op, &now));
        (out.get(), done)
    }

    /// The same for what can end in a command. An app that did not answer in
    /// time may be running it, and one whose item is gone most likely ran it.
    fn ask(&self, item: &Element, op: MenuOp) -> Result<bool> {
        match self.run(item, op) {
            (true, Err(e)) if e.code != ErrorCode::Refused => Ok(true),
            (_, done) => done,
        }
    }

    /// Elements for the items at a level, each under the ref it had when
    /// that level was read before.
    fn named(&self, level: usize, items: Vec<MenuNode>) -> Vec<Element> {
        let nodes: Vec<RawNode> = items.iter().map(|item| item.node.clone()).collect();
        let (keys, prints) = (scene::node_keys(&nodes), scene::node_prints(&nodes));
        let numbers = lock(&self.engine.scene).refs.assign(
            refs_of_level(self.window.id, level),
            &keys,
            &prints,
        );
        let elements = scene::build_elements(&nodes, &numbers);
        let mut known = self.known.borrow_mut();
        for (element, item) in elements.iter().zip(items) {
            known.insert(element.r.clone(), item);
        }
        elements
    }

    /// The item as it is by now, under the ref it had.
    fn again(&self, item: &Element) -> Option<Element> {
        let handle = self.handle(item).ok()?;
        let node = self.engine.sys.menu_item(&handle).ok()?;
        let number = scene::parse_ref(&item.r)?;
        scene::build_elements(&[node], &[number]).pop()
    }
}

impl Menus for Bar<'_> {
    fn items(&self, opened: &[Element]) -> Result<Option<Vec<Element>>> {
        let sys = &self.engine.sys;
        let deadline = self.engine.read_deadline();
        let found = match opened.last() {
            Some(item) => sys.menu_below(&self.handle(item)?, deadline)?,
            // The first is the Apple menu, with which a person shuts the Mac
            // down, logs out and forces apps to quit. It is not the app's.
            None => {
                let bar = sys.menu_bar(&self.window, deadline)?.into_iter().skip(1);
                let bar: Vec<MenuNode> = bar.filter(|item| item.node.name != "Apple").collect();
                (!bar.is_empty()).then_some(bar)
            }
        };
        Ok(found.map(|items| self.named(opened.len(), items)))
    }

    /// To read a menu the app is asked about each of its items, which can
    /// take longer than there is time to close it.
    fn shows(&self, opened: &[Element]) -> Result<bool> {
        match opened.last() {
            Some(item) => self.engine.sys.menu_shows(&self.handle(item)?),
            None => Ok(true),
        }
    }

    fn rank(&self, item: &Element, name: &str) -> Option<u8> {
        match_rank(item, &name.to_lowercase(), None)
    }

    fn opens_menu(&self, item: &Element) -> Result<bool> {
        let known = self.known.borrow();
        Ok(known.get(&item.r).is_some_and(|known| known.opens))
    }

    fn close_refusal(&self, item: &Element) -> Option<String> {
        let known = self.known.borrow();
        let shortcut = known.get(&item.r).and_then(|k| k.shortcut.as_deref());
        // It may be the shortcut that tells that the item ends the app.
        let Some(shortcut) = shortcut else {
            return Some(closing::cannot_tell(item));
        };
        closing::close_refusal(item, shortcut, &self.window, CLOSE_CHORD)
    }

    fn look(&self) -> View {
        let read = self.engine.force_read(self.window.id);
        self.engine
            .view(&self.window, read.is_ok_and(|read| read.has_tree))
    }

    fn clear(&self) -> Result<()> {
        self.engine.still_free()
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.window(self.window.id)
    }

    fn may_press(&self, item: &Element) -> Result<()> {
        self.bounds.item(self.window.id, item)
    }

    fn open(&self, item: &Element) -> Result<()> {
        // An app that shows a menu does not answer the press before the menu
        // closes. Whether it opened is read, whatever the answer was.
        self.ask(item, MenuOp::Open).map(|_| ())
    }

    fn press(&self, item: &Element) -> Result<bool> {
        self.ask(item, MenuOp::Press)
    }

    fn close(&self, opened: &[Element], again: bool) -> Result<()> {
        let Some(item) = opened.last() else {
            return Ok(());
        };
        if !again {
            match self.run(item, MenuOp::Close).1 {
                // Nothing there offers to close it.
                Err(e) if e.code == ErrorCode::Refused => {}
                done => return done.map(|_| ()),
            }
        }
        // Escape closes an open menu too. The key goes to the window in
        // front, so that has to be the one with the menu. To say so takes
        // the app its time, and with no menu open any more Escape would go
        // to the window itself: so the menu is looked at after that.
        let front = self.engine.foreground();
        self.told(self.in_front())?;
        let escape = keycodes::parse_chord("escape")?;
        // Another window can come to the front during that look, so the
        // windows are listed after it. Where that takes long the menu can
        // have closed by then, and both are asked again.
        let mut looks = 0;
        loop {
            if !self.shows(opened)? {
                return Ok(());
            }
            let seen = Instant::now();
            self.engine
                .still_in_front(front)
                .map_err(Stop::into_error)?;
            if seen.elapsed() <= LISTED_AT_ONCE {
                break;
            }
            looks += 1;
            if looks == LOOKS {
                return Err(Error::timeout(
                    "the windows could not be listed fast enough, so no key was sent",
                ));
            }
        }
        self.still_allowed()?;
        self.clear()?;
        self.engine.sys.send(&plan::chord_plan(&escape))
    }

    fn elapsed(&self) -> Duration {
        self.began.elapsed()
    }

    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

impl Engine {
    /// What there is to see of a window that was just read, `readable` being
    /// whether that read found anything. An app that is busy misses answers,
    /// and what is missing for that reason is no change.
    fn view(&self, window: &WindowInfo, readable: bool) -> View {
        let (elements, partial) = {
            let scene = lock(&self.scene);
            let model = scene.models.get(&window.id).filter(|_| readable);
            (
                model.map(|m| m.elements.clone()),
                model.is_some_and(|m| m.truncated || m.late),
            )
        };
        View {
            elements,
            partial,
            windows: self.sys.windows_told_by(window.pid),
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
        let failed = |e: Error| Stop::from_error("input", e);
        menu::check_path(path).map_err(failed)?;
        let info = self.resolve(window).map_err(failed)?;
        let turn = self.clear_for_input()?;
        result.window = Some(info.id);
        let seq0 = self.timeline.seq();
        let (info, handle) = self.live_window(info.id).map_err(failed)?;
        let (id, pid) = (info.id, info.pid);
        let _held = Held::new(self, id, handle.clone());
        let levels = Levels(self, id);
        let now = || {
            bounds.window(id)?;
            // The waits are part of the step's time.
            menu::in_time(began.elapsed())?;
            self.still_free()
        };
        self.front_until(&info, || self.in_front_itself(id, pid), &now)?;
        if info.minimized {
            wait_until_back(&Placed::new(self, bounds, id, handle, began));
        }
        let readable = self.force_read(id).is_ok_and(|read| read.has_tree);
        self.track(id, pid);
        let closed = self.view(&info, readable);
        let bar = Bar {
            engine: self,
            bounds,
            window: info,
            began,
            known: RefCell::default(),
        };
        let pressed = menu::walk(&bar, path).map_err(|why| Stop {
            effect: why.effect,
            code: why.code,
            detail: why.detail,
            route: "pattern",
        })?;
        drop(levels);
        drop(turn);
        let (changes, readable) = self.settle(&self.input_ran(Some(id), seq0, false));
        // An app can answer once more and then be busy with what the item
        // does, and that answer says nothing of what came of it.
        let is_current = |info: WindowInfo| self.ensure_current(&info).is_ok();
        let current = self.window(id).is_none_or(is_current);
        let mut after = self.view(&bar.window, readable);
        // The item is in no window's tree: a check mark is looked for on the
        // item itself.
        let again = bar.again(&pressed.item);
        after.partial |= !current || again.is_none();
        if let Some(elements) = &mut after.elements {
            elements.extend(again);
        }
        (result.effect, result.detail) =
            menu::verdict(&bar.window, &pressed, &closed, &after, || self.windows());
        result.route = "pattern".to_string();
        result.changes = changes;
        Ok(())
    }
}
