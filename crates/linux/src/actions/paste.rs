//! `paste`: Ctrl+V into the control with the focus, with the text on the
//! clipboard for that moment. What is asked on the way, in what order, and
//! how long the text stays is in `deskhawk_scene::paste`; the clipboard is
//! in `selection`. It is real input, so a Wayland session has none of it.

use std::cell::Cell;

use deskhawk_core::{Bounds, Effect, Error, ErrorCode, Result, StepResult};
use deskhawk_scene::keys;
use deskhawk_scene::paste::{self, App, Pace, PASSWORD};

use super::{Ran, Stop};
use crate::engine::Engine;
use crate::system::{ElementOp, Handle};

const PASTE_CHORD: &str = "ctrl+v";

/// The app that a paste goes to.
struct Editor<'a> {
    engine: &'a Engine,
    bounds: &'a dyn Bounds,
    /// The window that the keys are meant for, which has to stay in front.
    window: u64,
    /// The field that the paste names, which has to keep the focus.
    field: Option<Handle>,
    /// That field, else the control with the focus, when one says so.
    control: Option<Handle>,
    /// Timeline position just before the keys.
    seq0: Cell<u64>,
}

impl App for Editor<'_> {
    fn hides(&self) -> Option<bool> {
        // The control when it has the focus, else whichever has it now.
        let sys = &self.engine.sys;
        let control = self.control.clone().filter(|c| sys.has_focus(c));
        sys.hides_text(&control.or_else(|| sys.focused(self.window))?)
    }

    fn in_field(&self) -> bool {
        let sys = &self.engine.sys;
        let field = self.field.as_ref();
        field.is_none_or(|field| sys.holds_focus(self.window, field))
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.keyboard()
    }

    fn in_front(&self) -> bool {
        self.engine.still_in_front(self.window).is_ok()
    }

    fn clear(&self) -> Result<()> {
        self.engine.still_clear().map_err(Stop::into_error)
    }

    fn press(&self) -> Result<()> {
        let keys = keys::parse_chord(PASTE_CHORD)?;
        self.seq0.set(self.engine.timeline.seq());
        self.engine.sys.press(&keys).map_err(|e| e.why)
    }

    fn text(&self) -> Option<String> {
        self.engine.sys.field_text(self.control.as_ref()?)
    }

    fn busy(&self) -> bool {
        let control = self.control.as_ref();
        control.is_some_and(|control| !self.engine.sys.answers(control))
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
        self.need_input()?;
        let target = into
            .map(|r| self.resolve_ref(r))
            .transpose()
            .map_err(|e| Stop::from_error("none", e))?;
        if target.as_ref().is_some_and(|t| t.element.password) {
            return Err(Stop::refused(ErrorCode::Refused, PASSWORD));
        }

        // Without a ref the text is for the window that has the keyboard now,
        // not for one that comes to the front while the step waits.
        let begun = self.foreground();
        // Kept until the old content is back: another step's keys would meet
        // our text on the clipboard.
        let _turn = self.clear_for_input()?;
        let (window, field) = match target {
            Some(t) => {
                self.front(t.window)?;
                self.sys
                    .element_op(&t.handle, &ElementOp::Focus)
                    .map_err(|e| Stop::from_error("input", e))?;
                if self.still_in_front(t.window).is_err() {
                    return Err(Stop::refused(
                        ErrorCode::Refused,
                        "the element's window is not in front",
                    ));
                }
                self.baseline_after_focus(t.window);
                (t.window, Some(t.handle))
            }
            None => {
                if begun == 0 {
                    return Err(Stop::refused(
                        ErrorCode::Refused,
                        "no window has the keyboard",
                    ));
                }
                self.baseline(begun);
                (begun, None)
            }
        };
        let control = field.clone().or_else(|| self.sys.focused(window));

        let editor = Editor {
            engine: self,
            bounds,
            window,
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
