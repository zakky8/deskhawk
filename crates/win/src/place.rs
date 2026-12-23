//! Is a control really at the place its app reports?
//!
//! A click goes to the centre of the rectangle that the app gives for the
//! control. The rectangle can be wrong (a browser has been seen to report a
//! panel where the page had scrolled it, while on screen it had not moved),
//! and another part of the same window can lie over the control. So the
//! window is asked the other way round as well: what is at this point?
//!
//! Only Chromium content is asked (see [`is_chromium`]): the wrong places were
//! measured there, and in other toolkits a focus that moves can choose
//! something, such as a radio button or a list item.
//!
//! What can be asked here is asked of the app and takes time. It belongs
//! before the last looks that a step takes right before its input.

use std::time::{Duration, Instant};

use deskhawk_core::{Rect, Result};
use windows::core::BSTR;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Accessibility::{
    IUIAutomationElement, IUIAutomationTreeWalker, UIA_DocumentControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{HTCLOSE, HTMAXBUTTON, HTMINBUTTON};

use crate::pool::Uia;
use crate::winlist;

/// How long the whole question may take. Without an answer by then nothing
/// is known, and the step goes on as if it had not been asked.
pub(crate) const ANSWER_DEADLINE: Duration = Duration::from_millis(500);
/// How long a control may take to accept the keyboard focus.
pub(crate) const FOCUS_DEADLINE: Duration = Duration::from_millis(500);
/// How long the way up to the page of a control may take. It ends before
/// [`FOCUS_DEADLINE`], up to which the step waits for it, so that a slow way
/// is "no page found" rather than an app that does not answer.
pub(crate) const PAGE_DEADLINE: Duration = Duration::from_millis(400);
const _: () = assert!(PAGE_DEADLINE.as_millis() < FOCUS_DEADLINE.as_millis());
/// A place that has not changed this long after the focus came stays where
/// it is. A browser needed 20 to 40 ms (measured).
const SETTLE_FIRST: Duration = Duration::from_millis(200);
/// The longest wait for a place that keeps changing, as while a page scrolls
/// the control into view.
const SETTLE_MOST: Duration = Duration::from_millis(500);
/// The time between two reads of the place.
const SETTLE_STEP: Duration = Duration::from_millis(20);
/// The time between two questions about the same point.
const ASK_AGAIN: Duration = Duration::from_millis(30);
/// The most parents looked at on the way up from what is at the point.
const MAX_PARENTS: usize = 64;

/// What is at the point where a control is said to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// The control, or something inside it.
    Itself,
    /// Something else in its window: the control is not there, or it is
    /// covered.
    Other,
    /// No answer, or one about another window.
    Unknown,
}

/// What the app said about a control and its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub found: Found,
    /// It is enabled and can take the keyboard focus.
    pub takes_focus: bool,
    /// It has the keyboard focus already.
    pub has_focus: bool,
    /// The app says that it shows. A browser says that it does not of a
    /// control in a page whose wrong place is outside the page.
    pub shows: bool,
}

/// What to ask about a place that a control reports: what is at its centre
/// (`Some(Some(_))`), nothing because the place is outside its window and so
/// is wrong (`Some(None)`), or nothing because the step is refused anyway:
/// another window covers it, or it is empty (`None`). `ours` says that the
/// control's window, or one it owns, is at the centre.
pub(crate) fn to_ask(ours: bool, place: Rect, window: Rect) -> Option<Option<(i32, i32)>> {
    let (x, y) = place.center();
    if ours {
        Some(Some((x, y)))
    } else if !place.is_empty() && !window.contains(x, y) {
        Some(None)
    } else {
        None
    }
}

/// What can make an app report the right place of a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nudge {
    /// Give the control the keyboard focus.
    Focus,
    /// Give it to the page the control is in, and back. A browser corrects
    /// the place when the focus moves, not when a control that has it gets it
    /// again (measured).
    RoundTrip,
}

