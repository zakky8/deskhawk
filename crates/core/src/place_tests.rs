//! The rules of `place.rs`, on desktops that exist only here.

use super::*;
use crate::{ErrorCode, MouseButton, Target, WaitUntil, WindowSel};
use std::cell::{Cell, RefCell};

const MAIN: Rect = Rect {
    x: 0,
    y: 0,
    w: 1920,
    h: 1080,
};

/// The main monitor at 100%, one left of it at 200% that reaches higher, and
/// one to the right at 150%. Listed from right to left, as a system may.
fn three() -> Vec<Display> {
    number_displays([
        (Rect::new(1920, 0, 1600, 900), 1.5, false),
        (MAIN, 1.0, true),
        (Rect::new(-2560, -200, 2560, 1440), 2.0, false),
    ])
}

fn numbers(list: &[Display]) -> Vec<(u32, i32, bool)> {
    list.iter().map(|d| (d.number, d.rect.x, d.main)).collect()
}

/// A window on a desktop that answers as it is told to.
struct Desk {
    displays: RefCell<Vec<Display>>,
    place: Cell<Place>,
    asked: RefCell<Vec<Arrange>>,
    /// The smallest size the window takes.
    smallest: (i32, i32),
    /// The system does nothing it is asked to.
    deaf: Cell<bool>,
    /// Every move ends this far off, as with borders that differ.
    off: Cell<i32>,
    /// The person starts using the mouse once this many looks were passed.
    busy_after: Cell<u32>,
    /// The app limit lets the window go once it was asked this many times.
    outside_after: Cell<u32>,
    /// What happens while the app limit is asked.
    in_question: fn(&Desk),
    /// The window can be read this many times more.
    reads: Cell<u32>,
    /// It is here once it was read this many times more.
    later: Cell<Option<(u32, Place)>>,
    /// The program of the window does not answer.
    hung: Cell<bool>,
    /// The monitors cannot be listed.
    blind: Cell<bool>,
    /// The window leaves room free when it is maximized.
    short: bool,
    /// Where it has to be to count as restored, and whether it gets there.
    back: Option<(Rect, bool)>,
    /// What happens in the moment of a request, the first being number 1.
    meanwhile: fn(&Desk, usize),
    pixels: bool,
}

impl Desk {
    fn new(rect: Rect) -> Self {
        Desk {
            displays: RefCell::new(three()),
            place: Cell::new(Place::new(WindowState::Normal, rect)),
            asked: RefCell::new(Vec::new()),
            smallest: (1, 1),
            deaf: Cell::new(false),
            off: Cell::new(0),
            busy_after: Cell::new(u32::MAX),
            outside_after: Cell::new(u32::MAX),
            in_question: |_| {},
            reads: Cell::new(u32::MAX),
            later: Cell::new(None),
            hung: Cell::new(false),
            blind: Cell::new(false),
            short: false,
            back: None,
            meanwhile: |_, _| {},
            pixels: true,
        }
    }

    fn shown(rect: Rect, state: WindowState) -> Self {
        let desk = Desk::new(rect);
        desk.place.set(Place::new(state, rect));
        desk
    }

    fn unplug(&self, number: u32) {
        self.displays.borrow_mut().retain(|d| d.number != number);
    }

    fn asked(&self) -> Vec<Arrange> {
        self.asked.borrow().clone()
    }
}

impl Windowing for Desk {
    fn displays(&self) -> Result<Vec<Display>> {
        if self.blind.get() {
            return Err(Error::os("no answer"));
        }
        Ok(self.displays.borrow().clone())
    }

    fn place(&self) -> Result<Place> {
        match self.reads.get() {
            0 => return Err(Error::not_found("the window closed")),
            u32::MAX => {}
            left => self.reads.set(left - 1),
        }
        match self.later.take() {
            Some((0, there)) => self.place.set(there),
            Some((left, there)) => self.later.set(Some((left - 1, there))),
            None => {}
        }
        Ok(self.place.get())
    }

    fn clear(&self) -> Result<()> {
        match self.busy_after.get() {
            0 => Err(Error::new(ErrorCode::Paused, "the person is busy")),
            u32::MAX => Ok(()),
            left => {
                self.busy_after.set(left - 1);
                Ok(())
            }
        }
    }

    fn allowed(&self) -> Result<()> {
        (self.in_question)(self);
        match self.outside_after.get() {
            0 => Err(Error::new(ErrorCode::OutOfScope, "outside")),
            left => {
                self.outside_after.set(left - 1);
                Ok(())
            }
        }
    }

    fn ask(&self, to: &Arrange) -> Result<()> {
        self.asked.borrow_mut().push(*to);
        (self.meanwhile)(self, self.asked().len());
        if self.deaf.get() {
            return Ok(());
        }
        let mut now = self.place.get();
        let (dx, dy) = (now.frame.x - now.rect.x, now.frame.y - now.rect.y);
        let (dw, dh) = (now.frame.w - now.rect.w, now.frame.h - now.rect.h);
        match *to {
            Arrange::Move { x, y } => {
                now.rect.x = x + self.off.get();
                now.rect.y = y;
                self.off.set(0);
            }
            Arrange::Resize { w, h } => {
                now.rect.w = w.max(self.smallest.0);
                now.rect.h = h.max(self.smallest.1);
            }
            Arrange::Maximize => now.state = WindowState::Maximized,
            Arrange::Minimize => now.state = WindowState::Minimized,
            Arrange::Restore => {
                now.state = WindowState::Normal;
                match self.back {
                    Some((rect, true)) => now.rect = rect,
                    // Only its corner goes back.
                    Some((rect, false)) => (now.rect.x, now.rect.y) = (rect.x, rect.y),
                    None => {}
                }
            }
        }
        now.frame = Rect::new(
            now.rect.x + dx,
            now.rect.y + dy,
            now.rect.w + dw,
            now.rect.h + dh,
        );
        self.place.set(now);
        Ok(())
    }

    fn hangs(&self) -> bool {
        self.hung.get()
    }

    fn falls_short(&self, _: &Place) -> bool {
        self.short
    }

    fn back_to(&self) -> Option<Rect> {
        self.back.map(|(rect, _)| rect)
    }

    fn in_pixels(&self) -> bool {
        self.pixels
    }

    fn patience(&self) -> Duration {
        Duration::from_millis(150)
    }
}

