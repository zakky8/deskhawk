//! The displays, the window placing and the menus of the pretend desktop,
//! and the tests of what is built on them: `displays`, the window steps and
//! `menu`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use deskhawk_core::menu::TIME;
use deskhawk_core::place::Arrange;
use deskhawk_core::{
    Anywhere, Bounds, Change, ChangeKind, Desktop, Effect, Element, ErrorCode, LookTarget, Scope,
    SeeOptions, Step, StepResult, WindowSel, MAX_STEPS,
};

use super::*;
use crate::desk::put_over;
use crate::engine::lock;
use crate::engine_tests::in_line;
use crate::guard::{TapEvent, TapKind};
use crate::sys::HeldWindows;
use crate::windows::{self, AxWindow};
use crate::{keycodes, plan};
use crate::{MacConfig, MacDesktop};

type Meanwhile = Box<dyn FnOnce(&Guard, &mut FakeState) + Send>;

/// A moment in a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum When {
    /// The system is asked which windows there are.
    Listing,
    /// It has just told that.
    Listed,
    /// The window that is to come to the front was found.
    Raising,
    /// It has just come out of the Dock, and is to come to the front next.
    Undocked,
    /// The app is asked where the window is, or for the items of a menu.
    Asking,
    /// The app allows the change, and the engine looks for the last time
    /// before the request goes out.
    Putting,
    /// The app told what the item offers, and the engine looks for the last
    /// time before this goes out.
    Item(MenuOp),
    /// The app has just told that nothing there closes its menu.
    NoClose,
    /// The app is asked for one item of a menu once more.
    Again,
    /// The app is asked which of its windows has the keys.
    Keys,
    /// The app has just told whether a sheet of the window has them.
    Sheet,
    /// The app has just told whether a menu shows.
    Shown,
}

pub(crate) struct Desk {
    /// The displays: rectangle, scale, main or not. The main one is first.
    pub monitors: Vec<(Rect, f64, bool)>,
    pub kept: KeptFree,
    /// The smallest size a window takes.
    smallest: (i32, i32),
    /// The app lets its windows be resized.
    sizable: bool,
    /// What the app was asked for, whether it does it, and whether it is too
    /// late with its answer.
    put: Vec<(u64, Put)>,
    deaf: bool,
    late: bool,
    /// How long the app takes for each of these requests.
    takes: Duration,
    /// How long it takes to list the windows.
    pub lists_take: Duration,
    /// So often the app was asked which of its windows has the keys.
    keys_asked: usize,
    /// Happens once, at that moment.
    meanwhile: Option<(When, Meanwhile)>,
    /// What the app then waits for before it answers.
    waits: Option<Box<dyn FnOnce() + Send>>,
    /// A window the app does not tell of.
    untold: Option<u64>,
    /// The app does not answer for its windows. One in the Dock is missing
    /// in the list then.
    silent: bool,
    /// A window on another Space, or of a hidden app. The list leaves it out.
    out_of_sight: Option<u64>,
    /// The app does not say in time which window has the keys.
    pub mute: bool,
    /// The app lists its windows in the other order.
    backwards: bool,
    /// Left out of the list, because the app did not say that it is in the
    /// Dock. With `true` the app says so when a step asks for that, and the
    /// other one is out of the list then.
    unlisted: Option<(u64, bool)>,
    /// The windows steps hold on to, by the id they are listed with.
    pub held: HeldWindows,
    /// So many elements do the next reads reach, one number for each read.
    /// With 0 the app does not answer at all.
    reaches: Vec<usize>,
    /// The app does not say in time what its fields hold.
    pub keeps_fields: bool,
    /// Something of the window goes away during every read of it.
    pub goes_stale: bool,
    /// The window of the app that lies over another one is a sheet of it.
    pub sheet: bool,
    /// The app does not say in time whether the window with the keys is one.
    pub keeps_sheets: bool,
    /// The element with this name is not there while a menu is open.
    hides: Option<&'static str>,
    /// When a window that was in the Dock is back at its place.
    arrives: Option<Instant>,
    /// The menu bar and everything below it, in order.
    menus: Vec<Item>,
    /// The items whose menu shows, outermost first.
    open: Vec<&'static str>,
    /// The menu items that were pressed and the menus that were cancelled.
    done: Vec<String>,
    /// So often Escape went out with no menu open, or to another window.
    astray: usize,
    /// Menus offer an action that closes them.
    cancels: bool,
    /// The app takes too long to tell of the items of an open menu.
    slow: bool,
    /// How long the app takes to tell whether an item offers that.
    tells_in: fn(MenuOp) -> Duration,
    /// The item that is gone when the app answers for its press.
    vanishes: Option<&'static str>,
}

#[derive(Clone, Default)]
struct Item {
    /// What it is told apart by. Its name is that, up to a "#".
    key: &'static str,
    /// The item whose menu it is in; none for the menu bar.
    parent: Option<&'static str>,
    aid: &'static str,
    enabled: bool,
    /// What the app finds when it checks the item, which it does only when
    /// the menu opens.
    usable: bool,
    mark: bool,
    opens: bool,
    /// `None`: the app does not say in time.
    shortcut: Option<&'static str>,
}

struct MenuHandle(&'static str);

impl Default for Desk {
    fn default() -> Self {
        Desk {
            monitors: vec![(Rect::new(0, 0, 1440, 900), 2.0, true)],
            kept: KeptFree {
                menu_bar: Some(25),
                dock: Rect::new(200, 830, 1040, 70),
            },
            smallest: (200, 100),
            sizable: true,
            put: Vec::new(),
            deaf: false,
            late: false,
            takes: Duration::ZERO,
            lists_take: Duration::ZERO,
            keys_asked: 0,
            meanwhile: None,
            waits: None,
            untold: None,
            silent: false,
            out_of_sight: None,
            mute: false,
            backwards: false,
            unlisted: None,
            held: HeldWindows::default(),
            reaches: Vec::new(),
            keeps_fields: false,
            goes_stale: false,
            sheet: false,
            keeps_sheets: false,
            hides: None,
            arrives: None,
            menus: menus(),
            open: Vec::new(),
            done: Vec::new(),
            astray: 0,
            cancels: true,
            slow: false,
            tells_in: |_| Duration::ZERO,
            vanishes: None,
        }
    }
}

fn item(parent: &'static str, key: &'static str) -> Item {
    Item {
        key,
        parent: (!parent.is_empty()).then_some(parent),
        enabled: true,
        usable: true,
        shortcut: Some(""),
        ..Item::default()
    }
}

fn menus() -> Vec<Item> {
    let bar = |key| Item {
        opens: true,
        ..item("", key)
    };
    vec![
        bar("Apple"),
        item("Apple", "Shut Down…"),
        bar("Notes"),
        item("Notes", "About Notes"),
        Item {
            aid: "terminate:",
            shortcut: Some("cmd+q"),
            ..item("Notes", "Quit Notes")
        },
        bar("File"),
        Item {
            shortcut: Some("cmd+n"),
            ..item("File", "New")
        },
        Item {
            opens: true,
            ..item("File", "Open Recent")
        },
        item("Open Recent", "letter.txt"),
        item("File", "Save"),
        item("File", "Save As…"),
        Item {
            enabled: false,
            usable: false,
            ..item("File", "Print…")
        },
        // It could be used the last time the app looked.
        Item {
            usable: false,
            ..item("File", "Revert")
        },
        Item {
            shortcut: Some("cmd+q"),
            ..item("File", "Leave")
        },
        Item {
            shortcut: None,
            ..item("File", "Quiet")
        },
        item("File", "Close"),
        bar("Edit"),
        item("Edit", "Copy#1"),
        item("Edit", "Copy#2"),
        bar("View"),
        item("View", "Ruler"),
        item("View", "Minimize"),
        bar("Tools"),
    ]
}

impl Desk {
    fn node(&self, item: &Item) -> MenuNode {
        let at = self.menus.iter().position(|i| i.key == item.key);
        let place = 20 * at.unwrap_or(0) as i32;
        MenuNode {
            node: RawNode {
                runtime_id: vec![at.unwrap_or(0) as i32],
                control_type: 50011,
                name: item.key.split('#').next().unwrap_or_default().to_string(),
                aid: item.aid.to_string(),
                rect: Rect::new(20, 25 + place, 200, 20),
                enabled: item.enabled,
                toggle: item.mark.then_some(1),
                ..RawNode::default()
            },
            handle: Arc::new(MenuHandle(item.key)),
            opens: item.opens,
            shortcut: item.shortcut.map(str::to_string),
        }
    }

    fn below(&self, parent: Option<&str>) -> Vec<MenuNode> {
        let inside = self.menus.iter().filter(|item| item.parent == parent);
        inside.map(|item| self.node(item)).collect()
    }

    /// The time of a read can be up before it reached every element. The
    /// answer says whether it was.
    pub fn cut_short(&mut self, nodes: &mut Vec<RawNode>) -> Result<bool> {
        if let Some(name) = self.hides.filter(|_| !self.open.is_empty()) {
            nodes.retain(|node| node.name != name);
        }
        let reaches = (!self.reaches.is_empty()).then(|| self.reaches.remove(0));
        if reaches == Some(0) {
            return Err(Error::timeout("the app did not answer in time"));
        }
        if self.goes_stale {
            return Err(Error::stale("the element is gone"));
        }
        if self.keeps_fields {
            nodes.iter_mut().for_each(|node| node.value = None);
        }
        let cut = reaches.is_some_and(|reaches| reaches < nodes.len());
        nodes.truncate(reaches.unwrap_or(nodes.len()));
        Ok(cut)
    }

    /// Escape closes the menu that was opened last, when it goes to the app
    /// with the menus.
    pub fn keys(&mut self, events: &[InputEvent], ours: bool) {
        if events != plan::chord_plan(&keycodes::parse_chord("escape").unwrap()) {
            return;
        }
        if !ours || self.open.pop().is_none() {
            self.astray += 1;
        }
    }
}

impl FakeState {
    pub(super) fn listed(&self) -> Vec<WindowInfo> {
        let missing = |w: &&WindowInfo| self.desk.silent && w.pid == 7 && w.minimized;
        let left_out = |w: &&WindowInfo| self.desk.unlisted.is_some_and(|(id, _)| id == w.id);
        let unseen = |w: &&WindowInfo| self.desk.out_of_sight == Some(w.id);
        let there = self.windows.iter();
        let there = there.filter(|w| !missing(w) && !left_out(w) && !unseen(w));
        there.cloned().collect()
    }

    /// The windows an app tells of, as it describes them.
    fn told(&self, pid: u32) -> (Vec<u64>, Vec<AxWindow>) {
        let told = |w: &&WindowInfo| w.pid == pid && self.desk.untold != Some(w.id);
        let mut own: Vec<&WindowInfo> = self.windows.iter().filter(told).collect();
        if self.desk.backwards {
            own.reverse();
        }
        let described = own.iter().map(|w| AxWindow {
            rect: w.rect,
            title: w.title.clone(),
            minimized: w.minimized,
        });
        (own.iter().map(|w| w.id).collect(), described.collect())
    }

    /// A window of another app comes to the front.
    fn overtake(&mut self) {
        let there = Rect::new(100, 100, 300, 200);
        self.add_window(window(9, 8, "Letter", there, true), notes_tree());
    }
}

/// The same at the `n`th moment of its kind, counted from 1.
fn at(n: usize, when: When, happens: Meanwhile) -> Option<(When, Meanwhile)> {
    if n <= 1 {
        return Some((when, happens));
    }
    let later: Meanwhile = Box::new(move |_, s| s.desk.meanwhile = at(n - 1, when, happens));
    Some((when, later))
}

fn key_of(handle: &Handle) -> Result<&'static str> {
    let item = handle.downcast_ref::<MenuHandle>();
    item.map(|item| item.0)
        .ok_or_else(|| Error::os("not a menu item of this desktop"))
}

impl FakeSys {
    /// Let what was planned for this moment happen.
    pub(super) fn moment(&self, when: When) {
        let mut s = self.lock();
        let Some(guard) = s.guard.clone() else { return };
        s.desk.keys_asked += usize::from(when == When::Keys);
        if let Some((_, happens)) = s.desk.meanwhile.take_if(|(at, _)| *at == when) {
            happens(&guard, &mut s);
        }
        let waits = s.desk.waits.take();
        drop(s);
        if let Some(waits) = waits {
            waits();
        }
    }

    /// The window that the app's own list gives for a listed one.
    pub(super) fn window_like(&self, info: &WindowInfo, list: &[WindowInfo]) -> Result<u64> {
        let (ids, described) = self.lock().told(info.pid);
        let at = windows::sure_ax_window(info, list, &described)?;
        at.map(|at| ids[at])
            .ok_or_else(|| Error::refused("the app does not tell of this window"))
    }

    /// The window whose live element is used for a listed one: that which a
    /// step holds on to, else the first in the app's list that is like it.
    pub(super) fn element_of(&self, info: &WindowInfo) -> u64 {
        let s = self.lock();
        let (ids, described) = s.told(info.pid);
        let like = windows::pick_ax_window(info.rect, &info.title, &described);
        let held = s.desk.held.get(info.id);
        let held = held.map(|element| fake(&element).unwrap().window);
        held.or(like.map(|at| ids[at])).unwrap_or(info.id)
    }

    pub(super) fn told_by(&self, pid: u32) -> Option<Vec<WindowInfo>> {
        let mut s = self.lock();
        if let Some((_, true)) = s.desk.unlisted {
            s.desk.unlisted = s.desk.untold.map(|id| (id, false));
            return Some(s.listed());
        }
        let missed = s.desk.silent || s.desk.unlisted.is_some();
        (pid != 7 || !missed).then(|| s.listed())
    }

