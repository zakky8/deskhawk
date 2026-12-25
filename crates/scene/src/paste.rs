//! `paste`: a text goes over the clipboard into the field with the focus.
//!
//! What was on the clipboard before is kept by a [`Lent`] meanwhile, and
//! [`Kept`], whose drop puts it back, holds that. So every way out does: the
//! end, an error, a stop, the person's own input, the time limit and a panic.
//! A system only says how content is kept and put back ([`Clipboard`]), and
//! its engine what the app shows ([`App`]). The order, the waits and the
//! questions on the way are here, once, and are tested without a desktop.

use std::time::{Duration, Instant};

use deskhawk_core::{Error, ErrorCode, Result, MAX_PASTE_CHARS};

/// How long the clipboard gets to take our text: other programs hold it for
/// a moment at a time, and the program that owns the old content may have to
/// be asked for it.
pub const LEND_WAIT: Duration = Duration::from_millis(1500);
/// How long the clipboard gets to take the old content back.
pub const BACK_WAIT: Duration = Duration::from_millis(2000);

/// Said when the old content could not be put back whole. It does not say
/// why, which would tell what is on the clipboard.
pub const NOT_WHOLE: &str = "what is on the clipboard now could not be put back whole, so it was left alone and nothing was pasted; use `type` instead";

/// Said for a password field.
pub const PASSWORD: &str = "this is a password field, and a paste into it would leave the text on the clipboard for a moment; use `type`";

/// Said when the focus is not in the field that the paste names: the keys
/// would go somewhere else.
pub const NOT_IN_FIELD: &str = "this field does not have the keyboard focus, or its app does not say so, and nothing was pasted; click it, then paste without `into`";

/// Said when the keys may still be waiting in the app.
const LATE: &str =
    "if the app comes to the keys later, it pastes what is on the clipboard then, such as the old content";

/// Said in place of content whose owner marked it as not for viewers. It
/// does not say what the content is.
pub const MARKED: &str = "the program that put this on the clipboard marked it as not for clipboard history and viewers, as password managers do, so it is not read";
/// Said when the clipboard holds something else than what the person said Yes
/// to.
pub const CHANGED: &str =
    "the clipboard changed after the question, so nothing was read; ask again";

/// The clipboard of one system.
pub trait Clipboard {
    /// Put `text` in the place of what is on the clipboard, with the
    /// system's mark that keeps it out of clipboard history and sync, and
    /// keep the old content. Refused with [`NOT_WHOLE`], and nothing is
    /// changed, when that content could not be put back whole. After any
    /// other error the old content is there again, or the error says that it
    /// is not.
    fn lend(&self, text: &str) -> Result<Box<dyn Lent + '_>>;
}

/// The clipboard with our text on it, and the old content.
pub trait Lent {
    /// Is our text still what is on the clipboard?
    fn ours(&self) -> bool;
    /// Put the old content back. What another program has put there since is
    /// newer and is left alone.
    fn give_back(&mut self) -> Result<Back>;
}

/// What is on the clipboard after [`Lent::give_back`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Back {
    Old,
    Newer,
}

/// The app that takes the text. Every question is about this moment.
pub trait App {
    /// Does the control with the focus hide its text, as a password field
    /// does? `None` when that cannot be told.
    fn hides(&self) -> Option<bool>;
    /// Is the focus in the field that the paste names, or in a part of it?
    /// Always yes for a paste that names none, and no when it cannot be told.
    fn in_field(&self) -> bool;
    /// Does the app limit allow the window that has the keyboard?
    fn allowed(&self) -> Result<()>;
    /// Is the window that the paste began with still the one in front?
    fn in_front(&self) -> bool;
    /// Do the person and the stop leave the way clear?
    fn clear(&self) -> Result<()>;
    /// Press the paste keys. An error can come after some of them went out.
    fn press(&self) -> Result<()>;
    /// All text of the field, `None` when it cannot be read. Never the text
    /// of a password field.
    fn text(&self) -> Option<String>;
    /// Is the app too busy to have come to the keys?
    fn busy(&self) -> bool {
        false
    }
}

/// The waits of a paste. The text has to stay on the clipboard until the app
/// has read it: an app that comes to the keys later finds the old content.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// How long the named field gets to take the focus: some apps move it a
    /// moment after they were asked to.
    pub focus: Duration,
    /// Between two looks at the field.
    pub look: Duration,
    /// A field that changed and then stays as it is for this long has taken
    /// what it takes, but not before `blind` is over: it may have changed for
    /// another reason. One that shows the text keeps it on the clipboard for
    /// this long too, not counting the time in which its app is busy or gives
    /// no answer.
    pub settled: Duration,
    /// How long the text stays when the field does not tell.
    pub blind: Duration,
    /// How long it stays at most.
    pub most: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            focus: Duration::from_millis(400),
            look: Duration::from_millis(40),
            settled: Duration::from_millis(400),
            blind: Duration::from_millis(2000),
            most: Duration::from_millis(5000),
        }
    }
}

/// A paste whose keys went out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pasted {
    /// The field's own text shows what was pasted.
    pub shown: bool,
    /// What there is to say about it; empty when it went as it should.
    pub detail: String,
}

/// Puts the old content back when it is dropped.
struct Kept<'a>(Option<Box<dyn Lent + 'a>>);

impl Kept<'_> {
    /// Refuse when another program has changed the clipboard. Giving back
    /// tells that too, and then says so.
    fn ours(&self) -> Result<()> {
        if self.0.as_ref().is_some_and(|lent| lent.ours()) {
            Ok(())
        } else {
            Err(Error::refused("nothing was pasted"))
        }
    }

    fn give_back(mut self) -> Result<Back> {
        match self.0.take() {
            Some(mut lent) => lent.give_back(),
            None => Ok(Back::Old),
        }
    }
}

impl Drop for Kept<'_> {
    fn drop(&mut self) {
        if let Some(mut lent) = self.0.take() {
            let _ = lent.give_back();
        }
    }
}

/// Refuse a text that one step does not take. Asked before anything is done.
pub fn check(text: &str) -> Result<()> {
    let n = text.chars().count();
    if n == 0 {
        return Err(Error::invalid("there is no text to paste"));
    }
    if n > MAX_PASTE_CHARS {
        return Err(Error::invalid(format!(
            "the text is {n} characters long; one paste step takes at most {MAX_PASTE_CHARS}"
        )));
    }
    if text.contains('\0') {
        return Err(Error::invalid("a text to paste cannot contain NUL"));
    }
    Ok(())
}

