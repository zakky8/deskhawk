//! The clipboard of an X11 session: lent to `paste`, where a text takes the
//! place of what is there and that comes back afterwards, and read once for
//! `deskhawk clipboard`.
//!
//! X11 keeps no copied content. A program becomes the owner of the selection
//! `CLIPBOARD`, and whoever wants the content asks it for one of the forms it
//! offers. So the forms are asked for and kept here, and after the paste they
//! are handed out from here too, until another program copies something or
//! the engine host is ended. It does not end by itself meanwhile
//! ([`hands_out`]).
//!
//! Only content that can be put back as it was is moved: text, and what
//! browsers and editors offer beside it. A picture, files, a form that is not
//! known here and content that its owner marked for clipboard histories stay
//! where they are, and the paste is refused.
//!
//! The rules are those of the Inter-Client Communication Conventions Manual
//! (X.Org), section 2. They are here and are tested with a pretend X server;
//! `os/selection.rs` holds the calls.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, Result};
use deskhawk_scene::lend::Keeper;
use deskhawk_scene::paste::{with_the_old, Back, CHANGED, MARKED, NOT_WHOLE};

/// Plain text, the first choice first.
const TEXT: [&str; 5] = [
    UTF8,
    "text/plain;charset=utf-8",
    "text/plain;charset=UTF-8",
    "text/plain",
    LATIN,
];
const UTF8: &str = "UTF8_STRING";
/// ISO Latin-1, with tab and newline as its only control characters.
const LATIN: &str = "STRING";
/// Text in an encoding of the owner's choice.
const ANY: &str = "TEXT";
/// Forms that come with copied text and are nothing but bytes. No other form
/// may even be asked for: some make the owner do something.
const WITH_TEXT: [&str; 9] = [
    ANY,
    "COMPOUND_TEXT",
    "text/html",
    "text/_moz_htmlcontext",
    "text/_moz_htmlinfo",
    "text/x-moz-url-priv",
    "chromium/x-source-url",
    "chromium/x-internal-source-rfh-token",
    "chromium/x-web-custom-data",
];
/// Every owner answers to these itself, for its content or about it.
const ABOUT: [&str; 4] = ["TARGETS", "TIMESTAMP", "MULTIPLE", "SAVE_TARGETS"];
/// X11 has no mark that keeps content out of clipboard histories. This is
/// KDE's, which password managers set and other programs know as well.
const MARK: &str = "x-kde-passwordManagerHint";
/// The type of an answer that comes in parts, because it is long.
const IN_PARTS: &str = "INCR";

/// How long the owner of the old content gets to hand all of it over. The
/// one who lends waits a little longer.
pub(crate) const READ_WAIT: Duration = Duration::from_millis(1000);

/// The number that the X server gives to a name.
pub(crate) type Atom = u32;

/// Content in one form, as a property of a window holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Data {
    pub kind: Atom,
    /// The size of one unit: 8, 16 or 32.
    pub bits: u8,
    pub bytes: Vec<u8>,
}

impl Data {
    fn text(kind: Atom, bytes: impl Into<Vec<u8>>) -> Self {
        Data {
            kind,
            bits: 8,
            bytes: bytes.into(),
        }
    }

    fn list(kind: Atom, numbers: &[u32]) -> Self {
        Data {
            kind,
            bits: 32,
            bytes: numbers.iter().flat_map(|n| n.to_ne_bytes()).collect(),
        }
    }

    fn numbers(&self) -> Vec<u32> {
        if self.bits != 32 {
            return Vec::new();
        }
        self.bytes
            .chunks_exact(4)
            .map(|four| u32::from_ne_bytes([four[0], four[1], four[2], four[3]]))
            .collect()
    }
}

/// A program wants the content in the form `target`, put into `property` of
/// its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    pub window: u32,
    pub target: Atom,
    pub property: Atom,
    pub time: u32,
}

/// What an owner hears from the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    Ask(Ask),
    /// Another program is the owner now.
    Lost,
    Nothing,
}

/// The X server's calls, over one connection with one window of its own.
pub(crate) trait Calls {
    fn atoms(&self, names: &[&str]) -> Result<Vec<Atom>>;
    /// The server's clock, in milliseconds.
    fn now(&self) -> Result<u32>;
    /// This connection's own window.
    fn window(&self) -> u32;
    /// The window that owns the clipboard, 0 for none.
    fn owner(&self) -> Result<u32>;
    /// Give the clipboard to a window as of `time`. The server leaves it as
    /// it is when it changed hands after that time.
    fn give_to(&self, window: u32, time: u32) -> Result<()>;
    /// Ask the owner for a form. `None` when it does not hand that over, or
    /// more of it than anything copied should be.
    fn ask(&self, target: Atom, time: u32, until: Instant) -> Result<Option<Data>>;
    /// The next thing for an owner to hear. With `wait`, it is waited for.
    fn hear(&self, wait: bool) -> Result<Heard>;
    /// A property of another program's window.
    fn property(&self, window: u32, property: Atom) -> Option<Data>;
    fn put(&self, window: u32, property: Atom, data: &Data) -> Result<()>;
    /// Tell the program that asked where the content is, 0 for a no.
    fn tell(&self, ask: &Ask, property: Atom) -> Result<()>;
    /// The most bytes that one property takes at once.
    fn most(&self) -> usize;
}

