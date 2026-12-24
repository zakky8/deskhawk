//! The monitors, the window manager and the menus of the scripted system,
//! and the tests of what is built on them: `displays`, the window steps
//! and `menu`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use deskhawk_core::menu::TIME;
use deskhawk_core::place::{number_displays, WindowState};
use deskhawk_core::{Anywhere, Element, StepResult, MAX_STEPS};

use super::*;
use crate::session::SessionKind;

pub(super) const CT_MENUBAR: i32 = 50010;
pub(super) const CT_MENUITEM: i32 = 50011;

pub(super) type Meanwhile = Box<dyn Fn(&Hub, &mut State) + Send + Sync>;
pub(super) type Happens = fn(&Fake);

/// A moment in a step, after the engine cleared it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum When {
    /// The system has just told which windows there are.
    Listed,
    /// The app or the window manager is asked something before the action.
    Asking,
    /// The app is in the middle of telling what an item offers.
    Telling(MenuOp),
    /// The app told what an item offers, and the engine looks for the last
    /// time before this goes out.
    Item(MenuOp),
    /// The app tells what it is made with, and so how its items are pressed.
    HowPressed,
    /// An item is being chosen in its menu.
    Choosing,
    /// The engine looks for the last time before a key goes out.
    Key,
    /// The app has just said whether an element is at a point.
    Aimed,
}

pub(super) struct Desk {
    /// The monitors as a system tells them: rectangle, scale, main or not.
    monitors: Vec<(Rect, f64, bool)>,
    /// The windows that are maximized or minimized, and where they go back to.
    shown: HashMap<u64, (WindowState, Rect)>,
    /// The smallest size a window takes.
    smallest: (i32, i32),
    /// What the window manager was asked for, and whether it does it.
    asked: Vec<(u64, Arrange)>,
    deaf: bool,
    /// Happens once, at that moment.
    pub(super) meanwhile: Option<(When, Meanwhile)>,
    /// Happens while the nth question of a step from now is answered, and how
    /// many inputs were sent by then.
    pub(super) at_question: Option<(usize, Happens)>,
    pub(super) sent_by_then: usize,
    /// How long an app takes to tell what is in its window.
    pub(super) read_takes: Duration,
    /// The windows on a desktop that is not shown.
    pub(super) elsewhere: HashSet<u64>,
    /// The windows whose place is that of another one, for all that is known.
    pub(super) guessed: HashSet<u64>,
    /// The windows in front of all others that are in no list.
    pub(super) unlisted: Vec<super::clicks::Unlisted>,
    /// The number that the window manager has for the window in front.
    pub(super) front: u32,
    /// How many times it was asked which window is at a point or in front.
    pub(super) looks: usize,
    /// The elements that something else of their app lies over, and those
    /// it tells no place of, by path.
    pub(super) under_another: HashSet<String>,
    pub(super) unplaced: HashSet<String>,
    /// When a window that was minimized is back at its place.
    arrives: Option<(u64, Instant)>,
    /// The items the app calls submenus, and the shortcuts it names, by path.
    submenus: HashSet<String>,
    shortcuts: HashMap<String, String>,
    /// The item whose shortcut the app does not name in time.
    slow: Option<String>,
    /// The item that is gone when it is asked for its shortcut.
    replaced: Option<String>,
    /// The item of which the app does not say in time whether it is a
    /// submenu when it is asked for the first time.
    busy_at: Option<String>,
    /// What was asked of the items of menus, by path, in this order.
    menu_ops: Vec<(String, MenuOp)>,
    /// The items the app offers no action for, by path.
    no_action: HashSet<String>,
    /// How long the app takes to tell whether an item offers that.
    tells_late: Vec<(MenuOp, Duration)>,
    /// It does not tell that until this is taken away, and how many times it
    /// has told since.
    tells_not: Option<MenuOp>,
    told: usize,
    /// The app does what it is asked for, and its answer does not come.
    mute: bool,
    /// The app does not say which windows it has: these are the ones it had
    /// when it did.
    pub(super) silent: Option<Vec<WindowInfo>>,
    /// Reads do not get to the end of the window.
    pub(super) cut: bool,
    /// The element with this name is not there while a menu is open.
    hides: Option<&'static str>,
    /// An app like one made with GTK 3: it offers no action that closes a
    /// menu, and tells of the items of a menu only while that shows. One
    /// made with Qt offers one, and leaves its menu open when an item is
    /// pressed.
    like_gtk: bool,
    /// The items are pressed with a key.
    pub(super) by_key: bool,
    /// What the one question whether an item still shows ends with, in place
    /// of an answer.
    shows_fails: Option<ErrorCode>,
    /// The item that is chosen in its menu, and whether the app lets one be.
    chosen: Option<String>,
    no_choice: bool,
    /// So often a key for a menu went out with none open, or to another
    /// window.
    astray: usize,
    /// The items whose menu shows, outermost first.
    open: Vec<String>,
}

impl Default for Desk {
    fn default() -> Self {
        Desk {
            monitors: vec![
                (Rect::new(0, 0, 1920, 1080), 1.0, true),
                (Rect::new(-2560, -200, 2560, 1440), 2.0, false),
                (Rect::new(1920, 0, 1600, 900), 1.5, false),
            ],
            shown: HashMap::new(),
            smallest: (200, 100),
            asked: Vec::new(),
            deaf: false,
            meanwhile: None,
            at_question: None,
            sent_by_then: 0,
            read_takes: Duration::ZERO,
            elsewhere: HashSet::new(),
            guessed: HashSet::new(),
            unlisted: Vec::new(),
            front: 0,
            looks: 0,
            under_another: HashSet::new(),
            unplaced: HashSet::new(),
            arrives: None,
            submenus: HashSet::new(),
            shortcuts: HashMap::new(),
            slow: None,
            replaced: None,
            busy_at: None,
            menu_ops: Vec::new(),
            no_action: HashSet::new(),
            tells_late: Vec::new(),
            tells_not: None,
            told: 0,
            mute: false,
            silent: None,
            cut: false,
            hides: None,
            like_gtk: false,
            by_key: false,
            shows_fails: None,
            chosen: None,
            no_choice: false,
            astray: 0,
            open: Vec::new(),
        }
    }
}

impl Fake {
    /// Let what was planned for this moment happen.
    pub(super) fn moment(&self, when: When) {
        let mut s = self.state();
        if let Some((_, happens)) = s.desk.meanwhile.take_if(|(at, _)| *at == when) {
            happens(&self.hub, &mut s);
        }
    }

    /// The system or an app answers a question, and takes its time for it.
    /// What the engine asks on its own two threads is no question of a step:
    /// it comes at any time, also between the last look of a step and its key.
    pub(super) fn answered(&self) {
        let asks = std::thread::current();
        if matches!(asks.name(), Some("deskhawk-refresh" | "deskhawk-windows")) {
            return;
        }
        let mut s = self.state();
        let due = match &mut s.desk.at_question {
            Some((left, _)) if *left > 1 => {
                *left -= 1;
                None
            }
            next => next.take(),
        };
        if let Some((_, happens)) = due {
            s.desk.sent_by_then = s.inputs.len();
            drop(s);
            happens(self);
        }
    }

    pub(super) fn without_desk(&self) -> Option<SessionKind> {
        (!self.state().caps.look).then_some(SessionKind::Wayland)
    }

    pub(super) fn monitors(&self) -> Result<Vec<Display>> {
        let s = self.state();
        Ok(number_displays(s.desk.monitors.iter().copied()))
    }

    pub(super) fn place_of(&self, id: u64) -> Result<Place> {
        self.moment(When::Asking);
        let mut s = self.state();
        s.arrive();
        let info = s.windows.iter().find(|w| w.id == id);
        let info = info.ok_or_else(|| Error::not_found("the window closed"))?;
        let state = s.desk.shown.get(&id).map(|(state, _)| *state);
        let state = state.unwrap_or(WindowState::Normal);
        // The window manager draws a title bar of 24 above the window.
        let (r, title) = (info.rect, 24);
        let frame = Rect::new(r.x, r.y - title, r.w, r.h + title);
        Ok(Place {
            state,
            rect: r,
            frame,
        })
    }

    pub(super) fn rearrange(&self, id: u64, to: &Arrange) -> Result<()> {
        let mut s = self.state();
        s.desk.asked.push((id, *to));
        if s.desk.deaf {
            return Ok(());
        }
        let smallest = s.desk.smallest;
        let whole = s.desk.monitors[0].0;
        let back = s.desk.shown.get(&id).map(|(_, back)| *back);
        let info = s.windows.iter_mut().find(|w| w.id == id).unwrap();
        let was = back.unwrap_or(info.rect);
        let mut state = WindowState::Normal;
        match *to {
            Arrange::Move { x, y } => (info.rect.x, info.rect.y) = (x, y),
            Arrange::Resize { w, h } => {
                (info.rect.w, info.rect.h) = (w.max(smallest.0), h.max(smallest.1));
            }
            Arrange::Maximize => {
                info.rect = whole;
                state = WindowState::Maximized;
            }
            Arrange::Minimize => state = WindowState::Minimized,
            Arrange::Restore => info.rect = was,
        }
        info.minimized = state == WindowState::Minimized;
        if state == WindowState::Normal {
            s.desk.shown.remove(&id);
        } else {
            s.desk.shown.insert(id, (state, was));
        }
        drop(s);
        self.hub.windows_dirty();
        Ok(())
    }

    pub(super) fn keys_of(&self, item: &Handle) -> Result<String> {
        self.moment(When::Asking);
        let s = self.state();
        if s.desk.slow.as_ref() == Some(&item.path) {
            return Err(Error::new(ErrorCode::Timeout, "the app did not answer"));
        }
        if s.desk.replaced.as_ref() == Some(&item.path) {
            return Err(Error::stale("the element is gone"));
        }
        let keys = s.desk.shortcuts.get(&item.path).cloned();
        Ok(keys.unwrap_or_default())
    }

