//! `paste`: Ctrl+V into the control with the focus, with the text on the
//! clipboard for that moment. What is asked on the way, in what order, and
//! how long the text stays is in `deskhawk_scene::paste`; the clipboard is
//! `deskhawk_input`'s.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use deskhawk_core::{Bounds, Effect, Error, ErrorCode, Result, StepResult};
use deskhawk_scene::paste::{self, App, Pace, PASSWORD};
use windows::Win32::UI::Accessibility::IUIAutomationElement;

use super::{if_own, Ran, Stop, PATTERN_DEADLINE};
use crate::engine::Engine;
use crate::pool::{Mta, Pending, Uia};
use crate::{surface, uia, winlist};

const PASTE_CHORD: &str = "ctrl+v";
/// How long one question about the focus or the field's text may take.
const LOOK_DEADLINE: Duration = Duration::from_millis(300);
/// How long the app gets to show that it takes messages.
const ANSWER_MS: u32 = 50;
/// The text of a field that is longer, in UTF-16 units, is not compared.
const MOST_FIELD: usize = 2_000_000;

/// A control of the app, given back on a worker thread.
struct Control<'a> {
    engine: &'a Engine,
    handle: Option<Mta<IUIAutomationElement>>,
}

impl Drop for Control<'_> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.engine.pool.dispose(handle);
        }
    }
}

/// The app that a paste goes to.
struct Editor<'a> {
    engine: &'a Engine,
    bounds: &'a dyn Bounds,
    /// The window that the keys are meant for, which has to stay in front.
    front: u64,
    /// The field that the paste names, else the control with the focus, when
    /// there is one that says so.
    control: Control<'a>,
    /// The paste names its field, which has to keep the focus.
    named: bool,
    /// A read that the app has not answered yet. There is never a second one
    /// beside it, or a busy app would hold up one worker after the other.
    asked: RefCell<Option<Pending<Option<String>>>>,
    /// Timeline position just before the keys.
    seq0: Cell<u64>,
}

impl App for Editor<'_> {
    fn hides(&self) -> Option<bool> {
        self.engine
            .pool
            .run(LOOK_DEADLINE, uia::focused_is_password)
            .ok()
    }

    fn in_field(&self) -> bool {
        if !self.named {
            return true;
        }
        let Some(handle) = self.control.handle.clone() else {
            return false;
        };
        let holds = move |system: &Uia| {
            let element = handle;
            uia::holds_focus(system, &element.0)
        };
        self.engine.pool.run(LOOK_DEADLINE, holds).unwrap_or(false)
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.keyboard()
    }

    fn in_front(&self) -> bool {
        winlist::foreground() == self.front
    }

    fn clear(&self) -> Result<()> {
        self.engine.still_clear().map_err(Stop::into_error)
    }

    fn press(&self) -> Result<()> {
        self.seq0.set(self.engine.timeline.seq());
        deskhawk_input::press(PASTE_CHORD)
    }

    fn text(&self) -> Option<String> {
        let mut asked = self.asked.borrow_mut();
        let read = match asked.take() {
            Some(read) => read,
            None => {
                let handle = self.control.handle.clone()?;
                self.engine.pool.begin(None, move |_| {
                    // Bound whole, so the closure owns the `Mta` wrapper and not the bare interface.
                    let element = handle;
                    uia::field_text(&element.0, MOST_FIELD)
                })
            }
        };
        match read.wait(LOOK_DEADLINE) {
            Some(text) => text.ok().flatten(),
            None => {
                *asked = Some(read);
                None
            }
        }
    }

    fn busy(&self) -> bool {
        winlist::exists(self.front) && !uia::answers(winlist::hwnd_of(self.front), ANSWER_MS)
    }
}

impl Engine {
    pub(super) fn paste(
        &self,
        result: StepResult,
        text: &str,
        into: Option<&str>,
        bounds: &dyn Bounds,
    ) -> StepResult {
        match self.paste_text(text, into, bounds) {
            Err(stop) => self.finish(result, Err(stop)),
            Ok((ran, shown)) => {
                let mut result = self.finish(result, Ok(ran));
                // Anything may have changed in the window meanwhile. Only
                // the field itself says whether it has the text.
                result.effect = if shown {
                    Effect::Confirmed
                } else {
                    Effect::Unverified
                };
                result
            }
        }
    }

    /// Paste, and say whether the field shows the text.
    fn paste_text(
        &self,
        text: &str,
        into: Option<&str>,
        bounds: &dyn Bounds,
    ) -> std::result::Result<(Ran, bool), Stop> {
        let failed = |e: Error| Stop::from_error("clipboard", e);
        paste::check(text).map_err(failed)?;
        if let Some(r) = into.filter(|r| surface::is_ref(r)) {
            return Err(Stop::refused(
                ErrorCode::Unsupported,
                format!("{r} is read from the picture, which does not tell a password field from another one; use `type`"),
            ));
        }
        let target = into
            .map(|r| self.resolve_ref(r))
            .transpose()
            .map_err(|e| Stop::from_error("none", e))?;
        let (window, password, handle) = match target {
            Some(t) => (Some(t.window), t.element.password, Some(t.handle)),
            None => (None, false, None),
        };
        let mut control = Control {
            engine: self,
            handle,
        };
        if password {
            return Err(Stop::refused(ErrorCode::Refused, PASSWORD));
        }

        // Without a ref the text is for the window that has the keyboard now,
        // not for one that comes to the front while the step waits.
        let begun = winlist::foreground();
        // Kept until the old content is back: another step's keys would meet
        // our text on the clipboard.
        let _turn = self.clear_for_input()?;
        let front = match window {
            Some(window) => {
                self.front(window)?;
                if let Some(handle) = control.handle.clone() {
                    self.pool
                        .run(PATTERN_DEADLINE, move |_| {
                            let element = handle;
                            uia::set_focus(&element.0)
                        })
                        .map_err(|e| Stop::from_error("input", e))?;
                }
                let front = if_own(winlist::foreground(), window).ok_or_else(|| {
                    Stop::refused(ErrorCode::Refused, "the element's window is not in front")
                })?;
                self.baseline_after_focus(window);
                front
            }
            None => {
                if begun == 0 {
                    return Err(Stop::refused(
                        ErrorCode::Refused,
                        "no window has the keyboard",
                    ));
                }
                self.baseline(begun);
                control.handle = self.pool.run(LOOK_DEADLINE, uia::focused).ok();
                begun
            }
        };

        let editor = Editor {
            engine: self,
            bounds,
            front,
            control,
            named: into.is_some(),
            asked: RefCell::new(None),
            seq0: Cell::new(self.timeline.seq()),
        };
        let done = paste::paste(text, &deskhawk_input::Clipboard, &editor, &Pace::default())
            .map_err(failed)?;
        let mut ran = self.input_ran(Some(window.unwrap_or(front)), editor.seq0.get(), true);
        ran.route = "clipboard";
        ran.detail = done.detail;
        Ok((ran, done.shown))
    }
}

#[cfg(test)]
mod tests {
    use deskhawk_core::Step;

    use super::super::echo;

    #[test]
    fn the_echo_of_a_paste_never_shows_the_text() {
        let paste = |into: Option<&str>| Step::Paste {
            text: "hunter2".into(),
            into: into.map(Into::into),
        };
        for masked in [false, true] {
            assert_eq!(echo(&paste(Some("e5")), masked), "paste <7 chars> into e5");
            assert_eq!(echo(&paste(None), masked), "paste <7 chars>");
        }
    }
}
