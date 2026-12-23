//! Where changes come from: WinEvents for every window, and UI Automation
//! events for tracked windows.
//!
//! Window-level changes (opened, closed, focused, title, moved, minimized,
//! restored) go straight into the timeline from the WinEvent thread.
//! Everything inside a window is only a *signal*: an event marks the
//! tracked window dirty, the engine re-reads it after a short debounce and
//! the diff is what enters the timeline. A missed or spurious event can
//! therefore not corrupt the model.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::{ChangeKind, Error, Rect, Result};
use deskhawk_scene::timeline::Timeline;
use windows::core::{IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT};
use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED, SAFEARRAY,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, PostThreadMessageW, SetTimer, TranslateMessage,
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_OBJECT_VALUECHANGE,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, MSG,
    OBJID_CARET, OBJID_CURSOR, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_QUIT, WM_TIMER,
};

use crate::pool::Mta;
use crate::winlist;

/// A dirty window is re-read this long after the first signal.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(40);
/// After this many re-reads in a row that found nothing new...
const QUIET_READS: u32 = 3;
/// ...signals for that window are answered this slowly, so an app that
/// fires events without changing does not keep the engine busy.
const SLOW_DEBOUNCE: Duration = Duration::from_millis(200);
/// How much of a wait is slept exactly instead of waited on a condition variable.
const COARSE_WAIT: Duration = Duration::from_millis(20);
/// A moving window gets at most one timeline entry per this long.
const MOVE_COALESCE: Duration = Duration::from_millis(250);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The guarded data is plain bookkeeping that stays consistent across a panic.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ------------------------------------------------------------------ signals

/// The dirty marks of tracked windows. Event threads write, the engine's
/// refresher reads.
pub(crate) struct Signals {
    inner: Mutex<SignalsInner>,
    wake: Condvar,
    tracked_count: AtomicUsize,
    last_focus: AtomicU64,
}

#[derive(Default)]
struct SignalsInner {
    tracked: Vec<u64>,
    /// Window to the instant it should be re-read.
    due: HashMap<u64, Instant>,
    /// Window to the number of re-reads in a row that found no change.
    quiet_reads: HashMap<u64, u32>,
    /// Windows that closed and whose models should be dropped.
    gone: Vec<u64>,
    closed: bool,
}

/// What the refresher should do next.
pub(crate) enum Work {
    Refresh(Vec<u64>),
    Gone(Vec<u64>),
    Shutdown,
}

