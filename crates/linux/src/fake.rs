//! A scripted `System` and the engine's tests over it. Test code only.
//!
//! These tests are how the engine, the actions, `find` and `look` are
//! checked without a Linux desktop: everything above the `System` trait is
//! the same code that runs over AT-SPI and X11.

mod clicks;
mod desk;

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::place::{Arrange, Display, Place};
use deskhawk_core::{
    Bounds, ChangeKind, Desktop, Effect, Error, ErrorCode, LookTarget, MouseButton, Program, Query,
    Rect, Result, RunState, Scope, SeeOptions, Step, StepResult, Target, WaitUntil, WindowInfo,
    WindowSel,
};
use deskhawk_scene::held::{self, Cut, Keyboard, Mouse, Point, RealTime, Way};
use deskhawk_scene::keys::{VK_CONTROL, VK_SHIFT};
use deskhawk_scene::paste::pretend::{plain, Pretend};
use deskhawk_scene::paste::{Clipboard, Lent};
use deskhawk_scene::scene::RawNode;

use crate::actions::ENABLE_WAIT;
use crate::engine::Hub;
use crate::plan::{self, Ev, KeyState, Unit};
use crate::roles;
use crate::system::MenuOp;
use crate::system::{Caps, ElementOp, Handle, ReadOut, Sent, System, WindowEvent};
use crate::tree::Unread;
use crate::under::Under;
use crate::{Key, LinuxConfig, LinuxDesktop};

const BUS: &str = ":1.1";

const CT_BUTTON: i32 = 50000;
const CT_COMBOBOX: i32 = 50003;
const CT_EDIT: i32 = 50004;
const CT_LISTITEM: i32 = 50007;
const CT_LIST: i32 = 50008;
const CT_DATAITEM: i32 = 50029;
const CT_TEXT: i32 = 50020;
const CT_WINDOW: i32 = 50032;

type OnOp = Box<dyn Fn(&mut State, &str, &ElementOp) -> Result<()> + Send + Sync>;
type Meanwhile = Box<dyn FnOnce(&Fake) + Send>;

#[derive(Default)]
struct State {
    caps: Caps,
    windows: Vec<WindowInfo>,
    trees: HashMap<u64, Vec<RawNode>>,
    paths: HashMap<u64, Vec<String>>,
    ops: Vec<(String, ElementOp)>,
    inputs: Vec<String>,
    opened: Vec<String>,
    tracked: Vec<u64>,
    focus_password: Option<bool>,
    reads: usize,
    read_error: Option<Error>,
    list_error: Option<Error>,
    /// A window that `open` makes appear.
    open_brings: Option<WindowInfo>,
    /// Keys the person holds down, as virtual keys.
    persons_keys: Vec<u16>,
    /// What happens once `inputs` has this many entries.
    after: Option<(usize, Then)>,
    /// The person moves the mouse while the engine reads a window next.
    person_at_read: bool,
    /// A window that comes to the front when a step asks about the focus,
    /// or in the first read after it has asked something of an element. Only
    /// in the first case does an event say so.
    up_at_read: Option<WindowInfo>,
    /// Bringing the first element into view puts the second one here.
    into_view: Vec<(&'static str, &'static str, Rect)>,
    /// A window that comes up when the engine asks where an element is, and
    /// how many times from now it asks until then.
    up_at_place: Option<(usize, WindowInfo)>,
    /// The next plan of input does not go on before this event of it.
    ends_before: Option<(usize, Error)>,
    /// A mouse button is down before the engine presses one.
    button_before: bool,
    /// The path of the element with the keyboard focus, when that is known.
    focus: Option<String>,
    /// The paste keys do nothing, as in a field that is read only.
    paste_ignored: bool,
    /// No field gives its text.
    text_hidden: bool,
    /// No element tells what it is.
    role_unknown: bool,
    /// The name of the button that Enter presses.
    default_button: Option<&'static str>,
    /// Happens once: as soon as a text is on the clipboard, or when a program
    /// was found again and is about to start.
    meanwhile: Option<Meanwhile>,
    programs: Vec<Program>,
    keeps_clipboard: bool,
    desk: desk::Desk,
}

/// What can happen while a step has a key or a button down.
enum Then {
    /// The person moves the mouse.
    Person,
    /// The person presses this key.
    PersonsKey(u16),
    Stop,
    /// A window comes to the front.
    Window(WindowInfo),
    /// The same, and no event says so.
    QuietWindow(WindowInfo),
    /// A window that is there already comes to lie over the others.
    Raise(u64),
    /// An app reacts: this element of window 1 gets another value.
    Change(&'static str),
    /// The system takes no event any more.
    Fail,
    /// A bug.
    Panic,
}

struct Fake {
    state: Mutex<State>,
    hub: Arc<Hub>,
    on_op: OnOp,
    clipboard: Pretend,
}

fn full() -> Caps {
    Caps {
        events: true,
        guard: true,
        stop_key: true,
        input: true,
        look: true,
    }
}

/// What a Wayland session gives: accessibility, and nothing else.
fn wayland() -> Caps {
    Caps {
        events: true,
        ..Caps::default()
    }
}

fn window(id: u64, title: &str, focused: bool) -> WindowInfo {
    WindowInfo {
        id,
        title: title.to_string(),
        app: "app".to_string(),
        pid: 100,
        rect: Rect::new(0, 0, 400, 300),
        focused,
        minimized: false,
        accessible: true,
    }
}

fn node(ct: i32, name: &str, depth: u16) -> RawNode {
    RawNode {
        control_type: ct,
        name: name.to_string(),
        depth,
        enabled: true,
        rect: Rect::new(20, 20, 80, 30),
        ..RawNode::default()
    }
}

impl Fake {
    fn new(caps: Caps, on_op: OnOp) -> Arc<Fake> {
        let hub = Hub::new(10_000, 4096);
        Arc::new(Fake {
            state: Mutex::new(State {
                caps,
                ..State::default()
            }),
            hub,
            on_op,
            clipboard: Pretend::with(plain("what the person copied")),
        })
    }

    fn quiet(caps: Caps) -> Arc<Fake> {
        Fake::new(caps, Box::new(|_, _, _| Ok(())))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Take one input event, then let happen what the test asked for.
    fn input(&self, event: String) -> Result<()> {
        let mut s = self.state();
        if matches!(s.after, Some((n, Then::Fail)) if s.inputs.len() >= n) {
            return Err(Error::os("the X server did not answer"));
        }
        s.inputs.push(event);
        if !matches!(s.after, Some((n, _)) if s.inputs.len() == n) {
            return Ok(());
        }
        match s.after.take() {
            Some((_, Then::Person)) => self.hub.guard.note_user_input(),
            Some((_, Then::PersonsKey(vk))) => {
                self.hub.guard.note_key(vk as u8, true);
                self.hub.guard.note_user_input();
            }
            Some((_, Then::Stop)) => self.hub.guard.stop("the person said stop"),
            Some((_, Then::Window(info))) => {
                s.windows.insert(0, info);
                drop(s);
                self.hub.windows_dirty();
            }
            Some((_, Then::QuietWindow(info))) => s.windows.insert(0, info),
            Some((_, Then::Raise(id))) => {
                s.windows.sort_by_key(|w| w.id != id);
                drop(s);
                self.hub.windows_dirty();
            }
            Some((_, Then::Change(name))) => s.node_mut(1, name).value = Some("new".into()),
            Some((_, Then::Panic)) => {
                drop(s);
                panic!("a bug");
            }
            fail => s.after = fail,
        }
        Ok(())
    }

    /// Go through a plan as the X side does. It ends before the event that
    /// the test has named, for the reason it gave.
    fn go_through(&self, plan: &[Ev], unit: Unit) -> Sent {
        let end = self.state().ends_before.take();
        let now = |n: usize| match &end {
            Some((at, why)) if n == *at => Err(why.clone()),
            _ => Ok(()),
        };
        plan::send(plan, unit, &now, &|_| Ok(()))
    }

    /// What was sent, less the window that was brought to the front.
    fn sent(&self) -> Vec<String> {
        let s = self.state();
        let kept = s.inputs.iter().filter(|e| !e.starts_with("activate"));
        kept.cloned().collect()
    }

    /// The keys and buttons that went down and did not come up.
    fn held(&self) -> Vec<String> {
        let mut held: Vec<String> = Vec::new();
        for event in self.sent() {
            let words: Vec<&str> = event.split(' ').collect();
            match words.as_slice() {
                ["down", what, ..] => held.push(what.to_string()),
                ["up", what, ..] => held.retain(|h| h != what),
                _ => {}
            }
        }
        held
    }

    /// Add a window with a tree. Each node's path is its name.
    fn add(&self, info: WindowInfo, nodes: Vec<RawNode>) {
        let mut s = self.state();
        let id = info.id;
        let mut all = vec![RawNode {
            rect: info.rect,
            ..node(CT_WINDOW, &info.title, 0)
        }];
        all.extend(nodes);
        let paths: Vec<String> = all.iter().map(|n| format!("/w{id}/{}", n.name)).collect();
        for (n, p) in all.iter_mut().zip(&paths) {
            n.runtime_id = roles::runtime_id(BUS, p);
        }
        s.windows.push(info);
        s.trees.insert(id, all);
        s.paths.insert(id, paths);
    }

    fn desktop(self: &Arc<Self>) -> Arc<LinuxDesktop> {
        let cfg = LinuxConfig {
            settle_quiet_ms: 30,
            settle_deadline_ms: 400,
            ..LinuxConfig::default()
        };
        LinuxDesktop::with_system(cfg, Arc::clone(&self.hub), self.clone()).unwrap()
    }

    /// An app is asked about the focus.
    fn up_at_question(&self) {
        let up = self.state().up_at_read.take();
        if let Some(info) = up {
            self.state().windows.insert(0, info);
            self.hub.windows_dirty();
        }
    }

    fn meanwhile(&self) {
        let then = self.state().meanwhile.take();
        if let Some(then) = then {
            then(self);
        }
    }
}

impl State {
    fn node_mut(&mut self, window: u64, name: &str) -> &mut RawNode {
        self.trees
            .get_mut(&window)
            .unwrap()
            .iter_mut()
            .find(|n| n.name == name)
            .unwrap()
    }

    fn at_path(&mut self, path: &str) -> Option<&mut RawNode> {
        let (window, at) = self
            .paths
            .iter()
            .find_map(|(window, paths)| Some((*window, paths.iter().position(|p| p == path)?)))?;
        self.trees.get_mut(&window)?.get_mut(at)
    }
}

/// The mouse button of a drag.
struct FakeMouse<'a>(&'a Fake, MouseButton);

impl Mouse for FakeMouse<'_> {
    fn go_to(&self, at: Point) -> Result<()> {
        self.0.input(format!("go {},{}", at.0, at.1))
    }
    fn press(&self, at: Point) -> Result<()> {
        self.0.input(format!("down {:?} {},{}", self.1, at.0, at.1))
    }
    fn drag_to(&self, at: Point) -> Result<()> {
        self.0.input(format!("to {},{}", at.0, at.1))
    }
    fn release(&self, at: Point) -> Result<()> {
        self.0.input(format!("up {:?} {},{}", self.1, at.0, at.1))
    }
}

/// The keyboard, key by key. The code of a key is its virtual key.
struct FakeBoard<'a>(&'a Fake);

impl Keyboard for FakeBoard<'_> {
    type Key = Key;
    fn is_down(&self, key: Key) -> bool {
        self.0.state().persons_keys.contains(&key.vk)
    }
    fn press(&self, key: Key) -> Result<()> {
        self.0.hub.guard.forget_key(key.vk as u8);
        self.0.input(format!("down key{}", key.vk))
    }
    fn release(&self, key: Key) -> Result<()> {
        self.0.input(format!("up key{}", key.vk))
    }
    fn persons(&self, key: Key) -> bool {
        self.0.hub.guard.persons_key(key.vk as u8)
    }
}

impl System for Fake {
    fn caps(&self) -> Caps {
        self.state().caps
    }

    fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        self.answered();
        let mut s = self.state();
        s.arrive();
        let list = match &s.list_error {
            Some(e) => Err(e.clone()),
            None => Ok(s.desk.silent.as_ref().unwrap_or(&s.windows).clone()),
        };
        drop(s);
        self.moment(desk::When::Listed);
        list
    }

    fn read_window(&self, id: u64, _deadline: Duration) -> Result<ReadOut> {
        let takes = self.state().desk.read_takes;
        std::thread::sleep(takes);
        self.answered();
        let mut s = self.state();
        s.reads += 1;
        if std::mem::take(&mut s.person_at_read) {
            self.hub.guard.note_user_input();
        }
        let in_a_step = !s.ops.is_empty();
        if let Some(info) = s.up_at_read.take_if(|_| in_a_step) {
            s.windows.insert(0, info);
        }
        if let Some(e) = &s.read_error {
            return Err(e.clone());
        }
        let Some(nodes) = s.trees.get(&id) else {
            return Err(Error::os("no such object"));
        };
        let handles = s.paths[&id]
            .iter()
            .map(|p| Handle::new(BUS, p.as_str()))
            .collect();
        Ok(s.desk.told(ReadOut {
            nodes: nodes.clone(),
            handles,
            truncated: s.desk.cut,
            unread: s.desk.unread.clone(),
            default_off: s.default_button.is_some_and(|name| {
                let is_it = |n: &&RawNode| n.name == name;
                nodes.iter().find(is_it).is_some_and(|n| !n.enabled)
            }),
            ms: 1.0,
        }))
    }

    fn element_op(&self, handle: &Handle, op: &ElementOp) -> Result<()> {
        let mut s = self.state();
        s.ops.push((handle.path.clone(), op.clone()));
        if *op == ElementOp::IntoView {
            for (shown, moved, rect) in s.into_view.clone() {
                if handle.path.ends_with(&format!("/{shown}")) {
                    s.node_mut(1, moved).rect = rect;
                }
            }
        }
        if *op == ElementOp::Focus {
            s.focus = Some(handle.path.clone());
        }
        (self.on_op)(&mut s, &handle.path, op)
    }

    fn element_rect(&self, window: u64, handle: &Handle) -> Result<Rect> {
        self.answered();
        let mut s = self.state();
        match s.up_at_place.take() {
            Some((1, info)) => {
                s.windows.insert(0, info);
                self.hub.windows_dirty();
            }
            Some((n, info)) => s.up_at_place = Some((n - 1, info)),
            None => {}
        }
        if s.desk.unplaced.contains(&handle.path) {
            return Err(Error::refused("nobody tells where it is"));
        }
        let at = s
            .paths
            .get(&window)
            .and_then(|p| p.iter().position(|p| *p == handle.path))
            .ok_or_else(|| Error::os("no such object"))?;
        Ok(s.trees[&window][at].rect)
    }

    fn reaches(&self, _window: u64, handle: &Handle, _x: i32, _y: i32) -> Result<()> {
        self.answered();
        self.says_it_is_there(handle)
    }

    fn focus_is_password(&self) -> Option<bool> {
        self.up_at_question();
        self.answered();
        self.state().focus_password
    }

    fn activate(&self, id: u64) -> Result<()> {
        let mut s = self.state();
        // The window manager does it, without XTEST.
        if !s.caps.look {
            let kind = crate::session::SessionKind::Wayland;
            return Err(Error::unsupported(crate::session::no_front_reason(kind)));
        }
        s.inputs.push(format!("activate {id}"));
        for w in &mut s.windows {
            w.focused = w.id == id;
        }
        // The list goes from front to back.
        s.windows.sort_by_key(|w| w.id != id);
        s.come_back(id);
        drop(s);
        self.hub.windows_dirty();
        Ok(())
    }

    fn why_no_input(&self) -> String {
        crate::session::no_input_reason(crate::session::SessionKind::Wayland).to_string()
    }

    fn under(&self, x: i32, y: i32, list: &[WindowInfo]) -> Result<Under> {
        self.answered();
        self.what_is_at(x, y, list)
    }

    fn click(&self, (x, y): Point, button: MouseButton, count: u8, with: &[Key]) -> Sent {
        let plan = plan::click_plan(x, y, button, count)?;
        plan::click_with(&FakeBoard(self), with, || {
            self.go_through(&plan, Unit::Clicks)?;
            Ok(self.input(format!("click {x},{y} {button:?} x{count}"))?)
        })
    }

    fn hover(&self, at: Point, beside: Point) -> Sent {
        self.go_through(&plan::hover_plan(at, beside)?, Unit::Moves)?;
        self.input(format!(
            "hover {},{} from {},{}",
            at.0, at.1, beside.0, beside.1
        ))?;
        Ok(())
    }

    fn button_down(&self) -> Result<bool> {
        Ok(self.state().button_before)
    }

    fn drag(
        &self,
        way: &Way,
        button: MouseButton,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
        begins: &dyn Fn() -> Result<()>,
        lands: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Cut> {
        let mouse = FakeMouse(self, button);
        let time = RealTime::new();
        held::drag(&mouse, way, &time, clear, bounds, begins, lands)
    }

    fn hold(
        &self,
        keys: &[Key],
        time: Duration,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
        begins: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Cut> {
        let clock = RealTime::new();
        held::hold(&FakeBoard(self), keys, time, &clock, clear, bounds, begins)
    }

    fn scroll(&self, x: i32, y: i32, dx: i32, dy: i32) -> Sent {
        self.go_through(&plan::scroll_plan(x, y, dx, dy)?, Unit::Notches)?;
        self.state()
            .inputs
            .push(format!("scroll {x},{y} {dx},{dy}"));
        Ok(())
    }

    fn type_text(&self, text: &str) -> Sent {
        let plan = plan::text_plan(text, &plan::tests::us_keymap(), KeyState::default());
        if let Ok(plan) = plan {
            self.go_through(&plan, Unit::Characters)?;
        }
        self.state()
            .inputs
            .push(format!("type {} chars", text.chars().count()));
        Ok(())
    }

    fn press(&self, keys: &[Key]) -> Sent {
        let plan = plan::chord_plan(keys, &plan::tests::us_keymap(), KeyState::default());
        if let Ok(plan) = plan {
            self.go_through(&plan, Unit::Keys)?;
        }
        self.state()
            .inputs
            .push(format!("press {} keys", keys.len()));
        let mut s = self.state();
        let paste = crate::parse_chord("ctrl+v")?;
        if let (true, false, Some(path)) = (keys == paste, s.paste_ignored, s.focus.clone()) {
            let taken = self.clipboard.now().text;
            if let Some(field) = s.at_path(&path) {
                let value = field.value.get_or_insert_with(String::new);
                value.push_str(&taken);
            }
        }
        Ok(())
    }

    fn screen(&self) -> Result<Rect> {
        if !self.state().caps.look {
            return Err(Error::unsupported(crate::session::no_look_reason(
                crate::session::SessionKind::Wayland,
                None,
            )));
        }
        Ok(Rect::new(0, 0, 800, 600))
    }

    fn capture(&self, rect: Rect) -> Result<Vec<u8>> {
        Ok([0x20, 0x40, 0x80].repeat(rect.w as usize * rect.h as usize))
    }

    fn no_desk(&self) -> Option<crate::session::SessionKind> {
        self.without_desk()
    }

    fn displays(&self) -> Result<Vec<Display>> {
        self.answered();
        self.monitors()
    }

    fn place_is_a_guess(&self, id: u64) -> bool {
        self.state().desk.guessed.contains(&id)
    }

    fn place(&self, id: u64) -> Result<Place> {
        self.place_of(id)
    }

    fn arrange(&self, id: u64, to: &Arrange) -> Result<()> {
        self.rearrange(id, to)
    }

    fn on_other_desktop(&self, id: u64) -> bool {
        self.state().desk.elsewhere.contains(&id)
    }

    fn in_front(&self) -> u32 {
        let mut s = self.state();
        s.desk.looks += 1;
        s.desk.front
    }

    fn is_silent(&self, _id: u64) -> bool {
        self.state().desk.silent.is_some()
    }

    fn opens_menu(&self, item: &Handle) -> Result<bool> {
        self.is_submenu(item)
    }

    fn shortcuts(&self, item: &Handle) -> Result<String> {
        self.keys_of(item)
    }

    fn menu_op(&self, item: &Handle, op: MenuOp, now: &dyn Fn() -> Result<()>) -> Result<()> {
        self.run_item(item, op, now)
    }

    fn pressed_by_key(&self, _item: &Handle) -> Result<bool> {
        self.moment(desk::When::HowPressed);
        Ok(self.state().desk.by_key)
    }

    fn choose(&self, item: &Handle, now: &dyn Fn() -> Result<()>) -> Result<()> {
        self.choose_item(item, now)
    }

    fn shows(&self, item: &Handle) -> Result<bool> {
        self.item_shows(item)
    }

    fn menu_key(&self, keys: &[Key], now: &dyn Fn() -> Result<()>) -> Result<()> {
        self.key_in_menu(keys, now)
    }

    fn is_checked(&self, item: &Handle, name: &str) -> Result<bool> {
        self.state().is_checked(&item.path, name)
    }

    fn open(&self, target: &str) -> Result<()> {
        let mut s = self.state();
        s.opened.push(target.to_string());
        if let Some(w) = s.open_brings.take() {
            s.windows.push(w);
            drop(s);
            self.hub.windows_dirty();
        }
        Ok(())
    }

    fn track(&self, id: u64) {
        self.state().tracked.push(id);
    }

    fn untrack(&self, id: u64) {
        self.state().tracked.retain(|w| *w != id);
    }

    fn focused(&self, window: u64) -> Option<Handle> {
        let focus = self.state().focus.clone()?;
        let here = focus.starts_with(&format!("/w{window}/"));
        here.then(|| Handle::new(BUS, focus))
    }

    fn has_focus(&self, handle: &Handle) -> bool {
        self.state().focus.as_ref() == Some(&handle.path)
    }

    /// An element whose name goes on after a slash is a part of the other one.
    fn parent(&self, handle: &Handle) -> Option<Handle> {
        let (parent, _) = handle.path.rsplit_once('/')?;
        Some(Handle::new(BUS, parent))
    }

    fn hides_text(&self, handle: &Handle) -> Option<bool> {
        self.up_at_question();
        let mut s = self.state();
        if s.role_unknown {
            return None;
        }
        s.at_path(&handle.path).map(|node| node.password)
    }

    fn field_text(&self, handle: &Handle) -> Option<String> {
        if self.state().text_hidden || self.hides_text(handle) != Some(false) {
            return None;
        }
        let mut s = self.state();
        let node = s.at_path(&handle.path)?;
        Some(node.value.clone().unwrap_or_default())
    }

    fn answers(&self, _handle: &Handle) -> bool {
        true
    }

    fn clipboard(&self) -> &dyn Clipboard {
        self
    }

    fn clipboard_mark(&self) -> Result<u64> {
        Ok(self.clipboard.count())
    }

    fn clipboard_text(&self, mark: u64) -> Result<String> {
        assert_eq!(mark, self.clipboard.count());
        Ok(self.clipboard.now().text)
    }

    fn programs(&self) -> Result<Vec<Program>> {
        Ok(self.state().programs.clone())
    }

    fn open_program(&self, program: &Program, ready: &dyn Fn() -> Result<()>) -> Result<()> {
        self.meanwhile();
        ready()?;
        self.open(&program.id)
    }

    fn keeps_clipboard(&self) -> bool {
        self.state().keeps_clipboard
    }
}

impl Clipboard for Fake {
    fn lend(&self, text: &str) -> Result<Box<dyn Lent + '_>> {
        let loan = self.clipboard.lend(text)?;
        self.meanwhile();
        Ok(loan)
    }
}

fn see_all() -> SeeOptions {
    SeeOptions {
        scope: Scope::All,
        max: 0,
        offscreen: true,
    }
}

/// The ref of the element with this name in the focused window.
fn ref_of(d: &LinuxDesktop, name: &str) -> String {
    let snap = d.see(&WindowSel::Focused, &see_all()).unwrap();
    snap.elements
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no element named {name}"))
        .r
        .clone()
}

