//! Accessibility events: one more connection to the accessibility bus and
//! a thread that turns what arrives into marks for the engine.
//!
//! It started in a CI job on 2026-12-18: `status` listed `events`, which it
//! does only when the bus and the registry took what is asked of them here
//! (`docs/platforms.md`). What comes of the single events is section 5 of
//! TESTING.md, which reports no run.
//!
//! Interface and member names are from the AT-SPI
//! `Event.xml` shipped in `atspi-common` 0.14, and the strings given to
//! the registry are the ones that crate registers, read 2026-12-18.
//!
//! What an event means here:
//! - A window event (`org.a11y.atspi.Event.Window`) about a window the
//!   engine knows goes straight into the timeline; about any other window
//!   it asks for the windows to be listed again.
//! - An object event (`org.a11y.atspi.Event.Object`: children changed,
//!   state changed, property change, text changed) or a focus event from
//!   an app with a tracked window is a dirty mark, nothing more: what
//!   changed is found by reading the window again.
//! - The object that last said it took keyboard focus is remembered, so a
//!   `type` step can ask whether it is a password field.
//!
//! No event's text is read or kept.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use deskhawk_core::{Error, Result};
use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::zvariant::{Structure, Value};
use zbus::Message;

use super::bus::{DBUS, DBUS_PATH, REGISTRY, REGISTRY_BUS, REGISTRY_PATH};
use crate::engine::{lock, Hub};
use crate::system::{Handle, WindowEvent};
use crate::winlog::WindowIds;

const EVENT_WINDOW: &str = "org.a11y.atspi.Event.Window";
const EVENT_OBJECT: &str = "org.a11y.atspi.Event.Object";
const EVENT_FOCUS: &str = "org.a11y.atspi.Event.Focus";

/// Calls on the event connection (match rules, the registry).
const CALL_TIMEOUT: Duration = Duration::from_millis(1500);

/// What every app is asked to send, in the registry's words.
const REGISTERED: [&str; 6] = [
    "window:",
    "focus:",
    "object:state-changed",
    "object:children-changed",
    "object:property-change",
    "object:text-changed",
];

/// Delivered from every app: window events and changes of keyboard focus.
const ALWAYS: [&str; 3] = [
    "type='signal',interface='org.a11y.atspi.Event.Window'",
    "type='signal',interface='org.a11y.atspi.Event.Focus'",
    "type='signal',interface='org.a11y.atspi.Event.Object',member='StateChanged',arg0='focused'",
];

/// Delivered from one app while it has a tracked window: its object events.
fn app_rule(bus: &str) -> String {
    format!("type='signal',interface='{EVENT_OBJECT}',sender='{bus}'")
}

pub struct Events {
    conn: Connection,
    closing: Arc<AtomicBool>,
    done: Mutex<Option<mpsc::Receiver<()>>>,
    focus: Arc<Mutex<Option<Handle>>>,
    /// Tracked windows per app; the app's rule is in force while it has any.
    apps: Mutex<HashMap<String, usize>>,
}

fn bus_call(conn: &Connection, member: &str, rule: &str) -> Result<()> {
    conn.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), member, &rule)
        .map(|_| ())
        .map_err(|_| Error::os("the accessibility bus did not take a match rule"))
}

/// Tell the registry which events this client wants. The `atspi` crate
/// sends the event's name alone; the interface description lists two more
/// arguments (properties and an app's bus name). The short form is tried
/// first and the long form, with both extras empty, second.
fn register(conn: &Connection, event: &str) -> Result<()> {
    let to = (Some(REGISTRY_BUS), REGISTRY_PATH, Some(REGISTRY));
    if conn
        .call_method(to.0, to.1, to.2, "RegisterEvent", &event)
        .is_ok()
    {
        return Ok(());
    }
    let none: Vec<&str> = Vec::new();
    conn.call_method(to.0, to.1, to.2, "RegisterEvent", &(event, none, ""))
        .map(|_| ())
        .map_err(|_| Error::os("the accessibility registry did not take the event registration"))
}

/// The first two arguments of an event: its detail word and first number.
fn detail(message: &Message) -> Option<(String, i32)> {
    let body = message.body();
    let fields: Structure<'_> = body.deserialize().ok()?;
    let fields = fields.fields();
    let word = match fields.first()? {
        Value::Str(word) => word.as_str().to_string(),
        _ => return None,
    };
    let number = match fields.get(1)? {
        Value::I32(n) => *n,
        _ => return None,
    };
    Some((word, number))
}

struct Listener {
    hub: Arc<Hub>,
    ids: Arc<Mutex<WindowIds>>,
    focus: Arc<Mutex<Option<Handle>>>,
}

impl Listener {
    fn mark_app(&self, bus: &str) {
        // Marks reach tracked windows only; the rest are dropped by the engine.
        let windows = lock(&self.ids).of_bus(bus);
        for id in windows {
            self.hub.mark(id);
        }
    }

