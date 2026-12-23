//! Notifications: accessibility observers on the apps whose windows are
//! tracked, and the workspace's own notifications about apps.
//!
//! Whether the notifications arrive on a Mac has not been checked
//! (TESTING.md, step 7).
//!
//! Both only say "look again". An accessibility notification marks the
//! app's tracked windows dirty and, for window-level ones, asks for a look
//! at the window list. Nothing is read in a callback.
//!
//! The observers live on one thread with its own run loop. Workspace
//! notifications are delivered on the host's main thread, and only when the
//! host runs a main run loop; the engine's window polling covers a host
//! that does not.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceActiveSpaceDidChangeNotification,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidHideApplicationNotification,
    NSWorkspaceDidLaunchApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
    NSWorkspaceDidUnhideApplicationNotification,
};
use objc2_application_services::{AXError, AXObserver, AXUIElement};
use objc2_core_foundation::{
    kCFRunLoopDefaultMode, CFRetained, CFRunLoop, CFRunLoopMode, CFRunLoopRunResult,
    CFRunLoopSource, CFString,
};
use objc2_foundation::{NSNotification, NSNotificationName};

use super::ax::{self, AxEl};
use crate::axnames::{ELEMENT_NOTIFICATIONS, WINDOW_NOTIFICATIONS};
use crate::engine::lock;
use crate::sys::EventSink;

/// How long the thread runs its loop before it looks for new orders.
const SLICE_SECONDS: f64 = 0.2;
/// An app that could not be observed is left alone for this long.
const RETRY_AFTER: Duration = Duration::from_secs(10);

/// What an observer's callback needs. Owned by the event thread for as long
/// as the observer exists.
struct Context {
    pid: u32,
    sink: Arc<dyn EventSink>,
}

/// One observed app.
struct Watched {
    observer: CFRetained<AXObserver>,
    source: CFRetained<CFRunLoopSource>,
    /// Kept alive: the callback's `refcon` points at it.
    _context: Box<Context>,
}

struct Shared {
    stop: AtomicBool,
    /// The processes to observe, when that changed since the thread last looked.
    wanted: Mutex<Option<Vec<u32>>>,
}

pub(crate) struct Events {
    shared: Arc<Shared>,
    done: mpsc::Receiver<()>,
}

unsafe extern "C-unwind" fn on_notification(
    _observer: NonNull<AXObserver>,
    _element: NonNull<AXUIElement>,
    notification: NonNull<CFString>,
    refcon: *mut c_void,
) {
    if refcon.is_null() {
        return;
    }
    // SAFETY: `refcon` is the `Context` the event thread boxed when it registered, freed on that same thread only after the observer is gone.
    let context = unsafe { &*(refcon as *const Context) };
    // SAFETY: the system passes a live string for the length of the call.
    let name = unsafe { notification.as_ref() }.to_string();
    if WINDOW_NOTIFICATIONS.contains(&name.as_str()) {
        context.sink.windows_changed();
    }
    context.sink.app_changed(context.pid);
}

/// Observe one app. `None` when the app cannot be observed (it is gone, it
/// does not answer, or Accessibility is off).
fn watch(
    pid: u32,
    sink: &Arc<dyn EventSink>,
    run_loop: &CFRunLoop,
    mode: Option<&CFRunLoopMode>,
) -> Option<Watched> {
    let mut out: *mut AXObserver = std::ptr::null_mut();
    // SAFETY: the callback has the signature the system asks for, and `out` is a valid place for one pointer.
    let err =
        unsafe { AXObserver::create(pid as i32, Some(on_notification), NonNull::from(&mut out)) };
    if err != AXError::Success {
        return None;
    }
    // SAFETY: on success the call stored a reference the caller owns (the Create rule).
    let observer = unsafe { CFRetained::from_raw(NonNull::new(out)?) };
    let context = Box::new(Context {
        pid,
        sink: Arc::clone(sink),
    });
    let refcon = (&*context as *const Context).cast_mut().cast::<c_void>();
    // The app element itself; it is only needed while registering.
    let app = AxEl::app(pid);
    let mut registered = 0usize;
    for name in WINDOW_NOTIFICATIONS
        .iter()
        .chain(ELEMENT_NOTIFICATIONS.iter())
    {
        match app.observe(&observer, &ax::cfstr(name), refcon) {
            e if e == AXError::Success || e == AXError::NotificationAlreadyRegistered => {
                registered += 1
            }
            // The app does not answer: do not wait for it once per notification.
            e if e == AXError::CannotComplete => break,
            // The app does not send this one; the others still count.
            _ => {}
        }
    }
    if registered == 0 {
        return None;
    }
    // SAFETY: a call on a live observer; the source belongs to it.
    let source = unsafe { observer.run_loop_source() };
    run_loop.add_source(Some(&source), mode);
    Some(Watched {
        observer,
        source,
        _context: context,
    })
}

