//! Picture items: what a window shows when its accessibility tree says
//! nothing worth using.
//!
//! A [`SurfaceWatcher`] of the capture crate follows such a window's live
//! picture on the PC. Its items become elements with refs `pN`, the role
//! `text` or `image` and the state `pixels`, and its changes enter the
//! timeline like the changes of real controls. No picture leaves the engine
//! here.
//!
//! A watcher costs a capture session and a thread, so only a few windows are
//! watched at once and a watcher nobody asked about for a while ends.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deskhawk_capture::{Colors, SurfaceChange, SurfaceChangeKind, SurfaceItem, SurfaceWatcher};
use deskhawk_core::{ChangeKind, Element, Error, Rect, Result};
use deskhawk_scene::timeline::Timeline;

use crate::engine::lock;

/// Windows watched at the same time.
const MAX_WATCHED: usize = 2;
/// Longest a caller waits for the first read of a window's picture. The
/// watcher goes on reading after that; a later call gets its items.
const FIRST_READ: Duration = Duration::from_millis(3000);
/// A watcher nobody asked about for this long ends.
const IDLE_END: Duration = Duration::from_secs(120);
/// A window whose picture could not be read is tried again after this long.
const RETRY: Duration = Duration::from_secs(10);
/// How long the pump waits for changes at a time.
const PUMP_SLICE: Duration = Duration::from_millis(400);
/// More changes than this in one batch enter the timeline as one entry.
const BURST: usize = 24;

/// The ref number of a picture item: `p12` is 12.
pub(crate) fn parse_ref(r: &str) -> Option<u64> {
    let digits = r.strip_prefix('p')?;
    if digits.is_empty() || digits.len() > 18 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|n| *n > 0)
}

/// Does this ref name a picture item?
pub(crate) fn is_ref(r: &str) -> bool {
    parse_ref(r).is_some()
}

fn ref_string(number: u64) -> String {
    format!("p{number}")
}

fn rect_text(r: &Rect) -> String {
    format!("{},{} {}x{}", r.x, r.y, r.w, r.h)
}

/// Colours as one short text: `#1A73E8 blue with #FFFFFF white`.
fn colors_text(c: &Colors) -> String {
    match &c.ink {
        Some(ink) => format!(
            "{} {} with {} {}",
            c.fill.hex, c.fill.name, ink.hex, ink.name
        ),
        None => format!("{} {}", c.fill.hex, c.fill.name),
    }
}

/// A picture item as an element. It has no control behind it, so the one
/// thing it offers is a click at its place.
fn element_of(r: String, item: &SurfaceItem) -> Element {
    Element {
        r,
        role: item.kind.as_str().to_string(),
        name: item.text.clone(),
        value: None,
        rect: item.rect,
        depth: 1,
        enabled: true,
        focused: false,
        offscreen: false,
        password: false,
        states: vec!["pixels".to_string()],
        actions: vec!["click".to_string()],
        aid: String::new(),
    }
}

/// Ref numbers of picture items. A number belongs to one item of one window
/// and is never handed out twice.
#[derive(Default)]
struct RefTable {
    issued: u64,
    by_item: HashMap<(u64, u64), u64>,
    by_number: HashMap<u64, (u64, u64)>,
}

impl RefTable {
    fn number(&mut self, window: u64, item: u64) -> u64 {
        if let Some(n) = self.by_item.get(&(window, item)) {
            return *n;
        }
        self.issued += 1;
        self.by_item.insert((window, item), self.issued);
        self.by_number.insert(self.issued, (window, item));
        self.issued
    }

    fn forget_item(&mut self, window: u64, item: u64) {
        if let Some(n) = self.by_item.remove(&(window, item)) {
            self.by_number.remove(&n);
        }
    }

    fn forget_window(&mut self, window: u64) {
        self.by_item.retain(|key, _| key.0 != window);
        self.by_number.retain(|_, target| target.0 != window);
    }
}

/// A picture item an action is about.
#[derive(Clone, Debug)]
pub(crate) struct Spot {
    pub window: u64,
    pub r: String,
    /// Its role and name, as in [`element_of`].
    pub role: String,
    pub name: String,
    pub rect: Rect,
    pub colors: Colors,
}

