//! The guard on X11: one thread with its own connection that sees the
//! person's input, holds the stop key and notices when the window manager
//! changes its list of windows.
//!
//! Run in the desktop jobs of CI, and on 2026-12-22 and 2026-12-23 on a
//! virtual display, with the mouse and the stop key of an X server around it:
//! see TESTING.md, section 12.
//!
//! Sources, read 2026-12-18: the XInput 2 protocol (raw
//! events are delivered to clients that selected them on the root window;
//! since version 2.1 they arrive whatever grabs are in force and carry
//! `sourceid`, the device that really made the event), the X server's
//! `Xext/xtest.c` (events sent through XTEST come from the devices named
//! "Virtual core XTEST pointer" and "Virtual core XTEST keyboard"), and the
//! core protocol's `GrabKey`.
//!
//! Telling our input from the person's: everything this engine sends goes
//! through XTEST, so a raw event whose source is an XTEST device is
//! software's and is ignored; every other raw event is the person's. Input
//! that another program fakes through XTEST is therefore not seen as the
//! person's either.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use deskhawk_core::stop_key::{self, Try};
use deskhawk_core::Result;
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xinput::{self, ConnectionExt as _, XIEventMask};
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _, CreateWindowAux,
    EventMask, Grab, GrabMode, ModMask, WindowClass,
};
use x11rb::protocol::{ErrorKind, Event};
use x11rb::rust_connection::RustConnection;

use super::x11::{x_error, Atoms, X};
use crate::engine::{lock, Hub};
use crate::guard::{self, GuardConfig, Hotkey};
use crate::keysyms::{self, XK_ALT_L, XK_NUM_LOCK, XK_SUPER_L};
use crate::plan::Keymap;

/// XInput's names for "every device" and "every master device".
const ALL_DEVICES: u16 = 0;
const ALL_MASTER_DEVICES: u16 = 1;

/// Core modifier bits.
const SHIFT: u16 = 1 << 0;
const LOCK: u16 = 1 << 1;
const CONTROL: u16 = 1 << 2;
const MOD1: u16 = 1 << 3;
const MOD4: u16 = 1 << 6;

pub struct Watch {
    /// The person's input is seen.
    pub guard: bool,
    /// The thread has the stop key now.
    stop_key: Arc<AtomicBool>,
    /// The thread's connection, for as long as the thread has it.
    conn: Weak<RustConnection>,
    wake_window: u32,
    done: Mutex<Option<mpsc::Receiver<()>>>,
}

impl Watch {
    /// Is the stop key in force now? It can come later than the start, and a
    /// stopped engine gives it up: see [`stop_key::RETRY`].
    pub fn stop_key(&self) -> bool {
        self.stop_key.load(Ordering::SeqCst)
    }

    /// The engine is stopped: have the thread give the stop key up. The
    /// message does not go through [`X`], which a step can keep busy.
    pub fn give_stop_key_up(&self) {
        if let (true, Some(conn)) = (self.stop_key(), self.conn.upgrade()) {
            tell(&conn, self.wake_window, STOPPED);
            stop_key::given_up(|| self.stop_key());
        }
    }

    /// End the thread: `x` sends its window a message, which wakes it.
    pub fn shutdown(&self, x: &X) {
        let Some(done) = lock(&self.done).take() else {
            return;
        };
        x.wake(self.wake_window);
        // The thread holds nothing that needs it to end; do not wait long.
        let _ = done.recv_timeout(Duration::from_millis(500));
    }
}

/// The ids of the server's XTEST devices.
fn xtest_devices(conn: &RustConnection) -> Option<HashSet<u16>> {
    let reply = conn
        .xinput_xi_query_device(ALL_DEVICES)
        .ok()?
        .reply()
        .ok()?;
    Some(
        reply
            .infos
            .iter()
            .filter(|d| guard::is_xtest_device(&String::from_utf8_lossy(&d.name)))
            .map(|d| d.deviceid)
            .collect(),
    )
}

