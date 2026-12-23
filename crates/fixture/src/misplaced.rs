//! With `--misplaced`: a panel of its own at the right of the window whose
//! parts have no windows and are told to UI Automation by this file, as a
//! browser does for a page. It has the faults that a click has to cope with.
//!
//! | part              | where it is drawn | what it reports                |
//! |-------------------|-------------------|--------------------------------|
//! | button `Stray`    | lower half        | the upper half, until it has   |
//! |                   |                   | had the keyboard focus for 30 ms |
//! | button `Buried`   | nowhere           | the upper half, where `Banner` |
//! |                   |                   | lies over it                   |
//! | text `Banner`     | upper half        | the upper half                 |
//!
//! They are in a document that fills the panel and can take the focus, like a
//! page. All of it says that it is Chromium content, and like Chromium the
//! panel answers the first question about a point from the rectangles that are
//! reported and the next one from what is drawn. The message WM_VSCROLL stands for a scrolled page: `Stray` is misplaced again,
//! also while it has the focus. Then only a focus that goes elsewhere and
//! comes back corrects it.
//!
//! A click tells the static `Count: N` what it hit and how many there were:
//! `Stray hit 1` or `Banner hit 2`. When the focus leaves the panel, `Stray`
//! is misplaced again.
//!
//! The message [`FAULTS`] gives the panel further faults, the sum of the
//! constants below it.

use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{implement, w, Error, IUnknown, Result, BSTR, HRESULT};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, DrawTextW, EndPaint, GetSysColorBrush, COLOR_WINDOW, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, PAINTSTRUCT,
};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, GetClientRect, GetParent,
    GetWindow, GetWindowRect, RegisterClassExW, SendMessageW, ShowWindow, GW_OWNER,
    SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WM_APP, WM_GETOBJECT, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_PAINT, WM_VSCROLL, WNDCLASSEXW, WS_BORDER, WS_CHILD, WS_EX_NOACTIVATE, WS_POPUP, WS_VISIBLE,
};

const PANEL: i32 = 0;
const STRAY: i32 = 1;
const BURIED: i32 = 2;
const BANNER: i32 = 3;
const PAGE: i32 = 4;
/// The window that covers the panel, for what the main window says of a click.
const DIALOG: i32 = 5;
/// The panel takes the focus for the part in `wparam`.
const TAKE_FOCUS: u32 = WM_APP + 1;
/// Sent to the main window: the part in `wparam` was clicked.
pub const HIT: u32 = WM_APP + 2;

/// The panel gets the faults in `wparam` in place of those it had.
pub const FAULTS: u32 = WM_APP + 3;
/// A click changes nothing.
const MUTE: usize = 1;
/// When the page gets the focus, the window says so, as a page that checks a
/// field on leaving it.
const NOTES: usize = 2;
/// `Stray` does not take the focus and says so.
const REFUSES: usize = 4;
/// The page takes the focus 900 ms after it is asked to.
const PAGE_LATE: usize = 8;
/// The page says after 700 ms what it is, which holds up the way to it.
const WALK_LATE: usize = 16;
/// `Stray` is gone once it had the focus.
const GONE: usize = 32;
/// Not Chromium content.
const NATIVE: usize = 64;
/// `Banner` lies over the place where `Stray` is as well.
const COVERED: usize = 128;
/// The wrong place of `Stray` is far above the window.
const OUTSIDE: usize = 256;
/// The page does not take the focus.
const NO_PAGE: usize = 512;
/// The place of `Stray` never comes to rest.
const RESTLESS: usize = 1024;
/// The focus corrects nothing.
const STUCK: usize = 2048;
/// The right place of `Stray` is 10 pixels lower.
const LOWER: usize = 4096;
/// The window says that the panel is its Minimise button.
const TITLE_BAR: usize = 8192;
/// `Stray` takes the focus 900 ms after it is asked to.
const LATE: usize = 16384;
/// What is at a point is said after 900 ms.
const SLOW_ANSWER: usize = 32768;
/// The question what is at a point moves `Stray`, as in `LOWER`.
const HOPS: usize = 65536;
/// When the page gets the focus, the window opens a small one of its own over
/// the panel, as a page that asks about a field on leaving it.
const PAGE_OPENS: usize = 131072;
/// The same when `Stray` is given the focus.
const STRAY_OPENS: usize = 262144;

static FAULT: AtomicUsize = AtomicUsize::new(0);
/// The window that `PAGE_OPENS` or `STRAY_OPENS` opened, 0 for none.
static DIALOG_WINDOW: AtomicUsize = AtomicUsize::new(0);

