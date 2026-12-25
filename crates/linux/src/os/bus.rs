//! The D-Bus side of AT-SPI: the connections, one way to make a call, and
//! a way to send many calls together and wait for all of them.
//!
//! Run in the desktop jobs of CI, and on 2026-12-22 and 2026-12-23 on a
//! virtual display: see TESTING.md, section 12.
//!
//! Interface, method and property names are from the
//! AT-SPI interface descriptions shipped in `atspi-common` 0.14 (`xml/`),
//! read 2026-12-18. The calls are written by hand with plain tuples, so
//! nothing here depends on the `atspi` crate's proxies or on an async
//! runtime of our own.
//!
//! There are two connections to the accessibility bus. They differ only in
//! how long a call may take: listing windows asks every app and must not
//! wait long for one that hangs; reading a window may take as long as the
//! read deadline. An app that let a call time out is left alone for a few
//! seconds, or until it answers again, so one hung app costs one timeout and
//! not one per call.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, Result};
use zbus::blocking::connection::Builder;
use zbus::blocking::Connection;
use zbus::zvariant::{DynamicDeserialize, OwnedObjectPath, OwnedValue, Value};
use zbus::Message;

use crate::engine::lock;
use crate::system::Handle;

pub const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
pub const ACTION: &str = "org.a11y.atspi.Action";
pub const APPLICATION: &str = "org.a11y.atspi.Application";
pub const COMPONENT: &str = "org.a11y.atspi.Component";
pub const EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
pub const TABLE: &str = "org.a11y.atspi.Table";
pub const TABLE_CELL: &str = "org.a11y.atspi.TableCell";
pub const TEXT: &str = "org.a11y.atspi.Text";
pub const VALUE: &str = "org.a11y.atspi.Value";
pub const SELECTION: &str = "org.a11y.atspi.Selection";
pub const CACHE: &str = "org.a11y.atspi.Cache";
pub const REGISTRY: &str = "org.a11y.atspi.Registry";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub const DBUS: &str = "org.freedesktop.DBus";
pub const DBUS_PATH: &str = "/org/freedesktop/DBus";
/// The bus name of the desktop portal, on the session bus.
pub const PORTAL: &str = "org.freedesktop.portal.Desktop";

/// The registry's bus name; the desktop's root object lives there.
pub const REGISTRY_BUS: &str = "org.a11y.atspi.Registry";
pub const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
pub const REGISTRY_PATH: &str = "/org/a11y/atspi/registry";
pub const CACHE_PATH: &str = "/org/a11y/atspi/cache";

/// Where the session bus tells the address of the accessibility bus and
/// holds the desktop's accessibility switch.
const A11Y_BUS: &str = "org.a11y.Bus";
const A11Y_BUS_PATH: &str = "/org/a11y/bus";
const A11Y_STATUS: &str = "org.a11y.Status";

/// The longest a call may take while windows are listed.
const FAST_TIMEOUT: Duration = Duration::from_millis(400);
/// The longest a call on the session bus may take.
const SESSION_TIMEOUT: Duration = Duration::from_millis(1500);
/// How long an app that let a call time out is left alone, unless it answers
/// again before.
const PENALTY: Duration = Duration::from_secs(3);
/// Calls sent together before their replies are awaited.
const CHUNK: usize = 96;

/// The arguments of a call. Every call this backend makes fits one of these.
#[derive(Clone, Debug)]
pub enum Args {
    None,
    U32(u32),
    I32(i32),
    Pair(i32, i32),
    /// A point and the type of its coordinates.
    Point(i32, i32, u32),
    Text(String),
    /// `Properties.Get(interface, property)`.
    Get(&'static str, &'static str),
    /// `Properties.Set(interface, property, a number)`.
    SetNumber(&'static str, &'static str, f64),
}

/// One method call, ready to send.
#[derive(Clone, Debug)]
pub struct Call<'a> {
    pub bus: &'a str,
    pub path: &'a str,
    pub iface: &'static str,
    pub member: &'static str,
    pub args: Args,
}

impl<'a> Call<'a> {
    pub fn method(
        object: &'a Handle,
        iface: &'static str,
        member: &'static str,
        args: Args,
    ) -> Self {
        Call {
            bus: &object.bus,
            path: &object.path,
            iface,
            member,
            args,
        }
    }