fn editor() -> Arc<Fake> {
    let fake = Fake::new(
        full(),
        Box::new(|s, path, op| {
            match (path, op) {
                // Pressing Save changes the status text.
                ("/w1/Save", ElementOp::Invoke) => {
                    s.node_mut(1, "Ready").value = Some("Saved".into())
                }
                ("/w1/Name", ElementOp::Set(text)) => {
                    s.node_mut(1, "Name").value = Some(text.clone())
                }
                ("/w1/Item", ElementOp::Select) => s.node_mut(1, "Item").selected = Some(true),
                _ => {}
            }
            Ok(())
        }),
    );
    fake.add(
        window(1, "Notes", true),
        vec![
            RawNode {
                can_invoke: true,
                ..node(CT_BUTTON, "Save", 1)
            },
            RawNode {
                can_set: true,
                value: Some(String::new()),
                ..node(CT_EDIT, "Name", 1)
            },
            RawNode {
                can_set: true,
                password: true,
                ..node(CT_EDIT, "Secret", 1)
            },
            RawNode {
                can_select: true,
                can_invoke: true,
                selected: Some(false),
                ..node(CT_LISTITEM, "Item", 1)
            },
            RawNode {
                rect: Rect::new(100, 100, 50, 20),
                ..node(CT_TEXT, "Plain", 1)
            },
            RawNode {
                value: Some("idle".into()),
                ..node(CT_TEXT, "Ready", 1)
            },
        ],
    );
    fake
}

#[test]
fn see_hands_out_refs_and_tracks_the_window() {
    let fake = editor();
    let d = fake.desktop();
    let snap = d.see(&WindowSel::Focused, &see_all()).unwrap();
    assert_eq!(snap.window.id, 1);
    assert_eq!(snap.total, 7);
    assert!(snap.has_tree);
    assert_eq!(snap.elements[0].role, "window");
    let save = snap.elements.iter().find(|e| e.name == "Save").unwrap();
    assert_eq!(
        (save.role.as_str(), save.actions.as_slice()),
        ("button", &["invoke".to_string()][..])
    );
    assert!(save.r.starts_with('e'));
    // The same element keeps its ref on the next read.
    assert_eq!(ref_of(&d, "Save"), save.r);

    let status = d.status();
    assert_eq!(status.platform, "linux");
    assert_eq!(status.state, RunState::Ready);
    assert_eq!(status.tracked_windows, 1);
    assert_eq!(
        status.capabilities,
        ["see", "find", "act", "wait", "look", "timeline", "events", "guard", "stop_key"]
    );
    assert_eq!(fake.state().tracked, vec![1]);
}

#[test]
fn a_wayland_session_leaves_out_what_it_cannot_do() {
    let fake = Fake::quiet(wayland());
    fake.add(window(1, "Notes", true), vec![]);
    let d = fake.desktop();
    assert_eq!(
        d.status().capabilities,
        ["see", "find", "act", "wait", "timeline", "events"]
    );
}

#[test]
fn invoke_takes_the_accessibility_route_and_is_confirmed() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let out = d.act(
        &[Step::Invoke {
            target: save.clone(),
        }],
        true,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].effect, Effect::Confirmed, "{:?}", out[0]);
    assert_eq!(out[0].route, "pattern");
    assert_eq!(out[0].step, format!("invoke {save}"));
    assert!(out[0].changes.iter().any(|c| matches!(&c.kind, ChangeKind::ElementChanged { field, to, .. } if field == "value" && to == "Saved")));
    assert_eq!(
        fake.state().ops,
        vec![("/w1/Save".to_string(), ElementOp::Invoke)]
    );
    assert!(
        fake.state().inputs.is_empty(),
        "no real input for an accessibility action"
    );
}

#[test]
fn an_action_with_no_effect_reports_no_change() {
    let fake = editor();
    let d = fake.desktop();
    let item = ref_of(&d, "Plain");
    // "Plain" has no invoke action at all.
    let out = d.act(&[Step::Invoke { target: item }], true);
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );

    // Selecting twice: the second time nothing changes.
    let item = ref_of(&d, "Item");
    assert_eq!(
        d.act(
            &[Step::Select {
                target: item.clone()
            }],
            true
        )[0]
        .effect,
        Effect::Confirmed
    );
    assert_eq!(
        d.act(&[Step::Select { target: item }], true)[0].effect,
        Effect::NoChange
    );
}

#[test]
fn a_click_on_a_ref_is_the_mouse_whatever_the_element_offers() {
    let fake = editor();
    let d = fake.desktop();
    // "Item" can be selected; a click still goes out as a click.
    let item = ref_of(&d, "Item");
    let out = d.act(
        &[Step::Click {
            target: Target::Ref(item),
            button: MouseButton::Left,
            count: 1,
            with: String::new(),
        }],
        true,
    );
    assert_eq!((out[0].route.as_str(), out[0].error), ("input", None));
    let s = fake.state();
    assert_eq!(s.inputs, ["activate 1", "click 60,35 Left x1"]);
    assert_eq!(s.ops, [("/w1/Item".to_string(), ElementOp::IntoView)]);
}

#[test]
fn real_input_aims_at_the_centre_of_the_element() {
    let fake = editor();
    let d = fake.desktop();
    let plain = ref_of(&d, "Plain");
    let out = d.act(
        &[Step::Click {
            target: Target::Ref(plain),
            button: MouseButton::Right,
            count: 2,
            with: String::new(),
        }],
        true,
    );
    assert_eq!(out[0].route, "input", "{:?}", out[0]);
    assert_eq!(out[0].effect, Effect::NoChange);
    let s = fake.state();
    assert_eq!(
        s.inputs,
        vec![
            "activate 1".to_string(),
            "click 125,110 Right x2".to_string()
        ]
    );
    // The element was asked to scroll into view first.
    assert_eq!(s.ops, vec![("/w1/Plain".to_string(), ElementOp::IntoView)]);
}

#[test]
fn keys_text_and_wheel_go_out_as_input() {
    let fake = editor();
    fake.state().focus_password = Some(false);
    let d = fake.desktop();
    let name = ref_of(&d, "Name");
    let out = d.act(
        &[
            Step::Key {
                chord: "ctrl+s".into(),
            },
            Step::Type {
                text: "hello".into(),
                into: Some(name),
            },
            Step::Type {
                text: "more".into(),
                into: None,
            },
            Step::Scroll {
                target: Target::Point { x: 30, y: 30 },
                dx: 0,
                dy: 2,
            },
        ],
        false,
    );
    assert!(out.iter().all(|r| r.route == "input"), "{out:?}");
    assert_eq!(out[1].step.split(" into ").next(), Some("type \"hello\""));
    assert_eq!(out[2].step, "type \"more\"");
    let s = fake.state();
    assert_eq!(
        s.inputs,
        vec![
            "press 2 keys",
            "activate 1",
            "type 5 chars",
            "type 4 chars",
            "scroll 30,30 0,2"
        ]
    );
    assert!(s.ops.contains(&("/w1/Name".to_string(), ElementOp::Focus)));
}

#[test]
fn a_bad_chord_is_refused_before_anything_is_sent() {
    let fake = editor();
    let d = fake.desktop();
    let out = d.act(
        &[Step::Key {
            chord: "ctrl+nosuchkey".into(),
        }],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );
    assert!(fake.state().inputs.is_empty());
}

#[test]
fn on_wayland_real_input_is_unsupported_and_names_the_portal() {
    let fake = Fake::new(
        wayland(),
        Box::new(|s, path, op| {
            if (path, op) == ("/w1/Save", &ElementOp::Invoke) {
                s.node_mut(1, "Ready").value = Some("Saved".into());
            }
            Ok(())
        }),
    );
    fake.add(
        window(1, "Notes", true),
        vec![
            RawNode {
                can_invoke: true,
                ..node(CT_BUTTON, "Save", 1)
            },
            node(CT_TEXT, "Plain", 1),
            node(CT_TEXT, "Ready", 1),
        ],
    );
    let d = fake.desktop();
    let plain = ref_of(&d, "Plain");
    let save = ref_of(&d, "Save");
    let out = d.act(
        &[
            Step::Click {
                target: Target::Point { x: 5, y: 5 },
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            },
            Step::Click {
                target: Target::Ref(plain.clone()),
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            },
            Step::Type {
                text: "hi".into(),
                into: None,
            },
            Step::Type {
                text: "hi".into(),
                into: Some(plain.clone()),
            },
            Step::Key {
                chord: "enter".into(),
            },
            Step::Scroll {
                target: Target::Ref(plain),
                dx: 0,
                dy: 1,
            },
            Step::Focus {
                window: WindowSel::Id(1),
            },
            Step::Hover { target: at(5, 5) },
            drag(at(5, 5), at(50, 50)),
            hold("ctrl+a", 50),
            // Its own action cannot stand in for a click with a modifier.
            click_with(Target::Ref(save.clone()), "ctrl"),
            // The accessibility routes still work.
            Step::Invoke {
                target: save.clone(),
            },
            Step::Click {
                target: Target::Ref(save),
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            },
        ],
        false,
    );
    for r in &out[..11] {
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Unsupported)),
            "{r:?}"
        );
        assert_eq!(r.route, "none");
        // No portal brings a window to the front.
        let says = if r.step.starts_with("focus ") {
            ["its own window", "not used"]
        } else {
            ["portal", "not built"]
        };
        assert!(says.iter().all(|part| r.detail.contains(part)), "{r:?}");
    }
    assert_eq!(
        (out[11].effect, out[11].route.as_str()),
        (Effect::Confirmed, "pattern")
    );
    assert_eq!(out[12].route, "pattern");
    assert!(fake.state().inputs.is_empty());
}

#[test]
fn a_set_is_judged_by_its_own_control_not_by_what_else_changed() {
    // The list ignores the text, and a price changes in the meantime.
    let fake = Fake::new(
        full(),
        Box::new(|s, _, _| {
            s.node_mut(1, "Price").value = Some("2".into());
            Ok(())
        }),
    );
    fake.add(
        window(1, "Shop", true),
        vec![
            RawNode {
                can_set: true,
                value: Some("Small".into()),
                ..node(CT_COMBOBOX, "Size", 1)
            },
            RawNode {
                value: Some("1".into()),
                ..node(CT_TEXT, "Price", 1)
            },
        ],
    );
    let d = fake.desktop();
    let out = d.act(
        &[Step::Set {
            target: ref_of(&d, "Size"),
            text: "Large".into(),
        }],
        true,
    );
    assert!(!out[0].changes.is_empty(), "the price changed: {out:?}");
    assert_eq!(out[0].effect, Effect::NoChange);
    assert_eq!(
        out[0].detail,
        "the value is still \"Small\"; expand it and select an item, or click it and type"
    );
}

#[test]
fn text_for_a_password_field_never_shows_in_a_result() {
    let fake = editor();
    let d = fake.desktop();
    let secret = ref_of(&d, "Secret");
    let name = ref_of(&d, "Name");
    let out = d.act(
        &[
            Step::Set {
                target: secret.clone(),
                text: "hunter2".into(),
            },
            Step::Type {
                text: "hunter2".into(),
                into: Some(secret.clone()),
            },
            // Nobody can say what has focus: the text is hidden to be safe.
            Step::Type {
                text: "hunter2".into(),
                into: None,
            },
            Step::Set {
                target: name.clone(),
                text: "Ada".into(),
            },
        ],
        false,
    );
    assert_eq!(out[0].step, format!("set {secret} <7 chars>"));
    assert_eq!(out[1].step, format!("type <7 chars> into {secret}"));
    assert_eq!(out[2].step, "type <7 chars>");
    assert_eq!(out[3].step, format!("set {name} \"Ada\""));
    // A password's value is not read, so the effect cannot be seen.
    assert_eq!(out[0].effect, Effect::Unverified);
    assert_eq!(out[3].effect, Effect::Confirmed);
    assert!(!format!("{out:?}").contains("hunter2"));
    // The model never held a value for it either.
    let snap = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let field = snap.elements.iter().find(|e| e.name == "Secret").unwrap();
    assert!(field.password);
    assert_eq!(field.value, None);
}

