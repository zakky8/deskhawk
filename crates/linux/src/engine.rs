//! The engine: the scene state, reads and commits, tracking, the refresher
//! and window-watcher threads, and the `see`, `wait`, `status` and `stop`
//! parts of the trait.
//!
//! This is the Windows backend's engine with the operating system taken
//! out: everything it needs from the system goes through `System`, so the
//! file holds no D-Bus and no X11 and its tests run on any machine.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::{
    Element, Error, ErrorCode, Query, Result, RunState, SeeOptions, Snapshot, Status, WaitResult,
    WaitUntil, WindowInfo, WindowSel, DEFAULT_SEE_MAX, MAX_WAIT_MS,
};
use deskhawk_scene::held::Turn;
use deskhawk_scene::scene::{self, RefState, Refs};
use deskhawk_scene::timeline::Timeline;

use crate::guard::GuardState;
use crate::signals::{Signals, Work};
use crate::system::{Handle, ReadOut, System, WindowEvent};
use crate::under::Under;
use crate::winlog::{self, WindowLog};
use crate::{debug, LinuxConfig};

/// Windows that get events and automatic re-reads. The least recently used
/// one is dropped when a ninth arrives.
pub(crate) const MAX_TRACKED: usize = 8;
/// Window models kept so their refs stay usable (tracked or not). Large
/// enough that one `find` over every window does not push out what it
/// just read.
const MODEL_CAP: usize = 64;
/// A tracked window read this recently, with no signal since, is served
/// from the model without asking the app again.
const FRESH: Duration = Duration::from_millis(100);
/// A window list this recent, with no window event since, is served again.
pub(crate) const LIST_FRESH: Duration = Duration::from_millis(100);
/// The same, for the many "is this window still there" checks.
const EXISTS_FRESH: Duration = Duration::from_millis(400);
/// The watcher lets a burst of window events land before it lists.
const LIST_DEBOUNCE: Duration = Duration::from_millis(20);

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The scene is replaced whole per window, so it stays consistent even
    // when a panic poisoned the lock.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ------------------------------------------------------------------ hub

/// What the engine and the system's event threads share: the timeline, the
/// dirty marks, the guard's state and the window list.
pub struct Hub {
    pub timeline: Arc<Timeline>,
    pub signals: Arc<Signals>,
    pub guard: Arc<GuardState>,
    wins: Mutex<Wins>,
    wake: Condvar,
}

#[derive(Default)]
struct Wins {
    log: WindowLog,
    list: Vec<WindowInfo>,
    at: Option<Instant>,
    /// A window event arrived since the list was fetched.
    dirty: bool,
    /// Counts window events, so a list fetched while one arrived is known
    /// to be possibly older than the event.
    events: u64,
    closed: bool,
}

impl Hub {
    pub fn new(pause_ms: u64, timeline_capacity: usize) -> Arc<Hub> {
        Arc::new(Hub {
            timeline: Arc::new(Timeline::new(timeline_capacity)),
            signals: Arc::new(Signals::new()),
            guard: Arc::new(GuardState::new(pause_ms)),
            wins: Mutex::new(Wins::default()),
            wake: Condvar::new(),
        })
    }

    /// Something changed inside this window: read it again soon. An event
    /// is only ever this signal; what changed is found by the read.
    pub fn mark(&self, window: u64) {
        self.signals.mark(window);
    }

    /// Windows opened, closed, moved or changed focus: list them again.
    pub fn windows_dirty(&self) {
        let mut w = lock(&self.wins);
        w.dirty = true;
        w.events += 1;
        drop(w);
        self.wake.notify_all();
    }

    /// A window event about a window the engine knows goes straight into
    /// the timeline; the list that follows fills in the rest.
    pub fn window_event(&self, window: u64, event: WindowEvent) {
        let mut w = lock(&self.wins);
        w.log.event(window, event, &self.timeline, &self.signals);
        w.dirty = true;
        w.events += 1;
        drop(w);
        self.wake.notify_all();
    }

