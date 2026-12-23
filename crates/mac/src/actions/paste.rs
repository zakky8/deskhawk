//! `paste`: Cmd+V into the control with the focus, with the text on the
//! pasteboard for that moment. What is asked on the way, in what order, and
//! how long the text stays is in `deskhawk_scene::paste`; the pasteboard is
//! in `board`.

use std::cell::Cell;

use deskhawk_core::{Bounds, Effect, Error, ErrorCode, Result, StepResult};
use deskhawk_scene::paste::{self, App, Pace, PASSWORD};

use super::{Ran, Stop};
use crate::engine::Engine;
use crate::sys::Handle;
use crate::{keycodes, plan};

const PASTE_CHORD: &str = "cmd+v";

/// The app that a paste goes to.
struct Editor<'a> {
    engine: &'a Engine,
    bounds: &'a dyn Bounds,
    /// The window that the keys are meant for, and its app.
    window: u64,
    pid: u32,
    /// The window in front, which has to stay the same: `window`, or one of
    /// its app that lies over it.
    front: u64,
    /// The field that the paste names, which has to keep the focus.
    field: Option<Handle>,
    /// That field, else the control with the focus, when one says so.
    control: Option<Handle>,
    /// Timeline position just before the keys.
    seq0: Cell<u64>,
}

impl App for Editor<'_> {
    fn hides(&self) -> Option<bool> {
        self.engine.sys.focused_is_password()
    }

    fn in_field(&self) -> bool {
        let field = self.field.as_ref();
        field.is_none_or(|field| self.engine.sys.holds_focus(field))
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.keyboard()
    }

    fn in_front(&self) -> bool {
        let engine = self.engine;
        // Without a field the text is for the window that was in front, even
        // when the app gives the keys to one that lies behind its dialog.
        engine.in_front(self.window, self.pid) == Some(self.front)
            && (self.field.is_some() || engine.still_in_front(self.front).is_ok())
    }

    fn clear(&self) -> Result<()> {
        self.engine.still_clear().map_err(Stop::into_error)
    }

    fn press(&self) -> Result<()> {
        let keys = keycodes::parse_chord(PASTE_CHORD)?;
        self.seq0.set(self.engine.timeline.seq());
        self.engine.sys.send(&plan::chord_plan(&keys))
    }

    fn text(&self) -> Option<String> {
        self.engine.sys.field_text(self.control.as_ref()?)
    }

    fn busy(&self) -> bool {
        !self.engine.sys.answers(self.pid)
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
        let target = into
            .map(|r| self.resolve_ref(r))
            .transpose()
            .map_err(|e| Stop::from_error("none", e))?;
        if target.as_ref().is_some_and(|t| t.element.password) {
            return Err(Stop::refused(ErrorCode::Refused, PASSWORD));
        }

        // Without a ref the text is for the window that has the keyboard now,
        // not for one that comes to the front while the step waits.
        let begun = self.window(self.foreground());
        // Kept until the old content is back: another step's keys would meet
        // our text on the clipboard.
        let _turn = self.clear_for_input()?;
        let (window, pid, front, field) = match target {
            Some(t) => {
                self.front(t.window)?;
                self.sys
                    .set_focus(&t.handle)
                    .map_err(|e| Stop::from_error("input", e))?;
                let front = self.in_front(t.window, t.pid).ok_or_else(|| {
                    Stop::refused(ErrorCode::Refused, "the element's window is not in front")
                })?;
                self.baseline_after_focus(t.window, t.pid);
                (t.window, t.pid, front, Some(t.handle))
            }
            None => {
                let Some(front) = begun else {
                    return Err(Stop::refused(
                        ErrorCode::Refused,
                        "no window has the keyboard",
                    ));
                };
                self.baseline(front.id);
                (front.id, front.pid, front.id, None)
            }
        };
        let control = field.clone().or_else(|| self.sys.focused());

        let editor = Editor {
            engine: self,
            bounds,
            window,
            pid,
            front,
            field,
            control,
            seq0: Cell::new(self.timeline.seq()),
        };
        let done =
            paste::paste(text, self.sys.clipboard(), &editor, &Pace::default()).map_err(failed)?;
        let mut ran = self.input_ran(Some(window), editor.seq0.get(), true);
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
