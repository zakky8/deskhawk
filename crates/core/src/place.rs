//! Monitors, and where one window stands on them: the rules behind
//! `displays`, `look screen <n>`, `resize`, `move`, `maximize`, `minimize`
//! and `restore`.
//!
//! Every backend and every pretend desktop goes through this code, so the
//! rules are the same on each system. What differs is behind [`Windowing`]:
//! how a system lists its monitors, tells where a window is and is asked to
//! change that.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{Effect, Error, ErrorCode, Rect, Result, Step, WindowInfo};
use crate::{MAX_DRAG_MS, MAX_HOLD_MS, MAX_PASTE_MS, MAX_WAIT_MS};

/// The part of a title bar that has to stay on one monitor after a `move`
/// or a `resize`, in points: wide and high enough to take the window by.
pub const TITLE_W: i32 = 120;
pub const TITLE_H: i32 = 24;
/// The farthest a window can be asked to go, and the largest it can be
/// asked to become, in screen coordinates.
pub const MAX_COORDINATE: i32 = 1_000_000;

/// What a window or menu step can take at the longest, waiting for the
/// person to pause and reading a slow window afterwards included.
pub const NEEDS_MS: u64 = 25_000;
/// The last request of a window step goes out this long after it began, the
/// wait for the person included, or not at all.
const TIME: Duration = Duration::from_millis(10_000);
/// How often the window is looked at meanwhile.
const POLL: Duration = Duration::from_millis(25);
/// What was asked for has to stay this long before it counts.
const STAYS: Duration = Duration::from_millis(60);
/// A window that went somewhere else and stays there this long is not
/// waited for any longer.
const SETTLED: Duration = Duration::from_millis(400);
/// A `move` that ends this close to the place asked for is asked for once
/// more: a window's borders can differ from one monitor to the next.
const NEAR: u32 = 64;
/// How long a window that was minimized gets to come back before its menus
/// are used, and how long it has to stand still then: a system can put it
/// back step by step.
const COMES_BACK: Duration = Duration::from_millis(1500);
const STANDS: Duration = Duration::from_millis(150);
/// Said of a program that took the request and is silent since then.
const MAY_STILL: &str = "; its program does not answer and may still do it";

/// May the step at `index` of a call still start, this long after the call
/// began? What a window or menu step takes is known only once it is done. So
/// in a call that has one, no such step starts that could end after 45
/// seconds, and after one no wait, hold, drag or paste either. In any other
/// call the steps have their own limits.
pub fn fits_in_call(steps: &[Step], index: usize, since_call: Duration) -> Result<()> {
    let Some(most) = most_in_call(steps, index) else {
        return Ok(());
    };
    if since_call.as_millis() + u128::from(most) <= u128::from(MAX_WAIT_MS) {
        return Ok(());
    }
    let seconds = |ms: u128| ms as f64 / 1000.0;
    Err(Error::refused(format!(
        "this call has run for {:.1} s and this step can take {} s, together more than the {} s of one call; send this step, and those after it that did not run, in another call",
        seconds(since_call.as_millis()),
        seconds(most.into()),
        seconds(MAX_WAIT_MS.into()),
    )))
}

/// How much longer the step at `index` may still wait before it starts, by the
/// rule of [`fits_in_call`]. `None` when it has no such limit.
pub fn time_left_in_call(steps: &[Step], index: usize, since_call: Duration) -> Option<Duration> {
    let latest = MAX_WAIT_MS.saturating_sub(most_in_call(steps, index)?);
    Some(Duration::from_millis(latest).saturating_sub(since_call))
}

/// What the step at `index` can take of its call at the longest, in
/// milliseconds. `None` when it has its own limit only.
fn most_in_call(steps: &[Step], index: usize) -> Option<u64> {
    let bound = |step: &Step| matches!(step, Step::Arrange { .. } | Step::Menu { .. });
    let (before, step) = (&steps[..index], &steps[index]);
    match step {
        step if bound(step) => Some(NEEDS_MS),
        _ if !before.iter().any(bound) => None,
        Step::Wait { ms } | Step::WaitFor { timeout_ms: ms, .. } => Some((*ms).min(MAX_WAIT_MS)),
        Step::Hold { ms, .. } => Some((*ms).min(MAX_HOLD_MS)),
        Step::Drag { .. } => Some(MAX_DRAG_MS),
        Step::Paste { .. } => Some(MAX_PASTE_MS),
        _ => None,
    }
}