fn unwatch(entry: Watched, run_loop: &CFRunLoop, mode: Option<&CFRunLoopMode>) {
    run_loop.remove_source(Some(&entry.source), mode);
    // Dropping the observer ends its registrations; the context goes last.
    let Watched {
        observer,
        source,
        _context,
    } = entry;
    drop(source);
    drop(observer);
    drop(_context);
}

type Token = Retained<ProtocolObject<dyn NSObjectProtocol>>;

/// Ask the workspace to say when an app starts, ends, comes forward or
/// hides, and when the person changes desktop.
fn watch_workspace(sink: &Arc<dyn EventSink>) -> Vec<Token> {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: these are constant strings that AppKit exports, valid for the whole process.
    let names: [&NSNotificationName; 6] = unsafe {
        [
            NSWorkspaceDidLaunchApplicationNotification,
            NSWorkspaceDidTerminateApplicationNotification,
            NSWorkspaceDidActivateApplicationNotification,
            NSWorkspaceDidHideApplicationNotification,
            NSWorkspaceDidUnhideApplicationNotification,
            NSWorkspaceActiveSpaceDidChangeNotification,
        ]
    };
    names
        .iter()
        .map(|name| {
            let sink = Arc::clone(sink);
            let block = RcBlock::new(move |_note: NonNull<NSNotification>| sink.windows_changed());
            // SAFETY: the name is a live string and the block is copied by the centre, which keeps it until the token is removed.
            unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(*name), None, None, &block)
            }
        })
        .collect()
}

fn unwatch_workspace(tokens: Vec<Token>) {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    for token in tokens {
        let object: &AnyObject = AsRef::<AnyObject>::as_ref(&*token);
        // SAFETY: `object` is what the centre returned for one registration; removing it ends that registration.
        unsafe { center.removeObserver(object) };
    }
}

fn run(shared: Arc<Shared>, sink: Arc<dyn EventSink>) {
    let Some(run_loop) = CFRunLoop::current() else {
        return;
    };
    // SAFETY: a constant of Core Foundation, valid for the whole process.
    let mode = unsafe { kCFRunLoopDefaultMode };
    let tokens = watch_workspace(&sink);
    let mut watched: HashMap<u32, Watched> = HashMap::new();
    let mut failed: HashMap<u32, Instant> = HashMap::new();

    // The processes the engine last named.
    let mut wanted: Vec<u32> = Vec::new();

    while !shared.stop.load(Ordering::SeqCst) {
        let fresh_orders = lock(&shared.wanted).take();
        if let Some(pids) = fresh_orders {
            let gone: Vec<u32> = watched
                .keys()
                .copied()
                .filter(|pid| !pids.contains(pid))
                .collect();
            for pid in gone {
                if let Some(entry) = watched.remove(&pid) {
                    unwatch(entry, &run_loop, mode);
                }
            }
            failed.retain(|pid, _| pids.contains(pid));
            wanted = pids;
        }
        // Observe what is wanted and not observed yet. An app that could
        // not be observed (it did not answer, or Accessibility is off) is
        // tried again after the backoff.
        let mut changed = false;
        for pid in &wanted {
            if watched.contains_key(pid)
                || failed.get(pid).is_some_and(|at| at.elapsed() < RETRY_AFTER)
            {
                continue;
            }
            changed = true;
            match watch(*pid, &sink, &run_loop, mode) {
                Some(entry) => {
                    failed.remove(pid);
                    watched.insert(*pid, entry);
                }
                None => {
                    failed.insert(*pid, Instant::now());
                }
            }
        }
        if changed {
            crate::debug(|| {
                format!(
                    "events: observing {} of {} apps",
                    watched.len(),
                    wanted.len()
                )
            });
        }
        if CFRunLoop::run_in_mode(mode, SLICE_SECONDS, false) == CFRunLoopRunResult::Finished {
            // No observer yet, so nothing to wait on: do not spin.
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    for (_, entry) in watched.drain() {
        unwatch(entry, &run_loop, mode);
    }
    unwatch_workspace(tokens);
}

impl Events {
    pub fn start(sink: Arc<dyn EventSink>) -> Option<Events> {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            wanted: Mutex::new(None),
        });
        let (done_tx, done) = mpsc::channel::<()>();
        let thread_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("deskhawk-ax-events".to_string())
            .spawn(move || {
                run(thread_shared, sink);
                let _ = done_tx.send(());
            })
            .ok()?;
        Some(Events { shared, done })
    }

    /// The processes to observe from now on.
    pub fn watch_apps(&self, pids: &[u32]) {
        *lock(&self.shared.wanted) = Some(pids.to_vec());
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = self.done.recv_timeout(Duration::from_secs(2));
    }
}
