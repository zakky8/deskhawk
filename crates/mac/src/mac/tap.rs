//! The guard's eyes: a listen-only event tap that reports the person's
//! keyboard and mouse input. It never changes or holds back an event.
//!
//! Run on macOS in CI only: key presses of another program paused the engine,
//! and the stop key stopped it.
//!
//! The tap lives on its own thread with its own run loop. macOS lets a
//! process listen to input only with Input Monitoring granted; without it
//! no tap is created (creating one is what makes the system ask), and the
//! guard reports what to turn on.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use objc2_core_foundation::{kCFRunLoopDefaultMode, CFMachPort, CFRunLoop, CFRunLoopRunResult};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType, CGPreflightListenEventAccess,
};

use crate::engine::NO_INPUT_MONITORING;
use crate::guard::{Guard, TapEvent, TapKind, Watch};

/// How long the tap thread runs its loop before it looks at the stop flag.
const SLICE_SECONDS: f64 = 0.25;

/// What the callback needs. Owned by the tap thread for as long as the tap exists.
struct TapContext {
    guard: Arc<Guard>,
    /// The tap's port, so the callback can switch the tap back on.
    port: AtomicPtr<CFMachPort>,
}

pub(crate) struct Tap {
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
}

fn kind_of(kind: CGEventType) -> Option<TapKind> {
    const POINTER: [CGEventType; 11] = [
        CGEventType::LeftMouseDown,
        CGEventType::LeftMouseUp,
        CGEventType::RightMouseDown,
        CGEventType::RightMouseUp,
        CGEventType::MouseMoved,
        CGEventType::LeftMouseDragged,
        CGEventType::RightMouseDragged,
        CGEventType::ScrollWheel,
        CGEventType::OtherMouseDown,
        CGEventType::OtherMouseUp,
        CGEventType::OtherMouseDragged,
    ];
    if kind == CGEventType::KeyDown {
        Some(TapKind::KeyDown)
    } else if kind == CGEventType::KeyUp {
        Some(TapKind::KeyUp)
    } else if kind == CGEventType::FlagsChanged {
        Some(TapKind::FlagsChanged)
    } else if POINTER.contains(&kind) {
        Some(TapKind::Pointer)
    } else {
        None
    }
}

/// Every kind of event the tap asks for, as the mask the system takes.
fn mask() -> u64 {
    [1u32, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27]
        .iter()
        .fold(0u64, |m, kind| m | (1u64 << kind))
}

unsafe extern "C-unwind" fn on_event(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    let passed_on = event.as_ptr();
    if user_info.is_null() {
        return passed_on;
    }
    // SAFETY: `user_info` is the `TapContext` the tap thread boxed before it made the tap and frees only after the tap is gone.
    let context = unsafe { &*(user_info as *const TapContext) };
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        // The system switched the tap off; switch it back on. This notice
        // carries no real event, so `event` is not looked at here.
        if let Some(port) = NonNull::new(context.port.load(Ordering::SeqCst)) {
            // SAFETY: the port is alive for as long as the tap, and this runs on the tap's own thread.
            CGEvent::tap_enable(unsafe { port.as_ref() }, true);
        }
        return passed_on;
    }
    let Some(kind) = kind_of(kind) else {
        return passed_on;
    };
    // SAFETY: the system passes a live event for the length of the call.
    let event = unsafe { event.as_ref() };
    context.guard.on_event(&TapEvent {
        kind,
        keycode: CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode)
            as u16,
        flags: CGEvent::flags(Some(event)).0,
        user_data: CGEvent::integer_value_field(Some(event), CGEventField::EventSourceUserData),
        source_pid: CGEvent::integer_value_field(
            Some(event),
            CGEventField::EventSourceUnixProcessID,
        ),
    });
    passed_on
}

/// The body of the tap thread. Reports once whether the tap started.
fn run(guard: Arc<Guard>, stop: Arc<AtomicBool>, started: mpsc::Sender<bool>) {
    let context = Box::new(TapContext {
        guard,
        port: AtomicPtr::new(std::ptr::null_mut()),
    });
    let user_info = (&*context as *const TapContext).cast_mut().cast::<c_void>();
    // SAFETY: the callback has the signature the system asks for, and `context` outlives the tap (it is dropped last, below).
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::ListenOnly,
            mask(),
            Some(on_event),
            user_info,
        )
    };
    let (Some(port), Some(run_loop)) = (port, CFRunLoop::current()) else {
        let _ = started.send(false);
        return;
    };
    let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
        port.invalidate();
        let _ = started.send(false);
        return;
    };
    // SAFETY: a constant of Core Foundation, valid for the whole process.
    let mode = unsafe { kCFRunLoopDefaultMode };
    context
        .port
        .store((&*port as *const CFMachPort).cast_mut(), Ordering::SeqCst);
    run_loop.add_source(Some(&source), mode);
    CGEvent::tap_enable(&port, true);
    let _ = started.send(true);

    while !stop.load(Ordering::SeqCst) {
        if CFRunLoop::run_in_mode(mode, SLICE_SECONDS, false) == CFRunLoopRunResult::Finished {
            // Nothing to wait on: do not spin.
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    CGEvent::tap_enable(&port, false);
    run_loop.remove_source(Some(&source), mode);
    port.invalidate();
    context.port.store(std::ptr::null_mut(), Ordering::SeqCst);
    drop(source);
    drop(port);
    // Last: no callback can run any more.
    drop(context);
}

impl Tap {
    /// Start the tap. Returns the handle that stops it, and what the guard
    /// should report.
    pub fn start(guard: Arc<Guard>) -> (Option<Tap>, Watch) {
        if !CGPreflightListenEventAccess() {
            return (None, Watch::Missing(NO_INPUT_MONITORING.to_string()));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (started_tx, started) = mpsc::channel::<bool>();
        let (done_tx, done) = mpsc::channel::<()>();
        let thread_stop = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("deskhawk-input-tap".to_string())
            .spawn(move || {
                run(guard, thread_stop, started_tx);
                let _ = done_tx.send(());
            });
        if spawned.is_err() {
            return (
                None,
                Watch::Missing(
                    "The input watcher could not start: the system refused a new thread."
                        .to_string(),
                ),
            );
        }
        match started.recv_timeout(Duration::from_secs(2)) {
            Ok(true) => (Some(Tap { stop, done }), Watch::On),
            _ => {
                stop.store(true, Ordering::SeqCst);
                (None, Watch::Missing(NO_INPUT_MONITORING.to_string()))
            }
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.done.recv_timeout(Duration::from_secs(2));
    }
}
