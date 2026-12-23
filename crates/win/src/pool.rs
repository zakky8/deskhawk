//! Worker threads for UI Automation, with deadlines.
//!
//! Every UI Automation call runs on one of a few threads that live in the
//! multithreaded apartment. A caller hands a closure to the pool and waits
//! for the answer up to a deadline. When the deadline passes the caller gets
//! `Timeout` at once; the worker that is stuck inside the slow app finishes
//! later (or never) and another thread is started so the rest keep working.
//!
//! Reads of one process are gated: only one may be in flight. A second read
//! waits in its own thread (never in the queue) while the first is within
//! its deadline, and fails with `Timeout` at once when the first is overdue,
//! so calls do not pile up behind an app that stopped answering.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, Result};
use windows::Win32::System::Com::{
    CoIncrementMTAUsage, CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{IUIAutomation, IUIAutomationCacheRequest};

use crate::uia;

/// Worker threads kept alive when idle.
const BASE_THREADS: usize = 4;
/// Upper bound, reached only while workers are stuck inside apps.
const MAX_THREADS: usize = 16;
/// An extra worker with nothing to do for this long ends.
const IDLE_EXIT: Duration = Duration::from_secs(20);

/// A COM object that is only ever used from multithreaded-apartment threads.
pub(crate) struct Mta<T>(pub T);

// SAFETY: `T` is a COM interface pointer. The ones this crate wraps are UI
// Automation client objects (`IUIAutomation`, `IUIAutomationElement`), which
// are free-threaded when created in the multithreaded apartment, and they are
// only ever created there (on pool workers and event threads, which
// initialise that apartment). Every thread that calls into them belongs to
// that apartment: the workers and event threads initialise it, and
// `Pool::start` pins it for the whole process with CoIncrementMTAUsage so
// threads that never initialised COM use it implicitly. Moving or sharing
// the pointer is then allowed; the reference count is atomic.
unsafe impl<T: windows::core::Interface> Send for Mta<T> {}
// SAFETY: as above: calls on a free-threaded MTA object may come from
// several threads at once.
unsafe impl<T: windows::core::Interface> Sync for Mta<T> {}

// SAFETY: `Uia` holds two interface pointers, an `IUIAutomation` and an
// `IUIAutomationCacheRequest`, both created by `uia::create` on a worker in
// the multithreaded apartment, so the reasoning above applies to each. The
// cache request is never changed after creation; it is only passed to reads.
unsafe impl Send for Mta<Uia> {}
// SAFETY: as above.
unsafe impl Sync for Mta<Uia> {}

impl<T: Clone> Clone for Mta<T> {
    fn clone(&self) -> Self {
        Mta(self.0.clone())
    }
}

/// The shared automation object and the one cache request used for bulk reads.
pub(crate) struct Uia {
    pub automation: IUIAutomation,
    pub cache: IUIAutomationCacheRequest,
}

type Job = Box<dyn FnOnce(&Uia) + Send + 'static>;

struct Queue {
    jobs: VecDeque<Job>,
    /// Workers that exist (running, or reserved and about to start).
    threads: usize,
    /// Workers that are inside a job right now.
    busy: usize,
    closed: bool,
}

impl Queue {
    /// Count one more worker if the pool may have one. The caller then starts it.
    fn reserve_thread(&mut self) -> bool {
        if self.closed || self.threads >= MAX_THREADS {
            return false;
        }
        self.threads += 1;
        true
    }
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    uia: OnceLock<Mta<Uia>>,
    /// Process id to the instant its in-flight read becomes overdue.
    reading: Mutex<HashMap<u32, Instant>>,
    read_done: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The guarded data stays consistent across a panic (plain inserts and
    // removes), so a poisoned lock is still usable.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) struct Pool {
    shared: Arc<Shared>,
}

/// Permission to read one process. The process stays marked as being read
/// until every clone is dropped: the caller holds one until it has stored
/// the result, and the job holds one until the OS call returns.
#[derive(Clone)]
pub(crate) struct Gate {
    _inner: Arc<GateInner>,
}

struct GateInner {
    shared: Arc<Shared>,
    pid: u32,
}

impl Drop for GateInner {
    fn drop(&mut self) {
        if self.pid != 0 {
            lock(&self.shared.reading).remove(&self.pid);
            self.shared.read_done.notify_all();
        }
    }
}

/// A job that has been handed to the pool.
pub(crate) struct Pending<T> {
    rx: mpsc::Receiver<T>,
    cancel: Arc<AtomicBool>,
}

impl<T> Pending<T> {
    /// Wait for the result. `None` when `timeout` passes first.
    pub fn wait(&self, timeout: Duration) -> Option<Result<T>> {
        match self.rx.recv_timeout(timeout) {
            Ok(v) => Some(Ok(v)),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Err(Error::os(
                "the automation worker ended before it answered",
            ))),
        }
    }

    /// Stop caring about the result. A job that has not started is skipped.
    pub fn abandon(self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

impl Pool {
    /// Start the workers and create the automation object.
    pub fn start(read_deadline_ms: u64) -> Result<Pool> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                jobs: VecDeque::new(),
                threads: 0,
                busy: 0,
                closed: false,
            }),
            wake: Condvar::new(),
            uia: OnceLock::new(),
            reading: Mutex::new(HashMap::new()),
            read_done: Condvar::new(),
        });

        // The first worker creates the automation object inside the apartment
        // and reports how that went.
        let (tx, rx) = mpsc::channel::<Result<()>>();
        {
            let shared = Arc::clone(&shared);
            lock(&shared.queue).threads += 1;
            let spawn = std::thread::Builder::new()
                .name("deskhawk-uia".into())
                .spawn({
                    let shared = Arc::clone(&shared);
                    move || {
                        // SAFETY: plain COM initialisation for this thread, paired with CoUninitialize below.
                        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                        if hr.is_err() {
                            let _ =
                                tx.send(Err(Error::os(format!("CoInitializeEx failed: {hr:?}"))));
                            lock(&shared.queue).threads -= 1;
                            return;
                        }
                        // Pin the apartment for the life of the process so COM
                        // objects may be touched from threads that never
                        // initialised COM themselves. The cookie is kept forever.
                        // SAFETY: no arguments; failure is tolerated.
                        let _pinned = unsafe { CoIncrementMTAUsage() };
                        // Two automation objects being set up at the same moment
                        // in one process fail with E_FAIL (seen when tests start
                        // several pools at once), so set-up takes turns.
                        static SETUP: Mutex<()> = Mutex::new(());
                        let created = {
                            let _turn = lock(&SETUP);
                            uia::create(read_deadline_ms)
                        };
                        match created {
                            Ok(u) => {
                                let _ = shared.uia.set(Mta(u));
                                let _ = tx.send(Ok(()));
                                worker_loop(&shared);
                            }
                            Err(e) => {
                                let _ = tx.send(Err(e));
                                lock(&shared.queue).threads -= 1;
                            }
                        }
                        // SAFETY: pairs with the CoInitializeEx above on this thread.
                        unsafe { CoUninitialize() };
                    }
                });
            if let Err(e) = spawn {
                lock(&shared.queue).threads -= 1;
                return Err(Error::os(format!("cannot start a worker thread: {e}")));
            }
        }
        match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(Error::timeout("UI Automation did not start")),
        }
        for _ in 1..BASE_THREADS {
            if lock(&shared.queue).reserve_thread() {
                launch_worker(&shared);
            }
        }
        Ok(Pool { shared })
    }

    /// The shared automation object, for the event thread.
    pub fn automation(&self) -> Option<Mta<IUIAutomation>> {
        self.shared.uia.get().map(|u| Mta(u.0.automation.clone()))
    }

    /// Hand a closure to a worker without waiting.
    pub fn begin<T, F>(&self, gate: Option<Gate>, f: F) -> Pending<T>
    where
        T: Send + 'static,
        F: FnOnce(&Uia) -> T + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<T>(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&cancel);
        let job: Job = Box::new(move |uia| {
            // Held until the OS call is over, also when nobody waits any more.
            let _gate = gate;
            if cancelled.load(Ordering::SeqCst) {
                return;
            }
            let value = f(uia);
            let _ = tx.send(value);
        });
        self.submit(job);
        Pending { rx, cancel }
    }

    /// Run a closure on a worker and wait for it up to `deadline`.
    pub fn run<T, F>(&self, deadline: Duration, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Uia) -> Result<T> + Send + 'static,
    {
        let pending = self.begin(None, f);
        match pending.wait(deadline) {
            Some(result) => result?,
            None => {
                pending.abandon();
                Err(Error::timeout(format!(
                    "no answer within {} ms",
                    deadline.as_millis()
                )))
            }
        }
    }

    /// Take the read gate of a process, waiting up to `wait` while another
    /// read of it is within its own deadline. `deadline` is how long this
    /// read may take before it counts as overdue.
    pub fn gate(&self, pid: u32, wait: Duration, deadline: Duration) -> Result<Gate> {
        if pid == 0 {
            return Ok(Gate {
                _inner: Arc::new(GateInner {
                    shared: Arc::clone(&self.shared),
                    pid: 0,
                }),
            });
        }
        let give_up = Instant::now() + wait;
        let mut reading = lock(&self.shared.reading);
        loop {
            let now = Instant::now();
            match reading.get(&pid) {
                None => {
                    // Overdue once this caller's own wait plus read time has passed.
                    reading.insert(pid, now + deadline);
                    return Ok(Gate {
                        _inner: Arc::new(GateInner {
                            shared: Arc::clone(&self.shared),
                            pid,
                        }),
                    });
                }
                Some(overdue_at) if now >= *overdue_at => {
                    return Err(Error::timeout(
                        "the app is not answering (an earlier read is still waiting for it)",
                    ));
                }
                Some(overdue_at) => {
                    if now >= give_up {
                        return Err(Error::timeout("the app is busy with another read"));
                    }
                    let until = give_up.min(*overdue_at);
                    let (guard, _) = self
                        .shared
                        .read_done
                        .wait_timeout(
                            reading,
                            until
                                .saturating_duration_since(now)
                                .max(Duration::from_millis(1)),
                        )
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    reading = guard;
                }
            }
        }
    }

    /// Give the read in flight for a process a fresh deadline, for a caller
    /// that holds the gate and is about to read a second time.
    pub fn renew_gate(&self, pid: u32, deadline: Duration) {
        if pid == 0 {
            return;
        }
        if let Some(overdue_at) = lock(&self.shared.reading).get_mut(&pid) {
            *overdue_at = Instant::now() + deadline;
        }
    }

    /// Run a read under a gate. The gate stays taken until both the caller's
    /// clone and the job are done.
    pub fn run_gated<T, F>(&self, gate: &Gate, deadline: Duration, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Uia) -> Result<T> + Send + 'static,
    {
        let pending = self.begin(Some(gate.clone()), f);
        match pending.wait(deadline) {
            Some(result) => result?,
            None => {
                pending.abandon();
                Err(Error::timeout(format!(
                    "the app did not answer within {} ms",
                    deadline.as_millis()
                )))
            }
        }
    }

    /// Release COM objects on a worker thread instead of the caller's.
    pub fn dispose<T: Send + 'static>(&self, value: T) {
        let job: Job = Box::new(move |_| drop(value));
        self.submit(job);
    }

    fn submit(&self, job: Job) {
        let mut q = lock(&self.shared.queue);
        if q.closed {
            // Dropping the job releases what it holds; nobody waits for it.
            return;
        }
        q.jobs.push_back(job);
        // Every waiting job needs a worker that is not inside a job. When
        // there are more jobs than such workers (the others are stuck in
        // slow apps), start one more.
        let free = q.threads - q.busy;
        let grow = q.jobs.len() > free && q.reserve_thread();
        drop(q);
        if grow {
            launch_worker(&self.shared);
        }
        self.shared.wake.notify_one();
    }

    /// Stop taking work. Idle workers end; stuck ones end when their call returns.
    pub fn close(&self) {
        let mut q = lock(&self.shared.queue);
        q.closed = true;
        q.jobs.clear();
        drop(q);
        self.shared.wake.notify_all();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.close();
    }
}

