//! The audit log: one JSON line per `act` step, in one file per UTC day.
//!
//! A line holds the time, the name the caller gave itself, the step, the
//! effect, the route, the error code and the duration. The step is written
//! from what the caller sent, never from the echo in the reply: of a text that
//! was typed, set or waited for only the length is written, and a key that may
//! be part of a text is not named, see [`step_line`]. Nothing from the
//! screen is written: no reasons, no changes, no titles. A `focus`, window or
//! `menu` step also has the id of the window it went on with, because its words
//! can fit several. Every change of the
//! app limit, and every question about one with its answer, is a line too,
//! and so is every start of an engine host, and every question about reading
//! the clipboard, without the text. A question before a risky press is a line
//! with the kind and the word of our own list that fits, without the name of
//! the control and the title of its window. Turning that question on or off is
//! a line as well.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use deskhawk_core::{Step, StepResult, Target, WaitUntil, WindowSel};
use serde_json::{json, Value};

use crate::format::{code_word, effect_word, hex_id, plain};
use crate::private;

/// Environment variable that names the folder, or `off`.
pub const DIR_VAR: &str = "DESKHAWK_AUDIT_DIR";

pub struct Audit {
    dir: Option<PathBuf>,
    /// A write failure is reported on stderr once, then stays quiet.
    reported: bool,
}

impl Audit {
    /// No log at all, for tests.
    #[cfg(test)]
    pub fn off() -> Self {
        Self {
            dir: None,
            reported: false,
        }
    }

