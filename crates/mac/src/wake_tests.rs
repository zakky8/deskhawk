//! The switch for the full tree of an app: who is asked, what is waited for,
//! and what is taken back at the end.

use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::{
    Desktop, Effect, Error, ErrorCode, Query, Rect, Result, Scope, SeeOptions, Step, WaitUntil,
    WindowSel,
};
use deskhawk_scene::scene::RawNode;

use crate::fake::{node, window, FakeState, FakeSys};
use crate::sys::Handle;
use crate::{MacConfig, MacDesktop};

/// The process of the Notes window that every pretend desktop has.
const NOTES: u32 = 7;

/// How one pretend app takes the switch.
#[derive(Default)]
pub(crate) struct Switch {
    /// Which start of the program this is: another one under the same process
    /// id is another app.
    pub run: u32,
    /// It has quit.
    pub quit: bool,
    /// Off or on. `None`: there is no such switch.
    pub on: Option<bool>,
    /// It does not answer when it is asked this many more times.
    pub silent: usize,
    /// It does not take the switch.
    pub refuses: bool,
    /// It takes the switch and does not say so in time.
    pub slow: bool,
    /// It says that the switch is on once it is. Electron's current source
    /// does not, after a tool turned it on.
    pub tells: bool,
    /// How long it takes from the switch to the full tree.
    pub takes: Duration,
    /// Since when it builds its tree.
    pub since: Option<Instant>,
    /// It misses this many reads while it builds.
    pub busy: usize,
    /// It answered a read while it builds.
    pub read_while_building: bool,
    /// What a window gets once the tree is there.
    pub builds: Vec<(u64, RawNode)>,
}

/// Everything about the switches of a pretend desktop.
#[derive(Default)]
pub(crate) struct Switches {
    pub apps: Vec<(u32, Switch)>,
    /// The apps that were asked how their switch stands.
    pub asked: Vec<u32>,
    /// Every try to turn one.
    pub turned: Vec<(u32, bool)>,
    /// Happens while an app is asked how its switch stands.
    pub when_asked: Option<Box<dyn FnOnce() + Send>>,
    /// Happens while an app is being switched on.
    pub meanwhile: Option<Box<dyn FnOnce() + Send>>,
}

impl Switches {
    fn of(&mut self, pid: u32) -> Option<&mut Switch> {
        let mut apps = self.apps.iter_mut();
        apps.find(|(of, _)| *of == pid).map(|(_, switch)| switch)
    }
}

impl FakeState {
    /// Before a read: what the app did with its tree since the last one.
    pub fn trees_grow(&mut self, pid: u32) -> Result<()> {
        let Some(switch) = self.switches.of(pid) else {
            return Ok(());
        };
        let Some(since) = switch.since else {
            return Ok(());
        };
        if switch.busy > 0 {
            switch.busy -= 1;
            return Err(Error::timeout("the app did not answer"));
        }
        switch.read_while_building = true;
        if since.elapsed() >= switch.takes {
            for (window, node) in std::mem::take(&mut switch.builds) {
                self.trees.get_mut(&window).unwrap().push(node);
            }
        }
        Ok(())
    }
}

/// The pretend answers behind `Sys`.
impl FakeSys {
    pub fn app_now(&self, pid: u32) -> Option<Handle> {
        let mut s = self.lock();
        let run = match s.switches.of(pid) {
            Some(switch) if switch.quit => return None,
            Some(switch) => switch.run,
            None => 0,
        };
        Some(Arc::new((pid, run)))
    }

    pub fn is_same_app(one: &Handle, other: &Handle) -> bool {
        one.downcast_ref::<(u32, u32)>().unwrap() == other.downcast_ref::<(u32, u32)>().unwrap()
    }

    pub fn switch_stands(&self, pid: u32) -> Result<Option<bool>> {
        let mut s = self.lock();
        s.switches.asked.push(pid);
        if let Some(when_asked) = s.switches.when_asked.take() {
            drop(s);
            when_asked();
            s = self.lock();
        }
        let Some(switch) = s.switches.of(pid) else {
            return Ok(None);
        };
        if switch.silent > 0 {
            switch.silent -= 1;
            return Err(Error::timeout("the app did not answer"));
        }
        let is_on = switch.since.is_some_and(|at| at.elapsed() >= switch.takes);
        Ok(if switch.tells && is_on {
            Some(true)
        } else {
            switch.on
        })
    }

