//! X11: the monitors, where a window is and how it is shown, and the
//! messages that ask the window manager to change that.
//!
//! Sources, read 2026-12-22: the RandR protocol 1.6 (`RRGetMonitors`), the
//! Inter-Client Communication Conventions 2.0 (`WM_CHANGE_STATE`,
//! `WM_NORMAL_HINTS`), the public constants of the Extended Window Manager
//! Hints in `xcb_ewmh.h` (`_NET_WM_STATE`, `_NET_MOVERESIZE_WINDOW`,
//! `_NET_FRAME_EXTENTS`, `_NET_WM_DESKTOP`, source indications), and the
//! request signatures of `x11rb` 0.14. `_GTK_FRAME_EXTENTS` is in none of
//! them: a GTK app that draws its own title bar sets it for its shadow.
//!
//! Run on 2026-12-22 with Xvfb and one window manager (openbox), which is
//! no desktop: see TESTING.md, section 12.

use deskhawk_core::place::{number_displays, Arrange, Display, Place, WindowState};
use deskhawk_core::{Error, Rect, Result};
use x11rb::connection::Connection;
use x11rb::cookie::Cookie;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, GetPropertyReply,
};
use x11rb::rust_connection::RustConnection;

use super::{x_error, X};
use crate::winlog::XWin;

/// Dots per inch at which a point is one pixel.
const ONE_TO_ONE: f64 = 96.0;
/// Most 32-bit words read of the server's resource database (256 KB).
const RESOURCES: u32 = 65_536;

/// In `_NET_WM_STATE` messages: take the state away, or set it.
const REMOVE: u32 = 0;
const ADD: u32 = 1;
/// The source of a request, as in `X::activate`: a program that acts for
/// the person, not the window's own app.
const SOURCE: u32 = 2;
/// `WM_CHANGE_STATE`: make the window an icon.
const ICONIC: u32 = 3;
/// The position names the outer corner of the frame at the top left.
const NORTH_WEST_GRAVITY: u32 = 1;
/// The position names the corner of the window itself, inside its frame.
const STATIC_GRAVITY: u32 = 10;
/// In `WM_NORMAL_HINTS`: the flag that a gravity is given, and where.
const GRAVITY_GIVEN: u32 = 1 << 9;
const GRAVITY_AT: usize = 17;
/// The desktop number of a window that is on all of them.
const EVERY_DESKTOP: u32 = 0xFFFF_FFFF;

pub(super) struct Atoms {
    supported: u32,
    active_window: u32,
    move_resize: u32,
    state: u32,
    vertical: u32,
    horizontal: u32,
    fullscreen: u32,
    hidden: u32,
    change_state: u32,
    frame_extents: u32,
    gtk_extents: u32,
    desktop: u32,
    current_desktop: u32,
}

impl Atoms {
    pub(super) fn intern(conn: &RustConnection) -> Result<Atoms> {
        let ask = |name: &'static [u8]| conn.intern_atom(false, name).map_err(x_error);
        // Every question goes out before the first answer is read.
        let asked = [
            ask(b"_NET_SUPPORTED")?,
            ask(b"_NET_ACTIVE_WINDOW")?,
            ask(b"_NET_MOVERESIZE_WINDOW")?,
            ask(b"_NET_WM_STATE")?,
            ask(b"_NET_WM_STATE_MAXIMIZED_VERT")?,
            ask(b"_NET_WM_STATE_MAXIMIZED_HORZ")?,
            ask(b"_NET_WM_STATE_FULLSCREEN")?,
            ask(b"_NET_WM_STATE_HIDDEN")?,
            ask(b"WM_CHANGE_STATE")?,
            ask(b"_NET_FRAME_EXTENTS")?,
            ask(b"_GTK_FRAME_EXTENTS")?,
            ask(b"_NET_WM_DESKTOP")?,
            ask(b"_NET_CURRENT_DESKTOP")?,
        ];
        let mut atoms = [0u32; 13];
        for (slot, cookie) in atoms.iter_mut().zip(asked) {
            *slot = cookie.reply().map_err(x_error)?.atom;
        }
        let [supported, active_window, move_resize, state, vertical, horizontal, fullscreen, hidden, change_state, frame_extents, gtk_extents, desktop, current_desktop] =
            atoms;
        Ok(Atoms {
            supported,
            active_window,
            move_resize,
            state,
            vertical,
            horizontal,
            fullscreen,
            hidden,
            change_state,
            frame_extents,
            gtk_extents,
            desktop,
            current_desktop,
        })
    }

