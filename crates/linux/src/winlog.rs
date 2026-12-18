//! Windows as the engine sees them: ids, the list, and the timeline entries
//! that follow from how the list changes. Pure: no D-Bus, no X11.
//!
//! AT-SPI names a window by its app's bus name and an object path, which is
//! not a number. A window id here is a small number the engine hands out
//! and never reuses while it runs.

use std::collections::{HashMap, HashSet};

use deskhawk_core::{ChangeKind, Error, ErrorCode, Rect, Result, WindowInfo, WindowSel};
use deskhawk_scene::timeline::Timeline;

use crate::signals::Signals;
use crate::system::{Handle, WindowEvent};

// ------------------------------------------------------------------ ids

/// Window ids, one per frame object ever listed.
#[derive(Debug, Default)]
pub struct WindowIds {
    last: u64,
    by_handle: HashMap<Handle, u64>,
    by_id: HashMap<u64, Handle>,
}

impl WindowIds {
    /// The id of a frame, handing out a new one the first time.
    pub fn id_for(&mut self, frame: &Handle) -> u64 {
        if let Some(id) = self.by_handle.get(frame) {
            return *id;
        }
        self.last += 1;
        self.by_handle.insert(frame.clone(), self.last);
        self.by_id.insert(self.last, frame.clone());
        self.last
    }

    pub fn get(&self, frame: &Handle) -> Option<u64> {
        self.by_handle.get(frame).copied()
    }

    pub fn handle(&self, id: u64) -> Option<Handle> {
        self.by_id.get(&id).cloned()
    }

    /// The windows of one app, by its bus name.
    pub fn of_bus(&self, bus: &str) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .by_handle
            .iter()
            .filter(|(h, _)| h.bus == bus)
            .map(|(_, id)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Forget every window that is not in `live`. Its id is not used again.
    pub fn retain(&mut self, live: &HashSet<u64>) {
        self.by_id.retain(|id, _| live.contains(id));
        self.by_handle.retain(|_, id| live.contains(id));
    }
}

// ------------------------------------------------------------ selecting

/// The window with focus, or 0.
pub fn foreground(list: &[WindowInfo]) -> u64 {
    list.iter().find(|w| w.focused).map_or(0, |w| w.id)
}

/// Resolve a selector to one window. `All` is not one window.
pub fn resolve(list: &[WindowInfo], sel: &WindowSel) -> Result<WindowInfo> {
    match sel {
        WindowSel::Focused => list
            .iter()
            .find(|w| w.focused)
            // Nothing has focus, which happens after the app that had it
            // exits. The window in front is the one a person would mean.
            .or_else(|| list.iter().find(|w| !w.minimized))
            .cloned()
            .ok_or_else(|| Error::not_found("no window is open")),
        WindowSel::Id(id) => list
            .iter()
            .find(|w| w.id == *id)
            .cloned()
            .ok_or_else(|| Error::not_found(format!("no window with id 0x{id:x}"))),
        WindowSel::Title(text) => {
            let needle = text.to_lowercase();
            list.iter()
                .find(|w| w.title.to_lowercase().contains(&needle))
                .cloned()
                .ok_or_else(|| Error::not_found("no visible window has that text in its title"))
        }
        WindowSel::All => Err(Error::new(
            ErrorCode::Invalid,
            "this needs one window, not all of them",
        )),
    }
}

pub fn any_title_contains(list: &[WindowInfo], needle: &str) -> bool {
    let needle = needle.to_lowercase();
    list.iter()
        .any(|w| w.title.to_lowercase().contains(&needle))
}

/// The window under a point: the first one in the list (front to back)
/// that is not minimized and contains it. 0 when there is none.
pub fn window_at(list: &[WindowInfo], x: i32, y: i32) -> u64 {
    list.iter()
        .find(|w| !w.minimized && w.rect.contains(x, y))
        .map_or(0, |w| w.id)
}

// -------------------------------------------------------------- the log

struct Known {
    title: String,
    app: String,
    rect: Rect,
    minimized: bool,
}

/// What the engine last knew about every window. Comparing a fresh list
/// with it gives the window entries of the timeline.
#[derive(Default)]
pub struct WindowLog {
    known: HashMap<u64, Known>,
    focused: u64,
    primed: bool,
}

impl WindowLog {
    /// Take a fresh list. The first list is the starting point and enters
    /// nothing; every later one enters what differs from the one before.
    pub fn reconcile(&mut self, list: &[WindowInfo], timeline: &Timeline, signals: &Signals) {
        let primed = std::mem::replace(&mut self.primed, true);
        let live: HashSet<u64> = list.iter().map(|w| w.id).collect();
        let mut closed: Vec<u64> = self
            .known
            .keys()
            .filter(|id| !live.contains(id))
            .copied()
            .collect();
        closed.sort_unstable();
        for id in closed {
            if let Some(k) = self.known.remove(&id) {
                timeline.push(
                    id,
                    ChangeKind::WindowClosed {
                        title: k.title,
                        app: k.app,
                    },
                );
                signals.note_gone(id);
            }
        }
        for w in list {
            match self.known.get_mut(&w.id) {
                None => {
                    self.known.insert(
                        w.id,
                        Known {
                            title: w.title.clone(),
                            app: w.app.clone(),
                            rect: w.rect,
                            minimized: w.minimized,
                        },
                    );
                    if primed {
                        timeline.push(
                            w.id,
                            ChangeKind::WindowOpened {
                                title: w.title.clone(),
                                app: w.app.clone(),
                            },
                        );
                    }
                }
                Some(k) => {
                    if k.title != w.title && !w.title.is_empty() {
                        let from = std::mem::replace(&mut k.title, w.title.clone());
                        timeline.push(
                            w.id,
                            ChangeKind::WindowTitle {
                                from,
                                to: w.title.clone(),
                            },
                        );
                    }
                    if k.minimized != w.minimized {
                        k.minimized = w.minimized;
                        timeline.push(
                            w.id,
                            if w.minimized {
                                ChangeKind::WindowMinimized
                            } else {
                                ChangeKind::WindowRestored
                            },
                        );
                    }
                    if !w.minimized && k.rect != w.rect && !w.rect.is_empty() {
                        k.rect = w.rect;
                        timeline.push(w.id, ChangeKind::WindowMoved { rect: w.rect });
                        signals.mark(w.id);
                    }
                }
            }
        }
        let front = foreground(list);
        if front != self.focused {
            self.focused = front;
            if primed {
                if let Some(w) = list.iter().find(|w| w.id == front) {
                    timeline.push(
                        front,
                        ChangeKind::WindowFocused {
                            title: w.title.clone(),
                            app: w.app.clone(),
                        },
                    );
                }
            }
            // Also for the first list, so the signals know who had focus.
            signals.mark_focus(front);
        }
    }

