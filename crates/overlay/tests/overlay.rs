//! Tests that put the overlay on the real desktop, each for under two
//! seconds. They send no mouse or keyboard input and never take the keyboard,
//! except the two bar tests, which are `#[ignore]`. Nothing that is on the
//! screen is saved or printed.
//!
//! Run them one at a time: `cargo test -- --test-threads=1`. The
//! click-through test needs the fixture window, built with
//! `cargo build -p deskhawk-fixture` at the repository root.

#![cfg(windows)]

use std::ffi::c_void;
use std::io::{BufRead, BufReader};
use std::mem::size_of;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

use deskhawk_overlay::{
    Badge, Bar, Options, Outcome, Overlay, State, Tray, BAR_CLASS, HOST_CLASS, TRAY_CLASS,
    WINDOW_CLASS,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, ROP_CODE,
    SRCCOPY,
};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetDlgCtrlID, GetDlgItem, GetForegroundWindow, GetParent, GetPropW,
    GetSystemMetrics, GetWindow, GetWindowDisplayAffinity, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, RegisterWindowMessageW,
    SendMessageTimeoutW, SendMessageW, WindowFromPoint, BN_CLICKED, GWL_EXSTYLE, GWL_STYLE,
    GW_CHILD, HTTRANSPARENT, SMTO_ABORTIFHUNG, SM_CXSCREEN, SM_CYSCREEN, WDA_EXCLUDEFROMCAPTURE,
    WM_CLOSE, WM_COMMAND, WM_GETTEXT, WM_HOTKEY, WM_KEYDOWN, WM_NCHITTEST, WM_SETTEXT,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

// ------------------------------------------------------------------ helpers

/// One desktop test at a time, whatever the test harness was told.
static DESKTOP: Mutex<()> = Mutex::new(());

/// Take the desktop for one test, and count in physical pixels as the
/// overlay does.
fn desktop() -> MutexGuard<'static, ()> {
    let guard = DESKTOP.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: changes how this thread alone sees coordinates.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    guard
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn wait_for<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        sleep(Duration::from_millis(5));
    }
}

/// Time for a fade-in and a few frames to reach the screen.
fn settle() {
    sleep(Duration::from_millis(300));
}

fn is_ours(hwnd: HWND) -> bool {
    let mut process = 0;
    // SAFETY: takes any window handle; `process` is a valid place for the id.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    process == std::process::id()
}

/// The top-level windows of a class that belong to this process, hidden ones
/// included.
fn windows_of(class: &str) -> Vec<HWND> {
    let class = wide(class);
    let mut found = Vec::new();
    let mut after = None;
    // SAFETY: the class name is NUL-terminated and outlives the calls.
    while let Ok(hwnd) =
        unsafe { FindWindowExW(None, after, PCWSTR(class.as_ptr()), PCWSTR::null()) }
    {
        if is_ours(hwnd) {
            found.push(hwnd);
        }
        after = Some(hwnd);
    }
    found
}

fn is_visible(hwnd: HWND) -> bool {
    // SAFETY: takes any window handle.
    unsafe { IsWindowVisible(hwnd) }.as_bool()
}

fn rect_of(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid RECT for the call to fill.
    unsafe { GetWindowRect(hwnd, &mut rect) }.expect("the window's rectangle");
    rect
}

/// The overlay window that is on screen over a point.
fn overlay_window_at(x: i32, y: i32) -> HWND {
    wait_for("an overlay window over the point", || {
        windows_of(WINDOW_CLASS).into_iter().find(|hwnd| {
            let r = rect_of(*hwnd);
            is_visible(*hwnd) && x >= r.left && x < r.right && y >= r.top && y < r.bottom
        })
    })
}

fn centre_of_primary_monitor() -> (i32, i32) {
    // SAFETY: plain queries.
    unsafe {
        (
            GetSystemMetrics(SM_CXSCREEN) / 2,
            GetSystemMetrics(SM_CYSCREEN) / 2,
        )
    }
}

fn foreground() -> HWND {
    // SAFETY: no arguments.
    unsafe { GetForegroundWindow() }
}

