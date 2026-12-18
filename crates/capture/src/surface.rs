//! A surface model: the text and the pictures of one window, kept current
//! from its live picture.
//!
//! [`SurfaceWatcher`] follows a capture session, confirms changes with tile
//! hashes, waits for the picture to settle, reads text in the changed
//! regions only, and keeps a list of [`SurfaceItem`]s whose ids stay the
//! same while an item stays in place. [`SurfaceWatcher::changes`] is what
//! the engine turns into timeline entries.
//!
//! While nothing changes the watcher sleeps: it hashes nothing and reads
//! nothing. The one exception is the sweep that follows a frame whose
//! changes came from the system's hint alone (see [`crate::tiles`]).

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use deskhawk_core::{ColorShare, Error, ErrorCode, Rect, Result};

use crate::frame::{Area, Frame};
use crate::ocr::{Recogniser, TextLine};
use crate::regions::{colors_in, segment_area, Colors, RegionKind};
use crate::session::{CaptureSession, Stopper};
use crate::tiles::{ChangeDetector, Detection};
use crate::win;

/// How long the picture must stay unchanged before it is read.
const SETTLE: Duration = Duration::from_millis(60);
/// Longest a picture that never settles is left unread.
const MAX_SETTLE: Duration = Duration::from_millis(500);
/// How long the watcher sleeps at a time while nothing happens.
const IDLE: Duration = Duration::from_secs(2);
/// Changes kept for [`SurfaceWatcher::changes`].
const KEPT_CHANGES: usize = 4096;
/// Changed rectangles this close are read as one region, in pixels.
const JOIN_GAP: u32 = 8;
/// More changed regions than this in one pass are read as one.
const MAX_REGIONS_PER_PASS: usize = 12;
/// An item whose corner moved by more than this many pixels has moved.
const MOVE_TOLERANCE: u32 = 4;
/// Colours further apart than this in any channel are different colours.
const COLOR_TOLERANCE: i32 = 24;
/// A picture or an unread mark smaller than this on either side is not an
/// item: the corner of a border, a stray edge.
const MIN_IMAGE_SIDE: u32 = 16;
/// Regions are read on the 8-pixel grid the segmenter judges cells on, so
/// a region read again is split the same way as before.
const GRID: u32 = 8;

/// What an item of a surface is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    /// Text the recogniser read.
    Text,
    /// A picture, or marks the recogniser could not read (an icon, a glyph).
    Image,
}

impl ItemKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ItemKind::Text => "text",
            ItemKind::Image => "image",
        }
    }
}

/// One thing on a surface.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceItem {
    /// Stays the same while the item stays in place.
    pub id: u64,
    pub kind: ItemKind,
    /// Screen rectangle.
    pub rect: Rect,
    /// The text read, empty for an image.
    pub text: String,
    pub colors: Colors,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SurfaceChangeKind {
    Added {
        item: SurfaceItem,
    },
    Removed {
        id: u64,
        kind: ItemKind,
        text: String,
    },
    TextChanged {
        id: u64,
        from: String,
        to: String,
    },
    ColorChanged {
        id: u64,
        from: Colors,
        to: Colors,
    },
    Moved {
        id: u64,
        from: Rect,
        to: Rect,
    },
}

/// One change of a surface.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceChange {
    /// Position among the watcher's changes. Starts at 1 and only grows.
    pub seq: u64,
    /// Milliseconds since the watcher started.
    pub t_ms: u64,
    pub kind: SurfaceChangeKind,
}

/// Counts of a watcher's work, to check that an idle surface costs nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WatchStats {
    /// Frames taken from the session.
    pub frames: u64,
    /// Tiles hashed.
    pub tiles_hashed: u64,
    /// Sweeps run after the timer, without a new frame.
    pub timed_sweeps: u64,
    /// Changed tiles a sweep found that the system's hint had left out.
    pub missed_by_hint: u64,
    /// Passes in which changed regions were read.
    pub passes: u64,
    /// Regions read in those passes.
    pub regions_read: u64,
}

/// An item as the watcher holds it: its rectangle is counted from the
/// frame's top-left, so a window that moves on screen keeps its items.
#[derive(Clone, Debug)]
struct Held {
    id: u64,
    kind: ItemKind,
    area: Area,
    text: String,
    colors: Colors,
}

/// Something found in a region that was just read.
struct Found {
    kind: ItemKind,
    area: Area,
    text: String,
    colors: Colors,
}