/// The refusal of a step, which must have asked nothing of the system.
fn refusal(desk: &Desk, to: Arrange) -> String {
    let asked = desk.asked().len();
    let error = arrange(desk, &to).expect_err("this step must be refused");
    assert_eq!(error.code, ErrorCode::Refused, "{error}");
    assert_eq!(desk.asked().len(), asked, "a refused step asks for nothing");
    error.message
}

fn done(desk: &Desk, to: Arrange) -> Arranged {
    arrange(desk, &to).expect("this step must run")
}

// ---------------------------------------------------------------- monitors

#[test]
fn the_main_monitor_is_number_1_and_the_rest_follow_from_left_to_right() {
    assert_eq!(
        numbers(&three()),
        [(1, 0, true), (2, -2560, false), (3, 1920, false)]
    );
    let scales: Vec<f64> = three().iter().map(|d| d.scale).collect();
    assert_eq!(scales, [1.0, 2.0, 1.5]);
}

#[test]
fn monitors_that_show_the_same_picture_count_once() {
    // The scale is that of the main one, wherever it stands in the list.
    for shown in [
        [(MAIN, 2.0, false), (MAIN, 1.5, true)],
        [(MAIN, 1.5, true), (MAIN, 2.0, false)],
    ] {
        let list = number_displays(shown);
        assert_eq!(numbers(&list), [(1, 0, true)]);
        assert_eq!(list[0].scale, 1.5);
    }
}

#[test]
fn a_system_that_names_no_main_monitor_gets_the_one_at_the_origin() {
    let left = Rect::new(-1280, 0, 1280, 1024);
    let list = number_displays([(left, 1.0, false), (MAIN, 1.0, false)]);
    assert_eq!(numbers(&list), [(1, 0, true), (2, -1280, false)]);
    let list = number_displays([(Rect::new(50, 50, 800, 600), 1.0, false)]);
    assert_eq!(numbers(&list), [(1, 50, true)]);
    assert!(number_displays([]).is_empty());
}

#[test]
fn a_scale_no_monitor_has_and_an_empty_monitor_are_not_passed_on() {
    let list = number_displays([
        (MAIN, 0.0, true),
        (Rect::new(1920, 0, 0, 0), 1.0, false),
        (Rect::new(3000, 0, 800, 600), f64::NAN, false),
    ]);
    assert_eq!(numbers(&list), [(1, 0, true), (2, 3000, false)]);
    assert!(list.iter().all(|d| d.scale == 1.0));
}

#[test]
fn an_unknown_number_is_an_error_that_names_the_numbers_there_are() {
    assert_eq!(numbered(&three(), 2).unwrap().rect.x, -2560);
    let error = numbered(&three(), 4).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(
        error.message,
        "there is no monitor 4; the numbers there are: 1, 2, 3"
    );
    let error = numbered(&three(), 0).unwrap_err();
    assert!(error.message.ends_with("are: 1, 2, 3"), "{error}");
    let error = numbered(&[], 1).unwrap_err();
    assert!(error.message.ends_with("lists none"), "{error}");
}

#[test]
fn real_input_goes_only_to_a_point_that_is_on_a_monitor() {
    let list = three();
    for at in [(0, 0), (1919, 1079), (-2560, -200), (3519, 899)] {
        assert!(on_a_monitor(&list, at, None).is_ok(), "{at:?}");
    }
    // Past an edge, and in a corner that no monitor covers.
    for at in [(3520, 100), (100, 1080), (100, -1), (2000, 1000)] {
        let error = on_a_monitor(&list, at, None).unwrap_err();
        let said = format!("{},{} is on no monitor", at.0, at.1);
        assert_eq!((error.code, error.message), (ErrorCode::Invalid, said));
        let error = on_a_monitor(&list, at, Some("e7")).unwrap_err();
        assert_eq!(error.code, ErrorCode::Refused);
        let said = "the middle of e7 is on no monitor; move its window, or";
        assert!(error.message.starts_with(said), "{}", error.message);
    }
}

// ----------------------------------------------------------- the title bar

#[test]
fn a_move_is_refused_when_less_than_120_by_24_points_of_the_title_bar_would_show() {
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    desk.unplug(2);
    desk.unplug(3);
    // To the right: 120 of the bar may stay, 119 may not.
    let right = refusal(&desk, Arrange::Move { x: 1801, y: 100 });
    assert_eq!(
        right,
        "at 1801,100 less than 120x24 points of its title bar would be on a monitor; \
         the nearest allowed position is 1800,100"
    );
    // To the left, below, above, and in a corner.
    let left = refusal(&desk, Arrange::Move { x: -681, y: 100 });
    assert!(left.ends_with("position is -680,100"), "{left}");
    let below = refusal(&desk, Arrange::Move { x: 0, y: 1057 });
    assert!(below.ends_with("position is 0,1056"), "{below}");
    let above = refusal(&desk, Arrange::Move { x: 0, y: -1 });
    assert!(above.ends_with("position is 0,0"), "{above}");
    let corner = refusal(&desk, Arrange::Move { x: 9000, y: 9000 });
    assert!(corner.ends_with("position is 1800,1056"), "{corner}");
    // The values it names are the last ones that are allowed.
    for (x, y) in [(1800, 100), (-680, 100), (0, 1056), (0, 0), (1800, 1056)] {
        let moved = done(&desk, Arrange::Move { x, y });
        assert_eq!(moved.effect, Effect::Confirmed, "{x},{y}: {}", moved.detail);
    }
}

#[test]
fn the_bar_must_show_on_one_monitor_and_is_measured_in_that_monitors_scale() {
    // Monitor 2 is at 200%, so 240x48 of its pixels are 120x24 points.
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    desk.unplug(1);
    let far = refusal(&desk, Arrange::Move { x: -3121, y: 0 });
    assert!(far.ends_with("position is -3120,0"), "{far}");
    let low = refusal(&desk, Arrange::Move { x: -2000, y: 1193 });
    assert!(low.ends_with("position is -2000,1192"), "{low}");
    // Monitor 3 at 150%: 180x36. The closer of the two monitors is named.
    let right = refusal(&desk, Arrange::Move { x: 3341, y: 0 });
    assert!(right.ends_with("position is 3340,0"), "{right}");
    // Where coordinates are points, a scale changes nothing.
    let points = Desk {
        pixels: false,
        ..Desk::new(Rect::new(100, 100, 800, 600))
    };
    points.unplug(1);
    let far = refusal(&points, Arrange::Move { x: -3241, y: 0 });
    assert!(far.ends_with("position is -3240,0"), "{far}");
}