    pub fn turn_switch(&self, pid: u32, on: bool) -> Result<bool> {
        let mut s = self.lock();
        s.switches.turned.push((pid, on));
        let meanwhile = s.switches.meanwhile.take();
        let switch = s.switches.of(pid).expect("only an app with a switch");
        if switch.refuses {
            return Err(Error::refused("the element does not support it"));
        }
        switch.since = on.then(Instant::now);
        let slow = switch.slow;
        drop(s);
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
        Ok(slow)
    }
}

fn config() -> MacConfig {
    MacConfig {
        settle_quiet_ms: 20,
        settle_deadline_ms: 150,
        window_poll_ms: 20,
        read_deadline_ms: 500,
        full_tree: true,
        full_tree_delay_ms: 100,
        full_tree_wait_ms: 10_000,
        ..MacConfig::default()
    }
}

/// An app that has the switch, off, and gets one more control with it.
fn electron(window: u64) -> Switch {
    Switch {
        on: Some(false),
        takes: Duration::from_millis(150),
        builds: vec![(window, node(50, 50000, "Deep", 1))],
        ..Switch::default()
    }
}

fn desktop(cfg: MacConfig, apps: Vec<(u32, Switch)>) -> (Arc<FakeSys>, Arc<MacDesktop>) {
    let sys = FakeSys::new();
    sys.lock().switches.apps = apps;
    let desk = MacDesktop::with_sys(cfg, sys.clone()).unwrap();
    (sys, desk)
}

fn names(desk: &MacDesktop) -> Vec<String> {
    let all = SeeOptions {
        scope: Scope::All,
        max: 0,
        offscreen: true,
    };
    let seen = desk.see(&WindowSel::Focused, &all);
    let elements = seen.unwrap().elements;
    elements.into_iter().map(|e| e.name).collect()
}

fn has_deep(desk: &MacDesktop) -> bool {
    names(desk).iter().any(|name| name == "Deep")
}

fn turned(sys: &FakeSys) -> Vec<(u32, bool)> {
    sys.lock().switches.turned.clone()
}

fn end(desk: &MacDesktop) {
    desk.end_input(Duration::from_secs(1));
}

/// A second app, 8, with a window behind that of Notes.
fn add_mail(sys: &FakeSys, id: u64) {
    let mut s = sys.lock();
    let mail = window(id, 8, "Mail", Rect::new(20, 20, 300, 300), false);
    s.trees.insert(id, vec![node(100, 50032, "Mail", 0)]);
    s.windows.push(mail);
}

#[test]
fn the_first_look_switches_the_app_on_once_and_shows_the_full_tree() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let started = Instant::now();
    assert!(has_deep(&desk), "the look waits for the tree");
    assert!(started.elapsed() < Duration::from_secs(5), "and no longer");
    assert_eq!(turned(&sys), [(NOTES, true)]);
    std::thread::sleep(Duration::from_millis(150));
    assert!(has_deep(&desk));
    assert_eq!(turned(&sys), [(NOTES, true)], "once for each running app");
}

#[test]
fn only_the_app_that_is_read_is_asked() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1)), (8, electron(2))]);
    add_mail(&sys, 2);
    names(&desk);
    assert!(sys.lock().switches.asked.iter().all(|pid| *pid == NOTES));
    assert_eq!(turned(&sys), [(NOTES, true)]);
}

#[test]
fn a_look_as_it_is_asks_no_app() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let seen = desk.see_as_it_is(&WindowSel::Focused, &SeeOptions::default());
    assert!(!seen.unwrap().elements.is_empty());
    assert!(sys.lock().switches.asked.is_empty());
    assert_eq!(turned(&sys), []);
    // The next look at the window itself asks it.
    assert!(has_deep(&desk));
    assert_eq!(turned(&sys), [(NOTES, true)]);
}

#[test]
fn an_app_without_the_switch_is_left_alone() {
    let (sys, desk) = desktop(config(), Vec::new());
    let started = Instant::now();
    assert!(!names(&desk).is_empty());
    std::thread::sleep(Duration::from_millis(150));
    names(&desk);
    assert!(started.elapsed() < Duration::from_secs(5), "no wait");
    assert_eq!(sys.lock().switches.asked, [NOTES], "asked once");
    end(&desk);
    assert!(turned(&sys).is_empty());
}