    pub(super) fn is_submenu(&self, item: &Handle) -> Result<bool> {
        let mut s = self.state();
        let busy = s.desk.busy_at.take_if(|path| *path == item.path);
        if busy.is_some() {
            return Err(Error::timeout("no answer came"));
        }
        Ok(s.desk.submenus.contains(&item.path))
    }

    /// Run an item's own action, as far as the app offers one.
    pub(super) fn run_item(
        &self,
        item: &Handle,
        op: MenuOp,
        now: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let late = self.state().desk.tells_late.clone();
        let late = late.iter().filter(|(at, _)| *at == op);
        let half = late.map(|(_, late)| *late / 2).sum();
        std::thread::sleep(half);
        self.moment(When::Telling(op));
        std::thread::sleep(half);
        while self.state().desk.tells_not == Some(op) {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.moment(When::Item(op));
        let none = {
            let desk = &self.state().desk;
            op == MenuOp::Close && desk.like_gtk || desk.no_action.contains(&item.path)
        };
        if none {
            return Err(Error::refused("the element offers no action"));
        }
        let asked = now();
        self.state().desk.told += 1;
        asked?;
        let mut s = self.state();
        match op {
            MenuOp::Open => s.show_menu(&item.path, true),
            MenuOp::Close => s.show_menu(&item.path, false),
            MenuOp::Press => return self.press_item(&mut s, &item.path),
        }
        s.desk.menu_ops.push((item.path.clone(), op));
        s.desk.answer(Ok(()))
    }

    fn press_item(&self, s: &mut State, path: &str) -> Result<()> {
        s.desk.menu_ops.push((path.to_string(), MenuOp::Press));
        if s.desk.like_gtk {
            while let Some(open) = s.desk.open.last().cloned() {
                s.show_menu(&open, false);
            }
        }
        let done = (self.on_op)(s, path, &ElementOp::Invoke);
        s.desk.answer(done)
    }

    pub(super) fn choose_item(&self, item: &Handle, now: &dyn Fn() -> Result<()>) -> Result<()> {
        self.moment(When::Choosing);
        now()?;
        let mut s = self.state();
        let at = s.paths[&1].iter().position(|p| *p == item.path);
        let shows = at.is_some_and(|at| !s.trees[&1][at].offscreen);
        if s.desk.no_choice || !shows {
            return Err(Error::refused("the app cannot choose this item"));
        }
        s.desk.chosen = Some(item.path.clone());
        Ok(())
    }

    pub(super) fn item_shows(&self, item: &Handle) -> Result<bool> {
        self.answered();
        let s = self.state();
        if let Some(code) = s.desk.shows_fails {
            return Err(Error::new(code, "no answer for this item"));
        }
        let at = s.paths[&1].iter().position(|p| *p == item.path);
        Ok(at.is_some_and(|at| !s.trees[&1][at].offscreen))
    }

    /// A key goes to the window in front. In that with the menus, Escape
    /// closes the one opened last and Enter presses the item that is chosen.
    pub(super) fn key_in_menu(&self, keys: &[Key], now: &dyn Fn() -> Result<()>) -> Result<()> {
        self.moment(When::Key);
        now()?;
        let mut s = self.state();
        let enter = keys == crate::parse_chord("enter").unwrap();
        assert!(enter || keys == crate::parse_chord("escape").unwrap());
        s.inputs.push(if enter { "enter" } else { "escape" }.into());
        let ours = s.windows.iter().any(|w| w.id == 1 && w.focused);
        let Some(open) = s.desk.open.last().cloned().filter(|_| ours) else {
            s.desk.astray += 1;
            return Ok(());
        };
        if !enter {
            s.show_menu(&open, false);
            return s.desk.answer(Ok(()));
        } else if let Some(chosen) = s.desk.chosen.take() {
            return self.press_item(&mut s, &chosen);
        }
        Ok(())
    }
}

impl Desk {
    pub(super) fn unplug_main(&mut self) {
        self.monitors.retain(|(_, _, main)| !main);
    }

    /// The main monitor is only this wide, and no other is beside it.
    pub(super) fn narrow_to(&mut self, w: i32) {
        self.monitors = vec![(Rect::new(0, 0, w, 1080), 1.0, true)];
    }

    fn answer(&self, done: Result<()>) -> Result<()> {
        if self.mute {
            return Err(Error::timeout("no answer came"));
        }
        done
    }

    /// What the app tells of its window: without the items of closed menus
    /// when it is one like GTK 3.
    pub(super) fn told(&self, mut read: ReadOut) -> ReadOut {
        let hidden = self.hides.filter(|_| !self.open.is_empty());
        let told = |node: &RawNode| {
            let closed = node.control_type == CT_MENUITEM && node.offscreen;
            !(self.like_gtk && closed) && hidden != Some(node.name.as_str())
        };
        let mut keep = read.nodes.iter().map(told).collect::<Vec<_>>().into_iter();
        read.handles.retain(|_| keep.next().unwrap());
        read.nodes.retain(told);
        read
    }
}

impl State {
    /// Show or hide the items of the menu below the item with this path.
    fn show_menu(&mut self, path: &str, show: bool) {
        self.desk.open.retain(|p| p != path);
        if show {
            self.desk.open.push(path.to_string());
        }
        let at = self.paths[&1].iter().position(|p| p == path).unwrap();
        let nodes = self.trees.get_mut(&1).unwrap();
        let depth = nodes[at].depth;
        let below = nodes[at + 1..].iter_mut();
        for node in below.take_while(|node| node.depth > depth) {
            node.offscreen = !show || node.depth > depth + 1;
        }
    }

    pub(super) fn is_checked(&self, path: &str, name: &str) -> Result<bool> {
        let at = self.paths[&1].iter().position(|p| p == path).unwrap();
        let item = &self.trees[&1][at];
        if item.name != name {
            return Err(Error::stale("another item"));
        }
        Ok(item.toggle == Some(1) || item.selected == Some(true))
    }

    /// The window was brought to the front. One that was minimized is listed
    /// at once, and takes a moment to be back at its place.
    pub(super) fn come_back(&mut self, id: u64) {
        if let Some(info) = self.windows.iter_mut().find(|w| w.id == id && w.minimized) {
            info.minimized = false;
            info.rect.x += 50;
            self.desk.arrives = Some((id, Instant::now() + Duration::from_millis(100)));
        }
    }

    pub(super) fn arrive(&mut self) {
        let due = |(_, at): &mut (u64, Instant)| Instant::now() >= *at;
        if let Some((id, _)) = self.desk.arrives.take_if(due) {
            self.desk.shown.remove(&id);
            for info in self.windows.iter_mut().filter(|w| w.id == id) {
                info.rect.x -= 50;
            }
        }
    }

    /// Another window comes to the front.
    fn overtake(&mut self, id: u64) {
        self.desk.front = id as u32;
        for w in &mut self.windows {
            w.focused = w.id == id;
        }
    }

    /// Was an item pressed, in whatever way?
    fn pressed_items(&self) -> Vec<&str> {
        let pressed = self.desk.menu_ops.iter();
        pressed
            .filter(|(_, op)| *op == MenuOp::Press)
            .map(|(path, _)| path.as_str())
            .collect()
    }

