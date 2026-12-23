//! A loan of the clipboard for `paste`, kept by a thread of its own: it takes
//! the old content, holds it while our text is lent, and puts it back when it
//! is asked to or when the loan is dropped. What that takes differs between
//! the systems ([`Keeper`]). Who may still go on when the other side is late
//! is decided here, once.

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use deskhawk_core::{Error, Result, MAX_CLIPBOARD_MS};

use crate::held::Down;
use crate::paste::{with_the_old, Back, Lent, BACK_WAIT, LEND_WAIT};

/// How often the thread looks after what is lent.
pub const TEND: Duration = Duration::from_millis(10);

/// The waits of the one who lends.
#[derive(Clone, Copy, Debug)]
pub struct Waits {
    /// For the old content to be read.
    pub read: Duration,
    /// For our text to be there, once that is done.
    pub write: Duration,
    /// For the old content to be back.
    pub back: Duration,
}

impl Waits {
    pub const DEFAULT: Self = Self {
        read: LEND_WAIT.saturating_sub(Duration::from_millis(300)),
        write: Duration::from_millis(300),
        back: BACK_WAIT,
    };
}

/// The work of the thread. A keeper is made there and never leaves it.
pub trait Keeper {
    /// What tells our text from anything that is copied later.
    type Ours: Send + 'static;

    /// Keep the old content and put our text in its place. `may_change` is
    /// asked once, right before the first change. A no means that the caller
    /// has left: then nothing is changed. An error means the same, or it says
    /// that the old content is not back. What `give_back` needs is set before
    /// the first change: a panic after it leads there.
    fn take(&mut self, may_change: &dyn Fn() -> bool) -> Result<Self::Ours>;

    /// Called again and again while our text is lent.
    fn tend(&mut self) {}

    /// Put the old content back, unless another program has put something
    /// there since.
    fn give_back(&mut self) -> Result<Back>;

    /// Called at the end, when the caller has been told.
    fn stay(&mut self) {}
}

/// Who may go on: the thread, until it changes something, or the caller, who
/// then leaves with nothing changed.
const READING: u8 = 0;
const WRITING: u8 = 1;
const LEFT: u8 = 2;
/// The loan has ended, by itself after a fault too.
const OVER: u8 = 3;

fn step(turn: &AtomicU8, to: u8) -> bool {
    turn.compare_exchange(READING, to, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

/// The clipboard with our text on it.
pub struct Loan<'a> {
    ours: Box<dyn Fn() -> bool + 'a>,
    /// Never sends. The thread waits for its end.
    lent: Option<Sender<()>>,
    back: Receiver<Result<Back>>,
    wait: Duration,
}

impl Lent for Loan<'_> {
    fn ours(&self) -> bool {
        (self.ours)()
    }

    fn give_back(&mut self) -> Result<Back> {
        self.lent = None;
        await_back(&self.back, self.wait)
    }
}

/// How giving back went, once the loan has ended.
fn await_back(back: &Receiver<Result<Back>>, wait: Duration) -> Result<Back> {
    match back.recv_timeout(wait) {
        Ok(back) => back,
        Err(RecvTimeoutError::Timeout) => Err(late()),
        Err(RecvTimeoutError::Disconnected) => Err(ended_early()),
    }
}

pub(crate) fn late() -> Error {
    Error::timeout("the clipboard has not taken it yet; that is still being tried")
}

fn ended_early() -> Error {
    Error::os("the clipboard thread ended early")
}

fn thread(work: impl FnOnce() + Send + 'static) -> Result<()> {
    std::thread::Builder::new()
        .name("deskhawk-clipboard".into())
        .spawn(work)
        .map(drop)
        .map_err(|e| Error::os(format!("the clipboard: could not start a thread: {e}")))
}

