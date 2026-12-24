//! The command line. Every command here is a short-lived client of the
//! engine host: it connects (starting the host when none runs), calls one
//! tool, prints the reply and exits.
//!
//! Exit codes: 0 done; 1 the operation reported an error, or the condition
//! of `wait` was not met in time; 2 bad usage; 3 the engine host cannot be
//! reached, or refuses to run as administrator or root.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::audit::Audit;
use crate::client::{self, Door};
use crate::presence::{self, Settings};
use crate::question::{Answer, NotAsked, Pace};
use crate::shorthand::{self, Outer};
use crate::{bench, demo, help, host, parse, pipe, print, state, steps, usage, Common, Fail};

/// The steps file of `act --json FILE` may be this large.
const MAX_STEPS_FILE: usize = 1024 * 1024;
/// How long `serve --shutdown` and `resume` wait for a host to end. A host
/// gives its calls in flight 50 s, then 12 s to a key that is still down.
pub(crate) const HOST_EXIT_WAIT: Duration = Duration::from_secs(65);

pub fn run(command: &str, rest: &[String], common: Common) -> Result<i32, Fail> {
    match command {
        "see" => see(rest, common),
        "windows" => windows(rest, common),
        "displays" => displays(rest, common),
        "find" => find(rest, common),
        "act" => act(rest, common),
        "wait" => wait(rest, common),
        "look" => look(rest, common),
        "status" => status(rest, common),
        "stop" => stop(rest, common),
        "resume" => resume(rest, common),
        "limit" => limit(rest, common),
        "confirm" => confirm(rest, common),
        "serve" => serve(rest, common),
        "demo" => demo::command(rest, common),
        "bench" => bench_command(rest, common),
        // Every word after `pilot` belongs to the pilot, `--help` included.
        "pilot" => pilot(rest, &common),
        // Only reached without `--fake`: a proxy to the host.
        #[cfg(feature = "mcp")]
        "mcp" => client::proxy(common.fake),
        "apps" => apps(rest, common),
        "clipboard" => clipboard(rest, common),
        other => Err(usage(format!("unknown command: {other}"))),
    }
}

/// The first text block of a tool result.
fn text_of(result: &Value) -> &str {
    result["content"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["type"] == "text"))
        .and_then(|b| b["text"].as_str())
        .unwrap_or("")
}

/// Print a tool result: its text, or its structured content with `--json`.
/// Returns the exit code.
fn show(result: &Value, as_json: bool) -> i32 {
    if as_json {
        print(&format!("{}\n", result["structuredContent"]));
    } else {
        print(&format!("{}\n", text_of(result)));
    }
    i32::from(result["isError"] == true)
}

/// Call one tool through the host. Returns its reply.
fn ask(common: &Common, tool: &str, arguments: Value) -> Result<Value, Fail> {
    let name = common.client_name()?;
    let mut door = Door::open(common.fake, &name)?;
    door.call_showing(tool, arguments, common.changes.as_deref())
}

/// Call one tool through the host and print its reply.
fn call(common: &Common, tool: &str, arguments: Value) -> Result<i32, Fail> {
    Ok(show(&ask(common, tool, arguments)?, common.json))
}

fn see(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse(
        "see",
        rest,
        &["--window", "--scope", "--max"],
        &["--offscreen", "--colors"],
        0,
        &mut common,
    )?;
    if common.help {
        return help();
    }
    let mut a = Map::new();
    if let Some(window) = p.text("--window") {
        a.insert("window".into(), json!(window));
    }
    if p.flags.contains(&"--colors") {
        a.insert("colors".into(), json!(true));
    }
    if let Some(scope) = p.text("--scope") {
        if !["interactive", "all", "text"].contains(&scope) {
            return Err(usage("--scope: must be interactive, all or text"));
        }
        a.insert("scope".into(), json!(scope));
    }
    if let Some(max) = p.number("--max", 1, u64::from(u32::MAX))? {
        a.insert("max".into(), json!(max));
    }
    if p.flags.contains(&"--offscreen") {
        a.insert("offscreen".into(), json!(true));
    }
    call(&common, "see", Value::Object(a))
}

fn windows(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    parse("windows", rest, &[], &[], 0, &mut common)?;
    if common.help {
        return help();
    }
    call(&common, "see", json!({ "window": "*" }))
}

fn displays(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    parse("displays", rest, &[], &[], 0, &mut common)?;
    if common.help {
        return help();
    }
    call(&common, "look", json!({ "target": "displays" }))
}

fn find(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse(
        "find",
        rest,
        &["--role", "--window", "--max"],
        &[],
        1,
        &mut common,
    )?;
    if common.help {
        return help();
    }
    let mut a = Map::new();
    if let Some(text) = p.positional.first() {
        a.insert("query".into(), json!(text));
    }
    if let Some(role) = p.text("--role") {
        steps::role(&json!(role), "--role", "--role button").map_err(|e| usage(e.message()))?;
        a.insert("role".into(), json!(role));
    }
    if a.is_empty() {
        return Err(usage(
            "find needs the text to look for, for example: deskhawk find Save --role button",
        ));
    }
    if let Some(window) = p.text("--window") {
        a.insert("window".into(), json!(window));
    }
    if let Some(max) = p.number("--max", 1, u64::from(u32::MAX))? {
        a.insert("max".into(), json!(max));
    }
    call(&common, "find", Value::Object(a))
}

/// `--help` right after the command word, for the two commands whose
/// arguments are free text.
fn wants_help(rest: &[String]) -> bool {
    matches!(rest.first().map(String::as_str), Some("--help" | "-h"))
}

/// Text from a file that may have been written by Windows PowerShell, whose
/// `>` writes UTF-16 and whose `Out-File -Encoding utf8` adds a byte order
/// mark.
fn decode_text(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if rest.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16(&units).ok();
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8(bytes.to_vec()).ok()
}

