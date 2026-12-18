//! The dirty marks of tracked windows. Event threads write, the engine's
//! refresher reads. Pure: the same bookkeeping as `Signals` in the Windows
//! backend's `events.rs`, without the window-handle parts.
//!
//! An event never carries the change itself. It only says "read this window
//! again"; the read and the diff find what changed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A dirty window is read again this long after the first signal, so a
/// burst of events costs one read.
pub const DEBOUNCE: Duration = Duration::from_millis(40);
/// After this many signalled reads in a row that found nothing new, the
/// window's signals are answered more slowly.
pub const QUIET_READS: u32 = 3;
pub const SLOW_DEBOUNCE: Duration = Duration::from_millis(200);
/// The last stretch of a debounce is slept, not waited on a condition
/// variable, which can come back a scheduler tick late.
const COARSE_WAIT: Duration = Duration::from_millis(20);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The guarded data is plain bookkeeping that stays consistent across a panic.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct Signals {
    inner: Mutex<Inner>,
    wake: Condvar,
    tracked_count: AtomicUsize,
    last_focus: AtomicU64,
}

#[derive(Default)]
struct Inner {
    tracked: Vec<u64>,
    /// When each dirty window is due for its re-read.
    due: HashMap<u64, Instant>,
    /// Signalled reads in a row that found nothing new.
    quiet_reads: HashMap<u64, u32>,
    gone: Vec<u64>,
    closed: bool,
}

/// What the refresher should do next.
#[derive(Debug, PartialEq, Eq)]
pub enum Work {
    Refresh(Vec<u64>),
    Gone(Vec<u64>),
    Shutdown,
}

impl Default for Signals {
    fn default() -> Self {
        Self::new()
    }
}

impl Signals {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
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

    /// Focus moved to `now` (0 for none): the window that has it now and
    /// the one that had it before both changed.
    pub fn mark_focus(&self, now: u64) {
        let before = self.last_focus.swap(now, Ordering::Relaxed);
        if now != 0 {
            self.mark(now);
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
    fn only_tracked_windows_get_marked() {
        let s = Signals::new();
        s.mark(7);
        assert!(!s.is_due(7));
        s.set_tracked(&[7]);
        s.mark(8);
        assert!(!s.is_due(8));
        s.mark(7);
        assert!(s.is_due(7));
    }

    #[test]
    fn a_dirty_window_comes_due_after_the_debounce() {
        let s = Signals::new();
        s.set_tracked(&[7]);
        let started = Instant::now();
        s.mark(7);
        s.mark(7);
        assert_eq!(s.next(), Work::Refresh(vec![7]));
        let waited = started.elapsed();
        assert!(waited >= DEBOUNCE, "came back after {waited:?}");
        assert!(
            waited < Duration::from_millis(400),
            "came back after {waited:?}"
        );
        assert!(!s.is_due(7));
    }

    #[test]
    fn a_read_takes_the_pending_mark_with_it() {
        let s = Signals::new();
        s.set_tracked(&[7]);
        s.mark(7);
        s.begin_read(7);
        assert!(!s.is_due(7));
    }

    #[test]
    fn quiet_reads_slow_a_window_down_and_a_change_speeds_it_up() {
        let s = Signals::new();
        s.set_tracked(&[7]);
        for _ in 0..QUIET_READS {
            s.report(7, false);
        }
        let started = Instant::now();
        s.mark(7);
        assert_eq!(s.next(), Work::Refresh(vec![7]));
        assert!(started.elapsed() >= SLOW_DEBOUNCE);

        s.report(7, true);
        let started = Instant::now();
        s.mark(7);
        assert_eq!(s.next(), Work::Refresh(vec![7]));
        assert!(started.elapsed() < SLOW_DEBOUNCE);
    }

    #[test]
    fn gone_windows_and_shutdown_come_first() {
        let s = Signals::new();
        s.set_tracked(&[7]);
        s.mark(7);
        s.note_gone(9);
        assert_eq!(s.next(), Work::Gone(vec![9]));
        s.close();
        assert_eq!(s.next(), Work::Shutdown);
    }

    #[test]
    fn focus_marks_the_window_that_got_it_and_the_one_that_lost_it() {
        let s = Signals::new();
        s.set_tracked(&[1, 2]);
        s.mark_focus(1);
        assert!(s.is_due(1));
        s.begin_read(1);
        s.mark_focus(2);
        assert!(s.is_due(1) && s.is_due(2));
    }

    #[test]
    fn untracking_drops_the_marks() {
        let s = Signals::new();
        s.set_tracked(&[1, 2]);
        s.mark(1);
        s.mark(2);
        s.set_tracked(&[2]);
        assert!(!s.is_due(1));
        assert!(s.is_due(2));
        assert_eq!(s.tracked_count(), 1);
    }
}
