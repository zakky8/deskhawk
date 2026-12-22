//! A tester's console for the macOS backend. `TESTING.md` lists what to type
//! and what each command should print.
//!
//! One command per line on standard input, or each command as one quoted
//! argument: `cargo run --example mac_probe -- "status" "windows"`.
//!
//! Titles, names and values are shown as lengths only until `names on` is
//! typed, so a run over a desktop with private windows prints none of their
//! text. Nothing is written to a file except the picture `look ... <file>`
//! is asked to save.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::Arc;

use deskhawk_core::{
    Change, ChangeKind, Desktop, Element, LookTarget, MouseButton, Query, Rect, Scope, SeeOptions,
    Step, StepResult, Target, WaitUntil, WindowInfo, WindowSel,
};
use deskhawk_mac::{MacConfig, MacDesktop};

const HELP: &str = "\
status | windows | names on|off | quit
see <window> [all|text] [max]          window: focused | <id> | title:<text>
find <window|any> <text> [role]
click <ref|x,y> [left|right|middle] [count]
invoke <ref> | select <ref> | toggle <ref> [on|off] | expand <ref> [close]
set <ref> <text> | type <text> | typeinto <ref> <text> | key <chord>
scroll <ref|x,y> <dx> <dy> | focus <window> | open <target>
changes [since] | wait <ms> | waittext <window> <text> <ms>
later <ms> <command>                   run a command after a pause, hands off
look screen|<ref>|window:<window>|<x,y,w,h> [max_px] [file.png]
stop";

struct Probe {
    desk: Arc<MacDesktop>,
    names: bool,
    seq: u64,
}

fn rect(r: &Rect) -> String {
    format!("{},{} {}x{}", r.x, r.y, r.w, r.h)
}

fn window_sel(word: &str) -> Result<WindowSel, String> {
    if word == "focused" {
        return Ok(WindowSel::Focused);
    }
    if word == "any" {
        return Ok(WindowSel::All);
    }
    if let Some(title) = word.strip_prefix("title:") {
        return Ok(WindowSel::Title(title.to_string()));
    }
    word.parse::<u64>()
        .map(WindowSel::Id)
        .map_err(|_| format!("\"{word}\" is not a window: use focused, an id, or title:<text>"))
}

fn target(word: &str) -> Result<Target, String> {
    match word.split_once(',') {
        Some((x, y)) => match (x.parse(), y.parse()) {
            (Ok(x), Ok(y)) => Ok(Target::Point { x, y }),
            _ => Err(format!("\"{word}\" is not a point: use x,y")),
        },
        None => Ok(Target::Ref(word.to_string())),
    }
}

fn number<T: std::str::FromStr>(word: Option<&str>, what: &str) -> Result<T, String> {
    let word = word.ok_or_else(|| format!("{what} is missing"))?;
    word.parse()
        .map_err(|_| format!("\"{word}\" is not a number ({what})"))
}

fn kind_name(kind: &ChangeKind) -> &'static str {
    match kind {
        ChangeKind::WindowOpened { .. } => "window_opened",
        ChangeKind::WindowClosed { .. } => "window_closed",
        ChangeKind::WindowFocused { .. } => "window_focused",
        ChangeKind::WindowTitle { .. } => "window_title",
        ChangeKind::WindowMoved { .. } => "window_moved",
        ChangeKind::WindowMinimized => "window_minimized",
        ChangeKind::WindowRestored => "window_restored",
        ChangeKind::ElementAdded { .. } => "element_added",
        ChangeKind::ElementRemoved { .. } => "element_removed",
        ChangeKind::ElementChanged { .. } => "element_changed",
        ChangeKind::FocusMoved { .. } => "focus_moved",
        ChangeKind::Rebuilt { .. } => "rebuilt",
        ChangeKind::Note { .. } => "note",
    }
}

impl Probe {
    /// A piece of the person's text, or only its length.
    fn text(&self, s: &str) -> String {
        if self.names {
            format!("\"{s}\"")
        } else {
            format!("({} chars)", s.chars().count())
        }
    }