    /// An accessibility window event about a window that is already known
    /// enters the timeline at once, without waiting for the next list.
    /// Returns false for a window this log has not seen (the list will
    /// bring it).
    pub fn event(
        &mut self,
        id: u64,
        event: WindowEvent,
        timeline: &Timeline,
        signals: &Signals,
    ) -> bool {
        let Some(k) = self.known.get_mut(&id) else {
            return false;
        };
        match event {
            WindowEvent::Activated => {
                if self.focused != id {
                    self.focused = id;
                    timeline.push(
                        id,
                        ChangeKind::WindowFocused {
                            title: k.title.clone(),
                            app: k.app.clone(),
                        },
                    );
                    signals.mark_focus(id);
                }
            }
            WindowEvent::Minimized => {
                if !k.minimized {
                    k.minimized = true;
                    timeline.push(id, ChangeKind::WindowMinimized);
                }
            }
            WindowEvent::Restored => {
                if k.minimized {
                    k.minimized = false;
                    timeline.push(id, ChangeKind::WindowRestored);
                }
            }
            WindowEvent::Closed => {
                if let Some(k) = self.known.remove(&id) {
                    timeline.push(
                        id,
                        ChangeKind::WindowClosed {
                            title: k.title,
                            app: k.app,
                        },
                    );
                    signals.note_gone(id);
                }
                if self.focused == id {
                    self.focused = 0;
                }
            }
        }
        true
    }
}

// ------------------------------------------------- X11 windows and frames

/// A top-level X window, as the window manager's properties describe it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XWin {
    pub xid: u32,
    /// `_NET_WM_PID`, or 0 when the window does not say.
    pub pid: u32,
    pub title: String,
    pub rect: Rect,
    /// `_NET_WM_STATE_HIDDEN`: minimized.
    pub hidden: bool,
}