/// Lend the clipboard. `start` makes the keeper, on its thread; `ours` says
/// whether our text is still what is on the clipboard. After an error the old
/// content is there, or the error says that it is not.
pub fn lend<'a, K: Keeper>(
    start: impl FnOnce() -> Result<K> + Send + 'static,
    ours: impl Fn(&K::Ours) -> bool + 'a,
    waits: Waits,
) -> Result<Loan<'a>> {
    let turn = Arc::new(AtomicU8::new(READING));
    let (taken_tx, taken) = mpsc::channel();
    let (lent, ended) = mpsc::channel::<()>();
    let (back_tx, back) = mpsc::channel();
    thread({
        let turn = turn.clone();
        move || {
            // From the first change until the old content is back the program
            // should not end, as little as while a key is down.
            let down = Cell::new(None);
            let may_change = || {
                let ours = Down::new();
                let may = step(&turn, WRITING);
                down.set(may.then_some(ours));
                may
            };
            // The keeper is held before it takes anything, so that a panic
            // midway gives back too.
            let mut held: Option<K> = None;
            let _ = catch_unwind(AssertUnwindSafe(|| {
                // A panic drops this, and the caller hears of it at once.
                let taken_tx = taken_tx;
                let took = start().and_then(|keeper| held.insert(keeper).take(&may_change));
                if took.is_err() {
                    // There is nothing to give back.
                    held = None;
                }
                let _ = taken_tx.send(took);
                let Some(keeper) = &mut held else { return };
                // A caller that left meanwhile has ended the loan too.
                while let Err(RecvTimeoutError::Timeout) = ended.recv_timeout(TEND) {
                    keeper.tend();
                }
            }));
            // Only a loan that was there can be over: a caller that hears of a
            // fault before the first change still leaves with nothing changed.
            let _ = turn.compare_exchange(WRITING, OVER, Ordering::SeqCst, Ordering::SeqCst);
            if let Some(mut keeper) = held {
                let back = keeper.give_back();
                down.set(None);
                let _ = back_tx.send(back);
                keeper.stay();
            }
        }
    })?;

    let mut answer = taken.recv_timeout(waits.read);
    // Without an answer the caller leaves, unless something is changed by now.
    let changed = answer.is_err() && !step(&turn, LEFT);
    if changed {
        // The thread is writing, which does not take long.
        answer = taken.recv_timeout(waits.write);
    }
    let e = match answer {
        Ok(token) => {
            let token = token?;
            return Ok(Loan {
                ours: Box::new(move || ours(&token) && turn.load(Ordering::SeqCst) == WRITING),
                lent: Some(lent),
                back,
                wait: waits.back,
            });
        }
        Err(RecvTimeoutError::Timeout) => {
            Error::timeout("the clipboard did not take the text in time; nothing was pasted")
        }
        Err(RecvTimeoutError::Disconnected) => ended_early(),
    };
    if !changed {
        return Err(e);
    }
    // The old content is off the clipboard. The loan ends here, and the caller
    // stays until it is back or the time for that is over.
    drop(lent);
    let back = await_back(&back, waits.back);
    Err(match taken.try_recv() {
        // The writing failed in the end, and this says where that led.
        Ok(Err(failed)) => failed,
        _ => with_the_old(e, back),
    })
}

/// Read the clipboard on a thread of its own, for as long as one read may
/// take: the program that copied the text may be slow to hand it over.
pub fn read(work: impl FnOnce() -> Result<String> + Send + 'static) -> Result<String> {
    read_within(work, Duration::from_millis(MAX_CLIPBOARD_MS))
}

