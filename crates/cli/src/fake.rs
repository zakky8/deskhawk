//! A desktop that lives in memory, for tests and for `--fake`.
//!
//! Two windows with a handful of controls that behave like the fixture app:
//! a button that counts, an edit, a checkbox that enables a second button, a
//! list and a password field. `act` changes them and writes the timeline.
//! It touches nothing outside this process.

use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::place::{fits_in_call, numbered, Display};
use deskhawk_core::{
    drag_echo, Anywhere, Bounds, Change, ChangeKind, ColorShare, Desktop, Effect, Element,
    ElementColors, Error, ErrorCode, FindHit, Look, LookTarget, MouseButton, Program, Query, Rect,
    Result, RunState, Scope, SeeOptions, Snapshot, Status, Step, StepResult, Target, WaitResult,
    WaitUntil, WindowInfo, WindowSel, MAX_DRAG_VIA, MAX_HOLD_MS, MAX_STEPS, MAX_WAIT_MS,
    MIN_HOLD_MS,
};

mod desk;

pub const EDITOR_ID: u64 = 0x1001;
pub const NOTES_ID: u64 = 0x1002;

/// How long the pretend pointer stays at each place of a drag, and how often
/// a hold looks around.
const TICK: Duration = Duration::from_millis(10);

pub struct FakeDesktop {
    inner: Mutex<Inner>,
    changed: Condvar,
    started: Instant,
    /// Happens once: in the middle of the next `drag` or `hold`, or before
    /// the input of another step under a limit or a program opened by name.
    #[cfg(test)]
    midway: Mutex<Option<Midway>>,
    /// How many drags and holds got here.
    #[cfg(test)]
    long_steps: AtomicUsize,
    /// Set by [`Desktop::end_input`].
    #[cfg(test)]
    input_ended: Mutex<Option<Duration>>,
}

#[cfg(test)]
type Midway = Box<dyn FnOnce(&FakeDesktop) + Send>;

struct FakeWindow {
    info: WindowInfo,
    elements: Vec<Element>,
    generation: u64,
}

struct Inner {
    /// Front to back.
    windows: Vec<FakeWindow>,
    timeline: Vec<Change>,
    last_change: Instant,
    counter: u32,
    stopped: Option<String>,
    next_window: u64,
    seen: HashSet<u64>,
    /// Which window owns which, by the owned one's id.
    owners: HashMap<u64, u64>,
    /// A window in front that is not in the list, by its id.
    unlisted_front: Option<u64>,
    /// The pretend clipboard, and how often something was put on it.
    copied: Copied,
    copies: u64,
    /// The person uses the mouse or keyboard until then.
    busy_until: Option<Instant>,
    keeps_clipboard: bool,
    /// The monitors, and what goes with windows besides their controls.
    desk: desk::Desk,
}

/// What is on the pretend clipboard. A paste puts it back, so it looks the
/// same before and after one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Copied {
    Text(String),
    /// Text that its owner marked as not for viewers.
    #[cfg(test)]
    Private(String),
    #[cfg(test)]
    Picture,
}

/// The installed programs of the fake desktop. Two have the same name, and
/// for one it is not known what it starts.
fn fake_programs() -> Vec<Program> {
    [
        ("Fake Editor", "fakeedit", "fake/editor"),
        ("Fake Notes", "fakenotes", "fake/notes"),
        ("Fake Player", "fakeplayer", "fake/player-1"),
        ("Fake Player", "fakeplayer", "fake/player-2"),
        ("Fake Web App", "", "fake/web"),
    ]
    .map(|(name, app, id)| Program {
        name: name.into(),
        app: app.into(),
        id: id.into(),
    })
    .to_vec()
}

/// What one step did, before it is wrapped into a [`StepResult`].
struct Outcome {
    effect: Effect,
    route: &'static str,
    detail: String,
    error: Option<ErrorCode>,
}