impl Signals {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SignalsInner::default()),
            wake: Condvar::new(),
            tracked_count: AtomicUsize::new(0),
            last_focus: AtomicU64::new(0),
        }
    }

    pub fn tracked_count(&self) -> usize {
        self.tracked_count.load(Ordering::Relaxed)
    }

    pub fn set_tracked(&self, list: &[u64]) {
        let mut inner = lock(&self.inner);
        inner.tracked = list.to_vec();
        inner.due.retain(|w, _| list.contains(w));
        inner.quiet_reads.retain(|w, _| list.contains(w));
        self.tracked_count.store(list.len(), Ordering::Relaxed);
    }

    /// Mark a tracked window dirty. Does nothing for other windows.
    pub fn mark(&self, window: u64) {
        if self.tracked_count() == 0 {
            return;
        }
        let mut inner = lock(&self.inner);
        if !inner.tracked.contains(&window) || inner.due.contains_key(&window) {
            return;
        }
        let delay = if inner.quiet_reads.get(&window).copied().unwrap_or(0) >= QUIET_READS {
            SLOW_DEBOUNCE
        } else {
            DEBOUNCE
        };
        inner.due.insert(window, Instant::now() + delay);
        drop(inner);
        self.wake.notify_all();
    }

    /// Mark the tracked window an inner window belongs to: its top-level
    /// window or, for a dialog or a menu, that window's owner.
    pub fn mark_related(&self, hwnd: HWND) {
        if self.tracked_count() == 0 {
            return;
        }
        let root = winlist::root_of(hwnd);
        if root != 0 {
            self.mark(root);
        }
        let owner = winlist::root_owner_of(hwnd);
        if owner != 0 && owner != root {
            self.mark(owner);
        }
    }

    /// Keyboard focus moved somewhere: the window that has it now and the
    /// one that had it before both changed.
    pub fn mark_focus(&self) {
        if self.tracked_count() == 0 {
            return;
        }
        let now = winlist::foreground();
        let before = self.last_focus.swap(now, Ordering::Relaxed);
        if now != 0 {
            self.mark(now);
            let owner = winlist::root_owner_of(winlist::hwnd_of(now));
            if owner != 0 && owner != now {
                self.mark(owner);
            }
        }
        if before != 0 && before != now {
            self.mark(before);
        }
    }

    /// Is a re-read of this window waiting to happen?
    pub fn is_due(&self, window: u64) -> bool {
        lock(&self.inner).due.contains_key(&window)
    }

    /// A read of this window is about to start: it will see everything that
    /// was signalled up to now, so the pending mark is dropped. A signal
    /// that arrives while the read runs sets a new one.
    pub fn begin_read(&self, window: u64) {
        if self.tracked_count() == 0 {
            return;
        }
        lock(&self.inner).due.remove(&window);
    }

    /// A re-read happened: note whether it found anything.
    pub fn report(&self, window: u64, changed: bool) {
        let mut inner = lock(&self.inner);
        if !inner.tracked.contains(&window) {
            return;
        }
        if changed {
            inner.quiet_reads.remove(&window);
        } else {
            *inner.quiet_reads.entry(window).or_insert(0) += 1;
        }
    }

    pub fn note_gone(&self, window: u64) {
        let mut inner = lock(&self.inner);
        inner.gone.push(window);
        drop(inner);
        self.wake.notify_all();
    }

    /// Block until a window is due for a re-read, a window closed, or shutdown.
    pub fn next(&self) -> Work {
        let mut inner = lock(&self.inner);
        loop {
            if inner.closed {
                return Work::Shutdown;
            }
            if !inner.gone.is_empty() {
                return Work::Gone(std::mem::take(&mut inner.gone));
            }
            let now = Instant::now();
            let ready: Vec<u64> = inner
                .due
                .iter()
                .filter(|(_, at)| **at <= now)
                .map(|(w, _)| *w)
                .collect();
            if !ready.is_empty() {
                for w in &ready {
                    inner.due.remove(w);
                }
                return Work::Refresh(ready);
            }
            let Some(wait) = inner
                .due
                .values()
                .min()
                .map(|at| at.saturating_duration_since(now))
            else {
                let (guard, _) = self
                    .wake
                    .wait_timeout(inner, Duration::from_secs(3600))
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner = guard;
                continue;
            };
            // A timed wait on a condition variable can come back a scheduler
            // tick (about 16 ms) late on Windows, which is a large part of a
            // 40 ms debounce. A sleep is exact, so the last stretch is slept
            // in slices with the lock released.
            if wait > COARSE_WAIT {
                let (guard, _) = self
                    .wake
                    .wait_timeout(inner, wait - COARSE_WAIT)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner = guard;
            } else {
                drop(inner);
                std::thread::sleep(
                    wait.clamp(Duration::from_micros(200), Duration::from_millis(2)),
                );
                inner = lock(&self.inner);
            }
        }
    }

    pub fn close(&self) {
        lock(&self.inner).closed = true;
        self.wake.notify_all();
    }
}

// ----------------------------------------------------------- WinEvent thread

struct Known {
    title: String,
    app: String,
    rect: Rect,
    last_move: Instant,
    move_pending: bool,
}

struct HookCtx {
    timeline: Arc<Timeline>,
    signals: Arc<Signals>,
    known: HashMap<u64, Known>,
    last_foreground: u64,
    timer: usize,
}

