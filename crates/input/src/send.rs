//! Real mouse and keyboard input through `SendInput`.
//!
//! Every event carries [`INPUT_TAG`] in `dwExtraInfo`, so the guard can tell
//! DeskHawk's input from a person's. Points are physical pixels on the
//! virtual desktop; [`ensure_dpi_aware`] runs before any coordinate work.

use std::sync::OnceLock;
use std::time::Duration;

use deskhawk_core::Bounds;
use deskhawk_scene::held::{self, Cut, Down, Keyboard, Mouse, Point, RealTime, Way};
use deskhawk_scene::keys::{self, Key};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONULL};
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext,
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetDoubleClickTime, MapVirtualKeyW, SendInput, INPUT, INPUT_0,
    INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY, VK_LBUTTON, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, PostMessageW, RegisterWindowMessageW,
    WindowFromPoint, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, WHEEL_DELTA,
};

use crate::plan::{self, KeyEvent};
use crate::plan::{Scrolled, Typed};
use crate::{debug, guard, Error, ErrorCode, MouseButton, Result, INPUT_TAG};

/// Most wheel notches one `scroll_at` call sends in each direction.
const MAX_NOTCHES: u32 = 1000;
/// Keyboard events per `SendInput` call when typing text.
const TEXT_BATCH: usize = 32;
/// Pause between batches of typed text, so slow apps keep up.
const TEXT_PAUSE: Duration = Duration::from_millis(8);
/// Wheel events per `SendInput` call.
const WHEEL_BATCH: usize = 20;
/// How long the pointer rests on a point before a click or a scroll.
const HOVER: Duration = Duration::from_millis(12);
/// How far, in pixels, the pointer may end up from the point asked for.
const ARRIVAL_SLACK: i32 = 2;
/// How long the system may take to show a key it was told about as up.
const KEY_UP_SEEN: Duration = Duration::from_millis(50);

/// Make this process, or failing that this thread, per-monitor DPI aware
/// (version 2), so screen coordinates are physical pixels. Safe to call any
/// number of times from any thread.
pub fn ensure_dpi_aware() {
    static PROCESS: std::sync::Once = std::sync::Once::new();
    PROCESS.call_once(|| {
        // SAFETY: no pointers. It fails when the awareness is already fixed
        // (by a manifest or an earlier call), which the thread check below covers.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    });
    // SAFETY: plain calls about the calling thread; no pointers.
    unsafe {
        let now = GetThreadDpiAwarenessContext();
        if !AreDpiAwarenessContextsEqual(now, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).as_bool()
        {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }
}

// ------------------------------------------------------------------ sending

/// Hand events to the system. Returns how many it took.
fn send_inputs(inputs: &[INPUT]) -> usize {
    if inputs.is_empty() {
        return 0;
    }
    // SAFETY: the slice is valid for the call and the size is that of INPUT.
    unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) as usize }
}

fn refused(what: &str, took: usize, of: usize) -> Error {
    let os = windows::core::Error::from_thread();
    debug(|| format!("{what}: SendInput took {took} of {of} events: {os}"));
    Error::os(format!(
        "{what}: the system took {took} of {of} input events ({})",
        os.message()
    ))
}

fn mouse_input(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INPUT_TAG,
            },
        },
    }
}

fn key_input(ev: KeyEvent) -> INPUT {
    let (vk, scan, mut flags) = match ev {
        KeyEvent::Vk { vk, down: _ } => {
            // SAFETY: a table lookup in the keyboard layout; no pointers.
            let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
            let flags = if keys::is_extended(vk) {
                KEYEVENTF_EXTENDEDKEY
            } else {
                KEYBD_EVENT_FLAGS(0)
            };
            (vk, scan, flags)
        }
        KeyEvent::Unit { unit, down: _ } => (0, unit, KEYEVENTF_UNICODE),
    };
    let down = match ev {
        KeyEvent::Vk { down, .. } | KeyEvent::Unit { down, .. } => down,
    };
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INPUT_TAG,
            },
        },
    }
}