    fn sent(&self, key: &str) -> usize {
        self.inputs.iter().filter(|input| *input == key).count()
    }
}

/// `editor()` with its window, title bar included, on the main monitor.
fn placed_editor() -> Arc<Fake> {
    let fake = editor();
    fake.state().windows[0].rect = PLACE;
    fake
}

const PLACE: Rect = Rect {
    x: 40,
    y: 60,
    w: 400,
    h: 300,
};
const SECRET: &str = "correct horse";

/// A window with a menu bar and, below it, a password field that has a text
/// in it. Its program is like one made with GTK 3 or like one made with Qt.
fn notes(like_gtk: bool) -> Arc<Fake> {
    let fake = Fake::new(
        full(),
        Box::new(|s, path, _| {
            match path {
                "/w1/New" => s.node_mut(1, "Ready").value = Some("a new page".into()),
                "/w1/Save As..." => {
                    s.windows.insert(0, window(2, "Save As", true));
                    s.windows[1].focused = false;
                }
                "/w1/Status Bar" => s.node_mut(1, "Status Bar").toggle = Some(1),
                "/w1/Dark" => s.node_mut(1, "Dark").selected = Some(true),
                "/w1/Minimize" => {
                    let info = s.windows.iter_mut().find(|w| w.id == 1).unwrap();
                    info.minimized = true;
                    let back = (WindowState::Minimized, info.rect);
                    s.desk.shown.insert(1, back);
                }
                _ => {}
            }
            Ok(())
        }),
    );
    let item = |name: &str, depth: u16| RawNode {
        can_invoke: true,
        offscreen: depth > 2,
        ..node(CT_MENUITEM, name, depth)
    };
    let off = |name: &str| RawNode {
        enabled: false,
        ..item(name, 3)
    };
    fake.add(
        WindowInfo {
            rect: PLACE,
            ..window(1, "Notes", true)
        },
        vec![
            node(CT_MENUBAR, "Bar", 1),
            item("File", 2),
            item("New", 3),
            item("Open Recent", 3),
            item("letter.txt", 4),
            item("Save", 3),
            item("Save As...", 3),
            off("Print..."),
            item("Quit", 3),
            item("Leave", 3),
            item("Edit", 2),
            item("Copy", 3),
            item("Copy again", 3),
            item("View", 2),
            RawNode {
                // One like Qt tells of a check mark only while it is there.
                toggle: like_gtk.then_some(0),
                ..item("Status Bar", 3)
            },
            RawNode {
                selected: Some(false),
                ..item("Dark", 3)
            },
            item("Minimize", 3),
            item("Tools", 2),
            node(CT_EDIT, "Text", 1),
            RawNode {
                password: true,
                // The reader never fills this in; were it asked for, it
                // would show in a result of these tests.
                value: Some(SECRET.into()),
                ..node(CT_EDIT, "Secret", 1)
            },
            RawNode {
                value: Some("idle".into()),
                ..node(CT_TEXT, "Ready", 1)
            },
        ],
    );
    {
        let mut s = fake.state();
        // Two items with one name, told apart by their paths.
        s.node_mut(1, "Copy again").name = "Copy".into();
        let keys = [
            ("/w1/New", "n;<Alt>f:n;<Primary>n"),
            ("/w1/Leave", "l;<Alt>f:l;<Primary>q"),
        ];
        for (path, shortcut) in keys {
            s.desk.shortcuts.insert(path.into(), shortcut.into());
        }
        (s.desk.like_gtk, s.desk.by_key) = (like_gtk, like_gtk);
        if like_gtk {
            let menus = ["/w1/File", "/w1/Open Recent", "/w1/Edit", "/w1/View"];
            s.desk.submenus.extend(menus.map(str::to_string));
        }
    }
    fake
}

/// This one takes the person to be gone so long after their last input.
pub(super) fn gone_after(fake: Arc<Fake>, pause_ms: u64) -> Arc<Fake> {
    let mut fake = Arc::into_inner(fake).unwrap();
    fake.hub = Hub::new(pause_ms, 4096);
    Arc::new(fake)
}

fn arrange(to: Arrange) -> Step {
    Step::Arrange {
        window: WindowSel::Focused,
        to,
    }
}

fn menu(path: &[&str]) -> Step {
    Step::Menu {
        window: WindowSel::Focused,
        path: path.iter().map(|name| name.to_string()).collect(),
    }
}

fn one(d: &LinuxDesktop, step: Step) -> StepResult {
    d.act(&[step], true).remove(0)
}

/// Every new step, each of which would do something if it ran.
fn every_step() -> Vec<Step> {
    vec![
        arrange(Arrange::Resize { w: 640, h: 480 }),
        arrange(Arrange::Move { x: 300, y: 200 }),
        arrange(Arrange::Maximize),
        arrange(Arrange::Minimize),
        arrange(Arrange::Restore),
        menu(&["File", "New"]),
    ]
}

/// Nothing was asked of the window manager and no action of an element was
/// run.
fn untouched(fake: &Fake) {
    let s = fake.state();
    assert_eq!(s.desk.asked, []);
    assert_eq!(s.desk.menu_ops, []);
    assert_eq!(s.ops, []);
}

fn refused(r: &StepResult, code: ErrorCode) {
    assert_eq!((r.effect, r.error), (Effect::Refused, Some(code)), "{r:?}");
}

/// For the log, because the words of a step can fit several windows.
#[test]
fn the_result_of_a_window_step_has_the_window_it_went_on_with() {
    let focus = |window| Step::Focus { window };
    let mut steps = every_step();
    steps.push(focus(WindowSel::Focused));
    for step in steps {
        let fake = placed_editor();
        let d = fake.desktop();
        let r = one(&d, step);
        assert_eq!(r.window, Some(1), "{r:?}");
        let nowhere = WindowSel::Title("no window has this title".into());
        assert_eq!(one(&d, focus(nowhere)).window, None);
        assert_eq!(one(&d, Step::Wait { ms: 0 }).window, None);
    }
}

#[test]
fn the_monitors_are_numbered_from_the_main_one() {
    let fake = editor();
    let d = fake.desktop();
    let list = d.displays().unwrap();
    let found: Vec<(u32, i32, f64, bool)> = list
        .iter()
        .map(|d| (d.number, d.rect.x, d.scale, d.main))
        .collect();
    assert_eq!(
        found,
        [
            (1, 0, 1.0, true),
            (2, -2560, 2.0, false),
            (3, 1920, 1.5, false)
        ]
    );
}

#[test]
fn a_monitor_is_looked_at_by_its_number() {
    let fake = editor();
    let d = fake.desktop();
    // The scripted screen is 800 by 600, so it holds a part of monitor 1.
    let look = d.look(&LookTarget::Display(1), 0).unwrap();
    assert_eq!(look.rect, Rect::new(0, 0, 800, 600));
    let error = d.look(&LookTarget::Display(4), 0).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(
        error.message,
        "there is no monitor 4; the numbers there are: 1, 2, 3"
    );
    // Two monitors that share it.
    fake.state().desk.monitors = vec![
        (Rect::new(300, 0, 500, 600), 1.0, true),
        (Rect::new(0, 0, 300, 600), 1.0, false),
    ];
    let look = d.look(&LookTarget::Display(2), 0).unwrap();
    assert_eq!(look.rect, Rect::new(0, 0, 300, 600));
}

#[test]
fn there_is_no_picture_of_a_window_that_may_be_at_another_place() {
    let fake = editor();
    fake.add(window(2, "Mail", false), vec![]);
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let own = LookTarget::Window(WindowSel::Id(1));
    let targets = [own, LookTarget::Element(save)];
    for target in &targets {
        d.look(target, 0).unwrap();
    }
    fake.state().desk.guessed.insert(1);
    for target in &targets {
        let error = d.look(target, 0).unwrap_err();
        assert_eq!(error.code, ErrorCode::Refused);
        assert!(error.message.contains("could show another one"));
    }
    // One that is told for sure is shown all the same.
    d.look(&LookTarget::Window(WindowSel::Id(2)), 0).unwrap();
}

#[test]
fn a_window_step_is_confirmed_by_the_window_managers_own_answer() {
    let fake = placed_editor();
    let d = fake.desktop();
    let cases = [
        (
            Arrange::Move { x: -900, y: 50 },
            "from normal [40,60 400x300] to normal [-900,50 400x300]",
        ),
        (
            Arrange::Resize { w: 640, h: 480 },
            "from normal [-900,50 400x300] to normal [-900,50 640x480]",
        ),
        (
            Arrange::Maximize,
            "from normal [-900,50 640x480] to maximized [0,0 1920x1080]",
        ),
        (
            Arrange::Restore,
            "from maximized [0,0 1920x1080] to normal [-900,50 640x480]",
        ),
    ];
    for (to, detail) in cases {
        let r = one(&d, arrange(to));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        assert_eq!((r.route.as_str(), r.detail.as_str()), ("window", detail));
        assert_eq!(r.step, to.echo("focused"));
        let moved = |c: &deskhawk_core::Change| matches!(c.kind, ChangeKind::WindowMoved { .. });
        assert!(r.changes.iter().any(moved), "{r:?}");
    }
    // A window manager that takes the request and does nothing.
    fake.state().desk.deaf = true;
    let r = one(&d, arrange(Arrange::Move { x: 10, y: 60 }));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(
        r.detail,
        "the system was asked, and nothing had changed after 0.4 s: normal [-900,50 640x480]"
    );
}

#[test]
fn a_size_below_the_windows_smallest_is_unverified_with_the_one_it_got() {
    let fake = placed_editor();
    let d = fake.desktop();
    let r = one(&d, arrange(Arrange::Resize { w: 150, h: 60 }));
    assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
    assert!(
        r.detail.starts_with("asked for 150x60, it is 200x100;"),
        "{r:?}"
    );
}

#[test]
fn a_step_that_would_hide_the_title_bar_names_the_nearest_place() {
    let fake = placed_editor();
    let d = fake.desktop();
    // The title bar is above the window: at 0 it is off the main monitor.
    let r = one(&d, arrange(Arrange::Move { x: 100, y: 0 }));
    refused(&r, ErrorCode::Refused);
    assert!(
        r.detail.ends_with("the nearest allowed position is 100,24"),
        "{r:?}"
    );
    // On the monitor at 200% the part that has to show is 240 pixels wide.
    let r = one(&d, arrange(Arrange::Move { x: -2900, y: 300 }));
    refused(&r, ErrorCode::Refused);
    assert!(
        r.detail
            .ends_with("the nearest allowed position is -2720,300"),
        "{r:?}"
    );
    untouched(&fake);
    let r = one(&d, arrange(Arrange::Move { x: -2720, y: 300 }));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
}

#[test]
fn a_monitor_unplugged_after_displays_no_longer_counts() {
    let fake = placed_editor();
    let d = fake.desktop();
    let left = d.displays().unwrap()[1].rect;
    let there = Arrange::Move {
        x: left.x + 100,
        y: left.y + 100,
    };
    fake.state().desk.monitors.remove(1);
    let r = one(&d, arrange(there));
    refused(&r, ErrorCode::Refused);
    assert!(r.detail.contains("the nearest allowed position is"));
    untouched(&fake);
    // Unplugged while the window is asked for its place, before the check.
    let right = Arrange::Move { x: 2000, y: 100 };
    let unplug: Meanwhile = Box::new(|_, s| {
        s.desk.monitors.pop();
    });
    fake.state().desk.meanwhile = Some((When::Asking, unplug));
    let r = one(&d, arrange(right));
    refused(&r, ErrorCode::Refused);
    untouched(&fake);
}

#[test]
fn minimizing_the_last_window_of_a_program_is_said() {
    let fake = placed_editor();
    fake.add(window(2, "Second page", false), vec![]);
    let d = fake.desktop();
    let minimize = |id: u64| Step::Arrange {
        window: WindowSel::Id(id),
        to: Arrange::Minimize,
    };
    let r = one(&d, minimize(2));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.detail, "from normal [0,0 400x300] to minimized");
    let r = one(&d, minimize(1));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert!(
        r.detail.contains(
            "this was the last window of app (process 100) on screen; if this command was started from it, its output is hidden too"
        ),
        "{r:?}"
    );
    // The other window is on a desktop that is not shown, so it is not on
    // screen either.
    let fake = placed_editor();
    fake.add(window(2, "Second page", false), vec![]);
    fake.state().desk.elsewhere.insert(2);
    let r = one(&fake.desktop(), minimize(1));
    assert!(
        r.detail.contains("this was the last window of app"),
        "{r:?}"
    );
}

