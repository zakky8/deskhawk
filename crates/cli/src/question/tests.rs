use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;

use super::*;

const YES: Event = Event::Button(Button::Yes);
const NO: Event = Event::Button(Button::No);
const TAB: Event = Event::Key(Key::Tab);
const PRESS: Event = Event::Key(Key::Press);
const ESCAPE: Event = Event::Key(Key::Escape);
const OTHER: Event = Event::Key(Key::Other);

/// The answer after these events, each with its time.
fn answer(events: &[(u64, Event)]) -> Option<bool> {
    let mut question = Question::new(Some(30_000));
    events.iter().find_map(|(at, e)| question.happens(*at, *e))
}

#[test]
fn no_letter_is_more_than_another_key() {
    for code in 0..=0xFF {
        let key = match code {
            0x09 => Key::Tab,
            0x0D | 0x20 => Key::Press,
            0x1B => Key::Escape,
            _ => Key::Other,
        };
        assert_eq!(key_of(code, false), key, "{code:#x}");
    }
    assert_eq!(key_of(0x73, true), Key::Escape);
    // However long it waits, on No and on Yes.
    assert_eq!(answer(&[(5_000, OTHER), (9_000, OTHER)]), None);
    assert_eq!(answer(&[(5_000, TAB), (9_000, OTHER)]), None);
}

#[test]
fn the_keyboard_says_yes_with_a_pause_before_each_key() {
    assert_eq!(answer(&[(1_000, TAB), (2_000, PRESS)]), Some(true));
    // A pause that is too short, at each of the two places.
    assert_eq!(answer(&[(999, TAB), (5_000, PRESS)]), Some(false));
    assert_eq!(answer(&[(1_000, TAB), (1_999, PRESS)]), Some(false));
    // After a key that did nothing the pause begins again.
    assert_eq!(
        answer(&[(900, TAB), (1_500, TAB), (4_000, PRESS)]),
        Some(false)
    );
    assert_eq!(
        answer(&[(900, OTHER), (1_900, TAB), (2_900, PRESS)]),
        Some(true)
    );
}

#[test]
fn enter_space_escape_and_closing_say_no() {
    for at in [0, 50, 1_500, 20_000] {
        for event in [PRESS, ESCAPE, NO, Event::Closed, Event::TimeUp] {
            assert_eq!(answer(&[(at, event)]), Some(false), "{at} {event:?}");
            if event != PRESS {
                let on_yes = [(1_000, TAB), (at + 1_000, event)];
                assert_eq!(answer(&on_yes), Some(false), "{at} {event:?}");
            }
        }
    }
}

/// The box puts the keyboard where the question says.
#[test]
fn the_keyboard_is_on_yes_only_after_a_tab_that_counts() {
    let mut question = Question::new(None);
    assert_eq!(question.on(), Button::No);
    for (at, event, on) in [
        (500, TAB, Button::No),
        (1_500, TAB, Button::Yes),
        (1_600, OTHER, Button::No),
        (2_600, TAB, Button::Yes),
        (2_700, TAB, Button::No),
        (3_700, TAB, Button::Yes),
        (3_800, Event::Front, Button::No),
    ] {
        assert_eq!(question.happens(at, event), None);
        assert_eq!(question.on(), on, "{at} {event:?}");
    }
}

#[test]
fn another_key_goes_back_to_no() {
    assert_eq!(
        answer(&[(1_000, TAB), (3_000, OTHER), (6_000, PRESS)]),
        Some(false)
    );
    assert_eq!(
        answer(&[(1_000, TAB), (3_000, TAB), (6_000, PRESS)]),
        Some(false)
    );
}

/// Every order of the keys that typing has, as long as no pause between them
/// is a second. Before them the person can have been still for any time.
#[test]
fn typing_never_says_yes() {
    let keys = [TAB, PRESS, ESCAPE, OTHER];
    for start in [0, 300, 999, 1_000, 5_000, 29_000] {
        for gap in [0, 30, 120, 400, 999] {
            for order in 0..4_u32.pow(7) {
                let typed: Vec<_> = (0..7)
                    .map(|n| {
                        let key = keys[(order / 4_u32.pow(n) % 4) as usize];
                        (start + gap * u64::from(n), key)
                    })
                    .collect();
                assert_ne!(answer(&typed), Some(true), "{typed:?}");
            }
        }
    }
}

