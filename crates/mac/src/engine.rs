//! The engine: the scene state, reads and commits, tracking, the refresher
//! and window-watcher threads, and the `see`, `wait`, `status` and `stop`
//! parts of the trait.
//!
//! This is the Windows backend's engine with the operating system behind
//! [`Sys`]: the same refs, the same 40 ms debounce with events used only as
//! dirty signals, the same freshness rules and the same `wait`. What is
//! different on macOS:
//!
//! - There is no stream of window events for every app. A watcher thread
//!   looks at the window list every `window_poll_ms` and whenever a
//!   notification says a window changed, and a pure diff of two lists
//!   (`windows::WindowTracker`) gives the timeline its window entries.
//! - Element notifications arrive per app, not per window: one marks every
//!   tracked window of that app dirty.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use deskhawk_core::Rect;
use deskhawk_core::{
    look_through, ChangeKind, Element, Error, ErrorCode, Query, Result, RunState, SeeOptions,
    Snapshot, Status, WaitResult, WaitUntil, WindowInfo, WindowSel, DEFAULT_SEE_MAX, MAX_WAIT_MS,
};
use deskhawk_scene::held::Turn;
use deskhawk_scene::scene::{self, RefState, Refs};
use deskhawk_scene::timeline::Timeline;

use crate::guard::{Guard, Watch};
use crate::permission::no_accessibility;
use crate::signals::{Signals, Work};
use crate::sys::{EventSink, Handle, ReadOut, Sys};
use crate::wake::{Building, Waker};
use crate::windows::{self, WindowTracker};
use crate::{debug, MacConfig};

/// Windows that get notifications and automatic re-reads. The least
/// recently used one is dropped when a ninth arrives.
pub(crate) const MAX_TRACKED: usize = 8;
/// Window models kept so their refs stay usable (tracked or not). Large
/// enough that one `find` over every window does not push out what it
/// just read.
const MODEL_CAP: usize = 64;
/// A tracked window read this recently, with no signal since, is served
/// from the model without asking the app again.
const FRESH: Duration = Duration::from_millis(100);
/// How long a reader waits for another one that is asking the app for its full
/// tree. That takes three calls to the app at most, and one gives up after a
/// second by default.
const PENDING: Duration = Duration::from_secs(4);
/// The watcher looks again this soon while a window move is held back.
const MOVE_RECHECK: Duration = Duration::from_millis(50);

/// The sentence for a missing permission: what to turn on, and where. The one
/// for Accessibility is [`no_accessibility`].
pub(crate) const NO_SCREEN_RECORDING: &str =
    "Screen Recording is off for this app: turn it on in System Settings > Privacy & Security > Screen Recording.";
pub(crate) const NO_INPUT_MONITORING: &str =
    "Input Monitoring is off for this app: turn it on in System Settings > Privacy & Security > Input Monitoring.";

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The scene is replaced whole per window, so it stays consistent even
    // when a panic poisoned the lock.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Everything known about one window from its latest read.
pub(crate) struct WindowModel {
    pub generation: u64,
    /// Every element, in document order. Index 0 is the window itself.
    pub elements: Vec<Element>,
    /// The live element behind each entry of `elements`.
    pub handles: Vec<Handle>,
    /// Ref number to index in `elements`.
    pub index: HashMap<u64, usize>,
    pub truncated: bool,
    /// See [`ReadOut::late`].
    pub late: bool,
    /// False when the read is a frame and bare panes only (see `scene::worth_using`).
    pub has_tree: bool,
    /// How long the read took, in milliseconds.
    pub read_ms: f64,
    pub read_at: Instant,
    pub last_used: u64,
    /// The process that owns the window.
    pub pid: u32,
}

#[derive(Default)]
pub(crate) struct Scene {
    pub refs: Refs,
    pub models: HashMap<u64, WindowModel>,
    /// Tracked windows, least recently used first.
    pub tracked: Vec<u64>,
    /// The process of each tracked window.
    pub pids: HashMap<u64, u32>,
    /// Where a window was before a step maximized it.
    pub before_maximized: HashMap<u64, Before>,
    pub clock: u64,
}