    /// Read a property.
    pub fn get(object: &'a Handle, iface: &'static str, property: &'static str) -> Self {
        Call {
            bus: &object.bus,
            path: &object.path,
            iface: PROPERTIES,
            member: "Get",
            args: Args::Get(iface, property),
        }
    }

    /// Set a property that holds a number.
    pub fn set_number(
        object: &'a Handle,
        iface: &'static str,
        property: &'static str,
        value: f64,
    ) -> Self {
        Call {
            bus: &object.bus,
            path: &object.path,
            iface: PROPERTIES,
            member: "Set",
            args: Args::SetNumber(iface, property, value),
        }
    }
}

/// Which of the two connections a call goes out on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    /// A short timeout: listing, and questions about one element.
    Fast,
    /// The read deadline as the timeout: reading a window.
    Slow,
}

pub struct A11y {
    session: Connection,
    fast: Connection,
    slow: Connection,
    address: String,
    slow_timeout: Duration,
    /// Apps that let a call time out, and until when they are left alone.
    penalty: Arc<Mutex<HashMap<String, Instant>>>,
    /// Process ids by bus name. A bus name is never handed out twice.
    pids: Mutex<HashMap<String, u32>>,
}

fn timed_out(e: &zbus::Error) -> bool {
    match e {
        zbus::Error::InputOutput(io) => io.kind() == std::io::ErrorKind::TimedOut,
        zbus::Error::MethodError(name, _, _) => {
            name.as_str().ends_with(".NoReply") || name.as_str().ends_with(".Timeout")
        }
        _ => false,
    }
}

/// Turn a failed call into the engine's error. Only the name of a D-Bus
/// error goes into the message, never its text, which an app writes.
pub fn call_error(e: &zbus::Error) -> Error {
    if timed_out(e) {
        return Error::timeout("the app did not answer in time");
    }
    match e {
        zbus::Error::MethodError(name, _, _) => {
            let name = name.as_str();
            if name.ends_with(".ServiceUnknown")
                || name.ends_with(".NameHasNoOwner")
                || name.ends_with(".UnknownObject")
            {
                Error::stale("the element is gone")
            } else if name.ends_with(".UnknownMethod")
                || name.ends_with(".UnknownInterface")
                || name.ends_with(".UnknownProperty")
            {
                Error::refused("the element does not offer this")
            } else {
                Error::os(format!("the app answered with the error {name}"))
            }
        }
        zbus::Error::InputOutput(_) => Error::os("the connection to the accessibility bus failed"),
        _ => Error::os("the call over the accessibility bus failed"),
    }
}

fn open(address: &str, timeout: Duration) -> Result<Connection> {
    Builder::address(address)
        .and_then(|b| b.method_timeout(timeout).build())
        .map_err(|_| Error::unsupported("the accessibility bus did not accept a connection"))
}

/// Ask an app that let a call time out one short question at a time, until it
/// answers one as fast as a list of windows needs it, or `until` has passed.
///
/// A program that starts can be on the bus before it answers. zenity 4.0.1 is
/// on Wayland (seen 2026-12-24), and its window was then missing for as long as
/// it was left alone.
fn answers_again(conn: &Connection, bus: &str, until: Instant) -> bool {
    let app = Handle::new(bus, ROOT_PATH);
    let question = Call::method(&app, ACCESSIBLE, "GetRole", Args::None);
    while Instant::now() < until {
        let asked = Instant::now();
        let answer = zbus::block_on(send(conn.inner(), &question));
        if !answer.is_err_and(|e| timed_out(&e)) && asked.elapsed() < FAST_TIMEOUT {
            return true;
        }
    }
    false
}

impl A11y {
    /// Connect: ask the session bus where the accessibility bus is, then
    /// open the two connections to it. Fails with `Unsupported` when the
    /// desktop has no accessibility bus at all.
    pub fn connect(read_deadline: Duration) -> Result<A11y> {
        let session = Builder::session()
            .and_then(|b| b.method_timeout(SESSION_TIMEOUT).build())
            .map_err(|_| {
                Error::unsupported(
                    "there is no D-Bus session bus, so the accessibility service cannot be reached",
                )
            })?;
        let no_bus = || {
            Error::unsupported("the session has no accessibility bus (org.a11y.Bus did not answer); the at-spi2 service is not installed or not running")
        };
        let reply = session
            .call_method(
                Some(A11Y_BUS),
                A11Y_BUS_PATH,
                Some(A11Y_BUS),
                "GetAddress",
                &(),
            )
            .map_err(|_| no_bus())?;
        let address: String = reply.body().deserialize().map_err(|_| no_bus())?;
        if address.trim().is_empty() {
            return Err(no_bus());
        }
        let fast = open(&address, FAST_TIMEOUT)?;
        let slow = open(&address, read_deadline)?;
        Ok(A11y {
            session,
            fast,
            slow,
            address,
            slow_timeout: read_deadline,
            penalty: Arc::default(),
            pids: Mutex::new(HashMap::new()),
        })
    }