#[test]
fn a_part_on_each_of_two_monitors_does_not_add_up() {
    // 60 to the left of the edge between them and 60 to the right.
    let side_by_side = number_displays([
        (Rect::new(0, 0, 1000, 800), 1.0, true),
        (Rect::new(1000, 0, 1000, 800), 1.0, false),
    ]);
    let frame = Rect::new(940, 100, 120, 300);
    assert!(!title_shows(&frame, &side_by_side, true));
    assert!(title_shows(
        &Rect::new(1000, 100, 120, 300),
        &side_by_side,
        true
    ));
}

#[test]
fn a_window_smaller_than_that_has_to_show_its_whole_bar() {
    let desk = Desk::new(Rect::new(100, 100, 80, 20));
    desk.unplug(3);
    let text = refusal(&desk, Arrange::Move { x: 1900, y: -500 });
    assert!(text.ends_with("position is 1840,0"), "{text}");
    let moved = done(&desk, Arrange::Move { x: 1840, y: 0 });
    assert_eq!(moved.effect, Effect::Confirmed, "{}", moved.detail);
}

#[test]
fn the_title_bar_around_a_window_is_what_counts() {
    // The window's rectangle starts below a bar of 30 and inside borders of 4.
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    desk.place.set(Place {
        frame: Rect::new(96, 70, 808, 634),
        ..desk.place.get()
    });
    let text = refusal(&desk, Arrange::Move { x: 200, y: 29 });
    assert!(text.ends_with("position is 200,30"), "{text}");
    let moved = done(&desk, Arrange::Move { x: 200, y: 30 });
    assert_eq!(moved.effect, Effect::Confirmed, "{}", moved.detail);
}

#[test]
fn a_size_that_leaves_too_little_of_the_title_bar_is_refused_with_the_nearest() {
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    let small = refusal(&desk, Arrange::Resize { w: 50, h: 10 });
    assert_eq!(
        small,
        "at 50x10 less than 120x24 points of its title bar would be on a monitor; \
         the nearest allowed size is 120x24"
    );
    let thin = refusal(&desk, Arrange::Resize { w: 119, h: 600 });
    assert!(thin.ends_with("size is 120x600"), "{thin}");
    // Half off the left edge: only what is on the monitor counts.
    let desk = Desk::new(Rect::new(-300, 100, 800, 600));
    desk.unplug(2);
    let text = refusal(&desk, Arrange::Resize { w: 400, h: 300 });
    assert!(text.ends_with("size is 420x300"), "{text}");
    let resized = done(&desk, Arrange::Resize { w: 420, h: 300 });
    assert_eq!(resized.effect, Effect::Confirmed, "{}", resized.detail);
}

#[test]
fn where_no_size_helps_the_refusal_names_a_position() {
    // Its corner is below every monitor; the one on the left reaches lowest.
    let desk = Desk::new(Rect::new(100, 5000, 800, 600));
    let text = refusal(&desk, Arrange::Resize { w: 900, h: 700 });
    assert!(
        text.contains("at any size; move it first") && text.ends_with("position is -240,1192"),
        "{text}"
    );
    // The place it names is one the window can be moved to as it is, and
    // one at which it can have the size that was asked for.
    for (now, asked) in [((300, 200), (900, 700)), ((900, 700), (300, 200))] {
        let desk = Desk::new(Rect::new(-9000, -5000, now.0, now.1));
        let (w, h) = asked;
        let text = refusal(&desk, Arrange::Resize { w, h });
        let named = text.rsplit(' ').next().unwrap().split_once(',').unwrap();
        let (x, y) = (named.0.parse().unwrap(), named.1.parse().unwrap());
        let moved = done(&desk, Arrange::Move { x, y });
        assert_eq!(moved.effect, Effect::Confirmed, "{text}: {}", moved.detail);
        let resized = done(&desk, Arrange::Resize { w, h });
        assert_eq!(resized.effect, Effect::Confirmed, "{}", resized.detail);
    }
}

#[test]
fn a_position_named_for_a_resize_is_one_from_which_it_can_go_on() {
    // Small windows and small sizes as well, at and behind every edge.
    let sizes = [(90, 90), (100, 700), (800, 20), (800, 600), (3000, 40)];
    let mut named = 0;
    for (now, asked) in sizes
        .iter()
        .flat_map(|now| sizes.iter().map(move |asked| (now, asked)))
    {
        for (x, y) in [
            (1850, 100),
            (1919, 1070),
            (-9000, 5),
            (300, 5000),
            (3500, 890),
        ] {
            let desk = Desk::new(Rect::new(x, y, now.0, now.1));
            let (w, h) = *asked;
            let resize = Arrange::Resize { w, h };
            let Err(refused) = arrange(&desk, &resize) else {
                continue;
            };
            let Some((_, at)) = refused
                .message
                .split_once("the nearest allowed position is ")
            else {
                assert!(refused.message.contains("allowed size is"), "{refused}");
                continue;
            };
            named += 1;
            let (to_x, to_y) = at.split_once(',').unwrap();
            let there = (to_x.parse().unwrap(), to_y.parse().unwrap());
            assert_ne!(there, (x, y), "{refused}");
            let (x, y) = there;
            let place = desk.place.get();
            let displays = desk.displays.borrow();
            let moved = keep_title(&place, &Arrange::Move { x, y }, &displays, true);
            assert!(moved.is_ok(), "{refused}: {moved:?}");
            // There it can have the size, or is told the nearest one.
            let place = Place::new(WindowState::Normal, Rect::new(x, y, now.0, now.1));
            if let Err(e) = keep_title(&place, &resize, &displays, true) {
                assert!(e.message.contains("allowed size is"), "{refused}: {e}");
            }
        }
    }
    assert!(named > 40, "only {named} were named");
}