/// Ask for the raw input events of every device. `None` when the server
/// has no XInput 2.1, without which the source of an event is not told.
fn watch_input(conn: &RustConnection, root: u32) -> Option<HashSet<u16>> {
    let version = conn.xinput_xi_query_version(2, 1).ok()?.reply().ok()?;
    if (version.major_version, version.minor_version) < (2, 1) {
        return None;
    }
    let xtest = xtest_devices(conn)?;
    let raw = XIEventMask::RAW_KEY_PRESS
        | XIEventMask::RAW_KEY_RELEASE
        | XIEventMask::RAW_BUTTON_PRESS
        | XIEventMask::RAW_BUTTON_RELEASE
        | XIEventMask::RAW_MOTION;
    let masks = [
        // Through the master devices every event arrives once, with the
        // device that made it as its source.
        xinput::EventMask {
            deviceid: ALL_MASTER_DEVICES,
            mask: vec![raw],
        },
        // Devices coming and going, so the list of XTEST devices stays right.
        xinput::EventMask {
            deviceid: ALL_DEVICES,
            mask: vec![XIEventMask::HIERARCHY],
        },
    ];
    conn.xinput_xi_select_events(root, &masks)
        .ok()?
        .check()
        .ok()?;
    Some(xtest)
}

/// The stop key: the code of its key and the modifiers that go with it.
#[derive(Clone, Copy)]
struct StopKey {
    code: u8,
    modifiers: u16,
}

impl StopKey {
    /// Is it this key that went down, `held` being the modifiers that are?
    fn is(self, code: u32, held: impl FnOnce() -> Option<u16>) -> bool {
        code == u32::from(self.code)
            && held().is_some_and(|held| held & self.modifiers == self.modifiers)
    }
}

/// Take the stop key: a passive grab on the root window, once for every
/// state of Caps Lock and Num Lock. Unless it is taken, nothing stays grabbed.
fn grab_stop_key(conn: &RustConnection, root: u32, hot: &Hotkey) -> Try<StopKey> {
    let Some((key, masks)) = find_stop_key(conn, hot) else {
        return Try::Refused;
    };
    let (mut held, mut refused) = (false, false);
    let mut cookies = Vec::with_capacity(masks.len());
    for mask in &masks {
        match conn.grab_key(
            false,
            root,
            ModMask::from(*mask),
            key.code,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        ) {
            Ok(cookie) => cookies.push(cookie),
            Err(_) => refused = true,
        }
    }
    // A grab that another client holds is refused with an Access error.
    for cookie in cookies {
        match cookie.check() {
            Ok(()) => {}
            Err(ReplyError::X11Error(e)) if e.error_kind == ErrorKind::Access => held = true,
            Err(_) => refused = true,
        }
    }
    if !held && !refused {
        return Try::Taken(key);
    }
    for mask in &masks {
        let _ = conn.ungrab_key(key.code, root, ModMask::from(*mask));
    }
    let _ = conn.flush();
    if refused {
        Try::Refused
    } else {
        Try::Held
    }
}

/// Give the stop key up, and wait until the server has done it. What was
/// pressed before that is among the events that are still to come.
fn let_go(conn: &RustConnection, root: u32) {
    // Every grab of a key on this connection is one of the stop key.
    if let Ok(cookie) = conn.ungrab_key(Grab::ANY, root, ModMask::ANY) {
        let _ = cookie.check();
    }
}

/// The stop key on this keyboard and the modifier states to grab it in;
/// `None` when the layout has no such key.
fn find_stop_key(conn: &RustConnection, hot: &Hotkey) -> Option<(StopKey, Vec<u16>)> {
    let setup = conn.setup();
    let (min, max) = (setup.min_keycode, setup.max_keycode);
    let mapping = conn
        .get_keyboard_mapping(min, max.saturating_sub(min).saturating_add(1))
        .ok()?
        .reply()
        .ok()?;
    let map = Keymap {
        min_keycode: min,
        per: mapping.keysyms_per_keycode as usize,
        syms: mapping.keysyms,
    };
    let keysym = keysyms::vk_keysym(hot.vk)?;
    let code = map
        .find(keysym, 0)
        .map(|hit| hit.code)
        .or_else(|| map.code_of(keysym))?;

    // Which modifier bit Alt, Super and Num Lock are is the server's choice.
    let modifiers = conn.get_modifier_mapping().ok()?.reply().ok()?;
    let per = modifiers.keycodes_per_modifier() as usize;
    let bit_of = |keysym: u32| {
        map.code_of(keysym)
            .and_then(|c| guard::modifier_index(&modifiers.keycodes, per, c))
            .map(|i| 1u16 << i)
    };
    let mut base = 0u16;
    if hot.shift {
        base |= SHIFT;
    }
    if hot.ctrl {
        base |= CONTROL;
    }
    if hot.alt {
        base |= bit_of(XK_ALT_L).unwrap_or(MOD1);
    }
    if hot.win {
        base |= bit_of(XK_SUPER_L).unwrap_or(MOD4);
    }
    let num = bit_of(XK_NUM_LOCK).unwrap_or(0);

    let key = StopKey {
        code,
        modifiers: base,
    };
    Some((key, guard::grab_masks(base, LOCK, num)))
}

