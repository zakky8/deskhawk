//! `deskhawk bench`: how long calls take on this PC, measured the way an
//! agent meets them: through the engine host.
//!
//! It also reports sizes: how many bytes the skill and one reply put in
//! front of a model, and in a build with the `mcp` feature the tool list and
//! the server instructions too (`bench --sizes` prints only that part).
//!
//! It prints numbers only: counts, timings, sizes, window numbers and error
//! codes.
//! It never prints a window title, an app name or any other text read from
//! the screen, so its output can be pasted anywhere.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::audit::Utc;
use crate::client::Door;
use crate::Fail;

pub const DEFAULT_RUNS: usize = 20;
pub const MAX_RUNS: usize = 1000;
/// The name of the bench's own cursor in the host.
const CLIENT: &str = "bench";
/// One window gets at most this long, so a slow app cannot hold the bench up.
const WINDOW_BUDGET: Duration = Duration::from_secs(5);
/// How long the bench rests before each call of a row "after a pause". The
/// engine may answer `see` from what it read less than 100 ms ago. After this
/// it reads the window again, as it does for an agent that calls seconds
/// apart.
const PAUSE: Duration = Duration::from_millis(150);
/// One row "after a pause" takes about this long at most, and so does the
/// focused window with every element, so that they add under ten seconds.
const PAUSED_BUDGET: Duration = Duration::from_secs(2);
/// How long the fixture may take to show its window.
const FIXTURE_START: Duration = Duration::from_secs(15);
/// How long a change may take to become readable before a run is given up.
const VISIBLE_DEADLINE: Duration = Duration::from_secs(2);
/// The most elements one `see` asks for; the tool's own cap.
const SEE_ALL_MAX: u64 = 2000;
/// The fake desktop's window that has an `Add` button and a `Count: N` label.
const FAKE_WINDOW: &str = "0x1001";
/// The file names the test window program may have.
const FIXTURE_NAMES: [&str; 2] = ["deskhawk-fixture", "deskhawk-fixture.exe"];
/// Why another `--fixture` is refused.
const FIXTURE_REFUSED: &str =
    "bench: the test window program must be deskhawk-fixture next to this program";
/// Said when the engine is stopped.
const STOPPED: &str = "the engine is stopped: nothing can be measured until the person at this PC runs `deskhawk resume`";

/// The test window program `--fixture` names, when it is the one the bench
/// may start: a file named `deskhawk-fixture` (or `.exe`) in the folder of
/// `this` program, comparing canonical paths. Anything else is a usage
/// error, so the bench cannot be used to start another program.
fn allowed_fixture(given: &Path, this: &Path) -> Result<PathBuf, Fail> {
    let refused = || crate::usage(FIXTURE_REFUSED);
    let given = std::fs::canonicalize(given).map_err(|_| refused())?;
    let this = std::fs::canonicalize(this).map_err(|_| refused())?;
    let named = given
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| FIXTURE_NAMES.contains(&n));
    if !named || !given.is_file() || given.parent().is_none() || given.parent() != this.parent() {
        return Err(refused());
    }
    Ok(given)
}

/// Is the engine stopped? Asked before any program is started.
fn engine_stopped(door: &mut Door) -> Result<bool, Fail> {
    Ok(tool(door, "status", json!({}))?.data["state"] == "stopped")
}

pub struct Options {
    pub runs: usize,
    /// Path of the `deskhawk-fixture` program, to measure acting.
    pub fixture: Option<PathBuf>,
    /// The desktop is the fake one: the "fixture" is then its own window and
    /// nothing is started.
    pub fake: bool,
    /// Print the sizes only, and time nothing.
    pub sizes: bool,
    /// Print one JSON object at the end instead of lines.
    pub json: bool,
}

/// Median, minimum and maximum, in milliseconds.
type Spread = (f64, f64, f64);

/// Samples of one measurement, in milliseconds.
#[derive(Default)]
struct Samples(Vec<f64>);

impl Samples {
    fn add(&mut self, d: Duration) {
        self.0.push(d.as_secs_f64() * 1000.0);
    }

    fn add_ms(&mut self, ms: f64) {
        if ms.is_finite() {
            self.0.push(ms);
        }
    }

    /// The first call, and the median, minimum and maximum of the calls after
    /// it, when there are any. The first one often pays for something that the
    /// others do not, so it is no part of their numbers.
    fn apart(&self) -> Option<(f64, Option<Spread>)> {
        let (first, rest) = self.0.split_first()?;
        Some((*first, Samples(rest.to_vec()).summary()))
    }

    /// The numbers of a row in words. `n` counts the first call too.
    fn numbers(&self) -> Option<String> {
        let n = self.0.len();
        Some(match self.apart()? {
            (first, Some((median, min, max))) => format!(
                "median {median:>9.3} ms   min {min:>9.3}   max {max:>9.3}   first {first:>9.3}   n={n}"
            ),
            (first, None) => format!("first {first:>9.3} ms, no call after it   n={n}"),
        })
    }

    /// The median of the calls after the first, or that one when it is alone.
    fn typical(&self) -> Option<f64> {
        let (first, rest) = self.apart()?;
        Some(rest.map_or(first, |(median, ..)| median))
    }

    /// Median, minimum, maximum of all.
    fn summary(&self) -> Option<Spread> {
        let mut v = self.0.clone();
        if v.is_empty() {
            return None;
        }
        v.sort_by(f64::total_cmp);
        let mid = v.len() / 2;
        let median = if v.len() % 2 == 1 {
            v[mid]
        } else {
            (v[mid - 1] + v[mid]) / 2.0
        };
        Some((median, v[0], v[v.len() - 1]))
    }