/// Which X window is each accessibility frame? AT-SPI does not say, so the
/// two lists are joined on what they share: the process id and the title.
///
/// A frame gets the X window of its process with exactly its title. A
/// frame left over gets the one X window left over for its process, when
/// there is exactly one of each, and failing that the one X window left
/// over with exactly its title, whatever the process ids say. Anything
/// else stays unmatched, and an unmatched frame keeps what AT-SPI itself
/// says about it.
pub fn match_frames(frames: &[(u32, &str)], xwins: &[XWin]) -> Vec<Option<usize>> {
    let mut out: Vec<Option<usize>> = vec![None; frames.len()];
    let mut taken = vec![false; xwins.len()];
    for (i, (pid, title)) in frames.iter().enumerate() {
        if title.is_empty() {
            continue;
        }
        let exact = xwins.iter().enumerate().position(|(j, x)| {
            !taken[j] && x.title == *title && (x.pid == *pid || x.pid == 0 || *pid == 0)
        });
        if let Some(j) = exact {
            taken[j] = true;
            out[i] = Some(j);
        }
    }
    for i in 0..frames.len() {
        let pid = frames[i].0;
        if out[i].is_some() || pid == 0 {
            continue;
        }
        let frames_left = (0..frames.len())
            .filter(|k| out[*k].is_none() && frames[*k].0 == pid)
            .count();
        let mut xs_left = xwins
            .iter()
            .enumerate()
            .filter(|(j, x)| !taken[*j] && x.pid == pid)
            .map(|(j, _)| j);
        if let (1, Some(j), None) = (frames_left, xs_left.next(), xs_left.next()) {
            taken[j] = true;
            out[i] = Some(j);
        }
    }
    // An app in a sandbox reaches the accessibility bus through a proxy,
    // and the process id AT-SPI knows it by is then the proxy's. Such a
    // frame still gets its X window when the title leaves no doubt: one
    // frame and one X window left over with that title.
    for i in 0..frames.len() {
        let title = frames[i].1;
        if out[i].is_some() || title.is_empty() {
            continue;
        }
        let frames_left = (0..frames.len())
            .filter(|k| out[*k].is_none() && frames[*k].1 == title)
            .count();
        let mut xs_left = xwins
            .iter()
            .enumerate()
            .filter(|(j, x)| !taken[*j] && x.title == title)
            .map(|(j, _)| j);
        if let (1, Some(j), None) = (frames_left, xs_left.next(), xs_left.next()) {
            taken[j] = true;
            out[i] = Some(j);
        }
    }
    out
}

