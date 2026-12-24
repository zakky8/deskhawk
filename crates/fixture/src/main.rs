//! The test fixture window: a plain Win32 window with standard child
//! controls, so UI Automation sees them through the system's built-in support.
//!
//! Control ids, texts and behaviour are fixed. Tests in every crate rely on
//! them; do not change them.
//!
//! | id  | control                                                        |
//! |-----|----------------------------------------------------------------|
//! | 101 | button `Add`; each click adds one to the counter               |
//! | 102 | static `Count: N`                                              |
//! | 201 | static `Name:` (label of 103)                                  |
//! | 103 | single-line edit, empty at start                               |
//! | 104 | auto checkbox `Enable extra`, unchecked at start               |
//! | 105 | button `Extra`, enabled only while 104 is checked              |
//! | 106 | static `Extra: idle`, set to `Extra: clicked` by 105           |
//! | 107 | list box `Alpha`, `Beta`, `Gamma`; nothing selected at start   |
//! | 202 | static `Secret:` (label of 108)                                |
//! | 108 | password edit prefilled with `s3cret-value`                    |
//! | 109 | button `Open dialog`; opens the modal box `Fixture Dialog`     |
//!
//! Usage: `deskhawk-fixture [--x N] [--y N] [--activate] [--menu]
//! [--misplaced] [--delete] [--timeout-s N]`
//!
//! With `--menu` the window has a menu bar and can be sized (see `menu.rs`).
//!
//! With `--misplaced` the window also has a panel whose controls are not
//! where they say (see `misplaced.rs`).
//!
//! With `--delete` button 101 is called `Delete`. It still only counts.
//!
//! Without `--x` and `--y` the window opens in the bottom-right corner of the
//! main screen.
//!
//! After the window is shown the process prints one line to stdout:
//! `ready hwnd=<decimal handle> pid=<pid>`. It exits with code 0 when the
//! window is closed or after the timeout (default 120 s).