struct State {
    items: Vec<Held>,
    /// Size of the frame the items were read from.
    size: (u32, u32),
    changes: VecDeque<SurfaceChange>,
    seq: u64,
    next_id: u64,
    ready: bool,
    end: Option<Error>,
    stats: WatchStats,
}

struct Shared {
    hwnd: u64,
    state: Mutex<State>,
    changed: Condvar,
    started: Instant,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn to_screen(area: Area, origin: (i32, i32)) -> Rect {
    Rect::new(
        origin.0.saturating_add(area.x as i32),
        origin.1.saturating_add(area.y as i32),
        area.w as i32,
        area.h as i32,
    )
}

fn rgb_of(color: &ColorShare) -> [i32; 3] {
    let value = u32::from_str_radix(color.hex.trim_start_matches('#'), 16).unwrap_or(0);
    [
        (value >> 16) as i32 & 0xFF,
        (value >> 8) as i32 & 0xFF,
        value as i32 & 0xFF,
    ]
}

fn color_differs(a: &ColorShare, b: &ColorShare) -> bool {
    let (a, b) = (rgb_of(a), rgb_of(b));
    (0..3).any(|i| (a[i] - b[i]).abs() > COLOR_TOLERANCE)
}

fn colors_differ(a: &Colors, b: &Colors) -> bool {
    color_differs(&a.fill, &b.fill)
        || match (&a.ink, &b.ink) {
            (Some(x), Some(y)) => color_differs(x, y),
            (None, None) => false,
            _ => true,
        }
}

/// Join areas that touch or lie within [`JOIN_GAP`] of each other.
fn join(mut areas: Vec<Area>, width: u32, height: u32) -> Vec<Area> {
    loop {
        let mut joined = false;
        let mut out: Vec<Area> = Vec::with_capacity(areas.len());
        for area in areas {
            match out
                .iter_mut()
                .find(|o| o.grown(JOIN_GAP, width, height).intersects(&area))
            {
                Some(o) => {
                    *o = o.union(&area);
                    joined = true;
                }
                None => out.push(area),
            }
        }
        areas = out;
        if !joined {
            return areas;
        }
    }
}

/// Grow an area outward to the segmenter's grid, inside the frame.
fn on_grid(area: Area, width: u32, height: u32) -> Area {
    let x = area.x / GRID * GRID;
    let y = area.y / GRID * GRID;
    let right = area.right().div_ceil(GRID).saturating_mul(GRID).min(width);
    let bottom = area
        .bottom()
        .div_ceil(GRID)
        .saturating_mul(GRID)
        .min(height);
    Area::new(x, y, right - x, bottom - y)
}

/// The regions to read for a set of changed areas: joined, grown to hold
/// every item they touch, and put on the grid.
fn regions_to_read(changed: Vec<Area>, items: &[Held], width: u32, height: u32) -> Vec<Area> {
    let full = Area::new(0, 0, width, height);
    let mut regions: Vec<Area> = join(
        changed
            .into_iter()
            .map(|a| a.intersection(&full))
            .filter(|a| !a.is_empty())
            .collect(),
        width,
        height,
    );
    if regions.len() > MAX_REGIONS_PER_PASS {
        regions = vec![regions.iter().fold(Area::default(), |all, a| all.union(a))];
    }
    loop {
        let before = regions.clone();
        for region in regions.iter_mut() {
            // An item cut by the region would be read in part: take all of it.
            loop {
                let grown = items
                    .iter()
                    .filter(|i| i.area.intersects(region))
                    .fold(*region, |all, i| all.union(&i.area))
                    .intersection(&full);
                let grown = on_grid(grown, width, height);
                if grown == *region {
                    break;
                }
                *region = grown;
            }
        }
        regions = join(regions, width, height);
        if regions == before {
            return regions;
        }
    }
}

/// Whether a block without text is worth an item. Small scraps are not,
/// and neither is a block in a corner of the frame: a window's rounded
/// corner shows what is not the window.
fn worth_an_item(area: &Area, width: u32, height: u32) -> bool {
    let in_corner =
        (area.x == 0 || area.right() >= width) && (area.y == 0 || area.bottom() >= height);
    area.w.min(area.h) >= MIN_IMAGE_SIDE && !in_corner
}

/// How much of the smaller of two areas the other covers, 0 to 1.
fn overlap(a: &Area, b: &Area) -> f32 {
    let smaller = a.pixels().min(b.pixels());
    if smaller == 0 {
        return 0.0;
    }
    a.intersection(b).pixels() as f32 / smaller as f32
}

/// Read one region of the frame: its text lines, its pictures, and the
/// marks the recogniser could not read.
fn read_region(
    frame: &Frame,
    region: Area,
    key: Option<u64>,
    ocr: Option<&Recogniser>,
) -> Vec<Found> {
    let lines: Vec<TextLine> = match ocr {
        Some(ocr) => ocr.recognise_area(frame, region, key).unwrap_or_else(|e| {
            crate::debug(|| format!("a region could not be read: {e}"));
            Vec::new()
        }),
        None => Vec::new(),
    };
    let mut found: Vec<Found> = Vec::new();
    for line in lines {
        let Some(area) = frame.area(line.rect) else {
            continue;
        };
        let Some(colors) = colors_in(&frame.bgra, frame.width, area) else {
            continue;
        };
        found.push(Found {
            kind: ItemKind::Text,
            area,
            text: line.text,
            colors,
        });
    }
    let texts: Vec<Area> = found.iter().map(|f| f.area).collect();
    for (area, kind, colors) in segment_area(&frame.bgra, frame.width, region) {
        let unread = match kind {
            RegionKind::Flat => continue,
            RegionKind::Image => true,
            // Marks the recogniser made no text of: an icon or a glyph.
            RegionKind::Text => !texts.iter().any(|t| t.intersects(&area)),
        };
        if unread && worth_an_item(&area, frame.width, frame.height) {
            found.push(Found {
                kind: ItemKind::Image,
                area,
                text: String::new(),
                colors,
            });
        }
    }
    found
}

impl Shared {
    fn push(&self, state: &mut State, kind: SurfaceChangeKind) {
        state.seq += 1;
        if state.changes.len() == KEPT_CHANGES {
            state.changes.pop_front();
        }
        let t_ms = self.started.elapsed().as_millis() as u64;
        state.changes.push_back(SurfaceChange {
            seq: state.seq,
            t_ms,
            kind,
        });
    }