/// Wait until the field that the paste names has the focus. What comes in the
/// meantime is found by [`may_go_on`].
fn await_focus(app: &dyn App, pace: &Pace) {
    let begun = Instant::now();
    while !app.in_field() && begun.elapsed() < pace.focus {
        std::thread::sleep(pace.look);
    }
}

/// May the keys go out now? The answers that take longest come first, so
/// that the window in front, the person and the stop are the last looked at.
fn may_go_on(app: &dyn App) -> Result<()> {
    let hides = app.hides();
    let in_field = app.in_field();
    app.allowed()?;
    if !app.in_front() {
        return Err(Error::refused("another window has the keyboard now"));
    }
    // The focus may have been in that other window, so these come second.
    if !in_field {
        return Err(Error::refused(NOT_IN_FIELD));
    }
    match hides {
        Some(false) => app.clear(),
        Some(true) => Err(Error::refused(PASSWORD)),
        None => Err(Error::refused(
            "it cannot be told whether the focus is in a password field, so nothing was pasted; use `type`",
        )),
    }
}

/// One paste. An error means that no key went out, except where
/// [`App::press`] says otherwise. Whichever way it ends, what comes back says
/// so when the old content is not on the clipboard again.
pub fn paste(text: &str, clipboard: &dyn Clipboard, app: &dyn App, pace: &Pace) -> Result<Pasted> {
    await_focus(app, pace);
    may_go_on(app)?;
    let before = app.text();
    let kept = Kept(Some(clipboard.lend(text)?));
    // Once more: reading the field and lending took their time.
    let ready = may_go_on(app).and_then(|()| kept.ours());
    let mut all_the_same = String::new();
    let done = ready.and_then(|()| {
        let pressed = app.press();
        // Some keys may have gone out before an error.
        let seen = watch(text, before.as_deref(), pressed.is_ok(), app, pace);
        if pressed.as_ref().is_err_and(some_went_out) {
            all_the_same = seen.after_an_error();
        }
        pressed.map(|()| seen)
    });
    let back = kept.give_back();
    match done {
        Ok(seen) => Ok(Pasted {
            shown: matches!(seen, Seen::Shown | Seen::ShownBusy),
            detail: joined(&seen.says(), &about_the_old(back)),
        }),
        Err(e) => {
            let e = with_the_old(e, back);
            if all_the_same.is_empty() {
                return Err(e);
            }
            // Last, because the line of a step has an end, and what became of
            // the old content matters more. The code says neither that nothing
            // was done nor to try again, as `Paused` would.
            Err(Error::os(joined(&e.message, &all_the_same)))
        }
    }
}

/// Can some of the paste keys have gone out before this error? Not with these
/// codes: the keyboard layout has no such key, or this program may not press
/// any. Then the error says it all.
fn some_went_out(e: &Error) -> bool {
    !matches!(
        e.code,
        ErrorCode::Refused | ErrorCode::Invalid | ErrorCode::NoAccess | ErrorCode::Unsupported
    )
}

/// The error, with what there is to say about the old content.
pub fn with_the_old(e: Error, back: Result<Back>) -> Error {
    Error::new(e.code, joined(&e.message, &about_the_old(back)))
}

/// What there is to say about the old content.
fn about_the_old(back: Result<Back>) -> String {
    match back {
        Ok(Back::Old) => String::new(),
        Ok(Back::Newer) => {
            "another program changed the clipboard meanwhile; that newer content was left alone"
                .into()
        }
        Err(e) => format!("the old clipboard content is not back: {}", e.message),
    }
}

/// Both in one line, when both say something.
fn joined(said: &str, about_the_old: &str) -> String {
    let between = if said.is_empty() || about_the_old.is_empty() {
        ""
    } else {
        "; "
    };
    format!("{said}{between}{about_the_old}")
}

/// What the field did after the keys.
enum Seen {
    /// It shows the text.
    Shown,
    /// It shows the text, but its app was busy or silent until the end, so
    /// that nothing says whether the app has come to the keys.
    ShownBusy,
    /// It changed to something else.
    Other,
    /// It changed to something else, and its app was busy or silent.
    OtherBusy,
    /// It showed the text for a moment, and then not any more.
    Gone,
    /// It changed and went back to what it was, without showing the text.
    Back,
    /// It is as it was.
    Same,
    /// Its text could not be read before or after the keys.
    Unread,
    /// The app did not come to the keys in the time it had.
    Busy,
}

impl Seen {
    fn says(&self) -> String {
        let said = match self {
            Seen::Shown => return String::new(),
            Seen::Other => {
                return "the field changed, but it does not show the text one time more than before"
                    .into()
            }
            Seen::ShownBusy => "the field showed the text, but its app was busy",
            Seen::OtherBusy => "the field changed, but not to show the text, and its app was busy",
            Seen::Gone => "the field showed the text for a moment and does not any more",
            Seen::Back => "the field changed and is again as it was before",
            Seen::Same => "the field was read and has not changed",
            Seen::Unread => "the field cannot be read, so nothing says whether the text arrived",
            Seen::Busy => "the app was too busy to come to the keys",
        };
        format!("{said}; {LATE}")
    }

    /// The keys were not taken, or not all of them. Without this the text
    /// could be pasted a second time. The error may also mean that no key went
    /// out, so nothing here says that one did.
    fn after_an_error(&self) -> String {
        let said = match self {
            Seen::Shown => return "the field shows the text all the same".into(),
            Seen::Other => return self.says(),
            Seen::ShownBusy => "the field showed the text",
            Seen::OtherBusy => "the field changed",
            Seen::Gone => "the field showed the text briefly",
            Seen::Back => "the field changed and went back",
            Seen::Same => "the field has not changed",
            Seen::Unread => "the field cannot be read",
            Seen::Busy => "the app is busy",
        };
        format!("{said}; if some keys went out, the app may still paste, perhaps the old content")
    }
}

