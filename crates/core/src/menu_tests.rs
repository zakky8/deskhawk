//! The rules of `menu.rs`, on menus and a clock that exist only here.

use super::*;
use crate::closing::close_refusal;
use crate::Rect;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn element(r: &str, role: &str, name: &str, depth: u16) -> Element {
    Element {
        r: r.into(),
        role: role.into(),
        name: name.into(),
        value: None,
        rect: Rect::new(0, 0, 80, 20),
        depth,
        enabled: true,
        focused: false,
        offscreen: false,
        password: false,
        states: Vec::new(),
        actions: vec!["invoke".into()],
        aid: String::new(),
    }
}

/// One item and what is in its menu.
struct Entry {
    element: Element,
    below: Vec<Rc<Entry>>,
    /// When its menu came to show, on the clock of the script.
    shows_at: Cell<Option<Duration>>,
    /// When it goes again.
    goes_at: Cell<Option<Duration>>,
}

fn with_menu(element: Element, below: Vec<Rc<Entry>>) -> Rc<Entry> {
    Rc::new(Entry {
        element,
        below,
        shows_at: Cell::new(None),
        goes_at: Cell::new(None),
    })
}

fn entry(r: &str, name: &str, below: Vec<Rc<Entry>>) -> Rc<Entry> {
    with_menu(element(r, "menuitem", name, 2), below)
}

fn disabled(r: &str, name: &str) -> Rc<Entry> {
    let mut e = element(r, "menuitem", name, 2);
    e.enabled = false;
    with_menu(e, Vec::new())
}

/// File (New, Open Recent (a.txt), Save, Save As..., Print, Exit), Edit
/// (Copy, Copy), Help.
fn bar() -> Vec<Rc<Entry>> {
    vec![
        entry(
            "e1",
            "File",
            vec![
                entry("e11", "New", vec![]),
                entry("e12", "Open Recent", vec![entry("e121", "a.txt", vec![])]),
                entry("e13", "Save", vec![]),
                entry("e14", "Save As...", vec![]),
                disabled("e15", "Print..."),
                entry("e16", "Exit", vec![]),
            ],
        ),
        entry(
            "e2",
            "Edit",
            vec![
                entry("e21", "Copy", vec![]),
                entry("e22", "Copy", vec![]),
                entry("e23", "Copy All", vec![]),
            ],
        ),
        entry("e3", "Help", vec![]),
    ]
}

struct Script {
    bar: Vec<Rc<Entry>>,
    clock: Cell<Duration>,
    /// How long one look at a menu takes.
    look: Duration,
    /// How long a menu takes to show once it is asked to.
    slow: Duration,
    /// How long the program takes to answer when a menu is asked to close.
    /// It is gone 100 ms later.
    closes_in: Duration,
    /// The program does not answer from the first of these moments to the
    /// second.
    silent: Cell<(Duration, Duration)>,
    /// What the program is busy with for this long once an item is pressed.
    busy: Duration,
    /// The menus of these items do not close when they are asked to.
    stuck: &'static [&'static str],
    /// The menus of these items open and nothing can be seen in them.
    blank: &'static [&'static str],
    /// These items cannot be asked to open their menu.
    closed: &'static [&'static str],
    /// The bounds do not let these items be pressed.
    forbidden: &'static [&'static str],
    /// Why no item can be pressed.
    no_press: Option<ErrorCode>,
    /// The program answers a press with this error.
    fails: Option<&'static str>,
    /// Menus stay open when one of their items is pressed.
    stay: bool,
    /// The answer about an item whose menu was closed again.
    gone: Option<ErrorCode>,
    /// What `clear` answers from this moment on.
    held: Cell<Option<(Duration, ErrorCode)>>,
    /// From this moment on the app limit does not hold the window.
    outside: Cell<Option<Duration>>,
    /// What happens while the app limit is asked.
    in_question: fn(&Script),
    /// What the program changes in the items a look finds. The number says
    /// how many looks found any before.
    edit: fn(usize, &mut Vec<Element>),
    looks: Cell<usize>,
    /// What happens while the window is looked at.
    in_look: fn(&Script),
    /// What happens while the item is shown to the person before the press.
    /// `None` for a system that shows nothing.
    in_hold: Option<fn(&Script)>,
    /// The item was shown.
    shown: Cell<bool>,
    /// What the program changes in the items once that happened.
    then: fn(&mut Vec<Element>),
    /// The shortcut that the program tells for every item.
    shortcut: Cell<&'static str>,
    /// Looks do not get to the end of the window.
    cut: bool,
    /// Everything that was asked of the items.
    done: RefCell<Vec<String>>,
}

impl Script {
    fn new() -> Self {
        Script {
            bar: bar(),
            clock: Cell::new(Duration::ZERO),
            look: Duration::from_millis(5),
            slow: Duration::ZERO,
            closes_in: Duration::ZERO,
            silent: Cell::new((Duration::ZERO, Duration::ZERO)),
            busy: Duration::ZERO,
            stuck: &[],
            blank: &[],
            closed: &[],
            forbidden: &[],
            no_press: None,
            fails: None,
            stay: false,
            gone: None,
            held: Cell::new(None),
            outside: Cell::new(None),
            in_question: |_| {},
            edit: |_, _| {},
            looks: Cell::new(0),
            in_look: |_| {},
            in_hold: None,
            shown: Cell::new(false),
            then: |_| {},
            shortcut: Cell::new(""),
            cut: false,
            done: RefCell::new(Vec::new()),
        }
    }

    fn entry(&self, r: &str) -> Rc<Entry> {
        fn find(list: &[Rc<Entry>], r: &str) -> Option<Rc<Entry>> {
            list.iter().find_map(|e| {
                (e.element.r == r)
                    .then(|| Rc::clone(e))
                    .or_else(|| find(&e.below, r))
            })
        }
        find(&self.bar, r).expect("an entry of the script")
    }

    /// The program answers from here to there no question.
    fn silent(self, from: u64, to: u64) -> Self {
        let ms = Duration::from_millis;
        self.silent.set((ms(from), ms(to)));
        self
    }

    fn answers(&self) -> Result<()> {
        let (from, to) = self.silent.get();
        if (from..to).contains(&self.clock.get()) {
            return Err(Error::timeout("no answer"));
        }
        Ok(())
    }

    /// The menu of this item was open before the step.
    fn open_before(self, r: &str) -> Self {
        self.entry(r).shows_at.set(Some(Duration::ZERO));
        self
    }

    fn did(&self, what: &str, item: &Element) {
        let line = format!("{what} {}", item.name);
        self.done.borrow_mut().push(line);
    }

    fn done(&self) -> Vec<String> {
        self.done.borrow().clone()
    }

    fn close_all(&self, list: &[Rc<Entry>]) {
        for e in list {
            e.shows_at.set(None);
            e.goes_at.set(None);
            self.close_all(&e.below);
        }
    }

    fn open_now(&self) -> Vec<String> {
        fn collect(list: &[Rc<Entry>], out: &mut Vec<String>) {
            for e in list {
                if e.shows_at.get().is_some() {
                    out.push(e.element.name.clone());
                }
                collect(&e.below, out);
            }
        }
        let mut out = Vec::new();
        collect(&self.bar, &mut out);
        out
    }
}

impl Menus for Script {
    fn items(&self, opened: &[Element]) -> Result<Option<Vec<Element>>> {
        self.clock.set(self.clock.get() + self.look);
        self.answers()?;
        let list = match opened.last() {
            None => self.bar.clone(),
            Some(item) => {
                let entry = self.entry(&item.r);
                if entry.goes_at.get().is_some_and(|at| self.clock.get() >= at) {
                    self.close_all(&[Rc::clone(&entry)]);
                }
                match entry.shows_at.get() {
                    Some(at) if self.clock.get() >= at => {
                        if self.blank.contains(&entry.element.name.as_str()) {
                            return Ok(Some(Vec::new()));
                        }
                        entry.below.clone()
                    }
                    None if !self.done().is_empty() => {
                        let gone = self.gone.map(|code| Error::new(code, "it is gone"));
                        return gone.map_or(Ok(None), Err);
                    }
                    _ => return Ok(None),
                }
            }
        };
        let mut items = list.iter().map(|e| e.element.clone()).collect();
        (self.edit)(self.looks.replace(self.looks.get() + 1), &mut items);
        if self.shown.get() {
            (self.then)(&mut items);
        }
        Ok(Some(items))
    }

    /// The ranks `find` gives.
    fn rank(&self, item: &Element, name: &str) -> Option<u8> {
        let (have, want) = (item.name.to_lowercase(), name.to_lowercase());
        if have == want {
            Some(0)
        } else if have.starts_with(&want) {
            Some(1)
        } else {
            have.contains(&want).then_some(2)
        }
    }

    fn opens_menu(&self, item: &Element) -> Result<bool> {
        self.pause(Duration::from_millis(1));
        self.answers()?;
        Ok(!self.entry(&item.r).below.is_empty())
    }

    fn close_refusal(&self, item: &Element) -> Option<String> {
        let shortcut = self.shortcut.get();
        close_refusal(item, shortcut, &window("notes", "Notes"), "alt+f4")
    }

    fn may_press(&self, item: &Element) -> Result<()> {
        if self.forbidden.contains(&item.name.as_str()) {
            return Err(Error::refused("it may not be pressed"));
        }
        Ok(())
    }

    fn about_to_press(&self, item: &Element) -> bool {
        let Some(happens) = self.in_hold else {
            return false;
        };
        self.did("show", item);
        self.shown.set(true);
        happens(self);
        true
    }

    /// One element for each menu that is open.
    fn look(&self) -> View {
        let open = self.open_now();
        (self.in_look)(self);
        let named = open.iter().map(|name| element(name, "text", name, 1));
        View {
            elements: Some(named.collect()),
            partial: self.cut,
            ..View::default()
        }
    }

    fn clear(&self) -> Result<()> {
        match self.held.get() {
            Some((from, code)) if self.clock.get() >= from => Err(Error::new(code, "held back")),
            _ => Ok(()),
        }
    }

    fn allowed(&self) -> Result<()> {
        (self.in_question)(self);
        match self.outside.get() {
            Some(from) if self.clock.get() >= from => {
                Err(Error::new(ErrorCode::OutOfScope, "outside"))
            }
            _ => Ok(()),
        }
    }

    fn open(&self, item: &Element) -> Result<()> {
        if self.closed.contains(&item.name.as_str()) {
            return Err(Error::refused("it offers no action to open it"));
        }
        self.did("open", item);
        let at = self.clock.get() + self.slow;
        self.entry(&item.r).shows_at.set(Some(at));
        Ok(())
    }

    fn press(&self, item: &Element) -> Result<bool> {
        if let Some(code) = self.no_press {
            return Err(Error::new(code, "no way"));
        }
        self.did("press", item);
        if !self.busy.is_zero() {
            let now = self.clock.get();
            self.silent.set((now, now + self.busy));
        }
        if !self.stay {
            self.close_all(&self.bar);
        }
        Ok(!self.busy.is_zero())
    }

    fn press_error(&self) -> Option<String> {
        self.fails.map(str::to_string)
    }