/// Send keyboard events. If the system takes only some of them, every key
/// that went down is released before the error is returned.
fn send_keys(events: &[KeyEvent], what: &str) -> Result<()> {
    let inputs: Vec<INPUT> = events.iter().copied().map(key_input).collect();
    let took = send_inputs(&inputs);
    if took == inputs.len() {
        return Ok(());
    }
    let err = refused(what, took, inputs.len());
    let ups: Vec<INPUT> = plan::still_down(events, took)
        .into_iter()
        .map(key_input)
        .collect();
    release(&ups);
    Err(err)
}

/// Send key-up or button-up events, trying a few times: leaving a key or a
/// button held down is worse than a short wait.
fn release(ups: &[INPUT]) {
    if ups.is_empty() {
        return;
    }
    let sent = keep_trying(5, Duration::from_millis(5), || {
        send_inputs(ups) == ups.len()
    });
    if !sent {
        debug(|| {
            format!(
                "could not release {} held key or button event(s)",
                ups.len()
            )
        });
    }
}

/// Try up to `tries` times with a pause between two tries. Did it work?
fn keep_trying(tries: usize, pause: Duration, mut attempt: impl FnMut() -> bool) -> bool {
    for i in 0..tries {
        if i > 0 {
            std::thread::sleep(pause);
        }
        if attempt() {
            return true;
        }
    }
    false
}

/// Is this key or mouse button down, as far as the system says?
fn is_down(vk: u16) -> bool {
    // SAFETY: a plain query; no pointers. The top bit means down.
    (unsafe { GetAsyncKeyState(i32::from(vk)) }) < 0
}

/// Does input of ours reach this window? Input and posted messages go only to
/// programs with equal or lower rights. Of input that does not arrive the
/// system says nothing, a posted message it refuses with an error. It has to
/// be a message of our own: windows with higher rights take `WM_NULL` all the
/// same (measured).
fn takes_input(window: HWND) -> bool {
    let ask = own_message();
    // With no window the message would go to this very thread, and with no
    // number it would be `WM_NULL`.
    // SAFETY: nobody but us knows the message; no pointers travel.
    !window.is_invalid()
        && ask != 0
        && unsafe { PostMessageW(Some(window), ask, WPARAM(0), LPARAM(0)) }.is_ok()
}

/// The number of the message that [`takes_input`] posts, the same for this
/// name until the person signs out. 0 when the system gave none.
fn own_message() -> u32 {
    static OWN: OnceLock<u32> = OnceLock::new();
    // SAFETY: the name is a constant that ends in a zero.
    *OWN.get_or_init(|| unsafe { RegisterWindowMessageW(w!("DeskHawk.DoesInputArrive")) })
}

/// Does input sent now reach the window in front? The pointer can be asked
/// for only on the desktop that gets the input, which is another one while a
/// UAC prompt or the lock screen is up.
fn front_takes_input() -> bool {
    // SAFETY: plain query.
    pointer().is_some() && takes_input(unsafe { GetForegroundWindow() })
}

/// Asked before a step presses something that it holds down: where our input
/// does not arrive, the release would not either.
fn ready() -> Result<()> {
    if front_takes_input() {
        return Ok(());
    }
    Err(Error::new(
        ErrorCode::NoAccess,
        "input would not arrive now: the window in front runs as administrator, \
         a UAC prompt or the lock screen is up, or no window is in front",
    ))
}

/// As [`ready`], about the window at the point: a press brings it to the
/// front, and then the release has to arrive there.
fn ready_at(at: Point) -> Result<()> {
    // SAFETY: plain query; the point is passed by value.
    if takes_input(unsafe { WindowFromPoint(POINT { x: at.0, y: at.1 }) }) {
        return Ok(());
    }
    Err(Error::new(
        ErrorCode::NoAccess,
        "input would not arrive there: the window runs as administrator",
    ))
}

