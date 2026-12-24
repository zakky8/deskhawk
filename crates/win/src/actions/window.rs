//! The steps that move, resize, maximize, minimize and restore a window.
//! What such a step may do and what its result says is in
//! `deskhawk_core::place`, the same on every system.

use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use deskhawk_core::place::{self, Arrange, Display, Place, Windowing};
use deskhawk_core::{
    Bounds, Element, Error, ErrorCode, Result, Step, StepNotice, StepResult, WindowInfo, WindowSel,
};

use super::{notice, within, Ran, Stop};
use crate::desk;
use crate::engine::Engine;
use crate::winlist;

/// How long a window step waits for what else changes, once the window
/// itself has come to rest.
const AFTERWARDS: Duration = Duration::from_millis(500);

/// One window, for a step that places it.
pub(super) struct Placed<'a> {
    pub engine: &'a Engine,
    pub bounds: &'a dyn Bounds,
    pub id: u64,
    /// When the step began.
    pub began: Instant,
}

impl Windowing for Placed<'_> {
    fn displays(&self) -> Result<Vec<Display>> {
        desk::displays()
    }

    fn place(&self) -> Result<Place> {
        desk::place(self.id)
    }

    fn clear(&self) -> Result<()> {
        let still_free = self.engine.still_free();
        still_free()?;
        place::in_time(self.began.elapsed())
    }

    fn allowed(&self) -> Result<()> {
        self.bounds.window(self.id)
    }

    fn ask(&self, to: &Arrange) -> Result<()> {
        desk::ask(self.id, to)
    }

    fn hangs(&self) -> bool {
        desk::hangs(self.id)
    }

    fn patience(&self) -> Duration {
        Duration::from_millis(self.engine.cfg.settle_deadline_ms)
    }
}

impl Stop {
    /// Put why the step ended into its result.
    pub(super) fn tell(self, result: &mut StepResult) {
        result.effect = self.effect;
        result.error = Some(self.code);
        result.detail = self.detail;
        result.route = self.route.to_string();
    }
}

/// The window as it is now, when it is the one that belonged to this process
/// and thread before. Once a window is closed, the system can give its handle
/// to a new one, also of another app.
fn still_the_same(was: (u32, u32), now: Option<(u32, WindowInfo)>) -> Result<WindowInfo> {
    match now {
        Some((thread, now)) if (now.pid, thread) == was => Ok(now),
        _ => Err(Error::not_found("the window closed")),
    }
}