struct Watched<W = SurfaceWatcher> {
    watcher: Arc<W>,
    /// Set to end the pump thread.
    stop: Arc<AtomicBool>,
    used: Instant,
}

#[derive(Default)]
struct State {
    watched: HashMap<u64, Watched>,
    refs: RefTable,
    /// Windows whose picture could not be read, with when and why.
    failed: HashMap<u64, (Instant, Error)>,
    closed: bool,
}

/// The windows whose picture is being read.
pub(crate) struct Surfaces {
    timeline: Arc<Timeline>,
    state: Mutex<State>,
}

impl Surfaces {
    pub fn new(timeline: Arc<Timeline>) -> Arc<Surfaces> {
        Arc::new(Surfaces {
            timeline,
            state: Mutex::new(State::default()),
        })
    }

    /// Is this window's picture being read?
    pub fn watching(&self, window: u64) -> bool {
        lock(&self.state).watched.contains_key(&window)
    }

    /// What a window's picture shows, as elements. Starts reading the
    /// picture when that has not begun, and waits a while for the first read.
    pub fn items(self: &Arc<Self>, window: u64) -> Result<Vec<Element>> {
        let watcher = self.watcher(window)?;
        Ok(self.elements(window, &watcher))
    }

    /// What a window's picture shows, when it is being read already.
    pub fn known(&self, window: u64) -> Option<Vec<Element>> {
        let watcher = {
            let mut state = lock(&self.state);
            let entry = state.watched.get_mut(&window)?;
            entry.used = Instant::now();
            Arc::clone(&entry.watcher)
        };
        Some(self.elements(window, &watcher))
    }

    /// The item a ref points at, or `StaleRef` when it left the picture.
    pub fn resolve(&self, r: &str) -> Result<Spot> {
        let number = parse_ref(r).ok_or_else(|| {
            Error::invalid(format!(
                "\"{r}\" is not a ref of a picture item; those look like p12"
            ))
        })?;
        let (window, item, watcher) = {
            let mut state = lock(&self.state);
            let Some((window, item)) = state.refs.by_number.get(&number).copied() else {
                return Err(if number <= state.refs.issued {
                    Error::stale(format!("{r} is gone: it is no longer in the picture"))
                } else {
                    Error::not_found(format!(
                        "{r} was never handed out; refs come from see and find"
                    ))
                });
            };
            let Some(entry) = state.watched.get_mut(&window) else {
                return Err(Error::stale(format!(
                    "{r} is gone: its window is no longer read"
                )));
            };
            entry.used = Instant::now();
            (window, item, Arc::clone(&entry.watcher))
        };
        let found = watcher
            .items()
            .into_iter()
            .find(|i| i.id == item)
            .ok_or_else(|| Error::stale(format!("{r} is gone: it is no longer in the picture")))?;
        Ok(Spot {
            window,
            r: r.to_string(),
            role: found.kind.as_str().to_string(),
            name: found.text,
            rect: found.rect,
            colors: found.colors,
        })
    }

    /// Stop reading a window's picture and drop its refs.
    pub fn forget(&self, window: u64) {
        let dropped = {
            let mut state = lock(&self.state);
            state.failed.remove(&window);
            state.refs.forget_window(window);
            state.watched.remove(&window)
        };
        end(dropped);
    }

    /// Stop every watcher. Called once, when the engine ends.
    pub fn shutdown(&self) {
        let dropped: Vec<Watched> = {
            let mut state = lock(&self.state);
            state.closed = true;
            state.refs = RefTable::default();
            state.watched.drain().map(|(_, w)| w).collect()
        };
        for watched in dropped {
            end(Some(watched));
        }
    }

    fn elements(&self, window: u64, watcher: &SurfaceWatcher) -> Vec<Element> {
        let items = watcher.items();
        let mut state = lock(&self.state);
        items
            .iter()
            .map(|item| element_of(ref_string(state.refs.number(window, item.id)), item))
            .collect()
    }