thread_local! {
    static HOOK: RefCell<Option<HookCtx>> = const { RefCell::new(None) };
}

impl HookCtx {
    fn remember(&mut self, hwnd: HWND) -> (String, String) {
        let info = winlist::window_info_one(hwnd);
        let pair = (info.title.clone(), info.app.clone());
        self.known.insert(
            info.id,
            Known {
                title: info.title,
                app: info.app,
                rect: info.rect,
                last_move: Instant::now() - MOVE_COALESCE,
                move_pending: false,
            },
        );
        pair
    }

    /// A window that passes the filter and was not known before has opened.
    fn maybe_opened(&mut self, hwnd: HWND) {
        let id = winlist::id_of(hwnd);
        if self.known.contains_key(&id) || !winlist::passes_filter(hwnd) {
            return;
        }
        let (title, app) = self.remember(hwnd);
        self.timeline
            .push(id, ChangeKind::WindowOpened { title, app });
    }

    fn closed(&mut self, id: u64) {
        if let Some(k) = self.known.remove(&id) {
            self.timeline.push(
                id,
                ChangeKind::WindowClosed {
                    title: k.title,
                    app: k.app,
                },
            );
            self.signals.note_gone(id);
        }
    }

    fn handle(&mut self, event: u32, hwnd: HWND, id_object: i32, id_child: i32) {
        if hwnd.is_invalid() || id_object == OBJID_CURSOR.0 {
            return;
        }
        // Anything that happens inside a tracked window is a reason to read it again.
        if id_object != OBJID_CARET.0 && self.signals.tracked_count() > 0 {
            let inside = match event {
                EVENT_OBJECT_LOCATIONCHANGE => id_object == OBJID_WINDOW.0,
                e => (EVENT_OBJECT_DESTROY..=EVENT_OBJECT_VALUECHANGE).contains(&e),
            };
            if inside {
                self.signals.mark_related(hwnd);
            }
        }
        if id_object != OBJID_WINDOW.0 || id_child != 0 {
            return;
        }
        let id = winlist::id_of(hwnd);
        match event {
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => self.maybe_opened(hwnd),
            EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY | EVENT_OBJECT_CLOAKED => self.closed(id),
            EVENT_OBJECT_NAMECHANGE => {
                if self.known.contains_key(&id) {
                    let now = winlist::title(hwnd);
                    if let Some(k) = self.known.get_mut(&id) {
                        if k.title != now && !now.is_empty() {
                            let from = std::mem::replace(&mut k.title, now.clone());
                            self.timeline
                                .push(id, ChangeKind::WindowTitle { from, to: now });
                        }
                    }
                } else {
                    self.maybe_opened(hwnd);
                }
            }
            EVENT_SYSTEM_FOREGROUND => {
                // Some apps report one of their controls here, not the window.
                let root = winlist::root_of(hwnd);
                let id = if root != 0 { root } else { id };
                let hwnd = winlist::hwnd_of(id);
                // Every other change is told of listed windows only.
                if self.last_foreground == id || winlist::is_own_window(id) {
                    return;
                }
                self.last_foreground = id;
                self.maybe_opened(hwnd);
                let (title, app) = match self.known.get(&id) {
                    Some(k) => (k.title.clone(), k.app.clone()),
                    None => {
                        let info = winlist::window_info_one(hwnd);
                        (info.title, info.app)
                    }
                };
                self.timeline
                    .push(id, ChangeKind::WindowFocused { title, app });
                self.signals.mark_focus();
            }
            EVENT_OBJECT_LOCATIONCHANGE => {
                if !self.known.contains_key(&id) {
                    return;
                }
                let rect = winlist::window_rect(hwnd);
                let mut need_timer = false;
                if let Some(k) = self.known.get_mut(&id) {
                    if k.rect == rect {
                        return;
                    }
                    k.rect = rect;
                    if k.last_move.elapsed() >= MOVE_COALESCE {
                        k.last_move = Instant::now();
                        k.move_pending = false;
                        self.timeline.push(id, ChangeKind::WindowMoved { rect });
                    } else {
                        k.move_pending = true;
                        need_timer = true;
                    }
                }
                if need_timer && self.timer == 0 {
                    // SAFETY: a thread timer with no window and no callback; it posts WM_TIMER to this thread's queue.
                    self.timer = unsafe { SetTimer(None, 0, 50, None) };
                }
            }
            EVENT_SYSTEM_MINIMIZESTART if self.known.contains_key(&id) => {
                self.timeline.push(id, ChangeKind::WindowMinimized);
            }
            EVENT_SYSTEM_MINIMIZEEND if self.known.contains_key(&id) => {
                self.timeline.push(id, ChangeKind::WindowRestored);
            }
            _ => {}
        }
    }