    /// The last look before an action, for a thread that has no engine: not
    /// after a stop, and not while the person uses the mouse or keyboard,
    /// where that is seen (`guarded`).
    pub fn clear(&self, guarded: bool) -> Result<()> {
        if self.guard.stopped() {
            let reason = self.guard.stop_reason().unwrap_or_default();
            return Err(Error::new(ErrorCode::Stopped, format!("stopped: {reason}")));
        }
        if guarded && self.guard.paused() {
            return Err(Error::new(
                ErrorCode::Paused,
                "the person started using the mouse or keyboard",
            ));
        }
        Ok(())
    }

    fn close(&self) {
        lock(&self.wins).closed = true;
        self.wake.notify_all();
    }
}

// ---------------------------------------------------------------- scene

/// Everything known about one window from its latest read.
#[derive(Clone)]
pub(crate) struct WindowModel {
    pub generation: u64,
    /// Every element, in document order. Index 0 is the window itself.
    pub elements: Vec<Element>,
    /// The accessible object behind each entry of `elements`.
    pub handles: Vec<Handle>,
    /// Ref number to index in `elements`.
    pub index: HashMap<u64, usize>,
    pub truncated: bool,
    /// False when the read is a frame and bare panes only (see `scene::worth_using`).
    pub has_tree: bool,
    /// How long the read took, in milliseconds.
    pub read_ms: f64,
    pub read_at: Instant,
    pub last_used: u64,
}

#[derive(Default)]
pub(crate) struct Scene {
    pub refs: Refs,
    pub models: HashMap<u64, WindowModel>,
    /// Tracked windows, least recently used first.
    pub tracked: Vec<u64>,
    /// Windows whose menus a step has open: what their reads find does not
    /// enter the timeline.
    pub held: Vec<u64>,
    pub clock: u64,
}

/// What a read did to the model.
pub(crate) struct ReadSummary {
    pub read_ms: f64,
    /// Whether the read holds anything worth using (see `scene::worth_using`).
    pub has_tree: bool,
    /// Differences from the previous read (0 for a first read).
    pub changes: usize,
}

/// An element an action is about, taken out of the model.
pub(crate) struct RefTarget {
    pub window: u64,
    pub element: Element,
    pub handle: Handle,
}

pub(crate) struct Engine {
    pub cfg: LinuxConfig,
    pub sys: Arc<dyn System>,
    pub hub: Arc<Hub>,
    pub timeline: Arc<Timeline>,
    pub signals: Arc<Signals>,
    pub scene: Mutex<Scene>,
    /// The step that sends real input now has this.
    pub turn: Turn,
    /// One window list is fetched at a time.
    listing: Mutex<()>,
    /// Windows being read right now: one read of a window at a time.
    reading: Mutex<HashSet<u64>>,
    read_done: Condvar,
}

/// The threads that end when the desktop is dropped.
pub(crate) struct Threads {
    refresher_done: mpsc::Receiver<()>,
    watcher_done: mpsc::Receiver<()>,
}

/// Holds a window's read turn; gives it back when dropped.
struct ReadTurn<'a> {
    engine: &'a Engine,
    id: u64,
}

impl Drop for ReadTurn<'_> {
    fn drop(&mut self) {
        lock(&self.engine.reading).remove(&self.id);
        self.engine.read_done.notify_all();
    }
}

