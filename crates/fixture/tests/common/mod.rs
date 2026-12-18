//! Helpers shared by the fixture's tests: start the fixture, read its ready
//! line, and talk to its controls with window messages.
#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDlgItem, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG,
    WM_GETTEXT, WM_GETTEXTLENGTH,
};

pub const EXE: &str = env!("CARGO_BIN_EXE_deskhawk-fixture");

/// A running fixture. Dropping it stops the process this test started.
pub struct Fixture {
    pub child: Child,
    pub hwnd: HWND,
}

impl Fixture {
    pub fn start(args: &[&str]) -> Fixture {
        let mut child = Command::new(EXE)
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
        let (hwnd, pid) = parse_ready(&line).unwrap_or_else(|| {
            let _ = child.kill();
            panic!("bad ready line: {line:?}")
        });
        assert_eq!(
            pid,
            child.id(),
            "the ready line names the fixture's own pid"
        );
        Fixture {
            child,
            hwnd: HWND(hwnd as *mut core::ffi::c_void),
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn ctl(&self, id: i32) -> HWND {
        // SAFETY: GetDlgItem takes any handle and id and reports failure.
        unsafe { GetDlgItem(Some(self.hwnd), id) }.unwrap_or_else(|e| panic!("control {id}: {e}"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `ready hwnd=<n> pid=<n>`
pub fn parse_ready(line: &str) -> Option<(usize, u32)> {
    let mut parts = line.trim_end().split(' ');
    if parts.next()? != "ready" {
        return None;
    }
    let hwnd = parts.next()?.strip_prefix("hwnd=")?.parse().ok()?;
    let pid = parts.next()?.strip_prefix("pid=")?.parse().ok()?;
    parts.next().is_none().then_some((hwnd, pid))
}

/// Send a message with a deadline, so a stuck fixture fails the test instead
/// of hanging it.
pub fn send(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    let mut result = 0usize;
    // SAFETY: `result` outlives the call; pointers in `lparam` are the caller's to keep valid.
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

pub fn text_of(hwnd: HWND) -> String {
    let len = send(hwnd, WM_GETTEXTLENGTH, 0, 0).max(0) as usize;
    let mut buf = vec![0u16; len + 1];
    let n = send(hwnd, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize).max(0) as usize;
    String::from_utf16_lossy(&buf[..n.min(len)])
}

pub fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: the buffer is a valid slice for the call to fill.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn enabled(hwnd: HWND) -> bool {
    // SAFETY: plain query on a window handle.
    unsafe { IsWindowEnabled(hwnd) }.as_bool()
}

pub fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` outlives the call.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

pub fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
