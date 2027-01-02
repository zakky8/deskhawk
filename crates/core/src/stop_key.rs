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
/// not, and it gives the key up if it has it: it stays stopped until its
/// process ends, and another engine that runs can need the key. For that one
/// the pause is the longest time that the person is without a stop key.
pub const RETRY: Duration = Duration::from_secs(1);
/// How long a stop waits at most until the key is given up.
const GIVE_UP_WAIT: Duration = Duration::from_millis(500);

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

/// Wait until an engine that was just stopped has given its stop key up, so
/// that what it says next about the key is right. Not for long: the stop
/// itself holds already.
pub fn given_up(mut has_it: impl FnMut() -> bool) {
    let begun = Instant::now();
    while has_it() && begun.elapsed() < GIVE_UP_WAIT {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_waits_for_the_key_to_be_given_up_and_not_for_long() {
        let mut asked = 0;
        given_up(|| {
            asked += 1;
            asked < 4
        });
        assert_eq!(asked, 4);
        let begun = Instant::now();
        given_up(|| true);
        assert!(begun.elapsed() >= GIVE_UP_WAIT);
    }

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
