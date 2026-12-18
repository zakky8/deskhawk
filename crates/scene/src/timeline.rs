//! The timeline: a numbered ring buffer of changes that waiters can block on.
//! Pure Rust (standard library only), unit-tested without a desktop.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deskhawk_core::{Change, ChangeKind};

pub struct Timeline {
    inner: Mutex<Inner>,
    wake: Condvar,
    started: Instant,
}

struct Inner {
    entries: VecDeque<Change>,
    capacity: usize,
    seq: u64,
    last_entry: Option<Instant>,
}

impl Timeline {
    /// A timeline that keeps the newest `capacity` entries (at least 1).
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            inner: Mutex::new(Inner {
                entries: VecDeque::with_capacity(capacity.min(4096)),
                capacity,
                seq: 0,
                last_entry: None,
            }),
            wake: Condvar::new(),
            started: Instant::now(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves the data usable: entries are
        // pushed whole or not at all.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Milliseconds since the timeline was created.
    pub fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// Append one change. Returns its position.
    pub fn push(&self, window: u64, kind: ChangeKind) -> u64 {
        self.push_all(window, vec![kind])
    }

    /// Append several changes of one window in order. Returns the latest
    /// position (unchanged when `kinds` is empty).
    pub fn push_all(&self, window: u64, kinds: Vec<ChangeKind>) -> u64 {
        let mut inner = self.lock();
        if kinds.is_empty() {
            return inner.seq;
        }
        let now = Instant::now();
        let t_ms = now.duration_since(self.started).as_millis() as u64;
        for kind in kinds {
            inner.seq += 1;
            if inner.entries.len() == inner.capacity {
                inner.entries.pop_front();
            }
            let seq = inner.seq;
            inner.entries.push_back(Change {
                seq,
                t_ms,
                window,
                kind,
            });
        }
        inner.last_entry = Some(now);
        let seq = inner.seq;
        drop(inner);
        self.wake.notify_all();
        seq
    }

    /// The latest position (0 before the first entry).
    pub fn seq(&self) -> u64 {
        self.lock().seq
    }

    /// Entries with `seq > since` that are still in the buffer, oldest
    /// first, and the latest position. Never blocks.
    pub fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        let inner = self.lock();
        let seq = inner.seq;
        if since >= seq {
            return (Vec::new(), seq);
        }
        // Entries are in seq order, so the ones wanted are a suffix.
        let start = inner.entries.partition_point(|c| c.seq <= since);
        (inner.entries.iter().skip(start).cloned().collect(), seq)
    }

    /// Block until the latest position is greater than `since` or `timeout`
    /// passes. Returns the latest position.
    pub fn wait_newer(&self, since: u64, timeout: Duration) -> u64 {
        let deadline = Instant::now() + timeout;
        let mut inner = self.lock();
        loop {
            if inner.seq > since {
                return inner.seq;
            }
            let now = Instant::now();
            if now >= deadline {
                return inner.seq;
            }
            let (guard, _) = self
                .wake
                .wait_timeout(inner, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner = guard;
        }
    }

    /// When the newest entry was appended; `None` before the first entry.
    pub fn last_entry(&self) -> Option<Instant> {
        self.lock().last_entry
    }

    /// How long since the newest entry (since creation before the first).
    pub fn idle_for(&self) -> Duration {
        match self.lock().last_entry {
            Some(at) => at.elapsed(),
            None => self.started.elapsed(),
        }
    }

    /// Wake every waiter without adding an entry (used at shutdown).
    pub fn wake_all(&self) {
        self.wake.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn note(text: &str) -> ChangeKind {
        ChangeKind::Note {
            text: text.to_string(),
        }
    }

    #[test]
    fn positions_start_at_one_and_only_grow() {
        let t = Timeline::new(8);
        assert_eq!(t.seq(), 0);
        assert_eq!(t.push(1, note("a")), 1);
        assert_eq!(t.push(2, note("b")), 2);
        assert_eq!(t.push_all(3, vec![note("c"), note("d")]), 4);
        assert_eq!(t.push_all(3, Vec::new()), 4);
        let (all, seq) = t.changes_since(0);
        assert_eq!(seq, 4);
        assert_eq!(all.iter().map(|c| c.seq).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!(
            all.iter().map(|c| c.window).collect::<Vec<_>>(),
            [1, 2, 3, 3]
        );
        assert!(all.windows(2).all(|w| w[0].t_ms <= w[1].t_ms));
    }

    #[test]
    fn changes_since_returns_only_newer_entries() {
        let t = Timeline::new(8);
        for i in 0..5 {
            t.push(0, note(&i.to_string()));
        }
        let (some, seq) = t.changes_since(3);
        assert_eq!(seq, 5);
        assert_eq!(some.iter().map(|c| c.seq).collect::<Vec<_>>(), [4, 5]);
        assert!(t.changes_since(5).0.is_empty());
        assert!(t.changes_since(99).0.is_empty());
        assert_eq!(t.changes_since(99).1, 5);
    }

    #[test]
    fn the_ring_drops_the_oldest_and_keeps_numbering() {
        let t = Timeline::new(3);
        for i in 0..10 {
            t.push(0, note(&i.to_string()));
        }
        let (kept, seq) = t.changes_since(0);
        assert_eq!(seq, 10);
        assert_eq!(kept.iter().map(|c| c.seq).collect::<Vec<_>>(), [8, 9, 10]);
        let (kept, _) = t.changes_since(8);
        assert_eq!(kept.iter().map(|c| c.seq).collect::<Vec<_>>(), [9, 10]);
    }

    #[test]
    fn a_capacity_of_zero_still_keeps_one_entry() {
        let t = Timeline::new(0);
        t.push(0, note("a"));
        t.push(0, note("b"));
        assert_eq!(t.changes_since(0).0.len(), 1);
    }

    #[test]
    fn wait_newer_returns_at_once_when_there_is_news() {
        let t = Timeline::new(8);
        t.push(0, note("a"));
        let started = Instant::now();
        assert_eq!(t.wait_newer(0, Duration::from_secs(5)), 1);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn wait_newer_times_out_when_nothing_happens() {
        let t = Timeline::new(8);
        let started = Instant::now();
        assert_eq!(t.wait_newer(0, Duration::from_millis(60)), 0);
        assert!(started.elapsed() >= Duration::from_millis(55));
    }

    #[test]
    fn a_waiter_wakes_on_a_new_entry() {
        let t = Arc::new(Timeline::new(8));
        let writer = Arc::clone(&t);
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            writer.push(5, note("late"));
        });
        let started = Instant::now();
        assert_eq!(t.wait_newer(0, Duration::from_secs(10)), 1);
        assert!(started.elapsed() < Duration::from_secs(5));
        handle.join().unwrap();
    }

    #[test]
    fn idle_time_restarts_with_every_entry() {
        let t = Timeline::new(8);
        assert!(t.last_entry().is_none());
        std::thread::sleep(Duration::from_millis(30));
        assert!(t.idle_for() >= Duration::from_millis(25));
        t.push(0, note("a"));
        assert!(t.idle_for() < Duration::from_millis(25));
        assert!(t.last_entry().is_some());
    }
}