    pub(super) fn place_of(&self, id: u64) -> Result<(Rect, bool)> {
        self.moment(When::Asking);
        let s = self.lock();
        let found = s.windows.iter().find(|w| w.id == id);
        let found = found.ok_or_else(|| Error::stale("the window closed"))?;
        let mut rect = found.rect;
        // On its way out of the Dock it is somewhere else each time.
        if let Some(at) = s.desk.arrives {
            rect.y += at.saturating_duration_since(Instant::now()).as_millis() as i32;
        }
        Ok((rect, found.minimized))
    }

    pub(super) fn put_window(
        &self,
        id: u64,
        to: &Put,
        now: &dyn Fn() -> Result<()>,
    ) -> Result<bool> {
        if !self.lock().desk.sizable && matches!(to, Put::Size(..) | Put::Over(_)) {
            return Err(Error::refused(
                "the app does not let this window be resized",
            ));
        }
        let now = || {
            self.moment(When::Putting);
            now()
        };
        if let Put::Over(r) = *to {
            let place = || self.request(id, Put::At(r.x, r.y));
            return put_over(&now, &place, &|| self.request(id, Put::Size(r.w, r.h)));
        }
        now()?;
        self.request(id, *to)
    }

    /// The app gets a request.
    fn request(&self, id: u64, to: Put) -> Result<bool> {
        let takes = self.lock().desk.takes;
        std::thread::sleep(takes);
        let mut s = self.lock();
        s.desk.put.push((id, to));
        let late = s.desk.late;
        if s.desk.deaf {
            return Ok(late);
        }
        let (w, h) = s.desk.smallest;
        let window = s.windows.iter_mut().find(|w| w.id == id);
        let window = window.ok_or_else(|| Error::stale("the window closed"))?;
        match to {
            Put::At(x, y) => (window.rect.x, window.rect.y) = (x, y),
            Put::Size(new_w, new_h) => {
                (window.rect.w, window.rect.h) = (new_w.max(w), new_h.max(h));
            }
            Put::Over(rect) => window.rect = rect,
            Put::Minimized(yes) => window.minimized = yes,
        }
        Ok(late)
    }

    pub(super) fn bar_of(&self, pid: u32) -> Result<Vec<MenuNode>> {
        let s = self.lock();
        Ok(if pid == 7 { s.desk.below(None) } else { vec![] })
    }

    pub(super) fn item_shows(&self, item: &Handle) -> Result<bool> {
        let key = key_of(item)?;
        let shows = self.lock().desk.open.contains(&key);
        self.moment(When::Shown);
        Ok(shows)
    }

    pub(super) fn below_item(&self, item: &Handle) -> Result<Option<Vec<MenuNode>>> {
        let key = key_of(item)?;
        if !self.lock().desk.open.contains(&key) {
            return Ok(None);
        }
        self.moment(When::Asking);
        let s = self.lock();
        if s.desk.slow {
            return Err(Error::timeout("the app answers too slowly"));
        }
        Ok(Some(s.desk.below(Some(key))))
    }

    pub(super) fn item_now(&self, item: &Handle) -> Result<RawNode> {
        let key = key_of(item)?;
        self.moment(When::Again);
        let s = self.lock();
        let found = s.desk.menus.iter().find(|i| i.key == key);
        let found = found.ok_or_else(|| Error::stale("the menu item is gone"))?;
        Ok(s.desk.node(found).node)
    }

    /// One of an item's own actions.
    pub(super) fn item_op(
        &self,
        item: &Handle,
        op: MenuOp,
        now: &dyn Fn() -> Result<()>,
    ) -> Result<bool> {
        let key = key_of(item)?;
        let tells_in = self.lock().desk.tells_in;
        std::thread::sleep(tells_in(op));
        if op == MenuOp::Close && !self.lock().desk.cancels {
            self.moment(When::NoClose);
            return Err(Error::refused("no action for that is offered"));
        }
        self.moment(When::Item(op));
        now()?;
        let mut s = self.lock();
        if op == MenuOp::Close {
            s.desk.done.push(format!("cancel {key}"));
            s.desk.open.retain(|open| *open != key);
            return Ok(false);
        }
        s.desk.done.push(format!("press {key}"));
        let found = s.desk.menus.iter().find(|i| i.key == key);
        if found.is_some_and(|item| item.opens) {
            s.desk.open.push(key);
            // The app checks the items of a menu that opens, and does not
            // answer while it shows.
            let inside = s.desk.menus.iter_mut().filter(|i| i.parent == Some(key));
            inside.for_each(|item| item.enabled = item.usable);
            return Ok(true);
        }
        s.desk.open.clear();
        match key {
            "New" => {
                let window = s.windows.iter().find(|w| w.focused).map_or(1, |w| w.id);
                let hello = FakeHandle { window, key: 5 };
                s.node_mut(&hello).unwrap().name.push('*');
            }
            "Save As…" => {
                let there = Rect::new(100, 100, 300, 200);
                s.add_window(window(2, 7, "Save As", there, true), notes_tree());
            }
            "Ruler" => {
                let ruler = s.desk.menus.iter_mut().find(|i| i.key == key).unwrap();
                ruler.mark = !ruler.mark;
            }
            "Minimize" => {
                let front = s.windows.iter_mut().filter(|w| w.focused);
                front.for_each(|w| w.minimized = true);
            }
            _ => {}
        }
        if s.desk.vanishes == Some(key) {
            return Err(Error::stale("the menu item is gone"));
        }
        Ok(false)
    }
}

fn config() -> MacConfig {
    MacConfig {
        settle_quiet_ms: 20,
        settle_deadline_ms: 150,
        window_poll_ms: 20,
        read_deadline_ms: 500,
        ..MacConfig::default()
    }
}

fn start(sys: &Arc<FakeSys>) -> Arc<MacDesktop> {
    MacDesktop::with_sys(config(), sys.clone()).unwrap()
}

/// The Notes window at `PLACE`, on the main one of three displays.
fn placed() -> Arc<FakeSys> {
    let sys = FakeSys::new();
    {
        let mut s = sys.lock();
        s.windows[0].rect = PLACE;
        s.desk.monitors = vec![
            (Rect::new(0, 0, 1440, 900), 2.0, true),
            (Rect::new(-1920, -100, 1920, 1080), 1.0, false),
            (Rect::new(1440, 0, 1280, 800), 1.5, false),
        ];
    }
    sys
}

const PLACE: Rect = Rect {
    x: 40,
    y: 60,
    w: 400,
    h: 300,
};

fn arrange(to: Arrange) -> Step {
    arrange_of(WindowSel::Focused, to)
}

fn arrange_of(window: WindowSel, to: Arrange) -> Step {
    Step::Arrange { window, to }
}

fn menu(path: &[&str]) -> Step {
    menu_of(WindowSel::Focused, path)
}

fn menu_of(window: WindowSel, path: &[&str]) -> Step {
    Step::Menu {
        window,
        path: path.iter().map(|name| name.to_string()).collect(),
    }
}

fn one(desk: &MacDesktop, step: Step) -> StepResult {
    desk.act(&[step], true).remove(0)
}

/// The same step, for window 1.
fn for_window_1(step: Step) -> Step {
    match step {
        Step::Arrange { to, .. } => arrange_of(WindowSel::Id(1), to),
        Step::Menu { path, .. } => Step::Menu {
            window: WindowSel::Id(1),
            path,
        },
        other => other,
    }
}

