//! Helpers shared by the integration tests and the measurements: start the
//! fixture window, find its controls, and press its button with the
//! button's own message. No mouse or keyboard input is sent, and nothing but
//! the fixture is ever captured.
#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use deskhawk_core::Rect;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetDlgItem, GetWindowRect, PostMessageW, SetWindowPos, WindowFromPoint,
    BN_CLICKED, GA_ROOT, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WM_COMMAND,
};

pub const ID_ADD: i32 = 101;
pub const ID_COUNT: i32 = 102;
pub const ID_LIST: i32 = 107;

/// The fixture is built by the repository's workspace, not by this crate.
pub fn fixture_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("debug")
        .join("deskhawk-fixture.exe")
}

/// A running fixture. Dropping it stops the process this run started.
pub struct Fixture {
    child: Child,
    pub hwnd: u64,
}

impl Fixture {
    /// Start the fixture without giving it the focus, where it places
    /// itself: the bottom-right corner of the screen, away from the
    /// person's pointer. It closes by itself after a minute if a test dies
    /// before stopping it.
    pub fn start() -> Fixture {
        Self::spawn(&["--timeout-s".to_string(), "60".to_string()])
    }

    pub fn start_at(x: i32, y: i32) -> Fixture {
        Self::start_for(x, y, 60)
    }

    /// Start the fixture at a place on screen; it closes by itself after
    /// `timeout_s` seconds whatever happens to this process.
    pub fn start_for(x: i32, y: i32, timeout_s: u32) -> Fixture {
        Self::spawn(&[
            "--timeout-s".to_string(),
            timeout_s.to_string(),
            "--x".to_string(),
            x.to_string(),
            "--y".to_string(),
            y.to_string(),
        ])
    }

    fn spawn(args: &[String]) -> Fixture {
        // This thread reads window rectangles in physical pixels from here on.
        // SAFETY: the call takes a constant and changes this thread only.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let exe = fixture_exe();
        assert!(
            exe.exists(),
            "{} is missing: run `cargo build -p deskhawk-fixture` in the repository root first",
            exe.display()
        );
        let mut child = Command::new(&exe)
            .args(args)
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
        let hwnd = line
            .trim_end()
            .split(' ')
            .find_map(|part| part.strip_prefix("hwnd="))
            .and_then(|n| n.parse::<u64>().ok());
        let Some(hwnd) = hwnd else {
            let _ = child.kill();
            panic!("bad ready line: {line:?}");
        };
        Fixture { child, hwnd }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    fn window(&self) -> HWND {
        HWND(self.hwnd as usize as *mut core::ffi::c_void)
    }

    pub fn control_handle(&self, id: i32) -> HWND {
        // SAFETY: a plain lookup in a window of the fixture this run started.
        unsafe { GetDlgItem(Some(self.window()), id) }
            .unwrap_or_else(|e| panic!("control {id}: {e}"))
    }

    /// The screen rectangle of one control, in physical pixels.
    pub fn control(&self, id: i32) -> Rect {
        let mut rc = RECT::default();
        // SAFETY: `rc` is a valid RECT for the call to fill.
        unsafe { GetWindowRect(self.control_handle(id), &mut rc) }.expect("control rectangle");
        Rect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
    }

    /// The window as the compositor draws it, in physical pixels.
    pub fn bounds(&self) -> Rect {
        let mut rc = RECT::default();
        // SAFETY: `rc` is a RECT, which is what this attribute writes, with its size.
        unsafe {
            DwmGetWindowAttribute(
                self.window(),
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rc as *mut RECT as *mut core::ffi::c_void,
                std::mem::size_of::<RECT>() as u32,
            )
        }
        .expect("frame bounds");
        Rect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
    }

    /// Make the fixture's window larger or smaller by a number of pixels,
    /// without giving it the focus or changing which window is in front.
    pub fn grow(&self, dw: i32, dh: i32) {
        let mut rc = RECT::default();
        // SAFETY: `rc` is a valid RECT for the call to fill.
        unsafe { GetWindowRect(self.window(), &mut rc) }.expect("window rectangle");
        // SAFETY: a size change of a window of the fixture this run started.
        unsafe {
            SetWindowPos(
                self.window(),
                None,
                0,
                0,
                rc.right - rc.left + dw,
                rc.bottom - rc.top + dh,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .expect("resize the fixture");
    }

    /// Move the fixture's window by a number of pixels, in the same way.
    pub fn shift(&self, dx: i32, dy: i32) {
        let mut rc = RECT::default();
        // SAFETY: `rc` is a valid RECT for the call to fill.
        unsafe { GetWindowRect(self.window(), &mut rc) }.expect("window rectangle");
        // SAFETY: a move of a window of the fixture this run started.
        unsafe {
            SetWindowPos(
                self.window(),
                None,
                rc.left + dx,
                rc.top + dy,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .expect("move the fixture");
    }

    /// Tell the fixture its Add button was clicked, the way the button
    /// itself would: a posted `WM_COMMAND`. No input is sent.
    pub fn press_add(&self) {
        let wparam = (ID_ADD as usize & 0xFFFF) | ((BN_CLICKED as usize) << 16);
        // SAFETY: a posted message to a window of the fixture this run started.
        unsafe {
            PostMessageW(
                Some(self.window()),
                WM_COMMAND,
                WPARAM(wparam),
                LPARAM(self.control_handle(ID_ADD).0 as isize),
            )
        }
        .expect("post to the fixture");
    }

    /// True when the fixture is what the screen shows all over `rect` (checked
    /// every few pixels), so a screen grab of it holds the fixture only.
    pub fn shows_at(&self, rect: Rect) -> bool {
        let xs = (rect.x..rect.x + rect.w)
            .step_by(6)
            .chain([rect.x + rect.w - 1]);
        let ys: Vec<i32> = (rect.y..rect.y + rect.h)
            .step_by(6)
            .chain([rect.y + rect.h - 1])
            .collect();
        xs.flat_map(|x| ys.iter().map(move |&y| (x, y)))
            .all(|(x, y)| {
                // SAFETY: plain queries about what window is at a point.
                let top = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
                top == self.window()
            })
    }

    /// Close the fixture now, as if its window had been closed.
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop();
    }
}