/// The nudge for a control about which the app said this, if any.
pub(crate) fn nudge(answer: Answer) -> Option<Nudge> {
    if answer.found != Found::Other || !answer.takes_focus {
        None
    } else if answer.has_focus {
        Some(Nudge::RoundTrip)
    } else {
        Some(Nudge::Focus)
    }
}

/// A browser draws the buttons of its title bar itself, and something that is
/// not one of them answers at their places (measured). There the window's own
/// answer to a hit test counts: a control that shows and is on such a button
/// is that button, and gets no focus. `None`, a window too busy to answer,
/// may be the same: whether the button closes the window is asked again right
/// before the click.
pub(crate) fn is_window_button(shows: bool, hit: Option<usize>) -> bool {
    let own = [HTMINBUTTON, HTMAXBUTTON, HTCLOSE];
    shows && hit.is_none_or(|hit| own.iter().any(|own| *own as usize == hit))
}

/// Does the place stand still after the focus came? `before` is the place in
/// doubt, `last` and `now` are the last two reads.
fn settled(before: Rect, last: Rect, now: Rect, waited: Duration) -> bool {
    if now == before {
        waited >= SETTLE_FIRST
    } else {
        now == last || waited >= SETTLE_MOST
    }
}

/// Read the place of a control until it stands still. `read` asks the app.
/// Also says whether it was still changing when the wait ended.
pub(crate) fn wait_for_place(
    before: Rect,
    read: impl Fn() -> Result<Rect>,
) -> Result<(Rect, bool)> {
    let begun = Instant::now();
    let mut last = before;
    loop {
        let now = read()?;
        if settled(before, last, now, begun.elapsed()) {
            return Ok((now, now != before && now != last));
        }
        last = now;
        std::thread::sleep(SETTLE_STEP);
    }
}

/// What a step did with the keyboard focus before its click.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Moved {
    /// Nothing.
    #[default]
    No,
    /// It cannot be known: a call that moves it did not come back in time, or
    /// the one that gives it to the page failed.
    Unsure,
    /// The control got it.
    Given,
    /// The app answered the call that gives it to the control with an error.
    /// It can have acted before that.
    GivenError,
    /// Its page has it. The control had it before.
    ToPage,
    /// Its page got it and the control has it again.
    Back,
    /// Its page got it, and the call that gives it back did not come back in
    /// time.
    MaybeBack,
    /// Its page got it, and the app answered the call that gives it back with
    /// an error.
    BackError,
}

impl Moved {
    /// For the detail of a step that sends no click after all.
    pub(crate) fn clause(self) -> Option<&'static str> {
        Some(match self {
            Moved::No => return None,
            Moved::Unsure => "the keyboard focus may have moved",
            Moved::Given => "the keyboard focus had been moved to the control",
            Moved::GivenError => {
                "the app had answered the call that gives the control the keyboard focus with an error"
            }
            Moved::ToPage => {
                "the keyboard focus had been moved to the control's page and was not put back"
            }
            Moved::Back => "the keyboard focus had been moved to the control's page and back",
            Moved::MaybeBack => {
                "the keyboard focus had been moved to the control's page and may be back"
            }
            Moved::BackError => {
                "the keyboard focus had been moved to the control's page, and the app had answered the call that gives it back with an error"
            }
        })
    }
}

/// How the place of a control turned out after the focus had moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Unchanged,
    Changed,
    /// It changed, and the app says that something else is there as well.
    Covered,
    /// It changed, and there was no answer about what is there.
    Unasked,
    /// It had not come to rest when the click went out.
    Moving,
}

