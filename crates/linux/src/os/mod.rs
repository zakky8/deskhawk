//! The Linux system behind the engine: AT-SPI over D-Bus for windows,
//! reading, events and accessibility actions; X11 for the window manager's
//! view of windows, real input, the guard and the screen.
//!
//! **Run on Linux only in CI and on a virtual display.** Everything in this
//! folder compiles for Linux. What the desktop jobs of CI cover, and the parts
//! that section 12 of `TESTING.md` names, have talked to a real accessibility
//! bus and X server, on hosted Ubuntu machines and on a virtual display. No
//! person has reported using it on their own desktop. The rest of that file
//! lists what to try.
//!
//! What a session allows:
//!
//! | | X11 | Wayland |
//! |---|---|---|
//! | windows, reading, events, accessibility actions | AT-SPI | AT-SPI |
//! | window order, minimized, bring to front | window manager (EWMH) | no |
//! | real mouse and keyboard input | XTEST | no: `Unsupported` |
//! | the person's input, the stop key | XInput 2 raw events, key grab | no |
//! | the screen's pixels | root window | no: `Unsupported` |
//! | the clipboard | selection `CLIPBOARD` | no: `Unsupported` |
//! | installed programs | desktop entries | desktop entries |
//!
//! On Wayland a client may not send input to other apps, see input meant
//! for them, hold a key for itself or read the screen. The portals for it
//! (RemoteDesktop, ScreenCast) are not built, so those operations return
//! `Unsupported` and their capabilities are left out of the status.

mod bus;
mod checks;
mod events;
mod gtk4;
mod menus;
#[cfg(test)]
mod pretend;
mod programs;
mod reader;
mod rows;
mod selection;
mod x11;
mod xwatch;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deskhawk_core::place::{Arrange, Display, Place};
use deskhawk_core::{Bounds, Error, ErrorCode, MouseButton, Program, Rect, Result, WindowInfo};
use deskhawk_scene::held::{Cut, Point, Way};
use deskhawk_scene::paste::{Clipboard, Lent};

use self::bus::{A11y, Args, Call, ObjectRef, Speed};
use self::events::Events;
use self::reader::{Lists, Places};
use self::x11::X;
use self::xwatch::Watch;
use crate::engine::{lock, Hub};
use crate::guard;
use crate::pairs::{self, Pair, Pairs, Seen};
use crate::places::Counts;
use crate::roles::{
    self, ActionWant, Ifaces, ROLE_PASSWORD_TEXT, STATE_ACTIVE, STATE_CHECKED, STATE_EXPANDED,
    STATE_FOCUSED, STATE_HORIZONTAL, STATE_ICONIFIED, STATE_PRESSED, STATE_SHOWING,
};
use crate::session::{self, SessionKind};
use crate::system::MenuOp;
use crate::system::{Caps, ElementOp, Handle, ReadOut, Sent, System};
use crate::tree::NULL_PATH;
use crate::under::{self, Under};
use crate::winlog::{self, WindowIds};
use crate::{Key, LinuxConfig};

/// The whole of one window list may take this long.
const LIST_DEADLINE: Duration = Duration::from_secs(2);
/// The accessibility switch is asked again after this long.
const ENABLED_FRESH: Duration = Duration::from_secs(1);
/// Most apps and most top-level objects of one app taken into a list.
const MAX_APPS: usize = 256;
const MAX_FRAMES: usize = 64;
/// Most named actions of one element looked at.
const MAX_ACTIONS: i32 = 16;
/// `Component.ScrollTo`: "anywhere", the least movement that shows it.
const SCROLL_ANYWHERE: u32 = 6;
/// How long `open` watches the opener for an early failure.
const OPEN_WATCH: Duration = Duration::from_millis(800);
/// The text of a longer field, in characters, is not compared.
const MOST_FIELD: i32 = 1_000_000;

/// What `NoAccess` says when the desktop's accessibility switch is off.
/// The command sets the same `org.a11y.Status.IsEnabled` property this
/// engine reads. The engine never runs it.
const SWITCH_OFF: &str = "the desktop's accessibility switch is off, so apps do not publish their controls; turn it on with: \
     busctl --user set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true";

/// A top-level object of an app, as AT-SPI describes it.
#[derive(Clone, Debug)]
struct Frame {
    handle: Handle,
    title: String,
    app: String,
    pid: u32,
    rect: Rect,
    states: u64,
    /// From before the app stopped answering.
    old: bool,
}

/// A frame as it is looked for among the X windows.
fn seen(frame: &Frame) -> Seen<'_> {
    Seen {
        handle: &frame.handle,
        pid: frame.pid,
        title: &frame.title,
        rect: frame.rect,
        shows: frame.states & (STATE_SHOWING | STATE_ACTIVE | STATE_ICONIFIED) != 0,
        minimized: frame.states & STATE_ICONIFIED != 0,
        active: frame.states & STATE_ACTIVE != 0,
        old: frame.old,
    }
}

/// What the last list learned about a window beyond its `WindowInfo`.
#[derive(Clone, Copy, Debug, Default)]
struct Meta {
    /// The window manager's window, where one was matched.
    xid: Option<u32>,
    /// Where none was: the active window it is, while that stays active.
    in_front: Option<u32>,
    /// Its place can be that of another window.
    guess: bool,
    /// The X window whose clicks count as its own: one of these, or that of
    /// a window like it in the same program.
    clicks: Option<u32>,
    /// Added to element positions to make them screen positions.
    shift: (i32, i32),
    /// The X window whose place the list gives for it, sure or not.
    drawn: Option<u32>,
}

impl Meta {
    /// The X window that a step for one window asks something of.
    fn xid(known: Option<&Meta>) -> Result<u32> {
        let known = known.ok_or_else(|| Error::not_found("the window closed"))?;
        known.xid.ok_or_else(|| {
            Error::refused(
                "it cannot be told for sure which of the window manager's windows this one is, so nothing was asked of it",
            )
        })
    }
}

pub struct LinuxSystem {
    kind: SessionKind,
    hub: Arc<Hub>,
    a11y: A11y,
    ids: Arc<Mutex<WindowIds>>,
    x: Option<X>,
    watch: Option<Watch>,
    events: Option<Events>,
    caps: Caps,
    meta: Mutex<HashMap<u64, Meta>>,
    /// Which X window is which of the apps' windows, as far as it is sure.
    pairs: Mutex<Pairs>,
    /// Each app's windows from the last list, kept for an app that has
    /// stopped answering so its windows do not seem to close.
    last: Mutex<HashMap<String, Vec<Frame>>>,
    /// The accessibility switch and when it was read.
    enabled: Mutex<Option<(Instant, bool)>>,
    /// The app of each tracked window, for when tracking ends.
    tracked: Mutex<HashMap<u64, String>>,
    /// The name and version of the toolkit of each app that was asked.
    toolkits: Mutex<HashMap<String, (String, String)>>,
}

