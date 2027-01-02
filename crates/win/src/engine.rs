//! The engine: the scene state, reads and commits, tracking, the refresher
//! thread, and the `see`, `wait`, `status` and `stop` parts of the trait.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::{
    listed_owners, look_through, Element, Error, ErrorCode, Query, Result, RunState, Scope,
    SeeOptions, Snapshot, Status, WaitResult, WaitUntil, WatcherSlot, WindowInfo, WindowSel,
    DEFAULT_SEE_MAX, MAX_WAIT_MS,
};
use deskhawk_input::Guard;
use deskhawk_scene::held::Turn;
use deskhawk_scene::scene::{self, RefState, Refs};
use deskhawk_scene::timeline::Timeline;
use windows::Win32::UI::Accessibility::IUIAutomationElement;

use crate::events::{Signals, UiaEvents, WinEvents, Work};
use crate::pool::{Mta, Pool};
use crate::surface::Surfaces;
use crate::uia::{self, ReadOut};
use crate::winlist;
use crate::{debug, WinConfig};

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
/// Chromium shows a stub tree until asked once; such a window is read again
/// after this long.
const CHROMIUM_RETRY: Duration = Duration::from_millis(250);
const CHROMIUM_STUB: usize = 30;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The scene is replaced whole per window, so it stays consistent even
    // when a panic poisoned the lock.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Everything known about one window from its latest read.
#[derive(Clone)]
pub(crate) struct WindowModel {
    pub generation: u64,
    /// Every element, in document order. Index 0 is the window itself.
    pub elements: Vec<Element>,
    /// The live element behind each entry of `elements`.
    pub handles: Vec<Mta<IUIAutomationElement>>,
    /// Ref number to index in `elements`.
    pub index: HashMap<u64, usize>,
    pub truncated: bool,
    /// False when the read is a frame and bare panes only (see `scene::worth_using`).
    pub has_tree: bool,
    /// How long the read took, in milliseconds.
    pub read_ms: f64,
    pub read_at: Instant,
    pub last_used: u64,
    pub woke_chromium: bool,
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
    pub handle: Mta<IUIAutomationElement>,
}

pub(crate) struct Engine {
    pub cfg: WinConfig,
    pub pool: Pool,
    pub timeline: Arc<Timeline>,
    pub signals: Arc<Signals>,
    pub scene: Mutex<Scene>,
    pub guard: Option<Arc<Guard>>,
    /// The step that sends real input now has this.
    pub turn: Turn,
    /// The windows whose picture is read because their tree says nothing.
    pub surfaces: Arc<Surfaces>,
    /// Who is told what each step is about to do.
    pub watcher: WatcherSlot,
    /// Stop reason when there is no guard to hold it.
    pub halted: Arc<Mutex<Option<String>>>,
    uia_events: Mutex<Option<UiaEvents>>,
    #[cfg(test)]
    pub stand_in: StandIn,
}

/// What a unit test puts in the place of the real desktop.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct StandIn {
    /// Instead of the wait for the person, given the longest it may last.
    pub person: Option<Box<dyn Fn(u64) -> Result<()> + Send + Sync>>,
    /// Does the control with the keyboard hide its text?
    pub focus_hides: Option<bool>,
    /// The look ahead takes every point for one on a screen. The input layer
    /// does not.
    pub any_point: bool,
    /// The person is using mouse or keyboard at the last looks.
    pub active: Arc<std::sync::atomic::AtomicBool>,
    /// The windows and the app of a control that is clicked.
    pub stage: Option<Arc<dyn Stage>>,
    /// Brings a window to the front instead of the system. It asks the
    /// question it is given before that.
    pub brings: Option<Arc<Brings>>,
    /// How often it was put together what the watcher is told.
    pub notices: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
pub(crate) type Brings = dyn Fn(&dyn Fn() -> Result<()>) -> Result<()> + Send + Sync;

/// What a click on a control asks of the desktop and of the app, and the
/// input it sends there, for a unit test to answer.
#[cfg(test)]
pub(crate) trait Stage: Send + Sync {
    /// The window in front, and the one at a point.
    fn front(&self) -> u64;
    fn window_at(&self, at: (i32, i32)) -> u64;
    /// Is this the window of the control or one that it owns?
    fn owned(&self, window: u64) -> bool;
    /// An error while the person holds a mouse button.
    fn no_button_down(&self) -> Result<()>;
    /// Can the window be read right now?
    fn reads(&self) -> bool;
    /// Is the control one of Chromium?
    fn chromium(&self) -> bool;
    fn place(&self) -> Result<deskhawk_core::Rect>;
    fn answer(&self, at: Option<(i32, i32)>) -> Result<crate::place::Answer>;
    /// What the window says is at a point.
    fn hit_test(&self) -> Option<usize>;
    /// Look for the page of the control.
    fn page(&self) -> Result<bool>;
    /// Give the focus to the page, or to the control.
    fn focus(&self, page: bool) -> Result<()>;
    /// The click. `goes_out` as in [`deskhawk_input::click_telling`].
    fn press(&self, at: (i32, i32), goes_out: &dyn Fn()) -> Result<()>;
}