/// A dialog whose Save button is disabled, as the one of a GTK 3 file
/// chooser is until a moment after the name was put in. A press that
/// reaches the button while it is disabled is answered and does nothing,
/// which is what GTK 3 does.
fn save_dialog() -> Arc<Fake> {
    let fake = Fake::new(
        full(),
        Box::new(|s, path, op| {
            let pressed = *op == ElementOp::Invoke && s.at_path(path).is_some_and(|n| n.enabled);
            if pressed {
                s.node_mut(1, "Ready").value = Some("Saved".into());
            }
            Ok(())
        }),
    );
    fake.add(
        window(1, "Save As", true),
        vec![
            RawNode {
                can_invoke: true,
                enabled: false,
                ..node(CT_BUTTON, "Save", 1)
            },
            RawNode {
                value: Some("idle".into()),
                ..node(CT_TEXT, "Ready", 1)
            },
        ],
    );
    fake
}

/// Come back once the engine has read a window twice more: by then a press
/// that waits for a disabled control is in that wait, whatever the speed of
/// the machine, because it reads the window again and again.
fn until_two_more_reads(fake: &Fake) {
    let before = fake.state().reads;
    let until = Instant::now() + ENABLE_WAIT * 5;
    while fake.state().reads < before + 2 {
        assert!(Instant::now() < until, "the step did not read again");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_press_waits_for_a_control_that_the_app_is_about_to_enable() {
    let fake = save_dialog();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let app = Arc::clone(&fake);
    let enables = std::thread::spawn(move || {
        until_two_more_reads(&app);
        app.state().node_mut(1, "Save").enabled = true;
        app.hub.mark(1);
    });
    let out = d.act(&[Step::Invoke { target: save }], true);
    enables.join().unwrap();
    assert_eq!(
        fake.state().node_mut(1, "Ready").value.as_deref(),
        Some("Saved"),
        "the press came while the button was disabled: {:?}",
        out[0]
    );
    assert_eq!(out[0].effect, Effect::Confirmed, "{:?}", out[0]);
    assert!(out[0].changes.iter().any(|c| matches!(&c.kind, ChangeKind::ElementChanged { field, to, .. } if field == "value" && to == "Saved")));
}

#[test]
fn a_control_that_stays_disabled_is_pressed_as_before_after_the_wait() {
    let fake = save_dialog();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let started = Instant::now();
    let out = d.act(&[Step::Invoke { target: save }], true);
    assert!(started.elapsed() >= ENABLE_WAIT, "{:?}", started.elapsed());
    assert_eq!(out[0].effect, Effect::NoChange, "{:?}", out[0]);
    assert_eq!(
        fake.state().ops,
        vec![("/w1/Save".to_string(), ElementOp::Invoke)]
    );
}

#[test]
fn a_stop_during_the_wait_for_a_disabled_control_sends_no_press() {
    let fake = save_dialog();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let person = Arc::clone(&fake);
    let stops = std::thread::spawn(move || {
        until_two_more_reads(&person);
        person.hub.guard.stop("the person said stop");
        let reads = person.state().reads;
        reads
    });
    let out = d.act(&[Step::Invoke { target: save }], true);
    let at_the_stop = stops.join().unwrap();
    // A wait that went on to its end would read some twenty times more.
    let after = fake.state().reads - at_the_stop;
    assert!(after <= 5, "{after} more reads after the stop");
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Stopped)),
        "{:?}",
        out[0]
    );
    assert!(fake.state().ops.is_empty());
}

/// The wait can last a second. What the ref stood for when the step began is
/// what the agent named, so nothing is pressed when that is another control by
/// then, or gone.
#[test]
fn a_control_that_changes_during_the_wait_for_it_is_not_pressed() {
    type Change = fn(&mut State);
    let renamed: Change = |s| {
        let save = s.node_mut(1, "Save");
        save.enabled = true;
        save.name = "Send".into();
    };
    let still_disabled: Change = |s| s.node_mut(1, "Save").name = "Send".into();
    let another_role: Change = |s| {
        let save = s.node_mut(1, "Save");
        save.enabled = true;
        save.control_type = CT_LISTITEM;
    };
    let gone: Change = |s| {
        let at = s.trees[&1].iter().position(|n| n.name == "Save").unwrap();
        s.trees.get_mut(&1).unwrap().remove(at);
        s.paths.get_mut(&1).unwrap().remove(at);
    };
    // Another button takes the place of the first one in the window.
    let replaced: Change = |s| {
        let at = s.trees[&1].iter().position(|n| n.name == "Save").unwrap();
        let send = RawNode {
            can_invoke: true,
            ..node(CT_BUTTON, "Send", 1)
        };
        s.trees.get_mut(&1).unwrap()[at] = send;
        s.paths.get_mut(&1).unwrap()[at] = "/w1/Send".into();
    };
    let moved: Change = |s| {
        let save = s.node_mut(1, "Save");
        save.enabled = true;
        save.rect.y += 40;
    };
    for (what, change) in [
        ("moved in its window", moved),
        ("renamed", renamed),
        ("renamed, still disabled", still_disabled),
        ("another role", another_role),
        ("gone", gone),
        ("replaced", replaced),
    ] {
        let fake = save_dialog();
        let d = fake.desktop();
        let save = ref_of(&d, "Save");
        let app = Arc::clone(&fake);
        let changes = std::thread::spawn(move || {
            until_two_more_reads(&app);
            change(&mut app.state());
            app.hub.mark(1);
        });
        let out = d.act(&[Step::Invoke { target: save }], true);
        changes.join().unwrap();
        assert_eq!(out[0].error, Some(ErrorCode::StaleRef), "{what}: {out:?}");
        assert!(fake.state().ops.is_empty(), "{what}: {out:?}");
    }
}

/// Whoever says what a step may press sees the control as it is after the
/// wait, and is asked one time.
#[test]
fn the_bounds_are_asked_after_the_wait_for_a_disabled_control() {
    struct Sees(Arc<Fake>, Mutex<Vec<bool>>);
    impl Bounds for Sees {
        fn points(&self, _: &[(i32, i32)]) -> Result<()> {
            panic!("an invoke goes to no point")
        }
        fn keyboard(&self) -> Result<()> {
            panic!("an invoke presses no key")
        }
        fn step(&self, _: &Step) -> Result<()> {
            let enabled = self.0.state().node_mut(1, "Save").enabled;
            self.1.lock().unwrap().push(enabled);
            Err(Error::refused("not that one"))
        }
    }
    let fake = save_dialog();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let app = Arc::clone(&fake);
    let enables = std::thread::spawn(move || {
        until_two_more_reads(&app);
        app.state().node_mut(1, "Save").enabled = true;
        app.hub.mark(1);
    });
    let sees = Sees(Arc::clone(&fake), Mutex::new(Vec::new()));
    let r = d.act_within(&Step::Invoke { target: save }, &sees).unwrap();
    enables.join().unwrap();
    assert_eq!(*sees.1.lock().unwrap(), [true], "{r:?}");
    assert_eq!(r.error, Some(ErrorCode::Refused), "{r:?}");
    assert!(fake.state().ops.is_empty(), "{r:?}");
}

/// A window that is dragged takes its controls along: nothing in it moved.
#[test]
fn a_control_that_moves_with_its_window_during_the_wait_is_pressed() {
    let fake = save_dialog();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let app = Arc::clone(&fake);
    let moves = std::thread::spawn(move || {
        until_two_more_reads(&app);
        let mut s = app.state();
        s.node_mut(1, "Save").enabled = true;
        s.windows[0].rect.x += 30;
        for node in s.trees.get_mut(&1).unwrap() {
            node.rect.x += 30;
        }
        drop(s);
        app.hub.mark(1);
    });
    let out = d.act(&[Step::Invoke { target: save }], true);
    moves.join().unwrap();
    assert_eq!(out[0].effect, Effect::Confirmed, "{:?}", out[0]);
}

/// Says yes to every step, and something happens while it is asked.
struct Meantime<F: Fn() + Sync>(F);

impl<F: Fn() + Sync> Bounds for Meantime<F> {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        (self.0)();
        Ok(())
    }
    fn keyboard(&self) -> Result<()> {
        (self.0)();
        Ok(())
    }
    fn step(&self, _: &Step) -> Result<()> {
        (self.0)();
        Ok(())
    }
}

/// The app limit and the question can take a while, so the stop is looked at
/// after them too.
#[test]
fn a_stop_while_the_bounds_are_asked_after_a_wait_sends_nothing() {
    let invoke = |d: &LinuxDesktop| Step::Invoke {
        target: ref_of(d, "Save"),
    };
    let enter = |_: &LinuxDesktop| Step::Key {
        chord: "enter".into(),
    };
    type Make = fn(&LinuxDesktop) -> Step;
    for make in [invoke as Make, enter as Make] {
        let fake = save_dialog();
        fake.state().default_button = Some("Save");
        let d = fake.desktop();
        let step = make(&d);
        let stops = Meantime(|| fake.hub.guard.stop("the person said stop"));
        let r = d.act_within(&step, &stops).unwrap();
        assert_eq!(r.error, Some(ErrorCode::Stopped), "{r:?}");
        assert!(fake.state().ops.is_empty(), "{r:?}");
        assert!(fake.state().inputs.is_empty(), "{r:?}");
    }
}

/// A dialog whose default button is disabled, and what happens to it once
/// Enter waits for that button.
fn enter_in_a_dialog(
    chord: &str,
    then: impl Fn(&Fake) + Send + 'static,
    bounds: &dyn Bounds,
) -> (Arc<Fake>, StepResult, Duration) {
    let fake = save_dialog();
    fake.state().default_button = Some("Save");
    let d = fake.desktop();
    d.see(&WindowSel::Focused, &see_all()).unwrap();
    let app = Arc::clone(&fake);
    let changes = std::thread::spawn(move || {
        until_two_more_reads(&app);
        then(&app);
    });
    let started = Instant::now();
    let step = Step::Key {
        chord: chord.into(),
    };
    let r = d.act_within(&step, bounds).unwrap();
    let took = started.elapsed();
    changes.join().unwrap();
    (fake, r, took)
}

fn enables_save(fake: &Fake) {
    fake.state().node_mut(1, "Save").enabled = true;
    fake.hub.mark(1);
}

#[test]
fn enter_waits_for_the_default_button_and_the_bounds_are_asked_after_that() {
    struct Sees(Mutex<Vec<&'static str>>);
    impl Bounds for Sees {
        fn points(&self, _: &[(i32, i32)]) -> Result<()> {
            panic!("a key goes to no point")
        }
        fn keyboard(&self) -> Result<()> {
            self.0.lock().unwrap().push("keyboard");
            Ok(())
        }
        fn step(&self, _: &Step) -> Result<()> {
            panic!("a key presses no control itself")
        }
    }
    let sees = Arc::new(Sees(Mutex::new(Vec::new())));
    let marks = Arc::clone(&sees);
    let enables = move |fake: &Fake| {
        assert!(fake.state().inputs.is_empty(), "Enter did not wait");
        marks.0.lock().unwrap().push("enabled");
        enables_save(fake);
    };
    let (fake, r, _) = enter_in_a_dialog("enter", enables, &*sees);
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(fake.state().inputs, ["press 1 keys"]);
    let order = sees.0.lock().unwrap().clone();
    assert_eq!(order.first(), Some(&"enabled"), "{order:?}");
    assert_eq!(order.last(), Some(&"keyboard"), "{order:?}");
}

#[test]
fn enter_goes_out_after_the_wait_when_the_default_button_stays_disabled() {
    let (fake, r, took) = enter_in_a_dialog("enter", |_| (), &Meantime(|| ()));
    assert!(took >= ENABLE_WAIT, "{took:?}");
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(fake.state().inputs, ["press 1 keys"]);
}

#[test]
fn a_stop_the_person_or_another_window_during_the_wait_of_enter_sends_nothing() {
    type Then = fn(&Fake);
    let stop: Then = |f| f.hub.guard.stop("the person said stop");
    let person: Then = |f| f.hub.guard.note_user_input();
    let other: Then = |f| {
        f.state().windows[0].focused = false;
        f.state().windows.insert(0, window(2, "Other", true));
        f.hub.windows_dirty();
        enables_save(f);
    };
    for (what, then, code) in [
        ("stop", stop, ErrorCode::Stopped),
        ("person", person, ErrorCode::Paused),
        ("another window", other, ErrorCode::Refused),
    ] {
        let (fake, r, took) = enter_in_a_dialog("enter", then, &Meantime(|| ()));
        assert_eq!(r.error, Some(code), "{what}: {r:?}");
        assert!(fake.state().inputs.is_empty(), "{what}: {r:?}");
        assert!(took < ENABLE_WAIT, "{what}: {took:?}");
    }
}

#[test]
fn only_enter_alone_waits_and_only_for_a_default_button_that_is_disabled() {
    let time = |chord: &str, default: Option<&'static str>, enabled: bool| {
        let fake = save_dialog();
        fake.state().default_button = default;
        fake.state().node_mut(1, "Save").enabled = enabled;
        let d = fake.desktop();
        let started = Instant::now();
        let step = Step::Key {
            chord: chord.into(),
        };
        let out = d.act(&[step], true);
        assert_eq!(out[0].error, None, "{:?}", out[0]);
        started.elapsed()
    };
    let waits = time("enter", Some("Save"), false);
    assert!(waits >= ENABLE_WAIT, "{waits:?}");
    for (chord, default, enabled) in [
        ("escape", Some("Save"), false),
        ("ctrl+enter", Some("Save"), false),
        ("enter", None, false),
        ("enter", Some("Save"), true),
    ] {
        let took = time(chord, default, enabled);
        assert!(took < waits, "{chord} {default:?} {enabled}: {took:?}");
    }
}