/// Where a window was before a step maximized it, and what was seen of it
/// since that the timeline does not tell.
#[derive(Clone)]
pub(crate) struct Before {
    pub rect: Rect,
    /// The position of the timeline at the end of that step.
    pub since: u64,
    /// The changes since then that call it closed when it was only out of
    /// sight: on another Space, or with its app hidden.
    pub out_of_sight: Vec<u64>,
    /// Where it was each time it came back from there.
    pub back_at: Vec<Rect>,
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
    pub pid: u32,
    pub element: Element,
    pub handle: Handle,
}

#[derive(Default)]
struct Poke {
    poked: bool,
    closed: bool,
}

pub(crate) struct Engine {
    pub cfg: MacConfig,
    pub sys: Arc<dyn Sys>,
    pub timeline: Arc<Timeline>,
    pub signals: Arc<Signals>,
    pub scene: Mutex<Scene>,
    pub guard: Arc<Guard>,
    /// The step that sends real input now has this.
    pub turn: Turn,
    /// The last window list, for the window entries of the timeline.
    tracker: Mutex<WindowTracker>,
    poke: Mutex<Poke>,
    poke_wake: Condvar,
    move_pending: AtomicBool,
    events_on: AtomicBool,
    /// The apps that were asked for their full tree.
    pub waker: Waker,
    /// One lock per window, so two reads of one window never overlap.
    read_locks: Mutex<HashMap<u64, Arc<Mutex<()>>>>,
}

/// The threads that end when the desktop is dropped.
pub(crate) struct Threads {
    refresher_done: mpsc::Receiver<()>,
    watcher_done: mpsc::Receiver<()>,
}

/// The engine as the event thread sees it. Weak, so the operating-system
/// side never keeps the engine alive.
struct Sink(Weak<Engine>);

impl EventSink for Sink {
    fn app_changed(&self, pid: u32) {
        if let Some(engine) = self.0.upgrade() {
            engine.app_changed(pid);
        }
    }

    fn windows_changed(&self) {
        if let Some(engine) = self.0.upgrade() {
            engine.poke();
        }
    }
}

impl Engine {
    pub fn start(cfg: MacConfig, sys: Arc<dyn Sys>) -> Result<(Arc<Engine>, Threads)> {
        let guard = Arc::new(Guard::new(&cfg.guard, std::process::id() as i64)?);
        if guard.wants_tap() {
            let watch = sys.start_guard(Arc::clone(&guard));
            debug(|| {
                format!(
                    "guard: {}",
                    if watch == Watch::On {
                        "watching input"
                    } else {
                        "not watching input"
                    }
                )
            });
            guard.set_watch(watch);
        }

        let engine = Arc::new(Engine {
            timeline: Arc::new(Timeline::new(cfg.timeline_capacity)),
            signals: Arc::new(Signals::new()),
            scene: Mutex::new(Scene::default()),
            guard,
            turn: Turn::default(),
            tracker: Mutex::new(WindowTracker::new()),
            poke: Mutex::new(Poke::default()),
            poke_wake: Condvar::new(),
            move_pending: AtomicBool::new(false),
            events_on: AtomicBool::new(false),
            waker: Waker::default(),
            read_locks: Mutex::new(HashMap::new()),
            sys,
            cfg,
        });
        if engine.cfg.track_events {
            let sink: Arc<dyn EventSink> = Arc::new(Sink(Arc::downgrade(&engine)));
            engine
                .events_on
                .store(engine.sys.start_events(sink), Ordering::SeqCst);
        }
        // The windows that are open now are the starting point, not news.
        let _ = engine.windows();

        let (refresher_tx, refresher_done) = mpsc::channel::<()>();
        let (watcher_tx, watcher_done) = mpsc::channel::<()>();
        let spawned = Self::spawn(
            "deskhawk-refresh",
            Arc::clone(&engine),
            refresher_tx,
            Engine::refresher,
        )
        .and_then(|()| {
            Self::spawn(
                "deskhawk-windows",
                Arc::clone(&engine),
                watcher_tx,
                Engine::watcher,
            )
        });
        if let Err(e) = spawned {
            engine.shutdown(None);
            return Err(e);
        }
        Ok((
            engine,
            Threads {
                refresher_done,
                watcher_done,
            },
        ))
    }