impl Outcome {
    fn done(effect: Effect, route: &'static str) -> Self {
        Self {
            effect,
            route,
            detail: String::new(),
            error: None,
        }
    }
    fn refused(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            effect: Effect::Refused,
            route: "none",
            detail: detail.into(),
            error: Some(code),
        }
    }
    fn failed(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            effect: Effect::Failed,
            route: "none",
            detail: detail.into(),
            error: Some(code),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn element(
    r: &str,
    role: &str,
    name: &str,
    rect: Rect,
    depth: u16,
    states: &[&str],
    actions: &[&str],
) -> Element {
    Element {
        r: r.into(),
        role: role.into(),
        name: name.into(),
        value: None,
        rect,
        depth,
        enabled: true,
        focused: false,
        offscreen: false,
        password: false,
        states: states.iter().map(|s| s.to_string()).collect(),
        actions: actions.iter().map(|s| s.to_string()).collect(),
        aid: String::new(),
    }
}

fn editor() -> FakeWindow {
    let mut name = element(
        "e3",
        "edit",
        "Name:",
        Rect::new(120, 200, 300, 28),
        1,
        &[],
        &["set"],
    );
    name.value = Some(String::new());
    name.focused = true;
    name.aid = "103".into();
    let mut extra = element(
        "e5",
        "button",
        "Extra",
        Rect::new(120, 290, 80, 30),
        1,
        &[],
        &["invoke"],
    );
    extra.enabled = false;
    let mut secret = element(
        "e6",
        "edit",
        "Secret:",
        Rect::new(120, 340, 300, 28),
        1,
        &[],
        &["set"],
    );
    secret.password = true;
    let mut footer = element(
        "e10",
        "text",
        "Footer",
        Rect::new(120, 900, 200, 20),
        1,
        &[],
        &[],
    );
    footer.offscreen = true;
    FakeWindow {
        info: WindowInfo {
            id: EDITOR_ID,
            title: "Fake Editor".into(),
            app: "fakeedit".into(),
            pid: 4001,
            rect: Rect::new(100, 100, 800, 600),
            focused: true,
            minimized: false,
            accessible: true,
        },
        elements: vec![
            element(
                "e1",
                "button",
                "Add",
                Rect::new(120, 150, 80, 30),
                1,
                &[],
                &["invoke"],
            ),
            element(
                "e2",
                "text",
                "Count: 0",
                Rect::new(220, 150, 120, 30),
                1,
                &[],
                &[],
            ),
            name,
            element(
                "e4",
                "checkbox",
                "Enable extra",
                Rect::new(120, 250, 160, 24),
                1,
                &["unchecked"],
                &["toggle"],
            ),
            extra,
            secret,
            element(
                "e7",
                "list",
                "Items",
                Rect::new(120, 390, 300, 90),
                1,
                &[],
                &[],
            ),
            element(
                "e8",
                "listitem",
                "Alpha",
                Rect::new(122, 392, 296, 20),
                2,
                &[],
                &["select"],
            ),
            element(
                "e9",
                "listitem",
                "Beta",
                Rect::new(122, 412, 296, 20),
                2,
                &[],
                &["select"],
            ),
            footer,
        ],
        generation: 1,
    }
}

fn notes() -> FakeWindow {
    let mut body = element(
        "e11",
        "document",
        "Body",
        Rect::new(960, 160, 620, 380),
        1,
        &[],
        &["set"],
    );
    body.value = Some("hello world".into());
    FakeWindow {
        info: WindowInfo {
            id: NOTES_ID,
            title: "Fake Notes".into(),
            app: "fakenotes".into(),
            pid: 4002,
            rect: Rect::new(950, 120, 640, 480),
            focused: false,
            minimized: false,
            accessible: true,
        },
        elements: vec![
            body,
            element(
                "e12",
                "button",
                "Save",
                Rect::new(960, 550, 80, 30),
                1,
                &[],
                &["invoke"],
            ),
        ],
        generation: 1,
    }
}

/// A valid PNG of `width` x `height` RGB pixels, written with stored
/// (uncompressed) deflate blocks so no encoder crate is needed.
pub fn png_rgb(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    fn crc32(parts: &[&[u8]]) -> u32 {
        let mut crc = 0xFFFF_FFFF_u32;
        for part in parts {
            for &byte in *part {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
        }
        !crc
    }
    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1_u32, 0_u32);
        for &byte in data {
            a = (a + u32::from(byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        (b << 16) | a
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
    }

    let stride = width as usize * 3;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for row in rgb.chunks(stride.max(1)).take(height as usize) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }
    let mut zlib = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65_535).peekable();
    while let Some(block) = blocks.next() {
        let len = block.len() as u16;
        zlib.push(u8::from(blocks.peek().is_none()));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]); // 8 bits, RGB, deflate, no filter, no interlace
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn text_of(e: &Element) -> String {
    match &e.value {
        Some(v) if !e.password => format!("{}\n{}", e.name, v),
        _ => e.name.clone(),
    }
}

fn in_scope(e: &Element, opts: &SeeOptions) -> bool {
    if e.offscreen && !opts.offscreen {
        return false;
    }
    match opts.scope {
        Scope::All => true,
        // The simple rule: it can be acted on, it has focus, or it is an edit.
        Scope::Interactive => !e.actions.is_empty() || e.focused || e.role == "edit",
        Scope::Text => !e.name.is_empty() || e.value.as_deref().is_some_and(|v| !v.is_empty()),
    }
}

impl Inner {
    fn latest(&self) -> u64 {
        self.timeline.last().map_or(0, |c| c.seq)
    }

    fn since(&self, since: u64) -> Vec<Change> {
        self.timeline
            .iter()
            .filter(|c| c.seq > since)
            .cloned()
            .collect()
    }

    fn push(&mut self, started: Instant, window: u64, kind: ChangeKind) {
        let seq = self.latest() + 1;
        self.timeline.push(Change {
            seq,
            t_ms: started.elapsed().as_millis() as u64,
            window,
            kind,
        });
        self.last_change = Instant::now();
        if let Some(w) = self.windows.iter_mut().find(|w| w.info.id == window) {
            w.generation += 1;
        }
    }

    fn window_index(&self, sel: &WindowSel) -> Result<usize> {
        let found = match sel {
            WindowSel::All => return Err(Error::invalid("one window is needed here, not all")),
            one => self
                .windows
                .iter()
                .position(|w| crate::steps::picks(one, &w.info)),
        };
        found.ok_or_else(|| Error::not_found("no such window"))
    }

    /// Window index and element index of a ref.
    fn locate(&self, r: &str) -> Option<(usize, usize)> {
        self.windows
            .iter()
            .enumerate()
            .find_map(|(wi, w)| w.elements.iter().position(|e| e.r == r).map(|ei| (wi, ei)))
    }

    fn changed(
        &mut self,
        started: Instant,
        at: (usize, usize),
        field: &str,
        from: String,
        to: String,
    ) {
        let (window, kind) = {
            let w = &self.windows[at.0];
            let e = &w.elements[at.1];
            (
                w.info.id,
                ChangeKind::ElementChanged {
                    r: e.r.clone(),
                    role: e.role.clone(),
                    name: e.name.clone(),
                    field: field.to_string(),
                    from,
                    to,
                },
            )
        };
        self.push(started, window, kind);
    }

    fn holds(&self, since: u64, until: &WaitUntil) -> bool {
        match until {
            WaitUntil::AnyChange => self.latest() > since,
            WaitUntil::Quiet { ms } => self.last_change.elapsed() >= Duration::from_millis(*ms),
            WaitUntil::Element { query, present } => self.matches(query).is_empty() != *present,
            WaitUntil::Text { contains, window } => {
                let needle = contains.to_lowercase();
                self.selected(window).iter().any(|&wi| {
                    self.windows[wi]
                        .elements
                        .iter()
                        .any(|e| text_of(e).to_lowercase().contains(&needle))
                })
            }
            WaitUntil::Window {
                title_contains,
                present,
            } => {
                let needle = title_contains.to_lowercase();
                self.windows
                    .iter()
                    .any(|w| w.info.title.to_lowercase().contains(&needle))
                    == *present
            }
        }
    }

    fn selected(&self, sel: &WindowSel) -> Vec<usize> {
        match sel {
            WindowSel::All => (0..self.windows.len()).collect(),
            one => self.window_index(one).map(|i| vec![i]).unwrap_or_default(),
        }
    }

    /// Hits with a rank: exact name, then prefix, then anywhere.
    fn matches(&self, query: &Query) -> Vec<(u8, usize, usize)> {
        let needle = query.text.to_lowercase();
        let mut hits = Vec::new();
        for wi in self.selected(&query.window) {
            for (ei, e) in self.windows[wi].elements.iter().enumerate() {
                if query.role.as_deref().is_some_and(|r| r != e.role) {
                    continue;
                }
                let name = e.name.to_lowercase();
                let value = if e.password {
                    String::new()
                } else {
                    e.value.clone().unwrap_or_default().to_lowercase()
                };
                let rank = if needle.is_empty() || name == needle {
                    0
                } else if name.starts_with(&needle) {
                    1
                } else if name.contains(&needle)
                    || value.contains(&needle)
                    || e.aid.to_lowercase().contains(&needle)
                {
                    2
                } else {
                    continue;
                };
                hits.push((rank, wi, ei));
            }
        }
        hits.sort_by_key(|h| h.0);
        hits
    }

    /// The middle of a ref, or the point itself.
    fn spot(&self, target: &Target) -> Option<(i32, i32)> {
        match target {
            Target::Point { x, y } => Some((*x, *y)),
            Target::Ref(r) => self
                .locate(r)
                .map(|(wi, ei)| self.windows[wi].elements[ei].rect.center()),
        }
    }

    fn is_password(&self, r: &str) -> bool {
        self.locate(r)
            .is_some_and(|(wi, ei)| self.windows[wi].elements[ei].password)
    }

    /// The step as it is safe to log: text for a password field is a length.
    fn echo(&self, step: &Step) -> String {
        let shown = |text: &str, hidden: bool| {
            if hidden {
                format!("<{} chars>", text.chars().count())
            } else {
                format!("{text:?}")
            }
        };
        let at = |t: &Target| match t {
            Target::Ref(r) => r.clone(),
            Target::Point { x, y } => format!("{x},{y}"),
        };
        match step {
            Step::Click {
                target,
                button,
                count,
                with,
            } => {
                let mut s = format!("click {}", at(target));
                match button {
                    MouseButton::Left => {}
                    MouseButton::Right => s.push_str(" right"),
                    MouseButton::Middle => s.push_str(" middle"),
                }
                if *count > 1 {
                    s.push_str(&format!(" x{count}"));
                }
                if !with.is_empty() {
                    s.push_str(&format!(" with {with}"));
                }
                s
            }
            Step::Hover { target } => format!("hover {}", at(target)),
            Step::Drag {
                from,
                to,
                via,
                button,
            } => drag_echo(&at(from), &at(to), via, *button),
            Step::Hold { chord, ms } => format!("hold {chord} {ms}ms"),
            Step::Invoke { target } => format!("invoke {target}"),
            Step::Set { target, text } => {
                format!("set {target} {}", shown(text, self.is_password(target)))
            }
            Step::Type { text, into } => {
                let focus_is_password = self
                    .windows
                    .iter()
                    .any(|w| w.info.focused && w.elements.iter().any(|e| e.focused && e.password));
                match into {
                    Some(r) => format!("type {} into {r}", shown(text, self.is_password(r))),
                    None => format!("type {}", shown(text, focus_is_password)),
                }
            }
            Step::Key { chord } => format!("key {chord}"),
            Step::Scroll { target, dx, dy } => format!("scroll {} dx={dx} dy={dy}", at(target)),
            Step::Toggle { target, to } => match to {
                Some(to) => format!("toggle {target} to {to}"),
                None => format!("toggle {target}"),
            },
            Step::Select { target } => format!("select {target}"),
            Step::Expand { target, open } => {
                format!("{} {target}", if *open { "expand" } else { "collapse" })
            }
            Step::Focus { window } => match window {
                WindowSel::Focused => "focus focused".to_string(),
                WindowSel::Id(id) => format!("focus 0x{id:x}"),
                WindowSel::Title(t) => format!("focus {t:?}"),
                WindowSel::All => "focus *".to_string(),
            },
            Step::Arrange { .. } | Step::Menu { .. } => crate::limit::echo(step),
            Step::Open { target } => format!("open {target:?}"),
            Step::Wait { ms } => format!("wait {ms}"),
            Step::WaitFor { timeout_ms, .. } => format!("wait_for (up to {timeout_ms} ms)"),
            Step::Paste { text, into } => match into {
                Some(r) => format!("paste {} into {r}", shown(text, true)),
                None => format!("paste {}", shown(text, true)),
            },
        }
    }

    fn press(&mut self, started: Instant, at: (usize, usize)) -> Outcome {
        let (enabled, r) = {
            let e = &self.windows[at.0].elements[at.1];
            (e.enabled, e.r.clone())
        };
        if !enabled {
            return Outcome::refused(ErrorCode::Refused, format!("{r} is disabled"));
        }
        match r.as_str() {
            "e1" => {
                self.counter += 1;
                let to = format!("Count: {}", self.counter);
                let Some(label) = self.locate("e2") else {
                    return Outcome::done(Effect::NoChange, "pattern");
                };
                let from = std::mem::replace(
                    &mut self.windows[label.0].elements[label.1].name,
                    to.clone(),
                );
                self.changed(started, label, "name", from, to);
                Outcome::done(Effect::Confirmed, "pattern")
            }
            "e5" => {
                self.push(
                    started,
                    self.windows[at.0].info.id,
                    ChangeKind::Note {
                        text: "Extra: clicked".into(),
                    },
                );
                Outcome::done(Effect::Confirmed, "pattern")
            }
            "e12" => {
                let window = &mut self.windows[at.0];
                let id = window.info.id;
                let from = window.info.title.clone();
                if from.ends_with("(saved)") {
                    return Outcome::done(Effect::NoChange, "pattern");
                }
                let to = format!("{from} (saved)");
                window.info.title = to.clone();
                self.push(started, id, ChangeKind::WindowTitle { from, to });
                Outcome::done(Effect::Confirmed, "pattern")
            }
            _ => Outcome::done(Effect::NoChange, "pattern"),
        }
    }

    fn write(
        &mut self,
        started: Instant,
        at: (usize, usize),
        text: &str,
        append: bool,
        route: &'static str,
    ) -> Outcome {
        let e = &mut self.windows[at.0].elements[at.1];
        if !e.enabled {
            let r = e.r.clone();
            return Outcome::refused(ErrorCode::Refused, format!("{r} is disabled"));
        }
        if e.password {
            // Nothing is kept and nothing is reported: a password is never read back.
            return Outcome::done(Effect::Unverified, route);
        }
        let from = e.value.clone().unwrap_or_default();
        let to = if append {
            format!("{from}{text}")
        } else {
            text.to_string()
        };
        if from == to {
            return Outcome::done(Effect::NoChange, route);
        }
        e.value = Some(to.clone());
        self.changed(started, at, "value", from, to);
        Outcome::done(Effect::Confirmed, route)
    }

    fn focus_window(&mut self, started: Instant, index: usize) -> Outcome {
        if self.windows[index].info.focused {
            return Outcome::done(Effect::NoChange, "none");
        }
        for w in &mut self.windows {
            w.info.focused = false;
        }
        let mut window = self.windows.remove(index);
        window.info.focused = true;
        window.info.minimized = false;
        let (id, title, app) = (
            window.info.id,
            window.info.title.clone(),
            window.info.app.clone(),
        );
        self.windows.insert(0, window);
        self.push(started, id, ChangeKind::WindowFocused { title, app });
        Outcome::done(Effect::Confirmed, "none")
    }

    fn step(&mut self, started: Instant, step: &Step) -> Outcome {
        let gone = |r: &str| Outcome::failed(ErrorCode::StaleRef, format!("{r} is gone"));
        match step {
            Step::Invoke { target } => {
                let Some(at) = self.locate(target) else {
                    return gone(target);
                };
                if !self.windows[at.0].elements[at.1]
                    .actions
                    .iter()
                    .any(|a| a == "invoke")
                {
                    return Outcome::refused(
                        ErrorCode::Refused,
                        format!("{target} has no invoke action"),
                    );
                }
                self.press(started, at)
            }
            Step::Click {
                target: Target::Ref(r),
                button,
                count,
                with,
            } => {
                let Some(at) = self.locate(r) else {
                    return gone(r);
                };
                let e = &self.windows[at.0].elements[at.1];
                if e.rect.is_empty() {
                    return Outcome::refused(ErrorCode::Refused, format!("{r} has no rectangle"));
                }
                let simple = *button == MouseButton::Left && *count == 1 && with.is_empty();
                if simple && e.actions.iter().any(|a| a == "invoke") {
                    return Outcome {
                        route: "input",
                        ..self.press(started, at)
                    };
                }
                Outcome::done(Effect::NoChange, "input")
            }
            Step::Click {
                target: Target::Point { .. },
                ..
            }
            | Step::Hover {
                target: Target::Point { .. },
            }
            | Step::Scroll { .. } => Outcome::done(Effect::NoChange, "input"),
            Step::Hover {
                target: Target::Ref(r),
            } => match self.locate(r) {
                Some(_) => Outcome::done(Effect::NoChange, "input"),
                None => gone(r),
            },
            Step::Set { target, text } => {
                let Some(at) = self.locate(target) else {
                    return gone(target);
                };
                if !self.windows[at.0].elements[at.1]
                    .actions
                    .iter()
                    .any(|a| a == "set")
                {
                    return Outcome::refused(
                        ErrorCode::Refused,
                        format!("{target} has no set action"),
                    );
                }
                self.write(started, at, text, false, "pattern")
            }
            Step::Type { text, into } => {
                let at = match into {
                    Some(r) => match self.locate(r) {
                        Some(at) => Some(at),
                        None => return gone(r),
                    },
                    None => self.windows.iter().enumerate().find_map(|(wi, w)| {
                        w.elements
                            .iter()
                            .position(|e| e.focused && w.info.focused)
                            .map(|ei| (wi, ei))
                    }),
                };
                match at {
                    Some(at)
                        if self.windows[at.0].elements[at.1].value.is_some()
                            || self.windows[at.0].elements[at.1].password =>
                    {
                        self.write(started, at, text, true, "input")
                    }
                    _ => Outcome::done(Effect::NoChange, "input"),
                }
            }
            Step::Key { chord } => {
                if chord.trim().is_empty() {
                    Outcome::failed(ErrorCode::Invalid, "empty chord")
                } else {
                    Outcome::done(Effect::NoChange, "input")
                }
            }
            Step::Toggle { target, to } => {
                let Some(at) = self.locate(target) else {
                    return gone(target);
                };
                let e = &mut self.windows[at.0].elements[at.1];
                if !e.actions.iter().any(|a| a == "toggle") {
                    return Outcome::refused(
                        ErrorCode::Refused,
                        format!("{target} has no toggle action"),
                    );
                }
                let was = e.states.iter().any(|s| s == "checked");
                let now = to.unwrap_or(!was);
                if was == now {
                    return Outcome::done(Effect::NoChange, "pattern");
                }
                let word = |on: bool| if on { "checked" } else { "unchecked" };
                e.states = vec![word(now).to_string()];
                let is_enabler = e.r == "e4";
                self.changed(started, at, "states", word(was).into(), word(now).into());
                if is_enabler {
                    if let Some(extra) = self.locate("e5") {
                        self.windows[extra.0].elements[extra.1].enabled = now;
                        self.changed(
                            started,
                            extra,
                            "enabled",
                            (!now).to_string(),
                            now.to_string(),
                        );
                    }
                }
                Outcome::done(Effect::Confirmed, "pattern")
            }
            Step::Select { target } => {
                let Some(at) = self.locate(target) else {
                    return gone(target);
                };
                let e = &self.windows[at.0].elements[at.1];
                if !e.actions.iter().any(|a| a == "select") {
                    return Outcome::refused(
                        ErrorCode::Refused,
                        format!("{target} has no select action"),
                    );
                }
                if e.states.iter().any(|s| s == "selected") {
                    return Outcome::done(Effect::NoChange, "pattern");
                }
                let role = e.role.clone();
                let others: Vec<usize> = self.windows[at.0]
                    .elements
                    .iter()
                    .enumerate()
                    .filter(|(i, e)| {
                        *i != at.1 && e.role == role && e.states.iter().any(|s| s == "selected")
                    })
                    .map(|(i, _)| i)
                    .collect();
                for other in others {
                    self.windows[at.0].elements[other].states.clear();
                    self.changed(
                        started,
                        (at.0, other),
                        "states",
                        "selected".into(),
                        String::new(),
                    );
                }
                self.windows[at.0].elements[at.1].states = vec!["selected".into()];
                self.changed(started, at, "states", String::new(), "selected".into());
                Outcome::done(Effect::Confirmed, "pattern")
            }
            Step::Expand { target, .. } => match self.locate(target) {
                Some(_) => {
                    Outcome::refused(ErrorCode::Refused, format!("{target} has no expand action"))
                }
                None => gone(target),
            },
            Step::Focus { window } => match self.window_index(window) {
                Ok(index) => self.focus_window(started, index),
                Err(e) => Outcome::failed(e.code, e.message),
            },
            // The system knows a program by its file, not by the name that
            // the person sees or by its id.
            Step::Open { target }
                if fake_programs()
                    .iter()
                    .any(|p| p.name.eq_ignore_ascii_case(target) || p.id == *target) =>
            {
                Outcome::failed(ErrorCode::NotFound, "no file of that name")
            }
            Step::Open { target } => self.opened(started, target, target.to_lowercase()),
            // Handled by the caller, which must not hold the lock while it sleeps.
            Step::Wait { .. } | Step::WaitFor { .. } => Outcome::done(Effect::NoChange, "wait"),
            Step::Drag { .. } | Step::Hold { .. } => Outcome::done(Effect::NoChange, "input"),
            Step::Paste { text, into } => self.paste(started, text, into.as_deref()),
            Step::Arrange { .. } | Step::Menu { .. } => Outcome::done(Effect::NoChange, "none"),
        }
    }

    /// A new window in front of the others.
    fn opened(&mut self, started: Instant, title: &str, app: String) -> Outcome {
        let id = self.next_window;
        self.next_window += 1;
        for w in &mut self.windows {
            w.info.focused = false;
        }
        self.windows.insert(
            0,
            FakeWindow {
                info: WindowInfo {
                    id,
                    title: title.into(),
                    app: app.clone(),
                    pid: 4000 + (id & 0xfff) as u32,
                    rect: Rect::new(300, 200, 640, 400),
                    focused: true,
                    minimized: false,
                    accessible: true,
                },
                elements: Vec::new(),
                generation: 0,
            },
        );
        self.push(
            started,
            id,
            ChangeKind::WindowOpened {
                title: title.into(),
                app,
            },
        );
        Outcome::done(Effect::Confirmed, "shell")
    }

    fn paste(&mut self, started: Instant, text: &str, into: Option<&str>) -> Outcome {
        let at = match into {
            Some(r) => match self.locate(r) {
                Some(at) => Some(at),
                None => return Outcome::failed(ErrorCode::StaleRef, format!("{r} is gone")),
            },
            None => self.windows.iter().enumerate().find_map(|(wi, w)| {
                let focused = w.elements.iter().position(|e| e.focused && w.info.focused);
                focused.map(|ei| (wi, ei))
            }),
        };
        let field = at.map(|(wi, ei)| &self.windows[wi].elements[ei]);
        if field.is_some_and(|e| e.password) {
            return Outcome::refused(ErrorCode::Refused, "a password field; use `type`");
        }
        if !matches!(self.copied, Copied::Text(_)) {
            return Outcome::refused(
                ErrorCode::Refused,
                "the clipboard could not be put back whole; use `type`",
            );
        }
        match at {
            Some(at) if field.is_some_and(|e| e.value.is_some()) => {
                self.write(started, at, text, true, "clipboard")
            }
            _ => Outcome::done(Effect::Unverified, "clipboard"),
        }
    }
}

impl FakeDesktop {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                windows: vec![editor(), notes()],
                timeline: Vec::new(),
                last_change: Instant::now(),
                counter: 0,
                stopped: None,
                next_window: 0x1003,
                seen: HashSet::new(),
                owners: HashMap::new(),
                unlisted_front: None,
                copied: Copied::Text("fake copied text".into()),
                copies: 1,
                busy_until: None,
                keeps_clipboard: false,
                desk: desk::Desk::new(),
            }),
            changed: Condvar::new(),
            started: Instant::now(),
            #[cfg(test)]
            midway: Mutex::new(None),
            #[cfg(test)]
            long_steps: AtomicUsize::new(0),
            #[cfg(test)]
            input_ended: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Nothing goes on after a stop.
    fn going_on(&self) -> Result<()> {
        match self.lock().stopped {
            None => Ok(()),
            Some(_) => Err(Error::new(ErrorCode::Stopped, "the engine is stopped")),
        }
    }

    /// A step with real input. Nothing is sent here, but it asks what a real
    /// engine asks right before.
    fn step_within(&self, step: &Step, bounds: &dyn Bounds) -> Outcome {
        let (place, keys) = match step {
            Step::Drag { .. } | Step::Hold { .. } => return self.long_step(step, bounds),
            Step::Arrange { window, to } => return self.arrange_window(window, to, bounds),
            Step::Menu { window, path } => return self.choose_menu(window, path, bounds),
            // A real engine has brought the window of a ref to the front by
            // now. This one has not, so it asks about the keyboard only for
            // a step without one.
            Step::Click { target, with, .. } => {
                let at_a_point = matches!(target, Target::Point { .. });
                (Some(target), at_a_point && !with.is_empty())
            }
            Step::Hover { target } | Step::Scroll { target, .. } => (Some(target), false),
            Step::Type { into, .. } | Step::Paste { into, .. } => (None, into.is_none()),
            _ => (None, true),
        };
        // It can wait for seconds before it asks.
        #[cfg(test)]
        self.happen();
        let spot = place.and_then(|place| self.lock().spot(place));
        let asked = self
            .going_on()
            .and_then(|()| spot.map_or(Ok(()), |spot| bounds.points(&[spot])))
            .and_then(|()| if keys { bounds.keyboard() } else { Ok(()) });
        if let Err(e) = asked {
            return Outcome::refused(e.code, e.message);
        }
        let outcome = self.lock().step(self.started, step);
        self.changed.notify_all();
        outcome
    }

    /// A `drag` or a `hold`. Nothing is pressed here, but it takes its time
    /// and asks on the way what a real engine asks.
    fn long_step(&self, step: &Step, bounds: &dyn Bounds) -> Outcome {
        #[cfg(test)]
        self.long_steps.fetch_add(1, Ordering::SeqCst);
        match step {
            Step::Drag { from, to, via, .. } => self.drag([from, to], via, bounds),
            Step::Hold { ms, .. } => self.hold(*ms, bounds),
            _ => Outcome::refused(ErrorCode::Invalid, "not a drag or a hold"),
        }
    }

    fn drag(&self, ends: [&Target; 2], via: &[(i32, i32)], bounds: &dyn Bounds) -> Outcome {
        if via.len() > MAX_DRAG_VIA {
            return Outcome::refused(ErrorCode::Invalid, "too many points on the way");
        }
        let spots = {
            let g = self.lock();
            ends.map(|end| g.spot(end))
        };
        let [Some(start), Some(end)] = spots else {
            return Outcome::failed(ErrorCode::StaleRef, "an end of the drag is gone");
        };
        let way: Vec<_> = [&[start], via, &[end]].concat();
        if let Err(e) = bounds.points(&way) {
            return Outcome::refused(e.code, e.message);
        }
        for place in way {
            if let Err(e) = self.going_on().and_then(|()| bounds.points(&[place])) {
                let why = e.message;
                return Outcome::failed(
                    e.code,
                    format!("the button was let go where the drag began: {why}"),
                );
            }
            #[cfg(test)]
            self.happen();
            std::thread::sleep(TICK);
        }
        Outcome::done(Effect::NoChange, "input")
    }

    fn hold(&self, ms: u64, bounds: &dyn Bounds) -> Outcome {
        if !(MIN_HOLD_MS..=MAX_HOLD_MS).contains(&ms) {
            return Outcome::refused(ErrorCode::Invalid, "it cannot be held for that long");
        }
        if let Err(e) = bounds.keyboard() {
            return Outcome::refused(e.code, e.message);
        }
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            if let Err(e) = self.going_on().and_then(|()| bounds.keyboard()) {
                return Outcome::failed(e.code, format!("let go early: {}", e.message));
            }
            #[cfg(test)]
            self.happen();
            std::thread::sleep(TICK);
        }
        Outcome::done(Effect::NoChange, "input")
    }

    #[cfg(test)]
    fn happen(&self) {
        let what = self.midway.lock().unwrap().take();
        if let Some(what) = what {
            what(self);
        }
    }

    /// How long the host gave the last input, once it asked for the end.
    #[cfg(test)]
    pub(crate) fn input_ended(&self) -> Option<Duration> {
        *self.input_ended.lock().unwrap()
    }

    /// How many drags and holds got as far as this engine.
    #[cfg(test)]
    pub(crate) fn long_steps(&self) -> usize {
        self.long_steps.load(Ordering::SeqCst)
    }

    /// Let this happen in the middle of the next `drag` or `hold`, or before
    /// the input of another step under a limit or a program opened by name.
    #[cfg(test)]
    pub(crate) fn midway(&self, what: impl FnOnce(&FakeDesktop) + Send + 'static) {
        *self.midway.lock().unwrap() = Some(Box::new(what));
    }

    /// Put a window somewhere else and in front of the others.
    #[cfg(test)]
    pub(crate) fn place(&self, id: u64, rect: Rect) {
        let mut g = self.lock();
        let at = g.windows.iter().position(|w| w.info.id == id).unwrap();
        let mut window = g.windows.remove(at);
        window.info.rect = rect;
        g.windows.insert(0, window);
    }

    /// Put something on the pretend clipboard.
    #[cfg(test)]
    pub(crate) fn copy(&self, what: Copied) {
        let mut g = self.lock();
        g.copied = what;
        g.copies += 1;
    }

    /// Let the person use the mouse or keyboard for this long.
    #[cfg(test)]
    pub(crate) fn busy_for(&self, time: Duration) {
        self.lock().busy_until = Some(Instant::now() + time);
    }

    /// Let the pretend clipboard depend on this program, or not.
    #[cfg(test)]
    pub(crate) fn keep_clipboard(&self, keeps: bool) {
        self.lock().keeps_clipboard = keeps;
    }

    /// What is on the pretend clipboard.
    #[cfg(test)]
    pub(crate) fn copied(&self) -> Copied {
        self.lock().copied.clone()
    }

    /// Close a window. `app` is the app's name as it can still be read then.
    #[cfg(test)]
    pub(crate) fn close(&self, id: u64, app: &str) {
        let mut g = self.lock();
        let kind = ChangeKind::WindowClosed {
            title: String::new(),
            app: app.into(),
        };
        g.windows.retain(|w| w.info.id != id);
        g.push(self.started, id, kind);
    }

    /// Make a window a popup of another one.
    #[cfg(test)]
    pub(crate) fn own(&self, popup: u64, owner: u64) {
        self.lock().owners.insert(popup, owner);
    }

    /// Put a window that is not in the list in front of all the others.
    #[cfg(test)]
    pub(crate) fn cover(&self, id: u64) {
        let mut g = self.lock();
        for w in &mut g.windows {
            w.info.focused = false;
        }
        g.unlisted_front = Some(id);
    }

    /// Give a window to another app, as when the system uses the id of a
    /// closed window again.
    #[cfg(test)]
    pub(crate) fn reuse(&self, id: u64, app: &str) {
        let mut window = notes();
        window.info.id = id;
        window.info.app = app.into();
        self.lock().windows.push(window);
    }
}

