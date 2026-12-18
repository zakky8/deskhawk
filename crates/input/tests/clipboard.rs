//! The clipboard functions, tried on a clipboard that is not the person's.
//!
//! Every window station has its own clipboard. This test first moves its
//! process off the interactive station (`WinSta0`, where the person's
//! clipboard lives) to the non-interactive one the system keeps for the logon
//! session, so the person's clipboard is never read or changed. This file
//! holds one test on purpose: the move affects the whole test process.
#![cfg(windows)]

use deskhawk_input as input;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, CreateWindowStationW, GetProcessWindowStation, GetUserObjectInformationW,
    SetProcessWindowStation, SetThreadDesktop, DESKTOP_CONTROL_FLAGS, UOI_NAME,
};

const GENERIC_ALL: u32 = 0x1000_0000;

/// Move this process to the logon session's non-interactive window station
/// and this thread to a desktop on it. Returns the station's name.
fn leave_the_interactive_station() -> windows::core::Result<String> {
    // SAFETY: plain calls; a null name asks for the session's non-interactive
    // station. The handles live until the process ends. The name buffer
    // outlives the call that fills it.
    unsafe {
        let station = CreateWindowStationW(PCWSTR::null(), 0, GENERIC_ALL, None)?;
        SetProcessWindowStation(station)?;
        let desktop = CreateDesktopW(
            w!("deskhawk-test"),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            GENERIC_ALL,
            None,
        )?;
        SetThreadDesktop(desktop)?;

        let current = GetProcessWindowStation()?;
        let mut name = [0u16; 128];
        let mut bytes = 0u32;
        GetUserObjectInformationW(
            HANDLE(current.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            std::mem::size_of_val(&name) as u32,
            Some(&mut bytes),
        )?;
        let len = name.iter().position(|&u| u == 0).unwrap_or(name.len());
        Ok(String::from_utf16_lossy(&name[..len]))
    }
}

#[test]
fn clipboard_text_round_trips_away_from_the_persons_clipboard() {
    let station = match leave_the_interactive_station() {
        Ok(name) => name,
        Err(e) => {
            println!("skipped: could not leave the interactive window station ({e})");
            return;
        }
    };
    if station.is_empty() || station.eq_ignore_ascii_case("WinSta0") {
        println!("skipped: still on the interactive window station; the person's clipboard is left alone");
        return;
    }

    for text in ["plain", "héllo 😀", "two\r\nlines", "tab\tand\nnewline", ""] {
        input::set_clipboard_text(text).unwrap_or_else(|e| panic!("set {text:?}: {e}"));
        assert_eq!(input::clipboard_text().unwrap(), text);
    }

    let long: String = "0123456789abcdef".repeat(8192);
    input::set_clipboard_text(&long).unwrap();
    assert_eq!(input::clipboard_text().unwrap(), long);

    // A NUL is refused and the clipboard keeps what it had.
    assert_eq!(
        input::set_clipboard_text("a\0b").unwrap_err().code,
        input::ErrorCode::Invalid
    );
    assert_eq!(input::clipboard_text().unwrap(), long);

    // Leave this station's clipboard as good as empty.
    input::set_clipboard_text("").unwrap();
    assert_eq!(input::clipboard_text().unwrap(), "");

    // Not covered here: reading a clipboard that holds something other than
    // text, and another program holding the clipboard open while we try (two
    // threads of one process may both open it, so that needs a second process
    // on this station).
}
