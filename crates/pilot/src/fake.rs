//! A small desktop that exists only in memory.
//!
//! The pilot's tests and `deskhawk-pilot --desktop fake` run against this
//! and never touch a real window, the mouse or the keyboard. It holds one
//! window, "DeskHawk Fixture" (the title of the real test window), with a
//! name field, an Add button, a Done checkbox, a list and a counter, and it
//! keeps a timeline the way a real backend does.

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::{
    Change, ChangeKind, ColorShare, Desktop, Effect, Element, Error, ErrorCode, FindHit, Look,
    LookTarget, Mark, MarkedLook, Query, Rect, Result, RunState, Scope, SeeOptions, Snapshot,
    Status, Step, StepResult, Target, WaitResult, WaitUntil, WindowInfo, WindowSel, MAX_WAIT_MS,
};

use crate::frames::{self, Rgb};

/// The ref of the name field in the fixture window.
pub const NAME_REF: &str = "e1";
/// The ref of the Add button.
pub const ADD_REF: &str = "e2";
/// The ref of the Done checkbox.
pub const DONE_REF: &str = "e3";
/// The ref of the list.
pub const LIST_REF: &str = "e4";
/// The ref of the counter text.
pub const COUNT_REF: &str = "e5";

const MAIN_ID: u64 = 0x10;
const DIALOG_ID: u64 = 0x20;

struct Win {
    info: WindowInfo,
    generation: u64,
    elements: Vec<Element>,
}

struct Inner {
    state: RunState,
    reason: Option<String>,
    seq: u64,
    timeline: Vec<Change>,
    last_change: Instant,
    /// When a wait for any change last returned with one.
    change_seen: Option<Instant>,
    /// When changes were last read from the timeline.
    changes_read: Option<Instant>,
    /// Front to back; the first one is focused.
    windows: Vec<Win>,
    /// A window in front that is not in the list, by its id.
    unlisted_front: Option<u64>,
    next_ref: u32,
    items: u32,
    act_calls: usize,
    steps_run: usize,
    look_calls: usize,
    marked_look_calls: usize,
    acted_refs: Vec<String>,
}

/// The fake desktop. Every method is safe to call from any thread.
pub struct FakeDesktop {
    inner: Mutex<Inner>,
    changed: Condvar,
    started: Instant,
    marks: bool,
}

fn element(r: &str, role: &str, name: &str, rect: Rect, actions: &[&str]) -> Element {
    Element {
        r: r.to_string(),
        role: role.to_string(),
        name: name.to_string(),
        value: None,
        rect,
        depth: 1,
        enabled: true,
        focused: false,
        offscreen: false,
        password: false,
        states: Vec::new(),
        actions: actions.iter().map(|a| a.to_string()).collect(),
        aid: String::new(),
    }
}

fn main_window() -> Win {
    let mut name = element(
        NAME_REF,
        "edit",
        "Name",
        Rect::new(120, 140, 300, 24),
        &["set"],
    );
    name.value = Some(String::new());
    name.focused = true;
    let mut done = element(
        DONE_REF,
        "checkbox",
        "Done",
        Rect::new(520, 140, 80, 24),
        &["toggle"],
    );
    done.states = vec!["unchecked".to_string()];
    Win {
        info: WindowInfo {
            id: MAIN_ID,
            title: crate::mock::FIXTURE_TITLE.to_string(),
            app: "fixture".to_string(),
            pid: 4242,
            rect: Rect::new(100, 100, 640, 480),
            focused: true,
            minimized: false,
            accessible: true,
        },
        generation: 1,
        elements: vec![
            name,
            element(
                ADD_REF,
                "button",
                "Add",
                Rect::new(430, 140, 80, 24),
                &["invoke"],
            ),
            done,
            element(
                LIST_REF,
                "list",
                "Items",
                Rect::new(120, 180, 480, 300),
                &["scroll"],
            ),
            element(
                COUNT_REF,
                "text",
                "Count: 0",
                Rect::new(120, 500, 200, 20),
                &[],
            ),
        ],
    }
}

impl Default for FakeDesktop {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeDesktop {
    pub fn new() -> Self {
        Self::build(true)
    }

    /// A fake whose `look_marked` answers `Unsupported`, like a backend that
    /// cannot draw marks.
    pub fn without_marks() -> Self {
        Self::build(false)
    }