impl Default for FakeDesktop {
    fn default() -> Self {
        Self::new()
    }
}

impl Desktop for FakeDesktop {
    fn status(&self) -> Status {
        let g = self.lock();
        Status {
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: "fake".to_string(),
            state: if g.stopped.is_some() {
                RunState::Stopped
            } else if g.busy_until.is_some_and(|end| Instant::now() < end) {
                RunState::Paused
            } else {
                RunState::Ready
            },
            reason: g.stopped.clone(),
            capabilities: ["see", "find", "act", "timeline", "wait", "look"]
                .map(String::from)
                .to_vec(),
            seq: g.latest(),
            tracked_windows: g.seen.len(),
        }
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(self.lock().windows.iter().map(|w| w.info.clone()).collect())
    }

    fn owner_of(&self, window: u64) -> Option<u64> {
        self.lock().owners.get(&window).copied()
    }

    fn front(&self) -> Option<u64> {
        let g = self.lock();
        let listed = g.windows.iter().find(|w| w.info.focused);
        g.unlisted_front.or(listed.map(|w| w.info.id))
    }

    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let mut g = self.lock();
        let index = g.window_index(window)?;
        let id = g.windows[index].info.id;
        g.seen.insert(id);
        let w = &g.windows[index];
        let matching: Vec<&Element> = w.elements.iter().filter(|e| in_scope(e, opts)).collect();
        Ok(Snapshot {
            window: w.info.clone(),
            generation: w.generation,
            elements: matching
                .iter()
                .take(opts.max)
                .map(|e| (*e).clone())
                .collect(),
            total: w.elements.len(),
            truncated: matching.len() > opts.max,
            read_ms: 0.0,
            has_tree: !w.elements.is_empty(),
        })
    }

    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        let g = self.lock();
        if !matches!(query.window, WindowSel::All) {
            g.window_index(&query.window)?;
        }
        Ok(g.matches(query)
            .into_iter()
            .take(max)
            .map(|(_, wi, ei)| FindHit {
                window: g.windows[wi].info.clone(),
                element: g.windows[wi].elements[ei].clone(),
            })
            .collect())
    }

    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<u64>> {
        let inner = self.lock();
        if inner.desk.covers(x, y) {
            return Ok(None);
        }
        let mut windows = inner.windows.iter().map(|w| &w.info);
        let there = windows.find(|w| !w.minimized && w.rect.contains(x, y));
        Ok(there.map(|w| w.id))
    }

    fn displays(&self) -> Result<Vec<Display>> {
        Ok(self.lock().desk.displays())
    }

    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        let called = Instant::now();
        let too_many = steps.len() > MAX_STEPS;
        let mut skipping = false;
        let mut results = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            let begun = Instant::now();
            let (echo, before, stopped) = {
                let g = self.lock();
                (g.echo(step), g.latest(), g.stopped.is_some())
            };
            let outcome = if too_many {
                Outcome::refused(ErrorCode::Invalid, format!("more than {MAX_STEPS} steps"))
            } else if stopped {
                Outcome::refused(ErrorCode::Stopped, "the engine is stopped")
            } else if skipping {
                Outcome {
                    effect: Effect::Skipped,
                    route: "none",
                    detail: String::new(),
                    error: None,
                }
            } else if let Err(e) = fits_in_call(steps, index, called.elapsed()) {
                Outcome::refused(e.code, e.message)
            } else {
                match step {
                    Step::Arrange { window, to } => self.arrange_window(window, to, &Anywhere),
                    Step::Menu { window, path } => self.choose_menu(window, path, &Anywhere),
                    Step::Wait { ms } => {
                        std::thread::sleep(Duration::from_millis((*ms).min(MAX_WAIT_MS)));
                        Outcome::done(Effect::NoChange, "wait")
                    }
                    Step::WaitFor { until, timeout_ms } => {
                        match self.wait(before, until, *timeout_ms) {
                            Ok(r) if r.met => Outcome::done(Effect::Confirmed, "wait"),
                            Ok(_) => Outcome {
                                effect: Effect::Failed,
                                route: "wait",
                                detail: until.unmet(
                                    "the condition was not met within",
                                    (*timeout_ms).min(MAX_WAIT_MS),
                                ),
                                error: Some(ErrorCode::Timeout),
                            },
                            Err(e) => Outcome {
                                effect: Effect::Failed,
                                route: "wait",
                                detail: e.message,
                                error: Some(e.code),
                            },
                        }
                    }
                    Step::Drag { .. } | Step::Hold { .. } => self.long_step(step, &Anywhere),
                    other => {
                        let outcome = self.lock().step(self.started, other);
                        self.changed.notify_all();
                        outcome
                    }
                }
            };
            if stop_on_error && matches!(outcome.effect, Effect::Failed | Effect::Refused) {
                skipping = true;
            }
            results.push(StepResult {
                index,
                step: echo,
                effect: outcome.effect,
                route: outcome.route.to_string(),
                detail: outcome.detail,
                error: outcome.error,
                changes: self.lock().since(before),
                ms: begun.elapsed().as_secs_f64() * 1000.0,
            });
        }
        results
    }

    fn act_within(&self, step: &Step, bounds: &dyn Bounds) -> Result<StepResult> {
        let begun = Instant::now();
        let (echo, before) = {
            let g = self.lock();
            (g.echo(step), g.latest())
        };
        let outcome = self.step_within(step, bounds);
        Ok(StepResult {
            index: 0,
            step: echo,
            effect: outcome.effect,
            route: outcome.route.to_string(),
            detail: outcome.detail,
            error: outcome.error,
            changes: self.lock().since(before),
            ms: begun.elapsed().as_secs_f64() * 1000.0,
        })
    }

    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        let g = self.lock();
        (g.since(since), g.latest())
    }

    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        let begun = Instant::now();
        let deadline = begun + Duration::from_millis(timeout_ms.min(MAX_WAIT_MS));
        let mut g = self.lock();
        loop {
            let met = g.holds(since, until);
            let now = Instant::now();
            if met || now >= deadline {
                return Ok(WaitResult {
                    met,
                    changes: g.since(since),
                    seq: g.latest(),
                    waited_ms: begun.elapsed().as_millis() as u64,
                });
            }
            let mut nap = (deadline - now).min(Duration::from_millis(50));
            if let WaitUntil::Quiet { ms } = until {
                let left = Duration::from_millis(*ms).saturating_sub(g.last_change.elapsed());
                nap = nap.min(left.max(Duration::from_millis(1)));
            }
            g = self
                .changed
                .wait_timeout(g, nap)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }

    /// Every control of the fake desktop is black on light grey.
    fn colors(&self, _window: &WindowSel, refs: &[String]) -> Result<Vec<ElementColors>> {
        let g = self.lock();
        let share = |hex: &str, name: &str, share: f32| ColorShare {
            hex: hex.into(),
            name: name.into(),
            share,
        };
        Ok(refs
            .iter()
            .filter(|r| g.locate(r).is_some())
            .map(|r| ElementColors {
                r: r.clone(),
                fill: share("#F0F0F0", "light grey", 0.9),
                ink: Some(share("#000000", "black", 0.1)),
            })
            .collect())
    }

    fn look(&self, target: &LookTarget, _max_px: u32) -> Result<Look> {
        let g = self.lock();
        let rect = match target {
            LookTarget::Element(r) => {
                let (wi, ei) = g
                    .locate(r)
                    .ok_or_else(|| Error::stale(format!("{r} is gone")))?;
                g.windows[wi].elements[ei].rect
            }
            LookTarget::Window(sel) => g.windows[g.window_index(sel)?].info.rect,
            LookTarget::Region(r) if r.is_empty() => {
                return Err(Error::invalid("the region is empty"))
            }
            LookTarget::Region(r) => *r,
            LookTarget::Screen => Rect::new(0, 0, 1920, 1080),
            LookTarget::Display(number) => numbered(&g.desk.displays(), *number)?.rect,
        };
        // 4x4: three white rows and one blue row.
        let mut rgb = Vec::with_capacity(48);
        for y in 0..4 {
            for _ in 0..4 {
                let pixel: [u8; 3] = if y < 3 {
                    [255, 255, 255]
                } else {
                    [0, 120, 212]
                };
                rgb.extend_from_slice(&pixel);
            }
        }
        Ok(Look {
            png: png_rgb(4, 4, &rgb),
            rect,
            width: 4,
            height: 4,
            colors: vec![
                ColorShare {
                    hex: "#ffffff".into(),
                    name: "white".into(),
                    share: 0.75,
                },
                ColorShare {
                    hex: "#0078d4".into(),
                    name: "blue".into(),
                    share: 0.25,
                },
            ],
        })
    }

    /// A capture of one window alone is light grey all over, so a test can
    /// tell it from a picture of the screen.
    fn look_window_only(&self, window: u64, target: &LookTarget, _max_px: u32) -> Result<Look> {
        let g = self.lock();
        let wi = g.window_index(&WindowSel::Id(window))?;
        let frame = g.windows[wi].info.rect;
        let rect = match target {
            LookTarget::Window(WindowSel::Id(id)) if *id == window => frame,
            LookTarget::Element(r) => match g.locate(r) {
                Some((at, ei)) if at == wi => g.windows[wi].elements[ei].rect,
                Some(_) => return Err(Error::refused(format!("{r} is not in that window"))),
                None => return Err(Error::stale(format!("{r} is gone"))),
            },
            LookTarget::Region(r) => {
                let x = r.x.max(frame.x);
                let y = r.y.max(frame.y);
                let w = (r.x + r.w).min(frame.x + frame.w) - x;
                let h = (r.y + r.h).min(frame.y + frame.h) - y;
                if w <= 0 || h <= 0 {
                    return Err(Error::invalid("the region is not in that window"));
                }
                Rect::new(x, y, w, h)
            }
            _ => return Err(Error::invalid("one window, an element of it or a region")),
        };
        Ok(Look {
            png: png_rgb(4, 4, &[240; 48]),
            rect,
            width: 4,
            height: 4,
            colors: vec![ColorShare {
                hex: "#f0f0f0".into(),
                name: "light grey".into(),
                share: 1.0,
            }],
        })
    }

    fn colors_window_only(&self, window: u64, refs: &[String]) -> Result<Vec<ElementColors>> {
        let wi = self.lock().window_index(&WindowSel::Id(window))?;
        let mine: Vec<String> = {
            let g = self.lock();
            refs.iter()
                .filter(|r| g.locate(r).is_some_and(|(at, _)| at == wi))
                .cloned()
                .collect()
        };
        self.colors(&WindowSel::Id(window), &mine)
    }

    fn stop(&self, reason: &str) {
        let mut g = self.lock();
        if g.stopped.is_none() {
            g.stopped = Some(reason.to_string());
        }
    }

    #[cfg(test)]
    fn end_input(&self, most: Duration) {
        *self.input_ended.lock().unwrap() = Some(most);
    }

    fn programs(&self) -> Result<Vec<Program>> {
        Ok(fake_programs())
    }

    fn open_program(&self, program: &Program, bounds: &dyn Bounds) -> Result<StepResult> {
        let begun = Instant::now();
        // Finding it takes a while.
        #[cfg(test)]
        self.happen();
        self.going_on()?;
        bounds.program(&program.app)?;
        let mut g = self.lock();
        let before = g.latest();
        let outcome = g.opened(self.started, &program.name, program.app.clone());
        self.changed.notify_all();
        Ok(StepResult {
            index: 0,
            step: format!("open {:?}", program.name),
            effect: outcome.effect,
            route: outcome.route.to_string(),
            detail: outcome.detail,
            error: outcome.error,
            changes: g.since(before),
            ms: begun.elapsed().as_secs_f64() * 1000.0,
        })
    }

    fn clipboard_mark(&self) -> Result<u64> {
        Ok(self.lock().copies)
    }

    fn clipboard_text(&self, mark: u64) -> Result<String> {
        let g = self.lock();
        if g.copies != mark {
            return Err(Error::refused("something else is on the clipboard now"));
        }
        match &g.copied {
            Copied::Text(text) => Ok(text.clone()),
            #[cfg(test)]
            Copied::Private(_) => Err(Error::refused("its owner marked it as private")),
            #[cfg(test)]
            Copied::Picture => Ok(String::new()),
        }
    }

    fn keeps_clipboard(&self) -> bool {
        self.lock().keeps_clipboard
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invoke(r: &str) -> Step {
        Step::Invoke { target: r.into() }
    }

    #[test]
    fn two_windows_front_to_back() {
        let d = FakeDesktop::new();
        let windows = d.windows().unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].id, EDITOR_ID);
        assert!(windows[0].focused && !windows[1].focused);
    }

    #[test]
    fn see_applies_scope_max_and_offscreen() {
        let d = FakeDesktop::new();
        let all = d
            .see(
                &WindowSel::Focused,
                &SeeOptions {
                    scope: Scope::All,
                    max: 100,
                    offscreen: true,
                },
            )
            .unwrap();
        assert_eq!(all.elements.len(), 10);
        assert_eq!(all.total, 10);
        let default = d
            .see(&WindowSel::Id(EDITOR_ID), &SeeOptions::default())
            .unwrap();
        let refs: Vec<&str> = default.elements.iter().map(|e| e.r.as_str()).collect();
        assert_eq!(refs, ["e1", "e3", "e4", "e5", "e6", "e8", "e9"]);
        let capped = d
            .see(
                &WindowSel::Focused,
                &SeeOptions {
                    scope: Scope::All,
                    max: 3,
                    offscreen: false,
                },
            )
            .unwrap();
        assert_eq!(capped.elements.len(), 3);
        assert!(capped.truncated);
        assert_eq!(
            d.see(&WindowSel::All, &SeeOptions::default())
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
        assert_eq!(
            d.see(&WindowSel::Title("nope".into()), &SeeOptions::default())
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
    }

    #[test]
    fn the_password_value_never_appears() {
        let d = FakeDesktop::new();
        let snap = d
            .see(
                &WindowSel::Focused,
                &SeeOptions {
                    scope: Scope::All,
                    max: 100,
                    offscreen: true,
                },
            )
            .unwrap();
        let secret = snap.elements.iter().find(|e| e.r == "e6").unwrap();
        assert!(secret.password && secret.value.is_none());
        let results = d.act(
            &[
                Step::Set {
                    target: "e6".into(),
                    text: "hunter2-new".into(),
                },
                Step::Type {
                    text: "more".into(),
                    into: Some("e6".into()),
                },
            ],
            true,
        );
        assert_eq!(results[0].step, "set e6 <11 chars>");
        assert_eq!(results[1].step, "type <4 chars> into e6");
        assert_eq!(results[0].effect, Effect::Unverified);
        let dump = format!(
            "{:?} {:?} {:?}",
            results,
            d.changes_since(0),
            d.see(&WindowSel::Focused, &SeeOptions::default())
        );
        assert!(!dump.contains("hunter2") && !dump.contains("s3cret"));
    }

    #[test]
    fn act_changes_the_scene_and_writes_the_timeline() {
        let d = FakeDesktop::new();
        let results = d.act(
            &[
                invoke("e1"),
                Step::Toggle {
                    target: "e4".into(),
                    to: Some(true),
                },
                invoke("e5"),
                Step::Set {
                    target: "e3".into(),
                    text: "hello".into(),
                },
                Step::Select {
                    target: "e9".into(),
                },
            ],
            true,
        );
        assert_eq!(results.len(), 5);
        assert!(
            results.iter().all(|r| r.effect == Effect::Confirmed),
            "{results:?}"
        );
        assert_eq!(results[0].step, "invoke e1");
        assert_eq!(results[3].step, "set e3 \"hello\"");
        match &results[0].changes[0].kind {
            ChangeKind::ElementChanged {
                r, field, from, to, ..
            } => {
                assert_eq!((r.as_str(), field.as_str()), ("e2", "name"));
                assert_eq!((from.as_str(), to.as_str()), ("Count: 0", "Count: 1"));
            }
            other => panic!("{other:?}"),
        }
        // The checkbox reports itself and the button it enables.
        assert_eq!(results[1].changes.len(), 2);
        let (all, latest) = d.changes_since(0);
        let seqs: Vec<u64> = all.iter().map(|c| c.seq).collect();
        assert_eq!(seqs, (1..=latest).collect::<Vec<u64>>());
        assert_eq!(d.changes_since(latest).0.len(), 0);
        assert_eq!(d.changes_since(2).0.len(), (latest - 2) as usize);
    }

    #[test]
    fn failures_refusals_and_skips() {
        let d = FakeDesktop::new();
        let r = d.act(&[invoke("e99"), invoke("e1")], true);
        assert_eq!(r[0].effect, Effect::Failed);
        assert_eq!(r[0].error, Some(ErrorCode::StaleRef));
        assert_eq!(r[1].effect, Effect::Skipped);
        let r = d.act(&[invoke("e5"), invoke("e1")], false);
        assert_eq!(r[0].effect, Effect::Refused);
        assert_eq!(r[1].effect, Effect::Confirmed);
        let many: Vec<Step> = (0..33).map(|_| invoke("e1")).collect();
        let r = d.act(&many, true);
        assert_eq!(r.len(), 33);
        assert!(r
            .iter()
            .all(|x| x.effect == Effect::Refused && x.error == Some(ErrorCode::Invalid)));
    }

    #[test]
    fn stop_refuses_every_step_and_cannot_be_undone() {
        let d = FakeDesktop::new();
        d.stop("test");
        d.stop("second");
        let st = d.status();
        assert_eq!(st.state, RunState::Stopped);
        assert_eq!(st.reason.as_deref(), Some("test"));
        let r = d.act(&[invoke("e1"), invoke("e1")], true);
        assert!(r
            .iter()
            .all(|x| x.effect == Effect::Refused && x.error == Some(ErrorCode::Stopped)));
        assert_eq!(d.changes_since(0).1, 0);
    }

    #[test]
    fn find_ranks_exact_then_prefix_then_anywhere() {
        let d = FakeDesktop::new();
        let q = |text: &str, role: Option<&str>, window: WindowSel| Query {
            text: text.into(),
            role: role.map(String::from),
            window,
        };
        let hits = d.find(&q("a", None, WindowSel::All), 20).unwrap();
        let refs: Vec<&str> = hits.iter().map(|h| h.element.r.as_str()).collect();
        assert_eq!(&refs[..2], ["e1", "e8"]); // "Add", "Alpha" start with a
        assert!(refs.contains(&"e12")); // "Save" holds an a
        let hits = d.find(&q("add", None, WindowSel::All), 20).unwrap();
        assert_eq!(hits[0].element.r, "e1");
        let hits = d.find(&q("", Some("button"), WindowSel::All), 20).unwrap();
        assert_eq!(hits.len(), 3);
        let hits = d
            .find(&q("hello", None, WindowSel::Id(NOTES_ID)), 20)
            .unwrap();
        assert_eq!(hits[0].element.r, "e11");
        assert_eq!(
            d.find(&q("x", None, WindowSel::Id(7)), 20)
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        assert_eq!(d.find(&q("", None, WindowSel::All), 2).unwrap().len(), 2);
    }

    #[test]
    fn wait_honours_any_change_and_quiet() {
        let d = std::sync::Arc::new(FakeDesktop::new());
        let r = d.wait(0, &WaitUntil::AnyChange, 30).unwrap();
        assert!(!r.met);
        assert!(r.waited_ms >= 25);
        let other = d.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            other.act(
                &[Step::Invoke {
                    target: "e1".into(),
                }],
                true,
            )
        });
        let r = d.wait(0, &WaitUntil::AnyChange, 5_000).unwrap();
        assert!(r.met);
        assert_eq!(r.changes.len(), 1);
        assert_eq!(r.seq, 1);
        assert!(r.waited_ms < 4_000);
        worker.join().unwrap();
        // Quiet: the change above was a moment ago.
        let begun = Instant::now();
        let r = d.wait(1, &WaitUntil::Quiet { ms: 80 }, 5_000).unwrap();
        assert!(r.met);
        assert!(begun.elapsed() < Duration::from_millis(2_000));
        let r = d.wait(1, &WaitUntil::Quiet { ms: 5_000 }, 40).unwrap();
        assert!(!r.met);
    }

    #[test]
    fn wait_sees_windows_elements_and_text() {
        let d = FakeDesktop::new();
        let present = |title: &str, present: bool| WaitUntil::Window {
            title_contains: title.into(),
            present,
        };
        assert!(d.wait(0, &present("fake notes", true), 10).unwrap().met);
        assert!(!d.wait(0, &present("Calculator", true), 10).unwrap().met);
        assert!(d.wait(0, &present("Calculator", false), 10).unwrap().met);
        let r = d.act(
            &[Step::Open {
                target: "Calculator".into(),
            }],
            true,
        );
        assert_eq!(r[0].route, "shell");
        assert!(d.wait(0, &present("Calculator", true), 10).unwrap().met);
        let text = WaitUntil::Text {
            contains: "HELLO".into(),
            window: WindowSel::Id(NOTES_ID),
        };
        assert!(d.wait(0, &text, 10).unwrap().met);
        let element = WaitUntil::Element {
            query: Query {
                text: "Save".into(),
                role: Some("button".into()),
                window: WindowSel::All,
            },
            present: true,
        };
        assert!(d.wait(0, &element, 10).unwrap().met);
    }

    #[test]
    fn focus_moves_a_window_to_the_front() {
        let d = FakeDesktop::new();
        let r = d.act(
            &[Step::Focus {
                window: WindowSel::Title("notes".into()),
            }],
            true,
        );
        assert_eq!(r[0].effect, Effect::Confirmed);
        assert_eq!(r[0].step, "focus \"notes\"");
        let windows = d.windows().unwrap();
        assert_eq!(windows[0].id, NOTES_ID);
        assert!(windows[0].focused && !windows[1].focused);
    }

    #[test]
    fn look_returns_a_png_with_the_right_header() {
        let d = FakeDesktop::new();
        let look = d
            .look(&LookTarget::Window(WindowSel::Focused), 1024)
            .unwrap();
        assert_eq!(
            &look.png[..8],
            &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
        );
        assert_eq!(&look.png[12..16], b"IHDR");
        assert_eq!(&look.png[16..24], &[0, 0, 0, 4, 0, 0, 0, 4]);
        assert_eq!(&look.png[look.png.len() - 8..look.png.len() - 4], b"IEND");
        // The well-known CRC of an empty IEND chunk.
        assert_eq!(&look.png[look.png.len() - 4..], &[0xAE, 0x42, 0x60, 0x82]);
        assert_eq!(look.rect, Rect::new(100, 100, 800, 600));
        assert_eq!(look.colors.len(), 2);
        assert_eq!(
            d.look(&LookTarget::Element("e1".into()), 0).unwrap().rect,
            Rect::new(120, 150, 80, 30)
        );
        assert_eq!(
            d.look(&LookTarget::Element("e77".into()), 0)
                .unwrap_err()
                .code,
            ErrorCode::StaleRef
        );
    }
}