impl Engine {
    pub fn start(
        cfg: LinuxConfig,
        hub: Arc<Hub>,
        sys: Arc<dyn System>,
    ) -> Result<(Arc<Engine>, Threads)> {
        let engine = Arc::new(Engine {
            cfg,
            sys,
            timeline: Arc::clone(&hub.timeline),
            signals: Arc::clone(&hub.signals),
            hub,
            scene: Mutex::new(Scene::default()),
            turn: Turn::default(),
            listing: Mutex::new(()),
            reading: Mutex::new(HashSet::new()),
            read_done: Condvar::new(),
        });

        let spawn = |name: &str, run: fn(&Engine)| -> Result<mpsc::Receiver<()>> {
            let (done_tx, done_rx) = mpsc::channel::<()>();
            let for_thread = Arc::clone(&engine);
            std::thread::Builder::new()
                .name(name.into())
                .spawn(move || {
                    run(&for_thread);
                    drop(for_thread);
                    let _ = done_tx.send(());
                })
                .map_err(|e| Error::os(format!("cannot start the {name} thread: {e}")))?;
            Ok(done_rx)
        };
        let refresher_done = spawn("deskhawk-refresh", Engine::refresher)?;
        let watcher_done = match spawn("deskhawk-windows", Engine::watcher) {
            Ok(rx) => rx,
            Err(e) => {
                engine.signals.close();
                return Err(e);
            }
        };
        // The starting point of the window entries: what is open now.
        if let Err(e) = engine.windows(Duration::ZERO) {
            debug(|| format!("first window list failed: {:?}", e.code));
        }
        Ok((
            engine,
            Threads {
                refresher_done,
                watcher_done,
            },
        ))
    }

    /// End the threads. Called once, when the desktop is dropped.
    pub fn shutdown(&self, threads: Option<Threads>) {
        self.signals.close();
        self.hub.close();
        self.timeline.wake_all();
        if let Some(t) = threads {
            let _ = t.refresher_done.recv_timeout(Duration::from_secs(2));
            let _ = t.watcher_done.recv_timeout(Duration::from_secs(2));
        }
        self.sys.shutdown();
        let mut scene = lock(&self.scene);
        scene.tracked.clear();
        scene.models.clear();
    }

    fn read_deadline(&self) -> Duration {
        Duration::from_millis(self.cfg.read_deadline_ms.max(50))
    }

    // ------------------------------------------------------------- stopping

    pub fn stop(&self, reason: &str) {
        self.hub.guard.stop(reason);
    }

    /// `Some(reason)` once stopped.
    pub fn stopped(&self) -> Option<String> {
        let guard = &self.hub.guard;
        guard
            .stopped()
            .then(|| guard.stop_reason().unwrap_or_else(|| "stopped".to_string()))
    }

    /// Is the person using the mouse or keyboard right now? Always false
    /// where the system does not let the engine see that.
    pub fn paused(&self) -> bool {
        self.sys.caps().guard && self.hub.guard.paused()
    }