    /// Replace the items of one region with what was just read there, and
    /// record what that changed.
    fn apply(&self, state: &mut State, region: Area, found: Vec<Found>, origin: (i32, i32)) {
        let old: Vec<usize> = state
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.area.intersects(&region))
            .map(|(index, _)| index)
            .collect();

        // Pair old items with found ones: same kind, mostly the same place.
        // Equal text first, then the larger overlap.
        let mut pairs: Vec<(bool, f32, usize, usize)> = Vec::new();
        for &o in &old {
            for (n, new) in found.iter().enumerate() {
                let held = &state.items[o];
                if held.kind != new.kind {
                    continue;
                }
                let share = overlap(&held.area, &new.area);
                if share >= 0.5 {
                    pairs.push((held.text == new.text, share, o, n));
                }
            }
        }
        pairs.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.total_cmp(&a.1))
                .then(a.2.cmp(&b.2))
                .then(a.3.cmp(&b.3))
        });
        let mut match_of_new: Vec<Option<usize>> = vec![None; found.len()];
        let mut old_taken: Vec<usize> = Vec::new();
        for (_, _, o, n) in pairs {
            if match_of_new[n].is_none() && !old_taken.contains(&o) {
                match_of_new[n] = Some(o);
                old_taken.push(o);
            }
        }
        // Text that is gone from one place and new in another has moved.
        for (n, new) in found.iter().enumerate() {
            if match_of_new[n].is_some() || new.kind != ItemKind::Text || new.text.is_empty() {
                continue;
            }
            let same: Vec<usize> = old
                .iter()
                .copied()
                .filter(|o| {
                    !old_taken.contains(o)
                        && state.items[*o].kind == ItemKind::Text
                        && state.items[*o].text == new.text
                })
                .collect();
            if let [only] = same[..] {
                match_of_new[n] = Some(only);
                old_taken.push(only);
            }
        }

        let mut kinds: Vec<SurfaceChangeKind> = Vec::new();
        let mut added: Vec<Held> = Vec::new();
        for (new, matched) in found.into_iter().zip(match_of_new) {
            match matched {
                Some(o) => {
                    let held = &mut state.items[o];
                    if held.text != new.text {
                        kinds.push(SurfaceChangeKind::TextChanged {
                            id: held.id,
                            from: std::mem::take(&mut held.text),
                            to: new.text.clone(),
                        });
                        held.text = new.text;
                    }
                    if held.area.x.abs_diff(new.area.x) > MOVE_TOLERANCE
                        || held.area.y.abs_diff(new.area.y) > MOVE_TOLERANCE
                    {
                        kinds.push(SurfaceChangeKind::Moved {
                            id: held.id,
                            from: to_screen(held.area, origin),
                            to: to_screen(new.area, origin),
                        });
                    }
                    held.area = new.area;
                    if colors_differ(&held.colors, &new.colors) {
                        kinds.push(SurfaceChangeKind::ColorChanged {
                            id: held.id,
                            from: held.colors.clone(),
                            to: new.colors.clone(),
                        });
                    }
                    held.colors = new.colors;
                }
                None => {
                    state.next_id += 1;
                    let held = Held {
                        id: state.next_id,
                        kind: new.kind,
                        area: new.area,
                        text: new.text,
                        colors: new.colors,
                    };
                    kinds.push(SurfaceChangeKind::Added {
                        item: SurfaceItem {
                            id: held.id,
                            kind: held.kind,
                            rect: to_screen(held.area, origin),
                            text: held.text.clone(),
                            colors: held.colors.clone(),
                        },
                    });
                    added.push(held);
                }
            }
        }
        let mut gone: Vec<usize> = old.into_iter().filter(|o| !old_taken.contains(o)).collect();
        gone.sort_unstable_by(|a, b| b.cmp(a));
        for o in gone {
            let held = state.items.remove(o);
            kinds.push(SurfaceChangeKind::Removed {
                id: held.id,
                kind: held.kind,
                text: held.text,
            });
        }
        state.items.extend(added);
        state.items.sort_by_key(|i| (i.area.y, i.area.x, i.id));
        for kind in kinds {
            self.push(state, kind);
        }
    }

    fn end(&self, error: Error) {
        let mut state = lock(&self.state);
        if state.end.is_none() {
            state.end = Some(error);
        }
        drop(state);
        self.changed.notify_all();
    }
}

