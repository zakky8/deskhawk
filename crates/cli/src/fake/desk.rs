//! The monitors, the places of windows and the menu bar of the pretend
//! desktop. What a step may do and what its result says comes from the same
//! code the real backends use; only the desktop is made up.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use deskhawk_core::closing;
use deskhawk_core::menu::{self, Menus, View};
use deskhawk_core::place::{self, Arrange, Display, Place, WindowState, Windowing};
use deskhawk_core::{
    Bounds, ChangeKind, Desktop, Element, Error, ErrorCode, Rect, Result, WindowInfo, WindowSel,
};

use super::{element, FakeDesktop, FakeWindow, Inner, Outcome, EDITOR_ID};

/// The smallest size the windows of the pretend desktop take.
const SMALLEST: (i32, i32) = (320, 240);

/// What the pretend desktop has besides windows and their controls.
pub(super) struct Desk {
    /// The monitors as a system tells them: rectangle, scale, main or not.
    monitors: Vec<(Rect, f64, bool)>,
    /// The maximized windows, with the rectangle each goes back to.
    maximized: HashMap<u64, Rect>,
    /// The menu bar of the editor, in document order.
    menu_bar: Vec<Element>,
    /// The items whose menu shows, by ref.
    open: HashSet<String>,
    /// Where a window lies in front of all others that is in no list.
    unlisted: Option<Rect>,
}

impl Desk {
    pub(super) fn new() -> Self {
        Desk {
            monitors: vec![
                (Rect::new(0, 0, 1920, 1080), 1.0, true),
                (Rect::new(-2560, -200, 2560, 1440), 2.0, false),
                (Rect::new(1920, 0, 1280, 1024), 1.25, false),
            ],
            maximized: HashMap::new(),
            menu_bar: menu_bar(),
            open: HashSet::new(),
            unlisted: None,
        }
    }

    /// Does the window in no list lie there?
    pub(super) fn covers(&self, x: i32, y: i32) -> bool {
        self.unlisted.is_some_and(|rect| rect.contains(x, y))
    }

    #[cfg(test)]
    pub(super) fn item(&mut self, r: &str) -> &mut Element {
        let mut items = self.menu_bar.iter_mut();
        items.find(|e| e.r == r).expect("an item of the menu bar")
    }

    pub(super) fn displays(&self) -> Vec<Display> {
        place::number_displays(self.monitors.iter().copied())
    }
}

/// File (New, Open Recent, Save, Save As..., Print..., Exit), Edit (two
/// items called Copy) and View (Status Bar, with a check mark).
fn menu_bar() -> Vec<Element> {
    let item = |r: &str, name: &str, depth: u16| {
        let rect = Rect::new(120, 105, 90, 22);
        element(r, "menuitem", name, rect, depth, &[], &["invoke"])
    };
    let mut print = item("e27", "Print...", 3);
    print.enabled = false;
    let mut status_bar = item("e33", "Status Bar", 3);
    status_bar.states = vec!["checked".into()];
    let bar = Rect::new(100, 100, 800, 26);
    vec![
        element("e20", "menubar", "", bar, 1, &[], &[]),
        item("e21", "File", 2),
        item("e22", "New", 3),
        item("e23", "Open Recent", 3),
        item("e24", "letter.txt", 4),
        item("e25", "Save", 3),
        item("e26", "Save As...", 3),
        print,
        item("e28", "Exit", 3),
        item("e29", "Edit", 2),
        item("e30", "Copy", 3),
        item("e31", "Copy", 3),
        item("e32", "View", 2),
        status_bar,
    ]
}

impl Inner {
    fn window(&self, id: u64) -> Result<&FakeWindow> {
        let found = self.windows.iter().find(|w| w.info.id == id);
        found.ok_or_else(|| Error::not_found("the window closed"))
    }

    fn window_mut(&mut self, id: u64) -> Result<&mut FakeWindow> {
        let found = self.windows.iter_mut().find(|w| w.info.id == id);
        found.ok_or_else(|| Error::not_found("the window closed"))
    }

