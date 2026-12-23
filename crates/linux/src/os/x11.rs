//! X11: the window manager's list of windows, real input through XTEST,
//! and the pixels of the root window.
//!
//! Run in the desktop jobs of CI, and on 2026-12-22 and 2026-12-23 on a
//! virtual display: see TESTING.md, section 12. No run is noted there for a
//! hover, a drag, a hold or a click with modifiers.
//!
//! Sources, read 2026-12-18: the X Window System
//! Protocol (requests, `GetImage`, client messages), the XTEST extension
//! protocol (`FakeInput`), the Extended Window Manager Hints 1.5
//! (`_NET_CLIENT_LIST_STACKING`, `_NET_ACTIVE_WINDOW`, `_NET_WM_STATE`,
//! `_NET_WM_PID`, `_NET_WM_NAME`), and the request signatures of `x11rb`
//! 0.14.

mod desk;
mod point;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use deskhawk_core::{Bounds, Error, ErrorCode, MouseButton, Rect, Result};
use deskhawk_scene::held::{self, Cut, Keyboard, Mouse, Point, RealTime, Way};
use x11rb::connection::Connection;
use x11rb::cookie::VoidCookie;
use x11rb::protocol::xproto::{
    self, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, ImageFormat, ImageOrder,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::engine::lock;
use crate::guard::GuardState;
use crate::plan::{self, ChordKey, Ev, KeyState, Keymap, Unit};
use crate::session::{self, PixelFormat};
use crate::system::{Sent, Unsent};
use crate::winlog::XWin;
use crate::Key;

/// How long the window manager gets to bring a window to the front.
const ACTIVATE_WAIT: Duration = Duration::from_millis(700);
/// Most bytes asked of the server in one `GetImage`.
const BAND_BYTES: usize = 4 << 20;
/// Most windows taken from the window manager's list.
const MAX_WINDOWS: usize = 512;
/// How often letting go of a key or a button is tried.
const RELEASE_TRIES: usize = 3;
/// The bits of the pointer's state for its first three buttons.
const BUTTONS: u16 = 0b111 << 8;

pub(super) fn x_error<E>(_: E) -> Error {
    Error::os("the X server did not answer")
}

/// The atoms this backend uses.
pub(super) struct Atoms {
    pub client_list: u32,
    pub client_list_stacking: u32,
    pub active_window: u32,
    pub wm_name: u32,
    pub wm_pid: u32,
    pub wm_state: u32,
    pub wm_state_hidden: u32,
    pub utf8_string: u32,
}

impl Atoms {
    pub(super) fn intern(conn: &RustConnection) -> Result<Atoms> {
        let names: [&[u8]; 8] = [
            b"_NET_CLIENT_LIST",
            b"_NET_CLIENT_LIST_STACKING",
            b"_NET_ACTIVE_WINDOW",
            b"_NET_WM_NAME",
            b"_NET_WM_PID",
            b"_NET_WM_STATE",
            b"_NET_WM_STATE_HIDDEN",
            b"UTF8_STRING",
        ];
        let mut cookies = Vec::with_capacity(names.len());
        for name in names {
            cookies.push(conn.intern_atom(false, name).map_err(x_error)?);
        }
        let mut atoms = [0u32; 8];
        for (slot, cookie) in atoms.iter_mut().zip(cookies) {
            *slot = cookie.reply().map_err(x_error)?.atom;
        }
        let [client_list, client_list_stacking, active_window, wm_name, wm_pid, wm_state, wm_state_hidden, utf8_string] =
            atoms;
        Ok(Atoms {
            client_list,
            client_list_stacking,
            active_window,
            wm_name,
            wm_pid,
            wm_state,
            wm_state_hidden,
            utf8_string,
        })
    }
}

/// The top-level windows, front first, and the active one (0 for none).
pub struct XList {
    pub wins: Vec<XWin>,
    pub active: u32,
}

pub struct X {
    conn: RustConnection,
    root: u32,
    atoms: Atoms,
    desk: desk::Atoms,
    format: Option<PixelFormat>,
    xtest: bool,
    /// One sequence of input events goes out at a time.
    sending: Mutex<()>,
}

impl X {
    /// Connect to the display named by `DISPLAY`.
    pub fn connect() -> Result<X> {
        let (conn, screen) = x11rb::connect(None)
            .map_err(|_| Error::unsupported("the X11 display did not accept a connection"))?;
        let setup = conn.setup();
        let Some(screen) = setup.roots.get(screen) else {
            return Err(Error::unsupported("the X11 display has no screen"));
        };
        let root = screen.root;
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.visual_id == screen.root_visual);
        let layout = setup
            .pixmap_formats
            .iter()
            .find(|f| f.depth == screen.root_depth);
        let format = match (visual, layout) {
            (Some(v), Some(f)) => Some(PixelFormat {
                bits_per_pixel: f.bits_per_pixel,
                scanline_pad: f.scanline_pad,
                msb_first: setup.image_byte_order == ImageOrder::MSB_FIRST,
                red: v.red_mask,
                green: v.green_mask,
                blue: v.blue_mask,
            }),
            _ => None,
        };
        let atoms = Atoms::intern(&conn)?;
        let desk = desk::Atoms::intern(&conn)?;
        // The XTEST extension is what real input goes through.
        let xtest = conn
            .xtest_get_version(2, 2)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        Ok(X {
            conn,
            root,
            atoms,
            desk,
            format,
            xtest,
            sending: Mutex::new(()),
        })
    }

    pub fn has_xtest(&self) -> bool {
        self.xtest
    }

    pub fn can_capture(&self) -> bool {
        self.format.is_some()
    }

    fn window_list(&self, property: u32) -> Vec<u32> {
        self.conn
            .get_property(
                false,
                self.root,
                property,
                AtomEnum::WINDOW,
                0,
                MAX_WINDOWS as u32,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default()
    }

    /// The window the window manager says is active, or 0.
    pub fn active(&self) -> u32 {
        self.window_list(self.atoms.active_window)
            .first()
            .copied()
            .unwrap_or(0)
    }

    /// The window manager's windows, the last one in front.
    fn managed(&self) -> Vec<u32> {
        // `_NET_CLIENT_LIST_STACKING` is in bottom-to-top order.
        let mut stack = self.window_list(self.atoms.client_list_stacking);
        if stack.is_empty() {
            stack = self.window_list(self.atoms.client_list);
        }
        stack
    }

    /// The window manager's windows, front first, with what its properties
    /// say about each. The requests for all windows go out before the first
    /// reply is read. A window that closed meanwhile is left out.
    pub fn list(&self) -> Result<XList> {
        let mut stack = self.managed();
        stack.reverse();
        let a = &self.atoms;
        let mut asked = Vec::with_capacity(stack.len());
        for w in &stack {
            let w = *w;
            asked.push((
                w,
                self.conn
                    .get_property(false, w, a.wm_pid, AtomEnum::CARDINAL, 0, 1)
                    .map_err(x_error)?,
                self.conn
                    .get_property(false, w, a.wm_name, a.utf8_string, 0, 512)
                    .map_err(x_error)?,
                self.conn
                    .get_property(false, w, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 512)
                    .map_err(x_error)?,
                self.conn
                    .get_property(false, w, a.wm_state, AtomEnum::ATOM, 0, 64)
                    .map_err(x_error)?,
                self.conn.get_geometry(w).map_err(x_error)?,
                self.conn
                    .translate_coordinates(w, self.root, 0, 0)
                    .map_err(x_error)?,
            ));
        }
        let mut wins = Vec::with_capacity(asked.len());
        for (xid, pid, name, old_name, state, geometry, origin) in asked {
            // Every reply is taken, so none is left waiting on the connection.
            let pid = pid.reply().ok();
            let name = name.reply().ok();
            let old_name = old_name.reply().ok();
            let state = state.reply().ok();
            let geometry = geometry.reply().ok();
            let origin = origin.reply().ok();
            let (Some(geometry), Some(origin)) = (geometry, origin) else {
                continue;
            };
            let pid = pid
                .and_then(|r| r.value32().and_then(|mut v| v.next()))
                .unwrap_or(0);
            let title = name
                .filter(|r| !r.value.is_empty())
                .or(old_name)
                .map(|r| {
                    String::from_utf8_lossy(&r.value)
                        .trim_end_matches('\0')
                        .to_string()
                })
                .unwrap_or_default();
            let hidden = state
                .and_then(|r| {
                    r.value32()
                        .map(|mut v| v.any(|atom| atom == a.wm_state_hidden))
                })
                .unwrap_or(false);
            let rect = Rect::new(
                origin.dst_x as i32,
                origin.dst_y as i32,
                geometry.width as i32,
                geometry.height as i32,
            );
            wins.push(XWin {
                xid,
                pid,
                title,
                rect,
                frame: rect,
                hidden,
                at_home: false,
            });
        }
        self.add_frames(&mut wins);
        self.add_home(&mut wins);
        Ok(XList {
            wins,
            active: self.active(),
        })
    }

    /// Ask the window manager to bring a window to the front (a
    /// `_NET_ACTIVE_WINDOW` client message, which also restores a minimized
    /// window), then wait until it says the window is active.
    ///
    /// The message carries source indication 2, "a pager or another client
    /// that represents direct user action": window managers may ignore the
    /// request of an ordinary application.
    pub fn activate(&self, xid: u32) -> Result<()> {
        if self.active() == xid {
            return Ok(());
        }
        let event = ClientMessageEvent::new(32, xid, self.atoms.active_window, [2u32, 0, 0, 0, 0]);
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
                event,
            )
            .map_err(x_error)?;
        self.conn.flush().map_err(x_error)?;
        let give_up = Instant::now() + ACTIVATE_WAIT;
        loop {
            if self.active() == xid {
                return Ok(());
            }
            if Instant::now() >= give_up {
                return Err(Error::refused(
                    "the window manager did not bring the window to the front",
                ));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// The server's keyboard mapping and what the keyboard is doing now.
    fn keyboard(&self) -> Result<(Keymap, KeyState)> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let count = max.saturating_sub(min).saturating_add(1);
        let mapping = self
            .conn
            .get_keyboard_mapping(min, count)
            .map_err(x_error)?;
        let pointer = self.conn.query_pointer(self.root).map_err(x_error)?;
        let mapping = mapping.reply().map_err(x_error)?;
        let mask = u16::from(pointer.reply().map_err(x_error)?.mask);
        let map = Keymap {
            min_keycode: min,
            per: mapping.keysyms_per_keycode as usize,
            syms: mapping.keysyms,
        };
        // Core state: bit 1 is Lock; XKB reports the layout group in bits 13 and 14.
        let state = KeyState {
            group: ((mask >> 13) & 3) as u8,
            caps: mask & 2 != 0,
        };
        Ok((map, state))
    }

    fn fake(
        &self,
        kind: u8,
        detail: u8,
        root: u32,
        x: i16,
        y: i16,
    ) -> Result<Option<VoidCookie<'_, RustConnection>>> {
        // Time 0 is "now"; device 0 is the server's own XTEST device.
        self.conn
            .xtest_fake_input(kind, detail, 0, root, x, y, 0)
            .map(Some)
            .map_err(x_error)
    }

    /// Ask for one event. The server's answer can be asked for afterwards;
    /// a pause has none.
    fn one(&self, ev: &Ev) -> Result<Option<VoidCookie<'_, RustConnection>>> {
        match *ev {
            Ev::Key { code, down } => self.fake(
                if down {
                    xproto::KEY_PRESS_EVENT
                } else {
                    xproto::KEY_RELEASE_EVENT
                },
                code,
                0,
                0,
                0,
            ),
            Ev::Button { button, down } => self.fake(
                if down {
                    xproto::BUTTON_PRESS_EVENT
                } else {
                    xproto::BUTTON_RELEASE_EVENT
                },
                button,
                0,
                0,
                0,
            ),
            // Detail 0 on a motion event: the position is absolute.
            Ev::Move { x, y } => self.fake(xproto::MOTION_NOTIFY_EVENT, 0, self.root, x, y),
            Ev::Pause(ms) => {
                self.conn.flush().map_err(x_error)?;
                std::thread::sleep(Duration::from_millis(ms as u64));
                Ok(None)
            }
        }
    }

    /// Send the events of a step that keeps something down between two
    /// calls. The server says for each that it took it. After an error what
    /// these events pressed is let go.
    fn sure(&self, events: &[Ev]) -> Result<()> {
        for (sent, ev) in events.iter().enumerate() {
            let there = self.is_there(events, sent);
            let out = sent + usize::from(there.is_ok());
            let taken = there
                .and_then(|()| self.one(ev))
                .and_then(|asked| match asked {
                    Some(asked) => asked.check().map_err(x_error),
                    None => Ok(()),
                });
            if let Err(e) = taken {
                // The one that failed may have gone out all the same.
                for up in plan::still_down(events, out) {
                    let _ = self.one(&up);
                }
                let _ = self.conn.flush();
                return Err(e);
            }
        }
        Ok(())
    }

    /// Let go, and try again when the server does not take it.
    fn let_go(&self, up: Ev) -> Result<()> {
        let mut done = self.sure(&[up]);
        for _ in 1..RELEASE_TRIES {
            if done.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            done = self.sure(&[up]);
        }
        done
    }

    pub fn a_button_is_down(&self) -> Result<bool> {
        let pointer = self.conn.query_pointer(self.root).map_err(x_error)?;
        let mask = u16::from(pointer.reply().map_err(x_error)?.mask);
        Ok(mask & BUTTONS != 0)
    }

    /// Is one of these keys down now, whoever pressed it?
    fn key_is_down(&self, codes: impl IntoIterator<Item = u8>) -> Result<bool> {
        let asked = self.conn.query_keymap().map_err(x_error)?;
        let keys = asked.reply().map_err(x_error)?.keys;
        Ok(codes
            .into_iter()
            .any(|code| keys[usize::from(code / 8)] & (1 << (code % 8)) != 0))
    }

    /// Send a plan of input events. `go_on` is asked before every event;
    /// when it says no, or the server fails, what is still held down is
    /// released and the error returned.
    fn send(&self, events: &[Ev], unit: Unit, go_on: &dyn Fn() -> Result<()>) -> Sent {
        if !self.xtest {
            return Err(Error::unsupported(
                "the X server has no XTEST extension, so real input cannot be sent",
            )
            .into());
        }
        let _turn = lock(&self.sending);
        self.send_in_turn(events, unit, go_on)
    }

    fn send_in_turn(&self, events: &[Ev], unit: Unit, go_on: &dyn Fn() -> Result<()>) -> Sent {
        let now = |n: usize| {
            let there = self.is_there(events, n);
            go_on().and(there)
        };
        let sent = plan::send(events, unit, &now, &|ev| self.one(ev).map(|_| ()));
        let flushed = self.conn.flush().map_err(x_error);
        sent?;
        // One round trip, so the server has taken every event before the
        // caller starts to watch for the effect.
        let taken = flushed.and_then(|()| {
            let asked = self.conn.get_input_focus().map_err(x_error)?;
            asked.reply().map(|_| ()).map_err(x_error)
        });
        taken.map_err(|why| Unsent { why, partly: true })
    }

    pub fn click(
        &self,
        (x, y): Point,
        button: MouseButton,
        count: u8,
        with: &[Key],
        guard: &GuardState,
        go_on: &dyn Fn() -> Result<()>,
    ) -> Sent {
        let clicks = plan::click_plan(x, y, button, count)?;
        if with.is_empty() {
            return self.send(&clicks, Unit::Clicks, go_on);
        }
        let keys = self.keys(with)?;
        let _turn = lock(&self.sending);
        let board = Board { x: self, guard };
        plan::click_with(&board, &keys, || {
            self.send_in_turn(&clicks, Unit::Clicks, go_on)
        })
    }

    pub fn hover(&self, at: Point, beside: Point, go_on: &dyn Fn() -> Result<()>) -> Sent {
        self.send(&plan::hover_plan(at, beside)?, Unit::Moves, go_on)
    }

    /// See [`held::drag`].
    pub fn drag(
        &self,
        way: &Way,
        button: MouseButton,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
        begins: &dyn Fn() -> Result<()>,
        lands: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Cut> {
        for (x, y) in way.points() {
            plan::point(*x, *y).map_err(Cut::before)?;
        }
        let _turn = lock(&self.sending);
        let mouse = Button { x: self, button };
        let time = RealTime::new();
        held::drag(&mouse, way, &time, clear, bounds, begins, lands)
    }

    /// See [`held::hold`].
    pub fn hold(
        &self,
        keys: &[Key],
        time: Duration,
        guard: &GuardState,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
        begins: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Cut> {
        let keys = self.keys(keys).map_err(Cut::before)?;
        let _turn = lock(&self.sending);
        let board = Board { x: self, guard };
        let clock = RealTime::new();
        held::hold(&board, &keys, time, &clock, clear, bounds, begins)
    }

    /// The keys of a chord on this keyboard.
    fn keys(&self, chord: &[Key]) -> Result<Vec<ChordKey>> {
        let (map, state) = self.keyboard()?;
        plan::chord_keys(chord, &map, state)
    }

    pub fn scroll(&self, x: i32, y: i32, dx: i32, dy: i32, go_on: &dyn Fn() -> Result<()>) -> Sent {
        self.send(&plan::scroll_plan(x, y, dx, dy)?, Unit::Notches, go_on)
    }

    pub fn type_text(&self, text: &str, go_on: &dyn Fn() -> Result<()>) -> Sent {
        let (map, state) = self.keyboard()?;
        let plan = plan::text_plan(text, &map, state)?;
        self.send(&plan, Unit::Characters, go_on)
    }

    pub fn press(&self, keys: &[Key], go_on: &dyn Fn() -> Result<()>) -> Sent {
        let (map, state) = self.keyboard()?;
        self.send(&plan::chord_plan(keys, &map, state)?, Unit::Keys, go_on)
    }

    /// The whole screen: the root window's rectangle.
    pub fn screen(&self) -> Result<Rect> {
        let g = self
            .conn
            .get_geometry(self.root)
            .map_err(x_error)?
            .reply()
            .map_err(x_error)?;
        Ok(Rect::new(0, 0, g.width as i32, g.height as i32))
    }

    /// Read a rectangle of the root window as RGB bytes. The rectangle must
    /// lie inside the screen. It is read in bands so no single reply is
    /// larger than a few megabytes.
    pub fn capture(&self, rect: Rect) -> Result<Vec<u8>> {
        let Some(format) = self.format else {
            return Err(Error::unsupported(
                "the screen's pixel layout is not one this build can read",
            ));
        };
        let too_far = || {
            Error::new(
                ErrorCode::Invalid,
                "the rectangle is outside what the X server can address",
            )
        };
        let (x, w) = (
            i16::try_from(rect.x).map_err(|_| too_far())?,
            u16::try_from(rect.w).map_err(|_| too_far())?,
        );
        let (width, height) = (rect.w.max(0) as usize, rect.h.max(0) as usize);
        if width == 0 || height == 0 {
            return Ok(Vec::new());
        }
        if (width * height) as i64 > session::MAX_CAPTURE_PIXELS {
            return Err(Error::invalid("the rectangle is too large to capture"));
        }
        let band = (BAND_BYTES / format.bytes_per_line(width).max(1)).clamp(1, height.min(16_384));
        let mut rgb = Vec::with_capacity(width * height * 3);
        let mut done = 0usize;
        while done < height {
            let rows = band.min(height - done);
            let y = i16::try_from(rect.y as i64 + done as i64).map_err(|_| too_far())?;
            let image = self
                .conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    self.root,
                    x,
                    y,
                    w,
                    rows as u16,
                    u32::MAX,
                )
                .map_err(x_error)?
                .reply()
                .map_err(|_| Error::os("the X server did not hand over the screen's pixels"))?;
            rgb.extend_from_slice(&session::decode_zpixmap(&image.data, width, rows, &format)?);
            done += rows;
        }
        Ok(rgb)
    }

    /// Send a client message to a window of another connection of this
    /// process: how the watcher thread is woken to end.
    pub fn wake(&self, window: u32) {
        let event = ClientMessageEvent::new(32, window, AtomEnum::STRING, [0u32; 5]);
        // An empty event mask delivers to the client that created the window.
        let _ = self
            .conn
            .send_event(false, window, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    /// The window that owns the clipboard, 0 for none.
    pub fn clipboard_owner(&self) -> Result<u32> {
        let clipboard = self.conn.intern_atom(false, b"CLIPBOARD");
        let clipboard = clipboard.map_err(x_error)?.reply().map_err(x_error)?.atom;
        let reply = self.conn.get_selection_owner(clipboard).map_err(x_error)?;
        Ok(reply.reply().map_err(x_error)?.owner)
    }
}

/// The mouse button of a drag.
struct Button<'a> {
    x: &'a X,
    button: MouseButton,
}

impl Mouse for Button<'_> {
    fn go_to(&self, at: Point) -> Result<()> {
        self.x.sure(&plan::go_plan(at.0, at.1)?)
    }

    fn press(&self, at: Point) -> Result<()> {
        self.x.sure(&plan::press_plan(at.0, at.1, self.button)?)
    }

    fn drag_to(&self, at: Point) -> Result<()> {
        self.x.sure(&[plan::point(at.0, at.1)?])
    }

    fn release(&self, at: Point) -> Result<()> {
        // The pointer goes there in one move. The release is right behind
        // it, and goes out whatever became of the move.
        if let Ok(there) = plan::point(at.0, at.1) {
            let _ = self.x.one(&there);
        }
        self.x.let_go(Ev::Button {
            button: plan::button_number(self.button),
            down: false,
        })
    }
}

/// The keyboard, key by key.
struct Board<'a> {
    x: &'a X,
    guard: &'a GuardState,
}

impl Keyboard for Board<'_> {
    type Key = ChordKey;

    fn is_down(&self, key: ChordKey) -> bool {
        self.x
            .key_is_down([key.code].into_iter().chain(key.right))
            .unwrap_or(false)
    }

    fn press(&self, key: ChordKey) -> Result<()> {
        self.guard.forget_key(key.code);
        self.x.sure(&[Ev::Key {
            code: key.code,
            down: true,
        }])
    }

    fn release(&self, key: ChordKey) -> Result<()> {
        self.x.let_go(Ev::Key {
            code: key.code,
            down: false,
        })
    }

    fn persons(&self, key: ChordKey) -> bool {
        self.guard.persons_key(key.code)
    }
}