    /// The same over the connections that a test made.
    #[cfg(test)]
    pub fn over(fast: Connection, slow: Connection) -> A11y {
        A11y {
            session: slow.clone(),
            fast,
            slow,
            address: String::new(),
            slow_timeout: Duration::from_secs(5),
            penalty: Arc::default(),
            pids: Mutex::new(HashMap::new()),
        }
    }

    /// The address of the accessibility bus, for one more connection.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Has this session a desktop portal, running or to be started? `None`
    /// when the bus does not tell. Nothing is started for this.
    pub fn has_portal(&self) -> Option<bool> {
        let mut found = false;
        for member in ["ListNames", "ListActivatableNames"] {
            let reply = self
                .session
                .call_method(Some(DBUS), DBUS_PATH, Some(DBUS), member, &());
            let names: Vec<String> = reply.ok()?.body().deserialize().ok()?;
            found |= names.iter().any(|name| name == PORTAL);
        }
        Some(found)
    }

    /// The desktop's accessibility switch (`org.a11y.Status.IsEnabled`).
    /// Only ever read: this engine never sets it.
    pub fn enabled(&self) -> Result<bool> {
        let unknown = || Error::os("the desktop's accessibility switch could not be read");
        let reply = self
            .session
            .call_method(
                Some(A11Y_BUS),
                A11Y_BUS_PATH,
                Some(PROPERTIES),
                "Get",
                &(A11Y_STATUS, "IsEnabled"),
            )
            .map_err(|_| unknown())?;
        let value: OwnedValue = reply.body().deserialize().map_err(|_| unknown())?;
        bool::try_from(value).map_err(|_| unknown())
    }

    fn connection(&self, speed: Speed) -> &Connection {
        match speed {
            Speed::Fast => &self.fast,
            Speed::Slow => &self.slow,
        }
    }

    /// Is this app being left alone after a timeout?
    pub fn penalised(&self, bus: &str) -> bool {
        let mut penalty = lock(&self.penalty);
        match penalty.get(bus) {
            Some(until) if *until > Instant::now() => true,
            Some(_) => {
                penalty.remove(bus);
                false
            }
            None => false,
        }
    }

    fn penalise(&self, bus: &str) {
        let now = Instant::now();
        let until = now + PENALTY;
        {
            let mut penalty = lock(&self.penalty);
            // Bus names of apps that went away must not pile up.
            penalty.retain(|_, until| *until > now);
            if penalty.contains_key(bus) {
                return;
            }
            penalty.insert(bus.to_string(), until);
        }
        // Without the thread the app is left alone for the whole time.
        let (conn, penalty) = (self.slow.clone(), Arc::clone(&self.penalty));
        let bus = bus.to_string();
        let _ = std::thread::Builder::new()
            .name("deskhawk-again".into())
            .spawn(move || {
                if answers_again(&conn, &bus, until) {
                    lock(&penalty).retain(|b, at| *b != bus || *at != until);
                }
            });
    }

    /// The error for a read of an app that is not answering.
    pub fn busy(&self) -> Error {
        Error::timeout(format!(
            "the app did not answer within {} ms",
            self.slow_timeout.as_millis()
        ))
    }

    /// One call, waited for. An app that lets it time out is left alone
    /// for a while afterwards.
    pub fn call(&self, speed: Speed, call: &Call<'_>) -> Result<Message> {
        if self.penalised(call.bus) {
            return Err(Error::timeout("the app is not answering"));
        }
        let reply = zbus::block_on(send(self.connection(speed).inner(), call));
        reply.map_err(|e| {
            if timed_out(&e) {
                self.penalise(call.bus);
            }
            call_error(&e)
        })
    }

    /// One call that may rightly take long (an action that opens a dialog
    /// can answer only when the dialog closes): a timeout is returned as
    /// `Timeout`, and the app is not set aside for it.
    pub fn call_patient(&self, speed: Speed, call: &Call<'_>) -> Result<Message> {
        zbus::block_on(send(self.connection(speed).inner(), call)).map_err(|e| call_error(&e))
    }