    fn window(&self, w: &WindowInfo) -> String {
        format!(
            "window {} pid {} rect {} focused={} minimized={} accessible={} title {} app {}",
            w.id,
            w.pid,
            rect(&w.rect),
            w.focused,
            w.minimized,
            w.accessible,
            self.text(&w.title),
            self.text(&w.app)
        )
    }

    fn element(&self, e: &Element) -> String {
        let value = match &e.value {
            Some(v) => self.text(v),
            None => "-".to_string(),
        };
        format!(
            "{}{} {} name {} value {} rect {} enabled={} focused={} offscreen={} password={} states [{}] actions [{}]",
            "  ".repeat(e.depth as usize),
            e.r,
            e.role,
            self.text(&e.name),
            value,
            rect(&e.rect),
            e.enabled,
            e.focused,
            e.offscreen,
            e.password,
            e.states.join(","),
            e.actions.join(",")
        )
    }

    fn changes(&self, changes: &[Change]) {
        let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
        for change in changes {
            *counts.entry(kind_name(&change.kind)).or_default() += 1;
        }
        let summary: Vec<String> = counts
            .iter()
            .map(|(kind, n)| format!("{kind}={n}"))
            .collect();
        println!("  {} changes: {}", changes.len(), summary.join(" "));
        if self.names {
            for change in changes {
                println!(
                    "  #{} t={}ms window {} {:?}",
                    change.seq, change.t_ms, change.window, change.kind
                );
            }
        }
    }

    fn results(&self, results: &[StepResult]) {
        for r in results {
            println!(
                "step {} effect={:?} route={} error={:?} ms={:.1} echo {} detail {}",
                r.index,
                r.effect,
                r.route,
                r.error,
                r.ms,
                self.text(&r.step),
                self.text(&r.detail)
            );
            self.changes(&r.changes);
        }
    }

    fn act(&self, step: Step) {
        self.results(&self.desk.act(&[step], true));
    }