#[test]
fn what_somebody_else_switched_on_stays_on() {
    let on = Switch {
        on: Some(true),
        ..Switch::default()
    };
    let (sys, desk) = desktop(config(), vec![(NOTES, on)]);
    names(&desk);
    end(&desk);
    assert!(turned(&sys).is_empty());
}

#[test]
fn a_switch_that_is_refused_leaves_no_error_and_no_trace() {
    let refuses = Switch {
        refuses: true,
        ..electron(1)
    };
    let (sys, desk) = desktop(config(), vec![(NOTES, refuses)]);
    let started = Instant::now();
    assert!(!names(&desk).is_empty());
    assert!(started.elapsed() < Duration::from_secs(5), "no wait");
    end(&desk);
    assert_eq!(turned(&sys), [(NOTES, true)], "nothing to take back");
}

#[test]
fn an_app_that_did_not_answer_is_asked_again_at_the_next_read() {
    let silent = Switch {
        silent: 1,
        ..electron(1)
    };
    let (sys, desk) = desktop(config(), vec![(NOTES, silent)]);
    assert!(!has_deep(&desk));
    assert!(turned(&sys).is_empty());
    assert!(has_deep(&desk));
    assert_eq!(turned(&sys), [(NOTES, true)]);
}

#[test]
fn a_switch_that_may_have_been_taken_is_taken_back() {
    let slow = Switch {
        slow: true,
        ..electron(1)
    };
    let (sys, desk) = desktop(config(), vec![(NOTES, slow)]);
    assert!(has_deep(&desk));
    end(&desk);
    assert_eq!(turned(&sys), [(NOTES, true), (NOTES, false)]);
}

#[test]
fn the_end_switches_back_once_and_no_app_on_after_that() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1)), (8, electron(2))]);
    names(&desk);
    end(&desk);
    assert_eq!(turned(&sys), [(NOTES, true), (NOTES, false)]);
    add_mail(&sys, 2);
    desk.see(&WindowSel::Id(2), &SeeOptions::default()).unwrap();
    names(&desk);
    drop(desk);
    assert_eq!(turned(&sys), [(NOTES, true), (NOTES, false)]);
}

#[test]
fn dropping_the_desktop_switches_back_too() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    names(&desk);
    drop(desk);
    assert_eq!(turned(&sys), [(NOTES, true), (NOTES, false)]);
}

#[test]
fn an_app_that_quit_is_not_switched_back_nor_one_that_got_its_process_id() {
    for restarted in [false, true] {
        let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
        names(&desk);
        let next = Switch {
            run: 1,
            quit: !restarted,
            ..electron(1)
        };
        sys.lock().switches.apps = vec![(NOTES, next)];
        end(&desk);
        assert_eq!(turned(&sys), [(NOTES, true)], "restarted: {restarted}");
    }
}

#[test]
fn an_app_that_was_started_again_is_asked_again() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    names(&desk);
    let next = Switch {
        run: 1,
        ..electron(1)
    };
    sys.lock().switches.apps = vec![(NOTES, next)];
    names(&desk);
    assert_eq!(turned(&sys), [(NOTES, true), (NOTES, true)]);
}

#[test]
fn a_late_no_answer_does_not_forget_the_app_that_was_started_meanwhile() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let (other, reader) = (Arc::clone(&sys), Arc::clone(&desk));
    sys.lock().switches.when_asked = Some(Box::new(move || {
        // The app is started again under the same process id, and another
        // reader switches the new one on. Then the first answer fails.
        other.lock().switches.apps[0].1.run = 1;
        names(&reader);
        other.lock().switches.apps[0].1.silent = 1;
    }));
    names(&desk);
    assert_eq!(turned(&sys), [(NOTES, true)]);
    end(&desk);
    assert_eq!(turned(&sys), [(NOTES, true), (NOTES, false)]);
}

#[test]
fn an_app_switched_while_the_engine_ends_is_switched_back() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let ending = Arc::clone(&desk);
    sys.lock().switches.meanwhile = Some(Box::new(move || end(&ending)));
    names(&desk);
    assert_eq!(turned(&sys), [(NOTES, true), (NOTES, false)]);
}