/// The steps of `act --json FILE`: a JSON array of step objects, checked
/// here the way the tool checks them.
fn steps_from_json(source: &str) -> Result<Vec<Value>, Fail> {
    let bytes = if source == "-" {
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(MAX_STEPS_FILE as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| usage(format!("--json -: cannot read standard input: {e}")))?;
        bytes
    } else {
        std::fs::read(source).map_err(|e| usage(format!("--json: cannot read the file: {e}")))?
    };
    if bytes.len() > MAX_STEPS_FILE {
        return Err(usage("--json: the steps are larger than 1 MiB"));
    }
    let text = decode_text(&bytes).ok_or_else(|| {
        usage("--json: the steps are not UTF-8 (or UTF-16 with a byte order mark)")
    })?;
    let value: Value = serde_json::from_str(text.trim()).map_err(|e| {
        usage(format!(
            "--json: not valid JSON (line {}, column {}); it must be an array such as [{{\"invoke\":\"e3\"}}]",
            e.line(),
            e.column()
        ))
    })?;
    steps::steps(Some(&value)).map_err(|e| usage(format!("--json: {}", e.message())))?;
    match value {
        Value::Array(list) => Ok(list),
        _ => Err(usage("--json: must be an array of step objects")),
    }
}

fn act(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    const OUTER: Outer = Outer {
        valued: &["--client", "--changes", "--json"],
        flags: &["--keep-going", "--as-json", "--fake", "--help", "-h"],
    };
    if wants_help(rest) {
        return help();
    }
    let (mut list, found) = shorthand::act(rest, &OUTER).map_err(usage)?;
    let mut keep_going = false;
    let mut file: Option<String> = None;
    for (name, value) in found {
        match (name.as_str(), value) {
            ("--keep-going", _) => keep_going = true,
            ("--json", Some(source)) => {
                if file.replace(source).is_some() {
                    return Err(usage("--json is given twice"));
                }
            }
            ("--changes", Some(value)) => common.take_changes(&value)?,
            (name, value) => {
                common.take(name, value.as_deref());
            }
        }
    }
    if common.help {
        return help();
    }
    if let Some(source) = file {
        if !list.is_empty() {
            return Err(usage(
                "act: give the steps in words or with --json FILE, not both (to print JSON, use --as-json)",
            ));
        }
        list = steps_from_json(&source)?;
    }
    if list.is_empty() {
        return Err(usage(
            "act needs at least one step, for example: deskhawk act click e12 then key enter",
        ));
    }
    call(
        &common,
        "act",
        json!({ "steps": list, "stop_on_error": !keep_going }),
    )
}

fn wait(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    const OUTER: Outer = Outer {
        valued: &["--client", "--changes"],
        flags: &["--json", "--as-json", "--fake", "--help", "-h"],
    };
    if wants_help(rest) {
        return help();
    }
    let (until, timeout, found) = shorthand::wait(rest, &OUTER).map_err(usage)?;
    for (name, value) in found {
        match (name.as_str(), value) {
            ("--changes", Some(value)) => common.take_changes(&value)?,
            (name, value) => {
                common.take(name, value.as_deref());
            }
        }
    }
    if common.help {
        return help();
    }
    let mut a = Map::new();
    a.insert("until".into(), until);
    if let Some(ms) = timeout {
        a.insert("timeout_ms".into(), json!(ms));
    }
    let result = ask(&common, "wait", Value::Object(a))?;
    let code = show(&result, common.json);
    // A condition that was not met is a normal reply, not an error. Only the
    // exit code tells it to a script that does not read the reply.
    let met = result["structuredContent"]["met"] == true;
    Ok(if met { code } else { 1 })
}

/// The `target` argument of the look tool from the command's words.
/// `None` is the tool's default, the focused window.
fn look_target(words: &[&str], window: Option<&str>) -> Result<Option<Value>, String> {
    const HOW: &str = "look takes a ref, `window SEL`, `region X Y W H` or `screen [N]`, for example: deskhawk look e12 --out shot.png";
    let target = match (words, window) {
        ([], None) => return Ok(None),
        ([], Some(sel)) => json!({ "window": sel }),
        (_, Some(_)) => {
            return Err("look takes one target: --window SEL or a target, not both".into())
        }
        (["screen"], None) => json!("screen"),
        (["screen", n], None) => {
            let number: u32 = n.parse().map_err(|_| {
                format!("look screen takes the number of a monitor, as `deskhawk displays` lists them, got `{n}`")
            })?;
            json!({ "screen": number })
        }
        (["window", sel], None) => json!({ "window": sel }),
        (["region", x, y, w, h], None) => {
            let number = |text: &str| {
                text.parse::<i32>().map_err(|_| {
                    format!("look region takes four whole numbers X Y W H, got `{text}`")
                })
            };
            json!({ "region": { "x": number(x)?, "y": number(y)?, "w": number(w)?, "h": number(h)? } })
        }
        (["window"], None) | (["region", ..], None) => return Err(HOW.into()),
        ([one], None) => json!(one),
        _ => return Err(HOW.into()),
    };
    steps::look_target(&target, "target").map_err(|e| e.message())?;
    Ok(Some(target))
}

/// `look --out` writes a picture and nothing else: the name must end in
/// `.png`, and a file that is already there stays unless `--force` is given.
fn check_picture_path(path: &Path, force: bool) -> Result<(), String> {
    let png = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
    if !png {
        return Err("look: --out takes a file name that ends in .png".into());
    }
    if !force && path.exists() {
        return Err(format!(
            "look: {} is already there; pass --force to replace it",
            path.display()
        ));
    }
    Ok(())
}