/// The watcher's own thread.
fn run(session: CaptureSession, shared: Arc<Shared>, ocr: Option<Arc<Recogniser>>) {
    let mut detector = ChangeDetector::new();
    let mut current: Option<Arc<Frame>> = None;
    let mut last_seq = 0u64;
    let mut pending: Vec<Area> = Vec::new();
    // When the first and the latest of the pending changes were confirmed.
    let mut pending_since: Option<(Instant, Instant)> = None;

    loop {
        let now = Instant::now();
        let now_ms = shared.started.elapsed().as_millis() as u64;

        // The picture has settled, or has been restless for too long: read it.
        let settle_left = pending_since.map(|(first, latest)| {
            SETTLE
                .saturating_sub(now - latest)
                .min(MAX_SETTLE.saturating_sub(now - first))
        });
        if settle_left.is_some_and(|left| left.is_zero()) {
            if let Some(frame) = &current {
                read_changes(
                    &shared,
                    frame,
                    &detector,
                    std::mem::take(&mut pending),
                    ocr.as_deref(),
                );
            }
            pending.clear();
            pending_since = None;
            continue;
        }

        let sweep_left = detector.sweep_due_in(now_ms).map(Duration::from_millis);
        let wait = [settle_left, sweep_left]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(IDLE);
        let taken = session.next(last_seq, wait);
        let now_ms = shared.started.elapsed().as_millis() as u64;
        let detection: Detection = match taken {
            Ok(frame) => {
                let hint = if frame.dirty_from_system {
                    session.dirty_since(last_seq)
                } else {
                    None
                };
                last_seq = frame.seq;
                let found = detector.feed(
                    &frame.bgra,
                    frame.width,
                    frame.height,
                    hint.as_deref(),
                    now_ms,
                );
                current = Some(frame);
                lock(&shared.state).stats.frames += 1;
                match found {
                    Ok(found) => found,
                    Err(e) => {
                        shared.end(e);
                        return;
                    }
                }
            }
            Err(e) if e.code == ErrorCode::Timeout => {
                // No new frame. If the latest one was hashed in part only, finish it now.
                let (Some(frame), Some(0)) = (&current, detector.sweep_due_in(now_ms)) else {
                    continue;
                };
                match detector.sweep(&frame.bgra, frame.width, frame.height, now_ms) {
                    Ok(found) => {
                        lock(&shared.state).stats.timed_sweeps += 1;
                        found
                    }
                    Err(e) => {
                        shared.end(e);
                        return;
                    }
                }
            }
            Err(e) => {
                shared.end(e);
                return;
            }
        };

        {
            let mut state = lock(&shared.state);
            state.stats.tiles_hashed += detection.tiles_hashed as u64;
            state.stats.missed_by_hint += detection.missed_by_hint as u64;
        }
        if !detection.changed.is_empty() {
            pending.extend(detection.changed);
            let at = Instant::now();
            pending_since = Some((pending_since.map_or(at, |(first, _)| first), at));
        }
    }
}