#[test]
fn an_app_asked_while_the_engine_ends_is_not_switched_on() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let ending = Arc::clone(&desk);
    sys.lock().switches.when_asked = Some(Box::new(move || end(&ending)));
    names(&desk);
    assert!(turned(&sys).is_empty());
}

#[test]
fn a_panic_while_an_app_is_asked_does_not_hold_up_the_end() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    sys.lock().switches.when_asked = Some(Box::new(|| panic!("while it is asked")));
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| names(&desk)));
    assert!(read.is_err());
    let started = Instant::now();
    end(&desk);
    // Nobody is asking any more, so there is nothing to wait for.
    assert!(started.elapsed() < Duration::from_millis(1_500));
}

#[test]
fn by_default_no_app_is_asked() {
    let (sys, desk) = desktop(MacConfig::default(), vec![(NOTES, electron(1))]);
    assert!(!has_deep(&desk));
    assert!(sys.lock().switches.asked.is_empty());
    end(&desk);
    assert!(turned(&sys).is_empty());
}

#[test]
fn a_panic_while_one_is_switched_back_stops_neither_the_end_nor_the_others() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1)), (8, electron(2))]);
    add_mail(&sys, 2);
    names(&desk);
    desk.see(&WindowSel::Id(2), &SeeOptions::default()).unwrap();
    // Whichever app is asked first: its call panics. Its switch may stay on.
    sys.lock().switches.meanwhile = Some(Box::new(|| panic!("while it is switched back")));
    end(&desk);
    let mut back = turned(&sys).split_off(2);
    back.sort_unstable();
    assert_eq!(back, [(NOTES, false), (8, false)]);
}

#[test]
fn turned_off_no_app_is_asked_and_status_does_not_name_it() {
    let named = |desk: &MacDesktop| {
        let status = desk.status();
        status.capabilities.iter().any(|c| c == "full_tree")
    };
    let off = MacConfig {
        full_tree: false,
        ..config()
    };
    let (sys, desk) = desktop(off, vec![(NOTES, electron(1))]);
    assert!(!has_deep(&desk));
    assert!(sys.lock().switches.asked.is_empty());
    assert!(!named(&desk));

    let (sys, desk) = desktop(config(), Vec::new());
    assert!(named(&desk));
    // It is a setting, so it does not depend on what the person allowed.
    sys.lock().perms.accessibility = false;
    assert!(named(&desk));
}

#[test]
fn after_a_stop_no_app_is_switched_on() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    desk.stop("enough");
    assert!(!has_deep(&desk));
    assert!(sys.lock().switches.asked.is_empty());
}

#[test]
fn a_tree_that_never_comes_is_waited_for_once_and_not_for_long() {
    let never = Switch {
        takes: Duration::MAX,
        ..electron(1)
    };
    let cfg = MacConfig {
        full_tree_wait_ms: 1500,
        ..config()
    };
    let (_sys, desk) = desktop(cfg, vec![(NOTES, never)]);
    let started = Instant::now();
    assert!(!has_deep(&desk));
    let first = started.elapsed();
    assert!(first >= Duration::from_millis(1490), "{first:?}");
    assert!(first < Duration::from_secs(8), "{first:?}");
    let started = Instant::now();
    names(&desk);
    let second = started.elapsed();
    assert!(second < Duration::from_millis(1490), "{second:?}");
}

#[test]
fn find_over_all_windows_has_the_full_tree_of_every_app() {
    let mut mail = electron(2);
    // Two windows of one app: the wait for the first is enough for both.
    mail.builds.push((3, node(51, 50000, "Deep", 1)));
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1)), (8, mail)]);
    add_mail(&sys, 2);
    add_mail(&sys, 3);
    let query = Query {
        window: WindowSel::All,
        text: "Deep".into(),
        role: None,
    };
    let hits = desk.find(&query, 10).unwrap();
    let mut windows: Vec<u64> = hits.iter().map(|hit| hit.window.id).collect();
    windows.sort_unstable();
    assert_eq!(windows, [1, 2, 3]);
    let mut on = turned(&sys);
    on.sort_unstable();
    assert_eq!(on, [(NOTES, true), (8, true)]);
}