/// Wait until the engine has noted such a change.
fn until_noted(d: &MacDesktop, change: impl Fn(&Change) -> bool) {
    let began = Instant::now();
    while !d.engine.timeline.changes_since(0).0.iter().any(&change) {
        assert!(began.elapsed() < Duration::from_secs(10), "never noted");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Wait until it has seen the window there.
fn until_seen(d: &MacDesktop, window: u64, at: Rect) {
    let there = ChangeKind::WindowMoved { rect: at };
    until_noted(d, |c| c.window == window && c.kind == there);
}

/// Moves that follow each other closely are noted as one.
fn past_the_last_move() {
    std::thread::sleep(Duration::from_millis(300));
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

fn person(guard: &Guard) {
    guard.on_event(&TapEvent {
        kind: TapKind::Pointer,
        keycode: 0,
        flags: 0,
        user_data: 0,
        source_pid: 0,
    });
}

/// A desktop on which this step has something to do.
fn placed_for(step: &Step) -> (Arc<FakeSys>, Arc<MacDesktop>) {
    placed_with(step, config())
}

fn placed_with(step: &Step, cfg: MacConfig) -> (Arc<FakeSys>, Arc<MacDesktop>) {
    let sys = placed();
    let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
    if matches!(step, Step::Arrange { to, .. } if *to == Arrange::Restore) {
        one(&d, arrange(Arrange::Maximize));
        sys.lock().desk.put.clear();
    }
    (sys, d)
}

/// The app was asked for nothing and no menu item was pressed.
fn untouched(sys: &FakeSys) {
    let s = sys.lock();
    assert_eq!(s.desk.put, []);
    assert_eq!(s.desk.done, [""; 0]);
    assert!(s.sent.is_empty());
}

fn pressed(sys: &FakeSys) -> Vec<String> {
    let done = sys.lock().desk.done.clone();
    let presses = done.iter().filter_map(|d| d.strip_prefix("press "));
    presses.map(str::to_string).collect()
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
        let sys = placed();
        let d = start(&sys);
        let r = one(&d, step);
        assert_eq!(r.window, Some(1), "{r:?}");
        let nowhere = WindowSel::Title("no window has this title".into());
        assert_eq!(one(&d, focus(nowhere)).window, None);
        assert_eq!(one(&d, Step::Wait { ms: 0 }).window, None);
    }
}

#[test]
fn the_monitors_are_numbered_from_the_main_one() {
    let sys = placed();
    let found: Vec<(u32, i32, f64, bool)> = start(&sys)
        .displays()
        .unwrap()
        .iter()
        .map(|d| (d.number, d.rect.x, d.scale, d.main))
        .collect();
    assert_eq!(
        found,
        [
            (1, 0, 2.0, true),
            (2, -1920, 1.0, false),
            (3, 1440, 1.5, false)
        ]
    );
}

#[test]
fn a_monitor_is_looked_at_by_its_number() {
    let sys = placed();
    let d = start(&sys);
    let left = d.look(&LookTarget::Display(2), 200).unwrap();
    assert_eq!(left.rect, Rect::new(-1920, -100, 1920, 1080));
    let main = d.look(&LookTarget::Display(1), 200).unwrap();
    assert_eq!(main.rect, d.look(&LookTarget::Screen, 200).unwrap().rect);
    let error = d.look(&LookTarget::Display(4), 0).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(
        error.message,
        "there is no monitor 4; the numbers there are: 1, 2, 3"
    );
}

#[test]
fn a_window_step_is_confirmed_by_what_the_app_says_afterwards() {
    let sys = placed();
    let d = start(&sys);
    let cases = [
        (
            Arrange::Move { x: -900, y: 50 },
            "from normal [40,60 400x300] to normal [-900,50 400x300]",
        ),
        (
            Arrange::Resize { w: 640, h: 480 },
            "from normal [-900,50 400x300] to normal [-900,50 640x480]",
        ),
        // The display it is on, without the menu bar. The Dock is elsewhere.
        (
            Arrange::Maximize,
            "from normal [-900,50 640x480] to maximized [-1920,-75 1920x1055]",
        ),
        (
            Arrange::Restore,
            "from maximized [-1920,-75 1920x1055] to normal [-900,50 640x480]",
        ),
    ];
    for (nth, (to, detail)) in cases.into_iter().enumerate() {
        let r = one(&d, arrange(to));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        assert_eq!((r.route.as_str(), r.detail.as_str()), ("window", detail));
        assert_eq!(r.step, to.echo("focused"));
        // Moves that follow each other closely enter the timeline as one, so
        // only the first step is sure to list its own.
        let moved = |c: &Change| matches!(c.kind, ChangeKind::WindowMoved { .. });
        assert!(nth > 0 || r.changes.iter().any(moved), "{r:?}");
    }
    // On the main display the Dock stays free as well.
    one(&d, arrange(Arrange::Move { x: 100, y: 100 }));
    let r = one(&d, arrange(Arrange::Maximize));
    assert!(r.detail.ends_with("to maximized [0,25 1440x805]"), "{r:?}");
    // A window that fills its display can be moved and sized all the same.
    let r = one(&d, arrange(Arrange::Resize { w: 700, h: 500 }));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    // An app that takes the request and does nothing.
    sys.lock().desk.deaf = true;
    let r = one(&d, arrange(Arrange::Move { x: 10, y: 60 }));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(
        r.detail,
        "the system was asked, and nothing had changed after 0.15 s: normal [0,25 700x500]"
    );
}

#[test]
fn an_app_that_did_not_answer_is_not_said_to_have_left_it() {
    let sys = placed();
    sys.lock().desk.late = true;
    let d = start(&sys);
    // Late with its answer, but the window is where it should be.
    let r = one(&d, arrange(Arrange::Move { x: 100, y: 100 }));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    sys.lock().desk.deaf = true;
    for to in [
        Arrange::Move { x: 300, y: 200 },
        Arrange::Resize { w: 640, h: 480 },
        Arrange::Maximize,
        Arrange::Minimize,
    ] {
        let r = one(&d, arrange(to));
        assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
        let says = "; its program does not answer and may still do it";
        assert!(r.detail.contains(says), "{r:?}");
    }
}

#[test]
fn a_window_that_was_moved_since_it_was_listed_is_still_the_one() {
    let mut cfg = config();
    // The list is asked for by the steps alone.
    cfg.window_poll_ms = 60_000;
    for step in every_step() {
        let sys = placed();
        let there = Rect::new(700, 300, 400, 300);
        sys.lock().windows[0].focused = false;
        sys.add_window(window(2, 7, "Notes", there, true), notes_tree());
        let d = MacDesktop::with_sys(cfg.clone(), sys.clone()).unwrap();
        if matches!(&step, Step::Arrange { to, .. } if *to == Arrange::Restore) {
            one(&d, arrange(Arrange::Minimize));
            sys.lock().desk.put.clear();
        }
        // Another window of the app is where it was by the time the step acts.
        let swap: Meanwhile = Box::new(|_, s| {
            let (first, second) = (s.windows[0].rect, s.windows[1].rect);
            (s.windows[0].rect, s.windows[1].rect) = (second, first);
        });
        sys.lock().desk.meanwhile = at(1, When::Listed, swap);
        let by_id = |step: Step| match step {
            Step::Arrange { to, .. } => Step::Arrange {
                window: WindowSel::Id(2),
                to,
            },
            other => other,
        };
        let r = one(&d, by_id(step));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        let put = sys.lock().desk.put.clone();
        assert!(put.iter().all(|(id, _)| *id == 2), "{r:?}: {put:?}");
    }
}

#[test]
fn nothing_is_asked_of_windows_that_cannot_be_told_apart() {
    let alike = |title: &str, minimized: bool| {
        let sys = placed();
        sys.lock().windows[0].minimized = minimized;
        sys.add_window(window(2, 7, title, PLACE, false), notes_tree());
        sys.lock().windows[0].minimized = minimized;
        sys
    };
    // The app can tell of both of them or of one.
    for untold in [None, Some(1), Some(2)] {
        for step in every_step() {
            for minimized in [false, true] {
                let sys = alike("Notes", minimized);
                sys.lock().desk.untold = untold;
                let d = start(&sys);
                let step = match step.clone() {
                    Step::Arrange { to, .. } => Step::Arrange {
                        window: WindowSel::Id(1),
                        to,
                    },
                    _ => menu_of(WindowSel::Id(1), &["File", "New"]),
                };
                let r = one(&d, step);
                refused(&r, ErrorCode::Refused);
                assert!(r.detail.contains("cannot be told"), "{r:?}");
                untouched(&sys);
                assert_eq!(sys.lock().fronted, [0; 0]);
            }
        }
    }
    // The title tells them apart.
    let sys = alike("Second page", false);
    let d = start(&sys);
    let step = Step::Arrange {
        window: WindowSel::Id(1),
        to: Arrange::Minimize,
    };
    assert_eq!(one(&d, step).effect, Effect::Confirmed);
    assert_eq!(sys.lock().desk.put, [(1, Put::Minimized(true))]);
}

#[test]
fn restore_does_not_guess_where_a_window_was() {
    let sys = placed();
    sys.lock().windows[0].rect = Rect::new(0, 25, 1440, 805);
    let d = start(&sys);
    let r = one(&d, arrange(Arrange::Restore));
    refused(&r, ErrorCode::Refused);
    assert!(
        r.detail
            .contains("macOS does not tell where the window was"),
        "{r:?}"
    );
    untouched(&sys);
    // Out of the Dock it comes back by itself.
    one(&d, arrange(Arrange::Minimize));
    let r = one(&d, arrange(Arrange::Restore));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.detail, "from minimized to maximized [0,25 1440x805]");
}

#[test]
fn restore_forgets_a_place_that_no_longer_is_the_windows_own() {
    let sys = placed();
    let d = start(&sys);
    one(&d, arrange(Arrange::Maximize));
    one(&d, arrange(Arrange::Move { x: 300, y: 200 }));
    // The person makes it fill the display by hand.
    sys.lock().windows[0].rect = Rect::new(0, 25, 1440, 805);
    refused(&one(&d, arrange(Arrange::Restore)), ErrorCode::Refused);

    // The same when the person did both, whatever is done with it after that.
    for then in [
        None,
        Some(vec![Arrange::Maximize]),
        Some(vec![Arrange::Minimize, Arrange::Maximize]),
    ] {
        let sys = placed();
        let d = start(&sys);
        one(&d, arrange(Arrange::Maximize));
        past_the_last_move();
        let elsewhere = Rect::new(300, 200, 400, 300);
        sys.lock().windows[0].rect = elsewhere;
        until_seen(&d, 1, elsewhere);
        past_the_last_move();
        sys.lock().windows[0].rect = Rect::new(0, 25, 1440, 805);
        for to in then.into_iter().flatten() {
            one(&d, arrange_of(WindowSel::Id(1), to));
        }
        let r = one(&d, arrange(Arrange::Restore));
        refused(&r, ErrorCode::Refused);
        assert!(r.detail.contains("macOS does not tell where"), "{r:?}");
    }
}

/// The engine keeps the last changes only. Once those since the maximize are
/// gone, it cannot say that the window was nowhere else.
#[test]
fn restore_does_not_rely_on_changes_that_are_no_longer_kept() {
    for (changes, effect) in [(2, Effect::Confirmed), (9, Effect::Refused)] {
        let sys = placed();
        let kept = MacConfig {
            timeline_capacity: 8,
            ..config()
        };
        let d = MacDesktop::with_sys(kept, sys.clone()).unwrap();
        one(&d, arrange(Arrange::Maximize));
        for _ in 0..changes {
            // Of another window.
            d.engine.timeline.push(2, ChangeKind::WindowRestored);
        }
        let r = one(&d, arrange(Arrange::Restore));
        assert_eq!(r.effect, effect, "{r:?}");
    }
}

/// On its way there the window is seen where it does not fill the display
/// yet, and other windows move as well. Neither says that it was elsewhere.
#[test]
fn restore_is_not_misled_by_the_way_there_or_by_other_windows() {
    let sys = placed();
    sys.lock().desk.takes = Duration::from_millis(1000);
    let there = Rect::new(700, 300, 300, 200);
    sys.add_window(window(2, 7, "Second page", there, false), notes_tree());
    let d = start(&sys);
    let by_id = |to: Arrange| arrange_of(WindowSel::Id(1), to);
    let r = one(&d, by_id(Arrange::Maximize));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    until_seen(&d, 1, Rect::new(0, 25, 400, 300));
    let beside = Rect::new(900, 300, 300, 200);
    for w in sys.lock().windows.iter_mut().filter(|w| w.id == 2) {
        w.rect = beside;
    }
    until_seen(&d, 2, beside);
    let r = one(&d, by_id(Arrange::Restore));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
}

/// A window can close, and another one can get its number.
#[test]
fn restore_forgets_the_place_of_a_window_that_closed() {
    let sys = placed();
    let d = start(&sys);
    let closed = ChangeKind::WindowClosed {
        title: "Notes".into(),
        app: "notes".into(),
    };
    let noted = |c: &Change| matches!(c.kind, ChangeKind::WindowClosed { .. });
    // The engine knows that it closed before it has forgotten it.
    for really in [true, false] {
        let r = one(&d, arrange(Arrange::Maximize));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        if really {
            let gone = sys.lock().windows.remove(0);
            until_noted(&d, noted);
            sys.lock().windows.insert(0, gone);
        } else {
            d.engine.timeline.push(1, closed.clone());
        }
        let r = one(&d, arrange_of(WindowSel::Id(1), Arrange::Restore));
        refused(&r, ErrorCode::Refused);
        assert!(r.detail.contains("macOS does not tell where"), "{r:?}");
        // Back to where it was.
        for w in sys.lock().windows.iter_mut().filter(|w| w.id == 1) {
            w.rect = Rect::new(40, 60, 400, 300);
        }
    }
}

/// A window on another Space, and one of a hidden app, is in no list for a
/// while and is still there.
#[test]
fn restore_knows_the_place_of_a_window_that_was_out_of_sight() {
    let full = Rect::new(0, 25, 1440, 805);
    // Where it is by the time it is back, and what `restore` does once it
    // fills the display again.
    for (back_at, effect) in [
        (full, Effect::Confirmed),
        (Rect::new(300, 200, 400, 300), Effect::Refused),
    ] {
        let sys = placed();
        let d = start(&sys);
        one(&d, arrange(Arrange::Maximize));
        sys.lock().desk.out_of_sight = Some(1);
        until_noted(&d, |c| matches!(c.kind, ChangeKind::WindowClosed { .. }));
        {
            let mut s = sys.lock();
            s.windows[0].rect = back_at;
            s.desk.out_of_sight = None;
        }
        until_noted(&d, |c| matches!(c.kind, ChangeKind::WindowOpened { .. }));
        sys.lock().windows[0].rect = full;
        let r = one(&d, arrange_of(WindowSel::Id(1), Arrange::Restore));
        assert_eq!(r.effect, effect, "{r:?}");
        let says = match effect {
            Effect::Confirmed => "from maximized [0,25 1440x805] to normal [40,60 400x300]",
            _ => "macOS does not tell where the window was",
        };
        assert!(r.detail.starts_with(says), "{r:?}");
    }
    // It closes while it is out of sight, and another one gets its number.
    let sys = placed();
    let d = start(&sys);
    one(&d, arrange(Arrange::Maximize));
    sys.lock().desk.out_of_sight = Some(1);
    until_noted(&d, |c| matches!(c.kind, ChangeKind::WindowClosed { .. }));
    let gone = sys.lock().windows.remove(0);
    let began = Instant::now();
    while !lock(&d.engine.scene).before_maximized.is_empty() {
        assert!(began.elapsed() < Duration::from_secs(10), "never forgotten");
        std::thread::sleep(Duration::from_millis(5));
    }
    {
        let mut s = sys.lock();
        s.windows.insert(0, gone);
        s.desk.out_of_sight = None;
    }
    let r = one(&d, arrange_of(WindowSel::Id(1), Arrange::Restore));
    refused(&r, ErrorCode::Refused);
}

/// The person can fill the display with the window in the middle of the
/// step. That is their doing, and not for `restore` to undo.
#[test]
fn restore_does_not_undo_what_the_person_did_during_a_step() {
    let mut cfg = config();
    cfg.guard.pause_ms = 300;
    let sys = placed();
    sys.lock().windows[0].minimized = true;
    let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
    let by_hand: Meanwhile = Box::new(|guard, s| {
        person(guard);
        s.windows[0].rect = Rect::new(0, 25, 1440, 805);
    });
    // The window is out of the Dock by then.
    sys.lock().desk.meanwhile = at(2, When::Putting, by_hand);
    let by_id = |to: Arrange| arrange_of(WindowSel::Id(1), to);
    let r = one(&d, by_id(Arrange::Maximize));
    assert!(r.detail.contains("to maximized [0,25 1440x805]"), "{r:?}");
    assert_eq!(sys.lock().desk.put, [(1, Put::Minimized(false))]);
    let r = one(&d, by_id(Arrange::Restore));
    refused(&r, ErrorCode::Refused);
    assert!(r.detail.contains("macOS does not tell where"), "{r:?}");
}

#[test]
fn restore_knows_the_place_after_a_stay_in_the_dock() {
    let sys = placed();
    let d = start(&sys);
    let by_id = |to: Arrange| arrange_of(WindowSel::Id(1), to);
    // Out of the Dock and maximized in one step, twice.
    for to in [
        Arrange::Minimize,
        Arrange::Maximize,
        Arrange::Minimize,
        Arrange::Maximize,
    ] {
        let r = one(&d, by_id(to));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    }
    let r = one(&d, by_id(Arrange::Restore));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(
        r.detail,
        "from maximized [0,25 1440x805] to normal [40,60 400x300]"
    );
}

#[test]
fn maximize_fills_what_a_window_left_free_and_asks_nothing_when_that_is_not_known() {
    let sys = placed();
    // It is as good as maximized, and yet there is room.
    sys.lock().windows[0].rect = Rect::new(0, 25, 1410, 775);
    let d = start(&sys);
    let r = one(&d, arrange(Arrange::Maximize));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(
        r.detail,
        "from maximized [0,25 1410x775] to maximized [0,25 1440x805]"
    );
    sys.lock().desk.put.clear();
    // Now it fills it, and in full screen it fills more than that.
    for full in [Rect::new(0, 25, 1440, 805), Rect::new(0, 0, 1440, 900)] {
        sys.lock().windows[0].rect = full;
        let r = one(&d, arrange(Arrange::Maximize));
        assert_eq!(r.effect, Effect::NoChange, "{r:?}");
        assert!(r.detail.starts_with("it is so already"), "{r:?}");
    }
    {
        let mut s = sys.lock();
        s.windows[0].rect = PLACE;
        s.desk.kept.menu_bar = None;
    }
    for minimized in [false, true] {
        sys.lock().windows[0].minimized = minimized;
        let r = one(&d, arrange_of(WindowSel::Id(1), Arrange::Maximize));
        refused(&r, ErrorCode::Refused);
        assert!(r.detail.contains("how high the menu bar is"), "{r:?}");
    }
    untouched(&sys);
}

#[test]
fn restore_does_not_put_a_window_on_a_monitor_that_is_gone() {
    let sys = placed();
    let d = start(&sys);
    one(&d, arrange(Arrange::Move { x: -900, y: 50 }));
    one(&d, arrange(Arrange::Maximize));
    {
        // The left display is unplugged. The system moves the window.
        let mut s = sys.lock();
        s.desk.monitors.remove(1);
        s.windows[0].rect = Rect::new(0, 25, 1440, 805);
    }
    let r = one(&d, arrange(Arrange::Restore));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(
        r.detail,
        "from maximized [0,25 1440x805] to normal [0,50 400x300]; \
         the monitor it was maximized from is gone, so this is not its old place"
    );
    // One that reaches over the edge of its monitor gets that place back.
    let sys = placed();
    let d = start(&sys);
    one(&d, arrange(Arrange::Move { x: 1200, y: 50 }));
    one(&d, arrange(Arrange::Maximize));
    let r = one(&d, arrange(Arrange::Restore));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert!(r.detail.ends_with("normal [1200,50 400x300]"), "{r:?}");
}

#[test]
fn a_window_that_does_not_get_all_of_its_old_place_back_is_not_restored() {
    let whole = "asked for [40,60 400x300]; from maximized [0,25 1440x805] to normal";
    for (happens, _) in ENDINGS {
        let sys = placed();
        let d = start(&sys);
        one(&d, arrange(Arrange::Maximize));
        // The place is asked for before the size.
        let then: Meanwhile = Box::new(happens);
        sys.lock().desk.meanwhile = at(2, When::Putting, then);
        let r = one(&d, arrange(Arrange::Restore));
        assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
        let says = format!("{whole} [40,60 1440x805]; no more was asked of it: ");
        assert!(r.detail.starts_with(&says), "{r:?}");
    }
    // An app that keeps the size, and one that has not done it yet.
    let sys = placed();
    let d = start(&sys);
    one(&d, arrange(Arrange::Maximize));
    sys.lock().desk.smallest = (1440, 805);
    let r = one(&d, arrange(Arrange::Restore));
    assert_eq!(r.effect, Effect::Unverified, "{r:?}");
    assert_eq!(r.detail, format!("{whole} [40,60 1440x805]"));
    let sys = placed();
    let d = start(&sys);
    one(&d, arrange(Arrange::Maximize));
    {
        let mut s = sys.lock();
        (s.desk.deaf, s.desk.late) = (true, true);
    }
    let r = one(&d, arrange(Arrange::Restore));
    assert_eq!(r.effect, Effect::Unverified, "{r:?}");
    assert!(r.detail.ends_with("and may still do it"), "{r:?}");
}

/// One on another desktop is listed as minimized when it has the place of
/// one in the Dock, and the app may not tell of it.
#[test]
fn a_step_is_not_asked_of_the_window_in_the_dock_in_place_of_another() {
    let sys = placed();
    sys.add_window(window(2, 7, "Invoice", PLACE, false), notes_tree());
    {
        let mut s = sys.lock();
        s.windows.iter_mut().for_each(|w| w.minimized = true);
        s.desk.untold = Some(2);
    }
    let d = start(&sys);
    for to in [Arrange::Restore, Arrange::Maximize] {
        let r = one(&d, arrange_of(WindowSel::Id(2), to));
        refused(&r, ErrorCode::Refused);
        untouched(&sys);
    }
    refused(
        &one(&d, menu_of(WindowSel::Id(2), &["File", "New"])),
        ErrorCode::Refused,
    );
    assert_eq!(sys.lock().fronted, [0; 0]);
    let r = one(&d, arrange_of(WindowSel::Id(1), Arrange::Restore));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(sys.lock().desk.put, [(1, Put::Minimized(false))]);
}

/// Window 2 is on another desktop and window 1 in the Dock, but the list was
/// made without the app's word: it has 2 as minimized and not 1. Asked by a
/// step, the app tells of 1 alone.
#[test]
fn a_step_asks_nothing_of_a_window_in_the_dock_that_is_not_listed() {
    let steps = [
        arrange_of(WindowSel::Id(2), Arrange::Restore),
        arrange_of(WindowSel::Id(2), Arrange::Maximize),
        menu_of(WindowSel::Id(2), &["File", "New"]),
    ];
    for (step, answers) in steps.iter().flat_map(|s| [(s, false), (s, true)]) {
        let sys = placed();
        let there = Rect::new(700, 300, 400, 300);
        sys.add_window(window(2, 7, "Invoice", there, false), notes_tree());
        {
            let mut s = sys.lock();
            s.windows.iter_mut().for_each(|w| w.minimized = true);
            s.desk.untold = Some(2);
            s.desk.unlisted = Some((1, answers));
        }
        let r = one(&start(&sys), step.clone());
        let why = if answers {
            ErrorCode::NotFound
        } else {
            ErrorCode::Timeout
        };
        assert_eq!((r.effect, r.error), (Effect::Failed, Some(why)), "{step:?}");
        // The app is not asked again before that.
        let when = "try again in 10 seconds";
        assert_eq!(r.detail.ends_with(when), !answers, "{r:?}");
        let s = sys.lock();
        assert_eq!(s.desk.put, [], "{step:?}");
        assert_eq!(s.fronted, [], "{step:?}");
    }
}

#[test]
fn a_dock_that_slides_away_during_the_step_does_not_change_its_answer() {
    let sys = placed();
    let d = start(&sys);
    let slide: Meanwhile = Box::new(|_, s| s.desk.kept.dock = Rect::new(200, 900, 1040, 70));
    sys.lock().desk.meanwhile = at(1, When::Asking, slide);
    let r = one(&d, arrange(Arrange::Maximize));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert!(r.detail.ends_with("to maximized [0,25 1440x805]"), "{r:?}");
}

#[test]
fn a_window_that_cannot_be_resized_is_not_moved_to_the_corner_either() {
    let sys = placed();
    sys.lock().desk.sizable = false;
    let d = start(&sys);
    for to in [Arrange::Maximize, Arrange::Resize { w: 640, h: 480 }] {
        let r = one(&d, arrange(to));
        refused(&r, ErrorCode::Refused);
        assert!(r.detail.contains("does not let this window be resized"));
    }
    untouched(&sys);
    // One in the Dock is out of it by then, and that is told.
    sys.lock().windows[0].minimized = true;
    let r = one(&d, arrange_of(WindowSel::Id(1), Arrange::Maximize));
    assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
    assert_eq!(
        r.detail,
        "asked for maximized; from minimized to normal [40,60 400x300]; \
         no more was asked of it: the app does not let this window be resized"
    );
    assert_eq!(sys.lock().desk.put, [(1, Put::Minimized(false))]);
}

#[test]
fn a_size_below_the_windows_smallest_is_unverified_with_the_one_it_got() {
    let sys = placed();
    let d = start(&sys);
    let r = one(&d, arrange(Arrange::Resize { w: 150, h: 60 }));
    assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
    assert!(
        r.detail.starts_with("asked for 150x60, it is 200x100;"),
        "{r:?}"
    );
}

#[test]
fn a_step_that_would_hide_the_title_bar_names_the_nearest_place() {
    let sys = placed();
    let d = start(&sys);
    // The title bar of a Mac window is inside its rectangle.
    let r = one(&d, arrange(Arrange::Move { x: 100, y: 890 }));
    refused(&r, ErrorCode::Refused);
    assert!(
        r.detail
            .ends_with("the nearest allowed position is 100,876"),
        "{r:?}"
    );
    // 120 points are 120 on every display, whatever its scale is.
    for (x, nearest) in [(3000, 2600), (-2400, -2200)] {
        let r = one(&d, arrange(Arrange::Move { x, y: 300 }));
        refused(&r, ErrorCode::Refused);
        let says = format!("the nearest allowed position is {nearest},300");
        assert!(r.detail.ends_with(&says), "{r:?}");
    }
    untouched(&sys);
    let r = one(&d, arrange(Arrange::Move { x: -2200, y: 300 }));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
}

#[test]
fn a_monitor_unplugged_after_displays_no_longer_counts() {
    let sys = placed();
    let d = start(&sys);
    let left = d.displays().unwrap()[1].rect;
    let there = Arrange::Move {
        x: left.x + 100,
        y: left.y + 100,
    };
    sys.lock().desk.monitors.remove(1);
    let r = one(&d, arrange(there));
    refused(&r, ErrorCode::Refused);
    assert!(r.detail.contains("the nearest allowed position is"));
    untouched(&sys);
    // Unplugged in the last moment, after the step was let through.
    let unplug = || -> Meanwhile {
        Box::new(|_, s| {
            s.desk.monitors.pop();
        })
    };
    sys.lock().desk.meanwhile = at(1, When::Asking, unplug());
    let r = one(&d, arrange(Arrange::Move { x: 1600, y: 100 }));
    refused(&r, ErrorCode::Refused);
    untouched(&sys);
    // Unplugged while the window is on its way there: it is brought back.
    let sys = placed();
    let d = start(&sys);
    sys.lock().desk.meanwhile = at(1, When::Putting, unplug());
    let r = one(&d, arrange(Arrange::Move { x: 1600, y: 100 }));
    assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
    let now = sys.lock().windows[0].rect;
    let shows = 1440 - now.x;
    assert!(shows >= 120, "{r:?}");
}

#[test]
fn minimizing_the_last_window_of_a_program_is_said() {
    let sys = placed();
    let second = window(2, 7, "Second page", Rect::new(50, 50, 300, 200), false);
    sys.add_window(second, notes_tree());
    let d = start(&sys);
    let minimize = |id: u64| Step::Arrange {
        window: WindowSel::Id(id),
        to: Arrange::Minimize,
    };
    let r = one(&d, minimize(2));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.detail, "from normal [50,50 300x200] to minimized");
    let r = one(&d, minimize(1));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert!(
        r.detail.contains(
            "this was the last window of notes (process 7) on screen; if this command was started from it, its output is hidden too"
        ),
        "{r:?}"
    );
}