    /// A log in this folder, for tests.
    #[cfg(test)]
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
            reported: false,
        }
    }

    /// The folder from the environment. With the fake desktop the log is off
    /// unless `DESKHAWK_AUDIT_DIR` names a folder, so a test run can never
    /// write into the person's own folders.
    pub fn from_env(fake: bool) -> Self {
        let dir = resolve_dir(std::env::var_os(DIR_VAR), crate::app_dir(), fake);
        Self {
            dir: dir.map(crate::state::whole),
            reported: false,
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Append one line per result of a call by `client` with these steps.
    /// Never fails the caller.
    pub fn record(&mut self, client: &str, steps: &[Step], results: &[StepResult]) {
        self.record_at(SystemTime::now(), client, steps, results);
    }

    fn record_at(&mut self, now: SystemTime, client: &str, steps: &[Step], results: &[StepResult]) {
        if results.is_empty() {
            return;
        }
        let stamp = Utc::from(now);
        let mut text = String::new();
        for r in results {
            text.push_str(&line(&stamp, client, steps, r));
            text.push('\n');
        }
        self.append(&stamp, &text);
    }

    /// Append one line about the app limit, a question or the host: the time,
    /// then `fields`, which name apps and never a window's title or a copied
    /// text. Never fails the caller.
    pub fn note(&mut self, fields: Value) {
        let stamp = Utc::now();
        let mut line = serde_json::Map::new();
        line.insert("t".into(), json!(stamp.iso()));
        if let Value::Object(fields) = fields {
            line.extend(fields);
        }
        self.append(&stamp, &format!("{}\n", Value::Object(line)));
    }

    fn append(&mut self, stamp: &Utc, text: &str) {
        let Some(dir) = self.dir.clone() else { return };
        let path = dir.join(format!("{}.jsonl", stamp.date()));
        let written = private::make_dir(&dir).and_then(|()| {
            let mut options = OpenOptions::new();
            let mut file = private::open_in_place(options.create(true).append(true), &path)?;
            file.write_all(text.as_bytes())
        });
        if let Err(e) = written {
            if !self.reported {
                self.reported = true;
                crate::warn(&format!(
                    "cannot write the audit log in {}: {e}",
                    dir.display()
                ));
            }
        }
    }
}

/// Where the log goes: the variable when set (`off` disables it), otherwise
/// `audit` in the product's own folder `app_dir` (see [`crate::app_dir`]), and
/// nowhere for the fake desktop.
pub fn resolve_dir(var: Option<OsString>, app_dir: Option<PathBuf>, fake: bool) -> Option<PathBuf> {
    match var.filter(|v| !v.is_empty()) {
        Some(v) if v.to_string_lossy().trim().eq_ignore_ascii_case("off") => None,
        Some(v) => Some(PathBuf::from(v)),
        None if fake => None,
        None => app_dir.map(|dir| dir.join("audit")),
    }
}

/// A caller's name as a line of the log has it: null when it gave none.
pub fn client_json(client: &str) -> Value {
    if client.is_empty() {
        Value::Null
    } else {
        json!(client)
    }
}

/// The step of a result as the log has it. A result that fits no step of the
/// call gives the name of its step only.
fn logged(steps: &[Step], r: &StepResult) -> String {
    match steps.get(r.index) {
        Some(step) => step_line(step),
        None => r.step.split(' ').next().unwrap_or("").to_string(),
    }
}

/// A text as the log has it when it is not to be read there.
fn length(text: &str) -> String {
    format!("<{} chars>", text.chars().count())
}

/// The ref of a control, `e12` or `p3`. Anything else in its place can be a
/// text, so of that the log has the length: the engine's own door takes any
/// string there, and the other doors take any letters with digits after them.
fn known_ref(r: &str) -> String {
    if crate::steps::is_ref(r) && crate::presence::is_ref(r) {
        r.to_string()
    } else {
        length(r)
    }
}

/// Most characters of a window's title in the log.
const TITLE_MAX: usize = 60;

/// A step as the log has it. The echo in a result is made for the reply: it
/// quotes what a step types, sets and waits for and names the keys it presses.
/// So the log never copies it, and has a line of its own for every kind of
/// step: the length of a text, and no name for a key that may be part of one.
///
/// There is no arm for "any other step" here on purpose. A new kind of step
/// does not compile until somebody decides what the log says of it.
fn step_line(step: &Step) -> String {
    use crate::limit::echo;
    let key = |chord: &str| {
        let named = crate::presence::key_for_log(chord, cfg!(target_os = "macos"));
        named.map_or_else(|hidden| hidden, |()| chord.to_string())
    };
    let window = |window: &WindowSel| match window {
        WindowSel::Title(title) => WindowSel::Title(plain(title, TITLE_MAX)),
        WindowSel::Focused | WindowSel::Id(_) | WindowSel::All => window.clone(),
    };
    let control = |r: &String| known_ref(r);
    let place = |target: &Target| match target {
        Target::Ref(r) => Target::Ref(known_ref(r)),
        Target::Point { .. } => target.clone(),
    };
    match step {
        // These have the length of their text in this echo, never the text.
        Step::Type { text, into } => echo(&Step::Type {
            text: text.clone(),
            into: into.as_ref().map(control),
        }),
        Step::Set { target, text } => echo(&Step::Set {
            target: control(target),
            text: text.clone(),
        }),
        Step::Paste { text, into } => echo(&Step::Paste {
            text: text.clone(),
            into: into.as_ref().map(control),
        }),
        Step::WaitFor { until, timeout_ms } => {
            format!("wait_for {} {timeout_ms}ms", condition(until))
        }
        Step::Key { chord } => echo(&Step::Key { chord: key(chord) }),
        Step::Hold { chord, ms } => echo(&Step::Hold {
            chord: key(chord),
            ms: *ms,
        }),
        Step::Click {
            target,
            button,
            count,
            with,
        } => echo(&Step::Click {
            target: place(target),
            button: *button,
            count: *count,
            with: if with.is_empty() {
                String::new()
            } else {
                key(with)
            },
        }),
        // A window's title, the names of a menu and what is opened are written
        // as the caller gave them, which docs/privacy.md says.
        Step::Focus { window: named } => echo(&Step::Focus {
            window: window(named),
        }),
        Step::Arrange { window: named, to } => echo(&Step::Arrange {
            window: window(named),
            to: *to,
        }),
        Step::Menu {
            window: named,
            path,
        } => echo(&Step::Menu {
            window: window(named),
            path: path.clone(),
        }),
        Step::Open { .. } => echo(step),
        // Refs, places, numbers and states.
        Step::Hover { target } => echo(&Step::Hover {
            target: place(target),
        }),
        Step::Drag {
            from,
            to,
            via,
            button,
        } => echo(&Step::Drag {
            from: place(from),
            to: place(to),
            via: via.clone(),
            button: *button,
        }),
        Step::Scroll { target, dx, dy } => echo(&Step::Scroll {
            target: place(target),
            dx: *dx,
            dy: *dy,
        }),
        Step::Invoke { target } => echo(&Step::Invoke {
            target: control(target),
        }),
        Step::Toggle { target, to } => echo(&Step::Toggle {
            target: control(target),
            to: *to,
        }),
        Step::Select { target } => echo(&Step::Select {
            target: control(target),
        }),
        Step::Expand { target, open } => echo(&Step::Expand {
            target: control(target),
            open: *open,
        }),
        Step::Wait { .. } => echo(step),
    }
}

/// What a step waits for, as the log has it: in the words of the engines, with
/// the length of the text that is looked for. An agent often waits for what it
/// has just typed, and then a control's name or a window's title can be that
/// text too.
fn condition(until: &WaitUntil) -> String {
    let there = |present: &bool| if *present { "present" } else { "gone" };
    match until {
        WaitUntil::AnyChange => "change".to_string(),
        WaitUntil::Quiet { ms } => format!("quiet {ms}ms"),
        WaitUntil::Element { query, present } => {
            let known = |role: &str| crate::steps::ROLES.contains(&role);
            let role = query.role.as_deref().map(|role| {
                if known(role) {
                    format!("{role} ")
                } else {
                    length(role) + " "
                }
            });
            format!(
                "element {}{} {}",
                role.unwrap_or_default(),
                length(&query.text),
                there(present)
            )
        }
        WaitUntil::Text { contains, .. } => format!("text {}", length(contains)),
        WaitUntil::Window {
            title_contains,
            present,
        } => format!("window {} {}", length(title_contains), there(present)),
    }
}

/// Is this a step for a whole window, which it names in words or by its id?
fn for_a_window(step: &Step) -> bool {
    matches!(
        step,
        Step::Focus { .. } | Step::Arrange { .. } | Step::Menu { .. }
    )
}

fn line(stamp: &Utc, client: &str, steps: &[Step], r: &StepResult) -> String {
    let ms = if r.ms.is_finite() {
        (r.ms * 10.0).round() / 10.0
    } else {
        0.0
    };
    let mut line = json!({
        "t": stamp.iso(),
        "client": client_json(client),
        "i": r.index,
        "step": logged(steps, r),
        "effect": effect_word(r.effect),
        "route": r.route,
        "error": r.error.map(code_word),
        "ms": ms,
    });
    if steps.get(r.index).is_some_and(for_a_window) {
        line["window"] = json!(r.window.map(hex_id));
    }
    line.to_string()
}

/// A UTC date and time, worked out by hand from the system clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Utc {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub milli: u32,
}