#[test]
fn a_click_on_yes_needs_a_pause_too() {
    let mut question = Question::new(None);
    assert!(!question.click(999));
    // Clicking on and on never gets through.
    assert!((1..20).all(|n| !question.click(999 + n * 900)));
    assert!(question.click(999 + 19 * 900 + 1_000));
    // Nor does a click in the middle of typing.
    question.happens(30_000, OTHER);
    assert!(!question.click(30_500));
}

#[test]
fn a_screen_reader_can_press_yes_but_not_at_once() {
    assert_eq!(answer(&[(999, YES)]), None);
    assert_eq!(answer(&[(999, YES), (1_000, YES)]), Some(true));
    // It can also put the keyboard on Yes, which counts like Tab.
    let on_yes = (3_000, Event::Focus(Button::Yes));
    assert_eq!(answer(&[on_yes, (3_999, PRESS)]), Some(false));
    assert_eq!(answer(&[on_yes, (4_000, PRESS)]), Some(true));
}

#[test]
fn a_box_that_comes_to_the_front_starts_again() {
    let front = |at| (at, Event::Front);
    assert_eq!(
        answer(&[front(5_000), (5_999, TAB), (9_000, PRESS)]),
        Some(false)
    );
    assert_eq!(
        answer(&[(2_000, TAB), front(5_000), (9_000, PRESS)]),
        Some(false)
    );
}

#[test]
fn after_its_time_the_box_gives_no_yes() {
    let keys = [(28_000, TAB), (30_000, PRESS)];
    assert_eq!(answer(&keys), Some(false));
    assert_eq!(answer(&[(30_000, YES)]), Some(false));
    let mut open_ended = Question::new(None);
    assert_eq!(open_ended.happens(90_000_000, YES), Some(true));
}

/// Two keys that were handled late are as far apart as they were made, and
/// times never run back.
#[test]
fn a_key_from_before_makes_no_pause() {
    assert_eq!(since(1_000, 3_500), 2_500);
    assert_eq!(since(1_000, 400), 0);
    assert_eq!(since(u32::MAX - 99, 900), 1_000);
    assert_eq!(
        answer(&[(5_000, OTHER), (4_500, OTHER), (5_600, TAB), (7_000, PRESS)]),
        Some(false)
    );
}

#[test]
fn the_whole_question_fits_or_is_not_asked() {
    // Text of so many pixels when it is laid out in one line.
    let text = |long: i32| move |width: i32| (long / width + 1) * 20;
    for (dpi, room) in [
        (96, (1920, 1040)),
        (192, (3840, 2080)),
        (96, (800, 560)),
        (120, (1366, 728)),
    ] {
        for long in [100, 5_000, 12_000] {
            let Some(at) = layout(dpi, room, &text(long)) else {
                assert_ne!(room, (1920, 1040), "{long}");
                continue;
            };
            assert!(at.size.0 < room.0 && at.size.1 < room.1, "{at:?}");
            assert!(at.text[3] >= text(long)(at.text[2]), "{at:?}");
            // Nothing covers anything else, and all is inside.
            assert!(at.icon[0] + at.icon[2] < at.text[0]);
            assert!(at.text[1] + at.text[3] < at.yes[1]);
            assert!(at.yes[0] >= 0 && at.yes[0] + at.yes[2] < at.no[0]);
            assert!(at.no[0] + at.no[2] < at.size.0);
            assert!(at.no[1] + at.no[3] < at.size.1);
        }
    }
    // The longest question about the limit, 30 lines at a width of 700 (see
    // `limit.rs`), and the 3 lines on how to answer, on the two screens it
    // must fit, with their taskbars. A line is 15 pixels at 100% and 25 at
    // 150%.
    let lines = |width: i32, full: i32| if width >= full { 33 } else { 60 };
    assert!(layout(96, (1366, 720), &|w| lines(w, 700) * 15).is_some());
    assert!(layout(144, (1920, 1008), &|w| lines(w, 1050) * 25).is_some());
    // Never wider than most of the screen: the text needs a width of 540 to
    // be low enough, and the box around it is 76 wider.
    let wide = |width| if width >= 540 { 100 } else { 5_000 };
    assert!(layout(96, (690, 900), &wide).is_some());
    assert_eq!(layout(96, (670, 900), &wide), None);
    assert_eq!(layout(96, (1920, 1040), &|_| 2_000), None);
    assert_eq!(layout(96, (1920, 1040), &|_| i32::MAX / 2), None);
}

