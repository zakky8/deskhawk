//! The menu bar of the fixture window, there only with `--menu`. With it the
//! window can also be sized and maximized, which it cannot be without.
//!
//! | item                    | what it does                                    |
//! |-------------------------|-------------------------------------------------|
//! | `File > Add one`        | the same as button 101: adds one to the counter |
//! | `File > Ask`            | the same as button 109: opens the modal box     |
//! | `File > Leave` (Ctrl+W) | closes the window; only the shortcut tells so   |
//! | `File > Exit`           | closes the window                               |
//! | `File > Put away`       | closes the window; only its id tells so         |
//! | `View > Status bar`     | its check mark goes on and off, off at start    |
//! | `View > Locked`         | disabled                                        |
//! | `View > Zoom > Larger`  | sets static 106 to `Extra: larger`              |
//! | `View > Zoom > More > Largest` | sets static 106 to `Extra: largest`      |
//!
//! UI Automation calls `Put away` "Close": it knows that number by itself.
//! Ctrl+W is only written behind the name, and no key does it.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuItem, CreateMenu, CreatePopupMenu, DestroyWindow, GetDlgItem, GetMenu,
    GetMenuState, GetWindowLongPtrW, SendMessageW, SetMenu, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, GWL_STYLE, HMENU, MF_BYCOMMAND, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_STRING,
    MF_UNCHECKED, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    WM_COMMAND, WS_MAXIMIZEBOX, WS_THICKFRAME,
};

// Command ids, above those of the controls.
const ADD: i32 = 301;
const ASK: i32 = 302;
const LEAVE: i32 = 303;
const EXIT: i32 = 304;
/// The number of the command Close of every window menu (`SC_CLOSE`).
const PUT_AWAY: i32 = 0xF060;
const STATUS_BAR: i32 = 305;
const LOCKED: i32 = 306;
const LARGER: i32 = 307;
const LARGEST: i32 = 308;

// The controls of the window that the items use.
const BUTTON_ADD: i32 = 101;
const BUTTON_DIALOG: i32 = 109;
const EXTRA_STATE: i32 = 106;

enum Entry {
    Item(i32, PCWSTR),
    Disabled(i32, PCWSTR),
    Menu(PCWSTR, &'static [Entry]),
}

const BAR: &[Entry] = &[
    Entry::Menu(
        w!("&File"),
        &[
            Entry::Item(ADD, w!("&Add one")),
            Entry::Item(ASK, w!("As&k")),
            Entry::Item(LEAVE, w!("&Leave\tCtrl+W")),
            Entry::Item(EXIT, w!("E&xit")),
            Entry::Item(PUT_AWAY, w!("&Put away")),
        ],
    ),
    Entry::Menu(
        w!("&View"),
        &[
            Entry::Item(STATUS_BAR, w!("&Status bar")),
            Entry::Disabled(LOCKED, w!("Loc&ked")),
            Entry::Menu(
                w!("&Zoom"),
                &[
                    Entry::Item(LARGER, w!("&Larger")),
                    Entry::Menu(w!("&More"), &[Entry::Item(LARGEST, w!("Lar&gest"))]),
                ],
            ),
        ],
    ),
];

fn fill(menu: HMENU, entries: &[Entry]) -> windows::core::Result<()> {
    for entry in entries {
        // SAFETY: a live menu of this process and static NUL-terminated
        // names. A menu that was added belongs to the one it is in.
        unsafe {
            match *entry {
                Entry::Item(id, name) => AppendMenuW(menu, MF_STRING, id as usize, name)?,
                Entry::Disabled(id, name) => {
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, id as usize, name)?
                }
                Entry::Menu(name, inside) => {
                    let below = CreatePopupMenu()?;
                    fill(below, inside)?;
                    AppendMenuW(menu, MF_POPUP, below.0 as usize, name)?
                }
            }
        }
    }
    Ok(())
}

/// Give the window its menu bar, borders to size it by and the box that
/// maximizes it.
pub fn attach(hwnd: HWND) -> Result<(), String> {
    // SAFETY: plain calls on our own window from its own thread. The menu
    // belongs to the window from `SetMenu` on and goes with it.
    let done = unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let more = (WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0) as isize;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style | more);
        CreateMenu().and_then(|bar| {
            fill(bar, BAR)?;
            SetMenu(hwnd, Some(bar))?;
            let same = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            SetWindowPos(hwnd, None, 0, 0, 0, 0, same | SWP_FRAMECHANGED)
        })
    };
    done.map_err(|e| format!("could not make the menu bar: {e}"))
}

/// An item of the menu bar was chosen. False when this id is none of them.
pub fn chosen(hwnd: HWND, id: i32) -> bool {
    match id {
        ADD => click(hwnd, BUTTON_ADD),
        ASK => click(hwnd, BUTTON_DIALOG),
        LEAVE | EXIT | PUT_AWAY => {
            // SAFETY: destroying our own window from its own thread.
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        STATUS_BAR => flip(hwnd, STATUS_BAR),
        LARGER => tell(hwnd, w!("Extra: larger")),
        LARGEST => tell(hwnd, w!("Extra: largest")),
        _ => return false,
    }
    true
}

/// What a click on one of the window's buttons does.
fn click(hwnd: HWND, button: i32) {
    // SAFETY: a message to our own window with the handle of its own button.
    unsafe {
        if let Ok(from) = GetDlgItem(Some(hwnd), button) {
            let from = LPARAM(from.0 as isize);
            SendMessageW(hwnd, WM_COMMAND, Some(WPARAM(button as usize)), Some(from));
        }
    }
}

fn flip(hwnd: HWND, id: i32) {
    // SAFETY: plain calls on the menu of our own window.
    unsafe {
        let menu = GetMenu(hwnd);
        let is = GetMenuState(menu, id as u32, MF_BYCOMMAND);
        let to = if is & MF_CHECKED.0 == 0 {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
        CheckMenuItem(menu, id as u32, (MF_BYCOMMAND | to).0);
    }
}

fn tell(hwnd: HWND, text: PCWSTR) {
    // SAFETY: a static NUL-terminated text for a control of our own window.
    unsafe {
        if let Ok(label) = GetDlgItem(Some(hwnd), EXTRA_STATE) {
            let _ = SetWindowTextW(label, text);
        }
    }
}