    fn close(&self, opened: &[Element], again: bool) -> Result<()> {
        let item = opened.last().expect("a menu to close");
        self.did(if again { "close again" } else { "close" }, item);
        if self.stuck.contains(&item.name.as_str()) {
            return Ok(());
        }
        let entry = self.entry(&item.r);
        if self.closes_in.is_zero() {
            self.close_all(&[entry]);
        } else {
            self.pause(self.closes_in);
            let gone = self.clock.get() + Duration::from_millis(100);
            entry.goes_at.set(Some(gone));
        }
        Ok(())
    }

    fn elapsed(&self) -> Duration {
        self.clock.get()
    }

    fn pause(&self, time: Duration) {
        self.clock.set(self.clock.get() + time);
    }
}

fn window(app: &str, title: &str) -> WindowInfo {
    WindowInfo {
        id: 0x10,
        title: title.into(),
        app: app.into(),
        pid: 7,
        rect: Rect::new(0, 0, 800, 600),
        focused: true,
        minimized: false,
        accessible: true,
    }
}

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn run(script: &Script, names: &[&str]) -> std::result::Result<Pressed, Unpressed> {
    walk(script, &path(names))
}

/// A walk that must press nothing.
fn stopped(script: &Script, names: &[&str]) -> Unpressed {
    let why = run(script, names).expect_err("nothing may be pressed");
    assert!(
        script.done().iter().all(|line| !line.starts_with("press")),
        "{:?}",
        script.done()
    );
    why
}

// ---------------------------------------------------------------- the walk

#[test]
fn the_last_item_is_pressed_after_every_level_was_opened_and_showed() {
    let script = Script {
        slow: Duration::from_millis(200),
        ..Script::new()
    };
    let pressed = run(&script, &["File", "Open Recent", "a.txt"]).unwrap();
    assert_eq!(
        (pressed.item.r.as_str(), pressed.asked.as_str()),
        ("e121", "a.txt")
    );
    assert_eq!(
        script.done(),
        ["open File", "open Open Recent", "press a.txt"]
    );
    assert!(script.clock.get() >= Duration::from_millis(400));
}

#[test]
fn an_item_of_the_bar_without_a_menu_is_pressed_itself() {
    let script = Script::new();
    assert_eq!(run(&script, &["Help"]).unwrap().item.r, "e3");
    assert_eq!(script.done(), ["press Help"]);
}

#[test]
fn the_best_match_wins_as_in_find() {
    let script = Script::new();
    assert_eq!(run(&script, &["file", "save"]).unwrap().item.r, "e13");
    assert_eq!(run(&script, &["file", "save as"]).unwrap().item.r, "e14");
}

#[test]
fn two_equal_names_are_an_error_that_lists_both_refs() {
    let script = Script::new();
    let why = stopped(&script, &["Edit", "Copy"]);
    assert_eq!(
        (why.effect, why.code),
        (Effect::Refused, ErrorCode::Refused)
    );
    assert_eq!(
        why.detail,
        "\"Copy\" fits 2 items in \"Edit\": e21 \"Copy\", e22 \"Copy\"; \
         what was opened is closed again"
    );
    assert!(script.open_now().is_empty());
    // A name that is only the start of two is no better.
    let script = Script::new();
    let why = stopped(&script, &["File", "Sav"]);
    assert!(
        why.detail.starts_with(
            "\"Sav\" fits 2 items in \"File\": e13 \"Save\", e14 \"Save As...\"; give more"
        ),
        "{}",
        why.detail
    );
}

#[test]
fn a_missing_level_closes_the_menus_again_and_lists_what_was_there() {
    let script = Script::new();
    let why = stopped(&script, &["File", "Open Recent", "b.txt"]);
    assert_eq!(
        (why.effect, why.code),
        (Effect::Failed, ErrorCode::NotFound)
    );
    assert_eq!(
        why.detail,
        "\"Open Recent\" shows no \"b.txt\"; it shows \"a.txt\"; \
         what was opened is closed again"
    );
    assert_eq!(
        script.done(),
        [
            "open File",
            "open Open Recent",
            "close Open Recent",
            "close File"
        ],
        "the innermost menu first"
    );
    assert!(script.open_now().is_empty());

    let script = Script::new();
    let why = stopped(&script, &["File", "Export"]);
    assert_eq!(
        why.detail,
        "\"File\" shows no \"Export\"; it shows \"New\", \"Open Recent\", \"Save\", \
         \"Save As...\", \"Print...\" (disabled), \"Exit\"; what was opened is closed again"
    );

    // In the menu bar nothing was opened, so nothing is closed.
    let script = Script::new();
    let why = stopped(&script, &["Format", "Font"]);
    assert_eq!(
        why.detail,
        "the menu bar shows no \"Format\"; it shows \"File\", \"Edit\", \"Help\""
    );
    assert!(script.done().is_empty());
}

#[test]
fn a_menu_that_does_not_close_is_said() {
    let script = Script {
        stuck: &["File"],
        ..Script::new()
    };
    let why = stopped(&script, &["File", "Export"]);
    assert!(
        why.detail
            .ends_with("; what was opened could not be closed again"),
        "{}",
        why.detail
    );
    let asked = script.done();
    assert!(asked.contains(&"close File".to_string()), "{asked:?}");
    assert!(asked.contains(&"close again File".to_string()), "{asked:?}");
    assert!(asked.len() < 8, "it is given time in between: {asked:?}");
    // One that only closes together with the menu it is in is closed too.
    let script = Script {
        stuck: &["Open Recent"],
        ..Script::new()
    };
    let why = stopped(&script, &["File", "Open Recent", "b.txt"]);
    assert!(why.detail.ends_with("closed again"), "{}", why.detail);
    assert_eq!(script.done().last().unwrap(), "close File");
    assert!(script.open_now().is_empty());
}

#[test]
fn a_menu_is_asked_to_close_however_long_a_look_takes() {
    for ms in [100, 300, 600, 1100, 1900] {
        let script = Script {
            look: Duration::from_millis(ms),
            ..Script::new()
        };
        let why = stopped(&script, &["File", "Open Recent", "b.txt"]);
        assert!(
            why.detail.ends_with("; what was opened is closed again"),
            "{ms} ms: {}",
            why.detail
        );
        assert!(script.open_now().is_empty(), "{ms} ms");
        assert!(script.clock.get() < Duration::from_secs(10), "{ms} ms");
        // The same when they do not close: each is asked, and it ends.
        let script = Script {
            look: Duration::from_millis(ms),
            stuck: &["File", "Open Recent"],
            ..Script::new()
        };
        let why = stopped(&script, &["File", "Open Recent", "b.txt"]);
        assert!(
            why.detail.ends_with("could not be closed again"),
            "{ms} ms: {}",
            why.detail
        );
        let asked = script.done();
        assert!(
            asked.contains(&"close File".to_string()),
            "{ms} ms: {asked:?}"
        );
        assert!(script.clock.get() < Duration::from_secs(10), "{ms} ms");
    }
}

#[test]
fn a_menu_that_stays_open_after_the_press_is_closed() {
    let stays = || Script {
        stay: true,
        ..Script::new()
    };
    let script = stays();
    let pressed = run(&script, &["File", "Open Recent", "a.txt"]).unwrap();
    assert_eq!(pressed.left_open, "");
    assert_eq!(
        script.done(),
        [
            "open File",
            "open Open Recent",
            "press a.txt",
            "close Open Recent",
            "close File"
        ]
    );
    assert!(script.open_now().is_empty());
    assert!(script.clock.get() >= ASK_AGAIN, "it had time to go");

    // One that does not close is said, and so is one that is not closed
    // because the person or a stop came first.
    let script = Script {
        stuck: &["File"],
        ..stays()
    };
    let pressed = run(&script, &["File", "New"]).unwrap();
    assert_eq!(pressed.left_open, "its menu could not be closed");
    for code in [ErrorCode::Paused, ErrorCode::Stopped] {
        let script = stays();
        script.held.set(Some((Duration::from_millis(100), code)));
        let pressed = run(&script, &["File", "New"]).unwrap();
        assert_eq!(pressed.left_open, "its menu is left open");
        assert_eq!(script.done(), ["open File", "press New"]);
    }
    // One that was open before the step is not the step's to close, only
    // what it opened in it. The reply says that it is open still.
    let script = stays().open_before("e1");
    let pressed = run(&script, &["File", "New"]).unwrap();
    assert_eq!(
        pressed.left_open,
        "the menu that was open before is open still"
    );
    assert_eq!(script.done(), ["press New"]);
    assert_eq!(script.open_now(), ["File"]);
    let script = stays().open_before("e1");
    let pressed = run(&script, &["File", "Open Recent", "a.txt"]).unwrap();
    assert_eq!(
        pressed.left_open,
        "the menu that was open before is open still"
    );
    assert_eq!(
        script.done(),
        ["open Open Recent", "press a.txt", "close Open Recent"]
    );
    // It closed by itself: nothing to say.
    let script = Script::new().open_before("e1");
    let pressed = run(&script, &["File", "New"]).unwrap();
    assert_eq!(pressed.left_open, "");
    // It is said to be open only when the program answered that very
    // question, whenever it falls silent.
    for path in [&["File", "New"][..], &["File", "Open Recent", "a.txt"]] {
        let script = stays().open_before("e1");
        run(&script, path).unwrap();
        let answered = script.clock.get().as_millis() as u64;
        for from in answered.saturating_sub(80)..=answered {
            let script = stays().open_before("e1").silent(from, 60_000);
            let said = run(&script, path).unwrap().left_open;
            assert_eq!(said, "whether its menu closed cannot be told", "{from}");
        }
    }
}

#[test]
fn a_program_that_is_busy_after_the_press_is_asked_again_whether_its_menu_closed() {
    // It leaves its menu open and answers after three seconds.
    let script = Script {
        stay: true,
        busy: Duration::from_millis(3000),
        ..Script::new()
    };
    let pressed = run(&script, &["File", "New"]).unwrap();
    assert!(pressed.still_running);
    assert_eq!(pressed.left_open, "");
    assert_eq!(script.done(), ["open File", "press New", "close File"]);
    assert!(script.open_now().is_empty());
    // One that closes it as soon as it goes on is not asked to.
    let script = Script {
        busy: Duration::from_millis(3000),
        ..Script::new()
    };
    let pressed = run(&script, &["File", "New"]).unwrap();
    assert_eq!(pressed.left_open, "");
    assert_eq!(script.done(), ["open File", "press New"]);
    // One that does not answer for longer is asked for nothing.
    let script = Script {
        stay: true,
        busy: Duration::from_secs(60),
        ..Script::new()
    };
    let pressed = run(&script, &["File", "New"]).unwrap();
    assert_eq!(pressed.left_open, "whether its menu closed cannot be told");
    assert_eq!(script.done(), ["open File", "press New"]);
    assert!(script.clock.get() < Duration::from_secs(5));
    // A stop or the person ends the waiting.
    let script = Script {
        stay: true,
        busy: Duration::from_secs(60),
        ..Script::new()
    };
    script
        .held
        .set(Some((Duration::from_millis(300), ErrorCode::Stopped)));
    let pressed = run(&script, &["File", "New"]).unwrap();
    assert_eq!(pressed.left_open, "whether its menu closed cannot be told");
    assert!(script.clock.get() < Duration::from_millis(400));
}