    /// The menu bar as it can be read now: what lies in a closed menu does
    /// not show.
    fn menus_of(&self, id: u64) -> Vec<Element> {
        if id != EDITOR_ID {
            return Vec::new();
        }
        let mut open_at: Vec<(u16, bool)> = Vec::new();
        let mut out = self.desk.menu_bar.clone();
        for e in &mut out {
            open_at.retain(|(depth, _)| *depth < e.depth);
            e.offscreen = open_at.iter().any(|(_, open)| !open);
            if e.role == "menuitem" {
                open_at.push((e.depth, self.desk.open.contains(&e.r)));
            }
        }
        out
    }

    fn view(&self, id: u64) -> View {
        let elements = self.window(id).ok().map(|w| {
            let mut all = self.menus_of(id);
            all.extend(w.elements.iter().cloned());
            all
        });
        View {
            elements: elements.filter(|all| !all.is_empty()),
            partial: false,
            windows: Some(self.windows.iter().map(|w| w.info.clone()).collect()),
        }
    }

    fn clear(&self) -> Result<()> {
        if self.stopped.is_some() {
            return Err(Error::new(ErrorCode::Stopped, "the engine is stopped"));
        }
        if self.busy_until.is_some_and(|end| Instant::now() < end) {
            return Err(Error::new(
                ErrorCode::Paused,
                "the person is using the mouse or keyboard",
            ));
        }
        Ok(())
    }

    fn place(&self, id: u64) -> Result<Place> {
        let info = &self.window(id)?.info;
        let state = if info.minimized {
            WindowState::Minimized
        } else if self.desk.maximized.contains_key(&id) {
            WindowState::Maximized
        } else {
            WindowState::Normal
        };
        Ok(Place::new(state, info.rect))
    }

    fn arrange(&mut self, started: Instant, id: u64, to: &Arrange) -> Result<()> {
        let displays = self.desk.displays();
        let back_to = self.desk.maximized.get(&id).copied();
        let info = &mut self.window_mut(id)?.info;
        let was = info.rect;
        let (centre_x, centre_y) = was.center();
        match *to {
            Arrange::Move { x, y } => (info.rect.x, info.rect.y) = (x, y),
            Arrange::Resize { w, h } => {
                (info.rect.w, info.rect.h) = (w.max(SMALLEST.0), h.max(SMALLEST.1));
            }
            Arrange::Minimize => {
                info.minimized = true;
                self.push(started, id, ChangeKind::WindowMinimized);
                return Ok(());
            }
            Arrange::Restore if info.minimized => {
                info.minimized = false;
                self.push(started, id, ChangeKind::WindowRestored);
                return Ok(());
            }
            Arrange::Restore => info.rect = back_to.unwrap_or(was),
            Arrange::Maximize => {
                info.minimized = false;
                let on = displays
                    .iter()
                    .find(|d| d.rect.contains(centre_x, centre_y));
                if let Some(display) = on.or(displays.first()) {
                    info.rect = display.rect;
                }
            }
        }
        let rect = info.rect;
        match to {
            Arrange::Maximize => {
                self.desk.maximized.entry(id).or_insert(was);
            }
            Arrange::Restore => {
                self.desk.maximized.remove(&id);
            }
            _ => {}
        }
        if rect != was {
            self.push(started, id, ChangeKind::WindowMoved { rect });
        }
        Ok(())
    }