#[test]
fn no_window_or_menu_step_runs_while_the_person_uses_the_pc() {
    // Each step waits for the person, so they run side by side.
    std::thread::scope(|scope| {
        for step in every_step() {
            scope.spawn(move || {
                let sys = placed();
                // The window is behind another one, and stays there.
                sys.lock().overtake();
                let mut cfg = config();
                cfg.guard.pause_ms = 60_000;
                let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
                person(&sys.lock().guard.clone().unwrap());
                refused(&one(&d, for_window_1(step)), ErrorCode::Paused);
                untouched(&sys);
                assert_eq!(sys.lock().fronted, [0; 0]);
            });
        }
    });
}

/// By then nobody waits for the change any more.
#[test]
fn a_window_step_that_has_run_for_10_seconds_asks_for_nothing() {
    let sys = placed();
    let d = start(&sys);
    let blank = one(&d, Step::Wait { ms: 0 });
    let after = |seconds: u64| {
        let began = Instant::now().checked_sub(Duration::from_secs(seconds));
        let (engine, to) = (&d.engine, Arrange::Maximize);
        let blank = blank.clone();
        engine.arrange_step(began.unwrap(), &WindowSel::Id(1), &to, &Anywhere, blank)
    };
    let r = after(10);
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::Timeout)),
        "{r:?}"
    );
    untouched(&sys);
    assert_eq!(after(8).effect, Effect::Confirmed);
}

#[test]
fn a_window_or_menu_step_waits_until_the_person_is_done() {
    std::thread::scope(|scope| {
        for step in every_step() {
            scope.spawn(move || {
                let mut cfg = config();
                cfg.guard.pause_ms = 500;
                let (_, d) = placed_with(&step, cfg);
                let began = Instant::now();
                person(&d.engine.guard);
                let r = one(&d, step);
                assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
                assert!(began.elapsed() >= Duration::from_millis(400), "{r:?}");
            });
        }
    });
}

/// It counts as use of the mouse, and the guard sees no event of it.
#[test]
fn no_window_or_menu_step_runs_while_the_person_holds_a_mouse_button() {
    let in_front = every_step().into_iter().map(|step| (step, true));
    let behind = every_step().into_iter().map(|step| (step, false));
    for (step, in_front) in in_front.chain(behind) {
        let (sys, d) = placed_for(&step);
        {
            let mut s = sys.lock();
            if !in_front {
                s.overtake();
            }
            s.button_before = true;
        }
        let r = one(&d, for_window_1(step));
        refused(&r, ErrorCode::Paused);
        assert_eq!(r.detail, "a mouse button is held down");
        untouched(&sys);
        assert_eq!(sys.lock().fronted, [0; 0]);
    }
}

/// An app limit that holds window 1 for as long as this says so.
struct Holds(Arc<AtomicBool>);

impl Holds {
    fn new() -> Holds {
        Holds(Arc::new(AtomicBool::new(true)))
    }

    /// From the `n`th such moment on it does not.
    fn lets_go(&self, n: usize, when: When) -> Option<(When, Meanwhile)> {
        let holds = Arc::clone(&self.0);
        let then = move |_: &Guard, _: &mut FakeState| holds.store(false, Ordering::SeqCst);
        at(n, when, Box::new(then))
    }
}