    fn line(&self, label: &str) -> String {
        match self.numbers() {
            Some(numbers) => format!("  {label:<36} {numbers}"),
            None => format!("  {label:<36} no samples"),
        }
    }
}

/// Milliseconds as they are printed: to the microsecond.
fn ms(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// What the bench has to say goes here: as lines while it runs, or gathered
/// for one JSON object at its end.
struct Paper<'a> {
    out: &'a mut dyn Write,
    json: Option<Gathered>,
}

/// The parts of the JSON object. It holds what the lines hold: numbers, and
/// words of the bench's own.
#[derive(Default)]
struct Gathered {
    section: Option<String>,
    rows: Vec<Value>,
    sizes: Vec<Value>,
    notes: Vec<Value>,
}

impl<'a> Paper<'a> {
    fn new(json: bool, out: &'a mut dyn Write) -> Self {
        Self {
            out,
            json: json.then(Gathered::default),
        }
    }

    fn print(&mut self, line: &str) {
        // A closed pipe must not stop the bench half way through its clean-up.
        let _ = writeln!(self.out, "{line}");
        let _ = self.out.flush();
    }

    /// The first line. In JSON its parts are fields of the object.
    fn title(&mut self, line: &str) {
        if self.json.is_none() {
            self.print(line);
        }
    }

    /// The line over a group of rows.
    fn heading(&mut self, line: &str) {
        match &mut self.json {
            Some(json) => json.section = Some(line.to_string()),
            None => self.print(line),
        }
    }

    /// One measurement. A name that begins with blanks is a part of the row
    /// before it.
    fn row(&mut self, name: &str, samples: &Samples) {
        self.row_with(&samples.line(name), name, samples, json!({}));
    }

    /// The same with a line and with further fields of its own.
    fn row_with(&mut self, line: &str, name: &str, samples: &Samples, more: Value) {
        let Some(json) = &mut self.json else {
            return self.print(line);
        };
        let first = samples.0.first().copied().map(ms);
        let rest = samples.apart().and_then(|(_, rest)| rest);
        let mut row = json!({
            "section": json.section,
            "name": name.trim_start(),
            "n": samples.0.len(),
            "first_ms": first,
            "median_ms": rest.map(|(median, ..)| ms(median)),
            "min_ms": rest.map(|(_, min, _)| ms(min)),
            "max_ms": rest.map(|(.., max)| ms(max)),
        });
        if name.starts_with(' ') {
            let whole = json.rows.iter().rev().find(|row| row["part_of"].is_null());
            row["part_of"] = whole.map_or(Value::Null, |row| row["name"].clone());
        }
        if let (Value::Object(row), Value::Object(more)) = (&mut row, more) {
            row.extend(more);
        }
        json.rows.push(row);
    }

    /// One size, which is in bytes unless its name says otherwise.
    fn size(&mut self, name: &str, size: usize) {
        match &mut self.json {
            Some(json) => json.sizes.push(json!({ "name": name, "size": size })),
            None => self.print(&format!("  {name:<52} {size:>7}")),
        }
    }

    /// Print the object, with these fields before what was gathered.
    fn finish(&mut self, mut object: Value) {
        let Some(json) = self.json.take() else { return };
        object["rows"] = json.rows.into();
        object["sizes"] = json.sizes.into();
        object["notes"] = json.notes.into();
        self.print(&object.to_string());
    }
}

/// A line that is neither a heading nor a measurement.
fn put(out: &mut Paper<'_>, line: &str) {
    match &mut out.json {
        Some(_) if line.is_empty() => {}
        Some(json) => json.notes.push(json!({
            "section": json.section,
            "text": line.trim_start(),
        })),
        None => out.print(line),
    }
}

/// One tool call through the host, timed from this side of the pipe.
struct Reply {
    data: Value,
    failed: bool,
    took: Duration,
    /// Bytes of the reply as the command line prints it: as text, and as
    /// JSON with `--json`.
    text_bytes: usize,
    json_bytes: usize,
}

fn tool(door: &mut Door, name: &str, arguments: Value) -> Result<Reply, Fail> {
    let begun = Instant::now();
    let mut result = door.call(name, arguments)?;
    let took = begun.elapsed();
    let text_bytes = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .map(|text| text.len() + 1)
        .sum();
    let data = result["structuredContent"].take();
    Ok(Reply {
        failed: result["isError"] == true,
        json_bytes: data.to_string().len() + 1,
        data,
        took,
        text_bytes,
    })
}

/// The error code of a failed reply. Only the engine's own code words are
/// passed on; a message could hold text from the screen.
fn code(data: &Value) -> &'static str {
    const WORDS: [&str; 11] = [
        "not_found",
        "stale_ref",
        "timeout",
        "refused",
        "stopped",
        "paused",
        "no_access",
        "out_of_scope",
        "unsupported",
        "invalid",
        "os",
    ];
    let word = data["error"]["code"]
        .as_str()
        .or_else(|| data["error"].as_str())
        .unwrap_or("");
    WORDS
        .into_iter()
        .find(|known| *known == word)
        .unwrap_or("error")
}

/// A short word of the engine's own, such as a route name. Anything else is
/// replaced, so no text from the screen can pass through here.
fn word(v: &Value) -> String {
    match v.as_str() {
        Some(s)
            if !s.is_empty()
                && s.len() <= 24
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') =>
        {
            s.to_string()
        }
        _ => "other".to_string(),
    }
}