fn read_within(
    work: impl FnOnce() -> Result<String> + Send + 'static,
    wait: Duration,
) -> Result<String> {
    let (tx, rx) = mpsc::channel();
    thread(move || {
        let _ = tx.send(work());
    })?;
    rx.recv_timeout(wait).unwrap_or_else(|e| {
        Err(match e {
            RecvTimeoutError::Timeout => {
                Error::timeout("the program that copied this did not hand it over in time")
            }
            RecvTimeoutError::Disconnected => ended_early(),
        })
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard};
    use std::time::Instant;

    use deskhawk_core::ErrorCode;

    use super::*;
    use crate::held::{anything_down, tests::alone, Turn};

    /// Every test that lends runs alone, because the count of what is down
    /// belongs to the whole process. At its end nothing of it may be left.
    struct Alone {
        _turn: MutexGuard<'static, ()>,
    }

    impl Alone {
        fn new() -> Self {
            Self { _turn: alone() }
        }
    }

    impl Drop for Alone {
        fn drop(&mut self) {
            let begun = Instant::now();
            while anything_down() && begun.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if !std::thread::panicking() {
                assert!(!anything_down(), "it never ends");
            }
        }
    }

    /// Short waits, so that no test takes long.
    const QUICK: Waits = Waits {
        read: Duration::from_millis(60),
        write: Duration::from_millis(60),
        back: Duration::from_millis(60),
    };
    /// Short ones too, but giving back has all the time it takes.
    const PATIENT: Waits = Waits {
        read: Duration::from_millis(120),
        back: Duration::from_secs(5),
        ..QUICK
    };
    /// Too long for either of them.
    const LONG: Duration = Duration::from_millis(400);

    const TOO_LATE: &str = "the clipboard did not take the text in time; nothing was pasted";
    const NOT_BACK: &str = "; the old clipboard content is not back: ";

    #[derive(Default)]
    struct State {
        now: String,
        /// Before it may change something, after that, before it gives back,
        /// and once the caller has been told.
        slow: [Duration; 4],
        /// Which of the first three of these fails.
        fails_at: Option<usize>,
        /// Which of them panics.
        panics_at: Option<usize>,
        /// When it looks after what is lent.
        panics: bool,
        changes: usize,
        tended: usize,
        /// It stayed at the end, when the caller had been told.
        stayed: bool,
        done: bool,
    }

    /// A clipboard whose thread is slow or fails where a test wants it.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<State>>);

    impl Fake {
        fn state(&self) -> MutexGuard<'_, State> {
            self.0.lock().unwrap_or_else(|p| p.into_inner())
        }

        fn wait(&self, at: usize) -> Result<()> {
            let slow = self.state().slow[at];
            std::thread::sleep(slow);
            assert!(self.state().panics_at != Some(at), "on purpose");
            if self.state().fails_at == Some(at) {
                return Err(Error::refused("no"));
            }
            Ok(())
        }

        fn lend(&self) -> Result<Loan<'_>> {
            self.lend_with(QUICK)
        }

        fn lend_with(&self, waits: Waits) -> Result<Loan<'_>> {
            self.state().now = "old".into();
            let keeper = Work {
                fake: self.clone(),
                old: String::new(),
            };
            lend(move || Ok(keeper), |ours| self.state().now == *ours, waits)
        }

        /// What is there once the thread has ended.
        fn after(&self) -> String {
            let begun = Instant::now();
            while !self.state().done {
                assert!(begun.elapsed() < Duration::from_secs(5), "it never ends");
                std::thread::sleep(Duration::from_millis(2));
            }
            self.state().now.clone()
        }
    }

    struct Work {
        fake: Fake,
        old: String,
    }

    impl Drop for Work {
        fn drop(&mut self) {
            self.fake.state().done = true;
        }
    }

    impl Keeper for Work {
        type Ours = String;

        fn take(&mut self, may_change: &dyn Fn() -> bool) -> Result<String> {
            self.fake.wait(0)?;
            if !may_change() {
                return Err(Error::timeout("the caller has left"));
            }
            self.old = std::mem::replace(&mut self.fake.state().now, "new".into());
            self.fake.state().changes += 1;
            self.fake.wait(1)?;
            Ok("new".into())
        }

        fn tend(&mut self) {
            let mut state = self.fake.state();
            state.tended += 1;
            assert!(!state.panics, "on purpose");
        }

        fn give_back(&mut self) -> Result<Back> {
            self.fake.wait(2)?;
            self.fake.state().now = self.old.clone();
            self.fake.state().changes += 1;
            Ok(Back::Old)
        }

        fn stay(&mut self) {
            self.fake.state().stayed = true;
            let _ = self.fake.wait(3);
        }
    }

    #[test]
    fn a_program_that_ends_waits_until_the_old_content_is_back() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().slow[2] = QUICK.back * 2;
        fake.state().slow[3] = QUICK.back * 4;
        let mut loan = fake.lend().unwrap();
        assert!(anything_down());
        // The caller does not wait for it any longer.
        assert_eq!(loan.give_back().unwrap_err(), late());
        assert_eq!(fake.state().now, "new");
        Turn::default().end(Duration::from_secs(5));
        assert_eq!(fake.state().now, "old");
        assert!(!fake.state().done, "what the thread does then can wait");
        assert_eq!(fake.after(), "old");
    }

    #[test]
    fn a_loan_ends_when_it_is_asked_to_or_dropped() {
        let _alone = Alone::new();
        for asked in [true, false] {
            let fake = Fake::default();
            let mut loan = fake.lend().unwrap();
            assert!(loan.ours());
            assert_eq!(fake.state().now, "new");
            if asked {
                assert_eq!(loan.give_back().unwrap(), Back::Old);
                assert!(!loan.ours());
            }
            drop(loan);
            assert_eq!(fake.after(), "old");
        }
    }

    #[test]
    fn a_thread_that_reads_for_too_long_changes_nothing() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().slow[0] = QUICK.read * 2;
        let e = fake.lend().err().unwrap();
        // Nothing was changed, so there is nothing to say about the old one.
        assert_eq!(e, Error::timeout(TOO_LATE));
        assert!(!anything_down(), "a program may end while it still reads");
        assert_eq!(fake.after(), "old");
        assert_eq!(fake.state().changes, 0);
    }

    /// The old content is off the clipboard then. The caller stays until it is
    /// back or cannot be, and says so when it is not.
    #[test]
    fn a_thread_that_writes_for_too_long_gives_back_by_itself() {
        let _alone = Alone::new();
        let still_tried = format!("{NOT_BACK}{}", late().message);
        for (waits, fails_at, says, then, after) in [
            (PATIENT, None, String::new(), "old", "old"),
            (PATIENT, Some(2), format!("{NOT_BACK}no"), "new", "new"),
            // It takes longer than the caller stays, and goes on.
            (QUICK, None, still_tried, "new", "old"),
        ] {
            let fake = Fake::default();
            fake.state().slow[1] = LONG;
            fake.state().fails_at = fails_at;
            let e = fake.lend_with(waits).err().unwrap();
            assert_eq!(e, Error::timeout(format!("{TOO_LATE}{says}")));
            assert_eq!(fake.state().now, then);
            assert_eq!(fake.after(), after);
        }
    }

    /// It puts the old content back itself and says so when that fails too.
    #[test]
    fn a_write_that_fails_late_is_told_in_its_own_words() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().slow[1] = LONG;
        fake.state().fails_at = Some(1);
        assert_eq!(fake.lend_with(PATIENT).err().unwrap(), Error::refused("no"));
    }

    #[test]
    fn a_thread_that_is_only_a_little_late_with_writing_is_waited_for() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().slow[1] = QUICK.read + QUICK.write / 4;
        assert!(fake.lend().is_ok());
        assert_eq!(fake.after(), "old");
    }

    #[test]
    fn a_refusal_reaches_the_caller_and_nothing_is_given_back() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().fails_at = Some(0);
        assert_eq!(fake.lend().err().unwrap().message, "no");
        assert_eq!(fake.after(), "old");
        assert_eq!(fake.state().changes, 0);
    }

    #[test]
    fn a_thread_that_is_slow_to_give_back_goes_on_after_the_caller_was_told() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().slow[2] = QUICK.back * 2;
        let mut loan = fake.lend().unwrap();
        assert_eq!(loan.give_back().unwrap_err().code, ErrorCode::Timeout);
        assert_eq!(fake.state().now, "new");
        assert_eq!(fake.after(), "old");
    }

    #[test]
    fn a_panic_of_the_thread_gives_the_old_content_back() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().panics = true;
        fake.state().now = "old".into();
        let keeper = Work {
            fake: fake.clone(),
            old: String::new(),
        };
        // On X11 a look at the clipboard still says so: our window owns it.
        let mut loan = lend(move || Ok(keeper), |_| true, QUICK).unwrap();
        assert_eq!(fake.after(), "old");
        assert!(!loan.ours());
        assert_eq!(fake.state().tended, 1);
        assert_eq!(loan.give_back().unwrap(), Back::Old);
        // On X11 the old content is only there for as long as that lasts.
        assert!(fake.state().stayed);
    }

    #[test]
    fn a_panic_right_after_the_first_change_gives_the_old_content_back() {
        let _alone = Alone::new();
        for (fails_at, says, after) in [
            (None, String::new(), "old"),
            (Some(2), format!("{NOT_BACK}no"), "new"),
        ] {
            let fake = Fake::default();
            fake.state().panics_at = Some(1);
            fake.state().fails_at = fails_at;
            let e = fake.lend_with(PATIENT).err().unwrap();
            assert_eq!(e.message, ended_early().message + &says);
            assert_eq!(fake.after(), after);
            assert!(fake.state().stayed);
        }
    }

    #[test]
    fn a_panic_before_the_first_change_says_nothing_about_the_old_content() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().panics_at = Some(0);
        fake.state().fails_at = Some(2);
        assert_eq!(fake.lend().err().unwrap(), ended_early());
        assert_eq!(fake.after(), "old");
    }

    #[test]
    fn a_panic_while_it_gives_back_is_told() {
        let _alone = Alone::new();
        let fake = Fake::default();
        fake.state().panics_at = Some(2);
        let mut loan = fake.lend().unwrap();
        assert_eq!(loan.give_back().unwrap_err(), ended_early());
        assert_eq!(fake.after(), "new");
    }

    #[test]
    fn a_read_ends_in_time() {
        assert_eq!(read(|| Ok("text".into())).unwrap(), "text");
        let begun = Instant::now();
        let slow = || {
            std::thread::sleep(QUICK.read * 2);
            Ok(String::new())
        };
        let e = read_within(slow, QUICK.read).unwrap_err();
        assert_eq!(e.code, ErrorCode::Timeout);
        assert!(begun.elapsed() < QUICK.read * 2);
        assert_eq!(read(|| panic!("on purpose")).unwrap_err(), ended_early());
    }

    #[test]
    fn the_waits_of_a_loan_add_up_to_what_a_paste_counts_with() {
        let waits = Waits::DEFAULT;
        assert_eq!(waits.read + waits.write, LEND_WAIT);
        assert_eq!(waits.back, BACK_WAIT);
    }
}