#[test]
fn an_app_that_says_it_is_ready_is_not_given_the_whole_delay() {
    let tells = Switch {
        tells: true,
        ..electron(1)
    };
    let cfg = MacConfig {
        full_tree_delay_ms: 9_000,
        ..config()
    };
    let (_sys, desk) = desktop(cfg, vec![(NOTES, tells)]);
    let started = Instant::now();
    assert!(has_deep(&desk));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn an_app_too_busy_to_answer_while_it_builds_is_no_error() {
    let busy = Switch {
        busy: 2,
        ..electron(1)
    };
    let (_sys, desk) = desktop(config(), vec![(NOTES, busy)]);
    assert!(has_deep(&desk));

    // One that stays busy is shown as it was before.
    let busy = Switch {
        busy: usize::MAX,
        ..electron(1)
    };
    let cfg = MacConfig {
        full_tree_wait_ms: 300,
        ..config()
    };
    let (_sys, desk) = desktop(cfg, vec![(NOTES, busy)]);
    let seen = names(&desk);
    assert!(seen.iter().any(|name| name == "Add"), "{seen:?}");
}

fn deep(present: bool) -> WaitUntil {
    WaitUntil::Element {
        query: Query {
            window: WindowSel::Focused,
            text: "Deep".into(),
            role: None,
        },
        present,
    }
}

#[test]
fn wait_switches_the_app_on_and_finds_what_is_in_the_full_tree() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let text = WaitUntil::Text {
        contains: "Deep".into(),
        window: WindowSel::Focused,
    };
    assert!(desk.wait(0, &text, 9_000).unwrap().met);
    assert_eq!(turned(&sys), [(NOTES, true)]);
    assert!(desk.wait(0, &deep(true), 9_000).unwrap().met);
}

#[test]
fn a_control_is_not_called_gone_before_the_full_tree_is_there() {
    let (_sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let gone = desk.wait(0, &deep(false), 400).unwrap();
    assert!(!gone.met, "it is there once the tree is");

    // The time of the wait is up first: then nobody knows, and the next
    // reader goes on waiting for the tree.
    let slow = Switch {
        takes: Duration::from_millis(2_000),
        ..electron(1)
    };
    let cfg = MacConfig {
        full_tree_delay_ms: 2_100,
        ..config()
    };
    let (_sys, desk) = desktop(cfg, vec![(NOTES, slow)]);
    let started = Instant::now();
    assert!(!desk.wait(0, &deep(false), 100).unwrap().met);
    assert!(
        started.elapsed() < Duration::from_millis(1_900),
        "in its time"
    );
    assert!(has_deep(&desk));
}

#[test]
fn a_control_is_not_called_gone_while_the_app_is_too_busy_to_answer() {
    let busy = Switch {
        busy: usize::MAX,
        ..electron(1)
    };
    let (_sys, desk) = desktop(config(), vec![(NOTES, busy)]);
    // The first wait switches the app on; the others meet a busy app.
    for _ in 0..3 {
        assert!(!desk.wait(0, &deep(false), 250).unwrap().met);
    }
}

#[test]
fn nor_when_it_stays_busy_for_longer_than_the_tree_is_waited_for() {
    let busy = |from: usize| Switch {
        busy: from,
        ..electron(1)
    };
    let cfg = || MacConfig {
        full_tree_wait_ms: 300,
        ..config()
    };
    let (_sys, desk) = desktop(cfg(), vec![(NOTES, busy(usize::MAX))]);
    assert!(!desk.wait(0, &deep(false), 1_200).unwrap().met);

    // It answers once, still with the few controls, and then no more.
    let (sys, desk) = desktop(cfg(), vec![(NOTES, electron(1))]);
    let slow = Arc::clone(&sys);
    sys.lock().switches.apps[0].1.takes = Duration::MAX;
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while !slow.lock().switches.apps[0].1.read_while_building {
                std::thread::sleep(Duration::from_millis(1));
            }
            slow.lock().switches.apps[0].1.busy = usize::MAX;
        });
        assert!(!desk.wait(0, &deep(false), 1_200).unwrap().met);
    });
}

