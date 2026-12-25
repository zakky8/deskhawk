//! A pretend desktop for tests: windows and element trees held in memory
//! behind the `Sys` trait, so the engine's behaviour is tested on any system.

mod desk;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use deskhawk_core::{Error, Program, Rect, Result, WindowInfo};
use deskhawk_scene::paste::pretend::{plain, Pretend};
use deskhawk_scene::paste::{Clipboard, Lent};
use deskhawk_scene::scene::RawNode;

use crate::axnames::{S_FLOATING_WINDOW, S_STANDARD_WINDOW};
use crate::desk::KeptFree;
use crate::guard::{Guard, TapEvent, Watch};
use crate::keycodes::{parse_chord, MacKey};
use crate::open::OpenTarget;
use crate::plan::{self, chord_plan, InputEvent};
use crate::sys::{EventSink, Handle, Keys, PatternOp, Permissions, ReadOut, Shot, Sys};
use crate::sys::{MenuNode, MenuOp, Put};
use crate::wake_tests::Switches;

pub(crate) struct FakeState {
    pub perms: Permissions,
    /// Front to back.
    pub windows: Vec<WindowInfo>,
    pub trees: HashMap<u64, Vec<RawNode>>,
    pub sent: Vec<InputEvent>,
    pub opened: Vec<OpenTarget>,
    pub patterns: Vec<(i32, PatternOp)>,
    pub fronted: Vec<u64>,
    pub focus_set: Vec<i32>,
    pub guard: Option<Arc<Guard>>,
    pub guard_watch: Watch,
    pub sink: Option<Arc<dyn EventSink>>,
    pub watched: Vec<u32>,
    pub reads: usize,
    /// The window `open` makes appear.
    pub open_makes: Option<(WindowInfo, Vec<RawNode>)>,
    /// Pattern calls report that the app had not answered.
    pub still_running: bool,
    /// `set` is answered as done and leaves the value, while "Hello" changes.
    pub set_ignored: bool,
    /// `bring_to_front` takes a window out of the Dock and no more, as when
    /// the system declines.
    pub refuse_front: bool,
    pub focused_password: Option<bool>,
    /// Answers about the focused element given before `focused_password`,
    /// one per question, first one first.
    pub focused_password_first: Vec<Option<bool>>,
    /// `send` calls so far.
    pub sends: usize,
    /// The guard is stopped once this many `send` calls are done.
    pub stop_after_sends: Option<usize>,
    /// Something else that happens once this many `send` calls are done.
    pub after_sends: Option<(usize, Then)>,
    /// What the person does while the engine reads a window next.
    pub person_at_read: Option<TapEvent>,
    /// A window that comes up in the first read after a step has shown an
    /// element or given it the focus, or when a step asks about the focus.
    pub up_at_read: Option<(WindowInfo, Vec<RawNode>)>,
    /// A step has done so.
    pub in_a_step: bool,
    /// Keys the person holds down.
    pub persons_keys: Vec<u16>,
    /// A mouse button is down before the engine presses one.
    pub button_before: bool,
    /// Bringing the first element into view scrolls the second one here.
    pub into_view: Vec<(i32, i32, Rect)>,
    /// A window that comes up when the engine asks where an element is, and
    /// how many times from now it asks until then.
    pub up_at_place: Option<(usize, WindowInfo, Vec<RawNode>)>,
    /// What the hit test says about every point.
    pub covered: Option<bool>,
    /// What the app says about every window holding the keys. `None`: it
    /// names no window.
    pub key_window: Option<bool>,
    /// The window that the app gives the keys to, whatever is in front. One
    /// that is in no list is a panel or an alert.
    pub keys_to: Option<u64>,
    /// A window that comes up while the app is asked that, and how many
    /// times from now it is asked until then.
    pub up_at_keys: Option<(usize, WindowInfo, Vec<RawNode>)>,
    /// The same for the hit test.
    pub up_at_hit: Option<(usize, WindowInfo, Vec<RawNode>)>,
    /// Screen captures so far.
    pub screen_captures: usize,
    /// The windows captured alone so far.
    pub window_captures: Vec<u64>,
    /// A capture of one window alone gets no picture, as when the system
    /// hands the completion block a null image.
    pub window_null: bool,
    /// A capture of one window alone gets a picture of no pixels.
    pub window_empty: bool,
    pub shut: bool,
    /// The paste keys do nothing, as in a field that is read only.
    pub paste_ignored: bool,
    /// No field gives its text.
    pub text_hidden: bool,
    /// Happens as soon as a text is on the clipboard.
    pub at_lend: Option<AtLend>,
    pub programs: Vec<Program>,
    pub desk: desk::Desk,
    /// How the apps take the switch for their full tree.
    pub switches: Switches,
}

