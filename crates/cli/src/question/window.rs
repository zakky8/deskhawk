//! The question box on Windows: a dialog of our own with two plain buttons.
//! It needs nothing but what every Windows 10 and 11 has.
//!
//! Nothing is decided here. Every key and click goes to [`Question`], and no
//! key ever reaches the buttons or the system's own dialog keys, so no letter
//! can press one. This holds however a message arrives, because it is done
//! where the windows receive them and not in the message loop.
//!
//! The buttons have the look of today's Windows where it can be switched on,
//! see [`Look`]. It changes how they are drawn and nothing else.

use std::cell::RefCell;
use std::time::Duration;

use windows::core::{w, Error, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, DrawTextW, GetDC, GetMonitorInfoW, MonitorFromWindow,
    ReleaseDC, SelectObject, DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK, HFONT,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    ActivateActCtx, CreateActCtxW, DeactivateActCtx, ReleaseActCtx, ACTCTXW,
};
use windows::Win32::System::SystemInformation::{GetSystemWindowsDirectoryW, GetTickCount};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SetThreadDpiAwarenessContext,
    SystemParametersInfoForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateDialogIndirectParamW, CreateWindowExW, DestroyWindow, DispatchMessageW,
    GetForegroundWindow, GetMessageTime, GetMessageW, InSendMessage, LoadIconW, PostQuitMessage,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
    ShowWindow, BM_CLICK, BM_SETSTYLE, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, DLGTEMPLATE, DS_MODALFRAME,
    GWLP_WNDPROC, HMENU, IDCANCEL, IDI_WARNING, IDNO, IDYES, MSG, NONCLIENTMETRICSW,
    SPI_GETNONCLIENTMETRICS, STM_SETICON, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNORMAL,
    UISF_HIDEFOCUS, UIS_CLEAR, WA_CLICKACTIVE, WA_INACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_ACTIVATE, WM_CHANGEUISTATE, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_KEYFIRST,
    WM_KEYLAST, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_SETFOCUS, WM_SETFONT,
    WM_SYSKEYDOWN, WM_TIMER, WNDPROC, WS_CAPTION, WS_CHILD, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU,
    WS_VISIBLE,
};

use super::{key_of, layout, since, Answer, Area, Button, Event, Question};

/// How to say Yes, which works like no other box. A screen reader reads it with
/// the question.
const HOW: &str = "Yes needs a pause: press nothing for a second, then click Yes. With the keyboard: wait a second, press Tab to go to Yes, wait a second, press Enter. Enter, Space or Esc at once is No.";

/// Static controls: an icon; text that is wrapped and has no `&` letters.
const SS_ICON: u32 = 0x3;
const SS_TEXT: u32 = 0x2000 | 0x80;

/// While this lives, buttons that this thread makes have the look of today's
/// Windows. The program itself asks for no such thing in its own manifest, so
/// no other command pays for it.
///
/// The system has a manifest of its own that asks for the newer controls. It
/// lies in the Windows folder, where only the system can write, and the
/// controls it names come from the system's signed store next to it.
struct Look {
    context: HANDLE,
    cookie: usize,
}

impl Look {
    /// `None` when this Windows cannot do it. The box then has the old look.
    fn on() -> Option<Self> {
        let mut folder = [0u16; 260];
        // SAFETY: the call gets the buffer with its length.
        let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut folder)) } as usize;
        // 0 is a failure, and a number past the end asks for more room.
        let folder = String::from_utf16(folder.get(..len)?).ok()?;
        if folder.is_empty() {
            return None;
        }
        Self::from(&format!("{folder}\\WindowsShell.Manifest"))
    }

    fn from(manifest: &str) -> Option<Self> {
        let manifest = HSTRING::from(manifest);
        let wanted = ACTCTXW {
            cbSize: size_of::<ACTCTXW>() as u32,
            lpSource: PCWSTR(manifest.as_ptr()),
            ..Default::default()
        };
        // SAFETY: the structure says its size, and the name outlives the call.
        // What was made is given back when it cannot be used.
        unsafe {
            let context = CreateActCtxW(&wanted).ok()?;
            let mut cookie = 0;
            if ActivateActCtx(Some(context), &mut cookie).is_err() {
                ReleaseActCtx(context);
                return None;
            }
            Some(Self { context, cookie })
        }
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        // SAFETY: on the thread that switched it on, because a `Look` never
        // leaves `make`, and once. The windows keep what they need of it.
        unsafe {
            let _ = DeactivateActCtx(0, self.cookie);
            ReleaseActCtx(self.context);
        }
    }
}

