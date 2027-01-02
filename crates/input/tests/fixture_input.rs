//! Real mouse and keyboard input, sent to the fixture window and nowhere else.
//!
//! Every test here is `#[ignore]`: they take the focus and move the pointer on
//! a desktop a person may be using. Run them on request, one at a time:
//!
//! ```text
//! cargo test -p deskhawk-input -- --ignored --test-threads=1
//! ```
//!
//! Rules these tests keep:
//! - Input is sent only after checking, immediately before, that the fixture
//!   is the foreground window. If it is not, the test prints
//!   `skipped: fixture not in front` and returns.
//! - The pointer is put back where it was found.
//! - The fixture is stopped by the process id this test started.
//! - Nothing about the person's own input is recorded beyond a count.
#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use deskhawk_core::{Anywhere, Error, Result};
use deskhawk_input as input;
use deskhawk_input::{ErrorCode, Guard, GuardConfig, MouseButton};
use deskhawk_scene::held::Way;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetCursorPos, GetDlgItem, GetForegroundWindow, GetGUIThreadInfo, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, SendMessageTimeoutW, SetCursorPos, GUITHREADINFO,
    SMTO_ABORTIFHUNG, WM_GETTEXT, WM_GETTEXTLENGTH,
};

const ID_ADD: i32 = 101;
const ID_COUNT: i32 = 102;
const ID_NAME: i32 = 103;
const ID_ENABLE: i32 = 104;
const ID_LIST: i32 = 107;

const SKIPPED: &str = "skipped: fixture not in front";

// ------------------------------------------------------------------ fixture

/// The fixture binary, built next to this test's own executable.
fn fixture_exe() -> PathBuf {
    if let Some(path) = std::env::var_os("DESKHAWK_FIXTURE") {
        return PathBuf::from(path);
    }
    let me = std::env::current_exe().expect("path of this test");
    // target/<profile>/deps/<this test>.exe
    let profile_dir = me
        .parent()
        .and_then(Path::parent)
        .expect("target profile directory")
        .to_path_buf();
    let exe = profile_dir.join("deskhawk-fixture.exe");
    // Build it, so that it exists and is never stale. Cargo's own output goes
    // to stderr.
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build.args(["build", "--quiet", "-p", "deskhawk-fixture"]);
    if profile_dir.file_name().is_some_and(|n| n == "release") {
        build.arg("--release");
    }
    let built = build
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status();
    assert!(
        exe.exists(),
        "no fixture at {} (cargo build: {built:?})",
        exe.display()
    );
    exe
}

/// A running fixture, started with `--activate`. Dropping it stops the
/// process this test started.
struct Fixture {
    child: Child,
    hwnd: HWND,
    thread: u32,
}