    fn spawn(
        name: &str,
        engine: Arc<Engine>,
        done: mpsc::Sender<()>,
        body: fn(&Engine),
    ) -> Result<()> {
        std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                body(&engine);
                drop(engine);
                let _ = done.send(());
            })
            .map(|_| ())
            .map_err(|e| Error::os(format!("cannot start the {name} thread: {e}")))
    }

    /// End the threads. Called once, when the desktop is dropped.
    pub fn shutdown(&self, threads: Option<Threads>) {
        debug(|| {
            format!(
                "guard: saw {} input events of the person's",
                self.guard.input_events_seen()
            )
        });
        self.signals.close();
        self.timeline.wake_all();
        lock(&self.poke).closed = true;
        self.poke_wake.notify_all();
        if let Some(t) = threads {
            let _ = t.refresher_done.recv_timeout(Duration::from_secs(2));
            let _ = t.watcher_done.recv_timeout(Duration::from_secs(2));
        }
        self.waker.restore(&*self.sys);
        self.sys.shutdown();
        let mut scene = lock(&self.scene);
        scene.tracked.clear();
        scene.pids.clear();
        scene.models.clear();
    }

    pub fn read_deadline(&self) -> Duration {
        Duration::from_millis(self.cfg.read_deadline_ms.max(50))
    }

    // ------------------------------------------------------------- stopping

    pub fn stop(&self, reason: &str) {
        self.guard.stop(reason);
    }

    /// `Some(reason)` once stopped.
    pub fn stopped(&self) -> Option<String> {
        self.guard.stopped().then(|| {
            self.guard
                .stop_reason()
                .unwrap_or_else(|| "stopped".to_string())
        })
    }

    pub fn status(&self) -> Status {
        let stopped = self.stopped();
        let paused =
            self.guard.pause_active() && self.guard.user_active_within(self.cfg.guard.pause_ms);
        let allowed = self.sys.permissions();

        // What works right now. The three permission words say what the
        // person has granted; a missing one is named in `reason`.
        let mut capabilities: Vec<String> = vec!["wait".to_string(), "timeline".to_string()];
        let mut missing: Vec<String> = Vec::new();
        if allowed.accessibility {
            for name in ["see", "find", "act", "accessibility"] {
                capabilities.push(name.to_string());
            }
            if self.events_on.load(Ordering::SeqCst) {
                capabilities.push("events".to_string());
            }
        } else {
            missing.push(no_accessibility().to_string());
        }
        if allowed.screen_recording {
            capabilities.push("look".to_string());
            capabilities.push("screen_recording".to_string());
        } else {
            missing.push(NO_SCREEN_RECORDING.to_string());
        }
        if allowed.input_monitoring {
            capabilities.push("input_monitoring".to_string());
        }
        // A setting, named also while Accessibility is not allowed yet.
        if self.cfg.full_tree {
            capabilities.push("full_tree".to_string());
        }
        // Only when really in force: the guard needs the event tap, and the
        // tap needs Input Monitoring.
        if self.guard.pause_active() {
            capabilities.push("guard".to_string());
        }
        if self.guard.stop_key_active() {
            capabilities.push("stop_key".to_string());
        }
        if let Watch::Missing(why) = self.guard.watch() {
            if !missing.contains(&why) {
                missing.push(why);
            }
        }
        Status {
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: "macos".to_string(),
            state: if stopped.is_some() {
                RunState::Stopped
            } else if paused {
                RunState::Paused
            } else {
                RunState::Ready
            },
            // Why it is stopped; otherwise, what the person still has to turn on.
            reason: stopped.or_else(|| (!missing.is_empty()).then(|| missing.join(" "))),
            capabilities,
            seq: self.timeline.seq(),
            tracked_windows: lock(&self.scene).tracked.len(),
        }
    }

    // -------------------------------------------------------------- windows

    /// The window list, front to back. Every look at the list is also
    /// compared with the last one, and what changed enters the timeline.
    pub fn windows(&self) -> Result<Vec<WindowInfo>> {
        let mut tracker = lock(&self.tracker);
        let list = self.sys.windows()?;
        let tick = tracker.update(&list, Instant::now());
        self.move_pending.store(tick.pending, Ordering::Relaxed);
        // Pushed under the tracker lock so two looks cannot enter the
        // timeline out of order.
        for (window, kind) in tick.changes {
            if matches!(kind, ChangeKind::WindowMoved { .. }) {
                self.signals.mark(window);
            }
            let opened = matches!(kind, ChangeKind::WindowOpened { .. });
            let closed = matches!(kind, ChangeKind::WindowClosed { .. });
            let out_of_sight = closed && self.sys.still_there(window);
            let seq = self.timeline.push(window, kind);
            if !opened && !out_of_sight {
                continue;
            }
            if let Some(before) = lock(&self.scene).before_maximized.get_mut(&window) {
                if out_of_sight {
                    before.out_of_sight.push(seq);
                } else {
                    let shown = list.iter().find(|w| w.id == window);
                    before.back_at.extend(shown.map(|w| w.rect));
                }
            }
        }
        self.forget_places(&list);
        drop(tracker);
        for id in tick.gone {
            self.signals.note_gone(id);
        }
        if let Some((before, now)) = tick.focus_moved {
            // Keyboard focus moved: the window that has it now and the one
            // that had it before both changed.
            for id in [now, before] {
                if id != 0 {
                    self.signals.mark(id);
                }
            }
        }
        Ok(list)
    }

    /// Forget where a window was maximized from once there is no such window
    /// any more. One that is only missing in the list keeps its place.
    fn forget_places(&self, list: &[WindowInfo]) {
        let known: Vec<u64> = {
            let scene = lock(&self.scene);
            scene.before_maximized.keys().copied().collect()
        };
        for id in known {
            if !list.iter().any(|w| w.id == id) && !self.sys.still_there(id) {
                lock(&self.scene).before_maximized.remove(&id);
            }
        }
    }

    /// One window by id, when it still exists.
    pub fn window(&self, id: u64) -> Option<WindowInfo> {
        self.windows().ok()?.into_iter().find(|w| w.id == id)
    }

    pub fn resolve(&self, sel: &WindowSel) -> Result<WindowInfo> {
        windows::resolve(&self.windows()?, sel)
    }

    /// The id of the focused window, or 0.
    pub fn foreground(&self) -> u64 {
        self.windows()
            .map(|list| windows::foreground(&list))
            .unwrap_or(0)
    }

    /// Ask the watcher to look at the window list now.
    pub fn poke(&self) {
        lock(&self.poke).poked = true;
        self.poke_wake.notify_all();
    }

    /// A notification from an app: its tracked windows may have changed.
    fn app_changed(&self, pid: u32) {
        let ids: Vec<u64> = {
            let scene = lock(&self.scene);
            scene
                .tracked
                .iter()
                .copied()
                .filter(|id| scene.pids.get(id) == Some(&pid))
                .collect()
        };
        for id in ids {
            self.signals.mark(id);
        }
    }

    /// The loop of the watcher thread: look at the window list at a steady
    /// pace and whenever a notification asks for it.
    fn watcher(&self) {
        let pace = Duration::from_millis(self.cfg.window_poll_ms.max(20));
        loop {
            {
                let mut poke = lock(&self.poke);
                if poke.closed {
                    return;
                }
                if !poke.poked {
                    let nap = if self.move_pending.load(Ordering::Relaxed) {
                        MOVE_RECHECK.min(pace)
                    } else {
                        pace
                    };
                    let (guard, _) = self
                        .poke_wake
                        .wait_timeout(poke, nap)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    poke = guard;
                }
                if poke.closed {
                    return;
                }
                poke.poked = false;
            }
            let _ = self.windows();
        }
    }

    // ---------------------------------------------------------------- reads

    fn read_lock(&self, id: u64) -> Arc<Mutex<()>> {
        Arc::clone(lock(&self.read_locks).entry(id).or_default())
    }

    /// Read a window from the app and put the result in the model. For a
    /// tracked window the differences from the previous read enter the
    /// timeline.
    pub fn refresh(&self, info: &WindowInfo) -> Result<ReadSummary> {
        if !info.accessible {
            return Err(Error::new(ErrorCode::NoAccess, no_accessibility()));
        }
        let gate = self.read_lock(info.id);
        let _reading = lock(&gate);
        // This read sees everything signalled so far.
        self.signals.begin_read(info.id);
        let out = self
            .sys
            .read_window(info, self.read_deadline())
            .map_err(|e| {
                // A read that failed because the window went away is "not found".
                if e.code == ErrorCode::StaleRef {
                    Error::not_found("the window closed")
                } else {
                    e
                }
            })?;
        Ok(self.commit(info, out))
    }

    /// Replace the window's model with a fresh read.
    fn commit(&self, info: &WindowInfo, out: ReadOut) -> ReadSummary {
        let ReadOut {
            nodes,
            handles,
            truncated,
            late,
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
        let tracked = scene.tracked.contains(&info.id);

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
                late,
                has_tree,
                read_ms: ms,
                read_at: Instant::now(),
                last_used: clock,
                pid: info.pid,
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
        drop(old);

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

    /// [`Self::ensure_current`] for `see`, `find` and `wait`, whose answer is
    /// what the window holds: after a read that worked, its app is asked for
    /// its full tree, once (see `wake`). Not after a stop, because this changes
    /// something in the app. The reads of a step itself do not ask, because
    /// controls that appear for that reason would pass for its effect.
    pub fn ensure_shown(&self, info: &WindowInfo) -> Result<f64> {
        let read_ms = self.ensure_current(info)?;
        self.wake(info);
        Ok(read_ms)
    }

    fn wake(&self, info: &WindowInfo) {
        if !self.cfg.full_tree || self.stopped().is_some() {
            return;
        }
        self.waker.wake(&*self.sys, info.pid, || {
            let now = Instant::now();
            Building {
                from: now + Duration::from_millis(self.cfg.full_tree_delay_ms),
                until: now + Duration::from_millis(self.cfg.full_tree_wait_ms),
                window: info.id,
                elements: self.element_count(info.id),
            }
        });
    }

    fn element_count(&self, id: u64) -> usize {
        let scene = lock(&self.scene);
        scene.models.get(&id).map_or(0, |m| m.elements.len())
    }

    /// Wait while the app of this window, just asked for its full tree, builds
    /// it, but not beyond `end`: until the window has more in it than before
    /// and a read finds nothing new. That is looked at once the app says that
    /// the switch is on, or has had the time that it takes. An app that is too
    /// busy to answer meanwhile is no error: the caller has the read before.
    /// Returns how long the last read took, or `None` when the app did not
    /// answer it or there was none. While another reader is still asking the
    /// app, that is waited for first.
    pub fn await_full_tree(&self, info: &WindowInfo, end: Option<Instant>) -> Result<Option<f64>> {
        let asked_by = Instant::now() + PENDING;
        let asked_by = end.map_or(asked_by, |end| end.min(asked_by));
        while self.waker.pending(info.pid) {
            if self.stopped().is_some() || Instant::now() >= asked_by {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let Some(building) = self.waker.building(info.pid) else {
            return Ok(None);
        };
        let before = if building.window == info.id {
            building.elements
        } else {
            self.element_count(info.id)
        };
        let until = end.map_or(building.until, |end| end.min(building.until));
        let pause = Duration::from_millis(self.cfg.settle_quiet_ms.max(10));
        let mut last = None;
        loop {
            let now = Instant::now();
            if self.stopped().is_some() || (now >= until && now < building.until) {
                // Cut short: whoever reads next goes on waiting.
                return Ok(last);
            }
            let ready = now >= building.from
                || now >= until
                || matches!(self.sys.full_tree(info.pid), Ok(Some(true)));
            if ready {
                let changes = match self.refresh(info) {
                    Ok(read) => {
                        last = Some(read.read_ms);
                        read.changes
                    }
                    Err(e) if e.code == ErrorCode::Timeout => {
                        // What was read before may be out of date by now.
                        last = None;
                        usize::MAX
                    }
                    Err(e) => return Err(e),
                };
                if now >= until || (changes == 0 && self.element_count(info.id) > before) {
                    break;
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            self.timeline
                .wait_newer(self.timeline.seq(), pause.min(left));
        }
        self.waker.built(info.pid);
        Ok(last)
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
    /// app that changes without raising any notification is found this way
    /// while somebody waits.
    fn poll_tracked(&self) {
        let ids = lock(&self.scene).tracked.clone();
        if ids.is_empty() {
            let _ = self.windows();
            return;
        }
        let Ok(list) = self.windows() else { return };
        for info in list.iter().filter(|w| ids.contains(&w.id)) {
            let _ = self.ensure_polled(info);
        }
    }

    /// Read a window by id right now, whatever the model says.
    pub fn force_read(&self, id: u64) -> Result<ReadSummary> {
        let info = self
            .window(id)
            .ok_or_else(|| Error::not_found("the window closed"))?;
        self.refresh(&info)
    }

    // ------------------------------------------------------------- tracking

    /// Make a window tracked: its app is listened to and the window is
    /// re-read when something in it changes.
    pub fn track(&self, id: u64, pid: u32) {
        let (list, pids) = {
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
            scene.pids.insert(id, pid);
            if scene.tracked.len() > MAX_TRACKED {
                let dropped = scene.tracked.remove(0);
                scene.pids.remove(&dropped);
            }
            (scene.tracked.clone(), Self::tracked_pids(&scene))
        };
        self.signals.set_tracked(&list);
        self.sys.watch_apps(&pids);
    }

    fn tracked_pids(scene: &Scene) -> Vec<u32> {
        let mut pids: Vec<u32> = scene.pids.values().copied().collect();
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    /// A window closed: drop its model, its refs and its tracking.
    pub fn forget_window(&self, id: u64) {
        let (list, pids, was_tracked) = {
            let mut scene = lock(&self.scene);
            scene.models.remove(&id);
            scene.refs.forget_window(id);
            let was_tracked = scene.tracked.contains(&id);
            scene.tracked.retain(|w| *w != id);
            scene.pids.remove(&id);
            (
                scene.tracked.clone(),
                Self::tracked_pids(&scene),
                was_tracked,
            )
        };
        lock(&self.read_locks).remove(&id);
        if was_tracked {
            self.signals.set_tracked(&list);
            self.sys.watch_apps(&pids);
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
                        let Some(info) = self.window(id) else {
                            self.forget_window(id);
                            continue;
                        };
                        match self.refresh(&info) {
                            // A signal that led to a read with nothing new
                            // counts against the window; see `signals::Signals`.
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
                        pid: model.pid,
                        element: model.elements[i].clone(),
                        handle: Arc::clone(&model.handles[i]),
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
        if self.window(target.window).is_none() {
            self.forget_window(target.window);
            return Err(Error::stale(format!("{r} is gone: its window closed")));
        }
        Ok(target)
    }

    // ------------------------------------------------------------------ see

    pub fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let info = self.resolve(window)?;
        let read_ms = self.ensure_shown(&info)?;
        self.shown(info, opts, read_ms)
    }

    /// [`Self::see`] without asking the app for its full tree.
    pub fn see_as_it_is(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let info = self.resolve(window)?;
        let read_ms = self.ensure_current(&info)?;
        self.shown(info, opts, read_ms)
    }

    fn shown(&self, info: WindowInfo, opts: &SeeOptions, read_ms: f64) -> Result<Snapshot> {
        let read_ms = self.await_full_tree(&info, None)?.unwrap_or(read_ms);
        self.track(info.id, info.pid);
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
    fn probe_windows(&self, sel: &WindowSel) -> Result<Vec<WindowInfo>> {
        let list = self.windows()?;
        Ok(match sel {
            WindowSel::All => {
                let tracked = lock(&self.scene).tracked.clone();
                list.into_iter()
                    .filter(|w| w.focused || tracked.contains(&w.id))
                    .collect()
            }
            one => match windows::resolve(&list, one) {
                Ok(info) => vec![info],
                Err(e) if e.says_gone() => Vec::new(),
                Err(e) => return Err(e),
            },
        })
    }

    /// Does any element of the probed windows satisfy `test`? Windows are
    /// read again first. `None` when none does and one could not be read, or not
    /// whole because its app did not answer in time, or its app is still
    /// building its full tree at `end`.
    fn any_element(
        &self,
        sel: &WindowSel,
        end: Instant,
        test: &dyn Fn(&Element) -> bool,
    ) -> Option<bool> {
        let single = !matches!(sel, WindowSel::All);
        look_through(self.probe_windows(sel).ok()?, |info| {
            let is_building = || {
                let building = self.waker.building(info.pid);
                self.waker.pending(info.pid)
                    || building.is_some_and(|building| Instant::now() < building.until)
            };
            self.ensure_polled(&info)?;
            self.wake(&info);
            let was_building =
                self.waker.pending(info.pid) || self.waker.building(info.pid).is_some();
            let whole = self.await_full_tree(&info, Some(end));
            let answered = matches!(whole, Ok(Some(_)));
            let waited = was_building && self.stopped().is_none();
            let unsure = is_building() || (waited && !answered);
            if single {
                self.track(info.id, info.pid);
            }
            let scene = lock(&self.scene);
            let model = scene.models.get(&info.id);
            if model.is_some_and(|m| m.elements.iter().any(test)) {
                Ok(true)
            } else if unsure || model.is_some_and(|m| m.late) {
                Err(Error::timeout("the app did not answer in time"))
            } else if model.is_some_and(|m| m.truncated) {
                Err(Error::cut_read())
            } else {
                Ok(false)
            }
        })
    }

    fn condition_met(&self, since: u64, until: &WaitUntil, end: Instant) -> bool {
        match until {
            WaitUntil::AnyChange => self.timeline.seq() > since,
            WaitUntil::Quiet { ms } => self.timeline.idle_for() >= Duration::from_millis(*ms),
            WaitUntil::Element { query, present } => {
                let needle = query.text.to_lowercase();
                let role = query.role.as_deref().map(str::to_lowercase);
                let found = self.any_element(&query.window, end, &|e| {
                    crate::find::match_rank(e, &needle, role.as_deref()).is_some()
                });
                found == Some(*present)
            }
            WaitUntil::Text { contains, window } => {
                let needle = contains.to_lowercase();
                let found = self.any_element(window, end, &|e| {
                    e.name.to_lowercase().contains(&needle)
                        || e.value
                            .as_deref()
                            .is_some_and(|v| v.to_lowercase().contains(&needle))
                });
                found == Some(true)
            }
            WaitUntil::Window {
                title_contains,
                present,
            } => {
                let needle = title_contains.to_lowercase();
                // With no list nobody knows which windows there are.
                let Ok(list) = self.windows() else {
                    return false;
                };
                let found = list
                    .iter()
                    .any(|w| w.title.to_lowercase().contains(&needle));
                // Nor what a window is called whose app does not tell.
                let untold = |w: &WindowInfo| {
                    w.title.is_empty() && self.sys.windows_told_by(w.pid).is_none()
                };
                found == *present && (found || !list.iter().any(untold))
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
            if self.condition_met(since, until, deadline) {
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
            // at the timeline, look at the tracked windows, in case one
            // changed without saying so. (The other conditions read their
            // windows each time they are checked.)
            if !news && matches!(until, WaitUntil::AnyChange | WaitUntil::Quiet { .. }) {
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
        let list = self.windows()?;
        match &query.window {
            WindowSel::All => Ok(list),
            one => Ok(vec![windows::resolve(&list, one)?]),
        }
    }
}