impl LinuxSystem {
    /// Connect to the accessibility bus and, in an X11 session, to the X
    /// server; start the event thread and the guard. `Unsupported` when the
    /// session has no accessibility bus.
    pub fn start(cfg: &LinuxConfig, hub: Arc<Hub>) -> Result<Arc<LinuxSystem>> {
        let hot = guard::hotkey_parts(&cfg.guard.stop_hotkey)?;
        let var = |name: &str| std::env::var(name).ok();
        let kind = session::detect_session(
            var("XDG_SESSION_TYPE").as_deref(),
            var("WAYLAND_DISPLAY").as_deref(),
            var("DISPLAY").as_deref(),
        );
        let a11y = A11y::connect(Duration::from_millis(
            cfg.read_deadline_ms.clamp(100, 30_000),
        ))?;
        let ids = Arc::new(Mutex::new(WindowIds::default()));

        // Only a real X11 session gets the X side. In a Wayland session the
        // X display is XWayland, which shows X11 apps only.
        let x = if kind == SessionKind::X11 {
            X::connect().ok()
        } else {
            None
        };
        let watch = x
            .as_ref()
            .and_then(|_| xwatch::start(Arc::clone(&hub), &cfg.guard, hot).ok());
        let events = if cfg.track_events {
            Events::start(a11y.address(), Arc::clone(&hub), Arc::clone(&ids)).ok()
        } else {
            None
        };
        let caps = Caps {
            events: events.is_some(),
            guard: watch.as_ref().is_some_and(|w| w.guard),
            stop_key: watch.as_ref().is_some_and(|w| w.stop_key),
            input: x.as_ref().is_some_and(X::has_xtest),
            look: x.as_ref().is_some_and(X::can_capture),
        };
        crate::debug(|| {
            format!(
                "session {}, x11 {}, capabilities {caps:?}",
                kind.name(),
                x.is_some()
            )
        });
        Ok(Arc::new(LinuxSystem {
            kind,
            hub,
            a11y,
            ids,
            x,
            watch,
            events,
            caps,
            meta: Mutex::new(HashMap::new()),
            pairs: Mutex::new(Pairs::default()),
            last: Mutex::new(HashMap::new()),
            enabled: Mutex::new(None),
            tracked: Mutex::new(HashMap::new()),
            toolkits: Mutex::new(HashMap::new()),
        }))
    }

    /// The kind of session to give as the reason when there is no X side.
    fn missing(&self) -> SessionKind {
        match self.kind {
            // An X11 session whose display did not accept a connection.
            SessionKind::X11 => SessionKind::Unknown,
            other => other,
        }
    }

    /// The coordinates asked of apps. With an X connection: the screen's.
    /// **On Wayland an app is not told where its window is on the screen,
    /// so positions are asked, and reported, relative to the window**: a
    /// window's own rectangle starts at 0,0 and every element's rectangle
    /// is its place inside the window.
    fn coord(&self) -> u32 {
        if self.x.is_some() {
            reader::COORD_SCREEN
        } else {
            reader::COORD_WINDOW
        }
    }

    /// With the desktop's accessibility switch off, say what to turn on. A
    /// switch that cannot be read is not taken as off.
    fn require_enabled(&self) -> Result<()> {
        let mut slot = lock(&self.enabled);
        let on = match *slot {
            Some((at, on)) if at.elapsed() < ENABLED_FRESH => on,
            _ => {
                let on = self.a11y.enabled().unwrap_or(true);
                *slot = Some((Instant::now(), on));
                on
            }
        };
        if on {
            Ok(())
        } else {
            Err(Error::new(ErrorCode::NoAccess, SWITCH_OFF))
        }
    }

    /// Every app's top-level objects that are windows.
    fn frames(&self) -> Result<Vec<Frame>> {
        let end = Instant::now() + LIST_DEADLINE;
        let root = Handle::new(bus::REGISTRY_BUS, bus::ROOT_PATH);
        let reply = self
            .a11y
            .call_patient(
                Speed::Fast,
                &Call::method(&root, bus::ACCESSIBLE, "GetChildren", Args::None),
            )
            .map_err(|_| Error::os("the accessibility registry did not answer"))?;
        let apps = bus::handles(&Some(reply), MAX_APPS);
        // These are not asked now, and that can end before the list is made.
        let mut left_alone: Vec<&str> = apps.iter().map(|app| app.bus.as_str()).collect();
        left_alone.retain(|bus| self.a11y.penalised(bus));

        // Each app: its top-level objects and its name.
        let mut calls = Vec::with_capacity(apps.len() * 2);
        for app in &apps {
            calls.push(Call::method(
                app,
                bus::ACCESSIBLE,
                "GetChildren",
                Args::None,
            ));
            calls.push(Call::get(app, bus::ACCESSIBLE, "Name"));
        }
        let replies = self.a11y.batch(Speed::Fast, &calls, end)?;
        let buses: Vec<&str> = apps.iter().map(|app| app.bus.as_str()).collect();
        let pids = self.a11y.pids(&buses, end)?;
        let mut names: Vec<String> = Vec::with_capacity(apps.len());
        let mut candidates: Vec<(Handle, usize)> = Vec::new();
        for (i, two) in replies.chunks(2).enumerate() {
            names.push(
                two.get(1)
                    .and_then(bus::property::<String>)
                    .unwrap_or_default(),
            );
            let Some(kids) = two.first() else { continue };
            candidates.extend(
                bus::handles(kids, MAX_FRAMES)
                    .into_iter()
                    .filter(|h| h.path != NULL_PATH)
                    .map(|h| (h, i)),
            );
        }

        // Each top-level object: role, title, states, rectangle.
        let coord = self.coord();
        let mut calls = Vec::with_capacity(candidates.len() * 4);
        for (object, _) in &candidates {
            calls.push(Call::method(object, bus::ACCESSIBLE, "GetRole", Args::None));
            calls.push(Call::get(object, bus::ACCESSIBLE, "Name"));
            calls.push(Call::method(
                object,
                bus::ACCESSIBLE,
                "GetState",
                Args::None,
            ));
            calls.push(Call::method(
                object,
                bus::COMPONENT,
                "GetExtents",
                Args::U32(coord),
            ));
        }
        let replies = self.a11y.batch(Speed::Fast, &calls, end)?;
        let mut frames: Vec<Frame> = Vec::new();
        for ((object, app), four) in candidates.iter().zip(replies.chunks(4)) {
            let [role, name, states, extents] = four else {
                continue;
            };
            let Some(role) = bus::body::<u32>(role) else {
                continue;
            };
            if !roles::is_window_role(role) {
                continue;
            }
            frames.push(Frame {
                handle: object.clone(),
                title: bus::property::<String>(name).unwrap_or_default(),
                app: names.get(*app).cloned().unwrap_or_default(),
                pid: pids.get(*app).copied().unwrap_or(0),
                rect: reader::rect_of(extents).unwrap_or_default(),
                states: roles::states_from_wire(&bus::body::<Vec<u32>>(states).unwrap_or_default()),
                old: false,
            });
        }

        // An app that is not answering keeps the windows it had.
        let mut last = lock(&self.last);
        for bus in &buses {
            if left_alone.contains(bus) || self.a11y.penalised(bus) {
                frames.retain(|f| f.handle.bus != *bus);
                let had = last.get(*bus).into_iter().flatten().cloned();
                frames.extend(had.map(|f| Frame { old: true, ..f }));
            }
        }
        last.clear();
        for frame in &frames {
            last.entry(frame.handle.bus.clone())
                .or_default()
                .push(frame.clone());
        }
        lock(&self.toolkits).retain(|bus, _| last.contains_key(bus));
        Ok(frames)
    }

