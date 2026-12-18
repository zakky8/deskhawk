//! The canvas test window: a window that paints everything itself and has
//! no child controls, so UI Automation finds nothing in it worth using. It
//! stands in for a game or a drawing surface in the tests.
//!
//! What it paints, on a dark background (`#202428`):
//!
//! | what             | where (at 96 DPI) | behaviour                                   |
//! |------------------|-------------------|---------------------------------------------|
//! | box `Start`      | 32,32 200x64      | a left click inside it adds one to the count |
//! | text `Count N`   | 32,128            | the count, 0 at start                       |
//! | text `Typed X`   | 32,196            | the characters typed while it has the focus |
//!
//! The box is blue (`#1A73E8`) while the count is even and green
//! (`#188038`) while it is odd. Posting `WM_APP + 1` to the window does
//! what a click on the box does, for tests that send no input.
//!
//! Usage: `deskhawk-canvas [--x N] [--y N] [--activate] [--timeout-s N]`
//!
//! Without `--x` and `--y` the window opens at the bottom of the main screen,
//! to the left of where the fixture opens.
//!
//! After the window is shown the process prints one line to stdout:
//! `ready hwnd=<decimal handle> pid=<pid>`. It exits with code 0 when the
//! window is closed or after the timeout (default 120 s).

#[cfg(not(windows))]
fn main() {
    eprintln!("deskhawk-canvas: this program only runs on Windows");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    let args = match canvas::parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("deskhawk-canvas: {msg}");
            eprintln!("usage: deskhawk-canvas [--x N] [--y N] [--activate] [--timeout-s N]");
            std::process::exit(2);
        }
    };
    match canvas::run(&args) {
        Ok(()) => std::process::exit(0),
        Err(msg) => {
            eprintln!("deskhawk-canvas: {msg}");
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
mod canvas {
    use std::io::Write;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;

    use windows::core::w;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
        InvalidateRect, SelectObject, SetBkMode, SetTextColor, UpdateWindow, CLEARTYPE_QUALITY,
        CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
        DT_VCENTER, FW_NORMAL, HDC, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::HiDpi::{
        AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
        GetForegroundWindow, GetMessageW, GetWindowRect, GetWindowThreadProcessId, LoadCursorW,
        PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
        SystemParametersInfoW, TranslateMessage, CS_HREDRAW, CS_VREDRAW, IDC_ARROW, MSG,
        SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE,
        SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
        WM_CHAR, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_PAINT, WM_TIMER,
        WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    };

    const CLIENT_W: i32 = 520;
    const CLIENT_H: i32 = 280;
    const TIMER_EXIT: usize = 1;
    /// Longest timeout `SetTimer` takes, in seconds (just under 24.8 days).
    const MAX_TIMEOUT_S: u64 = 2_000_000;
    /// Does what a click on the box does.
    const WM_PRESS: u32 = WM_APP + 1;
    /// Most characters kept in the typed line.
    const MAX_TYPED: usize = 24;

    const STYLE: WINDOW_STYLE =
        WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);

    // Colours, as 0x00BBGGRR.
    const BACKGROUND: COLORREF = COLORREF(0x0028_2420);
    const BLUE: COLORREF = COLORREF(0x00E8_731A);
    const GREEN: COLORREF = COLORREF(0x0038_8018);
    const WHITE: COLORREF = COLORREF(0x00FF_FFFF);

    // Places at 96 DPI: x, y, width, height.
    const BOX: (i32, i32, i32, i32) = (32, 32, 200, 64);
    const COUNT_LINE: (i32, i32, i32, i32) = (32, 128, 456, 44);
    const TYPED_LINE: (i32, i32, i32, i32) = (32, 196, 456, 44);

    static COUNT: AtomicU32 = AtomicU32::new(0);
    static TYPED: Mutex<String> = Mutex::new(String::new());

    pub struct Args {
        pub x: Option<i32>,
        pub y: Option<i32>,
        pub activate: bool,
        pub timeout_s: u64,
    }

    pub fn parse_args(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
        let mut args = Args {
            x: None,
            y: None,
            activate: false,
            timeout_s: 120,
        };
        while let Some(a) = it.next() {
            match a.as_str() {
                "--activate" => args.activate = true,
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

    fn dpi_of(hwnd: HWND) -> i32 {
        // SAFETY: plain call on our own window.
        match unsafe { GetDpiForWindow(hwnd) } {
            0 => 96,
            dpi => dpi as i32,
        }
    }

    fn scaled(place: (i32, i32, i32, i32), dpi: i32) -> RECT {
        let s = |v: i32| v * dpi / 96;
        RECT {
            left: s(place.0),
            top: s(place.1),
            right: s(place.0 + place.2),
            bottom: s(place.1 + place.3),
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// Give the window the outer size its client area needs at this DPI.
    fn size_window(hwnd: HWND, dpi: i32) {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: CLIENT_W * dpi / 96,
            bottom: CLIENT_H * dpi / 96,
        };
        // SAFETY: `r` is a valid RECT; the window is ours.
        unsafe {
            let _ = AdjustWindowRectExForDpi(&mut r, STYLE, false, WINDOW_EX_STYLE(0), dpi as u32);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// Without `--x` and `--y` the window opens at the bottom of the main
    /// screen's work area, to the left of where the fixture opens, out of
    /// the way of whoever is using the PC.
    fn park(hwnd: HWND) {
        const MARGIN: i32 = 24;
        // Room for the fixture, which opens in the corner itself.
        let shift = 500 * dpi_of(hwnd) / 96;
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
            let x = (area.right - w - MARGIN - shift).max(area.left);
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

    fn fill(dc: HDC, rect: &RECT, color: COLORREF) {
        // SAFETY: the brush is created, used and freed here; `dc` is the
        // paint DC of the call in progress.
        unsafe {
            let brush = CreateSolidBrush(color);
            FillRect(dc, rect, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }

    fn paint(hwnd: HWND) {
        let dpi = dpi_of(hwnd);
        let count = COUNT.load(Ordering::Relaxed);
        let typed = TYPED.lock().map(|t| t.clone()).unwrap_or_default();
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: BeginPaint and EndPaint bracket the drawing on our own
        // window; every GDI object made here is freed here, after the DC
        // has its first font back.
        unsafe {
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            fill(dc, &client, BACKGROUND);

            let mut start_box = scaled(BOX, dpi);
            fill(
                dc,
                &start_box,
                if count.is_multiple_of(2) { BLUE } else { GREEN },
            );

            let font = CreateFontW(
                -(28 * dpi / 96),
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
            );
            let before = SelectObject(dc, HGDIOBJ(font.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, WHITE);
            DrawTextW(
                dc,
                &mut wide("Start"),
                &mut start_box,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let line = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
            DrawTextW(
                dc,
                &mut wide(&format!("Count {count}")),
                &mut scaled(COUNT_LINE, dpi),
                line,
            );
            DrawTextW(
                dc,
                &mut wide(&format!("Typed {typed}")),
                &mut scaled(TYPED_LINE, dpi),
                line,
            );
            SelectObject(dc, before);
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = EndPaint(hwnd, &ps);
        }
    }

    fn press(hwnd: HWND) {
        COUNT.fetch_add(1, Ordering::Relaxed);
        // SAFETY: plain call on our own window.
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }

    extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_PAINT => {
                paint(hwnd);
                LRESULT(0)
            }
            // The whole client area is painted in WM_PAINT.
            WM_ERASEBKGND => LRESULT(1),
            WM_LBUTTONDOWN => {
                let (x, y) = (
                    (lparam.0 & 0xFFFF) as i16 as i32,
                    ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                );
                let b = scaled(BOX, dpi_of(hwnd));
                if x >= b.left && x < b.right && y >= b.top && y < b.bottom {
                    press(hwnd);
                }
                LRESULT(0)
            }
            WM_PRESS => {
                press(hwnd);
                LRESULT(0)
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wparam.0 as u32).filter(|c| !c.is_control()) {
                    if let Ok(mut typed) = TYPED.lock() {
                        if typed.chars().count() < MAX_TYPED {
                            typed.push(c);
                        }
                    }
                    // SAFETY: plain call on our own window.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                size_window(hwnd, dpi_of(hwnd));
                // SAFETY: plain call on our own window.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_EXIT => {
                // SAFETY: ends the message loop of this thread.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            WM_DESTROY => {
                // SAFETY: ends the message loop of this thread.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: the default handling of a message for our own window.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn activate(hwnd: HWND) {
        // SAFETY: plain calls on our own window and thread ids.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
            if GetForegroundWindow() == hwnd {
                return;
            }
            // Windows does not let a background process take the foreground.
            // Sharing the input queue of the thread that has it, for the
            // length of the call, is the usual way to be allowed.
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
        // awareness was already set, which is fine.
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
            lpszClassName: w!("DeskHawkCanvas"),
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
                WINDOW_EX_STYLE(0),
                w!("DeskHawkCanvas"),
                w!("DeskHawk Canvas"),
                STYLE,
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
        size_window(hwnd, dpi_of(hwnd));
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
        // SAFETY: a timer on our own window, delivered as WM_TIMER.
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
        // SAFETY: `msg` is a valid MSG for the calls to fill and read; the
        // loop runs on the thread that owns the window.
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn parse(args: &[&str]) -> Result<Args, String> {
            parse_args(args.iter().map(|s| s.to_string()))
        }

        #[test]
        fn arguments_are_parsed_and_bad_ones_refused() {
            let a = parse(&["--x", "-40", "--y", "900", "--activate", "--timeout-s", "5"]).unwrap();
            assert_eq!(
                (a.x, a.y, a.activate, a.timeout_s),
                (Some(-40), Some(900), true, 5)
            );
            let none = parse(&[]).unwrap();
            assert_eq!((none.x, none.y), (None, None));
            assert!(parse(&["--x"]).is_err());
            assert!(parse(&["--timeout-s", "-1"]).is_err());
            assert!(parse(&["--frobnicate"]).is_err());
            assert_eq!(
                parse(&["--timeout-s", "99999999999"]).unwrap().timeout_s,
                MAX_TIMEOUT_S
            );
        }

        #[test]
        fn places_scale_with_the_dpi() {
            let r = scaled(BOX, 144);
            assert_eq!((r.left, r.top, r.right, r.bottom), (48, 48, 348, 144));
        }
    }
}