#[test]
fn a_menu_that_was_open_before_is_used_and_left_open() {
    let script = Script::new().open_before("e1");
    let why = stopped(&script, &["File", "Open Recent", "b.txt"]);
    assert!(why.detail.ends_with("closed again"), "{}", why.detail);
    assert_eq!(script.done(), ["open Open Recent", "close Open Recent"]);
    assert_eq!(script.open_now(), ["File"]);
    let script = Script::new().open_before("e1");
    run(&script, &["File", "New"]).unwrap();
    assert_eq!(script.done(), ["press New"]);
    // Whether it was open is asked until the program answers.
    let script = Script::new().open_before("e1").silent(10, 2000);
    let why = stopped(&script, &["File", "Export"]);
    assert_eq!(why.code, ErrorCode::NotFound);
    assert!(script.done().is_empty(), "{:?}", script.done());
    assert_eq!(script.open_now(), ["File"]);
    // Without an answer it is neither opened nor closed.
    let script = Script::new().open_before("e1").silent(10, 60_000);
    let why = stopped(&script, &["File", "Export"]);
    assert_eq!(why.code, ErrorCode::Timeout);
    assert_eq!(
        why.detail,
        "the program did not answer in time: a menu step has 5 seconds in all"
    );
    assert!(script.done().is_empty(), "{:?}", script.done());
}

#[test]
fn only_a_menu_that_was_just_seen_open_is_asked_to_close() {
    // The program stops answering while its menu opens. Closing it on a
    // guess could be Escape, and that key would reach something else.
    let script = Script::new().silent(20, 60_000);
    let why = stopped(&script, &["File", "New"]);
    assert_eq!((why.effect, why.code), (Effect::Failed, ErrorCode::Timeout));
    assert_eq!(
        why.detail,
        "no menu of \"File\" could be seen, so it may be open now or open later: \
         a menu step has 5 seconds in all; whether what was opened is closed again cannot be told"
    );
    assert_eq!(script.done(), ["open File"]);
    assert!(script.clock.get() < TIME + ANSWERS + Duration::from_millis(100));
    // It answers again a little later: then it is closed.
    let script = Script::new().silent(20, 7000);
    let why = stopped(&script, &["File", "New"]);
    assert!(
        why.detail.ends_with("; what was opened is closed again"),
        "{}",
        why.detail
    );
    assert_eq!(script.done(), ["open File", "close File"]);
    // Neither while the person is at it.
    let script = Script::new().silent(20, 60_000);
    script
        .held
        .set(Some((Duration::from_millis(5500), ErrorCode::Paused)));
    let why = stopped(&script, &["File", "New"]);
    assert!(
        why.detail.ends_with("; what was opened is left as it is"),
        "{}",
        why.detail
    );
    assert!(script.clock.get() < Duration::from_millis(5600));
}

#[test]
fn a_menu_that_nothing_was_asked_of_is_not_said_to_be_open() {
    // The item offers nothing to open it with.
    let script = Script {
        closed: &["File"],
        ..Script::new()
    };
    let why = stopped(&script, &["File", "New"]);
    assert_eq!(why.detail, "it offers no action to open it");
    assert!(script.done().is_empty());
    // One level further in, what is around it is closed again.
    let script = Script {
        closed: &["Open Recent"],
        ..Script::new()
    };
    let why = stopped(&script, &["File", "Open Recent", "a.txt"]);
    assert_eq!(
        why.detail,
        "it offers no action to open it; what was opened is closed again"
    );
    assert_eq!(script.done(), ["open File", "close File"]);
    // The person starts right before the first menu is opened.
    let script = Script::new();
    script
        .held
        .set(Some((Duration::from_millis(10), ErrorCode::Paused)));
    let why = stopped(&script, &["File", "New"]);
    assert_eq!(why.detail, "held back");
    assert!(script.done().is_empty());
}

#[test]
fn a_menu_gets_time_to_go_from_the_programs_answer_on() {
    let script = Script {
        closes_in: Duration::from_millis(300),
        ..Script::new()
    };
    let why = stopped(&script, &["File", "Export"]);
    assert!(
        why.detail.ends_with("; what was opened is closed again"),
        "{}",
        why.detail
    );
    assert_eq!(script.done(), ["open File", "close File"], "asked once");
    // It is seen open right after the press, the program is busy then, and
    // the menu goes a moment after the program answers again.
    let script = Script {
        stay: true,
        ..Script::new()
    }
    .silent(50, 1000);
    let soon = Duration::from_millis(1100);
    script.entry("e1").goes_at.set(Some(soon));
    let pressed = run(&script, &["File", "New"]).unwrap();
    assert_eq!(pressed.left_open, "");
    assert_eq!(script.done(), ["open File", "press New"]);
}

#[test]
fn an_open_menu_in_which_nothing_can_be_seen_is_closed_again() {
    let script = Script {
        blank: &["File"],
        ..Script::new()
    };
    let why = stopped(&script, &["File", "New"]);
    assert_eq!((why.effect, why.code), (Effect::Failed, ErrorCode::Timeout));
    assert_eq!(
        why.detail,
        "no menu of \"File\" could be seen, so it may be open now or open later: \
         a menu step has 5 seconds in all; what was opened is closed again"
    );
    assert_eq!(script.done(), ["open File", "close File"]);
}

#[test]
fn a_program_that_is_busy_is_not_said_to_have_no_menu_bar() {
    let script = Script::new().silent(0, 2000);
    assert_eq!(run(&script, &["File", "New"]).unwrap().item.r, "e11");
    // One slow answer that says so is not enough either: it is looked at
    // again some time later.
    let script = Script {
        look: Duration::from_millis(1500),
        ..Script::new()
    };
    assert_eq!(run(&script, &["Help"]).unwrap().item.r, "e3");
    // Neither are two with a time in between in which it says nothing.
    let script = Script {
        edit: |looks, items| {
            if looks < 2 {
                items.clear();
            }
        },
        ..Script::new()
    }
    .silent(10, 1000);
    assert_eq!(run(&script, &["Help"]).unwrap().item.r, "e3");
    let script = Script::new().silent(0, 60_000);
    let why = stopped(&script, &["File", "New"]);
    assert_eq!((why.effect, why.code), (Effect::Failed, ErrorCode::Timeout));
    assert_eq!(
        why.detail,
        "the program did not answer in time: a menu step has 5 seconds in all"
    );
}

#[test]
fn a_program_that_is_busy_is_asked_again_whether_an_item_opens_a_menu() {
    // It goes quiet right after its menu bar was read.
    let script = Script::new().silent(6, 2000);
    assert_eq!(run(&script, &["File", "New"]).unwrap().item.r, "e11");
    let script = Script::new().silent(6, 60_000);
    let why = stopped(&script, &["File", "New"]);
    assert_eq!((why.effect, why.code), (Effect::Failed, ErrorCode::Timeout));
    assert_eq!(
        why.detail,
        "the program did not answer in time: a menu step has 5 seconds in all"
    );
    assert_eq!(script.done(), [""; 0]);
    // Once the person starts it is not asked again.
    let ms = Duration::from_millis;
    let script = Script::new().silent(6, 60_000);
    script.held.set(Some((ms(100), ErrorCode::Paused)));
    let why = stopped(&script, &["File", "New"]);
    assert_eq!((why.effect, why.code), (Effect::Refused, ErrorCode::Paused));
    assert!(script.clock.get() < ms(200), "{:?}", script.clock.get());
    assert_eq!(script.done(), [""; 0]);
}

/// Every mix of a slow, silent, busy or stubborn program.
#[test]
fn a_menu_step_ends_in_time_and_says_what_is_open_whatever_the_program_does() {
    const OPEN: [&str; 6] = [
        "left open",
        "could not be closed",
        "open still",
        "cannot be told",
        "as it is",
        "open later",
    ];
    let ms = Duration::from_millis;
    let mut longest = Duration::ZERO;
    for look in [5, 150, 700, 1500, 2000] {
        for slow in [0, 400, 3000, 60_000] {
            for silent in [(0, 0), (20, 4000), (1600, 9000), (20, 60_000)] {
                for busy in [0, 1200, 3000, 60_000] {
                    for (stay, stuck) in [
                        (false, &[][..]),
                        (true, &[][..]),
                        (true, &["File", "Open Recent"][..]),
                    ] {
                        for name in ["a.txt", "b.txt"] {
                            let script = Script {
                                look: ms(look),
                                slow: ms(slow),
                                busy: ms(busy),
                                closes_in: ms(if look > 1000 { 1000 } else { 0 }),
                                stay,
                                stuck,
                                ..Script::new()
                            }
                            .silent(silent.0, silent.1);
                            let result = run(&script, &["File", "Open Recent", name]);
                            longest = longest.max(script.clock.get());
                            let told = match &result {
                                Ok(pressed) => pressed.left_open,
                                Err(why) => why.detail.as_str(),
                            };
                            let open = !script.open_now().is_empty();
                            let said = OPEN.iter().any(|words| told.contains(words));
                            assert!(said || !open, "{told}: {:?}", script.done());
                        }
                    }
                }
            }
        }
    }
    // What a call reserves for a step has to do for reading the window
    // afterwards as well.
    assert!(longest < Duration::from_secs(12), "{longest:?}");
}

#[test]
fn what_there_is_to_see_is_looked_at_right_before_the_press() {
    let script = Script::new();
    let pressed = run(&script, &["File", "Open Recent", "a.txt"]).unwrap();
    let seen = pressed.before.elements.unwrap();
    let names: Vec<&str> = seen.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["File", "Open Recent"], "with its menus open");
}

#[test]
fn a_disabled_item_is_never_pressed() {
    let script = Script::new();
    let why = stopped(&script, &["File", "Print"]);
    assert_eq!(
        (why.effect, why.code),
        (Effect::Refused, ErrorCode::Refused)
    );
    assert_eq!(
        why.detail,
        "e15 \"Print...\" is disabled; what was opened is closed again"
    );
    // A disabled one on the way is not opened either.
    let mut off = element("e4", "menuitem", "Tools", 2);
    off.enabled = false;
    let script = Script {
        bar: vec![with_menu(off, vec![entry("e41", "Options", vec![])])],
        ..Script::new()
    };
    let why = stopped(&script, &["Tools", "Options"]);
    assert_eq!(why.detail, "e4 \"Tools\" is disabled");
    assert!(script.done().is_empty());
}

#[test]
fn an_item_that_closes_the_window_is_refused() {
    let script = Script::new();
    let why = stopped(&script, &["File", "Exit"]);
    assert_eq!(
        (why.effect, why.code),
        (Effect::Refused, ErrorCode::Refused)
    );
    assert_eq!(
        why.detail,
        "e16 can close the whole window or end the program, going by its name; to do that on \
         purpose: focus 0x10, then key alt+f4; what was opened is closed again"
    );
}

#[test]
fn an_item_on_the_way_that_opens_no_menu_is_not_pressed() {
    let script = Script::new();
    let why = stopped(&script, &["File", "Save", "As"]);
    assert_eq!(
        (why.effect, why.code),
        (Effect::Failed, ErrorCode::NotFound)
    );
    assert!(
        why.detail
            .starts_with("\"Save\" opens no menu, so \"As\" cannot be in it; it was not pressed"),
        "{}",
        why.detail
    );
}

#[test]
fn a_path_that_ends_on_a_menu_lists_its_items_and_closes_it() {
    let script = Script::new();
    let why = stopped(&script, &["Edit"]);
    assert_eq!(
        (why.effect, why.code),
        (Effect::Refused, ErrorCode::Invalid)
    );
    assert_eq!(
        why.detail,
        "\"Edit\" opens a menu; name one of its items as well: \"Copy\", \"Copy\", \
         \"Copy All\"; what was opened is closed again"
    );
    assert_eq!(script.done(), ["open Edit", "close Edit"]);
}