fn has(fault: usize) -> bool {
    FAULT.load(Ordering::SeqCst) & fault != 0
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Is this screen point on what the window calls its Minimise button?
pub fn on_title_bar(main: HWND, lparam: LPARAM) -> bool {
    if !has(TITLE_BAR) {
        return false;
    }
    let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    let mut rc = RECT::default();
    // SAFETY: `rc` is valid for the call to fill.
    unsafe {
        let Ok(panel) = FindWindowExW(Some(main), None, w!("DeskHawkMisplaced"), None) else {
            return false;
        };
        let _ = GetWindowRect(panel, &mut rc);
    }
    (rc.left..rc.right).contains(&x) && (rc.top..rc.bottom).contains(&y)
}

/// The point asked about last and when, for the first answer to a question.
static ASKED: Mutex<Option<((i32, i32), Instant)>> = Mutex::new(None);

/// The part with the keyboard focus, 0 for none, and since when. There is no
/// time when the page was scrolled after that.
static FOCUSED: AtomicI32 = AtomicI32::new(0);
static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

/// The reads of a place that never comes to rest.
static PLACES: AtomicU32 = AtomicU32::new(0);

/// The clicks so far.
static HITS: AtomicU32 = AtomicU32::new(0);

/// What the window says when this part was clicked, or the page got the focus.
pub fn hit_text(part: usize) -> String {
    if part as i32 == PAGE {
        return "the field was left".into();
    }
    let n = HITS.fetch_add(1, Ordering::SeqCst) + 1;
    let name = match part as i32 {
        STRAY => "Stray",
        DIALOG => "Dialog",
        _ => "Banner",
    };
    format!("{name} hit {n}")
}

/// A part that has the focus and gets it again notices nothing.
fn set_focused(part: i32) {
    if FOCUSED.swap(part, Ordering::SeqCst) != part {
        *SINCE.lock().unwrap() = Some(Instant::now());
    }
}

/// Does `Stray` report the right place?
fn corrected() -> bool {
    let since = *SINCE.lock().unwrap();
    FOCUSED.load(Ordering::SeqCst) == STRAY
        && !has(STUCK)
        && since.is_some_and(|at| at.elapsed() >= Duration::from_millis(30))
}

fn client(hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    // SAFETY: `rc` is valid for the call to fill.
    let _ = unsafe { GetClientRect(hwnd, &mut rc) };
    rc
}

/// The upper or the lower half of the panel, in its own coordinates.
fn half(hwnd: HWND, lower: bool) -> RECT {
    let mut rc = client(hwnd);
    let middle = rc.bottom / 2;
    if lower {
        rc.top = middle;
    } else {
        rc.bottom = middle;
    }
    rc
}

/// The rectangle that `Stray` reports, in the panel's coordinates.
fn stray(hwnd: HWND) -> RECT {
    let right = corrected();
    let mut rc = half(hwnd, right);
    let by = match right {
        false if has(OUTSIDE) => -3000,
        true if has(LOWER) => 10,
        // A different one for every read.
        true if has(RESTLESS) => (PLACES.fetch_add(1, Ordering::SeqCst) % 8) as i32,
        _ => 0,
    };
    rc.top += by;
    rc.bottom += by;
    rc
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot
)]
struct Part {
    /// The panel, as a number: the calls come on threads of the system.
    panel: usize,
    id: i32,
}

impl Part {
    fn hwnd(&self) -> HWND {
        HWND(self.panel as *mut core::ffi::c_void)
    }
    fn other(&self, id: i32) -> Part {
        Part {
            panel: self.panel,
            id,
        }
    }
}

fn nothing<T>() -> Result<T> {
    // No element and no error, which is what a null pointer means here.
    Err(Error::empty())
}

impl IRawElementProviderSimple_Impl for Part_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<IUnknown> {
        nothing()
    }
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let takes_focus = [STRAY, BURIED].contains(&self.id) || self.id == PAGE && !has(NO_PAGE);
        if self.id == PAGE && property == UIA_ControlTypePropertyId && has(WALK_LATE) {
            sleep(700);
        }
        #[allow(non_upper_case_globals)]
        Ok(match property {
            UIA_NamePropertyId => VARIANT::from(BSTR::from(match self.id {
                STRAY => "Stray",
                BURIED => "Buried",
                BANNER => "Banner",
                PAGE => "Page",
                _ => "Panel",
            })),
            UIA_ControlTypePropertyId => VARIANT::from(match self.id {
                BANNER => UIA_TextControlTypeId.0,
                PANEL => UIA_PaneControlTypeId.0,
                PAGE => UIA_DocumentControlTypeId.0,
                _ => UIA_ButtonControlTypeId.0,
            }),
            UIA_FrameworkIdPropertyId => {
                VARIANT::from(BSTR::from(if has(NATIVE) { "Win32" } else { "Chrome" }))
            }
            UIA_IsEnabledPropertyId => VARIANT::from(true),
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(takes_focus),
            UIA_HasKeyboardFocusPropertyId => {
                VARIANT::from(takes_focus && FOCUSED.load(Ordering::SeqCst) == self.id)
            }
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.id != PANEL {
            return nothing();
        }
        // SAFETY: a live window of this program.
        unsafe { UiaHostProviderFromHwnd(self.hwnd()) }
    }
}