impl Fixture {
    fn start() -> Fixture {
        let mut child = Command::new(fixture_exe())
            .args(["--activate", "--timeout-s", "40"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the fixture");
        let mut line = String::new();
        let out = child.stdout.take().expect("fixture stdout");
        BufReader::new(out)
            .read_line(&mut line)
            .expect("read the ready line");
        let parsed = parse_ready(&line);
        let Some((hwnd, pid)) = parsed else {
            let _ = child.kill();
            panic!("bad ready line: {line:?}");
        };
        assert_eq!(
            pid,
            child.id(),
            "the ready line names the fixture's own pid"
        );
        let hwnd = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: plain query; the process id is not asked for.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
        let fx = Fixture {
            child,
            hwnd,
            thread,
        };
        // Give the window manager a moment to finish bringing it forward.
        wait_for(Duration::from_millis(1500), || fx.in_front());
        fx
    }

    /// True when the fixture is the foreground window right now.
    fn in_front(&self) -> bool {
        // SAFETY: plain query.
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    fn ctl(&self, id: i32) -> HWND {
        // SAFETY: GetDlgItem takes any handle and id and reports failure.
        unsafe { GetDlgItem(Some(self.hwnd), id) }.unwrap_or_else(|e| panic!("control {id}: {e}"))
    }

    /// The window's place on the screen: left, top, right, bottom.
    fn place(&self) -> (i32, i32, i32, i32) {
        let mut r = RECT::default();
        // SAFETY: `r` outlives the call.
        unsafe { GetWindowRect(self.hwnd, &mut r) }.expect("fixture rect");
        (r.left, r.top, r.right, r.bottom)
    }

    /// The middle of the window's title bar, where it can be dragged.
    fn title_bar(&self) -> (i32, i32) {
        let (left, top, right, _) = self.place();
        let mut inside = POINT::default();
        // SAFETY: `inside` outlives the call.
        assert!(unsafe { ClientToScreen(self.hwnd, &mut inside) }.as_bool());
        ((left + right) / 2, (top + inside.y) / 2)
    }

    /// The middle of a control, in physical screen pixels.
    fn center(&self, id: i32) -> (i32, i32) {
        let mut r = RECT::default();
        // SAFETY: `r` outlives the call.
        unsafe { GetWindowRect(self.ctl(id), &mut r) }
            .unwrap_or_else(|e| panic!("rect of {id}: {e}"));
        ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
    }

    /// A control's text, asked of the control itself (works for edits too).
    fn text(&self, id: i32) -> String {
        let c = self.ctl(id);
        let len = send(c, WM_GETTEXTLENGTH, 0, 0).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = send(c, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize).max(0) as usize;
        String::from_utf16_lossy(&buf[..n.min(len)])
    }

    /// A control's caption as `GetWindowTextW` gives it across processes.
    fn caption(&self, id: i32) -> String {
        let mut buf = [0u16; 128];
        // SAFETY: the buffer is a valid slice for the call to fill.
        let n = unsafe { GetWindowTextW(self.ctl(id), &mut buf) }.max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }

    /// The control that has the keyboard focus inside the fixture.
    fn focus(&self) -> HWND {
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is sized and outlives the call.
        match unsafe { GetGUIThreadInfo(self.thread, &mut info) } {
            Ok(()) => info.hwndFocus,
            Err(_) => HWND::default(),
        }
    }

    /// True when the fixture is in front and the keyboard is on this control.
    fn has_keyboard(&self, id: i32) -> bool {
        self.in_front() && self.focus() == self.ctl(id)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `ready hwnd=<n> pid=<n>`
fn parse_ready(line: &str) -> Option<(usize, u32)> {
    let mut parts = line.trim_end().split(' ');
    if parts.next()? != "ready" {
        return None;
    }
    let hwnd = parts.next()?.strip_prefix("hwnd=")?.parse().ok()?;
    let pid = parts.next()?.strip_prefix("pid=")?.parse().ok()?;
    parts.next().is_none().then_some((hwnd, pid))
}

/// Send a window message with a deadline. Used only to read the fixture.
fn send(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    let mut result = 0usize;
    // SAFETY: `result` outlives the call; a buffer in `lparam` is the caller's to keep valid.
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            WPARAM(wparam),
            LPARAM(lparam),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut result),
        )
    };
    assert!(ok.0 != 0, "message {msg:#x} was not answered in time");
    result as isize
}

fn wait_for(limit: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if cond() {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

const SOON: Duration = Duration::from_secs(3);

/// One test at a time, even when `--test-threads=1` is forgotten: two tests
/// would fight over the foreground and the pointer.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn pointer() -> (i32, i32) {
    let mut p = POINT::default();
    // SAFETY: `p` outlives the call.
    unsafe { GetCursorPos(&mut p) }.expect("pointer position");
    (p.x, p.y)
}

/// Puts the pointer back where the test found it, also when the test fails.
struct PointerHome(i32, i32);

impl PointerHome {
    fn save() -> PointerHome {
        input::ensure_dpi_aware();
        let (x, y) = pointer();
        PointerHome(x, y)
    }
}

impl Drop for PointerHome {
    fn drop(&mut self) {
        if input::move_to(self.0, self.1).is_err() {
            // SAFETY: plain call; the last resort for putting the pointer back.
            let _ = unsafe { SetCursorPos(self.0, self.1) };
        }
    }
}

// ---------------------------------------------------------------------- spy

/// Low-level hooks of the test's own. They record the events that carry
/// DeskHawk's tag, so a test can check exactly what was sent, and count the
/// rest without looking at it.
mod spy {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{mpsc, Mutex};
    use std::thread::JoinHandle;

    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
        UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG,
        MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_QUIT, WM_USER,
    };

    /// One event that carried DeskHawk's tag.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Event {
        /// The window message the event becomes (`WM_KEYDOWN`, `WM_MOUSEWHEEL`, ...).
        pub message: u32,
        /// Virtual key for keyboard events, 0 for mouse events.
        pub vk: u32,
        /// Scan code for keyboard events: the UTF-16 unit for Unicode keystrokes.
        pub scan: u32,
        /// Wheel delta for wheel events, 0 otherwise.
        pub wheel: i32,
        /// Where a mouse event was, `(0, 0)` for keyboard events.
        pub at: (i32, i32),
        /// The system's time of the event, in milliseconds.
        pub time: u32,
    }

    static TAGGED: Mutex<Vec<Event>> = Mutex::new(Vec::new());
    static PHYSICAL: AtomicU32 = AtomicU32::new(0);
    static OTHER_SOFTWARE: AtomicU32 = AtomicU32::new(0);

    pub struct Spy {
        thread: u32,
        handle: Option<JoinHandle<()>>,
    }

    impl Spy {
        pub fn start() -> Spy {
            let (tx, rx) = mpsc::channel();
            let handle = std::thread::spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: `msg` is valid; hooks are installed and removed on
                // this thread, which pumps messages in between.
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
                    let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), None, 0);
                    let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0);
                    let _ = tx.send((GetCurrentThreadId(), keyboard.is_ok() && mouse.is_ok()));
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                    for hook in [keyboard, mouse].into_iter().flatten() {
                        let _ = UnhookWindowsHookEx(hook);
                    }
                }
            });
            let (thread, hooked) = rx.recv().expect("spy thread");
            assert!(hooked, "the test could not install its hooks");
            clear();
            Spy {
                thread,
                handle: Some(handle),
            }
        }
    }

    impl Drop for Spy {
        fn drop(&mut self) {
            // SAFETY: posts to a thread id; no pointers travel.
            let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn tagged() -> std::sync::MutexGuard<'static, Vec<Event>> {
        TAGGED.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn clear() {
        tagged().clear();
        PHYSICAL.store(0, Ordering::SeqCst);
        OTHER_SOFTWARE.store(0, Ordering::SeqCst);
    }

    /// The tagged events seen since the last `clear`.
    pub fn events() -> Vec<Event> {
        tagged().clone()
    }

    /// How many events came from the person since the last `clear`.
    pub fn physical() -> u32 {
        PHYSICAL.load(Ordering::SeqCst)
    }

    /// How many events other software sent since the last `clear`.
    pub fn other_software() -> u32 {
        OTHER_SOFTWARE.load(Ordering::SeqCst)
    }

    unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: for HC_ACTION the system passes a KBDLLHOOKSTRUCT in lparam.
            let info = unsafe { *(lparam.0 as *const KBDLLHOOKSTRUCT) };
            if info.flags.0 & LLKHF_INJECTED.0 == 0 {
                PHYSICAL.fetch_add(1, Ordering::SeqCst);
            } else if info.dwExtraInfo == deskhawk_input::INPUT_TAG {
                tagged().push(Event {
                    message: wparam.0 as u32,
                    vk: info.vkCode,
                    scan: info.scanCode,
                    wheel: 0,
                    at: (0, 0),
                    time: info.time,
                });
            } else {
                OTHER_SOFTWARE.fetch_add(1, Ordering::SeqCst);
            }
        }
        // SAFETY: passing on the event exactly as it was given.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: for HC_ACTION the system passes an MSLLHOOKSTRUCT in lparam.
            let info = unsafe { *(lparam.0 as *const MSLLHOOKSTRUCT) };
            if info.flags & LLMHF_INJECTED == 0 {
                PHYSICAL.fetch_add(1, Ordering::SeqCst);
            } else if info.dwExtraInfo == deskhawk_input::INPUT_TAG {
                let message = wparam.0 as u32;
                let is_wheel = message == 0x020A || message == 0x020E;
                let wheel = if is_wheel {
                    (info.mouseData >> 16) as u16 as i16 as i32
                } else {
                    0
                };
                tagged().push(Event {
                    message,
                    vk: 0,
                    scan: 0,
                    wheel,
                    at: (info.pt.x, info.pt.y),
                    time: info.time,
                });
            } else {
                OTHER_SOFTWARE.fetch_add(1, Ordering::SeqCst);
            }
        }
        // SAFETY: passing on the event exactly as it was given.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
}