    /// The watcher of a window, started when there is none.
    fn watcher(self: &Arc<Self>, window: u64) -> Result<Arc<SurfaceWatcher>> {
        let mut dropped: Vec<Watched> = Vec::new();
        let existing = {
            let mut state = lock(&self.state);
            if state.closed {
                return Err(Error::refused("the engine is ending"));
            }
            // Watchers nobody asked about for a while end here.
            let idle: Vec<u64> = state
                .watched
                .iter()
                .filter(|(id, w)| **id != window && w.used.elapsed() >= IDLE_END)
                .map(|(id, _)| *id)
                .collect();
            for id in idle {
                state.refs.forget_window(id);
                dropped.extend(state.watched.remove(&id));
            }
            // One that ended by itself (its window closed) is replaced.
            if state
                .watched
                .get(&window)
                .is_some_and(|w| w.watcher.status().is_err())
            {
                state.refs.forget_window(window);
                dropped.extend(state.watched.remove(&window));
            }
            match state.watched.get_mut(&window) {
                Some(entry) => {
                    entry.used = Instant::now();
                    Some(Arc::clone(&entry.watcher))
                }
                None => match state.failed.get(&window) {
                    Some((at, e)) if at.elapsed() < RETRY => return Err(e.clone()),
                    _ => None,
                },
            }
        };
        for watched in dropped.drain(..) {
            end(Some(watched));
        }
        if let Some(watcher) = existing {
            return Ok(watcher);
        }

        // Started outside the lock: opening a capture session takes a while.
        let started = SurfaceWatcher::start(window);
        let placed = {
            let mut state = lock(&self.state);
            match started {
                Err(e) => {
                    state.failed.insert(window, (Instant::now(), e.clone()));
                    drop(state);
                    self.timeline.push(
                        window,
                        ChangeKind::Note {
                            text: format!(
                                "the picture of this window cannot be read: {}",
                                e.message
                            ),
                        },
                    );
                    Err(e)
                }
                Ok(_) if state.closed => Err(Error::refused("the engine is ending")),
                Ok(watcher) => match state.watched.get_mut(&window) {
                    // Another caller started one meanwhile: theirs is kept.
                    Some(entry) => {
                        entry.used = Instant::now();
                        Ok(Arc::clone(&entry.watcher))
                    }
                    None => {
                        if state.watched.len() >= MAX_WATCHED {
                            let oldest = state
                                .watched
                                .iter()
                                .min_by_key(|(_, w)| w.used)
                                .map(|(id, _)| *id);
                            if let Some(id) = oldest {
                                state.refs.forget_window(id);
                                dropped.extend(state.watched.remove(&id));
                            }
                        }
                        let watcher = Arc::new(watcher);
                        let stop = Arc::new(AtomicBool::new(false));
                        let spawned = std::thread::Builder::new()
                            .name("deskhawk-picture".into())
                            .spawn({
                                let (surfaces, watcher, stop) =
                                    (Arc::clone(self), Arc::clone(&watcher), Arc::clone(&stop));
                                move || pump(surfaces, window, watcher, stop)
                            });
                        match spawned {
                            Err(e) => {
                                Err(Error::os(format!("cannot start the picture thread: {e}")))
                            }
                            Ok(_) => {
                                state.failed.remove(&window);
                                state.watched.insert(
                                    window,
                                    Watched {
                                        watcher: Arc::clone(&watcher),
                                        stop,
                                        used: Instant::now(),
                                    },
                                );
                                Ok(watcher)
                            }
                        }
                    }
                },
            }
        };
        let watcher = end_evicted(placed, dropped)?;
        // A first read that takes longer than this is not an error: the
        // caller gets what is known so far, which may be nothing yet.
        let _ = watcher.wait_ready(FIRST_READ);
        Ok(watcher)
    }