    fn handle(&self, message: &Message) {
        let header = message.header();
        if header.message_type() != Type::Signal {
            return;
        }
        let (Some(interface), Some(member), Some(sender), Some(path)) = (
            header.interface(),
            header.member(),
            header.sender(),
            header.path(),
        ) else {
            return;
        };
        let (sender, member) = (sender.as_str(), member.as_str());
        match interface.as_str() {
            EVENT_WINDOW => {
                let known = lock(&self.ids).get(&Handle::new(sender, path.as_str()));
                let event = match member {
                    "Activate" => Some(WindowEvent::Activated),
                    "Minimize" => Some(WindowEvent::Minimized),
                    "Restore" => Some(WindowEvent::Restored),
                    "Close" | "Destroy" => Some(WindowEvent::Closed),
                    // Created, deactivated, moved, resized, maximized: the
                    // next list of windows tells what became of it.
                    _ => None,
                };
                match (known, event) {
                    (Some(id), Some(event)) => self.hub.window_event(id, event),
                    _ => self.hub.windows_dirty(),
                }
            }
            EVENT_OBJECT => {
                let object = Handle::new(sender, path.as_str());
                if member == "PropertyChange" && lock(&self.ids).get(&object).is_some() {
                    // A property of a window itself: its title, most likely.
                    self.hub.windows_dirty();
                }
                if member == "StateChanged"
                    && detail(message).is_some_and(|(word, on)| word == "focused" && on != 0)
                {
                    *lock(&self.focus) = Some(object);
                }
                self.mark_app(sender);
            }
            EVENT_FOCUS => {
                *lock(&self.focus) = Some(Handle::new(sender, path.as_str()));
                self.mark_app(sender);
            }
            _ => {}
        }
    }
}

fn run(
    messages: MessageIterator,
    listener: Listener,
    closing: Arc<AtomicBool>,
    done: mpsc::Sender<()>,
) {
    let mut seen = 0u64;
    for message in messages {
        if closing.load(Ordering::SeqCst) {
            break;
        }
        // An error here is the connection failing; there is nothing to wait for after it.
        let Ok(message) = message else { break };
        seen += 1;
        listener.handle(&message);
    }
    crate::debug(|| format!("accessibility events ended after {seen} messages"));
    let _ = done.send(());
}

impl Events {
    /// Open the event connection, start its thread and ask for events.
    pub fn start(address: &str, hub: Arc<Hub>, ids: Arc<Mutex<WindowIds>>) -> Result<Events> {
        let unreachable =
            |_| Error::os("the accessibility bus did not accept the event connection");
        let conn = Builder::address(address)
            .and_then(|b| b.method_timeout(CALL_TIMEOUT).build())
            .map_err(unreachable)?;
        // Nothing is asked for yet, so no event can arrive before this.
        let messages = MessageIterator::from(&conn);
        let closing = Arc::new(AtomicBool::new(false));
        let focus = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel();
        let listener = Listener {
            hub,
            ids,
            focus: Arc::clone(&focus),
        };
        let flag = Arc::clone(&closing);
        // The thread reads from the first moment, so the replies to the
        // calls below are never stuck behind unread events.
        std::thread::Builder::new()
            .name("deskhawk-a11y-events".into())
            .spawn(move || run(messages, listener, flag, tx))
            .map_err(|_| Error::os("the accessibility event thread could not be started"))?;
        let events = Events {
            conn,
            closing,
            done: Mutex::new(Some(rx)),
            focus,
            apps: Mutex::new(HashMap::new()),
        };
        let asked = ALWAYS
            .iter()
            .try_for_each(|rule| bus_call(&events.conn, "AddMatch", rule))
            .and_then(|()| {
                REGISTERED
                    .iter()
                    .try_for_each(|event| register(&events.conn, event))
            });
        if let Err(e) = asked {
            events.shutdown();
            return Err(e);
        }
        Ok(events)
    }

    /// The object that last took keyboard focus, as far as events told.
    pub fn focus(&self) -> Option<Handle> {
        lock(&self.focus).clone()
    }

    /// A window of this app is tracked: let its object events through.
    pub fn track(&self, bus: &str) {
        let mut apps = lock(&self.apps);
        let count = apps.entry(bus.to_string()).or_insert(0);
        *count += 1;
        if *count == 1 {
            let _ = bus_call(&self.conn, "AddMatch", &app_rule(bus));
        }
    }

    pub fn untrack(&self, bus: &str) {
        let mut apps = lock(&self.apps);
        let Some(count) = apps.get_mut(bus) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            apps.remove(bus);
            let _ = bus_call(&self.conn, "RemoveMatch", &app_rule(bus));
        }
    }

    /// End the thread: take back the registrations and close the
    /// connection, which ends the thread's wait for the next message.
    pub fn shutdown(&self) {
        let Some(done) = lock(&self.done).take() else {
            return;
        };
        self.closing.store(true, Ordering::SeqCst);
        for event in REGISTERED {
            let _ = self.conn.call_method(
                Some(REGISTRY_BUS),
                REGISTRY_PATH,
                Some(REGISTRY),
                "DeregisterEvent",
                &event,
            );
        }
        let _ = self.conn.clone().close();
        // The thread holds nothing that needs it to end; do not wait long.
        let _ = done.recv_timeout(Duration::from_millis(500));
    }
}