/// The wait under an app limit is made of these searches.
#[test]
fn find_in_one_window_does_not_say_none_while_nobody_knows() {
    let find = |desk: &MacDesktop, text: &str| {
        let query = Query {
            window: WindowSel::Focused,
            text: text.into(),
            role: None,
        };
        desk.find(&query, 1)
    };
    let cfg = || MacConfig {
        full_tree_wait_ms: 300,
        ..config()
    };
    let busy = Switch {
        busy: usize::MAX,
        ..electron(1)
    };
    let (_sys, desk) = desktop(cfg(), vec![(NOTES, busy)]);
    let e = find(&desk, "Deep").unwrap_err();
    assert_eq!(e.code, ErrorCode::Timeout, "{e:?}");

    // What was there before is an answer.
    let busy = Switch {
        busy: usize::MAX,
        ..electron(1)
    };
    let (_sys, desk) = desktop(cfg(), vec![(NOTES, busy)]);
    assert_eq!(find(&desk, "Add").unwrap().len(), 1);

    // So is none in an app that answers and never gets more controls.
    let never = Switch {
        takes: Duration::MAX,
        ..electron(1)
    };
    let (_sys, desk) = desktop(cfg(), vec![(NOTES, never)]);
    assert!(find(&desk, "Deep").unwrap().is_empty());
}

#[test]
fn a_stop_while_the_tree_builds_does_not_leave_later_waits_unsure() {
    let never = Switch {
        takes: Duration::MAX,
        ..electron(1)
    };
    let cfg = MacConfig {
        full_tree_wait_ms: 400,
        ..config()
    };
    let (_sys, desk) = desktop(cfg, vec![(NOTES, never)]);
    desk.wait(0, &deep(false), 50).unwrap();
    desk.stop("enough");
    std::thread::sleep(Duration::from_millis(400));
    assert!(desk.wait(0, &deep(false), 5_000).unwrap().met);
}

#[test]
fn an_app_that_hangs_at_the_end_keeps_no_other_one_waiting() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1)), (8, electron(2))]);
    add_mail(&sys, 2);
    names(&desk);
    desk.see(&WindowSel::Id(2), &SeeOptions::default()).unwrap();
    // Whichever app is asked first answers only once the other was asked too.
    let other = Arc::clone(&sys);
    let (tell, told) = std::sync::mpsc::channel();
    sys.lock().switches.meanwhile = Some(Box::new(move || {
        let started = Instant::now();
        while turned(&other).len() < 4 && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        tell.send(turned(&other).len()).unwrap();
    }));
    end(&desk);
    assert_eq!(
        told.recv_timeout(Duration::from_secs(20)).unwrap(),
        4,
        "both were asked at the same time"
    );
    let mut back = turned(&sys).split_off(2);
    back.sort_unstable();
    assert_eq!(back, [(NOTES, false), (8, false)]);
}

#[test]
fn a_tree_that_came_after_a_short_wait_is_not_waited_for_again() {
    let (_sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    desk.wait(0, &deep(false), 20).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    assert!(has_deep(&desk));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn waiting_for_any_change_switches_no_app_on() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let key = Step::Key {
        chord: "enter".into(),
    };
    desk.act(&[key], true);
    desk.wait(0, &WaitUntil::Quiet { ms: 200 }, 1_000).unwrap();
    assert!(sys.lock().switches.asked.is_empty());
}

#[test]
fn the_end_waits_for_an_app_that_is_being_switched_on() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let (tell, told) = std::sync::mpsc::channel();
    sys.lock().switches.meanwhile = Some(Box::new(move || {
        tell.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(150));
    }));
    std::thread::scope(|scope| {
        scope.spawn(|| names(&desk));
        told.recv_timeout(Duration::from_secs(20)).unwrap();
        end(&desk);
        // The program could be gone right here.
        assert_eq!(turned(&sys), [(NOTES, true), (NOTES, false)]);
    });
}

#[test]
fn a_step_alone_does_not_switch_the_app_on() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let key = Step::Key {
        chord: "enter".into(),
    };
    let done = desk.act(&[key], true).remove(0);
    assert_ne!(done.effect, Effect::Refused, "{}", done.detail);
    assert!(sys.lock().switches.asked.is_empty());
}

/// An app that nobody switched on and that answers no read.
fn silent_app() -> Switch {
    Switch {
        since: Some(Instant::now()),
        busy: usize::MAX,
        takes: Duration::MAX,
        ..Switch::default()
    }
}

