//! Integration tests on the fixture window.
//!
//! Each test starts `deskhawk-fixture` (build it first with
//! `cargo build -p deskhawk-fixture` in the repository root), captures that
//! window and nothing else, and presses its `Add` button with the button's
//! own message. No mouse or keyboard input is sent. Run with
//! `cargo test -- --test-threads=1`.
#![cfg(windows)]

mod common;

use std::time::{Duration, Instant};

use common::{Fixture, ID_ADD, ID_COUNT, ID_LIST};
use deskhawk_capture::frame::Area;
use deskhawk_capture::ocr::Recogniser;
use deskhawk_capture::tiles::ChangeDetector;
use deskhawk_capture::{
    capabilities, colors_of, grab, recognise, segment, CaptureSession, Frame, ItemKind, RegionKind,
    SurfaceChangeKind, SurfaceWatcher,
};
use deskhawk_core::{ErrorCode, Rect};

const FRAME_WAIT: Duration = Duration::from_secs(5);

fn contains(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.w <= outer.x + outer.w
        && inner.y + inner.h <= outer.y + outer.h
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// The smallest screen rectangle around every pixel that differs between
/// two frames of the same size and place.
fn difference(a: &Frame, b: &Frame) -> Option<Rect> {
    assert_eq!((a.width, a.height, a.x, a.y), (b.width, b.height, b.x, b.y));
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for y in 0..a.height {
        for x in 0..a.width {
            let at = ((y * a.width + x) * 4) as usize;
            if a.bgra[at..at + 3] != b.bgra[at..at + 3] {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x1 > x0).then(|| a.screen(Area::new(x0, y0, x1 - x0, y1 - y0)))
}

/// Frames keep coming for a moment after a change; take them until none
/// has come for 150 ms and return the last.
fn settle(session: &CaptureSession, after_seq: u64) -> std::sync::Arc<Frame> {
    let mut latest = session
        .next(after_seq, FRAME_WAIT)
        .expect("a frame after the change");
    while let Ok(newer) = session.next(latest.seq, Duration::from_millis(150)) {
        latest = newer;
    }
    latest
}

#[test]
fn a_frame_arrives() {
    let fixture = Fixture::start();
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let started = Instant::now();
    let frame = session.next(0, FRAME_WAIT).expect("the first frame");
    assert!(started.elapsed() < FRAME_WAIT);
    assert_eq!(frame.seq, 1);
    assert_eq!(frame.bgra.len(), (frame.width * frame.height * 4) as usize);
    // The frame is the window as the compositor draws it, at its place on screen.
    assert_eq!(frame.rect(), fixture.bounds());
    // The first frame is all new.
    assert_eq!(frame.dirty, vec![frame.rect()]);
    assert!(!frame.dirty_from_system);
    assert!(!frame.time.is_zero());
    // The latest frame is there without waiting.
    assert_eq!(session.latest().expect("the latest frame").seq, frame.seq);
    assert!(session.status().is_ok());
    // It is a picture of the fixture, not a blank: the list box is white
    // with the dark text of its three items.
    let list = colors_of(&frame, fixture.control(ID_LIST)).expect("colours of the list box");
    assert_eq!(list.fill.name, "white");
    assert!(list.fill.share > 0.8);
    assert!(list.ink.is_some());
    // An idle window sends no more frames.
    let quiet = session.next(frame.seq, Duration::from_millis(400));
    assert_eq!(quiet.err().map(|e| e.code), Some(ErrorCode::Timeout));
}

#[test]
fn pressing_add_confirms_a_change_inside_the_counter_label() {
    let fixture = Fixture::start();
    let label = fixture.control(ID_COUNT);
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let before = settle(&session, 0);
    let mut detector = ChangeDetector::new();
    detector
        .feed(&before.bgra, before.width, before.height, None, 0)
        .expect("hash the first frame");

    fixture.press_add();
    let after = settle(&session, before.seq);

    // The system's dirty list, when there is one, is the hint.
    let hint = session.dirty_since(before.seq);
    if session.info().dirty_regions {
        assert!(
            after.dirty_from_system,
            "the session asked for dirty regions and the frame carries none"
        );
    }
    let found = detector
        .feed(
            &after.bgra,
            after.width,
            after.height,
            hint.as_deref(),
            1000,
        )
        .expect("hash the changed frame");
    assert!(found.swept, "a second later the whole frame is swept");
    assert!(!found.changed.is_empty(), "the press changed nothing");
    for area in &found.changed {
        assert!(
            intersects(after.screen(*area), label),
            "a change outside the counter label: {:?} (label {label:?})",
            after.screen(*area)
        );
    }
    // Pixel for pixel, everything that changed lies inside the label.
    let changed = difference(&before, &after).expect("the frames differ");
    assert!(
        contains(label, changed),
        "changed pixels {changed:?} are not inside the label {label:?}"
    );
    // And the same frame again is no change.
    let again = detector
        .feed(&after.bgra, after.width, after.height, None, 2000)
        .expect("hash again");
    assert!(again.changed.is_empty());
}

#[test]
fn recognition_reads_the_counter() {
    let fixture = Fixture::start();
    let label = fixture.control(ID_COUNT);
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let before = settle(&session, 0);
    let lines = recognise(&before, label).expect("read the label");
    assert_eq!(
        lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        vec!["Count: 0"]
    );

    fixture.press_add();
    let after = settle(&session, before.seq);
    let ocr = Recogniser::new().expect("a recogniser");
    let lines = ocr.recognise(&after, label).expect("read the label");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].text, "Count: 1");
    assert_eq!(
        lines[0]
            .words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>(),
        vec!["Count:", "1"]
    );
    // Rectangles are screen coordinates inside the label.
    assert!(
        contains(label, lines[0].rect),
        "{:?} is not inside {label:?}",
        lines[0].rect
    );
    for word in &lines[0].words {
        assert!(contains(lines[0].rect, word.rect));
    }
    // The same pixels are not read twice.
    let reads = ocr.stats().reads;
    assert_eq!(
        ocr.recognise(&after, label).expect("read the label again"),
        lines
    );
    assert_eq!(ocr.stats().reads, reads);
    assert_eq!(ocr.stats().cache_hits, 1);
    // The whole window reads too, with the label's line in the same place.
    let all = ocr
        .recognise(&after, after.rect())
        .expect("read the window");
    let counter = all
        .iter()
        .find(|l| l.text == "Count: 1")
        .expect("the counter in the whole window");
    assert!(contains(label, counter.rect));
    assert!(all.iter().any(|l| l.text == "DeskHawk Fixture"));
    assert!(all.iter().any(|l| l.text == "Open dialog"));
}

#[test]
fn the_button_has_a_grey_fill() {
    let fixture = Fixture::start();
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let frame = settle(&session, 0);
    let colors = colors_of(&frame, fixture.control(ID_ADD)).expect("colours of the button");
    // The face of a button is a light, neutral grey: #E1E1E1 with visual
    // styles, #F0F0F0 without. The shared colour names call the lightest
    // greys "white" (anything lighter than 92%), so the value is checked.
    let rgb =
        u32::from_str_radix(colors.fill.hex.trim_start_matches('#'), 16).expect("a hex colour");
    let (r, g, b) = ((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    assert!(
        r.abs_diff(g) <= 6 && g.abs_diff(b) <= 6,
        "the button's fill {} is not a grey",
        colors.fill.hex
    );
    assert!(
        (200..=246).contains(&g),
        "the button's fill {} is not a light grey",
        colors.fill.hex
    );
    assert!(
        colors.fill.name == "light grey" || colors.fill.name == "white",
        "the button's fill is named {}",
        colors.fill.name
    );
    assert!(colors.fill.share > 0.5);
    // The ink is the button's edge or its label: a darker neutral colour,
    // and far less of it than of the fill.
    let ink = colors.ink.expect("the button has a second colour");
    assert!(
        ["black", "dark grey", "grey"].contains(&ink.name.as_str()),
        "the ink is {} {}",
        ink.hex,
        ink.name
    );
    assert!(ink.share < 0.2);
    eprintln!(
        "button: fill {} {} {:.2}, ink {} {} {:.3}",
        colors.fill.hex, colors.fill.name, colors.fill.share, ink.hex, ink.name, ink.share
    );
}

#[test]
fn the_fixture_is_split_into_regions() {
    let fixture = Fixture::start();
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let frame = settle(&session, 0);
    let regions = segment(&frame, frame.rect()).expect("regions of the window");
    assert!(!regions.is_empty() && regions.len() <= 200);
    assert_eq!(
        regions,
        segment(&frame, frame.rect()).expect("regions again")
    );
    // The counter label is marks on a background.
    let label = fixture.control(ID_COUNT);
    assert!(
        regions
            .iter()
            .any(|r| r.kind == RegionKind::Text && intersects(r.rect, label)),
        "no text region at the counter label"
    );
    // The inside of the list box is one flat white block.
    let list = fixture.control(ID_LIST);
    assert!(regions.iter().any(|r| r.kind == RegionKind::Flat
        && r.colors.fill.name == "white"
        && intersects(r.rect, list)));
    for region in &regions {
        assert!(contains(frame.rect(), region.rect));
    }
}

#[test]
fn the_watcher_reports_one_text_change() {
    let fixture = Fixture::start();
    let label = fixture.control(ID_COUNT);
    let watcher = SurfaceWatcher::start(fixture.hwnd).expect("a watcher for the fixture");
    watcher.text_available().expect("text recognition");
    watcher
        .wait_ready(Duration::from_secs(15))
        .expect("the first reading");

    let items = watcher.items();
    let counter = items
        .iter()
        .find(|i| i.text == "Count: 0")
        .expect("the counter among the items");
    assert_eq!(counter.kind, ItemKind::Text);
    assert!(
        contains(label, counter.rect),
        "{:?} is not inside {label:?}",
        counter.rect
    );
    assert!(items.iter().any(|i| i.text == "Add"));
    assert!(items.iter().any(|i| i.text == "Open dialog"));
    // The first reading is reported as additions.
    let first = watcher.changes(0);
    assert_eq!(first.len(), items.len());
    assert!(first
        .iter()
        .all(|c| matches!(c.kind, SurfaceChangeKind::Added { .. })));

    // Let the sweep that follows the first frames pass, then press.
    std::thread::sleep(Duration::from_millis(700));
    let since = watcher.seq();
    assert_eq!(
        since,
        first.len() as u64,
        "something changed while the fixture was idle"
    );
    fixture.press_add();
    let got = watcher.wait_changes(since, Duration::from_secs(5));
    assert!(!got.is_empty(), "no change was reported");
    std::thread::sleep(Duration::from_millis(900));
    let changes = watcher.changes(since);
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(
        changes[0].kind,
        SurfaceChangeKind::TextChanged {
            id: counter.id,
            from: "Count: 0".into(),
            to: "Count: 1".into()
        }
    );
    assert!(changes[0].seq > since && changes[0].t_ms > 0);
    // The item kept its id and its place.
    let now = watcher.items();
    let same = now
        .iter()
        .find(|i| i.id == counter.id)
        .expect("the counter is still an item");
    assert_eq!(same.text, "Count: 1");
    assert!(contains(label, same.rect));
    assert_eq!(now.len(), items.len());

    // Nothing changes: the watcher hashes nothing and reads nothing.
    let idle = watcher.stats();
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(
        watcher.stats(),
        idle,
        "the watcher worked while the fixture was idle"
    );
    assert_eq!(watcher.seq(), changes[0].seq);
    assert!(watcher.status().is_ok());
}

#[test]
fn the_watcher_ends_when_the_window_closes() {
    let mut fixture = Fixture::start();
    let watcher = SurfaceWatcher::start(fixture.hwnd).expect("a watcher for the fixture");
    watcher
        .wait_ready(Duration::from_secs(15))
        .expect("the first reading");
    fixture.stop();
    let until = Instant::now() + Duration::from_secs(6);
    while watcher.status().is_ok() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        watcher.status().err().map(|e| e.code),
        Some(ErrorCode::NotFound)
    );
    // Its last reading stays available.
    assert!(!watcher.changes(0).is_empty());
}

#[test]
fn the_session_ends_when_the_window_closes() {
    let mut fixture = Fixture::start();
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let frame = settle(&session, 0);
    fixture.stop();
    let started = Instant::now();
    let mut seq = frame.seq;
    let end = loop {
        match session.next(seq, Duration::from_secs(6)) {
            // A last frame may still be on its way.
            Ok(late) => seq = late.seq,
            Err(e) => break e,
        }
    };
    assert_eq!(end.code, ErrorCode::NotFound, "{end}");
    assert!(started.elapsed() < Duration::from_secs(6));
    assert_eq!(
        session.status().err().map(|e| e.code),
        Some(ErrorCode::NotFound)
    );
    // The last frame stays readable.
    assert!(session.latest().is_some());
}

#[test]
fn a_stopped_session_wakes_its_waiter_and_drops_cleanly() {
    let fixture = Fixture::start();
    for _ in 0..3 {
        let session =
            CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
        let frame = settle(&session, 0);
        let stopper = session.stopper();
        let waiter = std::thread::spawn(move || {
            let started = Instant::now();
            let end = session.next(frame.seq, Duration::from_secs(10));
            (end.err().map(|e| e.code), started.elapsed())
        });
        std::thread::sleep(Duration::from_millis(100));
        stopper.stop();
        let (code, waited) = waiter.join().expect("the waiting thread");
        assert_eq!(code, Some(ErrorCode::Refused));
        assert!(
            waited < Duration::from_secs(2),
            "the waiter slept {waited:?} after the stop"
        );
    }
    // A window that is not there is an error, not a panic.
    assert_eq!(
        CaptureSession::for_window(0).err().map(|e| e.code),
        Some(ErrorCode::NotFound)
    );
    assert_eq!(
        CaptureSession::for_monitor(0).err().map(|e| e.code),
        Some(ErrorCode::NotFound)
    );
    assert_eq!(
        SurfaceWatcher::start(0).err().map(|e| e.code),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn frames_keep_coming_after_the_device_is_rebuilt() {
    let fixture = Fixture::start();
    let label = fixture.control(ID_COUNT);
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let before = settle(&session, 0);
    assert_eq!(session.rebuilds(), 0);

    // The next frame finds the device "lost" and rebuilds it.
    session.debug_lose_device();
    fixture.press_add();
    let until = Instant::now() + FRAME_WAIT;
    while session.rebuilds() == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        session.rebuilds(),
        1,
        "status {:?}, latest frame {:?} after frame {}",
        session.status(),
        session.latest().map(|f| f.seq),
        before.seq
    );
    assert!(session.status().is_ok());

    // Frames come from the new device and show the fixture as it is now:
    // the same picture as before but for the counter.
    let rebuilt = settle(&session, before.seq);
    assert!(session.status().is_ok());
    assert_eq!(rebuilt.rect(), before.rect());
    let changed = difference(&before, &rebuilt).expect("the counter changed");
    assert!(
        contains(label, changed),
        "changed pixels {changed:?} are not inside the label {label:?}"
    );
    // And they keep coming.
    fixture.press_add();
    let after = settle(&session, rebuilt.seq);
    assert!(after.seq > rebuilt.seq);
    let changed = difference(&rebuilt, &after).expect("the counter changed again");
    assert!(contains(label, changed));
    assert_eq!(session.rebuilds(), 1);
    assert!(session.status().is_ok());
    // A second loss after frames came is one more rebuild, not the end.
    session.debug_lose_device();
    fixture.press_add();
    let until = Instant::now() + FRAME_WAIT;
    while session.rebuilds() == 1 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        session.rebuilds(),
        2,
        "status {:?}, latest frame {:?} after frame {}",
        session.status(),
        session.latest().map(|f| f.seq),
        after.seq
    );
    let last = settle(&session, after.seq);
    assert!(contains(
        label,
        difference(&after, &last).expect("the counter changed a third time")
    ));
}

#[test]
fn frames_follow_the_window_when_it_changes_size_and_place() {
    let fixture = Fixture::start();
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let before = settle(&session, 0);
    assert_eq!(before.rect(), fixture.bounds());

    fixture.grow(60, 40);
    let grown = settle(&session, before.seq);
    assert!(session.status().is_ok());
    assert_eq!(
        (grown.width, grown.height),
        (before.width + 60, before.height + 40)
    );
    assert_eq!(grown.rect(), fixture.bounds());
    assert_eq!(grown.bgra.len(), (grown.width * grown.height * 4) as usize);
    // The controls are where they were, and still read.
    let label = fixture.control(ID_COUNT);
    let lines = recognise(&grown, label).expect("read the label");
    assert_eq!(
        lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        vec!["Count: 0"]
    );

    fixture.grow(-60, -40);
    let back = settle(&session, grown.seq);
    assert_eq!(back.rect(), before.rect());
    assert!(
        difference(&before, &back).is_none(),
        "the window looks different after growing and shrinking back"
    );

    // A window that only moves sends no frame; the next frame knows the new place.
    fixture.shift(30, 20);
    fixture.press_add();
    let moved = settle(&session, back.seq);
    assert_eq!(moved.rect(), fixture.bounds());
    assert_eq!((moved.x, moved.y), (before.x + 30, before.y + 20));
    let lines = recognise(&moved, fixture.control(ID_COUNT)).expect("read the label");
    assert_eq!(
        lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        vec!["Count: 1"]
    );
}

#[test]
fn the_watcher_follows_a_window_that_changes_size_and_place() {
    let fixture = Fixture::start();
    let watcher = SurfaceWatcher::start(fixture.hwnd).expect("a watcher for the fixture");
    watcher
        .wait_ready(Duration::from_secs(15))
        .expect("the first reading");
    std::thread::sleep(Duration::from_millis(700));
    let label = fixture.control(ID_COUNT);
    let before = watcher.items();
    let counter = before
        .iter()
        .find(|i| i.text == "Count: 0")
        .expect("the counter among the items")
        .clone();
    assert!(contains(label, counter.rect));

    // A move changes no pixel: no change is reported, and the items are
    // where the window now is.
    let since = watcher.seq();
    fixture.shift(40, 30);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(watcher.changes(since), vec![]);
    let moved = watcher.items();
    let same = moved
        .iter()
        .find(|i| i.id == counter.id)
        .expect("the counter is still an item");
    assert_eq!(
        (same.rect.x, same.rect.y),
        (counter.rect.x + 40, counter.rect.y + 30)
    );
    assert!(contains(fixture.control(ID_COUNT), same.rect));

    // A new size is read again; what stayed in place keeps its id and its text.
    fixture.grow(60, 40);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(watcher.status().is_ok());
    let grown = watcher.items();
    let same = grown
        .iter()
        .find(|i| i.id == counter.id)
        .expect("the counter kept its id");
    assert_eq!(same.text, "Count: 0");
    assert!(contains(fixture.control(ID_COUNT), same.rect));
    for change in watcher.changes(since) {
        assert!(
            !matches!(change.kind, SurfaceChangeKind::TextChanged { .. }),
            "a text change from a resize: {change:?}"
        );
    }
}

#[test]
fn a_screen_grab_shows_the_same_pixels_as_the_live_frame() {
    let fixture = Fixture::start();
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let frame = settle(&session, 0);
    let button = fixture.control(ID_ADD);
    // A screen grab holds whatever is on screen. Take it only where the
    // fixture is in front, and only as large as its own button.
    if !fixture.shows_at(button) {
        eprintln!("skipped: another window covers the fixture's button, so nothing was grabbed");
        return;
    }
    let grabbed = grab(button).expect("grab the button");
    assert_eq!(grabbed.rect(), button);
    assert_eq!(grabbed.seq, 0);
    let (live, w, h) = frame.rgb(button).expect("the button in the live frame");
    let (still, gw, gh) = grabbed.rgb(button).expect("the button in the grab");
    assert_eq!((w, h), (gw, gh));
    // The same place on screen gives the same picture, so the frame's
    // screen position is right to the pixel.
    let differing = live
        .chunks_exact(3)
        .zip(still.chunks_exact(3))
        .filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 8))
        .count();
    assert!(
        differing * 100 <= (w * h) as usize,
        "{differing} of {} pixels differ between the grab and the live frame",
        w * h
    );
    // A rectangle on no screen is an error.
    assert_eq!(
        grab(Rect::new(-90_000, -90_000, 10, 10))
            .err()
            .map(|e| e.code),
        Some(ErrorCode::Invalid)
    );
    assert_eq!(
        grab(Rect::new(0, 0, 0, 0)).err().map(|e| e.code),
        Some(ErrorCode::Invalid)
    );
}

#[test]
fn capabilities_say_what_this_pc_can_do() {
    let caps = capabilities();
    assert!(caps.capture);
    assert_eq!(caps.ocr, !caps.ocr_languages.is_empty());
    // After a session has run, the answers are what the system really allowed.
    let fixture = Fixture::start();
    let session =
        CaptureSession::for_window(fixture.hwnd).expect("a capture session for the fixture");
    let info = session.info();
    let seen = capabilities();
    assert_eq!(
        (seen.cursor_off, seen.border_off, seen.dirty_regions),
        (info.cursor_off, info.border_off, info.dirty_regions)
    );
    // Everything that is not available is named.
    let lacking = [
        !seen.cursor_off,
        !seen.border_off,
        !seen.dirty_regions,
        !seen.ocr,
    ]
    .iter()
    .filter(|missing| **missing)
    .count();
    assert_eq!(seen.missing.len(), lacking, "{:?}", seen.missing);
    eprintln!("capabilities: {seen:?}");
}