pub(crate) type AtLend = Box<dyn FnOnce(&FakeSys) + Send>;

/// What can happen while a step has a key or a button down.
pub(crate) enum Then {
    /// The person uses mouse or keyboard.
    Person(TapEvent),
    /// A window comes to the front.
    Window(WindowInfo, Vec<RawNode>),
    /// A window that is there already comes to lie over the others.
    Raise(u64),
    /// An app reacts: the element with this key gets another name.
    Rename(u64, i32, &'static str),
    /// The system does not take this event or any after it.
    Fail,
    /// A bug.
    Panic,
}

pub(crate) struct FakeSys {
    pub state: Mutex<FakeState>,
    pub clipboard: Pretend,
}

struct FakeHandle {
    window: u64,
    key: i32,
}

/// One element of a pretend tree. `key` is its identity across reads.
pub(crate) fn node(key: i32, control_type: i32, name: &str, depth: u16) -> RawNode {
    RawNode {
        runtime_id: vec![key],
        control_type,
        name: name.to_string(),
        rect: Rect::new(10 * key, 10 * key, 100, 20),
        depth,
        enabled: true,
        ..Default::default()
    }
}

pub(crate) fn window(id: u64, pid: u32, title: &str, rect: Rect, focused: bool) -> WindowInfo {
    WindowInfo {
        id,
        title: title.to_string(),
        app: "notes".to_string(),
        pid,
        rect,
        focused,
        minimized: false,
        accessible: true,
    }
}

/// The window most tests use: id 1 of process 7, 800 by 600 at the origin.
///
/// Refs after the first `see`: e1 the window, e2 "Add" (invoke), e3 "Name"
/// (edit, set), e4 "Secret" (password edit), e5 "Bold" (check box), e6
/// "Hello" (text), e7 "Canvas" (nothing), e8 "Dead" (invoke, does nothing),
/// e9 "Row" (select and invoke), e10 "More" (nothing).
pub(crate) fn notes_tree() -> Vec<RawNode> {
    let mut win = node(100, 50032, "Notes", 0);
    win.rect = Rect::new(0, 0, 800, 600);
    let mut add = node(1, 50000, "Add", 1);
    add.can_invoke = true;
    let mut name = node(2, 50004, "Name", 1);
    name.value = Some("Ada".to_string());
    name.can_set = true;
    let mut secret = node(3, 50004, "Secret", 1);
    secret.password = true;
    secret.can_set = true;
    let mut bold = node(4, 50002, "Bold", 1);
    bold.toggle = Some(0);
    bold.can_toggle = true;
    let hello = node(5, 50020, "Hello", 1);
    let mut canvas = node(6, 50025, "Canvas", 1);
    canvas.rect = Rect::new(100, 100, 200, 200);
    let mut dead = node(7, 50000, "Dead", 1);
    dead.can_invoke = true;
    let mut row = node(8, 50029, "Row", 1);
    row.selected = Some(false);
    row.can_select = true;
    row.can_invoke = true;
    let more = node(9, 50025, "More", 1);
    vec![win, add, name, secret, bold, hello, canvas, dead, row, more]
}

impl FakeSys {
    /// A desktop with the Notes window in front and everything allowed.
    pub fn new() -> Arc<FakeSys> {
        let mut trees = HashMap::new();
        trees.insert(1, notes_tree());
        Arc::new(FakeSys {
            state: Mutex::new(FakeState {
                perms: Permissions {
                    accessibility: true,
                    screen_recording: true,
                    input_monitoring: true,
                },
                windows: vec![window(1, 7, "Notes", Rect::new(0, 0, 800, 600), true)],
                trees,
                sent: Vec::new(),
                opened: Vec::new(),
                patterns: Vec::new(),
                fronted: Vec::new(),
                focus_set: Vec::new(),
                guard: None,
                guard_watch: Watch::On,
                sink: None,
                watched: Vec::new(),
                reads: 0,
                open_makes: None,
                still_running: false,
                set_ignored: false,
                refuse_front: false,
                focused_password: Some(false),
                focused_password_first: Vec::new(),
                sends: 0,
                stop_after_sends: None,
                after_sends: None,
                person_at_read: None,
                up_at_read: None,
                in_a_step: false,
                persons_keys: Vec::new(),
                button_before: false,
                into_view: Vec::new(),
                up_at_place: None,
                covered: None,
                key_window: None,
                keys_to: None,
                up_at_keys: None,
                up_at_hit: None,
                screen_captures: 0,
                window_captures: Vec::new(),
                window_null: false,
                window_empty: false,
                shut: false,
                paste_ignored: false,
                text_hidden: false,
                at_lend: None,
                programs: Vec::new(),
                desk: desk::Desk::default(),
                switches: Switches::default(),
            }),
            clipboard: Pretend::with(plain("what the person copied")),
        })
    }