/// Write the picture. Without `force` the file is only ever created, so a
/// file that appeared since the check is not replaced either.
fn write_picture(path: &Path, png: &[u8], force: bool) -> std::io::Result<()> {
    use std::io::Write;

    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if force {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    options.open(path)?.write_all(png)
}

fn look(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse(
        "look",
        rest,
        &["--out", "--max-px", "--window"],
        &["--force"],
        5,
        &mut common,
    )?;
    if common.help {
        return help();
    }
    let words: Vec<&str> = p.positional.iter().map(String::as_str).collect();
    let target = look_target(&words, p.text("--window")).map_err(usage)?;
    let out = p.text("--out").map(PathBuf::from);
    let force = p.flags.contains(&"--force");
    if let Some(path) = &out {
        check_picture_path(path, force).map_err(usage)?;
    }
    let mut a = Map::new();
    if let Some(target) = target {
        a.insert("target".into(), target);
    }
    if let Some(px) = p.number("--max-px", 16, 2048)? {
        a.insert("max_px".into(), json!(px));
    }
    if out.is_none() {
        // No picture is made unless a file was asked for.
        a.insert("image".into(), json!(false));
    }
    let name = common.client_name()?;
    let mut door = Door::open(common.fake, &name)?;
    let mut result = door.call_showing("look", Value::Object(a), common.changes.as_deref())?;
    let failed = result["isError"] == true;

    let mut saved: Option<PathBuf> = None;
    if let (Some(path), false) = (&out, failed) {
        let png = result["content"]
            .as_array()
            .and_then(|blocks| blocks.iter().find(|b| b["type"] == "image"))
            .and_then(|b| b["data"].as_str())
            .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok())
            .ok_or_else(|| Fail::Runtime("the engine host sent no picture".into()))?;
        write_picture(path, &png, force)
            .map_err(|e| Fail::Runtime(format!("cannot write {}: {e}", path.display())))?;
        saved = Some(std::path::absolute(path).unwrap_or_else(|_| path.clone()));
    }
    if common.json {
        let mut data = result["structuredContent"].take();
        if let (Some(path), Some(map)) = (&saved, data.as_object_mut()) {
            map.insert("saved".into(), json!(path.display().to_string()));
        }
        print(&format!("{data}\n"));
    } else {
        let mut text = text_of(&result).to_string();
        if let Some(path) = &saved {
            text.push_str(&format!("\nsaved {}", path.display()));
        }
        print(&format!("{text}\n"));
    }
    Ok(i32::from(failed))
}

fn status(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    parse("status", rest, &[], &[], 0, &mut common)?;
    if common.help {
        return help();
    }
    let name = common.client_name()?;
    let mut door = Door::open(common.fake, &name)?;
    let mut result = door.call_showing("status", json!({}), common.changes.as_deref())?;
    // On Windows the pipe's name holds the user's SID, which a model that runs
    // this command has no use for.
    if cfg!(unix) {
        name_place(&mut result, &door.place);
    }
    Ok(show(&result, common.json))
}

/// Add to the reply of `status` where the engine host listens, the socket's
/// path on macOS and Linux. A person who lets a sandboxed program reach
/// DeskHawk needs it for that program's settings. Only the command line says
/// it; a model that calls the tool has no use for it.
fn name_place(result: &mut Value, place: &str) {
    if let Some(data) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    {
        data.insert("host_listens_on".into(), json!(place));
    }
    let text = result
        .get_mut("content")
        .and_then(Value::as_array_mut)
        .and_then(|blocks| blocks.iter_mut().find(|b| b["type"] == "text"));
    if let Some(block) = text {
        let said = block["text"].as_str().unwrap_or("").trim_end();
        block["text"] = json!(format!("{said}\nengine host listens on: {place}"));
    }
}

/// Put the stop on record in `dir` for the next engine host. An error is
/// what the person is told.
fn record_stop(dir: Option<&Path>, reason: &str) -> Result<(), String> {
    let dir = dir.ok_or("there is no state folder to record the stop in")?;
    let on_record = if reason.is_empty() {
        "stopped from the command line"
    } else {
        reason
    };
    state::write_stop(dir, on_record, SystemTime::now())
        .map_err(|e| format!("cannot record the stop in {}: {e}", dir.display()))
}

/// How long a stop waits for its own engine host, and then for all others
/// together. A host takes a stop while its other calls run, so one that is
/// silent for so long is not at work.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// Something that a stop asks in a thread of its own, so that nothing at the
/// other end can hold the stop up: not what never answers, not what answers
/// without end, and not what does not even take the connection. A thread
/// that is still waiting ends with this program.
struct Asked<T> {
    whom: String,
    answer: mpsc::Receiver<Result<T, Fail>>,
    until: Instant,
}

impl<T: Send + 'static> Asked<T> {
    fn new(whom: String, ask: impl FnOnce() -> Result<T, Fail> + Send + 'static) -> Self {
        let (tell, answer) = mpsc::channel();
        // Without a thread `tell` is dropped, and there is no answer.
        let _ = std::thread::Builder::new().spawn(move || tell.send(ask()));
        Self {
            whom,
            answer,
            until: Instant::now() + STOP_WAIT,
        }
    }

    fn answer(self) -> Result<T, Fail> {
        let left = self.until.saturating_duration_since(Instant::now());
        self.answer.recv_timeout(left).unwrap_or_else(|_| {
            Err(Fail::Unreachable(format!(
                "{} did not answer within {} s",
                self.whom,
                STOP_WAIT.as_secs()
            )))
        })
    }
}

/// Where this command's own engine host is.
fn own_place(fake: bool) -> Result<String, Fail> {
    // The default name can depend on who answers there.
    Asked::new("an engine host".into(), move || client::pipe_name(fake)).answer()
}

/// Tell the host at `place` to stop, through the door that `reach` opens.
/// The answer is `None` when nobody is there.
fn tell_to_stop(
    place: &str,
    client: &str,
    reason: &str,
    reach: fn(&str, &str) -> Result<Option<Door>, Fail>,
) -> Asked<Option<Value>> {
    let mut arguments = json!({ "stop": true });
    if !reason.is_empty() {
        arguments["reason"] = json!(reason);
    }
    let (client, to) = (client.to_string(), place.to_string());
    Asked::new(format!("the engine host on {place}"), move || {
        reach(&client, &to)?
            .map(|mut door| door.call("status", arguments))
            .transpose()
    })
}

/// A stop on its way to every engine host of this user.
struct Stopping<'a> {
    reason: &'a str,
    /// The state folder; the fake desktop can have none.
    dir: Option<PathBuf>,
    /// The first answer of a host.
    answer: Option<Value>,
    /// The first place that could not be asked.
    trouble: Option<Fail>,
}