/// What to add to element positions so they are screen positions.
///
/// Some toolkits answer a request for screen coordinates with positions
/// relative to their window. That shows as a frame that claims to sit at
/// 0,0 while the window manager has the window somewhere else; the window's
/// real corner is then the shift. Not verified on a real desktop.
pub fn origin_shift(frame: Rect, xwin: Option<Rect>) -> (i32, i32) {
    match xwin {
        Some(x) if frame.x == 0 && frame.y == 0 && (x.x != 0 || x.y != 0) => (x.x, x.y),
        _ => (0, 0),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn win(id: u64, title: &str, focused: bool) -> WindowInfo {
        WindowInfo {
            id,
            title: title.to_string(),
            app: "app".to_string(),
            pid: 100 + id as u32,
            rect: Rect::new(10 * id as i32, 0, 300, 200),
            focused,
            minimized: false,
            accessible: true,
        }
    }

    fn kinds(t: &Timeline, since: u64) -> Vec<String> {
        t.changes_since(since)
            .0
            .iter()
            .map(|c| {
                let name = match &c.kind {
                    ChangeKind::WindowOpened { .. } => "opened",
                    ChangeKind::WindowClosed { .. } => "closed",
                    ChangeKind::WindowFocused { .. } => "focused",
                    ChangeKind::WindowTitle { .. } => "title",
                    ChangeKind::WindowMoved { .. } => "moved",
                    ChangeKind::WindowMinimized => "minimized",
                    ChangeKind::WindowRestored => "restored",
                    _ => "other",
                };
                format!("{name}:{}", c.window)
            })
            .collect()
    }

    #[test]
    fn ids_are_handed_out_once_and_never_reused() {
        let mut ids = WindowIds::default();
        let a = Handle::new(":1.5", "/a/1");
        let b = Handle::new(":1.5", "/a/2");
        let c = Handle::new(":1.9", "/a/1");
        assert_eq!(ids.id_for(&a), 1);
        assert_eq!(ids.id_for(&b), 2);
        assert_eq!(ids.id_for(&a), 1);
        assert_eq!(ids.id_for(&c), 3);
        assert_eq!(ids.of_bus(":1.5"), vec![1, 2]);
        assert_eq!(ids.handle(2), Some(b.clone()));
        ids.retain(&HashSet::from([1, 3]));
        assert_eq!(ids.get(&b), None);
        assert_eq!(ids.handle(2), None);
        // The same object listed again is a new window with a new id.
        assert_eq!(ids.id_for(&b), 4);
    }

    #[test]
    fn selectors_resolve() {
        let mut list = vec![
            win(1, "Notes - Editor", false),
            win(2, "Save As", true),
            win(3, "Terminal", false),
        ];
        assert_eq!(resolve(&list, &WindowSel::Focused).unwrap().id, 2);
        assert_eq!(resolve(&list, &WindowSel::Id(3)).unwrap().id, 3);
        assert_eq!(
            resolve(&list, &WindowSel::Id(9)).unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            resolve(&list, &WindowSel::Title("save".into())).unwrap().id,
            2
        );
        assert_eq!(
            resolve(&list, &WindowSel::Title("nope".into()))
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        assert_eq!(
            resolve(&list, &WindowSel::All).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(foreground(&list), 2);
        assert!(any_title_contains(&list, "TERM"));
        assert!(!any_title_contains(&list, "browser"));

        // Nobody has focus: the first window that is not minimized.
        list[1].focused = false;
        list[0].minimized = true;
        assert_eq!(resolve(&list, &WindowSel::Focused).unwrap().id, 2);
        assert_eq!(foreground(&list), 0);
        assert_eq!(
            resolve(&[], &WindowSel::Focused).unwrap_err().code,
            ErrorCode::NotFound
        );
    }

    #[test]
    fn the_window_under_a_point_is_the_front_one() {
        let mut list = vec![win(1, "front", true), win(2, "back", false)];
        list[0].rect = Rect::new(0, 0, 100, 100);
        list[1].rect = Rect::new(50, 50, 200, 200);
        assert_eq!(window_at(&list, 60, 60), 1);
        assert_eq!(window_at(&list, 150, 150), 2);
        assert_eq!(window_at(&list, 900, 900), 0);
        list[0].minimized = true;
        assert_eq!(window_at(&list, 60, 60), 2);
    }

    #[test]
    fn the_first_list_enters_nothing() {
        let (t, s) = (Timeline::new(64), Signals::new());
        let mut log = WindowLog::default();
        log.reconcile(&[win(1, "A", true), win(2, "B", false)], &t, &s);
        assert_eq!(t.seq(), 0);
    }

    #[test]
    fn list_differences_enter_the_timeline() {
        let (t, s) = (Timeline::new(64), Signals::new());
        let mut log = WindowLog::default();
        log.reconcile(&[win(1, "A", true), win(2, "B", false)], &t, &s);

        // A window opens and takes focus; another one closes.
        log.reconcile(&[win(3, "C", true), win(1, "A", false)], &t, &s);
        assert_eq!(kinds(&t, 0), vec!["closed:2", "opened:3", "focused:3"]);
        assert_eq!(s.next(), crate::signals::Work::Gone(vec![2]));

        // Title, minimize, restore, move.
        let seq = t.seq();
        let mut a = win(1, "A*", false);
        a.minimized = true;
        log.reconcile(&[win(3, "C", true), a.clone()], &t, &s);
        assert_eq!(kinds(&t, seq), vec!["title:1", "minimized:1"]);
        let seq = t.seq();
        a.minimized = false;
        a.rect = Rect::new(500, 500, 300, 200);
        log.reconcile(&[win(3, "C", true), a], &t, &s);
        assert_eq!(kinds(&t, seq), vec!["restored:1", "moved:1"]);

        // The same list again: nothing.
        let seq = t.seq();
        let mut a = win(1, "A*", false);
        a.rect = Rect::new(500, 500, 300, 200);
        log.reconcile(&[win(3, "C", true), a], &t, &s);
        assert_eq!(t.seq(), seq);
    }

    #[test]
    fn focus_changes_mark_both_windows() {
        let (t, s) = (Timeline::new(64), Signals::new());
        s.set_tracked(&[1, 2]);
        let mut log = WindowLog::default();
        log.reconcile(&[win(1, "A", true), win(2, "B", false)], &t, &s);
        log.reconcile(&[win(2, "B", true), win(1, "A", false)], &t, &s);
        assert_eq!(kinds(&t, 0), vec!["focused:2"]);
        assert!(s.is_due(1) && s.is_due(2));
    }

    #[test]
    fn events_about_known_windows_enter_at_once_and_are_not_entered_twice() {
        let (t, s) = (Timeline::new(64), Signals::new());
        let mut log = WindowLog::default();
        log.reconcile(&[win(1, "A", true), win(2, "B", false)], &t, &s);

        assert!(log.event(2, WindowEvent::Activated, &t, &s));
        assert!(log.event(2, WindowEvent::Activated, &t, &s));
        assert!(log.event(1, WindowEvent::Minimized, &t, &s));
        assert_eq!(kinds(&t, 0), vec!["focused:2", "minimized:1"]);

        // The list that follows agrees with the events: nothing new.
        let seq = t.seq();
        let mut a = win(1, "A", false);
        a.minimized = true;
        log.reconcile(&[win(2, "B", true), a], &t, &s);
        assert_eq!(t.seq(), seq);

        assert!(log.event(1, WindowEvent::Restored, &t, &s));
        assert!(log.event(2, WindowEvent::Closed, &t, &s));
        assert_eq!(kinds(&t, seq), vec!["restored:1", "closed:2"]);
        // A window the log has not seen is left to the next list.
        assert!(!log.event(77, WindowEvent::Activated, &t, &s));
        let seq = t.seq();
        log.reconcile(&[win(1, "A", true)], &t, &s);
        assert_eq!(kinds(&t, seq), vec!["focused:1"]);
    }

    fn xwin(xid: u32, pid: u32, title: &str) -> XWin {
        XWin {
            xid,
            pid,
            title: title.to_string(),
            rect: Rect::new(0, 0, 10, 10),
            hidden: false,
        }
    }

    #[test]
    fn frames_meet_their_x_windows_by_pid_and_title() {
        let xs = vec![
            xwin(10, 500, "Inbox"),
            xwin(11, 500, "Compose"),
            xwin(12, 600, "Terminal"),
            xwin(13, 700, "Old title"),
        ];
        let frames = vec![
            (500, "Compose"),
            (500, "Inbox"),
            (600, "Terminal"),
            (700, "New title"),
            (800, "Alone"),
        ];
        assert_eq!(
            match_frames(&frames, &xs),
            vec![Some(1), Some(0), Some(2), Some(3), None]
        );
    }

    #[test]
    fn frames_that_cannot_be_told_apart_stay_unmatched() {
        let xs = vec![xwin(10, 500, "a"), xwin(11, 500, "b")];
        // Two frames of one process whose titles match nothing.
        assert_eq!(
            match_frames(&[(500, "x"), (500, "y")], &xs),
            vec![None, None]
        );
        // Same title twice: each frame gets its own window.
        let twins = vec![xwin(10, 500, "Doc"), xwin(11, 500, "Doc")];
        assert_eq!(
            match_frames(&[(500, "Doc"), (500, "Doc")], &twins),
            vec![Some(0), Some(1)]
        );
        // A window without a pid can still be met by its title.
        assert_eq!(
            match_frames(&[(500, "Solo")], &[xwin(10, 0, "Solo")]),
            vec![Some(0)]
        );
        // A sandboxed app's process id is its proxy's: the title alone
        // decides when it leaves no doubt.
        assert_eq!(
            match_frames(&[(500, "Doc")], &[xwin(10, 900, "Doc")]),
            vec![Some(0)]
        );
        // Two windows of other processes with that title: no telling which.
        assert_eq!(
            match_frames(
                &[(500, "Doc")],
                &[xwin(10, 900, "Doc"), xwin(11, 901, "Doc")]
            ),
            vec![None]
        );
        // A window its own process claims is not given away by title.
        assert_eq!(
            match_frames(&[(500, "Doc"), (900, "Doc")], &[xwin(10, 900, "Doc")]),
            vec![None, Some(0)]
        );
    }

    #[test]
    fn window_relative_positions_are_shifted_to_the_screen() {
        let x = Some(Rect::new(300, 120, 800, 600));
        assert_eq!(origin_shift(Rect::new(0, 0, 800, 600), x), (300, 120));
        assert_eq!(origin_shift(Rect::new(300, 120, 800, 600), x), (0, 0));
        assert_eq!(origin_shift(Rect::new(0, 0, 800, 600), None), (0, 0));
        assert_eq!(
            origin_shift(Rect::new(0, 0, 800, 600), Some(Rect::new(0, 0, 800, 600))),
            (0, 0)
        );
    }
}