    /// How a window with these `_NET_WM_STATE` entries is shown. One that
    /// fills the screen counts as maximized, one that is maximized in one
    /// direction only does not.
    fn shown(&self, states: &[u32]) -> WindowState {
        let has = |atom: u32| states.contains(&atom);
        if has(self.hidden) {
            WindowState::Minimized
        } else if has(self.fullscreen) || (has(self.vertical) && has(self.horizontal)) {
            WindowState::Maximized
        } else {
            WindowState::Normal
        }
    }

    /// The messages that ask for a step: their type and their five words.
    /// `states` are the window's `_NET_WM_STATE` entries now.
    fn messages(&self, to: &Arrange, states: &[u32], corner: Corner) -> Vec<(u32, [u32; 5])> {
        // Bits 8 to 11 say which of x, y, width and height count.
        let flags = |which: u32| corner.gravity | (which << 8) | (SOURCE << 12);
        let show = (self.active_window, [SOURCE, 0, 0, 0, 0]);
        let both = [self.vertical, self.horizontal];
        let hidden = states.contains(&self.hidden);
        match *to {
            Arrange::Move { x, y } => {
                let (x, y) = (x.saturating_sub(corner.left), y.saturating_sub(corner.top));
                vec![(self.move_resize, [flags(0b0011), x as u32, y as u32, 0, 0])]
            }
            Arrange::Resize { w, h } => {
                vec![(self.move_resize, [flags(0b1100), 0, 0, w as u32, h as u32])]
            }
            Arrange::Maximize => {
                let mut out = vec![(self.state, [ADD, both[0], both[1], SOURCE, 0])];
                if hidden {
                    out.push(show);
                }
                out
            }
            Arrange::Minimize => vec![(self.change_state, [ICONIC, 0, 0, 0, 0])],
            Arrange::Restore if hidden => vec![show],
            Arrange::Restore => {
                let mut out = vec![(self.state, [REMOVE, both[0], both[1], SOURCE, 0])];
                if states.contains(&self.fullscreen) {
                    out.push((self.state, [REMOVE, self.fullscreen, 0, SOURCE, 0]));
                }
                out
            }
        }
    }

    /// What the window manager has to support for a step, by its own list.
    fn needs(&self, to: &Arrange) -> &[u32] {
        match to {
            Arrange::Move { .. } | Arrange::Resize { .. } => {
                std::slice::from_ref(&self.move_resize)
            }
            Arrange::Maximize => std::slice::from_ref(&self.vertical),
            // The request itself is older than that list and never in it.
            // This is how it is told whether the window was minimized.
            Arrange::Minimize => std::slice::from_ref(&self.hidden),
            Arrange::Restore => &[],
        }
    }
}

/// The numbers in the answer about a property. `None` for a property that
/// is not set.
fn words(answer: Cookie<'_, RustConnection, GetPropertyReply>) -> Option<Vec<u32>> {
    let reply = answer.reply().ok()?;
    let numbers: Vec<u32> = reply.value32()?.collect();
    Some(numbers)
}

/// The four sides (left, right, top, bottom) in such an answer.
fn sides(words: Option<Vec<u32>>) -> Option<[i32; 4]> {
    let sides: [u32; 4] = words?.try_into().ok()?;
    Some(sides.map(|side| i32::try_from(side).unwrap_or(0)))
}

/// The corner by which a request tells the place of a window, and how far it
/// is from that of the window itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Corner {
    gravity: u32,
    left: i32,
    top: i32,
}

impl Corner {
    /// The one a window prefers, by its `WM_NORMAL_HINTS`; `added` is what
    /// the window manager puts around it. Told by the other one, openbox
    /// 3.6.1 puts the window one title bar off when it is restored later.
    fn of(hints: Option<Vec<u32>>, added: Option<[i32; 4]>) -> Corner {
        let hints = hints.unwrap_or_default();
        let given = hints.first().is_some_and(|f| f & GRAVITY_GIVEN != 0);
        if given && hints.get(GRAVITY_AT) == Some(&STATIC_GRAVITY) {
            return Corner {
                gravity: STATIC_GRAVITY,
                left: 0,
                top: 0,
            };
        }
        let [left, _, top, _] = added.unwrap_or_default();
        Corner {
            gravity: NORTH_WEST_GRAVITY,
            left,
            top,
        }
    }
}