    /// What the items of the editor's menus do.
    fn choose(&mut self, started: Instant, id: u64, r: &str) {
        self.desk.open.clear();
        match r {
            "e25" => {
                let Ok(window) = self.window_mut(id) else {
                    return;
                };
                let from = window.info.title.clone();
                if !from.ends_with("(saved)") {
                    let to = format!("{from} (saved)");
                    window.info.title = to.clone();
                    self.push(started, id, ChangeKind::WindowTitle { from, to });
                }
            }
            "e26" => {
                let new = self.next_window;
                self.next_window += 1;
                let Ok(owner) = self.window(id) else {
                    return;
                };
                let (title, app) = ("Save As".to_string(), owner.info.app.clone());
                let dialog = FakeWindow {
                    info: WindowInfo {
                        id: new,
                        title: title.clone(),
                        rect: Rect::new(300, 200, 480, 320),
                        focused: true,
                        ..owner.info.clone()
                    },
                    elements: Vec::new(),
                    generation: 0,
                };
                for w in &mut self.windows {
                    w.info.focused = false;
                }
                self.windows.insert(0, dialog);
                self.owners.insert(new, id);
                self.push(started, new, ChangeKind::WindowOpened { title, app });
            }
            "e33" => {
                let item = self.desk.menu_bar.iter_mut().find(|e| e.r == r);
                if let Some(item) = item {
                    let checked = item.states.iter().any(|s| s == "checked");
                    let now = if checked { "unchecked" } else { "checked" };
                    item.states = vec![now.to_string()];
                }
            }
            _ => {}
        }
    }
}

/// One window of the pretend desktop, for the steps that move it.
struct Placed<'a> {
    desktop: &'a FakeDesktop,
    id: u64,
    bounds: &'a dyn Bounds,
}

impl Windowing for Placed<'_> {
    fn displays(&self) -> Result<Vec<Display>> {
        Ok(self.desktop.lock().desk.displays())
    }

    fn place(&self) -> Result<Place> {
        self.desktop.lock().place(self.id)
    }

    fn clear(&self) -> Result<()> {
        self.desktop.lock().clear()
    }

    fn allowed(&self) -> Result<()> {
        #[cfg(test)]
        self.desktop.happen();
        self.bounds.window(self.id)
    }

    fn ask(&self, to: &Arrange) -> Result<()> {
        let started = self.desktop.started;
        self.desktop.lock().arrange(started, self.id, to)
    }

    fn patience(&self) -> Duration {
        Duration::from_millis(300)
    }
}

/// The menu bar of one window of the pretend desktop.
struct Bar<'a> {
    desktop: &'a FakeDesktop,
    window: WindowInfo,
    began: Instant,
    bounds: &'a dyn Bounds,
}

impl Menus for Bar<'_> {
    fn items(&self, opened: &[Element]) -> Result<Option<Vec<Element>>> {
        let all = self.desktop.lock().menus_of(self.window.id);
        match opened.last() {
            Some(item) => Ok(menu::shown_items(&all, &item.r)),
            None => menu::bar_items(&all, false),
        }
    }

    fn rank(&self, item: &Element, name: &str) -> Option<u8> {
        let (have, want) = (item.name.to_lowercase(), name.to_lowercase());
        if have == want {
            Some(0)
        } else if have.starts_with(&want) {
            Some(1)
        } else {
            have.contains(&want).then_some(2)
        }
    }

    fn opens_menu(&self, item: &Element) -> Result<bool> {
        let menus = self.desktop.lock().menus_of(self.window.id);
        Ok(menu::has_menu_below(&menus, &item.r))
    }

    fn close_refusal(&self, item: &Element) -> Option<String> {
        closing::close_refusal(item, "", &self.window, "alt+f4")
    }

    fn look(&self) -> View {
        self.desktop.lock().view(self.window.id)
    }

    fn clear(&self) -> Result<()> {
        self.desktop.lock().clear()
    }

    fn allowed(&self) -> Result<()> {
        #[cfg(test)]
        self.desktop.happen();
        self.bounds.window(self.window.id)
    }

    fn may_press(&self, item: &Element) -> Result<()> {
        self.bounds.item(self.window.id, item)
    }

    fn open(&self, item: &Element) -> Result<()> {
        self.desktop.lock().desk.open.insert(item.r.clone());
        Ok(())
    }

    fn press(&self, item: &Element) -> Result<bool> {
        let started = self.desktop.started;
        #[cfg(test)]
        self.desktop.did(&item.r);
        let mut inner = self.desktop.lock();
        inner.choose(started, self.window.id, &item.r);
        Ok(false)
    }

    fn close(&self, opened: &[Element], _again: bool) -> Result<()> {
        if let Some(item) = opened.last() {
            self.desktop.lock().desk.open.remove(&item.r);
        }
        Ok(())
    }

    fn elapsed(&self) -> Duration {
        self.began.elapsed()
    }

    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