/// What is said of a click that went out after the focus had moved.
pub(crate) fn outcome(moved: Moved, place: Place) -> String {
    let did = match moved {
        Moved::No => return String::new(),
        Moved::Unsure => "the keyboard focus may have moved",
        Moved::Given => "it got the keyboard focus before the click",
        Moved::GivenError => {
            "the app answered the call that gives it the keyboard focus with an error"
        }
        Moved::ToPage => "the keyboard focus went to its page before the click",
        Moved::Back => "the keyboard focus went to its page and back before the click",
        Moved::MaybeBack => {
            "the keyboard focus went to its page before the click and may be back"
        }
        Moved::BackError => {
            "the keyboard focus went to its page before the click, and the app answered the call that gives it back with an error"
        }
    };
    let then = match place {
        Place::Unchanged => "its place did not change, so the click may have hit something else",
        Place::Changed => "its place changed, and the click went to the new one",
        Place::Covered => {
            "its place changed, and the click went to the new one although the app said that something else is there too, which may have got it"
        }
        Place::Unasked => {
            "its place changed, and the click went to the new one, but what is there now could not be asked"
        }
        Place::Moving => {
            "its place was still changing at the click, which may have hit something else"
        }
    };
    format!("something else was at the control's place: {did}; {then}")
}

/// Is this a control of Chromium, in a page or in the browser's own frame?
/// Asks the app.
pub(crate) fn is_chromium(control: &IUIAutomationElement) -> bool {
    // SAFETY: a plain question about a live element.
    unsafe { control.CurrentFrameworkId() }.is_ok_and(|name| is_chromium_name(&name))
}

fn is_chromium_name(framework: &BSTR) -> bool {
    framework == "Chrome"
}

/// The answers that count for nothing. The first answer of a Chromium browser
/// is a guess from the very rectangles that are in doubt; asking makes it
/// look, and it gives what it found to the next question (measured).
const IGNORED: usize = 1;
/// The answers after those. A right control is still missed now and then, so
/// a "no" is asked about again; the first one that names the control ends it.
const COUNTED: usize = 3;

/// Ask what is at a point by `ask`, resting in between by `rest`.
fn asked(mut ask: impl FnMut() -> Found, mut rest: impl FnMut()) -> Found {
    for _ in 0..IGNORED {
        ask();
        rest();
    }
    let mut found = Found::Unknown;
    for nth in 0..COUNTED {
        if nth > 0 {
            rest();
        }
        found = ask();
        if found != Found::Other {
            break;
        }
    }
    found
}

/// What is at a place: outside the window (`None`) it is not the control, and
/// nothing is asked. Otherwise `look` finds out.
fn found_at(at: Option<(i32, i32)>, look: impl FnOnce((i32, i32)) -> Found) -> Found {
    at.map_or(Found::Other, look)
}

/// Ask what is at `at`, the centre of the place that `control` of `window`
/// reports. `None` is a place outside the window: the control cannot be there
/// and nothing is asked about it. Runs on a pool worker.
///
/// The system's own question is used (UI Automation's element from a point).
/// Like the mouse, it goes through DeskHawk's own click-through windows
/// (tested); should an answer name one of them all the same, it is no answer.
pub(crate) fn ask(
    uia: &Uia,
    control: &IUIAutomationElement,
    window: u64,
    at: Option<(i32, i32)>,
) -> Answer {
    let until = Instant::now() + ANSWER_DEADLINE;
    // SAFETY: plain questions about a live element; each fails cleanly when
    // it is gone.
    let (has_focus, shows) = unsafe {
        let is = |read: windows::core::Result<windows::core::BOOL>| read.is_ok_and(|b| b.as_bool());
        let has_focus = is(control.CurrentHasKeyboardFocus());
        (has_focus, !is(control.CurrentIsOffscreen()))
    };
    let takes_focus = can_take_focus(control);
    let found = found_at(at, |at| {
        asked(
            || what_is_at(uia, control, window, at, until),
            || std::thread::sleep(ASK_AGAIN),
        )
    });
    let answer = Answer {
        found,
        takes_focus,
        has_focus,
        shows,
    };
    crate::debug(|| {
        let took = (ANSWER_DEADLINE - until.saturating_duration_since(Instant::now())).as_millis();
        format!("at the place of a control: {answer:?}, {took} ms")
    });
    answer
}

