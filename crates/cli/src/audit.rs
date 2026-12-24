//! The audit log: one JSON line per `act` step, in one file per UTC day.
//!
//! A line holds the time, the name the caller gave itself, the step, the
//! effect, the route, the error code and the duration. The step is the echo of
//! the engine, but of a text that was typed or set only the length is written,
//! see [`logged`]. Nothing else from the
//! screen is written: no reasons, no changes, no titles. Every change of the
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

use deskhawk_core::{Step, StepResult};
use serde_json::{json, Value};

use crate::format::{code_word, effect_word};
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
            text.push_str(&line(&stamp, client, &logged(steps, r), r));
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

/// The step of a result as the log has it. The echo in the result is made for
/// the reply and quotes the text of a `type` or a `set`, so for these two the
/// log has a line of its own with the length. A result that fits no step of
/// the call gives the name of its step only.
fn logged(steps: &[Step], r: &StepResult) -> String {
    match steps.get(r.index) {
        Some(step @ (Step::Type { .. } | Step::Set { .. })) => crate::limit::echo(step),
        Some(_) => r.step.clone(),
        None => r.step.split(' ').next().unwrap_or("").to_string(),
    }
}

fn line(stamp: &Utc, client: &str, step: &str, r: &StepResult) -> String {
    let ms = if r.ms.is_finite() {
        (r.ms * 10.0).round() / 10.0
    } else {
        0.0
    };
    json!({
        "t": stamp.iso(),
        "client": client_json(client),
        "i": r.index,
        "step": step,
        "effect": effect_word(r.effect),
        "route": r.route,
        "error": r.error.map(code_word),
        "ms": ms,
    })
    .to_string()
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
    use deskhawk_core::{Effect, ErrorCode};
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
                result(0, "click e32", Effect::Confirmed, None),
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
                "t": "2026-12-18T01:01:01.007Z", "client": "claude", "i": 0, "step": "click e32",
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
        // Every other step stays as the engine tells it.
        assert_eq!(of(1, "invoke e1 as told"), "invoke e1 as told");
        // A result for a step that was not in the call.
        assert_eq!(of(3, &echo), "set");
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
    #[cfg(unix)]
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
            std::os::unix::fs::symlink(&target, &link).unwrap();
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
