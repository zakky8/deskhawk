//! Steps that keep something down for a while: `drag` holds a button, `hold`
//! holds keys, `click --with` holds modifiers around a click.
//!
//! All of them go through [`Held`], whose drop lets go, so every way out
//! does: the end, an error, a stop, the person's own input, the time limit
//! and a panic. A system's input layer only says how one key or button goes
//! down and up ([`Mouse`], [`Keyboard`]). The order, the pauses and the
//! questions on the way are here, once, and are tested without a desktop.

use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use deskhawk_core::{
    Bounds, Error, ErrorCode, Result, MAX_DRAG_MS, MAX_DRAG_VIA, MAX_HOLD_MS, MIN_HOLD_MS,
};

/// A screen point, in pixels.
pub type Point = (i32, i32);

/// Between two moves of a drag, and between two questions of a hold.
const TICK: Duration = Duration::from_millis(12);
/// How long the button is down before the pointer sets off.
const PRESS_REST: Duration = Duration::from_millis(80);
/// How long the pointer rests at the end, so the app sees where it is.
const END_REST: Duration = Duration::from_millis(120);
/// Time for a way of no length, and the most for any way.
const MIN_TRAVEL: Duration = Duration::from_millis(250);
const MAX_TRAVEL: Duration = Duration::from_millis(3500);
/// Pixels a second, on average, between those two.
const SPEED: f64 = 1500.0;
/// Pixels between two points of a way that are checked before it starts,
/// and the most points checked.
const CHECK_GAP: f64 = 8.0;
const CHECK_MOST: f64 = 500.0;
/// How often a hold asks whether the keyboard is still where it may be.
const FOCUS_CHECK: Duration = Duration::from_millis(100);
/// Between a modifier and the click it goes with.
const MODIFIER_REST: Duration = Duration::from_millis(15);

// ----------------------------------------------------------------- the guard

/// How many [`Down`] live in this process.
static DOWN: AtomicUsize = AtomicUsize::new(0);

/// Is a key or a button down now because of a step, or its text on the
/// clipboard? A program should not end while there is, see [`Turn::end`].
pub fn anything_down() -> bool {
    DOWN.load(Ordering::SeqCst) > 0
}

/// Counts as something down for as long as it lives.
pub struct Down(());

impl Down {
    pub fn new() -> Self {
        DOWN.fetch_add(1, Ordering::SeqCst);
        Self(())
    }
}

impl Default for Down {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Down {
    fn drop(&mut self) {
        DOWN.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Something that is down because of us. Dropping it lets go. Make it
/// before the press, so that nothing can come in between.
pub struct Held<'a> {
    let_go: Option<Box<dyn FnOnce() + 'a>>,
    /// Goes after `let_go` has run, and also when that panics.
    _down: Down,
}

impl<'a> Held<'a> {
    pub fn new(let_go: impl FnOnce() + 'a) -> Self {
        Self {
            let_go: Some(Box::new(let_go)),
            _down: Down::new(),
        }
    }

    /// The press did not go through: there is nothing to let go of.
    fn forget(mut self) {
        self.let_go = None;
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if let Some(let_go) = self.let_go.take() {
            let_go();
        }
    }
}

// ------------------------------------------------------------------ the turn

/// How often someone who waits for the turn looks again.
const TURN_CHECK: Duration = Duration::from_millis(5);

/// Real input goes out for one step at a time. The calls of two agents can
/// overlap, and a key that one step holds would change what another types.
#[derive(Default)]
pub struct Turn {
    one: Mutex<()>,
    /// The program is about to end.
    over: AtomicBool,
}

impl Turn {
    /// Take it, waiting at most this long for the step that has it. `clear`
    /// says whether the step may still go on. It is asked with the turn in
    /// hand: the person or a stop can have come during the wait.
    pub fn take(
        &self,
        most: Duration,
        clear: &dyn Fn() -> Result<()>,
    ) -> Result<MutexGuard<'_, ()>> {
        let until = Instant::now() + most;
        loop {
            let turn = match self.one.try_lock() {
                Ok(turn) => Some(turn),
                // Whoever had it is gone, and let go of everything on the way.
                Err(TryLockError::Poisoned(turn)) => Some(turn.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            };
            // Asked with the turn in hand, so that no step slips past `end`.
            if self.over.load(Ordering::SeqCst) {
                return Err(Error::refused("the engine host is ending"));
            }
            match turn {
                Some(turn) => return clear().map(|()| turn),
                None if Instant::now() < until => std::thread::sleep(TURN_CHECK),
                None => {
                    return Err(Error::refused(
                        "a step of another call is using the mouse or keyboard; try again",
                    ));
                }
            }
        }
    }