    /// Put a batch of a watcher's changes into the timeline.
    fn report(&self, window: u64, watcher: &SurfaceWatcher, changes: &[SurfaceChange]) {
        let kinds = {
            let mut state = lock(&self.state);
            if !state.watched.contains_key(&window) {
                return;
            }
            if changes.len() > BURST {
                let (mut added, mut removed, mut changed) = (0, 0, 0);
                for change in changes {
                    match &change.kind {
                        SurfaceChangeKind::Added { .. } => added += 1,
                        SurfaceChangeKind::Removed { id, .. } => {
                            removed += 1;
                            state.refs.forget_item(window, *id);
                        }
                        _ => changed += 1,
                    }
                }
                vec![ChangeKind::Rebuilt {
                    added,
                    removed,
                    changed,
                }]
            } else {
                // Role and text of the items a change names only by id.
                let now: HashMap<u64, SurfaceItem> =
                    watcher.items().into_iter().map(|i| (i.id, i)).collect();
                let describe = |id: u64| {
                    now.get(&id)
                        .map(|i| (i.kind.as_str().to_string(), i.text.clone()))
                        .unwrap_or_else(|| ("image".to_string(), String::new()))
                };
                let mut kinds = Vec::with_capacity(changes.len());
                for change in changes {
                    kinds.push(match &change.kind {
                        SurfaceChangeKind::Added { item } => ChangeKind::ElementAdded {
                            element: element_of(
                                ref_string(state.refs.number(window, item.id)),
                                item,
                            ),
                        },
                        SurfaceChangeKind::Removed { id, kind, text } => {
                            let r = ref_string(state.refs.number(window, *id));
                            state.refs.forget_item(window, *id);
                            ChangeKind::ElementRemoved {
                                r,
                                role: kind.as_str().to_string(),
                                name: text.clone(),
                            }
                        }
                        SurfaceChangeKind::TextChanged { id, from, to } => {
                            ChangeKind::ElementChanged {
                                r: ref_string(state.refs.number(window, *id)),
                                role: "text".to_string(),
                                name: to.clone(),
                                field: "name".to_string(),
                                from: from.clone(),
                                to: to.clone(),
                            }
                        }
                        SurfaceChangeKind::ColorChanged { id, from, to } => {
                            let (role, name) = describe(*id);
                            ChangeKind::ElementChanged {
                                r: ref_string(state.refs.number(window, *id)),
                                role,
                                name,
                                field: "color".to_string(),
                                from: colors_text(from),
                                to: colors_text(to),
                            }
                        }
                        SurfaceChangeKind::Moved { id, from, to } => {
                            let (role, name) = describe(*id);
                            ChangeKind::ElementChanged {
                                r: ref_string(state.refs.number(window, *id)),
                                role,
                                name,
                                field: "rect".to_string(),
                                from: rect_text(from),
                                to: rect_text(to),
                            }
                        }
                    });
                }
                kinds
            }
        };
        self.timeline.push_all(window, kinds);
    }
}

/// End one watcher: its pump stops, and the capture ends when the last
/// holder lets go. Never called with the state locked.
fn end<W>(watched: Option<Watched<W>>) {
    if let Some(watched) = watched {
        watched.stop.store(true, Ordering::Relaxed);
    }
}

/// End the watchers that were evicted to make room for a new one, whether
/// or not the new one could start, then hand on how starting it went.
/// Never called with the state locked.
fn end_evicted<T, W>(placed: Result<T>, evicted: Vec<Watched<W>>) -> Result<T> {
    for watched in evicted {
        end(Some(watched));
    }
    placed
}