/// The sizes that need no engine: what is put in front of the model before
/// the first call.
fn fixed_sizes(out: &mut Paper<'_>) {
    out.heading("sizes in bytes (a model pays roughly one token for four bytes)");
    #[cfg(feature = "mcp")]
    {
        out.size(
            "MCP tools/list: the tool definitions",
            crate::tools::definitions().to_string().len(),
        );
        out.size("MCP server instructions", crate::tools::INSTRUCTIONS.len());
    }
    out.size(
        "skill description (characters)",
        crate::skill::description().chars().count(),
    );
    out.size("SKILL.md, the whole file", crate::skill::TEXT.len());
}

/// The size of one `see` reply, as text and as JSON.
fn reply_sizes(out: &mut Paper<'_>, what: &str, sizes: Sizes) {
    match sizes {
        Ok((text, json)) => {
            out.size(&format!("see reply, {what}: text"), text);
            out.size(&format!("see reply, {what}: --json"), json);
        }
        Err(why) => put(out, &format!("  see reply, {what}: not read ({why})")),
    }
}

/// The bytes of one `see` reply as text and as JSON, or the error's code
/// word when the window could not be read.
type Sizes = Result<(usize, usize), &'static str>;

/// How long a window that has only just opened gets to appear.
const NEW_WINDOW: Duration = Duration::from_secs(5);
/// A window that is there already is read once.
const AT_ONCE: Duration = Duration::ZERO;