use spy::Spy;

const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MBUTTONUP: u32 = 0x0208;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_MOUSEHWHEEL: u32 = 0x020E;
const VK_PACKET: u32 = 0xE7;

fn count(events: &[spy::Event], message: u32) -> usize {
    events.iter().filter(|e| e.message == message).count()
}

/// Wait until the spy has seen at least `n` tagged events of this kind.
fn seen(message: u32, n: usize) -> bool {
    wait_for(SOON, || count(&spy::events(), message) >= n)
}

fn report_bystanders() {
    println!(
        "while this test ran: {} event(s) from the person, {} from other software",
        spy::physical(),
        spy::other_software()
    );
}

// -------------------------------------------------------------------- tests

#[test]
#[ignore = "sends real input to the fixture window"]
fn click_at_presses_the_add_button() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let (x, y) = fx.center(ID_ADD);

    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    input::click_at(x, y, MouseButton::Left, 1).expect("click_at");
    assert!(
        wait_for(SOON, || fx.caption(ID_COUNT) == "Count: 1"),
        "count is {:?}",
        fx.caption(ID_COUNT)
    );
    let (px, py) = pointer();
    println!(
        "pointer is {},{} px from the point asked for",
        px - x,
        py - y
    );
    assert!((px - x).abs() <= 2 && (py - y).abs() <= 2);

    // A double click on a push button is two presses.
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    input::click_at(x, y, MouseButton::Left, 2).expect("double click");
    assert!(
        wait_for(SOON, || fx.caption(ID_COUNT) == "Count: 3"),
        "count is {:?}",
        fx.caption(ID_COUNT)
    );

    // The other buttons arrive as themselves and do nothing to a push button.
    for (button, down, up) in [
        (MouseButton::Right, WM_RBUTTONDOWN, WM_RBUTTONUP),
        (MouseButton::Middle, WM_MBUTTONDOWN, WM_MBUTTONUP),
    ] {
        if !fx.in_front() {
            println!("{SKIPPED}");
            return;
        }
        input::click_at(x, y, button, 1).expect("click with another button");
        assert!(seen(down, 1) && seen(up, 1), "{button:?} click not seen");
    }
    assert_eq!(fx.caption(ID_COUNT), "Count: 3");

    let events = spy::events();
    assert_eq!(count(&events, WM_LBUTTONDOWN), 3);
    assert_eq!(count(&events, WM_LBUTTONUP), 3);
    assert_eq!(count(&events, WM_RBUTTONDOWN), 1);
    assert_eq!(count(&events, WM_MBUTTONDOWN), 1);
    report_bystanders();
}

/// The answer to every question a drag or a hold asks on its way.
fn go_on() -> Result<()> {
    Ok(())
}

/// Says yes for this long, then that DeskHawk was stopped.
fn stop_after(time: Duration) -> impl Fn() -> Result<()> {
    let start = Instant::now();
    move || {
        if start.elapsed() < time {
            Ok(())
        } else {
            Err(Error::new(ErrorCode::Stopped, "stopped by the test"))
        }
    }
}

/// Where the events of this kind were.
fn places(events: &[spy::Event], message: u32) -> Vec<(i32, i32)> {
    let of_kind = events.iter().filter(|e| e.message == message);
    of_kind.map(|e| e.at).collect()
}

fn near(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() <= 2 && (a.1 - b.1).abs() <= 2
}

