//! Read one window's whole tree from its app.
//!
//! Run in the desktop jobs of CI, and on 2026-12-22 and 2026-12-23 with GTK 3,
//! GTK 4, Qt 5 and Qt 6 programs on a virtual display: see TESTING.md,
//! section 12.
//!
//! The walk itself is `tree::walk`; this file is where its facts come
//! from. Where the app offers the bulk interface (`Cache.GetItems`: one
//! call for role, states, interfaces, name and place in the tree of every
//! object of the app), that answers most of the walk. Objects the cache
//! does not hold, and apps without one, are asked directly, a whole level
//! of the tree in one batch of calls. Rectangles, texts and numbers are
//! one more batch. Every call has the connection's deadline and the whole
//! read ends with `Timeout` once its own deadline passed.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use deskhawk_core::{Rect, Result};
use zbus::Message;

use super::bus::{self, A11y, Args, Call, ObjectRef, Speed};
use super::gtk4::RESIZED;
use super::MAX_ACTIONS;
use crate::places::{self, Inside};
use crate::roles::{self, Extra, Facts, Ifaces, MAX_VALUE};
use crate::rows::Block;
use crate::system::{Handle, ReadOut};
use crate::tree::{self, CacheEntry, Row, Source, Unread, Walked, MAX_ELEMENTS};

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
    /// The window that is read.
    frame: &'a Handle,
    /// The coordinate type for the places of cells, where the app is one that
    /// is asked for those that show.
    cells_by_place: Option<u32>,
    /// The app the window belongs to; the cache is this app's.
    bus: &'a str,
    cache: HashMap<String, Row>,
    /// The same app, when its menus are not in the cache and which of them
    /// show is told.
    uncounted: Option<&'a str>,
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
            let states = roles::states_from_wire(&states);
            out[*i] = Some(Row {
                role,
                states,
                ifaces: Ifaces::from_names(ifaces.iter().map(String::as_str)),
                name,
                children: tree::kids_of(&objects[*i], self.uncounted, role, states),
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

    fn cells(&mut self, lists: &[Handle]) -> Result<Vec<Option<Block>>> {
        match self.cells_by_place {
            Some(coord) => super::rows::of_lists(self.a11y, self.frame, lists, coord, self.end),
            None => Ok(vec![None; lists.len()]),
        }
    }
}

/// Ask the app for its cache, and learn whether that leaves out the menus.
/// Any failure is "no cache": the walk then asks object by object.
fn load_cache(a11y: &A11y, bus: &str) -> (HashMap<String, Row>, bool) {
    let entries = cache_entries(a11y, bus);
    let uncounted = tree::menus_uncounted(&entries);
    (tree::cache_rows(bus, entries), uncounted)
}

fn cache_entries(a11y: &A11y, bus: &str) -> Vec<CacheEntry> {
    let object = Handle::new(bus, bus::CACHE_PATH);
    let Ok(reply) = a11y.call(
        Speed::Slow,
        &Call::method(&object, bus::CACHE, "GetItems", Args::None),
    ) else {
        return Vec::new();
    };
    let reply = Some(reply);
    if let Some(items) = bus::body::<Vec<CacheItem>>(&reply) {
        return items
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
    }
    if let Some(items) = bus::body::<Vec<LegacyCacheItem>>(&reply) {
        return items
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
    }
    Vec::new()
}

pub fn rect_of(reply: &Option<Message>) -> Option<Rect> {
    roles::told_rect(bus::body(reply)?)
}

/// How what an app tells of places becomes places on the screen.
pub enum Places<'a> {
    /// `coord` is the coordinate type asked of `GetExtents`. On X11 it is
    /// screen coordinates. **On Wayland an app cannot know where its window
    /// is on the screen, so positions are asked, and reported, relative to
    /// the window.** `shift` is added to every position
    /// (`winlog::origin_shift`).
    Told { coord: u32, shift: (i32, i32) },
    /// The app tells places inside its window only. This says where those
    /// are, from what is told of the window; with nothing here they are
    /// wrong, and no place is made of them.
    Inside(Option<&'a Locate<'a>>),
}

type Locate<'a> = dyn Fn(Rect) -> Option<Inside> + 'a;

/// What is particular about the lists of an app.
#[derive(Clone, Copy, Debug, Default)]
pub struct Lists {
    /// [`roles::made_with_gtk4`].
    pub rows_tell_late: bool,
    /// [`roles::made_with_gtk3`].
    pub cells_by_place: bool,
}