fn search_all(desk: &MacDesktop, text: &str) -> deskhawk_core::Found {
    let query = Query {
        window: WindowSel::All,
        text: text.into(),
        role: None,
    };
    desk.search(&query, 10).unwrap()
}

#[test]
fn nothing_is_called_gone_or_searched_while_its_app_does_not_answer() {
    for full_tree in [false, true] {
        let cfg = MacConfig {
            full_tree,
            ..config()
        };
        let (sys, desk) = desktop(cfg, vec![(NOTES, silent_app())]);
        add_mail(&sys, 2);
        let gone = |window: &WindowSel| WaitUntil::Element {
            query: Query {
                window: window.clone(),
                text: "no such control".into(),
                role: None,
            },
            present: false,
        };
        let windows = [WindowSel::Id(1), WindowSel::All];
        let step = |window| Step::WaitFor {
            until: gone(window),
            timeout_ms: 120,
        };
        for window in &windows {
            assert!(!desk.wait(0, &gone(window), 120).unwrap().met, "{window:?}");
            let result = desk.act(&[step(window)], true).remove(0);
            assert_eq!(result.error, Some(ErrorCode::Timeout), "{result:?}");
        }
        // The other app answers.
        assert!(desk.wait(0, &gone(&WindowSel::Id(2)), 120).unwrap().met);
        let found = search_all(&desk, "no such control");
        assert!(found.hits.is_empty());
        let unread: Vec<_> = found
            .unread
            .iter()
            .map(|u| (u.window.id, u.why.code))
            .collect();
        assert_eq!(unread, [(1, ErrorCode::Timeout)]);

        sys.lock().switches.apps[0].1.busy = 0;
        for window in &windows {
            assert!(
                desk.wait(0, &gone(window), 2_000).unwrap().met,
                "{window:?}"
            );
        }
        assert!(search_all(&desk, "no such control").unread.is_empty());
    }
}

#[test]
fn a_window_that_was_not_read_whole_is_not_called_searched() {
    let (sys, desk) = desktop(config(), vec![]);
    sys.lock().desk.keeps_fields = true;
    assert!(!desk.wait(0, &deep(false), 120).unwrap().met);
    let found = search_all(&desk, "Deep");
    assert_eq!(found.unread.len(), 1, "{found:?}");
    assert_eq!(found.unread[0].why.code, ErrorCode::Timeout);
}

#[test]
fn a_second_reader_waits_while_another_one_switches_the_app_on() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    let (tell, told) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    sys.lock().switches.when_asked = Some(Box::new(move || {
        tell.send(()).unwrap();
        let _ = wait.recv_timeout(Duration::from_secs(20));
    }));
    std::thread::scope(|scope| {
        let first = scope.spawn(|| names(&desk));
        told.recv_timeout(Duration::from_secs(20)).unwrap();
        // The first reader is still asking: what is there is not all there is.
        assert!(!desk.wait(0, &deep(false), 150).unwrap().met);
        let second = scope.spawn(|| search_all(&desk, "Deep"));
        std::thread::sleep(Duration::from_millis(100));
        go.send(()).unwrap();
        assert_eq!(second.join().unwrap().hits.len(), 1);
        first.join().unwrap();
    });
    assert_eq!(turned(&sys), [(NOTES, true)]);
}

#[test]
fn a_panic_while_an_app_is_asked_leaves_no_later_reader_waiting() {
    let (sys, desk) = desktop(config(), vec![(NOTES, electron(1))]);
    sys.lock().switches.when_asked = Some(Box::new(|| panic!("while it is asked")));
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| names(&desk)));
    assert!(asked.is_err());
    let started = Instant::now();
    names(&desk);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_part_that_goes_away_during_a_read_does_not_mean_that_the_window_closed() {
    let (sys, desk) = desktop(config(), vec![]);
    sys.lock().desk.goes_stale = true;
    assert!(!desk.wait(0, &deep(false), 120).unwrap().met);
    let found = search_all(&desk, "Deep");
    assert_eq!(found.unread.len(), 1, "{found:?}");
    assert_eq!(found.unread[0].why.code, ErrorCode::Os);

    // It has closed.
    sys.lock().windows.clear();
    assert!(desk.wait(0, &deep(false), 2_000).unwrap().met);
    assert!(search_all(&desk, "Deep").unread.is_empty());
}