#[test]
fn no_window_or_menu_step_runs_while_the_person_uses_the_pc() {
    // Each step waits for the person, so they run side by side.
    std::thread::scope(|scope| {
        for step in every_step() {
            scope.spawn(move || {
                let fake = notes(true);
                let d = fake.desktop();
                fake.hub.guard.note_user_input();
                let r = one(&d, step);
                refused(&r, ErrorCode::Paused);
                untouched(&fake);
                assert_eq!(fake.state().inputs, [""; 0]);
            });
        }
    });
}

#[test]
fn a_window_or_menu_step_waits_until_the_person_is_done() {
    std::thread::scope(|scope| {
        for step in every_step() {
            scope.spawn(move || {
                let fake = gone_after(notes(true), 500);
                let d = fake.desktop();
                if matches!(&step, Step::Arrange { to, .. } if *to == Arrange::Restore) {
                    // Something to restore.
                    one(&d, arrange(Arrange::Maximize));
                }
                fake.hub.guard.note_user_input();
                let began = Instant::now();
                let r = one(&d, step);
                assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
                assert!(began.elapsed() >= Duration::from_millis(400), "{r:?}");
            });
        }
    });
}

/// By then nobody waits for the change any more.
#[test]
fn a_window_step_that_has_run_for_10_seconds_asks_for_nothing() {
    let fake = placed_editor();
    let d = fake.desktop();
    let to = Arrange::Move { x: 300, y: 200 };
    let blank = one(&d, Step::Wait { ms: 0 });
    let after = |seconds: u64| {
        let began = Instant::now().checked_sub(Duration::from_secs(seconds));
        let window = WindowSel::Id(1);
        let engine = &d.engine;
        engine.arrange_step(began.unwrap(), &window, &to, &Anywhere, blank.clone())
    };
    let r = after(10);
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::Timeout)),
        "{r:?}"
    );
    untouched(&fake);
    assert_eq!(after(8).effect, Effect::Confirmed);
}

type Ending = (fn(&Hub, &mut State), ErrorCode);

/// What ends a step, whenever it comes. The last is a mouse button that went
/// down and is held still: by the time the step looks, the guard forgot it.
const ENDINGS: [Ending; 3] = [
    (|hub, _| hub.guard.note_user_input(), ErrorCode::Paused),
    (|hub, _| hub.guard.stop("stop key"), ErrorCode::Stopped),
    (|_, s| s.button_before = true, ErrorCode::Paused),
];

#[test]
fn a_window_step_ends_when_the_person_starts_or_a_stop_comes_right_before_it() {
    for (happens, code) in ENDINGS {
        for step in every_step() {
            if matches!(step, Step::Menu { .. }) {
                continue;
            }
            let fake = notes(true);
            let d = fake.desktop();
            if matches!(&step, Step::Arrange { to, .. } if *to == Arrange::Restore) {
                // Something to restore.
                one(&d, arrange(Arrange::Maximize));
                fake.state().desk.asked.clear();
            }
            let then: Meanwhile = Box::new(happens);
            fake.state().desk.meanwhile = Some((When::Asking, then));
            refused(&one(&d, step), code);
            untouched(&fake);
        }
    }
}

#[test]
fn a_menu_step_ends_when_the_person_starts_or_a_stop_comes_right_before_it_acts() {
    let moments = [
        (false, When::Asking),
        (false, When::Item(MenuOp::Open)),
        (false, When::Item(MenuOp::Press)),
        (true, When::Item(MenuOp::Open)),
        (true, When::HowPressed),
        (true, When::Choosing),
        (true, When::Key),
    ];
    for (happens, code) in ENDINGS {
        for (like_gtk, when) in moments {
            let fake = notes(like_gtk);
            let d = fake.desktop();
            let then: Meanwhile = Box::new(happens);
            fake.state().desk.meanwhile = Some((when, then));
            let r = one(&d, menu(&["File", "New"]));
            refused(&r, code);
            let s = fake.state();
            assert_eq!(s.inputs, ["activate 1"], "no key: {when:?}");
            // Nor is the item left as the chosen one, for the person's own
            // Enter to press.
            assert_eq!(s.desk.chosen.is_some(), when == When::Key, "{when:?}");
            if when == When::Item(MenuOp::Open) {
                assert_eq!(s.desk.menu_ops, []);
                continue;
            }
            // The menu was open by then. It is the person's turn now, so it
            // is not closed under their hands.
            let opened = ("/w1/File".to_string(), MenuOp::Open);
            assert_eq!(s.desk.menu_ops, [opened], "{when:?}");
            assert!(r.detail.ends_with("; what was opened is left as it is"));
        }
    }
}

/// An app limit that holds window 1 for as long as this says so.
struct Holds(Arc<AtomicBool>);

impl Holds {
    fn new() -> Holds {
        Holds(Arc::new(AtomicBool::new(true)))
    }

    /// From that moment on it does not.
    fn lets_go(&self, when: When) -> Option<(When, Meanwhile)> {
        let holds = Arc::clone(&self.0);
        let then = move |_: &Hub, _: &mut State| holds.store(false, Ordering::SeqCst);
        Some((when, Box::new(then)))
    }
}

impl Bounds for Holds {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        panic!("no step of these is for a point")
    }

    fn keyboard(&self) -> Result<()> {
        panic!("the keys go to the menu of the window that was asked about")
    }

    fn window(&self, id: u64) -> Result<()> {
        if id == 1 && self.0.load(Ordering::SeqCst) {
            return Ok(());
        }
        Err(Error::new(ErrorCode::OutOfScope, "that is outside"))
    }

    fn item(&self, id: u64, _: &Element) -> Result<()> {
        self.window(id)
    }

    fn program(&self, app: &str) -> Result<()> {
        assert_eq!(app, "app");
        self.window(1)
    }
}

/// An app limit that everything is inside of. To find the window that it is
/// asked about it lists them, and this happens every time.
struct Lists<F>(F);

impl<F: Fn() + Sync> Bounds for Lists<F> {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        panic!("no step of these is for a point")
    }

    fn keyboard(&self) -> Result<()> {
        panic!("the keys go to the menu of the window that was asked about")
    }

    fn window(&self, _: u64) -> Result<()> {
        (self.0)();
        Ok(())
    }

    fn item(&self, _: u64, _: &Element) -> Result<()> {
        Ok(())
    }

    fn program(&self, _: &str) -> Result<()> {
        Ok(())
    }
}

/// It counts as use of the mouse, and the guard sees no event of it.
#[test]
fn no_window_or_menu_step_runs_while_the_person_holds_a_mouse_button() {
    for step in every_step() {
        let fake = notes(true);
        let d = fake.desktop();
        fake.state().button_before = true;
        let r = one(&d, step);
        refused(&r, ErrorCode::Paused);
        assert_eq!(r.detail, "a mouse button is held down");
        untouched(&fake);
        assert_eq!(fake.state().inputs, [""; 0], "not brought to the front");
    }
}

#[test]
fn a_window_or_menu_step_that_waited_for_its_turn_asks_everything_again() {
    type Ends = fn(&Fake, &Holds);
    let ends: [(Ends, ErrorCode); 3] = [
        (
            |_, limit| limit.0.store(false, Ordering::SeqCst),
            ErrorCode::OutOfScope,
        ),
        (
            |fake, _| fake.hub.guard.note_user_input(),
            ErrorCode::Paused,
        ),
        (
            |fake, _| fake.hub.guard.stop("stop key"),
            ErrorCode::Stopped,
        ),
    ];
    for (happens, code) in ends {
        let fake = notes(true);
        let d = fake.desktop();
        let limit = Holds::new();
        let mut steps = every_step();
        // There is nothing to restore, so nothing would be asked for.
        steps.retain(|step| !matches!(step, Step::Arrange { to, .. } if *to == Arrange::Restore));
        let run = |step: Step| d.act_within(&step, &limit).unwrap();
        for r in in_line(&d, steps, run, || happens(&fake, &limit)) {
            refused(&r, code);
        }
        untouched(&fake);
        assert_eq!(fake.state().inputs, [""; 0], "not brought to the front");
    }
}

/// A key that another call sends meanwhile would go to the window that comes
/// to the front, or into the menu that is open.
#[test]
fn a_window_or_menu_step_keeps_its_turn_until_it_has_acted() {
    let moved = arrange(Arrange::Move { x: 300, y: 200 });
    for (step, like_gtk, when) in [
        (moved, false, When::Asking),
        (menu(&["File", "New"]), false, When::Item(MenuOp::Press)),
        (menu(&["File", "New"]), true, When::Key),
    ] {
        let fake = notes(like_gtk);
        let d = fake.desktop();
        let is_free = |d: &LinuxDesktop| d.engine.turn.take(Duration::ZERO, &|| Ok(())).is_ok();
        let (other, free) = (Arc::clone(&d), Arc::new(Mutex::new(None)));
        let told = Arc::clone(&free);
        let look: Meanwhile = Box::new(move |_, _| *told.lock().unwrap() = Some(is_free(&other)));
        fake.state().desk.meanwhile = Some((when, look));
        let r = one(&d, step);
        assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
        assert_eq!(*free.lock().unwrap(), Some(false), "{when:?}");
        assert!(is_free(&d), "and no longer than that");
    }
}