#[test]
fn a_frame_no_window_has_leads_to_a_place_that_is_allowed_all_the_same() {
    // Some programs tell the borders of their windows themselves.
    let odd = [i32::MIN, -40_000, -1, 0, 1, 700, 40_000, i32::MAX];
    let list = three();
    let rect = Rect::new(100, 100, 800, 600);
    for n in 0..odd.len().pow(4) {
        let at = |place: u32| odd[n / odd.len().pow(place) % odd.len()];
        let frame = Rect::new(at(0), at(1), at(2), at(3));
        if let Some((x, y)) = nearest_position(&frame, &list, true) {
            let there = Rect { x, y, ..frame };
            assert!(title_shows(&there, &list, true), "{frame:?} {there:?}");
        }
        if let Some((w, h)) = nearest_size(&frame, &list, true) {
            let there = Rect { w, h, ..frame };
            assert!(title_shows(&there, &list, true), "{frame:?} {there:?}");
        }
        let state = WindowState::Normal;
        let place = Place { state, rect, frame };
        for to in [Arrange::Move { x: 7, y: 7 }, Arrange::Resize { w: 9, h: 9 }] {
            if let Err(e) = keep_title(&place, &to, &list, true) {
                assert_eq!(e.code, ErrorCode::Refused, "{frame:?}");
            }
        }
    }
}

#[test]
fn a_monitor_that_was_unplugged_no_longer_counts() {
    // On monitor 2, left of the main one, where there was room for it.
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    let there = Arrange::Move { x: -2000, y: 100 };
    desk.unplug(2);
    let text = refusal(&desk, there);
    assert!(text.ends_with("position is -680,100"), "{text}");
    desk.displays.borrow_mut().clear();
    assert_eq!(refusal(&desk, there), "the system lists no monitor");
}

/// A window that is asked to go to monitor 2, which is unplugged meanwhile.
fn sent_to_a_lost_monitor(meanwhile: fn(&Desk, usize), busy_after: u32) -> (Desk, Arranged) {
    let desk = Desk {
        meanwhile,
        busy_after: Cell::new(busy_after),
        ..Desk::new(Rect::new(100, 100, 800, 600))
    };
    let moved = done(&desk, Arrange::Move { x: -2000, y: 100 });
    assert_eq!(moved.effect, Effect::Unverified, "{}", moved.detail);
    (desk, moved)
}

#[test]
fn a_window_that_lost_its_monitor_during_the_step_is_brought_back() {
    let (desk, moved) = sent_to_a_lost_monitor(|desk, _| desk.unplug(2), u32::MAX);
    assert!(
        moved
            .detail
            .contains("it was moved back to [-680,100 800x600]"),
        "{}",
        moved.detail
    );
    assert!(title_shows(
        &desk.place.get().frame,
        &desk.displays.borrow(),
        true
    ));
    // When the person took over meanwhile, it stays and the result says so.
    let (desk, moved) = sent_to_a_lost_monitor(|desk, _| desk.unplug(2), 2);
    assert!(
        moved.detail.ends_with("could not be brought back"),
        "{}",
        moved.detail
    );
    assert_eq!(desk.asked().len(), 1);
}

#[test]
fn a_window_that_did_not_come_back_is_not_said_to_be_back() {
    // The system does nothing about the second request.
    let stays = |desk: &Desk, asked: usize| {
        desk.unplug(2);
        desk.deaf.set(asked == 2);
    };
    let (desk, moved) = sent_to_a_lost_monitor(stays, u32::MAX);
    assert_eq!(desk.asked().len(), 2);
    assert!(
        moved
            .detail
            .ends_with("are on a monitor, and moving it back left it at [-2000,100 800x600]"),
        "{}",
        moved.detail
    );
    // It cannot be read any more after that.
    let gone = |desk: &Desk, asked: usize| {
        desk.unplug(2);
        desk.reads.set(if asked == 2 { 0 } else { u32::MAX });
    };
    let (_, moved) = sent_to_a_lost_monitor(gone, u32::MAX);
    assert!(
        moved.detail.ends_with("does not tell where it is now"),
        "{}",
        moved.detail
    );
    assert_eq!(moved.now, None);
    // The monitors cannot be listed any more: whether the bar shows is open.
    let (_, moved) = sent_to_a_lost_monitor(|desk, _| desk.blind.set(true), u32::MAX);
    assert!(
        moved
            .detail
            .ends_with("; the monitors could not be listed, so its title bar may be on none"),
        "{}",
        moved.detail
    );
    let (_, moved) = sent_to_a_lost_monitor(|desk, _| desk.displays.borrow_mut().clear(), u32::MAX);
    assert!(
        moved.detail.contains("; the system lists no monitor now"),
        "{}",
        moved.detail
    );
}

// ------------------------------------------------------------- the verdict

#[test]
fn a_step_is_confirmed_by_where_the_window_is_afterwards() {
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    let moved = done(&desk, Arrange::Move { x: -1500, y: 40 });
    assert_eq!(moved.effect, Effect::Confirmed);
    assert_eq!(
        moved.detail,
        "from normal [100,100 800x600] to normal [-1500,40 800x600]"
    );
    let resized = done(&desk, Arrange::Resize { w: 640, h: 480 });
    assert_eq!(resized.effect, Effect::Confirmed);
    assert_eq!(
        resized.detail,
        "from normal [-1500,40 800x600] to normal [-1500,40 640x480]"
    );
    let states = [
        (Arrange::Maximize, "maximized [-1500,40 640x480]"),
        (Arrange::Minimize, "minimized"),
        (Arrange::Restore, "normal [-1500,40 640x480]"),
    ];
    for (to, now) in states {
        let result = done(&desk, to);
        assert_eq!(result.effect, Effect::Confirmed, "{}", result.detail);
        assert!(result.detail.ends_with(&format!("to {now}")), "{result:?}");
    }
}

/// A desktop can move a window in steps, and on its way it can be for a
/// moment where it was asked to be.
#[test]
fn a_window_that_only_passes_the_place_asked_for_is_not_confirmed_there() {
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    // It is read once before the request and once at the place asked for.
    let beyond = Place::new(WindowState::Normal, Rect::new(900, 100, 800, 600));
    desk.later.set(Some((2, beyond)));
    let moved = done(&desk, Arrange::Move { x: 500, y: 100 });
    assert_eq!(
        (moved.effect, moved.now),
        (Effect::Unverified, Some(beyond))
    );
}