#[cfg(not(windows))]
fn main() {
    eprintln!("deskhawk-fixture: this program only runs on Windows");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    let args = match fixture::parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("deskhawk-fixture: {msg}");
            eprintln!("usage: deskhawk-fixture [--x N] [--y N] [--activate] [--menu] [--misplaced] [--delete] [--timeout-s N]");
            std::process::exit(2);
        }
    };
    match fixture::run(&args) {
        Ok(()) => std::process::exit(0),
        Err(msg) => {
            eprintln!("deskhawk-fixture: {msg}");
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
mod menu;
#[cfg(windows)]
mod misplaced;

#[cfg(windows)]
mod fixture {
    use std::io::Write;
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
    use std::time::Duration;

    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateFontW, DeleteObject, GetSysColorBrush, UpdateWindow, CLEARTYPE_QUALITY,
        CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, DEFAULT_CHARSET, FW_NORMAL, HFONT, HGDIOBJ,
        OUT_DEFAULT_PRECIS,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::HiDpi::{
        AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        EnableWindow, GetFocus, GetKeyState, SetFocus,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetDlgItem, GetForegroundWindow, GetMessageW, GetWindowRect, GetWindowThreadProcessId,
        IsChild, IsDialogMessageW, LoadCursorW, MessageBoxW, MoveWindow, PostQuitMessage,
        RegisterClassExW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos,
        SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage, BM_GETCHECK,
        BN_CLICKED, BS_AUTOCHECKBOX, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL,
        ES_PASSWORD, HMENU, HTMINBUTTON, IDC_ARROW, LBS_NOINTEGRALHEIGHT, LBS_NOTIFY, LB_ADDSTRING,
        MB_OK, MSG, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WA_INACTIVE,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_COMMAND, WM_DESTROY, WM_DPICHANGED,
        WM_KEYDOWN, WM_NCHITTEST, WM_SETFOCUS, WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_CAPTION,
        WS_CHILD, WS_CLIPCHILDREN, WS_DISABLED, WS_EX_CLIENTEDGE, WS_EX_CONTROLPARENT,
        WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
    };

    // Control ids. Tests rely on 101 to 109.
    const ID_ADD: i32 = 101;
    const ID_COUNT: i32 = 102;
    const ID_NAME: i32 = 103;
    const ID_ENABLE: i32 = 104;
    const ID_EXTRA: i32 = 105;
    const ID_EXTRA_STATE: i32 = 106;
    const ID_LIST: i32 = 107;
    const ID_SECRET: i32 = 108;
    const ID_DIALOG: i32 = 109;
    const ID_NAME_LABEL: i32 = 201;
    const ID_SECRET_LABEL: i32 = 202;

    const CLIENT_W: i32 = 460;
    const CLIENT_H: i32 = 400;
    const TIMER_EXIT: usize = 1;
    /// Longest timeout `SetTimer` takes, in seconds (just under 24.8 days).
    const MAX_TIMEOUT_S: u64 = 2_000_000;

    const MAIN_STYLE: WINDOW_STYLE = WINDOW_STYLE(
        WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0,
    );
    const MAIN_EX_STYLE: WINDOW_EX_STYLE = WS_EX_CONTROLPARENT;

    /// The counter behind `Count: N`.
    static COUNT: AtomicU32 = AtomicU32::new(0);
    /// The font the controls use now (an `HFONT`), 0 before the first layout.
    static FONT: AtomicIsize = AtomicIsize::new(0);
    /// The child that had the keyboard focus when the window was last active.
    static LAST_FOCUS: AtomicIsize = AtomicIsize::new(0);

    pub struct Args {
        pub x: Option<i32>,
        pub y: Option<i32>,
        pub activate: bool,
        pub menu: bool,
        pub misplaced: bool,
        pub delete: bool,
        pub timeout_s: u64,
    }

    pub fn parse_args(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
        let mut args = Args {
            x: None,
            y: None,
            activate: false,
            menu: false,
            misplaced: false,
            delete: false,
            timeout_s: 120,
        };
        while let Some(a) = it.next() {
            match a.as_str() {
                "--activate" => args.activate = true,
                "--menu" => args.menu = true,
                "--misplaced" => args.misplaced = true,
                "--delete" => args.delete = true,
                "--x" | "--y" | "--timeout-s" => {
                    let v = it.next().ok_or_else(|| format!("{a} needs a number"))?;
                    match a.as_str() {
                        "--x" => {
                            args.x = Some(v.parse().map_err(|_| format!("bad value for --x: {v}"))?)
                        }
                        "--y" => {
                            args.y = Some(v.parse().map_err(|_| format!("bad value for --y: {v}"))?)
                        }
                        _ => {
                            let s: u64 = v
                                .parse()
                                .map_err(|_| format!("bad value for --timeout-s: {v}"))?;
                            args.timeout_s = s.min(MAX_TIMEOUT_S);
                        }
                    }
                }
                other => return Err(format!("unknown argument: {other}")),
            }
        }
        Ok(args)
    }

    /// One child control. Positions and sizes are in pixels at 96 DPI and are
    /// scaled to the window's DPI by [`layout`].
    struct Ctl {
        id: i32,
        class: PCWSTR,
        text: PCWSTR,
        style: u32,
        ex_style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    }

    const BASE: u32 = WS_CHILD.0 | WS_VISIBLE.0;
    const TAB: u32 = BASE | WS_TABSTOP.0;

    /// Top to bottom. A label sits directly before its edit in this order, so
    /// the system's accessibility support names the edit after the label.
    const CONTROLS: &[Ctl] = &[
        Ctl {
            id: ID_ADD,
            class: w!("BUTTON"),
            text: w!("Add"),
            style: TAB | BS_PUSHBUTTON as u32,
            ex_style: 0,
            x: 16,
            y: 16,
            w: 100,
            h: 28,
        },
        Ctl {
            id: ID_COUNT,
            class: w!("STATIC"),
            text: w!("Count: 0"),
            style: BASE,
            ex_style: 0,
            x: 132,
            y: 22,
            w: 200,
            h: 20,
        },
        Ctl {
            id: ID_NAME_LABEL,
            class: w!("STATIC"),
            text: w!("Name:"),
            style: BASE,
            ex_style: 0,
            x: 16,
            y: 60,
            w: 60,
            h: 20,
        },
        Ctl {
            id: ID_NAME,
            class: w!("EDIT"),
            text: w!(""),
            style: TAB | ES_AUTOHSCROLL as u32,
            ex_style: WS_EX_CLIENTEDGE.0,
            x: 84,
            y: 56,
            w: 240,
            h: 24,
        },
        Ctl {
            id: ID_ENABLE,
            class: w!("BUTTON"),
            text: w!("Enable extra"),
            style: TAB | BS_AUTOCHECKBOX as u32,
            ex_style: 0,
            x: 16,
            y: 92,
            w: 160,
            h: 24,
        },
        Ctl {
            id: ID_EXTRA,
            class: w!("BUTTON"),
            text: w!("Extra"),
            style: TAB | WS_DISABLED.0 | BS_PUSHBUTTON as u32,
            ex_style: 0,
            x: 16,
            y: 124,
            w: 100,
            h: 28,
        },
        Ctl {
            id: ID_EXTRA_STATE,
            class: w!("STATIC"),
            text: w!("Extra: idle"),
            style: BASE,
            ex_style: 0,
            x: 132,
            y: 130,
            w: 200,
            h: 20,
        },
        Ctl {
            id: ID_LIST,
            class: w!("LISTBOX"),
            text: w!(""),
            style: TAB | WS_VSCROLL.0 | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
            ex_style: WS_EX_CLIENTEDGE.0,
            x: 16,
            y: 164,
            w: 240,
            h: 100,
        },
        Ctl {
            id: ID_SECRET_LABEL,
            class: w!("STATIC"),
            text: w!("Secret:"),
            style: BASE,
            ex_style: 0,
            x: 16,
            y: 280,
            w: 60,
            h: 20,
        },
        Ctl {
            id: ID_SECRET,
            class: w!("EDIT"),
            text: w!("s3cret-value"),
            style: TAB | (ES_AUTOHSCROLL | ES_PASSWORD) as u32,
            ex_style: WS_EX_CLIENTEDGE.0,
            x: 84,
            y: 276,
            w: 240,
            h: 24,
        },
        Ctl {
            id: ID_DIALOG,
            class: w!("BUTTON"),
            text: w!("Open dialog"),
            style: TAB | BS_PUSHBUTTON as u32,
            ex_style: 0,
            x: 16,
            y: 316,
            w: 120,
            h: 28,
        },
    ];

    const LIST_ITEMS: [PCWSTR; 3] = [w!("Alpha"), w!("Beta"), w!("Gamma")];

    fn scale(v: i32, dpi: u32) -> i32 {
        ((v as i64 * dpi as i64 + 48) / 96) as i32
    }

    fn child(hwnd: HWND, id: i32) -> Option<HWND> {
        // SAFETY: GetDlgItem takes any handle and id and reports failure.
        unsafe { GetDlgItem(Some(hwnd), id) }.ok()
    }

    fn set_text(hwnd: HWND, id: i32, text: &str) {
        let Some(c) = child(hwnd, id) else { return };
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        let _ = unsafe { SetWindowTextW(c, PCWSTR(wide.as_ptr())) };
    }

    fn dpi_of(hwnd: HWND) -> u32 {
        // SAFETY: GetDpiForWindow returns 0 for a bad handle.
        match unsafe { GetDpiForWindow(hwnd) } {
            0 => 96,
            d => d,
        }
    }

    /// Size the window for a 460x400 client area at `dpi`, keeping its position.
    fn size_window(hwnd: HWND, dpi: u32) {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: scale(CLIENT_W, dpi),
            bottom: scale(CLIENT_H, dpi),
        };
        // SAFETY: `rc` is a valid RECT for the call to adjust in place.
        if unsafe { AdjustWindowRectExForDpi(&mut rc, MAIN_STYLE, false, MAIN_EX_STYLE, dpi) }
            .is_err()
        {
            return;
        }
        // SAFETY: plain call on our own window; no pointers.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                rc.right - rc.left,
                rc.bottom - rc.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }

    /// Without `--x` and `--y` the window opens in the bottom-right corner
    /// of the main screen's work area, out of the way of whoever is using
    /// the PC.
    fn park(hwnd: HWND) {
        const MARGIN: i32 = 24;
        let (mut area, mut own) = (RECT::default(), RECT::default());
        // SAFETY: both RECTs are valid for the calls to fill; the window is ours.
        unsafe {
            let asked = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut area as *mut RECT as *mut core::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            if asked.is_err() || GetWindowRect(hwnd, &mut own).is_err() {
                return;
            }
            let (w, h) = (own.right - own.left, own.bottom - own.top);
            let x = (area.right - w - MARGIN).max(area.left);
            let y = (area.bottom - h - MARGIN).max(area.top);
            let _ = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// Place every control and give it a font for `dpi`.
    fn layout(hwnd: HWND, dpi: u32) {
        // SAFETY: the face name is a static NUL-terminated string.
        let font: HFONT = unsafe {
            CreateFontW(
                -scale(12, dpi),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            )
        };
        for c in CONTROLS {
            let Some(h) = child(hwnd, c.id) else { continue };
            // SAFETY: plain calls on our own child window; the font handle is
            // one we own and keep alive until the next layout.
            unsafe {
                let _ = MoveWindow(
                    h,
                    scale(c.x, dpi),
                    scale(c.y, dpi),
                    scale(c.w, dpi),
                    scale(c.h, dpi),
                    true,
                );
                if !font.is_invalid() {
                    SendMessageW(
                        h,
                        WM_SETFONT,
                        Some(WPARAM(font.0 as usize)),
                        Some(LPARAM(1)),
                    );
                }
            }
        }
        if !font.is_invalid() {
            let old = FONT.swap(font.0 as isize, Ordering::SeqCst);
            if old != 0 {
                // SAFETY: `old` is a font this function created and no control uses any more.
                let _ = unsafe { DeleteObject(HGDIOBJ(old as *mut core::ffi::c_void)) };
            }
        }
    }

    fn create_controls(hwnd: HWND, instance: HINSTANCE) -> Result<(), String> {
        for c in CONTROLS {
            // SAFETY: class and text are static NUL-terminated strings; the
            // parent is our own live window.
            let made = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(c.ex_style),
                    c.class,
                    c.text,
                    WINDOW_STYLE(c.style),
                    c.x,
                    c.y,
                    c.w,
                    c.h,
                    Some(hwnd),
                    Some(HMENU(c.id as usize as *mut core::ffi::c_void)),
                    Some(instance),
                    None,
                )
            };
            if let Err(e) = made {
                return Err(format!("could not create control {}: {e}", c.id));
            }
        }
        if let Some(list) = child(hwnd, ID_LIST) {
            for item in LIST_ITEMS {
                // SAFETY: `item` is a static NUL-terminated string, which is what LB_ADDSTRING reads.
                unsafe {
                    SendMessageW(
                        list,
                        LB_ADDSTRING,
                        Some(WPARAM(0)),
                        Some(LPARAM(item.0 as isize)),
                    )
                };
            }
        }
        Ok(())
    }

    fn on_click(hwnd: HWND, id: i32) {
        match id {
            ID_ADD => {
                let n = COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                set_text(hwnd, ID_COUNT, &format!("Count: {n}"));
            }
            ID_ENABLE => {
                let (Some(check), Some(extra)) = (child(hwnd, ID_ENABLE), child(hwnd, ID_EXTRA))
                else {
                    return;
                };
                // SAFETY: plain messages and calls on our own child windows.
                unsafe {
                    let checked = SendMessageW(check, BM_GETCHECK, None, None).0 == 1;
                    if !checked && GetFocus() == extra {
                        // A disabled control must not keep the keyboard focus.
                        let _ = SetFocus(Some(check));
                    }
                    let _ = EnableWindow(extra, checked);
                }
            }
            ID_EXTRA => set_text(hwnd, ID_EXTRA_STATE, "Extra: clicked"),
            ID_DIALOG => {
                // SAFETY: static strings; the owner is our own live window.
                unsafe {
                    MessageBoxW(
                        Some(hwnd),
                        w!("Hello from the fixture"),
                        w!("Fixture Dialog"),
                        MB_OK,
                    )
                };
            }
            _ => {}
        }
    }

    extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            crate::misplaced::HIT => {
                set_text(hwnd, ID_COUNT, &crate::misplaced::hit_text(wparam.0));
                LRESULT(0)
            }
            WM_NCHITTEST if crate::misplaced::on_title_bar(hwnd, lparam) => {
                LRESULT(HTMINBUTTON as isize)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as i32;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if lparam.0 != 0 && code == BN_CLICKED {
                    on_click(hwnd, id);
                } else if lparam.0 == 0 {
                    crate::menu::chosen(hwnd, id);
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_EXIT => {
                // SAFETY: destroying our own window from its own thread.
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
                // SAFETY: for WM_DPICHANGED the system passes a pointer to a RECT in lparam.
                let suggested = unsafe { (lparam.0 as *const RECT).as_ref() }.copied();
                if let Some(rc) = suggested {
                    // SAFETY: plain call on our own window; no pointers.
                    let _ = unsafe {
                        SetWindowPos(
                            hwnd,
                            None,
                            rc.left,
                            rc.top,
                            rc.right - rc.left,
                            rc.bottom - rc.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        )
                    };
                }
                layout(hwnd, if dpi == 0 { 96 } else { dpi });
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    // SAFETY: plain queries about our own windows.
                    let focus = unsafe { GetFocus() };
                    if !focus.is_invalid() && unsafe { IsChild(hwnd, focus) }.as_bool() {
                        LAST_FOCUS.store(focus.0 as isize, Ordering::SeqCst);
                    }
                }
                // SAFETY: forwarding the message we were given, unchanged.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_SETFOCUS => {
                // Focus belongs on a control, as in a dialog: the one that had
                // it last, or the first button.
                let last = HWND(LAST_FOCUS.load(Ordering::SeqCst) as *mut core::ffi::c_void);
                // SAFETY: IsChild takes any handle value and only answers for live windows.
                let target = if !last.is_invalid() && unsafe { IsChild(hwnd, last) }.as_bool() {
                    Some(last)
                } else {
                    child(hwnd, ID_ADD)
                };
                if let Some(t) = target {
                    // SAFETY: plain call on our own child window.
                    let _ = unsafe { SetFocus(Some(t)) };
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                // SAFETY: no arguments beyond the exit code.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: forwarding the message we were given, unchanged.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    /// Bring the window to the front and give it the keyboard (`--activate`).
    fn activate(hwnd: HWND) {
        // SAFETY: plain calls on our own window and thread ids; no pointers
        // except the optional process id, which is not asked for.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
            if GetForegroundWindow() == hwnd {
                return;
            }
            // Windows does not let a background process take the foreground.
            // Sharing the input queue of the thread that has it, for the length
            // of the call, is the usual way to be allowed.
            let front = GetForegroundWindow();
            let me = GetCurrentThreadId();
            let other = if front.is_invalid() {
                0
            } else {
                GetWindowThreadProcessId(front, None)
            };
            if other != 0 && other != me && AttachThreadInput(me, other, true).as_bool() {
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(me, other, false);
            }
        }
    }

    pub fn run(args: &Args) -> Result<(), String> {
        // SAFETY: called once, before any window exists. It fails when the
        // awareness was already set (by a manifest), which is fine.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

        // SAFETY: a null name asks for the handle of this executable.
        let module =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let instance: HINSTANCE = module.into();

        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            // SAFETY: loading a stock system cursor by its id.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            // SAFETY: a system brush; it is never freed.
            hbrBackground: unsafe { GetSysColorBrush(COLOR_BTNFACE) },
            lpszClassName: w!("DeskHawkFixture"),
            ..Default::default()
        };
        // SAFETY: `class` is fully initialised and its strings are static.
        if unsafe { RegisterClassExW(&class) } == 0 {
            return Err(format!(
                "RegisterClassExW: {}",
                windows::core::Error::from_thread()
            ));
        }

        // SAFETY: class name and title are static NUL-terminated strings.
        let hwnd = unsafe {
            CreateWindowExW(
                MAIN_EX_STYLE,
                w!("DeskHawkFixture"),
                w!("DeskHawk Fixture"),
                MAIN_STYLE,
                args.x.unwrap_or(0),
                args.y.unwrap_or(0),
                CLIENT_W,
                CLIENT_H,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW: {e}"))?;

        create_controls(hwnd, instance)?;
        if args.delete {
            set_text(hwnd, ID_ADD, "Delete");
        }
        let dpi = dpi_of(hwnd);
        size_window(hwnd, dpi);
        if args.menu {
            crate::menu::attach(hwnd)?;
        }
        // The move to its monitor may already have sent WM_DPICHANGED; lay out
        // for whatever the window's DPI is now.
        layout(hwnd, dpi_of(hwnd));
        if args.misplaced {
            let place = [272, 164, 172, 100].map(|v| scale(v, dpi_of(hwnd)));
            crate::misplaced::create(hwnd, place.into())
                .map_err(|e| format!("could not create the panel: {e}"))?;
        }
        if args.x.is_none() && args.y.is_none() {
            park(hwnd);
        }

        if args.activate {
            activate(hwnd);
        } else {
            // SAFETY: plain call on our own window.
            let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        }
        // SAFETY: plain call on our own window.
        let _ = unsafe { UpdateWindow(hwnd) };

        // The window closes itself after the timeout, so a failed test never
        // leaves it behind.
        let ms = (args.timeout_s.saturating_mul(1000)).min(u32::MAX as u64 / 2) as u32;
        // SAFETY: a timer on our own window, delivered as WM_TIMER (no callback).
        if unsafe { SetTimer(Some(hwnd), TIMER_EXIT, ms, None) } == 0 {
            return Err(format!("SetTimer: {}", windows::core::Error::from_thread()));
        }
        // Second line of defence: if the window thread is stuck, leave anyway.
        let hard_limit = Duration::from_millis(ms as u64 + 2000);
        std::thread::spawn(move || {
            std::thread::sleep(hard_limit);
            std::process::exit(0);
        });

        {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(
                out,
                "ready hwnd={} pid={}",
                hwnd.0 as usize,
                std::process::id()
            );
            let _ = out.flush();
        }

        let mut msg = MSG::default();
        // SAFETY: `msg` is a valid MSG for the calls to fill and read; the loop
        // runs on the thread that owns the window.
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if select_all(hwnd, &msg) {
                    continue;
                }
                if !IsDialogMessageW(hwnd, &msg).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        Ok(())
    }

    /// Ctrl+A in one of the two edits selects all of its text. Edit controls
    /// do this by themselves only on newer systems and themes; the fixture
    /// does it everywhere so tests can rely on it. True when handled.
    fn select_all(hwnd: HWND, msg: &MSG) -> bool {
        const VK_A: usize = 0x41;
        const VK_CONTROL: i32 = 0x11;
        const VK_MENU: i32 = 0x12;
        const EM_SETSEL: u32 = 0x00B1;
        if msg.message != WM_KEYDOWN || msg.wParam.0 != VK_A {
            return false;
        }
        let is_edit = [ID_NAME, ID_SECRET]
            .iter()
            .any(|&id| child(hwnd, id) == Some(msg.hwnd));
        // SAFETY: plain queries of this thread's key state.
        let ctrl_only = unsafe { GetKeyState(VK_CONTROL) < 0 && GetKeyState(VK_MENU) >= 0 };
        if !is_edit || !ctrl_only {
            return false;
        }
        // SAFETY: a plain message to our own edit control; 0 to -1 is "everything".
        unsafe { SendMessageW(msg.hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))) };
        true
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn parse(args: &[&str]) -> Result<Args, String> {
            parse_args(args.iter().map(|s| s.to_string()))
        }

        #[test]
        fn defaults() {
            let a = parse(&[]).unwrap();
            assert_eq!(
                (a.x, a.y, a.activate, a.timeout_s),
                (None, None, false, 120)
            );
        }

        #[test]
        fn every_flag() {
            let a = parse(&["--x", "-40", "--y", "900", "--activate", "--timeout-s", "5"]).unwrap();
            assert_eq!(
                (a.x, a.y, a.activate, a.timeout_s),
                (Some(-40), Some(900), true, 5)
            );
        }

        #[test]
        fn the_menu_bar_comes_only_when_asked_for() {
            assert!(!parse(&[]).unwrap().menu);
            assert!(parse(&["--menu"]).unwrap().menu);
        }

        #[test]
        fn bad_arguments_are_errors() {
            assert!(parse(&["--x"]).is_err());
            assert!(parse(&["--y", "top"]).is_err());
            assert!(parse(&["--timeout-s", "-1"]).is_err());
            assert!(parse(&["--frobnicate"]).is_err());
        }

        #[test]
        fn a_huge_timeout_is_capped() {
            assert_eq!(
                parse(&["--timeout-s", "99999999999"]).unwrap().timeout_s,
                MAX_TIMEOUT_S
            );
        }

        #[test]
        fn scale_rounds_to_the_nearest_pixel() {
            assert_eq!(scale(460, 96), 460);
            assert_eq!(scale(460, 144), 690);
            assert_eq!(scale(12, 120), 15);
            assert_eq!(scale(1, 144), 2);
        }

        #[test]
        fn control_ids_are_unique_and_cover_the_plan() {
            let mut ids: Vec<i32> = CONTROLS.iter().map(|c| c.id).collect();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), CONTROLS.len());
            for id in 101..=109 {
                assert!(ids.contains(&id), "control {id}");
            }
        }
    }
}