/// `see` one window and return the sizes of the reply. A window that has
/// only just opened gets a moment to appear.
fn see_sizes(door: &mut Door, arguments: &Value, patience: Duration) -> Result<Sizes, Fail> {
    let begun = Instant::now();
    loop {
        let reply = tool(door, "see", arguments.clone())?;
        if !reply.failed {
            return Ok(Ok((reply.text_bytes, reply.json_bytes)));
        }
        if begun.elapsed() >= patience {
            return Ok(Err(code(&reply.data)));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `bench --sizes`: the sizes and nothing else. `fixture` is the checked
/// path of the test window program, if one is to be started.
fn run_sizes(opts: &Options, fixture: Option<&Path>, out: &mut Paper<'_>) -> Result<i32, Fail> {
    out.title(&format!(
        "deskhawk sizes {}, {}",
        env!("CARGO_PKG_VERSION"),
        Utc::now().iso()
    ));
    fixed_sizes(out);
    let mut door = Door::open(opts.fake, CLIENT)?;
    let (what, sizes) = match fixture {
        _ if opts.fake => (
            "the fake desktop's window",
            see_sizes(&mut door, &json!({ "window": FAKE_WINDOW }), AT_ONCE)?,
        ),
        Some(_) if engine_stopped(&mut door)? => {
            put(out, &format!("  see reply: not measured: {STOPPED}"));
            return Ok(1);
        }
        Some(path) => match start_fixture(path) {
            Ok((fixture, hwnd)) => {
                let window = json!({ "window": format!("0x{hwnd:x}") });
                let sizes = see_sizes(&mut door, &window, NEW_WINDOW);
                drop(fixture);
                ("the fixture's window", sizes?)
            }
            Err(why) => {
                put(out, &format!("  see reply: not measured: {why}"));
                return Ok(1);
            }
        },
        None => (
            "the focused window",
            see_sizes(&mut door, &json!({}), AT_ONCE)?,
        ),
    };
    reply_sizes(out, what, sizes);
    Ok(i32::from(sizes.is_err()))
}

/// Run the bench. Returns the process exit code.
pub fn run(opts: &Options, out: &mut dyn Write) -> Result<i32, Fail> {
    let out = &mut Paper::new(opts.json, out);
    let mut about = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "time": Utc::now().iso(),
    });
    let done = run_on(opts, out, &mut about)?;
    out.finish(about);
    Ok(done)
}

/// The same on this paper. What the JSON object says of the whole run goes
/// into `about`.
fn run_on(opts: &Options, out: &mut Paper<'_>, about: &mut Value) -> Result<i32, Fail> {
    // The fake desktop starts nothing, whatever `--fixture` names.
    let fixture = match &opts.fixture {
        Some(given) if !opts.fake => {
            let this = std::env::current_exe()
                .map_err(|e| Fail::Runtime(format!("cannot find this program's own file: {e}")))?;
            Some(allowed_fixture(given, &this)?)
        }
        _ => None,
    };
    if opts.sizes {
        return run_sizes(opts, fixture.as_deref(), out);
    }
    let runs = opts.runs.clamp(1, MAX_RUNS);
    let begun = Instant::now();
    let mut door = Door::open(opts.fake, CLIENT)?;
    let first_connect = begun.elapsed();
    let status = tool(&mut door, "status", json!({}))?;
    about["platform"] = json!(word(&status.data["platform"]));
    about["runs"] = json!(runs);
    about["host_pid"] = door.host["pid"].clone();
    about["first_connect_ms"] = json!(ms(first_connect.as_secs_f64() * 1000.0));
    out.title(&format!(
        "deskhawk bench {} on {}, {}, {runs} runs",
        env!("CARGO_PKG_VERSION"),
        word(&status.data["platform"]),
        Utc::now().iso()
    ));
    put(
        out,
        &format!(
            "measured through the engine host (process {}); the first connection took {:.3} ms, starting the host if it was not running",
            door.host["pid"].as_u64().unwrap_or(0),
            first_connect.as_secs_f64() * 1000.0
        ),
    );
    put(
        out,
        "timings are wall-clock milliseconds for one whole call, seen from the caller",
    );
    put(
        out,
        "each row names its first call apart: median, min and max are of the calls after it, n counts them all",
    );
    put(out, "see is timed in two ways:");
    put(
        out,
        "  in quick succession: one call right after the other, so most answers can come from the engine's memory",
    );
    put(
        out,
        &format!(
            "  after a pause: {} ms of rest before each call, so the window is read again, as for an agent that calls seconds apart",
            PAUSE.as_millis()
        ),
    );
    put(
        out,
        "no window title and no text from this PC is printed: windows are numbered",
    );
    if status.data["state"] == "stopped" {
        put(out, "");
        put(out, STOPPED);
        return Ok(1);
    }

    let mut failed = false;
    bench_status(&mut door, opts.fake, runs, out)?;
    bench_focused(&mut door, runs, out)?;
    let windows = bench_windows(&mut door, runs, out)?;
    failed |= windows.is_none();
    bench_each_window(&mut door, windows.as_deref().unwrap_or(&[]), runs, out)?;
    // The window whose `see` reply is sized at the end.
    let sized: (&str, Sizes);
    if opts.fake && opts.fixture.is_some() {
        put(out, "");
        out.heading("fixture: the fake desktop's own window (nothing was started)");
        failed |= !bench_acting(&mut door, FAKE_WINDOW, runs, out)?;
        let sizes = see_sizes(&mut door, &json!({ "window": FAKE_WINDOW }), AT_ONCE)?;
        sized = ("the fake desktop's window", sizes);
    } else if let Some(path) = &fixture {
        let (ok, sizes) = bench_fixture(&mut door, path, runs, out)?;
        failed |= !ok;
        sized = ("the fixture's window", sizes);
    } else {
        sized = (
            "the focused window",
            see_sizes(&mut door, &json!({}), AT_ONCE)?,
        );
    }
    failed |= !bench_command_line(&mut door, opts.fake, runs, out)?;
    put(out, "");
    fixed_sizes(out);
    reply_sizes(out, sized.0, sized.1);
    Ok(i32::from(failed))
}

fn bench_status(door: &mut Door, fake: bool, runs: usize, out: &mut Paper<'_>) -> Result<(), Fail> {
    put(out, "");
    out.heading("status");
    let mut calls = Samples::default();
    for _ in 0..runs {
        calls.add(tool(door, "status", json!({}))?.took);
    }
    out.row("status, one connection", &calls);
    let mut connects = Samples::default();
    for _ in 0..runs {
        let begun = Instant::now();
        let mut fresh = Door::open(fake, CLIENT)?;
        fresh.call("status", json!({}))?;
        connects.add(begun.elapsed());
    }
    out.row("connect, hello and status", &connects);
    Ok(())
}

struct SeeReport {
    whole: Samples,
    read: Samples,
    first_ms: Option<f64>,
    listed: usize,
    total: u64,
    has_tree: bool,
    error: Option<&'static str>,
}

/// Time `see` with these arguments: up to `runs` calls with this rest before
/// each, within this budget, stopping at the first error.
fn time_see(
    door: &mut Door,
    arguments: &Value,
    runs: usize,
    rest: Duration,
    budget: Duration,
) -> Result<SeeReport, Fail> {
    let mut r = SeeReport {
        whole: Samples::default(),
        read: Samples::default(),
        first_ms: None,
        listed: 0,
        total: 0,
        has_tree: false,
        error: None,
    };
    let begun = Instant::now();
    for _ in 0..runs {
        std::thread::sleep(rest);
        let reply = tool(door, "see", arguments.clone())?;
        if reply.failed {
            r.error = Some(code(&reply.data));
            break;
        }
        r.first_ms.get_or_insert(reply.took.as_secs_f64() * 1000.0);
        r.whole.add(reply.took);
        r.read
            .add_ms(reply.data["read_ms"].as_f64().unwrap_or(f64::NAN));
        r.listed = reply.data["elements"].as_array().map_or(0, Vec::len);
        r.total = reply.data["total"].as_u64().unwrap_or(0);
        r.has_tree = reply.data["has_tree"] == true;
        if begun.elapsed() > budget {
            break;
        }
    }
    Ok(r)
}

fn bench_focused(door: &mut Door, runs: usize, out: &mut Paper<'_>) -> Result<(), Fail> {
    put(out, "");
    out.heading("see, focused window (scope interactive, max 250)");
    see_both_ways(door, &json!({}), runs, WINDOW_BUDGET, out)?;
    put(out, "");
    out.heading(&format!(
        "see, focused window, every element (scope all, offscreen too, max {SEE_ALL_MAX})"
    ));
    let every = json!({ "scope": "all", "offscreen": true, "max": SEE_ALL_MAX });
    see_both_ways(door, &every, runs, PAUSED_BUDGET, out)
}

/// `see` with these arguments in quick succession, within this budget, and
/// after a pause.
fn see_both_ways(
    door: &mut Door,
    arguments: &Value,
    runs: usize,
    budget: Duration,
    out: &mut Paper<'_>,
) -> Result<(), Fail> {
    let r = time_see(door, arguments, runs, Duration::ZERO, budget)?;
    if let Some(first) = r.first_ms {
        put(
            out,
            &if r.has_tree {
                format!(
                    "  {} elements listed of {} in the window; first call {first:.3} ms",
                    r.listed, r.total
                )
            } else {
                format!("  no accessibility data; first call {first:.3} ms")
            },
        );
    }
    see_rows(&r, "see in quick succession", out);
    if r.error.is_none() {
        let r = time_see(door, arguments, runs, PAUSE, PAUSED_BUDGET)?;
        see_rows(&r, "see after a pause", out);
    }
    Ok(())
}

/// The rows of one way to call `see`.
fn see_rows(r: &SeeReport, label: &str, out: &mut Paper<'_>) {
    if !r.whole.0.is_empty() {
        out.row(label, &r.whole);
        out.row("  of which the engine's read", &r.read);
    }
    if let Some(code) = r.error {
        let after = r.whole.0.len();
        put(out, &format!("  {label}: error {code} after {after} calls"));
    }
}

/// A window to read: its id as the selector the tools take, and whether it
/// is minimized. Its title stays in the host's reply and is never kept.
struct Window {
    id: String,
    minimized: bool,
}

/// Time the window list. Returns the windows that have accessibility data,
/// or `None` when the list cannot be read.
fn bench_windows(
    door: &mut Door,
    runs: usize,
    out: &mut Paper<'_>,
) -> Result<Option<Vec<Window>>, Fail> {
    put(out, "");
    out.heading("window list");
    let mut times = Samples::default();
    let mut count = (0, 0);
    let mut readable = Vec::new();
    for _ in 0..runs {
        let reply = tool(door, "see", json!({ "window": "*" }))?;
        if reply.failed {
            put(out, &format!("  error {}", code(&reply.data)));
            return Ok(None);
        }
        times.add(reply.took);
        let empty = Vec::new();
        let list = reply.data["windows"].as_array().unwrap_or(&empty);
        readable = list
            .iter()
            .filter(|w| w["accessible"] == true)
            .filter_map(|w| {
                Some(Window {
                    id: w["id"].as_str()?.to_string(),
                    minimized: w["minimized"] == true,
                })
            })
            .collect();
        count = (list.len(), readable.len());
    }
    put(
        out,
        &format!("  {} windows, {} with accessibility data", count.0, count.1),
    );
    out.row("windows", &times);
    Ok(Some(readable))
}

fn bench_each_window(
    door: &mut Door,
    windows: &[Window],
    runs: usize,
    out: &mut Paper<'_>,
) -> Result<(), Fail> {
    put(out, "");
    out.heading(&format!(
            "see, each window with accessibility data (scope all, offscreen too, max {SEE_ALL_MAX}), in quick succession"
        ),
    );
    let mut elements = 0;
    let mut medians = Samples::default();
    for (index, w) in windows.iter().enumerate() {
        let number = index + 1;
        let arguments =
            json!({ "window": w.id, "scope": "all", "offscreen": true, "max": SEE_ALL_MAX });
        let r = time_see(door, &arguments, runs, Duration::ZERO, WINDOW_BUDGET)?;
        let state = if w.minimized { " (minimized)" } else { "" };
        match (r.whole.numbers(), r.error) {
            (Some(numbers), error) => {
                let mut more = json!({ "elements": r.total, "minimized": w.minimized });
                if let Some(code) = error {
                    more["error"] = json!(code);
                }
                out.row_with(
                    &format!(
                        "  window {number:>2}{state}: {:>5} elements   {numbers}{}",
                        r.total,
                        match error {
                            Some(code) => format!("   then error {code}"),
                            None => String::new(),
                        }
                    ),
                    &format!("window {number}"),
                    &r.whole,
                    more,
                );
                elements += r.total;
                medians.add_ms(r.whole.typical().unwrap_or(f64::NAN));
            }
            (None, Some(code)) => put(out, &format!("  window {number:>2}{state}: error {code}")),
            (None, None) => {}
        }
    }
    if let Some((median, min, max)) = medians.summary() {
        put(
            out,
            &format!(
                "  {} windows read, {elements} elements in all; per-window medians: median {median:.3} ms, min {min:.3}, max {max:.3}",
                medians.0.len()
            ),
        );
    } else {
        put(out, "  no window could be read");
    }
    Ok(())
}

// ------------------------------------------------------------------ fixture

/// The fixture process. It is stopped through the handle of the process this
/// program started, never by name.
struct Fixture {
    child: Child,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_fixture(path: &Path) -> Result<(Fixture, u64), String> {
    let mut child = Command::new(path)
        .args(["--timeout-s", "300"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start the fixture: {e}"))?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let mut fixture = Fixture { child };
    let Some(stdout) = stdout else {
        return Err("the fixture has no output to read".into());
    };
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::Builder::new()
        .name("deskhawk-bench-fixture".into())
        .spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
    if reader.is_err() {
        return Err("cannot start a thread to read the fixture's output".into());
    }
    let line = match rx.recv_timeout(FIXTURE_START) {
        Ok(line) => line,
        Err(_) => return Err("the fixture did not report its window in time".into()),
    };
    match parse_ready(&line) {
        Some((hwnd, reported)) if reported == pid => Ok((fixture, hwnd)),
        Some(_) => Err("the fixture reported another process id than the one started".into()),
        None => {
            // It may have exited already; make sure it is gone either way.
            let _ = fixture.child.try_wait();
            Err("the fixture's first line was not \"ready hwnd=<n> pid=<n>\"".into())
        }
    }
}

/// `ready hwnd=<decimal handle> pid=<pid>`.
fn parse_ready(line: &str) -> Option<(u64, u32)> {
    let mut words = line.split_whitespace();
    if words.next()? != "ready" {
        return None;
    }
    let hwnd = words.next()?.strip_prefix("hwnd=")?.parse().ok()?;
    let pid = words.next()?.strip_prefix("pid=")?.parse().ok()?;
    Some((hwnd, pid))
}

/// Measure acting on the fixture. Also returns the sizes of one `see` reply
/// for its window, taken before the fixture is stopped.
fn bench_fixture(
    door: &mut Door,
    path: &Path,
    runs: usize,
    out: &mut Paper<'_>,
) -> Result<(bool, Sizes), Fail> {
    put(out, "");
    out.heading("fixture: started for this bench, stopped at its end");
    if engine_stopped(door)? {
        put(out, &format!("  not measured: {STOPPED}"));
        return Ok((false, Err("the engine is stopped")));
    }
    let (fixture, hwnd) = match start_fixture(path) {
        Ok(started) => started,
        Err(why) => {
            put(out, &format!("  not measured: {why}"));
            return Ok((false, Err("the fixture did not start")));
        }
    };
    let window = format!("0x{hwnd:x}");
    // The fixture is stopped whatever these two calls return.
    let ok = bench_acting(door, &window, runs, out);
    let sizes = see_sizes(door, &json!({ "window": window }), NEW_WINDOW);
    drop(fixture);
    Ok((ok?, sizes?))
}

/// The elements of a `find` reply, across its window groups.
fn found(data: &Value) -> impl Iterator<Item = &Value> {
    data["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| group["elements"].as_array())
        .flatten()
}

/// Find the fixture's `Add` button. The window may need a moment to appear.
fn find_add(door: &mut Door, window: &str) -> Result<Result<String, &'static str>, Fail> {
    let begun = Instant::now();
    loop {
        let reply = tool(
            door,
            "find",
            json!({ "query": "Add", "role": "button", "window": window, "max": 10 }),
        )?;
        let hit = found(&reply.data)
            .find(|e| e["name"] == "Add")
            .and_then(|e| e["ref"].as_str());
        if let Some(r) = hit {
            return Ok(Ok(r.to_string()));
        }
        if begun.elapsed() > Duration::from_secs(5) {
            return Ok(Err(if reply.failed {
                code(&reply.data)
            } else {
                "not_found"
            }));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The number on the fixture's `Count: N` label.
fn read_count(door: &mut Door, window: &str) -> Result<Option<u64>, Fail> {
    let reply = tool(
        door,
        "find",
        json!({ "query": "Count:", "window": window, "max": 10 }),
    )?;
    let count = found(&reply.data).find_map(|e| {
        e["name"]
            .as_str()?
            .strip_prefix("Count: ")?
            .trim()
            .parse()
            .ok()
    });
    Ok(count)
}

fn of_window(changes: &Value, window: &str) -> bool {
    changes
        .as_array()
        .is_some_and(|list| list.iter().any(|c| c["window"] == window))
}

fn tally(list: &mut Vec<(String, usize)>, word: String) {
    match list.iter_mut().find(|(w, _)| *w == word) {
        Some((_, n)) => *n += 1,
        None => list.push((word, 1)),
    }
}

/// Measure `see`, `act` and how soon a change can be read, on a window that
/// has the fixture's `Add` button and `Count: N` label.
fn bench_acting(
    door: &mut Door,
    window: &str,
    runs: usize,
    out: &mut Paper<'_>,
) -> Result<bool, Fail> {
    let add = match find_add(door, window)? {
        Ok(r) => r,
        Err(code) => {
            put(
                out,
                &format!("  not measured: the Add button was not found ({code})"),
            );
            return Ok(false);
        }
    };
    let count_before = read_count(door, window)?;
    let see_arguments = json!({ "window": window });
    let paused = time_see(door, &see_arguments, runs, PAUSE, PAUSED_BUDGET)?;

    let mut see = Samples::default();
    let mut see_after = Samples::default();
    let mut act = Samples::default();
    let mut engine_ms = Samples::default();
    let mut visible = Samples::default();
    let (mut in_result, mut first_wait, mut done) = (0_usize, 0_usize, 0_usize);
    let mut routes: Vec<(String, usize)> = Vec::new();
    let mut effects: Vec<(String, usize)> = Vec::new();
    let mut problem: Option<String> = None;

    for _ in 0..runs {
        // Reading while nothing has changed.
        let reply = tool(door, "see", see_arguments.clone())?;
        if reply.failed {
            problem = Some(format!("see failed: {}", code(&reply.data)));
            break;
        }
        see.add(reply.took);

        let reply = tool(door, "act", json!({ "steps": [{ "invoke": add }] }))?;
        let returned = Instant::now();
        let step = &reply.data["steps"][0];
        if step.is_null() {
            problem = Some(format!("act failed: {}", code(&reply.data)));
            break;
        }
        let effect = word(&step["effect"]);
        if reply.failed || matches!(effect.as_str(), "failed" | "refused" | "skipped") {
            problem = Some(format!("act was {effect}: {}", word(&step["error"])));
            break;
        }
        act.add(reply.took);
        engine_ms.add_ms(step["ms"].as_f64().unwrap_or(f64::NAN));
        done += 1;
        if of_window(&step["changes"], window) {
            in_result += 1;
        }
        tally(&mut effects, effect);
        tally(&mut routes, word(&step["route"]));

        // From the call returning until the change can be read back: wait
        // for a change from the position the act started at.
        let mut since = reply.data["seq"].as_u64().unwrap_or(0);
        let mut waits = 0;
        loop {
            let left = VISIBLE_DEADLINE.saturating_sub(returned.elapsed());
            if left.is_zero() {
                break;
            }
            let reply = tool(
                door,
                "wait",
                json!({ "until": { "change": true }, "since": since, "timeout_ms": left.as_millis() as u64 }),
            )?;
            waits += 1;
            if reply.failed {
                break;
            }
            if of_window(&reply.data["changes"], window) {
                visible.add(returned.elapsed());
                if waits == 1 {
                    first_wait += 1;
                }
                break;
            }
            // Something else on the desktop changed: keep waiting from there.
            since = reply.data["seq"].as_u64().unwrap_or(since);
        }

        // Reading right after a change.
        let reply = tool(door, "see", see_arguments.clone())?;
        if !reply.failed {
            see_after.add(reply.took);
        }
    }

    out.row("see, nothing changed", &see);
    see_rows(&paused, "see, nothing changed, after a pause", out);
    out.row("see, right after a change", &see_after);
    out.row("act: invoke Add, whole call", &act);
    out.row("  of which the step itself", &engine_ms);
    out.row("act returned -> change read by wait", &visible);
    let words = |list: &[(String, usize)]| {
        if list.is_empty() {
            "none".to_string()
        } else {
            list.iter()
                .map(|(w, n)| format!("{w} x{n}"))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    put(
        out,
        &format!(
            "  {done} of {runs} steps ran; effect: {}; route: {}",
            words(&effects),
            words(&routes),
        ),
    );
    put(
        out,
        &format!(
            "  the change was in the step's own result {in_result} times and in the first wait after it {first_wait} times; never read within {} ms: {}",
            VISIBLE_DEADLINE.as_millis(),
            done - visible.0.len()
        ),
    );
    match (count_before, read_count(door, window)?) {
        (Some(a), Some(b)) => put(
            out,
            &format!(
                "  the fixture's counter went from {a} to {b} ({} presses landed)",
                b.saturating_sub(a)
            ),
        ),
        _ => put(out, "  the fixture's counter could not be read back"),
    }
    Ok(match problem {
        Some(why) => {
            put(out, &format!("  stopped early: {why}"));
            false
        }
        None => done == runs && paused.error.is_none(),
    })
}

/// What an agent pays for one command: a whole `deskhawk status`, from the
/// start of the process to its exit.
fn bench_command_line(
    door: &mut Door,
    fake: bool,
    runs: usize,
    out: &mut Paper<'_>,
) -> Result<bool, Fail> {
    put(out, "");
    out.heading("command line: a whole `deskhawk status`, process start to exit");
    if engine_stopped(door)? {
        put(out, &format!("  not measured: {STOPPED}"));
        return Ok(false);
    }
    let program = match std::env::current_exe() {
        Ok(path) => path,
        Err(_) => {
            put(out, "  not measured: this program's own path is unknown");
            return Ok(false);
        }
    };
    let mut times = Samples::default();
    let mut bad = 0_usize;
    for _ in 0..runs {
        let mut command = Command::new(&program);
        if fake {
            command.arg("--fake");
        }
        command
            .args(["--client", CLIENT, "status"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let begun = Instant::now();
        match command.status() {
            Ok(status) if status.success() => times.add(begun.elapsed()),
            _ => bad += 1,
        }
    }
    out.row("deskhawk status", &times);
    if bad > 0 {
        put(
            out,
            &format!("  {bad} of {runs} runs did not exit with code 0"),
        );
    }
    Ok(bad == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_min_max() {
        let mut s = Samples::default();
        assert!(s.summary().is_none());
        assert_eq!(s.line("x"), format!("  {:<36} no samples", "x"));
        for ms in [5.0, 1.0, 3.0] {
            s.add_ms(ms);
        }
        assert_eq!(s.summary(), Some((3.0, 1.0, 5.0)));
        assert_eq!(s.apart(), Some((5.0, Some((2.0, 1.0, 3.0)))));
        s.add(Duration::from_millis(7));
        assert_eq!(s.summary(), Some((4.0, 1.0, 7.0)));
        s.add_ms(f64::NAN);
        assert_eq!(s.0.len(), 4);
        assert!(s.line("label").contains(
            "median     3.000 ms   min     1.000   max     7.000   first     5.000   n=4"
        ));
        assert_eq!(s.typical(), Some(3.0));
    }

    #[test]
    fn as_json_a_row_has_the_numbers_of_its_line() {
        let mut out = Vec::new();
        let mut paper = Paper::new(true, &mut out);
        paper.title("only in the text");
        put(&mut paper, "a note before all sections");
        paper.heading("group");
        paper.row("whole", &Samples(vec![5.0, 1.0, 2.0, 4.00049]));
        paper.row("  of which", &Samples(vec![0.5]));
        paper.row("  of which", &Samples(vec![]));
        put(&mut paper, "");
        put(&mut paper, "  a note");
        paper.size("reply", 12);
        paper.finish(json!({ "version": "1" }));
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        let part = |n: usize, first: Value| {
            json!({ "section": "group", "name": "of which", "part_of": "whole", "n": n,
                "first_ms": first, "median_ms": null, "min_ms": null, "max_ms": null })
        };
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({
                "version": "1",
                "rows": [
                    { "section": "group", "name": "whole", "n": 4, "first_ms": 5.0,
                        "median_ms": 2.0, "min_ms": 1.0, "max_ms": 4.0 },
                    part(1, json!(0.5)),
                    part(0, json!(null)),
                ],
                "sizes": [{ "name": "reply", "size": 12 }],
                "notes": [
                    { "section": null, "text": "a note before all sections" },
                    { "section": "group", "text": "a note" },
                ],
            })
        );
    }

    #[test]
    fn one_call_alone_is_the_first_and_there_is_no_median() {
        let s = Samples(vec![5.0]);
        assert_eq!(s.apart(), Some((5.0, None)));
        assert_eq!(s.typical(), Some(5.0));
        let line = s.line("x");
        assert!(line.ends_with("first     5.000 ms, no call after it   n=1"));
        assert!(!line.contains("median"));
        assert_eq!(Samples::default().typical(), None);
    }

    #[test]
    fn the_rows_after_a_pause_add_under_ten_seconds() {
        // The engine keeps an answer for 100 ms.
        assert!(PAUSE > Duration::from_millis(100));
        // Three rows after a pause and one more in quick succession, each
        // with a last call that begins at the end of its time.
        let last = PAUSE + Duration::from_millis(300);
        assert!((PAUSED_BUDGET + last) * 4 < Duration::from_secs(10));
    }

    /// A folder of this test's own under `target`.
    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("tmp")
            .join(format!("deskhawk-unit-bench-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn refusal(result: Result<PathBuf, Fail>) -> String {
        match result {
            Err(Fail::Usage(text)) => text,
            Err(other) => panic!("not a usage error: {other:?}"),
            Ok(path) => panic!("accepted {}", path.display()),
        }
    }

    #[test]
    fn only_the_fixture_next_to_this_program_may_be_started() {
        let here = scratch("here");
        let elsewhere = scratch("elsewhere");
        let this = here.join(format!("deskhawk{}", std::env::consts::EXE_SUFFIX));
        for file in [
            this.clone(),
            here.join("deskhawk-fixture"),
            here.join("deskhawk-fixture.exe"),
            here.join("calc.exe"),
            here.join("deskhawk-fixture.bat"),
            elsewhere.join("deskhawk-fixture.exe"),
        ] {
            std::fs::write(&file, b"").unwrap();
        }
        std::fs::create_dir_all(here.join("sub")).unwrap();
        std::fs::write(here.join("sub").join("deskhawk-fixture.exe"), b"").unwrap();

        for name in ["deskhawk-fixture", "deskhawk-fixture.exe"] {
            let accepted = allowed_fixture(&here.join(name), &this).unwrap();
            assert_eq!(accepted, std::fs::canonicalize(here.join(name)).unwrap());
        }
        // Reached by another spelling of the same folder.
        let roundabout = here.join("sub").join("..").join("deskhawk-fixture.exe");
        assert!(allowed_fixture(&roundabout, &this).is_ok());

        for given in [
            here.join("calc.exe"),
            here.join("deskhawk-fixture.bat"),
            here.join("missing").join("deskhawk-fixture.exe"),
            here.join("sub").join("deskhawk-fixture.exe"),
            elsewhere.join("deskhawk-fixture.exe"),
            here.join("absent.exe"),
            here.join("sub"),
        ] {
            assert_eq!(
                refusal(allowed_fixture(&given, &this)),
                "bench: the test window program must be deskhawk-fixture next to this program",
                "{}",
                given.display()
            );
        }
        // A folder of that name is not a program.
        let folder = scratch("folder");
        let that = folder.join("deskhawk");
        std::fs::write(&that, b"").unwrap();
        std::fs::create_dir_all(folder.join("deskhawk-fixture")).unwrap();
        assert!(allowed_fixture(&folder.join("deskhawk-fixture"), &that).is_err());
        for dir in [here, elsewhere, folder] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn the_ready_line() {
        assert_eq!(
            parse_ready("ready hwnd=198734 pid=4242\r\n"),
            Some((198734, 4242))
        );
        assert_eq!(parse_ready("ready hwnd=198734"), None);
        assert_eq!(parse_ready("starting hwnd=1 pid=2"), None);
        assert_eq!(parse_ready("ready hwnd=0x10 pid=2"), None);
        assert_eq!(parse_ready(""), None);
    }

    #[test]
    fn only_the_engines_own_words_are_passed_on() {
        assert_eq!(
            code(&json!({"error": {"code": "stale_ref", "message": "Secret window"}})),
            "stale_ref"
        );
        assert_eq!(code(&json!({"error": {"code": "Secret window"}})), "error");
        assert_eq!(code(&json!({"error": "stopped"})), "stopped");
        assert_eq!(code(&json!({})), "error");
        assert_eq!(word(&json!("pattern")), "pattern");
        assert_eq!(word(&json!("no_change")), "no_change");
        assert_eq!(word(&json!("Fake Editor")), "other");
        assert_eq!(word(&json!("")), "other");
        assert_eq!(word(&json!(null)), "other");
        assert_eq!(word(&json!("x".repeat(25))), "other");
    }

    #[test]
    fn changes_are_matched_by_window_and_elements_found_across_groups() {
        let changes = json!([{"window": "0x10", "seq": 4}, {"seq": 5}]);
        assert!(of_window(&changes, "0x10"));
        assert!(!of_window(&changes, "0x11"));
        assert!(!of_window(&json!(null), "0x10"));
        let data = json!({"groups": [
            {"window": {"id": "0x10"}, "elements": [{"ref": "e1", "name": "Count: 7"}]},
            {"window": {"id": "0x11"}, "elements": [{"ref": "e2", "name": "Add"}]},
        ]});
        assert_eq!(found(&data).count(), 2);
        assert_eq!(found(&json!({})).count(), 0);
        let mut list = Vec::new();
        tally(&mut list, "pattern".into());
        tally(&mut list, "input".into());
        tally(&mut list, "pattern".into());
        assert_eq!(list, [("pattern".to_string(), 2), ("input".to_string(), 1)]);
    }
}
