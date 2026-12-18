//! Checks the fixture window's controls and their behaviour.
//!
//! No real mouse or keyboard input is sent and the window never takes the
//! focus: the controls are read and driven with window messages. A click is
//! the `WM_COMMAND` a button sends its parent, which does not depend on the
//! window being active (`BM_CLICK` does). The tests that open the window are
//! `#[ignore]` so a plain `cargo test` shows nothing on screen. Run them with
//!
//! ```text
//! cargo test -p deskhawk-fixture -- --ignored --test-threads=1
//! ```
#![cfg(windows)]

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::*;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClientRect, GetDlgCtrlID, GetForegroundWindow, GetWindowLongW,
    GetWindowRect, IsWindow, IsWindowVisible, PostMessageW, BM_GETCHECK, BM_SETCHECK, BN_CLICKED,
    ES_PASSWORD, GWL_STYLE, LB_GETCOUNT, LB_GETCURSEL, LB_GETTEXT, LB_SETCURSEL, WM_COMMAND,
    WM_GETTEXTLENGTH, WM_SETTEXT,
};

/// What a button sends its parent when it is clicked.
fn click(fx: &Fixture, id: i32) {
    let wparam = (id as usize & 0xFFFF) | ((BN_CLICKED as usize) << 16);
    send(fx.hwnd, WM_COMMAND, wparam, fx.ctl(id).0 as isize);
}

/// What an auto checkbox does on a click: flip, then tell the parent.
fn click_checkbox(fx: &Fixture, id: i32) {
    let now = send(fx.ctl(id), BM_GETCHECK, 0, 0);
    send(fx.ctl(id), BM_SETCHECK, if now == 1 { 0 } else { 1 }, 0);
    click(fx, id);
}

#[test]
fn ready_line_parses() {
    assert_eq!(
        parse_ready("ready hwnd=4917276 pid=7144\r\n"),
        Some((4917276, 7144))
    );
    assert_eq!(parse_ready("ready hwnd=x pid=1"), None);
    assert_eq!(parse_ready("ready hwnd=1 pid=2 extra"), None);
}

