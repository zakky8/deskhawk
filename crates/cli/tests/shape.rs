//! The shape of every JSON reply, held still: the names of its fields and the
//! kinds of their values, never the values. With them the exit codes, the
//! error codes and the effect words.
//!
//! The shapes are saved in `tests/shapes/`. A new field may come. One that is
//! missing, has another name or another kind of value fails the test, and so
//! does another exit code, error code or effect word. A program that reads
//! these replies breaks on exactly that.
//!
//! What a line of a saved shape says:
//!
//! ```text
//! steps[].error: string = refused | stale_ref, not in every
//! ```
//!
//! The field `error` of the items of the list `steps` is a string, the ones
//! met are these two, and some items do not have it. The words are written
//! down for the fields `code`, `effect` and `kind`, and for the `error` of a
//! step. An item with a `kind` is kept apart from those of another kind:
//! `changes[window_moved].rect`. `(exit)` is the exit code of the command and
//! `(prints)` what it writes to its standard output.
//!
//! Every run writes the shapes as they are now under `target/`, and a failure
//! names the file. To save a new field or a new reply, compare that file with
//! the saved one and copy the new lines by hand. Nothing here writes into
//! `tests/shapes/`, so no run can hide what it was to find.
//!
//! Only the pretend desktop is used (`--fake`). Every test has its own pipe
//! name and its own folders under `target/`, and no command may start a host
//! by itself, so no test reaches a real engine host.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use deskhawk_core::{Change, ChangeKind, Effect, Element, ErrorCode, Rect};
use serde_json::{json, Value};

const EXE: &str = env!("CARGO_BIN_EXE_deskhawk");
/// The longest that one reply may take.
const PATIENCE: Duration = Duration::from_secs(20);

/// The saved files, each with the test that makes its replies.
const FILES: [&str; 10] = [
    "act.txt",
    "bench.txt",
    "door.txt",
    "exit_codes.txt",
    "limit.txt",
    "mcp.txt",
    "options.txt",
    "read.txt",
    "status.txt",
    "words.txt",
];

// ---------------------------------------------------------------- the shape

/// What is known of one field, or of one thing about a reply.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Field {
    kinds: BTreeSet<String>,
    /// The words met, for a field whose words belong to the contract.
    words: BTreeSet<String>,
    /// It is not in every item of its list.
    sometimes: bool,
}

impl Field {
    fn of(kind: &str) -> Self {
        Self {
            kinds: [kind.to_string()].into(),
            ..Self::default()
        }
    }

    fn line(&self) -> String {
        let join = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>().join(" | ");
        let mut line = join(&self.kinds);
        if !self.words.is_empty() {
            line.push_str(&format!(" = {}", join(&self.words)));
        }
        if self.sometimes {
            line.push_str(", not in every");
        }
        line
    }

    fn read(line: &str) -> Self {
        let set = |text: &str| text.split(" | ").map(str::to_string).collect();
        let (line, sometimes) = match line.strip_suffix(", not in every") {
            Some(line) => (line, true),
            None => (line, false),
        };
        let (kinds, words) = match line.split_once(" = ") {
            Some((kinds, words)) => (kinds, set(words)),
            None => (line, BTreeSet::new()),
        };
        Self {
            kinds: set(kinds),
            words,
            sometimes,
        }
    }
}

/// A reply by the paths of its fields.
type Shape = BTreeMap<String, Field>;

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        // A program that reads a whole number does not take 3.0 for one.
        Value::Number(n) if n.is_f64() => "number",
        Value::Number(_) => "whole number",
        Value::String(_) => "string",
        Value::Array(_) => "list",
        Value::Object(_) => "object",
    }
}

/// The word of a field whose words belong to the contract.
fn word(path: &str, value: &Value) -> Option<String> {
    let name = path.rsplit('.').next().unwrap_or(path);
    if !matches!(name, "code" | "effect" | "kind" | "error") {
        return None;
    }
    match value {
        // `error` is a code in the result of a step, and a sentence elsewhere.
        Value::String(text) if name != "error" || path.ends_with("].error") => Some(text.clone()),
        Value::Number(n) if name == "code" => Some(n.to_string()),
        _ => None,
    }
}

fn shape_of(value: &Value) -> Shape {
    let mut shape = Shape::new();
    walk("", value, &mut shape);
    shape
}

fn walk(path: &str, value: &Value, shape: &mut Shape) {
    let mut field = Field::of(kind(value));
    field.words.extend(word(path, value));
    shape.insert(if path.is_empty() { "(all)" } else { path }.into(), field);
    match value {
        Value::Object(map) => {
            for (name, value) in map {
                let below = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}.{name}")
                };
                walk(&below, value, shape);
            }
        }
        Value::Array(items) => {
            let mut groups: BTreeMap<String, Vec<Shape>> = BTreeMap::new();
            for item in items {
                let below = format!("{path}[{}]", item["kind"].as_str().unwrap_or(""));
                let mut one = Shape::new();
                walk(&below, item, &mut one);
                groups.entry(below).or_default().push(one);
            }
            shape.extend(groups.into_values().flat_map(joined));
        }
        _ => {}
    }
}

/// The shape of the items of one list.
fn joined(items: Vec<Shape>) -> Shape {
    let all = items.len();
    let mut met: BTreeMap<String, usize> = BTreeMap::new();
    let mut shape = Shape::new();
    for (path, field) in items.into_iter().flatten() {
        *met.entry(path.clone()).or_default() += 1;
        let together = shape.entry(path).or_default();
        together.kinds.extend(field.kinds);
        together.words.extend(field.words);
        together.sometimes |= field.sometimes;
    }
    for (path, field) in &mut shape {
        field.sometimes |= met[path] < all;
    }
    shape
}