    /// The program is about to end, and every step with it: let none begin
    /// from now on, and wait, at most this long, until everything is up and
    /// the clipboard has its old content back.
    pub fn end(&self, most: Duration) {
        self.over.store(true, Ordering::SeqCst);
        let until = Instant::now() + most;
        let in_use = || matches!(self.one.try_lock(), Err(TryLockError::WouldBlock));
        while (in_use() || anything_down()) && Instant::now() < until {
            std::thread::sleep(TURN_CHECK);
        }
    }
}

// ----------------------------------------------------------- what systems give

/// The time. Tests have one that does not wait.
pub trait Clock {
    /// Time since some fixed moment.
    fn now(&self) -> Duration;
    fn sleep(&self, time: Duration);
}

/// The real time.
pub struct RealTime(Instant);

impl RealTime {
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Default for RealTime {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for RealTime {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// One mouse button, as a drag uses it.
pub trait Mouse {
    /// The pointer goes to the point and rests there, with the button up.
    fn go_to(&self, at: Point) -> Result<()>;
    /// Does our input arrive at this point now? Asked right before the button
    /// goes down, about the place of the press and about the one of the
    /// release: a release that does not arrive leaves the button down.
    fn ready(&self, _at: Point) -> Result<()> {
        Ok(())
    }
    /// The button goes down at the point, where the pointer is by now. An
    /// error means it is not down.
    fn press(&self, at: Point) -> Result<()>;
    /// The pointer moves with the button down.
    fn drag_to(&self, at: Point) -> Result<()>;
    /// The button goes up at the point, in the event that moves there or
    /// right behind it, so that nothing can be dropped on the way. Tried
    /// again until it is taken.
    fn release(&self, at: Point) -> Result<()>;
}

/// The keyboard, key by key.
pub trait Keyboard {
    type Key: Copy;
    /// Is the key down now, whoever pressed it?
    fn is_down(&self, key: Self::Key) -> bool;
    /// As [`Mouse::ready`], asked once before the first key goes down.
    fn ready(&self) -> Result<()> {
        Ok(())
    }
    /// Press the key. An error means it is not down.
    fn press(&self, key: Self::Key) -> Result<()>;
    /// Let go of the key. Tried again until it is taken.
    fn release(&self, key: Self::Key) -> Result<()>;
    /// Has the person pressed this very key since [`Keyboard::press`], and do
    /// they still hold it? Then it comes up when they let go.
    fn persons(&self, key: Self::Key) -> bool;
}

// ---------------------------------------------------------- how it ended early

/// Why a drag or a hold did not run to its end.
#[derive(Debug)]
pub struct Cut {
    pub why: Error,
    /// How long it was down. `None` when nothing was pressed.
    pub after: Option<Duration>,
    /// Where the button of a drag was let go.
    pub at: Option<Point>,
    /// The system did not take the release. It is said so, because the
    /// person may have to press the key once.
    pub stuck: bool,
}

impl Cut {
    /// Nothing was pressed.
    pub fn before(why: Error) -> Self {
        Self {
            why,
            after: None,
            at: None,
            stuck: false,
        }
    }

    /// What to say about a drag that ended this way.
    pub fn of_drag(&self, way: &Way) -> String {
        let why = &self.why.message;
        let Some(after) = self.after.map(|t| t.as_millis()) else {
            return why.clone();
        };
        if self.stuck {
            return format!(
                "the drag ended after {after} ms: {why}; {}",
                still_down("the button")
            );
        }
        let place = match self.at {
            Some(at) if at == way.start() => "where the drag began".to_string(),
            Some((x, y)) => format!("at {x},{y}"),
            None => "where the pointer was".to_string(),
        };
        format!("the drag ended after {after} ms, the button was let go {place}: {why}")
    }

    /// What to say about a hold that ended this way.
    pub fn of_hold(&self, asked: Duration) -> String {
        let why = &self.why.message;
        let Some(after) = self.after.map(|t| t.as_millis()) else {
            return why.clone();
        };
        let asked = asked.as_millis();
        if self.stuck {
            return format!(
                "held for {after} of {asked} ms: {why}; {}",
                still_down("a key")
            );
        }
        format!("let go after {after} of {asked} ms: {why}")
    }
}

/// Said when a release was not taken, so that the person can press it once.
fn still_down(what: &str) -> String {
    format!("the system did not take the release of {what}, so it may still be down")
}

// ------------------------------------------------------------------ the way

/// The way of a drag: from its start past every point in between to its end.
#[derive(Clone, Debug, PartialEq)]
pub struct Way {
    points: Vec<Point>,
    /// How far along the way each point is.
    far: Vec<f64>,
}

/// May a drag pass this many points on its way?
pub fn check_via(via: &[Point]) -> Result<()> {
    if via.len() <= MAX_DRAG_VIA {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "a drag may pass at most {MAX_DRAG_VIA} points on its way, not {}",
            via.len()
        )))
    }
}

/// A point right next to this one for the pointer to come from, one of the
/// same window when there is one: `same` tells.
pub fn beside((x, y): Point, same: impl Fn(Point) -> bool) -> Point {
    let (left, right) = (x.saturating_sub(1), x.saturating_add(1));
    let (up, down) = (y.saturating_sub(1), y.saturating_add(1));
    [(left, y), (right, y), (x, up), (x, down)]
        .into_iter()
        .find(|p| same(*p))
        .unwrap_or((x, y))
}

/// Is this the same place? Two looks at one control can differ by a pixel
/// or two.
pub fn same_place(a: Point, b: Point) -> bool {
    a.0.abs_diff(b.0) <= 3 && a.1.abs_diff(b.1) <= 3
}

/// May a drag let go over the window `on`? Over the one where it `began` and
/// the one that was at its end before the press it may. Of the others only
/// over a new one of the program it began in, which may show what is dragged
/// in a window of its own: one that was there `before` the press is another
/// place. 0 is no window, and right only when there was none at the end.
pub fn may_land(on: u64, began: u64, ends: u64, before: &[u64], own_program: bool) -> bool {
    on == ends || (on != 0 && (on == began || (own_program && !before.contains(&on))))
}

/// May a click go out at this point? The modifiers it goes with are for the
/// window that has the keyboard.
pub fn may_click<K>(bounds: &dyn Bounds, at: Point, with: &[K]) -> Result<()> {
    bounds.points(&[at])?;
    if with.is_empty() {
        return Ok(());
    }
    bounds.keyboard()
}

impl Way {
    pub fn new(from: Point, via: &[Point], to: Point) -> Result<Self> {
        check_via(via)?;
        let mut points = vec![from];
        points.extend_from_slice(via);
        points.push(to);
        let mut far = vec![0.0];
        let mut all = 0.0;
        for leg in points.windows(2) {
            let (dx, dy) = (
                f64::from(leg[1].0) - f64::from(leg[0].0),
                f64::from(leg[1].1) - f64::from(leg[0].1),
            );
            all += dx.hypot(dy);
            far.push(all);
        }
        if all == 0.0 {
            return Err(Error::invalid(
                "the drag ends where it starts; use click, or give points on the way",
            ));
        }
        Ok(Self { points, far })
    }

    /// The points it was made from: start, those in between, end.
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    pub fn start(&self) -> Point {
        self.points[0]
    }

    pub fn end(&self) -> Point {
        self.points[self.points.len() - 1]
    }

    /// Its length in pixels.
    fn len(&self) -> f64 {
        self.far[self.far.len() - 1]
    }

    fn travel(&self) -> Duration {
        (MIN_TRAVEL + Duration::from_secs_f64(self.len() / SPEED)).min(MAX_TRAVEL)
    }

    /// How long the button is down when nothing comes in between.
    pub fn time(&self) -> Duration {
        PRESS_REST + self.travel() + END_REST
    }

    /// How far the pointer is this long after the press. It sets off and
    /// arrives slowly: an app takes a press for a drag only after a few
    /// pixels, and should see them near the start.
    fn due(&self, after: Duration) -> f64 {
        let moving = after.saturating_sub(PRESS_REST).as_secs_f64();
        let share = (moving / self.travel().as_secs_f64()).min(1.0);
        self.len() * share * share * (3.0 - 2.0 * share)
    }

    /// The next stretch: as far as is due, but never past a point of the way,
    /// so each of them is really visited.
    fn next(&self, gone: f64, due: f64) -> f64 {
        let corner = self.far.iter().copied().find(|f| *f > gone);
        due.max(gone).min(corner.unwrap_or(gone))
    }

    fn at(&self, gone: f64) -> Point {
        let leg = self.far.iter().rposition(|f| *f <= gone).unwrap_or(0);
        let (Some(&to), Some(&until)) = (self.points.get(leg + 1), self.far.get(leg + 1)) else {
            return self.end();
        };
        let from = self.points[leg];
        let share = (gone - self.far[leg]) / (until - self.far[leg]);
        let between =
            |a: i32, b: i32| (f64::from(a) + (f64::from(b) - f64::from(a)) * share).round() as i32;
        (between(from.0, to.0), between(from.1, to.1))
    }