impl Bounds for Holds {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        panic!("no step of these is for a point")
    }

    fn keyboard(&self) -> Result<()> {
        panic!("the key goes to the menu of the window that was asked about")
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
        assert_eq!(app, "notes");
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
        panic!("the key goes to the menu of the window that was asked about")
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

#[test]
fn a_window_or_menu_step_that_waited_for_its_turn_asks_everything_again() {
    type Happens = fn(&Guard, &Holds);
    let ends: [(Happens, ErrorCode); 3] = [
        (
            |_, limit| limit.0.store(false, Ordering::SeqCst),
            ErrorCode::OutOfScope,
        ),
        (|guard, _| person(guard), ErrorCode::Paused),
        (|guard, _| guard.stop("stop key"), ErrorCode::Stopped),
    ];
    for (happens, code) in ends {
        let sys = placed();
        sys.lock().overtake();
        let mut cfg = config();
        cfg.guard.pause_ms = 60_000;
        let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
        let limit = Holds::new();
        let mut steps: Vec<Step> = every_step().into_iter().map(for_window_1).collect();
        // There is nothing to restore, so nothing would be asked for.
        steps.retain(|step| !matches!(step, Step::Arrange { to, .. } if *to == Arrange::Restore));
        let run = |step: Step| d.act_within(&step, &limit).unwrap();
        for r in in_line(&d, steps, run, || happens(&d.engine.guard, &limit)) {
            refused(&r, code);
        }
        untouched(&sys);
        assert_eq!(sys.lock().fronted, [0; 0]);
    }
}

/// A key that another call sends meanwhile would go to the window that comes
/// to the front, or into the menu that is open.
#[test]
fn a_window_or_menu_step_keeps_its_turn_until_it_has_acted() {
    let moved = arrange(Arrange::Move { x: 300, y: 200 });
    for (step, when) in [
        (moved, When::Putting),
        (menu(&["File", "New"]), When::Item(MenuOp::Press)),
    ] {
        let sys = placed();
        let d = start(&sys);
        let is_free = |d: &MacDesktop| d.engine.turn.take(Duration::ZERO, &|| Ok(())).is_ok();
        let (other, free) = (Arc::clone(&d), Arc::new(Mutex::new(None)));
        let told = Arc::clone(&free);
        let look: Meanwhile = Box::new(move |_, _| *told.lock().unwrap() = Some(is_free(&other)));
        sys.lock().desk.meanwhile = at(1, when, look);
        let r = one(&d, step);
        assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
        assert_eq!(*free.lock().unwrap(), Some(false), "{when:?}");
        assert!(is_free(&d), "and no longer than that");
    }
}

#[test]
fn a_window_step_asks_the_limit_right_before_each_request() {
    let run = |n: usize, when: When| {
        let sys = placed();
        let d = start(&sys);
        let limit = Holds::new();
        sys.lock().desk.meanwhile = limit.lets_go(n, when);
        let r = d.act_within(&arrange(Arrange::Maximize), &limit).unwrap();
        (sys, r)
    };
    for when in [When::Asking, When::Putting] {
        let (sys, r) = run(1, when);
        refused(&r, ErrorCode::OutOfScope);
        untouched(&sys);
    }
    // The place is asked for before the size.
    let (sys, r) = run(2, When::Putting);
    assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
    let says = "; no more was asked of it: that is outside";
    assert!(r.detail.ends_with(says), "{r:?}");
    assert_eq!(sys.lock().desk.put, [(1, Put::At(0, 25))]);
}

#[test]
fn a_menu_step_asks_the_limit_right_before_it_acts() {
    let run = |when: When, path: &[&str]| {
        let sys = placed();
        {
            let mut s = sys.lock();
            s.overtake();
            s.desk.cancels = false;
        }
        let d = start(&sys);
        let limit = Holds::new();
        sys.lock().desk.meanwhile = limit.lets_go(1, when);
        let r = d.act_within(&menu_of(WindowSel::Id(1), path), &limit);
        (sys, r.unwrap())
    };
    for (when, brought, opened) in [
        (When::Raising, false, false),
        (When::Item(MenuOp::Open), true, false),
        (When::Item(MenuOp::Press), true, true),
    ] {
        let (sys, r) = run(when, &["File", "New"]);
        refused(&r, ErrorCode::OutOfScope);
        let done: &[&str] = if opened { &["press File"] } else { &[] };
        let s = sys.lock();
        assert_eq!(s.desk.done, done, "{when:?}");
        assert_eq!(!s.fronted.is_empty(), brought, "{when:?}");
        assert_eq!(s.sends, 0, "no key: {when:?}");
    }
    // The menu has no action that closes it, so Escape would do it.
    let (sys, r) = run(When::NoClose, &["File", "Export"]);
    assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
    let says = "; what was opened is left as it is";
    assert!(r.detail.ends_with(says), "{r:?}");
    assert_eq!(sys.lock().sends, 0, "no key");
}

type Ending = (fn(&Guard, &mut FakeState), ErrorCode);

/// What ends a step, whenever it comes. The last is a mouse button that went
/// down and is held still: by the time the step looks, the guard forgot it.
const ENDINGS: [Ending; 3] = [
    (|guard, _| person(guard), ErrorCode::Paused),
    (|guard, _| guard.stop("stop key"), ErrorCode::Stopped),
    (|_, s| s.button_before = true, ErrorCode::Paused),
];

#[test]
fn a_window_step_ends_when_the_person_starts_or_a_stop_comes_right_before_it() {
    for (happens, code) in ENDINGS {
        for step in every_step() {
            if matches!(step, Step::Menu { .. }) {
                continue;
            }
            for when in [When::Asking, When::Putting] {
                let (sys, d) = placed_for(&step);
                let then: Meanwhile = Box::new(happens);
                sys.lock().desk.meanwhile = at(1, when, then);
                refused(&one(&d, step.clone()), code);
                untouched(&sys);
            }
        }
    }
}

#[test]
fn a_window_step_goes_no_further_once_the_person_starts_or_a_stop_comes() {
    for (happens, _) in ENDINGS {
        let sys = placed();
        let d = start(&sys);
        let then: Meanwhile = Box::new(happens);
        // The place is asked for before the size.
        sys.lock().desk.meanwhile = at(2, When::Putting, then);
        let r = one(&d, arrange(Arrange::Maximize));
        assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
        let says = "to normal [0,25 400x300]; no more was asked of it: ";
        assert!(r.detail.contains(says), "{r:?}");
        assert_eq!(sys.lock().desk.put, [(1, Put::At(0, 25))]);
    }
}

#[test]
fn a_menu_step_ends_when_the_person_starts_or_a_stop_comes_right_before_it_acts() {
    let moments = [
        When::Asking,
        When::Item(MenuOp::Open),
        When::Item(MenuOp::Press),
    ];
    for (happens, code) in ENDINGS {
        for when in moments {
            let sys = placed();
            let d = start(&sys);
            let then: Meanwhile = Box::new(happens);
            sys.lock().desk.meanwhile = at(1, when, then);
            let r = one(&d, menu(&["File", "New"]));
            refused(&r, code);
            if when == When::Item(MenuOp::Open) {
                untouched(&sys);
                continue;
            }
            // The menu was open by then. It is the person's turn now, so it
            // is not closed under their hands.
            assert_eq!(sys.lock().desk.done, ["press File"], "{when:?}");
            assert!(r.detail.ends_with("; what was opened is left as it is"));
        }
    }
}

#[test]
fn a_window_is_not_brought_to_the_front_once_the_person_starts_or_a_stop_comes() {
    let mut cfg = config();
    cfg.window_poll_ms = 60_000;
    let check = |(happens, code): Ending, step: Step, nth, when| {
        let sys = placed();
        sys.lock().overtake();
        let d = MacDesktop::with_sys(cfg.clone(), sys.clone()).unwrap();
        let then: Meanwhile = Box::new(happens);
        sys.lock().desk.meanwhile = at(nth, when, then);
        let r = one(&d, step);
        refused(&r, code);
        assert_eq!(sys.lock().fronted, [0; 0], "{when:?} {nth}");
        untouched(&sys);
    };
    for ending in ENDINGS {
        // The list is asked for to find the window, to find it once more
        // after the wait for the person, and to see whether it is in front.
        // Then the app is asked for the window.
        for (nth, when) in [(2, When::Listed), (3, When::Listed), (1, When::Raising)] {
            let new_file = menu_of(WindowSel::Id(1), &["File", "New"]);
            check(ending, new_file, nth, when);
        }
    }
    // `focus` does not ask for a button that is held still.
    for ending in &ENDINGS[..2] {
        let window = WindowSel::Id(1);
        check(*ending, Step::Focus { window }, 1, When::Raising);
    }
}

/// Out of the Dock and to the front are two requests. A step that ends
/// between them has changed the window, so it is not said that it did not run.
#[test]
fn a_step_that_ends_once_its_window_left_the_dock_has_failed() {
    let window = || WindowSel::Id(1);
    let new_file = || menu_of(window(), &["File", "New"]);
    let focus = || Step::Focus { window: window() };
    let menus = ENDINGS.into_iter().map(|e| (e, new_file()));
    // `focus` does not ask for a button that is held still.
    let focuses = ENDINGS.into_iter().take(2).map(|e| (e, focus()));
    for ((happens, code), step) in menus.chain(focuses) {
        let sys = placed();
        {
            let mut s = sys.lock();
            s.windows[0].minimized = true;
            s.overtake();
        }
        let d = start(&sys);
        let then: Meanwhile = Box::new(happens);
        sys.lock().desk.meanwhile = at(1, When::Undocked, then);
        let r = one(&d, step);
        assert_eq!((r.effect, r.error), (Effect::Failed, Some(code)), "{r:?}");
        let says = "; by then the window had been asked to come to the front";
        assert!(r.detail.ends_with(says), "{r:?}");
        untouched(&sys);
        let s = sys.lock();
        assert_eq!(s.fronted, [0; 0]);
        assert!(!s.windows.iter().any(|w| w.minimized), "it is out of it");
    }
}

/// The same when every request went out and the window still is not in front.
#[test]
fn a_step_whose_window_left_the_dock_and_stays_behind_has_failed() {
    let declines: fn(&mut FakeState) = |s| s.refuse_front = true;
    let a_panel: fn(&mut FakeState) = |s| s.keys_to = Some(PANEL);
    let new_file = || menu_of(WindowSel::Id(1), &["File", "New"]);
    let window = WindowSel::Id(1);
    let not_let = "the system did not let the window come to the front";
    for (keeps, step, says) in [
        (declines, new_file(), not_let),
        (declines, Step::Focus { window }, not_let),
        (declines, type_into_name(), not_let),
        (a_panel, new_file(), KEYLESS),
        (a_panel, type_into_name(), KEYLESS),
    ] {
        let (sys, d, _) = typing();
        {
            let mut s = sys.lock();
            s.windows[0].minimized = true;
            s.overtake();
            keeps(&mut s);
        }
        let r = one(&d, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Failed, Some(ErrorCode::Refused)),
            "{r:?}"
        );
        let asked = "; by then the window had been asked to come to the front";
        assert_eq!(r.detail, format!("{says}{asked}"));
        untouched(&sys);
        let s = sys.lock();
        assert!(!s.windows.iter().any(|w| w.minimized), "it is out of it");
    }
}

/// The last request went out, and the window is on its way or stays behind.
/// Nothing more happens in the app then, and the step says what ended it.
#[test]
fn a_step_that_ends_while_its_window_comes_to_the_front_has_failed() {
    let new_file = || menu_of(WindowSel::Id(1), &["File", "New"]);
    let window = || WindowSel::Id(1);
    let check = |(happens, code): Ending, step: Step, comes: bool| {
        let (sys, d, _) = typing();
        {
            let mut s = sys.lock();
            s.overtake();
            s.refuse_front = !comes;
            // The first look for the window after the requests.
            let then: Meanwhile = Box::new(move |_, s| {
                s.desk.meanwhile = at(1, When::Listed, Box::new(happens));
            });
            s.desk.meanwhile = at(1, When::Raising, then);
        }
        let r = one(&d, step);
        assert_eq!((r.effect, r.error), (Effect::Failed, Some(code)), "{r:?}");
        let says = "; by then the window had been asked to come to the front";
        assert!(r.detail.ends_with(says), "{r:?}");
        untouched(&sys);
        let s = sys.lock();
        assert!(s.focus_set.is_empty(), "{r:?}");
        assert_eq!(s.fronted, [1]);
    };
    for comes in [true, false] {
        for ending in ENDINGS {
            check(ending, new_file(), comes);
        }
        // These do not ask here for a button that is held still.
        for ending in &ENDINGS[..2] {
            check(*ending, type_into_name(), comes);
            check(*ending, Step::Focus { window: window() }, comes);
        }
    }
}

/// The app came to the front, but a panel of it keeps the keys. So the step
/// changed what is on screen, and it is not said that it did not run.
#[test]
fn a_step_that_brought_only_the_app_to_the_front_has_failed() {
    for step in [
        menu_of(WindowSel::Id(1), &["File", "New"]),
        type_into_name(),
    ] {
        let (sys, d, _) = typing();
        {
            let mut s = sys.lock();
            s.overtake();
            s.keys_to = Some(PANEL);
        }
        let r = one(&d, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Failed, Some(ErrorCode::Refused)),
            "{r:?}"
        );
        let asked = "; by then the window had been asked to come to the front";
        assert_eq!(r.detail, format!("{KEYLESS}{asked}"));
        untouched(&sys);
    }
}

#[test]
fn no_escape_is_sent_once_the_person_starts_or_a_stop_comes() {
    for (happens, _) in ENDINGS {
        let sys = placed();
        sys.lock().desk.cancels = false;
        let then: Meanwhile = Box::new(happens);
        sys.lock().desk.meanwhile = at(1, When::NoClose, then);
        let d = start(&sys);
        // The menu has no action that closes it, so Escape would do it.
        let r = one(&d, menu(&["File", "Export"]));
        assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
        assert!(
            r.detail.ends_with("; what was opened is left as it is"),
            "{r:?}"
        );
        let s = sys.lock();
        assert_eq!(s.desk.open, ["File"]);
        assert_eq!(s.sends, 0, "no key");
    }
}

#[test]
fn no_escape_is_sent_once_the_menu_is_closed() {
    let sys = placed();
    sys.lock().desk.cancels = false;
    let closes: Meanwhile = Box::new(|_, s| s.desk.open.clear());
    sys.lock().desk.meanwhile = at(1, When::NoClose, closes);
    let d = start(&sys);
    let r = one(&d, menu(&["File", "Export"]));
    assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
    assert!(
        r.detail.ends_with("; what was opened is closed again"),
        "{r:?}"
    );
    assert_eq!(sys.lock().sends, 0, "no key");
}

/// Let this happen at the `n`th moment of its kind in a menu step that ends
/// with Escape, and tell whether it came to that. Without a kind it happens
/// while the app limit lists the windows. With no menu open the key goes to
/// the window itself, and else to whatever is in front.
fn no_escape_goes_astray(n: usize, when: Option<When>, happens: fn(&mut FakeState)) -> bool {
    let sys = placed();
    sys.lock().desk.cancels = false;
    // Nobody but the step looks at the windows.
    let cfg = MacConfig {
        window_poll_ms: 60_000,
        ..config()
    };
    let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
    if let Some(when) = when {
        sys.lock().desk.meanwhile = at(n, when, Box::new(move |_, s| happens(s)));
    }
    let asked = AtomicUsize::new(0);
    let limit = Lists(|| {
        if asked.fetch_add(1, Ordering::SeqCst) + 1 == n && when.is_none() {
            happens(&mut sys.lock());
        }
    });
    let r = d.act_within(&menu(&["File", "Print"]), &limit).unwrap();
    let s = sys.lock();
    assert_eq!(s.desk.astray, 0, "{when:?} number {n}: {r:?}");
    match when {
        Some(_) => s.desk.meanwhile.is_none(),
        None => asked.load(Ordering::SeqCst) >= n,
    }
}