/// Start a worker thread that `Queue::reserve_thread` has already counted.
fn launch_worker(shared: &Arc<Shared>) {
    let for_thread = Arc::clone(shared);
    let spawned = std::thread::Builder::new()
        .name("deskhawk-uia".into())
        .spawn(move || {
            // SAFETY: plain COM initialisation for this thread, paired with CoUninitialize below.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_err() {
                lock(&for_thread.queue).threads -= 1;
                return;
            }
            worker_loop(&for_thread);
            // SAFETY: pairs with the CoInitializeEx above on this thread.
            unsafe { CoUninitialize() };
        });
    if spawned.is_err() {
        lock(&shared.queue).threads -= 1;
    }
}

/// Take jobs until the pool closes. Decrements the thread count on the way out.
fn worker_loop(shared: &Arc<Shared>) {
    let Some(uia) = shared.uia.get() else {
        lock(&shared.queue).threads -= 1;
        return;
    };
    loop {
        let job = {
            let mut q = lock(&shared.queue);
            loop {
                if q.closed {
                    q.threads -= 1;
                    return;
                }
                if let Some(job) = q.jobs.pop_front() {
                    q.busy += 1;
                    break job;
                }
                let (guard, timed_out) = shared
                    .wake
                    .wait_timeout(q, IDLE_EXIT)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                q = guard;
                if timed_out.timed_out() && q.jobs.is_empty() && q.threads > BASE_THREADS {
                    q.threads -= 1;
                    return;
                }
            }
        };
        // A panic in one job must not take the worker down with it.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&uia.0)));
        lock(&shared.queue).busy -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::ErrorCode;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn only_interface_pointers_and_the_automation_pair_cross_threads() {
        fn send_and_sync<T: Send + Sync>() {}
        send_and_sync::<Mta<IUIAutomation>>();
        send_and_sync::<Mta<windows::Win32::UI::Accessibility::IUIAutomationElement>>();
        send_and_sync::<Mta<Uia>>();
        // `Mta<std::rc::Rc<u8>>` (any type that is not a COM interface)
        // is neither: there is no impl for it, so it does not compile.
    }

    #[test]
    fn a_slow_job_times_out_at_once_and_the_pool_keeps_working() {
        let pool = Pool::start(1500).unwrap();
        let started = Instant::now();
        let slow: Result<u32> = pool.run(50 * MS, |_| {
            std::thread::sleep(400 * MS);
            Ok(1)
        });
        assert_eq!(slow.unwrap_err().code, ErrorCode::Timeout);
        assert!(
            started.elapsed() < 250 * MS,
            "the caller got its answer at the deadline, not when the job ended"
        );
        assert_eq!(pool.run(500 * MS, |_| Ok(7)).unwrap(), 7);
    }

    #[test]
    fn a_job_that_nobody_waits_for_any_more_never_begins() {
        // As a call that moves the keyboard focus, when every worker is held up.
        let pool = Pool::start(1500).unwrap();
        for _ in 0..MAX_THREADS {
            drop(pool.begin(None, |_| std::thread::sleep(400 * MS)));
        }
        let (began, saw) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let mark = Arc::clone(&began);
        let late = pool.run(100 * MS, move |_| {
            mark.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert_eq!(late.unwrap_err().code, ErrorCode::Timeout);
        // The next one in the same queue does run.
        let mark = Arc::clone(&saw);
        let next = pool.run(2000 * MS, move |_| {
            mark.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert!(next.is_ok() && saw.load(Ordering::SeqCst));
        assert!(!began.load(Ordering::SeqCst));
    }

    #[test]
    fn more_stuck_jobs_than_base_threads_do_not_hold_up_new_work() {
        let pool = Pool::start(1500).unwrap();
        for _ in 0..BASE_THREADS + 2 {
            drop(pool.begin(None, |_| std::thread::sleep(600 * MS)));
        }
        let started = Instant::now();
        assert_eq!(pool.run(400 * MS, |_| Ok(1)).unwrap(), 1);
        assert!(started.elapsed() < 300 * MS);
    }

    #[test]
    fn a_panic_in_a_job_does_not_take_the_worker_down() {
        let pool = Pool::start(1500).unwrap();
        let broken: Result<()> = pool.run(500 * MS, |_| panic!("a job that panics"));
        assert_eq!(broken.unwrap_err().code, ErrorCode::Os);
        assert_eq!(pool.run(500 * MS, |_| Ok(3)).unwrap(), 3);
    }

    #[test]
    fn a_second_read_of_a_process_waits_for_a_healthy_first_one() {
        let pool = Pool::start(1500).unwrap();
        let first = pool.gate(4242, 1000 * MS, 1000 * MS).unwrap();
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(100 * MS);
                drop(first);
            });
            let second = pool.gate(4242, 1000 * MS, 1000 * MS);
            assert!(
                second.is_ok(),
                "the second read goes ahead once the first is done"
            );
            assert!(started.elapsed() >= 80 * MS, "it waited for the first");
        });
    }

    #[test]
    fn a_second_read_of_a_process_fails_at_once_when_the_first_is_overdue() {
        let pool = Pool::start(1500).unwrap();
        let _stuck = pool.gate(4242, 1000 * MS, 30 * MS).unwrap();
        std::thread::sleep(60 * MS);
        let started = Instant::now();
        let second = pool.gate(4242, 1000 * MS, 1000 * MS);
        assert_eq!(second.err().map(|e| e.code), Some(ErrorCode::Timeout));
        assert!(
            started.elapsed() < 100 * MS,
            "no waiting behind an app that stopped answering"
        );
        assert!(
            pool.gate(4243, 1000 * MS, 1000 * MS).is_ok(),
            "another process is not affected"
        );
    }

    #[test]
    fn a_process_stays_taken_until_its_job_is_over_even_after_the_caller_gave_up() {
        let pool = Pool::start(1500).unwrap();
        let gate = pool.gate(77, 1000 * MS, 40 * MS).unwrap();
        let read: Result<()> = pool.run_gated(&gate, 40 * MS, |_| {
            std::thread::sleep(300 * MS);
            Ok(())
        });
        assert_eq!(read.unwrap_err().code, ErrorCode::Timeout);
        drop(gate);
        // The job is still inside the "app", so a new read is turned away at once.
        assert_eq!(
            pool.gate(77, 1000 * MS, 1000 * MS).err().map(|e| e.code),
            Some(ErrorCode::Timeout)
        );
        std::thread::sleep(450 * MS);
        assert!(
            pool.gate(77, 1000 * MS, 1000 * MS).is_ok(),
            "free again once the job has returned"
        );
    }

    #[test]
    fn renewing_gives_the_holder_a_fresh_deadline() {
        let pool = Pool::start(1500).unwrap();
        let first = pool.gate(9, 1000 * MS, 30 * MS).unwrap();
        std::thread::sleep(50 * MS);
        pool.renew_gate(9, 1000 * MS);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(60 * MS);
                drop(first);
            });
            assert!(
                pool.gate(9, 1000 * MS, 1000 * MS).is_ok(),
                "the holder is not overdue any more, so the second read waits"
            );
        });
    }
}