/// The threads that end when the desktop is dropped.
pub(crate) struct Threads {
    win_events: WinEvents,
    refresher_done: mpsc::Receiver<()>,
}

/// How long a window has to show that it takes messages.
const ANSWER_MS: u32 = 500;

/// Does the window take messages? The system can read a hung window without
/// an error and see its frame only, so before something is called absent the
/// window has to answer. The ghost window that the system puts in the place of
/// a hung one can answer, and has none of its controls.
pub(crate) fn answered(info: &WindowInfo) -> Result<()> {
    let hwnd = winlist::hwnd_of(info.id);
    if !winlist::hangs(info.id) && uia::answers(hwnd, ANSWER_MS) {
        Ok(())
    } else if winlist::exists(info.id) {
        Err(Error::timeout("the app does not answer"))
    } else {
        Err(Error::not_found("the window closed"))
    }
}

#[cfg(test)]
impl Engine {
    /// An engine without hooks and events. It keeps a stop by itself.
    pub fn bare() -> Engine {
        let timeline = Arc::new(Timeline::new(64));
        Engine {
            cfg: WinConfig::default(),
            pool: Pool::start(1500).unwrap(),
            signals: Arc::new(Signals::new()),
            scene: Mutex::new(Scene::default()),
            guard: None,
            turn: Turn::default(),
            surfaces: Surfaces::new(Arc::clone(&timeline)),
            timeline,
            watcher: WatcherSlot::default(),
            halted: Arc::default(),
            uia_events: Mutex::new(None),
            stand_in: StandIn::default(),
        }
    }
}

impl Engine {
    pub fn start(cfg: WinConfig) -> Result<(Arc<Engine>, Threads)> {
        // Every rectangle this process reads is in physical pixels from here on.
        deskhawk_input::ensure_dpi_aware();

        // The guard is required. The one exception is a build of
        // deskhawk-input that has no guard yet (it reports Unsupported);
        // that build cannot send real input either.
        let guard = match Guard::start(cfg.guard.clone()) {
            Ok(g) => Some(g),
            Err(e) if e.code == ErrorCode::Unsupported => {
                debug(|| "guard not available in this build of deskhawk-input".to_string());
                None
            }
            Err(e) => return Err(e),
        };

        let pool = Pool::start(cfg.read_deadline_ms)?;
        let timeline = Arc::new(Timeline::new(cfg.timeline_capacity));
        let signals = Arc::new(Signals::new());
        let uia_events = if cfg.track_events {
            match pool.automation() {
                Some(automation) => UiaEvents::start(automation, Arc::clone(&signals)).ok(),
                None => None,
            }
        } else {
            None
        };
        let win_events = WinEvents::start(Arc::clone(&timeline), Arc::clone(&signals))?;

        let surfaces = Surfaces::new(Arc::clone(&timeline));
        let engine = Arc::new(Engine {
            cfg,
            pool,
            timeline,
            signals,
            scene: Mutex::new(Scene::default()),
            guard,
            turn: Turn::default(),
            surfaces,
            watcher: WatcherSlot::default(),
            halted: Arc::default(),
            uia_events: Mutex::new(uia_events),
            #[cfg(test)]
            stand_in: StandIn::default(),
        });

        let (done_tx, done_rx) = mpsc::channel::<()>();
        let for_thread = Arc::clone(&engine);
        std::thread::Builder::new()
            .name("deskhawk-refresh".into())
            .spawn(move || {
                for_thread.refresher();
                drop(for_thread);
                let _ = done_tx.send(());
            })
            .map_err(|e| Error::os(format!("cannot start the refresh thread: {e}")))?;

        Ok((
            engine,
            Threads {
                win_events,
                refresher_done: done_rx,
            },
        ))
    }