/// The app, the system and the limit take their time to answer, and the menu
/// can close or another window come to the front meanwhile.
#[test]
fn escape_goes_to_an_open_menu_and_nowhere_else() {
    let closes: fn(&mut FakeState) = |s| s.desk.open.clear();
    let overtakes: fn(&mut FakeState) = |s| s.overtake();
    // An app that is asked for its windows for the list takes its time.
    let closes_slowly: fn(&mut FakeState) = |s| {
        std::thread::sleep(Duration::from_millis(150));
        s.desk.open.clear();
    };
    for (when, happens) in [
        (Some(When::Listing), closes_slowly),
        (Some(When::Keys), closes),
        (Some(When::Keys), overtakes),
        (Some(When::Shown), overtakes),
        (Some(When::Listing), overtakes),
        (None, closes),
        (None, overtakes),
    ] {
        const MOST: usize = 24;
        let came = std::thread::scope(|scope| {
            let run = move |n| scope.spawn(move || no_escape_goes_astray(n, when, happens));
            let runs: Vec<_> = (1..=MOST).map(run).collect();
            let came = runs.into_iter().map(|run| run.join().unwrap());
            came.filter(|came| *came).count()
        });
        assert!((2..MOST).contains(&came), "{when:?}: {came}");
    }
}

/// One slow list of the windows is no reason to leave the menu open. When
/// every list is slow no key goes out, as the look at the menu is old by then.
/// Each try to close the menu asks once where the keys go, so with one slow
/// list there is no more than the one try.
#[test]
fn escape_goes_out_after_a_list_that_was_made_at_once() {
    const SLOW: Duration = Duration::from_millis(150);
    let step = |sys: &Arc<FakeSys>, limit: &dyn Bounds| {
        sys.lock().desk.cancels = false;
        // Nobody but the step looks at the windows.
        let cfg = MacConfig {
            window_poll_ms: 60_000,
            ..config()
        };
        let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
        d.act_within(&menu(&["File", "Print"]), limit).unwrap()
    };
    let once = |n: usize| {
        let sys = placed();
        let sleeps: Meanwhile = Box::new(|_, _| std::thread::sleep(SLOW));
        sys.lock().desk.meanwhile = at(n, When::Listing, sleeps);
        let r = step(&sys, &Anywhere);
        let s = sys.lock();
        assert_eq!((s.sends, s.desk.open.len()), (1, 0), "list {n}: {r:?}");
        (s.desk.keys_asked, s.desk.meanwhile.is_none())
    };
    const MOST: usize = 32;
    let (tries, came) = once(MOST);
    assert!(tries > 0 && !came, "every list has its turn below");
    std::thread::scope(|scope| {
        for n in 1..MOST {
            scope.spawn(move || assert_eq!(once(n).0, tries, "list {n}"));
        }
    });

    let sys = placed();
    let limit = Lists(|| {
        let mut s = sys.lock();
        if !s.desk.open.is_empty() {
            s.desk.lists_take = SLOW;
        }
    });
    let r = step(&sys, &limit);
    let s = sys.lock();
    assert_eq!((s.sends, s.desk.open.len()), (0, 1), "{r:?}");
    assert!(
        r.detail
            .ends_with("; what was opened could not be closed again"),
        "{r:?}"
    );
}

#[test]
fn a_menu_step_brings_its_window_to_the_front() {
    let sys = placed();
    sys.lock().overtake();
    let d = start(&sys);
    let r = one(&d, menu_of(WindowSel::Id(1), &["File", "New"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(sys.lock().fronted, [1]);
}

/// The text that "New" changes, in the window it is used in.
fn hello(sys: &FakeSys, window: u64) -> String {
    let s = sys.lock();
    let hello = s.trees[&window].iter().find(|n| n.runtime_id == [5]);
    hello.unwrap().name.clone()
}

#[test]
fn a_menu_step_is_for_the_window_named_although_one_in_the_dock_is_like_it() {
    for backwards in [false, true] {
        for (named, other) in [(1, 2), (2, 1)] {
            let sys = placed();
            sys.add_window(window(2, 7, "Notes", PLACE, false), notes_tree());
            {
                let mut s = sys.lock();
                s.windows[0].minimized = true;
                s.desk.backwards = backwards;
                s.overtake();
            }
            let d = start(&sys);
            let r = one(&d, menu_of(WindowSel::Id(named), &["File", "New"]));
            assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
            assert_eq!(r.detail, "the window has changed");
            assert_eq!(sys.lock().fronted, [named]);
            assert_eq!(hello(&sys, named), "Hello*");
            assert_eq!(hello(&sys, other), "Hello");
            // One of them was in the Dock, and is there still if it was not
            // the one named.
            let s = sys.lock();
            let docked = s.windows.iter().find(|w| w.id == 2).unwrap().minimized;
            assert_eq!(docked, named == 1);
            assert!(s.desk.held.is_empty());
        }
    }
}

/// A step gives up its turn once the item is pressed, and looks what came of
/// it. Another one can use the menus of the same window then, and what it
/// holds on to is not let go when the first one ends.
#[test]
fn a_menu_step_is_not_disturbed_by_the_end_of_the_one_before_it() {
    let sys = placed();
    let cfg = MacConfig {
        settle_quiet_ms: 300,
        settle_deadline_ms: 2000,
        ..config()
    };
    let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
    let (over, first_is_over) = std::sync::mpsc::channel();
    let first = {
        let d = Arc::clone(&d);
        std::thread::spawn(move || {
            let r = one(&d, menu(&["File", "Save"]));
            over.send(()).unwrap();
            r
        })
    };
    let began = Instant::now();
    while !pressed(&sys).contains(&"Save".to_string()) {
        assert!(began.elapsed() < Duration::from_secs(10), "never pressed");
        std::thread::sleep(Duration::from_millis(1));
    }
    // The first one ends right before the second reads its menu once more, to
    // see that the item is still the same.
    let (told, held) = std::sync::mpsc::channel();
    let looks = Arc::clone(&sys);
    let ends: Meanwhile = Box::new(move |_, s| {
        s.desk.waits = Some(Box::new(move || {
            first_is_over.recv_timeout(Duration::from_secs(10)).unwrap();
            told.send(looks.lock().desk.held.get(1).is_some()).unwrap();
        }));
    });
    sys.lock().desk.meanwhile = at(2, When::Asking, ends);
    let r = one(&d, menu(&["View", "Ruler"]));
    assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
    assert_eq!(held.try_recv(), Ok(true), "the window is still held");
    assert_eq!(first.join().unwrap().error, None);
    assert!(sys.lock().desk.held.is_empty());
}

/// A command goes to the window with the keys, and a dialog of the app is
/// not the window it lies over.
#[test]
fn a_menu_is_not_used_while_a_dialog_of_the_app_lies_over_its_window() {
    let below = || {
        let sys = placed();
        let there = Rect::new(100, 100, 300, 200);
        sys.add_window(window(2, 7, "Preferences", there, true), notes_tree());
        sys
    };
    let sys = below();
    let step = || menu_of(WindowSel::Id(1), &["File", "New"]);
    let r = one(&start(&sys), step());
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(sys.lock().fronted, [1]);
    assert_eq!(
        (hello(&sys, 1), hello(&sys, 2)),
        ("Hello*".into(), "Hello".into())
    );
    // One that does not let go of the keys.
    let sys = below();
    sys.lock().refuse_front = true;
    let r = one(&start(&sys), step());
    refused(&r, ErrorCode::Refused);
    assert!(r.detail.contains("did not let the window come"), "{r:?}");
    untouched(&sys);
    // The app says that the window has the keys all the same.
    let sys = below();
    sys.lock().key_window = Some(true);
    assert_eq!(one(&start(&sys), step()).error, None);
    assert_eq!(sys.lock().fronted, [0; 0]);
    // It is a sheet of the window.
    let sys = below();
    sys.lock().desk.sheet = true;
    assert_eq!(one(&start(&sys), step()).error, None);
    assert_eq!(sys.lock().fronted, [0; 0]);
    // Another app came to the front while this one told that.
    let sys = below();
    let overtakes: Meanwhile = Box::new(|_, s| s.overtake());
    sys.lock().desk.sheet = true;
    sys.lock().desk.meanwhile = at(1, When::Sheet, overtakes);
    assert_eq!(one(&start(&sys), step()).error, None);
    assert_eq!(sys.lock().fronted, [1]);
}

/// The panel for fonts, or an alert. It is in a layer above the windows and
/// so in no list of them: only its app says that it has the keys.
const PANEL: u64 = 77;
const KEYLESS: &str = "another window of the app has the keyboard";
const UNSAID: &str = "the app did not say in time which of its windows has the keyboard";

#[test]
fn a_menu_is_not_used_while_a_panel_that_is_in_no_list_has_the_keys() {
    let below = || {
        let sys = placed();
        sys.lock().keys_to = Some(PANEL);
        sys
    };
    let step = || menu_of(WindowSel::Id(1), &["File", "New"]);
    // One that does not let go of them.
    let sys = below();
    let r = one(&start(&sys), step());
    refused(&r, ErrorCode::Refused);
    assert_eq!(r.detail, KEYLESS);
    untouched(&sys);
    assert_eq!(sys.lock().fronted, [1]);
    // One that does when the window comes to the front.
    let sys = below();
    let lets_go: Meanwhile = Box::new(|_, s| s.keys_to = None);
    sys.lock().desk.meanwhile = at(1, When::Raising, lets_go);
    let r = one(&start(&sys), step());
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(sys.lock().fronted, [1]);
    // It is a sheet of the window.
    let sys = below();
    sys.lock().desk.sheet = true;
    assert_eq!(one(&start(&sys), step()).error, None);
    assert_eq!(sys.lock().fronted, [0; 0]);
}

/// The app says nothing until it is asked where its keys go for the `n`th
/// time from now. Then this happens.
fn mute_until(s: &mut FakeState, n: usize, then: fn(&Guard, &mut FakeState)) {
    s.desk.mute = true;
    s.desk.meanwhile = at(n, When::Keys, Box::new(then));
}

#[test]
fn a_window_that_the_app_names_is_this_one_or_another() {
    let named =
        |is_this, subrole: Option<&str>| Keys::to_named(is_this, || subrole.map(str::to_string));
    let (ordinary, panel) = (Some(S_STANDARD_WINDOW), Some(S_FLOATING_WINDOW));
    assert_eq!(named(Some(true), panel), Keys::Here);
    assert_eq!(named(Some(false), ordinary), Keys::Elsewhere);
    assert_eq!(named(Some(false), panel), Keys::Other);
    // The app did not say what that window is, or which one this is.
    assert_eq!(named(Some(false), None), Keys::Other);
    assert_eq!(named(None, ordinary), Keys::Unsure);
}

/// An app that is busy misses the question which of its windows has the keys.
/// That does not say that another one has them.
#[test]
fn an_app_that_does_not_say_where_its_keys_go_is_asked_again() {
    let answers: fn(&Guard, &mut FakeState) = |_, s| s.desk.mute = false;
    let moments = [
        None,
        Some(When::Item(MenuOp::Open)),
        Some(When::Item(MenuOp::Press)),
    ];
    // It answers at last.
    for when in moments {
        let sys = placed();
        let d = start(&sys);
        {
            let mut s = sys.lock();
            match when {
                None => mute_until(&mut s, 4, answers),
                Some(when) => {
                    let busy: Meanwhile = Box::new(move |_, s| mute_until(s, 4, answers));
                    s.desk.meanwhile = at(1, when, busy);
                }
            }
        }
        let r = one(&d, menu(&["File", "New"]));
        assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
        let s = sys.lock();
        assert!(!s.desk.mute && s.desk.meanwhile.is_none(), "{when:?}");
        assert_eq!(s.fronted, [0; 0]);
    }
    // It never does, and the step has its time only.
    std::thread::scope(|scope| {
        for (when, says) in moments.into_iter().zip([
            "",
            "",
            "; it was not pressed; what was opened is closed again",
        ]) {
            scope.spawn(move || {
                let sys = placed();
                let d = start(&sys);
                let mut s = sys.lock();
                s.desk.mute = when.is_none();
                let busy: Meanwhile = Box::new(|_, s| s.desk.mute = true);
                s.desk.meanwhile = when.and_then(|when| at(1, when, busy));
                drop(s);
                let r = one(&d, menu(&["File", "New"]));
                assert_eq!(
                    (r.effect, r.error),
                    (Effect::Failed, Some(ErrorCode::Timeout)),
                    "{r:?}"
                );
                assert_eq!(r.detail, format!("{UNSAID}{says}"));
                assert_eq!(sys.lock().fronted, [0; 0]);
                assert!(!pressed(&sys).contains(&"New".to_string()));
                assert_eq!(sys.lock().desk.open, [""; 0]);
            });
        }
        // It lay behind another app, and was asked to come to the front.
        scope.spawn(|| {
            let sys = placed();
            sys.lock().overtake();
            sys.lock().desk.mute = true;
            let r = one(&start(&sys), menu_of(WindowSel::Id(1), &["File", "New"]));
            assert_eq!(r.error, Some(ErrorCode::Timeout), "{r:?}");
            let asked = "; by then the window had been asked to come to the front";
            assert_eq!(r.detail, format!("{UNSAID}{asked}"));
            assert_eq!(sys.lock().fronted, [1]);
            untouched(&sys);
        });
    });
}

/// The same for the question whether the window with the keys is a sheet of
/// this one. Text for a control goes by the list of windows then.
#[test]
fn an_app_that_does_not_say_what_a_sheet_belongs_to_is_asked_again() {
    let unsaid = || {
        let (sys, d, into_name) = typing();
        let mut s = sys.lock();
        s.keys_to = Some(PANEL);
        (s.desk.sheet, s.desk.keeps_sheets) = (true, true);
        drop(s);
        (sys, d, into_name)
    };
    let new_file = || menu(&["File", "New"]);
    let (sys, d, _) = unsaid();
    let answers: Meanwhile = Box::new(|_, s| s.desk.keeps_sheets = false);
    sys.lock().desk.meanwhile = at(3, When::Sheet, answers);
    assert_eq!(one(&d, new_file()).error, None);
    assert_eq!(sys.lock().fronted, [0; 0]);

    let (sys, d, _) = unsaid();
    let r = one(&d, new_file());
    assert_eq!(r.error, Some(ErrorCode::Timeout), "{r:?}");
    assert_eq!(r.detail, UNSAID);
    untouched(&sys);

    let (sys, d, into_name) = unsaid();
    assert_eq!(one(&d, into_name).error, None);
    assert_eq!(sys.lock().sent, plan::text_plan("w"));
}

/// An item is pressed as it was read, and a busy app can change it.
#[test]
fn an_item_that_changed_while_its_app_was_busy_is_not_pressed() {
    let sys = placed();
    let d = start(&sys);
    let busy: Meanwhile = Box::new(|_, s| {
        mute_until(s, 3, |_, s| {
            s.desk.mute = false;
            let new = s.desk.menus.iter_mut().find(|item| item.key == "New");
            new.unwrap().enabled = false;
        });
    });
    sys.lock().desk.meanwhile = at(1, When::Item(MenuOp::Press), busy);
    let r = one(&d, menu(&["File", "New"]));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::StaleRef)),
        "{r:?}"
    );
    let says = "; it was not pressed; what was opened is closed again";
    assert!(r.detail.ends_with(says), "{r:?}");
    assert_eq!(pressed(&sys), ["File"]);
}

