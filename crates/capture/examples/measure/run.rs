//! The measurements themselves; Windows only.

#[path = "../../tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Fixture, ID_ADD, ID_COUNT, ID_LIST};
use deskhawk_capture::ocr::Recogniser;
use deskhawk_capture::tiles::ChangeDetector;
use deskhawk_capture::{
    capabilities, colors_of, CaptureSession, Frame, SurfaceChangeKind, SurfaceWatcher,
};
use deskhawk_core::Rect;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

const RUNS: usize = 20;
const WAIT: Duration = Duration::from_secs(5);

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        return f64::NAN;
    }
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

fn range(values: &[f64]) -> String {
    let low = values.iter().copied().fold(f64::INFINITY, f64::min);
    let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    format!("{low:.2} to {high:.2}")
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// The system's own clock, the one frame times are counted on.
fn system_time() -> Option<Duration> {
    let (mut ticks, mut per_second) = (0i64, 0i64);
    // SAFETY: both calls fill the integer they are given.
    unsafe {
        QueryPerformanceCounter(&mut ticks).ok()?;
        QueryPerformanceFrequency(&mut per_second).ok()?;
    }
    (per_second > 0 && ticks >= 0)
        .then(|| Duration::from_secs_f64(ticks as f64 / per_second as f64))
}

/// Processor time this process has used, in user and kernel mode.
fn cpu_time() -> Option<Duration> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: the pseudo handle of this process, and four values for the call to fill.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    Some(Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
}

/// Take frames until none has come for 150 ms; the last one.
fn drain(session: &CaptureSession, mut latest: Arc<Frame>) -> Arc<Frame> {
    while let Ok(newer) = session.next(latest.seq, Duration::from_millis(150)) {
        latest = newer;
    }
    latest
}

/// Wait for a frame newer than `after_seq`, then for the picture to rest.
fn settle(session: &CaptureSession, after_seq: u64) -> Result<Arc<Frame>, deskhawk_core::Error> {
    Ok(drain(session, session.next(after_seq, WAIT)?))
}

pub fn main() {
    if let Err(e) = run() {
        eprintln!("measure: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), deskhawk_core::Error> {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    // The fixture closes by itself after ten minutes, whatever happens here.
    let fixture = Fixture::start_for(260, 180, 600);
    let label = fixture.control(ID_COUNT);
    let mut count = 0u32;

    // 1. Time to first frame: from asking for a session to holding a frame.
    let mut first_frame = Vec::new();
    let mut size = (0, 0);
    for _ in 0..RUNS {
        let started = Instant::now();
        let session = CaptureSession::for_window(fixture.hwnd)?;
        let frame = session.next(0, WAIT)?;
        first_frame.push(ms(started.elapsed()));
        size = (frame.width, frame.height);
        drop(session);
    }

    // 2. A change on screen to a confirmed change. The frame's own time is
    // the system's time for the changed picture; the change is confirmed
    // when the tile hashes of the dirty area say so. The system stamps a
    // frame with the time it is due on screen, so the difference can be
    // below zero: confirmed before the picture was due.
    let session = CaptureSession::for_window(fixture.hwnd)?;
    let mut frame = settle(&session, 0)?;
    let clock = Instant::now();
    let mut detector = ChangeDetector::new();
    detector.feed(&frame.bgra, frame.width, frame.height, None, 0)?;
    let (mut on_screen, mut from_press, mut hashing, mut hashed) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for _ in 0..RUNS {
        frame = drain(&session, frame);
        detector.feed(
            &frame.bgra,
            frame.width,
            frame.height,
            None,
            clock.elapsed().as_millis() as u64,
        )?;
        let pressed = Instant::now();
        fixture.press_add();
        count += 1;
        loop {
            let next = session.next(frame.seq, WAIT)?;
            let hint = if next.dirty_from_system {
                session.dirty_since(frame.seq)
            } else {
                None
            };
            let before = Instant::now();
            let found = detector.feed(
                &next.bgra,
                next.width,
                next.height,
                hint.as_deref(),
                clock.elapsed().as_millis() as u64,
            )?;
            let confirmed = Instant::now();
            frame = next;
            if found.changed.is_empty() {
                continue;
            }
            hashing.push(ms(confirmed - before));
            hashed.push(found.tiles_hashed as f64);
            from_press.push(ms(confirmed - pressed));
            if let Some(now) = system_time() {
                on_screen.push((now.as_secs_f64() - frame.time.as_secs_f64()) * 1000.0);
            }
            break;
        }
    }

    // 3. Recognition of a changed region: the counter label after a press.
    // A new recogniser each run, so nothing comes from its cache.
    let (mut region, mut region_right) = (Vec::new(), 0);
    for _ in 0..RUNS {
        fixture.press_add();
        count += 1;
        frame = settle(&session, frame.seq)?;
        let ocr = Recogniser::new()?;
        let started = Instant::now();
        let lines = ocr.recognise(&frame, label)?;
        region.push(ms(started.elapsed()));
        if lines.len() == 1 && lines[0].text == format!("Count: {count}") {
            region_right += 1;
        }
    }

    // 4. Recognition of the whole fixture window.
    let (mut whole, mut whole_lines) = (Vec::new(), 0);
    for _ in 0..RUNS {
        let ocr = Recogniser::new()?;
        let started = Instant::now();
        let lines = ocr.recognise(&frame, frame.rect())?;
        whole.push(ms(started.elapsed()));
        whole_lines = lines.len();
    }
    // The same pixels again are answered from the cache.
    let ocr = Recogniser::new()?;
    ocr.recognise(&frame, frame.rect())?;
    let mut cached = Vec::new();
    for _ in 0..RUNS {
        let started = Instant::now();
        ocr.recognise(&frame, frame.rect())?;
        cached.push(ms(started.elapsed()));
    }

    // 5. colors_of for 20 rectangles: the controls, and a grid over the window.
    let mut rects: Vec<Rect> = [
        ID_ADD, ID_COUNT, 201, 103, 104, 105, 106, ID_LIST, 202, 108, 109,
    ]
    .iter()
    .map(|id| fixture.control(*id))
    .collect();
    let whole_rect = frame.rect();
    for i in 0..9 {
        let (col, row) = (i % 3, i / 3);
        rects.push(Rect::new(
            whole_rect.x + col * whole_rect.w / 3,
            whole_rect.y + row * whole_rect.h / 3,
            whole_rect.w / 3,
            whole_rect.h / 3,
        ));
    }
    let mut colours = Vec::new();
    for _ in 0..RUNS {
        let started = Instant::now();
        for rect in &rects {
            colors_of(&frame, *rect)?;
        }
        colours.push(ms(started.elapsed()));
    }
    drop(session);

    // 6. The watcher: a press to its reported text change, then its cost
    // while the fixture is idle.
    let watcher = SurfaceWatcher::start(fixture.hwnd)?;
    watcher.wait_ready(Duration::from_secs(15))?;
    std::thread::sleep(Duration::from_millis(800));
    let items = watcher.items().len();
    let (mut reported, mut one_change) = (Vec::new(), 0);
    for _ in 0..RUNS {
        let since = watcher.seq();
        let pressed = Instant::now();
        fixture.press_add();
        count += 1;
        let changes = watcher.wait_changes(since, WAIT);
        if !changes.is_empty() {
            reported.push(ms(pressed.elapsed()));
        }
        std::thread::sleep(Duration::from_millis(700));
        let all = watcher.changes(since);
        if all.len() == 1
            && matches!(&all[0].kind, SurfaceChangeKind::TextChanged { to, .. } if *to == format!("Count: {count}"))
        {
            one_change += 1;
        }
    }
    std::thread::sleep(Duration::from_secs(1));
    let mut idle = Vec::new();
    let stats_before = watcher.stats();
    for _ in 0..RUNS {
        let (Some(cpu_before), started) = (cpu_time(), Instant::now()) else {
            break;
        };
        std::thread::sleep(Duration::from_secs(5));
        let Some(cpu_after) = cpu_time() else { break };
        idle.push(
            cpu_after.saturating_sub(cpu_before).as_secs_f64() / started.elapsed().as_secs_f64()
                * 100.0,
        );
    }
    let stats_after = watcher.stats();
    watcher.status()?;
    drop(watcher);

    println!("deskhawk-capture measurements, {profile} build, fixture window {}x{} px, medians of {RUNS} runs", size.0, size.1);
    println!(
        "time to first frame:                  {:8.2} ms  ({})",
        median(first_frame.clone()),
        range(&first_frame)
    );
    println!("change on screen to confirmed change: {:8.2} ms  ({}; from the frame's system time, below zero is before it)", median(on_screen.clone()), range(&on_screen));
    println!(
        "  press to confirmed change:          {:8.2} ms  ({})",
        median(from_press.clone()),
        range(&from_press)
    );
    println!(
        "  of which hashing:                   {:8.3} ms  ({} tiles hashed)",
        median(hashing),
        median(hashed)
    );
    println!("recognition of a changed region:      {:8.2} ms  ({}; label {}x{} px, {region_right} of {RUNS} read right)", median(region.clone()), range(&region), label.w, label.h);
    println!(
        "recognition of the whole fixture:     {:8.2} ms  ({}; {whole_lines} lines)",
        median(whole.clone()),
        range(&whole)
    );
    println!(
        "  the same pixels again, from cache:  {:8.3} ms",
        median(cached)
    );
    println!(
        "colors_of for 20 rectangles:          {:8.2} ms  ({})",
        median(colours.clone()),
        range(&colours)
    );
    println!("watcher, press to reported change:    {:8.2} ms  ({}; {} items, one text change in {one_change} of {RUNS})", median(reported.clone()), range(&reported), items);
    println!(
        "watcher idle CPU over 5 s:            {:8.3} %   ({}; of one core, whole process)",
        median(idle.clone()),
        range(&idle)
    );
    println!(
        "  while idle: {} frames, {} tiles hashed, {} regions read, {} timed sweeps",
        stats_after.frames - stats_before.frames,
        stats_after.tiles_hashed - stats_before.tiles_hashed,
        stats_after.regions_read - stats_before.regions_read,
        stats_after.timed_sweeps - stats_before.timed_sweeps
    );
    println!("capabilities: {:?}", capabilities());
    Ok(())
}
