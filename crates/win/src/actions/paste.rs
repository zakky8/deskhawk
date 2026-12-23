//! `paste`: Ctrl+V into the control with the focus, with the text on the
//! clipboard for that moment. What is asked on the way, in what order, and
//! how long the text stays is in `deskhawk_scene::paste`; the clipboard is
//! `deskhawk_input`'s.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use deskhawk_core::{Bounds, Effect, Error, ErrorCode, Result, Step, StepNotice, StepResult};
use deskhawk_scene::paste::{self, App, Pace, PASSWORD};
use windows::Win32::UI::Accessibility::IUIAutomationElement;

use super::{if_own, notice, notice_on, within, Ran, Stop, NOTICE_DEADLINE, PATTERN_DEADLINE};
use crate::engine::{Engine, RefTarget};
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
                self.engine.pool.begin(None, move |system| {
                    // Bound whole, so the closure owns the `Mta` wrapper and not the bare interface.
                    let element = handle;
                    uia::field_text(system, &element.0, MOST_FIELD)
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

    /// What the watcher is told of a paste: the same as of a `type`, so never
    /// the text. `named` is the field that the paste names, `front` the window
    /// that has the keyboard.
    pub(super) fn paste_notice(
        &self,
        step: &Step,
        named: Option<RefTarget>,
        front: u64,
    ) -> StepNotice {
        #[cfg(test)]
        self.stand_in
            .notices
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let told = match named {
            Some(field) => {
                let secret = self.hides_text(&field.element.r);
                let place = self.place_now(&field, Instant::now() + NOTICE_DEADLINE);
                let told = notice_on(step, field.window, &field.element, place, secret);
                self.pool.dispose(field.handle);
                told
            }
            None => {
                let secret = self.focus_hides_text(NOTICE_DEADLINE);
                // The model may name another control when a signal waits.
                let current = !self.signals.is_due(front);
                match current.then(|| self.focused_in(front)).flatten() {
                    Some(e) => notice_on(step, front, &e, Some(e.rect), secret),
                    None => notice(step, front, ("", ""), None, secret),
                }
            }
        };
        within(crate::look::virtual_screen(), told)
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
        let (window, element, handle) = match target {
            Some(t) => (Some(t.window), Some(t.element), Some(t.handle)),
            None => (None, None, None),
        };
        let mut control = Control {
            engine: self,
            handle,
        };
        if element.as_ref().is_some_and(|e| e.password) {
            return Err(Stop::refused(ErrorCode::Refused, PASSWORD));
        }

        // Without a ref the text is for the window that has the keyboard now,
        // not for one that comes to the front while the step waits.
        let begun = winlist::foreground();
        // Kept until the old content is back: another step's keys would meet
        // our text on the clipboard.
        let _turn = self.clear_for_input(None, Duration::ZERO)?;
        // It may take its time. The stop and the person are asked about right
        // after this. With a ref its window then comes to the front, and the
        // limit is asked about it right before that. The window in front, the focus, the
        // password rule and the limit are asked about before the clipboard is
        // touched, and again before the keys.
        if self.watcher.is_set() {
            let step = Step::Paste {
                text: String::new(),
                into: into.map(Into::into),
            };
            let named = match (window, element, control.handle.clone()) {
                (Some(window), Some(element), Some(handle)) => Some(RefTarget {
                    window,
                    element,
                    handle,
                }),
                _ => None,
            };
            self.watcher.begins(&self.paste_notice(&step, named, begun));
        }
        self.still_clear()?;
        let front = match window {
            Some(window) => {
                self.front_within(window, bounds)?;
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
    use super::super::echo;
    use super::*;
    use deskhawk_core::Anywhere;

    /// The keyboard may not be used. Everything else is allowed.
    struct NoKeys;

    impl Bounds for NoKeys {
        fn points(&self, _: &[(i32, i32)]) -> Result<()> {
            Ok(())
        }
        fn keyboard(&self) -> Result<()> {
            Err(Error::new(ErrorCode::OutOfScope, "outside"))
        }
        fn window(&self, _: u64) -> Result<()> {
            Ok(())
        }
        fn step(&self, _: &Step) -> Result<()> {
            Ok(())
        }
    }

    /// That `paste` asks this before the clipboard is touched and again
    /// before the keys is tested in `deskhawk_scene::paste`. No key is
    /// pressed here and no clipboard is there.
    #[test]
    fn the_last_look_before_a_paste_asks_the_limit_for_the_keyboard() {
        let engine = Engine::bare();
        let asked = |bounds: &dyn Bounds| {
            let editor = Editor {
                engine: &engine,
                bounds,
                front: 0,
                control: Control {
                    engine: &engine,
                    handle: None,
                },
                named: false,
                asked: RefCell::new(None),
                seq0: Cell::new(0),
            };
            (
                editor.allowed().map_err(|e| e.code),
                editor.clear().map_err(|e| e.code),
            )
        };
        assert_eq!(asked(&NoKeys), (Err(ErrorCode::OutOfScope), Ok(())));
        assert_eq!(asked(&Anywhere), (Ok(()), Ok(())));
        engine.stop("a test");
        assert_eq!(asked(&Anywhere), (Ok(()), Err(ErrorCode::Stopped)));
    }

    /// Paste into a field where no window but this one may be used. The field
    /// is the desktop, and the engine brings nothing to the front, so that the
    /// paste ends there and never gets as far as the clipboard. Tells the end,
    /// and whether the window was let come to the front.
    fn paste_into(
        allowed: impl Fn(u64) -> u64,
        password: bool,
        watcher: Option<fn(&Engine)>,
    ) -> (ErrorCode, String, bool, usize) {
        use super::super::tests::{never_in_front, put_control, the_desktop};
        use super::super::window::tests::{hold_up, Only};
        use std::sync::atomic::Ordering;
        use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
        // SAFETY: a plain question.
        let there = winlist::id_of(unsafe { GetDesktopWindow() });
        let (engine, came) = never_in_front();
        let engine = std::sync::Arc::new(engine);
        if let Some(what) = watcher {
            hold_up(&engine, what);
        }
        let r = put_control(&engine, there, password, vec![the_desktop(&engine)]);
        let bounds = Only(allowed(there));
        let Err(stop) = engine.paste_text("hello", Some(&r), &bounds) else {
            panic!("nothing may be pasted");
        };
        let notices = engine.stand_in.notices.load(Ordering::SeqCst);
        (stop.code, stop.detail, came.load(Ordering::SeqCst), notices)
    }

    #[test]
    fn a_paste_asks_the_limit_before_the_window_comes_to_the_front() {
        let (code, detail, came, _) = paste_into(|there| there + 1, false, None);
        assert_eq!((code, came), (ErrorCode::OutOfScope, false), "{detail}");
        let (code, detail, came, _) = paste_into(|there| there, false, None);
        assert_eq!((code, came), (ErrorCode::Refused, true), "{detail}");
    }

    #[test]
    fn a_paste_looks_again_after_the_watcher_held_it() {
        let end = |what| paste_into(|there| there + 1, false, Some(what));
        let (code, detail, came, _) = end(|engine| engine.stop("a test"));
        assert_eq!((code, came), (ErrorCode::Stopped, false), "{detail}");
        let (code, detail, came, _) = end(|engine| {
            let active = &engine.stand_in.active;
            active.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        assert_eq!((code, came), (ErrorCode::Paused, false), "{detail}");
    }

    #[test]
    fn a_paste_with_no_watcher_puts_no_notice_together() {
        assert_eq!(paste_into(|there| there, false, None).3, 0);
        assert_eq!(paste_into(|there| there, false, Some(|_| {})).3, 1);
    }

    #[test]
    fn a_paste_into_a_password_field_is_refused_at_once() {
        let (code, detail, came, _) = paste_into(|there| there, true, None);
        assert_eq!((code, detail.as_str()), (ErrorCode::Refused, PASSWORD));
        assert!(!came);
    }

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