impl Utc {
    pub fn now() -> Self {
        Self::from(SystemTime::now())
    }

    pub fn from(t: SystemTime) -> Self {
        let millis = match t.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_millis() as i64,
            Err(e) => -(e.duration().as_millis() as i64),
        };
        Self::from_unix_millis(millis)
    }

    pub fn from_unix_millis(millis: i64) -> Self {
        let secs = millis.div_euclid(1000);
        let milli = millis.rem_euclid(1000) as u32;
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400) as u32;
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour: rem / 3600,
            minute: rem % 3600 / 60,
            second: rem % 60,
            milli,
        }
    }

    /// `YYYY-MM-DD`
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `YYYY-MM-DDTHH:MM:SS.mmmZ`
    pub fn iso(&self) -> String {
        format!(
            "{}T{:02}:{:02}:{:02}.{:03}Z",
            self.date(),
            self.hour,
            self.minute,
            self.second,
            self.milli
        )
    }
}

/// Days since 1970-01-01 into year, month and day of the Gregorian calendar.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fake::FakeDesktop;
    use deskhawk_core::{
        Change, Desktop, Effect, ErrorCode, FindHit, Look, LookTarget, Query, Result, SeeOptions,
        Snapshot, WaitResult, WindowInfo,
    };
    use serde_json::Value;
    use std::fs;
    use std::time::Duration;

    /// A fresh folder under the workspace `target/`, never anywhere else.
    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("tmp")
            .join(format!("deskhawk-unit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// A text for a test to type, which no file holds by chance.
    pub(crate) const TYPED: &str = "vexil 7Q4zK ornithopter";

    /// Steps that wait for a text or press keys, as a client writes them, with
    /// the echo in the reply and the step in the log. In the echo and in the
    /// log `TYPED` stands for the text.
    pub(crate) fn waits_and_keys() -> Vec<(Value, &'static str, &'static str)> {
        let wait = |until: Value| json!({ "wait_for": until, "timeout_ms": 20 });
        vec![
            (
                wait(json!({ "text": TYPED })),
                "wait_for text \"TYPED\" 20ms",
                "wait_for text <23 chars> 20ms",
            ),
            (
                wait(json!({ "element": TYPED, "role": "edit" })),
                "wait_for element edit \"TYPED\" present 20ms",
                "wait_for element edit <23 chars> present 20ms",
            ),
            (
                wait(json!({ "window": TYPED, "present": false })),
                "wait_for window \"TYPED\" gone 20ms",
                "wait_for window <23 chars> gone 20ms",
            ),
            (
                wait(json!({ "quiet_ms": 1 })),
                "wait_for quiet 1ms 20ms",
                "wait_for quiet 1ms 20ms",
            ),
            (json!({ "key": "7" }), "key 7", "key <1 key>"),
            (json!({ "key": "q" }), "key q", "key <1 key>"),
            (json!({ "key": "shift+z" }), "key shift+z", "key <1 key>"),
            (json!({ "key": ";" }), "key ;", "key <1 key>"),
            (
                json!({ "hold": "k", "ms": 10 }),
                "hold k 10ms",
                "hold <1 key> 10ms",
            ),
            (json!({ "key": TYPED }), "key TYPED", "key <23 chars>"),
            (json!({ "key": "ctrl+s" }), "key ctrl+s", "key ctrl+s"),
            (json!({ "key": "alt+f4" }), "key alt+f4", "key alt+f4"),
            (
                json!({ "key": "shift+tab" }),
                "key shift+tab",
                "key shift+tab",
            ),
            (json!({ "key": "enter" }), "key enter", "key enter"),
            // What is held around a click is no text either.
            (
                json!({ "click": "e1", "with": "ctrl+shift" }),
                "click e1 with ctrl+shift",
                "click e1 with ctrl+shift",
            ),
            (
                json!({ "click": "e1", "with": "7" }),
                "click e1 with 7",
                "click e1 with <1 key>",
            ),
            (
                json!({ "click": "e1", "with": TYPED }),
                "click e1 with TYPED",
                "click e1 with <23 chars>",
            ),
            (
                json!({ "hold": "down", "ms": 10 }),
                "hold down 10ms",
                "hold down 10ms",
            ),
        ]
    }

    /// The fake desktop, with a wait echoed as the engines do it, which quote
    /// what it waits for. The fake one gives the time only.
    pub(crate) struct LikeAnEngine(pub(crate) FakeDesktop);

    impl Desktop for LikeAnEngine {
        fn status(&self) -> deskhawk_core::Status {
            self.0.status()
        }
        fn windows(&self) -> Result<Vec<WindowInfo>> {
            self.0.windows()
        }
        fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
            self.0.see(window, opts)
        }
        fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
            self.0.find(query, max)
        }
        fn search(&self, query: &Query, max: usize) -> Result<deskhawk_core::Found> {
            self.0.search(query, max)
        }
        fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
            let mut results = self.0.act(steps, stop_on_error);
            for r in &mut results {
                let Step::WaitFor { until, timeout_ms } = &steps[r.index] else {
                    continue;
                };
                let there = |present: &bool| if *present { "present" } else { "gone" };
                let until = match until {
                    WaitUntil::AnyChange => "change".to_string(),
                    WaitUntil::Quiet { ms } => format!("quiet {ms}ms"),
                    WaitUntil::Element { query, present } => format!(
                        "element {} \"{}\" {}",
                        query.role.as_deref().unwrap_or(""),
                        query.text,
                        there(present)
                    ),
                    WaitUntil::Text { contains, .. } => format!("text \"{contains}\""),
                    WaitUntil::Window {
                        title_contains,
                        present,
                    } => format!("window \"{title_contains}\" {}", there(present)),
                };
                r.step = format!("wait_for {until} {timeout_ms}ms");
            }
            results
        }
        fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
            self.0.changes_since(since)
        }
        fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
            self.0.wait(since, until, timeout_ms)
        }
        fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
            self.0.look(target, max_px)
        }
        fn stop(&self, reason: &str) {
            self.0.stop(reason)
        }
    }

    /// Every file under this folder with what is in it.
    pub(crate) fn files_under(dir: &Path) -> Vec<(PathBuf, String)> {
        let mut found = Vec::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.extend(files_under(&path));
            } else {
                let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
                found.push((path, text));
            }
        }
        found
    }

    /// The lines of the log in `dir/audit`, once it is sure that no file
    /// under `dir` holds a part of [`TYPED`].
    pub(crate) fn lines_without_the_text(dir: &Path) -> Vec<Value> {
        let files = files_under(dir);
        for (path, text) in &files {
            for part in TYPED.split(' ') {
                assert!(!text.contains(part), "{part} in {path:?}: {text}");
            }
        }
        let mut lines = Vec::new();
        for (path, text) in files {
            if path.parent() == Some(&dir.join("audit")) {
                lines.extend(text.lines().map(|l| serde_json::from_str(l).unwrap()));
            }
        }
        lines
    }

    fn invoke(target: &str) -> Step {
        Step::Invoke {
            target: target.into(),
        }
    }

    fn result(index: usize, step: &str, effect: Effect, error: Option<ErrorCode>) -> StepResult {
        StepResult {
            index,
            step: step.into(),
            effect,
            route: "pattern".into(),
            detail: "a reason that may quote the screen".into(),
            error,
            changes: vec![],
            ms: 34.26,
            window: None,
        }
    }

    #[test]
    fn dates_come_out_right() {
        assert_eq!(Utc::from_unix_millis(0).iso(), "1970-01-01T00:00:00.000Z");
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(19_783), (2024, 3, 1));
        assert_eq!(civil_from_days(20_805), (2026, 12, 18));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        // 2026-12-18T07:01:02.345Z
        let millis = (20_805_i64 * 86_400 + 7 * 3600 + 60 + 2) * 1000 + 345;
        let t = Utc::from_unix_millis(millis);
        assert_eq!(t.iso(), "2026-12-18T07:01:02.345Z");
        assert_eq!(t.date(), "2026-12-18");
        // The last millisecond of a year.
        let end = Utc::from_unix_millis(20_819_i64 * 86_400 * 1000 - 1);
        assert_eq!(end.iso(), "2026-12-31T23:59:59.999Z");
        assert_eq!(
            Utc::from(UNIX_EPOCH + Duration::from_millis(1_500)).iso(),
            "1970-01-01T00:00:01.500Z"
        );
    }

    #[test]
    fn where_the_log_goes() {
        let os = |s: &str| Some(OsString::from(s));
        let own = || Some(PathBuf::from("C:\\L"));
        assert_eq!(resolve_dir(os("off"), own(), false), None);
        assert_eq!(resolve_dir(os(" OFF "), own(), false), None);
        assert_eq!(
            resolve_dir(os("D:\\logs"), own(), false),
            Some(PathBuf::from("D:\\logs"))
        );
        assert_eq!(
            resolve_dir(os("D:\\logs"), None, true),
            Some(PathBuf::from("D:\\logs"))
        );
        assert_eq!(
            resolve_dir(None, own(), false),
            Some(PathBuf::from("C:\\L").join("audit"))
        );
        assert_eq!(
            resolve_dir(os(""), own(), false),
            Some(PathBuf::from("C:\\L").join("audit"))
        );
        // The fake desktop never falls back to the person's own folder.
        assert_eq!(resolve_dir(None, own(), true), None);
        assert_eq!(resolve_dir(None, None, false), None);
    }

    #[test]
    fn one_line_per_step_in_a_file_named_by_the_day() {
        let dir = scratch("audit-lines");
        let mut audit = Audit::at(&dir);
        let when = UNIX_EPOCH + Duration::from_millis((20_805 * 86_400 + 3_661) * 1000 + 7);
        let typed = Step::Type {
            text: "twelve signs".into(),
            into: None,
        };
        audit.record_at(
            when,
            "claude",
            &[invoke("e32"), typed],
            &[
                result(0, "invoke e32", Effect::Confirmed, None),
                result(
                    1,
                    "type \"twelve signs\"",
                    Effect::Failed,
                    Some(ErrorCode::StaleRef),
                ),
            ],
        );
        let last = [result(0, "invoke e1", Effect::NoChange, None)];
        audit.record_at(when, "", &[invoke("e1")], &last);
        let text = fs::read_to_string(dir.join("2026-12-18.jsonl")).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0],
            serde_json::json!({
                "t": "2026-12-18T01:01:01.007Z", "client": "claude", "i": 0, "step": "invoke e32",
                "effect": "confirmed", "route": "pattern", "error": null, "ms": 34.3
            })
        );
        assert_eq!(lines[1]["step"], "type <12 chars>");
        assert_eq!(lines[1]["effect"], "failed");
        assert_eq!(lines[1]["error"], "stale_ref");
        assert_eq!(lines[2]["step"], "invoke e1");
        assert_eq!(lines[2]["client"], Value::Null, "a caller without a name");
        // The reason is not logged: it may quote the screen.
        assert!(!text.contains("reason"));
        let _ = fs::remove_dir_all(&dir);
    }

    /// Whatever the echo of a result says, and whichever step it is for.
    #[test]
    fn the_log_has_the_length_of_a_text_and_never_the_text() {
        let steps = [
            Step::Set {
                target: "e5".into(),
                text: TYPED.into(),
            },
            invoke("e1"),
            Step::Type {
                text: "\u{65e5}\u{672c}".into(),
                into: Some("e7".into()),
            },
        ];
        let echo = format!("set e5 \"{TYPED}\"");
        let of =
            |index: usize, echo: &str| logged(&steps, &result(index, echo, Effect::Skipped, None));
        assert_eq!(of(0, &echo), "set e5 <23 chars>");
        // Characters are counted, not bytes.
        assert_eq!(
            of(2, "type \"\u{65e5}\u{672c}\" into e7"),
            "type <2 chars> into e7"
        );
        // The echo is copied for no step.
        assert_eq!(of(1, "invoke e1 as told"), "invoke e1");
        // A result for a step that was not in the call.
        assert_eq!(of(3, &echo), "set");
    }

    #[test]
    fn the_log_has_the_length_of_what_is_waited_for_and_no_single_key() {
        let table = waits_and_keys();
        let steps = json!(table.iter().map(|(step, ..)| step).collect::<Vec<_>>());
        let steps = crate::steps::steps(Some(&steps)).unwrap();
        for (n, (_, echo, expected)) in table.iter().enumerate() {
            let r = result(n, &echo.replace("TYPED", TYPED), Effect::Refused, None);
            assert_eq!(logged(&steps, &r), *expected);
        }
        // Without a role, and with what the fake desktop or a limit echoes.
        let steps = [
            Step::WaitFor {
                until: WaitUntil::Element {
                    query: Query {
                        text: "Save".into(),
                        role: None,
                        window: WindowSel::Focused,
                    },
                    present: false,
                },
                timeout_ms: 5,
            },
            Step::WaitFor {
                until: WaitUntil::AnyChange,
                timeout_ms: 5,
            },
        ];
        let of = |n: usize| {
            logged(
                &steps,
                &result(n, "wait_for (up to 5 ms)", Effect::Skipped, None),
            )
        };
        assert_eq!(of(0), "wait_for element <4 chars> gone 5ms");
        assert_eq!(of(1), "wait_for change 5ms");
    }

    #[test]
    fn a_waited_for_text_is_counted_in_characters_and_so_is_an_unknown_role() {
        let two = "\u{65e5}\u{672c}";
        let element = |text: &str, role: &str| WaitUntil::Element {
            query: Query {
                text: text.into(),
                role: Some(role.into()),
                window: WindowSel::Focused,
            },
            present: true,
        };
        let text = WaitUntil::Text {
            contains: two.into(),
            window: WindowSel::Focused,
        };
        let window = WaitUntil::Window {
            title_contains: two.into(),
            present: true,
        };
        assert_eq!(condition(&text), "text <2 chars>");
        assert_eq!(condition(&window), "window <2 chars> present");
        assert_eq!(
            condition(&element(two, "edit")),
            "element edit <2 chars> present"
        );
        // The engine's own door does not check a role.
        for role in [TYPED, "Edit ", ""] {
            assert_eq!(
                condition(&element("x", role)),
                format!("element <{} chars> <1 chars> present", role.len())
            );
        }
    }

    /// Option types characters on a Mac. That the log follows the rule for a
    /// Mac there, and only there, is seen when the tests run on both.
    #[test]
    fn the_log_knows_whether_it_is_on_a_mac() {
        let mac = cfg!(target_os = "macos");
        for (step, on_a_mac, elsewhere) in [
            (json!({ "key": "alt+a" }), "key <1 key>", "key alt+a"),
            (
                json!({ "hold": "option+a", "ms": 10 }),
                "hold <1 key> 10ms",
                "hold <8 chars> 10ms",
            ),
            (
                json!({ "click": "e1", "with": "option" }),
                "click e1 with option",
                "click e1 with <6 chars>",
            ),
        ] {
            let steps = crate::steps::steps(Some(&json!([step]))).unwrap();
            let line = logged(&steps, &result(0, "", Effect::NoChange, None));
            assert_eq!(line, if mac { on_a_mac } else { elsewhere }, "{step}");
        }
    }

    /// Every kind of step that the parser knows, with [`TYPED`] in the place of
    /// every argument that takes a text: none of it is in the log, but for the
    /// window titles, menu names and `open` targets that docs/privacy.md names.
    /// A new kind has to be put in here, and so gets a rule of its own.
    #[test]
    fn no_kind_of_step_has_a_text_in_the_log_that_the_privacy_page_does_not_name() {
        let hidden = [
            json!({ "click": "e1", "button": "right", "count": 2, "with": TYPED }),
            json!({ "invoke": "e1" }),
            json!({ "set": "e3", "text": TYPED }),
            json!({ "type": TYPED, "into": "e3" }),
            json!({ "type": TYPED }),
            json!({ "key": TYPED }),
            json!({ "hover": "e1" }),
            json!({ "drag": "e1", "to": "e2", "via": [{ "x": 1, "y": 2 }], "button": "right" }),
            json!({ "hold": TYPED, "ms": 10 }),
            json!({ "scroll": "e1", "dx": 1, "dy": 2 }),
            json!({ "toggle": "e4", "to": true }),
            json!({ "select": "e7" }),
            json!({ "expand": "e8" }),
            json!({ "collapse": "e8" }),
            json!({ "wait": 5 }),
            json!({ "wait_for": { "element": TYPED, "role": "edit", "window": TYPED } }),
            json!({ "wait_for": { "text": TYPED, "window": TYPED } }),
            json!({ "wait_for": { "window": TYPED, "present": false } }),
            json!({ "paste": TYPED, "into": "e3" }),
            json!({ "paste": TYPED }),
        ];
        let named = [
            json!({ "focus": TYPED }),
            json!({ "resize": TYPED, "w": 800, "h": 600 }),
            json!({ "move": TYPED, "x": 1, "y": 2 }),
            json!({ "maximize": TYPED }),
            json!({ "minimize": TYPED }),
            json!({ "restore": TYPED }),
            json!({ "menu": TYPED, "path": [TYPED, TYPED] }),
            json!({ "open": TYPED }),
        ];
        let mut seen = std::collections::BTreeSet::new();
        for (step, text_stays) in hidden
            .iter()
            .map(|step| (step, false))
            .chain(named.iter().map(|step| (step, true)))
        {
            let verbs = crate::steps::VERBS;
            let verb = verbs.iter().find(|verb| step.get(**verb).is_some());
            seen.insert(*verb.unwrap());
            let steps = crate::steps::steps(Some(&json!([step]))).unwrap();
            // The echo of the reply has the text whatever the step is.
            let echo = format!("{} {TYPED}", verb.unwrap());
            for effect in [Effect::Confirmed, Effect::Refused, Effect::Skipped] {
                let line = logged(&steps, &result(0, &echo, effect, None));
                let has = TYPED.split(' ').any(|part| line.contains(part));
                assert_eq!(has, text_stays, "{step}: {line}");
            }
        }
        let known: std::collections::BTreeSet<&str> = crate::steps::VERBS.iter().copied().collect();
        assert_eq!(seen, known, "a kind of step that this test does not have");
    }

    /// The engine's own door takes any string for a ref. The parser takes any
    /// letters with digits after them, and `hunter2` is such a word too.
    #[test]
    fn what_stands_in_the_place_of_a_ref_and_is_none_has_its_length_only() {
        let at = |r: &str| Target::Ref(r.into());
        let button = deskhawk_core::MouseButton::Left;
        let steps = |r: &str| {
            let click = Step::Click {
                target: at(r),
                button,
                count: 1,
                with: String::new(),
            };
            let drag = Step::Drag {
                from: at(r),
                to: at(r),
                via: vec![],
                button,
            };
            [
                (click, "click REF"),
                (Step::Hover { target: at(r) }, "hover REF"),
                (drag, "drag REF to REF"),
                (invoke(r), "invoke REF"),
                (
                    Step::Set {
                        target: r.into(),
                        text: "x".into(),
                    },
                    "set REF <1 chars>",
                ),
                (
                    Step::Type {
                        text: "x".into(),
                        into: Some(r.into()),
                    },
                    "type <1 chars> into REF",
                ),
                (
                    Step::Paste {
                        text: "x".into(),
                        into: Some(r.into()),
                    },
                    "paste <1 chars> into REF",
                ),
                (
                    Step::Scroll {
                        target: at(r),
                        dx: 0,
                        dy: 1,
                    },
                    "scroll REF dy=1",
                ),
                (
                    Step::Toggle {
                        target: r.into(),
                        to: None,
                    },
                    "toggle REF",
                ),
                (Step::Select { target: r.into() }, "select REF"),
                (
                    Step::Expand {
                        target: r.into(),
                        open: true,
                    },
                    "expand REF",
                ),
            ]
        };
        for (r, shown) in [
            ("e12", "e12"),
            ("p3", "p3"),
            (TYPED, "<23 chars>"),
            ("hunter2", "<7 chars>"),
            ("e12x", "<4 chars>"),
            ("e", "<1 chars>"),
            ("", "<0 chars>"),
            ("e1234567890123456789012345", "<26 chars>"),
        ] {
            for (step, expected) in steps(r) {
                let line = logged(&[step], &result(0, "", Effect::Failed, None));
                assert_eq!(line, expected.replace("REF", shown));
            }
        }
        let parsed = crate::steps::steps(Some(&json!([{ "invoke": "hunter2" }]))).unwrap();
        let line = logged(&parsed, &result(0, "", Effect::Failed, None));
        assert_eq!(line, "invoke <7 chars>");
    }

    /// Also for a step that did not run, whose echo in the reply has 80.
    #[test]
    fn a_title_a_menu_name_and_what_is_opened_are_cut_to_60_characters() {
        let long = "x".repeat(200);
        let cut = format!("{}\u{2026}", "x".repeat(60));
        for (step, expected) in [
            (json!({ "focus": long }), format!("focus \"{cut}\"")),
            (json!({ "minimize": long }), format!("minimize \"{cut}\"")),
            (
                json!({ "menu": long, "path": ["File", long] }),
                format!("menu \"{cut}\" \"File\" > \"{cut}\""),
            ),
            (json!({ "open": long }), format!("open {cut}")),
            (json!({ "focus": "0x2a" }), "focus 0x2a".into()),
        ] {
            let steps = crate::steps::steps(Some(&json!([step]))).unwrap();
            let r = result(0, &crate::limit::echo(&steps[0]), Effect::Skipped, None);
            assert_eq!(logged(&steps, &r), expected);
        }
    }

    #[test]
    fn a_click_with_something_that_is_no_held_key_has_its_length_only() {
        let click = |with: &str| Step::Click {
            target: deskhawk_core::Target::Ref("e1".into()),
            button: deskhawk_core::MouseButton::Right,
            count: 2,
            with: with.into(),
        };
        for (with, expected) in [
            ("ctrl+shift", "click e1 right x2 with ctrl+shift"),
            ("7", "click e1 right x2 with <1 key>"),
            (TYPED, "click e1 right x2 with <23 chars>"),
            ("", "click e1 right x2"),
        ] {
            let mut echo = "click e1 right x2".to_string();
            if !with.is_empty() {
                echo.push_str(&format!(" with {with}"));
            }
            let r = result(0, &echo, Effect::Refused, Some(ErrorCode::OutOfScope));
            assert_eq!(logged(&[click(with)], &r), expected);
        }
    }

    #[test]
    fn off_writes_nothing_and_a_bad_folder_never_fails_the_call() {
        let mut off = Audit::off();
        let done = [result(0, "invoke e1", Effect::Confirmed, None)];
        off.record("cli", &[invoke("e1")], &done);
        assert!(off.dir().is_none());

        // A file where the folder should be: the write fails, the call does not.
        let base = scratch("audit-blocked");
        fs::create_dir_all(&base).unwrap();
        let blocker = base.join("not-a-folder");
        fs::write(&blocker, b"x").unwrap();
        let mut audit = Audit::at(&blocker);
        audit.record("cli", &[invoke("e1")], &done);
        audit.record("cli", &[invoke("e1")], &done);
        assert!(audit.reported);
        let _ = fs::remove_dir_all(&base);
    }

    /// Neither a link to a file nor one to nothing is followed, and the call
    /// goes on.
    #[test]
    fn a_link_at_the_logs_place_is_refused() {
        let base = scratch("audit-link");
        let dir = base.join("audit");
        fs::create_dir_all(&dir).unwrap();
        let when = UNIX_EPOCH + Duration::from_millis(20_805 * 86_400 * 1000);
        let link = dir.join("2026-12-18.jsonl");
        let target = base.join("target");
        for text in [Some("mine"), None] {
            let _ = fs::remove_file(&link);
            let _ = fs::remove_file(&target);
            if let Some(text) = text {
                fs::write(&target, text).unwrap();
            }
            if !crate::record::tests::link_file(&link, &target) {
                break;
            }
            let mut audit = Audit::at(&dir);
            let done = [result(0, "invoke e1", Effect::Confirmed, None)];
            audit.record_at(when, "cli", &[invoke("e1")], &done);
            audit.record_at(when, "cli", &[invoke("e1")], &done);
            assert_eq!(fs::read_to_string(&target).ok().as_deref(), text);
            assert!(audit.reported, "it is said once on stderr");
        }
        let _ = fs::remove_dir_all(&base);
    }

    /// A named pipe there would hold the host for ever when nobody reads it,
    /// and give the log to whoever does.
    #[cfg(unix)]
    #[test]
    fn a_named_pipe_at_the_logs_place_is_refused_at_once() {
        use std::io::Read as _;
        use std::os::unix::{ffi::OsStrExt as _, fs::OpenOptionsExt as _};
        let base = scratch("audit-pipe");
        fs::create_dir_all(&base).unwrap();
        let when = UNIX_EPOCH + Duration::from_millis(20_805 * 86_400 * 1000);
        let pipe = base.join("2026-12-18.jsonl");
        let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is a text that ends in a zero and lives long enough.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        // In a thread, so that a write that waits fails the test and does not
        // hold it.
        let refused = || {
            let (done, wait) = std::sync::mpsc::channel();
            let dir = base.clone();
            std::thread::spawn(move || {
                let mut audit = Audit::at(dir);
                let results = [result(0, "invoke e1", Effect::Confirmed, None)];
                audit.record_at(when, "cli", &[invoke("e1")], &results);
                let _ = done.send(audit.reported);
            });
            wait.recv_timeout(Duration::from_secs(10))
        };
        assert_eq!(refused(), Ok(true), "nobody reads the pipe");
        let mut reader = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe)
            .unwrap();
        assert_eq!(refused(), Ok(true), "somebody reads the pipe");
        let mut text = String::new();
        assert_eq!(reader.read_to_string(&mut text).unwrap(), 0, "{text}");
        let _ = fs::remove_dir_all(&base);
    }
}
