//! A small driver for trying the Linux backend by hand on a real desktop.
//! `TESTING.md` says what to run and what each command should print.
//!
//! It prints counts, kinds and timings. Titles, names and values of what is
//! on screen are printed only when `--text` is given.
//!
//!     cargo run --example linux_probe -- status
//!     cargo run --example linux_probe -- windows --text
//!     cargo run --example linux_probe -- see --window Calculator --text
//!     cargo run --example linux_probe -- invoke 7 --window Calculator

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk_core::{
    Change, ChangeKind, Desktop, Element, LookTarget, MouseButton, Query, Scope, SeeOptions, Step,
    StepResult, Target, WaitUntil, WindowSel,
};
use deskhawk_linux::LinuxConfig;

const USAGE: &str = "usage: probe <command> [arguments] [--window <part of a title>] [--text]
  status                    platform, state and capabilities
  windows                   every window, front first
  see                       read the window: element counts by role, time taken
  find <text>               elements whose name or value contains the text
  invoke <text>             the accessibility action of the best match
  click <text>              click the best match with the mouse (Wayland: its own action)
  set <text> <value>        put a value into the best match
  toggle <text>             toggle the best match
  type <string>             type into whatever has focus, after 3 seconds
  key <chord>               press a chord such as ctrl+a, after 3 seconds
  scroll <notches>          turn the wheel at the middle of the window, after 3 seconds
  focus                     bring the window to the front
  open <target>             open a file, folder or URL
  look <file.png>           save a picture of the window, or of the screen without --window
  watch <seconds>           print what changes, as it happens
  guard <seconds>           print the state every 250 ms: move the mouse, press the stop key";

struct Args {
    words: Vec<String>,
    window: WindowSel,
    text: bool,
}

fn parse() -> Args {
    let mut words = Vec::new();
    let mut window = WindowSel::Focused;
    let mut text = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--text" => text = true,
            "--window" => window = args.next().map_or(WindowSel::Focused, WindowSel::Title),
            _ => words.push(arg),
        }
    }
    Args {
        words,
        window,
        text,
    }
}

fn shown(text: &str, show: bool) -> String {
    if show {
        format!("{text:?}")
    } else {
        format!("<{} chars>", text.chars().count())
    }
}

fn element_line(e: &Element, show: bool) -> String {
    let value = e
        .value
        .as_deref()
        .map_or(String::new(), |v| format!(" value={}", shown(v, show)));
    format!(
        "{:>6} {:<12} {}{} at {},{} {}x{} [{}]{}{}{}",
        e.r,
        e.role,
        shown(&e.name, show),
        value,
        e.rect.x,
        e.rect.y,
        e.rect.w,
        e.rect.h,
        e.actions.join(","),
        if e.enabled { "" } else { " disabled" },
        if e.offscreen { " offscreen" } else { "" },
        if e.password { " password" } else { "" },
    )
}

fn change_line(c: &Change, show: bool) -> String {
    let what = match &c.kind {
        ChangeKind::WindowOpened { title, .. } => format!("window opened {}", shown(title, show)),
        ChangeKind::WindowClosed { title, .. } => format!("window closed {}", shown(title, show)),
        ChangeKind::WindowFocused { title, .. } => format!("window focused {}", shown(title, show)),
        ChangeKind::WindowTitle { to, .. } => format!("window title now {}", shown(to, show)),
        ChangeKind::WindowMoved { rect } => format!(
            "window moved to {},{} {}x{}",
            rect.x, rect.y, rect.w, rect.h
        ),
        ChangeKind::WindowMinimized => "window minimized".to_string(),
        ChangeKind::WindowRestored => "window restored".to_string(),
        ChangeKind::ElementAdded { element } => format!(
            "added {} {} {}",
            element.r,
            element.role,
            shown(&element.name, show)
        ),
        ChangeKind::ElementRemoved { r, role, name } => {
            format!("removed {r} {role} {}", shown(name, show))
        }
        ChangeKind::ElementChanged {
            r,
            role,
            field,
            from,
            to,
            ..
        } => {
            format!(
                "changed {r} {role} {field}: {} -> {}",
                shown(from, show),
                shown(to, show)
            )
        }
        ChangeKind::FocusMoved { r, role, name } => {
            format!("focus on {r} {role} {}", shown(name, show))
        }
        ChangeKind::Rebuilt {
            added,
            removed,
            changed,
        } => format!("rebuilt: {added} added, {removed} removed, {changed} changed"),
        ChangeKind::Note { text } => format!("note {}", shown(text, show)),
    };
    format!("#{} +{} ms window {}: {what}", c.seq, c.t_ms, c.window)
}