/// What a reader of the saved shape would miss in the shape of now.
fn broken(saved: &Shape, now: &Shape) -> Vec<String> {
    let mut found = Vec::new();
    for (path, was) in saved {
        let Some(is) = now.get(path) else {
            found.push(format!("`{path}` is missing (it was: {})", was.line()));
            continue;
        };
        // That it is in every item now, and was not, breaks nobody.
        if is.kinds != was.kinds || is.words != was.words || (is.sometimes && !was.sometimes) {
            found.push(format!(
                "`{path}` is another (it was: {}; it is: {})",
                was.line(),
                is.line()
            ));
        }
    }
    found
}

// ----------------------------------------------------------- the saved files

/// The replies of one file, by a name that says what was asked.
#[derive(Default)]
struct Replies(BTreeMap<String, Shape>);

impl Replies {
    fn add(&mut self, name: &str, shape: Shape) {
        let before = self.0.insert(name.to_string(), shape);
        assert!(before.is_none(), "two replies are called {name:?}");
    }

    fn add_json(&mut self, name: &str, reply: &Value) {
        self.add(name, shape_of(reply));
    }

    fn text(&self) -> String {
        let mut text = String::new();
        for (name, shape) in &self.0 {
            // An empty line between two replies, none at the end.
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("== {name}\n"));
            for (path, field) in shape {
                text.push_str(&format!("{path}: {}\n", field.line()));
            }
        }
        text
    }

    fn read(text: &str) -> Self {
        let mut replies = Self::default();
        let mut name = String::new();
        for line in text.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
            if let Some(next) = line.strip_prefix("== ") {
                name = next.to_string();
                replies.add(&name, Shape::new());
                continue;
            }
            let (path, field) = line
                .split_once(": ")
                .unwrap_or_else(|| panic!("not a line of a shape: {line}"));
            let shape = replies.0.get_mut(&name).expect("a name before the fields");
            let before = shape.insert(path.to_string(), Field::read(field));
            assert!(before.is_none(), "{name}: `{path}` is there twice");
        }
        replies
    }

    /// Compare with what is saved. Fails with everything that is wrong.
    fn check(&self, file: &str) {
        assert!(FILES.contains(&file), "{file} is not in the list");
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("shapes-now");
        std::fs::create_dir_all(&folder).expect("a folder under target/tmp");
        let now = folder.join(file);
        std::fs::write(&now, self.text()).expect("the shapes of now");

        let saved = Self::read(&std::fs::read_to_string(saved_file(file)).unwrap_or_default());
        let mut wrong = Vec::new();
        for (name, was) in &saved.0 {
            match self.0.get(name) {
                Some(is) => {
                    wrong.extend(broken(was, is).iter().map(|why| format!("{name}: {why}")));
                }
                None => wrong.push(format!("{name}: no such reply was made")),
            }
        }
        for name in self.0.keys().filter(|name| !saved.0.contains_key(*name)) {
            wrong.push(format!("{name}: this reply is not saved"));
        }
        assert!(
            wrong.is_empty(),
            "tests/shapes/{file} does not hold any more. The shapes of now are in {}\n  {}",
            now.display(),
            wrong.join("\n  ")
        );
    }
}

fn saved_file(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("shapes")
        .join(file)
}

// ----------------------------------------------------------------- the world

static NEXT: AtomicU32 = AtomicU32::new(0);

/// One test's own world: a pipe name, a folder under `target/tmp`, and the
/// hosts it started.
struct Bed {
    pipe: String,
    dir: PathBuf,
    state: PathBuf,
    hosts: Vec<Child>,
}

impl Bed {
    fn new(tag: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let me = std::process::id();
        let dir =
            PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("deskhawk-shape-{tag}-{me}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder under target/tmp");
        Self {
            pipe: format!("shape-{me}-{n}-{tag}"),
            state: dir.join("state"),
            dir,
            hosts: Vec::new(),
        }
    }