/// Read the window whose frame object is `frame`.
pub fn read(
    a11y: &A11y,
    frame: &Handle,
    places: &Places<'_>,
    lists: Lists,
    deadline: Duration,
) -> Result<ReadOut> {
    let (coord, shift) = match places {
        Places::Told { coord, shift } => (*coord, *shift),
        Places::Inside(_) => (COORD_WINDOW, (0, 0)),
    };
    let started = Instant::now();
    let end = started + deadline;
    if a11y.penalised(&frame.bus) {
        return Err(a11y.busy());
    }
    let (cache, uncounted) = load_cache(a11y, &frame.bus);
    let cached = cache.len();
    let mut source = AppSource {
        a11y,
        frame,
        cells_by_place: lists.cells_by_place.then_some(coord),
        bus: &frame.bus,
        cache,
        uncounted: uncounted.then_some(frame.bus.as_str()),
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
    let facts = tree::all_facts(&walked, lists.rows_tell_late);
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

    if let Places::Inside(locate) = places {
        let mut found = None;
        if let Some(locate) = locate {
            let window = |extras: &[Extra]| locate(extras.first()?.rect?);
            found = window(&extras);
            if found.is_none() && Instant::now() + RESIZED < end {
                std::thread::sleep(RESIZED);
                ask_rects(a11y, &walked, &mut extras, end)?;
                source.check()?;
                found = window(&extras);
            }
        }
        ask_more(a11y, &walked, &facts, &mut extras, end)?;
        source.check()?;
        places::put_on_screen(&walked, &mut extras, found.as_ref());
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
    let unread = walked.iter().map(|w| w.unread).enumerate();
    let mut unread: Vec<_> = unread.filter(|(_, u)| *u != Unread::Nothing).collect();
    // Of a window that was cut, what is in an object can be missing here.
    if !truncated {
        let views = tree::tell_nothing(&walked, &extras).into_iter();
        unread.extend(views.map(|i| (i, Unread::Contents)));
    }
    let default_off = tree::default_is_off(&walked);
    let handles: Vec<Handle> = walked.into_iter().map(|w| w.handle).collect();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    crate::debug(|| {
        format!("read: {} elements, {from_cache} from a cache of {cached}, {ms:.1} ms, truncated {truncated}", nodes.len())
    });
    Ok(ReadOut {
        nodes,
        handles,
        truncated,
        unread,
        default_off,
        ms,
    })
}

/// Ask once more for every place inside the window that was told.
fn ask_rects(a11y: &A11y, walked: &[Walked], extras: &mut [Extra], end: Instant) -> Result<()> {
    let told: Vec<usize> = (0..walked.len())
        .filter(|i| extras[*i].rect.is_some())
        .collect();
    let call = |i: &usize| {
        let object = &walked[*i].handle;
        Call::method(
            object,
            bus::COMPONENT,
            "GetExtents",
            Args::U32(COORD_WINDOW),
        )
    };
    let calls: Vec<Call<'_>> = told.iter().map(call).collect();
    for (i, reply) in told.iter().zip(a11y.batch(Speed::Slow, &calls, end)?) {
        extras[*i].rect = rect_of(&reply);
    }
    Ok(())
}

/// An app that tells no places on the screen is asked which of its elements
/// are above the window and not in it, and what actions they have: it says
/// of all of them that they have some.
///
/// `GetActions` would tell the actions at once. It ends an app made with GTK
/// 4.14.5 that has a certain kind of button (seen 2026-12-23), as asking for
/// that button's key binding does. The names alone are safe.
fn ask_more(
    a11y: &A11y,
    walked: &[Walked],
    facts: &[Facts],
    extras: &mut [Extra],
    end: Instant,
) -> Result<()> {
    let asked = places::to_ask_more_of(facts, extras);
    let holding: HashSet<usize> = walked.iter().filter_map(|w| w.parent).collect();
    let holds = |i: &usize| holding.contains(i);
    let layers: Vec<usize> = asked.iter().copied().filter(holds).collect();
    let acts = |i: &usize| walked[*i].row.ifaces.has(Ifaces::ACTION);
    let acting: Vec<usize> = asked.into_iter().filter(acts).collect();

    let mut calls: Vec<Call<'_>> = Vec::new();
    for i in &layers {
        let object = &walked[*i].handle;
        calls.push(Call::method(object, bus::COMPONENT, "GetLayer", Args::None));
    }
    for i in &acting {
        calls.push(Call::get(&walked[*i].handle, bus::ACTION, "NActions"));
    }
    let replies = a11y.batch(Speed::Slow, &calls, end)?;
    let (of_layers, of_counts) = replies.split_at(layers.len());
    for (i, reply) in layers.into_iter().zip(of_layers) {
        extras[i].layer = bus::body(reply);
    }

    // The names of the first ones, as many as tell what a step can do.
    let mut names: Vec<(usize, i32)> = Vec::new();
    for (i, reply) in acting.into_iter().zip(of_counts) {
        if let Some(count) = bus::property::<i32>(reply) {
            extras[i].actions = Some(Vec::new());
            let of_use = if places::first_action_tells(&facts[i]) {
                1
            } else {
                MAX_ACTIONS
            };
            names.extend((0..count.min(of_use)).map(|n| (i, n)));
        }
    }
    let call = |(i, n): &(usize, i32)| {
        let object = &walked[*i].handle;
        Call::method(object, bus::ACTION, "GetName", Args::I32(*n))
    };
    let calls: Vec<Call<'_>> = names.iter().map(call).collect();
    let replies = a11y.batch(Speed::Slow, &calls, end)?;
    for ((i, _), reply) in names.into_iter().zip(&replies) {
        // One that is not told can be a command, and no step runs it.
        let name: Option<String> = bus::body(reply);
        extras[i].actions.get_or_insert_default().extend(name);
    }
    Ok(())
}
