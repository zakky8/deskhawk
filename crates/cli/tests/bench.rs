//! What `deskhawk bench` prints, with the fake desktop: the two ways `see` is
//! timed, the first call of every row apart from the rest, and the same as
//! JSON.
//!
//! Each test has a pipe name and folders of its own and passes `--fake`, so it
//! reaches no real engine host and no real desktop.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const EXE: &str = env!("CARGO_BIN_EXE_deskhawk");
const RUNS: u32 = 3;
/// How long the host may take to answer on a machine that is busy.
const HOST_START: Duration = Duration::from_secs(60);

/// The host of this test, ended through its own handle.
struct Host {
    child: Child,
    name: String,
    dir: PathBuf,
}

impl Host {
    /// `tag` keeps the tests of this file apart: they run at the same time.
    fn start(tag: &str) -> Self {
        let name = format!("test-{}-bench-{tag}", std::process::id());
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&name);
        std::fs::create_dir_all(&dir).expect("a folder under target");
        let child = command(&name, &dir)
            .args(["--fake", "serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the host starts");
        let mut host = Self { child, name, dir };
        let begun = Instant::now();
        while !host.run(&["--fake", "status"]).0 {
            let ended = host.child.try_wait().expect("a host to ask");
            assert!(ended.is_none(), "the host ended: {ended:?}");
            assert!(begun.elapsed() < HOST_START, "no host");
            std::thread::sleep(Duration::from_millis(40));
        }
        host
    }

    /// Did it end well, and what it printed. What went wrong comes last.
    fn run(&self, args: &[&str]) -> (bool, String) {
        let done = command(&self.name, &self.dir).args(args).output();
        let done = done.expect("the program runs");
        let mut text = String::from_utf8(done.stdout).expect("UTF-8");
        if !done.status.success() {
            text += &format!("{}: ", done.status);
            text += &String::from_utf8_lossy(&done.stderr);
        }
        (done.status.success(), text)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn command(name: &str, dir: &std::path::Path) -> Command {
    let mut command = Command::new(EXE);
    command
        .env("DESKHAWK_PIPE", name)
        .env("DESKHAWK_STATE_DIR", dir.join("state"))
        .env("DESKHAWK_AUDIT_DIR", dir.join("audit"))
        .env("DESKHAWK_NO_AUTOSTART", "1")
        .env("DESKHAWK_IDLE_EXIT_S", "120")
        .env_remove("DESKHAWK_DEBUG")
        .env_remove("DESKHAWK_CLIENT")
        .stdin(Stdio::null());
    command
}

/// The number of calls in a line of numbers.
fn calls(line: &str) -> u32 {
    let n = line.rsplit_once(" n=").and_then(|(_, n)| n.parse().ok());
    n.unwrap_or_else(|| panic!("no number of calls in {line:?}"))
}

/// Did a row with a budget of time make its calls? On a busy machine the time
/// can be over before the last of them.
fn within_budget(calls: u32) -> bool {
    (1..=RUNS).contains(&calls)
}

/// The lines from this heading to the next empty one.
fn section<'a>(text: &'a str, heading: &str) -> Vec<&'a str> {
    let lines: Vec<&str> = text
        .lines()
        .skip_while(|line| !line.starts_with(heading))
        .take_while(|line| !line.is_empty())
        .collect();
    assert!(!lines.is_empty(), "no {heading:?} in:\n{text}");
    lines
}

/// The one row with this label.
fn row<'a>(section: &[&'a str], label: &str) -> &'a str {
    let starts = format!("  {label:<36} ");
    let mut rows = section.iter().filter(|line| line.starts_with(&starts));
    let row = rows
        .next()
        .unwrap_or_else(|| panic!("no {label:?} in {section:#?}"));
    assert!(rows.next().is_none(), "two of {label:?}");
    row
}

#[test]
fn on_a_stopped_engine_the_bench_fails_and_still_prints_its_json() {
    let host = Host::start("stopped");
    let (ok, text) = host.run(&["--fake", "stop"]);
    assert!(ok, "{text}");
    let done = command(&host.name, &host.dir)
        .args(["--fake", "bench", "--runs", "1", "--json"])
        .output()
        .expect("the program runs");
    assert_eq!(done.status.code(), Some(1), "{done:?}");
    let all: Value = serde_json::from_slice(&done.stdout).expect("JSON");
    assert_eq!(all["rows"], json!([]));
    let notes = all["notes"].as_array().expect("notes");
    let says = |note: &Value| note["text"].as_str().is_some_and(|t| t.contains("stopped"));
    assert!(notes.iter().any(says), "{notes:#?}");
}