/// The box of this thread.
struct Live {
    question: Question,
    answer: Option<bool>,
    /// `GetTickCount` when the box opened.
    opened: u32,
    yes: HWND,
    no: HWND,
    /// What the system does with a button's messages.
    button: WNDPROC,
}

thread_local! {
    /// Borrowed only for a moment and never across a call of the system,
    /// which could send the next message.
    static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
}

fn live<T>(f: impl FnOnce(&mut Live) -> T) -> Option<T> {
    LIVE.with_borrow_mut(|live| live.as_mut().map(f))
}

/// Show the box and wait for the answer: true for a Yes only. After `wait` it
/// closes by itself. That is a No, and so is anything that goes wrong once the
/// box is there. An error says why there was no box, so nobody was asked.
pub fn show(title: &str, question: &str, wait: Option<Duration>) -> Answer {
    let title = title.to_string();
    let text = format!("{question}\n\n{HOW}");
    // A thread of its own: the message loop and its end are this box's alone.
    let asking = std::thread::Builder::new()
        .name("deskhawk-question".into())
        .spawn(move || open(&title, &text, wait));
    match asking.map(|asking| asking.join()) {
        Ok(Ok(answer)) => answer,
        Ok(Err(_)) => Err("the question could not be shown".into()),
        Err(e) => Err(not_shown(&e.to_string())),
    }
}

fn not_shown(why: &str) -> String {
    format!("the question could not be shown ({})", why.trim())
}

/// The box and its font, gone when dropped.
struct Shown(HWND, HFONT);

impl Drop for Shown {
    fn drop(&mut self) {
        // SAFETY: this thread's own window and font, each ended once, here;
        // the window goes first because its controls use the font.
        unsafe {
            let _ = DestroyWindow(self.0);
            let _ = DeleteObject(self.1.into());
        }
    }
}

/// Make the box, with everything in it, and do not show it. `None` when the
/// text has no room on the screen. The look is off again at the end. After an
/// error nothing is left, and it can be tried again.
fn make(
    title: &str,
    text: &str,
    wait: Option<Duration>,
    _look: Option<Look>,
) -> Result<Option<Shown>, Error> {
    let wait = wait.map(|wait| wait.as_millis().min(i32::MAX as u128) as u32);
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WINDOW_STYLE(DS_MODALFRAME as u32);
    // A dialog template: the style, the extended style, no controls, no
    // place, and three empty words for no menu, the usual class and no title.
    let template: [u32; 6] = [style.0, WS_EX_TOPMOST.0, 0, 0, 0, 0];
    // SAFETY: the template is whole, has the alignment of a u32 and outlives
    // the call. The box is not visible yet.
    let window = unsafe {
        CreateDialogIndirectParamW(
            None,
            template.as_ptr().cast::<DLGTEMPLATE>(),
            None,
            Some(on_box),
            LPARAM(0),
        )
    }?;
    let mut shown = Shown(window, HFONT::default());

    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain calls with this thread's own window and a structure that
    // says its size. The box moves to the monitor the person looks at, then
    // it has the scale of that monitor.
    let dpi = unsafe {
        let front = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        if !GetMonitorInfoW(front, &mut monitor).as_bool() {
            return Err(Error::from_thread());
        }
        let (x, y) = (monitor.rcWork.left, monitor.rcWork.top);
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        SetWindowPos(window, None, x, y, 0, 0, flags)?;
        SetWindowTextW(window, &HSTRING::from(title))?;
        GetDpiForWindow(window)
    };

    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure says its size and outlives the call.
    unsafe {
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some((&raw mut metrics).cast()),
            0,
            dpi,
        )?;
        shown.1 = CreateFontIndirectW(&metrics.lfMessageFont);
    }
    let font = shown.1;

    let work = monitor.rcWork;
    let room = (work.right - work.left, work.bottom - work.top);
    let Some(at) = layout(dpi, room, &|width| height_of(window, font, text, width)) else {
        return Ok(None);
    };
    let mut outer = RECT {
        right: at.size.0,
        bottom: at.size.1,
        ..Default::default()
    };
    // SAFETY: plain calls with this thread's own window.
    unsafe {
        AdjustWindowRectExForDpi(&mut outer, style, false, WS_EX_TOPMOST, dpi)?;
        let (w, h) = (outer.right - outer.left, outer.bottom - outer.top);
        let (x, y) = (work.left + (room.0 - w) / 2, work.top + (room.1 - h) / 2);
        SetWindowPos(window, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE)?;
    }

    // In the order a screen reader goes through them.
    let icon = control(window, font, w!("STATIC"), "", SS_ICON, 0, at.icon)?;
    control(window, font, w!("STATIC"), text, SS_TEXT, 0, at.text)?;
    let yes = control(window, font, w!("BUTTON"), "Yes", 0, IDYES.0, at.yes)?;
    let no = control(window, font, w!("BUTTON"), "No", 0, IDNO.0, at.no)?;
    // SAFETY: this thread's own windows. `on_button` hands every message it
    // does not take to the procedure that was there before, which is the same
    // for both because they are of one class.
    unsafe {
        if let Ok(picture) = LoadIconW(None, IDI_WARNING) {
            SendMessageW(icon, STM_SETICON, Some(WPARAM(picture.0 as usize)), None);
        }
        let ours = on_button as *const () as isize;
        let before = SetWindowLongPtrW(yes, GWLP_WNDPROC, ours);
        if before == 0 || SetWindowLongPtrW(no, GWLP_WNDPROC, ours) != before {
            return Err(Error::from_thread());
        }
        // Without the timer the box could stay open for ever.
        if let Some(wait) = wait {
            if SetTimer(Some(window), 1, wait, None) == 0 {
                return Err(Error::from_thread());
            }
        }
        // Nothing can fail from here on.
        let question = Question::new(wait.map(u64::from));
        LIVE.set(Some(Live {
            question,
            answer: None,
            opened: GetTickCount(),
            yes,
            no,
            button: std::mem::transmute::<isize, WNDPROC>(before),
        }));
        // Show which button has the keyboard, which Windows hides until a key
        // is used.
        let cues = WPARAM((UISF_HIDEFOCUS << 16 | UIS_CLEAR) as usize);
        SendMessageW(window, WM_CHANGEUISTATE, Some(cues), None);
    }
    Ok(Some(shown))
}