#[test]
fn a_menu_step_asks_the_limit_right_before_it_acts() {
    let run = |like_gtk, when, path: &[&str]| {
        let fake = notes(like_gtk);
        let d = fake.desktop();
        let limit = Holds::new();
        fake.state().desk.meanwhile = limit.lets_go(when);
        let r = d.act_within(&menu(path), &limit).unwrap();
        (fake, r)
    };
    let left = "; what was opened is left as it is";
    for (like_gtk, when) in [
        (false, When::Asking),
        // To tell what an item offers takes an app its time.
        (false, When::Telling(MenuOp::Open)),
        (false, When::Item(MenuOp::Open)),
        (false, When::Telling(MenuOp::Press)),
        (false, When::Item(MenuOp::Press)),
        (true, When::HowPressed),
        (true, When::Choosing),
        (true, When::Key),
    ] {
        let (fake, r) = run(like_gtk, when, &["File", "New"]);
        refused(&r, ErrorCode::OutOfScope);
        let s = fake.state();
        assert_eq!(s.pressed_items(), [""; 0], "{when:?}");
        assert_eq!(s.inputs, ["activate 1"], "no key: {when:?}");
        // Nor is it left as the chosen one.
        assert_eq!(s.desk.chosen.is_some(), when == When::Key, "{when:?}");
        if matches!(when, When::Telling(MenuOp::Open) | When::Item(MenuOp::Open)) {
            assert_eq!(s.desk.menu_ops, [], "{when:?}");
            continue;
        }
        assert!(r.detail.ends_with(left), "{r:?}");
        assert_eq!(s.desk.open, ["/w1/File"], "{when:?}");
    }
    // Nor is a menu closed, by its own action or by Escape.
    for (like_gtk, when) in [
        (false, When::Telling(MenuOp::Close)),
        (false, When::Item(MenuOp::Close)),
        (true, When::Key),
    ] {
        let (fake, r) = run(like_gtk, when, &["File", "Export"]);
        assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
        assert!(r.detail.ends_with(left), "{r:?}");
        let s = fake.state();
        assert_eq!(s.inputs, ["activate 1"], "no key: {when:?}");
        assert_eq!(s.desk.open, ["/w1/File"], "{when:?}");
    }
}

/// After a wait for the person the windows are listed once more before the
/// window comes to the front, and that takes its time.
#[test]
fn a_window_is_not_brought_to_the_front_once_the_person_starts_or_a_stop_comes() {
    fn next(happens: fn(&Hub, &mut State)) -> Meanwhile {
        Box::new(move |hub, s| {
            if hub.guard.paused() {
                s.desk.meanwhile = Some((When::Listed, next(happens)));
            } else {
                happens(hub, s);
            }
        })
    }
    for (happens, code) in ENDINGS {
        let fake = gone_after(notes(true), 500);
        let d = fake.desktop();
        fake.hub.guard.note_user_input();
        fake.state().desk.meanwhile = Some((When::Listed, next(happens)));
        refused(&one(&d, menu(&["File", "New"])), code);
        assert_eq!(fake.state().inputs, [""; 0]);
        untouched(&fake);
    }
}

#[test]
fn no_escape_is_sent_once_the_person_starts_or_a_stop_comes() {
    for (happens, _) in ENDINGS {
        // The app has no action that closes its menu, so Escape would do it.
        for when in [When::Item(MenuOp::Close), When::Key] {
            let fake = notes(true);
            let d = fake.desktop();
            let then: Meanwhile = Box::new(happens);
            fake.state().desk.meanwhile = Some((when, then));
            let r = one(&d, menu(&["File", "Export"]));
            assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
            assert!(
                r.detail.ends_with("; what was opened is left as it is"),
                "{r:?}"
            );
            let s = fake.state();
            assert_eq!(s.desk.open, ["/w1/File"]);
            assert_eq!(s.sent("escape"), 0);
        }
    }
}

#[test]
fn no_escape_is_sent_once_the_menu_is_closed() {
    // The app says that it has no action to close its menu, and by then the
    // menu closed by itself.
    let fake = notes(true);
    let d = fake.desktop();
    let closes: Meanwhile = Box::new(|_, s| s.show_menu("/w1/File", false));
    fake.state().desk.meanwhile = Some((When::Item(MenuOp::Close), closes));
    let r = one(&d, menu(&["File", "Export"]));
    assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
    assert!(
        r.detail.ends_with("; what was opened is closed again"),
        "{r:?}"
    );
    let s = fake.state();
    assert_eq!(s.desk.open, [""; 0]);
    assert_eq!(s.sent("escape"), 0);
}

/// The menu closes after the engine saw it open and is about to send the key,
/// and before its last look.
#[test]
fn no_key_is_sent_when_the_menu_is_gone_at_the_last_look() {
    let enter = "the menu closed, so no key was sent";
    let escape = "; what was opened is closed again";
    for (path, key, code, says) in [
        (["File", "New"], "enter", ErrorCode::Refused, enter),
        (["File", "Export"], "escape", ErrorCode::NotFound, escape),
    ] {
        let run = |closes: bool| {
            let fake = notes(true);
            let d = fake.desktop();
            let then: Meanwhile = Box::new(move |_, s| {
                if closes {
                    s.desk.chosen = None;
                    s.show_menu("/w1/File", false);
                }
            });
            fake.state().desk.meanwhile = Some((When::Key, then));
            let r = one(&d, menu(&path));
            assert!(fake.state().desk.meanwhile.is_none(), "{key}: {r:?}");
            (fake, r)
        };
        // With the menu still open, that moment is the one before this key.
        let (fake, _) = run(false);
        assert_eq!(fake.state().inputs, ["activate 1", key]);

        let (fake, r) = run(true);
        let s = fake.state();
        assert_eq!(s.inputs, ["activate 1"], "no key: {r:?}");
        assert_eq!(s.desk.astray, 0);
        assert_eq!(s.pressed_items(), [""; 0]);
        assert_eq!(r.error, Some(code), "{r:?}");
        assert!(r.detail.contains(says), "{r:?}");
    }
}

/// The menu is open for all that was read, and the last question about it gets
/// no answer, or the item is gone by then.
#[test]
fn no_key_is_sent_when_the_last_look_gets_no_answer() {
    let gone = "the menu closed, so no key was sent";
    let silent = "no answer for this item";
    std::thread::scope(|scope| {
        for (code, says) in [
            (ErrorCode::Timeout, silent),
            (ErrorCode::Os, silent),
            (ErrorCode::StaleRef, gone),
            (ErrorCode::NotFound, gone),
        ] {
            for (path, says) in [
                (["File", "New"], says),
                (
                    ["File", "Export"],
                    "; what was opened could not be closed again",
                ),
            ] {
                scope.spawn(move || {
                    let fake = notes(true);
                    let d = fake.desktop();
                    fake.state().desk.shows_fails = Some(code);
                    let r = one(&d, menu(&path));
                    let s = fake.state();
                    assert_eq!(s.inputs, ["activate 1"], "no key: {code:?}, {r:?}");
                    assert_eq!(s.pressed_items(), [""; 0]);
                    assert!(r.error.is_some(), "{r:?}");
                    assert!(r.detail.contains(says), "{code:?}: {r:?}");
                });
            }
        }
    });
}

/// Run a menu step in an app like one made with GTK 3, let this happen while
/// its `n`th question is answered, and tell how many it asked, as far as `n`,
/// and what it sent. From the look before the first key on, the app takes
/// `read_takes` to tell what is in its window. With no menu open Enter and
/// Escape go to the window itself, and else to whatever is in front.
fn no_key_goes_astray(
    path: [&str; 2],
    read_takes: Duration,
    n: usize,
    happens: Happens,
) -> (usize, Vec<String>) {
    let fake = notes(true);
    fake.add(window(2, "Letter", false), vec![]);
    let d = fake.desktop();
    let slows: Meanwhile = Box::new(move |_, s| s.desk.read_takes = read_takes);
    fake.state().desk.meanwhile = Some((When::Key, slows));
    fake.state().desk.at_question = Some((n, happens));
    let limit = Lists(|| fake.answered());
    let r = d.act_within(&menu(&path), &limit).unwrap();
    let s = fake.state();
    let sent = s.inputs.clone();
    assert_eq!(
        s.desk.astray, 0,
        "question {n}, a read of {read_takes:?}: {sent:?}, {r:?}"
    );
    (s.desk.at_question.map_or(n, |(left, _)| n - left), sent)
}

/// An app has a second for an action. To list the windows for the app limit
/// can take as long, when another app on the desktop is slow.
#[test]
fn a_slow_look_at_the_app_limit_does_not_count_as_a_slow_app() {
    let run = |like_gtk: bool, slow: usize| {
        let fake = notes(like_gtk);
        let d = fake.desktop();
        let asked = AtomicUsize::new(0);
        let limit = Lists(|| {
            if asked.fetch_add(1, Ordering::SeqCst) + 1 == slow {
                std::thread::sleep(Duration::from_millis(1200));
            }
        });
        let r = d.act_within(&menu(&["File", "New"]), &limit).unwrap();
        assert_eq!(r.effect, Effect::Confirmed, "question {slow}: {r:?}");
        asked.into_inner()
    };
    std::thread::scope(|scope| {
        for like_gtk in [false, true] {
            let asked = run(like_gtk, 0);
            assert!(asked > 2, "only {asked} questions");
            for slow in 1..=asked {
                scope.spawn(move || run(like_gtk, slow));
            }
        }
    });
}

/// The app, the system and the limit take their time to answer, and the menu
/// can close or another window come to the front meanwhile. After a read that
/// is slow enough the list of windows is too old, and a new one is made
/// between that read and the key.
#[test]
fn a_key_for_a_menu_goes_to_one_that_is_open_and_nowhere_else() {
    let closes: Happens = |fake| {
        let mut s = fake.state();
        s.desk.chosen = None;
        s.show_menu("/w1/File", false);
    };
    let overtakes: Happens = |fake| {
        fake.state().overtake(2);
        fake.hub.windows_dirty();
    };
    std::thread::scope(|scope| {
        // One item is pressed with Enter, and the menu of the other closed
        // with Escape.
        for (path, key) in [(["File", "New"], "enter"), (["File", "Print"], "escape")] {
            for takes in [Duration::ZERO, Duration::from_millis(410)] {
                let (asked, sent) = no_key_goes_astray(path, takes, usize::MAX, |_| ());
                assert!(asked > 4, "only {asked} questions");
                assert_eq!(sent, ["activate 1", key], "a read of {takes:?}");
                for happens in [closes, overtakes] {
                    for n in 1..=asked {
                        scope.spawn(move || no_key_goes_astray(path, takes, n, happens));
                    }
                }
            }
        }
    });
}