/// Is a mouse button, or one of these keys, down as far as the system says?
fn anything_down(keys: &[i32]) -> bool {
    const BUTTONS: [i32; 3] = [0x01, 0x02, 0x04];
    // SAFETY: a plain query; no pointers.
    let down = |vk: &i32| unsafe { GetAsyncKeyState(*vk) } < 0;
    BUTTONS.iter().chain(keys).any(down)
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn hover_rests_the_pointer_and_presses_nothing() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let at = fx.center(ID_ADD);
    // The second time the pointer is there already and has to move all the same.
    for round in 1..=2 {
        if !fx.in_front() {
            println!("{SKIPPED}");
            return;
        }
        input::hover(at, (at.0 - 1, at.1)).expect("hover");
        assert!(near(pointer(), at));
        assert!(seen(WM_MOUSEMOVE, 2 * round), "round {round}");
    }
    let events = spy::events();
    assert_eq!(events.len(), count(&events, WM_MOUSEMOVE), "{events:?}");
    assert_eq!(fx.caption(ID_COUNT), "Count: 0");
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn drag_moves_the_window_by_its_title_bar() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let before = fx.place();
    let from = fx.title_bar();
    let corner = (from.0 - 120, from.1);
    let to = (from.0 - 120, from.1 - 80);
    let way = Way::new(from, &[corner], to).expect("a way");

    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    input::no_button_down().expect("no button is down");
    let held = || {
        let e = input::no_button_down().expect_err("the button is down");
        assert_eq!(e.code, ErrorCode::Refused);
        assert_eq!(e.message, "a mouse button is already down");
        Ok(())
    };
    let done = input::drag(&way, MouseButton::Left, &go_on, &Anywhere, &go_on, &held);
    done.expect("drag");
    input::no_button_down().expect("the button is up again");
    let moved = || {
        let now = fx.place();
        near((now.0 - before.0, now.1 - before.1), (-120, -80))
    };
    assert!(wait_for(SOON, moved), "from {before:?} to {:?}", fx.place());

    assert!(seen(WM_LBUTTONUP, 1));
    let events = spy::events();
    let (down, up) = (
        places(&events, WM_LBUTTONDOWN),
        places(&events, WM_LBUTTONUP),
    );
    assert!(down.len() == 1 && near(down[0], from), "{down:?}");
    assert!(up.len() == 1 && near(up[0], to), "{up:?}");
    let moves = places(&events, WM_MOUSEMOVE);
    println!("{} moves in {} ms", moves.len(), way.time().as_millis());
    assert!(moves.iter().any(|at| near(*at, corner)), "{moves:?}");
    assert!(!anything_down(&[]));
    report_bystanders();
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn a_drag_that_ends_early_lets_go_where_it_began() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let before = fx.place();
    let from = fx.title_bar();
    let way = Way::new(from, &[], (from.0 - 300, from.1 - 150)).expect("a way");

    // A stop on the way: the window is back where it was.
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    let stop = stop_after(Duration::from_millis(250));
    let done = input::drag(&way, MouseButton::Left, &stop, &Anywhere, &go_on, &go_on);
    let cut = done.unwrap_err();
    println!("{}", cut.of_drag(&way));
    assert_eq!(cut.why.code, ErrorCode::Stopped);
    assert_eq!((cut.at, cut.stuck), (Some(from), false));
    assert!(seen(WM_LBUTTONUP, 1));
    let up = places(&spy::events(), WM_LBUTTONUP);
    assert!(up.len() == 1 && near(up[0], from), "{up:?}");
    assert!(!anything_down(&[]));
    assert!(wait_for(SOON, || fx.place() == before));

    // A bug on the way: the same.
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    spy::clear();
    let started = Instant::now();
    let breaks = || {
        assert!(started.elapsed() < Duration::from_millis(250), "a bug");
        Ok(())
    };
    let broke = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        input::drag(&way, MouseButton::Left, &breaks, &Anywhere, &go_on, &go_on)
    }));
    assert!(broke.is_err());
    assert!(seen(WM_LBUTTONUP, 1));
    let up = places(&spy::events(), WM_LBUTTONUP);
    assert!(up.len() == 1 && near(up[0], from), "{up:?}");
    assert!(!anything_down(&[]));
    assert!(wait_for(SOON, || fx.place() == before));
    report_bystanders();
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn hold_keeps_a_chord_down_for_its_time_and_no_longer() {
    const SHIFT: i32 = 0xA0;
    const A: i32 = 0x41;
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let (x, y) = fx.center(ID_NAME);
    let keys = input::parse_chord("shift+a").expect("a chord");

    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    input::click_at(x, y, MouseButton::Left, 1).expect("click the edit");
    assert!(
        wait_for(SOON, || fx.focus() == fx.ctl(ID_NAME)),
        "the click did not put the keyboard on the edit"
    );

    if !fx.has_keyboard(ID_NAME) {
        println!("{SKIPPED}");
        return;
    }
    let time = Duration::from_millis(400);
    input::hold(&keys, time, &go_on, &Anywhere, &go_on).expect("hold");
    assert!(seen(WM_KEYUP, 2));
    // One press that lasts: the letter is there once.
    assert!(
        wait_for(SOON, || fx.text(ID_NAME).eq_ignore_ascii_case("a")),
        "edit holds {:?}",
        fx.text(ID_NAME)
    );
    let events: Vec<spy::Event> = spy::events().into_iter().filter(|e| e.vk != 0).collect();
    let order: Vec<(u32, i32)> = events.iter().map(|e| (e.message, e.vk as i32)).collect();
    assert_eq!(
        order,
        [
            (WM_KEYDOWN, SHIFT),
            (WM_KEYDOWN, A),
            (WM_KEYUP, A),
            (WM_KEYUP, SHIFT)
        ]
    );
    let lasted = events[2].time.wrapping_sub(events[1].time);
    println!(
        "the key was down for {lasted} ms of {} asked",
        time.as_millis()
    );
    assert!((380..900).contains(&lasted));
    assert!(!anything_down(&[SHIFT, A]));

    // A stop on the way ends it at once.
    if !fx.has_keyboard(ID_NAME) {
        println!("{SKIPPED}");
        return;
    }
    spy::clear();
    let long = Duration::from_secs(5);
    let stop = stop_after(Duration::from_millis(200));
    let cut = input::hold(&keys, long, &stop, &Anywhere, &go_on).unwrap_err();
    println!("{}", cut.of_hold(long));
    assert_eq!((cut.why.code, cut.stuck), (ErrorCode::Stopped, false));
    assert!(cut.after.is_some_and(|t| t < Duration::from_secs(1)));
    assert!(seen(WM_KEYUP, 2));
    assert!(!anything_down(&[SHIFT, A]));
    report_bystanders();
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn click_with_a_modifier_has_it_down_around_the_click() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let (x, y) = fx.center(ID_ADD);
    for (round, (chord, vk)) in [("ctrl+a", 0xA2), ("shift+a", 0xA0)]
        .into_iter()
        .enumerate()
    {
        let modifier = &input::parse_chord(chord).expect("a chord")[..1];
        if !fx.in_front() {
            println!("{SKIPPED}");
            return;
        }
        spy::clear();
        input::click_with(x, y, MouseButton::Left, 1, modifier).expect("click_with");
        let clicked = format!("Count: {}", round + 1);
        assert!(
            wait_for(SOON, || fx.caption(ID_COUNT) == clicked),
            "count is {:?}",
            fx.caption(ID_COUNT)
        );
        assert!(seen(WM_KEYUP, 1));
        let order: Vec<(u32, u32)> = spy::events()
            .iter()
            .filter(|e| e.message != WM_MOUSEMOVE)
            .map(|e| (e.message, e.vk))
            .collect();
        assert_eq!(
            order,
            [
                (WM_KEYDOWN, vk),
                (WM_LBUTTONDOWN, 0),
                (WM_LBUTTONUP, 0),
                (WM_KEYUP, vk)
            ]
        );
        assert!(!anything_down(&[vk as i32]));
    }
    report_bystanders();
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn a_click_is_told_once_right_before_its_first_press() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let (x, y) = fx.center(ID_ADD);
    let ctrl = &input::parse_chord("ctrl+a").expect("a chord")[..1];
    let left = MouseButton::Left;

    for (count, with) in [(1, &[][..]), (2, &[]), (3, &[]), (1, ctrl)] {
        if !fx.in_front() {
            println!("{SKIPPED}");
            return;
        }
        spy::clear();
        let told = std::cell::Cell::new(0);
        let goes_out = || {
            told.set(told.get() + 1);
            // The pointer has arrived and nothing is pressed.
            assert!(near(pointer(), (x, y)) && !anything_down(&[0x01]));
        };
        input::click_telling(x, y, left, count, with, &goes_out).expect("click_telling");
        assert_eq!(told.get(), 1, "{count} presses");
        assert!(seen(WM_LBUTTONUP, count.into()), "{count} presses");
    }

    // A panic in what is called: no press, and the modifier is up again.
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    spy::clear();
    let breaks = || std::panic::resume_unwind(Box::new("a test panic"));
    let click = || input::click_telling(x, y, left, 1, ctrl, &breaks);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(click)).is_err());
    assert!(seen(WM_KEYUP, 1));
    assert_eq!(count(&spy::events(), WM_LBUTTONDOWN), 0);
    assert!(!anything_down(&[0x01, 0xA2]));

    // While a button is down, here one of a drag of a few pixels, a click is
    // refused and not told.
    let way = Way::new((x, y), &[], (x + 4, y)).expect("a way");
    let refused = std::cell::Cell::new(0);
    let never = || panic!("no press goes out");
    let second = || {
        if anything_down(&[0x01]) {
            let done = input::click_telling(x, y, MouseButton::Right, 1, &[], &never);
            assert_eq!(done.unwrap_err().code, ErrorCode::Refused);
            refused.set(refused.get() + 1);
        }
        Ok(())
    };
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    let done = input::drag(&way, left, &second, &Anywhere, &go_on, &go_on);
    assert!(done.is_ok());
    assert!(refused.get() > 0);
    assert!(!anything_down(&[0x01]));
    report_bystanders();
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn move_to_lands_on_the_pixel() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let mut r = RECT::default();
    // SAFETY: `r` outlives the call.
    unsafe { GetWindowRect(fx.hwnd, &mut r) }.expect("fixture rect");
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    // Points spread over the fixture window only.
    let mut worst = 0;
    for i in 0..24 {
        let x = r.left + 20 + (i * 37) % (r.right - r.left - 40).max(1);
        let y = r.top + 50 + (i * 53) % (r.bottom - r.top - 70).max(1);
        input::move_to(x, y).expect("move_to");
        let (px, py) = pointer();
        worst = worst.max((px - x).abs()).max((py - y).abs());
    }
    println!("largest distance from the point asked for over 24 moves: {worst} px");
    assert_eq!(worst, 0, "the pointer should land exactly");
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn type_text_types_unicode_into_the_edit() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let (x, y) = fx.center(ID_NAME);

    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    input::click_at(x, y, MouseButton::Left, 1).expect("click the edit");
    assert!(
        wait_for(SOON, || fx.focus() == fx.ctl(ID_NAME)),
        "the click did not put the keyboard on the edit"
    );

    if !fx.has_keyboard(ID_NAME) {
        println!("{SKIPPED}");
        return;
    }
    input::type_text("héllo 😀").expect("type_text");
    assert!(
        wait_for(SOON, || fx.text(ID_NAME) == "héllo 😀"),
        "edit holds {:?}",
        fx.text(ID_NAME)
    );

    // Every keystroke was a tagged Unicode keystroke: 8 UTF-16 units, down and up.
    let keys: Vec<spy::Event> = spy::events().into_iter().filter(|e| e.vk != 0).collect();
    assert_eq!(count(&keys, WM_KEYDOWN), 8, "{keys:?}");
    assert_eq!(count(&keys, WM_KEYUP), 8, "{keys:?}");
    assert!(keys.iter().all(|e| e.vk == VK_PACKET), "{keys:?}");
    let units: Vec<u32> = keys
        .iter()
        .filter(|e| e.message == WM_KEYDOWN)
        .map(|e| e.scan)
        .collect();
    assert_eq!(
        units,
        "héllo 😀".encode_utf16().map(u32::from).collect::<Vec<_>>()
    );

    // "\t" is the Tab key: in the fixture it moves the keyboard to the checkbox.
    if !fx.has_keyboard(ID_NAME) {
        println!("{SKIPPED}");
        return;
    }
    input::type_text("\t").expect("type a tab");
    assert!(
        wait_for(SOON, || fx.focus() == fx.ctl(ID_ENABLE)),
        "Tab did not move the focus"
    );
    assert_eq!(
        fx.text(ID_NAME),
        "héllo 😀",
        "the tab was not typed into the edit"
    );

    // Shift+Tab twice goes back past the edit to the Add button; "\n" is the
    // Enter key, which presses the button that has the keyboard.
    for expected in [ID_NAME, ID_ADD] {
        if !fx.in_front() {
            println!("{SKIPPED}");
            return;
        }
        input::press("shift+tab").expect("press shift+tab");
        assert!(
            wait_for(SOON, || fx.focus() == fx.ctl(expected)),
            "shift+tab did not reach {expected}"
        );
    }
    if !fx.has_keyboard(ID_ADD) {
        println!("{SKIPPED}");
        return;
    }
    input::type_text("\r\n").expect("type a newline");
    assert!(
        wait_for(SOON, || fx.caption(ID_COUNT) == "Count: 1"),
        "Enter did not press Add"
    );
    report_bystanders();
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn ctrl_a_then_typing_replaces_the_text() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let (x, y) = fx.center(ID_NAME);

    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    input::click_at(x, y, MouseButton::Left, 1).expect("click the edit");
    assert!(
        wait_for(SOON, || fx.focus() == fx.ctl(ID_NAME)),
        "the click did not put the keyboard on the edit"
    );

    if !fx.has_keyboard(ID_NAME) {
        println!("{SKIPPED}");
        return;
    }
    input::type_text("some words to replace").expect("type_text");
    assert!(wait_for(SOON, || fx.text(ID_NAME) == "some words to replace"));

    // Checked again right before each of the two steps: a select-all followed
    // by a keystroke is the one sequence here that could hurt elsewhere.
    if !fx.has_keyboard(ID_NAME) {
        println!("{SKIPPED}");
        return;
    }
    input::press("ctrl+a").expect("press ctrl+a");
    if !fx.has_keyboard(ID_NAME) {
        println!("{SKIPPED}");
        return;
    }
    input::type_text("x").expect("type x");
    assert!(
        wait_for(SOON, || fx.text(ID_NAME) == "x"),
        "edit holds {:?}",
        fx.text(ID_NAME)
    );

    // The chord went down in order and came up in reverse, every event tagged.
    // The hook names the left-hand Ctrl key (0xA2) for the plain one (0x11).
    let chord: Vec<(u32, u32)> = spy::events()
        .into_iter()
        .filter(|e| e.vk != 0 && e.vk != VK_PACKET)
        .map(|e| (e.message, if e.vk == 0xA2 { 0x11 } else { e.vk }))
        .collect();
    assert_eq!(
        chord,
        [
            (WM_KEYDOWN, 0x11),
            (WM_KEYDOWN, 0x41),
            (WM_KEYUP, 0x41),
            (WM_KEYUP, 0x11)
        ]
    );
    report_bystanders();
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn scroll_at_turns_the_wheel() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let _spy = Spy::start();
    let (x, y) = fx.center(ID_LIST);

    // The fixture's list is too short to scroll, so the wheel events
    // themselves are checked, as the system reports them.
    let cases: [(i32, i32, u32, &[i32]); 4] = [
        (0, 2, WM_MOUSEWHEEL, &[-120, -120]),
        (0, -1, WM_MOUSEWHEEL, &[120]),
        (1, 0, WM_MOUSEHWHEEL, &[120]),
        (-2, 0, WM_MOUSEHWHEEL, &[-120, -120]),
    ];
    for (dx, dy, message, deltas) in cases {
        if !fx.in_front() {
            println!("{SKIPPED}");
            return;
        }
        spy::clear();
        input::scroll_at(x, y, dx, dy).expect("scroll_at");
        assert!(
            seen(message, deltas.len()),
            "scroll {dx},{dy}: wheel events not seen"
        );
        std::thread::sleep(Duration::from_millis(60));
        let wheel: Vec<i32> = spy::events()
            .iter()
            .filter(|e| e.message == message)
            .map(|e| e.wheel)
            .collect();
        assert_eq!(wheel, deltas, "scroll {dx},{dy}");
        let other = if message == WM_MOUSEWHEEL {
            WM_MOUSEHWHEEL
        } else {
            WM_MOUSEWHEEL
        };
        assert_eq!(
            count(&spy::events(), other),
            0,
            "scroll {dx},{dy} turned the other wheel too"
        );
    }
    assert_eq!(
        pointer(),
        (x, y),
        "the wheel was turned at the point asked for"
    );

    // Zero notches only moves the pointer.
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    spy::clear();
    input::scroll_at(x + 3, y + 3, 0, 0).expect("scroll by nothing");
    std::thread::sleep(Duration::from_millis(80));
    let events = spy::events();
    assert_eq!(
        count(&events, WM_MOUSEWHEEL) + count(&events, WM_MOUSEHWHEEL),
        0
    );
    assert_eq!(pointer(), (x + 3, y + 3));
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn tagged_input_is_not_the_person() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    // No hotkey here: this test is about the hooks.
    let guard = Guard::start(GuardConfig {
        stop_hotkey: String::new(),
        pause_ms: 1500,
        watch_input: true,
    })
    .expect("start the guard");
    assert!(!guard.hotkey_registered());
    let _spy = Spy::start();

    // Wait for a quiet moment: if the person is using the PC, the guard says
    // so, and rightly.
    if !wait_for(Duration::from_secs(6), || !guard.user_active_within(900)) {
        println!("skipped: the person is using the mouse or keyboard");
        return;
    }
    let (x, y) = fx.center(ID_ADD);
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    let seen_before = guard.input_events_seen();
    spy::clear();
    input::click_at(x, y, MouseButton::Left, 1).expect("click_at");
    assert!(wait_for(SOON, || fx.caption(ID_COUNT) == "Count: 1"));
    if !fx.has_keyboard(ID_ADD) {
        println!("{SKIPPED}");
        return;
    }
    input::press("space").expect("press space");
    assert!(
        wait_for(SOON, || fx.caption(ID_COUNT) == "Count: 2"),
        "Space did not press Add"
    );

    let person = spy::physical();
    let seen_after = guard.input_events_seen();
    println!(
        "the guard's hooks saw {} event(s) during the tagged input; {person} came from the person",
        seen_after - seen_before
    );
    assert!(
        seen_after >= seen_before + 4,
        "the guard's hooks did not see the input (a move, a click and a key press)"
    );
    if person == 0 {
        assert!(
            !guard.user_active_within(500),
            "tagged input was taken for the person's"
        );
        assert!(guard.wait_clear(0).is_ok());
    } else {
        // The person really did touch the mouse or keyboard just now, so the
        // guard is right to say so and the check cannot be made this time.
        println!("skipped the last check: the person used the mouse or keyboard during the test");
        assert!(
            guard.user_active_within(10_000),
            "the person's input was not noticed"
        );
    }
}