/// Leave the text on the clipboard until the field shows it, or for as long
/// as the app may need to read it. Neither a stop nor the person ends this:
/// the keys are with the app already, and one that comes to them later would
/// paste the old content.
///
/// A field that changes by itself, such as a terminal, can show the text
/// before the app has come to the keys. So the text stays for a moment longer,
/// not counting the time in which the app is busy, and every read that is
/// answered has to show it.
///
/// With a long text the answer can be late every other time. So a read that is
/// not answered in time does not say that the text is gone, and what the
/// answered ones saw comes first at the end. But its time does not count as
/// time in which the text was shown, a field that changed has to rest anew
/// after it, and like a busy app it leaves open whether the keys were taken:
/// the outcome then warns of the old content, until the app has been free for
/// a moment again. One case has no warning: the text has been shown for its
/// full time, added up from the moments in which the app was free, although
/// the app was busy now and then in between.
fn watch(text: &str, before: Option<&str>, sent: bool, app: &dyn App, pace: &Pace) -> Seen {
    let begun = Instant::now();
    let mut last: Option<String> = None;
    let mut since = begun;
    let mut looked = begun;
    // What the last read that was answered says.
    let (mut shows_it, mut differs) = (false, false);
    // What any of them said.
    let (mut showed_it, mut changed) = (false, false);
    // For how long the field has shown the text, its app answering and not
    // being busy.
    let mut shown = Duration::ZERO;
    // For how long the app has been like that without a break, and whether it
    // was not and has not been for long enough since.
    let (mut free, mut held_up) = (Duration::ZERO, false);
    loop {
        std::thread::sleep(pace.look);
        let now = app.text();
        let says_busy = app.busy();
        let passed = looked.elapsed();
        looked += passed;
        if now != last {
            since = Instant::now();
            last = now;
        }
        let showed_before = shows_it;
        let answered = before.zip(last.as_deref());
        if let Some((before, now)) = answered {
            (shows_it, differs) = (shows(before, now, text), before != now);
            showed_it |= shows_it;
            changed |= differs;
        }
        if !shows_it {
            shown = Duration::ZERO;
        } else if showed_before && !says_busy && answered.is_some() {
            shown += passed;
        }
        if says_busy || answered.is_none() {
            (free, held_up) = (Duration::ZERO, true);
        } else {
            free += passed;
            held_up &= free < pace.settled;
        }
        let other = if held_up {
            Seen::OtherBusy
        } else {
            Seen::Other
        };
        if answered.is_some() {
            if shows_it && shown >= pace.settled {
                return Seen::Shown;
            }
            let rests = since.elapsed() >= pace.settled && begun.elapsed() >= pace.blind;
            if !shows_it && differs && rests {
                return if showed_it { Seen::Gone } else { other };
            }
        }
        // A field that answered before and does not now has a busy app, and
        // one that shows no change may only be slow.
        let busy = says_busy || (before.is_some() && last.is_none());
        let most = if sent && (busy || before.is_some()) {
            pace.most
        } else {
            pace.blind
        };
        if begun.elapsed() >= most {
            return match answered {
                _ if shows_it && held_up => Seen::ShownBusy,
                _ if shows_it => Seen::Shown,
                _ if showed_it => Seen::Gone,
                _ if says_busy => Seen::Busy,
                _ if differs => other,
                _ if changed => Seen::Back,
                _ if busy => Seen::Busy,
                Some(_) => Seen::Same,
                None => Seen::Unread,
            };
        }
    }
}

/// Does the field show the text now, one time more than before or as all it
/// holds? Line ends count as the same however they are written. Where the
/// text took its own place nothing shows, and this says no.
fn shows(before: &str, now: &str, text: &str) -> bool {
    let (before, now, text) = (lines(before), lines(now), lines(text));
    let times = |field: &str| field.matches(text.as_str()).count();
    now != before && (now == text || times(&now) > times(&before))
}

fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// A clipboard in memory for the tests of every backend.
#[doc(hidden)]
pub mod pretend {
    use std::sync::{Arc, Mutex, MutexGuard};

    use super::*;