/// The engine lists the windows and reads them again when something changed.
/// What a test planned for a question of a step does not happen then.
#[test]
fn what_the_engine_asks_by_itself_is_no_question_of_a_step() {
    let fake = editor();
    let d = fake.desktop();
    let _ = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let seq = d.status().seq;
    let finds = |change: fn(&ChangeKind) -> bool| {
        let began = Instant::now();
        while !d.changes_since(seq).0.iter().any(|c| change(&c.kind)) {
            assert!(began.elapsed() < TIME, "nobody looked");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    fake.state().desk.at_question = Some((1, |_| ()));
    fake.add(window(2, "Letter", false), vec![]);
    fake.hub.windows_dirty();
    finds(|kind| matches!(kind, ChangeKind::WindowOpened { .. }));
    fake.state().node_mut(1, "Ready").value = Some("working".into());
    fake.hub.mark(1);
    finds(|kind| matches!(kind, ChangeKind::ElementChanged { .. }));
    assert!(fake.state().desk.at_question.is_some());
}

#[test]
fn no_key_is_sent_to_another_window() {
    // Another window comes to the front before the menu is closed again, and
    // before the item is pressed.
    let cases = [
        (["File", "Export"], When::Item(MenuOp::Close)),
        (["File", "New"], When::Choosing),
    ];
    for (path, when) in cases {
        let fake = notes(true);
        fake.add(window(2, "Letter", false), vec![]);
        let d = fake.desktop();
        let overtake: Meanwhile = Box::new(|_, s| s.overtake(2));
        fake.state().desk.meanwhile = Some((when, overtake));
        let r = one(&d, menu(&path));
        assert!(r.error.is_some(), "{r:?}");
        assert!(
            r.detail
                .ends_with("; what was opened could not be closed again"),
            "{r:?}"
        );
        let s = fake.state();
        assert_eq!(s.inputs, ["activate 1"], "no key");
        assert_eq!(s.desk.open, ["/w1/File"]);
        assert_eq!(s.pressed_items(), [""; 0]);
    }
}

#[test]
fn no_window_or_menu_step_runs_after_a_stop() {
    for step in every_step() {
        let fake = notes(true);
        let d = fake.desktop();
        d.stop("the person said so");
        refused(&one(&d, step), ErrorCode::Stopped);
        untouched(&fake);
    }
}

#[test]
fn no_window_or_menu_step_runs_where_the_persons_input_is_not_seen() {
    let fake = notes(true);
    fake.state().caps.guard = false;
    let d = fake.desktop();
    for step in every_step() {
        refused(&one(&d, step), ErrorCode::NoAccess);
    }
    untouched(&fake);
}

#[test]
fn on_wayland_the_new_steps_are_unsupported_and_nobody_waits() {
    let fake = Fake::quiet(wayland());
    fake.add(window(1, "Notes", true), vec![]);
    let d = fake.desktop();
    fake.hub.guard.note_user_input();
    let began = Instant::now();
    for step in every_step() {
        let says = match step {
            Step::Menu { .. } => "Wayland does not tell whether the person is using them",
            _ => "Wayland lets no program move, resize, maximize or minimize",
        };
        let r = one(&d, step);
        refused(&r, ErrorCode::Unsupported);
        assert!(r.detail.contains(says), "{r:?}");
    }
    // Less than one of them would wait for the person.
    assert!(began.elapsed() < Duration::from_secs(3));
    untouched(&fake);
    for error in [
        d.displays().unwrap_err(),
        d.look(&LookTarget::Display(2), 0).unwrap_err(),
    ] {
        assert_eq!(error.code, ErrorCode::Unsupported);
        assert!(error.message.contains("Wayland"), "{error}");
    }
}

#[test]
fn without_a_way_to_send_keys_no_menu_is_opened() {
    // An app like one made with GTK 3 closes its menu on Escape only.
    let fake = notes(true);
    fake.state().caps.input = false;
    let d = fake.desktop();
    let r = one(&d, menu(&["File", "New"]));
    refused(&r, ErrorCode::Unsupported);
    assert_eq!(r.detail, fake.why_no_input());
    untouched(&fake);
}

/// They are requests to the window manager and send no input.
#[test]
fn a_window_is_placed_without_a_way_to_send_input() {
    let fake = notes(false);
    fake.state().caps.input = false;
    let d = fake.desktop();
    let r = one(&d, arrange(Arrange::Move { x: 200, y: 150 }));
    assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
}

#[test]
fn a_menu_path_is_opened_through_the_items_own_actions() {
    let fake = notes(false);
    let d = fake.desktop();
    let r = one(&d, menu(&["File", "Save As"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.route, "pattern");
    assert_eq!(r.detail, "a window of the same program opened");
    assert_eq!(r.step, "menu focused \"File\" > \"Save As\"");
    let s = fake.state();
    assert_eq!(
        s.desk.menu_ops[..2],
        [
            ("/w1/File".to_string(), MenuOp::Open),
            ("/w1/Save As...".to_string(), MenuOp::Press)
        ]
    );
    assert_eq!(s.inputs, ["activate 1"], "no mouse and no key");
    drop(s);
    // Only what the item did is listed, not the menus on the way.
    assert!(!r.changes.is_empty());
    for change in &r.changes {
        assert!(
            matches!(
                change.kind,
                ChangeKind::WindowOpened { .. } | ChangeKind::WindowFocused { .. }
            ),
            "{change:?}"
        );
    }
}

#[test]
fn an_item_is_chosen_and_pressed_with_enter_in_an_app_that_a_press_holds_up() {
    let fake = notes(true);
    let d = fake.desktop();
    let r = one(&d, menu(&["File", "Save As"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.route, "input");
    assert_eq!(r.detail, "a window of the same program opened");
    let s = fake.state();
    let pressed = ("/w1/Save As...".to_string(), MenuOp::Press);
    let opened = ("/w1/File".to_string(), MenuOp::Open);
    assert_eq!(s.desk.menu_ops, [opened, pressed]);
    assert_eq!(s.inputs, ["activate 1", "enter"]);
    drop(s);

    // Enter presses whatever is chosen, so it is not sent when the item is
    // not.
    let fake = notes(true);
    fake.state().desk.no_choice = true;
    let r = one(&fake.desktop(), menu(&["File", "New"]));
    refused(&r, ErrorCode::Refused);
    let s = fake.state();
    assert_eq!((s.sent("enter"), s.sent("escape")), (0, 1));
    assert_eq!(s.pressed_items(), [""; 0]);
    drop(s);

    // An item of the bar itself has no menu in which it could be chosen.
    let fake = notes(true);
    let r = one(&fake.desktop(), menu(&["Tools"]));
    refused(&r, ErrorCode::Refused);
    let said = "\"Tools\" stands in the menu bar itself";
    assert!(r.detail.contains(said), "{r:?}");
    untouched(&fake);
}

#[test]
fn an_item_is_not_used_any_more_once_nobody_waits_for_it() {
    std::thread::scope(|scope| {
        for op in [MenuOp::Open, MenuOp::Press] {
            scope.spawn(move || {
                let fake = notes(false);
                fake.state().desk.tells_not = Some(op);
                let d = fake.desktop();
                let r = one(&d, menu(&["File", "New"]));
                assert_eq!(
                    (r.effect, r.error),
                    (Effect::Failed, Some(ErrorCode::Timeout)),
                    "{r:?}"
                );
                let says = "the app did not answer in time";
                assert!(r.detail.starts_with(says), "{r:?}");
                // Only now the app is done.
                let told = fake.state().desk.told;
                fake.state().desk.tells_not = None;
                while fake.state().desk.told == told {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let ops = fake.state().desk.menu_ops.clone();
                assert!(ops.iter().all(|(_, was)| *was != op), "{ops:?}");
            });
        }
    });
}

/// The app can take its time to tell what an item offers, or to choose it.
#[test]
fn an_item_is_not_pressed_once_the_time_of_the_step_is_up() {
    std::thread::scope(|scope| {
        for (like_gtk, when) in [
            (false, When::Choosing),
            (true, When::Choosing),
            (true, When::Key),
        ] {
            scope.spawn(move || {
                let fake = notes(like_gtk);
                let slow = Duration::from_millis(750);
                let late: Meanwhile = Box::new(|_, _| std::thread::sleep(TIME / 4));
                {
                    let mut s = fake.state();
                    s.desk.tells_late = vec![(MenuOp::Open, slow), (MenuOp::Press, slow)];
                    s.desk.meanwhile = Some((when, late));
                }
                let d = fake.desktop();
                let blank = one(&d, Step::Wait { ms: 0 });
                // Three fifths of its time are over, and the menus take what
                // is left of it but for a moment.
                let began = Instant::now().checked_sub(TIME / 5 * 3).unwrap();
                let path = ["File", "Open Recent", "letter.txt"].map(str::to_string);
                let engine = &d.engine;
                let r = engine.menu_step(began, &WindowSel::Id(1), &path, &Anywhere, blank);
                assert_eq!(
                    (r.effect, r.error),
                    (Effect::Failed, Some(ErrorCode::Timeout)),
                    "{r:?}"
                );
                assert!(r.detail.contains("5 seconds in all"), "{r:?}");
                let s = fake.state();
                assert_eq!(s.pressed_items(), [""; 0]);
                assert_eq!(s.sent("enter"), 0);
                assert_eq!(s.desk.chosen.is_some(), when == When::Key);
                // The menus are closed all the same, and only those that
                // have no action for it with a key.
                assert_eq!(s.desk.open, [""; 0]);
                assert_eq!(s.sent("escape") > 0, like_gtk, "{:?}", s.inputs);
            });
        }
    });
}

/// The waits for the person and for the turn are part of a menu step's time,
/// and so is every answer of the system.
#[test]
fn no_window_comes_to_the_front_once_the_time_of_the_step_is_up() {
    // It is up before the step begins, or while the system is asked.
    let left = Duration::from_millis(200);
    let slow: Happens = |_| std::thread::sleep(Duration::from_millis(200));
    for (since, late) in [(TIME, None), (TIME - left, Some((1, slow)))] {
        let fake = notes(true);
        fake.add(window(2, "Letter", false), vec![]);
        fake.state().overtake(2);
        let d = fake.desktop();
        let blank = one(&d, Step::Wait { ms: 0 });
        fake.hub.windows_dirty();
        fake.state().desk.at_question = late;
        let began = Instant::now().checked_sub(since).unwrap();
        let path = ["File", "New"].map(str::to_string);
        let engine = &d.engine;
        let r = engine.menu_step(began, &WindowSel::Id(1), &path, &Anywhere, blank);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Failed, Some(ErrorCode::Timeout)),
            "{r:?}"
        );
        assert_eq!(
            r.detail,
            "the menus took too long: a menu step has 5 seconds in all"
        );
        assert_eq!(fake.state().inputs, [""; 0]);
    }
}

/// A request that went out may have been carried out, whether an answer came
/// or not.
#[test]
fn a_press_without_an_answer_is_judged_by_what_it_did() {
    for like_gtk in [true, false] {
        let fake = notes(like_gtk);
        fake.state().desk.mute = true;
        let d = fake.desktop();
        let r = one(&d, menu(&["File", "New"]));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        let r = one(&d, menu(&["File", "Save"]));
        assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
        assert_eq!(fake.state().pressed_items(), ["/w1/New", "/w1/Save"]);
        let r = one(&d, menu(&["File", "Export"]));
        assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
        assert!(
            r.detail.ends_with("; what was opened is closed again"),
            "{r:?}"
        );
    }
}

/// A new window mostly means that the item opened it. Not one that comes
/// while the app still tells what the item offers.
#[test]
fn a_window_that_appears_before_an_item_is_pressed_does_not_end_the_step() {
    let fake = notes(false);
    let d = fake.desktop();
    let appear: Meanwhile = Box::new(|hub, s| {
        s.windows.push(window(2, "Letter", false));
        hub.windows_dirty();
    });
    {
        let mut s = fake.state();
        s.desk.meanwhile = Some((When::Telling(MenuOp::Press), appear));
        s.desk.tells_late = vec![(MenuOp::Press, Duration::from_millis(750))];
    }
    let r = one(&d, menu(&["File", "New"]));
    assert_eq!(fake.state().pressed_items(), ["/w1/New"]);
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
}

#[test]
fn a_menu_of_a_minimized_window_is_used_once_the_window_is_back() {
    let fake = notes(false);
    let d = fake.desktop();
    let r = one(&d, arrange(Arrange::Minimize));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    // By then it is back, and the item has nothing to do with that.
    fake.state().desk.tells_late = vec![(MenuOp::Press, Duration::from_millis(200))];
    let by_id = Step::Menu {
        window: WindowSel::Id(1),
        path: ["File", "Save"].map(str::to_string).to_vec(),
    };
    let r = one(&d, by_id);
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(fake.state().windows[0].rect, PLACE);
}

#[test]
fn a_menu_that_stays_open_after_the_press_is_closed_again() {
    let fake = notes(false);
    let d = fake.desktop();
    let r = one(&d, menu(&["File", "Open Recent", "letter.txt"]));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(r.detail, "the program tells of no change");
    let s = fake.state();
    assert_eq!(s.desk.open, [""; 0]);
    let closed: Vec<&str> = s
        .desk
        .menu_ops
        .iter()
        .skip_while(|(_, op)| *op != MenuOp::Press)
        .skip(1)
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(closed, ["/w1/Open Recent", "/w1/File"]);
    assert_eq!(s.sent("escape"), 0);
    drop(s);
    assert_eq!(r.changes, [], "a menu that comes and goes is no change");
}

#[test]
fn items_the_app_tells_of_only_while_their_menu_shows_are_no_changes() {
    let fake = notes(true);
    let d = fake.desktop();
    let r = one(&d, menu(&["File", "Open Recent", "letter"]));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    // The reply names the item when it was asked for by a part of its name.
    assert!(r.detail.starts_with("pressed \"letter.txt\"; "), "{r:?}");
    assert_eq!(r.changes, []);
    // What the item itself did is still listed, and nothing else is.
    let r = one(&d, menu(&["File", "New"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.changes.len(), 1, "{r:?}");
    let is_value = |field: &str| field == "value";
    assert!(
        matches!(&r.changes[0].kind, ChangeKind::ElementChanged { field, .. } if is_value(field)),
        "{r:?}"
    );
}

/// The first app tells nothing of the item once its menu is closed: it is
/// asked for that one item.
#[test]
fn a_check_mark_is_seen_though_its_menu_is_closed_again() {
    for like_gtk in [true, false] {
        let fake = notes(like_gtk);
        let d = fake.desktop();
        let r = one(&d, menu(&["View", "Status Bar"]));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        assert_eq!(r.detail, "the item is checked now");
        // One of a group, chosen for the first and for the second time.
        let r = one(&d, menu(&["View", "Dark"]));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        assert_eq!(r.detail, "the item is selected now");
        let r = one(&d, menu(&["View", "Dark"]));
        assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    }
}

/// An app made with Qt 5 gives the number of an item that is gone to the next
/// one it makes, and a menu can be made anew by one of its own items.
#[test]
fn the_check_mark_of_another_item_with_the_same_number_tells_nothing() {
    for (like_gtk, when) in [(true, When::Key), (false, When::Item(MenuOp::Press))] {
        let fake = notes(like_gtk);
        let anew: Meanwhile = Box::new(|_, s| {
            let item = s.node_mut(1, "Save");
            (item.name, item.toggle) = ("Wrap Lines".into(), Some(1));
        });
        fake.state().desk.meanwhile = Some((when, anew));
        let r = one(&fake.desktop(), menu(&["File", "Save"]));
        assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
        assert!(fake.state().desk.meanwhile.is_none());
    }
}

#[test]
fn an_item_is_confirmed_by_what_changed_and_only_then() {
    let fake = notes(true);
    let d = fake.desktop();
    let r = one(&d, menu(&["file", "new"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.detail, "the window has changed");
    // "Save" fits "Save As..." too, but it is the whole name of one item.
    let r = one(&d, menu(&["File", "Save"]));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(fake.state().pressed_items(), ["/w1/New", "/w1/Save"]);
}

/// Mousepad, for one, puts spaces after the names of its items.
#[test]
fn an_item_is_found_by_its_name_though_the_app_adds_spaces_to_it() {
    let fake = notes(true);
    {
        let mut s = fake.state();
        s.node_mut(1, "Save").name = "Save      ".into();
        s.node_mut(1, "Save As...").name = "Save As...      ".into();
    }
    let d = fake.desktop();
    let r = one(&d, menu(&["File", "Save"]));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(fake.state().pressed_items(), ["/w1/Save"]);
}

/// The windows of an app that does not answer are listed as they were, so
/// what it opened since is missing in the list.
#[test]
fn nothing_new_in_an_app_that_does_not_answer_is_no_sign_of_no_change() {
    let fake = notes(false);
    let d = fake.desktop();
    let then: Meanwhile = Box::new(|_, s| s.desk.silent = Some(s.windows.clone()));
    fake.state().desk.meanwhile = Some((When::Item(MenuOp::Press), then));
    let r = one(&d, menu(&["File", "Save As"]));
    assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
    assert_eq!(fake.state().windows.len(), 2, "the dialog is there");
}

#[test]
fn what_a_read_did_not_get_to_is_no_sign_of_no_change() {
    for (cut, effect) in [(false, Effect::NoChange), (true, Effect::Unverified)] {
        let fake = notes(false);
        fake.state().desk.cut = cut;
        let r = one(&fake.desktop(), menu(&["File", "Save"]));
        assert_eq!((r.effect, r.error), (effect, None), "{r:?}");
    }
}

#[test]
fn what_hides_while_a_menu_is_open_is_no_change_and_keeps_its_ref() {
    for like_gtk in [false, true] {
        let fake = notes(like_gtk);
        fake.state().desk.hides = Some("Ready");
        let d = fake.desktop();
        let known = ref_of(&d, "Ready");
        let r = one(&d, menu(&["File", "Save"]));
        assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
        assert_eq!(r.changes, []);
        assert_eq!(ref_of(&d, "Ready"), known);
        // Once the step is over, what is gone is gone.
        let mut s = fake.state();
        let at = s.trees[&1].iter().position(|n| n.name == "Ready").unwrap();
        let node = s.trees.get_mut(&1).unwrap().remove(at);
        let path = s.paths.get_mut(&1).unwrap().remove(at);
        drop(s);
        fake.hub.mark(1);
        d.see(&WindowSel::Focused, &see_all()).unwrap();
        let target = known.clone();
        let r = one(&d, Step::Invoke { target });
        assert_eq!(r.error, Some(ErrorCode::StaleRef), "{r:?}");
        // One that comes later is another one.
        let mut s = fake.state();
        s.trees.get_mut(&1).unwrap().insert(at, node);
        s.paths.get_mut(&1).unwrap().insert(at, path);
        drop(s);
        fake.hub.mark(1);
        assert_ne!(ref_of(&d, "Ready"), known);
    }
}

#[test]
fn an_item_that_minimizes_the_last_window_of_its_program_says_so() {
    // Alone, beside one that shows, and beside one on another desktop.
    for (second, elsewhere, last) in [
        (false, false, true),
        (true, false, false),
        (true, true, true),
    ] {
        let fake = notes(false);
        if second {
            fake.add(window(2, "Second page", false), vec![]);
        }
        if elsewhere {
            fake.state().desk.elsewhere.insert(2);
        }
        let r = one(&fake.desktop(), menu(&["View", "Minimize"]));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        assert!(r.detail.starts_with("the window is minimized now"), "{r:?}");
        let says = "this was the last window of app (process 100) on screen";
        assert_eq!(r.detail.contains(says), last, "{r:?}");
    }
}

#[test]
fn a_menu_step_presses_nothing_it_must_not_press_and_closes_what_it_opened() {
    let cases: &[(&[&str], Effect, ErrorCode, &str)] = &[
        (
            &["File", "Print"],
            Effect::Refused,
            ErrorCode::Refused,
            "\"Print...\" is disabled",
        ),
        (
            &["File", "Quit"],
            Effect::Refused,
            ErrorCode::Refused,
            "can close the whole window or end the program, going by its name; to do that on purpose: focus 0x1, then key alt+f4",
        ),
        // Told by its shortcut, <Primary>q.
        (
            &["File", "Leave"],
            Effect::Refused,
            ErrorCode::Refused,
            "can close the whole window or end the program, going by its shortcut; to do that on purpose: focus 0x1, then key ctrl+q",
        ),
        (
            &["File", "Export"],
            Effect::Failed,
            ErrorCode::NotFound,
            "\"File\" shows no \"Export\"; it shows \"New\", \"Open Recent\", \"Save\", \"Save As...\", \"Print...\" (disabled), \"Quit\", \"Leave\"",
        ),
        (
            &["File", "Open Recent", "invoice"],
            Effect::Failed,
            ErrorCode::NotFound,
            "\"Open Recent\" shows no \"invoice\"; it shows \"letter.txt\"",
        ),
        (
            &["Edit", "Copy"],
            Effect::Refused,
            ErrorCode::Refused,
            "\"Copy\" fits 2 items in \"Edit\"",
        ),
        (
            &["File", "New", "Page"],
            Effect::Failed,
            ErrorCode::NotFound,
            "it was not pressed",
        ),
    ];
    for like_gtk in [true, false] {
        for (path, effect, code, says) in cases {
            let fake = notes(like_gtk);
            let d = fake.desktop();
            let r = one(&d, menu(path));
            assert_eq!((r.effect, r.error), (*effect, Some(*code)), "{r:?}");
            assert!(r.detail.contains(says), "{r:?}");
            assert!(
                r.detail.ends_with("; what was opened is closed again"),
                "{r:?}"
            );
            let s = fake.state();
            assert_eq!(s.desk.open, [""; 0]);
            assert_eq!(s.pressed_items(), [""; 0]);
            // GTK has no action that closes a menu: one Escape for each.
            let opened = s.desk.menu_ops.iter();
            let opened = opened.filter(|(_, op)| *op == MenuOp::Open).count();
            let escapes = if like_gtk { opened } else { 0 };
            assert_eq!(s.sent("escape"), escapes, "{path:?}");
            assert_eq!(s.sent("enter"), 0);
        }
    }
    // The two refs are the items' own.
    let fake = notes(false);
    let d = fake.desktop();
    let snap = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let r = one(&d, menu(&["Edit", "Copy"]));
    for e in snap.elements.iter().filter(|e| e.name == "Copy") {
        assert!(r.detail.contains(&format!("{} \"Copy\"", e.r)), "{r:?}");
    }
}

#[test]
fn an_item_whose_shortcut_is_not_told_in_time_is_not_pressed() {
    let fake = notes(true);
    fake.state().desk.slow = Some("/w1/Save".into());
    let d = fake.desktop();
    let r = one(&d, menu(&["File", "Save"]));
    refused(&r, ErrorCode::Refused);
    let says = "did not say which shortcut";
    assert!(r.detail.contains(says), "{r:?}");
    assert_eq!(fake.state().pressed_items(), [""; 0]);
}

/// An app can build its menu anew just after it opened. The item that was
/// read is gone then, and what is in its place can end the app.
#[test]
fn an_item_that_is_gone_when_it_is_asked_for_its_shortcut_is_not_pressed() {
    let fake = notes(true);
    fake.state().desk.replaced = Some("/w1/Save".into());
    let d = fake.desktop();
    let r = one(&d, menu(&["File", "Save"]));
    refused(&r, ErrorCode::Refused);
    let says = "could not be told (the element is gone), so it cannot be told whether it closes the window";
    assert!(r.detail.contains(says), "{r:?}");
    assert_eq!(fake.state().pressed_items(), [""; 0]);
}

#[test]
fn an_item_the_app_calls_a_submenu_is_opened_though_nothing_hangs_below_it() {
    let fake = notes(true);
    fake.state().desk.submenus.insert("/w1/Tools".into());
    // It is busy when it is asked for the first time, which is no "no".
    fake.state().desk.busy_at = Some("/w1/Tools".into());
    let d = fake.desktop();
    let began = Instant::now();
    let r = one(&d, menu(&["Tools", "Options"]));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::Timeout)),
        "{r:?}"
    );
    assert!(r.detail.contains("a menu step has 5 seconds in all"));
    assert!(began.elapsed() < TIME * 3);
    let ops = fake.state().desk.menu_ops.clone();
    assert_eq!(ops, [("/w1/Tools".to_string(), MenuOp::Open)]);
}

#[test]
fn a_menu_that_no_action_opens_is_unsupported() {
    let fake = notes(true);
    fake.state().desk.submenus.insert("/w1/Tools".into());
    fake.state().desk.no_action.insert("/w1/Tools".into());
    let d = fake.desktop();
    let r = one(&d, menu(&["Tools", "Options"]));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Unsupported)),
        "{r:?}"
    );
    let why = "\"Tools\" has a menu, but the app offers no action that opens it";
    assert!(r.detail.contains(why), "{}", r.detail);
    let s = fake.state();
    assert!(s.desk.menu_ops.is_empty());
    assert_eq!(s.inputs, ["activate 1"], "no key");
    drop(s);
    // The refs in a reply are the ones before a name in quotes, and a name
    // must not bring one with it.
    fake.state().node_mut(1, "Tools").name = "Tools\" e77 \"x".into();
    fake.hub.mark(1);
    let r = one(&d, menu(&["Tools", "Options"]));
    let why = "\"Tools  e77  x\" has a menu";
    assert!(r.detail.contains(why), "{}", r.detail);
}

#[test]
fn a_password_field_plays_no_part_in_a_menu_step() {
    let fake = notes(true);
    let d = fake.desktop();
    for path in [
        &["File", "New"][..],
        &["File", "Quit"],
        &["File", "Export"],
        &["Secret"],
        &[SECRET],
    ] {
        let r = one(&d, menu(path));
        let told = format!("{:?} {} {:?}", r.effect, r.detail, r.changes);
        assert!(!told.contains(SECRET) || path == [SECRET], "{told}");
        if path.len() == 1 {
            assert_eq!(r.error, Some(ErrorCode::NotFound));
        }
    }
    let ops = fake.state().desk.menu_ops.clone();
    assert!(!ops.iter().any(|(path, _)| path.contains("Secret")));
    // Its value is in no reply that shows everything either.
    let seen = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let secret = seen.elements.iter().find(|e| e.password).unwrap();
    assert_eq!(secret.value, None);
}

#[test]
fn a_call_keeps_its_limits_of_steps_and_time() {
    let fake = notes(true);
    let d = fake.desktop();
    let many = vec![arrange(Arrange::Maximize); MAX_STEPS + 1];
    let out = d.act(&many, true);
    assert_eq!(out.len(), MAX_STEPS + 1);
    for r in &out {
        refused(r, ErrorCode::Invalid);
    }
    for step in every_step() {
        // 26 of its 45 seconds are over: too few are left for such a step.
        let began = Instant::now().checked_sub(Duration::from_secs(26));
        let began = began.expect("a clock that began before that");
        let r = d.engine.act_since(began, &[step], true).remove(0);
        refused(&r, ErrorCode::Refused);
        assert!(r.detail.starts_with("this call has run for 2"), "{r:?}");
    }
    untouched(&fake);
    // No wait after one lasts longer than the call may, and nobody waits to
    // find that out.
    let called = Instant::now();
    for step in every_step() {
        let out = d.act(&[step, Step::Wait { ms: 45_000 }], false);
        refused(&out[1], ErrorCode::Refused);
    }
    assert!(called.elapsed() < Duration::from_secs(40));
}

/// The registry of the apps can miss its time at any moment.
#[test]
fn a_window_did_not_close_because_no_list_can_be_made() {
    let no_answer = || Some(Error::os("the accessibility registry did not answer"));
    // From before the read, during one that takes its time, and during one
    // that fails as well.
    for (before, fails) in [(true, false), (false, false), (false, true)] {
        let fake = notes(true);
        let d = fake.desktop();
        d.windows().unwrap();
        let mut s = fake.state();
        s.read_error = no_answer().filter(|_| fails);
        if before {
            s.list_error = no_answer();
        } else {
            s.desk.read_takes = Duration::from_millis(450);
            s.desk.at_question = Some((1, |fake| {
                let error = Error::os("the accessibility registry did not answer");
                fake.state().list_error = Some(error);
            }));
        }
        drop(s);
        if before {
            fake.hub.windows_dirty();
        }
        let e = d.engine.force_read(1).err().expect("no list, no read");
        assert_eq!(e.code, ErrorCode::Os, "{e:?}");
    }
}

#[test]
fn a_menu_is_not_called_closed_when_no_list_can_be_made() {
    let fake = notes(true);
    let d = fake.desktop();
    let mute: Meanwhile = Box::new(|_, s| {
        s.list_error = Some(Error::os("the accessibility registry did not answer"));
    });
    fake.state().desk.meanwhile = Some((When::Item(MenuOp::Close), mute));
    let r = one(&d, menu(&["File", "Export"]));
    assert_eq!(fake.state().desk.open, ["/w1/File"]);
    let says = "; whether what was opened is closed again cannot be told";
    assert!(r.detail.ends_with(says), "{r:?}");
}