    fn build(marks: bool) -> Self {
        let now = Instant::now();
        Self {
            inner: Mutex::new(Inner {
                state: RunState::Ready,
                reason: None,
                seq: 0,
                timeline: Vec::new(),
                last_change: now,
                change_seen: None,
                changes_read: None,
                windows: vec![main_window()],
                unlisted_front: None,
                next_ref: 6,
                items: 0,
                act_calls: 0,
                steps_run: 0,
                look_calls: 0,
                marked_look_calls: 0,
                acted_refs: Vec::new(),
            }),
            changed: Condvar::new(),
            started: now,
            marks,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic in another test thread must not take the fake down with it.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn push(&self, inner: &mut Inner, window: u64, kind: ChangeKind) {
        inner.seq += 1;
        inner.last_change = Instant::now();
        let change = Change {
            seq: inner.seq,
            t_ms: self.started.elapsed().as_millis() as u64,
            window,
            kind,
        };
        inner.timeline.push(change);
        self.changed.notify_all();
    }

    // ------------------------------------------------------------ test hooks

    /// Open a dialog with OK and Cancel in front of the fixture window.
    pub fn open_dialog(&self, title: &str) {
        let mut inner = self.lock();
        if inner.windows.iter().any(|w| w.info.id == DIALOG_ID) {
            return;
        }
        let ok_ref = format!("e{}", inner.next_ref);
        let cancel_ref = format!("e{}", inner.next_ref + 1);
        inner.next_ref += 2;
        for w in &mut inner.windows {
            w.info.focused = false;
        }
        let win = Win {
            info: WindowInfo {
                id: DIALOG_ID,
                title: title.to_string(),
                app: "fixture".to_string(),
                pid: 4242,
                rect: Rect::new(260, 240, 320, 160),
                focused: true,
                minimized: false,
                accessible: true,
            },
            generation: 1,
            elements: vec![
                element(
                    &ok_ref,
                    "button",
                    "OK",
                    Rect::new(300, 340, 90, 30),
                    &["invoke"],
                ),
                element(
                    &cancel_ref,
                    "button",
                    "Cancel",
                    Rect::new(410, 340, 90, 30),
                    &["invoke"],
                ),
            ],
        };
        inner.windows.insert(0, win);
        self.push(
            &mut inner,
            DIALOG_ID,
            ChangeKind::WindowOpened {
                title: title.to_string(),
                app: "fixture".to_string(),
            },
        );
        self.push(
            &mut inner,
            DIALOG_ID,
            ChangeKind::WindowFocused {
                title: title.to_string(),
                app: "fixture".to_string(),
            },
        );
    }

    /// Put a window that is not in the list in front of all the others.
    pub fn cover(&self, id: u64) {
        let mut inner = self.lock();
        for w in &mut inner.windows {
            w.info.focused = false;
        }
        inner.unlisted_front = Some(id);
    }

    /// Close the dialog, if one is open.
    pub fn close_dialog(&self) {
        let mut inner = self.lock();
        self.close_dialog_locked(&mut inner);
    }

    fn close_dialog_locked(&self, inner: &mut Inner) {
        let Some(pos) = inner.windows.iter().position(|w| w.info.id == DIALOG_ID) else {
            return;
        };
        let gone = inner.windows.remove(pos);
        if let Some(front) = inner.windows.first_mut() {
            front.info.focused = true;
        }
        self.push(
            inner,
            DIALOG_ID,
            ChangeKind::WindowClosed {
                title: gone.info.title,
                app: gone.info.app,
            },
        );
        let front = inner
            .windows
            .first()
            .map(|w| (w.info.id, w.info.title.clone(), w.info.app.clone()));
        if let Some((id, title, app)) = front {
            self.push(inner, id, ChangeKind::WindowFocused { title, app });
        }
    }

    /// Put the engine in a state, as the stop key or the person's own input
    /// would. This is the test's hand, not something the pilot can reach: the
    /// `Desktop` trait has no resume.
    pub fn set_run_state(&self, state: RunState, reason: Option<&str>) {
        let mut inner = self.lock();
        inner.state = state;
        inner.reason = reason.map(str::to_string);
        self.changed.notify_all();
    }

    /// Add one timeline entry that carries a note.
    pub fn note(&self, text: &str) {
        let mut inner = self.lock();
        self.push(
            &mut inner,
            MAIN_ID,
            ChangeKind::Note {
                text: text.to_string(),
            },
        );
    }

    /// Add `n` timeline entries at once.
    pub fn burst(&self, n: usize) {
        let mut inner = self.lock();
        for i in 0..n {
            self.push(
                &mut inner,
                MAIN_ID,
                ChangeKind::Note {
                    text: format!("burst {}", i + 1),
                },
            );
        }
    }

    /// When a wait for any change last returned with one, and when changes were
    /// last read from the timeline.
    pub fn change_times(&self) -> (Option<Instant>, Option<Instant>) {
        let inner = self.lock();
        (inner.change_seen, inner.changes_read)
    }

    /// How many times `act` was called at all.
    pub fn act_calls(&self) -> usize {
        self.lock().act_calls
    }

    /// How many steps actually ran (were not refused or skipped).
    pub fn steps_run(&self) -> usize {
        self.lock().steps_run
    }

    /// The refs that steps were run on, in order.
    pub fn acted_refs(&self) -> Vec<String> {
        self.lock().acted_refs.clone()
    }

    pub fn look_calls(&self) -> usize {
        self.lock().look_calls
    }

    pub fn marked_look_calls(&self) -> usize {
        self.lock().marked_look_calls
    }

    /// Items added to the list so far.
    pub fn item_count(&self) -> u32 {
        self.lock().items
    }

    // ------------------------------------------------------------- internals

    fn pick<'a>(inner: &'a Inner, sel: &WindowSel) -> Result<&'a Win> {
        let found = match sel {
            WindowSel::Focused => inner.windows.first(),
            WindowSel::Id(id) => inner.windows.iter().find(|w| w.info.id == *id),
            WindowSel::Title(t) => {
                let t = t.to_lowercase();
                inner
                    .windows
                    .iter()
                    .find(|w| w.info.title.to_lowercase().contains(&t))
            }
            WindowSel::All => return Err(Error::invalid("one window is needed here, not all")),
        };
        found.ok_or_else(|| Error::not_found("no such window"))
    }

