//! The box, made and never shown. It draws itself into pictures in memory for
//! people to look at, and gets messages in its own queue, no input, to see
//! that the buttons keep the rules in both looks.

use std::path::Path;

use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, GdiFlush, BITMAPINFO, BITMAPINFOHEADER,
    DIB_RGB_COLORS,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_UNAWARE};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsWindowVisible, PeekMessageW, PostMessageW, PM_REMOVE, PRF_CHILDREN,
    PRF_CLIENT, PRF_ERASEBKGND, PRF_NONCLIENT, WM_CHAR, WM_KEYUP, WM_PRINT, WM_SYSCHAR,
};

use super::*;

/// Only a button with the new look knows this message (`BCM_GETIDEALSIZE`).
const IDEAL_SIZE: u32 = 0x1601;

/// Is this button one with the new look?
fn is_new(button: HWND) -> bool {
    let mut size = [0i32; 2];
    let to = LPARAM((&raw mut size) as isize);
    // SAFETY: this thread's own window; the message fills in a size.
    unsafe { SendMessageW(button, IDEAL_SIZE, None, Some(to)) }.0 != 0
}

/// A hidden box with the look that is asked for.
fn hidden(title: &str, text: &str, new: bool) -> Shown {
    let look = new.then(|| Look::on().expect("the new look"));
    let shown = make(title, text, None, look)
        .expect("a box")
        .expect("room for the text");
    let no = live(|live| live.no).unwrap();
    assert_eq!(is_new(no), new);
    shown
}

/// The box as it opens, with the keyboard on No: width, height and RGB.
fn draw(title: &str, question: &str, new: bool) -> (u32, u32, Vec<u8>) {
    let text = format!("{question}\n\n{HOW}");
    let shown = hidden(title, &text, new);
    let (no, button) = live(|live| (live.no, live.button)).unwrap();
    let mut outer = RECT::default();
    // SAFETY: this thread's own window, device context and bitmap, which
    // live until the pixels are copied. The message for the focus goes to the
    // button's own procedure only: nothing takes the real keyboard focus,
    // which would bring the window forward.
    unsafe {
        let thick = WPARAM(BS_DEFPUSHBUTTON as usize);
        SendMessageW(no, BM_SETSTYLE, Some(thick), Some(LPARAM(0)));
        CallWindowProcW(button, no, WM_SETFOCUS, WPARAM(0), LPARAM(0));
        GetWindowRect(shown.0, &mut outer).unwrap();
        let (w, h) = (outer.right - outer.left, outer.bottom - outer.top);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // From the top down.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(dc, bitmap.into());
        let what = PRF_NONCLIENT | PRF_CLIENT | PRF_CHILDREN | PRF_ERASEBKGND;
        let (to, what) = (WPARAM(dc.0 as usize), LPARAM(what as isize));
        SendMessageW(shown.0, WM_PRINT, Some(to), Some(what));
        let _ = GdiFlush();
        let pixels = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), (w * h) as usize);
        let rgb = pixels.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        assert!(!IsWindowVisible(shown.0).as_bool(), "the box was shown");
        (w as u32, h as u32, rgb)
    }
}

/// What a program or the system can put into the queue of a button.
type Sent = (u32, usize);
const DOWN_UP: [Sent; 2] = [(WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)];
const TAB: [Sent; 2] = [(WM_KEYDOWN, 0x09), (WM_KEYUP, 0x09)];
const ENTER: [Sent; 3] = [(WM_KEYDOWN, 0x0D), (WM_CHAR, 0x0D), (WM_KEYUP, 0x0D)];
const SPACE: [Sent; 3] = [(WM_KEYDOWN, 0x20), (WM_CHAR, 0x20), (WM_KEYUP, 0x20)];