/// Is a window on a desktop that is not shown, by its own number and that
/// of the desktop there is to see? Not when either is not told.
fn elsewhere(its: Option<u32>, shown: Option<u32>) -> bool {
    matches!((its, shown), (Some(its), Some(shown)) if its != shown && its != EVERY_DESKTOP)
}

/// The scale the desktop tells its apps, in a resource database such as
/// "Xft.dpi:\t192". X11 has one for all monitors.
fn scale_of(resources: &str) -> f64 {
    let dpi = resources.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.trim() == "Xft.dpi")
            .then(|| value.trim().parse::<f64>().ok())
            .flatten()
    });
    dpi.map_or(1.0, |dpi| dpi / ONE_TO_ONE)
}

/// The window with its title bar and borders. `added` is what the window
/// manager puts around it (left, right, top, bottom). An app that draws its
/// own title bar keeps an invisible border inside its window instead. One
/// that would leave nothing of the window is no such border.
fn frame_of(rect: Rect, added: Option<[i32; 4]>, inside: Option<[i32; 4]>) -> Rect {
    let inside = inside.filter(|[left, right, top, bottom]| {
        left.saturating_add(*right) < rect.w && top.saturating_add(*bottom) < rect.h
    });
    let [left, right, top, bottom] = match (inside, added) {
        (Some(inside), _) => inside.map(|side| -side),
        (None, Some(added)) => added,
        (None, None) => [0; 4],
    };
    Rect::new(
        rect.x.saturating_sub(left),
        rect.y.saturating_sub(top),
        rect.w.saturating_add(left.saturating_add(right)),
        rect.h.saturating_add(top.saturating_add(bottom)),
    )
}