/// The app is asked for the item once more after it was busy, and another of
/// its windows can come to the front while it answers that.
#[test]
fn an_item_is_not_pressed_for_a_window_that_came_while_it_was_looked_at_again() {
    let sys = placed();
    let d = start(&sys);
    let busy: Meanwhile = Box::new(|_, s| {
        mute_until(s, 3, |_, s| {
            s.desk.mute = false;
            let comes: Meanwhile = Box::new(|_, s| {
                let there = Rect::new(100, 100, 300, 200);
                s.add_window(window(2, 7, "Other", there, true), notes_tree());
                s.keys_to = Some(2);
            });
            s.desk.meanwhile = at(1, When::Again, comes);
        });
    });
    sys.lock().desk.meanwhile = at(1, When::Item(MenuOp::Press), busy);
    let r = one(&d, menu(&["File", "New"]));
    assert_eq!(r.error, Some(ErrorCode::Refused), "{r:?}");
    assert_eq!(pressed(&sys), ["File"]);
    assert!(sys.lock().windows.iter().any(|w| w.id == 2), "it came");
}

#[test]
fn an_app_is_not_asked_again_once_the_person_starts_or_a_stop_comes() {
    for (happens, code) in ENDINGS {
        let sys = placed();
        let d = start(&sys);
        mute_until(&mut sys.lock(), 3, happens);
        let r = one(&d, menu(&["File", "New"]));
        refused(&r, code);
        untouched(&sys);
        assert_eq!(sys.lock().fronted, [0; 0]);
    }
}

/// Types into the field "Name", once the window was read.
fn type_into_name() -> Step {
    Step::Type {
        text: "w".into(),
        into: Some("e3".into()),
    }
}

/// A desktop with that window read.
fn typing() -> (Arc<FakeSys>, Arc<MacDesktop>, Step) {
    let sys = placed();
    let d = start(&sys);
    d.see(&WindowSel::Focused, &SeeOptions::default()).unwrap();
    (sys, d, type_into_name())
}

#[test]
fn text_for_a_control_does_not_go_to_a_panel_that_has_the_keys() {
    // It has them when the step begins, once the control has the focus, or
    // only at the last look before the keys.
    for nth in 1..=3 {
        let (sys, d, step) = typing();
        let comes: Meanwhile = Box::new(|_, s| s.keys_to = Some(PANEL));
        sys.lock().desk.meanwhile = at(nth, When::Keys, comes);
        let r = one(&d, step);
        refused(&r, ErrorCode::Refused);
        assert_eq!(r.detail, KEYLESS, "{nth}");
        let s = sys.lock();
        assert!(s.sent.is_empty(), "{nth}");
        assert!(s.desk.meanwhile.is_none(), "it came");
        let asked: &[u64] = if nth == 1 { &[1] } else { &[] };
        assert_eq!(s.fronted, asked);
    }
    // One that lets go of them when the window comes to the front.
    let (sys, d, step) = typing();
    let lets_go: Meanwhile = Box::new(|_, s| s.keys_to = None);
    {
        let mut s = sys.lock();
        s.keys_to = Some(PANEL);
        s.desk.meanwhile = at(1, When::Raising, lets_go);
    }
    assert_eq!(one(&d, step).error, None);
    let s = sys.lock();
    assert_eq!((&s.fronted[..], s.sends), (&[1][..], 1));
}

/// A sheet belongs to the window. And an app that does not answer, or that
/// names no window, does not keep a person from typing either.
#[test]
fn a_panel_that_nobody_told_of_does_not_stop_typing() {
    let sheet: fn(&mut FakeState) = |s| (s.keys_to, s.desk.sheet) = (Some(PANEL), true);
    let silent: fn(&mut FakeState) = |s| s.desk.mute = true;
    let names_none: fn(&mut FakeState) = |s| s.key_window = None;
    for (n, is) in [sheet, silent, names_none].into_iter().enumerate() {
        let (sys, d, step) = typing();
        is(&mut sys.lock());
        let r = one(&d, step);
        assert_eq!((r.route.as_str(), r.error), ("input", None), "{n}: {r:?}");
        let s = sys.lock();
        assert_eq!(s.sent, plan::text_plan("w"), "{n}");
        assert_eq!(s.fronted, [0; 0], "{n}");
    }
}

/// A command of the menu bar is for the window below its sheet as well. Text
/// for a field of the window is not for a sheet that came up meanwhile.
#[test]
fn a_sheet_that_comes_up_meanwhile_gets_no_text() {
    let into = Some("e3".to_string());
    let text = "w".to_string();
    for step in [
        Step::Type {
            text: text.clone(),
            into: into.clone(),
        },
        Step::Paste { text, into },
    ] {
        let sys = placed();
        let d = start(&sys);
        d.see(&WindowSel::Focused, &SeeOptions::default()).unwrap();
        {
            let mut s = sys.lock();
            s.desk.sheet = true;
            // It comes in the last look before the keys, or close to it.
            let there = Rect::new(100, 100, 300, 200);
            s.up_at_keys = Some((3, window(2, 7, "Save", there, true), notes_tree()));
        }
        let r = one(&d, step);
        refused(&r, ErrorCode::Refused);
        let s = sys.lock();
        assert!(s.up_at_keys.is_none(), "it came");
        assert!(s.sent.is_empty(), "{r:?}");
    }
}

/// The waits for the person and for the turn are part of a menu step's time,
/// and so is every answer of the app.
#[test]
fn no_window_comes_to_the_front_once_the_time_of_the_step_is_up() {
    // It is up before the step looks for the window, or while it does.
    let left = Duration::from_millis(200);
    for (since, when) in [(TIME, None), (TIME - left, Some(When::Raising))] {
        let sys = placed();
        sys.lock().overtake();
        let d = start(&sys);
        let blank = one(&d, Step::Wait { ms: 0 });
        let slow: Meanwhile = Box::new(move |_, _| std::thread::sleep(left));
        sys.lock().desk.meanwhile = when.and_then(|when| at(1, when, slow));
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
        assert_eq!(sys.lock().fronted, [0; 0]);
    }
}

/// The menu bar is that of the app in front, and its commands go to that
/// app's window in front.
#[test]
fn nothing_is_opened_or_pressed_for_another_window_than_the_one_in_front() {
    let another_app: fn(&mut FakeState) = |s| s.overtake();
    let another_window: fn(&mut FakeState) = |s| s.key_window = Some(false);
    let a_dialog: fn(&mut FakeState) = |s| {
        let there = Rect::new(100, 100, 300, 200);
        s.add_window(window(2, 7, "Preferences", there, true), notes_tree());
    };
    let a_panel: fn(&mut FakeState) = |s| s.keys_to = Some(PANEL);
    let none: fn(&mut FakeState) = |s| s.windows[0].focused = false;
    let came = "another window came to the front";
    for (overtake, says) in [
        (another_app, came),
        (another_window, KEYLESS),
        (a_dialog, came),
        (a_panel, KEYLESS),
        (none, "the window is not in front any more"),
    ] {
        for op in [MenuOp::Open, MenuOp::Press] {
            let sys = placed();
            let d = start(&sys);
            let then: Meanwhile = Box::new(move |_, s| overtake(s));
            sys.lock().desk.meanwhile = at(1, When::Item(op), then);
            let r = one(&d, menu(&["File", "New"]));
            refused(&r, ErrorCode::Refused);
            assert!(r.detail.starts_with(says), "{r:?}");
            // The menu's own action closes it, wherever the window is.
            assert_eq!(sys.lock().desk.open, [""; 0]);
            let opened: &[&str] = if op == MenuOp::Open { &[] } else { &["File"] };
            assert_eq!(pressed(&sys), opened);
        }
    }
}

#[test]
fn no_escape_is_sent_to_another_window() {
    let another_app: fn(&mut FakeState) = |s| s.overtake();
    let a_panel: fn(&mut FakeState) = |s| s.keys_to = Some(PANEL);
    for overtake in [another_app, a_panel] {
        let sys = placed();
        sys.lock().desk.cancels = false;
        let then: Meanwhile = Box::new(move |_, s| overtake(s));
        sys.lock().desk.meanwhile = at(1, When::NoClose, then);
        let d = start(&sys);
        let r = one(&d, menu(&["File", "Export"]));
        assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
        assert!(
            r.detail
                .ends_with("; what was opened could not be closed again"),
            "{r:?}"
        );
        let s = sys.lock();
        assert_eq!(s.desk.open, ["File"]);
        assert_eq!(s.sends, 0, "no key");
    }
}

#[test]
fn no_window_or_menu_step_runs_after_a_stop() {
    for step in every_step() {
        let (sys, d) = placed_for(&step);
        d.stop("the person said so");
        refused(&one(&d, step), ErrorCode::Stopped);
        untouched(&sys);
    }
}

#[test]
fn no_window_or_menu_step_runs_where_the_persons_input_is_not_seen() {
    let sys = placed();
    sys.lock().guard_watch = Watch::Missing("turn on Input Monitoring".into());
    let d = start(&sys);
    for step in every_step() {
        refused(&one(&d, step), ErrorCode::NoAccess);
    }
    untouched(&sys);
}

#[test]
fn without_the_accessibility_permission_no_step_runs() {
    let sys = placed();
    sys.lock().perms.accessibility = false;
    let d = start(&sys);
    for step in every_step() {
        refused(&one(&d, step), ErrorCode::NoAccess);
    }
    untouched(&sys);
    assert_eq!(
        d.displays().unwrap().len(),
        3,
        "listing displays needs none"
    );
}