#[test]
fn a_menu_step_has_5_seconds_in_all() {
    // Each level alone is quick enough, together they are not.
    let script = Script {
        slow: Duration::from_millis(3000),
        ..Script::new()
    };
    let why = stopped(&script, &["File", "Open Recent", "a.txt"]);
    assert_eq!((why.effect, why.code), (Effect::Failed, ErrorCode::Timeout));
    assert_eq!(
        why.detail,
        "no menu of \"Open Recent\" could be seen, so it may be open now or open later: \
         a menu step has 5 seconds in all; what was opened is closed again"
    );
    assert!(script.clock.get() < TIME + CLOSING + Duration::from_millis(100));
    // A first menu that never came: there is nothing to close. That it can
    // still come is said also when the program was busy at the very end.
    for silent in [(0, 0), (3700, 5300)] {
        let script = Script {
            slow: Duration::from_secs(60),
            ..Script::new()
        }
        .silent(silent.0, silent.1);
        let why = stopped(&script, &["File", "New"]);
        assert_eq!(
            why.detail,
            "no menu of \"File\" could be seen, so it may be open now or open later: \
             a menu step has 5 seconds in all"
        );
        assert_eq!(script.done(), ["open File"]);
    }
    // Time that passed before the walk began counts too.
    let script = Script::new();
    script.clock.set(TIME);
    let why = stopped(&script, &["Help"]);
    assert_eq!(why.code, ErrorCode::Timeout);
    assert!(script.done().is_empty());
}

#[test]
fn nothing_is_opened_or_pressed_once_the_person_is_busy_or_the_engine_stopped() {
    for code in [ErrorCode::Paused, ErrorCode::Stopped] {
        // From the start.
        let script = Script::new();
        script.held.set(Some((Duration::ZERO, code)));
        let why = stopped(&script, &["File", "New"]);
        assert_eq!((why.effect, why.code), (Effect::Refused, code));
        assert!(script.done().is_empty());
        // Between opening the menu and pressing the item: it stays open,
        // because closing it would be one more action.
        let script = Script {
            slow: Duration::from_millis(300),
            ..Script::new()
        };
        script.held.set(Some((Duration::from_millis(100), code)));
        let why = stopped(&script, &["File", "New"]);
        assert_eq!((why.effect, why.code), (Effect::Refused, code));
        assert!(script.clock.get() < Duration::from_millis(200), "at once");
        assert_eq!(script.done(), ["open File"]);
        assert_eq!(why.detail, "held back; what was opened is left as it is");
        assert_eq!(script.open_now(), ["File"]);
        // While an item that fits better than "New" is waited for.
        let script = Script::new();
        script.held.set(Some((Duration::from_millis(100), code)));
        let why = stopped(&script, &["File", "Ne"]);
        assert_eq!((why.effect, why.code), (Effect::Refused, code));
        assert!(script.clock.get() < Duration::from_millis(200), "at once");
        assert_eq!(why.detail, "held back; what was opened is left as it is");
        // Right before the press.
        let script = Script::new();
        script.held.set(Some((Duration::from_millis(12), code)));
        let why = stopped(&script, &["File", "New"]);
        assert_eq!(script.done(), ["open File"]);
        assert_eq!(why.detail, "held back; what was opened is left as it is");
        // Right before the menu is closed again.
        let script = Script::new();
        script.held.set(Some((Duration::from_millis(18), code)));
        let why = stopped(&script, &["File", "Exit"]);
        assert_eq!(script.done(), ["open File"]);
        assert!(
            why.detail
                .ends_with("then key alt+f4; what was opened is left as it is"),
            "{}",
            why.detail
        );
    }
}

#[test]
fn nothing_is_opened_pressed_or_closed_outside_the_app_limit() {
    // From the start, once the menu is open, and right before it is closed
    // again.
    for (from, path, did, said) in [
        (0, ["File", "New"], &[][..], "outside"),
        (
            12,
            ["File", "New"],
            &["open File"],
            "outside; what was opened is left as it is",
        ),
        (
            18,
            ["File", "Exit"],
            &["open File"],
            "then key alt+f4; what was opened is left as it is",
        ),
    ] {
        let script = Script::new();
        script.outside.set(Some(Duration::from_millis(from)));
        let why = stopped(&script, &path);
        assert_eq!(why.effect, Effect::Refused);
        assert_eq!(script.done(), did);
        assert!(why.detail.ends_with(said), "{}", why.detail);
        if path[1] == "New" {
            assert_eq!(why.code, ErrorCode::OutOfScope);
        }
    }
    // The answer can take a while. Whoever starts in that time is heard.
    let script = Script {
        in_question: |script| script.held.set(Some((Duration::ZERO, ErrorCode::Paused))),
        ..Script::new()
    };
    let why = stopped(&script, &["File", "New"]);
    assert_eq!((why.code, script.done().len()), (ErrorCode::Paused, 0));
}

#[test]
fn a_menu_whose_item_or_window_is_gone_counts_as_closed() {
    for code in [ErrorCode::StaleRef, ErrorCode::NotFound] {
        let script = || Script {
            gone: Some(code),
            ..Script::new()
        };
        let refused = script();
        let why = stopped(&refused, &["File", "Exit"]);
        assert_eq!(refused.done(), ["open File", "close File"]);
        assert!(
            why.detail
                .ends_with("then key alt+f4; what was opened is closed again"),
            "{}",
            why.detail
        );
        // An item can close the window it is in. Nobody waits for that menu.
        let closes = script();
        let pressed = run(&closes, &["File", "Save"]).unwrap();
        assert_eq!(pressed.left_open, "");
        assert!(closes.elapsed() < LATE, "{:?}", closes.elapsed());
    }
}

#[test]
fn an_item_that_comes_or_is_enabled_a_little_late_is_waited_for() {
    let script = Script {
        edit: |looks, items| {
            if looks < 6 {
                items.retain(|item| item.r != "e23");
            }
            if looks < 9 {
                for item in items {
                    item.enabled = item.r == "e2";
                }
            }
        },
        ..Script::new()
    };
    let pressed = run(&script, &["Edit", "Copy All"]).unwrap();
    assert_eq!(pressed.item.r, "e23");
    assert!(pressed.item.enabled);
    assert!(script.clock.get() < Duration::from_millis(500));
}

#[test]
fn an_item_that_fits_only_in_part_is_not_taken_for_one_that_comes_late() {
    type Edit = fn(usize, &mut Vec<Element>);
    // "Save" comes last: "Save As..." is there alone at first, or beside
    // another one that fits as well as it.
    let alone: Edit = |looks, items| {
        if looks < 6 {
            items.retain(|item| item.r != "e13");
        }
    };
    let beside: Edit = |looks, items| {
        if looks < 6 {
            items.retain(|item| item.r != "e13");
        }
        items.push(element("e17", "menuitem", "Save All", 2));
    };
    for edit in [alone, beside] {
        let script = Script {
            edit,
            ..Script::new()
        };
        let pressed = run(&script, &["File", "Save"]).unwrap();
        assert_eq!(pressed.item.r, "e13");
    }
    // What fits in part is taken once a better one had its time to come, and
    // it is not waited for a second time right before the press.
    let script = Script::new();
    let pressed = run(&script, &["File", "Open", "a.t"]).unwrap();
    assert_eq!(pressed.item.r, "e121");
    let took = script.clock.get();
    assert!(took >= LATE * 2 && took < LATE * 3, "{took:?}");
}

#[test]
fn a_menu_that_changed_since_it_was_read_is_not_pressed() {
    type Edit = fn(usize, &mut Vec<Element>);
    let changed = "\"File\" changed while it was being read, so nothing was pressed; try again;";
    // The bar is look 0, the menu is look 1, and look 2 is the last one.
    let changes: [(Edit, &str); 5] = [
        (
            |looks, items| {
                if looks > 1 {
                    items[2].enabled = false;
                }
            },
            "e13 \"Save\" is disabled;",
        ),
        (
            |looks, items| {
                if looks > 1 {
                    items[3].name = "Save".into();
                }
            },
            "\"Save\" fits 2 items in \"File\": e13 \"Save\", e14 \"Save\";",
        ),
        (
            |looks, items| {
                if looks > 1 {
                    items[2].name = "SAVE".into();
                }
            },
            changed,
        ),
        (
            |looks, items| {
                if looks > 1 {
                    items[2].r = "e99".into();
                }
            },
            changed,
        ),
        (
            |looks, items| {
                if looks > 1 {
                    items.retain(|item| !item.name.starts_with("Save"));
                }
            },
            "\"File\" shows no \"Save\";",
        ),
    ];
    for (edit, why) in changes {
        let script = Script {
            edit,
            ..Script::new()
        };
        let stopped = stopped(&script, &["File", "Save"]);
        assert!(stopped.detail.starts_with(why), "{}", stopped.detail);
        assert_eq!(script.done(), ["open File", "close File"]);
    }
    // To look at the whole window takes the longest, and the menu can close
    // meanwhile.
    let script = Script {
        in_look: |script| script.close_all(&script.bar),
        ..Script::new()
    };
    let stopped = stopped(&script, &["File", "Save"]);
    assert_eq!(stopped.code, ErrorCode::Timeout);
    assert_eq!(script.done(), ["open File"]);
}

/// The same element answers with another name after the wait, as one of a
/// classic menu does when another item takes its place there.
#[test]
fn an_item_that_was_replaced_while_it_was_shown_is_not_pressed() {
    type Then = fn(&mut Vec<Element>);
    let held = |then: Then| Script {
        in_hold: Some(|script| script.pause(Duration::from_millis(1200))),
        then,
        ..Script::new()
    };
    // Nothing changed: it is shown once and pressed.
    let script = held(|_| {});
    let pressed = run(&script, &["File", "Save"]).unwrap();
    assert_eq!(pressed.item.r, "e13");
    assert_eq!(script.done(), ["open File", "show Save", "press Save"]);

    let changed = "\"File\" changed while it was being read, so nothing was pressed; try again;";
    let changes: [(Then, &str); 4] = [
        // Another item fits the name now, but not as well.
        (|items| items[2].name = "Close".into(), changed),
        (
            |items| {
                items[2].name = "Close".into();
                items.remove(3);
            },
            "\"File\" shows no \"Save\";",
        ),
        // One was put in before it.
        (
            |items| {
                items[3].name = "Save".into();
                items[2].name = "First".into();
            },
            changed,
        ),
        // It has the id with which the system closes a window.
        (|items| items[2].aid = "61536".into(), changed),
    ];
    for (then, why) in changes {
        let script = held(then);
        let stopped = stopped(&script, &["File", "Save"]);
        assert!(stopped.detail.starts_with(why), "{}", stopped.detail);
        assert_eq!(script.done(), ["open File", "show Save", "close File"]);
    }
}