/// The colours (0xRRGGBB) of the pixels within `reach` of a point, as a
/// plain copy of the screen sees them. Nothing is kept or printed.
fn screen_patch(x: i32, y: i32, reach: i32) -> Vec<u32> {
    let side = 2 * reach + 1;
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: side,
        biHeight: -side,
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    };
    let info = BITMAPINFO {
        bmiHeader: header,
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: every handle is made, used and released here; `bits` is the
    // bitmap's `side * side` pixels, read before the bitmap is deleted.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .expect("a bitmap");
        let stock = SelectObject(memory, bitmap.into());
        // CAPTUREBLT asks for layered windows too, which the overlay's are.
        let copied = BitBlt(
            memory,
            0,
            0,
            side,
            side,
            Some(screen),
            x - reach,
            y - reach,
            ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
        );
        let _ = GdiFlush();
        let patch: Vec<u32> =
            std::slice::from_raw_parts(bits.cast::<u32>(), (side * side) as usize)
                .iter()
                .map(|pixel| pixel & 0x00FF_FFFF)
                .collect();
        SelectObject(memory, stock);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        copied.expect("a copy of the screen");
        patch
    }
}

/// The fixture window, started without taking focus. It is stopped when
/// this is dropped, and closes itself after a few seconds in any case.
struct Fixture {
    process: Child,
    hwnd: HWND,
}