    fn run(&mut self, line: &str) -> Result<bool, String> {
        let mut words = line.split_whitespace();
        let Some(command) = words.next() else {
            return Ok(true);
        };
        // The text after the command and `skip` more words, spaces kept.
        let rest = |skip: usize| -> String {
            let mut s = line.trim_start();
            for _ in 0..=skip {
                s = s.trim_start();
                s = s
                    .split_once(char::is_whitespace)
                    .map(|(_, tail)| tail)
                    .unwrap_or("");
            }
            s.trim().to_string()
        };
        let fail = |e: deskhawk_core::Error| format!("error {:?}: {}", e.code, e.message);

        match command {
            "quit" | "exit" => return Ok(false),
            "help" => println!("{HELP}"),
            "later" => {
                let ms = number(words.next(), "ms")?;
                std::thread::sleep(std::time::Duration::from_millis(ms));
                return self.run(&rest(1));
            }
            "names" => {
                self.names = words.next() == Some("on");
                println!("names {}", if self.names { "on" } else { "off" });
            }
            "status" => {
                let s = self.desk.status();
                println!(
                    "version {} platform {} state {:?} seq {} tracked_windows {}",
                    s.version, s.platform, s.state, s.seq, s.tracked_windows
                );
                println!("capabilities [{}]", s.capabilities.join(","));
                println!("reason {}", s.reason.as_deref().unwrap_or("-"));
            }
            "windows" => {
                let started = std::time::Instant::now();
                let list = self.desk.windows().map_err(fail)?;
                println!(
                    "{} windows in {:.1} ms, front to back",
                    list.len(),
                    started.elapsed().as_secs_f64() * 1000.0
                );
                for w in &list {
                    println!("{}", self.window(w));
                }
            }
            "see" => {
                let sel = window_sel(words.next().unwrap_or("focused"))?;
                let mut opts = SeeOptions::default();
                for word in words {
                    match word {
                        "all" => opts.scope = Scope::All,
                        "text" => opts.scope = Scope::Text,
                        n => opts.max = number(Some(n), "max")?,
                    }
                }
                let snap = self.desk.see(&sel, &opts).map_err(fail)?;
                println!("{}", self.window(&snap.window));
                println!(
                    "generation {} shown {} total {} truncated={} has_tree={} read_ms {:.1}",
                    snap.generation,
                    snap.elements.len(),
                    snap.total,
                    snap.truncated,
                    snap.has_tree,
                    snap.read_ms
                );
                let mut roles: BTreeMap<&str, usize> = BTreeMap::new();
                for e in &snap.elements {
                    *roles.entry(e.role.as_str()).or_default() += 1;
                }
                let summary: Vec<String> = roles
                    .iter()
                    .map(|(role, n)| format!("{role}={n}"))
                    .collect();
                println!("roles: {}", summary.join(" "));
                println!(
                    "passwords: {} (with a value: {})",
                    snap.elements.iter().filter(|e| e.password).count(),
                    snap.elements
                        .iter()
                        .filter(|e| e.password && e.value.is_some())
                        .count()
                );
                for e in &snap.elements {
                    println!("{}", self.element(e));
                }
            }
            "find" => {
                let window = window_sel(
                    words
                        .next()
                        .ok_or("find needs a window (or any) and a text")?,
                )?;
                let text = words.next().ok_or("find needs a text")?.to_string();
                let role = words.next().map(str::to_string);
                let hits = self
                    .desk
                    .find(&Query { text, role, window }, 20)
                    .map_err(fail)?;
                println!("{} hits", hits.len());
                for hit in &hits {
                    println!(
                        "in window {}: {}",
                        hit.window.id,
                        self.element(&hit.element).trim_start()
                    );
                }
            }
            "click" => {
                let target = target(words.next().ok_or("click needs a ref or x,y")?)?;
                let mut button = MouseButton::Left;
                let mut count = 1u8;
                for word in words {
                    match word {
                        "left" => button = MouseButton::Left,
                        "right" => button = MouseButton::Right,
                        "middle" => button = MouseButton::Middle,
                        n => count = number(Some(n), "count")?,
                    }
                }
                self.act(Step::Click {
                    target,
                    button,
                    count,
                    with: String::new(),
                });
            }
            "invoke" => self.act(Step::Invoke {
                target: words.next().ok_or("invoke needs a ref")?.to_string(),
            }),
            "select" => self.act(Step::Select {
                target: words.next().ok_or("select needs a ref")?.to_string(),
            }),
            "toggle" => {
                let target = words.next().ok_or("toggle needs a ref")?.to_string();
                let to = words.next().map(|w| w == "on");
                self.act(Step::Toggle { target, to });
            }
            "expand" => {
                let target = words.next().ok_or("expand needs a ref")?.to_string();
                self.act(Step::Expand {
                    target,
                    open: words.next() != Some("close"),
                });
            }
            "set" => self.act(Step::Set {
                target: words
                    .next()
                    .ok_or("set needs a ref and a text")?
                    .to_string(),
                text: rest(1),
            }),
            "type" => self.act(Step::Type {
                text: rest(0),
                into: None,
            }),
            "typeinto" => self.act(Step::Type {
                into: Some(
                    words
                        .next()
                        .ok_or("typeinto needs a ref and a text")?
                        .to_string(),
                ),
                text: rest(1),
            }),
            "key" => self.act(Step::Key {
                chord: words
                    .next()
                    .ok_or("key needs a chord, like cmd+a")?
                    .to_string(),
            }),
            "scroll" => {
                let target = target(
                    words
                        .next()
                        .ok_or("scroll needs a ref or x,y, then dx and dy")?,
                )?;
                let dx = number(words.next(), "dx")?;
                let dy = number(words.next(), "dy")?;
                self.act(Step::Scroll { target, dx, dy });
            }
            "focus" => self.act(Step::Focus {
                window: window_sel(words.next().ok_or("focus needs a window")?)?,
            }),
            "open" => self.act(Step::Open { target: rest(0) }),
            "changes" => {
                let since = match words.next() {
                    Some(n) => number(Some(n), "since")?,
                    None => self.seq,
                };
                let (changes, seq) = self.desk.changes_since(since);
                println!("since {since}: seq is now {seq}");
                self.changes(&changes);
                self.seq = seq;
            }
            "wait" => {
                let ms = number(words.next(), "ms")?;
                let out = self
                    .desk
                    .wait(self.seq, &WaitUntil::AnyChange, ms)
                    .map_err(fail)?;
                println!(
                    "met={} waited_ms {} seq {}",
                    out.met, out.waited_ms, out.seq
                );
                self.changes(&out.changes);
                self.seq = out.seq;
            }
            "waittext" => {
                let window = window_sel(
                    words
                        .next()
                        .ok_or("waittext needs a window, a text and ms")?,
                )?;
                let contains = words.next().ok_or("waittext needs a text")?.to_string();
                let ms = number(words.next(), "ms")?;
                let out = self
                    .desk
                    .wait(self.seq, &WaitUntil::Text { contains, window }, ms)
                    .map_err(fail)?;
                println!(
                    "met={} waited_ms {} seq {}",
                    out.met, out.waited_ms, out.seq
                );
            }
            "look" => {
                let what = words
                    .next()
                    .ok_or("look needs screen, a ref, window:<window> or x,y,w,h")?;
                let target = if what == "screen" {
                    LookTarget::Screen
                } else if let Some(window) = what.strip_prefix("window:") {
                    LookTarget::Window(window_sel(window)?)
                } else if what.contains(',') {
                    let parts: Vec<i32> = what.split(',').filter_map(|p| p.parse().ok()).collect();
                    match parts.as_slice() {
                        [x, y, w, h] => LookTarget::Region(Rect::new(*x, *y, *w, *h)),
                        _ => return Err(format!("\"{what}\" is not a region: use x,y,w,h")),
                    }
                } else {
                    LookTarget::Element(what.to_string())
                };
                let mut max_px = 0u32;
                let mut file = None;
                for word in words {
                    match word.parse() {
                        Ok(n) => max_px = n,
                        Err(_) => file = Some(word.to_string()),
                    }
                }
                let started = std::time::Instant::now();
                let look = self.desk.look(&target, max_px).map_err(fail)?;
                println!(
                    "picture {}x{} of rect {} png {} bytes in {:.1} ms",
                    look.width,
                    look.height,
                    rect(&look.rect),
                    look.png.len(),
                    started.elapsed().as_secs_f64() * 1000.0
                );
                let colors: Vec<String> = look
                    .colors
                    .iter()
                    .map(|c| format!("{} {} {:.0}%", c.hex, c.name, c.share * 100.0))
                    .collect();
                println!("colors: {}", colors.join(", "));
                if let Some(file) = file {
                    std::fs::write(&file, &look.png)
                        .map_err(|e| format!("could not save the picture: {e}"))?;
                    println!("saved {file}");
                }
            }
            "stop" => {
                self.desk.stop("the tester typed stop");
                println!("stopped");
            }
            other => return Err(format!("\"{other}\" is not a command; type help")),
        }
        Ok(true)
    }
}

fn main() {
    let desk = match MacDesktop::start(MacConfig::default()) {
        Ok(desk) => desk,
        Err(e) => {
            eprintln!("could not start: {:?}: {}", e.code, e.message);
            std::process::exit(1);
        }
    };
    let mut probe = Probe {
        desk,
        names: false,
        seq: 0,
    };
    let from_arguments: Vec<String> = std::env::args().skip(1).collect();
    if !from_arguments.is_empty() {
        for line in from_arguments {
            println!("> {line}");
            match probe.run(&line) {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => println!("{e}"),
            }
        }
        return;
    }
    println!("{HELP}");
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match probe.run(&line) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => println!("{e}"),
        }
    }
}