impl Stopping<'_> {
    /// Take what a host said, if there is one. A failure to reach it puts the
    /// stop on record at once, before anything else is tried.
    fn hear(&mut self, said: Result<Option<Value>, Fail>) -> Result<(), Fail> {
        match said {
            Ok(Some(answer)) => {
                self.answer.get_or_insert(answer);
            }
            Ok(None) => {}
            Err(fail @ Fail::Unreachable(_)) => self.failed(fail),
            Err(fail) => return Err(fail),
        }
        Ok(())
    }

    fn failed(&mut self, fail: Fail) {
        if self.trouble.is_none() {
            // `end` writes it again, and says what went wrong with it.
            let _ = record_stop(self.dir.as_deref(), self.reason);
            self.trouble = Some(fail);
        }
    }

    /// Some place could not be asked: say where the stop is on record, show
    /// what a host answered, and end with that failure.
    fn end_in_trouble(self, fail: Fail, json: bool) -> Fail {
        match (record_stop(self.dir.as_deref(), self.reason), &self.dir) {
            (Err(why), _) => crate::warn(&format!("the stop is not on record: {why}")),
            (Ok(()), Some(dir)) => crate::warn(&format!(
                "the stop is on record in {}; the next engine host starts stopped",
                dir.display()
            )),
            (Ok(()), None) => {}
        }
        if let Some(answer) = &self.answer {
            show(answer, json);
        }
        fail
    }
}

/// `deskhawk stop [reason]`. It never starts an engine: with no host
/// running nothing is acting, and the stop goes on record for the next one.
///
/// On macOS and Linux it also asks the other places where a host of this
/// user can be (see [`client::other_places`]). A place that fails, or does
/// not answer in time, does not keep the stop from the others: it goes on
/// record too, and the first failure is what the command ends with.
fn stop(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse("stop", rest, &[], &[], 64, &mut common)?;
    if common.help {
        return help();
    }
    let reason = p.positional.join(" ");
    let name = common.client_name()?;
    let mut stopping = Stopping {
        reason: reason.trim(),
        dir: state::dir(common.fake),
        answer: None,
        trouble: None,
    };

    let (fake, reason) = (common.fake, stopping.reason);
    let ask_own = |place: Result<String, Fail>| {
        tell_to_stop(&place?, &name, reason, Door::existing_at).answer()
    };
    let own = own_place(fake);
    let known = own.as_ref().ok().cloned();
    stopping.hear(ask_own(own))?;
    let mut unrecorded = None;
    if stopping.answer.is_none() && stopping.trouble.is_none() {
        // The next host here is to start stopped, whatever another place
        // answers.
        unrecorded = record_stop(stopping.dir.as_deref(), reason).err();
    }
    let others = Asked::new("an engine host".into(), move || {
        client::other_places(fake, known.as_deref())
    });
    let (places, failed) = match others.answer() {
        Err(fail @ Fail::Unreachable(_)) => (Vec::new(), vec![fail]),
        found => found?,
    };
    // All at once: together they take no longer than one.
    let asked: Vec<_> = places
        .iter()
        .map(|place| tell_to_stop(place, &name, reason, Door::existing_elsewhere))
        .collect();
    for one in asked {
        stopping.hear(one.answer())?;
    }
    for fail in failed {
        stopping.failed(fail);
    }
    if stopping.answer.is_none() && stopping.trouble.is_none() {
        // Tried once more, because nothing else holds this stop.
        unrecorded = record_stop(stopping.dir.as_deref(), reason).err();
        if let Some(why) = unrecorded.take() {
            return Err(Fail::Runtime(match stopping.dir {
                Some(_) => why,
                None => format!("no engine host is running, and {why}"),
            }));
        }
        // A host may have come up in between, too late to read the record.
        stopping.hear(ask_own(own_place(fake)))?;
    }
    if let Some(fail) = stopping.trouble.take() {
        return Err(stopping.end_in_trouble(fail, common.json));
    }
    if let Some(answer) = &stopping.answer {
        let code = show(answer, common.json);
        return match unrecorded {
            None => Ok(code),
            Some(why) => Err(Fail::Runtime(format!(
                "another engine host was stopped, but the stop is not on record: {why}"
            ))),
        };
    }
    if common.json {
        print(&format!(
            "{}\n",
            json!({ "state": "stopped", "host_pid": null, "recorded": true })
        ));
    } else {
        print("no engine host is running; the stop is on record and the next one starts stopped\n");
    }
    Ok(0)
}

