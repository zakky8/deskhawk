//! What the callers have asked for and the overlay's thread has not done yet.
//!
//! Only the last word on each thing is kept (the first for how a step ended): a
//! badge that was replaced before it was drawn is never seen. So the list has a
//! fixed most length, also when the overlay's thread hangs, and a call never
//! has to wait for it.

use std::sync::{Mutex, PoisonError};

use crate::Command;

/// The things a command can be about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum About {
    /// Where the pointer goes. The way there is kept with the pointer itself.
    Place,
    /// A click or a scroll, also kept with the pointer.
    Mark,
    Writing,
    Label,
    Pill,
    Badge,
    Outline,
    OutlineEnd,
    Keys,
    Tray,
    BarOpen,
    BarClose,
    Everything,
    End,
}

fn about(command: &Command) -> About {
    match command {
        Command::PointerTo(..) | Command::PointerDragTo(..) => About::Place,
        Command::PointerClick(..) | Command::PointerScroll(..) => About::Mark,
        Command::PointerHide | Command::PointerWriting(_) => About::Writing,
        Command::PointerLabel(_) => About::Label,
        Command::Status(..) | Command::StatusHide => About::Pill,
        Command::Badge(_) | Command::BadgeHide => About::Badge,
        Command::Outline(_) | Command::OutlineHide => About::Outline,
        Command::OutlineEnd(..) => About::OutlineEnd,
        Command::Keys(_) | Command::KeysHide => About::Keys,
        Command::Tray(_) => About::Tray,
        Command::BarOpen => About::BarOpen,
        Command::BarClose => About::BarClose,
        Command::Clear => About::Everything,
        Command::Quit => About::End,
    }
}

/// True when `new` leaves nothing of `old` to be seen.
fn replaces(new: About, old: About) -> bool {
    match new {
        About::Outline => matches!(old, About::Outline | About::OutlineEnd),
        // Closing also undoes an opening. Opening after a closing is a bar
        // with nothing in it, so there the closing stays.
        About::BarClose => matches!(old, About::BarOpen | About::BarClose),
        About::Everything => !matches!(
            old,
            About::Label | About::Tray | About::BarOpen | About::BarClose | About::End
        ),
        _ => new == old,
    }
}

#[derive(Default)]
pub struct Mail(Mutex<Vec<Command>>);

impl Mail {
    pub fn put(&self, command: Command) {
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let new = about(&command);
        // The other way round for the end of an outline: a step ends once, so
        // of two ends the first one stands, as in `Outline::end`. One that
        // waits belongs to the last outline, because a new outline removes it.
        if new == About::OutlineEnd && waiting.iter().any(|old| about(old) == new) {
            return;
        }
        waiting.retain(|old| !replaces(new, about(old)));
        waiting.push(command);
    }

    /// Everything that waits, in order.
    pub fn take(&self) -> Vec<Command> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Rect;
    use crate::{Badge, Outcome, State, Tray};

    fn end(outcome: Outcome) -> Command {
        Command::OutlineEnd(outcome)
    }

    fn badge(text: &str) -> Command {
        Command::Badge(Badge {
            text: text.into(),
            ..Badge::default()
        })
    }

    #[test]
    fn a_thread_that_never_reads_makes_nothing_pile_up() {
        let mail = Mail::default();
        for i in 0..2000 {
            for command in [
                Command::PointerTo(i, i),
                Command::PointerDragTo(i, i),
                Command::PointerClick(1, false),
                Command::PointerScroll(0, 1),
                Command::PointerWriting(true),
                Command::PointerHide,
                Command::PointerLabel(i.to_string()),
                Command::Status(State::Acting, i.to_string()),
                Command::StatusHide,
                badge(&i.to_string()),
                Command::BadgeHide,
                Command::Outline(Rect::new(i, i, 9, 9)),
                end(Outcome::Failed),
                Command::OutlineHide,
                end(Outcome::Failed),
                Command::Keys("a".into()),
                Command::KeysHide,
                Command::Tray(Some(Tray {
                    state: State::Idle,
                    tip: i.to_string(),
                })),
                Command::BarOpen,
                Command::BarClose,
                Command::BarOpen,
            ] {
                mail.put(command);
            }
            if i % 3 == 0 {
                mail.put(Command::Clear);
            }
            if i % 7 == 0 {
                mail.put(Command::Quit);
            }
            let waiting = mail.0.lock().expect("the list").len();
            assert!(waiting <= 14, "{waiting} after round {i}");
        }
    }

    #[test]
    fn the_last_word_on_each_thing_is_kept_in_order() {
        let mail = Mail::default();
        mail.put(badge("one"));
        mail.put(Command::Outline(Rect::new(1, 1, 5, 5)));
        mail.put(end(Outcome::Failed));
        mail.put(Command::Outline(Rect::new(2, 2, 5, 5)));
        mail.put(badge("two"));
        mail.put(end(Outcome::Confirmed));
        let all = mail.take();
        assert!(matches!(&all[..], [
            Command::Outline(rect),
            Command::Badge(badge),
            Command::OutlineEnd(Outcome::Confirmed),
        ] if rect.x == 2 && badge.text == "two"));
        assert!(mail.take().is_empty());

        // An outline ends once.
        mail.put(end(Outcome::Confirmed));
        mail.put(end(Outcome::Failed));
        assert!(matches!(
            &mail.take()[..],
            [Command::OutlineEnd(Outcome::Confirmed)]
        ));

        // What was asked for before everything was cleared is gone, and what
        // clearing leaves alone is not.
        mail.put(badge("old"));
        mail.put(Command::Tray(None));
        mail.put(Command::PointerLabel("claude".into()));
        mail.put(Command::Clear);
        mail.put(badge("new"));
        assert!(matches!(&mail.take()[..], [
            Command::Tray(None),
            Command::PointerLabel(_),
            Command::Clear,
            Command::Badge(badge),
        ] if badge.text == "new"));
    }
}