struct State {
    root: u32,
    wake_window: u32,
    list_atoms: [u32; 3],
    /// The stop key that is asked for, if any,
    hot: Option<Hotkey>,
    /// and the same once it was taken. It stays here when a stopped engine
    /// has given the key up: a press that still comes is the person's too.
    stop_key: Option<StopKey>,
    /// While it is not taken, [`remind`] runs until this is dropped.
    reminder: Option<mpsc::Sender<()>>,
    /// The XTEST devices, when input is watched.
    xtest: Option<HashSet<u16>>,
}

impl State {
    /// An input event from this device. `key` is the key it is about, and
    /// whether that went down.
    fn input(&self, hub: &Hub, source: u16, key: Option<(u32, bool)>) {
        hub.guard.note_event();
        let ours = self
            .xtest
            .as_ref()
            .is_some_and(|xtest| xtest.contains(&source));
        if !ours {
            if let Some((Ok(code), down)) = key.map(|(code, down)| (u8::try_from(code), down)) {
                hub.guard.note_key(code, down);
            }
            hub.guard.note_user_input();
        }
    }
}

/// The first number in the message that asks the thread to try for the stop
/// key. [`X::wake`], which ends the thread, sends zeros.
const TRY_KEY: u32 = 1;
/// The same in the message that the engine is stopped. The thread looks for
/// that after every event, so it only has to get one.
const STOPPED: u32 = 2;

/// Send the thread such a message. False when the connection is broken.
fn tell(conn: &RustConnection, window: u32, what: u32) -> bool {
    let event = ClientMessageEvent::new(32, window, AtomEnum::STRING, [what, 0, 0, 0, 0]);
    let sent = conn.send_event(false, window, EventMask::NO_EVENT, event);
    sent.is_ok() && conn.flush().is_ok()
}

/// Ask the thread every [`stop_key::RETRY`] to try for the stop key again,
/// until the other end of `until` is gone. The thread itself can only wait
/// for events, so it is sent one.
fn remind(conn: &RustConnection, window: u32, until: &mpsc::Receiver<()>) {
    while let Err(mpsc::RecvTimeoutError::Timeout) = until.recv_timeout(stop_key::RETRY) {
        if !tell(conn, window, TRY_KEY) {
            return;
        }
    }
}

fn run(
    conn: &RustConnection,
    hub: Arc<Hub>,
    mut state: State,
    key_taken: &AtomicBool,
    done: mpsc::Sender<()>,
) {
    // A broken connection ends the watch.
    while let Ok(event) = conn.wait_for_event() {
        match event {
            Event::ClientMessage(m) if m.window == state.wake_window => {
                let what = m.data.as_data32()[0];
                if what != TRY_KEY && what != STOPPED {
                    break;
                }
                // A stopped engine never runs again, and leaves the key to
                // one that does: there a press stops something.
                if hub.guard.stopped() {
                    state.reminder = None;
                } else if let (TRY_KEY, None, Some(hot)) = (what, state.stop_key, &state.hot) {
                    if let Try::Taken(key) = grab_stop_key(conn, state.root, hot) {
                        state.stop_key = Some(key);
                        state.reminder = None;
                        key_taken.store(true, Ordering::SeqCst);
                        crate::debug(|| {
                            "x11 watch: the stop key was let go and is held now".into()
                        });
                    }
                }
            }
            Event::PropertyNotify(p)
                if p.window == state.root && state.list_atoms.contains(&p.atom) =>
            {
                hub.windows_dirty()
            }
            Event::KeyPress(k) if state.stop_key.is_some_and(|key| key.code == k.detail) => {
                hub.guard.stop_key_pressed()
            }
            Event::XinputRawKeyPress(e) => {
                // While an open menu holds the keyboard, the grab of the
                // stop key gets nothing. This event comes all the same, and
                // also once a stopped engine has given the key up.
                let held = || {
                    let pointer = conn.query_pointer(state.root).ok()?.reply().ok()?;
                    Some(u16::from(pointer.mask))
                };
                if state.stop_key.is_some_and(|key| key.is(e.detail, held)) {
                    hub.guard.stop_key_pressed();
                }
                state.input(&hub, e.sourceid, Some((e.detail, true)));
            }
            Event::XinputRawKeyRelease(e) => state.input(&hub, e.sourceid, Some((e.detail, false))),
            Event::XinputRawButtonPress(e)
            | Event::XinputRawButtonRelease(e)
            | Event::XinputRawMotion(e) => state.input(&hub, e.sourceid, None),
            Event::XinputHierarchy(_) if state.xtest.is_some() => {
                if let Some(now) = xtest_devices(conn) {
                    state.xtest = Some(now);
                }
            }
            _ => {}
        }
        // Whatever stopped it.
        if hub.guard.stopped() && key_taken.load(Ordering::SeqCst) {
            let_go(conn, state.root);
            key_taken.store(false, Ordering::SeqCst);
        }
    }
    key_taken.store(false, Ordering::SeqCst);
    crate::debug(|| {
        format!(
            "x11 watch ended after {} input events",
            hub.guard.input_events_seen()
        )
    });
    let _ = done.send(());
}