impl IRawElementProviderFragment_Impl for Part_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        #[allow(non_upper_case_globals)]
        let to = match (self.id, direction) {
            (PANEL, NavigateDirection_FirstChild | NavigateDirection_LastChild) => PAGE,
            (PAGE, NavigateDirection_Parent) => PANEL,
            (PAGE, NavigateDirection_FirstChild) => STRAY,
            (PAGE, NavigateDirection_LastChild) => BANNER,
            (STRAY | BURIED | BANNER, NavigateDirection_Parent) => PAGE,
            (STRAY | BURIED, NavigateDirection_NextSibling) => self.id + 1,
            (BURIED | BANNER, NavigateDirection_PreviousSibling) => self.id - 1,
            _ => return nothing(),
        };
        Ok(self.other(to).into())
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        if self.id == PANEL {
            return Ok(std::ptr::null_mut());
        }
        // SAFETY: an array of two numbers, filled from two live ones. The
        // caller frees it.
        unsafe {
            let ids = SafeArrayCreateVector(VT_I4, 0, 2);
            for (i, id) in [UiaAppendRuntimeId as i32, self.id].iter().enumerate() {
                SafeArrayPutElement(ids, &(i as i32), (id as *const i32).cast())?;
            }
            Ok(ids)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let had_focus = FOCUSED.load(Ordering::SeqCst) == STRAY;
        if self.id == STRAY && had_focus && has(GONE) {
            return Err(Error::from(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32)));
        }
        let rc = match self.id {
            PANEL | PAGE => client(self.hwnd()),
            STRAY => stray(self.hwnd()),
            _ => half(self.hwnd(), false),
        };
        let mut at = POINT {
            x: rc.left,
            y: rc.top,
        };
        // SAFETY: `at` is valid for the call to change.
        let _ = unsafe { ClientToScreen(self.hwnd(), &mut at) };
        Ok(UiaRect {
            left: at.x.into(),
            top: at.y.into(),
            width: (rc.right - rc.left).into(),
            height: (rc.bottom - rc.top).into(),
        })
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        if self.id == STRAY && has(REFUSES) {
            return Err(Error::from(E_FAIL));
        }
        if self.id == PAGE && has(PAGE_LATE) || self.id == STRAY && has(LATE) {
            sleep(900);
        }
        let part = Some(WPARAM(self.id as usize));
        // SAFETY: a message to a live window of this program.
        unsafe { SendMessageW(self.hwnd(), TAKE_FOCUS, part, None) };
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(self.other(PANEL).into())
    }
}

impl IRawElementProviderFragmentRoot_Impl for Part_Impl {
    /// First what is reported there, then what is drawn there.
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        if has(SLOW_ANSWER) {
            sleep(900);
        }
        if has(HOPS) {
            FAULT.fetch_or(LOWER, Ordering::SeqCst);
        }
        let asked = ((x as i32, y as i32), Instant::now());
        let before = ASKED.lock().unwrap().replace(asked);
        let again = before
            .is_some_and(|(at, when)| at == asked.0 && when.elapsed() < Duration::from_millis(300));
        if !again {
            return Ok(self.other(STRAY).into());
        }
        let mut at = POINT::default();
        // SAFETY: `at` is valid for the call to change.
        let _ = unsafe { ClientToScreen(self.hwnd(), &mut at) };
        let lower = y as i32 - at.y >= half(self.hwnd(), true).top;
        Ok(self
            .other(if lower && !has(COVERED) {
                STRAY
            } else {
                BANNER
            })
            .into())
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        match FOCUSED.load(Ordering::SeqCst) {
            0 => nothing(),
            part => Ok(self.other(part).into()),
        }
    }
}

/// Have the main window say what happened to this part.
fn tell(hwnd: HWND, part: i32) {
    // SAFETY: a message without pointers to a live window of this program.
    unsafe {
        if let Ok(main) = GetParent(hwnd) {
            SendMessageW(main, HIT, Some(WPARAM(part as usize)), None);
        }
    }
}