/// The names above as the server's numbers.
struct Names {
    text: Vec<Atom>,
    with_text: Vec<Atom>,
    about: Vec<Atom>,
    mark: Atom,
    in_parts: Atom,
    atom: Atom,
    integer: Atom,
    pair: Atom,
}

impl Names {
    fn of(calls: &impl Calls) -> Result<Names> {
        let one = |name: &str| {
            let atoms = calls.atoms(&[name])?;
            let atom = atoms.first().copied();
            atom.ok_or_else(|| Error::os("the X server did not name its atoms"))
        };
        Ok(Names {
            text: calls.atoms(&TEXT)?,
            with_text: calls.atoms(&WITH_TEXT)?,
            about: calls.atoms(&ABOUT)?,
            mark: one(MARK)?,
            in_parts: one(IN_PARTS)?,
            atom: one("ATOM")?,
            integer: one("INTEGER")?,
            pair: one("ATOM_PAIR")?,
        })
    }

    fn targets(&self) -> Atom {
        self.about[0]
    }

    fn timestamp(&self) -> Atom {
        self.about[1]
    }

    fn multiple(&self) -> Atom {
        self.about[2]
    }
}

/// How many loans hand out old content now.
static HANDING: AtomicUsize = AtomicUsize::new(0);

/// Is what the person copied on the clipboard only because this program is
/// running?
pub(crate) fn hands_out() -> bool {
    HANDING.load(Ordering::SeqCst) > 0
}

/// Counts for as long as it lives.
struct Handing;

