//! Windows as lists and differences. Pure: no operating-system calls, so
//! its tests run anywhere.
//!
//! macOS lists windows through Quartz (`CGWindowListCopyWindowInfo`), which
//! answers at once even when an app hangs, and describes them through the
//! accessibility API, which asks the app. This module joins the two, picks
//! the accessibility window that belongs to a listed window, resolves a
//! `WindowSel`, and turns two lists into timeline entries.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use deskhawk_core::{ChangeKind, Error, ErrorCode, Rect, Result, WindowInfo, WindowSel};

/// A window narrower or lower than this is a helper surface, not a window a
/// person works in.
pub const MIN_SIDE: i32 = 24;
/// A moving window gets at most one timeline entry per this long.
pub const MOVE_COALESCE: Duration = Duration::from_millis(250);
/// An app that did not answer for its windows is not asked again for this
/// long.
pub const AX_BACKOFF: Duration = Duration::from_secs(10);
/// How far an accessibility rectangle may be from the listed one and still
/// be the same window, in points per edge.
const RECT_SLACK: i32 = 2;

/// One entry of the Quartz window list.
#[derive(Clone, Debug, PartialEq)]
pub struct RawWindow {
    /// `kCGWindowNumber`.
    pub id: u32,
    pub pid: u32,
    /// `kCGWindowLayer`; 0 is the layer of ordinary app windows.
    pub layer: i32,
    /// In screen points, origin at the top left of the main display.
    pub rect: Rect,
    /// `kCGWindowName`. The system leaves it out without Screen Recording.
    pub title: Option<String>,
    /// `kCGWindowOwnerName`.
    pub app: String,
    pub onscreen: bool,
    pub alpha: f64,
}

/// What the accessibility API says about one window of an app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AxWindow {
    pub rect: Rect,
    pub title: String,
    pub minimized: bool,
}

fn is_app_window(w: &RawWindow) -> bool {
    w.layer == 0 && w.alpha > 0.0 && w.rect.w >= MIN_SIDE && w.rect.h >= MIN_SIDE
}

fn near(a: &Rect, b: &Rect) -> bool {
    (a.x - b.x).abs() <= RECT_SLACK
        && (a.y - b.y).abs() <= RECT_SLACK
        && (a.w - b.w).abs() <= RECT_SLACK
        && (a.h - b.h).abs() <= RECT_SLACK
}