    /// Points all along the way, its own included: what must be in bounds
    /// before the button goes down.
    fn samples(&self) -> Vec<Point> {
        let gap = CHECK_GAP.max(self.len() / CHECK_MOST);
        let mut spots = vec![self.start()];
        let mut gone = 0.0;
        while gone < self.len() {
            gone = self.next(gone, gone + gap);
            spots.push(self.at(gone));
        }
        spots
    }
}

// ----------------------------------------------------------------- the steps

/// Drag along `way`. `clear` says whether the step may go on at all: no
/// stop, and the person is not using the PC. `begins` is asked once, with the
/// pointer at the start, before the button goes down there, and `lands` once,
/// at the end, before the button is let go there.
///
/// A drag that ends early lets go where it began: what is dropped where it
/// came from stays where it was, and nothing lands on a window that slid
/// under the pointer.
pub fn drag(
    mouse: &dyn Mouse,
    way: &Way,
    clock: &dyn Clock,
    clear: &dyn Fn() -> Result<()>,
    bounds: &dyn Bounds,
    begins: &dyn Fn() -> Result<()>,
    lands: &dyn Fn() -> Result<()>,
) -> std::result::Result<(), Cut> {
    // A way that cannot be finished never starts.
    bounds.points(&way.samples()).map_err(Cut::before)?;
    clear().map_err(Cut::before)?;
    // The pointer needs a moment to get there, so all of it is asked again
    // before the button goes down. The bounds come first: another window can
    // come while they are asked.
    mouse
        .go_to(way.start())
        .and_then(|()| bounds.points(&[way.start()]))
        .and_then(|()| begins())
        .and_then(|()| clear())
        .and_then(|()| mouse.ready(way.start()))
        .and_then(|()| mouse.ready(way.end()))
        .map_err(Cut::before)?;

    let last = Cell::new(way.start());
    let arrived = Cell::new(false);
    let let_go = Cell::new(None);
    let stuck = Cell::new(false);
    let held = Held::new(|| {
        let spot = if arrived.get() {
            way.end()
        } else {
            way_back(bounds, way.start(), last.get())
        };
        let_go.set(Some(spot));
        stuck.set(mouse.release(spot).is_err());
    });
    let pressed = clock.now();
    if let Err(why) = mouse.press(way.start()) {
        held.forget();
        return Err(Cut::before(why));
    }
    let went = along(mouse, way, clock, pressed, clear, bounds, &last)
        .and_then(|()| bounds.points(&[way.end()]))
        .and_then(|()| lands())
        // Last, because the other questions can take a while.
        .and_then(|()| clear())
        .and_then(|()| in_time(clock, pressed));
    arrived.set(went.is_ok());
    let after = clock.now().saturating_sub(pressed);
    drop(held);
    let why = match went {
        Ok(()) if !stuck.get() => return Ok(()),
        Ok(()) => Error::os("it was at its end"),
        Err(why) => why,
    };
    Err(Cut {
        why,
        after: Some(after),
        at: let_go.get(),
        stuck: stuck.get(),
    })
}

fn in_time(clock: &dyn Clock, pressed: Duration) -> Result<()> {
    if clock.now().saturating_sub(pressed) <= Duration::from_millis(MAX_DRAG_MS) {
        Ok(())
    } else {
        Err(Error::timeout(format!(
            "it was not done after {} seconds",
            MAX_DRAG_MS / 1000
        )))
    }
}

/// Move along the way until its end and its time are reached.
fn along(
    mouse: &dyn Mouse,
    way: &Way,
    clock: &dyn Clock,
    pressed: Duration,
    clear: &dyn Fn() -> Result<()>,
    bounds: &dyn Bounds,
    last: &Cell<Point>,
) -> Result<()> {
    let mut gone = 0.0;
    loop {
        in_time(clock, pressed)?;
        let after = clock.now().saturating_sub(pressed);
        gone = way.next(gone, way.due(after));
        let spot = way.at(gone);
        clear()?;
        if spot != last.get() {
            // Asked right before the move, every time.
            bounds.points(&[spot])?;
            mouse.drag_to(spot)?;
            last.set(spot);
        }
        if gone >= way.len() && after >= way.time() {
            return Ok(());
        }
        clock.sleep(TICK);
    }
}

/// Where a drag that ends early lets go: where it began. If that place is out
/// of bounds by now, where the pointer is, which was in bounds when it moved
/// there.
fn way_back(bounds: &dyn Bounds, start: Point, last: Point) -> Point {
    // With a panic under way another one would end the program with the
    // button down, so nothing is asked.
    if std::thread::panicking() {
        return start;
    }
    let asked = catch_unwind(AssertUnwindSafe(|| bounds.points(&[start]).is_ok()));
    if asked.unwrap_or(false) {
        start
    } else {
        last
    }
}

/// The time of a `hold`, or why it cannot be that long.
pub fn hold_time(ms: u64) -> Result<Duration> {
    if (MIN_HOLD_MS..=MAX_HOLD_MS).contains(&ms) {
        Ok(Duration::from_millis(ms))
    } else {
        Err(Error::invalid(format!(
            "a hold lasts {MIN_HOLD_MS} to {MAX_HOLD_MS} ms, not {ms}"
        )))
    }
}

/// Press `keys` (modifiers first), keep them down for `time`, let go in
/// reverse. `clear` is asked all the time, and `bounds` whether the keyboard
/// is still where it may be. `begins` is asked once, before the first key
/// goes down.
pub fn hold<K: Keyboard>(
    board: &K,
    keys: &[K::Key],
    time: Duration,
    clock: &dyn Clock,
    clear: &dyn Fn() -> Result<()>,
    bounds: &dyn Bounds,
    begins: &dyn Fn() -> Result<()>,
) -> std::result::Result<(), Cut> {
    // In the same order as before the press of a drag.
    bounds
        .keyboard()
        .and_then(|()| begins())
        .and_then(|()| clear())
        .map_err(Cut::before)?;
    if keys.last().is_some_and(|key| board.is_down(*key)) {
        return Err(Cut::before(Error::refused("the key is already down")));
    }
    let ended = Cell::new(None);
    let stuck = Cell::new(false);
    let done = keys_down(board, keys, &stuck, || {
        let from = clock.now();
        let waited = wait_held(from, time, clock, clear, bounds);
        ended.set(Some(clock.now().saturating_sub(from)));
        waited
    });
    let why = match done {
        Ok(()) if !stuck.get() => return Ok(()),
        Ok(()) => Error::os("its time was up"),
        Err(why) => why,
    };
    Err(Cut {
        why,
        // A failed press leaves nothing down, unless that did not work.
        after: ended.get().or(stuck.get().then_some(Duration::ZERO)),
        at: None,
        stuck: stuck.get(),
    })
}

/// Wait `time` with the keys down, asking all the way.
fn wait_held(
    from: Duration,
    time: Duration,
    clock: &dyn Clock,
    clear: &dyn Fn() -> Result<()>,
    bounds: &dyn Bounds,
) -> Result<()> {
    let mut focus_asked = from;
    loop {
        let now = clock.now();
        let left = time.saturating_sub(now.saturating_sub(from));
        if left.is_zero() {
            return Ok(());
        }
        clear()?;
        if now.saturating_sub(focus_asked) >= FOCUS_CHECK {
            bounds.keys_held()?;
            focus_asked = now;
        }
        clock.sleep(left.min(TICK));
    }
}

/// Do `work` with these modifiers down. One that is down already is the
/// person's: it is neither pressed nor let go.
pub fn with_modifiers<K: Keyboard, T>(
    board: &K,
    modifiers: &[K::Key],
    clock: &dyn Clock,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if modifiers.is_empty() {
        return work();
    }
    let stuck = Cell::new(false);
    let done = keys_down(board, modifiers, &stuck, || {
        clock.sleep(MODIFIER_REST);
        let done = work();
        clock.sleep(MODIFIER_REST);
        done
    });
    if !stuck.get() {
        return done;
    }
    let (code, went) = match done {
        Ok(_) => (ErrorCode::Os, "clicked".to_string()),
        Err(e) => (e.code, e.message),
    };
    Err(Error::new(
        code,
        format!("{went}; {}", still_down("a modifier")),
    ))
}

/// Press the keys that are not down yet, in order, do `work`, and let go of
/// the same keys in reverse. A key the person has pressed as well in the
/// meantime stays down until they let go.
fn keys_down<K: Keyboard, T>(
    board: &K,
    keys: &[K::Key],
    stuck: &Cell<bool>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    board.ready()?;
    let ours: RefCell<Vec<K::Key>> = RefCell::new(Vec::new());
    let _held = Held::new(|| {
        for key in ours.take().into_iter().rev() {
            if !board.persons(key) && board.release(key).is_err() {
                stuck.set(true);
            }
        }
    });
    for key in keys.iter().copied() {
        if board.is_down(key) {
            continue;
        }
        // On the list first: whatever happens in the press, it comes up.
        ours.borrow_mut().push(key);
        if let Err(why) = board.press(key) {
            ours.borrow_mut().pop();
            return Err(why);
        }
    }
    work()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use deskhawk_core::Anywhere;
    use std::sync::{mpsc, Mutex, MutexGuard};

    /// The count of what is down belongs to the whole process, so a test that
    /// presses anything runs alone.
    pub(crate) fn alone() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Time that passes only when someone sleeps, or when a question is slow.
    #[derive(Default)]
    struct Time(Cell<Duration>);

    impl Clock for Time {
        fn now(&self) -> Duration {
            self.0.get()
        }
        fn sleep(&self, time: Duration) {
            self.0.set(self.0.get() + time);
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Did {
        Go(Point),
        Press(Point),
        Move(Point),
        Release(Point),
    }

    /// A mouse that writes down what it was told, and can fail or panic at
    /// one of the moves.
    #[derive(Default)]
    struct Pretend {
        did: RefCell<Vec<Did>>,
        /// Input of ours does not arrive at this point.
        unready: Option<Point>,
        press_fails: bool,
        release_fails: bool,
        move_fails: Option<usize>,
        move_panics: Option<usize>,
    }

    impl Pretend {
        fn moves(&self) -> Vec<Point> {
            let moved = |did: &Did| match did {
                Did::Move(at) => Some(*at),
                _ => None,
            };
            self.did.borrow().iter().filter_map(moved).collect()
        }
        fn last(&self) -> Did {
            *self.did.borrow().last().unwrap()
        }
        fn presses_and_releases(&self) -> (usize, usize) {
            let did = self.did.borrow();
            let count = |f: fn(&Did) -> bool| did.iter().filter(|d| f(d)).count();
            (
                count(|d| matches!(d, Did::Press(_))),
                count(|d| matches!(d, Did::Release(_))),
            )
        }
    }

    impl Mouse for Pretend {
        fn go_to(&self, at: Point) -> Result<()> {
            self.did.borrow_mut().push(Did::Go(at));
            Ok(())
        }
        fn ready(&self, at: Point) -> Result<()> {
            arrives(self.unready != Some(at))
        }
        fn press(&self, at: Point) -> Result<()> {
            if self.press_fails {
                return Err(Error::os("not taken"));
            }
            self.did.borrow_mut().push(Did::Press(at));
            Ok(())
        }
        fn drag_to(&self, at: Point) -> Result<()> {
            let nth = self.moves().len();
            if self.move_fails == Some(nth) {
                return Err(Error::os("not taken"));
            }
            assert_ne!(self.move_panics, Some(nth), "a bug");
            self.did.borrow_mut().push(Did::Move(at));
            Ok(())
        }
        fn release(&self, at: Point) -> Result<()> {
            self.did.borrow_mut().push(Did::Release(at));
            if self.release_fails {
                return Err(Error::os("not taken"));
            }
            Ok(())
        }
    }

    /// Bounds from a closure that says which points are in.
    struct In<F: Fn(Point) -> bool + Sync>(F);

    impl<F: Fn(Point) -> bool + Sync> Bounds for In<F> {
        fn points(&self, points: &[Point]) -> Result<()> {
            if points.iter().all(|p| (self.0)(*p)) {
                Ok(())
            } else {
                Err(Error::new(ErrorCode::OutOfScope, "outside"))
            }
        }
        fn keyboard(&self) -> Result<()> {
            self.points(&[(0, 0)])
        }
    }

    fn way(from: Point, to: Point) -> Way {
        Way::new(from, &[], to).unwrap()
    }

    fn fine() -> Result<()> {
        Ok(())
    }

    fn arrives(yes: bool) -> Result<()> {
        match yes {
            true => Ok(()),
            false => Err(Error::new(ErrorCode::NoAccess, "not taken there")),
        }
    }

    /// A drag whose start stays as it was seen.
    fn drag(
        mouse: &dyn Mouse,
        way: &Way,
        clock: &dyn Clock,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
        lands: &dyn Fn() -> Result<()>,
    ) -> std::result::Result<(), Cut> {
        super::drag(mouse, way, clock, clear, bounds, &fine, lands)
    }

    /// A hold whose window stays in front.
    fn hold<K: Keyboard>(
        board: &K,
        keys: &[K::Key],
        time: Duration,
        clock: &dyn Clock,
        clear: &dyn Fn() -> Result<()>,
        bounds: &dyn Bounds,
    ) -> std::result::Result<(), Cut> {
        super::hold(board, keys, time, clock, clear, bounds, &fine)
    }

    /// Says yes `n` times, then gives this error.
    fn after(n: usize, code: ErrorCode) -> impl Fn() -> Result<()> {
        let asked = Cell::new(0);
        move || {
            asked.set(asked.get() + 1);
            if asked.get() > n {
                Err(Error::new(code, "no more"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn a_way_needs_somewhere_to_go_and_has_at_most_eight_points_between() {
        let code = |r: Result<Way>| r.unwrap_err().code;
        assert_eq!(code(Way::new((5, 5), &[], (5, 5))), ErrorCode::Invalid);
        assert_eq!(
            code(Way::new((5, 5), &[(1, 1); 9], (9, 9))),
            ErrorCode::Invalid
        );
        let round = Way::new((5, 5), &[(50, 5)], (5, 5)).unwrap();
        assert_eq!((round.start(), round.end()), ((5, 5), (5, 5)));
        assert!(Way::new((0, 0), &[(1, 1); 8], (9, 9)).is_ok());
    }

    #[test]
    fn a_program_that_ends_waits_until_everything_is_up() {
        /// The most that any wait here may take.
        const LIMIT: Duration = Duration::from_secs(10);
        let _alone = alone();
        let turn = Turn::default();
        let up = AtomicUsize::new(0);
        let (seen, was_seen) = mpsc::channel();
        let (turn_ref, up_ref) = (&turn, &up);
        // `seen` belongs to the scope's closure: a panic there drops it, and
        // the step that waits for it ends at once.
        std::thread::scope(move |steps| {
            steps.spawn(move || {
                let _turn = turn_ref.take(LIMIT, &fine).expect("the turn is free");
                let _held = Held::new(|| {
                    up_ref.fetch_add(1, Ordering::SeqCst);
                });
                // Down until the test has seen it, however slow the PC is.
                was_seen
                    .recv_timeout(LIMIT)
                    .expect("the test sees that something is down");
                std::thread::sleep(ms(80));
            });
            let began = Instant::now();
            while !anything_down() {
                assert!(began.elapsed() < LIMIT, "the step never held anything down");
                std::thread::sleep(ms(1));
            }
            seen.send(()).expect("the step waits to be seen");
            turn_ref.end(LIMIT);
            assert_eq!(
                up_ref.load(Ordering::SeqCst),
                1,
                "the end waits until the step has let go"
            );
            assert!(!anything_down(), "something still counts as down");
        });
        // Nothing is pressed after that.
        assert_eq!(
            turn.take(ms(20), &fine).unwrap_err().code,
            ErrorCode::Refused
        );

        // What never comes up does not keep the program for ever.
        let stuck = Down::new();
        let (ended, has_ended) = mpsc::channel();
        // Not in a scope, which would wait for an end that never comes.
        std::thread::spawn(move || {
            let began = Instant::now();
            Turn::default().end(ms(30));
            let _ = ended.send(began.elapsed());
        });
        let took = has_ended
            .recv_timeout(LIMIT)
            .expect("the end gives up on what never comes up");
        assert!(took < ms(3000), "an end of at most 30 ms took {took:?}");
        drop(stuck);
    }

    #[test]
    fn real_input_goes_out_for_one_step_at_a_time() {
        let turn = Turn::default();
        let first = turn.take(Duration::ZERO, &fine).unwrap();
        let refused = turn.take(ms(20), &fine).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Refused);
        std::thread::scope(|s| {
            let second = s.spawn(|| turn.take(ms(20_000), &fine).is_ok());
            std::thread::sleep(Duration::from_millis(20));
            drop(first);
            assert!(second.join().unwrap(), "it waits for the first one");
        });
        // A step that ended in a panic does not keep the turn.
        panics(|| {
            let _turn = turn.take(Duration::ZERO, &fine).unwrap();
            panic!("a bug");
        });
        assert!(turn.take(Duration::ZERO, &fine).is_ok());
    }

    #[test]
    fn whoever_waited_for_the_turn_asks_again_whether_to_go_on() {
        let turn = Turn::default();
        for code in [ErrorCode::Stopped, ErrorCode::Paused] {
            let came = AtomicBool::new(false);
            let clear = || match came.load(Ordering::SeqCst) {
                true => Err(Error::new(code, "no more")),
                false => Ok(()),
            };
            let first = turn.take(Duration::ZERO, &clear).unwrap();
            std::thread::scope(|s| {
                let second = s.spawn(|| turn.take(ms(20_000), &clear).map(drop));
                std::thread::sleep(ms(20));
                came.store(true, Ordering::SeqCst);
                drop(first);
                assert_eq!(second.join().unwrap().unwrap_err().code, code);
            });
            // The turn is free again for the next one.
            assert!(turn.take(Duration::ZERO, &fine).is_ok());
        }
    }

    #[test]
    fn a_pointer_comes_from_beside_on_the_same_window() {
        assert_eq!(beside((5, 5), |_| true), (4, 5));
        // At the left edge of a window it comes from the right.
        assert_eq!(beside((5, 5), |p| p.0 >= 5), (6, 5));
        assert_eq!(beside((5, 5), |_| false), (5, 5));
        assert_eq!(beside((i32::MIN, i32::MAX), |p| p.0 > i32::MIN).1, i32::MAX);
    }

    #[test]
    fn a_control_that_did_not_move_is_at_the_same_place() {
        assert!(same_place((10, 10), (12, 8)));
        assert!(!same_place((10, 10), (10, 20)));
        assert!(!same_place((i32::MIN, 0), (i32::MAX, 0)));
    }

    #[test]
    fn a_drop_goes_to_the_windows_seen_before_or_to_a_new_one_of_the_own_program() {
        let (began, end, other, new) = (1, 2, 3, 4);
        let before = [began, end, other];
        let may = |on, own| may_land(on, began, end, &before, own);
        assert!(may(end, false) && may(began, true));
        // What is dragged is shown in a window that was not there.
        assert!(may(new, true) && !may(new, false));
        // A second window of the program is not the place that was meant.
        assert!(!may(other, true) && !may(other, false));
        // No window at all is right only when there was none at the end.
        assert!(!may(0, false) && may_land(0, began, 0, &before, false));
        assert!(!may_land(0, 0, end, &before, false));
    }

    #[test]
    fn a_click_asks_about_the_keyboard_only_for_its_modifiers() {
        // The keyboard is where the point 0,0 is.
        let right = In(|(x, _)| x > 0);
        assert!(may_click::<u8>(&right, (5, 5), &[]).is_ok());
        let code = may_click(&right, (5, 5), &[1]).unwrap_err().code;
        assert_eq!(code, ErrorCode::OutOfScope);
        assert!(may_click(&Anywhere, (5, 5), &[1]).is_ok());
        assert!(may_click::<u8>(&right, (-5, 5), &[]).is_err());
    }

    #[test]
    fn the_longest_way_is_done_well_inside_the_time_limit() {
        let far = Way::new(
            (-9000, -9000),
            &[(9000, 9000), (-9000, 9000)],
            (9000, -9000),
        )
        .unwrap();
        assert!(far.time() + ms(1000) <= ms(MAX_DRAG_MS));
        let short = way((0, 0), (1, 0));
        assert!(short.time() >= PRESS_REST + MIN_TRAVEL + END_REST);
        assert!(short.time() < ms(500));
    }

    #[test]
    fn a_drag_presses_moves_in_small_steps_and_lets_go_at_the_end() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        let way = way((100, 100), (500, 400));
        drag(&mouse, &way, &time, &fine, &Anywhere, &fine).unwrap();
        assert_eq!(
            mouse.did.borrow()[..2],
            [Did::Go((100, 100)), Did::Press((100, 100))]
        );
        assert_eq!(mouse.last(), Did::Release((500, 400)));
        assert_eq!(mouse.presses_and_releases(), (1, 1));
        let moves = mouse.moves();
        assert_eq!(*moves.last().unwrap(), (500, 400));
        assert!(moves.len() > 20, "{} moves", moves.len());
        // The first few pixels, where an app decides that it is a drag, are
        // seen one or two at a time.
        assert!(
            moves[..3].iter().all(|(x, _)| *x < 110),
            "{:?}",
            &moves[..3]
        );
        let mut before = way.start();
        for at in moves {
            let step = f64::from(at.0 - before.0).hypot(f64::from(at.1 - before.1));
            assert!(step < 24.0, "{step} pixels from {before:?} to {at:?}");
            before = at;
        }
        assert!(time.now() >= way.time() && time.now() < way.time() + ms(50));
        assert!(!anything_down());
    }

    #[test]
    fn a_drag_visits_every_point_on_its_way() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        let square = [(300, 10), (300, 300), (10, 300)];
        let way = Way::new((10, 10), &square, (10, 10)).unwrap();
        drag(&mouse, &way, &time, &fine, &Anywhere, &fine).unwrap();
        let moves = mouse.moves();
        let mut from = 0;
        for corner in square {
            let at = moves[from..].iter().position(|p| *p == corner);
            from += at.unwrap_or_else(|| panic!("{corner:?} not visited in order"));
        }
        assert_eq!(mouse.last(), Did::Release((10, 10)));
    }

    #[test]
    fn a_step_of_a_single_pixel_is_a_drag_too() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        drag(&mouse, &way((7, 7), (8, 7)), &time, &fine, &Anywhere, &fine).unwrap();
        assert_eq!(
            *mouse.did.borrow(),
            [
                Did::Go((7, 7)),
                Did::Press((7, 7)),
                Did::Move((8, 7)),
                Did::Release((8, 7))
            ]
        );
    }

    #[test]
    fn nothing_is_pressed_after_a_stop_or_while_the_person_is_busy() {
        for code in [ErrorCode::Stopped, ErrorCode::Paused] {
            let (mouse, time) = (Pretend::default(), Time::default());
            let way = way((0, 0), (90, 0));
            let cut = drag(&mouse, &way, &time, &after(0, code), &Anywhere, &fine).unwrap_err();
            assert_eq!(cut.why.code, code);
            assert_eq!(cut.after, None);
            assert!(mouse.did.borrow().is_empty());
            assert_eq!(cut.of_drag(&way), "no more");
        }
    }

    #[test]
    fn what_comes_while_the_pointer_goes_to_the_start_prevents_the_press() {
        let way = way((100, 100), (900, 100));
        let time = Time::default();
        let went = |mouse: &Pretend, cut: Cut, code| {
            assert_eq!((cut.why.code, cut.after), (code, None));
            assert_eq!(*mouse.did.borrow(), [Did::Go((100, 100))], "{code:?}");
        };
        // A stop or the person's input, also while the engine looks at what
        // is at the start.
        for code in [ErrorCode::Stopped, ErrorCode::Paused] {
            let mouse = Pretend::default();
            let clear = after(1, code);
            let cut = drag(&mouse, &way, &time, &clear, &Anywhere, &fine).unwrap_err();
            went(&mouse, cut, code);

            let (mouse, came) = (Pretend::default(), Cell::new(false));
            let looks = || {
                came.set(true);
                Ok(())
            };
            let clear = || match came.get() {
                true => Err(Error::new(code, "no more")),
                false => Ok(()),
            };
            let cut = super::drag(&mouse, &way, &time, &clear, &Anywhere, &looks, &fine);
            went(&mouse, cut.unwrap_err(), code);
        }
        // Another window over the start, inside the bounds and outside.
        let mouse = Pretend::default();
        let covered = || Err(Error::refused("another window came over it"));
        let cut = super::drag(&mouse, &way, &time, &fine, &Anywhere, &covered, &fine);
        went(&mouse, cut.unwrap_err(), ErrorCode::Refused);
        let (mouse, asked) = (Pretend::default(), AtomicUsize::new(0));
        let late = In(|at| at != (100, 100) || asked.fetch_add(1, Ordering::SeqCst) < 1);
        let cut = drag(&mouse, &way, &time, &fine, &late, &fine).unwrap_err();
        went(&mouse, cut, ErrorCode::OutOfScope);
        // A window that takes no input of ours, at the start or at the end,
        // where the button would not come up.
        for at in [way.start(), way.end()] {
            let mouse = Pretend {
                unready: Some(at),
                ..Pretend::default()
            };
            let cut = drag(&mouse, &way, &time, &fine, &Anywhere, &fine).unwrap_err();
            went(&mouse, cut, ErrorCode::NoAccess);
        }
    }

    #[test]
    fn a_window_that_comes_while_the_bounds_are_asked_gets_no_press_and_no_drop() {
        let _alone = alone();
        let way = way((0, 0), (300, 0));
        // The start is asked about twice before the press. The end is asked
        // about before the press, before the move there and before the drop.
        for (at, last, presses) in [(way.start(), 2, 0), (way.end(), 3, 1)] {
            let (mouse, time) = (Pretend::default(), Time::default());
            let asked = AtomicUsize::new(0);
            let slow = In(|p| {
                asked.fetch_add(usize::from(p == at), Ordering::SeqCst);
                true
            });
            let looks = || match asked.load(Ordering::SeqCst) < last {
                true => Ok(()),
                false => Err(Error::refused("another window came over it")),
            };
            let cut = super::drag(&mouse, &way, &time, &fine, &slow, &looks, &looks);
            assert_eq!(cut.unwrap_err().why.code, ErrorCode::Refused);
            assert_eq!(mouse.presses_and_releases(), (presses, presses));
            assert_ne!(mouse.last(), Did::Release(way.end()));
        }
    }

    #[test]
    fn a_stop_or_the_persons_input_on_the_way_lets_go_where_the_drag_began() {
        let _alone = alone();
        for code in [ErrorCode::Stopped, ErrorCode::Paused] {
            for yes in [2, 3, 20, 40] {
                let (mouse, time) = (Pretend::default(), Time::default());
                let way = way((100, 100), (900, 100));
                let cut =
                    drag(&mouse, &way, &time, &after(yes, code), &Anywhere, &fine).unwrap_err();
                assert_eq!(cut.why.code, code);
                assert_eq!(cut.at, Some((100, 100)));
                assert_eq!(mouse.presses_and_releases(), (1, 1));
                assert_eq!(mouse.last(), Did::Release((100, 100)));
                let said = cut.of_drag(&way);
                assert!(
                    said.contains("let go where the drag began: no more"),
                    "{said}"
                );
                assert!(!anything_down());
            }
        }
    }

    #[test]
    fn a_way_across_a_place_out_of_bounds_never_starts() {
        let (mouse, time) = (Pretend::default(), Time::default());
        // Only a strip ten pixels wide in the middle is out.
        let strip = In(|(x, _)| !(400..410).contains(&x));
        let way = way((100, 100), (900, 100));
        let cut = drag(&mouse, &way, &time, &fine, &strip, &fine).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::OutOfScope);
        assert!(mouse.did.borrow().is_empty());
        // The start, a point on the way and the end count as well.
        for out in [(0, 0), (50, 50), (99, 0)] {
            let around = Way::new((0, 0), &[(50, 50)], (99, 0)).unwrap();
            let all_but = In(move |p| p != out);
            assert!(drag(&mouse, &around, &time, &fine, &all_but, &fine).is_err());
            assert!(mouse.did.borrow().is_empty(), "{out:?}");
        }
    }

    #[test]
    fn a_window_that_slides_under_the_pointer_is_never_touched() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        // A hundred questions before the press, a few moves, and then
        // everything right of 300 is out.
        let asked = AtomicUsize::new(0);
        let slides = In(|(x, _)| {
            let n = asked.fetch_add(1, Ordering::SeqCst);
            n < 115 || x <= 300
        });
        let way = way((100, 100), (900, 100));
        let cut = drag(&mouse, &way, &time, &fine, &slides, &fine).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::OutOfScope);
        assert_eq!(mouse.last(), Did::Release((100, 100)));
        let moves = mouse.moves();
        assert!(!moves.is_empty() && moves.iter().all(|(x, _)| *x <= 300));
    }

    #[test]
    fn when_the_start_is_out_of_bounds_by_then_it_lets_go_at_the_last_allowed_point() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        let asked = AtomicUsize::new(0);
        let slides = In(|_| asked.fetch_add(1, Ordering::SeqCst) < 140);
        let way = way((100, 100), (900, 100));
        let cut = drag(&mouse, &way, &time, &fine, &slides, &fine).unwrap_err();
        let last = *mouse.moves().last().unwrap();
        assert_ne!(last, (100, 100));
        assert_eq!(mouse.last(), Did::Release(last));
        assert_eq!(cut.at, Some(last));
        let said = cut.of_drag(&way);
        assert!(
            said.contains(&format!("at {},{}", last.0, last.1)),
            "{said}"
        );
    }

