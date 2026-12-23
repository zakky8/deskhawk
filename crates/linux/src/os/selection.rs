//! The clipboard's calls to the X server, behind `crate::selection::Calls`.
//!
//! Not run on Linux. Sources, read 2026-12-22 and 2026-12-23: the
//! Inter-Client Communication Conventions Manual (section 2, on selections),
//! the X Window System Protocol (`SetSelectionOwner`, `ConvertSelection`,
//! `ChangeProperty`, `SendEvent`), and the request signatures of `x11rb` 0.14.
//!
//! Every loan and every read has a connection of its own, with a window that
//! is never shown: the thread that hands the old content out may wait on it
//! for hours. When the connection ends, the server drops the window, and the
//! clipboard with it if the window owned it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use deskhawk_core::{Error, Result};
use deskhawk_scene::lend::{self, Loan, Waits};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, GetPropertyReply, PropMode, Property,
    SelectionNotifyEvent, WindowClass, SELECTION_NOTIFY_EVENT,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use super::x11::{x_error, X};
use crate::selection::{self, Ask, Atom, Calls, Data, Heard, Owner, READ_WAIT};

/// How long the server gets to tell its time.
const CLOCK_WAIT: Duration = Duration::from_millis(500);
/// Between two looks for an event that is waited for.
const LOOK: Duration = Duration::from_millis(1);
/// Most bytes of one form that are read, in units of four.
const MOST_READ: u32 = 16 << 20;
/// Most entries of a list that another program asks with.
const MOST_ASKED: u32 = 256;
/// What a request takes besides its data, and some more.
const REQUEST_HEAD: usize = 64;

struct Link {
    conn: RustConnection,
    window: u32,
    clipboard: Atom,
    /// Properties of our window: the content that was asked for, and one
    /// whose change tells the server's time.
    slot: Atom,
    clock: Atom,
    in_parts: Atom,
    /// What an owner has to hear and came while something else was awaited.
    heard: RefCell<VecDeque<Heard>>,
}

impl Link {
    fn open() -> Result<Link> {
        let (conn, screen) = x11rb::connect(None).map_err(x_error)?;
        let Some(root) = conn.setup().roots.get(screen).map(|s| s.root) else {
            return Err(x_error(()));
        };
        let window = conn.generate_id().map_err(x_error)?;
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .map_err(x_error)?
        .check()
        .map_err(x_error)?;
        let names = ["CLIPBOARD", "_DESKHAWK_DATA", "_DESKHAWK_CLOCK", "INCR"];
        let [clipboard, slot, clock, in_parts] = intern(&conn, &names)?[..] else {
            return Err(x_error(()));
        };
        Ok(Link {
            conn,
            window,
            clipboard,
            slot,
            clock,
            in_parts,
            heard: RefCell::default(),
        })
    }

    /// Keep what an owner has to hear. Everything else is dropped.
    fn note(&self, event: &Event) {
        let heard = match event {
            Event::SelectionRequest(r)
                if r.owner == self.window && r.selection == self.clipboard =>
            {
                Heard::Ask(Ask {
                    window: r.requestor,
                    target: r.target,
                    property: r.property,
                    time: r.time,
                })
            }
            Event::SelectionClear(c) if c.owner == self.window && c.selection == self.clipboard => {
                Heard::Lost
            }
            _ => return,
        };
        self.heard.borrow_mut().push_back(heard);
    }

    /// Wait for one event. `None` when it did not come in time.
    fn wait<T>(&self, until: Instant, wanted: impl Fn(&Event) -> Option<T>) -> Result<Option<T>> {
        self.conn.flush().map_err(x_error)?;
        loop {
            while let Some(event) = self.conn.poll_for_event().map_err(x_error)? {
                match wanted(&event) {
                    Some(found) => return Ok(Some(found)),
                    None => self.note(&event),
                }
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            std::thread::sleep(LOOK);
        }
    }

    fn read(&self, window: u32, property: Atom, most: u32) -> Result<GetPropertyReply> {
        self.conn
            .get_property(false, window, property, AtomEnum::ANY, 0, most)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)
    }
}

fn intern(conn: &RustConnection, names: &[&str]) -> Result<Vec<Atom>> {
    let cookies = names
        .iter()
        .map(|name| conn.intern_atom(false, name.as_bytes()).map_err(x_error))
        .collect::<Result<Vec<_>>>()?;
    cookies
        .into_iter()
        .map(|cookie| Ok(cookie.reply().map_err(x_error)?.atom))
        .collect()
}

fn data(reply: GetPropertyReply) -> Data {
    Data {
        kind: reply.type_,
        bits: reply.format,
        bytes: reply.value,
    }
}