/// Which accessibility window is the listed window with this rectangle and
/// title? The rectangle decides; the title breaks a tie; a lone window of
/// the same size is taken last (a minimized window keeps its size).
pub fn pick_ax_window(rect: Rect, title: &str, candidates: &[AxWindow]) -> Option<usize> {
    let by_title = |among: &[usize]| {
        among
            .iter()
            .copied()
            .find(|i| !title.is_empty() && candidates[*i].title == title)
    };
    let exact: Vec<usize> = (0..candidates.len())
        .filter(|i| candidates[*i].rect == rect)
        .collect();
    if !exact.is_empty() {
        return by_title(&exact).or(Some(exact[0]));
    }
    let close: Vec<usize> = (0..candidates.len())
        .filter(|i| near(&candidates[*i].rect, &rect))
        .collect();
    if !close.is_empty() {
        return by_title(&close).or(Some(close[0]));
    }
    let all: Vec<usize> = (0..candidates.len()).collect();
    if let Some(i) = by_title(&all) {
        return Some(i);
    }
    let same_size: Vec<usize> = all
        .into_iter()
        .filter(|i| candidates[*i].rect.w == rect.w && candidates[*i].rect.h == rect.h)
        .collect();
    match same_size.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// [`pick_ax_window`] for a read. When the app did not tell of one of its
/// windows (`left_out`), that can be the listed one. Then only a window at the
/// listed place is taken, not another one for its title or size.
pub fn pick_for_read(
    rect: Rect,
    title: &str,
    candidates: &[AxWindow],
    left_out: bool,
) -> Option<usize> {
    pick_ax_window(rect, title, candidates)
        .filter(|i| !left_out || near(&candidates[*i].rect, &rect))
}

/// Why a step asks nothing of a window that another one looks like.
const LOOK_ALIKE: &str = "the app has another window with the same place, title or size, and which of the two this one is cannot be told, so nothing was asked of either; move one of them by hand first";

/// Which accessibility window is this listed one, for a step that changes
/// it? [`pick_ax_window`] takes the best that is there, and another window
/// of the app can be that. Here a window that shows has to be at the listed
/// place, one in the Dock has to be there for the app as well, and when a
/// second one fits as well the answer is `Refused`.
///
/// So it is when another window of `list`, which holds every listed window,
/// is as much like the one found. One on another desktop is listed as
/// minimized when it has the place or the title of one in the Dock, and the
/// app may not tell of it.
pub fn sure_ax_window(
    window: &WindowInfo,
    list: &[WindowInfo],
    candidates: &[AxWindow],
) -> Result<Option<usize>> {
    let fits = |w: &AxWindow| {
        let titled = !window.title.is_empty() && w.title == window.title;
        (near(&w.rect, &window.rect), titled)
    };
    let alike: Vec<usize> = (0..candidates.len())
        .filter(|i| candidates[*i].minimized == window.minimized)
        .filter(|i| window.minimized || fits(&candidates[*i]).0)
        .collect();
    let among: Vec<AxWindow> = alike.iter().map(|i| candidates[*i].clone()).collect();
    let Some(at) = pick_ax_window(window.rect, &window.title, &among) else {
        return Ok(None);
    };
    let (place, title) = fits(&among[at]);
    let as_well = |(i, w): (usize, &AxWindow)| {
        let (its_place, its_title) = fits(w);
        i != at && (its_place || !place) && (its_title || !title)
    };
    // Told by neither of them, it is the only one of its size.
    if (place || title) && among.iter().enumerate().any(as_well) {
        return Err(Error::refused(LOOK_ALIKE));
    }
    let found = &among[at];
    let like = |w: &WindowInfo| {
        let titled = !w.title.is_empty() && w.title == found.title;
        match usize::from(near(&w.rect, &found.rect)) + usize::from(titled) {
            // All that is left to tell them by is the size.
            0 => usize::from((w.rect.w, w.rect.h) == (found.rect.w, found.rect.h)),
            fitting => 1 + fitting,
        }
    };
    let others = list
        .iter()
        .filter(|w| w.id != window.id && w.pid == window.pid && w.minimized == window.minimized);
    let own = like(window);
    match others.map(like).max() {
        // It is that one's, and the app does not tell of this one.
        Some(most) if most > own => Ok(None),
        Some(most) if most == own => Err(Error::refused(LOOK_ALIKE)),
        _ => Ok(Some(alike[at])),
    }
}

/// Build the window list the trait returns: visible windows front to back,
/// then minimized ones.
///
/// - `onscreen` is the on-screen Quartz list, front to back; `all` is the
///   list of every window.
/// - `front_pid` is the process of the app in front, when known.
/// - `ax` holds what the accessibility API said about the windows of some
///   processes. A process that is not in the map was not asked or did not
///   answer.
/// - `seen` holds the ids that were on screen in an earlier list.
/// - `accessible` is whether this process may use the accessibility API.
pub fn assemble(
    onscreen: &[RawWindow],
    all: &[RawWindow],
    front_pid: Option<u32>,
    ax: &HashMap<u32, Vec<AxWindow>>,
    seen: &HashSet<u32>,
    accessible: bool,
) -> Vec<WindowInfo> {
    let title_of = |w: &RawWindow| -> String {
        if let Some(t) = w.title.as_ref().filter(|t| !t.is_empty()) {
            return t.clone();
        }
        ax.get(&w.pid)
            .and_then(|list| pick_ax_window(w.rect, "", list).map(|i| list[i].title.clone()))
            .unwrap_or_default()
    };
    let info = |w: &RawWindow, minimized: bool| WindowInfo {
        id: w.id as u64,
        title: title_of(w),
        app: w.app.to_lowercase(),
        pid: w.pid,
        rect: w.rect,
        focused: false,
        minimized,
        accessible,
    };

    let mut out: Vec<WindowInfo> = onscreen
        .iter()
        .filter(|w| w.onscreen && is_app_window(w))
        .map(|w| info(w, false))
        .collect();
    // The focused window is the front-most window of the app in front.
    let focused = match front_pid {
        Some(pid) => out.iter().position(|w| w.pid == pid),
        None => (!out.is_empty()).then_some(0),
    };
    if let Some(i) = focused {
        out[i].focused = true;
    }

    let visible: HashSet<u64> = out.iter().map(|w| w.id).collect();
    for w in all
        .iter()
        .filter(|w| !w.onscreen && is_app_window(w) && !visible.contains(&(w.id as u64)))
    {
        let minimized = match ax.get(&w.pid) {
            // The app answered: its own word decides. A window on another
            // desktop is off screen too, and is not minimized.
            Some(list) => {
                let title = w.title.as_deref().unwrap_or("");
                list.iter().any(|a| {
                    a.minimized
                        && (near(&a.rect, &w.rect) || (!title.is_empty() && a.title == title))
                })
            }
            // Nobody answered: a window that was on screen before and is
            // still alive is taken to be minimized.
            None => seen.contains(&w.id),
        };
        if minimized {
            out.push(info(w, true));
        }
    }
    out
}

/// The window a selector names.
pub fn resolve(list: &[WindowInfo], sel: &WindowSel) -> Result<WindowInfo> {
    match sel {
        WindowSel::Focused => list
            .iter()
            .find(|w| w.focused)
            .cloned()
            .ok_or_else(|| Error::not_found("no window is in the foreground")),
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

/// The id of the focused window, or 0.
pub fn foreground(list: &[WindowInfo]) -> u64 {
    list.iter().find(|w| w.focused).map(|w| w.id).unwrap_or(0)
}

/// The front-most visible window that covers a point.
pub fn window_at(list: &[WindowInfo], x: i32, y: i32) -> Option<&WindowInfo> {
    list.iter().find(|w| !w.minimized && w.rect.contains(x, y))
}

// ------------------------------------------------------------------ tracker

struct Known {
    title: String,
    app: String,
    rect: Rect,
    minimized: bool,
    last_move: Option<Instant>,
    move_pending: bool,
}

/// What one look at the window list found.
#[derive(Debug, Default, PartialEq)]
pub struct Tick {
    /// Timeline entries, each with the window it is about.
    pub changes: Vec<(u64, ChangeKind)>,
    /// Windows that closed.
    pub gone: Vec<u64>,
    /// The focused window before and after, when it changed (0 is none).
    pub focus_moved: Option<(u64, u64)>,
    /// A held-back move is still waiting; look again soon.
    pub pending: bool,
}

/// Remembers the last window list and reports what a new one changes.
#[derive(Default)]
pub struct WindowTracker {
    known: HashMap<u64, Known>,
    focused: u64,
    primed: bool,
}

impl WindowTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Compare a new list with the last one. The first list only sets the
    /// starting point: windows that were already open did not just open.
    pub fn update(&mut self, list: &[WindowInfo], now: Instant) -> Tick {
        let mut tick = Tick::default();
        let focused = foreground(list);
        if !self.primed {
            self.primed = true;
            self.focused = focused;
            for w in list {
                self.known.insert(w.id, Known::from(w));
            }
            return tick;
        }

        let present: HashSet<u64> = list.iter().map(|w| w.id).collect();
        let mut closed: Vec<u64> = self
            .known
            .keys()
            .copied()
            .filter(|id| !present.contains(id))
            .collect();
        closed.sort_unstable();
        for id in closed {
            if let Some(k) = self.known.remove(&id) {
                tick.changes.push((
                    id,
                    ChangeKind::WindowClosed {
                        title: k.title,
                        app: k.app,
                    },
                ));
                tick.gone.push(id);
            }
        }

        for w in list {
            let Some(k) = self.known.get_mut(&w.id) else {
                tick.changes.push((
                    w.id,
                    ChangeKind::WindowOpened {
                        title: w.title.clone(),
                        app: w.app.clone(),
                    },
                ));
                self.known.insert(w.id, Known::from(w));
                continue;
            };
            if k.title != w.title && !w.title.is_empty() {
                let from = std::mem::replace(&mut k.title, w.title.clone());
                tick.changes.push((
                    w.id,
                    ChangeKind::WindowTitle {
                        from,
                        to: w.title.clone(),
                    },
                ));
            }
            if k.minimized != w.minimized {
                k.minimized = w.minimized;
                tick.changes.push((
                    w.id,
                    if w.minimized {
                        ChangeKind::WindowMinimized
                    } else {
                        ChangeKind::WindowRestored
                    },
                ));
            }
            if k.rect != w.rect {
                k.rect = w.rect;
                k.move_pending = true;
            }
            if k.move_pending {
                if k.last_move
                    .is_none_or(|at| now.saturating_duration_since(at) >= MOVE_COALESCE)
                {
                    k.last_move = Some(now);
                    k.move_pending = false;
                    tick.changes
                        .push((w.id, ChangeKind::WindowMoved { rect: k.rect }));
                } else {
                    tick.pending = true;
                }
            }
        }

        if focused != self.focused {
            tick.focus_moved = Some((self.focused, focused));
            self.focused = focused;
            if let Some(w) = list.iter().find(|w| w.id == focused) {
                tick.changes.push((
                    focused,
                    ChangeKind::WindowFocused {
                        title: w.title.clone(),
                        app: w.app.clone(),
                    },
                ));
            }
        }
        tick
    }
}

impl Known {
    fn from(w: &WindowInfo) -> Known {
        Known {
            title: w.title.clone(),
            app: w.app.clone(),
            rect: w.rect,
            minimized: w.minimized,
            last_move: None,
            move_pending: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(id: u32, pid: u32, rect: Rect, title: Option<&str>, onscreen: bool) -> RawWindow {
        RawWindow {
            id,
            pid,
            layer: 0,
            rect,
            title: title.map(str::to_string),
            app: "TextEdit".into(),
            onscreen,
            alpha: 1.0,
        }
    }

    fn win(id: u64, title: &str, rect: Rect, focused: bool) -> WindowInfo {
        WindowInfo {
            id,
            title: title.into(),
            app: "textedit".into(),
            pid: 7,
            rect,
            focused,
            minimized: false,
            accessible: true,
        }
    }

    fn r(x: i32, y: i32) -> Rect {
        Rect::new(x, y, 400, 300)
    }

    #[test]
    fn visible_app_windows_are_listed_front_to_back() {
        let mut menu_bar = raw(1, 1, Rect::new(0, 0, 1440, 24), None, true);
        menu_bar.layer = 24;
        let mut invisible = raw(2, 7, r(0, 0), None, true);
        invisible.alpha = 0.0;
        let tiny = raw(3, 7, Rect::new(0, 0, 10, 10), None, true);
        let front = raw(4, 9, r(50, 50), Some("Notes"), true);
        let back = raw(5, 7, r(10, 10), Some("Untitled"), true);
        let on = vec![menu_bar, invisible, tiny, front, back];
        let list = assemble(&on, &on, Some(7), &HashMap::new(), &HashSet::new(), true);
        assert_eq!(list.iter().map(|w| w.id).collect::<Vec<u64>>(), vec![4, 5]);
        assert_eq!(list[0].app, "textedit");
        assert_eq!(list[1].title, "Untitled");
        // The app in front is process 7: its first window has the focus.
        assert!(!list[0].focused && list[1].focused);
        assert!(list.iter().all(|w| w.accessible && !w.minimized));
    }

    #[test]
    fn without_a_front_app_the_first_window_is_focused() {
        let on = vec![
            raw(4, 9, r(50, 50), None, true),
            raw(5, 7, r(10, 10), None, true),
        ];
        let list = assemble(&on, &on, None, &HashMap::new(), &HashSet::new(), false);
        assert!(list[0].focused && !list[1].focused);
        assert!(list.iter().all(|w| !w.accessible));
    }

    #[test]
    fn a_missing_title_comes_from_the_accessibility_window_with_the_same_rectangle() {
        let on = vec![
            raw(4, 7, r(50, 50), None, true),
            raw(5, 7, r(10, 10), None, true),
        ];
        let mut ax = HashMap::new();
        ax.insert(
            7,
            vec![
                AxWindow {
                    rect: r(10, 10),
                    title: "Letter".into(),
                    minimized: false,
                },
                AxWindow {
                    rect: r(50, 50),
                    title: "Notes".into(),
                    minimized: false,
                },
            ],
        );
        let list = assemble(&on, &on, Some(7), &ax, &HashSet::new(), true);
        assert_eq!(list[0].title, "Notes");
        assert_eq!(list[1].title, "Letter");
    }

    #[test]
    fn an_off_screen_window_is_minimized_only_when_the_app_says_so() {
        let on = vec![raw(4, 7, r(50, 50), Some("Notes"), true)];
        let mut all = on.clone();
        all.push(raw(5, 7, r(10, 10), Some("Letter"), false));
        all.push(raw(6, 7, r(20, 20), Some("Other desktop"), false));
        let mut ax = HashMap::new();
        ax.insert(
            7,
            vec![
                AxWindow {
                    rect: r(50, 50),
                    title: "Notes".into(),
                    minimized: false,
                },
                AxWindow {
                    rect: r(10, 10),
                    title: "Letter".into(),
                    minimized: true,
                },
                AxWindow {
                    rect: r(20, 20),
                    title: "Other desktop".into(),
                    minimized: false,
                },
            ],
        );
        let list = assemble(&on, &all, Some(7), &ax, &HashSet::new(), true);
        assert_eq!(
            list.iter().map(|w| (w.id, w.minimized)).collect::<Vec<_>>(),
            vec![(4, false), (5, true)]
        );
    }

    #[test]
    fn when_the_app_was_not_asked_a_window_seen_before_counts_as_minimized() {
        let on = vec![raw(4, 7, r(50, 50), None, true)];
        let mut all = on.clone();
        all.push(raw(5, 7, r(10, 10), None, false));
        all.push(raw(6, 7, r(20, 20), None, false));
        let seen: HashSet<u32> = [5].into_iter().collect();
        let list = assemble(&on, &all, None, &HashMap::new(), &seen, true);
        assert_eq!(
            list.iter().map(|w| (w.id, w.minimized)).collect::<Vec<_>>(),
            vec![(4, false), (5, true)]
        );
    }

    #[test]
    fn picking_goes_by_rectangle_then_title_then_size() {
        let c = vec![
            AxWindow {
                rect: r(0, 0),
                title: "A".into(),
                minimized: false,
            },
            AxWindow {
                rect: r(0, 0),
                title: "B".into(),
                minimized: false,
            },
            AxWindow {
                rect: Rect::new(5, 5, 640, 480),
                title: "C".into(),
                minimized: false,
            },
        ];
        assert_eq!(pick_ax_window(r(0, 0), "B", &c), Some(1));
        assert_eq!(pick_ax_window(r(0, 0), "", &c), Some(0));
        assert_eq!(
            pick_ax_window(r(1, 2), "", &c),
            Some(0),
            "within two points"
        );
        assert_eq!(pick_ax_window(r(300, 300), "C", &c), Some(2), "by title");
        assert_eq!(
            pick_ax_window(Rect::new(900, 900, 640, 480), "", &c),
            Some(2),
            "the only one of that size"
        );
        assert_eq!(
            pick_ax_window(r(300, 300), "", &c),
            None,
            "two of that size"
        );
        assert_eq!(pick_ax_window(Rect::new(0, 0, 1, 1), "", &c), None);
        assert_eq!(pick_ax_window(r(0, 0), "", &[]), None);
    }

    #[test]
    fn another_window_is_not_read_for_one_the_app_did_not_tell_of() {
        let other = [AxWindow {
            rect: Rect::new(5, 5, 640, 480),
            title: "Notes".into(),
            minimized: false,
        }];
        let same_size = Rect::new(900, 900, 640, 480);
        for (rect, title) in [(same_size, ""), (Rect::new(0, 0, 9, 9), "Notes")] {
            assert_eq!(pick_for_read(rect, title, &other, false), Some(0));
            assert_eq!(pick_for_read(rect, title, &other, true), None);
        }
        let there = Rect::new(6, 5, 640, 480);
        assert_eq!(pick_for_read(there, "", &other, true), Some(0));
    }

    #[test]
    fn a_step_changes_only_the_window_that_is_told_for_sure() {
        let ax = |rect: Rect, title: &str, minimized: bool| AxWindow {
            rect,
            title: title.into(),
            minimized,
        };
        let shown = |rect: Rect, title: &str| win(1, title, rect, true);
        let hidden = |rect: Rect, title: &str| WindowInfo {
            minimized: true,
            ..win(1, title, rect, false)
        };
        let sure_beside = |w: WindowInfo, other: WindowInfo, c: &[AxWindow]| {
            let list = [WindowInfo { id: 2, ..other }, w.clone()];
            let found = sure_ax_window(&w, &list, c);
            found.map_err(|e| {
                assert_eq!(
                    (e.code, e.message.as_str()),
                    (ErrorCode::Refused, LOOK_ALIKE)
                );
            })
        };
        // The other one of the list is no window of this app.
        let sure = |w: WindowInfo, c: &[AxWindow]| {
            let other = WindowInfo {
                pid: 99,
                ..w.clone()
            };
            sure_beside(w, other, c)
        };
        let (here, there) = (r(0, 0), r(300, 300));

        // Two at one place: the title decides, when it does.
        let two = [ax(here, "A", false), ax(here, "B", false)];
        assert_eq!(sure(shown(here, "B"), &two), Ok(Some(1)));
        assert_eq!(sure(shown(here, "C"), &two), Err(()));
        assert_eq!(sure(shown(here, ""), &two), Err(()));
        let twins = [ax(here, "A", false), ax(r(1, 2), "A", false)];
        assert_eq!(sure(shown(here, "A"), &twins), Err(()), "within two points");
        // One title at two places: the place decides.
        let apart = [ax(there, "A", false), ax(here, "A", false)];
        assert_eq!(sure(shown(here, "A"), &apart), Ok(Some(1)));
        // The app says that no window is where this one is listed: it is
        // none of the others, whatever they are called.
        assert_eq!(sure(shown(r(50, 50), "A"), &apart), Ok(None));
        assert_eq!(sure(shown(there, "A"), &[ax(here, "A", false)]), Ok(None));

        // One in the Dock is not the one that shows at its place.
        let docked = [ax(here, "A", false), ax(here, "A", true)];
        assert_eq!(sure(hidden(here, "A"), &docked), Ok(Some(1)));
        assert_eq!(sure(shown(here, "A"), &docked), Ok(Some(0)));
        // It can be listed at another place, and is told by its title or as
        // the only one of its size then.
        assert_eq!(sure(hidden(there, "A"), &docked), Ok(Some(1)));
        assert_eq!(sure(hidden(there, "B"), &docked), Ok(Some(1)));
        let both = [ax(here, "A", true), ax(r(9, 9), "A", true)];
        assert_eq!(sure(hidden(there, "A"), &both), Err(()));
        assert_eq!(sure(hidden(there, "B"), &both), Ok(None));
        assert_eq!(sure(hidden(here, "A"), &[]), Ok(None));

        // The only one the app tells of is another listed window: that one
        // has both its place and its title, or one of them where this one
        // has none.
        let only = [ax(here, "A", true)];
        for w in [hidden(here, "B"), hidden(there, "A"), hidden(there, "B")] {
            assert_eq!(sure_beside(w, hidden(here, "A"), &only), Ok(None));
        }
        assert_eq!(
            sure_beside(hidden(there, "B"), hidden(here, "C"), &only),
            Ok(None)
        );
        let shows = [ax(here, "A", false)];
        assert_eq!(
            sure_beside(shown(here, "B"), shown(here, "A"), &shows),
            Ok(None)
        );
        // It can as well be the one as the other.
        assert_eq!(
            sure_beside(hidden(here, "B"), hidden(here, "C"), &only),
            Err(())
        );
        assert_eq!(
            sure_beside(hidden(here, "B"), hidden(there, "A"), &only),
            Err(())
        );
        // So it can when the two have everything in common, and when neither
        // is told by more than its size.
        assert_eq!(
            sure_beside(shown(here, "A"), shown(r(2, 1), "A"), &shows),
            Err(())
        );
        for (name, other) in [("B", hidden(r(9, 9), "C")), ("", hidden(there, ""))] {
            assert_eq!(sure_beside(hidden(there, name), other, &only), Err(()));
        }
        // It is this one.
        for other in [hidden(there, "B"), shown(here, "A"), hidden(there, "A")] {
            assert_eq!(sure_beside(hidden(here, "A"), other, &only), Ok(Some(0)));
        }
        let smaller = hidden(Rect::new(9, 9, 300, 200), "C");
        assert_eq!(sure_beside(hidden(there, "B"), smaller, &only), Ok(Some(0)));
    }

    #[test]
    fn selectors_resolve_like_on_windows() {
        let list = vec![
            win(1, "Notes", r(0, 0), false),
            win(2, "Save As", r(10, 10), true),
        ];
        assert_eq!(resolve(&list, &WindowSel::Focused).unwrap().id, 2);
        assert_eq!(resolve(&list, &WindowSel::Id(1)).unwrap().id, 1);
        assert_eq!(
            resolve(&list, &WindowSel::Title("save".into())).unwrap().id,
            2
        );
        assert_eq!(
            resolve(&list, &WindowSel::Id(9)).unwrap_err().code,
            ErrorCode::NotFound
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
        assert_eq!(
            resolve(&[], &WindowSel::Focused).unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(foreground(&list), 2);
        assert_eq!(foreground(&[]), 0);
    }

    #[test]
    fn the_window_at_a_point_is_the_front_most_one_that_is_not_minimized() {
        let mut hidden = win(1, "Hidden", r(0, 0), false);
        hidden.minimized = true;
        let list = vec![
            hidden,
            win(2, "Front", r(0, 0), true),
            win(3, "Back", r(0, 0), false),
        ];
        assert_eq!(window_at(&list, 5, 5).map(|w| w.id), Some(2));
        assert_eq!(window_at(&list, 5000, 5), None);
    }

    #[test]
    fn the_first_list_is_only_a_starting_point() {
        let mut t = WindowTracker::new();
        let tick = t.update(&[win(1, "Notes", r(0, 0), true)], Instant::now());
        assert_eq!(tick, Tick::default());
    }

    #[test]
    fn opening_closing_and_focus_become_entries() {
        let mut t = WindowTracker::new();
        let t0 = Instant::now();
        t.update(&[win(1, "Notes", r(0, 0), true)], t0);
        let tick = t.update(
            &[
                win(2, "Save As", r(5, 5), true),
                win(1, "Notes", r(0, 0), false),
            ],
            t0,
        );
        assert_eq!(
            tick.changes,
            vec![
                (
                    2,
                    ChangeKind::WindowOpened {
                        title: "Save As".into(),
                        app: "textedit".into()
                    }
                ),
                (
                    2,
                    ChangeKind::WindowFocused {
                        title: "Save As".into(),
                        app: "textedit".into()
                    }
                ),
            ]
        );
        assert_eq!(tick.focus_moved, Some((1, 2)));
        assert!(tick.gone.is_empty());

        let tick = t.update(&[win(1, "Notes", r(0, 0), true)], t0);
        assert_eq!(
            tick.changes,
            vec![
                (
                    2,
                    ChangeKind::WindowClosed {
                        title: "Save As".into(),
                        app: "textedit".into()
                    }
                ),
                (
                    1,
                    ChangeKind::WindowFocused {
                        title: "Notes".into(),
                        app: "textedit".into()
                    }
                ),
            ]
        );
        assert_eq!(tick.gone, vec![2]);
    }

    #[test]
    fn title_minimize_and_restore_become_entries() {
        let mut t = WindowTracker::new();
        let t0 = Instant::now();
        t.update(&[win(1, "Untitled", r(0, 0), true)], t0);
        let tick = t.update(&[win(1, "Letter", r(0, 0), true)], t0);
        assert_eq!(
            tick.changes,
            vec![(
                1,
                ChangeKind::WindowTitle {
                    from: "Untitled".into(),
                    to: "Letter".into()
                }
            )]
        );
        // A title that goes empty for a moment is not news.
        assert!(t
            .update(&[win(1, "", r(0, 0), true)], t0)
            .changes
            .is_empty());

        let mut small = win(1, "Letter", r(0, 0), false);
        small.minimized = true;
        let tick = t.update(std::slice::from_ref(&small), t0);
        assert_eq!(tick.changes, vec![(1, ChangeKind::WindowMinimized)]);
        assert_eq!(tick.focus_moved, Some((1, 0)));
        let tick = t.update(&[win(1, "Letter", r(0, 0), true)], t0);
        assert_eq!(tick.changes[0], (1, ChangeKind::WindowRestored));
    }

    #[test]
    fn a_moving_window_gets_one_entry_per_quarter_second() {
        let mut t = WindowTracker::new();
        let t0 = Instant::now();
        t.update(&[win(1, "Notes", r(0, 0), true)], t0);
        let first = t.update(&[win(1, "Notes", r(10, 0), true)], t0);
        assert_eq!(
            first.changes,
            vec![(1, ChangeKind::WindowMoved { rect: r(10, 0) })]
        );
        // Two more moves right after: held back.
        let held = t.update(
            &[win(1, "Notes", r(20, 0), true)],
            t0 + Duration::from_millis(50),
        );
        assert!(held.changes.is_empty() && held.pending);
        let held = t.update(
            &[win(1, "Notes", r(30, 0), true)],
            t0 + Duration::from_millis(100),
        );
        assert!(held.changes.is_empty() && held.pending);
        // Later, with no further move, the last position comes out once.
        let late = t.update(
            &[win(1, "Notes", r(30, 0), true)],
            t0 + Duration::from_millis(300),
        );
        assert_eq!(
            late.changes,
            vec![(1, ChangeKind::WindowMoved { rect: r(30, 0) })]
        );
        assert!(!late.pending);
        assert!(t
            .update(
                &[win(1, "Notes", r(30, 0), true)],
                t0 + Duration::from_millis(600)
            )
            .changes
            .is_empty());
    }
}