#[test]
fn a_list_whose_rows_are_left_out_says_so_in_a_default_see() {
    let fake = Fake::new(full(), Box::new(|_, _, _| Ok(())));
    let list = node(CT_LIST, "Files", 1);
    let read = node(CT_LIST, "Places", 1);
    fake.add(window(1, "Open", true), vec![list, read]);
    let named = |d: &LinuxDesktop| {
        let see = d.see(&WindowSel::Focused, &SeeOptions::default()).unwrap();
        let lists = see.elements.iter().filter(|e| !e.states.is_empty());
        let told = lists.map(|e| format!("{} {}", e.name, e.states.join(" ")));
        told.collect::<Vec<_>>()
    };
    assert_eq!(named(&fake.desktop()), [""; 0]);
    let at = fake.state().trees[&1]
        .iter()
        .position(|n| n.name == "Files");
    for (unread, told) in [
        (Unread::All, "Files rows_not_read"),
        (Unread::Some, "Files more_rows_not_read"),
        (Unread::Contents, "Files contents_not_told"),
    ] {
        fake.state().desk.unread = vec![(at.unwrap(), unread)];
        assert_eq!(named(&fake.desktop()), [told]);
    }
}

/// A dialog that a button of a GTK 3 program opens can hold up its whole
/// accessibility side, and a key in that dialog can hang the program.
#[test]
fn a_press_after_which_such_a_program_tells_nothing_warns_of_the_keyboard() {
    for (held, goes_silent) in [(true, true), (true, false), (false, true)] {
        let fake = Fake::new(
            full(),
            Box::new(move |s, _, _| {
                if goes_silent {
                    s.desk.silent = Some(s.windows.clone());
                }
                Ok(())
            }),
        );
        let save = RawNode {
            can_invoke: true,
            ..node(CT_BUTTON, "Save", 1)
        };
        fake.add(window(1, "Notes", true), vec![save]);
        fake.state().desk.by_key = held;
        let d = fake.desktop();
        let target = ref_of(&d, "Save");
        let r = d.act(&[Step::Invoke { target }], true).remove(0);
        assert_eq!(r.error, None, "{r:?}");
        let warns = r.detail.contains("can hang the program");
        assert_eq!(warns, held && goes_silent, "{r:?}");
        assert!(r.detail.chars().count() <= 300, "it has to fit a reply");
    }
}

#[test]
fn stop_refuses_every_step_and_keeps_its_first_reason() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    d.stop("the person said stop");
    d.stop("again");
    let out = d.act(
        &[Step::Invoke { target: save }, Step::Wait { ms: 10 }],
        false,
    );
    for r in &out {
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Stopped))
        );
    }
    let status = d.status();
    assert_eq!(status.state, RunState::Stopped);
    assert_eq!(status.reason.as_deref(), Some("the person said stop"));
    assert!(fake.state().ops.is_empty());
}

#[test]
fn the_persons_own_input_pauses_input_steps_but_not_reading() {
    let fake = editor();
    let d = fake.desktop();
    fake.hub.guard.note_user_input();
    assert_eq!(d.status().state, RunState::Paused);
    assert!(d.see(&WindowSel::Focused, &see_all()).is_ok());
    let started = std::time::Instant::now();
    let out = d.act(
        &[Step::Key {
            chord: "enter".into(),
        }],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Paused))
    );
    assert!(
        started.elapsed() >= Duration::from_millis(2500),
        "the step waits a while for the person to finish"
    );
    assert!(fake.state().inputs.is_empty());
}

/// Also where there is no mouse to use: the control scrolls itself.
#[test]
fn a_control_that_scrolls_itself_waits_for_the_person() {
    for caps in [full(), wayland()] {
        let fake = Fake::quiet(caps);
        let bar = RawNode {
            can_scroll: true,
            ..node(CT_BUTTON, "Bar", 1)
        };
        fake.add(window(1, "Notes", true), vec![bar]);
        let d = fake.desktop();
        let scroll = Step::Scroll {
            target: Target::Ref(ref_of(&d, "Bar")),
            dx: 0,
            dy: 2,
        };
        let scrolls = || {
            let ops = &fake.state().ops;
            let scroll = |(_, op): &&(String, ElementOp)| *op == ElementOp::Scroll(0, 2);
            ops.iter().filter(scroll).count()
        };
        let r = one(&d, scroll.clone());
        assert_eq!((r.route.as_str(), r.error), ("pattern", None), "{r:?}");
        assert_eq!(scrolls(), 1);
        fake.hub.guard.note_user_input();
        let r = one(&d, scroll);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Paused)),
            "{r:?}"
        );
        assert_eq!(scrolls(), 1, "nothing was scrolled");
        assert!(fake.state().inputs.is_empty());
    }
}

/// What the app limit says right before a step acts, and what happens then.
struct LastLook<F>(F);

impl<F: Fn() -> Result<()> + Sync> Bounds for LastLook<F> {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        panic!("none of these steps is for a point")
    }

    fn keyboard(&self) -> Result<()> {
        panic!("none of these steps presses a key")
    }

    fn step(&self, _: &Step) -> Result<()> {
        (self.0)()
    }
}

/// The person can make the limit narrower while the step waits for them, stop
/// the engine, or be back at the mouse, for which scrolling waits.
#[test]
fn a_controls_own_action_asks_the_limit_and_for_a_stop_right_before_it_acts() {
    type Happens = fn(&Fake) -> Result<()>;
    let outside: Happens = |_| Err(Error::new(ErrorCode::OutOfScope, "that is outside"));
    let stops: Happens = |fake| {
        fake.hub.guard.stop("asked");
        Ok(())
    };
    let back: Happens = |fake| {
        fake.hub.guard.note_user_input();
        Ok(())
    };
    for (happens, scrolls, invokes) in [
        ((|_| Ok(())) as Happens, None, None),
        (
            outside,
            Some(ErrorCode::OutOfScope),
            Some(ErrorCode::OutOfScope),
        ),
        (stops, Some(ErrorCode::Stopped), Some(ErrorCode::Stopped)),
        (back, Some(ErrorCode::Paused), None),
    ] {
        for (scroll, error) in [(true, scrolls), (false, invokes)] {
            let fake = Fake::quiet(full());
            let bar = RawNode {
                can_scroll: true,
                can_invoke: true,
                ..node(CT_BUTTON, "Bar", 1)
            };
            fake.add(window(1, "Notes", true), vec![bar]);
            let d = fake.desktop();
            let target = ref_of(&d, "Bar");
            let step = if scroll {
                Step::Scroll {
                    target: Target::Ref(target),
                    dx: 0,
                    dy: 2,
                }
            } else {
                Step::Invoke { target }
            };
            let limit = LastLook(|| happens(&fake));
            let r = d.act_within(&step, &limit).unwrap();
            assert_eq!(r.error, error, "{r:?}");
            assert_eq!(r.effect == Effect::Refused, error.is_some(), "{r:?}");
            let acts = fake
                .state()
                .ops
                .iter()
                .any(|(_, op)| matches!(op, ElementOp::Scroll(..) | ElementOp::Invoke));
            assert_eq!(acts, error.is_none(), "{r:?}");
        }
    }
}

/// Keeps every step it is asked about, and says no to it when told to.
struct Asked {
    steps: Mutex<Vec<Step>>,
    says_no: bool,
}

impl Bounds for Asked {
    fn points(&self, _: &[(i32, i32)]) -> Result<()> {
        panic!("there is no mouse to use")
    }

    fn keyboard(&self) -> Result<()> {
        panic!("a click presses no key")
    }

    fn step(&self, step: &Step) -> Result<()> {
        self.steps.lock().unwrap().push(step.clone());
        if self.says_no {
            return Err(Error::refused("not that one"));
        }
        Ok(())
    }
}

/// Where there is no mouse to use, the control's own action stands in for a
/// click. The bounds are asked one time, about that action and not about the
/// click, and after a no nothing is done.
#[test]
fn a_click_without_a_mouse_asks_about_the_action_that_it_does() {
    let no_xtest = Caps {
        input: false,
        ..full()
    };
    for caps in [wayland(), no_xtest] {
        for (can_select, says_no) in [(false, false), (false, true), (true, false), (true, true)] {
            let fake = Fake::quiet(caps);
            let save = RawNode {
                can_invoke: true,
                can_select,
                ..node(CT_BUTTON, "Save", 1)
            };
            fake.add(window(1, "Notes", true), vec![save]);
            let d = fake.desktop();
            let target = ref_of(&d, "Save");
            let asked = Asked {
                steps: Mutex::new(Vec::new()),
                says_no,
            };
            let click = click_with(on(&target), "");
            let r = d.act_within(&click, &asked).unwrap();
            let (own, op) = if can_select {
                (Step::Select { target }, ElementOp::Select)
            } else {
                (Step::Invoke { target }, ElementOp::Invoke)
            };
            assert_eq!(*asked.steps.lock().unwrap(), [own], "{r:?}");
            assert_eq!(r.error, says_no.then_some(ErrorCode::Refused), "{r:?}");
            assert!(r.step.starts_with("click "), "{r:?}");
            let done = fake.state().ops.iter().filter(|(_, o)| *o == op).count();
            assert_eq!(done, usize::from(!says_no), "{r:?}");
            assert!(fake.state().inputs.is_empty());
        }
    }
}

/// To press the cell of a list is what a double click does. Where it cannot
/// be selected, nothing stands in for a click on it.
#[test]
fn a_click_without_a_mouse_does_not_press_a_cell() {
    let fake = Fake::quiet(wayland());
    let cell = RawNode {
        can_invoke: true,
        ..node(CT_DATAITEM, "letter.txt", 1)
    };
    fake.add(window(1, "Files", true), vec![cell]);
    let d = fake.desktop();
    let target = ref_of(&d, "letter.txt");
    let r = d.act(&[click_with(on(&target), "")], true).remove(0);
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Unsupported))
    );
    assert!(fake.state().ops.is_empty());
    let r = d.act(&[Step::Invoke { target }], true).remove(0);
    assert_eq!(r.error, None, "{r:?}");
}

#[test]
fn after_a_failed_step_the_rest_are_skipped_when_asked() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let out = d.act(
        &[
            Step::Invoke {
                target: "e9999".into(),
            },
            Step::Invoke {
                target: save.clone(),
            },
        ],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Failed, Some(ErrorCode::NotFound))
    );
    assert_eq!(out[1].effect, Effect::Skipped);
    let out = d.act(
        &[
            Step::Invoke {
                target: "nonsense".into(),
            },
            Step::Invoke { target: save },
        ],
        false,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );
    assert_eq!(out[1].effect, Effect::Confirmed);

    let many: Vec<Step> = (0..40).map(|_| Step::Wait { ms: 1 }).collect();
    let out = d.act(&many, false);
    assert!(out.iter().all(|r| r.error == Some(ErrorCode::Invalid)));
}