impl Calls for Link {
    fn atoms(&self, names: &[&str]) -> Result<Vec<Atom>> {
        intern(&self.conn, names)
    }

    fn now(&self) -> Result<u32> {
        // Nothing is appended, and the server says when that was.
        self.conn
            .change_property(
                PropMode::APPEND,
                self.window,
                self.clock,
                AtomEnum::STRING,
                8,
                0,
                &[],
            )
            .map_err(x_error)?;
        let told = self.wait(Instant::now() + CLOCK_WAIT, |event| match event {
            Event::PropertyNotify(p)
                if (p.window, p.atom, p.state)
                    == (self.window, self.clock, Property::NEW_VALUE) =>
            {
                Some(p.time)
            }
            _ => None,
        })?;
        told.ok_or_else(|| x_error(()))
    }

    fn window(&self) -> u32 {
        self.window
    }

    fn owner(&self) -> Result<u32> {
        let reply = self.conn.get_selection_owner(self.clipboard);
        Ok(reply.map_err(x_error)?.reply().map_err(x_error)?.owner)
    }

    fn give_to(&self, window: u32, time: u32) -> Result<()> {
        self.conn
            .set_selection_owner(window, self.clipboard, time)
            .map_err(x_error)?
            .check()
            .map_err(x_error)
    }

    fn ask(&self, target: Atom, time: u32, until: Instant) -> Result<Option<Data>> {
        let gone = || self.conn.delete_property(self.window, self.slot).map(drop);
        gone().map_err(x_error)?;
        self.conn
            .convert_selection(self.window, self.clipboard, target, self.slot, time)
            .map_err(x_error)?;
        let answer = self.wait(until, |event| match event {
            Event::SelectionNotify(n)
                if (n.requestor, n.selection, n.target)
                    == (self.window, self.clipboard, target) =>
            {
                Some(n.property)
            }
            _ => None,
        })?;
        let property = answer.ok_or_else(|| {
            Error::timeout(
                "the program that copied what is on the clipboard did not hand it over in time",
            )
        })?;
        if property == x11rb::NONE {
            return Ok(None);
        }
        let reply = self.read(self.window, self.slot, MOST_READ)?;
        // To delete it says that it was read. For an answer in parts that
        // would ask for the first one.
        if reply.type_ != self.in_parts {
            gone().map_err(x_error)?;
        }
        Ok((reply.bytes_after == 0).then(|| data(reply)))
    }

    fn hear(&self, wait: bool) -> Result<Heard> {
        self.conn.flush().map_err(x_error)?;
        loop {
            if let Some(heard) = self.heard.borrow_mut().pop_front() {
                return Ok(heard);
            }
            let event = if wait {
                self.conn.wait_for_event().map_err(x_error)?
            } else {
                match self.conn.poll_for_event().map_err(x_error)? {
                    Some(event) => event,
                    None => return Ok(Heard::Nothing),
                }
            };
            self.note(&event);
        }
    }

    fn property(&self, window: u32, property: Atom) -> Option<Data> {
        self.read(window, property, MOST_ASKED).ok().map(data)
    }

    fn put(&self, window: u32, property: Atom, data: &Data) -> Result<()> {
        let units = data.bytes.len() / usize::from(data.bits / 8).max(1);
        self.conn
            .change_property(
                PropMode::REPLACE,
                window,
                property,
                data.kind,
                data.bits,
                units as u32,
                &data.bytes,
            )
            .map_err(x_error)?
            .check()
            .map_err(x_error)
    }

    fn tell(&self, ask: &Ask, property: Atom) -> Result<()> {
        let event = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: ask.time,
            requestor: ask.window,
            selection: self.clipboard,
            target: ask.target,
            property,
        };
        // An empty event mask delivers to the client that created the window.
        self.conn
            .send_event(false, ask.window, EventMask::NO_EVENT, event)
            .map_err(x_error)?;
        self.conn.flush().map_err(x_error)
    }

    fn most(&self) -> usize {
        self.conn
            .maximum_request_bytes()
            .saturating_sub(REQUEST_HEAD)
    }
}

/// Lend the clipboard. `x` is asked whether our text is still there.
pub fn lend<'a>(x: &'a X, text: &str) -> Result<Loan<'a>> {
    let text = text.to_string();
    lend::lend(
        move || Owner::new(Link::open()?, text),
        |ours| x.clipboard_owner().is_ok_and(|owner| owner == *ours),
        Waits::DEFAULT,
    )
}

pub fn mark() -> Result<u64> {
    selection::mark(&Link::open()?)
}

pub fn text(mark: u64) -> Result<String> {
    lend::read(move || {
        let until = Instant::now() + READ_WAIT * 2;
        selection::text(&Link::open()?, mark, until)
    })
}