/// Start the watch. `hot` is the stop key, already parsed.
pub fn start(hub: Arc<Hub>, cfg: &GuardConfig, hot: Option<Hotkey>) -> Result<Watch> {
    let (conn, screen) = x11rb::connect(None).map_err(x_error)?;
    let Some(root) = conn.setup().roots.get(screen).map(|s| s.root) else {
        return Err(x_error(()));
    };
    let atoms = Atoms::intern(&conn)?;

    // A window of our own that is never shown: a message sent to it is how
    // another thread ends this one.
    let wake_window = conn.generate_id().map_err(x_error)?;
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        wake_window,
        root,
        -1,
        -1,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    )
    .map_err(x_error)?
    .check()
    .map_err(x_error)?;
    // The window manager's lists are properties of the root window.
    conn.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .map_err(x_error)?
    .check()
    .map_err(x_error)?;

    // First of all, so that the input during the tries for the key is seen:
    // the events wait in the connection until the thread reads them. No input
    // waits for this program.
    let xtest = if cfg.watch_input {
        watch_input(&conn, root)
    } else {
        None
    };
    // An engine host that is just ending can still hold the key.
    let stop_key = hot.and_then(|hot| stop_key::take(|| grab_stop_key(&conn, root, &hot)));
    conn.flush().map_err(x_error)?;

    let conn = Arc::new(conn);
    let (guard, stops) = (xtest.is_some(), stop_key.is_some());
    let mut reminder = None;
    if hot.is_some() && !stops {
        let (tx, until) = mpsc::channel();
        let conn = Arc::clone(&conn);
        let spawned = std::thread::Builder::new()
            .name("deskhawk-x11-stop-key".into())
            .spawn(move || remind(&conn, wake_window, &until));
        // Without this thread the engine runs on, and has no stop key.
        if let Err(e) = &spawned {
            crate::debug(|| format!("no thread: the stop key is not tried again: {e}"));
        }
        reminder = spawned.is_ok().then_some(tx);
    }
    let state = State {
        root,
        wake_window,
        list_atoms: [
            atoms.client_list,
            atoms.client_list_stacking,
            atoms.active_window,
        ],
        hot,
        stop_key,
        reminder,
        xtest,
    };
    let key_taken = Arc::new(AtomicBool::new(stops));
    let taken = Arc::clone(&key_taken);
    let threads = Arc::downgrade(&conn);
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("deskhawk-x11-watch".into())
        .spawn(move || run(&conn, hub, state, &taken, tx))
        .map_err(|_| deskhawk_core::Error::os("the X11 watch thread could not be started"))?;
    crate::debug(|| format!("x11 watch: input seen {guard}, stop key held {stops}"));
    Ok(Watch {
        guard,
        stop_key: key_taken,
        conn: threads,
        wake_window,
        done: Mutex::new(Some(rx)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stop_key_is_its_key_with_all_of_its_modifiers() {
        let modifiers = CONTROL | MOD1 | SHIFT;
        let key = StopKey {
            code: 53,
            modifiers,
        };
        assert!(key.is(53, || Some(modifiers)));
        // Caps Lock and Num Lock do not matter.
        assert!(key.is(53, || Some(modifiers | LOCK | (1 << 4))));
        assert!(!key.is(53, || Some(CONTROL | SHIFT)));
        assert!(!key.is(53, || None));
        // Another key: the server is not even asked.
        assert!(!key.is(54, || panic!("asked for the modifiers")));
    }
}