/// Read the changed regions of a settled frame and bring the items up to date.
fn read_changes(
    shared: &Shared,
    frame: &Frame,
    detector: &ChangeDetector,
    changed: Vec<Area>,
    ocr: Option<&Recogniser>,
) {
    let origin = (frame.x, frame.y);
    let (items, resized) = {
        let state = lock(&shared.state);
        (
            state.items.clone(),
            state.size != (frame.width, frame.height),
        )
    };
    // After a change of size everything is read again.
    let changed = if resized { vec![frame.full()] } else { changed };
    let regions = regions_to_read(changed, &items, frame.width, frame.height);
    let read: Vec<(Area, Vec<Found>)> = regions
        .iter()
        .map(|region| {
            (
                *region,
                read_region(frame, *region, detector.grid().key(*region), ocr),
            )
        })
        .collect();

    let mut state = lock(&shared.state);
    if resized {
        // Items that now lie outside the frame are gone.
        let full = frame.full();
        let (kept, gone): (Vec<Held>, Vec<Held>) = std::mem::take(&mut state.items)
            .into_iter()
            .partition(|i| i.area.intersects(&full));
        state.items = kept;
        for held in gone {
            shared.push(
                &mut state,
                SurfaceChangeKind::Removed {
                    id: held.id,
                    kind: held.kind,
                    text: held.text,
                },
            );
        }
        state.size = (frame.width, frame.height);
    }
    state.stats.passes += 1;
    state.stats.regions_read += read.len() as u64;
    for (region, found) in read {
        shared.apply(&mut state, region, found, origin);
    }
    state.ready = true;
    drop(state);
    shared.changed.notify_all();
}

/// Follows one window and keeps a current list of what its picture shows.
/// Dropping it stops the capture and the watcher's thread.
pub struct SurfaceWatcher {
    shared: Arc<Shared>,
    stopper: Stopper,
    thread: Option<JoinHandle<()>>,
    text: Result<()>,
}

impl SurfaceWatcher {
    /// Start watching a window. `hwnd` is the window handle as an integer.
    ///
    /// Without a recogniser language the watcher still runs and reports
    /// pictures; [`SurfaceWatcher::text_available`] says what is missing.
    pub fn start(hwnd: u64) -> Result<SurfaceWatcher> {
        let session = CaptureSession::for_window(hwnd)?;
        let (ocr, text) = match crate::ocr::shared() {
            Ok(ocr) => (Some(ocr), Ok(())),
            Err(e) => (None, Err(e)),
        };
        let stopper = session.stopper();
        let shared = Arc::new(Shared {
            hwnd,
            state: Mutex::new(State {
                items: Vec::new(),
                size: (0, 0),
                changes: VecDeque::new(),
                seq: 0,
                next_id: 0,
                ready: false,
                end: None,
                stats: WatchStats::default(),
            }),
            changed: Condvar::new(),
            started: Instant::now(),
        });
        let for_thread = shared.clone();
        let thread = std::thread::Builder::new()
            .name("deskhawk-surface".to_string())
            .spawn(move || run(session, for_thread, ocr))
            .map_err(|e| Error::os(format!("the watcher thread could not start: {e}")))?;
        Ok(SurfaceWatcher {
            shared,
            stopper,
            thread: Some(thread),
            text,
        })
    }

    /// `Ok` when text is recognised; otherwise why not, naming the Windows
    /// setting that adds a recogniser language.
    pub fn text_available(&self) -> Result<()> {
        self.text.clone()
    }