    fn states(&self, object: &Handle) -> Result<u64> {
        let reply = self.a11y.call(
            Speed::Fast,
            &Call::method(object, bus::ACCESSIBLE, "GetState", Args::None),
        )?;
        Ok(roles::states_from_wire(
            &bus::body::<Vec<u32>>(&Some(reply)).unwrap_or_default(),
        ))
    }

    fn ifaces(&self, object: &Handle) -> Result<Ifaces> {
        let reply = self.a11y.call(
            Speed::Fast,
            &Call::method(object, bus::ACCESSIBLE, "GetInterfaces", Args::None),
        )?;
        let names: Vec<String> = bus::body(&Some(reply)).unwrap_or_default();
        Ok(Ifaces::from_names(names.iter().map(String::as_str)))
    }

    /// A call that does something and answers true when it did. The app is
    /// given the read deadline for it and is not set aside when it takes
    /// longer: an action that opens a dialog may answer only when the
    /// dialog closes.
    fn ask(&self, call: &Call<'_>, refusal: &str) -> Result<()> {
        let reply = self.a11y.call_patient(Speed::Slow, call)?;
        match bus::body::<bool>(&Some(reply)) {
            Some(false) => Err(Error::refused(refusal)),
            // True, or an app that answers with nothing where a flag belongs.
            _ => Ok(()),
        }
    }

    /// Which of the element's named actions this is, by its number. `None`
    /// when it offers none that is.
    fn action_for(&self, object: &Handle, want: ActionWant) -> Result<Option<i32>> {
        let call = Call::get(object, bus::ACTION, "NActions");
        let reply = match self.a11y.call(Speed::Fast, &call) {
            Err(e) if e.code == ErrorCode::Refused => return Ok(None),
            reply => reply?,
        };
        let count = bus::property::<i32>(&Some(reply))
            .unwrap_or(0)
            .clamp(0, MAX_ACTIONS);
        if count == 0 {
            return Ok(None);
        }
        // The names are the toolkit's own words ("click", "press",
        // "toggle", "expand or contract"), not the translated ones.
        let calls: Vec<Call<'_>> = (0..count)
            .map(|i| Call::method(object, bus::ACTION, "GetName", Args::I32(i)))
            .collect();
        let replies = self
            .a11y
            .batch(Speed::Fast, &calls, Instant::now() + LIST_DEADLINE)?;
        // An app that stopped answering would run whatever is asked of it
        // later, and which action that is it has not told.
        if self.a11y.penalised(&object.bus) {
            return Err(self.a11y.busy());
        }
        let names: Vec<Option<String>> = replies.iter().map(bus::body).collect();
        Ok(roles::pick_told(&names, want).map(|index| index as i32))
    }

    /// Run one of the element's named actions. `now` is asked right before
    /// the request goes out, once the app has told what it offers.
    fn do_action(
        &self,
        object: &Handle,
        want: ActionWant,
        now: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let index = self
            .action_for(object, want)?
            .ok_or_else(|| Error::refused("the element offers no action"))?;
        now()?;
        self.ask(
            &Call::method(object, bus::ACTION, "DoAction", Args::I32(index)),
            "the app answered that it did not do the action",
        )
    }

    /// Put text into an entry field, or a number into a slider or spin box.
    fn set(&self, object: &Handle, text: &str) -> Result<()> {
        let ifaces = self.ifaces(object)?;
        if ifaces.has(Ifaces::EDITABLE_TEXT) {
            let call = Call::method(
                object,
                bus::EDITABLE_TEXT,
                "SetTextContents",
                Args::Text(text.to_string()),
            );
            return self.ask(&call, "the field did not take the text");
        }
        if ifaces.has(Ifaces::VALUE) {
            let number: f64 = text
                .trim()
                .parse()
                .map_err(|_| Error::invalid("this element takes a number"))?;
            if !number.is_finite() {
                return Err(Error::invalid("this element takes a number"));
            }
            self.a11y.call_patient(
                Speed::Slow,
                &Call::set_number(object, bus::VALUE, "CurrentValue", number),
            )?;
            return Ok(());
        }
        Err(Error::refused(
            "the element takes neither text nor a number",
        ))
    }

    fn parent_of(&self, object: &Handle) -> Result<Option<Handle>> {
        let call = Call::get(object, bus::ACCESSIBLE, "Parent");
        let parent = self.a11y.call(Speed::Fast, &call)?;
        let parent = bus::property::<ObjectRef>(&Some(parent)).map(|p| bus::handle_of(&p));
        Ok(parent.filter(|p| p.path != NULL_PATH))
    }

    pub(super) fn index_in_parent(&self, object: &Handle) -> Result<i32> {
        let call = Call::method(object, bus::ACCESSIBLE, "GetIndexInParent", Args::None);
        let index = self.a11y.call(Speed::Fast, &call)?;
        bus::body::<i32>(&Some(index))
            .filter(|i| *i >= 0)
            .ok_or_else(|| Error::os("the element did not tell its place in its parent"))
    }

    /// Select an element: its parent is asked to select it; a radio button,
    /// whose parent has no selection, is pressed instead.
    fn select(&self, object: &Handle) -> Result<()> {
        if let Some(parent) = self.parent_of(object)? {
            if self.ifaces(&parent)?.has(Ifaces::SELECTION) {
                if self.is_gtk4(&object.bus)? {
                    return self.select_gtk4(object, &parent);
                }
                let index = self.index_in_parent(object)?;
                return self.ask(
                    &Call::method(&parent, bus::SELECTION, "SelectChild", Args::I32(index)),
                    "the app did not select the element",
                );
            }
        }
        self.do_action(object, ActionWant::Default, &|| Ok(()))
    }