/// Boxes that take this long each and get these answers.
fn twice(wait: Option<u64>, boxes: &[(u64, bool)]) -> (bool, Vec<Option<Duration>>) {
    let time = Cell::new(7_000);
    let left = RefCell::new(Vec::new());
    let yes = yes_twice(
        "the question",
        wait.map(Duration::from_millis),
        &|| Duration::from_millis(time.get()),
        &|text, time_left| {
            let mut left = left.borrow_mut();
            // The person is told of the pause in both boxes.
            assert!(text.contains("the question"));
            let says = if left.is_empty() {
                "Wait a second before you say Yes: a Yes given sooner counts as No."
            } else {
                "Please wait a second and say it once more"
            };
            assert!(text.contains(says), "{text}");
            let (took, yes) = boxes[left.len()];
            left.push(time_left);
            time.set(time.get() + took);
            Ok(yes)
        },
    );
    let yes = yes.expect("the boxes were shown");
    (yes, left.into_inner())
}

#[test]
fn where_keys_cannot_be_seen_only_two_slow_yes_count() {
    assert!(twice(None, &[(1_000, true), (1_000, true)]).0);
    for (boxes, opened) in [
        (&[(5_000, false)][..], 1),
        (&[(999, true)], 1),
        (&[(5_000, true), (999, true)], 2),
        (&[(5_000, true), (5_000, false)], 2),
    ] {
        let (yes, left) = twice(None, boxes);
        assert!(!yes, "{boxes:?}");
        assert_eq!(left.len(), opened, "{boxes:?}");
    }
    // The time is for both boxes together.
    let (yes, left) = twice(Some(30_000), &[(10_000, true), (2_000, true)]);
    assert!(yes);
    let seconds = |n| Some(Duration::from_secs(n));
    assert_eq!(left, [seconds(30), seconds(20)]);
    let (yes, left) = twice(Some(30_000), &[(30_000, true)]);
    assert!(!yes && left.len() == 1);
}

/// Without a box nobody was asked, and that is no No.
#[test]
fn a_box_that_cannot_be_shown_is_an_error_and_not_a_no() {
    let shown = Cell::new(0);
    for (fails_at, boxes) in [(1, 1), (2, 2)] {
        shown.set(0);
        let clock = || Duration::from_secs(5 * shown.get());
        let answer = yes_twice("q", None, &clock, &|_, _| {
            shown.set(shown.get() + 1);
            if shown.get() == fails_at {
                return Err("no desktop".into());
            }
            Ok(true)
        });
        assert_eq!(answer, Err("no desktop".into()));
        assert_eq!(shown.get(), boxes);
    }
}

#[test]
fn a_program_that_could_show_no_box_is_told_from_a_no() {
    for (macos, code, errors, no) in [
        // The No button, and a program that says nothing.
        (
            true,
            Some(1),
            "26:200: execution error: User canceled. (-128)\n",
            true,
        ),
        (true, Some(1), "", true),
        (true, None, "", true),
        (false, Some(1), "", true),
        (false, None, "", true),
        // A warning beside a box is no failure.
        (
            false,
            Some(1),
            "Gtk-WARNING **: Theme parsing error: no such display",
            true,
        ),
        (
            true,
            Some(1),
            "execution error: No user interaction allowed. (-1713)\n",
            false,
        ),
        (true, Some(1), "Ausf\u{fc}hrungsfehler: x (-10810)\n", false),
        (
            false,
            Some(1),
            "\n(zenity:1): Gtk-WARNING **: cannot open display: \n",
            false,
        ),
        (
            false,
            None,
            "qt.qpa.xcb: could not connect to display\n",
            false,
        ),
        (false, Some(255), "", false),
    ] {
        let answer = no_or_no_box(macos, code, errors);
        if no {
            assert_eq!(answer, Ok(false), "{errors}");
        } else {
            let why = answer.unwrap_err();
            assert!(
                why.starts_with("the question could not be shown ("),
                "{why}"
            );
        }
    }
}

fn asked(title: &str, opened: u64, closed: u64, yes: bool) -> Asked {
    Asked {
        title: title.into(),
        opened,
        closed,
        yes,
        open: false,
        ours: false,
    }
}