#[test]
fn a_ref_goes_stale_when_its_element_or_window_goes() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    {
        let mut s = fake.state();
        let at = s.trees[&1].iter().position(|n| n.name == "Save").unwrap();
        s.trees.get_mut(&1).unwrap().remove(at);
        s.paths.get_mut(&1).unwrap().remove(at);
    }
    fake.hub.mark(1);
    let _ = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let out = d.act(&[Step::Invoke { target: save }], true);
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Failed, Some(ErrorCode::StaleRef))
    );

    // The window closes: every ref of it is stale and the timeline says so.
    let name = ref_of(&d, "Name");
    let seq = d.status().seq;
    fake.state().windows.clear();
    fake.hub.windows_dirty();
    let waited = d
        .wait(
            seq,
            &WaitUntil::Window {
                title_contains: "Notes".into(),
                present: false,
            },
            2000,
        )
        .unwrap();
    assert!(waited.met);
    assert!(d
        .changes_since(seq)
        .0
        .iter()
        .any(|c| matches!(c.kind, ChangeKind::WindowClosed { .. })));
    let out = d.act(&[Step::Invoke { target: name }], true);
    assert_eq!(out[0].error, Some(ErrorCode::StaleRef));
}

#[test]
fn a_signal_makes_the_engine_read_again_and_the_diff_enters_the_timeline() {
    let fake = editor();
    let d = fake.desktop();
    let _ = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let seq = d.status().seq;
    let reads = fake.state().reads;
    fake.state().node_mut(1, "Ready").value = Some("working".into());
    // An event carries no content: it only says "window 1 changed".
    fake.hub.mark(1);
    let waited = d.wait(seq, &WaitUntil::AnyChange, 2000).unwrap();
    assert!(waited.met);
    assert!(waited
        .changes
        .iter()
        .any(|c| matches!(&c.kind, ChangeKind::ElementChanged { to, .. } if to == "working")));
    assert!(fake.state().reads > reads);
}

#[test]
fn a_change_with_no_event_is_found_while_somebody_waits() {
    let fake = editor();
    let d = fake.desktop();
    let _ = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let late = Arc::clone(&fake);
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        late.state().node_mut(1, "Ready").value = Some("done at last".into());
    });
    let until = WaitUntil::Text {
        contains: "DONE AT".into(),
        window: WindowSel::Focused,
    };
    let waited = d.wait(d.status().seq, &until, 5000).unwrap();
    worker.join().unwrap();
    assert!(waited.met);
    let bad = d.wait(
        0,
        &WaitUntil::Text {
            contains: String::new(),
            window: WindowSel::Focused,
        },
        10,
    );
    assert_eq!(bad.unwrap_err().code, ErrorCode::Invalid);
}

#[test]
fn window_events_and_lists_feed_the_timeline() {
    let fake = editor();
    fake.add(window(2, "Terminal", false), vec![]);
    let d = fake.desktop();
    let seq = d.status().seq;

    // An event about a known window enters at once.
    fake.hub.window_event(2, WindowEvent::Activated);
    let (changes, _) = d.changes_since(seq);
    assert!(
        matches!(&changes[0].kind, ChangeKind::WindowFocused { title, .. } if title == "Terminal")
    );

    // A new window is found by the list that the event asks for.
    let seq = d.status().seq;
    fake.state().windows.push(window(3, "Save As", false));
    fake.hub.windows_dirty();
    let waited = d
        .wait(
            seq,
            &WaitUntil::Window {
                title_contains: "save as".into(),
                present: true,
            },
            2000,
        )
        .unwrap();
    assert!(waited.met);
    let waited = d.wait(seq, &WaitUntil::AnyChange, 2000).unwrap();
    assert!(waited
        .changes
        .iter()
        .any(|c| matches!(&c.kind, ChangeKind::WindowOpened { title, .. } if title == "Save As")));
    assert_eq!(d.windows().unwrap().len(), 3);
}

#[test]
fn open_goes_to_the_opener_and_waits_for_a_window() {
    let fake = editor();
    fake.state().open_brings = Some(window(5, "example.org", false));
    let d = fake.desktop();
    let out = d.act(
        &[Step::Open {
            target: "https://example.org".into(),
        }],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].route.as_str()),
        (Effect::Confirmed, "shell"),
        "{:?}",
        out[0]
    );
    assert_eq!(fake.state().opened, vec!["https://example.org"]);
    assert!(out[0]
        .changes
        .iter()
        .any(|c| matches!(c.kind, ChangeKind::WindowOpened { .. })));
}

#[test]
fn open_refuses_scripts_network_paths_and_other_schemes_before_the_opener() {
    let fake = editor();
    let d = fake.desktop();
    for target in [
        "/home/me/app.desktop",
        "file:///tmp/run.sh",
        "//server/share",
        "smb://server/share",
    ] {
        let out = d.act(
            &[Step::Open {
                target: target.into(),
            }],
            true,
        );
        assert_eq!(
            (out[0].effect, out[0].error),
            (Effect::Refused, Some(ErrorCode::Refused)),
            "{target}: {:?}",
            out[0]
        );
    }
    let out = d.act(
        &[Step::Open {
            target: "--help".into(),
        }],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Invalid)),
        "{:?}",
        out[0]
    );
    assert!(fake.state().opened.is_empty());
}

#[test]
fn find_searches_every_window() {
    let fake = editor();
    fake.add(
        window(2, "Other", false),
        vec![RawNode {
            can_invoke: true,
            ..node(CT_BUTTON, "Save all", 1)
        }],
    );
    let d = fake.desktop();
    let hits = d
        .find(
            &Query {
                text: "save".into(),
                role: Some("button".into()),
                window: WindowSel::All,
            },
            10,
        )
        .unwrap();
    assert_eq!(
        hits.iter()
            .map(|h| (h.window.id, h.element.name.as_str()))
            .collect::<Vec<_>>(),
        vec![(1, "Save"), (2, "Save all")]
    );
    let one = d
        .find(
            &Query {
                text: "save".into(),
                role: None,
                window: WindowSel::Title("other".into()),
            },
            10,
        )
        .unwrap();
    assert_eq!(one.len(), 1);
    let missing = d.find(
        &Query {
            text: "x".into(),
            role: None,
            window: WindowSel::Title("nope".into()),
        },
        10,
    );
    assert_eq!(missing.unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn look_captures_where_the_session_allows_it() {
    let fake = editor();
    let d = fake.desktop();
    let look = d
        .look(&LookTarget::Region(Rect::new(-10, 10, 60, 40)), 0)
        .unwrap();
    assert_eq!(look.rect, Rect::new(0, 10, 50, 40));
    assert_eq!((look.width, look.height), (50, 40));
    assert_eq!(&look.png[1..4], b"PNG");
    assert_eq!(look.colors[0].hex, "#204080");
    assert_eq!(
        d.look(&LookTarget::Window(WindowSel::Focused), 100)
            .unwrap()
            .width,
        100
    );
    let save = ref_of(&d, "Save");
    assert_eq!(
        d.look(&LookTarget::Element(save), 0).unwrap().rect,
        Rect::new(20, 20, 80, 30)
    );
    assert_eq!(
        d.look(&LookTarget::Region(Rect::new(5000, 0, 10, 10)), 0)
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );

    let wl = Fake::quiet(wayland());
    wl.add(window(1, "Notes", true), vec![]);
    let err = wl.desktop().look(&LookTarget::Screen, 0).unwrap_err();
    assert_eq!(err.code, ErrorCode::Unsupported);
    assert!(err.message.contains("portal"));
}

#[test]
fn errors_from_the_system_reach_the_caller_as_they_are() {
    let fake = editor();
    let d = fake.desktop();
    fake.state().read_error = Some(Error::timeout("the app did not answer within 1500 ms"));
    assert_eq!(
        d.see(&WindowSel::Focused, &see_all()).unwrap_err().code,
        ErrorCode::Timeout
    );
    fake.state().read_error = None;

    // The accessibility switch is off: every call that needs it says so.
    fake.state().list_error = Some(Error::new(ErrorCode::NoAccess, "turn accessibility on"));
    fake.hub.windows_dirty();
    assert_eq!(d.windows().unwrap_err().code, ErrorCode::NoAccess);
    assert_eq!(
        d.see(&WindowSel::Focused, &see_all()).unwrap_err().code,
        ErrorCode::NoAccess
    );
    assert_eq!(
        d.find(
            &Query {
                text: "x".into(),
                role: None,
                window: WindowSel::All
            },
            5
        )
        .unwrap_err()
        .code,
        ErrorCode::NoAccess
    );
    // It comes back without a restart once the switch is on.
    fake.state().list_error = None;
    assert!(d.see(&WindowSel::Focused, &see_all()).is_ok());
}

// ---------------------------------------------- hover, drag, hold, modifiers

fn at(x: i32, y: i32) -> Target {
    Target::Point { x, y }
}

fn on(r: &str) -> Target {
    Target::Ref(r.into())
}

fn drag(from: Target, to: Target) -> Step {
    Step::Drag {
        from,
        to,
        via: Vec::new(),
        button: MouseButton::Left,
    }
}

fn hold(chord: &str, ms: u64) -> Step {
    Step::Hold {
        chord: chord.into(),
        ms,
    }
}

fn click_with(target: Target, with: &str) -> Step {
    Step::Click {
        target,
        button: MouseButton::Left,
        count: 1,
        with: with.into(),
    }
}

fn one(d: &LinuxDesktop, step: Step) -> StepResult {
    d.act(&[step], true).remove(0)
}

/// Bounds a test decides about: may the pointer be at this point?
struct Where<F>(F);

impl<F: Fn(i32, i32) -> bool + Sync> Bounds for Where<F> {
    fn points(&self, points: &[(i32, i32)]) -> Result<()> {
        if points.iter().all(|(x, y)| (self.0)(*x, *y)) {
            return Ok(());
        }
        Err(Error::new(ErrorCode::OutOfScope, "that is outside"))
    }

    fn keyboard(&self) -> Result<()> {
        self.points(&[(0, 0)])
    }
}

/// The steps that move the pointer, some of them on this element.
fn mouse_steps(on: &Target) -> Vec<Step> {
    let scroll = |target| Step::Scroll {
        target,
        dx: 0,
        dy: 1,
    };
    vec![
        click_with(on.clone(), ""),
        click_with(at(5, 5), ""),
        click_with(at(5, 5), "ctrl"),
        Step::Hover { target: on.clone() },
        Step::Hover { target: at(5, 5) },
        drag(on.clone(), at(50, 50)),
        scroll(on.clone()),
        scroll(at(5, 5)),
    ]
}

/// The steps that press keys, the first one into this element.
fn key_steps(into: &str) -> Vec<Step> {
    let typing = |into: Option<&str>| Step::Type {
        text: "w".into(),
        into: into.map(String::from),
    };
    let key = Step::Key { chord: "w".into() };
    vec![typing(Some(into)), typing(None), key, hold("a", 20)]
}

/// Run the steps, all at once, while another step has the turn. `meanwhile`
/// happens while they wait for it.
fn in_line(
    d: &LinuxDesktop,
    steps: Vec<Step>,
    run: impl Fn(Step) -> StepResult + Sync,
    meanwhile: impl FnOnce(),
) -> Vec<StepResult> {
    let turn = d.engine.turn.take(Duration::ZERO, &|| Ok(())).unwrap();
    std::thread::scope(|all| {
        let run = &run;
        let steps: Vec<_> = steps
            .into_iter()
            .map(|step| all.spawn(move || run(step)))
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        meanwhile();
        drop(turn);
        steps.into_iter().map(|s| s.join().unwrap()).collect()
    })
}

/// The pretend editor and its plain text, whose middle is (125, 110).
fn editor_with_plain() -> (Arc<Fake>, Arc<LinuxDesktop>, Target) {
    let fake = editor();
    let d = fake.desktop();
    let plain = Target::Ref(ref_of(&d, "Plain"));
    (fake, d, plain)
}

#[test]
fn a_hover_rests_the_pointer_and_lists_what_appeared() {
    let (fake, d, plain) = editor_with_plain();
    let r = one(&d, Step::Hover { target: plain });
    assert_eq!((r.route.as_str(), r.error), ("input", None), "{r:?}");
    assert_eq!(r.effect, Effect::NoChange, "nothing appeared");
    assert_eq!(fake.sent(), ["hover 125,110 from 124,110"]);

    let next = fake.state().inputs.len() + 1;
    fake.state().after = Some((next, Then::Change("Ready")));
    let r = one(&d, Step::Hover { target: at(50, 50) });
    assert_eq!(r.effect, Effect::Confirmed, "{r:?}");
    assert!(!r.changes.is_empty());
}

#[test]
fn a_drag_presses_passes_every_point_and_lets_go_at_its_end() {
    let (fake, d, plain) = editor_with_plain();
    let step = Step::Drag {
        from: plain,
        to: at(300, 200),
        via: vec![(200, 50)],
        button: MouseButton::Right,
    };
    let r = one(&d, step);
    assert!(r.step.ends_with(" to 300,200 via 200,50 right"), "{r:?}");
    assert_eq!(
        (r.route.as_str(), r.effect, r.error),
        ("input", Effect::NoChange, None)
    );
    let sent = fake.sent();
    assert_eq!(sent[..2], ["go 125,110", "down Right 125,110"]);
    assert_eq!(sent.last().unwrap(), "up Right 300,200");
    let way = &sent[2..sent.len() - 1];
    assert!(way.iter().all(|e| e.starts_with("to ")), "{sent:?}");
    assert!(way.len() > 2, "it moves in small steps");
    assert!(way.contains(&"to 200,50".to_string()));
    assert_eq!(way.last().unwrap(), "to 300,200");
}

/// The pretend editor, and behind its right edge the window of another
/// program.
fn editor_and_other() -> (Arc<Fake>, Arc<LinuxDesktop>) {
    let fake = editor();
    let other = WindowInfo {
        pid: 200,
        rect: Rect::new(300, 0, 400, 300),
        ..window(2, "Other", false)
    };
    fake.add(other, Vec::new());
    let d = fake.desktop();
    (fake, d)
}

#[test]
fn a_drag_is_confirmed_by_what_changed_in_either_window() {
    let (fake, d) = editor_and_other();
    // What was dragged leaves the window where the drag began.
    fake.state().after = Some((3, Then::Change("Ready")));
    let r = one(&d, drag(at(50, 50), at(600, 100)));
    assert_eq!((r.effect, r.error), (Effect::Confirmed, None), "{r:?}");
    assert!(r.changes.iter().any(|c| c.window == 1));
}

#[test]
fn a_step_in_a_window_that_cannot_be_read_is_unverified() {
    let (fake, d) = editor_and_other();
    fake.state().trees.remove(&2);
    fake.state().focus_password = Some(false);
    let effect = |step| {
        let r = one(&d, step);
        assert_eq!(r.error, None, "{r:?}");
        r.effect
    };
    let other = || at(600, 100);
    let hover = Step::Hover { target: other() };
    assert_eq!(effect(hover), Effect::Unverified);
    // Where a drag began counts as much as where it ends.
    assert_eq!(effect(drag(at(50, 50), other())), Effect::Unverified);
    assert_eq!(effect(drag(other(), at(50, 50))), Effect::Unverified);
    assert_eq!(effect(drag(at(50, 50), at(90, 90))), Effect::NoChange);
    // A hold is judged by the window that has the keyboard.
    assert_eq!(effect(hold("a", 20)), Effect::NoChange);
    fake.state().trees.remove(&1);
    assert_eq!(effect(hold("a", 20)), Effect::Unverified);
}

#[test]
fn a_step_that_touches_no_window_is_unverified() {
    let (fake, d, _) = editor_with_plain();
    fake.state().focus_password = Some(false);
    let effect = |step| {
        let r = one(&d, step);
        assert_eq!(r.error, None, "{r:?}");
        r.effect
    };
    let bare = || at(600, 500);
    let hover = Step::Hover { target: bare() };
    assert_eq!(effect(hover), Effect::Unverified);
    assert_eq!(effect(drag(at(50, 50), bare())), Effect::Unverified);
    assert_eq!(effect(drag(bare(), at(50, 50))), Effect::Unverified);
    assert_eq!(fake.state().tracked, [1], "no window is not one");
    fake.state().windows.clear();
    fake.hub.windows_dirty();
    for step in key_steps("").split_off(1) {
        assert_eq!(effect(step), Effect::Unverified);
    }
}

#[test]
fn what_a_key_does_in_a_password_field_does_not_show() {
    let (fake, d, _) = editor_with_plain();
    // An app that does not say what has the focus could have it in one.
    for hidden in [Some(true), None, Some(false)] {
        fake.state().focus_password = hidden;
        for step in key_steps("").split_off(2) {
            let r = one(&d, step);
            let want = match hidden {
                Some(false) => Effect::NoChange,
                _ => Effect::Unverified,
            };
            assert_eq!((r.effect, r.error), (want, None), "{r:?}");
        }
    }
}

#[test]
fn a_drag_never_ends_on_a_window_that_was_not_seen_there() {
    let (fake, d) = editor_and_other();
    let save = Target::Ref(ref_of(&d, "Save"));
    let window = WindowSel::Id(2);
    assert_eq!(one(&d, Step::Focus { window }).error, None);
    // Its start brings the editor to the front, over the end.
    let r = one(&d, drag(save, at(350, 100)));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused)),
        "{r:?}"
    );
    assert!(fake.sent().is_empty());
}