/// Wait until no host listens on the pipe `place` any more. The name is not
/// worked out again: once a host has gone, the rule for the default name can
/// lead to another one that runs on.
fn host_gone(place: &str) -> bool {
    let begun = Instant::now();
    while pipe::exists(place) {
        if begun.elapsed() > HOST_EXIT_WAIT {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    true
}

/// Why nobody is asked on the fake desktop.
const FAKE_NOBODY: &str = "the fake desktop has nobody to ask";

/// Ask the person at the PC. Only this and [`ask_person_within`] open the
/// box: `resume` here, and in the engine host a wider `limit`. The fake
/// desktop has no person to ask: with `--fake` this is an error, as when no
/// box can be shown.
pub(crate) fn ask_person(fake: bool, title: &str, question: &str) -> Answer {
    if fake {
        return Err(FAKE_NOBODY.into());
    }
    pipe::ask_yes_no(title, question)
}

/// The same for the `clipboard` of the engine host, with a box that closes
/// by itself after `wait`. That is a No.
pub(crate) fn ask_person_within(fake: bool, title: &str, question: &str, wait: Duration) -> Answer {
    if fake {
        return Err(FAKE_NOBODY.into());
    }
    pipe::ask_yes_no_within(title, question, wait)
}

/// The title of the box of `resume`.
pub(crate) const RESUME_TITLE: &str = "DeskHawk: let agents use this PC again?";

/// The folders with a stop or a limit that holds for an engine: its own, the
/// default one, where a stop made with the stop key is also on record, and the
/// one that an older version used. The fake desktop has only its own.
#[derive(Debug, PartialEq, Eq)]
struct Folders {
    own: Option<PathBuf>,
    default: Option<PathBuf>,
    old: Option<PathBuf>,
}

impl Folders {
    fn of(fake: bool) -> Self {
        let real = |dir: fn() -> Option<PathBuf>| if fake { None } else { dir() };
        Self {
            own: state::dir(fake),
            default: real(state::default_dir),
            old: real(state::old_dir),
        }
    }
}

/// The questions of `resume` are kept in the folder that an engine host uses
/// for its own: the default one, whatever folder the variable names.
fn resume_pace(fake: bool, own: Option<PathBuf>, default: Option<PathBuf>) -> Pace {
    Pace::new(if fake { own } else { default })
}

/// An error says why the person was not asked.
fn ask_to_resume(fake: bool, question: &str) -> Answer {
    resume_pace(fake, state::dir(fake), state::default_dir())
        .ask(RESUME_TITLE, || ask_person(fake, RESUME_TITLE, question))
        .map_err(|e| match e {
            NotAsked::NotNow(why) => why,
            NotAsked::NoBox(why) => format!("the person was not asked: {why}"),
        })
}

/// `deskhawk resume`: only a Yes in the native box lifts a stop.
fn resume(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    parse("resume", rest, &[], &[], 0, &mut common)?;
    if common.help {
        return help();
    }
    let name = common.client_name()?;
    let Folders { own, default, old } = Folders::of(common.fake);
    let on_record = state::stop_on_record(own.iter().chain(&default).chain(&old));
    let mut door = Door::existing(common.fake, &name)?;
    let live = match &mut door {
        Some(door) => {
            let result = door.call("status", json!({}))?;
            let data = &result["structuredContent"];
            (data["state"] == "stopped").then(|| data["reason"].as_str().unwrap_or("").to_string())
        }
        None => None,
    };
    let Some(record) = state::stop_to_lift(on_record, live) else {
        print("deskhawk is not stopped: nothing to resume\n");
        return Ok(0);
    };
    match ask_to_resume(common.fake, &state::resume_question(&record)) {
        Ok(true) => {}
        Ok(false) => {
            print("still stopped: nothing was changed\n");
            return Ok(0);
        }
        Err(why) => {
            print(&format!("still stopped: {why}\n"));
            return Ok(0);
        }
    }
    state::clear_stops(own.iter().chain(&default), old.as_ref())
        .map_err(|why| Fail::Runtime(format!("still stopped: {why}")))?;
    // The stopped engine cannot be started again: end its host and let a
    // fresh one take its place, on the same pipe.
    let mut place = None;
    if let Some(mut door) = door {
        let _ = door.request("deskhawk/shutdown", json!({}));
        let old = std::mem::take(&mut door.place);
        drop(door);
        if !host_gone(&old) {
            return Err(Fail::Runtime(
                "the stop record is removed, but the old engine host has not exited; run `deskhawk serve --shutdown`".into(),
            ));
        }
        place = Some(old);
    }
    let fresh = match place {
        Some(place) => Door::open_at(common.fake, &name, place),
        None => Door::open(common.fake, &name),
    };
    match fresh {
        Ok(door) => print(&format!(
            "resumed: a fresh engine host is running (process {})\n",
            door.host["pid"].as_u64().unwrap_or(0)
        )),
        Err(_) => print("resumed: the next command starts the engine host\n"),
    }
    Ok(0)
}

/// The words of `deskhawk limit`.
#[derive(Debug, Default, PartialEq, Eq)]
struct LimitArgs {
    /// Window selectors, resolved by the host to the apps of the windows
    /// they pick now.
    windows: Vec<String>,
    /// App names given with `--app`, lower case.
    apps: Vec<String>,
    off: bool,
}

/// `deskhawk limit [SEL]... [--app NAME]... [--off]`. `--app` may be given
/// more than once, which `parse` does not allow.
fn limit_args(rest: &[String], common: &mut Common) -> Result<LimitArgs, Fail> {
    let mut args = LimitArgs::default();
    let mut it = rest.iter();
    let mut literal = false;
    while let Some(arg) = it.next() {
        if literal || !arg.starts_with("--") {
            if arg == "-h" && !literal {
                common.help = true;
                continue;
            }
            let sel = arg.trim();
            if sel.is_empty() || sel == "*" {
                return Err(usage(
                    "limit: a window is one window: focused, an id such as 0x2a0f1c, or part of a title",
                ));
            }
            args.windows.push(arg.clone());
            continue;
        }
        if arg == "--" {
            literal = true;
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (arg.as_str(), None),
        };
        match name {
            "--app" | "--client" | "--changes" => {
                let value = match inline {
                    Some(v) => v.to_string(),
                    None => crate::value_after(name, it.next().map(String::as_str))
                        .map_err(usage)?
                        .to_string(),
                };
                match name {
                    "--app" => args.apps.push(
                        crate::limit::app_name(&value)
                            .map_err(|why| usage(format!("--app: {why}")))?,
                    ),
                    "--changes" => common.take_changes(&value)?,
                    _ => {
                        common.take("--client", Some(&value));
                    }
                }
            }
            "--off" if inline.is_some() => return Err(usage("--off takes no value")),
            "--off" => args.off = true,
            _ if inline.is_none() && common.take(name, None) => {}
            _ => {
                return Err(usage(format!(
                    "limit: unknown option {}",
                    crate::format::plain(name, 40)
                )))
            }
        }
    }
    if args.off && !(args.windows.is_empty() && args.apps.is_empty()) {
        return Err(usage("limit: --off takes no window and no --app"));
    }
    Ok(args)
}

/// `deskhawk limit`: show, narrow, widen or remove the app limit. The host
/// decides; a wider limit is set only after the person answers Yes in the
/// box the host shows.
fn limit(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let args = limit_args(rest, &mut common)?;
    if common.help {
        return help();
    }
    let mut params = Map::new();
    if args.off {
        params.insert("off".into(), json!(true));
    }
    if !args.windows.is_empty() {
        params.insert("windows".into(), json!(args.windows));
    }
    if !args.apps.is_empty() {
        params.insert("apps".into(), json!(args.apps));
    }
    let name = common.client_name()?;
    let mut door = Door::open(common.fake, &name)?;
    let result = door
        .request("deskhawk/limit", Value::Object(params))
        .map_err(Fail::Runtime)?;
    Ok(show(&result, common.json))
}

/// `deskhawk confirm`: tell whether the person is asked before a risky press,
/// or turn that on or off. The host decides; it goes off only after the person
/// answers Yes in the box the host shows.
fn confirm(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse("confirm", rest, &[], &[], 1, &mut common)?;
    if common.help {
        return help();
    }
    let params = match p.positional.first().map(String::as_str) {
        None => json!({}),
        Some("on") => json!({ "on": true }),
        Some("off") => json!({ "on": false }),
        Some(_) => return Err(usage("confirm takes on, off or nothing")),
    };
    let name = common.client_name()?;
    let mut door = Door::open(common.fake, &name)?;
    let result = door
        .request("deskhawk/confirm", params)
        .map_err(Fail::Runtime)?;
    Ok(show(&result, common.json))
}

/// `deskhawk apps [TEXT]`: the installed programs, by the names that the
/// step `open` takes.
fn apps(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse("apps", rest, &[], &[], 1, &mut common)?;
    if common.help {
        return help();
    }
    let params = match p.positional.first() {
        Some(text) => json!({ "text": text }),
        None => json!({}),
    };
    let name = common.client_name()?;
    let mut door = Door::open(common.fake, &name)?;
    let result = door
        .request("deskhawk/apps", params)
        .map_err(Fail::Runtime)?;
    Ok(show(&result, common.json))
}

/// `deskhawk clipboard`: the text on the clipboard, one time, after the
/// person answered Yes in the box the host shows.
fn clipboard(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    parse("clipboard", rest, &[], &[], 0, &mut common)?;
    if common.help {
        return help();
    }
    let name = common.client_name()?;
    let mut door = Door::open(common.fake, &name)?;
    let result = door
        .request("deskhawk/clipboard", json!({}))
        .map_err(Fail::Runtime)?;
    Ok(show(&result, common.json))
}

/// Seconds for `--idle-exit-s`: the option, else the environment, else 600.
fn idle_seconds(option: Option<u64>, env: Option<&str>) -> u64 {
    option
        .or_else(|| env.and_then(|v| v.trim().parse().ok()))
        .unwrap_or(host::DEFAULT_IDLE_EXIT_S)
}

fn serve(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse(
        "serve",
        rest,
        &["--idle-exit-s", "--presence", "--pace", client::PIPE_OPTION],
        &["--shutdown"],
        0,
        &mut common,
    )?;
    if common.help {
        return help();
    }
    let var = |name: &str| std::env::var(name).ok();
    let (presence, warnings) = Settings::read(
        p.text("--presence"),
        p.text("--pace"),
        var(presence::MODE_VAR).as_deref(),
        var(presence::PACE_VAR).as_deref(),
    )
    .map_err(usage)?;
    if p.flags.contains(&"--shutdown") {
        if p.text(client::PIPE_OPTION).is_some() {
            return Err(usage("--pipe-name does not go with --shutdown"));
        }
        let name = common.client_name()?;
        let Some(mut door) = Door::existing(common.fake, &name)? else {
            print("no engine host is running\n");
            return Ok(0);
        };
        let pid = door.host["pid"].as_u64().unwrap_or(0);
        door.request("deskhawk/shutdown", json!({}))
            .map_err(Fail::Runtime)?;
        let place = std::mem::take(&mut door.place);
        drop(door);
        if !host_gone(&place) {
            return Err(Fail::Runtime(format!(
                "the engine host (process {pid}) has not exited in time"
            )));
        }
        print(&format!("the engine host (process {pid}) has exited\n"));
        return Ok(0);
    }
    // Ten years is as good as never.
    let option = p.number("--idle-exit-s", 0, 315_360_000)?;
    let idle_exit_s = idle_seconds(option, std::env::var(host::IDLE_VAR).ok().as_deref());
    if !common.fake && !crate::ENGINE_BUILT {
        return Err(usage(crate::NO_ENGINE));
    }
    for warning in &warnings {
        crate::warn(warning);
    }
    // The fake desktop is on no screen, so there is nothing to show.
    let screen: Option<presence::Starter> = if common.fake {
        None
    } else {
        Some(Box::new(presence::overlay))
    };
    let folders = Folders::of(common.fake);
    let options = host::Options {
        pipe: client::take_host_name(common.fake, p.text(client::PIPE_OPTION))?,
        idle_exit_s,
        state_dir: folders.own,
        default_dir: folders.default,
        old_dir: folders.old,
        audit: Audit::from_env(common.fake),
        fake: common.fake,
        presence,
        screen,
    };
    host::leave_callers_folder().map_err(|e| {
        Fail::Runtime(format!(
            "the engine host cannot work from the system folder: {e}"
        ))
    })?;
    let fake = common.fake;
    Ok(host::run(options, move || crate::start_engine(fake)))
}

fn bench_command(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse(
        "bench",
        rest,
        &["--runs", "--fixture"],
        &["--sizes"],
        0,
        &mut common,
    )?;
    if common.help {
        return help();
    }
    let runs = p
        .number("--runs", 1, bench::MAX_RUNS as u64)?
        .map_or(bench::DEFAULT_RUNS, |n| n as usize);
    let options = bench::Options {
        runs,
        fixture: p.text("--fixture").map(PathBuf::from),
        fake: common.fake,
        sizes: p.flags.contains(&"--sizes"),
        json: common.json,
    };
    bench::run(&options, &mut std::io::stdout().lock())
}

/// The pilot program, in the folder of the program at `this`.
fn pilot_program(this: &Path) -> PathBuf {
    this.with_file_name(format!("deskhawk-pilot{}", std::env::consts::EXE_SUFFIX))
}

/// Run `program` with `args` on this terminal and return its exit code.
/// A missing program is one line and code 2.
fn run_pilot(program: &Path, args: &[String]) -> i32 {
    if !program.is_file() {
        crate::warn(
            "the pilot is a separate program, deskhawk-pilot, and it is not installed next to this one",
        );
        return 2;
    }
    match Command::new(program).args(args).status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            crate::warn(&format!("cannot start the pilot: {e}"));
            1
        }
    }
}

