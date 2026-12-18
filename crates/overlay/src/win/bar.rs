//! The input bar: one line of text, and the only window of the overlay that
//! takes the keyboard.
//!
//! It is a plain popup with a standard edit control, so typing, selection,
//! the clipboard and input methods all work as they do everywhere else.
//! Enter and Escape are caught before the edit control sees them.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, FrameRect, GetStockObject, SetBkColor, SetDCBrushColor, SetTextColor,
    DC_BRUSH, HBRUSH, HDC, PAINTSTRUCT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClassLongPtrW,
    GetClientRect, GetForegroundWindow, GetWindow, GetWindowTextLengthW, GetWindowTextW, IsWindow,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, ES_AUTOHSCROLL,
    GCLP_HBRBACKGROUND, GWLP_WNDPROC, GW_CHILD, SW_SHOW, WA_INACTIVE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_CONTEXTMENU, WM_CTLCOLOREDIT, WM_KEYDOWN,
    WM_PAINT, WM_SETFOCUS, WM_SETFONT, WNDPROC, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use super::text::Font;
use super::{colorref, signal, surface, wide, SIGNAL_BAR_CLOSE, SIGNAL_BAR_ENTER};
use crate::layout::{dp, Rect};
use crate::style;

/// `EM_SETLIMITTEXT`: the most characters the edit control accepts.
const EM_SETLIMITTEXT: u32 = 0x00C5;
const MAX_CHARS: usize = 2000;

/// The edit control's own window procedure, which [`edit_proc`] wraps. Every
/// edit control in the process has the same one.
static EDIT_PROC: AtomicIsize = AtomicIsize::new(0);

pub struct Bar {
    hwnd: HWND,
    edit: HWND,
    /// The window the person was using when the bar opened.
    before: HWND,
    /// The edit control draws with this font; it must outlive the window.
    _font: Option<Font>,
}