    /// What is on it.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Content {
        pub text: String,
        /// It could be put back whole.
        pub whole: bool,
        /// Marked as not for clipboard history and viewers.
        pub private: bool,
    }

    /// Content like that of any copied text.
    pub fn plain(text: &str) -> Content {
        Content {
            text: text.into(),
            whole: true,
            private: false,
        }
    }

    #[derive(Default)]
    struct State {
        now: Content,
        /// Goes up with every change.
        count: u64,
        /// The clipboard cannot be opened to give the old content back.
        stuck: bool,
    }

    #[derive(Clone, Default)]
    pub struct Pretend(Arc<Mutex<State>>);

    impl Pretend {
        pub fn with(content: Content) -> Self {
            let clipboard = Self::default();
            clipboard.put(content);
            clipboard
        }

        fn state(&self) -> MutexGuard<'_, State> {
            self.0.lock().unwrap_or_else(|p| p.into_inner())
        }

        /// Some program copies this.
        pub fn put(&self, content: Content) {
            let mut state = self.state();
            state.now = content;
            state.count += 1;
        }

        /// What a program that pastes now would get.
        pub fn now(&self) -> Content {
            self.state().now.clone()
        }

        pub fn count(&self) -> u64 {
            self.state().count
        }

        /// From now on the old content cannot be put back.
        pub fn stick(&self) {
            self.state().stuck = true;
        }
    }

    struct Loan {
        clipboard: Pretend,
        old: Content,
        change: u64,
    }

    impl Clipboard for Pretend {
        fn lend(&self, text: &str) -> Result<Box<dyn Lent + '_>> {
            let old = self.now();
            if !old.whole || old.private {
                return Err(Error::refused(NOT_WHOLE));
            }
            self.put(Content {
                text: text.into(),
                whole: true,
                private: true,
            });
            Ok(Box::new(Loan {
                clipboard: self.clone(),
                old,
                change: self.count(),
            }))
        }
    }

    impl Lent for Loan {
        fn ours(&self) -> bool {
            self.clipboard.count() == self.change
        }

        fn give_back(&mut self) -> Result<Back> {
            if !self.ours() {
                return Ok(Back::Newer);
            }
            if self.clipboard.state().stuck {
                return Err(Error::os("the clipboard is in use by another program"));
            }
            self.clipboard.put(self.old.clone());
            Ok(Back::Old)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::panic::{catch_unwind, AssertUnwindSafe};

    use super::pretend::{plain, Content, Pretend};
    use super::*;

    const OLD: &str = "what the person copied";
    const SHOWN_BUSY: &str = "the field showed the text, but its app was busy";
    const OTHER_BUSY: &str = "the field changed, but not to show the text, and its app was busy";

    /// Short waits, so that no test takes long. `focus` and `most` leave time
    /// for a slow machine.
    const QUICK: Pace = Pace {
        focus: Duration::from_secs(1),
        look: Duration::from_millis(1),
        settled: Duration::from_millis(15),
        blind: Duration::from_millis(30),
        most: Duration::from_secs(2),
    };

    /// The same for a field that never settles.
    const BRIEF: Pace = Pace {
        most: Duration::from_millis(200),
        ..QUICK
    };

    /// An app whose field takes what is on the clipboard `after` that many
    /// looks at it, as an app does that comes to the keys a little later.
    struct Editor<'a> {
        clipboard: &'a Pretend,
        field: RefCell<Option<String>>,
        after: usize,
        looks: Cell<usize>,
        log: RefCell<Vec<&'static str>>,
        /// The questions that are answered with no, each from the round on
        /// that has this number: 1 before the clipboard is touched, 2 after.
        no: Vec<(&'static str, usize)>,
        /// The field has the focus only after this many looks for it.
        focus_after: Cell<usize>,
        press_error: Option<Error>,
        busy: Cell<bool>,
        /// What the field makes of a text.
        takes: fn(&str) -> String,
        /// At the look with this number the field shows this, for a reason of
        /// its own.
        by_itself: Vec<(usize, &'static str)>,
        /// The looks that get no answer.
        silent: fn(usize) -> bool,
        /// The looks at which the app says that it is busy.
        busy_at: fn(usize) -> bool,
        /// Called at every question, with what is asked.
        meanwhile: Box<dyn Fn(&'static str) + 'a>,
    }

    impl<'a> Editor<'a> {
        fn new(clipboard: &'a Pretend, field: Option<&str>) -> Self {
            Self {
                clipboard,
                field: RefCell::new(field.map(str::to_string)),
                after: 2,
                looks: Cell::new(0),
                log: RefCell::default(),
                no: Vec::new(),
                focus_after: Cell::new(0),
                press_error: None,
                busy: Cell::new(false),
                takes: str::to_string,
                by_itself: Vec::new(),
                silent: |_| false,
                busy_at: |_| false,
                meanwhile: Box::new(|_| {}),
            }
        }

        fn note(&self, what: &'static str) {
            (self.meanwhile)(what);
            self.log.borrow_mut().push(what);
        }

        /// Is this question answered with yes, this time?
        fn yes(&self, what: &'static str) -> bool {
            self.note(what);
            let asked = self.log.borrow().iter().filter(|w| **w == what).count();
            let no = |(no, from): &(&str, usize)| *no == what && asked >= *from;
            !self.no.iter().any(no)
        }

        fn pressed(&self) -> bool {
            self.log.borrow().contains(&"press")
        }

        fn paste(&self) -> Result<Pasted> {
            self.paste_at(&QUICK)
        }

        fn paste_at(&self, pace: &Pace) -> Result<Pasted> {
            paste("a\nnew text", self.clipboard, self, pace)
        }
    }

    impl App for Editor<'_> {
        fn hides(&self) -> Option<bool> {
            let shows = self.yes("hides");
            self.yes("tells").then_some(!shows)
        }

        fn in_field(&self) -> bool {
            let has_it = self.yes("in_field");
            let left = self.focus_after.get();
            self.focus_after.set(left.saturating_sub(1));
            has_it && left == 0
        }

        fn allowed(&self) -> Result<()> {
            if self.yes("allowed") {
                return Ok(());
            }
            Err(Error::new(ErrorCode::OutOfScope, "outside"))
        }

        fn in_front(&self) -> bool {
            self.yes("in_front")
        }

        fn clear(&self) -> Result<()> {
            for (what, code) in [("person", ErrorCode::Paused), ("stop", ErrorCode::Stopped)] {
                if !self.yes(what) {
                    return Err(Error::new(code, what));
                }
            }
            Ok(())
        }

        fn press(&self) -> Result<()> {
            self.note("press");
            self.press_error.clone().map_or(Ok(()), Err)
        }

        fn text(&self) -> Option<String> {
            self.note("text");
            if self.pressed() {
                self.looks.set(self.looks.get() + 1);
                let now = |(at, _): &&(usize, &str)| *at == self.looks.get();
                if let Some((_, shows)) = self.by_itself.iter().find(now) {
                    *self.field.borrow_mut() = Some(shows.to_string());
                }
                if self.looks.get() == self.after {
                    let taken = (self.takes)(&self.clipboard.now().text);
                    if let Some(field) = self.field.borrow_mut().as_mut() {
                        field.push_str(&taken);
                    }
                }
                if (self.silent)(self.looks.get()) {
                    return None;
                }
            }
            self.field.borrow().clone()
        }

        fn busy(&self) -> bool {
            self.busy.get() || (self.busy_at)(self.looks.get())
        }
    }

    /// Nothing that a paste says may tell what the old content was.
    fn silent(text: &str) {
        assert!(!text.contains(OLD), "{text}");
        assert!(!text.contains(&OLD.len().to_string()), "{text}");
    }

    #[test]
    fn the_field_takes_the_text_and_the_old_content_comes_back() {
        let clipboard = Pretend::with(plain(OLD));
        let app = Editor::new(&clipboard, Some("Dear all, "));
        let done = app.paste().unwrap();
        assert_eq!((done.shown, done.detail.as_str()), (true, ""));
        assert_eq!(
            app.field.borrow().as_deref(),
            Some("Dear all, a\nnew text"),
            "the app came to the keys while our text was there"
        );
        assert_eq!(clipboard.now(), plain(OLD));
    }

    /// A terminal or a log can write the very text before the app has come to
    /// the paste keys.
    #[test]
    fn a_field_that_shows_the_text_by_itself_does_not_get_the_old_content() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some("$ "));
        app.by_itself = vec![(1, "$ a\nnew text\n")];
        app.after = 4;
        let pace = Pace {
            settled: Duration::from_millis(500),
            ..QUICK
        };
        let done = app.paste_at(&pace).unwrap();
        // An app that has not come to the keys by now does so at last.
        while app.looks.get() < app.after {
            app.text();
        }
        assert_eq!(
            app.field.borrow().as_deref(),
            Some("$ a\nnew text\na\nnew text")
        );
        assert_eq!((done.shown, done.detail.as_str()), (true, ""));
        assert_eq!(clipboard.now(), plain(OLD));
    }

    #[test]
    fn a_text_that_is_gone_from_the_field_again_has_not_arrived() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some("$ "));
        app.by_itself = vec![(1, "$ a\nnew text"), (2, "$ ")];
        app.after = usize::MAX;
        let done = app.paste_at(&BRIEF).unwrap();
        assert!(!done.shown);
        let says = "the field showed the text for a moment and does not any more";
        assert_eq!(done.detail, format!("{says}; {LATE}"));
        assert_eq!(clipboard.now(), plain(OLD));

        // The same when it shows something else after that.
        app.looks.set(0);
        app.log.borrow_mut().clear();
        app.by_itself = vec![(1, "$ a\nnew text"), (2, "$ A\nNEW TEXT")];
        let done = app.paste().unwrap();
        assert_eq!(done.detail, format!("{says}; {LATE}"));
        // And when some keys were not taken.
        app.looks.set(0);
        app.log.borrow_mut().clear();
        app.press_error = Some(Error::os("the keys were not taken"));
        let e = app.paste().unwrap_err();
        let says = "; the field showed the text briefly; if some keys went out";
        assert!(e.message.contains(says), "{}", e.message);
    }

    #[test]
    fn a_field_that_changed_and_went_back_is_not_called_unchanged() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some("$ "));
        app.by_itself = vec![(1, "$ something else"), (2, "$ ")];
        app.after = usize::MAX;
        let done = app.paste_at(&BRIEF).unwrap();
        assert!(!done.shown);
        let says = "the field changed and is again as it was before";
        assert_eq!(done.detail, format!("{says}; {LATE}"));
        assert_eq!(clipboard.now(), plain(OLD));
    }

    /// A long text can take longer to read than one look waits.
    #[test]
    fn a_look_without_an_answer_does_not_say_that_the_text_is_gone() {
        for silent in [|n| n % 2 == 0, |n| n % 2 == 1] {
            let clipboard = Pretend::with(plain(OLD));
            let mut app = Editor::new(&clipboard, Some(""));
            app.silent = silent;
            let begun = Instant::now();
            let done = app.paste().unwrap();
            assert_eq!((done.shown, done.detail.as_str()), (true, ""));
            assert!(begun.elapsed() < QUICK.most, "it settles all the same");
        }
        // It shows the text, and then answers no more until the time is over:
        // it may have come to the keys or not.
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some(""));
        app.silent = |n| n > 2;
        let begun = Instant::now();
        let done = app.paste_at(&BRIEF).unwrap();
        assert!(done.shown);
        assert_eq!(done.detail, format!("{SHOWN_BUSY}; {LATE}"));
        assert!(
            begun.elapsed() >= BRIEF.most,
            "only an answer ends it sooner"
        );
    }

    /// Whichever look is the last one, what the answered ones saw is told.
    /// Every one of these ends with its time: `settled` is longer than that,
    /// so no field comes to rest before, however slowly the looks follow each
    /// other. They run side by side, because each takes the whole time.
    #[test]
    fn a_last_look_without_an_answer_does_not_decide_what_is_told() {
        const TO_THE_END: Pace = Pace {
            settled: Duration::from_secs(60),
            most: Duration::from_secs(2),
            ..QUICK
        };
        let told = |set_up: &dyn Fn(&mut Editor)| {
            let clipboard = Pretend::with(plain(OLD));
            let mut app = Editor::new(&clipboard, Some("$ "));
            set_up(&mut app);
            let done = app.paste_at(&TO_THE_END).unwrap();
            assert!(!done.shown);
            assert_eq!(clipboard.now(), plain(OLD));
            done.detail
        };
        let other = &format!("{OTHER_BUSY}; {LATE}");
        let back = "the field changed and is again as it was before";
        let gone = "the field showed the text for a moment and does not any more";
        std::thread::scope(|cases| {
            // It takes the text in a changed form and answers every second
            // look.
            for silent in [|n| n % 2 == 0, |n| n % 2 == 1] {
                cases.spawn(move || {
                    let says = told(&|app| {
                        app.takes = |text| text.to_uppercase();
                        app.silent = silent;
                    });
                    assert_eq!(says, *other);
                });
            }
            // It answers no more after these.
            for (by_itself, says) in [
                (vec![(1, "$ else")], other.clone()),
                (vec![(1, "$ else"), (2, "$ ")], format!("{back}; {LATE}")),
                (
                    vec![(1, "$ a\nnew text"), (2, "$ ")],
                    format!("{gone}; {LATE}"),
                ),
            ] {
                cases.spawn(move || {
                    let told = told(&|app| {
                        app.by_itself = by_itself.clone();
                        app.after = usize::MAX;
                        app.silent = |n| n > 2;
                    });
                    assert_eq!(told, says);
                });
            }
            // One that never changed was too busy, and so was one that says so
            // itself, whatever else its field did.
            for by_itself in [vec![], vec![(1, "$ else")]] {
                cases.spawn(move || {
                    let says = told(&|app| {
                        app.busy.set(!by_itself.is_empty());
                        app.by_itself = by_itself.clone();
                        app.after = usize::MAX;
                        app.silent = |n| n > 2;
                    });
                    assert!(says.starts_with("the app was too busy"), "{says}");
                });
            }
        });
    }

    /// The field shows the text by itself, and then its app stalls.
    #[test]
    fn a_text_does_not_settle_while_nothing_is_answered() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some("$ "));
        app.by_itself = vec![(1, "$ a\nnew text\n")];
        app.silent = |n| (2..=25).contains(&n);
        app.after = 28;
        let pace = Pace {
            look: Duration::from_millis(10),
            settled: Duration::from_millis(200),
            most: Duration::from_secs(5),
            ..QUICK
        };
        let done = app.paste_at(&pace).unwrap();
        assert_eq!((done.shown, done.detail.as_str()), (true, ""));
        assert!(app.looks.get() >= app.after, "it ended before the keys");
        assert_eq!(
            app.field.borrow().as_deref(),
            Some("$ a\nnew text\na\nnew text")
        );
    }

    #[test]
    fn a_text_that_comes_back_settles_anew() {
        let clipboard = Pretend::with(plain(OLD));
        let (reads, back) = (Cell::new(0), Cell::new(None));
        let mut app = Editor::new(&clipboard, Some("$ "));
        let text = "$ a\nnew text";
        app.by_itself = vec![(1, text), (11, "$ "), (12, text)];
        app.after = usize::MAX;
        app.meanwhile = Box::new(|what| {
            if what == "text" {
                reads.set(reads.get() + 1);
                // One read came before the keys.
                if reads.get() == 13 {
                    back.set(Some(Instant::now()));
                }
            }
        });
        let pace = Pace {
            look: Duration::from_millis(10),
            settled: Duration::from_millis(600),
            ..QUICK
        };
        assert!(app.paste_at(&pace).unwrap().shown);
        assert!(back.get().unwrap().elapsed() >= pace.settled);
    }

    /// An app that says it is busy has not come to the keys, whatever its
    /// field shows.
    #[test]
    fn a_text_settles_only_while_the_app_is_not_busy() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some("$ "));
        app.by_itself = vec![(1, "$ a\nnew text\n")];
        app.busy_at = |n| n < 60;
        app.after = 60;
        let begun = Instant::now();
        assert!(app.paste().unwrap().shown);
        assert!(begun.elapsed() < QUICK.most);
        assert_eq!(
            app.field.borrow().as_deref(),
            Some("$ a\nnew text\na\nnew text")
        );
        // One that is busy all the time is waited for no longer than others,
        // and may paste the old content after that.
        let mut app = Editor::new(&clipboard, Some(""));
        app.busy.set(true);
        let begun = Instant::now();
        let done = app.paste_at(&BRIEF).unwrap();
        assert!(done.shown);
        assert_eq!(done.detail, format!("{SHOWN_BUSY}; {LATE}"));
        assert!(begun.elapsed() >= BRIEF.most);
        assert_eq!(clipboard.now(), plain(OLD));
        // The same when some keys were not taken.
        app.looks.set(0);
        app.log.borrow_mut().clear();
        app.field = RefCell::new(Some(String::new()));
        app.press_error = Some(Error::os("the keys were not taken"));
        let e = app.paste_at(&BRIEF).unwrap_err();
        let says = "; the field showed the text; if some keys went out";
        assert!(e.message.contains(says), "{}", e.message);
    }

    /// The field changes for a reason of its own while its app is busy.
    #[test]
    fn a_changed_field_of_a_busy_app_ends_as_soon_and_with_the_warning() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some("$ "));
        app.by_itself = vec![(1, "$ log line")];
        app.after = usize::MAX;
        app.busy.set(true);
        let begun = Instant::now();
        let done = app.paste().unwrap();
        assert!(!done.shown);
        assert_eq!(done.detail, format!("{OTHER_BUSY}; {LATE}"));
        assert!(begun.elapsed() < QUICK.most);

        // One that was busy only at first has been free for long enough.
        app.looks.set(0);
        app.log.borrow_mut().clear();
        app.field = RefCell::new(Some("$ ".into()));
        app.busy.set(false);
        app.busy_at = |n| n < 3;
        let pace = Pace {
            blind: Duration::from_millis(300),
            ..QUICK
        };
        let done = app.paste_at(&pace).unwrap();
        assert!(!done.detail.contains(LATE), "{}", done.detail);
        assert!(done
            .detail
            .starts_with("the field changed, but it does not"));
    }

    #[test]
    fn a_text_that_arrives_at_the_very_end_counts_and_takes_no_longer() {
        let clipboard = Pretend::with(plain(OLD));
        let app = Editor::new(&clipboard, Some(""));
        let pace = Pace {
            settled: Duration::from_secs(20),
            most: Duration::from_millis(200),
            ..QUICK
        };
        let begun = Instant::now();
        let done = app.paste_at(&pace).unwrap();
        assert_eq!((done.shown, done.detail.as_str()), (true, ""));
        assert!(begun.elapsed() < pace.settled);
        assert_eq!(clipboard.now(), plain(OLD));
    }

    /// The questions in their order, asked twice.
    const ASKED: [&str; 7] = [
        "hides", "tells", "in_field", "allowed", "in_front", "person", "stop",
    ];

    #[test]
    fn everything_is_asked_before_the_clipboard_is_touched_and_right_before_the_keys() {
        let clipboard = Pretend::with(plain(OLD));
        let at = RefCell::new(Vec::new());
        let mut app = Editor::new(&clipboard, Some(""));
        app.meanwhile = Box::new(|_| at.borrow_mut().push(clipboard.count()));
        app.paste().unwrap();
        let log = app.log.borrow();
        // First of all the field may take its time to take the focus.
        assert_eq!(log[0], "in_field");
        assert_eq!(log[1..8], ASKED);
        assert_eq!(log[8], "text");
        assert_eq!(log[9..16], ASKED);
        assert_eq!(log[16], "press");
        // Only between the two rounds does the clipboard change.
        assert_eq!(at.borrow()[..16], [[1; 9].as_slice(), &[2; 7]].concat());
    }

    #[test]
    fn a_field_that_takes_the_focus_a_little_later_gets_the_text() {
        let clipboard = Pretend::with(plain(OLD));
        let app = Editor::new(&clipboard, Some(""));
        app.focus_after.set(5);
        assert!(app.paste().unwrap().shown);

        // One that never takes it gets nothing, and the clipboard is not even
        // touched.
        let app = Editor::new(&clipboard, Some(""));
        app.focus_after.set(usize::MAX);
        let changes = clipboard.count();
        let begun = Instant::now();
        let e = app.paste().unwrap_err();
        assert!(begun.elapsed() >= QUICK.focus);
        assert_eq!(e, Error::refused(NOT_IN_FIELD));
        assert!(!app.pressed());
        assert_eq!(clipboard.count(), changes);
    }

    #[test]
    fn one_no_presses_nothing_and_leaves_the_old_content() {
        for what in ASKED {
            for from in [1, 2] {
                let clipboard = Pretend::with(plain(OLD));
                let mut app = Editor::new(&clipboard, Some(""));
                app.no = vec![(what, nth(what, from))];
                let e = app.paste().unwrap_err();
                let code = match what {
                    "allowed" => ErrorCode::OutOfScope,
                    "person" => ErrorCode::Paused,
                    "stop" => ErrorCode::Stopped,
                    _ => ErrorCode::Refused,
                };
                assert_eq!(e.code, code, "{what} {from}");
                assert!(!app.pressed(), "{what} {from}");
                assert_eq!(clipboard.now(), plain(OLD), "{what} {from}");
                // A paste that may not be does not even touch the clipboard.
                let changes = if from == 1 { 1 } else { 3 };
                assert_eq!(clipboard.count(), changes, "{what} {from}");
            }
        }
    }

    /// How many times this has been asked when round 1 or 2 asks it.
    fn nth(what: &str, round: usize) -> usize {
        // The focus was asked about once before the first round.
        round + usize::from(what == "in_field")
    }

    #[test]
    fn a_password_field_and_one_that_may_be_one_are_told_apart() {
        for (what, says) in [("hides", PASSWORD), ("tells", "it cannot be told")] {
            let clipboard = Pretend::with(plain(OLD));
            let mut app = Editor::new(&clipboard, Some("s3cret"));
            app.no = vec![(what, 1)];
            let e = app.paste().unwrap_err();
            assert!(e.message.starts_with(says), "{}", e.message);
            assert!(e.message.ends_with("use `type`"), "{}", e.message);
            // Its text is not even read.
            assert!(!app.log.borrow().contains(&"text"));
        }
    }

    /// "Use `type`" would send the text to that other window.
    #[test]
    fn another_window_is_the_reason_whatever_has_the_focus_there() {
        for what in ["hides", "tells", "in_field"] {
            for from in [1, 2] {
                let clipboard = Pretend::with(plain(OLD));
                let mut app = Editor::new(&clipboard, Some(""));
                app.no = vec![(what, nth(what, from)), ("in_front", from)];
                let e = app.paste().unwrap_err();
                assert_eq!(e.message, "another window has the keyboard now");
            }
        }
    }

    #[test]
    fn a_text_that_no_step_takes_is_refused() {
        assert!(check(&"\u{4F60}".repeat(MAX_PASTE_CHARS)).is_ok());
        for text in [
            String::new(),
            "a\0b".to_string(),
            "x".repeat(MAX_PASTE_CHARS + 1),
        ] {
            let e = check(&text).unwrap_err();
            assert_eq!(e.code, ErrorCode::Invalid);
        }
    }

    #[test]
    fn our_text_is_marked_as_not_for_history() {
        let clipboard = Pretend::with(plain(OLD));
        let marked = Cell::new(false);
        let mut app = Editor::new(&clipboard, Some(""));
        app.meanwhile = Box::new(|what| {
            if what == "press" {
                marked.set(clipboard.now().private);
            }
        });
        app.paste().unwrap();
        assert!(marked.get());
    }

    #[test]
    fn the_old_content_comes_back_after_an_error_of_the_keys() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some(""));
        app.press_error = Some(Error::os("the keys were not taken"));
        let begun = Instant::now();
        let e = app.paste().unwrap_err();
        assert!(e.message.starts_with("the keys were not taken; "));
        // Some of them may have gone out: the app gets the time to read it.
        assert!(begun.elapsed() >= QUICK.look * 2);
        assert_eq!(clipboard.now(), plain(OLD));
    }

    /// Some of the keys may have gone out, and then the text can be there.
    #[test]
    fn an_error_of_the_keys_says_what_the_field_shows_all_the_same() {
        let never = usize::MAX;
        let perhaps = "if some keys went out, the app may still paste, perhaps the old content";
        for (field, after, says) in [
            (Some("x"), 1, "the field shows the text all the same".into()),
            (
                Some("x"),
                never,
                format!("the field has not changed; {perhaps}"),
            ),
            (None, never, format!("the field cannot be read; {perhaps}")),
        ] {
            let clipboard = Pretend::with(plain(OLD));
            let mut app = Editor::new(&clipboard, field);
            app.after = after;
            // On Linux the person can come between two keys. "Paused" would
            // say that nothing was done, and to try again.
            app.press_error = Some(Error::new(ErrorCode::Paused, "the keys were not taken"));
            let e = app.paste().unwrap_err();
            assert_eq!(e, Error::os(format!("the keys were not taken; {says}")));
        }
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some("x"));
        app.after = 1;
        app.takes = |_| "y".into();
        app.press_error = Some(Error::os("the keys were not taken"));
        let e = app.paste().unwrap_err();
        assert!(e.message.ends_with(&format!("; {}", Seen::Other.says())));
        // With these no key went out, and the error stays as it is.
        for code in [
            ErrorCode::Refused,
            ErrorCode::Invalid,
            ErrorCode::NoAccess,
            ErrorCode::Unsupported,
        ] {
            let clipboard = Pretend::with(plain(OLD));
            let mut app = Editor::new(&clipboard, Some("x"));
            app.after = never;
            app.press_error = Some(Error::new(code, "no such key"));
            let e = app.paste().unwrap_err();
            assert_eq!(e, Error::new(code, "no such key"));
            assert_eq!(clipboard.now(), plain(OLD));
        }
    }

    #[test]
    fn the_old_content_comes_back_when_the_field_never_shows_the_text() {
        for (field, says) in [
            (Some("x"), "the field was read and has not changed"),
            (None, "the field cannot be read"),
        ] {
            let clipboard = Pretend::with(plain(OLD));
            let mut app = Editor::new(&clipboard, field);
            app.after = usize::MAX;
            let done = app.paste().unwrap();
            assert!(!done.shown);
            assert!(done.detail.starts_with(says), "{}", done.detail);
            warns(&done.detail);
            silent(&done.detail);
            assert_eq!(clipboard.now(), plain(OLD));
        }
    }

    /// The keys may still be waiting in the app, which would paste the old
    /// content then.
    fn warns(detail: &str) {
        assert!(detail.contains("such as the old content"), "{detail}");
    }

    #[test]
    fn the_old_content_comes_back_after_a_panic() {
        for at in [
            "hides", "in_field", "allowed", "in_front", "stop", "press", "text",
        ] {
            let clipboard = Pretend::with(plain(OLD));
            let mut app = Editor::new(&clipboard, Some(""));
            app.meanwhile = Box::new(|what| {
                if what == at && clipboard.now() != plain(OLD) {
                    panic!("on purpose");
                }
            });
            assert!(catch_unwind(AssertUnwindSafe(|| app.paste())).is_err());
            assert_eq!(clipboard.count(), 3, "{at}: it was lent when that happened");
            assert_eq!(clipboard.now(), plain(OLD), "{at}");
        }
    }

    #[test]
    fn what_another_program_copied_meanwhile_is_left_alone() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some(""));
        app.after = usize::MAX;
        app.meanwhile = Box::new(|what| {
            if what == "press" {
                clipboard.put(plain("newer"));
            }
        });
        let done = app.paste().unwrap();
        assert!(!done.shown);
        assert!(done.detail.ends_with("left alone"), "{}", done.detail);
        assert_eq!(clipboard.now(), plain("newer"));
    }

    #[test]
    fn what_another_program_copied_before_the_keys_is_never_pasted() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some(""));
        app.meanwhile = Box::new(|what| {
            if what == "stop" && clipboard.now() != plain(OLD) {
                clipboard.put(plain("newer"));
            }
        });
        let e = app.paste().unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused);
        assert!(!app.pressed());
        assert_eq!(clipboard.now(), plain("newer"));
    }

    #[test]
    fn content_that_could_not_be_put_back_whole_is_refused_before_anything_changes() {
        for content in [
            Content {
                whole: false,
                ..plain(OLD)
            },
            Content {
                private: true,
                ..plain(OLD)
            },
        ] {
            let clipboard = Pretend::with(content.clone());
            let changes = clipboard.count();
            let app = Editor::new(&clipboard, Some(""));
            let e = app.paste().unwrap_err();
            // One text for both, so it does not tell which it was.
            assert_eq!(e.message, NOT_WHOLE);
            assert!(e.message.contains("use `type`"));
            assert!(!app.pressed());
            assert_eq!((clipboard.now(), clipboard.count()), (content, changes));
        }
    }

    #[test]
    fn old_content_that_is_not_taken_back_is_told_whichever_way_a_paste_ends() {
        let not_back = |said: &str| {
            assert!(
                said.contains("the old clipboard content is not back: "),
                "{said}"
            );
            silent(said);
        };
        let stuck = || {
            let clipboard = Pretend::with(plain(OLD));
            clipboard.stick();
            clipboard
        };
        let clipboard = stuck();
        let done = Editor::new(&clipboard, Some("")).paste().unwrap();
        assert!(done.shown);
        not_back(&done.detail);
        // Refused once our text was on the clipboard.
        for what in ASKED {
            let clipboard = stuck();
            let mut app = Editor::new(&clipboard, Some(""));
            app.no = vec![(what, nth(what, 2))];
            let e = app.paste().unwrap_err();
            assert!(!app.pressed(), "{what}");
            not_back(&e.message);
        }
        // The keys were not taken.
        let clipboard = stuck();
        let mut app = Editor::new(&clipboard, Some(""));
        app.after = 1;
        app.press_error = Some(Error::os("the keys were not taken"));
        let e = app.paste().unwrap_err();
        assert!(e.message.starts_with("the keys were not taken; "));
        not_back(&e.message);
        // What became of the old content comes first: a long line is cut.
        assert!(
            e.message
                .ends_with("; the field shows the text all the same"),
            "{}",
            e.message
        );
    }

    /// The longest of each, against the 300 characters of a step's line.
    #[test]
    fn whatever_a_paste_says_fits_the_line_of_its_step() {
        let ends = [
            Seen::Shown,
            Seen::ShownBusy,
            Seen::Other,
            Seen::OtherBusy,
            Seen::Gone,
            Seen::Back,
            Seen::Same,
            Seen::Unread,
            Seen::Busy,
        ];
        let said = ends.iter().map(Seen::says);
        let refused = [PASSWORD, NOT_IN_FIELD].map(str::to_string);
        for said in said.chain(refused) {
            for back in [Ok(Back::Newer), Err(crate::lend::late())] {
                let line = joined(&said, &about_the_old(back));
                assert!(line.chars().count() <= 300, "{line}");
            }
        }
        // Linux says the most of the three.
        let keys = "the person started using the mouse or keyboard; \
                    3 of 4 input events had already been sent";
        for seen in &ends {
            let e = with_the_old(Error::os(keys), Err(crate::lend::late()));
            let line = joined(&e.message, &seen.after_an_error());
            assert!(line.chars().count() <= 300, "{line}");
        }
    }

    #[test]
    fn a_busy_app_gets_all_the_time_there_is() {
        let clipboard = Pretend::with(plain(OLD));
        // It cannot be read, and is busy until its field has the text.
        let mut app = Editor::new(&clipboard, None);
        app.after = usize::MAX;
        app.busy.set(true);
        let begun = Instant::now();
        let done = app.paste().unwrap();
        assert!(begun.elapsed() >= QUICK.most);
        assert!(done.detail.starts_with("the app was too busy"));
        warns(&done.detail);
        assert_eq!(clipboard.now(), plain(OLD));
    }

    #[test]
    fn a_field_that_makes_something_else_of_the_text_is_not_waited_for() {
        let clipboard = Pretend::with(plain(OLD));
        let mut app = Editor::new(&clipboard, Some(""));
        app.takes = |text| text.replace('\n', " ");
        let begun = Instant::now();
        let done = app.paste().unwrap();
        assert!(!done.shown);
        assert!(done.detail.starts_with("the field changed"));
        assert!(begun.elapsed() >= QUICK.blind && begun.elapsed() < QUICK.most);
        assert_eq!(clipboard.now(), plain(OLD));
    }

    #[test]
    fn only_one_more_of_the_text_shows_that_it_arrived() {
        for (before, now, shown) in [
            ("", "a\nb", true),
            ("", "a\r\nb", true),
            ("x", "xa\rb", true),
            ("a\nb", "a\nba\nb", true),
            // It took the place of everything.
            ("a\nb, x", "a\nb", true),
            // It was there before, or part of it is missing.
            ("a\nb", "a\nb", false),
            ("a\nb", "a\r\nb", false),
            ("a\nb, x, y", "a\nb, x", false),
            ("", "a", false),
            ("", "a b", false),
            ("", "", false),
        ] {
            assert_eq!(shows(before, now, "a\nb"), shown, "{before:?} {now:?}");
        }
    }

    #[test]
    fn a_paste_with_every_wait_fits_the_time_it_is_counted_with() {
        let pace = Pace::default();
        let most = pace.focus + LEND_WAIT + pace.most + BACK_WAIT;
        assert!(most.as_millis() < u128::from(deskhawk_core::MAX_PASTE_MS));
        assert!(Pace::default().blind < Pace::default().most);
    }
}