    pub fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Put a window in front of the others, with the focus.
    pub fn add_window(&self, info: WindowInfo, tree: Vec<RawNode>) {
        let mut s = self.lock();
        s.add_window(info, tree);
    }

    pub fn close_window(&self, id: u64) {
        let mut s = self.lock();
        s.windows.retain(|w| w.id != id);
        s.trees.remove(&id);
        if !s.windows.iter().any(|w| w.focused) {
            if let Some(first) = s.windows.first_mut() {
                first.focused = true;
            }
        }
    }

    /// Change one element behind the engine's back, as an app does.
    pub fn edit(&self, window: u64, key: i32, change: impl FnOnce(&mut RawNode)) {
        let mut s = self.lock();
        if let Some(n) = s
            .trees
            .get_mut(&window)
            .and_then(|t| t.iter_mut().find(|n| n.runtime_id.first() == Some(&key)))
        {
            change(n);
        }
    }
}

impl FakeState {
    /// The events that would let go of what the engine holds down now.
    pub fn held(&self) -> Vec<InputEvent> {
        plan::releases(&self.sent, self.sent.len())
    }

    fn add_window(&mut self, mut info: WindowInfo, tree: Vec<RawNode>) {
        if info.focused {
            for w in &mut self.windows {
                w.focused = false;
            }
        }
        info.minimized = false;
        self.trees.insert(info.id, tree);
        self.windows.insert(0, info);
    }

    fn node_mut(&mut self, handle: &FakeHandle) -> Result<&mut RawNode> {
        self.trees
            .get_mut(&handle.window)
            .and_then(|t| {
                t.iter_mut()
                    .find(|n| n.runtime_id.first() == Some(&handle.key))
            })
            .ok_or_else(|| Error::stale("the element is gone"))
    }

    /// Does the app give the keys to something that is in no list?
    fn panel_has_the_keys(&self) -> bool {
        let listed = |id: u64| self.windows.iter().any(|w| w.id == id);
        self.keys_to.is_some_and(|id| !listed(id))
    }