    /// Emit the last position of windows whose moves were held back.
    fn flush_moves(&mut self) {
        let mut still_pending = false;
        for (id, k) in self.known.iter_mut() {
            if !k.move_pending {
                continue;
            }
            if k.last_move.elapsed() >= MOVE_COALESCE {
                k.move_pending = false;
                k.last_move = Instant::now();
                self.timeline
                    .push(*id, ChangeKind::WindowMoved { rect: k.rect });
            } else {
                still_pending = true;
            }
        }
        if !still_pending && self.timer != 0 {
            // SAFETY: the id came from SetTimer on this thread.
            unsafe {
                let _ = KillTimer(None, self.timer);
            }
            self.timer = 0;
        }
    }
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    HOOK.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(ctx) = slot.as_mut() {
                ctx.handle(event, hwnd, id_object, id_child);
            }
        }
    });
}

/// The thread that receives WinEvents. Dropping it ends the thread.
pub(crate) struct WinEvents {
    thread_id: u32,
    done: mpsc::Receiver<()>,
}

impl WinEvents {
    pub fn start(timeline: Arc<Timeline>, signals: Arc<Signals>) -> Result<WinEvents> {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32>>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("deskhawk-winevents".into())
            .spawn(move || {
                // Every window that is on screen now is known from the start,
                // so only later arrivals count as opened.
                let mut ctx = HookCtx {
                    timeline,
                    signals,
                    known: HashMap::new(),
                    last_foreground: winlist::foreground(),
                    timer: 0,
                };
                for id in winlist::list_handles() {
                    ctx.remember(winlist::hwnd_of(id));
                }
                HOOK.with(|cell| *cell.borrow_mut() = Some(ctx));

                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                // SAFETY: out-of-context hooks with a callback that lives for
                // the whole program; they are removed below on this thread.
                let hooks = unsafe {
                    [
                        SetWinEventHook(
                            EVENT_SYSTEM_FOREGROUND,
                            EVENT_SYSTEM_MINIMIZEEND,
                            None,
                            Some(on_win_event),
                            0,
                            0,
                            flags,
                        ),
                        SetWinEventHook(
                            EVENT_OBJECT_DESTROY,
                            EVENT_OBJECT_VALUECHANGE,
                            None,
                            Some(on_win_event),
                            0,
                            0,
                            flags,
                        ),
                        SetWinEventHook(
                            EVENT_OBJECT_CLOAKED,
                            EVENT_OBJECT_UNCLOAKED,
                            None,
                            Some(on_win_event),
                            0,
                            0,
                            flags,
                        ),
                    ]
                };
                if hooks.iter().any(|h| h.is_invalid()) {
                    for h in hooks.iter().filter(|h| !h.is_invalid()) {
                        // SAFETY: a hook handle returned above.
                        unsafe {
                            let _ = UnhookWinEvent(*h);
                        }
                    }
                    HOOK.with(|cell| *cell.borrow_mut() = None);
                    let _ = ready_tx.send(Err(Error::os("SetWinEventHook failed")));
                    return;
                }
                // SAFETY: no arguments.
                let _ = ready_tx.send(Ok(unsafe { GetCurrentThreadId() }));

                let mut msg = MSG::default();
                // SAFETY: a plain message loop on this thread; `msg` is a valid out pointer.
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                            HOOK.with(|cell| {
                                if let Ok(mut slot) = cell.try_borrow_mut() {
                                    if let Some(ctx) = slot.as_mut() {
                                        ctx.flush_moves();
                                    }
                                }
                            });
                            continue;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    for h in hooks {
                        let _ = UnhookWinEvent(h);
                    }
                }
                HOOK.with(|cell| *cell.borrow_mut() = None);
                let _ = done_tx.send(());
            })
            .map_err(|e| Error::os(format!("cannot start the event thread: {e}")))?;
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(thread_id)) => Ok(WinEvents {
                thread_id,
                done: done_rx,
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::timeout("the event thread did not start")),
        }
    }
}