/// Carries one watcher's changes into the timeline until told to stop or
/// until the watcher ends by itself.
fn pump(surfaces: Arc<Surfaces>, window: u64, watcher: Arc<SurfaceWatcher>, stop: Arc<AtomicBool>) {
    // What the first read finds is the starting point, not a change.
    while !stop.load(Ordering::Relaxed)
        && watcher.status().is_ok()
        && watcher.wait_ready(PUMP_SLICE).is_err()
    {}
    let mut since = watcher.seq();
    while !stop.load(Ordering::Relaxed) {
        let changes = watcher.wait_changes(since, PUMP_SLICE);
        if let Some(last) = changes.last() {
            since = last.seq;
            surfaces.report(window, &watcher, &changes);
        }
        if watcher.status().is_err() {
            break;
        }
    }
    if !stop.load(Ordering::Relaxed) {
        // The watcher ended by itself: its window closed.
        surfaces.forget(window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_capture::ItemKind;
    use deskhawk_core::ColorShare;

    fn share(hex: &str, name: &str) -> ColorShare {
        ColorShare {
            hex: hex.to_string(),
            name: name.to_string(),
            share: 0.5,
        }
    }

    #[test]
    fn picture_refs_are_p_and_a_number() {
        assert_eq!(parse_ref("p12"), Some(12));
        assert!(is_ref("p1"));
        for bad in [
            "p",
            "p0",
            "e12",
            "p-1",
            "p1x",
            "P3",
            "p 3",
            "",
            "p1234567890123456789",
        ] {
            assert!(!is_ref(bad), "{bad:?} must not be a picture ref");
        }
    }

    #[test]
    fn a_number_stays_with_its_item_and_is_never_reused() {
        let mut refs = RefTable::default();
        let a = refs.number(7, 0);
        let b = refs.number(7, 1);
        assert_eq!((a, b), (1, 2));
        assert_eq!(refs.number(7, 0), a);
        // The same item id in another window is another item.
        assert_eq!(refs.number(8, 0), 3);
        refs.forget_item(7, 0);
        assert_eq!(refs.number(7, 0), 4);
        refs.forget_window(7);
        assert!(refs.by_number.values().all(|target| target.0 == 8));
        assert_eq!(refs.number(7, 1), 5);
    }

    #[test]
    fn an_item_becomes_an_element_that_can_be_clicked() {
        let item = SurfaceItem {
            id: 4,
            kind: ItemKind::Text,
            rect: Rect::new(10, 20, 80, 16),
            text: "Start".to_string(),
            colors: Colors {
                fill: share("#000000", "black"),
                ink: Some(share("#FFFFFF", "white")),
            },
        };
        let e = element_of("p9".to_string(), &item);
        assert_eq!(
            (e.r.as_str(), e.role.as_str(), e.name.as_str()),
            ("p9", "text", "Start")
        );
        assert_eq!(e.rect, Rect::new(10, 20, 80, 16));
        assert_eq!(e.states, vec!["pixels".to_string()]);
        assert_eq!(e.actions, vec!["click".to_string()]);
        assert!(!e.password && e.value.is_none());
    }

    #[test]
    fn evicted_watchers_end_also_when_the_new_one_cannot_start() {
        let flags: Vec<Arc<AtomicBool>> =
            (0..2).map(|_| Arc::new(AtomicBool::new(false))).collect();
        let evicted = |flags: &[Arc<AtomicBool>]| -> Vec<Watched<()>> {
            flags
                .iter()
                .map(|stop| Watched {
                    watcher: Arc::new(()),
                    stop: Arc::clone(stop),
                    used: Instant::now(),
                })
                .collect()
        };
        let failed: Result<u8> = end_evicted(
            Err(Error::os("cannot start the picture thread")),
            evicted(&flags),
        );
        assert_eq!(
            failed.err().map(|e| e.code),
            Some(deskhawk_core::ErrorCode::Os)
        );
        assert!(
            flags.iter().all(|f| f.load(Ordering::Relaxed)),
            "every evicted watcher is told to stop"
        );

        let fresh: Vec<Arc<AtomicBool>> =
            (0..2).map(|_| Arc::new(AtomicBool::new(false))).collect();
        assert_eq!(end_evicted(Ok(5u8), evicted(&fresh)).ok(), Some(5));
        assert!(fresh.iter().all(|f| f.load(Ordering::Relaxed)));
    }

    #[test]
    fn colours_read_as_one_short_text() {
        let both = Colors {
            fill: share("#1A73E8", "blue"),
            ink: Some(share("#FFFFFF", "white")),
        };
        assert_eq!(colors_text(&both), "#1A73E8 blue with #FFFFFF white");
        let one = Colors {
            fill: share("#202020", "dark grey"),
            ink: None,
        };
        assert_eq!(colors_text(&one), "#202020 dark grey");
    }
}