#[test]
fn after_a_no_the_same_question_waits() {
    // The box was open for 40 seconds: the pause begins when it closed.
    let no = [asked("a", 100_000, 140_000, false)];
    let why = may_ask(&no, "a", 145_500).unwrap_err();
    assert!(why.contains("did not say Yes"), "{why}");
    assert!(why.ends_with("wait 25 seconds"), "{why}");
    assert!(may_ask(&no, "a", 169_999).is_err());
    assert_eq!(may_ask(&no, "a", 170_000), Ok(()));
    // Another question, and one that got a Yes, do not wait.
    assert_eq!(may_ask(&no, "b", 141_000), Ok(()));
    let yes = [asked("a", 100_000, 140_000, true)];
    assert_eq!(may_ask(&yes, "a", 140_000), Ok(()));
}

#[test]
fn only_so_many_questions_are_put_in_a_minute() {
    let mut list: Vec<Asked> = (0..3)
        .map(|n| asked("a", 100_000 + n * 1_000, 100_500 + n * 1_000, true))
        .collect();
    assert_eq!(may_ask(&list, "a", 110_000), Ok(()));
    list.insert(0, asked("b", 103_000, 103_500, true));
    for title in ["a", "b", "c"] {
        let why = may_ask(&list, title, 110_000).unwrap_err();
        assert!(why.contains("4 questions within a minute"), "{why}");
        assert!(why.ends_with("wait 50 seconds"), "{why}");
    }
    assert_eq!(may_ask(&list, "c", 160_000), Ok(()));
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp")
        .join(format!(
            "deskhawk-unit-question-{name}-{}",
            std::process::id()
        ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn every_program_of_the_person_keeps_the_same_pace() {
    let dir = scratch("shared");
    let host = Pace::new(Some(dir.clone()));
    let never = || panic!("a box opened");
    assert_eq!(host.ask("a", || Ok(false)), Ok(false));
    // The next program, which knows only the file, and the first one again.
    let next = Pace::new(Some(dir.clone()));
    assert!(next.ask("a", never).is_err());
    assert!(host.ask("a", never).is_err());
    // A refused question is not one that was asked. Each box is open for a
    // moment, as every real one is: two questions with one title that opened
    // in the same millisecond would count as one.
    let yes = || {
        std::thread::sleep(Duration::from_millis(2));
        Ok(true)
    };
    for _ in 0..3 {
        assert_eq!(next.ask("b", yes), Ok(true));
    }
    let NotAsked::NotNow(why) = host.ask("c", never).unwrap_err() else {
        panic!("a box was tried");
    };
    assert!(why.contains("4 questions"), "{why}");
    // What a program knows holds without the file, or with a broken one.
    fs::write(dir.join(FILE), "broken").unwrap();
    assert!(host.ask("a", never).is_err());
    fs::remove_file(dir.join(FILE)).unwrap();
    assert!(next.ask("a", never).is_err());
    let _ = fs::remove_dir_all(&dir);
}

/// Two programs of the person on one folder, and a clock for both.
struct Two {
    dir: PathBuf,
    one: Pace,
    two: Pace,
    now: Cell<u64>,
}

impl Two {
    fn new(name: &str) -> Self {
        let dir = scratch(name);
        Self {
            one: Pace::new(Some(dir.clone())),
            two: Pace::new(Some(dir.clone())),
            now: Cell::new(1_000_000),
            dir,
        }
    }

    fn later(&self, ms: u64) {
        self.now.set(self.now.get() + ms);
    }

    /// `one` asks "a", and this happens while the box is open.
    fn ask(&self, meanwhile: impl FnOnce(), answer: Result<bool, String>) {
        let asked = self.one.ask_at("a", &|| self.now.get(), || {
            meanwhile();
            answer.clone()
        });
        assert_eq!(asked, answer.map_err(NotAsked::NoBox));
    }

    /// May "a" be asked, says each program and one that has just started?
    fn may_ask(&self) -> Result<(), String> {
        let next = Pace::new(Some(self.dir.clone()));
        let answers =
            [&self.two, &next, &self.one].map(|pace| pace.may_ask_at("a", self.now.get()));
        assert_eq!(answers[0], answers[1]);
        assert_eq!(answers[0], answers[2]);
        answers[0].clone()
    }

    fn waits(&self, seconds: u64) {
        let why = self.may_ask().unwrap_err();
        let end = format!("not asked again yet; wait {seconds} seconds");
        assert!(why.ends_with(&end), "{why}");
    }
}

impl Drop for Two {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The boxes about the limit and about `resume` have no time limit.
#[test]
fn a_no_counts_however_long_the_box_was_open() {
    for open_for in [100, 31_000, 61_000, 3_600_000] {
        let it = Two::new("long");
        it.ask(|| it.later(open_for), Ok(false));
        // The pause begins when the box closed.
        it.later(1_000);
        it.waits(29);
        it.later(29_000);
        assert_eq!(it.may_ask(), Ok(()), "{open_for}");
    }
}

/// A clock that was set back while the box was open loses no No.
#[test]
fn a_no_counts_when_the_clock_was_set_back_meanwhile() {
    let it = Two::new("back");
    it.ask(|| it.now.set(500_000), Ok(false));
    it.waits(30);
}

#[test]
fn a_question_that_is_open_is_not_put_a_second_time() {
    let it = Two::new("open");
    let look = || {
        for _ in 0..4 {
            let why = it.may_ask().unwrap_err();
            assert!(why.contains("open at the PC now"), "{why}");
            let second = it
                .two
                .ask_at("a", &|| it.now.get(), || panic!("a second box"));
            assert_eq!(second, Err(NotAsked::NotNow(why)));
            // Another question may open beside it.
            assert_eq!(it.two.may_ask_at("b", it.now.get()), Ok(()));
            it.later(31_000);
        }
    };
    it.ask(look, Ok(true));
    assert_eq!(it.may_ask(), Ok(()));
}

/// What another program saw of the open box does not outlast its answer.
#[test]
fn a_look_during_the_open_box_does_not_undo_its_answer() {
    let look = |it: &Two| {
        assert!(it.two.may_ask_at("a", it.now.get()).is_err());
        it.later(2_000);
    };
    let it = Two::new("look-no");
    it.ask(
        || {
            look(&it);
            it.later(29_000);
        },
        Ok(false),
    );
    it.waits(30);
    let it = Two::new("look-yes");
    it.ask(|| look(&it), Ok(true));
    // Also not by a look at another question.
    assert_eq!(it.two.may_ask_at("b", it.now.get()), Ok(()));
    assert_eq!(it.may_ask(), Ok(()));
}

/// Nobody saw it, so no pause follows and it is not one of the four.
#[test]
fn a_question_without_a_box_is_not_counted() {
    let it = Two::new("no-box");
    for _ in 0..6 {
        let look = || assert!(it.two.may_ask_at("a", it.now.get()).is_err());
        it.ask(look, Err("no desktop".into()));
        assert_eq!(it.may_ask(), Ok(()));
    }
}

/// The system lets go of a program's lock when it ends. Then its question
/// counts as one without a Yes, from the time it opened.
#[test]
fn a_program_that_died_does_not_keep_its_question_open() {
    let it = Two::new("died");
    fs::create_dir_all(&it.dir).unwrap();
    let open = Asked {
        open: true,
        ..asked("a", it.now.get(), it.now.get(), false)
    };
    let list = json!([open.json()]).to_string();
    let lock = File::create(it.dir.join(OPEN_FILE)).unwrap();
    lock.lock_shared().unwrap();
    fs::write(it.dir.join(FILE), &list).unwrap();
    it.later(70_000);
    let why = it.two.may_ask_at("a", it.now.get()).unwrap_err();
    assert!(why.contains("open at the PC now"), "{why}");
    drop(lock);
    assert_eq!(it.two.may_ask_at("a", it.now.get()), Ok(()));
    // One that died sooner leaves the rest of its 30 seconds.
    let early = Pace::new(Some(it.dir.clone()));
    fs::write(it.dir.join(FILE), &list).unwrap();
    let why = early.may_ask_at("a", 1_010_000).unwrap_err();
    assert!(why.ends_with("wait 20 seconds"), "{why}");
}

/// While another program changes the file, a look waits for it, and what was
/// written meanwhile is not taken for something from the future.
#[test]
fn the_list_is_read_only_when_no_other_program_writes_it() {
    let dir = scratch("lock");
    fs::create_dir_all(&dir).unwrap();
    let mut file = File::create(dir.join(FILE)).unwrap();
    file.lock().unwrap();
    let pace = Pace::new(Some(dir.clone()));
    // The look waits for a second at most. So the writer's time counts from
    // when the look begins, and it is the look that has the thread of its own.
    let (begins, has_begun) = std::sync::mpsc::channel();
    let looking = std::thread::spawn(move || {
        let begun = Instant::now();
        begins.send(()).unwrap();
        (pace.may_ask("a"), begun.elapsed())
    });
    has_begun.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let now = unix_ms();
    let list = json!([asked("a", now, now, false).json()]);
    write_all(&mut file, &list).unwrap();
    drop(file);
    let (looked, took) = looking.join().unwrap();
    assert!(took >= Duration::from_millis(100), "{took:?}");
    assert!(looked.is_err(), "it looked before the other was done");
    let _ = fs::remove_dir_all(&dir);
}

/// A time that no clock of this PC gave keeps the question back for as long
/// as a No does, counted from when it is first read, and no longer.
#[test]
fn a_time_to_come_in_the_file_holds_for_one_pause_only() {
    let start = 1_000_000;
    let times = [
        (start - 10, start + 1),
        (start - 10, u64::MAX),
        (start + 3_600_000, start + 3_600_000),
        (u64::MAX, u64::MAX),
    ];
    for (opened, closed) in times {
        let holds = |titles: &[&str], ms: u64| {
            let it = Two::new("future");
            fs::create_dir_all(&it.dir).unwrap();
            let list = titles
                .iter()
                .map(|title| asked(title, opened, closed, false).json());
            let list = json!(list.collect::<Vec<_>>());
            fs::write(it.dir.join(FILE), list.to_string()).unwrap();
            let why = it.may_ask().unwrap_err();
            let end = format!("wait {} seconds", ms / 1_000);
            assert!(why.ends_with(&end), "{opened} {closed}: {why}");
            it.later(ms);
            assert_eq!(it.may_ask(), Ok(()), "{opened} {closed}");
        };
        holds(&["a"], 30_000);
        // The bound per minute ends too.
        holds(&["b", "c", "d", "e"], 60_000);
    }
    // Nor does the sum overflow.
    let _ = may_ask(&[asked("a", u64::MAX, u64::MAX, false)], "a", start);
}

#[test]
fn a_no_counts_when_the_clock_is_set_back_after_it() {
    for back in [5_000, 900_000] {
        let it = Two::new("back-after");
        it.ask(|| it.later(2_000), Ok(false));
        it.later(1_000);
        it.now.set(it.now.get() - back);
        // The pause begins again, once: each look finds the same end of it.
        it.waits(30);
        it.later(10_000);
        it.waits(20);
        it.later(20_000);
        assert_eq!(it.may_ask(), Ok(()), "{back}");
    }
}

/// The program that asked looks last, and still knows the time from before.
#[test]
fn the_pause_after_a_clock_was_set_back_is_the_same_for_every_program() {
    let it = Two::new("back-known");
    it.ask(|| (), Ok(false));
    it.now.set(it.now.get() - 900_000);
    assert!(it.two.may_ask_at("a", it.now.get()).is_err());
    it.later(10_000);
    it.waits(20);
}

/// The clock was wrong for a moment only.
#[test]
fn a_no_outlasts_a_clock_that_is_set_back_and_put_right() {
    let it = Two::new("back-and-right");
    it.ask(|| (), Ok(false));
    it.later(1_000);
    let right = it.now.get();
    it.now.set(right - 5_000);
    assert!(it.two.may_ask_at("a", it.now.get()).is_err());
    it.now.set(right);
    let next = Pace::new(Some(it.dir.clone()));
    for pace in [&it.two, &next, &it.one] {
        let why = pace.may_ask_at("a", right).unwrap_err();
        assert!(why.contains("not asked again yet"), "{why}");
    }
}

/// Its program still holds the lock, whatever the clock says.
#[test]
fn a_question_that_is_open_stays_the_only_one_when_the_clock_is_set_back() {
    let it = Two::new("back-open");
    let look = || {
        it.now.set(it.now.get() - 5_000);
        let next = Pace::new(Some(it.dir.clone()));
        for pace in [&it.two, &next] {
            let why = pace.may_ask_at("a", it.now.get()).unwrap_err();
            assert!(why.contains("open at the PC now"), "{why}");
        }
    };
    it.ask(look, Ok(false));
    it.waits(30);
}
