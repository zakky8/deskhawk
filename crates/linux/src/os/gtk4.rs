//! Windows of programs made with GTK 4: where a control is on the screen,
//! and what the program says is at a point. Such a program tells places
//! inside its window only; `places` holds what is made of that.
//!
//! Sources, read 2026-12-23: the D-Bus interface descriptions of AT-SPI
//! 2.52, `Application.xml` (`ToolkitName`, `Version`), `Component.xml`
//! (`GetExtents`, `GetLayer`, `GetAccessibleAtPoint`) and `Accessible.xml`
//! (`Parent`, `GetChildren`).
//!
//! Run on 2026-12-23 with GTK 4.4.0 to 4.24.1: see TESTING.md, section 12.

use std::time::{Duration, Instant};

use deskhawk_core::{Error, ErrorCode, Rect, Result};

use super::bus::{self, Args, Call, ObjectRef, Speed};
use super::reader::{self, COORD_WINDOW};
use super::{LinuxSystem, LIST_DEADLINE};
use crate::engine::lock;
use crate::places::{self, Counts, Inside, LAYER_POPUP};
use crate::roles;
use crate::system::Handle;
use crate::tree::{MAX_DEPTH, NULL_PATH};

/// A window that changes its size has a new one for the X server first and
/// for its program a little later. It is asked again after this long.
pub(super) const RESIZED: Duration = Duration::from_millis(60);
/// How often a place is asked for before nothing is made of it.
const TRIES: usize = 3;