impl Handing {
    fn begin() -> Self {
        HANDING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Handing {
    fn drop(&mut self) {
        HANDING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The forms of some content, each with its name.
type Forms = Vec<(Atom, Data)>;

/// The one who lends: it asks for the old content, hands out our text, and
/// afterwards the old content.
pub(crate) struct Owner<C: Calls> {
    calls: C,
    names: Names,
    text: String,
    /// The old content. `None` when nothing had been copied.
    old: Option<Forms>,
    /// What is handed out now.
    out: Forms,
    /// The time that our window became the owner with.
    since: u32,
    /// Since when `out` is what we hand out.
    fresh: u32,
}

impl<C: Calls> Owner<C> {
    pub(crate) fn new(calls: C, text: String) -> Result<Self> {
        Ok(Self {
            names: Names::of(&calls)?,
            calls,
            text,
            old: None,
            out: Vec::new(),
            since: 0,
            fresh: 0,
        })
    }

    fn is_owner(&self) -> Result<bool> {
        Ok(self.calls.owner()? == self.calls.window())
    }

    /// The forms of our text. `STRING` only where it can hold the text.
    fn ours(&self) -> Forms {
        let names = &self.names;
        let mut forms: Forms = names.text[..4]
            .iter()
            .map(|form| (*form, Data::text(*form, self.text.as_str())))
            .collect();
        forms.push((
            names.with_text[0],
            Data::text(names.text[0], self.text.as_str()),
        ));
        let latin =
            |c: char| (c == '\t' || c == '\n' || !c.is_control()) && u8::try_from(c).is_ok();
        if self.text.chars().all(latin) {
            let bytes: Vec<u8> = self.text.chars().map(|c| c as u8).collect();
            forms.push((names.text[4], Data::text(names.text[4], bytes)));
        }
        forms.push((names.mark, Data::text(names.mark, "secret")));
        forms
    }

    /// Everything the owner offers, or a refusal when it could not be put
    /// back whole. The list of its forms is looked at first: nothing is asked
    /// for of what stays anyway.
    fn save(&self, time: u32) -> Result<Forms> {
        let names = &self.names;
        let refused = || Error::refused(NOT_WHOLE);
        let until = Instant::now() + READ_WAIT;
        let targets = self.calls.ask(names.targets(), time, until)?;
        let mut targets = targets.ok_or_else(refused)?.numbers();
        targets.retain(|target| !names.about.contains(target));
        let known = |target: &Atom| names.text.contains(target) || names.with_text.contains(target);
        if targets.is_empty() || !targets.iter().all(known) {
            return Err(refused());
        }
        let mut forms = Forms::new();
        for target in targets {
            let data = self.calls.ask(target, time, until)?.ok_or_else(refused)?;
            if data.bits != 8 || data.kind == names.in_parts || data.bytes.len() > self.calls.most()
            {
                return Err(refused());
            }
            forms.push((target, data));
        }
        Ok(forms)
    }

    /// Answer a program that wants the content.
    fn answer(&self, ask: &Ask) {
        // A program from before the conventions leaves the name to us.
        let property = match ask.property {
            0 => ask.target,
            named => named,
        };
        // Whoever asked earlier meant what was there then. An app that comes
        // to the paste keys late gets nothing, and not the old content.
        let early = ask.time != 0 && (ask.time.wrapping_sub(self.fresh) as i32) < 0;
        let done = !early
            && if ask.target == self.names.multiple() {
                self.hand_over_many(ask.window, ask.property)
            } else {
                self.hand_over(ask.window, ask.target, property)
            };
        // A program that has gone meanwhile hears nothing.
        let _ = self.calls.tell(ask, if done { property } else { 0 });
    }

    fn hand_over(&self, window: u32, target: Atom, property: Atom) -> bool {
        let names = &self.names;
        if target == names.targets() {
            let mut list = names.about[..3].to_vec();
            list.extend(self.out.iter().map(|(form, _)| form));
            return self.put(window, property, &Data::list(names.atom, &list));
        }
        if target == names.timestamp() {
            return self.put(window, property, &Data::list(names.integer, &[self.since]));
        }
        let form = self.out.iter().find(|(form, _)| *form == target);
        form.is_some_and(|(_, data)| self.put(window, property, data))
    }

    /// Several forms at once: the property lists each with the property it
    /// goes to. The ones that are not handed over are struck out.
    fn hand_over_many(&self, window: u32, property: Atom) -> bool {
        let Some(list) = self.calls.property(window, property) else {
            return false;
        };
        let mut pairs = list.numbers();
        for pair in pairs.chunks_exact_mut(2) {
            if pair[0] == self.names.multiple() || !self.hand_over(window, pair[0], pair[1]) {
                pair[1] = 0;
            }
        }
        self.put(window, property, &Data::list(self.names.pair, &pairs))
    }

    fn put(&self, window: u32, property: Atom, data: &Data) -> bool {
        property != 0 && self.calls.put(window, property, data).is_ok()
    }
}

impl<C: Calls> Keeper for Owner<C> {
    /// Our window.
    type Ours = u32;

    fn take(&mut self, may_change: &dyn Fn() -> bool) -> Result<u32> {
        let ours = self.ours();
        if ours
            .iter()
            .any(|(_, data)| data.bytes.len() > self.calls.most())
        {
            return Err(Error::refused(
                "the X server does not take a text of this length at once; use `type` instead",
            ));
        }
        let begun = self.calls.now()?;
        let from = self.calls.owner()?;
        let old = match from {
            0 => None,
            _ => Some(self.save(begun)?),
        };
        if !may_change() {
            return Err(Error::timeout("the caller has left"));
        }
        (self.old, self.out) = (old, ours);
        (self.since, self.fresh) = (begun, begun);
        // Without the server we cannot hand out the old content either.
        let lost = |e: Error| with_the_old(e.clone(), Err(e));
        // The server does not do this when somebody has copied something
        // since `begun`, so nothing newer is lost.
        if self.calls.owner()? == from {
            self.calls
                .give_to(self.calls.window(), begun)
                .map_err(lost)?;
        }
        if !self.is_owner().map_err(lost)? {
            return Err(Error::refused(
                "another program changed the clipboard while it was read; nothing was pasted",
            ));
        }
        Ok(self.calls.window())
    }

    fn tend(&mut self) {
        while let Ok(Heard::Ask(ask)) = self.calls.hear(false) {
            self.answer(&ask);
        }
    }

    fn give_back(&mut self) -> Result<Back> {
        // An app may have asked for our text and not have been answered yet.
        self.tend();
        let mut now = self.calls.now()?;
        while now == self.since {
            // The server takes no time that is still to come.
            std::thread::sleep(Duration::from_millis(1));
            now = self.calls.now()?;
        }
        if !self.is_owner()? {
            return Ok(Back::Newer);
        }
        // Just after our own time and not now: what a slow program copied
        // while our text was there is newer than that, so it stays, whether
        // the server hears of it before this or after.
        let next = self.since.wrapping_add(1).max(1);
        let (owner, old) = match self.old.take() {
            Some(old) => (self.calls.window(), old),
            None => (0, Forms::new()),
        };
        self.calls.give_to(owner, next)?;
        if self.calls.owner()? != owner {
            return Ok(Back::Newer);
        }
        self.out = old;
        (self.since, self.fresh) = (next, now);
        Ok(Back::Old)
    }

    /// The old content has no other owner than us now.
    fn stay(&mut self) {
        if !self.is_owner().unwrap_or(false) {
            return;
        }
        let _handing = Handing::begin();
        loop {
            match self.calls.hear(true) {
                Ok(Heard::Ask(ask)) => self.answer(&ask),
                Ok(Heard::Nothing) => {}
                Ok(Heard::Lost) | Err(_) => return,
            }
        }
    }
}

/// The number of the present content: the window of its owner and since when
/// that owns it. 0 when nothing has been copied.
pub(crate) fn mark(calls: &impl Calls) -> Result<u64> {
    mark_with(calls, &Names::of(calls)?, Instant::now() + READ_WAIT)
}

fn mark_with(calls: &impl Calls, names: &Names, until: Instant) -> Result<u64> {
    let owner = calls.owner()?;
    if owner == 0 {
        return Ok(0);
    }
    let since = calls.ask(names.timestamp(), calls.now()?, until)?;
    let since = since.and_then(|data| data.numbers().first().copied());
    let since = since.ok_or_else(|| {
        Error::refused("the program that copied this does not say when it did, so nobody could tell whether it is still the same after a question; nothing was read")
    })?;
    Ok(u64::from(owner) << 32 | u64::from(since))
}

/// The text, unless the content is another one than `asked` stands for or its
/// owner marked it as not for viewers.
pub(crate) fn text(calls: &impl Calls, asked: u64, until: Instant) -> Result<String> {
    let names = Names::of(calls)?;
    let still = || {
        if mark_with(calls, &names, until)? == asked {
            Ok(())
        } else {
            Err(Error::refused(CHANGED))
        }
    };
    still()?;
    if asked == 0 {
        return Ok(String::new());
    }
    let refused = || Error::os("the program that copied this did not hand it over");
    let time = calls.now()?;
    let targets = calls.ask(names.targets(), time, until)?;
    let targets = targets.ok_or_else(refused)?.numbers();
    still()?;
    if targets.contains(&names.mark) {
        return Err(Error::refused(MARKED));
    }
    let Some(form) = names.text.iter().find(|form| targets.contains(form)) else {
        return Ok(String::new());
    };
    let data = calls.ask(*form, time, until)?.ok_or_else(refused)?;
    if data.kind == names.in_parts {
        return Err(Error::unsupported(
            "the text is so long that it comes in parts, and this build does not read those",
        ));
    }
    still()?;
    Ok(if data.kind == names.text[4] {
        data.bytes.iter().map(|byte| char::from(*byte)).collect()
    } else {
        String::from_utf8_lossy(&data.bytes).into_owned()
    })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::{Arc, Mutex, MutexGuard};

    use deskhawk_core::ErrorCode;

    use super::*;

    /// Our own window, that of the program that copied something, and that
    /// of another one.
    const OWN: u32 = 0x100;
    const EDITOR: u32 = 0x200;
    const OTHER: u32 = 0x300;

    #[derive(Default)]
    struct State {
        names: Vec<String>,
        clock: u32,
        owner: u32,
        since: u32,
        /// What the program that is not us hands out. A form with no data
        /// is listed and refused.
        content: Vec<(Atom, Option<Data>)>,
        /// The forms that it was asked for.
        asked: Vec<Atom>,
        /// This program copies something when so many forms were asked for.
        copies_at: Option<(usize, u32)>,
        /// A program that copies something means a time so long ago.
        late: u32,
        /// The clock stands still for so many looks at it.
        still: usize,
        /// The next change of the owner by us is the last thing before a
        /// panic.
        panics: bool,
        /// So many questions about the owner are answered, and changes of it
        /// by us, before the server goes silent.
        silent_after: Option<usize>,
        heard: VecDeque<Heard>,
        properties: Vec<(u32, Atom, Data)>,
        /// The answers to those who asked: the property, 0 for a no.
        told: Vec<Atom>,
        /// The program said that it hands something out while it waited.
        said_so: bool,
        most: usize,
    }

    /// A pretend X server, with everybody on it.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<State>>);

    impl Fake {
        /// The editor has copied these forms, each of its own type.
        fn with(forms: &[(&str, &str)]) -> Self {
            let fake = Self::default();
            {
                let mut state = fake.state();
                (state.clock, state.most) = (1000, 1000);
            }
            if !forms.is_empty() {
                fake.copy(EDITOR, forms);
            }
            fake
        }

        fn state(&self) -> MutexGuard<'_, State> {
            self.0.lock().unwrap_or_else(|p| p.into_inner())
        }

        fn atom(&self, name: &str) -> Atom {
            let mut state = self.state();
            let at = state.names.iter().position(|n| n == name);
            let at = at.unwrap_or_else(|| {
                state.names.push(name.to_string());
                state.names.len() - 1
            });
            at as Atom + 1
        }

        fn copy(&self, window: u32, forms: &[(&str, &str)]) {
            let content = forms
                .iter()
                .map(|(name, bytes)| (self.atom(name), *bytes))
                .map(|(form, bytes)| (form, Some(Data::text(form, bytes))))
                .collect();
            let time = self.tick() - self.state().late;
            self.own(window, time);
            self.state().content = content;
        }

        fn tick(&self) -> u32 {
            let mut state = self.state();
            match state.still {
                0 => state.clock += 5,
                _ => state.still -= 1,
            }
            state.clock
        }

        /// The server's rule for a new owner.
        fn own(&self, window: u32, time: u32) {
            let mut state = self.state();
            if time < state.since || time > state.clock {
                return;
            }
            if state.owner == OWN && window != OWN {
                state.heard.push_back(Heard::Lost);
            }
            (state.owner, state.since) = (window, time);
        }

        /// A program asks us for a form as of `time`.
        fn request(&self, form: &str, time: u32) {
            let (target, property) = (self.atom(form), self.atom("slot"));
            self.state().heard.push_back(Heard::Ask(Ask {
                window: OTHER,
                target,
                property,
                time,
            }));
        }

        /// What it got.
        fn got(&self) -> Option<Data> {
            let told = self.state().told.pop().expect("it was told nothing");
            (told != 0).then(|| self.property(OTHER, told).unwrap())
        }

        /// What a program gets that asks us for a form now.
        fn get(&self, owner: &mut Owner<Fake>, form: &str) -> Option<Data> {
            self.request(form, self.tick());
            owner.tend();
            self.got()
        }

        /// The forms that we offer now, without the three about them.
        fn offered(&self, owner: &mut Owner<Fake>) -> Vec<String> {
            let list = self.get(owner, "TARGETS").unwrap().numbers();
            let names = self.state().names.clone();
            let list: Vec<String> = list
                .iter()
                .map(|form| names[*form as usize - 1].clone())
                .collect();
            assert_eq!(list[..3], ["TARGETS", "TIMESTAMP", "MULTIPLE"]);
            list[3..].to_vec()
        }

        fn answer(&self) -> Result<()> {
            match &mut self.state().silent_after {
                Some(0) => return Err(Error::os("no answer")),
                Some(left) => *left -= 1,
                None => {}
            }
            Ok(())
        }

        fn lend(&self, text: &str) -> Owner<Fake> {
            let mut owner = Owner::new(self.clone(), text.into()).unwrap();
            assert_eq!(owner.take(&|| true).unwrap(), OWN);
            owner
        }

        /// Why nothing can be lent. Whatever is there stays.
        fn refusal(&self) -> Error {
            let mut owner = Owner::new(self.clone(), "new".into()).unwrap();
            let e = owner.take(&|| true).unwrap_err();
            assert_ne!(self.state().owner, OWN);
            e
        }
    }

    impl Calls for Fake {
        fn atoms(&self, names: &[&str]) -> Result<Vec<Atom>> {
            Ok(names.iter().map(|name| self.atom(name)).collect())
        }
        fn now(&self) -> Result<u32> {
            Ok(self.tick())
        }
        fn window(&self) -> u32 {
            OWN
        }
        fn owner(&self) -> Result<u32> {
            self.answer()?;
            Ok(self.state().owner)
        }
        fn give_to(&self, window: u32, time: u32) -> Result<()> {
            self.own(window, time);
            assert!(!std::mem::take(&mut self.state().panics), "on purpose");
            self.answer()
        }
        fn ask(&self, target: Atom, _time: u32, _until: Instant) -> Result<Option<Data>> {
            let copies = {
                let mut state = self.state();
                state.asked.push(target);
                let so_many = state.asked.len();
                state.copies_at.filter(|(at, _)| *at == so_many)
            };
            if let Some((_, window)) = copies {
                self.copy(window, &[(UTF8, "newer")]);
            }
            let [targets, timestamp] = ["TARGETS", "TIMESTAMP"].map(|name| self.atom(name));
            let state = self.state();
            if target == targets {
                let forms: Vec<Atom> = [targets, timestamp]
                    .into_iter()
                    .chain(state.content.iter().map(|(form, _)| *form))
                    .collect();
                return Ok(Some(Data::list(targets, &forms)));
            }
            if target == timestamp {
                return Ok(Some(Data::list(targets, &[state.since])));
            }
            let form = state.content.iter().find(|(form, _)| *form == target);
            Ok(form.and_then(|(_, data)| data.clone()))
        }
        fn hear(&self, wait: bool) -> Result<Heard> {
            let next = self.state().heard.pop_front();
            if next.is_some() || !wait {
                return Ok(next.unwrap_or(Heard::Nothing));
            }
            self.state().said_so = hands_out();
            // At some time another program copies something.
            self.copy(OTHER, &[(UTF8, "newer")]);
            let lost = self.state().heard.pop_front();
            Ok(lost.expect("only an owner may wait"))
        }
        fn property(&self, window: u32, property: Atom) -> Option<Data> {
            let state = self.state();
            let mut newest_first = state.properties.iter().rev();
            newest_first
                .find(|(w, p, _)| (*w, *p) == (window, property))
                .map(|(_, _, data)| data.clone())
        }
        fn put(&self, window: u32, property: Atom, data: &Data) -> Result<()> {
            let mut state = self.state();
            state.properties.push((window, property, data.clone()));
            Ok(())
        }
        fn tell(&self, _ask: &Ask, property: Atom) -> Result<()> {
            self.state().told.push(property);
            Ok(())
        }
        fn most(&self) -> usize {
            self.state().most
        }
    }

    /// What a browser leaves on the clipboard.
    fn copied() -> Fake {
        Fake::with(&[("text/html", "<b>old</b>"), (UTF8, "old"), (LATIN, "old")])
    }

    #[test]
    fn the_old_content_comes_back_in_every_form() {
        let fake = copied();
        let before = fake.state().content.clone();
        let mut owner = fake.lend("new");
        assert_eq!(fake.state().owner, OWN);
        assert_eq!(fake.get(&mut owner, UTF8).unwrap().bytes, b"new");
        assert_eq!(fake.get(&mut owner, "text/html"), None);

        assert_eq!(owner.give_back().unwrap(), Back::Old);
        assert_eq!(fake.state().owner, OWN);
        assert_eq!(fake.offered(&mut owner), ["text/html", UTF8, LATIN]);
        for (form, (_, data)) in ["text/html", UTF8, LATIN].into_iter().zip(before) {
            assert_eq!(fake.get(&mut owner, form), data, "{form}");
        }
        assert_eq!(fake.get(&mut owner, MARK), None);
    }

    #[test]
    fn a_clipboard_with_nothing_on_it_has_nothing_on_it_again() {
        let fake = Fake::with(&[]);
        let mut owner = fake.lend("new");
        assert_eq!(fake.get(&mut owner, UTF8).unwrap().bytes, b"new");
        assert_eq!(owner.give_back().unwrap(), Back::Old);
        assert_eq!(fake.state().owner, 0);
        owner.stay();
    }

    #[test]
    fn our_text_is_offered_as_text_and_with_the_mark_for_histories() {
        let fake = copied();
        let mut owner = fake.lend("a\n\u{FC}");
        let mut forms = TEXT[..4].to_vec();
        forms.extend([ANY, LATIN, MARK]);
        assert_eq!(fake.offered(&mut owner), forms);
        for form in [&TEXT[..4], &[ANY]].concat() {
            let data = fake.get(&mut owner, form).unwrap();
            assert_eq!(data.bytes, "a\n\u{FC}".as_bytes(), "{form}");
            let kind = if form == ANY { UTF8 } else { form };
            assert_eq!((data.kind, data.bits), (fake.atom(kind), 8), "{form}");
        }
        assert_eq!(fake.get(&mut owner, LATIN).unwrap().bytes, b"a\n\xFC");
        assert_eq!(fake.get(&mut owner, MARK).unwrap().bytes, b"secret");
        let since = fake.get(&mut owner, "TIMESTAMP").unwrap().numbers();
        assert_eq!(since, [fake.state().since]);

        // A form that cannot hold the text is not offered with something else.
        for text in ["\u{4F60}", "a\rb", "a\u{85}b"] {
            let fake = copied();
            let mut owner = fake.lend(text);
            assert_eq!(fake.get(&mut owner, LATIN), None, "{text:?}");
        }
    }

    #[test]
    fn content_that_is_more_than_text_is_refused_and_nothing_is_asked_for() {
        for form in [
            "image/png",
            "text/uri-list",
            "x-special/gnome-copied-files",
            "GTK_TEXT_BUFFER_CONTENTS",
            "DELETE",
            "application/x-private",
        ] {
            let fake = Fake::with(&[(UTF8, "old"), (form, "x")]);
            let e = fake.refusal();
            assert_eq!(
                (e.code, e.message.as_str()),
                (ErrorCode::Refused, NOT_WHOLE)
            );
            assert_eq!(fake.state().owner, EDITOR, "{form}");
            let targets = fake.atom("TARGETS");
            assert_eq!(fake.state().asked, [targets], "{form}");
        }
        // An owner that offers nothing.
        let fake = copied();
        fake.state().content.clear();
        assert_eq!(fake.refusal().message, NOT_WHOLE);
    }

    #[test]
    fn marked_content_is_refused_with_the_same_words_and_is_not_read() {
        let fake = Fake::with(&[(UTF8, "s3cret"), (MARK, "secret")]);
        assert_eq!(fake.refusal().message, NOT_WHOLE);
        let asked = mark(&fake).unwrap();
        let e = text(&fake, asked, Instant::now()).unwrap_err();
        assert_eq!((e.code, e.message.as_str()), (ErrorCode::Refused, MARKED));
        let [text, marked] = [UTF8, MARK].map(|form| fake.atom(form));
        let state = fake.state();
        assert!(!state.asked.contains(&text) && !state.asked.contains(&marked));
        assert_eq!(state.owner, EDITOR);
    }

    #[test]
    fn a_form_that_is_not_handed_over_whole_cannot_be_kept() {
        let changes: [fn(&Fake, &mut Option<Data>); 4] = [
            |_, data| *data = None,
            |fake, data| data.as_mut().unwrap().kind = fake.atom(IN_PARTS),
            |_, data| data.as_mut().unwrap().bits = 32,
            |_, data| data.as_mut().unwrap().bytes = vec![b'x'; 1001],
        ];
        for (at, change) in changes.into_iter().enumerate() {
            let fake = copied();
            fake.atom(IN_PARTS);
            let mut html = fake.state().content[0].1.clone();
            change(&fake, &mut html);
            fake.state().content[0].1 = html;
            assert_eq!(fake.refusal().message, NOT_WHOLE, "{at}");
            assert_eq!(fake.state().owner, EDITOR, "{at}");
        }
    }

    #[test]
    fn a_text_that_the_server_does_not_take_at_once_changes_nothing() {
        let fake = copied();
        fake.state().most = 2;
        let e = fake.refusal();
        assert!(e.message.contains("use `type`"), "{}", e.message);
        assert!(fake.state().asked.is_empty());
    }

    #[test]
    fn a_caller_that_has_left_changes_nothing() {
        let fake = copied();
        let mut owner = Owner::new(fake.clone(), "new".into()).unwrap();
        assert!(owner.take(&|| false).is_err());
        assert_eq!(fake.state().owner, EDITOR);
    }

    #[test]
    fn what_a_program_copies_while_the_old_content_is_read_stays() {
        // The same program again, or another one; the list of the forms and
        // each of the three forms are asked for.
        for by in [EDITOR, OTHER] {
            for at in 1..=4 {
                let fake = copied();
                fake.state().copies_at = Some((at, by));
                let e = fake.refusal();
                assert_eq!(e.code, ErrorCode::Refused, "{by} {at}");
                let newer = Some(Data::text(fake.atom(UTF8), "newer"));
                assert_eq!(fake.state().owner, by, "{at}");
                assert_eq!(fake.state().content[0].1, newer, "{by} {at}");
            }
        }
        // A slow program that means a time before the read began.
        let fake = copied();
        fake.state().late = 7;
        fake.state().copies_at = Some((1, OTHER));
        assert_eq!(fake.refusal().code, ErrorCode::Refused);
        assert_eq!(fake.state().owner, OTHER);
    }

    #[test]
    fn what_another_program_copied_since_is_left_alone() {
        for old in [copied(), Fake::with(&[])] {
            let mut owner = old.lend("new");
            old.copy(OTHER, &[(UTF8, "newer")]);
            assert_eq!(owner.give_back().unwrap(), Back::Newer);
            assert_eq!(old.state().owner, OTHER);
            owner.stay();
        }
        // The other program's time may be the same as ours.
        for old in [copied(), Fake::with(&[])] {
            let mut owner = old.lend("new");
            let ours = old.state().since;
            old.own(OTHER, ours);
            assert_eq!(owner.give_back().unwrap(), Back::Newer);
            assert_eq!(old.state().owner, OTHER);
        }
        // A slow program copies while our text is there, and the server
        // hears of it when the old content is back.
        for old in [copied(), Fake::with(&[])] {
            let mut owner = old.lend("new");
            let then = old.tick();
            assert_eq!(owner.give_back().unwrap(), Back::Old);
            old.own(OTHER, then);
            assert_eq!(old.state().owner, OTHER);
        }
    }

    #[test]
    fn a_loan_that_ends_at_once_gives_back_too() {
        for old in [copied(), Fake::with(&[])] {
            old.state().still = 4;
            let was = old.state().owner;
            let mut owner = old.lend("new");
            assert_eq!(owner.give_back().unwrap(), Back::Old);
            match was {
                0 => assert_eq!(old.state().owner, 0),
                _ => assert_eq!(old.get(&mut owner, UTF8).unwrap().bytes, b"old"),
            }
        }
    }

    #[test]
    fn a_panic_right_after_the_change_gives_back_too() {
        let fake = copied();
        fake.state().panics = true;
        let mut owner = Owner::new(fake.clone(), "new".into()).unwrap();
        let take = || owner.take(&|| true);
        assert!(catch_unwind(AssertUnwindSafe(take)).is_err());
        assert_eq!(fake.state().owner, OWN);
        // `lend` in `deskhawk_scene::lend` calls this then.
        assert_eq!(owner.give_back().unwrap(), Back::Old);
        assert_eq!(fake.get(&mut owner, UTF8).unwrap().bytes, b"old");
    }

    /// Whoever owns the clipboard hands out what is on it, and we no longer
    /// can.
    #[test]
    fn a_server_that_goes_silent_after_the_change_has_lost_the_old_content() {
        const NOTE: &str = "; the old clipboard content is not back: no answer";
        for (answers, owner, note) in [
            (0, EDITOR, ""),
            (1, EDITOR, ""),
            (2, OWN, NOTE),
            (3, OWN, NOTE),
        ] {
            let fake = copied();
            fake.state().silent_after = Some(answers);
            let mut ours = Owner::new(fake.clone(), "new".into()).unwrap();
            let e = ours.take(&|| true).unwrap_err();
            assert_eq!(e, Error::os(format!("no answer{note}")), "{answers}");
            assert_eq!(fake.state().owner, owner, "{answers}");
        }
    }

    #[test]
    fn an_app_that_comes_to_the_keys_late_does_not_get_the_old_content() {
        let fake = copied();
        let mut owner = fake.lend("new");
        let keys = fake.tick();
        fake.request(UTF8, keys);
        owner.give_back().unwrap();
        // It asked in time and was not answered yet.
        assert_eq!(fake.got().unwrap().bytes, b"new");
        fake.request(UTF8, keys);
        owner.tend();
        assert_eq!(fake.got(), None);
        // A program that does not say when it means the content of now.
        fake.request(UTF8, 0);
        owner.tend();
        assert_eq!(fake.got().unwrap().bytes, b"old");
    }

    #[test]
    fn several_forms_can_be_asked_for_at_once() {
        let fake = copied();
        let mut owner = fake.lend("new");
        let atom = |name: &str| fake.atom(name);
        let (pair, slot) = (atom("ATOM_PAIR"), atom("slot"));
        let pairs = [
            [atom(UTF8), atom("one")],
            [atom("image/png"), atom("two")],
            [atom("MULTIPLE"), atom("three")],
        ];
        fake.put(OTHER, slot, &Data::list(pair, &pairs.concat()))
            .unwrap();
        let answer = fake.get(&mut owner, "MULTIPLE").unwrap();
        let expected = [pairs[0], [atom("image/png"), 0], [atom("MULTIPLE"), 0]];
        assert_eq!(answer, Data::list(pair, &expected.concat()));
        assert_eq!(fake.property(OTHER, atom("one")).unwrap().bytes, b"new");
        assert_eq!(fake.property(OTHER, atom("two")), None);
    }

    #[test]
    fn a_program_from_before_the_conventions_is_answered_too() {
        let fake = copied();
        let mut owner = fake.lend("new");
        let target = fake.atom(UTF8);
        for form in [target, fake.atom("MULTIPLE")] {
            fake.state().heard.push_back(Heard::Ask(Ask {
                window: OTHER,
                target: form,
                property: 0,
                time: 0,
            }));
        }
        owner.tend();
        assert_eq!(fake.got(), None, "MULTIPLE needs a property");
        assert_eq!(fake.got().unwrap().bytes, b"new");
        assert_eq!(fake.property(OTHER, target).unwrap().bytes, b"new");
    }

    #[test]
    fn the_old_content_is_handed_out_until_something_else_is_copied() {
        let fake = copied();
        let mut owner = fake.lend("new");
        owner.give_back().unwrap();
        fake.request("text/html", fake.tick());
        owner.stay();
        assert_eq!(fake.got().unwrap().bytes, b"<b>old</b>");
        assert_eq!(fake.state().owner, OTHER);
        assert!(fake.state().said_so);
        // Other tests do the same, each for a moment.
        let begun = Instant::now();
        while hands_out() {
            assert!(begun.elapsed() < Duration::from_secs(5), "it never ends");
        }
    }

    #[test]
    fn the_text_is_read_only_while_it_is_what_was_asked_about() {
        let fake = copied();
        let asked = mark(&fake).unwrap();
        assert_eq!(text(&fake, asked, Instant::now()).unwrap(), "old");
        assert_eq!(mark(&fake).unwrap(), asked);
        assert_eq!(fake.state().owner, EDITOR);
        fake.copy(EDITOR, &[(UTF8, "newer")]);
        let e = text(&fake, asked, Instant::now()).unwrap_err();
        assert_eq!((e.code, e.message.as_str()), (ErrorCode::Refused, CHANGED));
        // Copied while it is read: the time is asked for three times, the
        // forms and the text once each.
        for by in [EDITOR, OTHER] {
            for at in 1..=5 {
                let fake = copied();
                let asked = mark(&fake).unwrap();
                fake.state().asked.clear();
                fake.state().copies_at = Some((at, by));
                let e = text(&fake, asked, Instant::now()).unwrap_err();
                assert_eq!(e.message, CHANGED, "{by} {at}");
            }
        }
        // Nothing has been copied, and then something is.
        let fake = Fake::with(&[]);
        assert_eq!(mark(&fake).unwrap(), 0);
        assert_eq!(text(&fake, 0, Instant::now()).unwrap(), "");
        fake.copy(EDITOR, &[(UTF8, "newer")]);
        assert_eq!(text(&fake, 0, Instant::now()).unwrap_err().message, CHANGED);
    }

    #[test]
    fn every_kind_of_plain_text_is_read() {
        let read = |fake: &Fake| text(fake, mark(fake).unwrap(), Instant::now());
        let fake = Fake::with(&[("image/png", "x")]);
        assert_eq!(read(&fake).unwrap(), "", "a picture has no text");
        for form in &TEXT[1..4] {
            let fake = Fake::with(&[("text/html", "x"), (form, "\u{4F60}")]);
            assert_eq!(read(&fake).unwrap(), "\u{4F60}", "{form}");
        }
        let fake = Fake::with(&[(LATIN, "")]);
        let latin = Data::text(fake.atom(LATIN), [b'a', 0xFC]);
        fake.state().content[0].1 = Some(latin);
        assert_eq!(read(&fake).unwrap(), "a\u{FC}");

        let fake = copied();
        let in_parts = Data::list(fake.atom(IN_PARTS), &[300_000]);
        fake.state().content[1].1 = Some(in_parts);
        assert_eq!(read(&fake).unwrap_err().code, ErrorCode::Unsupported);
        fake.state().content[1].1 = None;
        assert_eq!(read(&fake).unwrap_err().code, ErrorCode::Os);
    }
}