/// Open a window that the main one owns over the panel. It does not come to
/// the front.
fn open_dialog(panel: HWND) {
    let mut rc = RECT::default();
    // SAFETY: plain calls on our own windows from their thread.
    unsafe {
        let _ = GetWindowRect(panel, &mut rc);
        let made = CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("DeskHawkMisplacedDialog"),
            w!("Dialog"),
            WS_POPUP | WS_BORDER,
            rc.left,
            rc.top,
            rc.right - rc.left,
            rc.bottom - rc.top,
            GetParent(panel).ok(),
            None,
            None,
            None,
        );
        if let Ok(dialog) = made {
            DIALOG_WINDOW.store(dialog.0 as usize, Ordering::SeqCst);
            let _ = ShowWindow(dialog, SW_SHOWNOACTIVATE);
        }
    }
}

fn close_dialog() {
    let dialog = DIALOG_WINDOW.swap(0, Ordering::SeqCst);
    if dialog != 0 {
        // SAFETY: our own window, on its thread.
        let _ = unsafe { DestroyWindow(HWND(dialog as *mut core::ffi::c_void)) };
    }
}

extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_LBUTTONDOWN {
        // SAFETY: plain calls on our own windows from their thread.
        unsafe {
            if let Ok(main) = GetWindow(hwnd, GW_OWNER) {
                SendMessageW(main, HIT, Some(WPARAM(DIALOG as usize)), None);
            }
        }
        return LRESULT(0);
    }
    // SAFETY: forwarded as received.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY (all blocks): plain calls on our own window from its thread.
    match msg {
        WM_GETOBJECT if lparam.0 as i32 == UiaRootObjectId => {
            let root: IRawElementProviderSimple = Part {
                panel: hwnd.0 as usize,
                id: PANEL,
            }
            .into();
            unsafe { UiaReturnRawElementProvider(hwnd, wparam, lparam, &root) }
        }
        TAKE_FOCUS => {
            let _ = unsafe { SetFocus(Some(hwnd)) };
            set_focused(wparam.0 as i32);
            let page = wparam.0 as i32 == PAGE;
            if page && has(NOTES) {
                tell(hwnd, PAGE);
            }
            if has(if page { PAGE_OPENS } else { STRAY_OPENS }) {
                open_dialog(hwnd);
            }
            LRESULT(0)
        }
        FAULTS => {
            FAULT.store(wparam.0, Ordering::SeqCst);
            close_dialog();
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            set_focused(0);
            LRESULT(0)
        }
        WM_VSCROLL => {
            *SINCE.lock().unwrap() = None;
            LRESULT(0)
        }
        WM_LBUTTONDOWN if has(MUTE) => LRESULT(0),
        WM_LBUTTONDOWN => {
            let y = (lparam.0 >> 16) as i16 as i32;
            let part = if y >= half(hwnd, true).top && !has(COVERED) {
                STRAY
            } else {
                BANNER
            };
            unsafe {
                if part == STRAY {
                    let _ = SetFocus(Some(hwnd));
                    set_focused(STRAY);
                }
            }
            tell(hwnd, part);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let dc = BeginPaint(hwnd, &mut ps);
                for (lower, name) in [(false, "Banner"), (true, "Stray")] {
                    let mut text: Vec<u16> = name.encode_utf16().collect();
                    let how = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
                    DrawTextW(dc, &mut text, &mut half(hwnd, lower), how);
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Put the panel into `main` at this place, in pixels.
pub fn create(main: HWND, (x, y, w, h): (i32, i32, i32, i32)) -> Result<()> {
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(proc),
        // SAFETY: a system brush; it is never freed.
        hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
        lpszClassName: w!("DeskHawkMisplaced"),
        ..Default::default()
    };
    // SAFETY: `class` is filled in and its strings are static; the parent is
    // our own live window.
    unsafe {
        let dialog = WNDCLASSEXW {
            lpfnWndProc: Some(dialog_proc),
            lpszClassName: w!("DeskHawkMisplacedDialog"),
            ..class
        };
        if RegisterClassExW(&class) == 0 || RegisterClassExW(&dialog) == 0 {
            return Err(Error::from(E_FAIL));
        }
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("DeskHawkMisplaced"),
            w!("Panel"),
            WS_CHILD | WS_VISIBLE,
            x,
            y,
            w,
            h,
            Some(main),
            None,
            None,
            None,
        )?;
    }
    Ok(())
}