#[test]
fn whether_an_item_closes_the_window_is_asked_again_after_it_was_shown() {
    let script = Script {
        in_hold: Some(|script| script.shortcut.set("Alt+F4")),
        ..Script::new()
    };
    let why = stopped(&script, &["File", "Save"]);
    assert_eq!(
        (why.effect, why.code),
        (Effect::Refused, ErrorCode::Refused)
    );
    assert!(
        why.detail.contains("going by its shortcut"),
        "{}",
        why.detail
    );
    // One that closes it is refused before it is shown.
    let script = Script {
        in_hold: Some(|_| {}),
        ..Script::new()
    };
    let why = stopped(&script, &["File", "Exit"]);
    assert_eq!(why.code, ErrorCode::Refused);
    assert_eq!(script.done(), ["open File", "close File"]);
}

/// The bounds are asked about the item that was found, by its own name: the
/// path can name it by a part of that.
#[test]
fn an_item_that_the_bounds_forbid_is_neither_shown_nor_pressed() {
    for name in ["Save As...", "save a", "As"] {
        let script = Script {
            in_hold: Some(|_| {}),
            forbidden: &["Save As..."],
            ..Script::new()
        };
        let why = stopped(&script, &["File", name]);
        assert_eq!(
            (why.effect, why.code),
            (Effect::Refused, ErrorCode::Refused),
            "{name}"
        );
        assert_eq!(
            why.detail, "it may not be pressed; what was opened is closed again",
            "{name}"
        );
        assert_eq!(script.done(), ["open File", "close File"], "{name}");
    }
    // Another item of the same menu is pressed.
    let script = Script {
        forbidden: &["Save As..."],
        ..Script::new()
    };
    assert_eq!(run(&script, &["File", "Save"]).unwrap().item.r, "e13");
}

/// What changed while the item was shown is not what the press did.
#[test]
fn the_look_before_the_press_comes_after_the_item_was_shown() {
    let script = Script {
        in_hold: Some(|script| script.entry("e2").shows_at.set(Some(Duration::ZERO))),
        ..Script::new()
    };
    let pressed = run(&script, &["File", "Save"]).unwrap();
    let seen = pressed.before.elements.unwrap();
    assert!(seen.iter().any(|e| e.name == "Edit"), "{seen:?}");
}

#[test]
fn a_window_without_a_menu_bar_is_said_soon() {
    let script = Script {
        bar: Vec::new(),
        ..Script::new()
    };
    let why = stopped(&script, &["File", "New"]);
    assert_eq!(
        (why.effect, why.code),
        (Effect::Failed, ErrorCode::NotFound)
    );
    assert_eq!(why.detail, "the window shows no menu bar");
    assert!(script.clock.get() < Duration::from_millis(600));
    // One that was not read to its end can have a menu bar further on.
    let script = Script {
        bar: Vec::new(),
        cut: true,
        ..Script::new()
    };
    let why = stopped(&script, &["File", "New"]);
    assert_eq!(why.code, ErrorCode::NotFound);
    assert_eq!(
        why.detail,
        "no menu bar was found, and not all of the window could be read"
    );
}

#[test]
fn a_path_has_1_to_5_names() {
    let script = Script::new();
    for names in [&[][..], &["a", "b", "c", "d", "e", "f"], &["File", " "]] {
        let why = stopped(&script, names);
        assert_eq!(
            (why.effect, why.code),
            (Effect::Refused, ErrorCode::Invalid)
        );
    }
    assert!(script.done().is_empty());
    assert!(check_path(&path(&["a", "b", "c", "d", "e"])).is_ok());
}

#[test]
fn a_long_list_is_cut_and_says_how_much_is_missing() {
    let items: Vec<Rc<Entry>> = (0..200)
        .map(|i| {
            entry(
                &format!("e9{i}"),
                &format!("Item number {i}\n\"x\""),
                vec![],
            )
        })
        .collect();
    let script = Script {
        bar: vec![entry("e1", "File", items)],
        ..Script::new()
    };
    let why = stopped(&script, &["File", "Export"]);
    assert!(why.detail.chars().count() < 750, "{}", why.detail.len());
    assert!(!why.detail.contains('\n'));
    let shown = why.detail.matches("Item number").count();
    assert!(
        why.detail.contains(&format!(" and {} more;", 200 - shown)),
        "{}",
        why.detail
    );
}

#[test]
fn a_menu_step_is_logged_with_its_path() {
    let clip = |name: &str| format!("<{name}>");
    assert_eq!(
        echo("0x10", &path(&["File", "Save As..."]), clip),
        "menu 0x10 <File> > <Save As...>"
    );
}

// ------------------------------------------------- menus in a window's tree

/// A window with a title bar menu, a menu bar with an open menu below its
/// item, and a password field.
fn tree() -> Vec<Element> {
    let mut hidden = element("e8", "menuitem", "Hidden", 4);
    hidden.offscreen = true;
    let mut closed = element("e10", "menuitem", "Copy", 4);
    closed.offscreen = true;
    let mut secret = element("e11", "edit", "Password", 1);
    secret.password = true;
    secret.value = Some("hunter2".into());
    vec![
        element("e1", "window", "Notes", 0),
        element("e2", "titlebar", "", 1),
        element("e3", "menubar", "System", 2),
        element("e4", "menuitem", "System", 3),
        element("e5", "menubar", "Application", 1),
        element("e6", "menuitem", "File", 2),
        element("e7", "menu", "File", 3),
        element("e71", "menuitem", "Save", 4),
        element("e72", "menuitem", "Inner", 5),
        hidden,
        element("e9", "menuitem", "Edit", 2),
        element("e91", "menu", "Edit", 3),
        closed,
        element("e12", "menuitem", "Go", 2),
        secret,
    ]
}

fn refs(items: &[Element]) -> Vec<&str> {
    items.iter().map(|e| e.r.as_str()).collect()
}

/// The items of the menu bar of a window with these elements.
fn own_bar(elements: &[Element]) -> Vec<Element> {
    bar_items(elements, false).unwrap().expect("a menu bar")
}

#[test]
fn the_menu_bars_items_are_found_without_the_title_bars_own_menu() {
    assert_eq!(refs(&own_bar(&tree())), ["e6", "e9", "e12"]);
    assert!(bar_items(&[], true).unwrap().is_none());
    // One the program hides is no item of the bar a person sees.
    let mut tree = tree();
    tree.iter_mut().find(|e| e.r == "e9").unwrap().offscreen = true;
    assert_eq!(refs(&own_bar(&tree)), ["e6", "e12"]);
}

#[test]
fn a_menu_bar_that_is_not_drawn_counts_only_when_there_is_no_other() {
    let mut twin = vec![
        element("e20", "menubar", "", 1),
        element("e21", "menuitem", "File", 2),
        element("e22", "menuitem", "Edit", 2),
    ];
    twin[0].rect = Rect::new(0, 20, 800, 0);
    let both: Vec<Element> = tree().into_iter().chain(twin.clone()).collect();
    assert_eq!(refs(&own_bar(&both)), ["e6", "e9", "e12"]);
    assert_eq!(refs(&own_bar(&twin)), ["e21", "e22"]);
}

#[test]
fn a_menu_bar_in_a_web_page_is_not_the_windows() {
    let page = [
        element("e20", "document", "Invoice", 1),
        element("e21", "group", "", 2),
        element("e22", "menubar", "", 3),
        element("e23", "menuitem", "File", 4),
    ];
    // Where the window has its own, that of the page plays no part.
    let both: Vec<Element> = tree().into_iter().chain(page.clone()).collect();
    assert_eq!(refs(&own_bar(&both)), ["e6", "e9", "e12"]);
    // Where it has none, the error says what there is.
    let why = bar_items(&page, true).unwrap_err();
    assert_eq!(why.code, ErrorCode::NotFound);
    assert!(why.message.contains("the one of the page in it"), "{why}");
    let none = bar_items(&page[..2], true).unwrap();
    assert!(none.is_none());
}

#[test]
fn a_menu_in_the_window_itself_can_stand_for_a_missing_bar() {
    let mut tree = [
        element("e1", "window", "Notes", 0),
        element("e2", "titlebar", "", 1),
        element("e3", "menu", "System", 2),
        element("e4", "menuitem", "System", 3),
        element("e5", "menu", "", 1),
        element("e6", "menuitem", "File", 2),
        element("e7", "menu", "", 3),
        element("e8", "menuitem", "New", 4),
        element("e9", "menuitem", "Edit", 2),
        element("e10", "document", "Page", 1),
        element("e11", "menu", "", 2),
        element("e12", "menuitem", "Shop", 3),
        element("e13", "menuitem", "Help", 3),
    ]
    .to_vec();
    let items = |tree: &[Element]| {
        bar_items(tree, true)
            .unwrap()
            .map(|own| refs(&own).join(" "))
    };
    let put = |tree: &mut Vec<Element>, r: &str, rect: Rect| {
        tree.iter_mut().find(|e| e.r == r).unwrap().rect = rect;
    };
    put(&mut tree, "e5", Rect::new(0, 30, 800, 22));
    put(&mut tree, "e6", Rect::new(0, 30, 40, 22));
    put(&mut tree, "e9", Rect::new(40, 31, 40, 20));
    assert_eq!(items(&tree).unwrap(), "e6 e9");
    assert!(bar_items(&tree, false).unwrap().is_none());
    // In a narrow window the bar has more than one row.
    tree.insert(9, element("e91", "menuitem", "Help", 2));
    put(&mut tree, "e91", Rect::new(0, 52, 40, 22));
    assert_eq!(items(&tree).unwrap(), "e6 e9 e91");
    // A real menu bar comes first.
    tree.push(element("e14", "menubar", "", 1));
    tree.push(element("e15", "menuitem", "Go", 2));
    assert_eq!(items(&tree).unwrap(), "e15");
}

#[test]
fn a_menu_the_person_opened_does_not_stand_for_a_missing_bar() {
    let menu = |r: &str, rect: Rect| Element {
        rect,
        ..element(r, "menu", "", 1)
    };
    let item = |r: &str, rect: Rect| Element {
        rect,
        ..element(r, "menuitem", r, 2)
    };
    let found = |tree: &[Element]| {
        bar_items(tree, true)
            .unwrap()
            .map(|own| refs(&own).join(" "))
    };
    // Its items lie one below the other, and can touch.
    let opened = [
        menu("e1", Rect::new(200, 200, 120, 60)),
        item("e2", Rect::new(202, 200, 116, 22)),
        item("e3", Rect::new(202, 220, 116, 22)),
        item("e4", Rect::new(202, 240, 116, 22)),
    ];
    assert_eq!(found(&opened), None);
    // One item takes up all of the width there, and little of it in a bar.
    assert_eq!(found(&opened[..2]), None);
    let bar = [
        menu("e5", Rect::new(0, 30, 800, 22)),
        item("e6", Rect::new(0, 30, 40, 22)),
    ];
    assert_eq!(found(&bar).unwrap(), "e6");
    // Beside such a bar it plays no part either.
    let both = [&opened[..], &bar[..]].concat();
    assert_eq!(found(&both).unwrap(), "e6");
    // One without a place is nothing a person sees as a bar.
    let unplaced = [
        menu("e7", Rect::default()),
        item("e8", Rect::default()),
        item("e9", Rect::default()),
    ];
    assert_eq!(found(&unplaced), None);
}