#[test]
fn bad_arguments_exit_with_2_and_print_nothing_on_stdout() {
    for args in [&["--nope"][..], &["--x"][..], &["--timeout-s", "soon"][..]] {
        let out = Command::new(EXE)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("run the fixture");
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

#[test]
#[ignore = "opens the fixture window"]
fn exits_with_code_0_after_the_timeout() {
    let start = Instant::now();
    let out = Command::new(EXE)
        .args(["--timeout-s", "1"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .expect("run the fixture");
    let took = start.elapsed();
    assert_eq!(out.status.code(), Some(0));
    assert!(parse_ready(&String::from_utf8_lossy(&out.stdout)).is_some());
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_secs(4),
        "took {took:?}"
    );
}

#[test]
#[ignore = "opens the fixture window; its message box may take the foreground"]
fn window_and_controls_match_the_plan() {
    // SAFETY: plain query.
    let front_before = unsafe { GetForegroundWindow() };
    let fx = Fixture::start(&["--timeout-s", "30", "--x", "260", "--y", "230"]);
    // SAFETY: plain query.
    let front_after = unsafe { GetForegroundWindow() };
    assert_ne!(
        front_after, fx.hwnd,
        "the fixture took the foreground without --activate"
    );
    // The person may switch windows at any moment, so this is reported, not asserted.
    eprintln!(
        "foreground window unchanged by the fixture: {}",
        front_before == front_after
    );

    // The window itself.
    // SAFETY: plain queries on a window handle.
    unsafe {
        assert!(IsWindow(Some(fx.hwnd)).as_bool());
        assert!(IsWindowVisible(fx.hwnd).as_bool());
    }
    assert_eq!(class_of(fx.hwnd), "DeskHawkFixture");
    assert_eq!(text_of(fx.hwnd), "DeskHawk Fixture");
    let (mut client, mut frame) = (RECT::default(), RECT::default());
    // SAFETY: both RECTs outlive the calls.
    let dpi = unsafe {
        GetClientRect(fx.hwnd, &mut client).expect("client rect");
        GetWindowRect(fx.hwnd, &mut frame).expect("window rect");
        GetDpiForWindow(fx.hwnd)
    };
    eprintln!(
        "fixture dpi={dpi} client={}x{} at {},{}",
        client.right, client.bottom, frame.left, frame.top
    );
    // This test process is not DPI aware, so the system reports sizes to it in
    // 96-DPI units: the client area reads 460x400 at every scaling.
    assert_eq!((client.right, client.bottom), (460, 400));
    if dpi == 96 {
        assert_eq!((frame.left, frame.top), (260, 230));
    }

    // Start state.
    let expected = [
        (101, "Button", "Add"),
        (102, "Static", "Count: 0"),
        (103, "Edit", ""),
        (104, "Button", "Enable extra"),
        (105, "Button", "Extra"),
        (106, "Static", "Extra: idle"),
        (107, "ListBox", ""),
        (109, "Button", "Open dialog"),
    ];
    for (id, class, text) in expected {
        let c = fx.ctl(id);
        assert!(class_of(c).eq_ignore_ascii_case(class), "class of {id}");
        assert_eq!(text_of(c), text, "text of {id}");
    }
    assert!(!enabled(fx.ctl(105)), "Extra starts disabled");
    assert_eq!(
        send(fx.ctl(104), BM_GETCHECK, 0, 0),
        0,
        "checkbox starts unchecked"
    );

    let list = fx.ctl(107);
    assert_eq!(send(list, LB_GETCOUNT, 0, 0), 3);
    assert_eq!(
        send(list, LB_GETCURSEL, 0, 0) as i32,
        -1,
        "nothing selected at start"
    );
    for (i, name) in ["Alpha", "Beta", "Gamma"].iter().enumerate() {
        let mut buf = [0u16; 32];
        let n = send(list, LB_GETTEXT, i, buf.as_mut_ptr() as isize).max(0) as usize;
        assert_eq!(String::from_utf16_lossy(&buf[..n]), *name);
    }

    let secret = fx.ctl(108);
    assert!(class_of(secret).eq_ignore_ascii_case("Edit"));
    // SAFETY: plain query on a window handle.
    let style = unsafe { GetWindowLongW(secret, GWL_STYLE) } as u32;
    assert!(style & ES_PASSWORD as u32 != 0, "108 is a password edit");
    assert_eq!(
        send(secret, WM_GETTEXTLENGTH, 0, 0),
        "s3cret-value".len() as isize
    );

    // The labels sit directly before their edits.
    for (label, edit) in [("Name:", 103), ("Secret:", 108)] {
        let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let l = unsafe { FindWindowExW(Some(fx.hwnd), None, w!("Static"), PCWSTR(wide.as_ptr())) }
            .unwrap_or_else(|e| panic!("label {label}: {e}"));
        // SAFETY: a null class and title match any window.
        let next = unsafe { FindWindowExW(Some(fx.hwnd), Some(l), PCWSTR::null(), PCWSTR::null()) }
            .expect("window after label");
        assert_eq!(next, fx.ctl(edit), "{label} is followed by {edit}");
    }

    // Add counts.
    click(&fx, 101);
    assert_eq!(text_of(fx.ctl(102)), "Count: 1");
    click(&fx, 101);
    assert_eq!(text_of(fx.ctl(102)), "Count: 2");

    // The checkbox enables Extra; Extra sets its text; unchecking disables it again.
    click_checkbox(&fx, 104);
    assert!(enabled(fx.ctl(105)), "checked: Extra is enabled");
    assert_eq!(text_of(fx.ctl(106)), "Extra: idle");
    click(&fx, 105);
    assert_eq!(text_of(fx.ctl(106)), "Extra: clicked");
    click_checkbox(&fx, 104);
    assert!(!enabled(fx.ctl(105)), "unchecked: Extra is disabled again");

    // The edit and the list take values.
    let hello: Vec<u16> = "héllo 😀"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    send(fx.ctl(103), WM_SETTEXT, 0, hello.as_ptr() as isize);
    assert_eq!(text_of(fx.ctl(103)), "héllo 😀");
    send(list, LB_SETCURSEL, 1, 0);
    assert_eq!(send(list, LB_GETCURSEL, 0, 0), 1);

    // Open dialog shows a modal message box owned by the fixture. The click is
    // posted because the fixture answers it only when the box closes.
    let wparam = (109usize) | ((BN_CLICKED as usize) << 16);
    // SAFETY: no pointers travel in the message; the handle is passed as a number.
    unsafe {
        PostMessageW(
            Some(fx.hwnd),
            WM_COMMAND,
            WPARAM(wparam),
            LPARAM(fx.ctl(109).0 as isize),
        )
    }
    .expect("post the click");
    let dialog = wait_for_dialog(&fx);
    assert!(!enabled(fx.hwnd), "the box is modal: its owner is disabled");
    // SAFETY: static NUL-terminated strings; the parent is the dialog found above.
    let (message, ok) = unsafe {
        (
            FindWindowExW(
                Some(dialog),
                None,
                w!("Static"),
                w!("Hello from the fixture"),
            ),
            FindWindowExW(Some(dialog), None, w!("Button"), w!("OK")),
        )
    };
    assert!(message.is_ok(), "the box shows its text");
    let ok = ok.expect("the box has an OK button");
    // What the OK button sends the box when it is clicked. The button's id is
    // asked for because a box with only OK gives it the id of Cancel.
    // SAFETY: plain query on a window handle.
    let ok_id = unsafe { GetDlgCtrlID(ok) } as usize & 0xFFFF;
    send(
        dialog,
        WM_COMMAND,
        ok_id | ((BN_CLICKED as usize) << 16),
        ok.0 as isize,
    );
    // SAFETY: plain query on a window handle.
    wait_until("the dialog to close", || {
        !unsafe { IsWindow(Some(dialog)) }.as_bool()
    });
    wait_until("the owner to be enabled again", || enabled(fx.hwnd));
    assert_eq!(
        text_of(fx.ctl(102)),
        "Count: 2",
        "the dialog changed nothing else"
    );
}

fn wait_for_dialog(fx: &Fixture) -> HWND {
    let mut dialog = HWND::default();
    wait_until("the dialog", || {
        // SAFETY: static NUL-terminated strings.
        match unsafe { FindWindowW(w!("#32770"), w!("Fixture Dialog")) } {
            Ok(d) if pid_of(d) == fx.pid() => {
                dialog = d;
                true
            }
            _ => false,
        }
    });
    dialog
}