fn open(title: &str, text: &str, wait: Option<Duration>) -> Answer {
    // SAFETY: a plain call for this thread, which is the box's own. The size
    // is right for the monitor also in a command that never asked for that.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // A look that does not work is no reason to show no box.
    let made = match Look::on() {
        Some(look) => {
            make(title, text, wait, Some(look)).or_else(|_| make(title, text, wait, None))
        }
        None => make(title, text, wait, None),
    };
    let Some(shown) = made.map_err(|e| not_shown(&e.message()))? else {
        return Err("the question is too long for this screen, so it was not shown".into());
    };
    // SAFETY: plain calls with this thread's own window.
    unsafe {
        // The first second begins when the person can see the box.
        let tick = GetTickCount();
        live(|live| live.opened = tick);
        let _ = ShowWindow(shown.0, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(shown.0);
    }

    let mut message = MSG::default();
    // SAFETY: a plain message loop of this thread. It ends at the answer,
    // which posts the quit message, and at an error (-1).
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(live(|live| live.answer).flatten() == Some(true))
}

/// How high the text is at this width.
fn height_of(window: HWND, font: HFONT, text: &str, width: i32) -> i32 {
    let mut text: Vec<u16> = text.encode_utf16().collect();
    let mut area = RECT {
        right: width,
        ..Default::default()
    };
    // SAFETY: the device context is given back with its old font. With
    // DT_CALCRECT the text is measured and not changed.
    unsafe {
        let dc = GetDC(Some(window));
        let old = SelectObject(dc, font.into());
        let how = DT_CALCRECT | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX;
        DrawTextW(dc, &mut text, &mut area, how);
        SelectObject(dc, old);
        ReleaseDC(Some(window), dc);
    }
    // A text that could not be measured has no room.
    if area.bottom > 0 {
        area.bottom
    } else {
        i32::MAX / 2
    }
}

fn control(
    parent: HWND,
    font: HFONT,
    class: PCWSTR,
    text: &str,
    style: u32,
    id: i32,
    [x, y, w, h]: Area,
) -> Result<HWND, Error> {
    // SAFETY: the strings outlive the calls; the number of a child window
    // goes in the place of a menu.
    unsafe {
        let made = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(text),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
            x,
            y,
            w,
            h,
            Some(parent),
            Some(HMENU(id as usize as *mut _)),
            None,
            None,
        )?;
        let font = WPARAM(font.0 as usize);
        SendMessageW(made, WM_SETFONT, Some(font), Some(LPARAM(1)));
        Ok(made)
    }
}

/// The time now, as the question counts it.
fn now() -> u64 {
    // SAFETY: a plain call.
    let tick = unsafe { GetTickCount() };
    live(|live| since(live.opened, tick)).unwrap_or(0)
}