#[test]
fn an_item_in_a_group_that_follows_another_item_is_an_item_too() {
    let tree = vec![
        element("e1", "menuitem", "Size", 2),
        element("e2", "menu", "Size", 3),
        element("e3", "menuitem", "Smaller", 4),
        element("e4", "menuitem", "Larger", 4),
        element("e5", "text", "Larger", 5),
        element("e6", "group", "", 4),
        element("e7", "menuitem", "X-Small", 5),
        element("e8", "menuitem", "Larger", 5),
        element("e9", "menuitem", "Even larger", 6),
        element("e10", "menuitem", "Reset", 4),
    ];
    assert_eq!(
        refs(&shown_items(&tree, "e1").unwrap()),
        ["e3", "e4", "e7", "e8", "e10"]
    );
}

#[test]
fn only_a_menu_that_shows_has_items() {
    let tree = tree();
    assert_eq!(refs(&shown_items(&tree, "e6").unwrap()), ["e71"]);
    assert!(shown_items(&tree, "e9").is_none(), "it is closed");
    assert!(shown_items(&tree, "e12").is_none(), "it has none");
    assert!(shown_items(&tree, "e99").is_none());
    assert!(has_menu_below(&tree, "e9"));
    assert!(!has_menu_below(&tree, "e12"));
}

#[test]
fn a_password_field_inside_a_menu_is_no_item_of_it() {
    let mut tree = tree();
    let mut pin = element("e73", "edit", "PIN", 4);
    pin.password = true;
    pin.value = Some("hunter2".into());
    tree.insert(9, pin);
    assert_eq!(refs(&shown_items(&tree, "e6").unwrap()), ["e71"]);
    assert_eq!(refs(&own_bar(&tree)), ["e6", "e9", "e12"]);
}

// -------------------------------------------------------- what came of it

fn view(elements: Vec<Element>) -> View {
    View {
        elements: Some(elements),
        partial: false,
        windows: Some(vec![window("notes", "Notes")]),
    }
}

/// Said when nothing that a program can read has changed.
const NOTHING: &str = "the program tells of no change";

fn pressed(r: &str) -> Pressed {
    let item = tree().into_iter().find(|e| e.r == r).unwrap();
    Pressed {
        asked: item.name.clone(),
        item,
        before: View::default(),
        still_running: false,
        error: None,
        left_open: "",
    }
}

/// What a press comes to when nothing changed while the menus were opened.
fn came(pressed: &Pressed, before: &View, after: &View) -> (Effect, String) {
    came_since(pressed, before, before, after)
}

/// The same with a look before the first menu and one before the press.
fn came_since(pressed: &Pressed, closed: &View, before: &View, after: &View) -> (Effect, String) {
    let pressed = Pressed {
        before: before.clone(),
        ..pressed.clone()
    };
    let on_screen = || Ok(after.windows.clone().unwrap_or_default());
    verdict(
        &window("notes", "Notes"),
        &pressed,
        closed,
        after,
        on_screen,
    )
}

#[test]
fn menus_that_open_and_close_are_no_effect() {
    let before = view(tree());
    let mut closed = tree();
    closed.retain(|e| e.r != "e71" && e.r != "e7");
    for e in &mut closed {
        e.focused = e.r == "e9";
        if e.r == "e10" {
            e.offscreen = false;
        }
    }
    let (effect, detail) = came(&pressed("e71"), &before, &view(closed));
    assert_eq!((effect, detail.as_str()), (Effect::NoChange, NOTHING));
}

#[test]
fn a_change_in_the_window_confirms_the_press() {
    type Edit = dyn Fn(&mut Vec<Element>);
    let before = view(tree());
    let changed = |change: &Edit| {
        let mut elements = tree();
        change(&mut elements);
        came(&pressed("e71"), &before, &view(elements)).0
    };
    let changes: [&Edit; 4] = [
        &|e| e.push(element("e50", "text", "Saved", 1)),
        &|e| e[1].name = "Another".into(),
        &|e| e[1].enabled = false,
        &|e| e[1].states.push("checked".into()),
    ];
    for change in changes {
        assert_eq!(changed(change), Effect::Confirmed);
    }
    // One that went is a change too.
    assert_eq!(changed(&|e| e.truncate(14)), Effect::Confirmed);
    // The text of a password field is not looked at, even if a backend
    // left it in.
    assert_eq!(
        changed(&|e| e.last_mut().unwrap().value = Some("other".into())),
        Effect::NoChange
    );
}

#[test]
fn a_menu_bar_that_goes_is_an_effect_of_the_press() {
    // Gone from the tree with all that is in it, or no longer shown.
    let gone: fn(&mut Vec<Element>) = |all| {
        all.drain(4..14);
    };
    let hidden: fn(&mut Vec<Element>) = |all| all[4].offscreen = true;
    let mut item = pressed("e71");
    for change in [gone, hidden] {
        let with = |mark: Option<&str>, change: fn(&mut Vec<Element>)| {
            let mut all = tree();
            all[7].states.extend(mark.map(str::to_string));
            change(&mut all);
            view(all)
        };
        // The item can have a mark, and that can stay as it was.
        for mark in [None, Some("checked")] {
            item.item.states = mark.map(str::to_string).into_iter().collect();
            let said = came(&item, &with(mark, |_| {}), &with(mark, change));
            let says = "the menu bar of the window is gone";
            assert_eq!(said, (Effect::Confirmed, says.to_string()));
            let back = came(&item, &with(mark, change), &with(mark, |_| {}));
            assert_eq!(back.0, Effect::Confirmed);
        }
        // One that shows only while a menu is open goes with the menu.
        item.item.states.clear();
        let after = with(None, change);
        let said = came_since(&item, &after, &view(tree()), &after);
        assert_eq!(said, (Effect::NoChange, NOTHING.to_string()));
        // A look that did not reach it does not say that it is gone.
        let cut = View {
            partial: true,
            ..after
        };
        assert_eq!(came(&item, &view(tree()), &cut).0, Effect::Unverified);
    }
}

#[test]
fn the_window_list_tells_what_a_press_did_to_the_program() {
    let before = view(tree());
    let after = |windows: Vec<WindowInfo>| {
        let view = View {
            windows: Some(windows),
            ..view(tree())
        };
        came(&pressed("e71"), &before, &view)
    };
    let own = window("notes", "Notes");
    let other = |pid: u32| WindowInfo {
        id: 0x20,
        pid,
        focused: false,
        ..window("other", "Other")
    };
    let second = WindowInfo {
        app: "notes".into(),
        ..other(7)
    };
    assert_eq!(after(vec![own.clone(), second]).0, Effect::Confirmed);
    assert!(
        after(vec![])
            .1
            .starts_with("the window is gone: it was closed or hidden"),
        "{}",
        after(vec![]).1
    );
    let renamed = WindowInfo {
        title: "*Notes".into(),
        ..own.clone()
    };
    assert_eq!(after(vec![renamed]).0, Effect::Confirmed);
    let larger = WindowInfo {
        rect: Rect::new(0, 0, 1920, 1080),
        ..own.clone()
    };
    assert_eq!(after(vec![larger]).0, Effect::Confirmed);
    // Another program's window proves nothing about this one, also when one
    // process shows the windows of both, as Windows does for packaged apps.
    for pid in [8, 7] {
        let (effect, detail) = after(vec![own.clone(), other(pid)]);
        assert_eq!(effect, Effect::Unverified, "{detail}");
    }
    let behind = WindowInfo {
        focused: false,
        ..own
    };
    assert_eq!(after(vec![behind]).0, Effect::Unverified);
}

#[test]
fn only_what_the_press_changed_counts() {
    let with = |status: &str, clock: &str| {
        let mut elements = tree();
        elements.push(element("e60", "text", status, 1));
        elements.push(element("e61", "text", clock, 1));
        view(elements)
    };
    let item = pressed("e71");
    let closed = with("Ready", "12:01");
    // An open menu shows a hint in the status bar, and it is a minute later.
    let before = with("Saves the page", "12:02");
    let same = came_since(&item, &closed, &before, &with("Ready", "12:02"));
    assert_eq!(same, (Effect::NoChange, NOTHING.to_string()));
    let saved = came_since(&item, &closed, &before, &with("Saved", "12:02"));
    assert_eq!(saved.0, Effect::Confirmed);
    // A window of the program that came with the menu, and one that went
    // while it was open.
    let windows = |ids: &[u64]| {
        let list = ids.iter().map(|id| WindowInfo {
            id: *id,
            focused: *id == 0x10,
            ..window("notes", "Notes")
        });
        View {
            windows: Some(list.collect()),
            ..view(tree())
        }
    };
    let (closed, before) = (windows(&[0x10, 0x20]), windows(&[0x10, 0x30]));
    for (after, effect) in [
        (windows(&[0x10, 0x30]), Effect::NoChange),
        (windows(&[0x10]), Effect::NoChange),
        (windows(&[0x10, 0x30, 0x40]), Effect::Confirmed),
    ] {
        assert_eq!(came_since(&item, &closed, &before, &after).0, effect);
    }
    let closed = windows(&[0x10, 0x20]);
    let went = came_since(&item, &closed, &closed, &windows(&[0x10]));
    assert_eq!(went.1, "a window of the same program closed");
    // Another one was in front all the time.
    let front = |id: u64| {
        let list = [0x10, 0x20, 0x30].map(|other| WindowInfo {
            id: other,
            focused: other == id,
            ..window("notes", "Notes")
        });
        View {
            windows: Some(list.to_vec()),
            ..view(tree())
        }
    };
    for (after, effect) in [
        (front(0x20), Effect::NoChange),
        (front(0x10), Effect::Unverified),
    ] {
        let came = came_since(&item, &front(0x20), &front(0x20), &after);
        assert_eq!(came.0, effect, "{}", came.1);
    }
    // It came to the front while the menus were opened, or with the press.
    let meanwhile = came_since(&item, &front(0x10), &front(0x20), &front(0x20));
    assert_eq!(meanwhile, (Effect::NoChange, NOTHING.to_string()));
    let pressed = came_since(&item, &front(0x10), &front(0x10), &front(0x20));
    assert_eq!(pressed.0, Effect::Confirmed, "{}", pressed.1);
    // The window was put somewhere else before the press, not by it.
    let moved = View {
        windows: Some(vec![WindowInfo {
            rect: Rect::new(50, 50, 800, 600),
            title: "*Notes".into(),
            ..window("notes", "Notes")
        }]),
        ..view(tree())
    };
    let since = came_since(&item, &view(tree()), &moved, &moved);
    assert_eq!(since, (Effect::NoChange, NOTHING.to_string()));
}