#[test]
fn see_is_timed_in_quick_succession_and_after_a_pause() {
    let host = Host::start("rows");
    let runs = RUNS.to_string();
    let begun = Instant::now();
    let args = ["--fake", "bench", "--runs", &runs, "--fixture", "unused"];
    let (ok, text) = host.run(&args);
    let took = begun.elapsed();
    assert!(ok, "{text}");

    assert!(text.contains("\n  in quick succession: one call right after the other"));
    assert!(text.contains("\n  after a pause: 150 ms of rest before each call"));

    let focused = section(&text, "see, focused window (scope interactive");
    let every = section(&text, "see, focused window, every element (scope all");
    let fixture = section(&text, "fixture: ");
    // The two ways, the default scope and every element.
    assert!(focused[1].starts_with("  7 elements listed of 10 "));
    assert!(every[1].starts_with("  10 elements listed of 10 "));
    let mut paused = Vec::new();
    for part in [&focused, &every] {
        assert!(within_budget(calls(row(part, "see in quick succession"))));
        paused.push(row(part, "see after a pause"));
        let reads = part.iter().filter(|line| line.contains("engine's read"));
        assert_eq!(reads.count(), 2, "{part:#?}");
    }
    assert_eq!(calls(row(&fixture, "see, nothing changed")), RUNS);
    paused.push(row(&fixture, "see, nothing changed, after a pause"));
    for row in &paused {
        assert!(within_budget(calls(row)), "{row}");
    }
    // Every row of numbers, whatever it times, names its first call.
    let numbers = text.lines().filter(|line| line.contains(" n="));
    let mut count = 0;
    for line in numbers {
        assert!(line.contains(" first "), "{line}");
        count += 1;
    }
    assert!(count >= 18, "{count} rows in:\n{text}");

    // These rows rest before each of their calls.
    let rested: u32 = paused.iter().map(|row| calls(row)).sum();
    let rest = Duration::from_millis(150) * rested;
    assert!(took >= rest, "{took:?} is less than {rest:?} of rest");
}

#[test]
fn as_json_it_prints_one_object_with_the_same_rows() {
    let host = Host::start("json");
    let args = ["--fake", "bench", "--runs", "3", "--fixture", "unused"];
    let (ok, text) = host.run(&args);
    assert!(ok, "{text}");
    let (ok, printed) = host.run(&[&args[..], &["--json"]].concat());
    assert!(ok, "{printed}");
    assert_eq!(printed.lines().count(), 1, "{printed}");
    let all: Value = serde_json::from_str(&printed).expect("JSON");
    assert_eq!(all["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        (&all["platform"], &all["runs"]),
        (&json!("fake"), &json!(3))
    );
    assert!(all["host_pid"].is_u64() && all["first_connect_ms"].is_f64());

    // One for each line of numbers, by the same name.
    let rows = all["rows"].as_array().expect("rows");
    let lines: Vec<&str> = text.lines().filter(|line| line.contains(" n=")).collect();
    assert_eq!(rows.len(), lines.len(), "{rows:#?}");
    for (row, line) in rows.iter().zip(lines) {
        let name = row["name"]
            .as_str()
            .expect("a name")
            .replace("window ", "window  ");
        assert!(line.trim_start().starts_with(&name), "{row} is not {line}");
        let n = u32::try_from(row["n"].as_u64().expect("n")).expect("few");
        let see = row["section"]
            .as_str()
            .is_some_and(|s| s.starts_with("see, "));
        let paused = row["name"].as_str().is_some_and(|s| s.contains("pause"))
            || row["part_of"].as_str().is_some_and(|s| s.contains("pause"));
        let budget = see || paused;
        assert!(if budget { within_budget(n) } else { n == RUNS }, "{row}");
        assert!(row["first_ms"].is_f64(), "{row}");
        if n == 1 {
            assert!(row["median_ms"].is_null(), "{row}");
            continue;
        }
        let [min, median, max] =
            ["min_ms", "median_ms", "max_ms"].map(|field| row[field].as_f64().expect(field));
        assert!(min <= median && median <= max, "{row}");
    }
    let named = |name: &str| rows.iter().filter(|row| row["name"] == name).count();
    assert_eq!(named("see in quick succession"), 2);
    assert_eq!(named("see after a pause"), 2);
    let part = rows
        .iter()
        .find(|row| !row["part_of"].is_null())
        .expect("a part");
    assert_eq!(part["part_of"], "see in quick succession");
    assert!(part["section"]
        .as_str()
        .expect("a section")
        .starts_with("see, focused window"));
    let window = rows
        .iter()
        .find(|row| row["name"] == "window 1")
        .expect("a window");
    assert_eq!(
        (&window["elements"], &window["minimized"]),
        (&json!(10), &json!(false))
    );

    // What the plain form says besides, without the first line, whose parts
    // are fields.
    let notes = all["notes"].as_array().expect("notes");
    let says = |part: &str| {
        let has = |note: &&Value| {
            note["text"]
                .as_str()
                .is_some_and(|text| text.contains(part))
        };
        notes.iter().filter(has).count()
    };
    for part in [
        "measured through the engine host",
        "after a pause: 150 ms of rest",
        "2 windows, 2 with accessibility data",
        "the fixture's counter went from 3 to 6 (3 presses landed)",
    ] {
        assert_eq!(says(part), 1, "{part}: {notes:#?}");
    }
    let sizes = all["sizes"].as_array().expect("sizes");
    assert!(sizes.len() >= 4, "{sizes:?}");
    assert!(
        sizes.iter().all(|size| size["size"].as_u64() > Some(0)),
        "{sizes:?}"
    );

    // The sizes alone.
    let (ok, printed) = host.run(&["--fake", "bench", "--sizes", "--json"]);
    assert!(ok, "{printed}");
    let only: Value = serde_json::from_str(&printed).expect("JSON");
    let names = |sizes: &Value| -> Vec<Value> {
        let sizes = sizes.as_array().expect("sizes");
        sizes.iter().map(|size| size["name"].clone()).collect()
    };
    assert_eq!(names(&only["sizes"]), names(&all["sizes"]));
    assert_eq!(only["rows"], json!([]));
}