/// An error once a window step has run for too long to ask for anything
/// more: a slow program can take a second for each answer.
pub fn in_time(elapsed: Duration) -> Result<()> {
    if elapsed >= TIME {
        return Err(Error::timeout(format!(
            "the program took too long to answer: a window step has {} seconds to ask for the change",
            TIME.as_secs()
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------- monitors

/// One monitor.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Display {
    /// 1 is the main monitor. The others follow from left to right.
    pub number: u32,
    /// In the same coordinates as every other rectangle.
    pub rect: Rect,
    /// Pixels to a point: 1.0 at 100%, 2.0 at 200%.
    pub scale: f64,
    pub main: bool,
}

/// Number the monitors a system reports as (rectangle, scale, is it the
/// main one). Monitors that show the same picture count once. A system that
/// names no main monitor gets the one that holds the point 0,0, or else the
/// first from the left.
pub fn number_displays(found: impl IntoIterator<Item = (Rect, f64, bool)>) -> Vec<Display> {
    let mut list: Vec<(Rect, f64, bool)> = Vec::new();
    for (rect, scale, main) in found {
        if rect.is_empty() {
            continue;
        }
        let scale = if scale.is_finite() && (0.25..=16.0).contains(&scale) {
            scale
        } else {
            1.0
        };
        match list.iter_mut().find(|(known, ..)| *known == rect) {
            // What is said of the main one counts for its picture.
            Some(known) if main && !known.2 => *known = (rect, scale, true),
            Some(_) => {}
            None => list.push((rect, scale, main)),
        }
    }
    list.sort_by_key(|(rect, ..)| (rect.x, rect.y));
    let main = list
        .iter()
        .position(|(_, _, main)| *main)
        .or_else(|| list.iter().position(|(rect, ..)| rect.contains(0, 0)))
        .unwrap_or(0);
    if main < list.len() {
        let first = list.remove(main);
        list.insert(0, first);
    }
    list.into_iter()
        .zip(1u32..)
        .map(|((rect, scale, _), number)| Display {
            number,
            rect,
            scale,
            main: number == 1,
        })
        .collect()
}

/// The monitor with this number. The error names the numbers there are.
pub fn numbered(list: &[Display], number: u32) -> Result<Display> {
    if let Some(found) = list.iter().find(|d| d.number == number) {
        return Ok(*found);
    }
    let there: Vec<String> = list.iter().map(|d| d.number.to_string()).collect();
    Err(Error::not_found(if there.is_empty() {
        format!("there is no monitor {number}; the system lists none")
    } else {
        format!(
            "there is no monitor {number}; the numbers there are: {}",
            there.join(", ")
        )
    }))
}

/// Why a step for a window or a menu ends when a mouse button is down before
/// it acts. The person holds it, and that is use of the mouse even when they
/// hold it so still that no event tells of it.
pub fn button_held() -> Error {
    Error::new(ErrorCode::Paused, "a mouse button is held down")
}

/// Real input goes only to a point that is on a monitor. For any other the
/// system puts the pointer at the nearest edge, where something else is. `r`
/// is the element that has this point as its middle, for the refusal.
pub fn on_a_monitor(list: &[Display], at: (i32, i32), r: Option<&str>) -> Result<()> {
    if list.iter().any(|d| d.rect.contains(at.0, at.1)) {
        return Ok(());
    }
    Err(match r {
        Some(r) => Error::refused(format!(
            "the middle of {r} is on no monitor; move its window, or use invoke, set or toggle"
        )),
        None => Error::invalid(format!("{},{} is on no monitor", at.0, at.1)),
    })
}

// ----------------------------------------------------------------- windows

/// What a step does to one window as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arrange {
    /// Give the window this size. Its corner is not moved by the step, but a
    /// system can put it elsewhere.
    Resize {
        w: i32,
        h: i32,
    },
    /// Put its top left corner here. Its size stays.
    Move {
        x: i32,
        y: i32,
    },
    Maximize,
    Minimize,
    /// Back from minimized or maximized.
    Restore,
}

impl Arrange {
    /// The step as it is logged, `window` being how the window was named.
    pub fn echo(&self, window: &str) -> String {
        match self {
            Arrange::Resize { w, h } => format!("resize {window} {w}x{h}"),
            Arrange::Move { x, y } => format!("move {window} {x},{y}"),
            Arrange::Maximize => format!("maximize {window}"),
            Arrange::Minimize => format!("minimize {window}"),
            Arrange::Restore => format!("restore {window}"),
        }
    }

    /// Refuse a size or a place no desktop has, for steps that did not come
    /// through the command line's own checks.
    pub fn check(&self) -> Result<()> {
        match *self {
            Arrange::Resize { w, h } => {
                if (1..=MAX_COORDINATE).contains(&w) && (1..=MAX_COORDINATE).contains(&h) {
                    Ok(())
                } else {
                    Err(Error::invalid(format!(
                        "a size is two whole numbers from 1 to {MAX_COORDINATE}"
                    )))
                }
            }
            Arrange::Move { x, y } => {
                let fits = -MAX_COORDINATE..=MAX_COORDINATE;
                if fits.contains(&x) && fits.contains(&y) {
                    Ok(())
                } else {
                    Err(Error::invalid(format!(
                        "a position is two whole numbers from -{MAX_COORDINATE} to {MAX_COORDINATE}"
                    )))
                }
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowState {
    Normal,
    Maximized,
    Minimized,
}

/// Where a window is and how it is shown, as the system tells it now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub state: WindowState,
    /// The rectangle `windows` lists.
    pub rect: Rect,
    /// The rectangle with the title bar and the borders around the window.
    /// The same as `rect` where `rect` already holds them.
    pub frame: Rect,
}

impl Place {
    pub fn new(state: WindowState, rect: Rect) -> Self {
        Self {
            state,
            rect,
            frame: rect,
        }
    }

    /// The frame of the window with its rectangle at `rect` instead.
    fn frame_at(&self, rect: &Rect) -> Rect {
        Rect::new(
            rect.x
                .saturating_add(self.frame.x.saturating_sub(self.rect.x)),
            rect.y
                .saturating_add(self.frame.y.saturating_sub(self.rect.y)),
            rect.w
                .saturating_add(self.frame.w.saturating_sub(self.rect.w)),
            rect.h
                .saturating_add(self.frame.h.saturating_sub(self.rect.h)),
        )
    }

    fn text(&self) -> String {
        match self.state {
            WindowState::Normal => format!("normal {}", rect_text(&self.rect)),
            WindowState::Maximized => format!("maximized {}", rect_text(&self.rect)),
            // Where a minimized window would be says nothing about what shows.
            WindowState::Minimized => "minimized".to_string(),
        }
    }
}

fn rect_text(r: &Rect) -> String {
    format!("[{},{} {}x{}]", r.x, r.y, r.w, r.h)
}

// ---------------------------------------------------------- the title bar

/// `at` moved by the way from `from` to `to`. A program can say anything
/// about its own window, so this stops at the last number there is.
fn moved(at: i32, from: i32, to: i32) -> i32 {
    let there = i64::from(at) + i64::from(to) - i64::from(from);
    there.clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

/// How far apart two pairs of numbers are, to tell which is nearer.
fn apart(a: (i32, i32), b: (i32, i32)) -> u128 {
    let square = |a: i32, b: i32| u128::from(a.abs_diff(b)).pow(2);
    square(a.0, b.0) + square(a.1, b.1)
}

/// The size in this monitor's coordinates of what has to stay visible.
/// Where coordinates are pixels, a point is `scale` of them.
fn title_part(display: &Display, in_pixels: bool) -> (i32, i32) {
    let unit = if in_pixels { display.scale } else { 1.0 };
    let size = |points: i32| (f64::from(points) * unit).ceil() as i32;
    (size(TITLE_W), size(TITLE_H))
}

/// Is enough of the title bar of a window with this frame on one monitor?
/// A window that is itself smaller than that has to show its whole bar.
pub fn title_shows(frame: &Rect, displays: &[Display], in_pixels: bool) -> bool {
    displays.iter().any(|d| {
        let (w, h) = title_part(d, in_pixels);
        let (w, h) = (i64::from(w.min(frame.w)), i64::from(h.min(frame.h)));
        let (left, top) = (i64::from(frame.x), i64::from(frame.y));
        let (from, below) = (i64::from(d.rect.x), i64::from(d.rect.y));
        let shown = (left + i64::from(frame.w)).min(from + i64::from(d.rect.w)) - left.max(from);
        shown >= w && top >= below && top + h <= below + i64::from(d.rect.h)
    })
}

/// The place closest to `frame` at which enough of its title bar shows, as
/// its top left corner. `None` when no monitor is large enough for that.
pub fn nearest_position(frame: &Rect, displays: &[Display], in_pixels: bool) -> Option<(i32, i32)> {
    nearest_with(frame, displays, in_pixels, |_, size| size)
}

/// The same for a frame that is as large as `size` says for the part that
/// has to show on a monitor and the size that `frame` has.
fn nearest_with(
    frame: &Rect,
    displays: &[Display],
    in_pixels: bool,
    size: impl Fn((i32, i32), (i32, i32)) -> (i32, i32),
) -> Option<(i32, i32)> {
    let mut best: Option<(u128, (i32, i32))> = None;
    for d in displays {
        let part = title_part(d, in_pixels);
        let (wide, high) = size(part, (frame.w, frame.h));
        let (w, h) = (part.0.min(wide), part.1.min(high));
        if d.rect.w < w || d.rect.h < h {
            continue;
        }
        let x = frame
            .x
            .clamp(moved(d.rect.x, wide, w), moved(d.rect.x, w, d.rect.w));
        let y = frame.y.clamp(d.rect.y, moved(d.rect.y, h, d.rect.h));
        let distance = apart((x, y), (frame.x, frame.y));
        if best.is_none_or(|(known, _)| distance < known) {
            best = Some((distance, (x, y)));
        }
    }
    best.map(|(_, at)| at)
}

/// The size closest to that of `frame` with which enough of its title bar
/// shows while its top left corner stays. `None` when no size does that.
pub fn nearest_size(frame: &Rect, displays: &[Display], in_pixels: bool) -> Option<(i32, i32)> {
    let mut best: Option<(u128, (i32, i32))> = None;
    for d in displays {
        let (w, h) = title_part(d, in_pixels);
        let left = frame.x.max(d.rect.x);
        let fits = left.saturating_add(w) <= d.rect.x + d.rect.w
            && frame.y >= d.rect.y
            && frame.y.saturating_add(h) <= d.rect.y + d.rect.h;
        if !fits {
            continue;
        }
        let size = (frame.w.max(moved(w, frame.x, left)), frame.h.max(h));
        let distance = apart(size, (frame.w, frame.h));
        if best.is_none_or(|(known, _)| distance < known) {
            best = Some((distance, size));
        }
    }
    best.map(|(_, size)| size)
}

/// Refuse a `move` or a `resize` after which the window could not be taken
/// by its title bar any more. The error names the nearest value that is
/// allowed.
fn keep_title(now: &Place, to: &Arrange, displays: &[Display], in_pixels: bool) -> Result<()> {
    if displays.is_empty() {
        return Err(Error::refused("the system lists no monitor"));
    }
    let short =
        format!("less than {TITLE_W}x{TITLE_H} points of its title bar would be on a monitor");
    match *to {
        Arrange::Move { x, y } => {
            let asked = now.frame_at(&Rect::new(x, y, now.rect.w, now.rect.h));
            if title_shows(&asked, displays, in_pixels) {
                return Ok(());
            }
            Err(Error::refused(
                match nearest_position(&asked, displays, in_pixels) {
                    Some((fx, fy)) => format!(
                        "at {x},{y} {short}; the nearest allowed position is {},{}",
                        moved(x, asked.x, fx),
                        moved(y, asked.y, fy)
                    ),
                    None => format!("at {x},{y} {short}; no monitor is large enough for it"),
                },
            ))
        }
        Arrange::Resize { w, h } => {
            let asked = now.frame_at(&Rect::new(now.rect.x, now.rect.y, w, h));
            match nearest_size(&asked, displays, in_pixels) {
                Some((fw, fh)) if (fw, fh) == (asked.w, asked.h) => Ok(()),
                Some((fw, fh)) => Err(Error::refused(format!(
                    "at {w}x{h} {short}; the nearest allowed size is {}x{}",
                    moved(w, asked.w, fw),
                    moved(h, asked.h, fh)
                ))),
                // Its corner is where no size helps. The place named has to
                // do for the size it has and for the one it is to get, and
                // leave room for the part that has to show there.
                None => {
                    let both = |part: (i32, i32), asked: (i32, i32)| {
                        (asked.0.min(now.frame.w).max(part.0), part.1)
                    };
                    Err(Error::refused(
                        match nearest_with(&asked, displays, in_pixels, both) {
                            Some((fx, fy)) => format!(
                                "from where the window is, {short} at any size; move it first, the nearest allowed position is {},{}",
                                moved(now.rect.x, asked.x, fx),
                                moved(now.rect.y, asked.y, fy)
                            ),
                            None => {
                                format!("at {w}x{h} {short}; no monitor is large enough for it")
                            }
                        },
                    ))
                }
            }
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------- the step

/// What a window step needs from one system, for one window.
pub trait Windowing {
    /// The monitors there are now, asked from the system.
    fn displays(&self) -> Result<Vec<Display>>;

    /// Where the window is now, asked from the system.
    fn place(&self) -> Result<Place>;

    /// The last look before an action: an error when the engine is stopped,
    /// when the person is using the mouse or keyboard, or when the step has
    /// run for too long (see [`in_time`]).
    fn clear(&self) -> Result<()>;

    /// What the app limit says about the window now (see
    /// [`crate::Bounds::window`]). It can take a while to tell, so it is
    /// asked before [`Self::clear`] each time.
    fn allowed(&self) -> Result<()>;

    /// Ask the system for the change. That it was asked is no sign that it
    /// happened: the window is read again afterwards.
    fn ask(&self, to: &Arrange) -> Result<()>;

    /// Where a `restore` asked the window to go back to, for a system that
    /// does not know it itself: only there it is restored.
    fn back_to(&self) -> Option<Rect> {
        None
    }

    /// Is the program of the window seen to hang? Where the program itself
    /// makes the change, one that hangs makes it when it wakes up, which
    /// can be long after the step and after a stop.
    fn hangs(&self) -> bool {
        false
    }

    /// Does a window that counts as maximized leave a part of its monitor
    /// free that it could fill? For a system that has no such state and goes
    /// by the rectangle, which it cannot take too exactly.
    fn falls_short(&self, _now: &Place) -> bool {
        false
    }

    /// Are screen coordinates pixels? Where they are points this is false.
    fn in_pixels(&self) -> bool {
        true
    }

    /// Can a window in this state be moved and resized?
    fn movable(&self, state: WindowState) -> bool {
        state == WindowState::Normal
    }

    /// How long the system gets for the change. What has to be asked for a
    /// second time gets half of it.
    fn patience(&self) -> Duration;
}

/// How a window step ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arranged {
    /// Was the system asked for the change? Not when it was so already.
    pub asked: bool,
    pub effect: Effect,
    /// The rectangle or state before and after.
    pub detail: String,
    /// Where the window is now, when the system told it.
    pub now: Option<Place>,
}

/// Is the window as the step asked for?
fn reached(win: &dyn Windowing, to: &Arrange, before: &Place, now: &Place) -> bool {
    let shows = now.state != WindowState::Minimized;
    match *to {
        Arrange::Resize { w, h } => shows && (now.rect.w, now.rect.h) == (w, h),
        Arrange::Move { x, y } => shows && (now.rect.x, now.rect.y) == (x, y),
        Arrange::Maximize => now.state == WindowState::Maximized,
        Arrange::Minimize => now.state == WindowState::Minimized,
        // A window that was maximized before it was minimized may come back
        // maximized.
        Arrange::Restore if before.state == WindowState::Minimized => shows,
        Arrange::Restore => match win.back_to() {
            Some(rect) => shows && now.rect == rect,
            None => now.state == WindowState::Normal,
        },
    }
}

/// Look at the window until it is as asked and stays so, until it has
/// settled somewhere else, or until the system's time is up. With `again`
/// it is the second time something is asked in this step, and a window that
/// does not change counts as settled too. `None` when the system could not
/// tell at the end where the window is: what it said earlier is not where
/// the window is now.
fn watch(win: &dyn Windowing, to: &Arrange, before: &Place, again: bool) -> Option<Place> {
    let patience = win.patience();
    let end = Instant::now() + if again { patience / 2 } else { patience };
    let mut last: Option<(Place, Instant)> = None;
    loop {
        let now = Instant::now();
        if let Ok(place) = win.place() {
            let since = match last {
                Some((known, since)) if known == place => since,
                _ => now,
            };
            last = Some((place, since));
            let stayed = now.duration_since(since);
            if place != *before && reached(win, to, before, &place) {
                if stayed >= STAYS {
                    return Some(place);
                }
            } else if (again || place != *before) && stayed >= SETTLED {
                return Some(place);
            }
        } else {
            last = None;
        }
        if now >= end {
            return last.map(|(place, _)| place);
        }
        std::thread::sleep(POLL);
    }
}

/// Right before an action: not on a window outside the app limit, not when
/// stopped and not while the person uses the PC.
fn act_now(win: &dyn Windowing) -> Result<()> {
    win.allowed()?;
    win.clear()
}

/// Run a window step: check it against the monitors there are now, ask the
/// system, and tell from the system's own answer afterwards what came of it.
///
/// An `Err` means that nothing was asked of the system.
pub fn arrange(win: &dyn Windowing, to: &Arrange) -> Result<Arranged> {
    to.check()?;
    // A step with nothing to do is refused like any other.
    win.clear()?;
    let before = win.place()?;
    let still = |why: &str| {
        Ok(Arranged {
            asked: false,
            effect: Effect::NoChange,
            detail: format!("{why}: {}", before.text()),
            now: Some(before),
        })
    };
    match to {
        Arrange::Move { .. } | Arrange::Resize { .. } => {
            if !win.movable(before.state) {
                return Err(Error::refused(format!(
                    "the window is {}; restore it first",
                    if before.state == WindowState::Minimized {
                        "minimized"
                    } else {
                        "maximized"
                    }
                )));
            }
            keep_title(&before, to, &win.displays()?, win.in_pixels())?;
            if reached(win, to, &before, &before) {
                return still(if matches!(to, Arrange::Move { .. }) {
                    "it is there already"
                } else {
                    "it has this size already"
                });
            }
        }
        Arrange::Restore if before.state == WindowState::Normal => {
            return still("it is neither minimized nor maximized");
        }
        Arrange::Restore => {}
        Arrange::Maximize if win.falls_short(&before) => {}
        _ if reached(win, to, &before, &before) => return still("it is so already"),
        _ => {}
    }

    if win.hangs() {
        return Err(Error::timeout(
            "the program of this window does not answer, so nothing was asked of it: it would do it only when it wakes up",
        ));
    }
    act_now(win)?;
    win.ask(to)?;
    let mut after = watch(win, to, &before, false);

    if let (Arrange::Move { x, y }, Some(now)) = (*to, after) {
        let off = (now.rect.x.abs_diff(x)).max(now.rect.y.abs_diff(y));
        let near = off != 0 && off <= NEAR && now.rect != before.rect;
        if near && act_now(win).is_ok() && win.ask(to).is_ok() {
            after = watch(win, to, &now, true);
        }
    }

    let Some(now) = after else {
        let mut detail = format!(
            "the system does not tell where the window is now; before: {}",
            before.text()
        );
        if win.hangs() {
            detail.push_str(MAY_STILL);
        }
        return Ok(Arranged {
            asked: true,
            effect: Effect::Unverified,
            detail,
            now: None,
        });
    };
    let mut done = judge(win, to, &before, &now);
    if let Some((text, there)) = bring_back(win, to, &now) {
        done.effect = Effect::Unverified;
        done.detail.push_str(&text);
        done.now = there;
    }
    if done.effect != Effect::Confirmed && win.hangs() {
        done.effect = Effect::Unverified;
        done.detail.push_str(MAY_STILL);
        done.now = None;
    }
    Ok(done)
}

/// What the system's own answer says about the step.
fn judge(win: &dyn Windowing, to: &Arrange, before: &Place, now: &Place) -> Arranged {
    let result = |effect: Effect, detail: String| Arranged {
        asked: true,
        effect,
        detail,
        now: Some(*now),
    };
    if now != before && reached(win, to, before, now) {
        return result(
            Effect::Confirmed,
            format!("from {} to {}", before.text(), now.text()),
        );
    }
    if let Arrange::Resize { w, h } = *to {
        if now.rect.w > w || now.rect.h > h {
            // Also when nothing changed: a window that is at its smallest
            // size already did not get the size it was asked to have.
            return result(
                Effect::Unverified,
                format!(
                    "asked for {w}x{h}, it is {}x{}; the window may have a smallest size of its own; from {} to {}",
                    now.rect.w,
                    now.rect.h,
                    before.text(),
                    now.text()
                ),
            );
        }
    }
    if now == before {
        return result(
            Effect::NoChange,
            format!(
                "the system was asked, and nothing had changed after {} s: {}",
                win.patience().as_secs_f32(),
                now.text()
            ),
        );
    }
    let asked = match *to {
        Arrange::Resize { w, h } => format!("{w}x{h}"),
        Arrange::Move { x, y } => format!("{x},{y}"),
        Arrange::Maximize => "maximized".to_string(),
        Arrange::Minimize => "minimized".to_string(),
        Arrange::Restore => match win.back_to() {
            Some(rect) => rect_text(&rect),
            None => "restored".to_string(),
        },
    };
    result(
        Effect::Unverified,
        format!(
            "asked for {asked}; from {} to {}",
            before.text(),
            now.text()
        ),
    )
}

/// After a `move` or a `resize`: a window that the system put where it can
/// no longer be taken by its title bar (a monitor went away meanwhile, or
/// the system chose another place) is moved to the nearest place where it
/// can. Returns the words for the reply and where the window is then, or
/// `None` when its title bar shows.
fn bring_back(win: &dyn Windowing, to: &Arrange, now: &Place) -> Option<(String, Option<Place>)> {
    if !matches!(to, Arrange::Move { .. } | Arrange::Resize { .. }) || !win.movable(now.state) {
        return None;
    }
    let displays = match win.displays() {
        Ok(displays) if !displays.is_empty() => displays,
        none => {
            let what = match none {
                Ok(_) => "the system lists no monitor now",
                Err(_) => "the monitors could not be listed",
            };
            let text = format!("; {what}, so its title bar may be on none");
            return Some((text, Some(*now)));
        }
    };
    let shows = |place: &Place| title_shows(&place.frame, &displays, win.in_pixels());
    if shows(now) {
        return None;
    }
    let short = format!("less than {TITLE_W}x{TITLE_H} points of its title bar");
    let lost = |more: &str| {
        let text = format!("; {short} are on a monitor{more}");
        Some((text, Some(*now)))
    };
    let Some((x, y)) = nearest_position(&now.frame, &displays, win.in_pixels()) else {
        return lost("");
    };
    let back = Arrange::Move {
        x: moved(now.rect.x, now.frame.x, x),
        y: moved(now.rect.y, now.frame.y, y),
    };
    if act_now(win).is_err() || win.ask(&back).is_err() {
        return lost(", and it could not be brought back");
    }
    let there = watch(win, &back, now, true);
    let text = match there {
        Some(there) if shows(&there) => format!(
            "; {short} were on a monitor there, so it was moved back to {}",
            rect_text(&there.rect)
        ),
        Some(there) => format!(
            "; {short} are on a monitor, and moving it back left it at {}",
            rect_text(&there.rect)
        ),
        None => format!(
            "; {short} were on a monitor there; it was asked to come back, and the system does not tell where it is now"
        ),
    };
    Some((text, there))
}

/// Wait until a window that was minimized is back and stands still, for a
/// second and a half at most. Until then its menus would open where it is
/// not yet, and its own coming back would pass for what an item did.
pub fn wait_until_back(win: &dyn Windowing) {
    let end = Instant::now() + COMES_BACK;
    let mut last: Option<(Place, Instant)> = None;
    loop {
        let now = Instant::now();
        let place = win.place().ok();
        last = match (place, last) {
            (Some(place), Some((known, since))) if known == place => Some((place, since)),
            (place, _) => place.map(|place| (place, now)),
        };
        let stands = last.is_some_and(|(place, since)| {
            place.state != WindowState::Minimized && now.duration_since(since) >= STANDS
        });
        if stands || now >= end || win.clear().is_err() {
            return;
        }
        std::thread::sleep(POLL);
    }
}

/// Add to the result of a `minimize` that no other window of the same
/// program is on screen any more.
///
/// Which terminal or app a command was started from cannot be told in every
/// case (a multiplexer, a remote shell, a terminal that took over the
/// window), so this is said whenever the last window of any program goes,
/// and also when the system does not tell whether it went, or has not done
/// it yet. `window` is the one the step was for, and `list` asks for the
/// windows that are on screen now.
pub fn say_last_window(
    done: &mut Arranged,
    to: &Arrange,
    window: &WindowInfo,
    list: impl FnOnce() -> Result<Vec<WindowInfo>>,
) {
    if *to != Arrange::Minimize || !done.asked {
        return;
    }
    let list = list();
    let went = match done.now {
        Some(now) if now.state != WindowState::Minimized => Went::NotYet,
        Some(_) => Went::Minimized,
        // The list can still tell of it.
        None => {
            let mut there = list.iter().flatten().filter(|w| w.id == window.id);
            there.next().map_or(Went::Gone, |w| {
                if w.minimized {
                    Went::Minimized
                } else {
                    Went::NotYet
                }
            })
        }
    };
    if let Some(note) = last_window_note(window, went, list) {
        done.detail.push_str("; ");
        done.detail.push_str(&note);
    }
}

/// How a window left the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Went {
    /// It was asked to, and shows still.
    NotYet,
    Minimized,
    /// It is not there any more, or cannot be read: it may be closed.
    Gone,
}

/// The words for a window that is the last one of its program on screen, or
/// was. A window of another process or another app is not one of the
/// program. `list` holds the windows that are on screen now.
pub(crate) fn last_window_note(
    window: &WindowInfo,
    went: Went,
    list: Result<Vec<WindowInfo>>,
) -> Option<String> {
    if let Ok(list) = &list {
        let mut others = list.iter().filter(|w| w.id != window.id && !w.minimized);
        if others.any(|w| w.pid == window.pid && w.app == window.app) {
            return None;
        }
    }
    let this = match (went, list.is_ok()) {
        (Went::NotYet, true) => "should it still go: this is",
        (Went::NotYet, false) => "should it still go: this may be",
        (_, true) => "this was",
        (_, false) => "this may have been",
    };
    let program = if window.app.is_empty() {
        format!("process {}", window.pid)
    } else {
        format!("{} (process {})", window.app, window.pid)
    };
    let mut note = format!(
        "{this} the last window of {program} on screen; if this command was started from it, its output is hidden too"
    );
    if went != Went::Gone {
        let back = format!(", and restore 0x{:x} shows it again", window.id);
        note.push_str(&back);
    }
    Some(note)
}

#[cfg(test)]
#[path = "place_tests.rs"]
mod tests;