#[test]
fn a_drag_never_begins_on_a_window_that_came_over_its_start() {
    let (fake, d, plain) = editor_with_plain();
    let save = Target::Ref(ref_of(&d, "Save"));
    // It comes up while the end is looked at a second time, and leaves the
    // end free.
    let other = WindowInfo {
        pid: 200,
        rect: Rect::new(110, 90, 100, 100),
        ..window(2, "Other", false)
    };
    fake.state().up_at_place = Some((3, other));
    let r = one(&d, drag(plain, save));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused)),
        "{r:?}"
    );
    assert!(r.detail.contains("another window covers"), "{}", r.detail);
    assert!(fake.sent().is_empty());
}

#[test]
fn what_comes_while_the_pointer_goes_to_the_start_prevents_the_press() {
    let run = |then: Option<Then>| {
        let (fake, d, _) = editor_with_plain();
        // Without something else the place where it begins is outside the
        // limit by then.
        let inside = then.is_some();
        fake.state().after = then.map(|then| (1, then));
        let desktop = Arc::clone(&fake);
        let limit = Where(move |_, _| inside || desktop.sent().is_empty());
        let step = drag(at(125, 110), at(300, 200));
        let r = d.act_within(&step, &limit).unwrap();
        assert_eq!((r.effect, r.route.as_str()), (Effect::Refused, "none"));
        assert_eq!(fake.sent(), ["go 125,110"], "{}", r.detail);
        r.error
    };
    assert_eq!(run(Some(Then::Person)), Some(ErrorCode::Paused));
    assert_eq!(run(Some(Then::Stop)), Some(ErrorCode::Stopped));
    let other = || WindowInfo {
        pid: 200,
        ..window(2, "Other", true)
    };
    assert_eq!(run(Some(Then::Window(other()))), Some(ErrorCode::Refused));
    let quiet = Then::QuietWindow(other());
    assert_eq!(run(Some(quiet)), Some(ErrorCode::Refused));
    assert_eq!(run(None), Some(ErrorCode::OutOfScope));
}

#[test]
fn a_drag_does_not_let_go_over_a_window_that_was_somewhere_else() {
    let run = |end: Target, second: WindowInfo, then: Then| {
        let (fake, d) = editor_and_other();
        fake.state().windows.push(second);
        fake.hub.windows_dirty();
        fake.state().after = Some((3, then));
        let r = one(&d, drag(at(50, 50), end));
        assert_eq!(
            (r.effect, r.error),
            (Effect::Failed, Some(ErrorCode::Refused)),
            "{r:?}"
        );
        assert!(r.detail.contains("came over its end"), "{}", r.detail);
        assert_eq!(fake.sent().last().unwrap(), "up Left 50,50");
    };
    // The program has a second window, so far behind the first.
    let second = window(3, "Notes 2", false);
    run(at(200, 200), second.clone(), Then::Raise(3));
    // A new window of the program at the end does not show what is dragged.
    let new = WindowInfo {
        pid: 200,
        rect: Rect::new(550, 50, 100, 100),
        ..window(4, "Ask", false)
    };
    run(at(600, 100), second, Then::Window(new));
}

#[test]
fn a_window_the_program_shows_while_dragging_does_not_end_the_drag() {
    let (fake, d, plain) = editor_with_plain();
    // What is dragged, drawn in a window of its own under the pointer.
    let image = window(3, "", false);
    fake.state().after = Some((4, Then::Window(image)));
    let r = one(&d, drag(plain, at(300, 200)));
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(fake.sent().last().unwrap(), "up Left 300,200");
}

#[test]
fn a_drag_that_ends_early_lets_go_where_it_began() {
    let mut other = window(2, "Other", true);
    other.pid = 200;
    let cases = [
        (Then::Person, ErrorCode::Paused),
        (Then::Stop, ErrorCode::Stopped),
        (Then::Window(other), ErrorCode::Refused),
    ];
    for (then, code) in cases {
        let (fake, d, plain) = editor_with_plain();
        // The window came to the front, the pointer went to the start, the
        // press and one move.
        fake.state().after = Some((4, then));
        let r = one(&d, drag(plain, at(300, 200)));
        assert_eq!((r.effect, r.error), (Effect::Failed, Some(code)), "{r:?}");
        assert!(r.detail.contains("where the drag began"), "{}", r.detail);
        assert_eq!(fake.sent().last().unwrap(), "up Left 125,110");
        assert!(fake.held().is_empty());
    }
}

#[test]
fn a_bug_while_something_is_down_lets_go_of_it() {
    for (step, after) in [
        (drag(at(50, 50), at(300, 200)), 3),
        (hold("ctrl+shift+a", 5000), 3),
        (click_with(at(50, 50), "ctrl+shift"), 3),
    ] {
        let (fake, d, _) = editor_with_plain();
        fake.state().after = Some((after, Then::Panic));
        let ended = catch_unwind(AssertUnwindSafe(|| one(&d, step.clone())));
        assert!(ended.is_err(), "{step:?} was to hit the bug");
        assert!(fake.sent().len() > after, "something was let go");
        assert!(fake.held().is_empty(), "{step:?} left something down");
    }
}

#[test]
fn a_release_the_system_does_not_take_is_said() {
    for step in [
        drag(at(50, 50), at(300, 200)),
        hold("ctrl+a", 60),
        click_with(at(50, 50), "ctrl"),
    ] {
        let (fake, d, _) = editor_with_plain();
        fake.state().after = Some((2, Then::Fail));
        let r = one(&d, step);
        assert_eq!((r.effect, r.error), (Effect::Failed, Some(ErrorCode::Os)));
        assert!(r.detail.contains("may still be down"), "{}", r.detail);
    }
}

#[test]
fn a_drag_is_kept_inside_its_bounds_all_the_way() {
    let (fake, d, _) = editor_with_plain();
    let step = drag(at(50, 50), at(300, 50));
    // Its way crosses ground it may not touch: it never starts.
    let r = d.act_within(&step, &Where(|x, _| x < 200)).unwrap();
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::OutOfScope))
    );
    assert!(fake.sent().is_empty());

    // The same ground is taken away while it is under way.
    let desktop = Arc::clone(&fake);
    let shrinking = Where(move |x, _| x < 200 || desktop.state().inputs.is_empty());
    let r = d.act_within(&step, &shrinking).unwrap();
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::OutOfScope))
    );
    assert_eq!(fake.sent().last().unwrap(), "up Left 50,50");
    assert!(!fake.sent().iter().any(|e| e.starts_with("to 2")));
}

#[test]
fn a_drag_needs_both_its_ends_in_view() {
    let below = Rect::new(100, 200, 50, 20);
    // Bringing the start into view scrolls the end down once.
    let (fake, d, plain) = editor_with_plain();
    let save = Target::Ref(ref_of(&d, "Save"));
    fake.state().into_view = vec![("Save", "Plain", below)];
    let r = one(&d, drag(save.clone(), plain.clone()));
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(fake.sent().last().unwrap(), "up Left 125,210");

    // They do not fit: each one pushes the other away.
    fake.state().inputs.clear();
    fake.state()
        .into_view
        .push(("Plain", "Plain", Rect::new(100, 100, 50, 20)));
    let r = one(&d, drag(save, plain));
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
    assert!(r.detail.contains("do not show at the same time"));
    assert!(fake.sent().is_empty());
}