#[test]
#[ignore = "installs the guard's hooks and its hotkey for a moment"]
fn stop_makes_wait_clear_return_stopped() {
    let _serial = one_at_a_time();
    let guard = Guard::start(GuardConfig::default()).expect("start the guard");
    println!(
        "stop hotkey {:?} registered: {}",
        GuardConfig::default().stop_hotkey,
        guard.hotkey_registered()
    );
    assert!(!guard.stopped());
    assert_eq!(guard.stop_reason(), None);
    let had_hotkey = guard.hotkey_registered();

    guard.stop("test");
    assert!(guard.stopped());
    assert_eq!(guard.stop_reason().as_deref(), Some("test"));
    let begun = Instant::now();
    let err = guard.wait_clear(5000).unwrap_err();
    assert_eq!(err.code, ErrorCode::Stopped);
    assert!(
        begun.elapsed() < Duration::from_millis(500),
        "Stopped is returned at once"
    );

    // The stop has freed the hotkey: a second guard can register it while
    // the first one is still there.
    assert!(!guard.hotkey_registered());
    let again = Guard::start(GuardConfig::default()).expect("start a second guard");
    assert_eq!(
        again.hotkey_registered(),
        had_hotkey,
        "the hotkey was not freed by the stop"
    );
    drop(guard);
    assert!(!again.stopped(), "a new guard starts unstopped");

    // While one guard holds the hotkey, another still starts, without it.
    if had_hotkey {
        let third =
            Guard::start(GuardConfig::default()).expect("start a guard while the hotkey is taken");
        assert!(!third.hotkey_registered());
        assert_eq!(third.stop_reason(), None);
        assert!(!third.stopped());
    }
}