/// Is this enabled, and can it take the keyboard focus?
fn can_take_focus(element: &IUIAutomationElement) -> bool {
    let is = |read: windows::core::Result<windows::core::BOOL>| read.is_ok_and(|b| b.as_bool());
    // SAFETY: plain questions about a live element.
    unsafe { is(element.CurrentIsEnabled()) && is(element.CurrentIsKeyboardFocusable()) }
}

/// The page that `control` is in: the nearest document above it, in the same
/// `window`, that takes the keyboard focus. `None` when there is no such
/// document or it was not found by `until`. It only asks and moves nothing,
/// because the way up takes time and the step looks again before the focus
/// moves. Runs on a pool worker.
pub(crate) fn page_of(
    uia: &Uia,
    control: &IUIAutomationElement,
    window: u64,
    until: Instant,
) -> Option<IUIAutomationElement> {
    // SAFETY: valid interface pointers; every call fails cleanly when an
    // element is gone.
    unsafe {
        let walker = uia.automation.RawViewWalker().ok()?;
        let mut here = control.clone();
        for _ in 0..MAX_PARENTS {
            here = walker.GetParentElement(&here).ok()?;
            if Instant::now() >= until {
                return None;
            }
            let document = here.CurrentControlType() == Ok(UIA_DocumentControlTypeId);
            if document && can_take_focus(&here) {
                let top = window_of(&walker, &here, until)?;
                return belongs(top, window).then_some(here);
            }
        }
    }
    None
}

/// The top-level window an element is in: that of the nearest window at or
/// above it. `None` when it is not found by `until`.
///
/// # Safety
/// Both must be valid interface pointers.
unsafe fn window_of(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    until: Instant,
) -> Option<u64> {
    let mut here = element.clone();
    for _ in 0..MAX_PARENTS {
        let handle = here.CurrentNativeWindowHandle().unwrap_or_default();
        if !handle.is_invalid() {
            return Some(winlist::root_of(handle));
        }
        if Instant::now() >= until {
            return None;
        }
        here = walker.GetParentElement(&here).ok()?;
    }
    None
}

/// Is this top-level window the given one, or one that it owns?
fn belongs(top: u64, window: u64) -> bool {
    top == window || winlist::root_owner_of(winlist::hwnd_of(top)) == window
}

/// Does this end of the way up say that the top was reached? Then there is no
/// parent and no error. Anything else (the element is gone, the app did not
/// answer) says nothing about the control.
fn is_top(e: &windows::core::Error) -> bool {
    e.code().is_ok()
}

/// One turn of the way up: the parent, `None` at the top, and an error where
/// the way is lost, so that nothing is known.
fn parent<T>(got: windows::core::Result<T>) -> std::result::Result<Option<T>, Found> {
    match got {
        Ok(parent) => Ok(Some(parent)),
        Err(e) if is_top(&e) => Ok(None),
        Err(_) => Err(Found::Unknown),
    }
}

fn what_is_at(
    uia: &Uia,
    control: &IUIAutomationElement,
    window: u64,
    (x, y): (i32, i32),
    until: Instant,
) -> Found {
    // SAFETY: valid interface pointers; every call fails cleanly when an
    // element is gone.
    unsafe {
        let Ok(mut here) = uia.automation.ElementFromPoint(POINT { x, y }) else {
            return Found::Unknown;
        };
        let Ok(walker) = uia.automation.RawViewWalker() else {
            return Found::Unknown;
        };
        // The window that the answer is about, once it is known.
        let mut about = None;
        let mut left = MAX_PARENTS;
        loop {
            match uia.automation.CompareElements(&here, control) {
                Ok(same) if same.as_bool() => return Found::Itself,
                Ok(_) => {}
                Err(_) => return Found::Unknown,
            }
            if Instant::now() >= until {
                return Found::Unknown;
            }
            let handle = here.CurrentNativeWindowHandle().unwrap_or_default();
            if !handle.is_invalid() {
                let top = winlist::root_of(handle);
                about = about.or(Some(top));
                if winlist::id_of(handle) == top {
                    break;
                }
            }
            match parent(walker.GetParentElement(&here)) {
                Ok(Some(above)) => here = above,
                Ok(None) => break,
                Err(lost) => return lost,
            }
            left -= 1;
            if left == 0 {
                return Found::Unknown;
            }
        }
        found_other(about, |top| belongs(top, window))
    }
}