    pub fn status(&self) -> Status {
        let stopped = self.stopped();
        let caps = self.sys.caps();
        let mut capabilities: Vec<String> = ["see", "find", "act", "wait"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // A capability the session does not allow is left out, not faked.
        for (on, name) in [
            (caps.look, "look"),
            (true, "timeline"),
            (caps.events, "events"),
            (caps.guard, "guard"),
            (caps.stop_key, "stop_key"),
        ] {
            if on {
                capabilities.push(name.to_string());
            }
        }
        Status {
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: "linux".to_string(),
            state: if stopped.is_some() {
                RunState::Stopped
            } else if self.paused() {
                RunState::Paused
            } else {
                RunState::Ready
            },
            reason: stopped,
            capabilities,
            seq: self.timeline.seq(),
            tracked_windows: lock(&self.scene).tracked.len(),
        }
    }

    // -------------------------------------------------------------- windows

    /// The window list. A list no older than `max_age`, with no window
    /// event since it was fetched, is served again; otherwise the system is
    /// asked, and what differs from the list before enters the timeline.
    pub fn windows(&self, max_age: Duration) -> Result<Vec<WindowInfo>> {
        let cached = |w: &Wins| {
            (!w.dirty && w.at.is_some_and(|at| at.elapsed() <= max_age)).then(|| w.list.clone())
        };
        if let Some(list) = cached(&lock(&self.hub.wins)) {
            return Ok(list);
        }
        let _turn = lock(&self.listing);
        // Whoever held the turn may just have fetched what this caller needs.
        if let Some(list) = cached(&lock(&self.hub.wins)) {
            return Ok(list);
        }
        let mut tries = 0;
        loop {
            let events = {
                let mut w = lock(&self.hub.wins);
                w.dirty = false;
                w.events
            };
            let list = match self.sys.list_windows() {
                Ok(list) => list,
                Err(e) => {
                    // What was listed before is not served again as if it were current.
                    lock(&self.hub.wins).at = None;
                    return Err(e);
                }
            };
            tries += 1;
            let mut w = lock(&self.hub.wins);
            if w.events != events && tries < 3 {
                // An event arrived while the list was being fetched; the
                // list may be from before it.
                continue;
            }
            w.log.reconcile(&list, &self.timeline, &self.signals);
            w.list = list.clone();
            w.at = Some(Instant::now());
            return Ok(list);
        }
    }

    pub fn window_info(&self, id: u64) -> Option<WindowInfo> {
        self.windows(EXISTS_FRESH)
            .ok()?
            .into_iter()
            .find(|w| w.id == id)
    }

    pub fn exists(&self, id: u64) -> bool {
        id != 0 && self.window_info(id).is_some()
    }

    /// The window with focus, or 0.
    pub fn foreground(&self) -> u64 {
        self.windows(LIST_FRESH)
            .map(|list| winlog::foreground(&list))
            .unwrap_or(0)
    }

    /// What a click at this point of the screen would go to.
    pub fn under(&self, x: i32, y: i32) -> Result<Under> {
        // Without a list no window at the point counts as a listed one.
        let list = self.windows(LIST_FRESH).unwrap_or_default();
        self.sys.under(x, y, &list)
    }

    /// The same as a number: 0 where no window is, and for a window that is
    /// in no list one that no listed window has.
    pub fn window_at(&self, x: i32, y: i32) -> u64 {
        self.under(x, y).map_or(0, Under::number)
    }

    pub fn resolve(&self, sel: &WindowSel) -> Result<WindowInfo> {
        winlog::resolve(&self.windows(LIST_FRESH)?, sel)
    }

    /// The loop of the window-watcher thread: list the windows again each
    /// time an event says they changed.
    fn watcher(&self) {
        loop {
            {
                let mut w = lock(&self.hub.wins);
                loop {
                    if w.closed {
                        return;
                    }
                    if w.dirty {
                        break;
                    }
                    w = self
                        .hub
                        .wake
                        .wait(w)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            }
            std::thread::sleep(LIST_DEBOUNCE);
            if let Err(e) = self.windows(Duration::ZERO) {
                debug(|| format!("window list failed: {:?}", e.code));
            }
        }
    }

    // ---------------------------------------------------------------- reads

    /// Take the read turn of a window, waiting up to `wait` for a read that
    /// is already running.
    fn read_turn(&self, id: u64, wait: Duration) -> Result<ReadTurn<'_>> {
        let give_up = Instant::now() + wait;
        let mut reading = lock(&self.reading);
        while reading.contains(&id) {
            let now = Instant::now();
            if now >= give_up {
                return Err(Error::timeout("the app is busy with another read"));
            }
            let (guard, _) = self
                .read_done
                .wait_timeout(reading, give_up - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            reading = guard;
        }
        reading.insert(id);
        Ok(ReadTurn { engine: self, id })
    }

    /// Read a window from the app and put the result in the model. For a
    /// tracked window the differences from the previous read enter the
    /// timeline.
    pub fn refresh(&self, info: &WindowInfo) -> Result<ReadSummary> {
        self.read(info, |id| self.still_listed(id).map(|_| ()))
    }

    /// Read a window, and right after that let `is_open` say whether it
    /// closed meanwhile.
    fn read(
        &self,
        info: &WindowInfo,
        is_open: impl FnOnce(u64) -> Result<()>,
    ) -> Result<ReadSummary> {
        if !info.accessible {
            return Err(Error::new(ErrorCode::NoAccess, "the window cannot be read"));
        }
        let deadline = self.read_deadline();
        let turn = self.read_turn(info.id, deadline)?;
        let id = info.id;
        // This read sees everything signalled so far.
        self.signals.begin_read(id);
        let out = self
            .sys
            .read_window(id, deadline)
            .map_err(|e| self.window_error(id, e))?;
        // The window can have closed while it was being read; its model must not come back.
        is_open(id)?;
        let summary = self.commit(info, out);
        drop(turn);
        Ok(summary)
    }

    /// A read that failed because the window went away is "not found".
    fn window_error(&self, id: u64, e: Error) -> Error {
        let closed = || {
            self.still_listed(id)
                .is_err_and(|e| e.code == ErrorCode::NotFound)
        };
        if e.code == ErrorCode::StaleRef || (e.code == ErrorCode::Os && closed()) {
            Error::not_found("the window closed")
        } else {
            e
        }
    }

    /// Replace the window's model with a fresh read.
    fn commit(&self, info: &WindowInfo, out: ReadOut) -> ReadSummary {
        let ReadOut {
            nodes,
            handles,
            truncated,
            ms,
        } = out;
        let keys = scene::node_keys(&nodes);
        let count = nodes.len();

        let mut scene = lock(&self.scene);
        let numbers = scene
            .refs
            .assign(info.id, &keys, &scene::node_prints(&nodes));
        let elements = scene::build_elements(&nodes, &numbers);
        let has_tree = scene::worth_using(&elements);
        let index: HashMap<u64, usize> = numbers.iter().enumerate().map(|(i, n)| (*n, i)).collect();
        // The window's own element gives the corner that element rectangles
        // are compared against, from the same read as the elements.
        let origin = |els: &[Element]| els.first().map(|e| (e.rect.x, e.rect.y)).unwrap_or((0, 0));
        scene.clock += 1;
        let clock = scene.clock;
        let tracked = scene.tracked.contains(&info.id) && !scene.held.contains(&info.id);

        let old = scene.models.remove(&info.id);
        let (generation, changes) = match &old {
            Some(old) => {
                let changes = scene::diff(
                    &old.elements,
                    &elements,
                    origin(&old.elements),
                    origin(&elements),
                );
                (
                    if changes.is_empty() {
                        old.generation
                    } else {
                        old.generation + 1
                    },
                    changes,
                )
            }
            None => (1, Vec::new()),
        };
        scene.models.insert(
            info.id,
            WindowModel {
                generation,
                elements,
                handles,
                index,
                truncated,
                has_tree,
                read_ms: ms,
                read_at: Instant::now(),
                last_used: clock,
            },
        );
        Self::evict(&mut scene);
        let found = changes.len();
        if tracked && found > 0 {
            // Pushed under the scene lock so two commits of one window
            // cannot enter the timeline out of order.
            self.timeline.push_all(info.id, changes);
        }
        drop(scene);

        if found > 0 {
            // The app really changed, so its signals are worth answering fast.
            self.signals.report(info.id, true);
        }
        debug(|| {
            format!("read: {count} elements in {ms:.1} ms, {found} changes, tracked={tracked}")
        });
        ReadSummary {
            read_ms: ms,
            has_tree,
            changes: found,
        }
    }

    /// Drop the least recently used untracked models above the cap.
    fn evict(scene: &mut Scene) {
        while scene.models.len() > MODEL_CAP {
            let victim = scene
                .models
                .iter()
                .filter(|(id, _)| !scene.tracked.contains(id))
                .min_by_key(|(_, m)| m.last_used)
                .map(|(id, _)| *id);
            let Some(id) = victim else { break };
            scene.models.remove(&id);
            scene.refs.forget_window(id);
        }
    }

    /// Is the model of this window current enough to serve without a read?
    pub fn is_fresh(&self, id: u64) -> bool {
        let scene = lock(&self.scene);
        let Some(model) = scene.models.get(&id) else {
            return false;
        };
        scene.tracked.contains(&id) && model.read_at.elapsed() < FRESH && !self.signals.is_due(id)
    }

    /// Read the window unless the model is fresh.
    pub fn ensure_current(&self, info: &WindowInfo) -> Result<f64> {
        if self.is_fresh(info.id) {
            Ok(0.0)
        } else {
            Ok(self.refresh(info)?.read_ms)
        }
    }

    /// For checks that repeat while a caller waits: read the window again
    /// unless it was read a moment ago. The moment is ten times what the
    /// window takes to read (at least 100 ms, at most 5 s), so waiting on a
    /// heavy app does not keep that app busy answering.
    fn ensure_polled(&self, info: &WindowInfo) -> Result<()> {
        let recent = {
            let scene = lock(&self.scene);
            scene.models.get(&info.id).is_some_and(|m| {
                let floor = Duration::from_secs_f64((m.read_ms * 10.0 / 1000.0).clamp(0.1, 5.0));
                m.read_at.elapsed() < floor
            })
        };
        if recent && !self.signals.is_due(info.id) {
            return Ok(());
        }
        self.refresh(info).map(|_| ())
    }

    /// Re-read the tracked windows that are due under `ensure_polled`. An
    /// app that changes without raising any event is found this way while
    /// somebody waits.
    fn poll_tracked(&self) {
        let ids = lock(&self.scene).tracked.clone();
        for id in ids {
            if let Some(info) = self.window_info(id) {
                let _ = self.ensure_polled(&info);
            }
        }
    }

    /// Read a window by id right now, whatever the model says.
    pub fn force_read(&self, id: u64) -> Result<ReadSummary> {
        self.refresh(&self.still_listed(id)?)
    }

    /// Read a window by id for the last time before a key goes out. To list
    /// the windows can take its time, and what was read would be old by then.
    /// So no list is made after the read, also not when an event came: the
    /// one there is tells whether the window closed meanwhile.
    pub fn last_look(&self, id: u64) -> Result<ReadSummary> {
        self.read(&self.still_listed(id)?, |id| {
            if lock(&self.hub.wins).list.iter().any(|w| w.id == id) {
                return Ok(());
            }
            Err(Error::not_found("the window closed"))
        })
    }

    /// A window that was there before. It closed only when a list was made
    /// and it is not in it: a list that fails says nothing about it.
    fn still_listed(&self, id: u64) -> Result<WindowInfo> {
        let list = self.windows(EXISTS_FRESH)?;
        let closed = || Error::not_found("the window closed");
        list.into_iter().find(|w| w.id == id).ok_or_else(closed)
    }

    // ------------------------------------------------------------- tracking

    /// Make a window tracked: its events mark it dirty and it is re-read
    /// when something in it changes.
    pub fn track(&self, id: u64) {
        let (list, dropped) = {
            let mut scene = lock(&self.scene);
            scene.clock += 1;
            let clock = scene.clock;
            if let Some(m) = scene.models.get_mut(&id) {
                m.last_used = clock;
            }
            if let Some(pos) = scene.tracked.iter().position(|w| *w == id) {
                let w = scene.tracked.remove(pos);
                scene.tracked.push(w);
                return;
            }
            scene.tracked.push(id);
            let dropped = if scene.tracked.len() > MAX_TRACKED {
                Some(scene.tracked.remove(0))
            } else {
                None
            };
            (scene.tracked.clone(), dropped)
        };
        self.signals.set_tracked(&list);
        self.sys.track(id);
        if let Some(d) = dropped {
            self.sys.untrack(d);
        }
    }

    /// A window closed: drop its model, its refs and its tracking.
    pub fn forget_window(&self, id: u64) {
        let (list, was_tracked) = {
            let mut scene = lock(&self.scene);
            scene.models.remove(&id);
            scene.refs.forget_window(id);
            let was_tracked = scene.tracked.contains(&id);
            scene.tracked.retain(|w| *w != id);
            (scene.tracked.clone(), was_tracked)
        };
        if was_tracked {
            self.signals.set_tracked(&list);
            self.sys.untrack(id);
        }
    }

    /// The loop of the refresh thread: re-read dirty tracked windows and
    /// forget closed ones.
    fn refresher(&self) {
        loop {
            match self.signals.next() {
                Work::Shutdown => return,
                Work::Gone(list) => {
                    for id in list {
                        self.forget_window(id);
                    }
                }
                Work::Refresh(list) => {
                    for id in list {
                        let Some(info) = self.window_info(id) else {
                            self.forget_window(id);
                            continue;
                        };
                        match self.refresh(&info) {
                            // A signal that led to a read with nothing new
                            // counts against the window; see `Signals`.
                            Ok(read) if read.changes == 0 => self.signals.report(id, false),
                            Ok(_) => {}
                            Err(e) => {
                                debug(|| format!("refresh failed: {:?}", e.code));
                                if e.code == ErrorCode::NotFound {
                                    self.forget_window(id);
                                } else {
                                    self.signals.report(id, false);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ----------------------------------------------------------------- refs

    /// The element a ref points at, or `StaleRef` when it is gone.
    pub fn resolve_ref(&self, r: &str) -> Result<RefTarget> {
        let target = {
            let mut scene = lock(&self.scene);
            scene.clock += 1;
            let clock = scene.clock;
            match scene.refs.lookup(r) {
                RefState::Live { window, number } => {
                    let Some(model) = scene.models.get_mut(&window) else {
                        return Err(Error::stale(format!(
                            "{r} is gone: its window left the model"
                        )));
                    };
                    let Some(i) = model.index.get(&number).copied() else {
                        return Err(Error::stale(format!("{r} is gone")));
                    };
                    model.last_used = clock;
                    RefTarget {
                        window,
                        element: model.elements[i].clone(),
                        handle: model.handles[i].clone(),
                    }
                }
                RefState::Stale => {
                    return Err(Error::stale(format!(
                        "{r} is gone: its element is no longer on screen"
                    )))
                }
                RefState::Unknown => {
                    return Err(if scene::parse_ref(r).is_some() {
                        Error::not_found(format!(
                            "{r} was never handed out; refs come from see and find"
                        ))
                    } else {
                        Error::invalid(format!("\"{r}\" is not a ref; refs look like e12"))
                    })
                }
            }
        };
        if !self.exists(target.window) {
            self.forget_window(target.window);
            return Err(Error::stale(format!("{r} is gone: its window closed")));
        }
        Ok(target)
    }

    // ------------------------------------------------------------------ see

    pub fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let info = self.resolve(window)?;
        let read_ms = self.ensure_current(&info)?;
        self.track(info.id);
        let scene = lock(&self.scene);
        let model = scene
            .models
            .get(&info.id)
            .ok_or_else(|| Error::not_found("the window closed"))?;
        let max = if opts.max == 0 {
            DEFAULT_SEE_MAX
        } else {
            opts.max
        };
        let (elements, cut) = scene::filter(&model.elements, opts.scope, max, opts.offscreen);
        Ok(Snapshot {
            window: info,
            generation: model.generation,
            elements,
            total: model.elements.len(),
            truncated: cut || model.truncated,
            read_ms,
            has_tree: model.has_tree,
        })
    }

    // ----------------------------------------------------------------- wait

    /// The windows a condition looks at. `All` means the tracked windows
    /// and the foreground window here: a wait re-reads them every time it
    /// checks, and reading every window on the desktop that often would
    /// cost more than it finds.
    fn probe_windows(&self, sel: &WindowSel) -> Vec<WindowInfo> {
        match sel {
            WindowSel::All => {
                let mut ids = lock(&self.scene).tracked.clone();
                let front = self.foreground();
                if front != 0 && !ids.contains(&front) {
                    ids.push(front);
                }
                ids.into_iter()
                    .filter_map(|id| self.window_info(id))
                    .collect()
            }
            one => self.resolve(one).map(|info| vec![info]).unwrap_or_default(),
        }
    }

    /// Does any element of the probed windows satisfy `test`? Windows are
    /// read again first; one that cannot be read counts as having none.
    fn any_element(&self, sel: &WindowSel, test: &dyn Fn(&Element) -> bool) -> bool {
        let single = !matches!(sel, WindowSel::All);
        for info in self.probe_windows(sel) {
            if self.ensure_polled(&info).is_err() {
                continue;
            }
            if single {
                self.track(info.id);
            }
            let scene = lock(&self.scene);
            if scene
                .models
                .get(&info.id)
                .is_some_and(|m| m.elements.iter().any(test))
            {
                return true;
            }
        }
        false
    }

    fn condition_met(&self, since: u64, until: &WaitUntil) -> bool {
        match until {
            WaitUntil::AnyChange => self.timeline.seq() > since,
            WaitUntil::Quiet { ms } => self.timeline.idle_for() >= Duration::from_millis(*ms),
            WaitUntil::Element { query, present } => {
                let needle = query.text.to_lowercase();
                let role = query.role.as_deref().map(str::to_lowercase);
                let found = self.any_element(&query.window, &|e| {
                    crate::find::match_rank(e, &needle, role.as_deref()).is_some()
                });
                found == *present
            }
            WaitUntil::Text { contains, window } => {
                let needle = contains.to_lowercase();
                self.any_element(window, &|e| {
                    e.name.to_lowercase().contains(&needle)
                        || e.value
                            .as_deref()
                            .is_some_and(|v| v.to_lowercase().contains(&needle))
                })
            }
            WaitUntil::Window {
                title_contains,
                present,
            } => {
                let found = self
                    .windows(LIST_FRESH)
                    .is_ok_and(|list| winlog::any_title_contains(&list, title_contains));
                found == *present
            }
        }
    }

    pub fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        if let WaitUntil::Text { contains, .. } = until {
            if contains.is_empty() {
                return Err(Error::invalid("wait for text needs some text"));
            }
        }
        let started = Instant::now();
        let deadline = started + Duration::from_millis(timeout_ms.min(MAX_WAIT_MS));
        let met = loop {
            let seen = self.timeline.seq();
            if self.condition_met(since, until) {
                break true;
            }
            let now = Instant::now();
            if now >= deadline {
                break false;
            }
            // Check again on every new entry and at least every 250 ms; a
            // quiet wait wakes exactly when the quiet time would be over.
            let mut nap = (deadline - now).min(Duration::from_millis(250));
            if let WaitUntil::Quiet { ms } = until {
                let left = Duration::from_millis(*ms).saturating_sub(self.timeline.idle_for());
                nap = nap.min(left.max(Duration::from_millis(1)));
            }
            let news = self.timeline.wait_newer(seen, nap) > seen;
            // Nothing new on its own: for the two conditions that only look
            // at the timeline, look at the window list and the tracked
            // windows, in case something changed without saying so. (The
            // other conditions read their windows each time they are checked.)
            if !news && matches!(until, WaitUntil::AnyChange | WaitUntil::Quiet { .. }) {
                let _ = self.windows(Duration::from_millis(200));
                self.poll_tracked();
            }
        };
        let (changes, seq) = self.timeline.changes_since(since);
        Ok(WaitResult {
            met,
            changes,
            seq,
            waited_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Used by `find`: the query's windows, each read under its own deadline.
    pub fn query_windows(&self, query: &Query) -> Result<Vec<WindowInfo>> {
        match &query.window {
            WindowSel::All => Ok(self
                .windows(LIST_FRESH)?
                .into_iter()
                .filter(|w| w.accessible)
                .collect()),
            one => Ok(vec![self.resolve(one)?]),
        }
    }
}