impl Drop for WinEvents {
    fn drop(&mut self) {
        // SAFETY: posting WM_QUIT to a thread id; a dead thread makes it fail harmlessly.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        let _ = self.done.recv_timeout(Duration::from_millis(500));
    }
}

// ------------------------------------------------- UI Automation event thread

// The event handlers are small COM objects written by hand. The `implement`
// macro of the `windows` crate would do this, but it needs `windows-core` as
// a direct dependency and this crate may not add one.

/// One handler object. It answers to `IUnknown`, to the one handler
/// interface whose vtable it carries, and to the agile marker.
#[repr(C)]
struct Handler {
    /// Must stay first: COM finds the vtable through the object pointer.
    vtbl: *const core::ffi::c_void,
    iid: GUID,
    refs: AtomicU32,
    /// The tracked window this handler reports for; 0 for the focus handler.
    window: u64,
    signals: Arc<Signals>,
}

/// `IAgileObject`: the object may be called from any thread as it is.
const IID_AGILE: GUID = GUID::from_u128(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);

unsafe extern "system" fn handler_query(
    this: *mut core::ffi::c_void,
    iid: *const GUID,
    out: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM only calls this through a reference it holds, so `this`
    // is a live `Handler`; the two other pointers were checked above.
    unsafe {
        let me = &*(this as *const Handler);
        let wanted = *iid;
        if wanted == IUnknown::IID || wanted == me.iid || wanted == IID_AGILE {
            me.refs.fetch_add(1, Ordering::Relaxed);
            *out = this;
            HRESULT(0)
        } else {
            *out = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn handler_add_ref(this: *mut core::ffi::c_void) -> u32 {
    // SAFETY: `this` is a live `Handler` (see `handler_query`).
    unsafe {
        (*(this as *const Handler))
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

unsafe extern "system" fn handler_release(this: *mut core::ffi::c_void) -> u32 {
    // SAFETY: `this` is a live `Handler`; when the last reference goes, the
    // box made in `new_handler` is taken back and freed exactly once.
    unsafe {
        let left = (*(this as *const Handler))
            .refs
            .fetch_sub(1, Ordering::AcqRel)
            - 1;
        if left == 0 {
            drop(Box::from_raw(this as *mut Handler));
        }
        left
    }
}

/// Run a handler body. Nothing in it should panic; if it ever does, the
/// panic must not cross into UI Automation's thread.
unsafe fn with_handler(this: *mut core::ffi::c_void, body: impl FnOnce(&Handler)) -> HRESULT {
    // SAFETY: `this` is a live `Handler` (see `handler_query`).
    let me = unsafe { &*(this as *const Handler) };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(me)));
    HRESULT(0)
}

unsafe extern "system" fn on_structure_changed(
    this: *mut core::ffi::c_void,
    _sender: *mut core::ffi::c_void,
    _change: StructureChangeType,
    _runtime_id: *const SAFEARRAY,
) -> HRESULT {
    // SAFETY: forwarded as received.
    unsafe { with_handler(this, |me| me.signals.mark(me.window)) }
}

unsafe extern "system" fn on_property_changed(
    this: *mut core::ffi::c_void,
    _sender: *mut core::ffi::c_void,
    _property: UIA_PROPERTY_ID,
    value: VARIANT,
) -> HRESULT {
    // The caller owns the value and clears it; it must not be cleared here too.
    std::mem::forget(value);
    // SAFETY: forwarded as received.
    unsafe { with_handler(this, |me| me.signals.mark(me.window)) }
}

unsafe extern "system" fn on_focus_changed(
    this: *mut core::ffi::c_void,
    _sender: *mut core::ffi::c_void,
) -> HRESULT {
    // SAFETY: forwarded as received.
    unsafe { with_handler(this, |me| me.signals.mark_focus()) }
}

const HANDLER_UNKNOWN: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: handler_query,
    AddRef: handler_add_ref,
    Release: handler_release,
};

static STRUCTURE_VTBL: IUIAutomationStructureChangedEventHandler_Vtbl =
    IUIAutomationStructureChangedEventHandler_Vtbl {
        base__: HANDLER_UNKNOWN,
        HandleStructureChangedEvent: on_structure_changed,
    };
static PROPERTY_VTBL: IUIAutomationPropertyChangedEventHandler_Vtbl =
    IUIAutomationPropertyChangedEventHandler_Vtbl {
        base__: HANDLER_UNKNOWN,
        HandlePropertyChangedEvent: on_property_changed,
    };
static FOCUS_VTBL: IUIAutomationFocusChangedEventHandler_Vtbl =
    IUIAutomationFocusChangedEventHandler_Vtbl {
        base__: HANDLER_UNKNOWN,
        HandleFocusChangedEvent: on_focus_changed,
    };

/// Make a handler object. `vtbl` must be the vtable of interface `I`.
unsafe fn new_handler<I: Interface>(
    vtbl: *const core::ffi::c_void,
    window: u64,
    signals: &Arc<Signals>,
) -> I {
    let object = Box::new(Handler {
        vtbl,
        iid: I::IID,
        refs: AtomicU32::new(1),
        window,
        signals: Arc::clone(signals),
    });
    // SAFETY: the object starts with a vtable for `I` (the caller's promise)
    // and holds one reference, which the returned interface takes over.
    unsafe { I::from_raw(Box::into_raw(object) as *mut core::ffi::c_void) }
}

fn structure_handler(
    window: u64,
    signals: &Arc<Signals>,
) -> IUIAutomationStructureChangedEventHandler {
    // SAFETY: the vtable passed is the one for this interface.
    unsafe {
        new_handler(
            &STRUCTURE_VTBL as *const _ as *const core::ffi::c_void,
            window,
            signals,
        )
    }
}

fn property_handler(
    window: u64,
    signals: &Arc<Signals>,
) -> IUIAutomationPropertyChangedEventHandler {
    // SAFETY: the vtable passed is the one for this interface.
    unsafe {
        new_handler(
            &PROPERTY_VTBL as *const _ as *const core::ffi::c_void,
            window,
            signals,
        )
    }
}

fn focus_handler(signals: &Arc<Signals>) -> IUIAutomationFocusChangedEventHandler {
    // SAFETY: the vtable passed is the one for this interface.
    unsafe {
        new_handler(
            &FOCUS_VTBL as *const _ as *const core::ffi::c_void,
            0,
            signals,
        )
    }
}

enum Cmd {
    Track(u64),
    Untrack(u64),
    Shutdown,
}

/// The one thread that adds and removes UI Automation event handlers.
pub(crate) struct UiaEvents {
    tx: mpsc::Sender<Cmd>,
    done: mpsc::Receiver<()>,
}

struct Registered {
    element: IUIAutomationElement,
    structure: IUIAutomationStructureChangedEventHandler,
    property: IUIAutomationPropertyChangedEventHandler,
}

impl UiaEvents {
    pub fn start(automation: Mta<IUIAutomation>, signals: Arc<Signals>) -> Result<UiaEvents> {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("deskhawk-uia-events".into())
            .spawn(move || {
                let automation = automation;
                // SAFETY: plain COM initialisation for this thread, paired with CoUninitialize below.
                if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
                    return;
                }
                run_uia_events(&automation.0, &signals, &rx);
                // SAFETY: pairs with the CoInitializeEx above on this thread.
                unsafe { CoUninitialize() };
                let _ = done_tx.send(());
            })
            .map_err(|e| Error::os(format!("cannot start the automation event thread: {e}")))?;
        Ok(UiaEvents { tx, done: done_rx })
    }

    pub fn track(&self, window: u64) {
        let _ = self.tx.send(Cmd::Track(window));
    }

    pub fn untrack(&self, window: u64) {
        let _ = self.tx.send(Cmd::Untrack(window));
    }
}

impl Drop for UiaEvents {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
        // Removing handlers talks to other apps; do not wait long for it.
        let _ = self.done.recv_timeout(Duration::from_millis(1500));
    }
}