impl LinuxSystem {
    /// The name and the version of the toolkit an app is made with, empty
    /// where it tells none. Fails only when the app does not answer in time.
    pub(super) fn toolkit(&self, bus: &str) -> Result<(String, String)> {
        if let Some(known) = lock(&self.toolkits).get(bus) {
            return Ok(known.clone());
        }
        let app = Handle::new(bus, bus::ROOT_PATH);
        let told = |property: &'static str| {
            let call = Call::get(&app, bus::APPLICATION, property);
            match self.a11y.call(Speed::Fast, &call) {
                Ok(reply) => Ok(bus::property::<String>(&Some(reply)).unwrap_or_default()),
                Err(e) if e.code == ErrorCode::Timeout => Err(e),
                Err(_) => Ok(String::new()),
            }
        };
        let toolkit = (told("ToolkitName")?, told("Version")?);
        lock(&self.toolkits).insert(bus.to_string(), toolkit.clone());
        Ok(toolkit)
    }

    /// What the places mean that this app tells.
    pub(super) fn counts(&self, bus: &str) -> Result<Counts> {
        let (name, version) = self.toolkit(bus)?;
        Ok(places::counts(&name, &version))
    }

    pub(super) fn is_gtk4(&self, bus: &str) -> Result<bool> {
        let (name, version) = self.toolkit(bus)?;
        Ok(roles::made_with_gtk4(&name, &version))
    }

    /// Is the place that this row of a GTK 4 program tells the one that the
    /// `SelectChild` of its list takes? It is while the list shows every row
    /// that it holds. A long list keeps rows that are scrolled out of sight,
    /// and a list with a filter those that it leaves out. In both another row
    /// was selected than the one that was meant (seen 2026-12-24 with GTK
    /// 4.14.5).
    pub(super) fn tells_its_place(&self, row: &Handle, list: &Handle) -> Result<bool> {
        let ask = |call: Call| self.a11y.call(Speed::Fast, &call);
        let role = ask(Call::method(row, bus::ACCESSIBLE, "GetRole", Args::None))?;
        let role = bus::body::<u32>(&Some(role))
            .ok_or_else(|| Error::os("the element did not tell what it is"))?;
        if !roles::can_have_hidden_rows(role) {
            return Ok(true);
        }
        let shown = ask(Call::get(list, bus::ACCESSIBLE, "ChildCount"))?;
        let shown = bus::property::<i32>(&Some(shown))
            .ok_or_else(|| Error::os("the list did not tell how many rows it shows"))?;
        let next = Args::I32(shown);
        roles::all_rows_show(ask(Call::method(
            list,
            bus::SELECTION,
            "IsChildSelected",
            next,
        )))
    }

    /// Does the app of this window tell places inside its windows only?
    pub(super) fn is_told_inside(&self, window: u64) -> Result<bool> {
        let frame = lock(&self.ids).handle(window);
        frame.map_or(Ok(false), |frame| {
            Ok(self.counts(&frame.bus)? != Counts::OnScreen)
        })
    }

    /// How places inside this window become places on the screen, from what
    /// its program tells of it. In a session without the X side they stay
    /// what they are.
    pub(super) fn inside(&self, counts: Counts, xid: Option<u32>, window: Rect) -> Option<Inside> {
        match &self.x {
            Some(x) => Inside::of(counts, &x.place(xid?).ok()?, window),
            None => Some(Inside::WINDOW),
        }
    }

    /// The frame object of a window and its X window, for a click in it.
    fn aimed_at(&self, id: u64) -> Result<(Handle, u32)> {
        let frame = lock(&self.ids).handle(id);
        let frame = frame.ok_or_else(|| Error::stale("the window is gone"))?;
        if self.counts(&frame.bus)? == Counts::Wrong {
            let (name, version) = self.toolkit(&frame.bus)?;
            return Err(Error::refused(format!(
                "its program is made with {name} {version}, which tells wrong places for what is in a window; use invoke, set or the keyboard, or X,Y with a point from a picture"
            )));
        }
        let known = lock(&self.meta).get(&id).copied().unwrap_or_default();
        let xid = known.xid.or(known.in_front).ok_or_else(|| {
            Error::refused(
                "it cannot be told for sure which of the window manager's windows its window is",
            )
        })?;
        Ok((frame, xid))
    }

    /// An object and all that hold it, up to `top`. `None` when that is not
    /// one of them.
    fn line_to(&self, top: &Handle, object: &Handle) -> Result<Option<Vec<Handle>>> {
        let mut line = vec![object.clone()];
        while let Some(last) = line.last().filter(|last| *last != top) {
            if line.len() > MAX_DEPTH.into() {
                return Ok(None);
            }
            let call = Call::get(last, bus::ACCESSIBLE, "Parent");
            let reply = Some(self.a11y.call(Speed::Fast, &call)?);
            let parent = bus::property::<ObjectRef>(&reply).map(|p| bus::handle_of(&p));
            match parent.filter(|p| !p.path.is_empty() && p.path != NULL_PATH) {
                Some(parent) if parent.path != bus::ROOT_PATH => line.push(parent),
                _ => return Ok(None),
            }
        }
        Ok(Some(line))
    }

    /// What the app tells of the places of these objects inside its window.
    /// Some objects have none to tell, as the page of a notebook.
    fn told(&self, objects: &[Handle]) -> Result<Vec<Option<Rect>>> {
        let call = |o| Call::method(o, bus::COMPONENT, "GetExtents", Args::U32(COORD_WINDOW));
        let calls: Vec<Call<'_>> = objects.iter().map(call).collect();
        let end = Instant::now() + LIST_DEADLINE;
        let replies = self.a11y.batch(Speed::Fast, &calls, end)?;
        Ok(replies.iter().map(reader::rect_of).collect())
    }

    /// How places inside this window become places on the screen right now.
    fn inside_now(&self, frame: &Handle, xid: u32) -> Result<Option<Inside>> {
        let told = self.told(std::slice::from_ref(frame))?;
        let counts = self.counts(&frame.bus)?;
        let window = told.first().copied().flatten();
        Ok(window.and_then(|window| self.inside(counts, Some(xid), window)))
    }

    /// Where an element is on the screen, as far as it shows in all that
    /// holds it.
    pub(super) fn place_inside(&self, id: u64, element: &Handle) -> Result<Rect> {
        let (frame, xid) = self.aimed_at(id)?;
        let line = self
            .line_to(&frame, element)?
            .ok_or_else(|| Error::stale("it is no longer in its window"))?;
        if line.iter().any(|o| o.bus != frame.bus) {
            return Err(Error::refused(
                "another program shows it in this window, and where that is cannot be told",
            ));
        }
        let layer = |o| Call::method(o, bus::COMPONENT, "GetLayer", Args::None);
        let calls: Vec<Call<'_>> = line.iter().map(layer).collect();
        let end = Instant::now() + LIST_DEADLINE;
        let layers = self.a11y.batch(Speed::Fast, &calls, end)?;
        if layers.iter().any(|l| bus::body(l) == Some(LAYER_POPUP)) {
            return Err(Error::refused(
                "it is in a menu or another popover, and its program does not tell where that is; use invoke, or the arrow keys and enter",
            ));
        }
        for wait in 0..TRIES {
            if wait > 0 {
                std::thread::sleep(RESIZED);
            }
            let told = self.told(&line)?;
            if self.a11y.penalised(&frame.bus) {
                return Err(self.a11y.busy());
            }
            let shows = places::shows(&told);
            if let Some(inside) = self.inside_now(&frame, xid)? {
                let itself = line.len() == 1;
                return Ok(if itself {
                    inside.window(shows)
                } else {
                    inside.part(shows)
                });
            }
        }
        Err(Error::refused(
            "its program tells another size of the window than it has on the screen, so where it is cannot be told",
        ))
    }

    /// Would a click at this point of the screen go to this element?
    pub(super) fn answers_at(&self, id: u64, element: &Handle, at: (i32, i32)) -> Result<()> {
        let (frame, xid) = self.aimed_at(id)?;
        let layers = self.display()?.layers(at.0, at.1)?;
        if !layers.iter().any(|layer| layer.xid == xid) {
            // What is on top is of this program or of another one.
            return Err(Error::refused(
                "another window, a menu or a tooltip is on top there; invoke, set or toggle may do it, or hover another place first in case it is a tooltip",
            ));
        }
        let inside = self.inside_now(&frame, xid)?.ok_or_else(|| {
            Error::refused("its window is changing its size, so where it is cannot be told")
        })?;
        let (x, y) = inside.told(at.0, at.1);
        let point = Args::Point(x, y, COORD_WINDOW);
        let call = Call::method(&frame, bus::COMPONENT, "GetAccessibleAtPoint", point);
        let reply = Some(self.a11y.call(Speed::Fast, &call)?);
        let there = bus::body::<ObjectRef>(&reply).map(|o| bus::handle_of(&o));
        let there = there.filter(|o| !o.path.is_empty() && o.path != NULL_PATH);
        // There is no answer where a picture is, as on a button with an icon
        // and no text.
        let there = there.ok_or_else(|| {
            Error::refused(
                "its program does not say what is there; invoke, set or toggle may do it",
            )
        })?;
        match self.line_to(element, &there)? {
            Some(_) => Ok(()),
            None => Err(Error::refused(
                "its program says that something else is there",
            )),
        }
    }
}