/// The answer of a hidden box after these messages to one of its buttons,
/// each group after a pause of so many milliseconds.
fn answer(new: bool, groups: &[(u64, Button, &[Sent])]) -> Option<bool> {
    let shown = hidden("test", "test", new);
    let (yes, no) = live(|live| (live.yes, live.no)).unwrap();
    // SAFETY: this thread's own windows and queue. A window that is off
    // cannot get the keyboard, and neither can its buttons, so nothing here
    // changes what is in front on the screen.
    unsafe {
        let _ = EnableWindow(shown.0, false);
        for (pause, button, sent) in groups {
            std::thread::sleep(Duration::from_millis(*pause));
            let to = if *button == Button::Yes { yes } else { no };
            for (message, wparam) in *sent {
                let inside = LPARAM(10 << 16 | 10);
                PostMessageW(Some(to), *message, WPARAM(*wparam), inside).unwrap();
            }
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        assert!(!IsWindowVisible(shown.0).as_bool(), "the box was shown");
    }
    live(|live| live.answer).flatten()
}

/// Every rule that a button could break, on real buttons.
fn the_rules_hold(new: bool) {
    use Button::{No, Yes};
    let after = |groups: &[(u64, Button, &[Sent])]| {
        let groups: Vec<_> = groups.to_vec();
        // Each box has a thread of its own, as in the program.
        std::thread::scope(|s| s.spawn(move || answer(new, &groups)).join().unwrap())
    };
    // In the first second neither a click nor a program says Yes.
    assert_eq!(after(&[(0, Yes, &DOWN_UP)]), None);
    assert_eq!(after(&[(0, Yes, &[(BM_CLICK, 0)])]), None);
    // Later both do.
    assert_eq!(after(&[(1200, Yes, &DOWN_UP)]), Some(true));
    assert_eq!(after(&[(1200, Yes, &[(BM_CLICK, 0)])]), Some(true));
    // A click after a click too early has to wait again.
    assert_eq!(after(&[(700, Yes, &DOWN_UP), (700, Yes, &DOWN_UP)]), None);
    // No counts at once.
    assert_eq!(after(&[(0, No, &DOWN_UP)]), Some(false));
    // No letter is a shortcut, alone or with Alt, on either button.
    for button in [Yes, No] {
        for letter in *b"YNJOS" {
            let letter = usize::from(letter);
            let keys = [
                (WM_KEYDOWN, letter),
                (WM_CHAR, letter),
                (WM_KEYUP, letter),
                (WM_SYSKEYDOWN, letter),
                (WM_SYSCHAR, letter),
            ];
            assert_eq!(after(&[(1200, button, &keys)]), None, "{letter}");
        }
        // Enter and Space say what the question says, which is on No, and
        // not what the button is that they reach.
        assert_eq!(after(&[(1200, button, &ENTER)]), Some(false));
        assert_eq!(after(&[(1200, button, &SPACE)]), Some(false));
        // Tab and Enter need a pause before each.
        let quick = [(1200, button, &TAB[..]), (0, button, &ENTER[..])];
        assert_eq!(after(&quick), Some(false));
        let slow = [(1200, button, &TAB[..]), (1200, button, &ENTER[..])];
        assert_eq!(after(&slow), Some(true));
    }
}

/// Measured with the font of the box at each scale. No window is made.
#[test]
fn the_longest_question_about_the_limit_fits_the_screens_it_must_fit() {
    let mut most = 0;
    for (dpi, room) in [(96, (1366, 720)), (120, (1920, 1020)), (144, (1920, 1008))] {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure says its size and outlives the call.
        let font = unsafe {
            let to = Some((&raw mut metrics).cast());
            let (what, size) = (SPI_GETNONCLIENTMETRICS.0, metrics.cbSize);
            SystemParametersInfoForDpi(what, size, to, 0, dpi).unwrap();
            CreateFontIndirectW(&metrics.lfMessageFont)
        };
        for question in crate::limit::tests::longest_questions() {
            let text = format!("{question}\n\n{HOW}");
            let height = |width| height_of(HWND::default(), font, &text, width);
            let at = layout(dpi, room, &height);
            let at = at.unwrap_or_else(|| panic!("no room at {dpi} dpi: {text}"));
            most = most.max(at.size.1 * 100 / room.1);
        }
        // SAFETY: this test's own font, used no more.
        let _ = unsafe { DeleteObject(font.into()) };
    }
    // The bound is not far lower than it has to be.
    assert!(most >= 75, "{most}% of the height");
}

#[test]
#[ignore = "writes pictures of the box into target/qbox-pictures-2; shows nothing"]
fn pictures_of_the_box_that_is_never_shown() {
    use crate::limit::{widen_question, Allowed, Wanted};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/qbox-pictures-2");
    std::fs::create_dir_all(&dir).unwrap();
    let apps = |names: &[String]| names.iter().cloned().collect();
    let now = Allowed::Apps(apps(&["notepad".into()]));
    let few = Wanted::Apps(apps(&["notepad".into(), "calculatorapp".into()]));
    // As long as a question about the limit gets.
    let many: Vec<String> = (0..10).map(|n| format!("{n}{}", "w".repeat(63))).collect();
    let stop = crate::state::StopRecord {
        time: "2026-12-23T10:00:00Z".into(),
        reason: "stop key".into(),
    };
    let wait = crate::clipboard::Waits::default().answer;
    for (name, title, question) in [
        (
            "limit",
            crate::limit::QUESTION_TITLE,
            widen_question(&now, &few),
        ),
        (
            "limit-longest",
            crate::limit::QUESTION_TITLE,
            widen_question(&now, &Wanted::Apps(apps(&many))),
        ),
        (
            "clipboard",
            crate::clipboard::QUESTION_TITLE,
            crate::clipboard::question(true, wait),
        ),
        (
            "resume",
            crate::cli::RESUME_TITLE,
            crate::state::resume_question(&stop),
        ),
    ] {
        // The monitor's own scale, and 100% for a program that knows no other.
        for (scale, aware) in [
            ("monitor", DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2),
            ("100", DPI_AWARENESS_CONTEXT_UNAWARE),
        ] {
            let aware = aware.0 as usize;
            let mut both = Vec::new();
            for new in [true, false] {
                let question = question.clone();
                // Each box has a thread of its own, as in the program.
                let drawn = std::thread::spawn(move || {
                    let aware = DPI_AWARENESS_CONTEXT(aware as *mut _);
                    // SAFETY: a plain call for this thread.
                    unsafe { SetThreadDpiAwarenessContext(aware) };
                    draw(title, &question, new)
                });
                both.push(drawn.join().unwrap());
            }
            assert!(both[0] != both[1], "the look changes nothing");
            let (w, h, rgb) = &both[0];
            println!("{name}-{scale}: {w}x{h}");
            let file = dir.join(format!("{name}-{scale}.png"));
            std::fs::write(file, crate::fake::png_rgb(*w, *h, rgb)).unwrap();
        }
    }
    // Where the look cannot be had there is none, and that is no error.
    assert!(Look::from("C:\\no such folder\\none.manifest").is_none());
    the_rules_hold(true);
    the_rules_hold(false);
}