/// The answer named something that is not the control, in the top-level
/// window `about`. It counts only when that is a window of the control's app
/// window (`ours`), and never when it is one of DeskHawk itself.
fn found_other(about: Option<u64>, ours: impl Fn(u64) -> bool) -> Found {
    match about {
        Some(top) if !winlist::is_own_window(top) && ours(top) => Found::Other,
        _ => Found::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_control_that_is_elsewhere_and_can_take_it_gets_the_focus() {
        for (found, takes_focus, has_focus, gets) in [
            (Found::Other, true, false, Some(Nudge::Focus)),
            (Found::Other, true, true, Some(Nudge::RoundTrip)),
            // Disabled, or not focusable.
            (Found::Other, false, false, None),
            (Found::Other, false, true, None),
            (Found::Itself, true, false, None),
            (Found::Itself, true, true, None),
            (Found::Unknown, true, false, None),
            (Found::Unknown, true, true, None),
        ] {
            let answer = Answer {
                found,
                takes_focus,
                has_focus,
                shows: true,
            };
            assert_eq!(nudge(answer), gets, "{answer:?}");
        }
    }

    #[test]
    fn a_place_outside_the_window_is_in_doubt_and_a_covered_one_is_not() {
        let window = Rect::new(100, 100, 400, 300);
        let (inside, above) = (Rect::new(120, 200, 40, 20), Rect::new(120, 10, 40, 20));
        assert_eq!(to_ask(true, inside, window), Some(Some((140, 210))));
        // A list that is open can reach out of the window it belongs to.
        assert_eq!(to_ask(true, above, window), Some(Some((140, 20))));
        assert_eq!(to_ask(false, above, window), Some(None));
        assert_eq!(to_ask(false, inside, window), None);
        assert_eq!(to_ask(false, Rect::default(), window), None);
    }

    #[test]
    fn the_buttons_of_a_title_bar_are_known_by_the_windows_own_answer() {
        for button in [HTMINBUTTON, HTMAXBUTTON, HTCLOSE] {
            assert!(is_window_button(true, Some(button as usize)));
            // A control of a page that is only said to be there.
            assert!(!is_window_button(false, Some(button as usize)));
        }
        assert!(is_window_button(true, None));
        // The inside of the window.
        assert!(!is_window_button(true, Some(1)));
    }

    #[test]
    fn a_place_counts_once_it_stands_still_after_the_focus() {
        let ms = Duration::from_millis;
        let (wrong, half, right) = (
            Rect::new(10, 136, 40, 20),
            Rect::new(10, 300, 40, 20),
            Rect::new(10, 386, 40, 20),
        );
        // Unchanged: the app is given a while.
        assert!(!settled(wrong, wrong, wrong, ms(20)));
        assert!(settled(wrong, wrong, wrong, SETTLE_FIRST));
        // Changed: read once more, and again while it moves.
        assert!(!settled(wrong, wrong, half, SETTLE_FIRST));
        assert!(!settled(wrong, half, right, SETTLE_FIRST));
        assert!(settled(wrong, right, right, ms(40)));
        // One that never stands still does not hold the step up.
        assert!(settled(wrong, half, right, SETTLE_MOST));
    }

    #[test]
    fn the_place_is_read_until_it_stands_still() {
        let rect = |y| Rect::new(10, y, 40, 20);
        let places = std::cell::RefCell::new(vec![386, 386, 300, 136]);
        let read = || Ok(rect(places.borrow_mut().pop().unwrap()));
        assert_eq!(wait_for_place(rect(136), read).unwrap(), (rect(386), false));
        assert!(places.borrow().is_empty());
        let gone = || Err(deskhawk_core::Error::os("gone"));
        assert!(wait_for_place(rect(136), gone).is_err());
        // One that never comes to rest is said to be moving; one that never
        // changed is not.
        let y = std::cell::Cell::new(200);
        let moving = || Ok(rect(y.replace(y.get() + 1)));
        assert!(wait_for_place(rect(136), moving).unwrap().1);
        let same = || Ok(rect(136));
        assert_eq!(wait_for_place(rect(136), same).unwrap(), (rect(136), false));
    }

    /// Ask with these answers; also how many were taken and the rests.
    fn asking(answers: &[Found]) -> (Found, usize, usize) {
        let (mut taken, mut rests) = (0, 0);
        let ask = || {
            taken += 1;
            answers[taken - 1]
        };
        let found = asked(ask, || rests += 1);
        (found, taken, rests)
    }

    #[test]
    fn the_first_answer_of_a_browser_counts_for_nothing() {
        use Found::*;
        assert_eq!(asking(&[Itself, Other, Other, Other]).0, Other);
        assert_eq!(asking(&[Other, Itself]), (Itself, 2, 1));
        assert_eq!(asking(&[Other, Unknown]), (Unknown, 2, 1));
    }

    #[test]
    fn a_no_is_asked_about_again() {
        use Found::*;
        assert_eq!(asking(&[Other, Other, Other, Itself]), (Itself, 4, 3));
        assert_eq!(asking(&[Other, Other, Other, Other]), (Other, 4, 3));
    }

    #[test]
    fn a_place_outside_the_window_is_not_the_control_and_nothing_is_asked() {
        let never = |_| panic!("nothing is asked");
        assert_eq!(found_at(None, never), Found::Other);
        let at = found_at(Some((3, 4)), |at| {
            assert_eq!(at, (3, 4));
            Found::Itself
        });
        assert_eq!(at, Found::Itself);
    }

    #[test]
    fn only_the_top_ends_the_way_up_with_an_answer() {
        use windows::core::{Error, HRESULT};
        use windows::Win32::Foundation::E_FAIL;
        use windows::Win32::UI::Accessibility::{UIA_E_ELEMENTNOTAVAILABLE, UIA_E_TIMEOUT};
        assert!(is_top(&Error::empty()));
        assert_eq!(parent(Ok(7)), Ok(Some(7)));
        assert_eq!(parent::<u8>(Err(Error::empty())), Ok(None));
        let gone = [UIA_E_ELEMENTNOTAVAILABLE, UIA_E_TIMEOUT].map(|code| HRESULT(code as i32));
        for code in [gone[0], gone[1], E_FAIL] {
            assert!(!is_top(&Error::from(code)));
            // The element is gone or the app is slow: not "something else".
            assert_eq!(parent::<u8>(Err(Error::from(code))), Err(Found::Unknown));
        }
    }

    #[test]
    fn what_is_said_is_what_was_done() {
        use Moved::*;
        assert_eq!(No.clause(), None);
        assert_eq!(outcome(No, Place::Unchanged), "");
        // A move that failed is never told as one that was made.
        for failed in [GivenError, BackError, MaybeBack, Unsure] {
            let (said, clause) = (outcome(failed, Place::Changed), failed.clause().unwrap());
            for said in [said.as_str(), clause] {
                assert!(
                    !said.contains("it got") && !said.contains("and back"),
                    "{said}"
                );
                // Nor as one that the app did not make: it can fail after it.
                assert!(!said.contains("not taken") && !said.contains("could not be given"));
                let error = [GivenError, BackError].contains(&failed);
                assert_eq!(said.contains("with an error"), error, "{said}");
                // The page got it for certain on the way back.
                let page = [BackError, MaybeBack].contains(&failed);
                assert_eq!(said.contains("page"), page, "{said}");
            }
        }
        assert!(MaybeBack
            .clause()
            .unwrap()
            .ends_with("page and may be back"));
        assert!(Back.clause().unwrap().ends_with("and back"));
        assert!(ToPage.clause().unwrap().ends_with("and was not put back"));
        // Only a changed place where nothing else was found is told without a
        // doubt.
        let new = "its place changed, and the click went to the new one";
        assert!(outcome(Given, Place::Changed).ends_with(new));
        for (place, doubt) in [
            (Place::Unchanged, "may have hit something else"),
            (Place::Moving, "may have hit something else"),
            (
                Place::Covered,
                "something else is there too, which may have got it",
            ),
            (Place::Unasked, "what is there now could not be asked"),
        ] {
            assert!(outcome(Given, place).ends_with(doubt), "{place:?}");
        }
    }

    #[test]
    fn only_chromium_content_is_asked_about() {
        assert!(is_chromium_name(&"Chrome".into()));
        for other in [
            "Win32", "WinForm", "WPF", "XAML", "Qt", "Gecko", "chrome", "",
        ] {
            assert!(!is_chromium_name(&other.into()), "{other}");
        }
    }

    /// A text field of several lines is a document that takes the focus, and
    /// here it has a button in it. The field is far from every screen and
    /// nothing gets the focus.
    #[test]
    fn a_page_is_found_only_in_time_and_in_the_window_of_the_control() {
        use windows::core::w;
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let (tx, rx) = std::sync::mpsc::channel();
        let owner = std::thread::spawn(move || {
            // SAFETY: windows of this thread, which end with it.
            unsafe {
                let make = |class, style, at, inside| {
                    let none = WINDOW_EX_STYLE(0);
                    CreateWindowExW(
                        none, class, None, style, at, at, 60, 40, inside, None, None, None,
                    )
                    .expect("a window")
                };
                let several = WINDOW_STYLE(ES_MULTILINE as u32);
                let page = make(w!("EDIT"), WS_POPUP | WS_VISIBLE | several, 27_200, None);
                let inside = make(w!("BUTTON"), WS_CHILD | WS_VISIBLE, 0, Some(page));
                let ids = [page, inside].map(|h| h.0 as usize);
                tx.send((ids, GetCurrentThreadId())).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
        });
        let ([page, inside], thread) = rx.recv().unwrap();
        let engine = crate::engine::Engine::bare();
        let look = move |uia: &Uia| {
            let element = |h: usize| {
                let h = HWND(h as *mut core::ffi::c_void);
                // SAFETY: the window lives until the end of the test.
                unsafe { uia.automation.ElementFromHandle(h) }.unwrap()
            };
            let (page, window) = (element(page), page as u64);
            let control = element(inside);
            let soon = || Instant::now() + Duration::from_secs(5);
            let found = page_of(uia, &control, window, soon());
            // SAFETY: two live elements.
            let same = found.is_some_and(|found| {
                unsafe { uia.automation.CompareElements(&found, &page) }.is_ok_and(|b| b.as_bool())
            });
            let late = page_of(uia, &control, window, Instant::now()).is_some();
            let elsewhere = page_of(uia, &control, window + 1, soon()).is_some();
            Ok((same, late, elsewhere))
        };
        let answers = engine.pool.run(Duration::from_secs(20), look);
        // SAFETY: a message to the thread this test started.
        unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        owner.join().unwrap();
        assert_eq!(answers.unwrap(), (true, false, false));
    }

    #[test]
    fn an_answer_about_another_window_is_no_answer() {
        assert_eq!(found_other(Some(7), |top| top == 7), Found::Other);
        assert_eq!(found_other(Some(8), |top| top == 7), Found::Unknown);
        assert_eq!(found_other(None, |_| true), Found::Unknown);
        // One of DeskHawk's own never counts, whoever owns it.
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        let class = windows::core::w!("DeskHawkOverlayPlaceTest");
        let own = winlist::tests::far_window(class, WINDOW_EX_STYLE(0), 27_500);
        let own = Some(winlist::id_of(own.0));
        assert_eq!(found_other(own, |_| true), Found::Unknown);
    }
}