/// The one thing no program can do for itself: be a person. This sends no
/// input and opens no window. It watches for eight seconds; if the person
/// happens to use the mouse or keyboard in that time, it checks the guard
/// noticed. Run it and move the mouse to check the guard by hand.
#[test]
#[ignore = "installs the guard's hooks for eight seconds; move the mouse while it runs"]
fn the_persons_own_input_is_noticed() {
    let _serial = one_at_a_time();
    let guard = Guard::start(GuardConfig {
        stop_hotkey: String::new(),
        pause_ms: 400,
        watch_input: true,
    })
    .expect("start the guard");
    let _spy = Spy::start();
    if !wait_for(Duration::from_secs(8), || spy::physical() > 0) {
        println!("skipped: no input from the person in 8 s, so there was nothing to notice");
        return;
    }
    println!("the person's input was seen by the test's own hooks; checking the guard");
    assert!(
        guard.user_active_within(1000),
        "the guard did not notice the person's input"
    );
    // Actions pause while the person is active, and clear once they stop.
    match guard.wait_clear(0) {
        Err(e) => assert_eq!(e.code, ErrorCode::Paused),
        Ok(()) => println!("note: the person stopped before the pause could be seen"),
    }
    match guard.wait_clear(6000) {
        Ok(()) => assert!(!guard.user_active_within(399)),
        Err(e) => {
            assert_eq!(e.code, ErrorCode::Paused);
            println!("the person stayed active for the whole 6 s wait");
        }
    }
}

