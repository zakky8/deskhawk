//! `deskhawk demo`: see it work without an agent and without a key.
//!
//! It opens Windows Calculator, types a small sum, reads the result back and
//! prints the command for each step with its reply. The steps go through the
//! engine host like those of `deskhawk act`, so the stop key, the app limit
//! and the pause while the person uses mouse or keyboard hold here too. It
//! never asks for a wider limit, and it closes nothing.

use std::io::Write;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::client::Door;
use crate::format::{self, plain};
use crate::shorthand::{self, Outer};
use crate::{help, parse, usage, Common, Fail};

/// The sum, what is typed for it, and what Calculator must show then. The
/// sign at the end takes the place of Enter: in another window it is a letter
/// like the others, where Enter could press a button.
const SUM: &str = "12*12";
const TYPED: &str = "12*12=";
const RESULT: &str = "144";
/// What `open` takes on every Windows, whatever its language.
const TARGET: &str = "calc";
/// The programs a Calculator window can belong to: today's, and older ones.
const APPS: [&str; 3] = ["calculatorapp", "calculator", "win32calc"];
/// The display, by its name in the program, the same in every language.
const DISPLAY: &str = "CalculatorResults";
/// How many lines of a reply are printed.
const REPLY_LINES: usize = 4;

const OPEN_ALREADY: &str = "Calculator is open already. The demo uses only a Calculator that it opened itself: please close yours and run `deskhawk demo` again.";

/// Goes after every message that ends the demo once its Calculator was seen:
/// the next run would refuse that one as open already.
const LEFT_OPEN: &str =
    "If the Calculator of this demo is still open, close it before you run the demo again.";

const NEXT: &str = "
Next:
  Claude Code:              deskhawk skill --install claude
  An app that speaks MCP:   https://zakky8.github.io/deskhawk/mcp.html
  Every command:            https://zakky8.github.io/deskhawk/commands.html
";

/// The engine host, as far as the demo needs it.
trait Host {
    fn tool(&mut self, name: &str, arguments: Value) -> Result<Value, Fail>;
    /// The installed programs whose name holds `text`.
    fn programs(&mut self, text: &str) -> Result<Value, Fail>;
}

impl Host for Door {
    fn tool(&mut self, name: &str, arguments: Value) -> Result<Value, Fail> {
        self.call(name, arguments)
    }

    fn programs(&mut self, text: &str) -> Result<Value, Fail> {
        self.request("deskhawk/apps", json!({ "text": text }))
            .map_err(Fail::Runtime)
    }
}

struct Times {
    /// Between the first lines and the first step. Longer than the engine
    /// waits after the Enter key that started the demo.
    intro: Duration,
    /// Between two steps, so that the person can follow.
    beat: Duration,
    /// Between two looks at something that is waited for.
    poll: Duration,
    /// How long a step waits for the person.
    person: Duration,
    /// How long Calculator may take to show its window.
    window: Duration,
    /// How long that window may take to come to the front.
    front: Duration,
}

impl Times {
    fn new(fake: bool) -> Self {
        let real = |ms| Duration::from_millis(if fake { 0 } else { ms });
        Self {
            intro: real(2_500),
            beat: real(900),
            poll: Duration::from_millis(100),
            person: Duration::from_secs(60),
            window: Duration::from_secs(15),
            front: Duration::from_secs(3),
        }
    }
}

pub fn command(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    parse("demo", rest, &[], &[], 0, &mut common)?;
    if common.help {
        return help();
    }
    if common.json || common.changes.is_some() {
        return Err(usage("demo prints text only: no --json and no --changes"));
    }
    if !common.fake && !cfg!(windows) {
        return Err(Fail::Runtime(
            "the demo runs on Windows only for now".into(),
        ));
    }
    // The badge on the screen names the caller.
    if common.client.is_none() {
        common.client = Some("demo".into());
    }
    let mut door = Door::open(common.fake, &common.client_name()?)?;
    let mut out = std::io::stdout().lock();
    Demo {
        host: &mut door,
        out: &mut out,
        times: Times::new(common.fake),
        fake: common.fake,
        before: Vec::new(),
        seen_open: Vec::new(),
        came_up: false,
    }
    .run()
    .map(|()| 0)
}

/// What must be true right before a step is sent.
#[derive(Clone, Copy)]
enum Only<'a> {
    /// No Calculator window is open.
    NoneOpen,
    /// This window has the keyboard.
    InFront(&'a str),
}

struct Demo<'a> {
    host: &'a mut dyn Host,
    out: &'a mut dyn Write,
    times: Times,
    /// On the pretend desktop: every command that is named says so.
    fake: bool,
    /// The ids of the windows that were there right before `open`.
    before: Vec<Value>,
    /// The ids of the windows that opened since then.
    seen_open: Vec<Value>,
    /// The demo's own Calculator window was seen.
    came_up: bool,
}