    /// End the threads. Called once, when the desktop is dropped.
    pub fn shutdown(&self, threads: Option<Threads>) {
        self.watcher.set(None);
        self.surfaces.shutdown();
        self.signals.close();
        self.timeline.wake_all();
        if let Some(t) = threads {
            drop(t.win_events);
            let _ = t.refresher_done.recv_timeout(Duration::from_secs(2));
        }
        let events = lock(&self.uia_events).take();
        drop(events);
        let models: Vec<WindowModel> = {
            let mut scene = lock(&self.scene);
            scene.tracked.clear();
            scene.models.drain().map(|(_, m)| m).collect()
        };
        self.pool
            .dispose(models.into_iter().map(|m| m.handles).collect::<Vec<_>>());
        self.pool.close();
    }

    fn read_deadline(&self) -> Duration {
        Duration::from_millis(self.cfg.read_deadline_ms.max(50))
    }

    // ------------------------------------------------------------- stopping

    pub fn stop(&self, reason: &str) {
        match &self.guard {
            Some(g) => g.stop(reason),
            None => {
                let mut halted = lock(&self.halted);
                if halted.is_none() {
                    *halted = Some(reason.to_string());
                }
            }
        }
    }

    pub fn stop_key_presses(&self) -> u64 {
        self.guard.as_ref().map_or(0, |g| g.hotkey_presses())
    }

    /// `Some(reason)` once stopped.
    pub fn stopped(&self) -> Option<String> {
        match &self.guard {
            Some(g) if g.stopped() => {
                Some(g.stop_reason().unwrap_or_else(|| "stopped".to_string()))
            }
            Some(_) => None,
            None => lock(&self.halted).clone(),
        }
    }