#[test]
fn a_menu_path_is_opened_through_the_items_own_actions() {
    let sys = placed();
    let d = start(&sys);
    let r = one(&d, menu(&["File", "Save As"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.route, "pattern");
    assert_eq!(r.detail, "a window of the same program opened");
    assert_eq!(r.step, "menu focused \"File\" > \"Save As\"");
    let s = sys.lock();
    assert_eq!(s.desk.done, ["press File", "press Save As…"]);
    assert!(s.sent.is_empty(), "no mouse and no key");
}

#[test]
fn an_item_is_confirmed_by_what_changed_and_only_then() {
    let sys = placed();
    let d = start(&sys);
    let r = one(&d, menu(&["file", "new"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.detail, "the window has changed");
    let r = one(&d, menu(&["File", "Open Recent", "letter"]));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    // The menu bar is in no window's tree: the mark is the item's own.
    let r = one(&d, menu(&["View", "Ruler"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.detail, "the item is checked now");
    let r = one(&d, menu(&["View", "Ruler"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.detail, "the item is no longer checked");
}

/// Without the app's word a window in the Dock is missing in the list.
#[test]
fn a_window_that_is_missing_because_the_app_was_busy_did_not_close() {
    for silent_first in [false, true] {
        let sys = placed();
        let there = Rect::new(700, 300, 300, 200);
        sys.add_window(window(2, 7, "Second page", there, false), notes_tree());
        {
            let mut s = sys.lock();
            s.windows[0].minimized = true;
            s.desk.silent = silent_first;
        }
        let d = start(&sys);
        let then: Meanwhile = Box::new(move |_, s| s.desk.silent = !silent_first);
        sys.lock().desk.meanwhile = at(1, When::Item(MenuOp::Press), then);
        let r = one(&d, menu(&["File", "Save"]));
        assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
        assert!(r.detail.contains("whether another one opened"), "{r:?}");
    }
}

#[test]
fn what_a_read_did_not_reach_in_its_time_is_no_change() {
    let save = |reaches: &[usize], item: &str| {
        let sys = placed();
        sys.lock().desk.reaches = reaches.to_vec();
        one(&start(&sys), menu(&["File", item]))
    };
    for reaches in [[7, 6, 8, 8], [7, 8, 6, 6]] {
        let r = save(&reaches, "Save");
        assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
        assert!(r.detail.contains("in what could be read"), "{r:?}");
    }
    // What every read reached shows the change.
    let r = save(&[7, 6, 8, 8], "New");
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(save(&[], "Save").effect, Effect::NoChange);
}

/// It can be busy with what the item does, which then is still to come.
#[test]
fn an_app_that_stops_answering_after_the_press_is_not_said_to_have_done_nothing() {
    let after_the_press = |then: Meanwhile| {
        let sys = placed();
        // As on a real system, where the settling takes longer than a read
        // counts as current.
        let cfg = MacConfig {
            settle_quiet_ms: MacConfig::default().settle_quiet_ms,
            ..config()
        };
        let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
        sys.lock().desk.meanwhile = at(1, When::Item(MenuOp::Press), then);
        one(&d, menu(&["File", "Save"]))
    };
    let answers_once: Meanwhile = Box::new(|_, s| {
        s.desk.reaches = vec![0; 200];
        s.desk.reaches[0] = usize::MAX;
    });
    let keeps_fields: Meanwhile = Box::new(|_, s| s.desk.keeps_fields = true);
    for then in [answers_once, keeps_fields] {
        let r = after_the_press(then);
        assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
        assert!(r.detail.contains("in what could be read"), "{r:?}");
    }
    let r = after_the_press(Box::new(|_, _| {}));
    assert_eq!(r.effect, Effect::NoChange, "{r:?}");
}

/// It was too busy to tell what its fields hold before the press, and is not
/// any more after it.
#[test]
fn what_an_app_says_only_after_the_press_is_no_change() {
    let sys = placed();
    sys.lock().desk.keeps_fields = true;
    // As on a real system, so that the window is read again afterwards.
    let cfg = MacConfig {
        settle_quiet_ms: MacConfig::default().settle_quiet_ms,
        ..config()
    };
    let d = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
    // That does not make the window one that was too large to read.
    let seen = d.see(&WindowSel::Focused, &SeeOptions::default());
    assert!(!seen.unwrap().truncated);
    let tells: Meanwhile = Box::new(|_, s| s.desk.keeps_fields = false);
    sys.lock().desk.meanwhile = at(1, When::Item(MenuOp::Press), tells);
    let r = one(&d, menu(&["File", "Save"]));
    assert_eq!((r.effect, r.error), (Effect::Unverified, None), "{r:?}");
    assert!(r.detail.contains("in what could be read"), "{r:?}");
    assert!(!sys.lock().desk.keeps_fields);
}

#[test]
fn what_hides_while_a_menu_is_open_is_no_change_and_keeps_its_ref() {
    let sys = placed();
    sys.lock().desk.hides = Some("Hello");
    let d = start(&sys);
    let hello = || {
        let seen = d.see(&WindowSel::Focused, &SeeOptions::default());
        let mut elements = seen.unwrap().elements.into_iter();
        elements.find(|e| e.name == "Hello").map(|e| e.r)
    };
    let known = hello().unwrap();
    let r = one(&d, menu(&["File", "Save"]));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(hello().as_ref(), Some(&known));
    // Once the step is over, what is gone is gone.
    let there = sys.lock().trees[&1].clone();
    let mut s = sys.lock();
    s.trees.get_mut(&1).unwrap().retain(|n| n.name != "Hello");
    drop(s);
    // What was read a moment ago is not read again.
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(hello(), None);
    let r = one(
        &d,
        Step::Invoke {
            target: known.clone(),
        },
    );
    assert_eq!(r.error, Some(ErrorCode::StaleRef), "{r:?}");
    // One that comes later is another one.
    sys.lock().trees.insert(1, there);
    std::thread::sleep(Duration::from_millis(150));
    assert!(hello().is_some_and(|now| now != known));
}

#[test]
fn an_item_that_minimizes_the_last_window_of_its_program_says_so() {
    for last in [true, false] {
        let sys = placed();
        if !last {
            let there = Rect::new(700, 300, 300, 200);
            sys.add_window(window(2, 7, "Second page", there, false), notes_tree());
        }
        let r = one(&start(&sys), menu(&["View", "Minimize"]));
        assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
        assert!(r.detail.starts_with("the window is minimized now"), "{r:?}");
        let says = "this was the last window of notes (process 7) on screen";
        assert_eq!(r.detail.contains(says), last, "{r:?}");
    }
}

#[test]
fn an_item_that_turns_out_disabled_once_its_menu_is_open_is_not_pressed() {
    let sys = placed();
    let revert = |sys: &FakeSys| {
        let s = sys.lock();
        let item = s.desk.menus.iter().find(|i| i.key == "Revert");
        item.unwrap().enabled
    };
    assert!(revert(&sys), "what the app says while the menu is closed");
    let d = start(&sys);
    let r = one(&d, menu(&["File", "Revert"]));
    refused(&r, ErrorCode::Refused);
    assert!(r.detail.contains("\"Revert\" is disabled"), "{r:?}");
    assert!(!revert(&sys));
    assert_eq!(sys.lock().desk.done, ["press File", "cancel File"]);
}

#[test]
fn the_apple_menu_is_out_of_reach() {
    // It is known by its place and by its name, and either will do.
    let as_it_is: fn(&mut Vec<Item>) = |_| {};
    let another_name: fn(&mut Vec<Item>) = |menus| menus[0].key = "Logo";
    let another_place: fn(&mut Vec<Item>) = |menus| {
        let first = Item {
            opens: true,
            ..item("", "First")
        };
        menus.insert(0, first);
    };
    for change in [as_it_is, another_name, another_place] {
        let sys = placed();
        change(&mut sys.lock().desk.menus);
        let d = start(&sys);
        for path in [
            &["Apple", "Shut Down"][..],
            &["Apple"],
            &["Logo"],
            &["Shut Down"],
        ] {
            let r = one(&d, menu(path));
            assert_eq!(
                (r.effect, r.error),
                (Effect::Failed, Some(ErrorCode::NotFound)),
                "{r:?}"
            );
            assert!(
                r.detail
                    .ends_with("; it shows \"Notes\", \"File\", \"Edit\", \"View\", \"Tools\""),
                "{r:?}"
            );
        }
        untouched(&sys);
    }
}

#[test]
fn a_menu_step_presses_nothing_it_must_not_press_and_closes_what_it_opened() {
    let cases: &[(&[&str], Effect, ErrorCode, &str)] = &[
        (
            &["File", "Print"],
            Effect::Refused,
            ErrorCode::Refused,
            "\"Print…\" is disabled",
        ),
        (
            &["Notes", "Quit"],
            Effect::Refused,
            ErrorCode::Refused,
            "can close the whole window or end the program, going by its id; to do that on purpose: focus 0x1, then key cmd+q",
        ),
        // Told by its name, and without a shortcut of its own.
        (
            &["File", "Close"],
            Effect::Refused,
            ErrorCode::Refused,
            "going by its name; to do that on purpose: focus 0x1, then key cmd+w (cmd+shift+w in an app with tabs)",
        ),
        // Told by its shortcut.
        (
            &["File", "Leave"],
            Effect::Refused,
            ErrorCode::Refused,
            "can close the whole window or end the program, going by its shortcut; to do that on purpose: focus 0x1, then key cmd+q",
        ),
        (
            &["File", "Quiet"],
            Effect::Refused,
            ErrorCode::Refused,
            "did not say which shortcut",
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
    for cancels in [true, false] {
        for (path, effect, code, says) in cases {
            let sys = placed();
            sys.lock().desk.cancels = cancels;
            let d = start(&sys);
            let r = one(&d, menu(path));
            assert_eq!((r.effect, r.error), (*effect, Some(*code)), "{r:?}");
            assert!(r.detail.contains(says), "{r:?}");
            assert!(
                r.detail.ends_with("; what was opened is closed again"),
                "{r:?}"
            );
            let s = sys.lock();
            assert_eq!(s.desk.open, [""; 0]);
            let opened = s.desk.done.iter().filter(|d| d.starts_with("press"));
            let opened: Vec<&str> = opened.map(|d| &d["press ".len()..]).collect();
            assert_eq!(opened, path[..path.len() - 1].to_vec()[..opened.len()]);
            // Without an action that closes a menu: one Escape for each.
            let escapes = if cancels { 0 } else { opened.len() };
            assert_eq!(s.sends, escapes, "{path:?}");
        }
    }
}

#[test]
fn the_refs_of_menu_items_are_told_apart_and_gone_afterwards() {
    let sys = placed();
    let d = start(&sys);
    let twins = || -> Vec<String> {
        let detail = one(&d, menu(&["Edit", "Copy"])).detail;
        let words = detail.split([' ', ',']);
        let refs = words.filter(|word| deskhawk_scene::scene::parse_ref(word).is_some());
        refs.map(str::to_string).collect()
    };
    let refs = twins();
    assert_eq!(refs.len(), 2, "{refs:?}");
    assert_ne!(refs[0], refs[1]);
    for target in refs.clone() {
        let r = one(&d, Step::Invoke { target });
        assert_eq!(r.error, Some(ErrorCode::StaleRef), "{r:?}");
    }
    // Nothing of them is left that a later step could find.
    assert!(twins().iter().all(|r| !refs.contains(r)));
}

/// The one that is open and the one in it are two items.
#[test]
fn a_menu_can_hold_an_item_with_its_own_name() {
    let twin = || {
        let sys = placed();
        {
            // The second one in its menu, as the other is: they look the same.
            let menus = &mut sys.lock().desk.menus;
            let first = menus.iter().position(|i| i.key == "letter.txt");
            menus.insert(first.unwrap() + 1, item("Open Recent", "Open Recent#2"));
        }
        sys
    };
    let sys = twin();
    let r = one(&start(&sys), menu(&["File", "Open Recent", "Open Recent"]));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(pressed(&sys), ["File", "Open Recent", "Open Recent#2"]);
    // The one that is open is closed again, and not the one in it.
    let sys = twin();
    let r = one(&start(&sys), menu(&["File", "Open Recent", "invoice"]));
    assert_eq!(r.error, Some(ErrorCode::NotFound), "{r:?}");
    assert_eq!(
        sys.lock().desk.done[2..],
        ["cancel Open Recent", "cancel File"]
    );
}

#[test]
fn a_menu_that_does_not_open_ends_the_step_in_time() {
    let sys = placed();
    let d = start(&sys);
    let began = Instant::now();
    let r = one(&d, menu(&["Tools", "Options"]));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::Timeout)),
        "{r:?}"
    );
    assert!(r.detail.contains("a menu step has 5 seconds in all"));
    assert!(began.elapsed() < TIME * 3);
}

/// The app can take its time to tell what an item offers.
#[test]
fn an_item_is_not_pressed_once_the_time_of_the_step_is_up() {
    let sys = placed();
    sys.lock().desk.tells_in = |op| match op {
        MenuOp::Press => TIME / 2,
        _ => Duration::ZERO,
    };
    let d = start(&sys);
    let blank = one(&d, Step::Wait { ms: 0 });
    // Three fifths of its time are over, and the last item takes the rest.
    let began = Instant::now().checked_sub(TIME / 5 * 3).unwrap();
    let path = ["File", "Open Recent", "letter.txt"].map(str::to_string);
    let engine = &d.engine;
    let r = engine.menu_step(began, &WindowSel::Id(1), &path, &Anywhere, blank);
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::Timeout)),
        "{r:?}"
    );
    assert_eq!(
        r.detail,
        "the menus took too long: a menu step has 5 seconds in all; it was not pressed; \
         what was opened is closed again"
    );
    assert_eq!(pressed(&sys), ["File", "Open Recent"]);
}

#[test]
fn a_menu_that_is_too_slow_to_read_is_closed_again() {
    let sys = placed();
    sys.lock().desk.slow = true;
    let d = start(&sys);
    let r = one(&d, menu(&["File", "New"]));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::Timeout)),
        "{r:?}"
    );
    assert!(
        r.detail.ends_with("; what was opened is closed again"),
        "{r:?}"
    );
    assert_eq!(sys.lock().desk.done, ["press File", "cancel File"]);
}

#[test]
fn an_item_that_is_gone_once_it_is_answered_for_was_pressed() {
    let sys = placed();
    sys.lock().desk.vanishes = Some("New");
    let d = start(&sys);
    let r = one(&d, menu(&["File", "New"]));
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert_eq!(r.detail, "the window has changed");
}

/// It may have a mark now, and nobody can look.
#[test]
fn an_item_that_is_gone_after_the_press_is_not_said_to_have_done_nothing() {
    for gone in [true, false] {
        let sys = placed();
        let d = start(&sys);
        let then: Meanwhile = Box::new(move |_, s| {
            s.desk.menus.retain(|item| !gone || item.key != "Save");
        });
        sys.lock().desk.meanwhile = at(1, When::Item(MenuOp::Press), then);
        let r = one(&d, menu(&["File", "Save"]));
        let effect = [Effect::NoChange, Effect::Unverified][usize::from(gone)];
        assert_eq!((r.effect, r.error), (effect, None), "{r:?}");
        assert_eq!(pressed(&sys), ["File", "Save"]);
    }
}

#[test]
fn a_menu_of_a_window_in_the_dock_is_used_once_the_window_is_back() {
    let sys = placed();
    let d = start(&sys);
    one(&d, arrange(Arrange::Minimize));
    let back = Instant::now() + Duration::from_millis(400);
    sys.lock().desk.arrives = Some(back);
    let r = one(&d, menu_of(WindowSel::Id(1), &["File", "Save"]));
    assert_eq!((r.effect, r.error), (Effect::NoChange, None), "{r:?}");
    assert_eq!(pressed(&sys), ["File", "Save"]);
    assert!(Instant::now() > back);
}

#[test]
fn a_password_field_plays_no_part_in_a_menu_step() {
    const SECRET: &str = "correct horse";
    let sys = placed();
    // The reader never fills this in; were it asked for, it would show.
    sys.edit(1, 3, |secret| secret.value = Some(SECRET.to_string()));
    let d = start(&sys);
    for path in [&["File", "New"][..], &["File", "Export"], &["Secret"]] {
        let r = one(&d, menu(path));
        assert!(!format!("{r:?}").contains(SECRET), "{path:?}");
    }
    let all = SeeOptions {
        scope: Scope::All,
        offscreen: true,
        ..SeeOptions::default()
    };
    let seen = d.see(&WindowSel::Focused, &all).unwrap();
    let secret = seen.elements.iter().find(|e| e.password).unwrap();
    assert_eq!(secret.value, None);
    assert!(sys.lock().focus_set.is_empty() && sys.lock().patterns.is_empty());
}

#[test]
fn a_call_keeps_its_limits_of_steps_and_time() {
    let sys = placed();
    let d = start(&sys);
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
    untouched(&sys);
    // No wait after one lasts longer than the call may, and nobody waits to
    // find that out.
    let called = Instant::now();
    for step in every_step() {
        let out = d.act(&[step, Step::Wait { ms: 45_000 }], false);
        refused(&out[1], ErrorCode::Refused);
    }
    assert!(called.elapsed() < Duration::from_secs(40));
}