    /// Move a scroll bar by wheel notches through its Value interface.
    fn scroll_bar(&self, object: &Handle, dx: i32, dy: i32) -> Result<()> {
        let calls = [
            Call::get(object, bus::VALUE, "CurrentValue"),
            Call::get(object, bus::VALUE, "MinimumValue"),
            Call::get(object, bus::VALUE, "MaximumValue"),
            Call::get(object, bus::VALUE, "MinimumIncrement"),
            Call::method(object, bus::ACCESSIBLE, "GetState", Args::None),
        ];
        let replies = self
            .a11y
            .batch(Speed::Fast, &calls, Instant::now() + LIST_DEADLINE)?;
        let [current, min, max, step, states] = replies.as_slice() else {
            return Err(Error::os("the scroll bar did not answer"));
        };
        let number = |reply: &Option<zbus::Message>| bus::property::<f64>(reply);
        let (Some(current), Some(min), Some(max)) = (number(current), number(min), number(max))
        else {
            return Err(Error::refused("the element has no position to scroll"));
        };
        let horizontal =
            roles::states_from_wire(&bus::body::<Vec<u32>>(states).unwrap_or_default())
                & STATE_HORIZONTAL
                != 0;
        let notches = match (horizontal, dx, dy) {
            (true, dx, dy) if dx != 0 || dy == 0 => dx,
            (true, _, dy) => dy,
            (false, dx, 0) => dx,
            (false, _, dy) => dy,
        };
        let target = roles::scrolled_value(current, min, max, number(step).unwrap_or(0.0), notches);
        if target == current {
            return Ok(());
        }
        self.a11y.call_patient(
            Speed::Slow,
            &Call::set_number(object, bus::VALUE, "CurrentValue", target),
        )?;
        Ok(())
    }

    /// Asked before every input event: has the stop latch been set, or has
    /// the person started to use the mouse or keyboard?
    fn go_on(&self) -> Result<()> {
        if self.hub.guard.stopped() {
            let reason = self.hub.guard.stop_reason().unwrap_or_default();
            return Err(Error::new(ErrorCode::Stopped, format!("stopped: {reason}")));
        }
        if self.caps.guard && self.hub.guard.paused() {
            return Err(Error::new(
                ErrorCode::Paused,
                "the person started using the mouse or keyboard",
            ));
        }
        Ok(())
    }

    fn input(&self) -> Result<&X> {
        match &self.x {
            Some(x) if x.has_xtest() => Ok(x),
            _ => Err(Error::unsupported(self.why_no_input())),
        }
    }

    /// The window manager's window for one of the engine's.
    fn xid(&self, id: u64) -> Result<u32> {
        Meta::xid(lock(&self.meta).get(&id))
    }

    fn display(&self) -> Result<&X> {
        self.x.as_ref().ok_or_else(|| {
            let portal = self.a11y.has_portal();
            Error::unsupported(session::no_look_reason(self.missing(), portal))
        })
    }

    fn clipboard_display(&self) -> Result<&X> {
        self.x
            .as_ref()
            .ok_or_else(|| Error::unsupported(session::no_clipboard_reason(self.missing())))
    }
}

impl Clipboard for LinuxSystem {
    fn lend(&self, text: &str) -> Result<Box<dyn Lent + '_>> {
        Ok(Box::new(selection::lend(self.clipboard_display()?, text)?))
    }
}

impl System for LinuxSystem {
    fn caps(&self) -> Caps {
        self.caps
    }

    fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        self.require_enabled()?;
        let frames = self.frames()?;
        // On X11 the window manager tells the order and what is minimized.
        let xlist = self.x.as_ref().and_then(|x| x.list().ok());
        let all: Vec<Seen<'_>> = frames.iter().map(seen).collect();
        let (wins, active) = match &xlist {
            Some(xlist) => (xlist.wins.as_slice(), xlist.active),
            None => (&[][..], 0),
        };
        let pairs: Vec<Pair> = match &xlist {
            Some(_) => lock(&self.pairs).join(&all, wins, active),
            None => vec![Pair::default(); frames.len()],
        };
        let matches: Vec<Option<usize>> = pairs.iter().map(|pair| pair.window()).collect();
        let in_front = match &self.x {
            Some(_) => pairs::with_focus(&all, &pairs, wins, active),
            // On Wayland the word of the apps is all there is.
            None => all.iter().map(|f| f.active).collect(),
        };

