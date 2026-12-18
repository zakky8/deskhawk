//! Read one window's whole tree from its app.
//!
//! Not run on Linux.
//!
//! The walk itself is `tree::walk`; this file is where its facts come
//! from. Where the app offers the bulk interface (`Cache.GetItems`: one
//! call for role, states, interfaces, name and place in the tree of every
//! object of the app), that answers most of the walk. Objects the cache
//! does not hold, and apps without one, are asked directly, a whole level
//! of the tree in one batch of calls. Rectangles, texts and numbers are
//! one more batch. Every call has the connection's deadline and the whole
//! read ends with `Timeout` once its own deadline passed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use deskhawk_core::{Rect, Result};
use zbus::Message;

use super::bus::{self, A11y, Args, Call, ObjectRef, Speed};
use crate::roles::{self, Extra, Ifaces, MAX_VALUE};
use crate::system::{Handle, ReadOut};
use crate::tree::{self, CacheEntry, Kids, Row, Source, MAX_ELEMENTS};

/// `Component.GetExtents` coordinate types (atspi-common `CoordType`).
pub const COORD_SCREEN: u32 = 0;
pub const COORD_WINDOW: u32 = 1;

/// One entry of `Cache.GetItems` as current toolkits send it,
/// `((so)(so)(so)iiassusau)`: object, application, parent, index in parent,
/// child count, interfaces, name, role, description, states.
type CacheItem = (
    ObjectRef,
    ObjectRef,
    ObjectRef,
    i32,
    i32,
    Vec<String>,
    String,
    u32,
    String,
    Vec<u32>,
);
/// The older form, `((so)(so)(so)a(so)assusau)`, with the children
/// themselves in place of index and count. The `atspi` crate names Qt apps
/// as the ones that still send it.
type LegacyCacheItem = (
    ObjectRef,
    ObjectRef,
    ObjectRef,
    Vec<ObjectRef>,
    Vec<String>,
    String,
    u32,
    String,
    Vec<u32>,
);

fn entry(
    object: &ObjectRef,
    parent: &ObjectRef,
    index: i32,
    count: i32,
    children: Option<Vec<Handle>>,
    rest: (&[String], String, u32, &[u32]),
) -> CacheEntry {
    let (ifaces, name, role, states) = rest;
    CacheEntry {
        object: bus::handle_of(object),
        parent: bus::handle_of(parent),
        index,
        count,
        children,
        role,
        states: roles::states_from_wire(states),
        ifaces: Ifaces::from_names(ifaces.iter().map(String::as_str)),
        name,
    }
}

struct AppSource<'a> {
    a11y: &'a A11y,
    /// The app the window belongs to; the cache is this app's.
    bus: &'a str,
    cache: HashMap<String, Row>,
    end: Instant,
    /// How many objects the cache answered for, for the debug line.
    from_cache: usize,
}

impl AppSource<'_> {
    /// An app that stopped answering ends the read.
    fn check(&self) -> Result<()> {
        if self.a11y.penalised(self.bus) {
            Err(self.a11y.busy())
        } else {
            Ok(())
        }
    }
}

impl Source for AppSource<'_> {
    fn rows(&mut self, objects: &[Handle]) -> Result<Vec<Option<Row>>> {
        let mut out: Vec<Option<Row>> = Vec::with_capacity(objects.len());
        let mut asked: Vec<usize> = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            let cached = if object.bus == self.bus {
                self.cache.remove(&object.path)
            } else {
                None
            };
            if cached.is_none() {
                asked.push(i);
            } else {
                self.from_cache += 1;
            }
            out.push(cached);
        }
        if asked.is_empty() {
            return Ok(out);
        }
        let mut calls: Vec<Call<'_>> = Vec::with_capacity(asked.len() * 4);
        for i in &asked {
            let object = &objects[*i];
            calls.push(Call::method(object, bus::ACCESSIBLE, "GetRole", Args::None));
            calls.push(Call::method(
                object,
                bus::ACCESSIBLE,
                "GetState",
                Args::None,
            ));
            calls.push(Call::method(
                object,
                bus::ACCESSIBLE,
                "GetInterfaces",
                Args::None,
            ));
            calls.push(Call::get(object, bus::ACCESSIBLE, "Name"));
        }
        let replies = self.a11y.batch(Speed::Slow, &calls, self.end)?;
        self.check()?;
        for (i, four) in asked.iter().zip(replies.chunks(4)) {
            let [role, states, ifaces, name] = four else {
                continue;
            };
            // An object that does not even tell its role is gone.
            let Some(role) = bus::body::<u32>(role) else {
                continue;
            };
            let states: Vec<u32> = bus::body(states).unwrap_or_default();
            let ifaces: Vec<String> = bus::body(ifaces).unwrap_or_default();
            let name: String = bus::property(name).unwrap_or_default();
            out[*i] = Some(Row {
                role,
                states: roles::states_from_wire(&states),
                ifaces: Ifaces::from_names(ifaces.iter().map(String::as_str)),
                name,
                children: Kids::Ask,
            });
        }
        Ok(out)
    }

    fn children(&mut self, objects: &[Handle]) -> Result<Vec<Vec<Handle>>> {
        let calls: Vec<Call<'_>> = objects
            .iter()
            .map(|o| Call::method(o, bus::ACCESSIBLE, "GetChildren", Args::None))
            .collect();
        let replies = self.a11y.batch(Speed::Slow, &calls, self.end)?;
        self.check()?;
        Ok(replies
            .iter()
            .map(|reply| bus::handles(reply, MAX_ELEMENTS))
            .collect())
    }
}