    /// The element that has the focus in the window that has the keys.
    fn focused(&self) -> Option<FakeHandle> {
        let front = self.windows.iter().find(|w| w.focused)?.id;
        let window = self.keys_to.unwrap_or(front);
        let node = self.trees.get(&window)?.iter().find(|n| n.focused)?;
        Some(FakeHandle {
            window,
            key: *node.runtime_id.first()?,
        })
    }
}

fn fake(handle: &Handle) -> Result<&FakeHandle> {
    handle
        .downcast_ref::<FakeHandle>()
        .ok_or_else(|| Error::os("not a handle of this desktop"))
}

impl Sys for FakeSys {
    fn permissions(&self) -> Permissions {
        self.lock().perms
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        let takes = self.lock().desk.lists_take;
        std::thread::sleep(takes);
        self.moment(desk::When::Listing);
        let list = self.lock().listed();
        self.moment(desk::When::Listed);
        Ok(list)
    }

    fn windows_told_by(&self, pid: u32) -> Option<Vec<WindowInfo>> {
        self.told_by(pid)
    }

    fn still_there(&self, window: u64) -> bool {
        self.lock().windows.iter().any(|w| w.id == window)
    }

    fn hold_window(&self, window: u64, element: Option<Handle>) {
        self.lock().desk.held.set(window, element);
    }

    fn read_window(&self, info: &WindowInfo, _deadline: Duration) -> Result<ReadOut> {
        let window = self.element_of(info);
        let mut s = self.lock();
        s.reads += 1;
        s.trees_grow(info.pid)?;
        if let (Some(event), Some(guard)) = (s.person_at_read.take(), &s.guard) {
            guard.on_event(&event);
        }
        let in_a_step = s.in_a_step;
        if let Some((info, tree)) = s.up_at_read.take_if(|_| in_a_step) {
            s.add_window(info, tree);
        }
        let mut nodes = s
            .trees
            .get(&window)
            .cloned()
            .ok_or_else(|| Error::not_found("the window closed"))?;
        let truncated = s.desk.cut_short(&mut nodes)?;
        let late = s.desk.keeps_fields;
        let handles = nodes
            .iter()
            .map(|n| {
                Arc::new(FakeHandle {
                    window,
                    key: n.runtime_id.first().copied().unwrap_or(0),
                }) as Handle
            })
            .collect();
        Ok(ReadOut {
            nodes,
            handles,
            truncated,
            late,
            ms: 1.0,
        })
    }

    fn running_app(&self, pid: u32) -> Option<Handle> {
        self.app_now(pid)
    }

    fn same_app(&self, one: &Handle, other: &Handle) -> bool {
        FakeSys::is_same_app(one, other)
    }

    fn full_tree(&self, pid: u32) -> Result<Option<bool>> {
        self.switch_stands(pid)
    }

    fn set_full_tree(&self, pid: u32, on: bool) -> Result<bool> {
        self.turn_switch(pid, on)
    }

    fn pattern(&self, handle: &Handle, op: &PatternOp) -> Result<bool> {
        let h = fake(handle)?;
        let mut s = self.lock();
        s.patterns.push((h.key, op.clone()));
        let still_running = s.still_running;
        if s.set_ignored && matches!(op, PatternOp::Set(_)) {
            let hello = FakeHandle {
                window: h.window,
                key: 5,
            };
            s.node_mut(&hello)?.name.push('*');
            return Ok(still_running);
        }
        let n = s.node_mut(h)?;
        match op {
            PatternOp::Invoke => {
                if n.name != "Dead" {
                    n.name.push('*');
                }
            }
            // The pretend reader never shows a password value, like the real one.
            PatternOp::Set(text) => {
                if !n.password {
                    n.value = Some(text.clone());
                }
            }
            PatternOp::Toggle(to) => {
                let now = n.toggle.unwrap_or(0);
                n.toggle = Some(match to {
                    Some(true) => 1,
                    Some(false) => 0,
                    None => 1 - now.min(1),
                });
            }
            PatternOp::Select => n.selected = Some(true),
            PatternOp::Expand(open) => n.expand = Some(if *open { 1 } else { 0 }),
        }
        Ok(still_running)
    }