    /// The program on the pretend desktop, with this test's environment.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(EXE);
        command
            .arg("--fake")
            .args(args)
            .env("DESKHAWK_PIPE", &self.pipe)
            .env("DESKHAWK_STATE_DIR", &self.state)
            .env("DESKHAWK_AUDIT_DIR", self.dir.join("audit"))
            .env("DESKHAWK_NO_AUTOSTART", "1")
            .env("DESKHAWK_IDLE_EXIT_S", "120")
            .env("DESKHAWK_MCP_STRUCTURED", "1")
            .env_remove("DESKHAWK_DEBUG")
            .env_remove("DESKHAWK_CLIENT")
            .env_remove("DESKHAWK_PRESENCE")
            .env_remove("DESKHAWK_PACE")
            .stdin(Stdio::null());
        command
    }

    /// Run a command to its end. Returns its exit code and standard output.
    fn run(&self, args: &[&str]) -> (i32, String) {
        let done = self.command(args).output().expect("the program runs");
        let code = done.status.code().expect("an exit code");
        (code, String::from_utf8(done.stdout).expect("UTF-8"))
    }

    /// Run a command that has to go well and whose reply is of no interest.
    fn done(&self, args: &[&str]) {
        let (code, out) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {out}");
    }

    fn start_host(&mut self) {
        let host = self
            .command(&["serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the host starts");
        self.hosts.push(host);
        let begun = Instant::now();
        while self.run(&["status", "--client", "probe"]).0 != 0 {
            assert!(begun.elapsed() < PATIENCE, "the host did not come up");
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// The JSON reply of this command, and its exit code.
    fn json(&self, args: &[&str]) -> Shape {
        let (code, out) = self.run(args);
        let reply: Value = serde_json::from_str(out.trim())
            .unwrap_or_else(|e| panic!("{args:?} ended with {code} and no JSON ({e}): {out}"));
        assert!(reply.is_object(), "{args:?}: {reply}");
        let mut shape = shape_of(&reply);
        shape.insert("(exit)".into(), Field::of(&code.to_string()));
        shape
    }
}

impl Drop for Bed {
    fn drop(&mut self) {
        for host in &mut self.hosts {
            let _ = host.kill();
            let _ = host.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The JSON replies of commands, by what was asked.
struct Asked<'a> {
    bed: &'a Bed,
    replies: Replies,
}

impl<'a> Asked<'a> {
    fn of(bed: &'a Bed) -> Self {
        Self {
            bed,
            replies: Replies::default(),
        }
    }

    fn json(&mut self, name: &str, args: &[&str]) {
        self.replies.add(name, self.bed.json(args));
    }
}

/// One conversation in lines of JSON. A thread of its own reads and writes, so
/// a host that does not answer ends the test and does not hold it up.
struct Talk {
    lines: mpsc::Sender<String>,
    replies: mpsc::Receiver<Value>,
    next_id: u64,
}

impl Talk {
    /// With the engine host of this test, over its pipe or socket: one reply
    /// is read for each line, because a pipe opened like this does one thing
    /// at a time.
    fn with_host(bed: &Bed) -> Self {
        #[cfg(windows)]
        let (reader, mut writer) = {
            let mut open = std::fs::OpenOptions::new();
            let pipe = open.read(true).write(true);
            let begun = Instant::now();
            let pipe = loop {
                match pipe.open(format!(r"\\.\pipe\deskhawk-{}", bed.pipe)) {
                    Ok(pipe) => break pipe,
                    // Every instance is taken for a moment.
                    Err(e) => assert!(begun.elapsed() < PATIENCE, "the pipe: {e}"),
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            (pipe.try_clone().expect("a second handle"), pipe)
        };
        #[cfg(unix)]
        let (reader, mut writer) = {
            use std::os::unix::fs::MetadataExt;
            // The host makes its folder with the number of its user.
            let user = std::fs::metadata(&bed.dir).expect("our folder").uid();
            let base = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty());
            let base = base.map_or_else(std::env::temp_dir, PathBuf::from);
            let path = base
                .join(format!("deskhawk-{user}"))
                .join(format!("{}.sock", bed.pipe));
            let socket = std::os::unix::net::UnixStream::connect(path).expect("the socket");
            (socket.try_clone().expect("a second handle"), socket)
        };
        let (lines, to_send) = mpsc::channel::<String>();
        let (tell, replies) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            for line in to_send {
                let mut reply = String::new();
                if writer.write_all(line.as_bytes()).is_err()
                    || !matches!(reader.read_line(&mut reply), Ok(n) if n > 0)
                {
                    return;
                }
                let reply = serde_json::from_str(&reply).expect("a line of JSON");
                if tell.send(reply).is_err() {
                    return;
                }
            }
        });
        Self {
            lines,
            replies,
            next_id: 0,
        }
    }

    fn send(&mut self, line: &str) {
        self.lines.send(format!("{line}\n")).expect("a reader");
    }

    /// The next line that comes.
    fn next(&mut self) -> Value {
        self.replies.recv_timeout(PATIENCE).expect("an answer")
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send(&line.to_string());
        let reply = self.next();
        assert_eq!(reply["id"], id, "{method}: {reply}");
        reply
    }
}

// --------------------------------------------------------------- the commands

#[test]
fn the_reading_commands_keep_their_shapes() {
    let mut bed = Bed::new("read");
    bed.start_host();
    let picture = bed.dir.join("shot.png");
    let picture = picture.to_str().expect("a path that is text");
    let mut a = Asked::of(&bed);

    a.json("see", &["see", "--json"]);
    a.json(
        "see: every element, with colours",
        &[
            "see",
            "--scope",
            "all",
            "--offscreen",
            "--colors",
            "--json",
            "--client",
            "all",
        ],
    );
    a.json(
        "see: a window with values",
        &["see", "--window", "Notes", "--max", "1", "--json"],
    );
    a.json(
        "see: no such window",
        &["see", "--window", "Zebra", "--json"],
    );
    a.json(
        "see: a mistake in the arguments",
        &["see", "--window", "", "--json"],
    );
    a.json("windows", &["windows", "--json"]);
    a.json("displays", &["displays", "--json"]);
    a.json("find", &["find", "a", "--json"]);
    a.json(
        "find: by role",
        &["find", "Add", "--role", "button", "--json"],
    );
    a.json("find: nothing", &["find", "Zebra", "--json"]);
    a.json(
        "find: no such window",
        &["find", "Add", "--window", "Zebra", "--json"],
    );
    a.json("wait: met", &["wait", "text", "Add", "--json"]);
    a.json(
        "wait: not met",
        &["wait", "element", "Zebra", "--timeout", "20", "--json"],
    );
    a.json("look", &["look", "--json"]);
    a.json("look: saved", &["look", "e1", "--out", picture, "--json"]);
    a.json("look: a stale ref", &["look", "e99", "--json"]);
    a.json("look: no such monitor", &["look", "screen", "9", "--json"]);

    // Two clients whose place in the list of changes is before what comes.
    for client in ["late", "quiet", "waiting"] {
        bed.done(&["see", "--client", client]);
    }
    let on = "toggle e4 on then toggle e4 off";
    let steps = [on; 9].join(" then ");
    let steps: Vec<&str> = std::iter::once("act").chain(steps.split(' ')).collect();
    bed.done(&steps);
    a.json(
        "see: more changes than are listed",
        &["see", "--json", "--client", "late"],
    );
    a.json(
        "see: changes that are hidden",
        &["see", "--changes", "none", "--json", "--client", "quiet"],
    );
    a.json(
        "wait: with changes",
        &["wait", "change", "--json", "--client", "waiting"],
    );
    a.replies.check("read.txt");
}

#[test]
fn act_keeps_its_shapes_and_the_effect_words() {
    let mut bed = Bed::new("act");
    bed.start_host();
    let mut a = Asked::of(&bed);

    // Before anything makes the button work.
    a.json(
        "act: refused",
        &["act", "invoke", "e5", "then", "invoke", "e1", "--as-json"],
    );
    a.json(
        "act: failed, the rest skipped",
        &["act", "invoke", "e99", "then", "invoke", "e1", "--as-json"],
    );
    let words = "act wait-for element Zebra --timeout 20 then invoke e99 then invoke e1 \
                 --keep-going --as-json";
    a.json(
        "act: failed, and the rest runs",
        &words.split_whitespace().collect::<Vec<_>>(),
    );
    a.json(
        "act: open a name that two programs have",
        &["act", "open", "Fake Player", "--as-json"],
    );
    let words = "act invoke e1 then set e3 abc then set e3 abc then set e6 abc then toggle e4 on \
                 then click e5 then select e8 then hover e1 then key enter then hold space 20 \
                 then scroll e7 1 then wait 10 then wait-for window Notes then type hi --into e3 \
                 then paste hi --into e3 then drag e8 to e9 --as-json";
    a.json(
        "act: steps on controls",
        &words.split_whitespace().collect::<Vec<_>>(),
    );
    let words =
        "act focus Notes then invoke e12 then resize Editor 700x500 then move Editor 90,90 \
                 then minimize Editor then restore Editor then maximize Editor \
                 then menu Editor File Save then open calc --as-json";
    a.json(
        "act: steps on windows",
        &words.split_whitespace().collect::<Vec<_>>(),
    );
    a.json(
        "act: changes that are hidden",
        &["act", "invoke", "e1", "--changes", "none", "--as-json"],
    );
    a.json(
        "act: for the background",
        &[
            "act",
            "--background",
            "invoke",
            "e1",
            "then",
            "wait",
            "1",
            "--as-json",
        ],
    );
    bed.done(&["limit", "--app", "fakenotes"]);
    a.json(
        "act: outside the limit",
        &["act", "invoke", "e1", "--as-json"],
    );
    bed.done(&["stop"]);
    a.json("act: stopped", &["act", "invoke", "e12", "--as-json"]);
    a.replies.check("act.txt");
}

#[test]
fn status_and_stop_keep_their_shapes() {
    let mut bed = Bed::new("status");
    // No host is running yet.
    let early = Bed::new("early");
    let mut a = Asked::of(&early);
    a.json("stop: with no engine host", &["stop", "--json"]);
    let mut replies = a.replies;

    bed.start_host();
    let mut a = Asked::of(&bed);
    a.json("status", &["status", "--json"]);
    bed.done(&["confirm", "on"]);
    bed.done(&["limit", "--app", "fakenotes"]);
    a.json("status: with a limit and confirm", &["status", "--json"]);
    // The host writes the stop down when this reply is made, or a little before:
    // so `warnings` can be in it or not. In "stop: not on record" it always is.
    let mut stop = bed.json(&["stop", "enough", "--json"]);
    stop.retain(|path, _| !path.starts_with("warnings"));
    a.replies.add("stop", stop);
    a.json("status: stopped", &["status", "--json"]);
    replies.0.extend(a.replies.0);

    // A limit that cannot be read.
    let mut bed = Bed::new("unreadable");
    std::fs::create_dir_all(&bed.state).expect("the state folder");
    std::fs::write(bed.state.join("limit"), "no limit").expect("a file");
    bed.start_host();
    let mut a = Asked::of(&bed);
    a.json(
        "status: with a limit that cannot be read",
        &["status", "--json"],
    );
    a.json("limit: one that cannot be read", &["limit", "--json"]);
    replies.0.extend(a.replies.0);

    // A state folder that cannot be written: its place is taken by a file. The
    // file comes after the start of the host: a host that finds it there on
    // Linux or macOS cannot tell whether a stop is on record, and starts stopped.
    let mut bed = Bed::new("unwritable");
    bed.start_host();
    let _ = std::fs::remove_dir_all(&bed.state);
    std::fs::write(&bed.state, "").expect("a file");
    let (code, out) = bed.run(&["status", "--json"]);
    let status: Value = serde_json::from_str(&out).expect("the status in JSON");
    assert_eq!(code, 0, "{status}");
    assert_eq!(status["state"], "ready", "nothing is stopped yet: {status}");
    let mut a = Asked::of(&bed);
    a.json("confirm: cannot be kept", &["confirm", "on", "--json"]);
    a.json("stop: not on record", &["stop", "--json"]);
    let mut talk = Talk::with_host(&bed);
    a.replies.add_json(
        "the pipe: a shutdown that is refused",
        &talk.ask("deskhawk/shutdown", json!({})),
    );
    replies.0.extend(a.replies.0);
    replies.check("status.txt");
}

#[test]
fn the_limit_confirm_apps_and_clipboard_keep_their_shapes() {
    let mut bed = Bed::new("limit");
    bed.start_host();
    let mut a = Asked::of(&bed);

    a.json("limit: none", &["limit", "--json"]);
    a.json("limit: none to remove", &["limit", "--off", "--json"]);
    a.json("limit: no such window", &["limit", "Zebra", "--json"]);
    a.json("apps", &["apps", "--json"]);
    a.json("apps: none found", &["apps", "zebra", "--json"]);
    a.json("clipboard: nobody to ask", &["clipboard", "--json"]);
    a.json("confirm", &["confirm", "--json"]);
    a.json("confirm: on", &["confirm", "on", "--json"]);
    a.json(
        "confirm: off, and nobody to ask",
        &["confirm", "off", "--json"],
    );
    a.json(
        "limit: set by a window and a name",
        &["limit", "Notes", "--app", "fakenotes", "--json"],
    );
    a.json("limit", &["limit", "--json"]);
    a.json(
        "limit: wider, and nobody to ask",
        &["limit", "--app", "fakeedit", "--json"],
    );
    a.json("windows: under a limit", &["windows", "--json"]);
    a.json("apps: under a limit", &["apps", "--json"]);
    a.json(
        "see: outside the limit",
        &["see", "--window", "0x1001", "--json"],
    );
    a.replies.check("limit.txt");
}

#[test]
fn bench_keeps_its_shapes() {
    let mut bed = Bed::new("bench");
    bed.start_host();
    let mut a = Asked::of(&bed);
    a.json("bench", &["bench", "--runs", "3", "--json"]);
    // The pretend desktop starts nothing, whatever the option names.
    a.json(
        "bench: with the fixture's part",
        &["bench", "--runs", "3", "--fixture", "unused", "--json"],
    );
    a.json("bench: sizes", &["bench", "--sizes", "--json"]);
    bed.done(&["stop"]);
    a.json("bench: stopped", &["bench", "--runs", "1", "--json"]);
    a.replies.check("bench.txt");
}

#[test]
fn every_command_keeps_its_exit_codes() {
    fn note(bed: &Bed, replies: &mut Replies, when: &str, args: &[&str]) {
        let (code, out) = bed.run(args);
        let prints = match out.trim() {
            "" => "nothing",
            text if serde_json::from_str::<Value>(text).is_ok() => "JSON",
            _ => "text",
        };
        // The folder of the test is another in every run.
        let shown = args
            .iter()
            .map(|a| match Path::new(a).strip_prefix(&bed.dir) {
                Ok(rest) => format!("<{}>", rest.to_string_lossy().replace('\\', "/")),
                Err(_) => a.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" ");
        let shape = Shape::from([
            ("(exit)".to_string(), Field::of(&code.to_string())),
            ("(prints)".to_string(), Field::of(prints)),
        ]);
        replies.add(&format!("{when}: {shown}"), shape);
    }
    let mut replies = Replies::default();
    let mut bed = Bed::new("exit");

    for args in [
        &["--version"][..],
        &["--help"],
        &["see", "--help"],
        &["skill"],
        // Mistakes.
        &["fly"],
        &["see", "extra"],
        &["windows", "--all"],
        &["displays", "2"],
        &["find"],
        &["act"],
        &["act", "press", "e1"],
        &["act", "--background", "invoke", "e1", "--foreground"],
        &["wait"],
        &["look", "Save"],
        &["status", "now"],
        &["stop", "--now"],
        &["resume", "now"],
        &["limit", "*"],
        &["confirm", "maybe"],
        &["apps", "a", "b"],
        &["clipboard", "now"],
        &["demo", "--json"],
        &["serve", "--idle-exit-s", "soon"],
        &["skill", "--install", "emacs"],
        &["bench", "--runs", "0"],
        &["mcp", "now"],
        // Nobody is there to answer.
        &["see"],
        &["windows"],
        &["displays"],
        &["find", "Add"],
        &["act", "invoke", "e1"],
        &["wait", "change"],
        &["look"],
        &["status"],
        &["limit"],
        &["confirm"],
        &["apps"],
        &["clipboard"],
        &["demo"],
        &["bench"],
        &["resume"],
        &["serve", "--shutdown"],
    ] {
        note(&bed, &mut replies, "no host", args);
    }

    let there = |name: &str| bed.dir.join(name).to_str().expect("text").to_string();
    let (shot, nowhere, skills) = (there("shot.png"), there("none/shot.png"), there("skills"));
    std::fs::create_dir_all(bed.dir.join("skills/deskhawk")).expect("a folder");
    let other = bed.dir.join("other/deskhawk");
    std::fs::create_dir_all(&other).expect("a folder");
    std::fs::write(other.join("SKILL.md"), "another").expect("a file");
    let other = there("other");
    bed.start_host();
    for args in [
        &["see"][..],
        &["see", "--window", "Zebra"],
        &["windows"],
        &["displays"],
        &["find", "Add"],
        &["find", "Zebra"],
        &["act", "invoke", "e1"],
        &["act", "invoke", "e5"],
        &["act", "invoke", "e99"],
        &["wait", "window", "Notes"],
        &["wait", "window", "Zebra", "--timeout", "20"],
        &["look"],
        &["look", "e99"],
        &["look", "--out", &shot],
        &["look", "--out", &shot, "--max-px", "64"],
        &["look", "--out", &nowhere],
        &["status"],
        &["skill", "--dir", &skills],
        &["skill", "--dir", &other],
        &["serve"],
        &["demo"],
        // Its Calculator is still open.
        &["demo", "--client", "again"],
        &["apps"],
        &["clipboard"],
        &["bench", "--sizes"],
        &["confirm"],
        &["confirm", "on"],
        &["confirm", "off"],
        &["limit"],
        &["limit", "Zebra"],
        &["limit", "--app", "fakenotes"],
        &["limit", "--off"],
        &["resume"],
        &["stop"],
        &["act", "invoke", "e12"],
        &["bench", "--runs", "1"],
        // Nobody is there to ask, so it stays stopped.
        &["resume", "--client", "again"],
        &["serve", "--shutdown"],
    ] {
        note(&bed, &mut replies, "a host", args);
    }
    replies.check("exit_codes.txt");
}

// ------------------------------------------------------------------- the pipe

#[test]
fn the_hosts_pipe_keeps_its_shapes() {
    let mut bed = Bed::new("door");
    bed.start_host();
    let mut talk = Talk::with_host(&bed);
    let mut replies = Replies::default();
    let mut ask = |name: &str, method: &str, params: Value| {
        let reply = talk.ask(method, params);
        replies.add_json(name, &reply);
        reply
    };

    ask("ping", "ping", Value::Null);
    ask(
        "the engine's door before the greeting",
        "deskhawk/desktop",
        json!({ "op": "status" }),
    );
    ask("hello: no name", "deskhawk/hello", json!({}));
    ask(
        "hello",
        "deskhawk/hello",
        json!({ "client": "shape", "structured": true }),
    );
    ask("an unknown method", "deskhawk/nothing", json!({}));

    for (name, params) in [
        ("tools/call: no name", json!({})),
        ("tools/call: an unknown tool", json!({ "name": "fly" })),
        (
            "tools/call: a mistake in the arguments",
            json!({ "name": "act", "arguments": { "steps": [] } }),
        ),
        (
            "tools/call: see",
            json!({ "name": "see", "arguments": {}, "changes": "none" }),
        ),
        (
            "tools/call: look, with the picture",
            json!({ "name": "look", "arguments": { "target": "e1" } }),
        ),
    ] {
        ask(name, "tools/call", params);
    }

    ask("limit", "deskhawk/limit", json!({}));
    ask(
        "limit: a mistake",
        "deskhawk/limit",
        json!({ "off": "yes" }),
    );
    ask("confirm", "deskhawk/confirm", json!({}));
    ask("confirm: a mistake", "deskhawk/confirm", json!({ "on": 1 }));
    ask("apps", "deskhawk/apps", json!({ "text": "notes" }));
    ask("apps: a mistake", "deskhawk/apps", json!({ "text": 1 }));
    ask("clipboard", "deskhawk/clipboard", json!({}));

    // The engine's own door, whose answers are the types of the core.
    let element = json!({ "text": "", "role": "edit", "window": "all" });
    let editor = json!({ "id": 0x1001 });
    let all = json!({ "scope": "all", "max": 100, "offscreen": true });
    let menu = json!([{ "menu": { "window": editor, "path": ["File", "Save As..."] } }]);
    let steps = json!([
        { "invoke": { "target": "e1" } },
        { "set": { "target": "e6", "text": "abc" } },
        { "toggle": { "target": "e4", "to": true } },
        { "key": { "chord": "enter" } },
        { "arrange": { "window": editor, "to": { "move": { "x": 90, "y": 90 } } } },
        { "invoke": { "target": "e99" } },
        { "invoke": { "target": "e1" } },
    ]);
    for (name, params) in [
        ("status", json!({ "op": "status" })),
        ("windows", json!({ "op": "windows" })),
        (
            "owner_of: none",
            json!({ "op": "owner_of", "window": 0x1001 }),
        ),
        ("front", json!({ "op": "front" })),
        ("displays", json!({ "op": "displays" })),
        (
            "see",
            json!({ "op": "see", "window": "focused", "opts": all }),
        ),
        (
            "see: no such window",
            json!({ "op": "see", "window": { "title": "Zebra" }, "opts": all }),
        ),
        ("see: a mistake", json!({ "op": "see" })),
        ("find", json!({ "op": "find", "query": element, "max": 9 })),
        (
            "find: with the mark",
            json!({ "op": "find", "query": element, "max": 9, "mark": true }),
        ),
        (
            "act",
            json!({ "op": "act", "steps": steps, "stop_on_error": true }),
        ),
        (
            "act: a menu",
            json!({ "op": "act", "steps": menu, "stop_on_error": true }),
        ),
        (
            "act: for the background",
            json!({ "op": "act", "steps": steps, "stop_on_error": true, "background": true }),
        ),
        ("routes", json!({ "op": "routes" })),
        (
            "read_text: not on this system",
            json!({ "op": "read_text", "ref": "e3", "from": 0 }),
        ),
        ("owner_of", json!({ "op": "owner_of", "window": 0x1003 })),
        ("changes", json!({ "op": "changes", "since": 0 })),
        (
            "wait: met",
            json!({ "op": "wait", "since": 0, "until": "any_change", "timeout_ms": 20 }),
        ),
        (
            "wait: not met",
            json!({ "op": "wait", "since": 1000, "until": "any_change", "timeout_ms": 20 }),
        ),
        (
            "look",
            json!({ "op": "look", "target": { "element": "e1" }, "max_px": 64 }),
        ),
        (
            "look_marked",
            json!({ "op": "look_marked", "target": { "window": editor }, "max_px": 64 }),
        ),
        (
            "colors",
            json!({ "op": "colors", "window": editor, "refs": ["e1"] }),
        ),
        ("an unknown op", json!({ "op": "fly" })),
        ("stop", json!({ "op": "stop", "reason": "enough" })),
        ("status: stopped", json!({ "op": "status" })),
    ] {
        ask(
            &format!("the engine's door, {name}"),
            "deskhawk/desktop",
            params,
        );
    }

    // A connection of its own that is strict and starts a task.
    let mut strict = Talk::with_host(&bed);
    let hello = |task: Value| json!({ "client": "shape", "strict": true, "task": task });
    let reply = strict.ask("deskhawk/hello", hello(Value::Null));
    replies.add_json("hello: strict", &reply);
    for (name, params) in [
        ("start", json!({ "op": "start", "excluded": 0x1002 })),
        ("apps", json!({ "op": "apps", "apps": ["fakeedit"] })),
        ("ask_apps", json!({ "op": "ask_apps" })),
        (
            "written",
            json!({ "op": "written", "target": "https://example.com" }),
        ),
        ("a mistake", json!({ "op": "start" })),
    ] {
        let reply = strict.ask("deskhawk/task", params);
        replies.add_json(&format!("a task, {name}"), &reply);
        if name == "start" {
            let id = reply["result"]["ok"]["task"].clone();
            let reply = strict.ask("deskhawk/hello", hello(id));
            replies.add_json("hello: strict, with a task", &reply);
        }
    }
    let reply = Talk::with_host(&bed).ask("deskhawk/hello", hello(json!("1")));
    replies.add_json("hello: an unknown task", &reply);

    let reply = talk.ask("deskhawk/shutdown", json!({}));
    replies.add_json("shutdown", &reply);
    replies.check("door.txt");
}

// ------------------------------------------------------------------------ MCP

/// The method that only a build with the MCP door has on the pipe.
#[cfg(feature = "mcp")]
#[test]
fn the_options_of_a_connection_keep_their_shape() {
    let mut bed = Bed::new("options");
    bed.start_host();
    let mut replies = Replies::default();
    let reply = Talk::with_host(&bed).ask("deskhawk/options", json!({ "structured": true }));
    replies.add_json("options", &reply);
    replies.check("options.txt");
}

#[cfg(feature = "mcp")]
#[test]
fn the_mcp_door_keeps_its_shapes() {
    /// `deskhawk --fake mcp`, which serves the pretend desktop itself.
    fn start(bed: &Bed) -> (Child, Talk) {
        let mut child = bed
            .command(&["mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the program starts");
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let (lines, to_send) = mpsc::channel::<String>();
        let (tell, replies) = mpsc::channel();
        std::thread::spawn(move || {
            // The input ends with the last sender.
            for line in to_send {
                if stdin.write_all(line.as_bytes()).is_err() {
                    return;
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let reply = serde_json::from_str(&line).expect("a line of JSON");
                if tell.send(reply).is_err() {
                    return;
                }
            }
        });
        let talk = Talk {
            lines,
            replies,
            next_id: 0,
        };
        (child, talk)
    }
    /// The tools by name, so that no field of one can stand in for another's.
    fn by_name(mut reply: Value) -> Value {
        let tools = reply["result"]["tools"].take();
        let tools = tools.as_array().expect("a tool list").iter();
        let named = tools.map(|t| (t["name"].as_str().expect("a name").to_string(), t.clone()));
        reply["result"]["tools"] = Value::Object(named.collect());
        reply
    }

    let bed = Bed::new("mcp");
    let mut replies = Replies::default();
    let (mut child, mut talk) = start(&bed);
    let version = "io.modelcontextprotocol/protocolVersion";
    let modern = json!({
        version: "2026-07-28",
        "io.modelcontextprotocol/clientInfo": { "name": "shape", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {},
    });

    let reply = talk.ask("tools/list", json!({}));
    replies.add_json("no version", &reply);
    let reply = talk.ask("tools/list", json!({ "_meta": { version: "1999-01-01" } }));
    replies.add_json("an unknown version", &reply);
    let reply = talk.ask("server/discover", json!({ "_meta": modern }));
    replies.add_json("server/discover", &reply);
    let reply = talk.ask("tools/list", json!({ "_meta": modern }));
    replies.add_json("tools/list: 2026-07-28", &by_name(reply));
    let reply = talk.ask(
        "tools/call",
        json!({ "name": "windows", "arguments": {}, "_meta": modern }),
    );
    replies.add_json("tools/call: 2026-07-28", &reply);
    let reply = talk.ask("initialize", json!({}));
    replies.add_json("initialize: a mistake", &reply);
    let reply = talk.ask(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": { "name": "shape", "version": "1" } }),
    );
    replies.add_json("initialize", &reply);
    let reply = talk.ask("tools/list", json!({}));
    replies.add_json("tools/list", &by_name(reply));
    let reply = talk.ask("ping", json!({}));
    replies.add_json("ping", &reply);
    let reply = talk.ask("deskhawk/limit", json!({}));
    replies.add_json("an unknown method", &reply);
    talk.send("no JSON");
    replies.add_json("a broken line", &talk.next());
    talk.send("[]");
    replies.add_json("not an object", &talk.next());

    for (name, arguments) in [
        ("see", json!({})),
        ("windows", json!({})),
        ("find", json!({ "query": "Add" })),
        (
            "act",
            json!({ "steps": [{ "invoke": "e1" }, { "invoke": "e99" }, { "invoke": "e1" }] }),
        ),
        (
            "wait",
            json!({ "until": { "window": "Notes" }, "timeout_ms": 20 }),
        ),
        ("look", json!({})),
        ("apps", json!({ "text": "notes" })),
        ("clipboard", json!({})),
        ("status", json!({})),
        ("limit", json!({ "apps": ["fakenotes"] })),
    ] {
        let reply = talk.ask(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        replies.add_json(&format!("tools/call: {name}"), &reply);
    }
    let reply = talk.ask(
        "tools/call",
        json!({ "name": "status", "arguments": { "stop": true } }),
    );
    replies.add_json("tools/call: a mistake in the arguments", &reply);

    // A stop ends a wait that has begun, and its answer comes first.
    let wait = json!({ "name": "wait",
        "arguments": { "until": { "window": "Zebra" }, "timeout_ms": 15_000 } });
    let call = |id: &str, params: &Value| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params }).to_string()
    };
    talk.send(&call("wait", &wait));
    std::thread::sleep(Duration::from_millis(300));
    talk.send(&call("stop", &json!({ "name": "stop", "arguments": {} })));
    for (id, name) in [
        ("wait", "tools/call: wait, ended by a stop"),
        ("stop", "tools/call: stop"),
    ] {
        let reply = talk.next();
        assert_eq!(reply["id"], id, "{reply}");
        replies.add_json(name, &reply);
    }

    let listen = json!({ "jsonrpc": "2.0", "id": "listen", "method": "subscriptions/listen",
        "params": { "_meta": modern, "notifications": {} } });
    talk.send(&listen.to_string());
    replies.add_json("subscriptions/listen", &talk.next());
    let Talk {
        lines,
        replies: rest,
        ..
    } = talk;
    drop(lines);
    let last = rest.recv_timeout(PATIENCE).expect("the end of the stream");
    replies.add_json("subscriptions/listen: the end", &last);
    let code = child.wait().expect("the program ends").code();
    let code = code.expect("an exit code").to_string();
    replies.add(
        "the end of the input",
        Shape::from([("(exit)".to_string(), Field::of(&code))]),
    );

    // What an app is sent that does not ask for structured content.
    let mut child = bed
        .command(&["mcp"])
        .env_remove("DESKHAWK_MCP_STRUCTURED")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the program starts");
    let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "see", "arguments": {}, "_meta": modern } });
    let mut stdin = child.stdin.take().expect("stdin is piped");
    writeln!(stdin, "{line}").expect("the program reads its input");
    drop(stdin);
    let stdout = child.stdout.take().expect("stdout is piped");
    let out = std::io::read_to_string(stdout).expect("UTF-8");
    child.wait().expect("the program ends");
    let reply = serde_json::from_str(out.trim()).expect("one line of JSON");
    replies.add_json("tools/call: see, the text only", &reply);
    replies.check("mcp.txt");
}

// ------------------------------------------------------------------ the words

/// The error codes and the effect words, and the kinds of changes, of which
/// the pretend desktop makes only some.
#[test]
fn the_words_of_the_contract_stay() {
    let mut replies = Replies::default();
    let saved = std::fs::read_to_string(saved_file("words.txt")).unwrap_or_default();
    let saved = Replies::read(&saved);
    let format = include_str!("../src/format.rs");
    // Each saved word is read as the core reads it, and has to be written the
    // same. A list of the codes here would have to grow with every new one.
    let kept = |name: &str, known: &dyn Fn(&str) -> Option<String>| {
        let words = saved.0.get(name).cloned().unwrap_or_default();
        let stays = |(word, field): (String, Field)| {
            let variant = known(&word)?;
            // The commands write it with a list of their own.
            format
                .contains(&format!("{variant} => \"{word}\","))
                .then_some((word, field))
        };
        words.into_iter().filter_map(stays).collect::<Shape>()
    };
    let codes = kept("error codes", &|word| {
        let code: ErrorCode = serde_json::from_value(json!(word)).ok()?;
        (json!(code) == json!(word)).then(|| format!("ErrorCode::{code:?}"))
    });
    let effects = kept("effect words", &|word| {
        let effect: Effect = serde_json::from_value(json!(word)).ok()?;
        (json!(effect) == json!(word)).then(|| format!("Effect::{effect:?}"))
    });
    assert!(
        codes.len() >= 11 && effects.len() >= 6,
        "a word of the base is gone: {:?} {:?}",
        codes.keys(),
        effects.keys()
    );
    replies.add("error codes", codes);
    replies.add("effect words", effects);

    let text = |s: &str| s.to_string();
    let rect = Rect::new(1, 2, 3, 4);
    let element = Element {
        r: text("e1"),
        role: text("edit"),
        name: text("Name"),
        value: Some(text("x")),
        rect,
        depth: 1,
        enabled: true,
        focused: false,
        offscreen: false,
        password: false,
        states: vec![text("checked")],
        actions: vec![text("set")],
        aid: text("103"),
    };
    let (title, app) = (text("Title"), text("app"));
    let (r, role, name) = (text("e1"), text("edit"), text("Name"));
    let kinds = vec![
        ChangeKind::WindowOpened {
            title: title.clone(),
            app: app.clone(),
        },
        ChangeKind::WindowClosed {
            title: title.clone(),
            app: app.clone(),
        },
        ChangeKind::WindowFocused { title, app },
        ChangeKind::WindowTitle {
            from: text("a"),
            to: text("b"),
        },
        ChangeKind::WindowMoved { rect },
        ChangeKind::WindowMinimized,
        ChangeKind::WindowRestored,
        ChangeKind::ElementAdded { element },
        ChangeKind::ElementRemoved {
            r: r.clone(),
            role: role.clone(),
            name: name.clone(),
        },
        ChangeKind::ElementChanged {
            r: r.clone(),
            role: role.clone(),
            name: name.clone(),
            field: text("value"),
            from: text("a"),
            to: text("b"),
        },
        ChangeKind::FocusMoved { r, role, name },
        ChangeKind::Rebuilt {
            added: 1,
            removed: 2,
            changed: 3,
        },
        ChangeKind::Note { text: text("x") },
    ];
    let changes: Vec<Change> = kinds
        .into_iter()
        .map(|kind| Change {
            seq: 1,
            t_ms: 2,
            window: 3,
            kind,
        })
        .collect();
    replies.add_json(
        "every kind of change, as the core writes it",
        &json!(changes),
    );
    replies.check("words.txt");
}

// ------------------------------------------------------------- the test itself

#[test]
fn a_new_field_may_come_and_a_renamed_one_fails() {
    let reply = |error: &str, ms: Value| {
        json!({ "seq": 4, "steps": [
            { "effect": "confirmed", "ms": 1.5 },
            { "effect": "failed", error: "stale_ref", "ms": ms },
        ], "changes": [
            { "kind": "note", "text": "x" },
            { "kind": "window_title", "from": "a", "to": "b" },
        ] })
    };
    let saved = shape_of(&reply("error", json!(2.5)));
    assert_eq!(broken(&saved, &saved), Vec::<String>::new());
    assert_eq!(
        saved["steps[].error"].line(),
        "string = stale_ref, not in every"
    );
    assert!(saved.contains_key("changes[window_title].from"));

    let mut more = reply("error", json!(2.5));
    more["part"] = json!(true);
    more["steps"][0]["window"] = json!("0x1");
    assert_eq!(broken(&saved, &shape_of(&more)), Vec::<String>::new());

    let renamed = broken(&saved, &shape_of(&reply("code", json!(2.5))));
    assert_eq!(
        renamed,
        ["`steps[].error` is missing (it was: string = stale_ref, not in every)"]
    );
    // Another kind of value, in one item of the list only.
    assert_eq!(
        broken(&saved, &shape_of(&reply("error", json!(2)))).len(),
        1
    );
    assert_eq!(
        broken(&saved, &shape_of(&reply("error", json!(null)))).len(),
        1
    );
    // Another word.
    let mut other = reply("error", json!(2.5));
    other["steps"][0]["effect"] = json!("done");
    assert_eq!(broken(&saved, &shape_of(&other)).len(), 1);
    // A field that every item had and one has not.
    let mut fewer = reply("error", json!(2.5));
    fewer["steps"][1].as_object_mut().unwrap().remove("ms");
    assert_eq!(broken(&saved, &shape_of(&fewer)).len(), 1);
}

#[test]
fn every_field_of_every_saved_reply_is_watched() {
    let folder = saved_file("");
    let mut there: Vec<String> = std::fs::read_dir(&folder)
        .expect("tests/shapes")
        .map(|entry| entry.expect("a file").file_name().into_string().unwrap())
        .collect();
    there.sort();
    assert_eq!(there, FILES, "each file has a test, and each test its file");
    for file in FILES {
        let text = std::fs::read_to_string(saved_file(file)).expect("a saved file");
        let text = text.replace("\r\n", "\n");
        let saved = Replies::read(&text);
        assert_eq!(saved.text(), text, "{file} is read as it is written");
        assert!(!saved.0.is_empty(), "{file} is empty");
        for (name, shape) in &saved.0 {
            for (path, field) in shape {
                let mut now = shape.clone();
                now.remove(path);
                now.insert(format!("{path}_renamed"), field.clone());
                assert_eq!(broken(shape, &now).len(), 1, "{file}: {name}: {path}");
                now.insert(path.clone(), Field::of("something else"));
                assert_eq!(broken(shape, &now).len(), 1, "{file}: {name}: {path}");
            }
        }
    }
}