/// Ask the app for its cache. Any failure is "no cache": the walk then
/// asks object by object.
fn load_cache(a11y: &A11y, bus: &str) -> HashMap<String, Row> {
    let object = Handle::new(bus, bus::CACHE_PATH);
    let Ok(reply) = a11y.call(
        Speed::Slow,
        &Call::method(&object, bus::CACHE, "GetItems", Args::None),
    ) else {
        return HashMap::new();
    };
    let reply = Some(reply);
    if let Some(items) = bus::body::<Vec<CacheItem>>(&reply) {
        let entries = items
            .into_iter()
            .map(
                |(object, _app, parent, index, count, ifaces, name, role, _description, states)| {
                    entry(
                        &object,
                        &parent,
                        index,
                        count,
                        None,
                        (&ifaces, name, role, &states),
                    )
                },
            )
            .collect();
        return tree::cache_rows(bus, entries);
    }
    if let Some(items) = bus::body::<Vec<LegacyCacheItem>>(&reply) {
        let entries = items
            .into_iter()
            .map(
                |(object, _app, parent, children, ifaces, name, role, _description, states)| {
                    let children: Vec<Handle> = children.iter().map(bus::handle_of).collect();
                    entry(
                        &object,
                        &parent,
                        0,
                        children.len() as i32,
                        Some(children),
                        (&ifaces, name, role, &states),
                    )
                },
            )
            .collect();
        return tree::cache_rows(bus, entries);
    }
    HashMap::new()
}

pub fn rect_of(reply: &Option<Message>) -> Option<Rect> {
    let (x, y, w, h): (i32, i32, i32, i32) = bus::body(reply)?;
    Some(Rect::new(x, y, w.max(0), h.max(0)))
}

/// Read the window whose frame object is `frame`.
///
/// `coord` is the coordinate type asked of `GetExtents`. On X11 it is
/// screen coordinates. **On Wayland an app cannot know where its window is
/// on the screen, so positions are asked, and reported, relative to the
/// window.** `shift` is added to every position (`winlog::origin_shift`).
pub fn read(
    a11y: &A11y,
    frame: &Handle,
    coord: u32,
    shift: (i32, i32),
    deadline: Duration,
) -> Result<ReadOut> {
    let started = Instant::now();
    let end = started + deadline;
    if a11y.penalised(&frame.bus) {
        return Err(a11y.busy());
    }
    let cache = load_cache(a11y, &frame.bus);
    let cached = cache.len();
    let mut source = AppSource {
        a11y,
        bus: &frame.bus,
        cache,
        end,
        from_cache: 0,
    };
    source.check()?;
    let (walked, truncated) = tree::walk(frame, &mut source, MAX_ELEMENTS)?;
    let from_cache = source.from_cache;
    if walked.is_empty() {
        // The frame itself did not answer: the window is gone.
        return Err(deskhawk_core::Error::stale("the window is gone"));
    }
    let facts = tree::all_facts(&walked);
    let needs = tree::plan_reads(&walked, &facts);

    // One batch: rectangles, numbers and the lengths of texts.
    #[derive(Clone, Copy)]
    enum What {
        Rect,
        Number,
        Length,
    }
    let mut calls: Vec<Call<'_>> = Vec::new();
    let mut what: Vec<(usize, What)> = Vec::new();
    for (i, (w, need)) in walked.iter().zip(&needs).enumerate() {
        if need.rect {
            calls.push(Call::method(
                &w.handle,
                bus::COMPONENT,
                "GetExtents",
                Args::U32(coord),
            ));
            what.push((i, What::Rect));
        }
        if need.number {
            calls.push(Call::get(&w.handle, bus::VALUE, "CurrentValue"));
            what.push((i, What::Number));
        }
        if need.text {
            calls.push(Call::get(&w.handle, bus::TEXT, "CharacterCount"));
            what.push((i, What::Length));
        }
    }
    let replies = a11y.batch(Speed::Slow, &calls, end)?;
    source.check()?;
    let mut extras: Vec<Extra> = vec![Extra::default(); walked.len()];
    let mut lengths: Vec<(usize, i32)> = Vec::new();
    for ((i, what), reply) in what.iter().zip(&replies) {
        match what {
            What::Rect => extras[*i].rect = rect_of(reply),
            What::Number => extras[*i].number = bus::property::<f64>(reply),
            What::Length => {
                if let Some(n) = bus::property::<i32>(reply) {
                    if n > 0 {
                        lengths.push((*i, n.min(MAX_VALUE as i32)));
                    } else {
                        extras[*i].text = Some(String::new());
                    }
                }
            }
        }
    }

    // A second batch: the texts themselves, never more than is kept.
    // `plan_reads` asked for no text of a password field.
    let calls: Vec<Call<'_>> = lengths
        .iter()
        .map(|(i, n)| Call::method(&walked[*i].handle, bus::TEXT, "GetText", Args::Pair(0, *n)))
        .collect();
    let replies = a11y.batch(Speed::Slow, &calls, end)?;
    source.check()?;
    for ((i, _), reply) in lengths.iter().zip(&replies) {
        extras[*i].text = bus::body::<String>(reply);
    }

    let nodes = tree::build_nodes(&walked, &facts, &extras, shift);
    let handles: Vec<Handle> = walked.into_iter().map(|w| w.handle).collect();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    crate::debug(|| {
        format!("read: {} elements, {from_cache} from a cache of {cached}, {ms:.1} ms, truncated {truncated}", nodes.len())
    });
    Ok(ReadOut {
        nodes,
        handles,
        truncated,
        ms,
    })
}