#[test]
#[ignore = "sends real input to the fixture window"]
fn the_stop_hotkey_stops() {
    let _serial = one_at_a_time();
    let _home = PointerHome::save();
    let fx = Fixture::start();
    let guard = Guard::start(GuardConfig::default()).expect("start the guard");
    if !guard.hotkey_registered() {
        println!("skipped: the stop hotkey is held by another program");
        return;
    }
    assert!(!guard.stopped());
    // The hotkey is ours, so the system keeps the X of the chord away from
    // every window; the fixture is in front for the modifier keys.
    if !fx.in_front() {
        println!("{SKIPPED}");
        return;
    }
    input::press(&GuardConfig::default().stop_hotkey).expect("press the stop hotkey");
    assert!(
        wait_for(SOON, || guard.stopped()),
        "the hotkey did not stop the guard"
    );
    assert_eq!(guard.stop_reason().as_deref(), Some("stop key"));
    assert_eq!(guard.wait_clear(1000).unwrap_err().code, ErrorCode::Stopped);
    // A later stop does not change the reason.
    guard.stop("later");
    assert_eq!(guard.stop_reason().as_deref(), Some("stop key"));
    assert_eq!(fx.text(ID_NAME), "", "nothing was typed into the fixture");
}

// --------------------------------------------------------------------- open