/// When the key or click that is being handled was made. It can have waited
/// in the queue, and two of them must not look further apart than they were.
fn pressed_at() -> u64 {
    // SAFETY: plain calls.
    let (sent, tick) = unsafe { (InSendMessage().as_bool(), GetMessageTime() as u32) };
    let now = now();
    if sent {
        return now;
    }
    live(|live| since(live.opened, tick)).unwrap_or(0).min(now)
}

/// Tell the question what happened, end the box when that is the answer, and
/// put the keyboard on the button the question says.
fn happens(at: u64, event: Event) {
    let after = live(|live| {
        if live.answer.is_some() {
            return None;
        }
        live.answer = live.question.happens(at, event);
        Some((live.answer.is_some(), live.question.on()))
    });
    match after.flatten() {
        // SAFETY: a plain call. It ends this thread's message loop, also when
        // the message came straight from another program.
        Some((true, _)) => unsafe { PostQuitMessage(0) },
        Some((false, on)) => focus(on),
        None => {}
    }
}

fn focus(on: Button) {
    let Some((yes, no)) = live(|live| (live.yes, live.no)) else {
        return;
    };
    let (with, without) = if on == Button::Yes {
        (yes, no)
    } else {
        (no, yes)
    };
    // SAFETY: plain calls with this thread's own windows. The button with the
    // keyboard gets the thick border too.
    unsafe {
        let _ = SetFocus(Some(with));
        for (button, style) in [(without, BS_PUSHBUTTON), (with, BS_DEFPUSHBUTTON)] {
            let style = WPARAM(style as usize);
            SendMessageW(button, BM_SETSTYLE, Some(style), Some(LPARAM(1)));
        }
    }
}

/// Take a message of the keyboard. False when it is another one.
fn takes_key(message: u32, wparam: WPARAM) -> bool {
    if !(WM_KEYFIRST..=WM_KEYLAST).contains(&message) {
        return false;
    }
    if message == WM_KEYDOWN || message == WM_SYSKEYDOWN {
        let key = key_of(wparam.0, message == WM_SYSKEYDOWN);
        happens(pressed_at(), Event::Key(key));
    }
    true
}

unsafe extern "system" fn on_box(_: HWND, message: u32, wparam: WPARAM, _: LPARAM) -> isize {
    if live(|_| ()).is_none() {
        return 0;
    }
    if takes_key(message, wparam) {
        return 1;
    }
    match message {
        WM_COMMAND if wparam.0 >> 16 == 0 => {
            let id = wparam.0 as i32;
            if id == IDYES.0 {
                happens(now(), Event::Button(Button::Yes));
            } else if id == IDNO.0 || id == IDCANCEL.0 {
                happens(now(), Event::Button(Button::No));
            }
            1
        }
        WM_CLOSE | WM_DESTROY => {
            happens(now(), Event::Closed);
            1
        }
        WM_TIMER => {
            happens(now(), Event::TimeUp);
            1
        }
        WM_ACTIVATE if wparam.0 as u32 & 0xFFFF == WA_INACTIVE => {
            // Without `focus`, which would bring the box back.
            let at = now();
            live(|live| live.question.happens(at, Event::Front));
            0
        }
        WM_ACTIVATE => {
            // A click that brings the box to the front may be the one on Yes.
            let clicked = wparam.0 as u32 & 0xFFFF == WA_CLICKACTIVE;
            if clicked {
                focus(Button::No);
            } else {
                happens(now(), Event::Front);
            }
            1
        }
        WM_LBUTTONDOWN => {
            let at = pressed_at();
            live(|live| live.question.click(at));
            0
        }
        _ => 0,
    }
}

unsafe extern "system" fn on_button(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if takes_key(message, wparam) {
        return LRESULT(0);
    }
    let Some((is_yes, before)) = live(|live| (window == live.yes, live.button)) else {
        return LRESULT(0);
    };
    let button = if is_yes { Button::Yes } else { Button::No };
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let at = pressed_at();
            let counts = live(|live| live.question.click(at)) == Some(true);
            if is_yes && !counts {
                return LRESULT(0);
            }
        }
        // A screen reader presses a button this way.
        BM_CLICK => {
            happens(now(), Event::Button(button));
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: the procedure the system gave this button, with the message as
    // it came.
    let result = unsafe { CallWindowProcW(before, window, message, wparam, lparam) };
    match message {
        WM_SETFOCUS => happens(now(), Event::Focus(button)),
        // Let go beside the button: that is no answer, and Yes does not keep
        // the keyboard.
        WM_LBUTTONUP if is_yes => happens(now(), Event::Focus(Button::No)),
        _ => {}
    }
    result
}

#[cfg(test)]
#[path = "picture.rs"]
mod picture;