impl Engine {
    /// The last look before a window or menu step acts, on whichever thread:
    /// no stop, nobody at mouse or keyboard, and no mouse button down. One
    /// that is held still the guard forgets after a while.
    pub(super) fn still_free(&self) -> impl Fn() -> Result<()> + Send + 'static {
        let clear = self.last_look();
        move || {
            let button = deskhawk_input::no_button_down();
            clear()?;
            button.map_err(|_| place::button_held())
        }
    }

    /// What the watcher is told of a step for this whole window: its title,
    /// and where it is when the step places it and it shows. The system tells
    /// all of it; its program is asked for nothing.
    pub(super) fn window_notice(&self, step: &Step, id: u64) -> StepNotice {
        #[cfg(test)]
        self.stand_in
            .notices
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let hwnd = winlist::hwnd_of(id);
        let places = matches!(step, Step::Arrange { .. }) && !winlist::is_minimized(id);
        let place = places.then(|| winlist::window_rect(hwnd));
        StepNotice {
            real_input: false,
            ..notice(step, id, ("", &winlist::title(hwnd)), place, false)
        }
    }

    /// Tell the watcher where the item is that a menu step is about to press:
    /// only now was it found, and its place was read with it. `true` when it
    /// was told, which can take its time.
    pub(super) fn tell_of_item(&self, step: &Step, window: u64, item: &Element) -> bool {
        if self.watcher.is_set() {
            let told = StepNotice {
                place: Some(item.rect),
                ..self.window_notice(step, window)
            };
            let told = within(crate::look::virtual_screen(), told);
            if told.place.is_some() {
                self.watcher.begins(&told);
                return true;
            }
        }
        false
    }

    /// The window of a window or menu step, and the turn to act on it. A
    /// person can work with it while the step waits for that turn, so it is
    /// looked at again after the wait, and after the watcher was told of
    /// `step`. `what` is said of the windows that `windows` lists: no other is
    /// this step's to use.
    pub(super) fn window_for_turn(
        &self,
        step: &Step,
        window: &WindowSel,
        what: &str,
    ) -> Result<(WindowInfo, MutexGuard<'_, ()>)> {
        let usable = |info: &WindowInfo| {
            // A handle can name a control inside a window, the taskbar or a
            // window that is hidden.
            if !winlist::passes_filter(winlist::hwnd_of(info.id)) {
                return Err(Error::refused(format!(
                    "only a window that `windows` lists {what}"
                )));
            }
            if !info.accessible {
                return Err(Error::new(
                    ErrorCode::NoAccess,
                    "the window belongs to a more privileged process",
                ));
            }
            Ok(())
        };
        let thread = |info: &WindowInfo| winlist::thread_of(winlist::hwnd_of(info.id));
        let found = winlist::resolve(window)?;
        let its_thread = thread(&found);
        usable(&found)?;
        let turn = self
            .clear_for_input(None, Duration::ZERO)
            .map_err(Stop::into_error)?;
        if self.watcher.is_set() {
            let told = self.window_notice(step, found.id);
            self.watcher
                .begins(&within(crate::look::virtual_screen(), told));
        }
        self.still_clear().map_err(Stop::into_error)?;
        let now = winlist::resolve(&WindowSel::Id(found.id)).ok();
        let now = still_the_same((found.pid, its_thread), now.map(|now| (thread(&now), now)))?;
        usable(&now)?;
        Ok((now, turn))
    }

    /// A step for one window that began at `began`.
    pub(crate) fn arrange_step(
        &self,
        began: Instant,
        window: &WindowSel,
        to: &Arrange,
        bounds: &dyn Bounds,
        mut result: StepResult,
    ) -> StepResult {
        if let Err(stop) = self.try_arrange(began, window, to, bounds, &mut result) {
            stop.tell(&mut result);
        }
        result
    }

    fn try_arrange(
        &self,
        began: Instant,
        window: &WindowSel,
        to: &Arrange,
        bounds: &dyn Bounds,
        result: &mut StepResult,
    ) -> std::result::Result<(), Stop> {
        let failed = |e: Error| Stop::from_error("window", e);
        to.check().map_err(failed)?;
        // A window that moves or goes away interrupts a person as much as
        // one that comes to the front.
        let what = "can be moved, resized, maximized, minimized or restored";
        let step = Step::Arrange {
            window: window.clone(),
            to: *to,
        };
        let (info, turn) = self.window_for_turn(&step, window, what).map_err(failed)?;
        result.window = Some(info.id);
        let seq0 = self.timeline.seq();
        let placed = Placed {
            engine: self,
            bounds,
            id: info.id,
            began,
        };
        let mut done = place::arrange(&placed, to).map_err(failed)?;
        drop(turn);
        place::say_last_window(&mut done, to, &info, || Ok(winlist::list_windows()));
        result.effect = done.effect;
        result.route = "window".to_string();
        result.detail = done.detail;
        let ran = Ran {
            settle: AFTERWARDS,
            ..self.input_ran(Some(info.id), seq0, false)
        };
        result.changes = self.settle(&ran).0;
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use deskhawk_core::{Rect, StepWatcher};
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Weak};

    /// Does something to the engine while it holds a step.
    struct Meanwhile<F>(Weak<Engine>, F);

    impl<F: Fn(&Engine) + Send + Sync> StepWatcher for Meanwhile<F> {
        fn begins(&self, _: &StepNotice) {
            (self.1)(&self.0.upgrade().expect("the engine"));
        }
        fn ends(&self, _: &StepResult) {}
    }

    /// An engine whose watcher does `what` each time it holds a step.
    pub(in crate::actions) fn held_up(
        what: impl Fn(&Engine) + Send + Sync + 'static,
    ) -> Arc<Engine> {
        let engine = Arc::new(Engine::bare());
        hold_up(&engine, what);
        engine
    }

    /// The same for an engine that is there.
    pub(in crate::actions) fn hold_up(
        engine: &Arc<Engine>,
        what: impl Fn(&Engine) + Send + Sync + 'static,
    ) {
        let watcher = Meanwhile(Arc::downgrade(engine), what);
        engine.watcher.set(Some(Arc::new(watcher)));
    }

    /// No window but this one may be used.
    pub(in crate::actions) struct Only(pub u64);

    impl Bounds for Only {
        fn points(&self, _: &[(i32, i32)]) -> Result<()> {
            Ok(())
        }
        fn keyboard(&self) -> Result<()> {
            Ok(())
        }
        fn window(&self, id: u64) -> Result<()> {
            let outside = || Error::new(ErrorCode::OutOfScope, "outside");
            (id == self.0).then_some(()).ok_or_else(outside)
        }
    }

    #[test]
    fn a_window_step_asks_the_limit_about_its_own_window() {
        let engine = Engine::bare();
        let asked = |id| {
            let placed = Placed {
                engine: &engine,
                bounds: &Only(7),
                id,
                began: Instant::now(),
            };
            placed.allowed().map_err(|e| e.code)
        };
        assert_eq!(asked(7), Ok(()));
        assert_eq!(asked(8), Err(ErrorCode::OutOfScope));
    }

    /// The window is far from every screen, and nothing is asked of it.
    #[test]
    fn with_no_watcher_no_notice_is_put_together() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        deskhawk_input::ensure_dpi_aware();
        let made = winlist::tests::far_window(w!("DhCountTest"), WINDOW_EX_STYLE(0), 28_750);
        let id = winlist::id_of(made.0);
        let window = WindowSel::Id(id);
        let step = Step::Menu {
            window: window.clone(),
            path: vec!["Save".into()],
        };
        let item = Element {
            r: "e9".into(),
            role: "menuitem".into(),
            name: "Save".into(),
            value: None,
            rect: Rect::new(1, 1, 9, 9),
            depth: 1,
            enabled: true,
            focused: false,
            offscreen: false,
            password: false,
            states: Vec::new(),
            actions: Vec::new(),
            aid: String::new(),
        };
        let watched = held_up(|_| {});
        for (engine, told) in [(&Engine::bare(), 0), (&*watched, 1)] {
            let count = || engine.stand_in.notices.swap(0, Ordering::SeqCst);
            let begun = engine.window_for_turn(&step, &window, "can be used here");
            assert!(begun.is_ok());
            drop(begun);
            assert_eq!(count(), told, "a window or menu step");
            assert_eq!(engine.tell_of_item(&step, id, &item), told == 1);
            assert_eq!(count(), told, "the item of a menu");
        }
    }

    #[test]
    fn a_handle_that_another_window_got_is_not_the_same_window() {
        let now = |pid, thread| {
            let info = WindowInfo {
                id: 7,
                title: "Notes".into(),
                app: "notes".into(),
                pid,
                rect: Rect::new(1, 1, 9, 9),
                focused: false,
                minimized: false,
                accessible: true,
            };
            Some((thread, info))
        };
        let same = |now| {
            still_the_same((10, 20), now)
                .map(|w| w.id)
                .map_err(|e| e.code)
        };
        assert_eq!(same(now(10, 20)), Ok(7));
        for other in [now(11, 20), now(10, 21), now(11, 21), None] {
            assert_eq!(same(other), Err(ErrorCode::NotFound));
        }
    }

    /// The window is hidden all the time and says that it is minimized.
    #[test]
    fn a_window_that_is_minimized_is_shown_at_no_place() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let engine = Engine::bare();
        for (more, shows) in [(WINDOW_STYLE(0), true), (WS_MINIMIZE, false)] {
            // SAFETY: a window of this thread with a class of the system,
            // never shown and destroyed at the end.
            let made = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    None,
                    WS_POPUP | more,
                    28_900,
                    28_900,
                    40,
                    40,
                    None,
                    None,
                    None,
                    None,
                )
            };
            let made = winlist::tests::Made(made.expect("a window"));
            let id = winlist::id_of(made.0);
            assert_eq!(winlist::is_minimized(id), !shows);
            let step = Step::Arrange {
                window: WindowSel::Id(id),
                to: Arrange::Restore,
            };
            assert_eq!(engine.window_notice(&step, id).place.is_some(), shows);
        }
    }

    /// The windows are far from every screen. What happens to them happens on
    /// this thread, which made them.
    #[test]
    fn a_window_that_closes_or_hides_while_the_watcher_holds_the_step_is_not_used() {
        use windows::core::w;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::*;
        deskhawk_input::ensure_dpi_aware();
        let begin = |at: i32, what: fn(HWND)| {
            let made = winlist::tests::far_window(w!("DhGoesTest"), WINDOW_EX_STYLE(0), at);
            let window = WindowSel::Id(winlist::id_of(made.0));
            let handle = made.0 .0 as usize;
            let engine = held_up(move |_| what(HWND(handle as *mut _)));
            let step = Step::Arrange {
                window: window.clone(),
                to: Arrange::Minimize,
            };
            let begun = engine.window_for_turn(&step, &window, "can be used here");
            begun.map(drop).map_err(|e| e.code)
        };
        assert_eq!(begin(28_700, |_| {}), Ok(()));
        let closes = |hwnd| {
            // SAFETY: a window of this thread.
            let _ = unsafe { DestroyWindow(hwnd) };
        };
        assert_eq!(begin(28_700, closes), Err(ErrorCode::NotFound));
        let hides = |hwnd| {
            // SAFETY: a window of this thread.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        };
        assert_eq!(begin(28_700, hides), Err(ErrorCode::Refused));
    }

    /// The window is far from every screen, and nothing is asked of it here.
    /// Later looks of both steps would end them too, so this asks where they
    /// begin.
    #[test]
    fn a_window_step_and_a_menu_step_look_again_after_the_watcher_held_them() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        // Before the window is made, or it is not where it says once another
        // test does this.
        deskhawk_input::ensure_dpi_aware();
        let made = winlist::tests::far_window(w!("DhHeldTest"), WINDOW_EX_STYLE(0), 28_500);
        let window = WindowSel::Id(winlist::id_of(made.0));
        let arrange = Step::Arrange {
            window: window.clone(),
            to: Arrange::Minimize,
        };
        let menu = Step::Menu {
            window: window.clone(),
            path: vec!["File".into()],
        };
        for step in [arrange, menu] {
            let begin = |engine: &Engine| {
                let begun = engine.window_for_turn(&step, &window, "can be used here");
                begun.map(|(info, _)| info.id).map_err(|e| e.code)
            };
            let id = winlist::id_of(made.0);
            assert_eq!(begin(&held_up(|_| {})), Ok(id));
            let stopped = held_up(|engine| engine.stop("a test"));
            assert_eq!(begin(&stopped), Err(ErrorCode::Stopped));
            let person = held_up(|engine| engine.stand_in.active.store(true, Ordering::SeqCst));
            assert_eq!(begin(&person), Err(ErrorCode::Paused));
        }
    }
}