fn print_results(results: &[StepResult], show: bool) {
    for r in results {
        println!(
            "step {}: effect {:?}, route {}, error {:?}, {:.0} ms, {} changes{}",
            r.index,
            r.effect,
            r.route,
            r.error,
            r.ms,
            r.changes.len(),
            if r.detail.is_empty() {
                String::new()
            } else {
                format!(", detail: {}", r.detail)
            }
        );
        for c in &r.changes {
            println!("    {}", change_line(c, show));
        }
    }
}

/// The ref of the element that best matches `text` in the chosen window.
fn best(desktop: &dyn Desktop, text: &str, window: &WindowSel) -> Result<String, String> {
    let hits = desktop
        .find(
            &Query {
                text: text.to_string(),
                role: None,
                window: window.clone(),
            },
            1,
        )
        .map_err(|e| e.to_string())?;
    hits.first()
        .map(|h| h.element.r.clone())
        .ok_or_else(|| "nothing matches".to_string())
}

fn countdown() {
    eprintln!("3 seconds: put the focus where the input should go, then keep your hands off");
    std::thread::sleep(Duration::from_secs(3));
}

fn run(desktop: Arc<dyn Desktop>, args: &Args) -> Result<(), String> {
    let word = |i: usize| args.words.get(i).cloned().ok_or_else(|| USAGE.to_string());
    let show = args.text;
    match word(0)?.as_str() {
        "status" => {
            let s = desktop.status();
            println!(
                "platform {}, version {}, state {:?}, reason {:?}",
                s.platform, s.version, s.state, s.reason
            );
            println!("capabilities: {}", s.capabilities.join(" "));
            println!(
                "timeline at {}, tracked windows {}",
                s.seq, s.tracked_windows
            );
        }
        "windows" => {
            let started = Instant::now();
            let windows = desktop.windows().map_err(|e| e.to_string())?;
            println!(
                "{} windows in {:.1} ms",
                windows.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            for w in windows {
                println!(
                    "id {:>3} pid {:>7} {}{}at {},{} {}x{} app {} title {}",
                    w.id,
                    w.pid,
                    if w.focused { "focused " } else { "" },
                    if w.minimized { "minimized " } else { "" },
                    w.rect.x,
                    w.rect.y,
                    w.rect.w,
                    w.rect.h,
                    shown(&w.app, show),
                    shown(&w.title, show)
                );
            }
        }
        "see" => {
            let snap = desktop
                .see(
                    &args.window,
                    &SeeOptions {
                        scope: Scope::All,
                        max: 0,
                        offscreen: true,
                    },
                )
                .map_err(|e| e.to_string())?;
            println!(
                "window {}: {} elements in {:.1} ms, truncated {}, has a tree {}",
                snap.window.id, snap.total, snap.read_ms, snap.truncated, snap.has_tree
            );
            let mut roles: BTreeMap<&str, usize> = BTreeMap::new();
            for e in &snap.elements {
                *roles.entry(e.role.as_str()).or_default() += 1;
            }
            println!(
                "by role: {}",
                roles
                    .iter()
                    .map(|(role, n)| format!("{role} {n}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let passwords = snap.elements.iter().filter(|e| e.password).count();
            let leaked = snap
                .elements
                .iter()
                .filter(|e| e.password && e.value.is_some())
                .count();
            println!(
                "password fields: {passwords}, of them with a value read: {leaked} (must be 0)"
            );
            if show {
                for e in &snap.elements {
                    println!("{}{}", "  ".repeat(e.depth as usize), element_line(e, true));
                }
            }
        }
        "find" => {
            let hits = desktop
                .find(
                    &Query {
                        text: word(1)?,
                        role: None,
                        window: args.window.clone(),
                    },
                    20,
                )
                .map_err(|e| e.to_string())?;
            println!("{} matches", hits.len());
            for h in hits {
                println!("window {} {}", h.window.id, element_line(&h.element, show));
            }
        }
        "invoke" => {
            let target = best(&*desktop, &word(1)?, &args.window)?;
            print_results(&desktop.act(&[Step::Invoke { target }], true), show);
        }
        "click" => {
            let target = best(&*desktop, &word(1)?, &args.window)?;
            print_results(
                &desktop.act(
                    &[Step::Click {
                        target: Target::Ref(target),
                        button: MouseButton::Left,
                        count: 1,
                        with: String::new(),
                    }],
                    true,
                ),
                show,
            );
        }
        "set" => {
            let target = best(&*desktop, &word(1)?, &args.window)?;
            print_results(
                &desktop.act(
                    &[Step::Set {
                        target,
                        text: word(2)?,
                    }],
                    true,
                ),
                show,
            );
        }
        "toggle" => {
            let target = best(&*desktop, &word(1)?, &args.window)?;
            print_results(
                &desktop.act(&[Step::Toggle { target, to: None }], true),
                show,
            );
        }
        "type" => {
            let text = word(1)?;
            countdown();
            print_results(&desktop.act(&[Step::Type { text, into: None }], true), show);
        }
        "key" => {
            let chord = word(1)?;
            countdown();
            print_results(&desktop.act(&[Step::Key { chord }], true), show);
        }
        "scroll" => {
            let dy: i32 = word(1)?
                .parse()
                .map_err(|_| "scroll takes a number of notches".to_string())?;
            countdown();
            let windows = desktop.windows().map_err(|e| e.to_string())?;
            let w = windows
                .iter()
                .find(|w| w.focused)
                .ok_or_else(|| "no window has the focus".to_string())?;
            let target = Target::Point {
                x: w.rect.x + w.rect.w / 2,
                y: w.rect.y + w.rect.h / 2,
            };
            print_results(
                &desktop.act(&[Step::Scroll { target, dx: 0, dy }], true),
                show,
            );
        }
        "focus" => print_results(
            &desktop.act(
                &[Step::Focus {
                    window: args.window.clone(),
                }],
                true,
            ),
            show,
        ),
        "open" => print_results(&desktop.act(&[Step::Open { target: word(1)? }], true), show),
        "look" => {
            let file = word(1)?;
            let target = match &args.window {
                WindowSel::Focused => LookTarget::Screen,
                other => LookTarget::Window(other.clone()),
            };
            let look = desktop.look(&target, 0).map_err(|e| e.to_string())?;
            std::fs::write(&file, &look.png).map_err(|e| e.to_string())?;
            println!(
                "{}x{} picture of {},{} {}x{}, {} bytes, main colours: {}",
                look.width,
                look.height,
                look.rect.x,
                look.rect.y,
                look.rect.w,
                look.rect.h,
                look.png.len(),
                look.colors
                    .iter()
                    .map(|c| c.hex.clone())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        "watch" => {
            let seconds: u64 = word(1)?
                .parse()
                .map_err(|_| "watch takes a number of seconds".to_string())?;
            // Reading a window is what makes the engine follow it.
            let snap = desktop
                .see(&args.window, &SeeOptions::default())
                .map_err(|e| e.to_string())?;
            println!(
                "following window {} ({} elements); change something in it",
                snap.window.id, snap.total
            );
            let end = Instant::now() + Duration::from_secs(seconds);
            let mut seq = desktop.status().seq;
            while Instant::now() < end {
                let left = end.saturating_duration_since(Instant::now()).as_millis() as u64;
                let waited = desktop
                    .wait(seq, &WaitUntil::AnyChange, left.min(1000))
                    .map_err(|e| e.to_string())?;
                for c in &waited.changes {
                    println!("{}", change_line(c, show));
                }
                seq = waited.seq;
            }
        }
        "guard" => {
            let seconds: u64 = word(1)?
                .parse()
                .map_err(|_| "guard takes a number of seconds".to_string())?;
            let end = Instant::now() + Duration::from_secs(seconds);
            let mut last = String::new();
            while Instant::now() < end {
                let s = desktop.status();
                let now = format!("{:?} {:?}", s.state, s.reason);
                if now != last {
                    println!("state {now}");
                    last = now;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        _ => return Err(USAGE.to_string()),
    }
    Ok(())
}

fn main() {
    let args = parse();
    if args.words.is_empty() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let desktop = match deskhawk_linux::start(LinuxConfig::default()) {
        Ok(desktop) => desktop,
        Err(e) => {
            eprintln!("start failed: {e}");
            std::process::exit(1);
        }
    };
    if let Err(message) = run(desktop, &args) {
        eprintln!("{message}");
        std::process::exit(1);
    }
}