    /// Many calls: sent together in chunks, then all awaited. The answer
    /// has one slot per call, `None` where the call failed. `Err` only when
    /// `end` passed before every chunk went out.
    ///
    /// A call to an app that is being left alone is not sent, and an app
    /// that lets a call time out here is left alone from then on, so the
    /// caller can ask `penalised` to learn that the answers are incomplete.
    pub fn batch(
        &self,
        speed: Speed,
        calls: &[Call<'_>],
        end: Instant,
    ) -> Result<Vec<Option<Message>>> {
        let conn = self.connection(speed).inner();
        let mut out: Vec<Option<Message>> = Vec::with_capacity(calls.len());
        for chunk in calls.chunks(CHUNK) {
            if Instant::now() >= end {
                return Err(self.busy());
            }
            let mut slots: Vec<Option<usize>> = Vec::with_capacity(chunk.len());
            let mut futures: Vec<Pin<Box<dyn Future<Output = zbus::Result<Message>> + '_>>> =
                Vec::new();
            for call in chunk {
                if self.penalised(call.bus) {
                    slots.push(None);
                } else {
                    slots.push(Some(futures.len()));
                    futures.push(Box::pin(send(conn, call)));
                }
            }
            // `zbus::block_on` is what zbus's own blocking calls wait with.
            let mut replies: Vec<Option<zbus::Result<Message>>> =
                zbus::block_on(JoinAll::new(futures))
                    .into_iter()
                    .map(Some)
                    .collect();
            for (call, slot) in chunk.iter().zip(slots) {
                let reply = slot.and_then(|i| replies.get_mut(i).and_then(Option::take));
                match reply {
                    Some(Ok(message)) => out.push(Some(message)),
                    Some(Err(e)) => {
                        if timed_out(&e) {
                            self.penalise(call.bus);
                        }
                        out.push(None);
                    }
                    None => out.push(None),
                }
            }
        }
        Ok(out)
    }

    /// The process ids behind bus names, 0 where the bus does not tell.
    /// Asked of the accessibility bus itself and remembered. An app in a
    /// sandbox reaches the bus through a proxy, and the id is then the
    /// proxy's.
    pub fn pids(&self, buses: &[&str], end: Instant) -> Result<Vec<u32>> {
        let unknown: Vec<&str> = {
            let known = lock(&self.pids);
            let mut unknown: Vec<&str> = buses
                .iter()
                .copied()
                .filter(|b| !known.contains_key(*b))
                .collect();
            unknown.sort_unstable();
            unknown.dedup();
            unknown
        };
        if !unknown.is_empty() {
            let calls: Vec<Call<'_>> = unknown
                .iter()
                .map(|bus| Call {
                    bus: DBUS,
                    path: DBUS_PATH,
                    iface: DBUS,
                    member: "GetConnectionUnixProcessID",
                    args: Args::Text(bus.to_string()),
                })
                .collect();
            let replies = self.batch(Speed::Fast, &calls, end)?;
            let mut known = lock(&self.pids);
            if known.len() > 4096 {
                known.clear();
            }
            for (bus, reply) in unknown.iter().zip(&replies) {
                if let Some(pid) = body::<u32>(reply) {
                    known.insert(bus.to_string(), pid);
                }
            }
        }
        let known = lock(&self.pids);
        Ok(buses
            .iter()
            .map(|b| known.get(*b).copied().unwrap_or(0))
            .collect())
    }
}

async fn send(conn: &zbus::Connection, call: &Call<'_>) -> zbus::Result<Message> {
    let (to, path, iface, member) = (Some(call.bus), call.path, Some(call.iface), call.member);
    match &call.args {
        Args::None => conn.call_method(to, path, iface, member, &()).await,
        Args::U32(a) => conn.call_method(to, path, iface, member, a).await,
        Args::I32(a) => conn.call_method(to, path, iface, member, a).await,
        Args::Pair(a, b) => conn.call_method(to, path, iface, member, &(*a, *b)).await,
        Args::Point(x, y, coord) => {
            conn.call_method(to, path, iface, member, &(*x, *y, *coord))
                .await
        }
        Args::Text(text) => {
            conn.call_method(to, path, iface, member, &text.as_str())
                .await
        }
        Args::Get(of, property) => {
            conn.call_method(to, path, iface, member, &(*of, *property))
                .await
        }
        Args::SetNumber(of, property, value) => {
            conn.call_method(
                to,
                path,
                iface,
                member,
                &(*of, *property, Value::F64(*value)),
            )
            .await
        }
    }
}

/// Wait for every future of a list. The futures run interleaved on the
/// calling thread, which is all that sending calls together needs.
struct JoinAll<'a, T> {
    futures: Vec<Option<Pin<Box<dyn Future<Output = T> + 'a>>>>,
    done: Vec<Option<T>>,
}