    fn matches(e: &Element, q: &Query) -> bool {
        if let Some(role) = &q.role {
            if !e.role.eq_ignore_ascii_case(role) {
                return false;
            }
        }
        let t = q.text.to_lowercase();
        t.is_empty()
            || e.name.to_lowercase().contains(&t)
            || e.aid.to_lowercase().contains(&t)
            || (!e.password
                && e.value
                    .as_deref()
                    .map(|v| v.to_lowercase().contains(&t))
                    .unwrap_or(false))
    }

    fn windows_for<'a>(inner: &'a Inner, sel: &WindowSel) -> Vec<&'a Win> {
        match sel {
            WindowSel::All => inner.windows.iter().collect(),
            other => Self::pick(inner, other).ok().into_iter().collect(),
        }
    }

    fn element_exists(inner: &Inner, q: &Query) -> bool {
        Self::windows_for(inner, &q.window)
            .iter()
            .any(|w| w.elements.iter().any(|e| Self::matches(e, q)))
    }

    fn condition_met(inner: &Inner, since: u64, until: &WaitUntil) -> bool {
        match until {
            WaitUntil::AnyChange => inner.seq > since,
            WaitUntil::Quiet { ms } => inner.last_change.elapsed() >= Duration::from_millis(*ms),
            WaitUntil::Element { query, present } => Self::element_exists(inner, query) == *present,
            WaitUntil::Text { contains, window } => {
                let q = Query {
                    text: contains.clone(),
                    role: None,
                    window: window.clone(),
                };
                Self::element_exists(inner, &q)
            }
            WaitUntil::Window {
                title_contains,
                present,
            } => {
                let t = title_contains.to_lowercase();
                inner
                    .windows
                    .iter()
                    .any(|w| w.info.title.to_lowercase().contains(&t))
                    == *present
            }
        }
    }

    fn find_element<'a>(inner: &'a mut Inner, r: &str) -> Option<(u64, &'a mut Element)> {
        for w in &mut inner.windows {
            let id = w.info.id;
            if let Some(e) = w.elements.iter_mut().find(|e| e.r == r) {
                return Some((id, e));
            }
        }
        None
    }

    /// Press a button by ref. Returns the route used.
    fn press(&self, inner: &mut Inner, r: &str) -> Result<&'static str> {
        let (window, role, name) = match Self::find_element(inner, r) {
            Some((id, e)) => (id, e.role.clone(), e.name.clone()),
            None => return Err(Error::stale(format!("{r} is not on screen"))),
        };
        if role != "button" {
            return Err(Error::refused(format!(
                "{r} is a {role}; it cannot be pressed"
            )));
        }
        if window == DIALOG_ID {
            // OK and Cancel both close the dialog.
            let _ = name;
            self.close_dialog_locked(inner);
            return Ok("pattern");
        }
        // The Add button: one more list item, named after the Name field.
        inner.items += 1;
        let n = inner.items;
        let typed = inner
            .windows
            .iter()
            .flat_map(|w| w.elements.iter())
            .find(|e| e.r == NAME_REF)
            .and_then(|e| e.value.clone())
            .unwrap_or_default();
        let label = if typed.trim().is_empty() {
            format!("Item {n}")
        } else {
            typed
        };
        let item_ref = format!("e{}", inner.next_ref);
        inner.next_ref += 1;
        let mut item = element(
            &item_ref,
            "listitem",
            &label,
            Rect::new(124, 184 + 22 * (n as i32 - 1), 470, 20),
            &["select"],
        );
        item.depth = 2;
        if let Some(w) = inner.windows.iter_mut().find(|w| w.info.id == MAIN_ID) {
            w.elements.push(item.clone());
            w.generation += 1;
        }
        self.push(inner, MAIN_ID, ChangeKind::ElementAdded { element: item });
        let (from, to) = (format!("Count: {}", n - 1), format!("Count: {n}"));
        if let Some((_, e)) = Self::find_element(inner, COUNT_REF) {
            e.name = to.clone();
        }
        self.push(
            inner,
            MAIN_ID,
            ChangeKind::ElementChanged {
                r: COUNT_REF.to_string(),
                role: "text".to_string(),
                name: to.clone(),
                field: "name".to_string(),
                from,
                to,
            },
        );
        Ok("pattern")
    }

    fn set_text(&self, inner: &mut Inner, r: &str, text: &str, append: bool) -> Result<()> {
        let (window, role, name, from, to) = match Self::find_element(inner, r) {
            Some((id, e)) => {
                if e.role != "edit" {
                    return Err(Error::refused(format!(
                        "{r} is a {}; it takes no text",
                        e.role
                    )));
                }
                let from = e.value.clone().unwrap_or_default();
                let to = if append {
                    format!("{from}{text}")
                } else {
                    text.to_string()
                };
                e.value = Some(to.clone());
                (id, e.role.clone(), e.name.clone(), from, to)
            }
            None => return Err(Error::stale(format!("{r} is not on screen"))),
        };
        if from != to {
            self.push(
                inner,
                window,
                ChangeKind::ElementChanged {
                    r: r.to_string(),
                    role,
                    name,
                    field: "value".to_string(),
                    from,
                    to,
                },
            );
        }
        Ok(())
    }

    fn toggle(&self, inner: &mut Inner, r: &str, to: Option<bool>) -> Result<bool> {
        let (window, role, name, from, now) = match Self::find_element(inner, r) {
            Some((id, e)) => {
                if e.role != "checkbox" {
                    return Err(Error::refused(format!(
                        "{r} is a {}; it cannot be toggled",
                        e.role
                    )));
                }
                let was = e.states.iter().any(|s| s == "checked");
                let want = to.unwrap_or(!was);
                e.states = vec![if want { "checked" } else { "unchecked" }.to_string()];
                (id, e.role.clone(), e.name.clone(), was, want)
            }
            None => return Err(Error::stale(format!("{r} is not on screen"))),
        };
        if from != now {
            let word = |b: bool| if b { "checked" } else { "unchecked" }.to_string();
            self.push(
                inner,
                window,
                ChangeKind::ElementChanged {
                    r: r.to_string(),
                    role,
                    name,
                    field: "states".to_string(),
                    from: word(from),
                    to: word(now),
                },
            );
        }
        Ok(from != now)
    }

    /// Run one step. Returns the echo, the route, and whether something changed.
    fn run_step(&self, step: &Step) -> (String, &'static str, Result<bool>) {
        match step {
            Step::Invoke { target } => {
                let mut inner = self.lock();
                inner.acted_refs.push(target.clone());
                let r = self.press(&mut inner, target);
                (format!("invoke {target}"), "pattern", r.map(|_| true))
            }
            Step::Click {
                target: Target::Ref(target),
                ..
            } => {
                let mut inner = self.lock();
                inner.acted_refs.push(target.clone());
                let role = Self::find_element(&mut inner, target).map(|(_, e)| e.role.clone());
                let r = match role.as_deref() {
                    Some("button") => self.press(&mut inner, target).map(|_| true),
                    Some("checkbox") => self.toggle(&mut inner, target, None),
                    Some(_) => Ok(false),
                    None => Err(Error::stale(format!("{target} is not on screen"))),
                };
                (format!("click {target}"), "input", r)
            }
            Step::Click {
                target: Target::Point { .. },
                ..
            } => (
                "click point".to_string(),
                "none",
                Err(Error::refused("the fake desktop takes refs only")),
            ),
            // The pilot's tools have no such steps.
            Step::Hover { .. } | Step::Drag { .. } | Step::Hold { .. } => (
                "pointer".to_string(),
                "none",
                Err(Error::unsupported(
                    "the fake desktop has no hover, drag or hold",
                )),
            ),
            Step::Set { target, text } => {
                let mut inner = self.lock();
                inner.acted_refs.push(target.clone());
                let r = self.set_text(&mut inner, target, text, false);
                (
                    format!("set {target} ({} chars)", text.chars().count()),
                    "pattern",
                    r.map(|_| true),
                )
            }
            Step::Type { text, into } => {
                let target = into.clone().unwrap_or_else(|| NAME_REF.to_string());
                let mut inner = self.lock();
                inner.acted_refs.push(target.clone());
                let r = self.set_text(&mut inner, &target, text, true);
                (
                    format!("type {} chars into {target}", text.chars().count()),
                    "input",
                    r.map(|_| true),
                )
            }
            Step::Toggle { target, to } => {
                let mut inner = self.lock();
                inner.acted_refs.push(target.clone());
                let r = self.toggle(&mut inner, target, *to);
                (format!("toggle {target}"), "pattern", r)
            }
            Step::Key { chord } => (format!("key {chord}"), "input", Ok(false)),
            Step::Scroll { target, dy, .. } => {
                let name = match target {
                    Target::Ref(r) => r.clone(),
                    Target::Point { .. } => "point".to_string(),
                };
                (format!("scroll {name} {dy}"), "input", Ok(false))
            }
            Step::Select { target } => (format!("select {target}"), "pattern", Ok(false)),
            Step::Expand { target, .. } => (format!("expand {target}"), "pattern", Ok(false)),
            Step::Focus { window } => {
                let mut inner = self.lock();
                let id = Self::pick(&inner, window).map(|w| w.info.id);
                let r = match id {
                    Ok(id) => {
                        let moved = inner.windows.first().map(|w| w.info.id) != Some(id);
                        if moved {
                            if let Some(pos) = inner.windows.iter().position(|w| w.info.id == id) {
                                let win = inner.windows.remove(pos);
                                inner.windows.insert(0, win);
                            }
                            for (i, w) in inner.windows.iter_mut().enumerate() {
                                w.info.focused = i == 0;
                            }
                            let front = inner
                                .windows
                                .first()
                                .map(|w| (w.info.title.clone(), w.info.app.clone()));
                            if let Some((title, app)) = front {
                                self.push(&mut inner, id, ChangeKind::WindowFocused { title, app });
                            }
                        }
                        Ok(moved)
                    }
                    Err(e) => Err(e),
                };
                ("focus window".to_string(), "pattern", r)
            }
            Step::Open { .. } => (
                "open".to_string(),
                "none",
                Err(Error::unsupported("the fake desktop opens nothing")),
            ),
            Step::Arrange { .. } | Step::Menu { .. } => (
                "window step".to_string(),
                "none",
                Err(Error::unsupported(
                    "the fake desktop moves no window and has no menu",
                )),
            ),
            Step::Wait { ms } => {
                std::thread::sleep(Duration::from_millis((*ms).min(2_000)));
                (format!("wait {ms}ms"), "wait", Ok(false))
            }
            Step::WaitFor { until, timeout_ms } => {
                let since = self.lock().seq;
                let r = match self.wait(since, until, *timeout_ms) {
                    Ok(w) if w.met => Ok(true),
                    Ok(_) => Err(Error::timeout(until.unmet(
                        "the condition was not met within",
                        (*timeout_ms).min(MAX_WAIT_MS),
                    ))),
                    Err(e) => Err(e),
                };
                ("wait_for".to_string(), "wait", r)
            }
            // The pilot's tools have no such step.
            Step::Paste { .. } => (
                "paste".to_string(),
                "none",
                Err(Error::unsupported("the fake desktop has no clipboard")),
            ),
        }
    }

    fn picture(&self, inner: &Inner, max_px: u32) -> Result<Look> {
        // A small picture whose bytes change whenever the scene does.
        let (w, h) = (160u32, 120u32);
        let dialog = inner.windows.iter().any(|win| win.info.id == DIALOG_ID);
        let base: [u8; 3] = if dialog {
            [200, 205, 220]
        } else {
            [236, 236, 236]
        };
        let band = (inner.items.min(10) * 8 + 4).min(h);
        let checked = inner
            .windows
            .iter()
            .flat_map(|win| win.elements.iter())
            .any(|e| e.r == DONE_REF && e.states.iter().any(|s| s == "checked"));
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                if y < band {
                    data.extend_from_slice(&[40, 90, 200]);
                } else if checked && x < 12 && y >= h - 12 {
                    data.extend_from_slice(&[30, 160, 60]);
                } else {
                    data.extend_from_slice(&base);
                }
            }
        }
        let full = Rgb {
            width: w,
            height: h,
            data,
        };
        let (fw, fh) = frames::fit(w, h, max_px);
        let scaled = frames::scale_down(&full, fw, fh);
        let png = frames::encode_png(&scaled).map_err(Error::os)?;
        let rect = inner
            .windows
            .first()
            .map(|win| win.info.rect)
            .unwrap_or_default();
        Ok(Look {
            png,
            rect,
            width: scaled.width,
            height: scaled.height,
            colors: vec![ColorShare {
                hex: "#ECECEC".to_string(),
                name: "light grey".to_string(),
                share: 0.8,
            }],
        })
    }
}