/// The words that the pilot is started with: every one after `pilot`, as
/// given. `--fake` before the word is an error and not dropped, because the
/// pilot acts on the real desktop unless told otherwise. It cannot be handed
/// on: the pilot has `--desktop fake` for its own pretend desktop, and no
/// `--fake`.
fn pilot_args<'a>(rest: &'a [String], common: &Common) -> Result<&'a [String], &'static str> {
    if common.fake {
        return Err("the pilot was not started: it does not take --fake; for its pretend desktop put `--desktop fake` after the word pilot, with its other options");
    }
    Ok(rest)
}

/// `deskhawk pilot [options...]`: the pilot program next to this one.
fn pilot(rest: &[String], common: &Common) -> Result<i32, Fail> {
    let args = match pilot_args(rest, common) {
        Ok(args) => args,
        Err(why) => {
            crate::warn(why);
            return Ok(2);
        }
    };
    let this = std::env::current_exe()
        .map_err(|e| Fail::Runtime(format!("cannot find this program's own file: {e}")))?;
    Ok(run_pilot(&pilot_program(&this), args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_names_the_place_in_its_text_and_in_its_data() {
        let mut reply = json!({
            "content": [{ "type": "text", "text": "deskhawk on fake: ready\nengine host: process 7\n" }],
            "structuredContent": { "host_pid": 7 },
        });
        name_place(&mut reply, "/run/user/1000/deskhawk-1000/main.sock");
        assert_eq!(
            text_of(&reply),
            "deskhawk on fake: ready\nengine host: process 7\nengine host listens on: /run/user/1000/deskhawk-1000/main.sock"
        );
        assert_eq!(
            reply["structuredContent"],
            json!({ "host_pid": 7, "host_listens_on": "/run/user/1000/deskhawk-1000/main.sock" })
        );
        // A reply with neither part is left as it is.
        let mut bare = json!({ "isError": true });
        name_place(&mut bare, "x");
        assert_eq!(bare, json!({ "isError": true }));
    }

    /// With a folder of the test's own, not the real socket folder, which
    /// another program may be using: a folder that others can enter is
    /// refused as one of another user is.
    #[cfg(unix)]
    #[test]
    fn a_stop_that_is_refused_at_the_socket_folder_goes_on_record() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("deskhawk-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let socket = dir.join("main.sock");
        let host = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        host.set_nonblocking(true).unwrap();
        let state = dir.join("state");
        let mut stopping = Stopping {
            reason: "the test",
            dir: Some(state.clone()),
            answer: None,
            trouble: None,
        };
        let place = socket.to_str().unwrap();
        let said = tell_to_stop(place, "test", "the test", Door::existing_at).answer();
        assert!(stopping.hear(said).is_ok());
        assert!(host.accept().is_err(), "nothing was sent there");
        assert!(stopping.answer.is_none());
        // This failure is exit code 3.
        assert!(matches!(stopping.trouble, Some(Fail::Unreachable(_))));
        assert_eq!(state::read_stop(&state).unwrap().reason, "the test");
        // The record and its folder are for this user alone.
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let record = state.join(state::STOP_FILE);
        assert_eq!((mode(&state), mode(&record)), (0o700, 0o600));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Later failures are often the same one again. The first is the one of
    /// the command's own place when that failed.
    #[test]
    fn a_stop_ends_with_its_first_failure() {
        let mut stopping = Stopping {
            reason: "the test",
            dir: None,
            answer: None,
            trouble: None,
        };
        for why in ["the first", "the second"] {
            let said = Err(Fail::Unreachable(why.into()));
            assert!(stopping.hear(said).is_ok());
        }
        assert!(matches!(stopping.trouble, Some(Fail::Unreachable(why)) if why == "the first"));
    }

    #[test]
    fn a_picture_is_saved_as_png_and_replaces_nothing_unless_forced() {
        let dir = std::env::temp_dir().join(format!("deskhawk-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shot.PNG");
        assert!(check_picture_path(&dir.join("notes.txt"), true).is_err());
        assert!(check_picture_path(&dir.join("png"), false).is_err());
        assert!(check_picture_path(&path, false).is_ok());

        write_picture(&path, b"one", false).unwrap();
        assert!(check_picture_path(&path, false).is_err());
        assert!(write_picture(&path, b"two", false).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"one");

        assert!(check_picture_path(&path, true).is_ok());
        write_picture(&path, b"2", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"2");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn steps_files_written_by_powershell_are_read() {
        let text = r#"[{"set":"e5","text":"héllo"}]"#;
        assert_eq!(decode_text(text.as_bytes()).as_deref(), Some(text));
        let mut with_mark = vec![0xEF, 0xBB, 0xBF];
        with_mark.extend_from_slice(text.as_bytes());
        assert_eq!(decode_text(&with_mark).as_deref(), Some(text));
        let mut utf16 = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_text(&utf16).as_deref(), Some(text));
        assert_eq!(decode_text(&utf16[..utf16.len() - 1]), None);
        assert_eq!(decode_text(&[0xC3, 0x28]), None);
        assert_eq!(decode_text(b"").as_deref(), Some(""));
    }

    #[test]
    fn look_targets() {
        assert_eq!(look_target(&[], None), Ok(None));
        assert_eq!(look_target(&["e40"], None), Ok(Some(json!("e40"))));
        assert_eq!(look_target(&["screen"], None), Ok(Some(json!("screen"))));
        assert_eq!(
            look_target(&["screen", "2"], None),
            Ok(Some(json!({"screen": 2})))
        );
        assert_eq!(
            look_target(&["window", "Save As"], None),
            Ok(Some(json!({"window": "Save As"})))
        );
        assert_eq!(
            look_target(&[], Some("0x1001")),
            Ok(Some(json!({"window": "0x1001"})))
        );
        assert_eq!(
            look_target(&["region", "-10", "20", "300", "200"], None),
            Ok(Some(
                json!({"region": {"x": -10, "y": 20, "w": 300, "h": 200}})
            ))
        );
        for (words, window, part) in [
            (&["Save"][..], None, "target: as a string must be"),
            (&["window"][..], None, "look takes a ref"),
            (&["region", "1", "2", "3"][..], None, "look takes a ref"),
            (&["region", "1", "2", "3", "wide"][..], None, "got `wide`"),
            (&["region", "1", "2", "0", "5"][..], None, "target.region.w"),
            (&["e1", "e2"][..], None, "look takes a ref"),
            (&["e1"][..], Some("x"), "not both"),
            (&["window", "*"][..], None, "target.window"),
            (&["screen", "left"][..], None, "got `left`"),
            (&["screen", "-1"][..], None, "got `-1`"),
            (&["screen", "1", "2"][..], None, "look takes a ref"),
        ] {
            let error = look_target(words, window).unwrap_err();
            assert!(error.contains(part), "{words:?}: {error}");
        }
    }

    #[test]
    fn idle_time() {
        assert_eq!(idle_seconds(None, None), 600);
        assert_eq!(idle_seconds(Some(0), Some("30")), 0);
        assert_eq!(idle_seconds(None, Some(" 30 ")), 30);
        assert_eq!(idle_seconds(None, Some("soon")), 600);
        assert_eq!(idle_seconds(Some(5), None), 5);
    }

    #[test]
    fn the_pilot_is_looked_for_next_to_this_program() {
        let dir = Path::new("some").join("dir");
        let program = pilot_program(&dir.join(format!("deskhawk{}", std::env::consts::EXE_SUFFIX)));
        assert_eq!(
            program,
            dir.join(format!("deskhawk-pilot{}", std::env::consts::EXE_SUFFIX))
        );
    }

    #[test]
    fn a_missing_pilot_is_exit_code_2() {
        let missing = std::env::temp_dir()
            .join(format!("deskhawk-no-pilot-{}", std::process::id()))
            .join("deskhawk-pilot");
        assert_eq!(run_pilot(&missing, &["--help".to_string()]), 2);
    }

    #[test]
    fn the_options_go_through_unchanged_and_the_exit_code_comes_back() {
        // A shell stands in for the pilot: the words reach it as given.
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        #[cfg(windows)]
        let (shell, args) = (
            std::env::var_os("ComSpec").map_or_else(
                || PathBuf::from(r"C:\Windows\System32\cmd.exe"),
                PathBuf::from,
            ),
            words(&["/d", "/c", "exit 7"]),
        );
        #[cfg(unix)]
        let (shell, args) = (PathBuf::from("/bin/sh"), words(&["-c", "exit 7"]));
        assert_eq!(run_pilot(&shell, &args), 7);
    }

    #[test]
    fn a_fake_before_the_word_pilot_is_refused_and_every_other_word_goes_through() {
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let fake = Common {
            fake: true,
            ..Common::default()
        };
        for rest in [
            &[][..],
            &["--help"],
            &["--fake"],
            &["--backend", "mock", "--text"],
            &["--backend", "mock", "--desktop", "fake"],
            &["--backend", "mock", "--desktop", "real"],
        ] {
            let rest = words(rest);
            assert_eq!(pilot_args(&rest, &Common::default()), Ok(&rest[..]));
            let why = pilot_args(&rest, &fake).unwrap_err();
            assert!(why.contains("`--desktop fake`"), "{rest:?}: {why}");
            assert_eq!(why.lines().count(), 1);
        }
    }

    #[test]
    fn the_words_of_limit() {
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let parsed = |list: &[&str]| {
            let mut common = Common::default();
            limit_args(&words(list), &mut common).map(|a| (a, common))
        };
        assert_eq!(parsed(&[]).unwrap().0, LimitArgs::default());
        let (a, common) = parsed(&[
            "focused",
            "Save As",
            "--app",
            " Notepad ",
            "--app=calculatorapp",
            "--json",
            "--fake",
            "--client",
            "person",
        ])
        .unwrap();
        assert_eq!(a.windows, ["focused", "Save As"]);
        assert_eq!(a.apps, ["notepad", "calculatorapp"]);
        assert!(!a.off);
        assert!(common.json && common.fake);
        assert_eq!(common.client.as_deref(), Some("person"));
        assert!(parsed(&["--off"]).unwrap().0.off);
        assert_eq!(parsed(&["--", "--off"]).unwrap().0.windows, ["--off"]);
        assert!(parsed(&["-h"]).unwrap().1.help);
        for (args, part) in [
            (
                &["--off", "focused"][..],
                "--off takes no window and no --app",
            ),
            (
                &["--off", "--app", "notepad"],
                "--off takes no window and no --app",
            ),
            (&["--app"], "--app needs a value"),
            (&["--app", "C:\\x\\notepad"], "not an app name"),
            (&["--app", "deskhawk"], "cannot be in a limit"),
            (&["*"], "one window"),
            (&[" "], "one window"),
            (&["--all"], "limit: unknown option --all"),
            (&["--off=yes"], "--off takes no value"),
        ] {
            match parsed(args) {
                Err(Fail::Usage(text)) => assert!(text.contains(part), "{args:?}: {text}"),
                other => panic!("{args:?}: {:?}", other.map(|(a, _)| a)),
            }
        }
    }

    #[test]
    fn apps_takes_one_text_and_clipboard_takes_nothing_that_answers_for_the_person() {
        for (command, args) in [
            ("apps", &["a", "b"][..]),
            ("apps", &["--all"]),
            ("clipboard", &["now"]),
            ("clipboard", &["--yes"]),
            ("clipboard", &["--force"]),
        ] {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let result = run(command, &args, Common::default());
            assert!(matches!(result, Err(Fail::Usage(_))), "{command} {args:?}");
        }
        // The fake desktop has no person: no box opens, and that is no No.
        let asked = ask_person_within(true, "title", "question", Duration::ZERO);
        assert_eq!(asked, Err(FAKE_NOBODY.into()));
        assert_eq!(ask_person(true, "title", "question"), asked);
    }

    /// Only the names are looked at: no test reads one of these folders.
    #[test]
    fn a_real_engine_has_the_default_and_the_old_folder_and_the_fake_one_has_not() {
        let real = Folders::of(false);
        assert_eq!(real.default, state::default_dir());
        assert_eq!(real.old, state::old_dir());
        assert!(real.default.is_some());
        assert_eq!(real.old.is_some(), cfg!(windows));
        assert_ne!(real.default, real.old);
        let fake = Folders::of(true);
        assert_eq!((fake.default, fake.old), (None, None));
    }

    /// A `resume` with a state folder of its own still counts with the
    /// questions of the engine hosts.
    #[test]
    fn resume_keeps_the_pace_of_the_engine_hosts() {
        let (own, default) = (PathBuf::from("own"), PathBuf::from("default"));
        let pace = |fake| resume_pace(fake, Some(own.clone()), Some(default.clone()));
        assert_eq!(pace(false).folder(), Some(default.as_path()));
        assert_eq!(pace(true).folder(), Some(own.as_path()));
    }

    #[test]
    fn help_is_seen_before_free_text() {
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(wants_help(&words(&["--help"])));
        assert!(wants_help(&words(&["-h", "x"])));
        assert!(!wants_help(&words(&["type", "--help"])));
        assert!(!wants_help(&[]));
    }
}