fn run_uia_events(automation: &IUIAutomation, signals: &Arc<Signals>, rx: &mpsc::Receiver<Cmd>) {
    let properties = [
        UIA_NamePropertyId,
        UIA_ValueValuePropertyId,
        UIA_IsEnabledPropertyId,
        UIA_ToggleToggleStatePropertyId,
        UIA_ExpandCollapseExpandCollapseStatePropertyId,
        UIA_SelectionItemIsSelectedPropertyId,
    ];
    let no_cache: Option<&IUIAutomationCacheRequest> = None;

    let focus = focus_handler(signals);
    // SAFETY: valid interface pointers; the handler object is kept alive until it is removed below.
    let focus_added = unsafe { automation.AddFocusChangedEventHandler(no_cache, &focus) }.is_ok();

    let mut registered: HashMap<u64, Registered> = HashMap::new();
    let remove = |r: Registered| {
        // SAFETY: the same element and handler objects that were registered.
        unsafe {
            let _ = automation.RemoveStructureChangedEventHandler(&r.element, &r.structure);
            let _ = automation.RemovePropertyChangedEventHandler(&r.element, &r.property);
        }
    };

    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Track(window) => {
                if registered.contains_key(&window) {
                    continue;
                }
                let structure = structure_handler(window, signals);
                let property = property_handler(window, signals);
                // SAFETY: valid interface pointers; a dead window makes the calls fail cleanly.
                unsafe {
                    let Ok(element) = automation.ElementFromHandle(winlist::hwnd_of(window)) else {
                        continue;
                    };
                    let a = automation.AddStructureChangedEventHandler(
                        &element,
                        TreeScope_Subtree,
                        no_cache,
                        &structure,
                    );
                    let b = automation.AddPropertyChangedEventHandlerNativeArray(
                        &element,
                        TreeScope_Subtree,
                        no_cache,
                        &property,
                        &properties,
                    );
                    crate::debug(|| {
                        format!(
                            "uia events: window registered structure={} property={}",
                            a.is_ok(),
                            b.is_ok()
                        )
                    });
                    registered.insert(
                        window,
                        Registered {
                            element,
                            structure,
                            property,
                        },
                    );
                }
            }
            Cmd::Untrack(window) => {
                if let Some(r) = registered.remove(&window) {
                    remove(r);
                }
            }
            Cmd::Shutdown => break,
        }
    }
    for (_, r) in registered.drain() {
        remove(r);
    }
    if focus_added {
        // SAFETY: the handler that was added above.
        unsafe {
            let _ = automation.RemoveFocusChangedEventHandler(&focus);
        }
    }
}