impl Fixture {
    /// The fixture places itself in the bottom-right corner of the screen,
    /// away from the person's pointer.
    fn start() -> Fixture {
        let exe =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/deskhawk-fixture.exe");
        assert!(
            exe.exists(),
            "the fixture is not built: run `cargo build -p deskhawk-fixture` at the repository root"
        );
        let mut process = Command::new(exe)
            .args(["--timeout-s", "15"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the fixture starts");
        let mut ready = String::new();
        let read = process
            .stdout
            .take()
            .map(|out| BufReader::new(out).read_line(&mut ready));
        // Build the guard before any assertion, so a failure still stops the process.
        let mut fixture = Fixture {
            process,
            hwnd: HWND::default(),
        };
        assert!(
            matches!(read, Some(Ok(n)) if n > 0),
            "the fixture printed its ready line"
        );
        let handle = ready
            .split_whitespace()
            .find_map(|word| word.strip_prefix("hwnd="))
            .and_then(|number| number.parse::<usize>().ok())
            .expect("a window handle in the ready line");
        fixture.hwnd = HWND(handle as *mut c_void);
        fixture
    }

    fn control(&self, id: i32) -> HWND {
        // SAFETY: takes any window handle and id.
        unsafe { GetDlgItem(Some(self.hwnd), id) }.expect("a fixture control")
    }

    /// The number in the fixture's `Count: N` label.
    fn count(&self) -> u32 {
        let mut units = [0u16; 64];
        // SAFETY: WM_GETTEXT copies at most `units.len()` units into the
        // buffer, across processes too.
        unsafe {
            SendMessageTimeoutW(
                self.control(102),
                WM_GETTEXT,
                WPARAM(units.len()),
                LPARAM(units.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                1000,
                None,
            )
        };
        let text = String::from_utf16_lossy(&units);
        text.trim_end_matches('\0')
            .strip_prefix("Count: ")
            .and_then(|n| n.parse().ok())
            .expect("a count")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

// -------------------------------------------------------------------- tests

#[test]
fn the_window_is_click_through_out_of_the_way_and_gone_when_unused() {
    let _desktop = desktop();
    let overlay = Overlay::start(Options::default()).expect("the overlay starts");
    assert!(
        windows_of(WINDOW_CLASS).is_empty(),
        "nothing is made before something is shown"
    );
    assert_eq!(windows_of(HOST_CLASS).len(), 1);
    assert!(
        !is_visible(windows_of(HOST_CLASS)[0]),
        "the host window is never shown"
    );

    let (x, y) = centre_of_primary_monitor();
    overlay.status(State::Listening, "Overlay test");
    overlay.pointer_to(x, y);
    let hwnd = overlay_window_at(x, y);
    wait_for("a window for the pointer and one for the pill", || {
        (windows_of(WINDOW_CLASS).len() == 2).then_some(())
    });

    // SAFETY: plain queries on a live window of this process.
    let (ex_style, style) = unsafe {
        (
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
        )
    };
    for (bit, what) in [
        (WS_EX_LAYERED.0, "layered, for per-pixel alpha"),
        (WS_EX_TRANSPARENT.0, "click-through"),
        (WS_EX_NOACTIVATE.0, "never activated"),
        (WS_EX_TOOLWINDOW.0, "out of the taskbar and Alt+Tab"),
        (WS_EX_TOPMOST.0, "always on top"),
    ] {
        assert!(ex_style & bit != 0, "the window is {what}");
    }
    assert_eq!(
        ex_style & WS_EX_APPWINDOW.0,
        0,
        "nothing forces it onto the taskbar"
    );
    assert!(style & WS_POPUP.0 != 0, "no frame and no caption");

    let window = rect_of(hwnd);
    let (w, h) = (window.right - window.left, window.bottom - window.top);
    assert!(
        w * h < 200 * 200,
        "the window is as small as what it shows: {w} by {h}"
    );
    // SAFETY: a constant name; plain query on a live window.
    assert!(
        !unsafe { GetPropW(hwnd, w!("NonRudeHWND")) }.is_invalid(),
        "the shell is told that this is no full-screen app"
    );
    settle();
    assert!(
        !is_ours(foreground()),
        "showing the overlay did not take the foreground"
    );

    overlay.pointer_hide();
    overlay.status_hide();
    wait_for("the window to go once nothing is shown", || {
        windows_of(WINDOW_CLASS).is_empty().then_some(())
    });

    overlay.pointer_to(x, y);
    overlay_window_at(x, y);
    drop(overlay);
    assert!(
        windows_of(WINDOW_CLASS).is_empty(),
        "dropping the overlay removes its windows"
    );
    assert!(windows_of(HOST_CLASS).is_empty(), "and the host window");
}

#[test]
fn a_click_under_the_pointer_reaches_the_window_below() {
    let _desktop = desktop();
    let fixture = Fixture::start();
    let add = fixture.control(101);
    let button = rect_of(add);
    let point = POINT {
        x: (button.left + button.right) / 2,
        y: (button.top + button.bottom) / 2,
    };
    // SAFETY: plain hit-test of a screen point.
    let hit = || unsafe { WindowFromPoint(point) };
    assert_eq!(
        hit(),
        add,
        "the fixture's Add button is on top at its centre before the overlay is shown"
    );

    let overlay = Overlay::start(Options::default()).expect("the overlay starts");
    overlay.status(State::Acting, "Click-through test");
    overlay.pointer_to(point.x, point.y);
    let surface = overlay_window_at(point.x, point.y);
    settle();

    // The pointer is now drawn right over the button, in a window
    // above it. The system sends a click to the window it finds at the
    // point, and that must still be the button.
    assert!(is_visible(surface));
    let target = hit();
    assert!(!is_ours(target), "the overlay took the hit");
    assert_eq!(
        target, add,
        "a click at the point goes to the button under the overlay"
    );

    // Asked directly, the overlay's window says the same: it is not there.
    let mut answer = 0usize;
    let at = LPARAM((((point.y as u16 as u32) << 16) | point.x as u16 as u32) as isize);
    // SAFETY: a plain message; `answer` outlives the call.
    let answered = unsafe {
        SendMessageTimeoutW(
            surface,
            WM_NCHITTEST,
            WPARAM(0),
            at,
            SMTO_ABORTIFHUNG,
            1000,
            Some(&mut answer),
        )
    };
    assert!(answered.0 != 0, "the overlay's window answers a hit-test");
    assert_eq!(answer as isize, HTTRANSPARENT as isize);

    // Deliver the click to the window the hit-test chose, as the message a
    // click on a button becomes (no real input), and watch the counter.
    let before = fixture.count();
    // SAFETY: plain queries and a plain message with no pointers.
    unsafe {
        let id = GetDlgCtrlID(target) as usize;
        let parent = GetParent(target).expect("the button's window");
        let clicked = WPARAM((BN_CLICKED as usize) << 16 | id);
        SendMessageTimeoutW(
            parent,
            WM_COMMAND,
            clicked,
            LPARAM(target.0 as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
    wait_for("the fixture to count the click", || {
        (fixture.count() == before + 1).then_some(())
    });
    let front = foreground();
    assert!(
        !is_ours(front) && front != fixture.hwnd,
        "none of this took the foreground"
    );
}

#[test]
fn the_windows_are_marked_as_left_out_of_capture() {
    let _desktop = desktop();
    let overlay = Overlay::start(Options::default()).expect("the overlay starts");
    assert!(
        overlay.capabilities().capture_exclusion,
        "the system refused capture exclusion (it needs Windows 10 version 2004 or later)"
    );
    let (x, y) = centre_of_primary_monitor();
    overlay.pointer_to(x, y);
    let hwnd = overlay_window_at(x, y);
    let mut affinity = 0;
    // SAFETY: plain query on a live window of this process.
    unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }
        .expect("the window's display affinity");
    assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE.0);
    assert!(overlay.capabilities().capture_exclusion);
}

#[test]
fn a_screen_capture_does_not_see_the_overlay() {
    let _desktop = desktop();
    let (x, y) = centre_of_primary_monitor();
    let (x, y) = (x + 60, y - 90);
    let before = screen_patch(x, y, 4);

    // First with exclusion off, to learn what a capture of the pointer looks
    // like and to prove this way of capturing can see the overlay at all.
    let seen = Overlay::start(Options {
        exclude_from_capture: false,
        ..Options::default()
    })
    .expect("start");
    assert!(
        !seen.capabilities().capture_exclusion,
        "exclusion was not asked for"
    );
    seen.pointer_to(x, y);
    overlay_window_at(x, y);
    settle();
    let disc = screen_patch(x, y, 4);
    // A move is done without drawing: the picture has to arrive with it.
    let there = screen_patch(x + 90, y, 4);
    seen.pointer_to(x + 90, y);
    settle();
    assert!(
        screen_patch(x + 90, y, 4) != there && screen_patch(x, y, 4) != disc,
        "the pointer went from one place to the other"
    );
    drop(seen);
    // (`assert!`, not `assert_ne!`: a failure must not print what is on the screen.)
    assert!(
        disc != before,
        "the capture shows the pointer when exclusion is off"
    );
    wait_for("the pointer to leave the screen", || {
        (screen_patch(x, y, 4) != disc).then_some(())
    });

    // Then as the pilot runs it: the same pointer at the same place.
    let hidden = Overlay::start(Options::default()).expect("start");
    assert!(hidden.capabilities().capture_exclusion);
    hidden.pointer_to(x, y);
    let hwnd = overlay_window_at(x, y);
    settle();
    assert!(is_visible(hwnd));
    for _ in 0..10 {
        assert!(
            screen_patch(x, y, 4) != disc,
            "the capture shows the pointer although it is excluded"
        );
        sleep(Duration::from_millis(20));
    }
}

#[test]
fn every_element_is_in_windows_that_are_click_through_and_left_out_of_capture() {
    let _desktop = desktop();
    for exclude in [true, false] {
        let overlay = Overlay::start(Options {
            exclude_from_capture: exclude,
            pace: 3.0,
            ..Options::default()
        })
        .expect("the overlay starts");
        let (x, y) = centre_of_primary_monitor();
        overlay.pointer_label("test");
        overlay.pointer_to(x, y);
        overlay.badge(Badge {
            state: State::Acting,
            who: "test".into(),
            text: "Overlay test".into(),
            note: "Test".into(),
            stop_hint: "It ends by itself".into(),
        });
        overlay.outline(x - 300, y - 200, 600, 400);
        settle();
        assert_eq!(overlay.pointer_eta_ms(), 0);
        overlay.pointer_drag_to(x + 200, y + 100);
        let eta = overlay.pointer_eta_ms();
        assert!(eta > 300, "known at once, before anything is drawn: {eta}");
        overlay.outline_end(Outcome::Confirmed);
        overlay.keys("ctrl+s");
        // Four strips, the result, the line, the keys, capsule, mark and pointer.
        wait_for("a window for each element", || {
            (windows_of(WINDOW_CLASS).len() >= 10).then_some(())
        });
        // The system lists its windows from the front to the back.
        let sides = [(x - 302, y), (x + 301, y), (x, y - 202), (x, y + 201)];
        let strips = windows_of(WINDOW_CLASS).into_iter().map(|hwnd| {
            let r = rect_of(hwnd);
            let is_on =
                |&(x, y): &(i32, i32)| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
            sides.iter().any(is_on)
        });
        let order: Vec<bool> = strips.collect();
        let strips = order.iter().filter(|strip| **strip).count();
        assert!(
            strips == 4 && order.iter().rev().take(4).all(|strip| *strip),
            "the outline is behind everything else: {order:?}"
        );
        for hwnd in windows_of(WINDOW_CLASS) {
            // SAFETY: plain query on a live window of this process.
            let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            for bit in [
                WS_EX_LAYERED,
                WS_EX_TRANSPARENT,
                WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST,
            ] {
                assert!(style & bit.0 != 0, "{:#x} is missing", bit.0);
            }
            let mut affinity = 0;
            // SAFETY: plain query on a live window of this process.
            unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.expect("an affinity");
            let want = if exclude { WDA_EXCLUDEFROMCAPTURE.0 } else { 0 };
            assert_eq!(affinity, want, "exclusion asked for: {exclude}");
        }
        assert_eq!(overlay.capabilities().capture_exclusion, exclude);
        // SAFETY: plain hit-test of a screen point.
        let hit = unsafe { WindowFromPoint(POINT { x: x - 301, y }) };
        assert!(!is_ours(hit), "a click on the outline goes through it");
        assert!(!is_ours(foreground()), "nothing took the foreground");

        overlay.clear();
        assert_eq!(overlay.pointer_eta_ms(), 0);
        wait_for("everything to go", || {
            windows_of(WINDOW_CLASS).is_empty().then_some(())
        });
    }
}

/// True when the taskbar has an icon of this window.
fn has_tray_icon(hwnd: HWND) -> bool {
    let icon = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    // SAFETY: `icon` is complete and outlives the call.
    unsafe { Shell_NotifyIconGetRect(&icon) }.is_ok()
}

#[test]
fn the_tray_icon_comes_changes_and_goes() {
    let _desktop = desktop();
    let (on_stop, _stop) = mpsc::channel();
    let overlay = Overlay::start(Options {
        on_stop: Some(on_stop),
        ..Options::default()
    })
    .expect("the overlay starts");
    assert!(
        windows_of(TRAY_CLASS).is_empty(),
        "no icon until it is asked for"
    );
    let tray = |state: State| {
        overlay.tray(Some(Tray {
            state,
            tip: format!("DeskHawk test: {}", state.label()),
        }));
    };
    tray(State::Acting);
    let hwnd = wait_for("the icon's window", || {
        windows_of(TRAY_CLASS).first().copied()
    });
    assert!(!is_visible(hwnd));
    wait_for("the icon", || has_tray_icon(hwnd).then_some(()));
    tray(State::Paused);

    // A request from outside to close does not take the way to stop away.
    // SAFETY: a plain message with no pointers.
    unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.expect("a posted message");
    settle();
    assert!(has_tray_icon(hwnd));

    // A new taskbar knows nothing of the icon, so take it away behind the
    // overlay's back first. What Explorer then says to every window is sent
    // to ours alone, and it has to put its icon there again.
    let icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    // SAFETY: `icon` names an icon of this process.
    let gone = unsafe { Shell_NotifyIconW(NIM_DELETE, &icon) }.as_bool();
    assert!(gone && !has_tray_icon(hwnd));
    // SAFETY: a constant name, and a plain message with no pointers.
    unsafe {
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        PostMessageW(Some(hwnd), created, WPARAM(0), LPARAM(0)).expect("a posted message");
    }
    wait_for("the icon on the new taskbar", || {
        has_tray_icon(hwnd).then_some(())
    });
    assert!(overlay.alive());

    overlay.clear();
    settle();
    assert!(has_tray_icon(hwnd), "clearing the screen leaves the icon");
    overlay.tray(None);
    wait_for("the icon to go", || (!has_tray_icon(hwnd)).then_some(()));
    tray(State::Idle);
    wait_for("the icon to come back", || {
        has_tray_icon(hwnd).then_some(())
    });
    drop(overlay);
    assert!(
        !has_tray_icon(hwnd),
        "dropping the overlay removes the icon"
    );
    assert!(windows_of(TRAY_CLASS).is_empty(), "and its window");
}

#[test]
fn calls_return_at_once_from_any_thread() {
    let _desktop = desktop();
    let overlay = Arc::new(Overlay::start(Options::default()).expect("the overlay starts"));
    let (x, y) = centre_of_primary_monitor();
    let started = Instant::now();
    let callers: Vec<_> = (0..4)
        .map(|caller| {
            let overlay = Arc::clone(&overlay);
            std::thread::spawn(move || {
                for step in 0..500 {
                    overlay.pointer_to(x + caller * 40 + step % 30, y + step % 20);
                    overlay.status(State::Thinking, "Many calls at once");
                    overlay.pointer_click();
                    overlay.capabilities();
                }
            })
        })
        .collect();
    for caller in callers {
        caller.join().expect("a caller thread");
    }
    let spent = started.elapsed();
    assert!(
        spent < Duration::from_millis(500),
        "8000 calls took {spent:?}: a call must not wait for drawing"
    );

    // The overlay is still alive and drawing after the burst.
    overlay.pointer_to(x, y);
    overlay_window_at(x, y);
    overlay.pointer_hide();
    overlay.status_hide();
    wait_for("the window to go", || {
        windows_of(WINDOW_CLASS).is_empty().then_some(())
    });
}

#[test]
#[ignore = "takes the keyboard: the bar is the one part of the overlay that does"]
fn the_bar_sends_a_line_on_enter_and_closes_on_escape() {
    let _desktop = desktop();
    let (lines, entered) = mpsc::channel();
    let overlay = Overlay::start(Options {
        bar: Some(Bar {
            lines,
            hotkey: false,
        }),
        ..Options::default()
    })
    .expect("the overlay starts");
    assert!(
        !overlay.capabilities().bar_hotkey,
        "the hotkey was not asked for"
    );
    let open_bar = || {
        overlay.bar_open();
        let bar = wait_for("the bar", || {
            windows_of(BAR_CLASS)
                .into_iter()
                .find(|hwnd| is_visible(*hwnd))
        });
        // SAFETY: plain query on a live window of this process.
        unsafe { GetWindow(bar, GW_CHILD) }.expect("the bar's edit control")
    };
    // Text and keys go to our own edit control as messages: no real input.
    let press = |edit: HWND, key: u16| {
        // SAFETY: a plain message with no pointers.
        unsafe { PostMessageW(Some(edit), WM_KEYDOWN, WPARAM(key as usize), LPARAM(0)) }
            .expect("a posted key");
    };

    let edit = open_bar();
    let text = wide("  open the settings  ");
    // SAFETY: `text` is NUL-terminated and outlives the call.
    unsafe { SendMessageW(edit, WM_SETTEXT, None, Some(LPARAM(text.as_ptr() as isize))) };
    press(edit, VK_RETURN.0);
    assert_eq!(
        entered.recv_timeout(Duration::from_secs(2)).as_deref(),
        Ok("open the settings")
    );
    wait_for("the bar to close after Enter", || {
        windows_of(BAR_CLASS).is_empty().then_some(())
    });

    let edit = open_bar();
    // SAFETY: as above.
    unsafe { SendMessageW(edit, WM_SETTEXT, None, Some(LPARAM(text.as_ptr() as isize))) };
    press(edit, VK_ESCAPE.0);
    wait_for("the bar to close after Escape", || {
        windows_of(BAR_CLASS).is_empty().then_some(())
    });

    // Enter on an empty bar closes it and sends nothing.
    let edit = open_bar();
    press(edit, VK_RETURN.0);
    wait_for("the empty bar to close", || {
        windows_of(BAR_CLASS).is_empty().then_some(())
    });
    assert!(
        entered.try_recv().is_err(),
        "only the entered line was sent"
    );
}

#[test]
#[ignore = "registers the system-wide hotkey Ctrl+Alt+Shift+Space and takes the keyboard"]
fn the_hotkey_opens_and_closes_the_bar() {
    let _desktop = desktop();
    let (lines, _entered) = mpsc::channel();
    let overlay = Overlay::start(Options {
        bar: Some(Bar {
            lines,
            hotkey: true,
        }),
        ..Options::default()
    })
    .expect("the overlay starts");
    assert!(
        overlay.capabilities().bar_hotkey,
        "Ctrl+Alt+Shift+Space is held by another program"
    );
    let host = windows_of(HOST_CLASS)[0];
    // What the system posts when the keys go down (the hotkey's id is 1).
    // The keys themselves are not pressed.
    let hotkey = || {
        // SAFETY: a plain message with no pointers.
        unsafe { PostMessageW(Some(host), WM_HOTKEY, WPARAM(1), LPARAM(0)) }
            .expect("a posted hotkey");
    };
    hotkey();
    wait_for("the bar to open", || {
        windows_of(BAR_CLASS)
            .into_iter()
            .find(|hwnd| is_visible(*hwnd))
    });
    hotkey();
    wait_for("the bar to close", || {
        windows_of(BAR_CLASS).is_empty().then_some(())
    });
}