#[test]
fn a_clock_or_a_counter_is_no_effect_of_the_press() {
    let with = |title: &str, name: &str, value: &str| {
        let mut elements = tree();
        elements.push(element("e60", "text", name, 1));
        let mut size = element("e61", "edit", "Size", 1);
        size.value = Some(value.to_string());
        elements.push(size);
        let mut view = view(elements);
        view.windows.as_mut().unwrap()[0].title = title.to_string();
        view
    };
    let item = pressed("e71");
    let came =
        |closed: &View, before: &View, after: &View| came_since(&item, closed, before, after);
    let ticks = [
        with("Timer 0:09", "12:04:59", "9.5 MB"),
        with("Timer 0:10", "12:05:00", "10 MB"),
        with("Timer 0:11", "12:05:01", "10.5 MB"),
    ];
    let (effect, detail) = came(&ticks[0], &ticks[1], &ticks[2]);
    assert_eq!(effect, Effect::Unverified, "{detail}");
    assert!(detail.starts_with("only a number changed"), "{detail}");
    // More than its numbers is another, and the rest counts beside it.
    for after in [
        with("Timer 0:11 done", "12:05:01", "10.5 MB"),
        with("Timer 0:11", "12:05:01 late", "10.5 MB"),
        with("Timer 0:11", "12:05:01", "10.5 GB"),
    ] {
        assert_eq!(came(&ticks[0], &ticks[1], &after).0, Effect::Confirmed);
    }
    let mut greyed = ticks[2].clone();
    let elements = greyed.elements.as_mut().unwrap();
    elements.last_mut().unwrap().enabled = false;
    assert_eq!(came(&ticks[0], &ticks[1], &greyed).0, Effect::Confirmed);
    // The title alone, and a field that comes to have a value.
    let titles = ["Timer 0:09", "Timer 0:10", "Timer 0:11"].map(|title| with(title, "", ""));
    let (effect, detail) = came(&titles[0], &titles[1], &titles[2]);
    assert_eq!(effect, Effect::Unverified, "{detail}");
    let mut bare = titles[0].clone();
    let elements = bare.elements.as_mut().unwrap();
    elements.last_mut().unwrap().value = None;
    assert_eq!(came(&bare, &bare, &titles[0]).0, Effect::Confirmed);
    // One that stood still between the looks before the press can tick all
    // the same, and one can be out of sight while a menu is open.
    let mut hidden = ticks[1].clone();
    hidden.elements.as_mut().unwrap().truncate(tree().len());
    for before in [&ticks[0], &hidden] {
        let (effect, detail) = came(&ticks[0], before, &ticks[2]);
        assert_eq!(effect, Effect::Unverified, "{detail}");
    }
    // A number can get a separator when it grows, and it can have a sign.
    for names in [
        ["998 files", "999 files", "1,000 files"],
        ["998 mots", "999 mots", "1\u{202f}000 mots"],
        ["998 mots", "999 mots", "1\u{a0}000 mots"],
        ["998 files", "999 files", "1 000 files"],
        ["998 Dateien", "999 Dateien", "1'000 Dateien"],
        ["-2 \u{b0}C", "-1 \u{b0}C", "0 \u{b0}C"],
        ["\u{2212}2 \u{b0}C", "\u{2212}1 \u{b0}C", "0 \u{b0}C"],
        ["+0.2%", "+0.1%", "-0.1%"],
        // One can begin to count while the menus are opened.
        ["Ready", "3 files", "4 files"],
    ] {
        let looks = names.map(|name| with("Copy", name, ""));
        let (effect, detail) = came(&looks[0], &looks[1], &looks[2]);
        assert_eq!(effect, Effect::Unverified, "{names:?}: {detail}");
    }
    let titles = ["Page", "(1) Page", "(2) Page"].map(|title| with(title, "", ""));
    let (effect, detail) = came(&titles[0], &titles[1], &titles[2]);
    assert_eq!(effect, Effect::Unverified, "{detail}");
    let other = came(&titles[0], &titles[1], &with("(2) Other page", "", ""));
    assert_eq!(other.0, Effect::Confirmed);
    // A spinner turns too, in the title and in the window's own name.
    let turned = |title: &str| {
        let mut view = with(title, "12:05:00", "10 MB");
        view.elements.as_mut().unwrap()[0].name = title.to_string();
        view
    };
    let turns = ["\u{280b} build", "\u{2819} build", "\u{2839} build"].map(turned);
    for before in [&turns[0], &turns[1]] {
        assert_eq!(came(&turns[0], before, &turns[2]).0, Effect::Unverified);
    }
    let done = came(&turns[0], &turns[1], &turned("build done"));
    assert_eq!(done.0, Effect::Confirmed);
}

/// A program can draw a part of its window anew, and each element in it is
/// another one then.
#[test]
fn what_is_built_anew_as_it_was_is_no_effect_of_the_press() {
    let rows = |first_ref: usize, names: &[&str]| {
        let mut all = tree();
        for (i, name) in names.iter().enumerate() {
            all.push(element(&format!("e{}", first_ref + i), "listitem", name, 1));
        }
        view(all)
    };
    let item = pressed("e71");
    let three = ["Row", "Row", "Last"];
    let (first, then) = (rows(100, &three), rows(100, &three));
    let same = came_since(&item, &first, &then, &rows(200, &three));
    assert_eq!(same, (Effect::NoChange, NOTHING.to_string()));
    for other in [
        &["Row", "Last"][..],
        &["Row", "Row", "Row", "Last"],
        &["Row", "Row", "Lost"],
        &[],
    ] {
        let (effect, detail) = came_since(&item, &first, &then, &rows(200, other));
        assert_eq!(effect, Effect::Confirmed, "{other:?}: {detail}");
    }
    // A button in place of a row that has its name.
    let mut button = rows(200, &three);
    let elements = button.elements.as_mut().unwrap();
    elements.last_mut().unwrap().role = "button".into();
    let said = came_since(&item, &first, &then, &button);
    assert_eq!(said.0, Effect::Confirmed);

    // A clock in a web page is a new element each time it goes on.
    let clock = |r: usize, time: &str| rows(r, &[time]);
    let (first, then) = (clock(100, "12:01:05"), clock(200, "12:01:06"));
    let said = came_since(&item, &first, &then, &clock(300, "12:01:07"));
    assert_eq!(said.0, Effect::Unverified, "{said:?}");
    assert!(said.1.starts_with("only a number changed"), "{said:?}");
    // Also when it stood still between the looks before the press.
    let said = came_since(&item, &first, &first, &clock(300, "12:01:06"));
    assert_eq!(said.0, Effect::Unverified, "{said:?}");
    // A second one beside it is new.
    let two = rows(300, &["12:01:07", "12:01:07"]);
    let said = came_since(&item, &first, &then, &two);
    assert_eq!(said.0, Effect::Confirmed, "{said:?}");
    let said = came_since(&item, &first, &then, &clock(300, "Saved at 12:01"));
    assert_eq!(said.0, Effect::Confirmed, "{said:?}");

    // What counts is each look before the press, also when nothing keeps
    // its ref from one to the next.
    for (looks, effect) in [
        (
            [&["Ready"][..], &["3 files"], &["4 files"]],
            Effect::Unverified,
        ),
        ([&[], &["3 files"], &["4 files"]], Effect::Unverified),
        (
            [&["Connecting"], &["Connected"], &["Connected"]],
            Effect::NoChange,
        ),
        ([&[], &["Connected"], &["Connected"]], Effect::NoChange),
        // Out of sight while the menu was open.
        ([&["Ready"], &[], &["Ready"]], Effect::NoChange),
        ([&three, &three, &three], Effect::NoChange),
        ([&three, &three, &["Row", "Last"]], Effect::Confirmed),
        ([&three, &three, &[]], Effect::Confirmed),
        ([&three, &three, &["Row", "Row", "Lost"]], Effect::Confirmed),
    ] {
        let [first, then, now] = [(100, looks[0]), (200, looks[1]), (300, looks[2])]
            .map(|(first_ref, names)| rows(first_ref, names));
        let said = came_since(&item, &first, &then, &now);
        assert_eq!(said.0, effect, "{looks:?}: {said:?}");
    }
}

/// Names in quotes are taken apart again, for the refs before them.
#[test]
fn a_name_is_shown_on_one_line_and_without_quotes_of_its_own() {
    assert_eq!(shown("Open \"a\nb\""), "\"Open  a b\"");
    assert_eq!(shown("a\u{2028}b\u{2029}c\td"), "\"a b c d\"");
}

#[test]
fn a_look_that_can_lack_elements_proves_nothing_by_those_that_are_missing() {
    let whole = view(tree());
    let cut = |elements: usize| {
        let mut view = view(tree());
        view.elements.as_mut().unwrap().truncate(elements);
        view.partial = true;
        view
    };
    let item = pressed("e71");
    for (closed, before, after) in [
        (cut(12), cut(12), whole.clone()),
        (whole.clone(), whole.clone(), cut(12)),
        (cut(12), cut(10), cut(14)),
    ] {
        let (effect, detail) = came_since(&item, &closed, &before, &after);
        assert_eq!(effect, Effect::Unverified, "{detail}");
        assert!(detail.contains("in what could be read"), "{detail}");
    }
    // It can have been so at first, or before the press already.
    let mut other = whole.clone();
    other.elements.as_mut().unwrap().last_mut().unwrap().name = "Other".into();
    for (closed, before) in [(cut(12), other.clone()), (other, cut(12))] {
        let (effect, detail) = came_since(&item, &closed, &before, &whole);
        assert_eq!(effect, Effect::Unverified, "{detail}");
    }
    // An element can lack only its text or its state.
    let field = |value: Option<&str>, name: &str, states: &[&str], partial: bool| {
        let mut elements = tree();
        let mut field = element("e60", "edit", name, 1);
        field.value = value.map(str::to_string);
        field.states = states.iter().map(|s| s.to_string()).collect();
        elements.push(field);
        View {
            partial,
            ..view(elements)
        }
    };
    let whole = field(Some("a"), "Name", &["checked"], false);
    for (value, name, states) in [
        (None, "Name", &["checked"][..]),
        (Some("a"), "", &["checked"]),
        (Some("a"), "Name", &[]),
        (None, "", &[]),
    ] {
        let lacking = |partial: bool| came(&item, &whole, &field(value, name, states, partial));
        let (effect, detail) = lacking(true);
        assert_eq!(effect, Effect::Unverified, "{name:?} {value:?}: {detail}");
        assert!(detail.contains("in what could be read"), "{detail}");
        assert_eq!(lacking(false).0, Effect::Confirmed, "{name:?} {value:?}");
        // The program says it after the press, and was too late before it.
        let later = |partial: bool| came(&item, &field(value, name, states, partial), &whole);
        let (effect, detail) = later(true);
        assert_eq!(effect, Effect::Unverified, "{name:?} {value:?}: {detail}");
        assert!(detail.contains("in what could be read"), "{detail}");
        assert_eq!(later(false).0, Effect::Confirmed, "{name:?} {value:?}");
    }
    // Each look can lack something else, and be like only one of the others.
    let checked = &["checked"][..];
    let unnamed = field(Some("a"), "", checked, true);
    let empty = field(None, "Name", checked, true);
    let other = field(Some("b"), "Name", checked, true);
    let counted = field(None, "Name 2", checked, true);
    for (closed, before, after) in [
        (&unnamed, &unnamed, &empty),
        (&empty, &unnamed, &whole),
        (&unnamed, &other, &whole),
        (&other, &unnamed, &whole),
        (&unnamed, &other, &empty),
        (&field(Some("a"), "Name 1", checked, true), &other, &counted),
    ] {
        let (effect, detail) = came_since(&item, closed, before, after);
        assert_eq!(effect, Effect::Unverified, "{detail}");
    }
    for other in [
        field(Some(""), "Name", &["checked"], true),
        field(Some("b"), "Name", &["checked"], true),
        field(None, "Other", &["checked"], true),
        field(None, "Name", &["unchecked"], true),
    ] {
        assert_eq!(came(&item, &whole, &other).0, Effect::Confirmed);
    }
    // What each look holds can still show the change.
    let mut renamed = cut(12);
    renamed.elements.as_mut().unwrap()[0].name = "Another".into();
    assert_eq!(came(&item, &cut(14), &renamed).0, Effect::Confirmed);
}

