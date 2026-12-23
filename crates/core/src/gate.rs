//! A gate between a step and the thread that acts for it.
//!
//! An action on another program runs on a thread of its own, because the
//! program may take its time to answer. What comes before the action can
//! take time as well: the program is asked which actions an element offers.
//! The step does not wait for ever, and by then it has to know whether the
//! action went out or not. A [`Gate`] settles that between the two: the
//! action goes through it right before it goes out, and the step shuts it
//! when it stops waiting. Only one of them comes first.
//!
//! The app limit can only be asked by the thread of the step, and it can
//! change while the program answers. A [`Question`] lets the other thread
//! ask it through that one.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

use crate::{Error, Result};

const OPEN: u8 = 0;
const PASSED: u8 = 1;
const SHUT: u8 = 2;

/// Lets one action through, until it is shut.
#[derive(Debug, Default)]
pub struct Gate(AtomicU8);

impl Gate {
    /// Right before the action: may it go out? `false` once the step has
    /// stopped waiting for it, and the action must not be done then.
    pub fn pass(&self) -> bool {
        self.settle(PASSED)
    }

    /// The step stops waiting. `true` when the action had not gone out: it
    /// will not do so any more. `false` when it is out there.
    pub fn shut(&self) -> bool {
        self.settle(SHUT)
    }

    /// Did the action go out?
    pub fn passed(&self) -> bool {
        self.0.load(Ordering::Acquire) == PASSED
    }

    /// Take the gate from open to `to`, unless it was settled before.
    fn settle(&self, to: u8) -> bool {
        let was = self
            .0
            .compare_exchange(OPEN, to, Ordering::AcqRel, Ordering::Acquire);
        was.is_ok()
    }
}

/// What the thread of an action asks the thread of its step right before
/// the action, and waits for.
pub struct Question {
    asked: Receiver<()>,
    told: SyncSender<Result<()>>,
}

impl Question {
    /// The question for the step, and for the thread of the action how it
    /// is put. That is an error once nobody is there to answer.
    pub fn new() -> (Question, impl Fn() -> Result<()> + Send + 'static) {
        let (ask, asked) = sync_channel(1);
        let (told, answer) = sync_channel(1);
        let put = move || {
            let nobody = || Error::timeout("nobody waits for this any more");
            ask.send(()).map_err(|_| nobody())?;
            answer.recv().unwrap_or_else(|_| Err(nobody()))
        };
        (Question { asked, told }, put)
    }

    /// Answer it, when it was put. The step looks again and again while it
    /// waits for the action.
    pub fn answer(&self, look: impl FnOnce() -> Result<()>) {
        if self.asked.try_recv().is_ok() {
            // It is as well when nobody is there to hear it.
            let _ = self.told.try_send(look());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorCode;
    use std::time::Duration;

    #[test]
    fn an_action_goes_out_or_is_called_off_and_never_both() {
        let gate = Gate::default();
        assert!(!gate.passed());
        assert!(gate.pass());
        assert!(gate.passed());
        assert!(!gate.shut(), "it is out there");
        assert!(!gate.pass(), "it goes out once");

        let gate = Gate::default();
        assert!(gate.shut());
        assert!(!gate.pass(), "nobody waits for it any more");
        assert!(!gate.passed());
    }

    #[test]
    fn of_two_threads_only_one_comes_first() {
        for _ in 0..500 {
            let gate = Gate::default();
            let (went, called_off) = std::thread::scope(|scope| {
                let went = scope.spawn(|| gate.pass());
                let called_off = gate.shut();
                (went.join().unwrap(), called_off)
            });
            assert_ne!(went, called_off);
        }
    }

    #[test]
    fn a_question_is_answered_by_the_step_each_time_it_is_put() {
        let (question, put) = Question::new();
        question.answer(|| panic!("nobody asked"));
        let acts = std::thread::spawn(move || [put(), put(), put()]);
        let mut left = [Ok(()), Err(Error::refused("it changed meanwhile")), Ok(())].into_iter();
        while !acts.is_finished() {
            question.answer(|| left.next().expect("asked three times"));
            std::thread::sleep(Duration::from_millis(1));
        }
        let heard = acts.join().unwrap();
        assert!(heard[0].is_ok() && heard[2].is_ok());
        let error = heard[1].as_ref().unwrap_err();
        assert_eq!(error.message, "it changed meanwhile");
    }

    #[test]
    fn a_question_nobody_answers_any_more_is_an_error() {
        // Put after the step has gone, and gone while it waits for the
        // answer.
        for early in [true, false] {
            let (question, put) = Question::new();
            let acts = std::thread::spawn(move || {
                if early {
                    std::thread::sleep(Duration::from_millis(30));
                }
                put()
            });
            if !early {
                question.asked.recv().unwrap();
            }
            drop(question);
            let error = acts.join().unwrap().unwrap_err();
            assert_eq!(error.code, ErrorCode::Timeout);
        }
    }
}