        let mut ids = lock(&self.ids);
        let mut meta: HashMap<u64, Meta> = HashMap::new();
        // (matched or not, place in the window manager's order, focused last or first, place in the registry)
        let mut out: Vec<((u8, usize, u8, usize), WindowInfo)> = Vec::new();
        for (i, frame) in frames.iter().enumerate() {
            let xwin = matches[i].and_then(|j| xlist.as_ref().and_then(|l| l.wins.get(j)));
            // An object an app keeps around unshown is not a window on screen.
            if xwin.is_none()
                && frame.states & (STATE_SHOWING | STATE_ACTIVE | STATE_ICONIFIED) == 0
            {
                continue;
            }
            let id = ids.id_for(&frame.handle);
            let focused = in_front[i];
            let sure = xwin.filter(|_| matches!(pairs[i], Pair::Sure(_)));
            let info = WindowInfo {
                id,
                // A minimized Qt window tells its app no name.
                title: match sure {
                    Some(x) if frame.title.is_empty() => x.title.clone(),
                    _ => frame.title.clone(),
                },
                app: frame.app.clone(),
                pid: frame.pid,
                rect: xwin.map_or(frame.rect, |x| x.rect),
                focused,
                minimized: xwin.map_or(frame.states & STATE_ICONIFIED != 0, |x| x.hidden),
                accessible: true,
            };
            meta.insert(
                id,
                Meta {
                    xid: sure.map(|x| x.xid),
                    in_front: xwin
                        .filter(|_| matches!(pairs[i], Pair::WhileActive(_)))
                        .map(|x| x.xid),
                    guess: pairs[i].place_is_a_guess(&all[i], wins),
                    clicks: pairs[i].for_clicks(&all[i], wins).map(|at| wins[at].xid),
                    shift: winlog::origin_shift(frame.rect, xwin.map(|x| x.rect)),
                    drawn: xwin.map(|x| x.xid),
                },
            );
            let order = match matches[i] {
                Some(place) => (0, place, 0, i),
                None => (1, 0, u8::from(!focused), i),
            };
            out.push((order, info));
        }
        out.sort_by_key(|(order, _)| *order);
        let mut list: Vec<WindowInfo> = out.into_iter().map(|(_, info)| info).collect();
        // One window has the focus, at most.
        let mut seen = false;
        for info in &mut list {
            info.focused &= !seen;
            seen |= info.focused;
        }
        ids.retain(&list.iter().map(|w| w.id).collect());
        *lock(&self.meta) = meta;
        Ok(list)
    }

    fn read_window(&self, id: u64, deadline: Duration) -> Result<ReadOut> {
        self.require_enabled()?;
        let frame = lock(&self.ids)
            .handle(id)
            .ok_or_else(|| Error::stale("the window is gone"))?;
        let known = lock(&self.meta).get(&id).copied().unwrap_or_default();
        // What is asked about the toolkit below is known after this.
        self.toolkit_within(&frame.bus, Speed::Slow)?;
        let counts = self.counts(&frame.bus)?;
        let inside = |window| self.inside(counts, known.drawn, window);
        let places = match counts {
            Counts::OnScreen => Places::Told {
                coord: self.coord(),
                shift: known.shift,
            },
            Counts::Content => Places::Inside(Some(&inside)),
            Counts::Wrong => Places::Inside(None),
        };
        let lists = Lists {
            rows_tell_late: self.is_gtk4(&frame.bus)?,
            cells_by_place: self.is_gtk3(&frame.bus)?,
        };
        reader::read(&self.a11y, &frame, &places, lists, deadline)
    }

    fn is_silent(&self, id: u64) -> bool {
        let frame = lock(&self.ids).handle(id);
        frame.is_some_and(|frame| self.a11y.penalised(&frame.bus))
    }

    fn element_op(&self, handle: &Handle, op: &ElementOp) -> Result<()> {
        match op {
            ElementOp::Invoke => {
                self.do_action(handle, ActionWant::Default, &|| self.is_what_opens(handle))
            }
            ElementOp::Set(text) => self.set(handle, text),
            ElementOp::Toggle(to) => {
                if let Some(to) = to {
                    let on = self.states(handle)? & (STATE_CHECKED | STATE_PRESSED) != 0;
                    if on == *to {
                        return Ok(());
                    }
                }
                self.do_action(handle, ActionWant::Toggle, &|| Ok(()))
            }
            ElementOp::Select => self.select(handle),
            ElementOp::Expand(open) => {
                if (self.states(handle)? & STATE_EXPANDED != 0) == *open {
                    return Ok(());
                }
                self.do_action(
                    handle,
                    if *open {
                        ActionWant::Open
                    } else {
                        ActionWant::Close
                    },
                    &|| Ok(()),
                )
            }
            ElementOp::Scroll(dx, dy) => self.scroll_bar(handle, *dx, *dy),
            ElementOp::Focus => self.ask(
                &Call::method(handle, bus::COMPONENT, "GrabFocus", Args::None),
                "the element did not take the keyboard focus",
            ),
            ElementOp::IntoView => {
                // The answer does not matter: the element's place is read afterwards.
                self.a11y
                    .call(
                        Speed::Fast,
                        &Call::method(
                            handle,
                            bus::COMPONENT,
                            "ScrollTo",
                            Args::U32(SCROLL_ANYWHERE),
                        ),
                    )
                    .map(|_| ())
            }
        }
    }

    fn element_rect(&self, window: u64, handle: &Handle) -> Result<Rect> {
        if self.is_told_inside(window)? {
            return self.place_inside(window, handle);
        }
        let reply = self.a11y.call(
            Speed::Fast,
            &Call::method(
                handle,
                bus::COMPONENT,
                "GetExtents",
                Args::U32(self.coord()),
            ),
        )?;
        let rect = reader::rect_of(&Some(reply))
            .ok_or_else(|| Error::os("the element did not tell its rectangle"))?;
        let shift = lock(&self.meta).get(&window).map_or((0, 0), |m| m.shift);
        Ok(Rect::new(
            rect.x.saturating_add(shift.0),
            rect.y.saturating_add(shift.1),
            rect.w,
            rect.h,
        ))
    }

    fn reaches(&self, window: u64, handle: &Handle, x: i32, y: i32) -> Result<()> {
        if self.is_told_inside(window)? {
            return self.answers_at(window, handle, (x, y));
        }
        if self.is_gtk3(&handle.bus)? {
            return self.is_cell_at(window, handle, (x, y));
        }
        Ok(())
    }

    fn focus_is_password(&self) -> Option<bool> {
        // Known only through focus events; with none seen, nobody can say.
        let focused = self.events.as_ref()?.focus()?;
        let reply = self
            .a11y
            .call(
                Speed::Fast,
                &Call::method(&focused, bus::ACCESSIBLE, "GetRole", Args::None),
            )
            .ok()?;
        bus::body::<u32>(&Some(reply)).map(|role| role == ROLE_PASSWORD_TEXT)
    }

    fn activate(&self, id: u64) -> Result<()> {
        let Some(x) = &self.x else {
            // On Wayland the word of the apps is all there is.
            let frame = lock(&self.ids).handle(id);
            let frame = frame.ok_or_else(|| Error::stale("the window is gone"))?;
            if self.states(&frame)? & STATE_ACTIVE != 0 {
                return Ok(());
            }
            return Err(Error::unsupported(session::no_front_reason(self.missing())));
        };
        let meta = lock(&self.meta).get(&id).copied().unwrap_or_default();
        if meta.in_front.is_some_and(|xid| x.active() == xid) {
            return Ok(());
        }
        let Some(xid) = meta.xid else {
            return Err(Error::refused("it cannot be told for sure which of the window manager's windows this one is, so it cannot be brought to the front"));
        };
        x.activate(xid)?;
        self.hub.windows_dirty();
        Ok(())
    }

    fn why_no_input(&self) -> String {
        match &self.x {
            Some(_) => "this step needs real mouse or keyboard input, and the X server has no XTEST extension to send it with".to_string(),
            None => session::no_input_reason(self.missing()).to_string(),
        }
    }

    fn under(&self, x: i32, y: i32, list: &[WindowInfo]) -> Result<Under> {
        let Some(server) = &self.x else {
            return Ok(under::by_place(list, x, y));
        };
        let layers = server.layers(x, y)?;
        let meta = lock(&self.meta);
        let own = |id: u64| meta.get(&id).and_then(|known| known.clicks);
        let listed: Vec<_> = list.iter().map(|w| (w, own(w.id))).collect();
        Ok(under::whose((x, y), &layers, &listed, server.numbers()))
    }

    fn click(&self, at: Point, button: MouseButton, count: u8, with: &[Key]) -> Sent {
        let guard = &self.hub.guard;
        self.input()?
            .click(at, button, count, with, guard, &|| self.go_on())
    }

    fn hover(&self, at: Point, beside: Point) -> Sent {
        self.input()?.hover(at, beside, &|| self.go_on())
    }

    /// The core protocol answers this, so it needs no XTEST: a window step
    /// asks it, and works where input cannot be sent.
    fn button_down(&self) -> Result<bool> {
        self.display()?.a_button_is_down()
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
        let x = self.input().map_err(Cut::before)?;
        x.drag(way, button, clear, bounds, begins, lands)
    }

    fn hold(
        &self,
        keys: &[Key],
        time: Duration,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
        begins: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Cut> {
        let x = self.input().map_err(Cut::before)?;
        x.hold(keys, time, &self.hub.guard, clear, bounds, begins)
    }

    fn scroll(&self, x: i32, y: i32, dx: i32, dy: i32) -> Sent {
        self.input()?.scroll(x, y, dx, dy, &|| self.go_on())
    }

    fn type_text(&self, text: &str) -> Sent {
        self.input()?.type_text(text, &|| self.go_on())
    }

    fn press(&self, keys: &[Key]) -> Sent {
        self.input()?.press(keys, &|| self.go_on())
    }

    fn screen(&self) -> Result<Rect> {
        let x = self.display()?;
        if !x.can_capture() {
            return Err(Error::unsupported(
                "the screen's pixel layout is not one this build can read",
            ));
        }
        x.screen()
    }

    fn capture(&self, rect: Rect) -> Result<Vec<u8>> {
        self.display()?.capture(rect)
    }

    fn no_desk(&self) -> Option<SessionKind> {
        self.x.is_none().then(|| self.missing())
    }

    fn displays(&self) -> Result<Vec<Display>> {
        self.display()?.displays()
    }

    fn place_is_a_guess(&self, id: u64) -> bool {
        lock(&self.meta).get(&id).is_some_and(|m| m.guess)
    }

    fn place(&self, id: u64) -> Result<Place> {
        self.display()?.place(self.xid(id)?)
    }

    fn arrange(&self, id: u64, to: &Arrange) -> Result<()> {
        self.display()?.arrange(self.xid(id)?, to)?;
        self.hub.windows_dirty();
        Ok(())
    }

    fn on_other_desktop(&self, id: u64) -> bool {
        // Two that cannot be told apart may have each other's window here:
        // how many are on the desktop that shows is right all the same.
        let xid = lock(&self.meta).get(&id).and_then(|m| m.drawn);
        match (&self.x, xid) {
            (Some(x), Some(xid)) => x.on_other_desktop(xid),
            _ => false,
        }
    }

    fn in_front(&self) -> u32 {
        self.x.as_ref().map_or(0, |x| x.active())
    }

    fn opens_menu(&self, item: &Handle) -> Result<bool> {
        self.is_submenu(item)
    }

    fn shortcuts(&self, item: &Handle) -> Result<String> {
        self.key_bindings(item)
    }

    fn menu_op(&self, item: &Handle, op: MenuOp, now: &dyn Fn() -> Result<()>) -> Result<()> {
        self.run_item(item, op, now)
    }

    fn pressed_by_key(&self, item: &Handle) -> Result<bool> {
        self.is_held_by_a_press(item)
    }

    fn choose(&self, item: &Handle, now: &dyn Fn() -> Result<()>) -> Result<()> {
        self.choose_item(item, now)
    }

    fn shows(&self, item: &Handle) -> Result<bool> {
        Ok(self.states(item)? & STATE_SHOWING != 0)
    }

    fn menu_key(&self, keys: &[Key], now: &dyn Fn() -> Result<()>) -> Result<()> {
        // Once it is down it has to come up again, whatever happened.
        let down = Cell::new(false);
        let go_on = || if down.replace(true) { Ok(()) } else { now() };
        self.input()?.press(keys, &go_on).map_err(|e| e.why)
    }

    fn is_checked(&self, item: &Handle, name: &str) -> Result<bool> {
        self.has_check_mark(item, name)
    }

    /// The desktop's opener, started directly with the target as its one
    /// argument. No shell is involved.
    fn open(&self, target: &str) -> Result<()> {
        let target = session::clean_target(target)?;
        if !session::may_open(target, Path::new(target).exists()) {
            return Err(Error::not_found("open: there is no such file"));
        }
        let mut child = Command::new("xdg-open")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => {
                    Error::unsupported("xdg-open is not installed, so nothing can be opened")
                }
                _ => Error::os("xdg-open could not be started"),
            })?;
        // xdg-open ends at once with a code when it cannot open the target.
        let started = Instant::now();
        while started.elapsed() < OPEN_WATCH {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => {
                    let code = status
                        .code()
                        .map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
                    return Err(Error::refused(format!(
                        "xdg-open could not open the target (it ended with {code})"
                    )));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        // Still running: it waits for the app it started. Collect it when
        // it ends so it does not stay behind as a zombie.
        let _ = std::thread::Builder::new()
            .name("deskhawk-open".into())
            .spawn(move || {
                let _ = child.wait();
            });
        Ok(())
    }

    fn track(&self, id: u64) {
        let Some(events) = &self.events else { return };
        let Some(frame) = lock(&self.ids).handle(id) else {
            return;
        };
        if lock(&self.tracked).insert(id, frame.bus.clone()).is_none() {
            events.track(&frame.bus);
        }
    }

    fn untrack(&self, id: u64) {
        let Some(events) = &self.events else { return };
        if let Some(bus) = lock(&self.tracked).remove(&id) {
            events.untrack(&bus);
        }
    }

    fn shutdown(&self) {
        if let Some(events) = &self.events {
            events.shutdown();
        }
        if let (Some(watch), Some(x)) = (&self.watch, &self.x) {
            watch.shutdown(x);
        }
    }

    fn focused(&self, window: u64) -> Option<Handle> {
        // Known only through focus events; with none seen, nobody can say.
        let focused = self.events.as_ref()?.focus()?;
        let frame = lock(&self.ids).handle(window)?;
        (focused.bus == frame.bus && self.has_focus(&focused)).then_some(focused)
    }

    fn has_focus(&self, handle: &Handle) -> bool {
        self.states(handle)
            .is_ok_and(|states| states & STATE_FOCUSED != 0)
    }

    fn parent(&self, handle: &Handle) -> Option<Handle> {
        self.parent_of(handle).ok().flatten()
    }

    fn hides_text(&self, handle: &Handle) -> Option<bool> {
        let call = Call::method(handle, bus::ACCESSIBLE, "GetRole", Args::None);
        let reply = self.a11y.call(Speed::Fast, &call).ok()?;
        bus::body::<u32>(&Some(reply)).map(|role| role == ROLE_PASSWORD_TEXT)
    }

    fn field_text(&self, handle: &Handle) -> Option<String> {
        if self.hides_text(handle) != Some(false) {
            return None;
        }
        let call = Call::get(handle, bus::TEXT, "CharacterCount");
        let count = self.a11y.call(Speed::Fast, &call).ok()?;
        let count = bus::property::<i32>(&Some(count))?;
        if count > MOST_FIELD {
            return None;
        }
        let call = Call::method(handle, bus::TEXT, "GetText", Args::Pair(0, count));
        bus::body::<String>(&Some(self.a11y.call(Speed::Fast, &call).ok()?))
    }

    fn answers(&self, handle: &Handle) -> bool {
        // One that did not is left alone for a while.
        !self.a11y.penalised(&handle.bus)
    }

    fn clipboard(&self) -> &dyn Clipboard {
        self
    }

    fn clipboard_mark(&self) -> Result<u64> {
        self.clipboard_display()?;
        selection::mark()
    }

    fn clipboard_text(&self, mark: u64) -> Result<String> {
        self.clipboard_display()?;
        selection::text(mark)
    }

    fn programs(&self) -> Result<Vec<Program>> {
        programs::list()
    }

    fn open_program(&self, program: &Program, ready: &dyn Fn() -> Result<()>) -> Result<()> {
        programs::open(program, ready)
    }

    fn keeps_clipboard(&self) -> bool {
        crate::selection::hands_out()
    }
}