#[test]
fn the_reply_names_the_item_that_was_pressed_when_it_has_another_name() {
    let named = |name: &str, asked: &str| {
        let mut item = pressed("e71");
        item.item.name = name.into();
        item.asked = asked.into();
        came(&item, &view(tree()), &view(tree())).1
    };
    // Without its ref: that leads nowhere once the menu is closed.
    assert_eq!(
        named("Save As...", "save"),
        format!("pressed \"Save As...\"; {NOTHING}")
    );
    for (name, asked) in [("Save As...", "Save as"), ("E&xit\tAlt+F4", "Exit")] {
        assert_eq!(named(name, asked), NOTHING, "{name}");
    }
    let mut item = pressed("e71");
    item.asked = "Sa".into();
    let changed = came(&item, &view(tree()), &view(Vec::new()));
    assert_eq!(changed.1, "pressed \"Save\"; the window has changed");
}

#[test]
fn an_item_that_hides_the_last_window_of_its_program_says_so() {
    let after = |list: &[WindowInfo]| {
        let view = View {
            windows: Some(list.to_vec()),
            ..view(tree())
        };
        came(&pressed("e71"), &self::view(tree()), &view)
    };
    let own = WindowInfo {
        minimized: true,
        ..window("notes", "Notes")
    };
    let second = WindowInfo {
        id: 0x20,
        minimized: false,
        ..own.clone()
    };
    let (effect, detail) = after(std::slice::from_ref(&own));
    assert_eq!(effect, Effect::Confirmed);
    assert_eq!(
        detail,
        "the window is minimized now; this was the last window of notes (process 7) on \
         screen; if this command was started from it, its output is hidden too, and restore \
         0x10 shows it again"
    );
    let (_, detail) = after(&[]);
    assert!(
        detail.starts_with("the window is gone: it was closed or hidden; this was the last")
            && detail.ends_with("its output is hidden too"),
        "{detail}"
    );
    for list in [vec![own, second.clone()], vec![second]] {
        let (_, detail) = after(&list);
        assert!(!detail.contains("the last window"), "{detail}");
    }
}

#[test]
fn a_check_mark_counts_and_one_that_cannot_be_seen_is_unverified() {
    let with = |state: &str| {
        let mut elements = tree();
        elements[7].states = vec![state.to_string()];
        elements
    };
    let mut item = pressed("e71");
    item.item.states = vec!["unchecked".to_string()];
    let before = view(with("unchecked"));
    let (effect, detail) = came(&item, &before, &view(with("checked")));
    assert_eq!(
        (effect, detail.as_str()),
        (Effect::Confirmed, "the item is checked now")
    );
    // The program may show the new mark only when the menu opens again.
    let same = came(&item, &before, &view(with("unchecked")));
    assert_eq!(same.0, Effect::Unverified);
    assert!(same.1.contains("the mark it had before"), "{}", same.1);
    // Told only while it is there: no state at all is no mark.
    let off = came(&pressed("e71"), &view(tree()), &view(with("checked")));
    assert_eq!(off.1, "the item is checked now");
    item.item.states = vec!["checked".to_string()];
    let off = came(&item, &view(with("checked")), &view(tree()));
    assert_eq!(off.1, "the item is no longer checked");
    let mut gone = tree();
    gone.retain(|e| e.r != "e71");
    assert_eq!(came(&item, &before, &view(gone)).0, Effect::Unverified);
}

/// A program made with Qt 5 gives the number of an object that is gone to the
/// next one it makes. An item that makes its menu anew can have another item
/// under its ref afterwards.
#[test]
fn another_item_under_the_ref_of_the_pressed_one_tells_nothing_of_it() {
    let with = |name: &str, state: Option<&str>| {
        let mut elements = tree();
        let item = elements.iter_mut().find(|e| e.r == "e71").unwrap();
        item.name = name.into();
        item.states = state.map(str::to_string).into_iter().collect();
        elements
    };
    let came = |was: Option<&str>, other: Option<&str>| {
        let before = with("Save", was);
        let mut item = pressed("e71");
        item.item = before.iter().find(|e| e.r == "e71").unwrap().clone();
        came(&item, &view(before), &view(with("Other", other)))
    };
    for other in ["checked", "selected"] {
        let (effect, detail) = came(None, Some(other));
        assert_eq!((effect, detail.as_str()), (Effect::NoChange, NOTHING));
    }
    for other in [Some("unchecked"), None] {
        let (effect, detail) = came(Some("checked"), other);
        assert_eq!(effect, Effect::Unverified, "{detail}");
        assert_eq!(detail, "whether the item is checked now cannot be seen");
    }
    // It was chosen before the press. That another one was not, before the
    // menu was opened, does not make this its effect.
    let first = view(with("Other", None));
    let chosen = with("Save", Some("selected"));
    let mut item = pressed("e71");
    item.item = chosen.iter().find(|e| e.r == "e71").unwrap().clone();
    let chosen = view(chosen);
    let (effect, detail) = came_since(&item, &first, &chosen, &chosen);
    assert_ne!(effect, Effect::Confirmed, "{detail}");
    // The menu of another one is not a menu that the item opened.
    let opened = |name: &str| {
        let mut open = tree();
        let at = open.iter().position(|e| e.r == "e10").unwrap();
        open[at].name = name.into();
        open.insert(at + 1, element("e13", "menuitem", "Back", 5));
        self::came(&pressed("e10"), &view(tree()), &view(open)).1
    };
    let text = opened("Copy");
    assert!(text.starts_with("it opened a menu"), "{text}");
    assert_eq!(opened("Other"), NOTHING);
}

#[test]
fn an_item_that_was_chosen_from_a_group_counts_once_the_menus_are_closed() {
    let mut chosen = tree();
    chosen[7].states = vec!["selected".to_string()];
    let mut item = pressed("e71");
    let (effect, detail) = came(&item, &view(tree()), &view(chosen.clone()));
    assert_eq!(
        (effect, detail.as_str()),
        (Effect::Confirmed, "the item is selected now")
    );
    // It was chosen before as well.
    let same = came(&item, &view(chosen.clone()), &view(chosen.clone()));
    assert_eq!(same.0, Effect::NoChange);
    // Some programs tell of an item only while its menu is open.
    let mut unseen = tree();
    unseen.retain(|e| e.r != "e71");
    let only_after = came(&item, &view(unseen.clone()), &view(chosen.clone()));
    assert_eq!(only_after.1, "the item is selected now");
    item.item.states = vec!["selected".to_string()];
    let lit_or_chosen = came(&item, &view(unseen), &view(chosen.clone()));
    assert_ne!(lit_or_chosen.0, Effect::Confirmed);
    // In a menu that is open still, the item may only be lit up.
    item.item.states = Vec::new();
    item.left_open = "its menu is left open";
    let lit = came(&item, &view(tree()), &view(chosen));
    assert_eq!(lit.0, Effect::NoChange);
}

#[test]
fn an_item_that_could_not_be_pressed_is_said_not_to_be() {
    for (code, effect, says) in [
        (
            ErrorCode::Timeout,
            Effect::Failed,
            "no way; it was not pressed",
        ),
        (ErrorCode::Refused, Effect::Refused, "no way"),
    ] {
        let script = Script {
            no_press: Some(code),
            ..Script::new()
        };
        let why = walk(&script, &path(&["File", "Save"])).unwrap_err();
        assert_eq!((why.effect, why.code), (effect, code));
        assert_eq!(
            why.detail,
            format!("{says}; what was opened is closed again")
        );
        assert_eq!(script.done(), ["open File", "close File"]);
    }
}

#[test]
fn an_item_that_opened_a_menu_without_having_said_so_is_told() {
    let mut open = tree();
    open.insert(14, element("e13", "menuitem", "Back", 3));
    let (effect, detail) = came(&pressed("e12"), &view(tree()), &view(open));
    assert_eq!(effect, Effect::NoChange);
    assert!(
        detail.starts_with("it opened a menu, which is open still"),
        "{detail}"
    );
}

#[test]
fn a_menu_that_is_still_open_is_said_with_the_effect() {
    let mut item = pressed("e71");
    item.left_open = "its menu is left open";
    let same = came(&item, &view(tree()), &view(tree()));
    let said = format!("{NOTHING}; its menu is left open");
    assert_eq!(same, (Effect::NoChange, said));
    let (_, detail) = came(&item, &view(tree()), &View::default());
    assert!(
        detail.ends_with("in this window; its menu is left open"),
        "{detail}"
    );
}

#[test]
fn what_cannot_be_read_is_unverified() {
    let unread = View {
        elements: None,
        ..view(vec![])
    };
    let read = || view(tree());
    for (closed, before, after) in [
        (unread.clone(), read(), read()),
        (read(), unread.clone(), read()),
        (read(), read(), unread.clone()),
        (View::default(), View::default(), View::default()),
    ] {
        let (effect, detail) = came_since(&pressed("e71"), &closed, &before, &after);
        assert_eq!(effect, Effect::Unverified, "{detail}");
    }
    // Whether a window opened or closed cannot be told by a list that is
    // missing, or that did not hold this window before.
    for windows in [None, Some(Vec::new())] {
        let unlisted = View { windows, ..read() };
        for (closed, before) in [(unlisted.clone(), read()), (read(), unlisted.clone())] {
            let (effect, detail) = came_since(&pressed("e71"), &closed, &before, &read());
            assert_eq!(effect, Effect::Unverified, "{detail}");
            assert!(detail.contains("whether another one opened"), "{detail}");
        }
    }
    let unlisted = View {
        windows: None,
        ..read()
    };
    let (effect, _) = came(&pressed("e71"), &read(), &unlisted);
    assert_eq!(effect, Effect::Unverified);
    let busy = Pressed {
        still_running: true,
        ..pressed("e71")
    };
    let (effect, detail) = came(&busy, &view(tree()), &view(tree()));
    assert_eq!(effect, Effect::Unverified);
    assert!(detail.contains("a dialog may be open"), "{detail}");
}

#[test]
fn an_error_in_answer_to_the_press_is_told_and_is_not_called_busy() {
    let script = Script {
        fails: Some("invoke: error 0x80004005"),
        ..Script::new()
    };
    let failed = run(&script, &["File", "Save"]).unwrap();
    assert_eq!(failed.error.as_deref(), Some("invoke: error 0x80004005"));
    assert_eq!(run(&Script::new(), &["File", "Save"]).unwrap().error, None);

    // One with a check mark has a text of its own otherwise, once it is not
    // to be seen any more.
    let mut marked = pressed("e71");
    marked.item.states.push("checked".into());
    let closed: Vec<Element> = tree().into_iter().filter(|e| e.r != "e71").collect();
    for item in [pressed("e71"), marked] {
        let failed = Pressed {
            error: failed.error.clone(),
            ..item
        };
        let (effect, detail) = came(&failed, &view(tree()), &view(closed.clone()));
        assert_eq!(effect, Effect::Unverified);
        assert!(detail.contains("(invoke: error 0x80004005)"), "{detail}");
        assert!(detail.contains("may or may not have run"), "{detail}");
        assert!(!detail.contains("busy"), "{detail}");
    }
    // What was seen to change counts all the same.
    let mut other = tree();
    other.push(element("e60", "text", "Saved", 1));
    let failed = Pressed {
        error: failed.error,
        ..pressed("e71")
    };
    let (effect, _) = came(&failed, &view(tree()), &view(other));
    assert_eq!(effect, Effect::Confirmed);
}