    #[test]
    fn a_drag_that_takes_too_long_is_ended() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        // Every question takes two seconds.
        let slow = || {
            time.sleep(ms(2000));
            Ok(())
        };
        let way = way((100, 100), (900, 100));
        let cut = drag(&mouse, &way, &time, &slow, &Anywhere, &fine).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::Timeout);
        assert_eq!(mouse.last(), Did::Release((100, 100)));
        assert_eq!(mouse.presses_and_releases(), (1, 1));
    }

    #[test]
    fn a_move_the_system_does_not_take_ends_the_drag_with_the_button_up() {
        let _alone = alone();
        let time = Time::default();
        let mouse = Pretend {
            move_fails: Some(5),
            ..Pretend::default()
        };
        let cut = drag(
            &mouse,
            &way((0, 0), (300, 0)),
            &time,
            &fine,
            &Anywhere,
            &fine,
        )
        .unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::Os);
        assert_eq!(mouse.last(), Did::Release((0, 0)));
    }

    #[test]
    fn a_press_the_system_does_not_take_is_not_let_go() {
        let _alone = alone();
        let time = Time::default();
        let mouse = Pretend {
            press_fails: true,
            ..Pretend::default()
        };
        let cut = drag(
            &mouse,
            &way((0, 0), (300, 0)),
            &time,
            &fine,
            &Anywhere,
            &fine,
        )
        .unwrap_err();
        assert_eq!(cut.after, None);
        assert_eq!(*mouse.did.borrow(), [Did::Go((0, 0))]);
        assert!(!anything_down());
    }

    #[test]
    fn an_end_that_is_covered_by_then_gets_no_drop() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        let covered = || Err(Error::refused("another window came over it"));
        let way = way((0, 0), (300, 0));
        let cut = drag(&mouse, &way, &time, &fine, &Anywhere, &covered).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::Refused);
        assert_eq!(mouse.moves().last(), Some(&(300, 0)));
        assert_eq!(mouse.last(), Did::Release((0, 0)));
    }

    #[test]
    fn an_end_that_is_out_of_bounds_by_then_gets_no_drop() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        // It is asked before the press, before the move there, and once more
        // after the pointer has rested there. By then it is out.
        let asked = AtomicUsize::new(0);
        let late = In(|at| at != (300, 0) || asked.fetch_add(1, Ordering::SeqCst) < 2);
        let way = way((0, 0), (300, 0));
        let cut = drag(&mouse, &way, &time, &fine, &late, &fine).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::OutOfScope);
        assert_eq!(mouse.moves().last(), Some(&(300, 0)));
        assert_eq!(mouse.last(), Did::Release((0, 0)));
    }

    #[test]
    fn a_stop_or_the_persons_input_just_before_the_drop_prevents_it() {
        let _alone = alone();
        for code in [ErrorCode::Stopped, ErrorCode::Paused] {
            let (mouse, time) = (Pretend::default(), Time::default());
            // It comes while the engine looks at what is at the end.
            let came = Cell::new(false);
            let looks = || {
                came.set(true);
                Ok(())
            };
            let clear = || match came.get() {
                true => Err(Error::new(code, "no more")),
                false => Ok(()),
            };
            let way = way((0, 0), (300, 0));
            let cut = drag(&mouse, &way, &time, &clear, &Anywhere, &looks).unwrap_err();
            assert_eq!(cut.why.code, code);
            assert_eq!(mouse.moves().last(), Some(&(300, 0)));
            assert_eq!(mouse.last(), Did::Release((0, 0)));
        }
    }

    #[test]
    fn a_release_the_system_does_not_take_is_reported() {
        let _alone = alone();
        let time = Time::default();
        let mouse = Pretend {
            release_fails: true,
            ..Pretend::default()
        };
        let way = way((0, 0), (300, 0));
        let cut = drag(&mouse, &way, &time, &fine, &Anywhere, &fine).unwrap_err();
        assert!(cut.stuck);
        assert_eq!(cut.at, Some((300, 0)));
        let said = cut.of_drag(&way);
        assert!(said.ends_with("it may still be down"), "{said}");
        assert!(!said.contains("was let go"), "{said}");
    }

    /// Run it, which must panic, without the panic's text on the screen.
    fn panics(run: impl FnOnce()) {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let done = catch_unwind(AssertUnwindSafe(run));
        std::panic::set_hook(hook);
        assert!(done.is_err());
    }

    #[test]
    fn a_panic_anywhere_on_the_way_lets_go_of_the_button() {
        let _alone = alone();
        let way = way((3, 4), (300, 4));
        // In the input layer.
        let (mouse, time) = (
            Pretend {
                move_panics: Some(6),
                ..Pretend::default()
            },
            Time::default(),
        );
        panics(|| {
            let _ = drag(&mouse, &way, &time, &fine, &Anywhere, &fine);
        });
        assert_eq!(mouse.last(), Did::Release((3, 4)));
        // In the question whether to go on.
        let (mouse, time) = (Pretend::default(), Time::default());
        let asked = Cell::new(0);
        let breaks = || {
            asked.set(asked.get() + 1);
            assert!(asked.get() < 9, "a bug");
            Ok(())
        };
        panics(|| {
            let _ = drag(&mouse, &way, &time, &breaks, &Anywhere, &fine);
        });
        assert_eq!(mouse.last(), Did::Release((3, 4)));
        // In the bounds, which are asked again on the way out.
        let (mouse, time) = (Pretend::default(), Time::default());
        let count = AtomicUsize::new(0);
        let broken = In(|_| {
            assert!(count.fetch_add(1, Ordering::SeqCst) < 60, "a bug");
            true
        });
        panics(|| {
            let _ = drag(&mouse, &way, &time, &fine, &broken, &fine);
        });
        assert_eq!(mouse.presses_and_releases(), (1, 1));
        assert_eq!(mouse.last(), Did::Release((3, 4)));
        assert!(!anything_down());
    }

    #[test]
    fn bounds_that_break_only_on_the_way_out_do_not_keep_the_button_down() {
        let _alone = alone();
        let (mouse, time) = (Pretend::default(), Time::default());
        let leaving = std::sync::atomic::AtomicBool::new(false);
        let breaks = In(|_| {
            assert!(!leaving.load(Ordering::SeqCst), "a bug");
            true
        });
        let asked = Cell::new(0);
        let stops = || {
            asked.set(asked.get() + 1);
            if asked.get() > 20 {
                leaving.store(true, Ordering::SeqCst);
                return Err(Error::new(ErrorCode::Stopped, "stopped"));
            }
            Ok(())
        };
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let cut = drag(
            &mouse,
            &way((0, 0), (300, 0)),
            &time,
            &stops,
            &breaks,
            &fine,
        );
        std::panic::set_hook(hook);
        assert_eq!(cut.unwrap_err().why.code, ErrorCode::Stopped);
        assert_eq!(mouse.presses_and_releases(), (1, 1));
    }

    // -------------------------------------------------------------- keys

    /// A keyboard with keys named by letters. `c` and `s` stand for ctrl and
    /// shift.
    #[derive(Default)]
    struct Board {
        did: RefCell<String>,
        /// Down before we came.
        down: Vec<char>,
        /// Pressed by the person after we pressed it.
        persons: RefCell<Vec<char>>,
        /// Input of ours does not arrive now.
        unready: bool,
        press_fails: Option<char>,
        press_panics: Option<char>,
        release_fails: Option<char>,
    }

    impl Board {
        fn did(&self) -> String {
            self.did.borrow().clone()
        }
    }

    impl Keyboard for Board {
        type Key = char;
        fn is_down(&self, key: char) -> bool {
            self.down.contains(&key)
        }
        fn ready(&self) -> Result<()> {
            arrives(!self.unready)
        }
        fn press(&self, key: char) -> Result<()> {
            if self.press_fails == Some(key) {
                return Err(Error::os("not taken"));
            }
            self.did.borrow_mut().push_str(&format!("+{key}"));
            assert_ne!(self.press_panics, Some(key), "a bug");
            Ok(())
        }
        fn release(&self, key: char) -> Result<()> {
            self.did.borrow_mut().push_str(&format!("-{key}"));
            if self.release_fails == Some(key) {
                return Err(Error::os("not taken"));
            }
            Ok(())
        }
        fn persons(&self, key: char) -> bool {
            self.persons.borrow().contains(&key)
        }
    }

    #[test]
    fn a_hold_lasts_ten_milliseconds_to_ten_seconds() {
        assert_eq!(hold_time(10).unwrap(), ms(10));
        assert_eq!(hold_time(10_000).unwrap(), ms(10_000));
        for n in [0, 9, 10_001, u64::MAX] {
            assert_eq!(hold_time(n).unwrap_err().code, ErrorCode::Invalid);
        }
    }

    #[test]
    fn a_hold_presses_in_order_waits_and_lets_go_in_reverse() {
        let _alone = alone();
        for n in [10, 105, 10_000] {
            let (board, time) = (Board::default(), Time::default());
            hold(&board, &['c', 's', 'a'], ms(n), &time, &fine, &Anywhere).unwrap();
            assert_eq!(board.did(), "+c+s+a-a-s-c");
            assert_eq!(time.now(), ms(n));
        }
        assert!(!anything_down());
    }

    #[test]
    fn no_key_is_pressed_after_a_stop_while_the_person_is_busy_or_out_of_bounds() {
        for code in [ErrorCode::Stopped, ErrorCode::Paused] {
            let (board, time) = (Board::default(), Time::default());
            let cut = hold(&board, &['a'], ms(50), &time, &after(0, code), &Anywhere).unwrap_err();
            assert_eq!((cut.why.code, cut.after), (code, None));
            assert_eq!(board.did(), "");
        }
        let (board, time) = (Board::default(), Time::default());
        let cut = hold(&board, &['a'], ms(50), &time, &fine, &In(|_| false)).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::OutOfScope);
        assert_eq!(board.did(), "");
        assert_eq!(cut.of_hold(ms(50)), "outside");
    }

    #[test]
    fn a_hold_presses_nothing_once_another_window_is_in_front() {
        let (board, time) = (Board::default(), Time::default());
        // It comes while the bounds are asked.
        let came = AtomicBool::new(false);
        let slow = In(|_| {
            came.store(true, Ordering::SeqCst);
            true
        });
        let looks = || match came.load(Ordering::SeqCst) {
            true => Err(Error::refused("another window came to the front")),
            false => Ok(()),
        };
        let cut = super::hold(&board, &['a'], ms(50), &time, &fine, &slow, &looks).unwrap_err();
        assert_eq!((cut.why.code, cut.after), (ErrorCode::Refused, None));
        // A stop or the person's input during that look.
        for code in [ErrorCode::Stopped, ErrorCode::Paused] {
            let looked = Cell::new(false);
            let looks = || {
                looked.set(true);
                Ok(())
            };
            let clear = || match looked.get() {
                true => Err(Error::new(code, "no more")),
                false => Ok(()),
            };
            let cut = super::hold(&board, &['a'], ms(50), &time, &clear, &Anywhere, &looks);
            assert_eq!(cut.unwrap_err().why.code, code);
        }
        assert_eq!(board.did(), "");
    }

    #[test]
    fn no_key_goes_down_where_our_input_does_not_arrive() {
        let time = Time::default();
        let board = Board {
            unready: true,
            ..Board::default()
        };
        let cut = hold(&board, &['c', 'a'], ms(50), &time, &fine, &Anywhere).unwrap_err();
        assert_eq!((cut.why.code, cut.after), (ErrorCode::NoAccess, None));
        assert!(!cut.stuck);
        let click = || -> Result<()> { panic!("no click without its modifiers") };
        let e = with_modifiers(&board, &['c'], &time, click).unwrap_err();
        assert_eq!(e.code, ErrorCode::NoAccess);
        assert_eq!(board.did(), "");
        // A click alone holds nothing down.
        with_modifiers(&board, &[], &time, fine).unwrap();
    }

    #[test]
    fn a_hold_ends_early_on_a_stop_and_on_the_persons_input() {
        let _alone = alone();
        for code in [ErrorCode::Stopped, ErrorCode::Paused] {
            let (board, time) = (Board::default(), Time::default());
            let keys = ['c', 'a'];
            let cut = hold(&board, &keys, ms(9000), &time, &after(11, code), &Anywhere);
            let cut = cut.unwrap_err();
            assert_eq!(cut.why.code, code);
            assert_eq!(board.did(), "+c+a-a-c");
            assert_eq!(cut.after, Some(TICK * 10));
            assert_eq!(
                cut.of_hold(ms(9000)),
                "let go after 120 of 9000 ms: no more"
            );
        }
    }

    #[test]
    fn a_hold_ends_when_the_keyboard_goes_out_of_bounds() {
        let _alone = alone();
        let (board, time) = (Board::default(), Time::default());
        let asked = AtomicUsize::new(0);
        let leaves = In(|_| asked.fetch_add(1, Ordering::SeqCst) < 3);
        let cut = hold(&board, &['a'], ms(9000), &time, &fine, &leaves).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::OutOfScope);
        assert_eq!(board.did(), "+a-a");
        let after = cut.after.unwrap();
        assert!((ms(300)..ms(400)).contains(&after), "{after:?}");
    }

    /// Bounds that look at what a key would press tell the two apart.
    #[test]
    fn a_hold_asks_about_the_keyboard_once_before_the_press_and_then_as_held() {
        #[derive(Default)]
        struct Asked(Mutex<Vec<&'static str>>);
        impl Bounds for Asked {
            fn points(&self, _points: &[Point]) -> Result<()> {
                Ok(())
            }
            fn keyboard(&self) -> Result<()> {
                self.0.lock().unwrap().push("before");
                Ok(())
            }
            fn keys_held(&self) -> Result<()> {
                self.0.lock().unwrap().push("held");
                Ok(())
            }
        }
        let _alone = alone();
        let (board, time, asked) = (Board::default(), Time::default(), Asked::default());
        hold(&board, &['a'], ms(250), &time, &fine, &asked).unwrap();
        assert_eq!(*asked.0.lock().unwrap(), ["before", "held", "held"]);
    }

    #[test]
    fn a_question_that_takes_long_does_not_make_a_hold_longer_than_that() {
        let _alone = alone();
        let (board, time) = (Board::default(), Time::default());
        let slow = || {
            time.sleep(ms(700));
            Ok(())
        };
        // One question before the press and one after it.
        hold(&board, &['a'], ms(50), &time, &slow, &Anywhere).unwrap();
        assert_eq!(board.did(), "+a-a");
        assert!(time.now() <= ms(1400) + TICK);
    }

    #[test]
    fn a_key_the_system_does_not_take_ends_the_hold_with_the_others_up() {
        let _alone = alone();
        let time = Time::default();
        let board = Board {
            press_fails: Some('a'),
            ..Board::default()
        };
        let keys = ['c', 's', 'a'];
        let cut = hold(&board, &keys, ms(50), &time, &fine, &Anywhere).unwrap_err();
        assert_eq!((cut.why.code, cut.after), (ErrorCode::Os, None));
        assert_eq!(board.did(), "+c+s-s-c");
    }

    #[test]
    fn a_panic_lets_go_of_every_key() {
        let _alone = alone();
        // While the keys are down.
        let (board, time) = (Board::default(), Time::default());
        let asked = Cell::new(0);
        let breaks = || {
            asked.set(asked.get() + 1);
            assert!(asked.get() < 5, "a bug");
            Ok(())
        };
        panics(|| {
            let _ = hold(&board, &['c', 'a'], ms(900), &time, &breaks, &Anywhere);
        });
        assert_eq!(board.did(), "+c+a-a-c");
        // In the press itself, after the key went down.
        let board = Board {
            press_panics: Some('a'),
            ..Board::default()
        };
        panics(|| {
            let _ = hold(&board, &['c', 'a'], ms(900), &time, &fine, &Anywhere);
        });
        assert_eq!(board.did(), "+c+a-a-c");
        // In the click between modifiers.
        let board = Board::default();
        panics(|| {
            let _ = with_modifiers(&board, &['c', 's'], &time, || -> Result<()> {
                panic!("a bug")
            });
        });
        assert_eq!(board.did(), "+c+s-s-c");
        assert!(!anything_down());
    }

    #[test]
    fn a_modifier_the_person_holds_is_neither_pressed_nor_let_go() {
        let _alone = alone();
        let time = Time::default();
        let board = Board {
            down: vec!['c'],
            ..Board::default()
        };
        hold(&board, &['c', 's', 'a'], ms(50), &time, &fine, &Anywhere).unwrap();
        assert_eq!(board.did(), "+s+a-a-s");
        let board = Board {
            down: vec!['c'],
            ..Board::default()
        };
        with_modifiers(&board, &['c', 's'], &time, fine).unwrap();
        assert_eq!(board.did(), "+s-s");
        // The key itself is down already: it is not ours to hold.
        let board = Board {
            down: vec!['a'],
            ..Board::default()
        };
        let cut = hold(&board, &['c', 'a'], ms(50), &time, &fine, &Anywhere).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::Refused);
        assert_eq!(board.did(), "");
    }

    #[test]
    fn a_key_the_person_presses_meanwhile_is_theirs_to_let_go() {
        let _alone = alone();
        let (board, time) = (Board::default(), Time::default());
        let asked = Cell::new(0);
        // The person reaches for ctrl, as for the stop key.
        let person = || {
            asked.set(asked.get() + 1);
            if asked.get() < 5 {
                return Ok(());
            }
            board.persons.borrow_mut().push('c');
            Err(Error::new(ErrorCode::Paused, "the person"))
        };
        let cut = hold(&board, &['c', 'a'], ms(900), &time, &person, &Anywhere).unwrap_err();
        assert_eq!(cut.why.code, ErrorCode::Paused);
        assert_eq!(board.did(), "+c+a-a");
    }

    #[test]
    fn modifiers_are_down_around_the_click_and_up_after_an_error() {
        let _alone = alone();
        let (board, time) = (Board::default(), Time::default());
        let done = with_modifiers(&board, &['c', 's'], &time, || {
            board.did.borrow_mut().push_str(" click ");
            Ok(7)
        });
        assert_eq!(done.unwrap(), 7);
        assert_eq!(board.did(), "+c+s click -s-c");
        let board = Board::default();
        let failed: Result<()> = with_modifiers(&board, &['c'], &time, || Err(Error::os("no")));
        assert_eq!(failed.unwrap_err().message, "no");
        assert_eq!(board.did(), "+c-c");
        // None asked for: nothing but the click.
        let board = Board::default();
        with_modifiers(&board, &[], &time, fine).unwrap();
        assert_eq!(board.did(), "");
    }

    #[test]
    fn a_key_that_does_not_come_up_is_reported() {
        let _alone = alone();
        let time = Time::default();
        let board = Board {
            release_fails: Some('a'),
            ..Board::default()
        };
        let cut = hold(&board, &['c', 'a'], ms(50), &time, &fine, &Anywhere).unwrap_err();
        assert!(cut.stuck);
        // The rest is let go all the same.
        assert_eq!(board.did(), "+c+a-a-c");
        assert!(cut.of_hold(ms(50)).ends_with("may still be down"));
        // The key was not taken, and then neither was the release of ctrl.
        let board = Board {
            press_fails: Some('a'),
            release_fails: Some('c'),
            ..Board::default()
        };
        let cut = hold(&board, &['c', 'a'], ms(50), &time, &fine, &Anywhere).unwrap_err();
        assert_eq!(cut.after, Some(ms(0)));
        assert!(cut.of_hold(ms(50)).ends_with("may still be down"));
        let sticks = || Board {
            release_fails: Some('c'),
            ..Board::default()
        };
        let e = with_modifiers(&sticks(), &['c'], &time, fine).unwrap_err();
        assert_eq!(e.code, ErrorCode::Os);
        assert!(e.message.starts_with("clicked; "), "{e}");
        assert!(e.message.ends_with("may still be down"), "{e}");
        // An error of the click is not lost over it.
        let no = || -> Result<()> { Err(Error::invalid("no")) };
        let e = with_modifiers(&sticks(), &['c'], &time, no).unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid);
        assert!(e.message.starts_with("no; "), "{e}");
        assert!(e.message.ends_with("may still be down"), "{e}");
    }

    #[test]
    fn what_is_down_is_counted_while_it_is_down() {
        let _alone = alone();
        assert!(!anything_down());
        let let_go = Cell::new(0);
        let held = Held::new(|| let_go.set(let_go.get() + 1));
        assert!(anything_down());
        drop(held);
        assert_eq!(let_go.get(), 1);
        assert!(!anything_down());
    }
}