/// The person can put the window away in the middle of the step. That is not
/// what was asked for, and nothing more is asked of it.
#[test]
fn a_window_that_is_minimized_during_a_step_is_not_confirmed_nor_moved_again() {
    let from = Rect::new(100, 100, 800, 600);
    for to in [
        Arrange::Move { x: 300, y: 300 },
        Arrange::Resize { w: 900, h: 700 },
    ] {
        // It has the place that was asked for all the same.
        let desk = Desk {
            meanwhile: |desk, _| {
                let place = desk.place.get();
                desk.place
                    .set(Place::new(WindowState::Minimized, place.rect));
            },
            ..Desk::new(from)
        };
        // Or one off every monitor, where some systems keep such windows.
        let kept_off = Desk {
            deaf: Cell::new(true),
            meanwhile: |desk, _| {
                let off = Rect::new(-32000, -32000, 160, 28);
                desk.place.set(Place::new(WindowState::Minimized, off));
            },
            ..Desk::new(from)
        };
        for desk in [desk, kept_off] {
            let result = done(&desk, to);
            assert_eq!(result.effect, Effect::Unverified, "{result:?}");
            assert!(result.detail.ends_with("to minimized"), "{result:?}");
            assert_eq!(desk.asked(), [to]);
        }
    }
}

#[test]
fn a_system_that_does_nothing_is_no_change() {
    for to in [
        Arrange::Move { x: 300, y: 300 },
        Arrange::Resize { w: 900, h: 700 },
        Arrange::Maximize,
        Arrange::Minimize,
    ] {
        let desk = Desk {
            deaf: Cell::new(true),
            ..Desk::new(Rect::new(100, 100, 800, 600))
        };
        let result = done(&desk, to);
        assert_eq!(result.effect, Effect::NoChange, "{to:?}: {}", result.detail);
        assert_eq!(desk.asked(), [to]);
        assert_eq!(
            result.detail,
            "the system was asked, and nothing had changed after 0.15 s: \
             normal [100,100 800x600]"
        );
    }
    let desk = Desk {
        deaf: Cell::new(true),
        ..Desk::shown(MAIN, WindowState::Maximized)
    };
    assert_eq!(done(&desk, Arrange::Restore).effect, Effect::NoChange);
}

#[test]
fn what_was_read_before_does_not_count_once_the_window_cannot_be_read() {
    // It still stands where it was right after the request, and is gone then.
    for (to, reads) in [
        (Arrange::Minimize, 0),
        (Arrange::Minimize, 1),
        (Arrange::Move { x: 300, y: 300 }, 1),
        (Arrange::Maximize, 1),
    ] {
        let desk = Desk {
            deaf: Cell::new(true),
            ..Desk::new(Rect::new(100, 100, 800, 600))
        };
        // One read is the look before the request.
        desk.reads.set(reads + 1);
        let result = done(&desk, to);
        assert_eq!(result.effect, Effect::Unverified, "{to:?}: {result:?}");
        assert_eq!(
            result.detail,
            "the system does not tell where the window is now; before: normal [100,100 800x600]"
        );
        assert_eq!(result.now, None);
    }
    // The same after a move that is asked for a second time.
    let desk = Desk {
        meanwhile: |desk, asked| desk.reads.set(if asked == 2 { 0 } else { u32::MAX }),
        ..Desk::new(Rect::new(100, 100, 800, 600))
    };
    desk.off.set(7);
    let moved = done(&desk, Arrange::Move { x: 300, y: 300 });
    assert_eq!((moved.effect, moved.now), (Effect::Unverified, None));
}

#[test]
fn a_program_that_hangs_is_asked_for_nothing() {
    for to in [
        Arrange::Move { x: 300, y: 300 },
        Arrange::Resize { w: 640, h: 480 },
        Arrange::Maximize,
        Arrange::Minimize,
    ] {
        let desk = Desk::new(Rect::new(100, 100, 800, 600));
        desk.hung.set(true);
        let error = arrange(&desk, &to).unwrap_err();
        assert_eq!(error.code, ErrorCode::Timeout, "{to:?}: {error}");
        assert!(desk.asked().is_empty(), "{to:?}");
        // One that stops answering in that moment may do it later.
        let desk = Desk {
            deaf: Cell::new(true),
            meanwhile: |desk, _| desk.hung.set(true),
            ..Desk::new(Rect::new(100, 100, 800, 600))
        };
        let result = done(&desk, to);
        assert_eq!(result.effect, Effect::Unverified, "{to:?}: {result:?}");
        assert!(
            result.detail.ends_with("may still do it"),
            "{to:?}: {result:?}"
        );
        assert_eq!(result.now, None, "where it is now is not the end of it");
        // Nor does it say then where its window is. On macOS nobody else
        // knows.
        let desk = Desk {
            deaf: Cell::new(true),
            meanwhile: |desk, _| {
                desk.hung.set(true);
                desk.reads.set(0);
            },
            ..Desk::new(Rect::new(100, 100, 800, 600))
        };
        let result = done(&desk, to);
        assert_eq!(result.effect, Effect::Unverified, "{to:?}: {result:?}");
        assert!(
            result.detail.ends_with("may still do it"),
            "{to:?}: {result:?}"
        );
    }
}

#[test]
fn what_already_is_so_is_not_asked_for() {
    let normal = WindowState::Normal;
    for (state, to, why) in [
        (normal, Arrange::Move { x: 0, y: 0 }, "it is there already"),
        (
            normal,
            Arrange::Resize { w: 1920, h: 1080 },
            "it has this size already",
        ),
        (
            normal,
            Arrange::Restore,
            "it is neither minimized nor maximized",
        ),
        (
            WindowState::Maximized,
            Arrange::Maximize,
            "it is so already",
        ),
        (
            WindowState::Minimized,
            Arrange::Minimize,
            "it is so already",
        ),
    ] {
        let desk = Desk::shown(MAIN, state);
        let result = done(&desk, to);
        assert_eq!(result.effect, Effect::NoChange, "{to:?}");
        assert!(result.detail.starts_with(why), "{to:?}: {result:?}");
        assert!(desk.asked().is_empty(), "{to:?}");
    }
}

#[test]
fn a_maximized_window_that_leaves_room_free_is_asked_for_once_more() {
    let short = || Desk {
        short: true,
        ..Desk::shown(Rect::new(0, 0, 1890, 1050), WindowState::Maximized)
    };
    let desk = Desk {
        meanwhile: |desk, _| desk.place.set(Place::new(WindowState::Maximized, MAIN)),
        ..short()
    };
    let result = done(&desk, Arrange::Maximize);
    assert_eq!(result.effect, Effect::Confirmed, "{result:?}");
    assert_eq!(
        result.detail,
        "from maximized [0,0 1890x1050] to maximized [0,0 1920x1080]"
    );
    // Its program keeps it to whole lines. It gets the whole time all the same.
    let desk = Desk {
        deaf: Cell::new(true),
        ..short()
    };
    let began = Instant::now();
    let result = done(&desk, Arrange::Maximize);
    assert!(began.elapsed() >= desk.patience());
    assert_eq!(result.effect, Effect::NoChange, "{result:?}");
    assert!(result.detail.starts_with("the system was asked"));
    assert_eq!(desk.asked(), [Arrange::Maximize]);
}