impl<'a, T> JoinAll<'a, T> {
    fn new(futures: Vec<Pin<Box<dyn Future<Output = T> + 'a>>>) -> Self {
        let done = futures.iter().map(|_| None).collect();
        JoinAll {
            futures: futures.into_iter().map(Some).collect(),
            done,
        }
    }
}

// Nothing in `JoinAll` is pinned in place: the futures are boxed.
impl<T> Unpin for JoinAll<'_, T> {}

impl<T> Future for JoinAll<'_, T> {
    type Output = Vec<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Vec<T>> {
        let this = &mut *self;
        let mut waiting = false;
        for (slot, done) in this.futures.iter_mut().zip(this.done.iter_mut()) {
            let Some(future) = slot else { continue };
            match future.as_mut().poll(cx) {
                Poll::Ready(value) => {
                    *done = Some(value);
                    *slot = None;
                }
                Poll::Pending => waiting = true,
            }
        }
        if waiting {
            Poll::Pending
        } else {
            Poll::Ready(this.done.drain(..).flatten().collect())
        }
    }
}

// --------------------------------------------------------------- replies

/// The body of a reply as `T`, or `None` when the call failed or the app
/// answered with something else.
pub fn body<T>(reply: &Option<Message>) -> Option<T>
where
    T: for<'d> DynamicDeserialize<'d>,
{
    let message = reply.as_ref()?;
    let body = message.body();
    let value: Option<T> = body.deserialize::<T>().ok();
    value
}

/// The value of a `Properties.Get` reply as `T`.
pub fn property<T>(reply: &Option<Message>) -> Option<T>
where
    T: TryFrom<OwnedValue>,
{
    let value: OwnedValue = body(reply)?;
    T::try_from(value).ok()
}

/// A reference to an object, as AT-SPI sends it: bus name and path.
pub type ObjectRef = (String, OwnedObjectPath);

pub fn handle_of(object: &ObjectRef) -> Handle {
    Handle::new(object.0.as_str(), object.1.as_str())
}

/// A reply that is a list of objects (`GetChildren`), as handles.
pub fn handles(reply: &Option<Message>, most: usize) -> Vec<Handle> {
    let list: Vec<ObjectRef> = body(reply).unwrap_or_default();
    list.iter().take(most).map(handle_of).collect()
}

#[cfg(test)]
mod tests {
    use super::super::pretend::{Kind, Pretend};
    use super::*;

    const APP: &str = ":1.7";

    /// Is the app left alone for all of this time from now on?
    fn left_alone(p: &Pretend, time: Duration) -> bool {
        let end = Instant::now() + time;
        while p.sys.a11y.penalised(APP) {
            if Instant::now() >= end {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// As a program does that starts: it is on the bus and busy.
    #[test]
    fn an_app_that_answers_again_is_asked_again() {
        let p = Pretend::with(Kind::List, &[("One", true)], None, FAST_TIMEOUT);
        lock(&p.program).busy = vec![Duration::from_millis(600)];
        let list = p.list();
        let question = Call::method(&list, ACCESSIBLE, "GetRole", Args::None);
        let first = p.sys.a11y.call(Speed::Fast, &question);
        assert_eq!(first.unwrap_err().code, deskhawk_core::ErrorCode::Timeout);
        assert!(p.sys.a11y.penalised(APP));
        assert!(!left_alone(&p, PENALTY * 2 / 3), "it answers again");
        assert!(p.sys.a11y.call(Speed::Fast, &question).is_ok());
    }

    #[test]
    fn an_app_that_answers_slowly_is_left_alone_for_the_whole_time() {
        let p = Pretend::new(Kind::List, &[("One", true)], None);
        let slow = FAST_TIMEOUT + Duration::from_millis(100);
        lock(&p.program).busy = vec![slow; 12];
        p.sys.a11y.penalise(APP);
        assert!(left_alone(&p, PENALTY / 2), "a list would wait for it");
    }
}