    fn scroll_into_view(&self, handle: &Handle) {
        let Ok(shown) = fake(handle) else { return };
        let mut s = self.lock();
        s.in_a_step = true;
        for (key, moved, rect) in s.into_view.clone() {
            let window = shown.window;
            if key == shown.key {
                if let Ok(n) = s.node_mut(&FakeHandle { window, key: moved }) {
                    n.rect = rect;
                }
            }
        }
    }

    fn covered(&self, _handle: &Handle, _x: i32, _y: i32) -> Option<bool> {
        let mut s = self.lock();
        match s.up_at_hit.take() {
            Some((1, info, tree)) => s.add_window(info, tree),
            Some((n, info, tree)) => s.up_at_hit = Some((n - 1, info, tree)),
            None => {}
        }
        s.covered
    }

    fn key_window(&self, info: &WindowInfo) -> Keys {
        self.moment(desk::When::Keys);
        let mut s = self.lock();
        match s.up_at_keys.take() {
            Some((1, info, tree)) => s.add_window(info, tree),
            Some((n, info, tree)) => s.up_at_keys = Some((n - 1, info, tree)),
            None => {}
        }
        if s.desk.mute {
            return Keys::Unsure;
        }
        let here = s.keys_to.map(|id| id == info.id).or(s.key_window);
        let subrole = match s.panel_has_the_keys() {
            true => S_FLOATING_WINDOW,
            false => S_STANDARD_WINDOW,
        };
        match here {
            Some(_) => Keys::to_named(here, || Some(subrole.to_string())),
            None => Keys::Untold,
        }
    }

    fn keys_to_a_sheet(&self, info: &WindowInfo) -> Option<bool> {
        let s = self.lock();
        let front = s.windows.iter().find(|w| w.focused);
        let over = front.is_some_and(|w| w.pid == info.pid && w.id != info.id);
        let is_one = s.desk.sheet && (over || s.panel_has_the_keys());
        let told = (!s.desk.keeps_sheets).then_some(is_one);
        drop(s);
        self.moment(desk::When::Sheet);
        told
    }

    fn current_rect(&self, handle: &Handle) -> Result<Rect> {
        let h = fake(handle)?;
        let mut s = self.lock();
        match s.up_at_place.take() {
            Some((1, info, tree)) => s.add_window(info, tree),
            Some((n, info, tree)) => s.up_at_place = Some((n - 1, info, tree)),
            None => {}
        }
        s.node_mut(h).map(|n| n.rect)
    }

    fn set_focus(&self, handle: &Handle) -> Result<()> {
        let h = fake(handle)?;
        let mut s = self.lock();
        s.in_a_step = true;
        s.focus_set.push(h.key);
        s.node_mut(h)?.focused = true;
        Ok(())
    }

    fn focused_is_password(&self) -> Option<bool> {
        let mut s = self.lock();
        if let Some((info, tree)) = s.up_at_read.take() {
            s.add_window(info, tree);
        }
        if s.focused_password_first.is_empty() {
            s.focused_password
        } else {
            s.focused_password_first.remove(0)
        }
    }

    fn bring_to_front(&self, info: &WindowInfo, now: &dyn Fn() -> Result<()>) -> Result<()> {
        let window = self.element_of(info);
        // The app was asked for its windows, which takes its time.
        self.moment(desk::When::Raising);
        now()?;
        let mut s = self.lock();
        let docked = |w: &&mut WindowInfo| w.id == window && w.minimized;
        if let Some(w) = s.windows.iter_mut().find(docked) {
            w.minimized = false;
            drop(s);
            self.moment(desk::When::Undocked);
            now()?;
            s = self.lock();
        }
        s.fronted.push(window);
        if s.refuse_front {
            return Ok(());
        }
        let Some(pos) = s.windows.iter().position(|w| w.id == window) else {
            return Err(Error::not_found("the window closed"));
        };
        let mut w = s.windows.remove(pos);
        for other in &mut s.windows {
            other.focused = false;
        }
        w.focused = true;
        w.minimized = false;
        s.windows.insert(0, w);
        Ok(())
    }