#[test]
fn a_size_below_the_windows_own_smallest_is_unverified_with_the_real_size() {
    let desk = Desk {
        smallest: (400, 300),
        ..Desk::new(Rect::new(100, 100, 800, 600))
    };
    let resized = done(&desk, Arrange::Resize { w: 200, h: 200 });
    assert_eq!(resized.effect, Effect::Unverified);
    assert!(
        resized
            .detail
            .starts_with("asked for 200x200, it is 400x300;"),
        "{}",
        resized.detail
    );
    // Also when it has that size already and nothing changes.
    let again = done(&desk, Arrange::Resize { w: 200, h: 200 });
    assert_eq!(again.effect, Effect::Unverified, "{}", again.detail);
    assert!(again.detail.contains("it is 400x300"), "{}", again.detail);
}

#[test]
fn another_place_than_the_one_asked_for_is_unverified() {
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    desk.off.set(200);
    let moved = done(&desk, Arrange::Move { x: 300, y: 300 });
    assert_eq!(moved.effect, Effect::Unverified);
    assert_eq!(
        moved.detail,
        "asked for 300,300; from normal [100,100 800x600] to normal [500,300 800x600]"
    );
    assert_eq!(desk.asked().len(), 1, "that far off is not a border");
}

#[test]
fn a_move_that_ends_a_border_off_is_asked_for_once_more() {
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    desk.off.set(7);
    let moved = done(&desk, Arrange::Move { x: 300, y: 300 });
    assert_eq!(moved.effect, Effect::Confirmed, "{}", moved.detail);
    assert_eq!(desk.asked().len(), 2);
    // Not when the person started to use the mouse in between.
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    desk.off.set(7);
    desk.busy_after.set(2);
    let moved = done(&desk, Arrange::Move { x: 300, y: 300 });
    assert_eq!(moved.effect, Effect::Unverified, "{}", moved.detail);
    assert_eq!(desk.asked().len(), 1);
    // Nor when it did not move at all: that is no border.
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    desk.deaf.set(true);
    let still = done(&desk, Arrange::Move { x: 110, y: 100 });
    assert_eq!(still.effect, Effect::NoChange, "{}", still.detail);
    assert_eq!(desk.asked().len(), 1);
}

#[test]
fn a_window_that_did_not_get_back_to_its_old_place_is_not_restored() {
    let old = Rect::new(40, 60, 400, 300);
    let restore = |whole: bool| {
        let mut desk = Desk::shown(MAIN, WindowState::Maximized);
        desk.back = Some((old, whole));
        done(&desk, Arrange::Restore)
    };
    let whole = restore(true);
    assert_eq!(whole.effect, Effect::Confirmed, "{}", whole.detail);
    let half = restore(false);
    assert_eq!(half.effect, Effect::Unverified);
    // The reply names the place it had, for `resize` and `move`.
    assert_eq!(
        half.detail,
        "asked for [40,60 400x300]; from maximized [0,0 1920x1080] to normal [40,60 1920x1080]"
    );
}

#[test]
fn a_window_that_is_not_shown_normally_has_to_be_restored_before_it_is_moved() {
    for (state, word) in [
        (WindowState::Maximized, "maximized"),
        (WindowState::Minimized, "minimized"),
    ] {
        let desk = Desk::shown(MAIN, state);
        for to in [
            Arrange::Move { x: 10, y: 10 },
            Arrange::Resize { w: 500, h: 400 },
        ] {
            assert_eq!(
                refusal(&desk, to),
                format!("the window is {word}; restore it first")
            );
        }
    }
}

#[test]
fn a_window_that_comes_back_maximized_is_restored() {
    let desk = Desk {
        deaf: Cell::new(true),
        meanwhile: |desk, _| desk.place.set(Place::new(WindowState::Maximized, MAIN)),
        ..Desk::shown(MAIN, WindowState::Minimized)
    };
    let result = done(&desk, Arrange::Restore);
    assert_eq!(result.effect, Effect::Confirmed, "{}", result.detail);
    assert_eq!(result.detail, "from minimized to maximized [0,0 1920x1080]");
}

#[test]
fn nothing_is_asked_for_once_the_person_is_busy() {
    for to in [
        Arrange::Move { x: 300, y: 300 },
        Arrange::Resize { w: 640, h: 480 },
        Arrange::Maximize,
        Arrange::Minimize,
        Arrange::Restore,
    ] {
        // From the start, and only just before the request.
        for looks in [0, 1] {
            let desk = Desk::new(Rect::new(100, 100, 800, 600));
            if to == Arrange::Restore {
                desk.place.set(Place::new(WindowState::Minimized, MAIN));
            }
            desk.busy_after.set(looks);
            let error = arrange(&desk, &to).unwrap_err();
            assert_eq!(error.code, ErrorCode::Paused, "{to:?}");
            assert!(desk.asked().is_empty(), "{to:?}");
        }
    }
    // A step with nothing to do gets no other answer.
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    desk.busy_after.set(0);
    let error = arrange(&desk, &Arrange::Restore).unwrap_err();
    assert_eq!(error.code, ErrorCode::Paused);
}

#[test]
fn nothing_is_asked_of_a_window_outside_the_app_limit() {
    let desk = || Desk::new(Rect::new(100, 100, 800, 600));
    let go = Arrange::Move { x: 300, y: 300 };
    for to in [
        go,
        Arrange::Resize { w: 640, h: 480 },
        Arrange::Maximize,
        Arrange::Minimize,
    ] {
        let desk = desk();
        desk.outside_after.set(0);
        let error = arrange(&desk, &to).unwrap_err();
        assert_eq!(error.code, ErrorCode::OutOfScope, "{to:?}");
        assert!(desk.asked().is_empty(), "{to:?}");
    }
    // Asking for the same place once more is a request of its own, and so is
    // bringing a window back whose title bar shows on no monitor.
    let near = desk();
    near.off.set(4);
    near.outside_after.set(1);
    assert_eq!(done(&near, go).effect, Effect::Unverified);
    assert_eq!(near.asked(), [go]);
    let lost = Desk {
        meanwhile: |desk, _| desk.displays.borrow_mut().retain(|d| !d.main),
        ..desk()
    };
    lost.outside_after.set(1);
    let result = done(&lost, go);
    assert!(
        result.detail.ends_with("it could not be brought back"),
        "{}",
        result.detail
    );
    assert_eq!(lost.asked(), [go]);
    // The answer can take a while. Whoever starts in that time is heard.
    let busy = Desk {
        in_question: |desk| desk.busy_after.set(0),
        ..desk()
    };
    let error = arrange(&busy, &go).unwrap_err();
    assert_eq!(error.code, ErrorCode::Paused);
    assert!(busy.asked().is_empty());
}