fn ends(why: impl Into<String>) -> Fail {
    Fail::Runtime(why.into())
}

fn stopped(reason: &str) -> Fail {
    let reason = plain(reason, 200);
    ends(format!(
        "DeskHawk is stopped ({}), so the demo does nothing. To let it act again run `deskhawk resume` and answer Yes, then run the demo again.",
        if reason.is_empty() { "no reason given" } else { &reason }
    ))
}

/// Does the text hold one number, and is it this one? Not a longer number
/// that holds it.
fn reads(text: &str, number: &str) -> bool {
    let mut numbers = text
        .split(|c: char| !c.is_numeric())
        .filter(|n| !n.is_empty());
    numbers.next() == Some(number) && numbers.next().is_none()
}

fn text_of(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap_or("")
}

/// The part of a reply that is about the command itself: from the first line
/// that starts with `from`, without the changes that came before, and not
/// more than a few lines of it. An error is printed whole.
fn shortened(result: &Value, from: &str) -> String {
    let lines: Vec<&str> = text_of(result).lines().collect();
    let begin = lines.iter().position(|l| l.starts_with(from)).unwrap_or(0);
    let lines = &lines[begin..];
    let most = if result["isError"] == true {
        lines.len()
    } else {
        REPLY_LINES
    };
    let mut text = String::new();
    for line in lines.iter().take(most) {
        text.push_str(&format!("  {line}\n"));
    }
    if lines.len() > most {
        text.push_str(&format!("  ({} more lines)\n", lines.len() - most));
    }
    text
}

fn is_calculator(window: &Value) -> bool {
    let app = window["app"].as_str().unwrap_or("").to_lowercase();
    APPS.contains(&app.as_str())
}

/// What the demo will do and how to stop it, said before anything happens.
fn intro(status: &Value) -> String {
    if status["platform"] == "fake" {
        return format!(
            "This demo works out {SUM} in a pretend Calculator: nothing shows on the screen and no key is real.\n"
        );
    }
    let has_key = status["capabilities"]
        .as_array()
        .is_some_and(|all| all.iter().any(|c| c == "stop_key"));
    let stop = if has_key {
        "press Ctrl+Alt+Shift+X (after that, `deskhawk resume` lets DeskHawk act again)"
    } else {
        "run `deskhawk stop` in another terminal (the stop key is not active)"
    };
    format!(
        "This demo opens Windows Calculator, works out {SUM} with real key presses and reads the result. It uses no other app.\n\
         To stop it: {stop}. Until it ends, please leave mouse and keyboard alone.\n"
    )
}