/// Is what was held up now? The system can drop input without a word, so it
/// counts only when it was seen down before and up after, or when nothing
/// stands in the way of input.
fn came_up(seen_down: bool, taken: bool, seen_up: bool, reaches: impl FnOnce() -> bool) -> bool {
    taken && seen_up && (seen_down || reaches())
}

/// Let go of a key or a button that a step holds, and do not give up: left
/// down, it would be down for the person too. An error says that it still
/// may be; a thread goes on trying, for example until a UAC prompt is gone.
/// `theirs` tells whether the person has taken the key over, in which case
/// it comes up when they let go.
fn let_go(vk: u16, up: INPUT, theirs: impl Fn() -> bool + Send + 'static) -> Result<()> {
    let mut again = false;
    let mut attempt = move || {
        if theirs() {
            return true;
        }
        let seen_down = is_down(vk);
        // Up by now, through the person's own click for one. Another release
        // would only pull the pointer out of their hand.
        if again && !seen_down && front_takes_input() {
            return true;
        }
        again = true;
        let taken = send_inputs(&[up]) == 1;
        let polls = KEY_UP_SEEN.as_millis() as usize / 2;
        let seen_up = keep_trying(polls, Duration::from_millis(2), || !is_down(vk));
        came_up(seen_down, taken, seen_up, front_takes_input)
    };
    // Counted from before the first try, so that the program stays up.
    let down = Down::new();
    if keep_trying(3, Duration::from_millis(10), &mut attempt) {
        return Ok(());
    }
    debug(|| format!("key or button {vk:#x} may still be down; trying on"));
    let _ = std::thread::Builder::new()
        .name("deskhawk-let-go".into())
        .spawn(move || {
            let _down = down;
            // Ten minutes.
            keep_trying(4000, Duration::from_millis(100), attempt);
        });
    Err(Error::os("the system did not take the release"))
}

// -------------------------------------------------------------------- mouse