    fn send(&self, events: &[InputEvent]) -> Result<()> {
        let mut s = self.lock();
        if matches!(s.after_sends, Some((n, Then::Fail)) if s.sends >= n) {
            return Err(Error::os("the system did not make input event 1 of 1"));
        }
        s.sent.extend_from_slice(events);
        s.sends += 1;
        let ours = s.windows.iter().any(|w| w.focused && w.pid == 7);
        s.desk.keys(events, ours);
        let paste = parse_chord("cmd+v").map(|keys| chord_plan(&keys));
        if paste.is_ok_and(|keys| keys == events) && !s.paste_ignored {
            if let Some(field) = s.focused() {
                let taken = self.clipboard.now().text;
                let value = &mut s.node_mut(&field)?.value;
                value.get_or_insert_with(String::new).push_str(&taken);
            }
        }
        if s.after_sends.as_ref().is_some_and(|(n, _)| *n == s.sends) {
            match s.after_sends.take() {
                Some((_, Then::Person(event))) => {
                    if let Some(guard) = &s.guard {
                        guard.on_event(&event);
                    }
                }
                Some((_, Then::Window(info, tree))) => s.add_window(info, tree),
                Some((_, Then::Raise(id))) => s.windows.sort_by_key(|w| w.id != id),
                Some((_, Then::Rename(window, key, name))) => {
                    s.node_mut(&FakeHandle { window, key })?.name = name.to_string();
                }
                Some((_, Then::Panic)) => {
                    drop(s);
                    panic!("a bug");
                }
                fail => s.after_sends = fail,
            }
        }
        if s.stop_after_sends == Some(s.sends) {
            if let Some(guard) = &s.guard {
                guard.stop("the stop key was pressed");
            }
        }
        Ok(())
    }

    fn key_down(&self, key: MacKey) -> bool {
        let s = self.lock();
        s.persons_keys.contains(&key.code)
            || s.held()
                .iter()
                .any(|e| matches!(e, InputEvent::Key { code, .. } if *code == key.code))
    }

    fn button_down(&self) -> bool {
        let s = self.lock();
        s.button_before || s.held().iter().any(|e| matches!(e, InputEvent::Up { .. }))
    }

    fn open(&self, target: &OpenTarget) -> Result<()> {
        let mut s = self.lock();
        s.opened.push(target.clone());
        if let Some((info, tree)) = s.open_makes.take() {
            s.add_window(info, tree);
        }
        Ok(())
    }

    fn screens(&self) -> Vec<Rect> {
        self.displays().into_iter().map(|(rect, ..)| rect).collect()
    }

    fn displays(&self) -> Vec<(Rect, f64, bool)> {
        self.lock().desk.monitors.clone()
    }

    fn window_handle(&self, info: &WindowInfo, list: &[WindowInfo]) -> Result<Handle> {
        let window = self.window_like(info, list)?;
        Ok(Arc::new(FakeHandle { window, key: 0 }))
    }

    fn window_place(&self, window: &Handle) -> Result<(Rect, bool)> {
        self.place_of(fake(window)?.window)
    }

    fn put(&self, window: &Handle, to: &Put, now: &dyn Fn() -> Result<()>) -> Result<bool> {
        self.put_window(fake(window)?.window, to, now)
    }

    fn kept_free(&self, _window: &Handle) -> KeptFree {
        self.lock().desk.kept
    }

    fn menu_bar(&self, info: &WindowInfo, _deadline: Duration) -> Result<Vec<MenuNode>> {
        self.bar_of(info.pid)
    }

    fn menu_shows(&self, item: &Handle) -> Result<bool> {
        self.item_shows(item)
    }