    /// Block until the window has been read once, or `timeout` passes.
    pub fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.shared.state);
        loop {
            if state.ready {
                return Ok(());
            }
            if let Some(end) = &state.end {
                return Err(end.clone());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::timeout("the window was not read in time"));
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|poisoned| poisoned.into_inner().0);
        }
    }

    /// What the window shows now, top to bottom. Rectangles are in screen
    /// coordinates for where the window is at this moment.
    pub fn items(&self) -> Vec<SurfaceItem> {
        let state = lock(&self.shared.state);
        let origin = win::window_origin(self.shared.hwnd, state.size.0, state.size.1);
        state
            .items
            .iter()
            .map(|i| SurfaceItem {
                id: i.id,
                kind: i.kind,
                rect: to_screen(i.area, origin),
                text: i.text.clone(),
                colors: i.colors.clone(),
            })
            .collect()
    }

    /// Changes with `seq > since`, oldest first.
    pub fn changes(&self, since: u64) -> Vec<SurfaceChange> {
        lock(&self.shared.state)
            .changes
            .iter()
            .filter(|c| c.seq > since)
            .cloned()
            .collect()
    }

    /// Like [`SurfaceWatcher::changes`], waiting up to `timeout` for the
    /// first one. Empty when none came.
    pub fn wait_changes(&self, since: u64, timeout: Duration) -> Vec<SurfaceChange> {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.shared.state);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if state.seq > since || state.end.is_some() || left.is_zero() {
                return state
                    .changes
                    .iter()
                    .filter(|c| c.seq > since)
                    .cloned()
                    .collect();
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|poisoned| poisoned.into_inner().0);
        }
    }

    /// The latest change position; pass it as the next `since`.
    pub fn seq(&self) -> u64 {
        lock(&self.shared.state).seq
    }

    /// `Ok` while the window is followed, else why that stopped: the
    /// window closed, or the graphics device was lost for good.
    pub fn status(&self) -> Result<()> {
        match &lock(&self.shared.state).end {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    pub fn stats(&self) -> WatchStats {
        lock(&self.shared.state).stats
    }
}

impl Drop for SurfaceWatcher {
    fn drop(&mut self) {
        self.stopper.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors(fill: &str, ink: Option<&str>) -> Colors {
        let share = |hex: &str| ColorShare {
            hex: hex.to_string(),
            name: String::new(),
            share: 0.5,
        };
        Colors {
            fill: share(fill),
            ink: ink.map(share),
        }
    }

    fn shared() -> Shared {
        Shared {
            hwnd: 0,
            state: Mutex::new(State {
                items: Vec::new(),
                size: (800, 600),
                changes: VecDeque::new(),
                seq: 0,
                next_id: 0,
                ready: false,
                end: None,
                stats: WatchStats::default(),
            }),
            changed: Condvar::new(),
            started: Instant::now(),
        }
    }

    fn text(area: Area, text: &str) -> Found {
        Found {
            kind: ItemKind::Text,
            area,
            text: text.to_string(),
            colors: colors("#F0F0F0", Some("#000000")),
        }
    }

    fn image(area: Area) -> Found {
        Found {
            kind: ItemKind::Image,
            area,
            text: String::new(),
            colors: colors("#336699", Some("#FFCC00")),
        }
    }

    fn kinds(shared: &Shared, since: u64) -> Vec<SurfaceChangeKind> {
        lock(&shared.state)
            .changes
            .iter()
            .filter(|c| c.seq > since)
            .map(|c| c.kind.clone())
            .collect()
    }

    const FULL: Area = Area {
        x: 0,
        y: 0,
        w: 800,
        h: 600,
    };
    const ORIGIN: (i32, i32) = (100, 50);

    #[test]
    fn the_first_reading_adds_every_item_with_screen_rectangles() {
        let s = shared();
        let mut state = lock(&s.state);
        s.apply(
            &mut state,
            FULL,
            vec![
                text(Area::new(200, 80, 66, 13), "Count: 0"),
                image(Area::new(16, 16, 48, 48)),
            ],
            ORIGIN,
        );
        assert_eq!(state.items.len(), 2);
        // Top to bottom.
        assert_eq!(
            (state.items[0].kind, state.items[1].kind),
            (ItemKind::Image, ItemKind::Text)
        );
        drop(state);
        let changes = kinds(&s, 0);
        assert_eq!(changes.len(), 2);
        match &changes[0] {
            SurfaceChangeKind::Added { item } => {
                assert_eq!(
                    (item.id, item.kind, item.text.as_str()),
                    (1, ItemKind::Text, "Count: 0")
                );
                assert_eq!(item.rect, Rect::new(300, 130, 66, 13));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn new_text_in_the_same_place_is_one_text_change_and_keeps_the_id() {
        let s = shared();
        let mut state = lock(&s.state);
        s.apply(
            &mut state,
            FULL,
            vec![
                text(Area::new(200, 80, 66, 13), "Count: 0"),
                text(Area::new(80, 80, 33, 14), "Add"),
            ],
            ORIGIN,
        );
        let before = state.seq;
        // The region around the counter is read again; the width differs by a pixel.
        s.apply(
            &mut state,
            Area::new(200, 64, 88, 64),
            vec![text(Area::new(201, 80, 67, 14), "Count: 1")],
            ORIGIN,
        );
        assert_eq!(state.items.len(), 2);
        let counter = state.items.iter().find(|i| i.text == "Count: 1").unwrap();
        assert_eq!(counter.id, 1);
        assert_eq!(counter.area, Area::new(201, 80, 67, 14));
        drop(state);
        assert_eq!(
            kinds(&s, before),
            vec![SurfaceChangeKind::TextChanged {
                id: 1,
                from: "Count: 0".into(),
                to: "Count: 1".into()
            }]
        );
    }

    #[test]
    fn the_same_reading_again_changes_nothing() {
        let s = shared();
        let mut state = lock(&s.state);
        s.apply(
            &mut state,
            FULL,
            vec![
                text(Area::new(200, 80, 66, 13), "Count: 0"),
                image(Area::new(16, 16, 48, 48)),
            ],
            ORIGIN,
        );
        let before = state.seq;
        s.apply(
            &mut state,
            FULL,
            vec![
                image(Area::new(16, 16, 48, 48)),
                text(Area::new(201, 81, 65, 12), "Count: 0"),
            ],
            ORIGIN,
        );
        assert_eq!(state.seq, before);
        assert_eq!(
            state.items.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![2, 1]
        );
    }

    #[test]
    fn items_outside_the_region_read_are_left_alone() {
        let s = shared();
        let mut state = lock(&s.state);
        s.apply(
            &mut state,
            FULL,
            vec![
                text(Area::new(200, 80, 66, 13), "Count: 0"),
                text(Area::new(80, 300, 40, 14), "Name:"),
            ],
            ORIGIN,
        );
        let before = state.seq;
        // Nothing is found where the counter was; the label further down is not in the region.
        s.apply(&mut state, Area::new(192, 64, 96, 64), Vec::new(), ORIGIN);
        assert_eq!(state.items.len(), 1);
        assert_eq!(state.items[0].text, "Name:");
        drop(state);
        assert_eq!(
            kinds(&s, before),
            vec![SurfaceChangeKind::Removed {
                id: 1,
                kind: ItemKind::Text,
                text: "Count: 0".into()
            }]
        );
    }

    #[test]
    fn text_that_shows_up_elsewhere_has_moved() {
        let s = shared();
        let mut state = lock(&s.state);
        s.apply(
            &mut state,
            FULL,
            vec![
                text(Area::new(200, 80, 66, 13), "Alpha"),
                text(Area::new(200, 110, 66, 13), "Beta"),
            ],
            ORIGIN,
        );
        let before = state.seq;
        // The list scrolled: both lines sit 60 pixels lower.
        s.apply(
            &mut state,
            FULL,
            vec![
                text(Area::new(200, 140, 66, 13), "Alpha"),
                text(Area::new(200, 170, 66, 13), "Beta"),
            ],
            ORIGIN,
        );
        assert_eq!(
            state
                .items
                .iter()
                .map(|i| (i.id, i.area.y))
                .collect::<Vec<_>>(),
            vec![(1, 140), (2, 170)]
        );
        drop(state);
        assert_eq!(
            kinds(&s, before),
            vec![
                SurfaceChangeKind::Moved {
                    id: 1,
                    from: Rect::new(300, 130, 66, 13),
                    to: Rect::new(300, 190, 66, 13)
                },
                SurfaceChangeKind::Moved {
                    id: 2,
                    from: Rect::new(300, 160, 66, 13),
                    to: Rect::new(300, 220, 66, 13)
                },
            ]
        );
    }

    #[test]
    fn a_new_colour_in_the_same_place_is_a_colour_change() {
        let s = shared();
        let mut state = lock(&s.state);
        s.apply(
            &mut state,
            FULL,
            vec![text(Area::new(200, 80, 66, 13), "Save")],
            ORIGIN,
        );
        let before = state.seq;
        let mut lit = text(Area::new(200, 80, 66, 13), "Save");
        lit.colors = colors("#0078D7", Some("#FFFFFF"));
        s.apply(&mut state, FULL, vec![lit], ORIGIN);
        // A shade that differs by a few levels is the same colour.
        let mut shade = text(Area::new(200, 80, 66, 13), "Save");
        shade.colors = colors("#0A80D0", Some("#FAFAFA"));
        s.apply(&mut state, FULL, vec![shade], ORIGIN);
        drop(state);
        assert_eq!(
            kinds(&s, before),
            vec![SurfaceChangeKind::ColorChanged {
                id: 1,
                from: colors("#F0F0F0", Some("#000000")),
                to: colors("#0078D7", Some("#FFFFFF"))
            }]
        );
    }

    #[test]
    fn a_picture_and_text_in_one_place_are_not_confused() {
        let s = shared();
        let mut state = lock(&s.state);
        s.apply(
            &mut state,
            FULL,
            vec![image(Area::new(16, 16, 48, 48))],
            ORIGIN,
        );
        let before = state.seq;
        s.apply(
            &mut state,
            FULL,
            vec![text(Area::new(16, 16, 48, 48), "OK")],
            ORIGIN,
        );
        drop(state);
        let changes = kinds(&s, before);
        assert_eq!(changes.len(), 2);
        assert!(
            matches!(&changes[0], SurfaceChangeKind::Added { item } if item.kind == ItemKind::Text && item.id == 2)
        );
        assert_eq!(
            changes[1],
            SurfaceChangeKind::Removed {
                id: 1,
                kind: ItemKind::Image,
                text: String::new()
            }
        );
    }

    #[test]
    fn changed_areas_close_together_are_read_as_one_region() {
        let near = vec![
            Area::new(64, 64, 32, 32),
            Area::new(100, 64, 32, 32),
            Area::new(400, 400, 32, 32),
        ];
        assert_eq!(
            join(near, 800, 600),
            vec![Area::new(64, 64, 68, 32), Area::new(400, 400, 32, 32)]
        );
        // A chain joins end to end.
        let chain = vec![
            Area::new(0, 0, 10, 10),
            Area::new(30, 0, 10, 10),
            Area::new(15, 0, 10, 10),
        ];
        assert_eq!(join(chain, 800, 600), vec![Area::new(0, 0, 40, 10)]);
    }

    #[test]
    fn a_region_grows_to_hold_the_items_it_touches() {
        let held = |id, area, text: &str| Held {
            id,
            kind: ItemKind::Text,
            area,
            text: text.to_string(),
            colors: colors("#FFFFFF", None),
        };
        let items = vec![
            held(1, Area::new(201, 85, 66, 13), "Count: 0"),
            held(2, Area::new(84, 83, 33, 14), "Add"),
            held(3, Area::new(270, 120, 200, 13), "below"),
        ];
        // The tiles around the digit changed.
        let regions = regions_to_read(vec![Area::new(256, 64, 32, 64)], &items, 800, 600);
        // The counter is taken whole, and so is the line the tiles also touch,
        // on the 8-pixel grid; the button's text is left out.
        assert_eq!(regions, vec![Area::new(200, 64, 272, 72)]);
        // With no items the changed area is read as it is.
        assert_eq!(
            regions_to_read(vec![Area::new(256, 64, 32, 64)], &[], 800, 600),
            vec![Area::new(256, 64, 32, 64)]
        );
        // Too many scattered changes are read as one region.
        let many: Vec<Area> = (0..20)
            .map(|i| Area::new(i * 40, (i % 5) * 100, 8, 8))
            .collect();
        assert_eq!(regions_to_read(many, &[], 800, 600).len(), 1);
    }

    #[test]
    fn scraps_and_window_corners_are_not_items() {
        // An icon, and a row of password dots.
        assert!(worth_an_item(&Area::new(40, 40, 16, 16), 800, 600));
        assert!(worth_an_item(&Area::new(128, 456, 104, 24), 800, 600));
        // The corner of a border.
        assert!(!worth_an_item(&Area::new(160, 64, 16, 8), 800, 600));
        assert!(!worth_an_item(&Area::new(160, 64, 8, 40), 800, 600));
        // The four rounded corners of the window.
        assert!(!worth_an_item(&Area::new(0, 0, 24, 16), 800, 600));
        assert!(!worth_an_item(&Area::new(776, 0, 24, 16), 800, 600));
        assert!(!worth_an_item(&Area::new(0, 584, 24, 16), 800, 600));
        assert!(!worth_an_item(&Area::new(776, 584, 24, 16), 800, 600));
        // A block at one edge only is an item.
        assert!(worth_an_item(&Area::new(0, 200, 24, 24), 800, 600));
    }

    #[test]
    fn colours_are_compared_with_a_tolerance() {
        assert!(!colors_differ(
            &colors("#F0F0F0", Some("#000000")),
            &colors("#E8E8E8", Some("#101010"))
        ));
        assert!(colors_differ(
            &colors("#F0F0F0", Some("#000000")),
            &colors("#D0D0D0", Some("#000000"))
        ));
        assert!(colors_differ(
            &colors("#F0F0F0", Some("#000000")),
            &colors("#F0F0F0", None)
        ));
        assert!(colors_differ(
            &colors("#F0F0F0", Some("#000000")),
            &colors("#F0F0F0", Some("#FF0000"))
        ));
    }
}