    pub fn status(&self) -> Status {
        let stopped = self.stopped();
        let paused = match &self.guard {
            Some(g) => g.user_active_within(self.cfg.guard.pause_ms),
            None => false,
        };
        let mut capabilities: Vec<String> = [
            "see", "find", "act", "wait", "look", "timeline", "colors", "marks", "pixels",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if lock(&self.uia_events).is_some() {
            capabilities.push("events".to_string());
        }
        if let Some(guard) = &self.guard {
            capabilities.push("guard".to_string());
            // Only when the key is really in force: another program may hold
            // the same hotkey, the configuration may have none, and a stopped
            // guard has given it up.
            if guard.hotkey_registered() {
                capabilities.push("stop_key".to_string());
            }
        }
        Status {
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: "windows".to_string(),
            state: if stopped.is_some() {
                RunState::Stopped
            } else if paused {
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

    // ---------------------------------------------------------------- reads

    /// Read a window from the app and put the result in the model. For a
    /// tracked window the differences from the previous read enter the
    /// timeline.
    pub fn refresh(&self, info: &WindowInfo) -> Result<ReadSummary> {
        if !info.accessible {
            return Err(Error::new(
                ErrorCode::NoAccess,
                "the window belongs to a more privileged process",
            ));
        }
        let deadline = self.read_deadline();
        let gate = self.pool.gate(info.pid, deadline, deadline)?;
        let id = info.id;
        // This read sees everything signalled so far.
        self.signals.begin_read(id);
        let read = move |uia: &crate::pool::Uia| uia::read_window(uia, winlist::hwnd_of(id));
        let mut out = self
            .pool
            .run_gated(&gate, deadline, read)
            .map_err(|e| self.window_error(id, e))?;

        let mut woke = false;
        if out.nodes.len() < CHROMIUM_STUB
            && !self.woke_chromium(id)
            && winlist::class_name(winlist::hwnd_of(id)).starts_with("Chrome_WidgetWin")
        {
            // The first read asked Chromium to build its tree; give it a moment.
            woke = true;
            std::thread::sleep(CHROMIUM_RETRY);
            self.pool.renew_gate(info.pid, deadline);
            if let Ok(second) = self.pool.run_gated(&gate, deadline, read) {
                let first = std::mem::replace(&mut out, second);
                self.pool.dispose(first.handles);
            }
        }
        if !winlist::exists(id) {
            // The window closed while it was being read; its model must not come back.
            self.pool.dispose(out.handles);
            return Err(Error::not_found("the window closed"));
        }
        let summary = self.commit(info, out, woke);
        drop(gate);
        Ok(summary)
    }

    /// A read that failed because the window went away is "not found".
    fn window_error(&self, id: u64, e: Error) -> Error {
        e.of_window(|| Some(winlist::exists(id)))
    }

    fn woke_chromium(&self, id: u64) -> bool {
        lock(&self.scene)
            .models
            .get(&id)
            .is_some_and(|m| m.woke_chromium)
    }

    /// Replace the window's model with a fresh read.
    fn commit(&self, info: &WindowInfo, out: ReadOut, woke: bool) -> ReadSummary {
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
        let (generation, changes, woke_before) = match &old {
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
                    old.woke_chromium,
                )
            }
            None => (1, Vec::new(), false),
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
                woke_chromium: woke || woke_before,
            },
        );
        let evicted = Self::evict(&mut scene);
        let found = changes.len();
        if tracked && found > 0 {
            // Pushed under the scene lock so two commits of one window
            // cannot enter the timeline out of order.
            self.timeline.push_all(info.id, changes);
        }
        drop(scene);

        // Release the previous read's elements on a worker, not here.
        let mut garbage: Vec<Vec<Mta<IUIAutomationElement>>> = evicted;
        if let Some(old) = old {
            garbage.push(old.handles);
        }
        if !garbage.is_empty() {
            self.pool.dispose(garbage);
        }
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
    fn evict(scene: &mut Scene) -> Vec<Vec<Mta<IUIAutomationElement>>> {
        let mut out = Vec::new();
        while scene.models.len() > MODEL_CAP {
            let victim = scene
                .models
                .iter()
                .filter(|(id, _)| !scene.tracked.contains(id))
                .min_by_key(|(_, m)| m.last_used)
                .map(|(id, _)| *id);
            let Some(id) = victim else { break };
            if let Some(m) = scene.models.remove(&id) {
                out.push(m.handles);
            }
            scene.refs.forget_window(id);
        }
        out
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
            if winlist::exists(id) {
                let _ = self.ensure_polled(&winlist::window_info_one(winlist::hwnd_of(id)));
            }
        }
    }

    /// Read a window by id right now, whatever the model says.
    pub fn force_read(&self, id: u64) -> Result<ReadSummary> {
        if !winlist::exists(id) {
            return Err(Error::not_found("the window closed"));
        }
        let info = winlist::window_info_one(winlist::hwnd_of(id));
        self.refresh(&info)
    }

    // ------------------------------------------------------------- tracking

    /// Make a window tracked: it gets event handlers and is re-read when
    /// something in it changes.
    pub fn track(&self, id: u64) {
        let (list, added, dropped) = {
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
            (scene.tracked.clone(), id, dropped)
        };
        self.signals.set_tracked(&list);
        if let Some(events) = lock(&self.uia_events).as_ref() {
            events.track(added);
            if let Some(d) = dropped {
                events.untrack(d);
            }
        }
    }

    /// A window closed: drop its model, its refs and its tracking.
    pub fn forget_window(&self, id: u64) {
        self.surfaces.forget(id);
        let (model, list, was_tracked) = {
            let mut scene = lock(&self.scene);
            let model = scene.models.remove(&id);
            scene.refs.forget_window(id);
            let was_tracked = scene.tracked.contains(&id);
            scene.tracked.retain(|w| *w != id);
            (model, scene.tracked.clone(), was_tracked)
        };
        if was_tracked {
            self.signals.set_tracked(&list);
            if let Some(events) = lock(&self.uia_events).as_ref() {
                events.untrack(id);
            }
        }
        if let Some(m) = model {
            self.pool.dispose(m.handles);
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
                        if !winlist::exists(id) {
                            self.forget_window(id);
                            continue;
                        }
                        let info = winlist::window_info_one(winlist::hwnd_of(id));
                        match self.refresh(&info) {
                            // A signal that led to a read with nothing new
                            // counts against the window; see `events::Signals`.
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
        if !winlist::exists(target.window) {
            let window = target.window;
            self.pool.dispose(target.handle);
            self.forget_window(window);
            return Err(Error::stale(format!("{r} is gone: its window closed")));
        }
        Ok(target)
    }

    // ------------------------------------------------------------------ see

    pub fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let info = winlist::resolve(window)?;
        let read_ms = self.ensure_current(&info)?;
        self.track(info.id);
        let max = if opts.max == 0 {
            DEFAULT_SEE_MAX
        } else {
            opts.max
        };
        let (mut elements, mut cut, generation, mut total, truncated, has_tree) = {
            let scene = lock(&self.scene);
            let model = scene
                .models
                .get(&info.id)
                .ok_or_else(|| Error::not_found("the window closed"))?;
            let (elements, cut) = scene::filter(&model.elements, opts.scope, max, opts.offscreen);
            (
                elements,
                cut,
                model.generation,
                model.elements.len(),
                model.truncated,
                model.has_tree,
            )
        };
        if !info.minimized {
            let pictured = self.picture_items(info.id, true).unwrap_or_default();
            total += pictured.len();
            for item in pictured {
                if opts.scope == Scope::Text && item.role != "text" {
                    continue;
                }
                if elements.len() >= max {
                    cut = true;
                    break;
                }
                elements.push(item);
            }
        }
        Ok(Snapshot {
            window: info,
            generation,
            elements,
            total,
            truncated: cut || truncated,
            read_ms,
            has_tree,
        })
    }

    /// What the picture of a window shows, for a window whose tree says
    /// nothing worth using. `start` begins reading the picture when that
    /// has not happened yet; without it only a window already being read
    /// answers. A window that has a tree has no picture items, and one that
    /// gained a tree stops being read. An error says that the picture could not
    /// be read or, without `start`, that nobody reads it.
    pub(crate) fn picture_items(&self, id: u64, start: bool) -> Result<Vec<Element>> {
        let bare = lock(&self.scene)
            .models
            .get(&id)
            .is_some_and(|m| !m.has_tree);
        if !bare {
            if self.surfaces.watching(id) {
                self.surfaces.forget(id);
            }
            return Ok(Vec::new());
        }
        if start {
            self.surfaces.items(id)
        } else {
            let unread = "it tells of no controls, and its picture is read only when you name it";
            let known = self.surfaces.known(id);
            known.ok_or_else(|| Error::unsupported(unread))
        }
    }

    // ----------------------------------------------------------------- wait

    /// The windows a condition looks at. `All` means the tracked windows
    /// and the foreground window here: a wait re-reads them every time it
    /// checks, and reading every window on the desktop that often would
    /// cost more than it finds. `Focused` means the focused window and then
    /// the listed windows that own it: the focus can be in a dialog or a
    /// bubble while what the caller waits for is in the main window.
    fn probe_windows(&self, sel: &WindowSel) -> Vec<WindowInfo> {
        match sel {
            WindowSel::All => {
                let mut ids = lock(&self.scene).tracked.clone();
                let front = winlist::foreground();
                if front != 0 && !ids.contains(&front) {
                    ids.push(front);
                }
                ids.into_iter()
                    .filter(|id| winlist::exists(*id))
                    .map(|id| winlist::window_info_one(winlist::hwnd_of(id)))
                    .collect()
            }
            one => {
                let Ok(info) = winlist::resolve(one) else {
                    return Vec::new();
                };
                let owners = match one {
                    WindowSel::Focused => listed_owners(info.id, winlist::owner_of, |id| {
                        winlist::passes_filter(winlist::hwnd_of(id))
                    }),
                    _ => Vec::new(),
                };
                let owners = owners
                    .into_iter()
                    .map(|id| winlist::window_info_one(winlist::hwnd_of(id)));
                std::iter::once(info).chain(owners).collect()
            }
        }
    }

    /// Does any element of the probed windows satisfy `test`? Windows are
    /// read again first. `None` when none does and one could not be read.
    fn any_element(&self, sel: &WindowSel, test: &dyn Fn(&Element) -> bool) -> Option<bool> {
        let windows = self.probe_windows(sel).into_iter().enumerate();
        look_through(windows, |(nth, info)| {
            // The one window asked for. The owners of the focused window come
            // after it and are only read.
            let single = nth == 0 && !matches!(sel, WindowSel::All);
            self.ensure_polled(&info)?;
            if single {
                self.track(info.id);
            }
            {
                let scene = lock(&self.scene);
                let model = scene.models.get(&info.id);
                if model.is_some_and(|m| m.elements.iter().any(test)) {
                    return Ok(true);
                }
                if model.is_some_and(|m| m.truncated) {
                    return Err(Error::cut_read());
                }
            }
            // One named window starts being read by its picture when its
            // tree says nothing; of the others, only those already read that
            // way are looked at.
            match self.picture_items(info.id, single) {
                Ok(items) if items.iter().any(test) => return Ok(true),
                Err(e) if single => return Err(e),
                _ => {}
            }
            answered(&info).map(|()| false)
        })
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
                found == Some(*present)
            }
            WaitUntil::Text { contains, window } => {
                let needle = contains.to_lowercase();
                let found = self.any_element(window, &|e| {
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
            } => winlist::any_title_contains(title_contains) == *present,
        }
    }

    pub fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        until.check()?;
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
        match &query.window {
            WindowSel::All => Ok(winlist::list_windows()),
            one => Ok(vec![winlist::resolve(one)?]),
        }
    }
}