    fn menu_below(&self, item: &Handle, _deadline: Duration) -> Result<Option<Vec<MenuNode>>> {
        self.below_item(item)
    }

    fn menu_item(&self, item: &Handle) -> Result<RawNode> {
        self.item_now(item)
    }

    fn menu_op(&self, item: &Handle, op: MenuOp, now: &dyn Fn() -> Result<()>) -> Result<bool> {
        self.item_op(item, op, now)
    }

    fn capture(&self, rect: Rect) -> Result<Shot> {
        self.lock().screen_captures += 1;
        // Two pixels per point, as on a Retina display; all one blue.
        let (width, height) = (rect.w as u32 * 2, rect.h as u32 * 2);
        let rgb = [0u8, 0, 255].repeat(width as usize * height as usize);
        Ok(Shot {
            rgb,
            width,
            height,
            rect,
        })
    }

    fn capture_window(&self, window: u64) -> Result<Shot> {
        let mut s = self.lock();
        s.window_captures.push(window);
        if s.window_null {
            return Err(Error::os("the window could not be captured"));
        }
        let rect = s
            .windows
            .iter()
            .find(|w| w.id == window)
            .map(|w| w.rect)
            .ok_or_else(|| Error::not_found("no window with that id can be captured"))?;
        if s.window_empty {
            return Ok(Shot {
                rgb: Vec::new(),
                width: 0,
                height: 0,
                rect,
            });
        }
        // Two pixels per point; the left half of the window red, the right
        // half green, so a cut shows which part it kept.
        let (width, height) = (rect.w as u32 * 2, rect.h as u32 * 2);
        let mut row = Vec::with_capacity(width as usize * 3);
        for x in 0..width {
            row.extend_from_slice(if x < width / 2 {
                &[255, 0, 0]
            } else {
                &[0, 255, 0]
            });
        }
        Ok(Shot {
            rgb: row.repeat(height as usize),
            width,
            height,
            rect,
        })
    }

    fn start_events(&self, sink: Arc<dyn EventSink>) -> bool {
        self.lock().sink = Some(sink);
        true
    }

    fn start_guard(&self, guard: Arc<Guard>) -> Watch {
        let mut s = self.lock();
        s.guard = Some(guard);
        s.guard_watch.clone()
    }

    fn watch_apps(&self, pids: &[u32]) {
        self.lock().watched = pids.to_vec();
    }

    fn shutdown(&self) {
        self.lock().shut = true;
    }

    fn focused(&self) -> Option<Handle> {
        self.lock().focused().map(|field| Arc::new(field) as Handle)
    }

    fn holds_focus(&self, handle: &Handle) -> bool {
        let s = self.lock();
        let (Ok(field), Some(focus)) = (fake(handle), s.focused()) else {
            return false;
        };
        let tree = &s.trees[&focus.window];
        let at = |key| tree.iter().position(|n| n.runtime_id.first() == Some(&key));
        let (Some(from), Some(to)) = (at(field.key), at(focus.key)) else {
            return false;
        };
        // The parts of an element follow it, and are deeper.
        let part = |n: &RawNode| n.depth > tree[from].depth;
        field.window == focus.window && from <= to && tree[from + 1..=to].iter().all(part)
    }

    fn field_text(&self, handle: &Handle) -> Option<String> {
        let h = fake(handle).ok()?;
        let mut s = self.lock();
        if s.text_hidden {
            return None;
        }
        let node = s.node_mut(h).ok()?;
        if node.password {
            return None;
        }
        Some(node.value.clone().unwrap_or_default())
    }

    fn answers(&self, _pid: u32) -> bool {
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
        Ok(self.lock().programs.clone())
    }
}

impl Clipboard for FakeSys {
    fn lend(&self, text: &str) -> Result<Box<dyn Lent + '_>> {
        let loan = self.clipboard.lend(text)?;
        let then = self.lock().at_lend.take();
        if let Some(then) = then {
            then(self);
        }
        Ok(loan)
    }
}