/// A private copy of the fixture, so the process `open` starts can be told
/// from any other fixture on the PC. Stops what it started and removes the
/// copy when dropped.
struct OpenTarget {
    path: PathBuf,
    name: String,
}

impl OpenTarget {
    fn make() -> OpenTarget {
        let original = fixture_exe();
        let name = format!("deskhawk-open-target-{}.exe", std::process::id());
        let path = original.with_file_name(&name);
        std::fs::copy(&original, &path).expect("copy the fixture");
        OpenTarget { path, name }
    }

    /// Fixture windows that belong to a process running this copy.
    fn windows(&self) -> Vec<(HWND, u32)> {
        let mut found = Vec::new();
        let mut after: Option<HWND> = None;
        loop {
            // SAFETY: static class name; a null title matches any.
            let Ok(hwnd) =
                (unsafe { FindWindowExW(None, after, w!("DeskHawkFixture"), PCWSTR::null()) })
            else {
                break;
            };
            after = Some(hwnd);
            let mut pid = 0u32;
            // SAFETY: `pid` outlives the call.
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid != 0 && image_name(pid).is_some_and(|n| n.eq_ignore_ascii_case(&self.name)) {
                found.push((hwnd, pid));
            }
        }
        found
    }

    /// Stop every process running this copy. They can only be ones `open`
    /// started in this test: the copy's name carries this test's process id.
    fn stop_all(&self) {
        for (_, pid) in self.windows() {
            // SAFETY: the handle is checked, used and closed here.
            unsafe {
                if let Ok(process) =
                    OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid)
                {
                    let _ = TerminateProcess(process, 0);
                    let _ = WaitForSingleObject(process, 3000);
                    let _ = CloseHandle(process);
                }
            }
        }
    }
}

impl Drop for OpenTarget {
    fn drop(&mut self) {
        self.stop_all();
        for _ in 0..50 {
            if std::fs::remove_file(&self.path).is_ok() || !self.path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

/// The file name of a process's executable.
fn image_name(pid: u32) -> Option<String> {
    // SAFETY: the handle is checked, used and closed here; the buffer and its
    // length outlive the call.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let got = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        got.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}

#[test]
#[ignore = "starts a program through the shell"]
fn open_starts_the_target_whole_and_never_splits_it() {
    let _serial = one_at_a_time();
    let target = OpenTarget::make();
    let path = target.path.to_string_lossy().into_owned();
    assert!(target.windows().is_empty());

    // With arguments tacked on, the whole string is the thing to open, and
    // there is no such file: nothing starts.
    let err = input::open(&format!("{path} --timeout-s 5")).unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound, "{err}");
    std::thread::sleep(Duration::from_millis(1200));
    assert!(
        target.windows().is_empty(),
        "open split its target into a program and arguments"
    );

    // Quoted and padded, as a person or a model might write it: it opens.
    // SAFETY: plain query.
    let front_before = unsafe { GetForegroundWindow() };
    input::open(&format!("  \"{path}\"  ")).expect("open the fixture copy");
    assert!(
        wait_for(Duration::from_secs(15), || !target.windows().is_empty()),
        "the target did not start"
    );
    let (hwnd, _pid) = target.windows()[0];
    std::thread::sleep(Duration::from_millis(300));
    // SAFETY: plain query.
    let front_after = unsafe { GetForegroundWindow() };
    println!(
        "the opened window took the foreground: {}",
        front_after == hwnd && front_before != hwnd
    );
    assert_eq!(target.windows().len(), 1, "exactly one process was started");
}