#[test]
fn sizes_and_places_no_desktop_has_are_invalid() {
    let desk = Desk::new(Rect::new(100, 100, 800, 600));
    for to in [
        Arrange::Resize { w: 0, h: 300 },
        Arrange::Resize { w: 300, h: -1 },
        Arrange::Resize {
            w: i32::MAX,
            h: 300,
        },
        Arrange::Move { x: i32::MIN, y: 0 },
        Arrange::Move { x: 0, y: i32::MAX },
    ] {
        let error = arrange(&desk, &to).unwrap_err();
        assert_eq!(error.code, ErrorCode::Invalid, "{to:?}");
    }
    assert!(desk.asked().is_empty());
}

// -------------------------------------------------------- the last window

fn window(id: u64, app: &str, pid: u32, minimized: bool) -> WindowInfo {
    WindowInfo {
        id,
        title: "a private title".into(),
        app: app.into(),
        pid,
        rect: Rect::new(0, 0, 800, 600),
        focused: false,
        minimized,
        accessible: true,
    }
}

/// What a step that ended like this says once the windows were listed.
fn said(
    to: Arrange,
    effect: Effect,
    now: Option<WindowState>,
    window: &WindowInfo,
    list: Result<Vec<WindowInfo>>,
) -> String {
    let mut done = Arranged {
        // As when it was minimized before.
        asked: (effect, now) != (Effect::NoChange, Some(WindowState::Minimized)),
        effect,
        detail: "from here to there".into(),
        now: now.map(|state| Place::new(state, window.rect)),
    };
    say_last_window(&mut done, &to, window, || list);
    done.detail
}

#[test]
fn minimizing_the_last_window_of_a_program_is_said() {
    let gone = |window: &WindowInfo, list: Vec<WindowInfo>| {
        said(
            Arrange::Minimize,
            Effect::Confirmed,
            Some(WindowState::Minimized),
            window,
            Ok(list),
        )
    };
    let term = window(0x10, "terminal", 7, true);
    let editor = window(0x20, "editor", 8, false);
    assert_eq!(
        gone(&term, vec![term.clone(), editor.clone()]),
        "from here to there; this was the last window of terminal (process 7) on screen; \
         if this command was started from it, its output is hidden too, and restore 0x10 \
         shows it again"
    );
    // Another window of it that is still on screen: nothing more is hidden.
    let second = window(0x11, "terminal", 7, false);
    assert_eq!(
        gone(&term, vec![term.clone(), second, editor.clone()]),
        "from here to there"
    );
    // One that is minimized too, or belongs to another process, or to another
    // app that has its windows in the same process, is no help.
    let second = window(0x11, "terminal", 7, true);
    let other = window(0x12, "terminal", 9, false);
    let hosted = window(0x13, "calendar", 7, false);
    for no_help in [second, other, hosted] {
        let text = gone(&term, vec![term.clone(), no_help, editor.clone()]);
        assert!(text.contains("the last window of terminal"), "{text}");
    }
    let nameless = window(0x30, "", 12, true);
    let text = gone(&nameless, Vec::new());
    assert!(text.contains("window of process 12 on screen"), "{text}");
}

#[test]
fn the_last_window_is_said_whenever_it_may_be_gone() {
    let term = window(0x10, "terminal", 7, false);
    let alone = || Ok(vec![term.clone()]);
    let minimize = |effect, now| said(Arrange::Minimize, effect, now, &term, alone());
    // The system does not tell where the window is now, nor lists it: it may
    // be closed.
    let text = said(
        Arrange::Minimize,
        Effect::Unverified,
        None,
        &term,
        Ok(Vec::new()),
    );
    assert!(text.contains("this was the last window"), "{text}");
    assert!(text.ends_with("its output is hidden too"), "{text}");
    // It is listed as minimized.
    let text = said(
        Arrange::Minimize,
        Effect::Unverified,
        None,
        &term,
        Ok(vec![window(0x10, "terminal", 7, true)]),
    );
    assert!(text.contains("this was the last window"), "{text}");
    assert!(text.ends_with("restore 0x10 shows it again"), "{text}");
    // The windows cannot be listed.
    let text = said(
        Arrange::Minimize,
        Effect::Confirmed,
        Some(WindowState::Minimized),
        &term,
        Err(Error::os("no list")),
    );
    assert!(
        text.contains("this may have been the last window"),
        "{text}"
    );
    // It shows still when the step ends, and can go later: so its program
    // says, or the list, when the program does not answer.
    for (effect, now) in [
        (Effect::Unverified, Some(WindowState::Normal)),
        (Effect::NoChange, Some(WindowState::Normal)),
        (Effect::Unverified, None),
    ] {
        let text = minimize(effect, now);
        assert_eq!(
            text,
            "from here to there; should it still go: this is the last window of terminal \
             (process 7) on screen; if this command was started from it, its output is hidden \
             too, and restore 0x10 shows it again"
        );
    }
    // It was minimized before, or it was not minimized.
    for text in [
        minimize(Effect::NoChange, Some(WindowState::Minimized)),
        said(Arrange::Maximize, Effect::Unverified, None, &term, alone()),
    ] {
        assert_eq!(text, "from here to there");
    }
}

// ------------------------------------------- a window that is coming back