impl X {
    /// The monitors there are now, with the server's own answer to which is
    /// the main one. Where the server names none its whole screen counts as
    /// one: without RandR 1.5, or with every output off, as on a PC that is
    /// only seen over a network.
    pub fn displays(&self) -> Result<Vec<Display>> {
        let scale = self.scale();
        let monitors = self
            .conn
            .randr_get_monitors(self.root, true)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.monitors)
            .unwrap_or_default();
        if monitors.is_empty() {
            return Ok(number_displays([(self.screen()?, scale, true)]));
        }
        Ok(number_displays(monitors.iter().map(|m| {
            let rect = Rect::new(m.x.into(), m.y.into(), m.width.into(), m.height.into());
            (rect, scale, m.primary)
        })))
    }

    /// Give the windows of a list their rectangles with what is around them.
    pub(super) fn add_frames(&self, wins: &mut [XWin]) {
        let ask = |xid: u32, name: u32| {
            let kind = AtomEnum::CARDINAL;
            self.conn.get_property(false, xid, name, kind, 0, 4).ok()
        };
        // Every question goes out before the first answer is read.
        let asked: Vec<_> = wins
            .iter()
            .map(|w| {
                let atoms = &self.desk;
                (
                    ask(w.xid, atoms.frame_extents),
                    ask(w.xid, atoms.gtk_extents),
                )
            })
            .collect();
        for (win, (added, inside)) in wins.iter_mut().zip(asked) {
            let (added, inside) = (added.and_then(words), inside.and_then(words));
            win.frame = frame_of(win.rect, sides(added), sides(inside));
        }
    }

    fn scale(&self) -> f64 {
        let reply = self
            .conn
            .get_property(
                false,
                self.root,
                AtomEnum::RESOURCE_MANAGER,
                AtomEnum::STRING,
                0,
                RESOURCES,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        reply.map_or(1.0, |r| scale_of(&String::from_utf8_lossy(&r.value)))
    }

    /// Where a window is now, from the server and the window manager. The
    /// rectangle is the one `X::list` gives. One that the window manager no
    /// longer lists was closed, or its app hid it.
    pub fn place(&self, xid: u32) -> Result<Place> {
        let atoms = &self.desk;
        if !self.window_list(self.atoms.client_list).contains(&xid) {
            return Err(Error::not_found("the window is no longer on the desktop"));
        }
        let property = |name: u32, kind: AtomEnum, words: u32| {
            self.conn
                .get_property(false, xid, name, kind, 0, words)
                .map_err(x_error)
        };
        let geometry = self.conn.get_geometry(xid).map_err(x_error)?;
        let origin = self
            .conn
            .translate_coordinates(xid, self.root, 0, 0)
            .map_err(x_error)?;
        let states = property(atoms.state, AtomEnum::ATOM, 64)?;
        let added = property(atoms.frame_extents, AtomEnum::CARDINAL, 4)?;
        let inside = property(atoms.gtk_extents, AtomEnum::CARDINAL, 4)?;
        // Every answer is taken, so none is left waiting on the connection.
        let (geometry, origin) = (geometry.reply(), origin.reply());
        let (states, added, inside) = (words(states), words(added), words(inside));
        let (Ok(geometry), Ok(origin)) = (geometry, origin) else {
            return Err(Error::not_found("the window closed"));
        };
        let rect = Rect::new(
            origin.dst_x.into(),
            origin.dst_y.into(),
            geometry.width.into(),
            geometry.height.into(),
        );
        Ok(Place {
            state: atoms.shown(&states.unwrap_or_default()),
            rect,
            frame: frame_of(rect, sides(added), sides(inside)),
        })
    }

    pub fn on_other_desktop(&self, xid: u32) -> bool {
        let ask = |window: u32, name: u32| {
            let kind = AtomEnum::CARDINAL;
            self.conn.get_property(false, window, name, kind, 0, 1).ok()
        };
        let its = ask(xid, self.desk.desktop);
        let shown = ask(self.root, self.desk.current_desktop);
        let [its, shown] = [its, shown].map(|answer| answer.and_then(words)?.first().copied());
        elsewhere(its, shown)
    }

    /// Ask the window manager for a step.
    pub fn arrange(&self, xid: u32, to: &Arrange) -> Result<()> {
        let atoms = &self.desk;
        let largest = i32::from(i16::MAX);
        if matches!(*to, Arrange::Resize { w, h } if w > largest || h > largest) {
            return Err(Error::invalid(format!(
                "an X11 window is at most {largest} pixels wide and high"
            )));
        }
        let supported = self.root_atoms(atoms.supported);
        if atoms.needs(to).iter().any(|atom| !supported.contains(atom)) {
            return Err(Error::unsupported(if *to == Arrange::Minimize {
                "the window manager does not tell whether a window is minimized"
            } else {
                "the window manager does not take this request from another program"
            }));
        }
        let property = |name: u32, kind: AtomEnum, words: u32| {
            self.conn
                .get_property(false, xid, name, kind, 0, words)
                .map_err(x_error)
        };
        let states = property(atoms.state, AtomEnum::ATOM, 64)?;
        let added = property(atoms.frame_extents, AtomEnum::CARDINAL, 4)?;
        let hints = u32::from(AtomEnum::WM_NORMAL_HINTS);
        let hints = property(hints, AtomEnum::WM_SIZE_HINTS, 18)?;
        let (states, added) = (words(states), sides(words(added)));
        let corner = Corner::of(words(hints), added);
        for (kind, words) in atoms.messages(to, &states.unwrap_or_default(), corner) {
            let event = ClientMessageEvent::new(32, xid, kind, words);
            self.conn
                .send_event(
                    false,
                    self.root,
                    EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
                    event,
                )
                .map_err(x_error)?;
        }
        self.conn.flush().map_err(x_error)
    }

    /// The atoms in a property of the root window.
    fn root_atoms(&self, property: u32) -> Vec<u32> {
        let answer = self
            .conn
            .get_property(false, self.root, property, AtomEnum::ATOM, 0, 4096);
        answer.ok().and_then(words).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATOMS: Atoms = Atoms {
        supported: 1,
        active_window: 2,
        move_resize: 3,
        state: 4,
        vertical: 5,
        horizontal: 6,
        fullscreen: 7,
        hidden: 8,
        change_state: 9,
        frame_extents: 10,
        gtk_extents: 11,
        desktop: 12,
        current_desktop: 13,
    };

    #[test]
    fn a_window_is_shown_as_its_window_manager_says() {
        let cases: &[(&[u32], WindowState)] = &[
            (&[], WindowState::Normal),
            (&[99], WindowState::Normal),
            (&[5], WindowState::Normal),
            (&[6, 5], WindowState::Maximized),
            (&[7], WindowState::Maximized),
            (&[8], WindowState::Minimized),
            (&[5, 6, 8], WindowState::Minimized),
        ];
        for (states, shown) in cases {
            assert_eq!(ATOMS.shown(states), *shown, "{states:?}");
        }
    }

    #[test]
    fn each_step_is_the_message_the_hints_describe() {
        let corner = Corner::of(None, Some([2, 3, 20, 4]));
        let only = |to: Arrange, states: &[u32]| {
            let list = ATOMS.messages(&to, states, corner);
            assert_eq!(list.len(), 1, "{to:?}");
            list[0]
        };
        // The corner of the frame, x and y count, sent for the person. The
        // window itself comes to lie where it was asked for.
        let (kind, words) = only(Arrange::Move { x: -20, y: 7 }, &[]);
        assert_eq!((kind, words[0]), (3, 1 | 0x300 | 0x2000));
        assert_eq!((words[1] as i32, words[2] as i32), (-22, -13));
        // Only the size counts, and that corner stays.
        let (kind, words) = only(Arrange::Resize { w: 800, h: 600 }, &[]);
        assert_eq!((kind, words), (3, [1 | 0xc00 | 0x2000, 0, 0, 800, 600]));
        assert_eq!(only(Arrange::Maximize, &[]), (4, [1, 5, 6, 2, 0]));
        assert_eq!(only(Arrange::Minimize, &[]), (9, [3, 0, 0, 0, 0]));
        assert_eq!(only(Arrange::Restore, &[5, 6]), (4, [0, 5, 6, 2, 0]));
        assert_eq!(only(Arrange::Restore, &[8, 5, 6]), (2, [2, 0, 0, 0, 0]));
        // A minimized window is shown as well, one that fills the screen
        // leaves that too.
        assert_eq!(ATOMS.messages(&Arrange::Maximize, &[8], corner)[1].0, 2);
        assert_eq!(
            ATOMS.messages(&Arrange::Restore, &[7], corner)[1],
            (4, [0, 7, 0, 2, 0])
        );
    }

    #[test]
    fn a_place_is_told_by_the_corner_the_window_prefers() {
        let hints = |flags: u32, gravity: u32| {
            let mut words = vec![0; 18];
            (words[0], words[17]) = (flags, gravity);
            Some(words)
        };
        let added = Some([2, 3, 20, 4]);
        let frame = Corner {
            gravity: 1,
            left: 2,
            top: 20,
        };
        // Its own, as windows made with Qt say.
        let own = Corner {
            gravity: 10,
            left: 0,
            top: 0,
        };
        assert_eq!(Corner::of(hints(1 << 9, 10), added), own);
        // Not given, another one, and no hints at all.
        assert_eq!(Corner::of(hints(0, 10), added), frame);
        assert_eq!(Corner::of(hints(1 << 9, 5), added), frame);
        assert_eq!(Corner::of(Some(vec![1 << 9]), added), frame);
        assert_eq!(Corner::of(None, added), frame);
    }

    #[test]
    fn a_window_on_another_desktop_is_not_on_screen() {
        for (its, shown, other) in [
            (Some(1), Some(0), true),
            (Some(0), Some(0), false),
            (Some(EVERY_DESKTOP), Some(0), false),
            (None, Some(0), false),
            (Some(1), None, false),
        ] {
            assert_eq!(elsewhere(its, shown), other, "{its:?} {shown:?}");
        }
    }

    #[test]
    fn a_step_needs_what_the_window_manager_says_it_supports() {
        assert_eq!(ATOMS.needs(&Arrange::Move { x: 0, y: 0 }), [3]);
        assert_eq!(ATOMS.needs(&Arrange::Resize { w: 9, h: 9 }), [3]);
        assert_eq!(ATOMS.needs(&Arrange::Maximize), [5]);
        assert_eq!(ATOMS.needs(&Arrange::Minimize), [8]);
        assert!(ATOMS.needs(&Arrange::Restore).is_empty());
    }

    #[test]
    fn the_scale_is_read_from_the_resource_database() {
        assert_eq!(scale_of("Xcursor.size:\t24\nXft.dpi:\t192\n"), 2.0);
        assert_eq!(scale_of("Xft.dpi: 144"), 1.5);
        assert_eq!(scale_of("Xft.dpi: many"), 1.0);
        assert_eq!(scale_of("XTerm*Xft.dpi: 192\n*background: white"), 1.0);
        assert_eq!(scale_of(""), 1.0);
    }

    /// Nothing but this test's own window is touched.
    #[test]
    #[ignore = "needs an X11 session with a window manager; shows a window of its own"]
    fn a_real_window_manager_does_each_step() {
        use std::time::{Duration, Instant};
        use x11rb::properties::WmSizeHints;
        use x11rb::protocol::xproto::{CreateWindowAux, WindowClass};
        use x11rb::COPY_DEPTH_FROM_PARENT;

        let x = X::connect().expect("an X11 display");
        let monitors = x.displays().expect("the monitors");
        assert!(monitors[0].main && monitors[0].number == 1);
        let main = monitors[0].rect;

        let own = x.conn.generate_id().unwrap();
        let place = CreateWindowAux::new();
        x.conn
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                own,
                x.root,
                0,
                0,
                400,
                300,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &place,
            )
            .unwrap();
        let mut hints = WmSizeHints::new();
        hints.min_size = Some((200, 100));
        hints.set_normal_hints(&x.conn, own).unwrap();
        x.conn.map_window(own).unwrap();
        x.conn.flush().unwrap();

        let becomes = |what: &dyn Fn(&Place) -> bool| {
            let begun = Instant::now();
            while begun.elapsed() < Duration::from_secs(3) {
                if x.place(own).is_ok_and(|place| what(&place)) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        // Managed: the window manager put its frame around it.
        assert!(becomes(&|p| p.frame.h > p.rect.h));
        let (left, top) = (main.x + 150, main.y + 120);
        x.arrange(own, &Arrange::Move { x: left, y: top }).unwrap();
        assert!(becomes(&|p| p.rect == Rect::new(left, top, 400, 300)));
        x.arrange(own, &Arrange::Resize { w: 500, h: 350 }).unwrap();
        assert!(becomes(&|p| p.rect == Rect::new(left, top, 500, 350)));
        // Smaller than it wants to be: it gets its smallest size.
        x.arrange(own, &Arrange::Resize { w: 150, h: 60 }).unwrap();
        assert!(becomes(&|p| p.rect == Rect::new(left, top, 200, 100)));
        for (to, state) in [
            (Arrange::Maximize, WindowState::Maximized),
            (Arrange::Restore, WindowState::Normal),
            (Arrange::Minimize, WindowState::Minimized),
            (Arrange::Restore, WindowState::Normal),
        ] {
            x.arrange(own, &to).unwrap();
            assert!(becomes(&|p| p.state == state), "{to:?}");
        }
        x.conn.destroy_window(own).unwrap();
        x.conn.flush().unwrap();
    }

    #[test]
    fn the_frame_is_around_the_window_or_inside_it() {
        let rect = Rect::new(100, 100, 400, 300);
        let framed = frame_of(rect, Some([2, 3, 20, 4]), None);
        assert_eq!(framed, Rect::new(98, 80, 405, 324));
        // An app that draws its own title bar and shadow.
        let own = frame_of(rect, Some([0; 4]), Some([26, 26, 23, 29]));
        assert_eq!(own, Rect::new(126, 123, 348, 248));
        assert_eq!(frame_of(rect, None, None), rect);
        // One that names more than its window has.
        for inside in [[200, 200, 0, 0], [0, 0, 150, 150], [i32::MAX; 4]] {
            assert_eq!(frame_of(rect, None, Some(inside)), rect);
            assert_eq!(frame_of(rect, Some([2, 3, 20, 4]), Some(inside)), framed);
        }
        let thin = frame_of(rect, None, Some([200, 199, 150, 149]));
        assert_eq!(thin, Rect::new(300, 250, 1, 1));
    }
}