impl Demo<'_> {
    /// A reader that has gone away is not an error, as in [`crate::print`].
    fn say(&mut self, text: &str) {
        let _ = self.out.write_all(text.as_bytes());
        let _ = self.out.flush();
    }

    /// Ask the host, and note which windows it tells of as opened.
    fn tool(&mut self, name: &str, arguments: Value) -> Result<Value, Fail> {
        let result = self.host.tool(name, arguments)?;
        let data = &result["structuredContent"];
        let steps = data["steps"].as_array().into_iter().flatten();
        for of in std::iter::once(data).chain(steps) {
            let changes = of["changes"].as_array().into_iter().flatten();
            let opened = changes.filter(|c| c["kind"] == "window_opened");
            self.seen_open.extend(opened.map(|c| c["window"].clone()));
        }
        Ok(result)
    }

    fn status(&mut self) -> Result<Value, Fail> {
        let mut result = self.tool("status", json!({}))?;
        let data = result["structuredContent"].take();
        if data["state"] == "stopped" {
            return Err(stopped(data["reason"].as_str().unwrap_or("")));
        }
        Ok(data)
    }

    /// The Calculator windows that are open now. Before `open` every window
    /// that is there is noted by its id: a minimized Calculator can have
    /// another program's name, so its id is what tells it from the new one.
    fn calculators(&mut self, note: bool) -> Result<Vec<Value>, Fail> {
        let mut result = self.tool("see", json!({ "window": "*" }))?;
        if result["isError"] == true {
            return Err(ends(format!(
                "the windows could not be listed, so the demo ends here: {}",
                plain(text_of(&result), 300)
            )));
        }
        match result["structuredContent"]["windows"].take() {
            Value::Array(all) => {
                if note {
                    self.before = all.iter().map(|w| w["id"].clone()).collect();
                    self.seen_open.clear();
                }
                Ok(all.into_iter().filter(is_calculator).collect())
            }
            _ => Err(ends("the engine host sent no list of windows")),
        }
    }

    fn holds(&mut self, only: Only) -> Result<(), Fail> {
        let open = self.calculators(matches!(only, Only::NoneOpen))?;
        match only {
            Only::NoneOpen if open.is_empty() => Ok(()),
            Only::NoneOpen => Err(ends(OPEN_ALREADY)),
            Only::InFront(id) => {
                if open.iter().any(|w| w["id"] == id && w["focused"] == true) {
                    Ok(())
                } else {
                    Err(ends(
                        "the Calculator that the demo opened is not the window in front, so no key was sent and the demo ends here. Run `deskhawk demo` again and leave the windows as they are meanwhile.",
                    ))
                }
            }
        }
    }

    /// Print `deskhawk act WORDS`, run exactly these words, print the reply.
    fn act(&mut self, words: &[&str], only: Only) -> Result<(), Fail> {
        const NONE: Outer = Outer {
            valued: &[],
            flags: &[],
        };
        self.command("act", words);
        let tokens: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        let (steps, _) = shorthand::act(&tokens, &NONE).map_err(Fail::Runtime)?;
        let until = Instant::now() + self.times.person;
        let mut said = false;
        loop {
            // The look at the windows comes last. Another window can still
            // come up before the host begins the step, so a step with keys
            // names its control, and the host holds the keys to its window.
            let mut paused = self.status()?["state"] == "paused";
            let mut result = Value::Null;
            if !paused {
                self.holds(only)?;
                result = self.tool("act", json!({ "steps": steps }))?;
                let step = &result["structuredContent"]["steps"][0];
                // Refused is not begun. A step that was cut short is never
                // sent again: part of its keys went out.
                paused = step["effect"] == "refused" && step["error"] == "paused";
            }
            if !paused {
                self.say(&shortened(&result, "1. "));
                return self.went_well(&result);
            }
            if Instant::now() >= until {
                return Err(ends(
                    "you are still using the mouse or keyboard, so the demo ends here. Run `deskhawk demo` again when you can leave them alone for a moment.",
                ));
            }
            if !said {
                said = true;
                self.say(
                    "  (you are using the mouse or keyboard: the demo waits until you let go)\n",
                );
            }
            std::thread::sleep(self.times.poll);
        }
    }

    fn went_well(&mut self, result: &Value) -> Result<(), Fail> {
        if result["isError"] != true {
            return Ok(());
        }
        // After a stop this says how to resume.
        self.status()?;
        Err(ends(
            "that step did not go through, so the demo ends here. Nothing more was sent.",
        ))
    }

    fn command(&mut self, name: &str, words: &[&str]) {
        std::thread::sleep(self.times.beat);
        let fake = if self.fake { "--fake " } else { "" };
        let mut line = format!("\n> deskhawk {fake}{name}");
        for word in words {
            let bare = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
            if word.chars().all(bare) {
                line.push_str(&format!(" {word}"));
            } else {
                line.push_str(&format!(" \"{word}\""));
            }
        }
        line.push('\n');
        self.say(&line);
    }

    /// The same for `deskhawk wait`. Says whether the condition was met.
    fn wait(&mut self, words: &[&str]) -> Result<bool, Fail> {
        const NONE: Outer = Outer {
            valued: &[],
            flags: &[],
        };
        self.command("wait", words);
        let tokens: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        let (until, timeout, _) = shorthand::wait(&tokens, &NONE).map_err(Fail::Runtime)?;
        let mut arguments = json!({ "until": until });
        if let Some(ms) = timeout {
            arguments["timeout_ms"] = json!(ms);
        }
        let result = self.tool("wait", arguments)?;
        self.say(&shortened(&result, "condition "));
        self.status()?;
        Ok(result["structuredContent"]["met"] == true)
    }

    /// What `open` is given. A limit can hold Calculator and not `calc`, the
    /// small program that starts it; the name in the Start menu works then.
    fn target(&mut self, limit: &Value) -> Result<String, Fail> {
        let Some(apps) = limit.as_array() else {
            return Ok(TARGET.into());
        };
        if apps.iter().any(|app| app == TARGET) {
            return Ok(TARGET.into());
        }
        let result = self.host.programs(TARGET)?;
        let programs = result["structuredContent"]["programs"].as_array();
        programs
            .and_then(|all| all.iter().find(|p| is_calculator(p)))
            .and_then(|p| p["name"].as_str())
            .map(String::from)
            .ok_or_else(|| ends("Calculator was not found among the installed programs"))
    }

    /// The window of the Calculator that was just opened: one that was not
    /// there before and that the host tells of as opened. One that a limit
    /// had kept out of the list, being minimized, comes back without that.
    fn opened(&mut self) -> Result<String, Fail> {
        let until = Instant::now() + self.times.window;
        loop {
            let open = self.calculators(false)?;
            match open.as_slice() {
                [] if Instant::now() < until => std::thread::sleep(self.times.poll),
                [] => return Err(ends("no Calculator window came up, so the demo ends here")),
                [one] if self.before.contains(&one["id"]) => return Err(ends(OPEN_ALREADY)),
                [one] if self.seen_open.contains(&one["id"]) => {
                    return Ok(one["id"].as_str().unwrap_or("").to_string())
                }
                // The list can be ahead of the news.
                [_] if Instant::now() < until => std::thread::sleep(self.times.poll),
                [_] => return Err(ends(OPEN_ALREADY)),
                _ => {
                    return Err(ends(
                        "more than one Calculator window came up and the demo cannot tell which one is its own, so it ends here. Please close them and run it again.",
                    ))
                }
            }
        }
    }

    /// Give the window a moment to come to the front. It is not brought
    /// there: another window in front may be the person's choice.
    fn comes_to_the_front(&mut self, id: &str) -> Result<(), Fail> {
        let until = Instant::now() + self.times.front;
        while self.holds(Only::InFront(id)).is_err() && Instant::now() < until {
            std::thread::sleep(self.times.poll);
        }
        self.holds(Only::InFront(id))
    }

    /// The ref of the display, and what it says now.
    fn display(&mut self, id: &str) -> Result<(String, String), Fail> {
        self.command("find", &[DISPLAY, "--window", id]);
        let result = self.tool("find", json!({ "query": DISPLAY, "window": id }))?;
        self.say(&shortened(&result, "1 match"));
        self.went_well(&result)?;
        let display = &result["structuredContent"]["groups"][0]["elements"][0];
        match (display["ref"].as_str(), display["name"].as_str()) {
            (Some(r), Some(name)) => Ok((r.into(), plain(name, format::NAME_MAX))),
            _ => Err(ends(
                "Calculator's display was not found, so the demo ends here",
            )),
        }
    }

    fn run(&mut self) -> Result<(), Fail> {
        let ended = self.steps();
        ended.map_err(|fail| match fail {
            Fail::Runtime(mut why) => {
                if self.came_up {
                    let dot = if why.ends_with(['.', '!', '?']) {
                        ""
                    } else {
                        "."
                    };
                    why.push_str(&format!("{dot} {LEFT_OPEN}"));
                }
                if self.fake {
                    why = why.replace("`deskhawk ", "`deskhawk --fake ");
                }
                Fail::Runtime(why)
            }
            other => other,
        })
    }

    fn steps(&mut self) -> Result<(), Fail> {
        let status = self.status()?;
        let limit = &status["limit"];
        if let Some(apps) = limit.as_array() {
            if !apps.iter().any(|app| APPS.iter().any(|known| app == known)) {
                return Err(ends(
                    "the app limit leaves Calculator out (calculatorapp), so the demo does nothing. It does not change the limit; `deskhawk limit` shows it.",
                ));
            }
        }
        self.holds(Only::NoneOpen)?;
        let target = self.target(limit)?;

        let intro = intro(&status);
        self.say(&intro);
        std::thread::sleep(self.times.intro);

        self.act(&["open", &target], Only::NoneOpen)?;
        let id = self.opened()?;
        self.came_up = true;
        if !self.wait(&["element", DISPLAY, "--window", &id, "--timeout", "10000"])? {
            return Err(ends(
                "the display that the demo reads did not show in this Calculator, so no key was sent and the demo ends here.",
            ));
        }
        let (display, read) = self.display(&id)?;
        // A Calculator with a number in it is not a new one, or somebody is
        // at work in it.
        if !reads(&read, "0") {
            return Err(ends(format!(
                "this Calculator shows \"{read}\" and not 0 as a new one does, so no key was sent and the demo ends here."
            )));
        }
        self.comes_to_the_front(&id)?;
        self.act(&["type", TYPED, "--into", &display], Only::InFront(&id))?;
        let met = self.wait(&["text", RESULT, "--window", &id, "--timeout", "5000"])?;
        let (_, read) = self.display(&id)?;
        self.say(&format!(
            "\nDeskHawk read from Calculator: \"{read}\"\nCalculator stays open; the demo closes nothing.\n"
        ));
        if !reads(&read, RESULT) {
            return Err(ends(format!("the demo expected {RESULT} on the display.")));
        }
        if !met {
            return Err(ends(format!(
                "the display showed {RESULT} only after the wait for it had ended, so the demo does not count that as done."
            )));
        }
        self.say(NEXT);
        Ok(())
    }
}

#[cfg(test)]
#[path = "demo_tests.rs"]
mod tests;