impl Bar {
    /// Open the bar over `area` and give it the keyboard. `None` when the
    /// system will not make the windows; nothing is left behind in that case.
    pub fn open(area: Rect, dpi: u32, instance: HINSTANCE, exclude: bool) -> Option<Bar> {
        // SAFETY: no arguments; the result may be null.
        let before = unsafe { GetForegroundWindow() };
        let class = wide(crate::BAR_CLASS);
        let title = wide("DeskHawk Bar");
        // SAFETY: the class name and title are NUL-terminated and outlive the call.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_CLIPCHILDREN,
                area.x,
                area.y,
                area.w,
                area.h,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .ok()?;
        // From here on, dropping `bar` removes the window.
        let mut bar = Bar {
            hwnd,
            edit: HWND::default(),
            before,
            _font: None,
        };
        if exclude {
            surface::exclude_from_capture(hwnd);
        }
        let corners = DWMWCP_ROUNDSMALL;
        // SAFETY: the attribute is a 4-byte value read during the call. Before
        // Windows 11 the call fails and the bar keeps square corners.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corners).cast::<c_void>(),
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            )
        };

        let font = Font::ui(dpi, style::BAR_FONT);
        let line = font
            .as_ref()
            .map_or(dp(style::BAR_FONT * 1.4, dpi), Font::line_height);
        let pad = dp(style::BAR_PAD, dpi);
        let edit_class = wide("EDIT");
        // SAFETY: the class name is NUL-terminated and outlives the call; the
        // parent is our own live window.
        bar.edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(edit_class.as_ptr()),
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                pad,
                (area.h - line) / 2,
                (area.w - 2 * pad).max(1),
                line,
                Some(hwnd),
                None,
                Some(instance),
                None,
            )
        }
        .ok()?;
        // SAFETY: plain messages and calls on our own windows. The font
        // handle stays valid because `bar` keeps the font. `edit_proc` has
        // the signature of a window procedure.
        unsafe {
            if let Some(font) = &font {
                SendMessageW(
                    bar.edit,
                    WM_SETFONT,
                    Some(WPARAM(font.handle().0 as usize)),
                    Some(LPARAM(0)),
                );
            }
            SendMessageW(bar.edit, EM_SETLIMITTEXT, Some(WPARAM(MAX_CHARS)), None);
            let original =
                SetWindowLongPtrW(bar.edit, GWLP_WNDPROC, edit_proc as *const () as isize);
            EDIT_PROC.store(original, Ordering::Release);
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        bar._font = font;
        bar.focus();
        Some(bar)
    }

    /// Bring the bar to the front and put the caret in it.
    pub fn focus(&self) {
        // SAFETY: plain calls on our own windows. The system may refuse to
        // bring the bar to the front; it then waits for a click.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.edit));
        }
    }

    /// What the person typed, trimmed.
    pub fn line(&self) -> String {
        // SAFETY: plain query on our own edit control.
        let len = unsafe { GetWindowTextLengthW(self.edit) }.max(0) as usize;
        let mut units = vec![0u16; len + 1];
        // SAFETY: `units` has room for the text and its terminator.
        let copied = unsafe { GetWindowTextW(self.edit, &mut units) }.max(0) as usize;
        String::from_utf16_lossy(&units[..copied.min(len)])
            .trim()
            .to_string()
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        // SAFETY: our own window, on the thread that made it, destroyed
        // once; the edit control goes with it. The other calls take any
        // window handle.
        unsafe {
            // Give the keyboard back, unless the person already moved on.
            if GetForegroundWindow() == self.hwnd && IsWindow(Some(self.before)).as_bool() {
                let _ = SetForegroundWindow(self.before);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The bar's own window: colours for the edit control, a one-pixel edge, and
/// a note to the thread when the bar loses the keyboard.
pub(super) extern "system" fn bar_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            signal(SIGNAL_BAR_CLOSE);
            LRESULT(0)
        }
        WM_CLOSE => {
            signal(SIGNAL_BAR_CLOSE);
            LRESULT(0)
        }
        WM_SETFOCUS => {
            // SAFETY: plain calls on our own window and its child.
            unsafe {
                if let Ok(edit) = GetWindow(hwnd, GW_CHILD) {
                    let _ = SetFocus(Some(edit));
                }
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let dc = HDC(wparam.0 as *mut c_void);
            // SAFETY: for this message the system passes the edit control's
            // DC in wparam; the brush returned is the class's own.
            unsafe {
                SetTextColor(dc, colorref(style::PILL_TEXT));
                SetBkColor(dc, colorref(style::BAR_BODY));
                LRESULT(GetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND) as isize)
            }
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let mut client = RECT::default();
            // SAFETY: `paint` and `client` are valid for the calls to fill;
            // BeginPaint and EndPaint are paired on our own window.
            unsafe {
                let dc = BeginPaint(hwnd, &mut paint);
                if !dc.is_invalid() && GetClientRect(hwnd, &mut client).is_ok() {
                    SetDCBrushColor(dc, colorref(style::BAR_EDGE));
                    FrameRect(dc, &client, HBRUSH(GetStockObject(DC_BRUSH).0));
                }
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        // SAFETY: forwarding the message we were given, unchanged.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Wraps the edit control: Enter sends the line, Escape closes the bar.
extern "system" fn edit_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN if wparam.0 == VK_RETURN.0 as usize => {
            signal(SIGNAL_BAR_ENTER);
            return LRESULT(0);
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            signal(SIGNAL_BAR_CLOSE);
            return LRESULT(0);
        }
        // The characters that Enter, Ctrl+Enter, Escape and Ctrl+Backspace
        // type: a one-line edit control would beep or insert a box for them.
        WM_CHAR if matches!(wparam.0, 0x0D | 0x0A | 0x1B | 0x7F) => return LRESULT(0),
        // The edit control's menu runs a message loop of its own, which
        // would hold up everything else the overlay draws.
        WM_CONTEXTMENU => return LRESULT(0),
        _ => {}
    }
    let original = EDIT_PROC.load(Ordering::Acquire);
    // SAFETY: `original` is what SetWindowLongPtrW returned for this control's
    // window procedure, which is exactly what CallWindowProcW takes; 0 becomes
    // `None` and is not called.
    unsafe {
        match std::mem::transmute::<isize, WNDPROC>(original) {
            Some(_) => CallWindowProcW(
                std::mem::transmute::<isize, WNDPROC>(original),
                hwnd,
                msg,
                wparam,
                lparam,
            ),
            None => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
