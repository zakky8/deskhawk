//! The button that `drag` holds and the keys that `hold` and `click --with`
//! hold, for the loops in `deskhawk_scene::held`. The events go out through
//! [`Sys`], so this is tested with the pretend desktop.

use std::cell::Cell;
use std::time::Duration;

use deskhawk_core::{Error, MouseButton, Result};
use deskhawk_scene::held::{Keyboard, Mouse, Point};

use crate::guard::Guard;
use crate::keycodes::{self, MacKey};
use crate::plan::{self, InputEvent};
use crate::sys::Sys;

/// How often letting go is tried, and how many looks, 2 ms apart, the
/// system gets to show it after each.
const TRIES: usize = 3;
const LOOKS: usize = 25;

/// Post the event that lets go, and see that it did. The system takes an
/// event without a word when it does nothing with it.
fn let_go(sys: &dyn Sys, up: InputEvent, is_down: impl Fn() -> bool) -> Result<()> {
    for _ in 0..TRIES {
        if sys.send(std::slice::from_ref(&up)).is_ok() {
            for _ in 0..LOOKS {
                if !is_down() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
    Err(Error::os("the system did not take the release"))
}

/// The mouse button of a drag.
pub(crate) struct Button<'a> {
    pub sys: &'a dyn Sys,
    pub button: MouseButton,
}

impl Mouse for Button<'_> {
    fn go_to(&self, (x, y): Point) -> Result<()> {
        self.sys.send(&plan::go_plan(x, y))
    }

    fn press(&self, (x, y): Point) -> Result<()> {
        self.sys.send(&[InputEvent::Down {
            x,
            y,
            button: self.button,
            clicks: 1,
            flags: 0,
        }])
    }

    fn drag_to(&self, (x, y): Point) -> Result<()> {
        let button = self.button;
        self.sys.send(&[InputEvent::Drag { x, y, button }])
    }

    fn release(&self, (x, y): Point) -> Result<()> {
        let up = InputEvent::Up {
            x,
            y,
            button: self.button,
            clicks: 1,
            flags: 0,
        };
        let_go(self.sys, up, || self.sys.button_down())
    }
}

/// The keyboard, key by key.
pub(crate) struct Board<'a> {
    sys: &'a dyn Sys,
    guard: &'a Guard,
    /// The modifiers in force. Every key event carries them: an app reads a
    /// shortcut from the event, not from the keyboard.
    flags: Cell<u64>,
}

impl<'a> Board<'a> {
    /// For these keys. A modifier among them that the person holds already
    /// is not pressed, so it counts from the start.
    pub fn new(sys: &'a dyn Sys, guard: &'a Guard, keys: &[MacKey]) -> Self {
        let held = |k: &&MacKey| k.flag != 0 && sys.key_down(**k);
        let flags = keys.iter().filter(held).fold(0, |all, k| all | k.flag);
        Self {
            sys,
            guard,
            flags: Cell::new(flags),
        }
    }
}

impl Keyboard for Board<'_> {
    type Key = MacKey;

    fn is_down(&self, key: MacKey) -> bool {
        self.sys.key_down(key)
    }

    fn press(&self, key: MacKey) -> Result<()> {
        for side in keycodes::both_sides(key.code) {
            self.guard.forget_key(side);
        }
        let flags = self.flags.get() | key.flag;
        self.sys.send(&[InputEvent::Key {
            code: key.code,
            down: true,
            flags,
        }])?;
        self.flags.set(flags);
        Ok(())
    }

    fn release(&self, key: MacKey) -> Result<()> {
        self.flags.set(self.flags.get() & !key.flag);
        let up = InputEvent::Key {
            code: key.code,
            down: false,
            flags: self.flags.get(),
        };
        // Still down, but not through us, when the person holds it by now.
        let theirs = || {
            keycodes::both_sides(key.code)
                .into_iter()
                .any(|side| self.guard.persons_key(side))
        };
        let_go(self.sys, up, || self.sys.key_down(key) && !theirs())
    }

    fn persons(&self, key: MacKey) -> bool {
        self.guard.persons_key(key.code)
    }
}