#[test]
fn a_window_that_was_minimized_is_waited_for_until_it_is_back_and_stands_still() {
    use std::time::Instant;
    /// Comes back after so many reads and moves for as many more.
    struct Coming(Cell<i32>, i32, bool);
    impl Windowing for Coming {
        fn displays(&self) -> Result<Vec<Display>> {
            Ok(three())
        }
        fn place(&self) -> Result<Place> {
            let (read, until) = (self.0.get(), self.1);
            self.0.set(read + 1);
            Ok(if read < until {
                Place::new(WindowState::Minimized, MAIN)
            } else {
                let rect = Rect::new(read.min(2 * until), 0, 800, 600);
                Place::new(WindowState::Normal, rect)
            })
        }
        fn clear(&self) -> Result<()> {
            if self.2 {
                return Err(Error::new(ErrorCode::Stopped, "stopped"));
            }
            Ok(())
        }
        fn allowed(&self) -> Result<()> {
            unreachable!("this only looks")
        }
        fn ask(&self, _: &Arrange) -> Result<()> {
            unreachable!("this only looks")
        }
        fn patience(&self) -> Duration {
            Duration::ZERO
        }
    }
    let coming = Coming(Cell::new(0), 4, false);
    wait_until_back(&coming);
    let read = coming.0.get();
    assert!(read > 2 * coming.1 + 1, "it stood still: {read}");
    // One that never comes back is not waited for without end, and a stop
    // ends the waiting at once.
    let begun = Instant::now();
    wait_until_back(&Coming(Cell::new(0), i32::MAX / 2, false));
    assert!(begun.elapsed() >= COMES_BACK);
    let stopped = Coming(Cell::new(0), i32::MAX / 2, true);
    wait_until_back(&stopped);
    assert_eq!(stopped.0.get(), 1);
}

// ------------------------------------------------------------ one call

#[test]
fn a_step_that_could_end_after_the_45_seconds_of_its_call_is_not_started() {
    let window = WindowSel::Focused;
    let bound = [
        Step::Arrange {
            window: window.clone(),
            to: Arrange::Maximize,
        },
        Step::Menu {
            window: window.clone(),
            path: vec!["File".into()],
        },
    ];
    let (none, moment) = (Duration::ZERO, Duration::from_millis(1));
    let latest = Duration::from_millis(MAX_WAIT_MS - NEEDS_MS);
    for step in bound.each_ref().map(std::slice::from_ref) {
        assert!(fits_in_call(step, 0, none).is_ok());
        assert!(fits_in_call(step, 0, latest).is_ok());
        let error = fits_in_call(step, 0, latest + moment).unwrap_err();
        assert_eq!(error.code, ErrorCode::Refused);
        assert_eq!(
            error.message,
            "this call has run for 20.0 s and this step can take 25 s, together more \
             than the 45 s of one call; send this step, and those after it that did \
             not run, in another call"
        );
    }
    // What comes after such a step ends within the 45 seconds as well.
    let with_time = [
        (Step::Wait { ms: 1_500 }, 1_500),
        (Step::Wait { ms: u64::MAX }, MAX_WAIT_MS),
        (
            Step::WaitFor {
                until: WaitUntil::AnyChange,
                timeout_ms: 30_000,
            },
            30_000,
        ),
        (
            Step::Hold {
                chord: "a".into(),
                ms: 400,
            },
            400,
        ),
        (
            Step::Drag {
                from: Target::Ref("e1".into()),
                to: Target::Ref("e2".into()),
                via: Vec::new(),
                button: MouseButton::Left,
            },
            MAX_DRAG_MS,
        ),
        (
            Step::Paste {
                text: "x".into(),
                into: None,
            },
            MAX_PASTE_MS,
        ),
    ];
    for (step, most) in with_time {
        let latest = Duration::from_millis(MAX_WAIT_MS - most);
        for first in &bound {
            let call = [first.clone(), Step::Wait { ms: 0 }, step.clone()];
            assert!(fits_in_call(&call, 2, latest).is_ok(), "{step:?}");
            let error = fits_in_call(&call, 2, latest + moment).unwrap_err();
            assert_eq!(error.code, ErrorCode::Refused, "{step:?}");
        }
        // Before one, or without one, it has its own limit.
        let call = [step.clone(), bound[0].clone()];
        assert!(fits_in_call(&call, 0, latest + moment).is_ok(), "{step:?}");
    }
    // A window step itself has a limit too, for a program that is slow.
    assert!(in_time(TIME - Duration::from_millis(1)).is_ok());
    let error = in_time(TIME).unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
    assert!(error.message.contains("has 10 seconds to ask"), "{error}");
    assert!(TIME.as_millis() * 2 < u128::from(NEEDS_MS));
    // The other steps keep their own limits.
    let call = [bound[0].clone(), Step::Focus { window }];
    assert!(fits_in_call(&call, 1, Duration::from_secs(300)).is_ok());
}

#[test]
fn the_time_left_in_a_call_ends_when_the_step_no_longer_fits() {
    let window = WindowSel::Focused;
    let menu = Step::Menu {
        window: window.clone(),
        path: vec!["File".into()],
    };
    let hold = Step::Hold {
        chord: "a".into(),
        ms: 400,
    };
    let focus = Step::Focus { window };
    let call = [hold.clone(), menu, focus, hold];
    let left = |index, since| time_left_in_call(&call, index, since);
    let (none, moment) = (Duration::ZERO, Duration::from_millis(1));
    let second = Duration::from_secs(1);
    for (index, most) in [(1, NEEDS_MS), (3, 400)] {
        let all = Duration::from_millis(MAX_WAIT_MS - most);
        assert_eq!(left(index, none), Some(all));
        assert_eq!(left(index, second), Some(all - second));
        // The last moment that is left is the last one that fits.
        assert_eq!(left(index, all), Some(none));
        assert!(fits_in_call(&call, index, all).is_ok());
        assert!(fits_in_call(&call, index, all + moment).is_err());
        assert_eq!(left(index, all + second), Some(none));
    }
    // Before the menu step a hold has its own limit only, and a focus always.
    for index in [0, 2] {
        assert_eq!(left(index, none), None);
        assert_eq!(left(index, Duration::from_secs(300)), None);
    }
}

#[test]
fn a_window_step_is_logged_with_what_it_was_asked_to_do() {
    let of = |to: Arrange| to.echo("\"Save As\"");
    assert_eq!(
        of(Arrange::Resize { w: 800, h: 600 }),
        "resize \"Save As\" 800x600"
    );
    assert_eq!(of(Arrange::Move { x: -5, y: 7 }), "move \"Save As\" -5,7");
    assert_eq!(of(Arrange::Maximize), "maximize \"Save As\"");
    assert_eq!(of(Arrange::Minimize), "minimize \"Save As\"");
    assert_eq!(of(Arrange::Restore), "restore \"Save As\"");
}