/// The absolute-input coordinates of a screen point, or `Invalid` when the
/// point is on no screen.
pub fn absolute(x: i32, y: i32) -> Result<(i32, i32)> {
    ensure_dpi_aware();
    // SAFETY: plain queries; the point is passed by value.
    let (on_screen, left, top, width, height) = unsafe {
        (
            !MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_invalid(),
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if !on_screen || width <= 0 || height <= 0 {
        return Err(Error::invalid(format!(
            "the point {x},{y} is not on any screen"
        )));
    }
    Ok((
        plan::abs_coord(x, left, width),
        plan::abs_coord(y, top, height),
    ))
}

const MOVE_ABSOLUTE: MOUSE_EVENT_FLAGS =
    MOUSE_EVENT_FLAGS(MOUSEEVENTF_MOVE.0 | MOUSEEVENTF_ABSOLUTE.0 | MOUSEEVENTF_VIRTUALDESK.0);

fn pointer() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: `p` outlives the call.
    unsafe { GetCursorPos(&mut p) }.ok().map(|_| (p.x, p.y))
}

/// A button that is down before we press one is the person's, even when they
/// hold it still: a move would pull along what they drag, a click drop it.
pub fn no_button_down() -> Result<()> {
    if [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .iter()
        .any(|vk| is_down(vk.0))
    {
        return Err(Error::refused("a mouse button is already down"));
    }
    Ok(())
}

/// Move the pointer, with no button down, and check that it arrived.
pub fn move_to(x: i32, y: i32) -> Result<()> {
    let (ax, ay) = absolute(x, y)?;
    no_button_down()?;
    let input = [mouse_input(ax, ay, 0, MOVE_ABSOLUTE)];
    if send_inputs(&input) != 1 {
        return Err(refused("move_to", 0, 1));
    }
    // The system applies the move a moment after taking it. Wait for it, so a
    // click that follows cannot land somewhere else.
    let mut at = None;
    for _ in 0..40 {
        at = pointer();
        match at {
            Some((px, py))
                if (px - x).abs() <= ARRIVAL_SLACK && (py - y).abs() <= ARRIVAL_SLACK =>
            {
                return Ok(())
            }
            _ => std::thread::sleep(Duration::from_millis(2)),
        }
    }
    Err(Error::os(match at {
        Some((px, py)) => format!("the pointer did not reach {x},{y}; it is at {px},{py}"),
        None => format!("the pointer did not reach {x},{y}"),
    }))
}

/// Rest the pointer on the point. It comes from `beside`, a point next to
/// it, so that the app sees it move even if it was there already.
pub fn hover(at: Point, beside: Point) -> Result<()> {
    absolute(at.0, at.1)?;
    // A point at the edge of the screen may have none beside it.
    let _ = move_to(beside.0, beside.1);
    std::thread::sleep(HOVER);
    move_to(at.0, at.1)
}

/// A button of the mouse itself.
#[derive(Clone, Copy)]
struct Button {
    down: MOUSE_EVENT_FLAGS,
    up: MOUSE_EVENT_FLAGS,
    vk: VIRTUAL_KEY,
}

/// The button to send for a button, honouring the "swap primary and
/// secondary buttons" setting: injected events name physical buttons.
fn physical(button: MouseButton) -> Button {
    // SAFETY: plain query.
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    let (down, up, vk) = match (button, swapped) {
        (MouseButton::Left, false) | (MouseButton::Right, true) => {
            (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, VK_LBUTTON)
        }
        (MouseButton::Right, false) | (MouseButton::Left, true) => {
            (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, VK_RBUTTON)
        }
        (MouseButton::Middle, _) => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, VK_MBUTTON),
    };
    Button { down, up, vk }
}

/// Move the pointer to the point and click `count` times (1 to 3).
pub fn click_at(x: i32, y: i32, button: MouseButton, count: u8) -> Result<()> {
    click_with(x, y, button, count, &[])
}

/// [`click_at`] with these modifiers down around the clicks.
pub fn click_with(x: i32, y: i32, button: MouseButton, count: u8, with: &[Key]) -> Result<()> {
    click_telling(x, y, button, count, with, &|| ())
}

/// [`click_with`], calling `goes_out` right before the first press.
pub fn click_telling(
    x: i32,
    y: i32,
    button: MouseButton,
    count: u8,
    with: &[Key],
    goes_out: &dyn Fn(),
) -> Result<()> {
    if !(1..=3).contains(&count) {
        return Err(Error::invalid(format!(
            "click count must be 1, 2 or 3, not {count}"
        )));
    }
    let (ax, ay) = absolute(x, y)?;
    move_to(x, y)?;
    std::thread::sleep(HOVER);

    let Button { down, up, .. } = physical(button);
    // The press carries the point again, so it lands there even if the
    // pointer was nudged since the move. Down and up go in one call so no
    // other input can come between them and turn the click into a drag.
    let click = [
        mouse_input(ax, ay, 0, MOVE_ABSOLUTE | down),
        mouse_input(0, 0, 0, up),
    ];
    // Well inside the double-click time, whatever it is set to.
    // SAFETY: plain query.
    let gap = Duration::from_millis((unsafe { GetDoubleClickTime() } as u64 / 6).clamp(10, 60));
    let clicks = || {
        // No button is down yet, and `with_modifiers` lets go of the keys when
        // this panics.
        goes_out();
        for i in 0..count {
            if i > 0 {
                std::thread::sleep(gap);
            }
            let took = send_inputs(&click);
            if took != click.len() {
                let err = refused("click_at", took, click.len());
                if took == 1 {
                    release(&click[1..]);
                }
                return Err(err);
            }
        }
        Ok(())
    };
    if !with.is_empty() {
        ready_at((x, y))?;
    }
    // The pointer is there by now, so they are down for the clicks only.
    held::with_modifiers(&Board, &vks(with), &RealTime::new(), clicks)
}

impl Button {
    /// Move to the point, and do this with the button, in one event.
    fn send(&self, at: Point, button: MOUSE_EVENT_FLAGS) -> Result<()> {
        let (ax, ay) = absolute(at.0, at.1)?;
        let input = [mouse_input(ax, ay, 0, MOVE_ABSOLUTE | button)];
        if send_inputs(&input) == 1 {
            Ok(())
        } else {
            Err(refused("drag", 0, 1))
        }
    }
}

impl Mouse for Button {
    fn go_to(&self, at: Point) -> Result<()> {
        move_to(at.0, at.1)?;
        std::thread::sleep(HOVER);
        Ok(())
    }

    fn ready(&self, at: Point) -> Result<()> {
        ready()?;
        ready_at(at)
    }

    fn press(&self, at: Point) -> Result<()> {
        self.send(at, self.down)
    }

    fn drag_to(&self, at: Point) -> Result<()> {
        match self.send(at, MOUSE_EVENT_FLAGS(0)) {
            // Between two screens of different height a way can leave both.
            // The pointer waits until it is on one again.
            Err(e) if e.code == ErrorCode::Invalid => Ok(()),
            sent => sent,
        }
    }

    fn release(&self, at: Point) -> Result<()> {
        // On no screen (any more): let go where the pointer is.
        let up = match absolute(at.0, at.1) {
            Ok((ax, ay)) => mouse_input(ax, ay, 0, MOVE_ABSOLUTE | self.up),
            Err(_) => mouse_input(0, 0, 0, self.up),
        };
        let_go(self.vk.0, up, || false)
    }
}

/// Drag along the way with this button. See [`held::drag`].
pub fn drag(
    way: &Way,
    button: MouseButton,
    clear: &dyn Fn() -> Result<()>,
    bounds: &dyn Bounds,
    begins: &dyn Fn() -> Result<()>,
    lands: &dyn Fn() -> Result<()>,
) -> std::result::Result<(), Cut> {
    for (x, y) in way.points() {
        absolute(*x, *y).map_err(Cut::before)?;
    }
    held::drag(
        &physical(button),
        way,
        &RealTime::new(),
        clear,
        bounds,
        begins,
        lands,
    )
}

/// Turn the wheel at the point. Positive `dy` scrolls down, positive `dx`
/// scrolls right; the unit is one wheel notch.
pub fn scroll_at(x: i32, y: i32, dx: i32, dy: i32) -> Result<()> {
    scroll_at_while(x, y, dx, dy, &mut || true).map(|_| ())
}

/// [`scroll_at`], asking `keep_going` before every batch of notches after
/// the first. When it says no, the rest is not sent.
pub fn scroll_at_while(
    x: i32,
    y: i32,
    dx: i32,
    dy: i32,
    keep_going: &mut dyn FnMut() -> bool,
) -> Result<Scrolled> {
    if dx.unsigned_abs() > MAX_NOTCHES || dy.unsigned_abs() > MAX_NOTCHES {
        return Err(Error::invalid(format!(
            "scroll of more than {MAX_NOTCHES} notches"
        )));
    }
    move_to(x, y)?;
    if dx == 0 && dy == 0 {
        return Ok(Scrolled {
            notches: 0,
            interrupted: false,
        });
    }
    std::thread::sleep(HOVER);

    let notch = WHEEL_DELTA as i32;
    let mut events = Vec::with_capacity((dx.abs() + dy.abs()) as usize);
    // A positive wheel delta turns the wheel away from the person, which
    // scrolls up; scrolling down is a negative delta.
    for _ in 0..dy.abs() {
        events.push(mouse_input(0, 0, -dy.signum() * notch, MOUSEEVENTF_WHEEL));
    }
    // For the horizontal wheel a positive delta scrolls right.
    for _ in 0..dx.abs() {
        events.push(mouse_input(0, 0, dx.signum() * notch, MOUSEEVENTF_HWHEEL));
    }
    let batches: Vec<(&[INPUT], usize)> =
        events.chunks(WHEEL_BATCH).map(|b| (b, b.len())).collect();
    let (notches, interrupted) = run_batches(
        &batches,
        keep_going,
        &mut |batch: &&[INPUT]| {
            let took = send_inputs(batch);
            if took == batch.len() {
                Ok(())
            } else {
                Err(refused("scroll_at", took, batch.len()))
            }
        },
        &mut || std::thread::sleep(Duration::from_millis(5)),
    )?;
    Ok(Scrolled {
        notches,
        interrupted,
    })
}

/// Send batches one after another with a pause between them, asking
/// `keep_going` before every batch after the first. Each batch is whole (no
/// key or button is left down at its end), so stopping between two leaves
/// nothing held. Returns how many units (the second of each pair) went out
/// and whether `keep_going` ended it early.
fn run_batches<B>(
    batches: &[(B, usize)],
    keep_going: &mut dyn FnMut() -> bool,
    send: &mut dyn FnMut(&B) -> Result<()>,
    pause: &mut dyn FnMut(),
) -> Result<(usize, bool)> {
    let mut sent = 0;
    for (i, (batch, units)) in batches.iter().enumerate() {
        // Asked after the pause, right before the batch goes out.
        if i > 0 {
            pause();
            if !keep_going() {
                return Ok((sent, true));
            }
        }
        send(batch)?;
        sent += units;
    }
    Ok((sent, false))
}

// ----------------------------------------------------------------- keyboard

/// Type text into whatever has keyboard focus, as Unicode keystrokes.
pub fn type_text(text: &str) -> Result<()> {
    type_text_while(text, &mut || true).map(|_| ())
}

/// [`type_text`], asking `keep_going` before every batch of keys after the
/// first. When it says no, typing ends between two characters, with no key
/// held down, and the rest of the text is not sent.
pub fn type_text_while(text: &str, keep_going: &mut dyn FnMut() -> bool) -> Result<Typed> {
    let batches = counted_text_batches(text, TEXT_BATCH);
    let (sent, interrupted) = run_batches(
        &batches,
        keep_going,
        &mut |batch: &Vec<KeyEvent>| send_keys(batch, "type_text"),
        &mut || std::thread::sleep(TEXT_PAUSE),
    )?;
    Ok(Typed { sent, interrupted })
}

/// The batches of [`plan::text_batches`], each with the number of characters
/// it types. A character with no events of its own (`\r`) counts with the
/// batch after it, or with the last one at the end of the text.
fn counted_text_batches(text: &str, max_events: usize) -> Vec<(Vec<KeyEvent>, usize)> {
    let mut chars = text.chars();
    let mut one = Vec::with_capacity(4);
    let mut counted: Vec<(Vec<KeyEvent>, usize)> = plan::text_batches(text, max_events)
        .into_iter()
        .map(|batch| {
            // Batches never split a character: walk the text until this
            // batch's events are used up.
            let mut left = batch.len();
            let mut n = 0;
            while left > 0 {
                let Some(c) = chars.next() else { break };
                one.clear();
                plan::char_events(c, &mut one);
                left = left.saturating_sub(one.len());
                n += 1;
            }
            (batch, n)
        })
        .collect();
    let rest = chars.count();
    if rest > 0 {
        match counted.last_mut() {
            Some((_, n)) => *n += rest,
            // Nothing to send at all, yet the characters count as typed.
            None => counted.push((Vec::new(), rest)),
        }
    }
    counted
}

/// Press a chord: modifiers down in order, key down and up, modifiers up in
/// reverse, as one uninterrupted run of events.
pub fn press(chord: &str) -> Result<()> {
    let keys = keys::parse_chord(chord)?;
    send_keys(&plan::chord_events(&keys), "press")
}

/// The keyboard, key by key, for the steps that hold keys down.
struct Board;

/// The key that goes down for this virtual key. For a modifier it is the
/// left one, and the hook names it so.
fn pressed_key(vk: u16) -> u16 {
    match vk {
        keys::VK_CONTROL => VK_LCONTROL.0,
        keys::VK_SHIFT => VK_LSHIFT.0,
        keys::VK_MENU => VK_LMENU.0,
        other => other,
    }
}

fn vks(keys: &[Key]) -> Vec<u16> {
    keys.iter().map(|k| k.vk).collect()
}

impl Keyboard for Board {
    type Key = u16;

    /// For a modifier, either side counts.
    fn is_down(&self, vk: u16) -> bool {
        is_down(vk) || (vk == keys::VK_LWIN && is_down(keys::VK_RWIN))
    }

    fn ready(&self) -> Result<()> {
        ready()
    }

    fn press(&self, vk: u16) -> Result<()> {
        guard::forget_key(pressed_key(vk));
        send_keys(&[KeyEvent::Vk { vk, down: true }], "hold")
    }

    fn release(&self, vk: u16) -> Result<()> {
        let key = pressed_key(vk);
        let up = key_input(KeyEvent::Vk { vk, down: false });
        let_go(key, up, move || guard::persons_key(key))
    }

    fn persons(&self, vk: u16) -> bool {
        guard::persons_key(pressed_key(vk))
    }
}

/// Keep a chord down for `time`. See [`held::hold`].
pub fn hold(
    keys: &[Key],
    time: Duration,
    clear: &dyn Fn() -> Result<()>,
    bounds: &dyn Bounds,
    begins: &dyn Fn() -> Result<()>,
) -> std::result::Result<(), Cut> {
    let clock = RealTime::new();
    held::hold(&Board, &vks(keys), time, &clock, clear, bounds, begins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, PeekMessageW, HWND_MESSAGE, MSG, PM_REMOVE,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    #[test]
    fn trying_ends_with_the_first_success_or_the_last_try() {
        let run = |tries, works_at| {
            let mut n = 0;
            let done = keep_trying(tries, Duration::ZERO, || {
                n += 1;
                n == works_at
            });
            (done, n)
        };
        assert_eq!(run(5, 1), (true, 1));
        assert_eq!(run(5, 3), (true, 3));
        assert_eq!(run(5, 9), (false, 5));
        assert_eq!(run(0, 1), (false, 0));
    }

    #[test]
    fn a_release_counts_only_when_the_key_is_known_to_be_up() {
        // Seen down, then up: whatever is in front, it worked.
        assert!(came_up(true, true, true, || false));
        // Never seen down: the state may not be readable at all.
        assert!(!came_up(false, true, true, || false));
        assert!(came_up(false, true, true, || true));
        // Not taken, or still down.
        assert!(!came_up(true, false, true, || true));
        assert!(!came_up(true, true, false, || true));
    }

    #[test]
    fn a_window_is_asked_for_input_with_a_message_of_our_own() {
        // Windows with higher rights take the system's own `WM_NULL` too.
        const REGISTERED: std::ops::RangeInclusive<u32> = 0xC000..=0xFFFF;
        assert!(REGISTERED.contains(&own_message()));
        // On no screen: it gets only what is posted to it.
        // SAFETY: the class name is a constant; the window is destroyed below.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .unwrap();
        assert!(takes_input(window));
        let mut got = MSG::default();
        // SAFETY: `got` outlives the call, and the window is of this thread.
        let came = unsafe { PeekMessageW(&mut got, Some(window), 0, 0, PM_REMOVE) };
        assert!(came.as_bool() && REGISTERED.contains(&got.message));
        // SAFETY: a window of this thread.
        unsafe { DestroyWindow(window) }.unwrap();
        // No is the answer where there is no window (any more).
        assert!(!takes_input(window));
        assert!(!takes_input(HWND::default()));
    }

    #[test]
    fn a_modifier_is_watched_on_the_side_that_is_pressed() {
        let of = |chord: &str| pressed_key(keys::parse_chord(chord).unwrap()[0].vk);
        assert_eq!(of("shift"), 0xA0);
        assert_eq!(of("ctrl"), 0xA2);
        assert_eq!(of("alt"), 0xA4);
        assert_eq!(of("win"), 0x5B);
        assert_eq!(of("space"), 0x20);
    }

    #[test]
    fn typed_batches_count_characters_and_keep_every_event() {
        let text = "h\u{e9}llo\r\nw\u{1F600}rld\t!";
        let batches = counted_text_batches(text, 4);
        assert_eq!(
            batches.iter().map(|(_, n)| n).sum::<usize>(),
            text.chars().count()
        );
        let events: Vec<KeyEvent> = batches
            .iter()
            .flat_map(|(b, _)| b.iter().copied())
            .collect();
        let plain: Vec<KeyEvent> = plan::text_batches(text, 4).into_iter().flatten().collect();
        assert_eq!(events, plain);
        for (batch, n) in &batches {
            assert!(
                *n >= 1 && batch.len() <= 4,
                "{n} characters in {} events",
                batch.len()
            );
        }
        // Two characters of two events each fill a batch of four.
        assert_eq!(
            counted_text_batches("abcde", 4)
                .iter()
                .map(|(_, n)| *n)
                .collect::<Vec<_>>(),
            [2, 2, 1]
        );
        // Characters with no events of their own still count.
        assert_eq!(
            counted_text_batches("ab\r", 4)
                .iter()
                .map(|(_, n)| *n)
                .collect::<Vec<_>>(),
            [3]
        );
        let only_returns = counted_text_batches("\r\r", 4);
        assert_eq!(only_returns.len(), 1);
        assert!(only_returns[0].0.is_empty());
        assert_eq!(only_returns[0].1, 2);
        assert!(counted_text_batches("", 4).is_empty());
    }

    /// Runs `run_batches` over batches of 3 units each and returns what it
    /// returned, how often it asked, paused and sent.
    fn run(
        count: usize,
        answers: &[bool],
        fail_at: Option<usize>,
    ) -> (Result<(usize, bool)>, usize, usize, Vec<usize>) {
        let batches: Vec<(usize, usize)> = (0..count).map(|i| (i, 3)).collect();
        let mut asked = 0;
        let mut paused = 0;
        let mut sent = Vec::new();
        let result = run_batches(
            &batches,
            &mut || {
                asked += 1;
                answers.get(asked - 1).copied().unwrap_or(true)
            },
            &mut |b: &usize| {
                if Some(*b) == fail_at {
                    return Err(Error::os("refused"));
                }
                sent.push(*b);
                Ok(())
            },
            &mut || paused += 1,
        );
        (result, asked, paused, sent)
    }

    #[test]
    fn batches_all_go_out_when_nothing_says_stop() {
        let (result, asked, paused, sent) = run(4, &[], None);
        assert_eq!(result.unwrap(), (12, false));
        // Asked before every batch after the first, after its pause.
        assert_eq!((asked, paused), (3, 3));
        assert_eq!(sent, [0, 1, 2, 3]);
        // One batch: nothing to ask.
        let (result, asked, paused, _) = run(1, &[false], None);
        assert_eq!(result.unwrap(), (3, false));
        assert_eq!((asked, paused), (0, 0));
        let (result, asked, _, sent) = run(0, &[], None);
        assert_eq!(result.unwrap(), (0, false));
        assert_eq!(asked, 0);
        assert!(sent.is_empty());
    }

    #[test]
    fn a_no_ends_the_run_between_two_batches() {
        let (result, asked, _, sent) = run(5, &[true, false], None);
        assert_eq!(result.unwrap(), (6, true));
        assert_eq!(asked, 2);
        assert_eq!(sent, [0, 1]);
        // A no before the second batch: only the first went out.
        let (result, _, _, sent) = run(5, &[false], None);
        assert_eq!(result.unwrap(), (3, true));
        assert_eq!(sent, [0]);
    }

    #[test]
    fn a_failed_batch_is_an_error_and_ends_the_run() {
        let (result, _, _, sent) = run(5, &[], Some(2));
        assert_eq!(result.unwrap_err().message, "refused");
        assert_eq!(sent, [0, 1]);
    }
}
