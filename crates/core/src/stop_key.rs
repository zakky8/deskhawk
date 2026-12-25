//! Taking the stop key when another program still holds it.
//!
//! Windows and X11 give such a key to one program at a time. An engine host
//! that ends gives it back a moment after a fresh host can already start, so
//! a single try can leave the fresh one without the key for its whole life.

use std::time::{Duration, Instant};

/// How long an engine tries to take a stop key that is held. A start is as
/// much slower when another program keeps the key for good.
pub const WAIT: Duration = Duration::from_secs(2);
/// The pause between two tries.
const PAUSE: Duration = Duration::from_millis(50);
/// An engine that still has no stop key after that goes on trying for as long
/// as it runs, with this pause between two tries. Once it is stopped it does
/// not: it stays stopped until its process ends, and another engine that runs
/// can need the key.
pub const RETRY: Duration = Duration::from_secs(3);

/// What one try to take the key gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Try<T> {
    Taken(T),
    /// Another program holds it now, and may let it go.
    Held,
    /// It cannot be taken, and trying again at once does not help.
    Refused,
}

/// Take the key, again and again for [`WAIT`] at most while it is held.
/// `None` when it was not to be had in that time: see [`RETRY`].
pub fn take<T>(one_try: impl FnMut() -> Try<T>) -> Option<T> {
    take_within(WAIT, one_try)
}

fn take_within<T>(wait: Duration, mut one_try: impl FnMut() -> Try<T>) -> Option<T> {
    let begun = Instant::now();
    loop {
        match one_try() {
            Try::Taken(key) => return Some(key),
            Try::Refused => return None,
            Try::Held if begun.elapsed() >= wait => return None,
            Try::Held => std::thread::sleep(PAUSE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_that_is_let_go_soon_is_taken() {
        let mut tries = 0;
        let got = take(|| {
            tries += 1;
            if tries < 4 {
                Try::Held
            } else {
                Try::Taken("key")
            }
        });
        assert_eq!((got, tries), (Some("key"), 4));
    }

    #[test]
    fn a_key_that_stays_held_is_given_up_after_the_wait() {
        let (begun, mut tries) = (Instant::now(), 0);
        let wait = Duration::from_millis(200);
        let got = take_within(wait, || -> Try<()> {
            tries += 1;
            Try::Held
        });
        assert_eq!(got, None);
        assert!(begun.elapsed() >= wait);
        // With a pause between the tries, and not as fast as it can.
        assert!((2..=5).contains(&tries), "{tries}");
    }

    #[test]
    fn a_key_that_cannot_be_taken_is_tried_once() {
        let mut tries = 0;
        let got = take(|| -> Try<()> {
            tries += 1;
            Try::Refused
        });
        assert_eq!((got, tries), (None, 1));
    }
}