#[cfg(test)]
mod tests {
    use super::pretend::{Kind, Pretend};
    use super::*;
    use crate::tree::Unread;

    #[test]
    fn a_window_that_is_not_listed_any_more_closed() {
        let asked = |known: Option<&Meta>| Meta::xid(known).map_err(|e| e.code);
        let told = Meta {
            xid: Some(7),
            ..Meta::default()
        };
        assert_eq!(asked(Some(&told)), Ok(7));
        // One that is in front, or that has the place of one like it, is
        // still not told for sure.
        let unsure = Meta {
            in_front: Some(7),
            guess: true,
            ..Meta::default()
        };
        assert_eq!(asked(Some(&unsure)), Err(ErrorCode::Refused));
        assert_eq!(asked(None), Err(ErrorCode::NotFound));
    }

    /// Select one of these, and tell how that ended, what is selected then
    /// and what the program was asked to do.
    fn select(
        kind: Kind,
        items: &[(&'static str, bool)],
        selected: Option<usize>,
        name: &str,
    ) -> (Result<()>, Option<&'static str>, Vec<String>) {
        let p = Pretend::new(kind, items, selected);
        let done = p.sys.element_op(&p.item(name), &ElementOp::Select);
        let program = lock(&p.program);
        (done, program.picked(), program.asked.clone())
    }

    const ALL: [(&str, bool); 4] = [("A", true), ("B", true), ("C", true), ("D", true)];

    #[test]
    fn a_gtk_4_list_tells_its_places_only_while_it_shows_every_row() {
        let tells = |items: &[(&'static str, bool)]| {
            let p = Pretend::new(Kind::List, items, None);
            p.sys.tells_its_place(&p.list()).unwrap()
        };
        assert!(tells(&ALL));
        for hidden in 0..ALL.len() {
            let mut items = ALL;
            items[hidden].1 = false;
            assert!(!tells(&items), "row {hidden} is hidden");
        }
    }

    #[test]
    fn a_row_of_a_gtk_4_list_with_hidden_rows_is_not_selected() {
        let (done, picked, _) = select(Kind::List, &ALL, None, "C");
        assert_eq!((done, picked), (Ok(()), Some("C")));

        let filtered = [("A", false), ("B", true), ("C", true)];
        let (done, picked, asked) = select(Kind::List, &filtered, None, "C");
        let refused = done.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Refused);
        assert!(refused.message.contains("rows that it does not show"));
        assert_eq!((picked, asked.len()), (None, 0));
    }

    #[test]
    fn a_tab_of_a_gtk_4_notebook_is_selected_or_the_page_stays() {
        for (at, (name, _)) in ALL.iter().enumerate() {
            for front in 0..ALL.len() {
                let (done, picked, _) = select(Kind::Notebook, &ALL, Some(front), name);
                assert_eq!((done, picked), (Ok(()), Some(*name)), "{at} from {front}");
            }
        }
        // Whichever page is hidden and whichever is in front, the tab that
        // was asked for is in front afterwards, or the page from before is.
        let mut refused = 0;
        for hidden in 0..ALL.len() {
            let mut items = ALL;
            items[hidden].1 = false;
            for front in (0..ALL.len()).filter(|i| *i != hidden) {
                for name in ["A", "B", "C", "D"].iter().filter(|n| **n != ALL[hidden].0) {
                    let (done, picked, _) = select(Kind::Notebook, &items, Some(front), name);
                    let case = format!("{name} with {hidden} hidden from {front}");
                    match done {
                        Ok(()) => assert_eq!(picked, Some(*name), "{case}"),
                        Err(e) => {
                            assert_eq!(e.code, ErrorCode::Refused, "{case}");
                            assert_eq!(picked, Some(ALL[front].0), "{case}");
                            refused += 1;
                        }
                    }
                }
            }
        }
        assert!(refused > 0);
    }

    #[test]
    fn a_hidden_page_in_front_of_the_notebook_leaves_every_tab_alone() {
        let first_hidden = [("A", false), ("B", true), ("C", true)];
        let (done, picked, asked) = select(Kind::Notebook, &first_hidden, Some(1), "C");
        assert_eq!(done.unwrap_err().code, ErrorCode::Refused);
        assert_eq!((picked, asked.len()), (Some("B"), 0));
        // The one in front is selected already.
        let (done, _, asked) = select(Kind::Notebook, &first_hidden, Some(1), "B");
        assert_eq!((done, asked.len()), (Ok(()), 0));
    }

    #[test]
    fn after_a_stop_no_page_is_brought_back() {
        let hidden = [("A", true), ("B", false), ("C", true), ("D", true)];
        for stops in [false, true] {
            let p = Pretend::new(Kind::Notebook, &hidden, Some(0));
            if stops {
                let hub = Arc::clone(&p.sys.hub);
                let stop = move || hub.guard.stop("the person said stop");
                lock(&p.program).meanwhile = Some(Box::new(stop));
            }
            let done = p.sys.element_op(&p.item("D"), &ElementOp::Select);
            let (code, asked) = match stops {
                true => (ErrorCode::Stopped, vec!["select 2"]),
                false => (ErrorCode::Refused, vec!["select 2", "select 0"]),
            };
            assert_eq!(done.unwrap_err().code, code);
            assert_eq!(lock(&p.program).asked, asked);
        }
    }

    #[test]
    fn a_tab_that_is_a_button_is_pressed_whatever_pages_are_hidden() {
        let hidden = [("A", false), ("B", true), ("C", true)];
        for front in 0..hidden.len() {
            let (done, picked, asked) = select(Kind::Switcher, &hidden, Some(front), "C");
            assert_eq!((done, picked), (Ok(()), Some("C")));
            assert!(asked.iter().all(|a| a == "press C"), "{asked:?}");
        }
    }

    #[test]
    fn a_read_offers_select_on_the_rows_of_a_gtk_4_list() {
        let p = Pretend::new(Kind::List, &ALL, None);
        let read = p.sys.read_window(p.window, Duration::from_secs(5)).unwrap();
        let rows = read.nodes.iter().filter(|n| !n.name.is_empty());
        let offered: Vec<bool> = rows.map(|n| n.can_select).collect();
        assert_eq!(offered, [true; 4]);
    }

    #[test]
    fn a_read_marks_a_view_that_tells_nothing_of_what_it_shows() {
        for (kind, unread) in [
            (Kind::View, vec![(1, Unread::Contents)]),
            (Kind::Table, vec![]),
        ] {
            let p = Pretend::new(kind, &[], None);
            let read = p.sys.read_window(p.window, Duration::from_secs(5)).unwrap();
            assert_eq!((read.nodes.len(), read.unread), (2, unread));
        }
    }

    /// There is nothing to do then, and nothing that takes real input.
    #[test]
    fn on_wayland_only_the_window_that_is_in_front_already_can_be() {
        let p = Pretend::new(Kind::List, &ALL, None);
        let e = p.sys.activate(p.window).unwrap_err();
        assert_eq!(e.code, ErrorCode::Unsupported);
        assert_eq!(e.message, session::no_front_reason(SessionKind::Wayland));
        lock(&p.program).in_front = true;
        assert_eq!(p.sys.activate(p.window), Ok(()));
    }

    #[test]
    fn why_there_is_no_picture_on_wayland_goes_by_the_portal_there_is() {
        let p = Pretend::new(Kind::List, &ALL, None);
        for (names, there) in [
            (vec!["org.freedesktop.DBus"], Some(false)),
            (vec!["org.freedesktop.DBus", bus::PORTAL], Some(true)),
            (vec![], None),
        ] {
            lock(&p.program).services = names;
            let e = p.sys.capture(Rect::new(0, 0, 9, 9)).unwrap_err();
            assert_eq!(e.code, ErrorCode::Unsupported);
            let why = session::no_look_reason(SessionKind::Wayland, there);
            assert_eq!(e.message, why);
        }
    }

    /// A list of windows waits less long for a program than a read does.
    #[test]
    fn a_window_of_a_program_that_is_still_busy_starting_is_read() {
        let short = Duration::from_millis(400);
        let p = Pretend::with(Kind::List, &ALL, None, short);
        lock(&p.program).busy = vec![short + Duration::from_millis(200)];
        let read = p.sys.read_window(p.window, Duration::from_secs(5)).unwrap();
        assert!(read.nodes.iter().any(|n| n.name == ALL[0].0));
    }

    const ROWS: [&str; 9] = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8"];

    /// A GTK 3 list of these many rows, scrolled so that `top` is the first.
    /// Four of them fit below its headers.
    fn table(rows: usize, top: usize) -> Pretend {
        let rows: Vec<(&'static str, bool)> = ROWS[..rows].iter().map(|r| (*r, true)).collect();
        let p = Pretend::new(Kind::Table, &rows, None);
        lock(&p.program).top = top;
        p
    }

    fn rows_read(p: &Pretend) -> (Vec<String>, Vec<(usize, Unread)>) {
        let read = p.sys.read_window(p.window, Duration::from_secs(5)).unwrap();
        let rows = read.nodes.iter().filter(|n| !n.name.is_empty());
        for row in rows.clone() {
            assert!(row.can_invoke && !row.can_select, "{row:?}");
        }
        (rows.map(|n| n.name.clone()).collect(), read.unread)
    }

    #[test]
    fn a_read_holds_the_rows_of_a_gtk_3_list_that_show() {
        let owned = |rows: &[&str]| rows.iter().map(|r| r.to_string()).collect::<Vec<_>>();
        assert_eq!(
            rows_read(&table(9, 0)),
            (owned(&ROWS[..4]), vec![(1, Unread::Some)])
        );
        let scrolled = table(9, 3);
        assert_eq!(rows_read(&scrolled).0, ROWS[3..7]);
        // Of the others it asks only for the ones beside those.
        assert!(lock(&scrolled.program).cells_told <= 8);
        // All of a short list is there, and nothing says that it is not.
        assert_eq!(rows_read(&table(3, 0)), (owned(&ROWS[..3]), Vec::new()));
    }

    #[test]
    fn only_the_lists_of_the_program_itself_are_asked_and_only_some_of_them() {
        let p = table(9, 0);
        let (own, other) = (p.list(), Handle::new(":1.99", "/list"));
        let frame = Handle::new(&own.bus, "/window");
        let end = Instant::now() + Duration::from_secs(5);
        let read = |lists: &[Handle]| -> Vec<usize> {
            let blocks = rows::of_lists(&p.sys.a11y, &frame, lists, 0, end).unwrap();
            let cells = blocks
                .iter()
                .map(|b| b.as_ref().map_or(0, |b| b.cells.len()));
            cells.collect()
        };
        assert_eq!(read(&[other.clone(), own.clone(), other]), [0, 4, 0]);
        let many = vec![own; crate::rows::MAX_LISTS + 1];
        let mut told = vec![4; crate::rows::MAX_LISTS];
        told.push(0);
        assert_eq!(read(&many), told);
    }

    #[test]
    fn a_click_goes_to_a_row_only_while_that_is_still_there() {
        let p = table(9, 0);
        let (row, at) = (p.item("r2"), (50, 70));
        let reaches = |at: (i32, i32)| p.sys.reaches(p.window, &row, at.0, at.1);
        assert_eq!(reaches(at), Ok(()));
        // The headers, and the row beside it.
        for other in [(50, 10), (50, 50), (50, 90)] {
            assert_eq!(reaches(other).unwrap_err().code, ErrorCode::Refused);
        }
        lock(&p.program).top = 1;
        let refused = reaches(at).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Refused);
        assert!(refused.message.contains("something else"), "{refused:?}");
        // Only a cell is asked about.
        assert_eq!(p.sys.reaches(p.window, &p.list(), 50, 10), Ok(()));
    }

    #[test]
    fn only_the_one_selected_row_of_a_gtk_3_list_is_activated() {
        let p = table(9, 0);
        let row = p.item("r2");
        for (selected, others) in [(None, 0), (Some(3), 0), (Some(2), 1)] {
            {
                let mut program = lock(&p.program);
                (program.selected, program.others_selected) = (selected, others);
            }
            let refused = p.sys.element_op(&row, &ElementOp::Invoke).unwrap_err();
            assert_eq!(refused.code, ErrorCode::Refused);
            assert!(refused.message.ends_with("click it first"), "{refused:?}");
            assert!(lock(&p.program).asked.is_empty(), "{selected:?} {others}");
        }
        lock(&p.program).others_selected = 0;
        assert_eq!(p.sys.element_op(&row, &ElementOp::Invoke), Ok(()));
        // By its third action: the first would open or close a branch.
        assert_eq!(lock(&p.program).asked, ["2 r2"]);
    }
}
