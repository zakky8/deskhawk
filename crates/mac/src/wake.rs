//! Apps that show few controls until an assistive tool asks for all of them.
//!
//! Electron documents an attribute for this, `AXManualAccessibility`, which a
//! tool sets on the app's own element
//! (<https://www.electronjs.org/docs/latest/tutorial/accessibility>). This
//! module keeps the books: which running apps were asked, which of them this
//! engine switched, and which are still building their tree. An app is asked
//! once, and only when one of its windows is read and the setting is on. An app
//! that does not have the attribute, or says that it is on already, is left as
//! it is. At the end the switched ones that still run are switched back.
//!
//! Electron's current source never says that it is on after a tool turned it
//! on: it compares the mode with one that lacks the screen reader flag which
//! turning it on adds (`electron_application.mm`, read on 2026-12-25). So the
//! answer "off" is not proof, and an app that another tool switched on can be
//! switched back at the end too. No other documented way to tell is known.
//!
//! `AXEnhancedUserInterface`, which Chromium reads too, is never set: it is
//! not documented for this.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::debug;
use crate::sys::{Handle, Sys};

/// How long after it began the end stops waiting for a reader that is
/// switching an app on just then. That takes at most two more calls to the
/// app, and one call gives up after a second by default. Switching back runs
/// in the same time, because every app is asked at once.
const RESTORE: Duration = Duration::from_secs(2);

/// An app that builds its tree, and what was seen before it began.
#[derive(Clone, Copy)]
pub(crate) struct Building {
    /// From then on the tree can be there, also if the app does not say so.
    pub from: Instant,
    /// Until then a reader waits for it.
    pub until: Instant,
    /// The window that was read when the app was asked.
    pub window: u64,
    /// How many elements that window had.
    pub elements: usize,
}

/// One running app that was asked.
struct Asked {
    /// The app itself. A process id can be given to another app later.
    app: Handle,
    /// This engine turned the full tree on.
    switched: bool,
    /// A reader is asking it, or switching it on, just now.
    pending: bool,
    building: Option<Building>,
}

#[derive(Default)]
struct Books {
    asked: HashMap<u32, Asked>,
    /// How many apps are being asked right now.
    asking: usize,
    /// The engine ends: no app is switched on any more.
    closed: bool,
}

#[derive(Default)]
pub(crate) struct Waker {
    books: Mutex<Books>,
}

/// Counts one app less as being asked, and lets the other readers of it go on,
/// also when asking it panics.
struct Asking<'a> {
    waker: &'a Waker,
    pid: u32,
    app: Handle,
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let mut books = self.waker.books();
        books.asking -= 1;
        if let Some(asked) = books.asked.get_mut(&self.pid) {
            // Another app can have this process id and an entry of its own.
            if Arc::ptr_eq(&asked.app, &self.app) {
                asked.pending = false;
            }
        }
    }
}

impl Waker {
    fn books(&self) -> MutexGuard<'_, Books> {
        // Plain bookkeeping that stays consistent across a panic.
        self.books
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Switch the full tree of this app on, unless that was tried before.
    /// Nothing here is an error for the reader: an app that cannot be switched
    /// is read as it is.
    pub fn wake(&self, sys: &dyn Sys, pid: u32, building: impl FnOnce() -> Building) {
        let Some(app) = sys.running_app(pid) else {
            return;
        };
        {
            let mut books = self.books();
            let known = books.asked.get(&pid);
            if books.closed || known.is_some_and(|known| sys.same_app(&known.app, &app)) {
                return;
            }
            // Noted before the app is asked, so that a second reader does not
            // ask as well. The app is asked without the lock, because it can
            // take its time.
            books.asked.insert(
                pid,
                Asked {
                    app: Arc::clone(&app),
                    switched: false,
                    pending: true,
                    building: None,
                },
            );
            books.asking += 1;
        }
        let asking = Asking {
            waker: self,
            pid,
            app,
        };
        self.ask(sys, pid, &asking.app, building);
    }

    fn ask(&self, sys: &dyn Sys, pid: u32, app: &Handle, building: impl FnOnce() -> Building) {
        match sys.full_tree(pid) {
            Ok(Some(false)) => {}
            // It has no such switch, or says that somebody else turned it on:
            // then it is not for this engine to turn off either.
            Ok(None | Some(true)) => return,
            Err(_) => {
                // No answer in time. The next read asks again. By now another
                // app can have this process id and an entry of its own, which
                // says whether that one is switched back at the end.
                let mut books = self.books();
                let noted = books.asked.get(&pid);
                if noted.is_some_and(|noted| Arc::ptr_eq(&noted.app, app)) {
                    books.asked.remove(&pid);
                }
                return;
            }
        }
        if self.books().closed {
            return;
        }
        // An app that did not answer in time may still do it, so it counts
        // as switched.
        let taken = sys.set_full_tree(pid, true);
        debug(|| format!("full tree: switched on: {}", taken.is_ok()));
        if taken.is_err() {
            return;
        }
        let mut books = self.books();
        if books.closed {
            drop(books);
            let _ = sys.set_full_tree(pid, false);
        } else if let Some(asked) = books.asked.get_mut(&pid) {
            asked.switched = true;
            asked.building = Some(building());
        }
    }

    /// Is another reader asking this app, or switching it on, right now? What
    /// there is to wait for is known after that.
    pub fn pending(&self, pid: u32) -> bool {
        self.books().asked.get(&pid).is_some_and(|a| a.pending)
    }

    /// What a reader of this app waits for, if anything.
    pub fn building(&self, pid: u32) -> Option<Building> {
        self.books().asked.get(&pid)?.building
    }

    /// The tree of this app is there, or was waited for long enough.
    pub fn built(&self, pid: u32) {
        if let Some(asked) = self.books().asked.get_mut(&pid) {
            asked.building = None;
        }
    }

    /// Switch back what this engine switched, in the apps that still run, and
    /// switch no other app from now on. A second call finds nothing to do.
    pub fn restore(&self, sys: &dyn Sys) {
        let until = Instant::now() + RESTORE;
        let asked = {
            let mut books = self.books();
            books.closed = true;
            std::mem::take(&mut books.asked)
        };
        let switch_back = |pid: u32, was: &Handle| {
            let runs = sys.running_app(pid);
            if runs.is_some_and(|app| sys.same_app(&app, was)) {
                let back = sys.set_full_tree(pid, false);
                debug(|| format!("full tree: switched back: {}", back.is_ok()));
            }
        };
        let switch_back = &switch_back;
        // One thread for each, so that an app that does not answer keeps no
        // other one switched on.
        std::thread::scope(|scope| {
            let mut calls = Vec::new();
            for (pid, asked) in asked.iter().filter(|(_, asked)| asked.switched) {
                let call = std::thread::Builder::new()
                    .spawn_scoped(scope, move || switch_back(*pid, &asked.app));
                match call {
                    Ok(call) => calls.push(call),
                    Err(_) => switch_back(*pid, &asked.app),
                }
            }
            for call in calls {
                // A panic in one must not keep the program from ending. That
                // app may stay switched on until it quits.
                let _ = call.join();
            }
        });
        // A reader that is switching an app on right now switches it back by
        // itself. The program may end after this call, so that is waited for.
        while self.books().asking > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