#[test]
fn a_drag_or_a_hold_that_makes_no_sense_presses_nothing() {
    let (fake, d, _) = editor_with_plain();
    for step in [
        drag(at(50, 50), at(50, 50)),
        drag(on("button"), at(50, 50)),
        Step::Drag {
            from: at(50, 50),
            to: at(60, 60),
            via: vec![(70, 70); 9],
            button: MouseButton::Left,
        },
        hold("ctrl+a", 9),
        hold("ctrl+a", 10_001),
        hold("nokey", 50),
        click_with(at(50, 50), "a"),
    ] {
        let r = one(&d, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Invalid)),
            "{}",
            r.step
        );
    }
    let gone = one(&d, drag(at(50, 50), on("e9999")));
    assert_eq!(gone.error, Some(ErrorCode::NotFound));
    assert!(fake.sent().is_empty());
}

#[test]
fn a_button_the_person_holds_still_stops_every_step_with_the_mouse() {
    let (fake, d, plain) = editor_with_plain();
    fake.state().button_before = true;
    for step in mouse_steps(&plain) {
        let r = one(&d, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Refused)),
            "{r:?}"
        );
        assert!(r.detail.contains("already down"), "{}", r.detail);
        assert!(fake.sent().is_empty(), "{}", r.step);
    }
}

#[test]
fn a_hold_keeps_its_keys_down_for_its_time() {
    let (fake, d, _) = editor_with_plain();
    let started = Instant::now();
    let r = one(&d, hold("ctrl+shift+a", 60));
    assert!(started.elapsed() >= Duration::from_millis(60));
    assert_eq!(
        (r.step.as_str(), r.route.as_str(), r.error),
        ("hold ctrl+shift+a 60ms", "input", None)
    );
    assert_eq!(
        fake.sent(),
        [
            "down key17",
            "down key16",
            "down key65",
            "up key65",
            "up key16",
            "up key17"
        ]
    );
}

#[test]
fn a_hold_that_ends_early_lets_go_at_once() {
    for (then, code) in [
        (Then::Person, ErrorCode::Paused),
        (Then::Stop, ErrorCode::Stopped),
    ] {
        let (fake, d, _) = editor_with_plain();
        fake.state().after = Some((2, then));
        let r = one(&d, hold("shift+a", 9000));
        assert_eq!((r.effect, r.error), (Effect::Failed, Some(code)), "{r:?}");
        assert!(r.detail.contains("of 9000 ms"), "{}", r.detail);
        assert_eq!(
            fake.sent(),
            ["down key16", "down key65", "up key65", "up key16"]
        );
    }
    // The keyboard leaves the bounds.
    let (fake, d, _) = editor_with_plain();
    let desktop = Arc::clone(&fake);
    let shrinking = Where(move |_, _| desktop.state().inputs.is_empty());
    let r = d.act_within(&hold("a", 9000), &shrinking).unwrap();
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::OutOfScope))
    );
    assert_eq!(fake.sent(), ["down key65", "up key65"]);
}

#[test]
fn the_persons_own_keys_are_left_to_them() {
    let (fake, d, _) = editor_with_plain();
    fake.state().persons_keys = vec![VK_SHIFT];
    // Shift is down already: it is neither pressed nor let go.
    assert_eq!(one(&d, hold("ctrl+shift+a", 20)).error, None);
    assert_eq!(one(&d, click_with(at(50, 50), "ctrl+shift")).error, None);
    assert_eq!(
        fake.sent(),
        [
            "down key17",
            "down key65",
            "up key65",
            "up key17",
            "down key17",
            "click 50,50 Left x1",
            "up key17"
        ]
    );

    // The person presses the very key that a hold has down.
    fake.state().inputs.clear();
    fake.state().after = Some((1, Then::PersonsKey(VK_CONTROL)));
    let r = one(&d, hold("ctrl", 9000));
    assert_eq!(r.error, Some(ErrorCode::Paused));
    assert_eq!(fake.sent(), ["down key17"], "it comes up when they let go");
}

#[test]
fn a_key_one_call_holds_does_not_change_what_another_sends() {
    let run = |step: Step| {
        let (fake, d, _) = editor_with_plain();
        std::thread::scope(|calls| {
            let first = calls.spawn(|| one(&d, hold("ctrl", 200)).error);
            while fake.sent().is_empty() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let r = one(&d, step);
            assert_eq!(r.error, None, "{r:?}");
            assert_eq!(first.join().unwrap(), None);
        });
        let sent = fake.sent();
        assert_eq!(sent[..2], ["down key17", "up key17"], "{sent:?}");
        assert!(sent.len() > 2);
    };
    // Each has a desktop of its own, so they can all run at once.
    std::thread::scope(|all| {
        for step in [
            Step::Key { chord: "w".into() },
            Step::Type {
                text: "w".into(),
                into: None,
            },
            Step::Scroll {
                target: at(5, 5),
                dx: 0,
                dy: 1,
            },
            Step::Hover { target: at(5, 5) },
            click_with(at(5, 5), "shift"),
            drag(at(5, 5), at(50, 50)),
            hold("a", 20),
        ] {
            all.spawn(move || run(step));
        }
    });
}

#[test]
fn a_person_who_begins_while_a_step_gets_ready_comes_first() {
    for step in [
        Step::Hover { target: at(5, 5) },
        drag(at(5, 5), at(50, 50)),
        hold("ctrl+a", 50),
        click_with(at(5, 5), "ctrl"),
    ] {
        // Nobody has looked yet, so the step reads the window itself.
        let fake = editor();
        let d = fake.desktop();
        fake.state().person_at_read = true;
        let r = one(&d, step);
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Paused)),
            "{r:?}"
        );
        assert!(fake.sent().is_empty(), "{:?}", fake.sent());
    }
}

/// A window of the program `pid` that comes up by itself, over all of the
/// pretend editor, and takes the keys.
fn chat(pid: u32) -> WindowInfo {
    WindowInfo {
        pid,
        ..window(2, "Chat", true)
    }
}

/// Such a window got nothing, and the refusal does not name it.
fn kept_from_chat(fake: &Fake, r: &StepResult) {
    let got = (r.effect, r.error);
    let want = (Effect::Refused, Some(ErrorCode::Refused));
    assert_eq!(got, want, "{r:?}");
    assert!(r.detail.starts_with("another window "), "{r:?}");
    assert!(!format!("{r:?}").contains("Chat"), "{r:?}");
    assert!(fake.sent().is_empty(), "{:?}", fake.sent());
}

#[test]
fn a_window_that_comes_while_the_step_reads_gets_nothing_meant_for_a_ref() {
    let steps: [fn(&LinuxDesktop, Target) -> Step; 5] = [
        |_, plain| click_with(plain, ""),
        |_, plain| Step::Hover { target: plain },
        |_, plain| drag(plain, at(50, 50)),
        |_, target| Step::Scroll {
            target,
            dx: 0,
            dy: 1,
        },
        |d, _| key_steps(&ref_of(d, "Name")).swap_remove(0),
    ];
    for step in steps {
        // The editor's own dialog is not what the step is for either.
        for pid in [200, 100] {
            let (fake, d, plain) = editor_with_plain();
            let step = step(&d, plain);
            fake.state().up_at_read = Some(chat(pid));
            kept_from_chat(&fake, &one(&d, step));
        }
    }
}

#[test]
fn a_window_that_comes_while_the_step_asks_about_the_focus_gets_no_keys() {
    for step in key_steps("").split_off(1) {
        let (fake, d, _) = editor_with_plain();
        fake.state().up_at_read = Some(chat(200));
        kept_from_chat(&fake, &one(&d, step));
    }
}

#[test]
fn a_window_that_comes_while_a_step_waits_gets_nothing_from_it() {
    let mut steps = mouse_steps(&at(125, 110));
    steps.extend(key_steps("").split_off(1));
    // The step waits for its turn, or for the person, who is soon done.
    for person in [false, true] {
        let mut fake = editor();
        Arc::get_mut(&mut fake).unwrap().hub = Hub::new(1000, 4096);
        let d = fake.desktop();
        if person {
            fake.hub.guard.note_user_input();
        }
        let come = || fake.state().windows.insert(0, chat(200));
        for r in in_line(&d, steps.clone(), |step| one(&d, step), come) {
            kept_from_chat(&fake, &r);
        }
    }
}

#[test]
fn a_window_that_a_hold_brings_up_does_not_end_it() {
    let (fake, d, _) = editor_with_plain();
    fake.state().after = Some((2, Then::Window(chat(200))));
    let r = one(&d, hold("alt+tab", 60));
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(fake.sent().len(), 4);
}

#[test]
fn a_step_that_waited_for_its_turn_asks_the_person_and_the_stop_again() {
    for stop in [false, true] {
        let (fake, d, plain) = editor_with_plain();
        let mut steps = mouse_steps(&plain);
        steps.extend(key_steps(&ref_of(&d, "Name")));
        steps.push(Step::Focus {
            window: WindowSel::Id(1),
        });
        steps.push(Step::Open {
            target: "https://example.com".into(),
        });
        let come = || {
            if stop {
                d.stop("asked");
            } else {
                fake.hub.guard.note_user_input();
            }
        };
        let code = if stop {
            ErrorCode::Stopped
        } else {
            ErrorCode::Paused
        };
        for r in in_line(&d, steps, |step| one(&d, step), come) {
            let got = (r.effect, r.error);
            assert_eq!(got, (Effect::Refused, Some(code)), "{}", r.step);
        }
        let s = fake.state();
        assert!(s.inputs.is_empty(), "sent, or brought to the front");
        assert!(s.ops.is_empty() && s.opened.is_empty());
    }
}

#[test]
fn a_step_that_waited_for_its_turn_asks_the_limit_again() {
    let (fake, d, plain) = editor_with_plain();
    let mut steps = mouse_steps(&plain);
    steps.extend(key_steps(&ref_of(&d, "Name")));
    let inside = AtomicBool::new(true);
    let limit = Where(|_, _| inside.load(Ordering::SeqCst));
    let run = |step: Step| d.act_within(&step, &limit).unwrap();
    for r in in_line(&d, steps, run, || inside.store(false, Ordering::SeqCst)) {
        let got = (r.effect, r.error);
        let want = (Effect::Refused, Some(ErrorCode::OutOfScope));
        assert_eq!(got, want, "{}", r.step);
    }
    assert!(fake.sent().is_empty());

    // The modifiers of a click go to the window that has the keyboard.
    let no_keys = Where(|x, y| (x, y) != (0, 0));
    let click = |with| d.act_within(&click_with(at(5, 5), with), &no_keys);
    assert_eq!(click("").unwrap().error, None);
    assert_eq!(click("ctrl").unwrap().error, Some(ErrorCode::OutOfScope));
}

#[test]
fn the_new_steps_are_refused_like_all_real_input() {
    let (fake, d, _) = editor_with_plain();
    let refused = |code| {
        // Each may wait seconds for the person, so they all do at once.
        std::thread::scope(|all| {
            for step in [
                Step::Hover { target: at(5, 5) },
                drag(at(5, 5), at(50, 50)),
                hold("ctrl+a", 50),
                click_with(at(5, 5), "ctrl"),
            ] {
                let d = &d;
                all.spawn(move || {
                    let r = one(d, step);
                    let got = (r.effect, r.error);
                    assert_eq!(got, (Effect::Refused, Some(code)), "{}", r.step);
                });
            }
        });
        assert!(fake.sent().is_empty());
    };
    fake.hub.guard.note_user_input();
    refused(ErrorCode::Paused);
    d.stop("asked");
    refused(ErrorCode::Stopped);
    // The same on the way that a limit takes, and it is not even asked.
    let never = Where(|_, _| panic!("asked after a stop"));
    for step in [drag(at(5, 5), at(50, 50)), hold("ctrl+a", 50)] {
        let r = d.act_within(&step, &never).unwrap();
        assert_eq!(r.error, Some(ErrorCode::Stopped), "{r:?}");
    }
}

#[path = "paste_tests.rs"]
mod paste;