impl Desktop for FakeDesktop {
    fn status(&self) -> Status {
        let inner = self.lock();
        let mut capabilities: Vec<String> = ["see", "find", "act", "timeline", "look"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        if self.marks {
            capabilities.push("marks".to_string());
        }
        Status {
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: "fake".to_string(),
            state: inner.state,
            reason: inner.reason.clone(),
            capabilities,
            seq: inner.seq,
            tracked_windows: inner.windows.len(),
        }
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(self.lock().windows.iter().map(|w| w.info.clone()).collect())
    }

    /// The dialog belongs to the fixture window.
    fn owner_of(&self, window: u64) -> Option<u64> {
        let open = self.lock().windows.iter().any(|w| w.info.id == window);
        (open && window == DIALOG_ID).then_some(MAIN_ID)
    }

    fn front(&self) -> Option<u64> {
        let inner = self.lock();
        let listed = inner.windows.iter().find(|w| w.info.focused);
        inner.unlisted_front.or(listed.map(|w| w.info.id))
    }

    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let inner = self.lock();
        let win = Self::pick(&inner, window)?;
        let total = win.elements.len();
        let mut elements: Vec<Element> = win
            .elements
            .iter()
            .filter(|e| opts.offscreen || !e.offscreen)
            .filter(|e| match opts.scope {
                Scope::All => true,
                Scope::Interactive => !e.actions.is_empty() || e.focused || e.role == "text",
                Scope::Text => {
                    !e.name.is_empty() || e.value.as_deref().map(|v| !v.is_empty()).unwrap_or(false)
                }
            })
            .cloned()
            .collect();
        let truncated = elements.len() > opts.max;
        elements.truncate(opts.max);
        Ok(Snapshot {
            window: win.info.clone(),
            generation: win.generation,
            elements,
            total,
            truncated,
            read_ms: 0.0,
            has_tree: true,
        })
    }

    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        let inner = self.lock();
        if !matches!(query.window, WindowSel::All) {
            Self::pick(&inner, &query.window)?;
        }
        let mut hits = Vec::new();
        for win in Self::windows_for(&inner, &query.window) {
            for e in &win.elements {
                if Self::matches(e, query) {
                    hits.push(FindHit {
                        window: win.info.clone(),
                        element: e.clone(),
                    });
                }
            }
        }
        hits.truncate(max);
        Ok(hits)
    }

    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.lock().act_calls += 1;
        let mut results = Vec::with_capacity(steps.len());
        let mut failed = false;
        for (index, step) in steps.iter().enumerate() {
            if failed && stop_on_error {
                results.push(StepResult {
                    index,
                    step: "skipped".to_string(),
                    effect: Effect::Skipped,
                    route: "none".to_string(),
                    detail: "an earlier step failed".to_string(),
                    error: None,
                    changes: Vec::new(),
                    ms: 0.0,
                    window: None,
                });
                continue;
            }
            let (state, before) = {
                let inner = self.lock();
                (inner.state, inner.seq)
            };
            if state != RunState::Ready {
                let (code, word) = match state {
                    RunState::Stopped => (ErrorCode::Stopped, "the engine is stopped"),
                    _ => (ErrorCode::Paused, "the person is using the PC"),
                };
                results.push(StepResult {
                    index,
                    step: "refused".to_string(),
                    effect: Effect::Refused,
                    route: "none".to_string(),
                    detail: word.to_string(),
                    error: Some(code),
                    changes: Vec::new(),
                    ms: 0.0,
                    window: None,
                });
                failed = true;
                continue;
            }
            let began = Instant::now();
            let (echo, route, outcome) = self.run_step(step);
            let changes = {
                let mut inner = self.lock();
                inner.steps_run += 1;
                inner
                    .timeline
                    .iter()
                    .filter(|c| c.seq > before)
                    .cloned()
                    .collect::<Vec<_>>()
            };
            let ms = began.elapsed().as_secs_f64() * 1000.0;
            let result = match outcome {
                Ok(changed) => StepResult {
                    index,
                    step: echo,
                    effect: if changed || !changes.is_empty() {
                        Effect::Confirmed
                    } else {
                        Effect::NoChange
                    },
                    route: route.to_string(),
                    detail: String::new(),
                    error: None,
                    changes,
                    ms,
                    window: None,
                },
                Err(e) => {
                    failed = true;
                    StepResult {
                        index,
                        step: echo,
                        effect: if e.code == ErrorCode::Refused {
                            Effect::Refused
                        } else {
                            Effect::Failed
                        },
                        route: "none".to_string(),
                        detail: e.message,
                        error: Some(e.code),
                        changes,
                        ms,
                        window: None,
                    }
                }
            };
            results.push(result);
        }
        results
    }

    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        let mut inner = self.lock();
        if inner.seq > since {
            inner.changes_read = Some(Instant::now());
        }
        (
            inner
                .timeline
                .iter()
                .filter(|c| c.seq > since)
                .cloned()
                .collect(),
            inner.seq,
        )
    }

    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        let began = Instant::now();
        let deadline = began + Duration::from_millis(timeout_ms.min(MAX_WAIT_MS));
        let mut inner = self.lock();
        loop {
            let met = Self::condition_met(&inner, since, until);
            let now = Instant::now();
            if met || now >= deadline {
                if met && matches!(until, WaitUntil::AnyChange) {
                    inner.change_seen = Some(now);
                }
                return Ok(WaitResult {
                    met,
                    changes: inner
                        .timeline
                        .iter()
                        .filter(|c| c.seq > since)
                        .cloned()
                        .collect(),
                    seq: inner.seq,
                    waited_ms: began.elapsed().as_millis() as u64,
                });
            }
            // "Quiet" turns true with time alone, so it is polled.
            let mut nap = deadline - now;
            if matches!(until, WaitUntil::Quiet { .. }) {
                nap = nap.min(Duration::from_millis(10));
            }
            inner = match self.changed.wait_timeout(inner, nap) {
                Ok((guard, _)) => guard,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }

    fn look(&self, _target: &LookTarget, max_px: u32) -> Result<Look> {
        let mut inner = self.lock();
        inner.look_calls += 1;
        self.picture(&inner, max_px)
    }

    fn look_marked(&self, _target: &LookTarget, max_px: u32) -> Result<MarkedLook> {
        let mut inner = self.lock();
        inner.marked_look_calls += 1;
        if !self.marks {
            return Err(Error::unsupported("this backend cannot draw marks"));
        }
        let look = self.picture(&inner, max_px)?;
        // Two marks: the first two controls of the focused window that can be pressed or toggled.
        let marks = inner
            .windows
            .first()
            .map(|w| {
                w.elements
                    .iter()
                    .filter(|e| e.actions.iter().any(|a| a == "invoke" || a == "toggle"))
                    .take(2)
                    .enumerate()
                    .map(|(i, e)| Mark {
                        n: i as u32 + 1,
                        r: e.r.clone(),
                        rect: e.rect,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Ok(MarkedLook { look, marks })
    }

    fn stop(&self, reason: &str) {
        let mut inner = self.lock();
        inner.state = RunState::Stopped;
        inner.reason = Some(reason.to_string());
        self.push(
            &mut inner,
            0,
            ChangeKind::Note {
                text: "engine stopped".to_string(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn add_makes_an_item_and_two_changes() {
        let d = FakeDesktop::new();
        let r = d.act(
            &[Step::Invoke {
                target: ADD_REF.into(),
            }],
            true,
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].effect, Effect::Confirmed);
        assert_eq!(r[0].changes.len(), 2);
        assert_eq!(d.item_count(), 1);
        let hits = d
            .find(
                &Query {
                    text: "Count: 1".into(),
                    role: None,
                    window: WindowSel::Focused,
                },
                5,
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn find_and_see_answer() {
        let d = FakeDesktop::new();
        let hits = d
            .find(
                &Query {
                    text: "add".into(),
                    role: Some("button".into()),
                    window: WindowSel::All,
                },
                5,
            )
            .unwrap();
        assert_eq!(hits[0].element.r, ADD_REF);
        let snap = d.see(&WindowSel::Focused, &SeeOptions::default()).unwrap();
        assert_eq!(snap.window.title, "DeskHawk Fixture");
        assert!(snap.elements.len() >= 4);
        assert!(d.see(&WindowSel::All, &SeeOptions::default()).is_err());
    }

    #[test]
    fn a_stopped_fake_refuses_and_runs_nothing() {
        let d = FakeDesktop::new();
        d.stop("test");
        let r = d.act(
            &[Step::Invoke {
                target: ADD_REF.into(),
            }],
            true,
        );
        assert_eq!(r[0].effect, Effect::Refused);
        assert_eq!(r[0].error, Some(ErrorCode::Stopped));
        assert_eq!(d.steps_run(), 0);
        assert_eq!(d.item_count(), 0);
    }

    #[test]
    fn wait_returns_when_something_changes() {
        let d = Arc::new(FakeDesktop::new());
        let d2 = Arc::clone(&d);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            d2.note("hello");
        });
        let began = Instant::now();
        let w = d.wait(0, &WaitUntil::AnyChange, 5_000).unwrap();
        assert!(w.met);
        assert_eq!(w.changes.len(), 1);
        assert!(began.elapsed() < Duration::from_millis(2_000));
        t.join().unwrap();
        let none = d.wait(w.seq, &WaitUntil::AnyChange, 20).unwrap();
        assert!(!none.met);
    }

    #[test]
    fn dialog_opens_focused_and_closes_on_ok() {
        let d = FakeDesktop::new();
        d.open_dialog("Save As");
        let snap = d.see(&WindowSel::Focused, &SeeOptions::default()).unwrap();
        assert_eq!(snap.window.title, "Save As");
        let ok = snap
            .elements
            .iter()
            .find(|e| e.name == "OK")
            .unwrap()
            .r
            .clone();
        let r = d.act(&[Step::Invoke { target: ok }], true);
        assert_eq!(r[0].effect, Effect::Confirmed);
        assert_eq!(
            d.see(&WindowSel::Focused, &SeeOptions::default())
                .unwrap()
                .window
                .title,
            "DeskHawk Fixture"
        );
    }

    #[test]
    fn look_changes_with_the_scene_and_marks_are_two() {
        let d = FakeDesktop::new();
        let a = d
            .look(&LookTarget::Window(WindowSel::Focused), 512)
            .unwrap();
        let b = d
            .look(&LookTarget::Window(WindowSel::Focused), 512)
            .unwrap();
        assert_eq!(a.png, b.png);
        d.act(
            &[Step::Invoke {
                target: ADD_REF.into(),
            }],
            true,
        );
        let c = d
            .look(&LookTarget::Window(WindowSel::Focused), 512)
            .unwrap();
        assert_ne!(a.png, c.png);
        let small = d.look(&LookTarget::Screen, 80).unwrap();
        assert_eq!((small.width, small.height), (80, 60));

        let m = d
            .look_marked(&LookTarget::Window(WindowSel::Focused), 512)
            .unwrap();
        assert_eq!(m.marks.len(), 2);
        assert_eq!((m.marks[0].n, m.marks[0].r.as_str()), (1, ADD_REF));
        assert_eq!((m.marks[1].n, m.marks[1].r.as_str()), (2, DONE_REF));

        let plain = FakeDesktop::without_marks();
        let err = plain.look_marked(&LookTarget::Screen, 512).unwrap_err();
        assert_eq!(err.code, ErrorCode::Unsupported);
    }
}