fn from_error(e: Error) -> Outcome {
    match e.code {
        ErrorCode::NotFound | ErrorCode::Os => Outcome::failed(e.code, e.message),
        _ => Outcome::refused(e.code, e.message),
    }
}

impl FakeDesktop {
    pub(super) fn arrange_window(
        &self,
        window: &WindowSel,
        to: &Arrange,
        bounds: &dyn Bounds,
    ) -> Outcome {
        let info = {
            let inner = self.lock();
            match inner.window_index(window) {
                Ok(index) => inner.windows[index].info.clone(),
                Err(e) => return from_error(e),
            }
        };
        let placed = Placed {
            desktop: self,
            id: info.id,
            bounds,
        };
        let mut done = match place::arrange(&placed, to) {
            Ok(done) => done,
            Err(e) => return from_error(e),
        };
        place::say_last_window(&mut done, to, &info, || self.windows());
        Outcome {
            detail: done.detail,
            ..Outcome::done(done.effect, "window")
        }
    }

    pub(super) fn choose_menu(
        &self,
        window: &WindowSel,
        path: &[String],
        bounds: &dyn Bounds,
    ) -> Outcome {
        let id = {
            let inner = self.lock();
            match inner.window_index(window) {
                Ok(index) => inner.windows[index].info.id,
                Err(e) => return from_error(e),
            }
        };
        // It can wait for seconds before it asks.
        #[cfg(test)]
        self.happen();
        let asked = menu::check_path(path).and_then(|()| bounds.window(id));
        let (info, closed) = {
            let mut inner = self.lock();
            if let Err(e) = asked.and_then(|()| inner.clear()) {
                return from_error(e);
            }
            let index = match inner.window_index(&WindowSel::Id(id)) {
                Ok(index) => index,
                Err(e) => return from_error(e),
            };
            inner.focus_window(self.started, index);
            // As on a real desktop, a minimized window comes back first.
            if inner.window(id).is_ok_and(|w| w.info.minimized) {
                let _ = inner.arrange(self.started, id, &Arrange::Restore);
            }
            let info = match inner.window(id) {
                Ok(window) => window.info.clone(),
                Err(e) => return from_error(e),
            };
            (info, inner.view(id))
        };
        let bar = Bar {
            desktop: self,
            window: info,
            began: Instant::now(),
            bounds,
        };
        match menu::walk(&bar, path) {
            Ok(pressed) => {
                let after = self.lock().view(bar.window.id);
                let (effect, detail) =
                    menu::verdict(&bar.window, &pressed, &closed, &after, || self.windows());
                Outcome {
                    detail,
                    ..Outcome::done(effect, "pattern")
                }
            }
            Err(why) => Outcome {
                effect: why.effect,
                route: "pattern",
                detail: why.detail,
                error: Some(why.code),
            },
        }
    }

    /// Put a window in front there that is in no list.
    #[cfg(test)]
    pub(crate) fn lay_over(&self, rect: Rect) {
        self.lock().desk.unlisted = Some(rect);
    }

    /// Take the monitor with this number away.
    #[cfg(test)]
    pub(crate) fn unplug(&self, number: u32) {
        let mut inner = self.lock();
        let gone = place::numbered(&inner.desk.displays(), number).expect("a monitor to unplug");
        inner.desk.monitors.retain(|(rect, ..)| *rect != gone.rect);
    }

    /// The items of the menus that are open now.
    #[cfg(test)]
    pub(crate) fn open_menus(&self) -> usize {
        self.lock().desk.open.len()
    }
}
