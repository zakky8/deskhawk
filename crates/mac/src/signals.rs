//! The dirty marks of tracked windows. Pure: no operating-system calls, so
//! its tests run anywhere.
//!
//! This is the `Signals` part of the Windows backend's `events.rs` with the
//! same timings. Everything inside a window is only a *signal*: an
//! accessibility notification marks the app's tracked windows dirty, the
//! engine reads them again after a short debounce, and the difference
//! between the two reads is what enters the timeline. A missed or spurious
//! notification can therefore not corrupt the model.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A dirty window is re-read this long after the first signal.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(40);
/// After this many re-reads in a row that found nothing new...
const QUIET_READS: u32 = 3;
/// ...signals for that window are answered this slowly, so an app that
/// fires notifications without changing does not keep the engine busy.
const SLOW_DEBOUNCE: Duration = Duration::from_millis(200);
/// How much of a wait is slept exactly instead of waited on a condition variable.
const COARSE_WAIT: Duration = Duration::from_millis(20);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The guarded data is plain bookkeeping that stays consistent across a panic.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Event threads write, the engine's refresher reads.
pub(crate) struct Signals {
    inner: Mutex<SignalsInner>,
    wake: Condvar,
    tracked_count: AtomicUsize,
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
#[derive(Debug, PartialEq, Eq)]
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
            let mut ready: Vec<u64> = inner
                .due
                .iter()
                .filter(|(_, at)| **at <= now)
                .map(|(w, _)| *w)
                .collect();
            if !ready.is_empty() {
                ready.sort_unstable();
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
            // A timed wait on a condition variable can come back late, which
            // is a large part of a 40 ms debounce. A sleep is exact, so the
            // last stretch is slept in slices with the lock released.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tracked_windows_can_be_marked() {
        let s = Signals::new();
        s.mark(1);
        assert!(!s.is_due(1));
        s.set_tracked(&[1]);
        s.mark(2);
        assert!(!s.is_due(2));
        s.mark(1);
        assert!(s.is_due(1));
    }

    #[test]
    fn a_dirty_window_is_handed_out_after_the_debounce() {
        let s = Signals::new();
        s.set_tracked(&[1, 2]);
        let started = Instant::now();
        s.mark(2);
        s.mark(2);
        assert_eq!(s.next(), Work::Refresh(vec![2]));
        let waited = started.elapsed();
        assert!(waited >= DEBOUNCE, "{waited:?}");
        assert!(waited < DEBOUNCE + Duration::from_millis(150), "{waited:?}");
        assert!(!s.is_due(2));
    }

    #[test]
    fn a_read_that_starts_takes_the_mark_with_it() {
        let s = Signals::new();
        s.set_tracked(&[1]);
        s.mark(1);
        s.begin_read(1);
        assert!(!s.is_due(1));
    }

    #[test]
    fn a_window_that_signals_without_changing_is_answered_slowly() {
        let s = Signals::new();
        s.set_tracked(&[1]);
        for _ in 0..QUIET_READS {
            s.report(1, false);
        }
        let started = Instant::now();
        s.mark(1);
        assert_eq!(s.next(), Work::Refresh(vec![1]));
        assert!(started.elapsed() >= SLOW_DEBOUNCE);
        // One read that found something makes it quick again.
        s.report(1, true);
        let started = Instant::now();
        s.mark(1);
        assert_eq!(s.next(), Work::Refresh(vec![1]));
        assert!(started.elapsed() < SLOW_DEBOUNCE);
    }

    #[test]
    fn closed_windows_and_shutdown_come_before_reads() {
        let s = Signals::new();
        s.set_tracked(&[1]);
        s.mark(1);
        s.note_gone(9);
        assert_eq!(s.next(), Work::Gone(vec![9]));
        s.close();
        assert_eq!(s.next(), Work::Shutdown);
    }

    #[test]
    fn untracking_a_window_drops_its_mark() {
        let s = Signals::new();
        s.set_tracked(&[1, 2]);
        s.mark(1);
        s.set_tracked(&[2]);
        assert!(!s.is_due(1));
        assert_eq!(s.tracked_count(), 1);
    }
}
