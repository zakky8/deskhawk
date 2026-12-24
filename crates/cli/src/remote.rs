//! The engine's own interface over the host's pipe.
//!
//! A program written against [`Desktop`] becomes a client of the engine host
//! through [`RemoteDesktop`]. Each trait method is one `deskhawk/desktop`
//! request, which [`serve`] answers on the host with the core types as JSON.
//! The replies of `tools/call` are text for a model to read; these are data
//! for a program.

use std::sync::Mutex;

use base64::Engine as _;
use deskhawk_core::background::Choice;
use deskhawk_core::{Desktop, Error, Found, Look, Result, Step, WaitUntil, MAX_STEPS, MAX_WAIT_MS};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

use crate::audit::Audit;
use crate::format::plain;
use crate::tools::{self, FIND_MAX_CAP, LOOK_PX_CAP, LOOK_PX_MIN, SEE_MAX_CAP};

/// The names of all strict rules, and of those that this build keeps. The
/// assistant needs the first from its host, the voice pilot the second.
pub use crate::strict::{ALL as STRICT_RULES, KEPT as STRICT_RULES_KEPT};

/// The request every [`RemoteDesktop`] call makes.
pub const METHOD: &str = "deskhawk/desktop";
/// The words in the answer to the op `routes`.
const FRONT: &str = "front";
const BACKGROUND: &str = "background";
/// The field the engine host adds to the answer to `status`: whether it shows
/// the person what agents do (`on`, `record`, `off` or `unavailable`).
pub const PRESENCE: &str = "presence";
/// The name of the field that says that what the host draws has stopped
/// working. It is there only then, and false.
pub const PRESENCE_ALIVE: &str = "presence_alive";

/// What a status says the person is shown: `on`, `record`, `off` or
/// `unavailable`, which it also is once the drawing has stopped. Empty when
/// the host does not say, as an older one.
pub fn presence_in(status: &serde_json::Value) -> &str {
    if status[PRESENCE_ALIVE] == false {
        return "unavailable";
    }
    status[PRESENCE].as_str().unwrap_or("")
}

fn value<T: Serialize>(v: &T) -> Result<Value> {
    serde_json::to_value(v).map_err(|e| Error::os(format!("cannot encode the answer: {e}")))
}

fn arg<T: DeserializeOwned>(params: &Value, key: &str) -> Result<T> {
    let given = params.get(key).cloned().unwrap_or(Value::Null);
    serde_json::from_value(given).map_err(|e| Error::invalid(format!("\"{key}\": {e}")))
}

fn look_value(look: &Look) -> Value {
    json!({
        "png": base64::engine::general_purpose::STANDARD.encode(&look.png),
        "rect": look.rect,
        "width": look.width,
        "height": look.height,
        "colors": look.colors,
    })
}

fn look_from(v: &Value) -> Result<Look> {
    let png = base64::engine::general_purpose::STANDARD
        .decode(v["png"].as_str().unwrap_or(""))
        .map_err(|e| Error::os(format!("the picture could not be decoded: {e}")))?;
    Ok(Look {
        png,
        rect: arg(v, "rect")?,
        width: arg(v, "width")?,
        height: arg(v, "height")?,
        colors: arg(v, "colors")?,
    })
}

/// The answer to `find` with `"mark": true`. A host that does not know the
/// field sends the hits alone, and that counts as read in part.
fn found_from(v: Value) -> Result<Found> {
    let read = if v.is_array() {
        serde_json::from_value(v).map(Found::in_part)
    } else {
        serde_json::from_value(v)
    };
    read.map_err(|e| Error::os(format!("the engine host's answer could not be read: {e}")))
}

/// Answer one `deskhawk/desktop` request: `{"ok": ...}` or `{"err": ...}`.
/// `stop` is asked between the slices of a wait.
pub fn serve(
    desktop: &dyn Desktop,
    audit: &Mutex<Audit>,
    params: &Value,
    stop: &dyn Fn() -> bool,
) -> Value {
    match run(desktop, audit, params, stop) {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "err": e }),
    }
}

fn run(
    desktop: &dyn Desktop,
    audit: &Mutex<Audit>,
    params: &Value,
    stop: &dyn Fn() -> bool,
) -> Result<Value> {
    let op = params.get("op").and_then(Value::as_str).unwrap_or("");
    match op {
        "status" => value(&desktop.status()),
        "windows" => value(&desktop.windows()?),
        "owner_of" => value(&desktop.owner_of(arg(params, "window")?)),
        "front" => value(&desktop.front()),
        "displays" => value(&desktop.displays()?),
        "see" => {
            let mut opts: deskhawk_core::SeeOptions = arg(params, "opts")?;
            opts.max = opts.max.clamp(1, SEE_MAX_CAP as usize);
            value(&desktop.see(&arg(params, "window")?, &opts)?)
        }
        "read_text" => {
            let r: String = arg(params, "ref")?;
            value(&desktop.read_text(&r, arg(params, "from")?)?)
        }
        "find" => {
            let max: usize = arg(params, "max")?;
            let max = max.clamp(1, FIND_MAX_CAP as usize);
            let query = arg(params, "query")?;
            if arg::<Option<bool>>(params, "mark")? == Some(true) {
                return value(&desktop.search(&query, max)?);
            }
            value(&desktop.find(&query, max)?)
        }
        "act" => {
            let steps: Vec<Step> = arg(params, "steps")?;
            if steps.len() > MAX_STEPS {
                return Err(Error::invalid(format!(
                    "at most {MAX_STEPS} steps in one call"
                )));
            }
            let choice = Choice::from_field(arg(params, "background")?);
            let results = desktop.act_routed(&steps, arg(params, "stop_on_error")?, choice);
            audit
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .record(&crate::presence::client_now(), &results);
            value(&results)
        }
        // Which ways the field `background` of `act` knows. A client asks
        // before it sends steps for the background, because an older host
        // passes over that field and would do them in front.
        "routes" => Ok(json!([FRONT, BACKGROUND])),
        "changes" => {
            let (changes, seq) = desktop.changes_since(arg(params, "since")?);
            Ok(json!({ "changes": changes, "seq": seq }))
        }
        "wait" => {
            let until: WaitUntil = arg(params, "until")?;
            let timeout: u64 = arg(params, "timeout_ms")?;
            let (result, _) = tools::wait_in_slices(
                desktop,
                arg(params, "since")?,
                &until,
                timeout.min(MAX_WAIT_MS),
                stop,
            );
            value(&result?)
        }
        "look" => {
            let max_px: u32 = arg(params, "max_px")?;
            let look = desktop.look(
                &arg(params, "target")?,
                max_px.clamp(LOOK_PX_MIN as u32, LOOK_PX_CAP as u32),
            )?;
            Ok(look_value(&look))
        }
        "look_marked" => {
            let max_px: u32 = arg(params, "max_px")?;
            let marked = desktop.look_marked(
                &arg(params, "target")?,
                max_px.clamp(LOOK_PX_MIN as u32, LOOK_PX_CAP as u32),
            )?;
            Ok(json!({ "look": look_value(&marked.look), "marks": marked.marks }))
        }
        "colors" => {
            let refs: Vec<String> = arg(params, "refs")?;
            value(&desktop.colors(&arg(params, "window")?, &refs)?)
        }
        "stop" => {
            let reason = plain(
                params
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim(),
                200,
            );
            desktop.stop(if reason.is_empty() {
                "stopped by a program"
            } else {
                &reason
            });
            Ok(Value::Null)
        }
        _ => Err(Error::invalid(format!("unknown op \"{}\"", plain(op, 40)))),
    }
}

#[cfg(any(windows, unix))]
pub use client_side::RemoteDesktop;

#[cfg(any(windows, unix))]
mod client_side {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex;

    use deskhawk_core::background::{self, Choice};
    use deskhawk_core::place::Display;
    use deskhawk_core::{
        AppsReply, Change, Desktop, ElementColors, Error, FindHit, Found, LookTarget, MarkedLook,
        Query, Result, RunState, SeeOptions, Snapshot, Status, Step, StepResult, TextPage,
        WaitResult, WaitUntil, WindowInfo, WindowSel,
    };
    use deskhawk_core::{Effect, ErrorCode, Look};
    use serde::de::DeserializeOwned;
    use serde_json::{json, Value};

    use super::{arg, found_from, look_from, BACKGROUND, METHOD};
    use crate::client::{self, Door, NotStrict};
    use crate::format::plain;
    use crate::limit::echo;

    /// Connections kept open between calls.
    const IDLE_MAX: usize = 4;
    /// The request for what belongs to a task.
    const TASK: &str = "deskhawk/task";

    /// The engine host, seen as a [`Desktop`].
    ///
    /// Calls may come from several threads at once: each takes a connection
    /// of its own, so a long `wait` never holds up an `act`.
    ///
    /// A strict one says so on every connection it opens, and uses none that
    /// the host does not confirm (see [`RemoteDesktop::connect_strict`]).
    pub struct RemoteDesktop {
        client: String,
        idle: Mutex<Vec<Line>>,
        opened: AtomicU64,
        /// The strict rules it needs, for a strict one.
        needed: Option<Vec<String>>,
        /// The id of the task it works for now.
        task: Mutex<Option<String>>,
        /// The host does not know that task.
        lost: AtomicBool,
        /// The pipe of a test's own host.
        #[cfg(test)]
        pipe: Mutex<Option<String>>,
    }

    /// A connection and the task it was opened for.
    struct Line {
        door: Door,
        task: Option<String>,
        /// Its host said that it knows the background route.
        knows_background: bool,
    }

    /// The error for something that the host is too old for. Nothing of the
    /// request was done.
    fn too_old(door: &Door, lacks: &str) -> Error {
        let version = plain(door.host["version"].as_str().unwrap_or("unknown"), 40);
        Error::unsupported(format!(
            "the engine host that runs (version {version}) {lacks}, so nothing was done. End it with `deskhawk serve --shutdown` and start again with a newer one."
        ))
    }

    /// Did the host say that it does not know this op?
    fn unknown_op(e: &Error) -> bool {
        e.code == ErrorCode::Invalid && e.message.starts_with("unknown op")
    }

    impl RemoteDesktop {
        /// Connect to the engine host under the name `client` (1 to 64
        /// letters, digits, dots, dashes or underscores). When no host is
        /// running, `host_program serve` is started; `None` means this
        /// program itself.
        pub fn connect(client: &str, host_program: Option<PathBuf>) -> Result<Self> {
            if let Some(program) = host_program {
                client::set_host_program(program);
            }
            Self::new(client, None).opened()
        }

        /// Like [`RemoteDesktop::connect`], as a strict client. Every
        /// connection asks for the strict rules, and the host has to say of
        /// each that it keeps all in `needed` (names of
        /// [`STRICT_RULES`](super::STRICT_RULES)). One that does not is
        /// closed, and the error is one line that says why.
        pub fn connect_strict(
            client: &str,
            host_program: Option<PathBuf>,
            needed: &[&str],
        ) -> Result<Self> {
            if let Some(program) = host_program {
                client::set_host_program(program);
            }
            Self::new(client, Some(needed)).opened()
        }

        fn new(client: &str, needed: Option<&[&str]>) -> Self {
            Self {
                client: client.to_string(),
                idle: Mutex::new(Vec::new()),
                opened: AtomicU64::new(0),
                needed: needed.map(|rules| rules.iter().map(|rule| rule.to_string()).collect()),
                task: Mutex::new(None),
                lost: AtomicBool::new(false),
                #[cfg(test)]
                pipe: Mutex::new(None),
            }
        }

        fn opened(self) -> Result<Self> {
            let line = self.open(None)?;
            self.give_back(line);
            Ok(self)
        }

        /// A strict client of the host on this pipe.
        #[cfg(test)]
        pub(super) fn strict_at(pipe: &str, client: &str, needed: &[&str]) -> Result<Self> {
            let remote = Self::new(client, Some(needed));
            remote.move_to(pipe);
            remote.opened()
        }

        /// The host on this pipe is the one from now on, and every connection
        /// to the one before is gone, as when that program ends.
        #[cfg(test)]
        pub(super) fn move_to(&self, pipe: &str) {
            *self.pipe.lock().unwrap() = Some(pipe.to_string());
            self.idle().clear();
        }

        /// One that is not strict.
        #[cfg(test)]
        pub(super) fn plain_at(pipe: &str, client: &str) -> Result<Self> {
            let remote = Self::new(client, None);
            remote.move_to(pipe);
            remote.opened()
        }

        /// What the host answered to the greeting of each connection kept.
        #[cfg(test)]
        pub(super) fn kept_greetings(&self) -> Vec<Value> {
            self.idle()
                .iter()
                .map(|line| line.door.host.clone())
                .collect()
        }

        /// Start a task at the host and work for it from now on. `excluded` is
        /// the window that the task never reads or acts in, such as the
        /// person's own terminal. The id of the task comes back; everything
        /// that belonged to a task before is left behind.
        pub fn start_task(&self, excluded: Option<u64>) -> Result<String> {
            if self.needed.is_none() {
                return Err(Error::refused("only a strict client can start a task"));
            }
            let mut line = self.open(None)?;
            let v = Self::ask_on(
                &mut line.door,
                TASK,
                json!({ "op": "start", "excluded": excluded }),
            )?;
            let id: String = arg(&v, "task")?;
            line.task = Some(id.clone());
            *self.task() = Some(id.clone());
            self.lost.store(false, Ordering::SeqCst);
            // What was kept belongs to the task before.
            self.idle().clear();
            self.give_back(line);
            Ok(id)
        }

        /// Keep the task to these apps. The list can only get narrower. The
        /// one that holds now comes back.
        pub fn narrow_apps(&self, apps: &[String]) -> Result<Vec<String>> {
            arg(
                &self.ask_task(json!({ "op": "apps", "apps": apps }))?,
                "apps",
            )
        }

        /// Have the host ask the person about the apps of the task. Only
        /// [`AppsReply::allows`] is a Yes.
        pub fn ask_task_apps(&self) -> Result<AppsReply> {
            let v = self.ask_task(json!({ "op": "ask_apps" }))?;
            serde_json::from_value(v)
                .map_err(|e| Error::os(format!("the engine host's answer could not be read: {e}")))
        }

        /// Say that the person themselves wrote this address or file name.
        pub fn person_wrote(&self, target: &str) -> Result<()> {
            self.ask_task(json!({ "op": "written", "target": target }))
                .map(|_| ())
        }

        /// Has the host said that it does not know the task, as after it was
        /// started again? Every call fails from then on, until
        /// [`RemoteDesktop::start_task`].
        pub fn task_lost(&self) -> bool {
            self.lost.load(Ordering::SeqCst)
        }

        fn task(&self) -> std::sync::MutexGuard<'_, Option<String>> {
            self.task
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        fn ask_task(&self, params: Value) -> Result<Value> {
            if self.task().is_none() {
                return Err(Error::refused("there is no task yet"));
            }
            self.request(TASK, params)
        }

        /// Whether the engine host shows the person what agents do, in the
        /// words of [`presence_in`](super::presence_in). An error when the host did not answer, which
        /// tells nothing about it.
        pub fn presence(&self) -> Result<String> {
            let status = self.ask(json!({ "op": "status" }))?;
            Ok(super::presence_in(&status).to_string())
        }

        /// How many connections were opened so far. After a new one the engine
        /// host can be another than before, so what was asked of it has to be
        /// asked again.
        pub fn connections(&self) -> u64 {
            self.opened.load(Ordering::SeqCst)
        }

        fn stream(&self) -> std::result::Result<crate::pipe::Stream, crate::Fail> {
            #[cfg(test)]
            if let Some(name) = self.pipe.lock().unwrap().as_deref() {
                return crate::pipe::connect(name)
                    .map_err(|e| crate::Fail::Unreachable(format!("no test host: {e:?}")));
            }
            client::connect_or_start(false)
        }

        /// A new connection, for this task when there is one.
        fn open(&self, task: Option<String>) -> Result<Line> {
            let failed = |fail| Error::os(crate::fail_text(&fail));
            let stream = self.stream().map_err(failed)?;
            let door = match &self.needed {
                None => Door::over(stream, &self.client).map_err(failed)?,
                Some(needed) => {
                    let needed: Vec<&str> = needed.iter().map(String::as_str).collect();
                    Door::over_strict(stream, &self.client, &needed, task.as_deref()).map_err(
                        |why| match why {
                            NotStrict::Laxer(why) => Error::unsupported(why),
                            // Not `not_found`, which would read as "the
                            // window is not there".
                            NotStrict::UnknownTask(why) => {
                                self.lost.store(true, Ordering::SeqCst);
                                Error::refused(why)
                            }
                            NotStrict::Failed(fail) => failed(fail),
                        },
                    )?
                }
            };
            self.opened.fetch_add(1, Ordering::SeqCst);
            Ok(Line {
                door,
                task,
                knows_background: false,
            })
        }

        fn idle(&self) -> std::sync::MutexGuard<'_, Vec<Line>> {
            self.idle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        fn give_back(&self, line: Line) {
            // Locked in this order in one place only.
            let mut idle = self.idle();
            // One of a task that is over is closed.
            if idle.len() < IDLE_MAX && line.task == *self.task() {
                idle.push(line);
            }
        }

        /// A connection that is known to work: a kept one that still
        /// answers, or a new one.
        fn line(&self) -> Result<Line> {
            let kept = self.idle().pop();
            if let Some(mut line) = kept {
                if line.door.request("ping", Value::Null).is_ok() {
                    return Ok(line);
                }
            }
            let task = self.task().clone();
            self.open(task)
        }

        fn ask(&self, params: Value) -> Result<Value> {
            self.request(METHOD, params)
        }

        fn request(&self, method: &str, params: Value) -> Result<Value> {
            let mut line = self.line()?;
            let answer = line.door.request(method, params).map_err(Error::os)?;
            self.give_back(line);
            Self::ok_of(answer)
        }

        fn ask_on(door: &mut Door, method: &str, params: Value) -> Result<Value> {
            Self::ok_of(door.request(method, params).map_err(Error::os)?)
        }

        fn ok_of(mut answer: Value) -> Result<Value> {
            if let Some(err) = answer.get("err") {
                return Err(serde_json::from_value(err.clone()).unwrap_or_else(|_| {
                    Error::os("the engine host sent an error that could not be read")
                }));
            }
            Ok(answer["ok"].take())
        }

        fn get<T: DeserializeOwned>(&self, params: Value) -> Result<T> {
            Self::read(self.ask(params)?)
        }

        fn read<T: DeserializeOwned>(v: Value) -> Result<T> {
            serde_json::from_value(v)
                .map_err(|e| Error::os(format!("the engine host's answer could not be read: {e}")))
        }

        /// A connection to a host that will not do steps for the background
        /// in front. An older one would, without a word. The steps go out on
        /// this very connection, so they reach the host that was asked.
        fn line_for_background(&self) -> Result<Line> {
            let mut line = self.line()?;
            if !line.knows_background {
                let known = Self::ask_on(&mut line.door, METHOD, json!({ "op": "routes" }));
                line.knows_background = match known {
                    Ok(known) => known
                        .as_array()
                        .is_some_and(|known| known.iter().any(|way| way == BACKGROUND)),
                    Err(e) if unknown_op(&e) => false,
                    Err(e) => return Err(e),
                };
            }
            if !line.knows_background {
                let lacks = "does not know the background route";
                let e = too_old(&line.door, lacks);
                self.give_back(line);
                return Err(e);
            }
            Ok(line)
        }

        /// The results of an `act`, one for each step whatever the host said.
        fn results_of(steps: &[Step], answer: Result<Value>) -> Vec<StepResult> {
            match answer.and_then(Self::read::<Vec<StepResult>>) {
                Ok(results) if results.len() == steps.len() => results,
                Ok(_) => unanswered(
                    steps,
                    &Error::os("the engine host answered a different number of steps"),
                ),
                Err(e) => unanswered(steps, &e),
            }
        }
    }

    impl Desktop for RemoteDesktop {
        fn status(&self) -> Status {
            self.get(json!({ "op": "status" }))
                .unwrap_or_else(|e| Status {
                    version: env!("CARGO_PKG_VERSION").to_string(),
                    platform: std::env::consts::OS.to_string(),
                    state: RunState::Stopped,
                    reason: Some(e.message),
                    capabilities: Vec::new(),
                    seq: 0,
                    tracked_windows: 0,
                    person_idle_ms: None,
                })
        }

        fn windows(&self) -> Result<Vec<WindowInfo>> {
            self.get(json!({ "op": "windows" }))
        }

        fn owner_of(&self, window: u64) -> Option<u64> {
            self.get(json!({ "op": "owner_of", "window": window }))
                .unwrap_or(None)
        }

        fn front(&self) -> Option<u64> {
            self.get(json!({ "op": "front" })).unwrap_or(None)
        }

        fn displays(&self) -> Result<Vec<Display>> {
            self.get(json!({ "op": "displays" }))
        }

        fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
            self.get(json!({ "op": "see", "window": window, "opts": opts }))
        }

        fn read_text(&self, r: &str, from: u64) -> Result<TextPage> {
            let mut line = self.line()?;
            let params = json!({ "op": "read_text", "ref": r, "from": from });
            let answer = line.door.request(METHOD, params).map_err(Error::os)?;
            let page = Self::ok_of(answer).map_err(|e| {
                if unknown_op(&e) {
                    too_old(&line.door, "cannot read a long text in pages")
                } else {
                    e
                }
            });
            self.give_back(line);
            Self::read(page?)
        }

        fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
            self.get(json!({ "op": "find", "query": query, "max": max }))
        }

        fn search(&self, query: &Query, max: usize) -> Result<Found> {
            found_from(self.ask(json!({ "op": "find", "query": query, "max": max, "mark": true }))?)
        }

        fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
            self.act_routed(steps, stop_on_error, Choice::Unsaid)
        }

        /// The choice is sent as it is, and left out when there is none: the
        /// host decides then.
        fn act_routed(
            &self,
            steps: &[Step],
            stop_on_error: bool,
            choice: Choice,
        ) -> Vec<StepResult> {
            let mut params = json!({ "op": "act", "steps": steps, "stop_on_error": stop_on_error });
            if let Some(background) = choice.field() {
                params["background"] = json!(background);
            }
            if choice != Choice::Background {
                return Self::results_of(steps, self.ask(params));
            }
            let mut line = match self.line_for_background() {
                Ok(line) => line,
                Err(e) if e.code == ErrorCode::Unsupported => {
                    return background::none_runs(steps, stop_on_error, &e, echo)
                }
                Err(e) => return unanswered(steps, &e),
            };
            let answer = line.door.request(METHOD, params).map_err(Error::os);
            if answer.is_ok() {
                self.give_back(line);
            }
            Self::results_of(steps, answer.and_then(Self::ok_of))
        }

        fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
            let Ok(v) = self.ask(json!({ "op": "changes", "since": since })) else {
                return (Vec::new(), since);
            };
            match (arg::<Vec<Change>>(&v, "changes"), arg::<u64>(&v, "seq")) {
                (Ok(changes), Ok(seq)) => (changes, seq),
                _ => (Vec::new(), since),
            }
        }

        fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
            self.get(
                json!({ "op": "wait", "since": since, "until": until, "timeout_ms": timeout_ms }),
            )
        }

        fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
            look_from(&self.ask(json!({ "op": "look", "target": target, "max_px": max_px }))?)
        }

        fn colors(&self, window: &WindowSel, refs: &[String]) -> Result<Vec<ElementColors>> {
            self.get(json!({ "op": "colors", "window": window, "refs": refs }))
        }

        fn look_marked(&self, target: &LookTarget, max_px: u32) -> Result<MarkedLook> {
            let v = self.ask(json!({ "op": "look_marked", "target": target, "max_px": max_px }))?;
            Ok(MarkedLook {
                look: look_from(&v["look"])?,
                marks: arg(&v, "marks")?,
            })
        }

        fn stop(&self, reason: &str) {
            let _ = self.ask(json!({ "op": "stop", "reason": reason }));
        }
    }

    /// What `act` returns when the host gave no usable answer: the first
    /// step failed with the reason, the rest never ran.
    fn unanswered(steps: &[Step], why: &Error) -> Vec<StepResult> {
        (0..steps.len())
            .map(|index| StepResult {
                index,
                step: String::new(),
                effect: if index == 0 {
                    Effect::Failed
                } else {
                    Effect::Skipped
                },
                route: "none".to_string(),
                detail: if index == 0 {
                    why.message.clone()
                } else {
                    String::new()
                },
                error: (index == 0).then_some(if why.code == ErrorCode::Invalid {
                    ErrorCode::Invalid
                } else {
                    ErrorCode::Os
                }),
                changes: Vec::new(),
                ms: 0.0,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDesktop;
    use deskhawk_core::{
        Effect, ErrorCode, FindHit, LookTarget, Query, SeeOptions, Snapshot, StepResult,
        WaitResult, WindowSel,
    };

    fn ask(desktop: &FakeDesktop, params: Value) -> Value {
        let audit = Mutex::new(Audit::off());
        serve(desktop, &audit, &params, &|| false)
    }

    #[test]
    fn see_and_act_carry_the_core_types() {
        let desktop = FakeDesktop::new();
        let v = ask(
            &desktop,
            json!({ "op": "see", "window": WindowSel::Focused, "opts": SeeOptions::default() }),
        );
        let snapshot: Snapshot = serde_json::from_value(v["ok"].clone()).expect("a snapshot");
        assert!(snapshot.elements.iter().any(|e| e.r == "e1"));

        let steps = vec![Step::Invoke {
            target: "e1".into(),
        }];
        let v = ask(
            &desktop,
            json!({ "op": "act", "steps": steps, "stop_on_error": true }),
        );
        let results: Vec<StepResult> =
            serde_json::from_value(v["ok"].clone()).expect("step results");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].effect, Effect::Confirmed);

        let v = ask(&desktop, json!({ "op": "changes", "since": 0 }));
        assert_eq!(v["ok"]["seq"], 1);
        assert_eq!(v["ok"]["changes"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn monitors_and_window_steps_go_through_the_door() {
        use deskhawk_core::place::{Arrange, Display};
        let desktop = FakeDesktop::new();
        let v = ask(&desktop, json!({ "op": "displays" }));
        let displays: Vec<Display> = serde_json::from_value(v["ok"].clone()).expect("the monitors");
        assert_eq!(Ok(displays), desktop.displays());
        let v = ask(
            &desktop,
            json!({ "op": "look", "target": LookTarget::Display(2), "max_px": 64 }),
        );
        assert_eq!(v["ok"]["rect"]["x"], -2560);

        // The command line's own checks are not on this way: the engine has
        // to refuse what they would have.
        let window = WindowSel::Focused;
        let steps = vec![
            Step::Arrange {
                window: window.clone(),
                to: Arrange::Resize { w: 0, h: 600 },
            },
            Step::Menu {
                window: window.clone(),
                path: vec!["File".into(); 6],
            },
            Step::Menu {
                window: window.clone(),
                path: vec!["File".into(), " ".into()],
            },
            Step::Arrange {
                window,
                to: Arrange::Resize { w: 700, h: 500 },
            },
        ];
        let v = ask(
            &desktop,
            json!({ "op": "act", "steps": steps, "stop_on_error": false }),
        );
        let results: Vec<StepResult> =
            serde_json::from_value(v["ok"].clone()).expect("step results");
        let codes: Vec<_> = results.iter().map(|r| r.error).collect();
        let invalid = Some(ErrorCode::Invalid);
        assert_eq!(codes, [invalid, invalid, invalid, None]);
        assert_eq!(results[3].effect, Effect::Confirmed);
    }

    #[test]
    fn an_engine_error_comes_back_as_an_error() {
        let desktop = FakeDesktop::new();
        let v = ask(
            &desktop,
            json!({ "op": "see", "window": WindowSel::Title("Calculator".into()), "opts": SeeOptions::default() }),
        );
        let e: Error = serde_json::from_value(v["err"].clone()).expect("an error");
        assert_eq!(e.code, ErrorCode::NotFound);
    }

    #[test]
    fn a_malformed_request_is_invalid() {
        let desktop = FakeDesktop::new();
        for params in [
            json!({}),
            json!({ "op": "fly" }),
            json!({ "op": "see" }),
            json!({ "op": "act", "steps": 5, "stop_on_error": true }),
        ] {
            let v = ask(&desktop, params.clone());
            assert_eq!(v["err"]["code"], "invalid", "{params}");
        }
        let many = vec![Step::Wait { ms: 1 }; MAX_STEPS + 1];
        let v = ask(
            &desktop,
            json!({ "op": "act", "steps": many, "stop_on_error": true }),
        );
        assert_eq!(v["err"]["code"], "invalid");
    }

    #[test]
    fn a_wait_ends_when_its_condition_holds_or_time_is_up() {
        let desktop = FakeDesktop::new();
        let v = ask(
            &desktop,
            json!({ "op": "wait", "since": 0, "until": WaitUntil::AnyChange, "timeout_ms": 30 }),
        );
        let result: WaitResult = serde_json::from_value(v["ok"].clone()).expect("a wait result");
        assert!(!result.met);
    }

    #[test]
    fn the_owner_of_a_window_is_told() {
        let desktop = FakeDesktop::new();
        desktop.own(0x1001, 0x1002);
        let v = ask(&desktop, json!({ "op": "owner_of", "window": 0x1001 }));
        assert_eq!(v, json!({ "ok": 0x1002 }));
        let v = ask(&desktop, json!({ "op": "owner_of", "window": 0x1002 }));
        assert_eq!(v, json!({ "ok": null }));
    }

    #[test]
    fn the_front_window_is_told() {
        let desktop = FakeDesktop::new();
        let v = ask(&desktop, json!({ "op": "front" }));
        assert_eq!(v, json!({ "ok": 0x1001 }));
        desktop.cover(0x2001);
        let v = ask(&desktop, json!({ "op": "front" }));
        assert_eq!(v, json!({ "ok": 0x2001 }));
    }

    #[test]
    fn a_picture_survives_the_trip() {
        let desktop = FakeDesktop::new();
        let v = ask(
            &desktop,
            json!({ "op": "look", "target": LookTarget::Screen, "max_px": 64 }),
        );
        let look = look_from(&v["ok"]).expect("a picture");
        assert_eq!(&look.png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(look.width > 0 && look.height > 0);
    }

    #[test]
    fn a_stop_stops_the_engine() {
        let desktop = FakeDesktop::new();
        assert_eq!(
            ask(&desktop, json!({ "op": "stop", "reason": "test over" }))["ok"],
            Value::Null
        );
        let v = ask(&desktop, json!({ "op": "status" }));
        assert_eq!(v["ok"]["state"], "stopped");
        assert_eq!(v["ok"]["reason"], "test over");
    }

    #[test]
    fn the_door_says_how_much_was_read_only_to_who_asks() {
        let desktop = FakeDesktop::new();
        let query = Query {
            text: "Add".into(),
            role: None,
            window: WindowSel::All,
        };
        // As ever without the new field: the hits alone.
        let plain = ask(&desktop, json!({ "op": "find", "query": query, "max": 5 }));
        let hits: Vec<FindHit> = serde_json::from_value(plain["ok"].clone()).expect("hits");
        assert!(!hits.is_empty());
        let marked = json!({ "op": "find", "query": query, "max": 5, "mark": true });
        let v = ask(&desktop, marked.clone());
        let found: Found = serde_json::from_value(v["ok"].clone()).expect("hits and a mark");
        assert_eq!((found.hits, found.in_part), (hits, true));
        desktop.read_whole(true);
        assert_eq!(ask(&desktop, marked)["ok"]["in_part"], false);
        let v = ask(
            &desktop,
            json!({ "op": "find", "query": query, "max": 5, "mark": 1 }),
        );
        assert_eq!(v["err"]["code"], "invalid");
        // A host that does not know the field sends the hits alone.
        assert_eq!(found_from(plain["ok"].clone()).map(|f| f.in_part), Ok(true));
        assert!(found_from(json!({ "hits": 1 })).is_err());

        // A wait says it by itself, but only that all was read.
        let wait =
            json!({ "op": "wait", "since": 0, "until": WaitUntil::AnyChange, "timeout_ms": 5 });
        assert_eq!(ask(&desktop, wait.clone())["ok"]["in_part"], false);
        desktop.read_whole(false);
        assert!(ask(&desktop, wait)["ok"].get("in_part").is_none());
    }

    #[test]
    fn the_time_since_the_persons_last_input_goes_through_the_door() {
        let desktop = FakeDesktop::new();
        let status = || ask(&desktop, json!({ "op": "status" }))["ok"].clone();
        assert!(status().get("person_idle_ms").is_none());
        desktop.person_idle(Some(1200));
        assert_eq!(status()["person_idle_ms"], 1200);
    }

    // ------------------------------------- the background, a text in pages

    use crate::limit::tests::Reads;
    use deskhawk_core::background::Choice;
    use deskhawk_core::TextPage;

    fn asked(engine: &dyn Desktop, params: Value) -> Value {
        serve(engine, &Mutex::new(Audit::off()), &params, &|| false)
    }

    fn one_step() -> Value {
        json!([Step::Invoke {
            target: "e1".into()
        }])
    }

    #[test]
    fn the_door_hands_on_the_three_values_of_the_choice() {
        let engine = Reads::new(1);
        let act = |more: Value| {
            let mut params = json!({ "op": "act", "steps": one_step(), "stop_on_error": true });
            if !more.is_null() {
                params["background"] = more["is"].clone();
            }
            asked(&engine, params)
        };
        act(Value::Null);
        act(json!({ "is": null }));
        act(json!({ "is": false }));
        act(json!({ "is": true }));
        assert_eq!(act(json!({ "is": "yes" }))["err"]["code"], "invalid");
        assert_eq!(act(json!({ "is": 1 }))["err"]["code"], "invalid");
        use Choice::{Background, Front, Unsaid};
        assert_eq!(
            *engine.sent.lock().unwrap(),
            [Unsaid, Unsaid, Front, Background]
        );
        assert_eq!(engine.desktop.status().seq, 3, "the last one did not run");
    }

    #[test]
    fn the_door_refuses_a_background_call_and_runs_no_step_of_it() {
        let desktop = FakeDesktop::new();
        let steps = json!([
            { "invoke": { "target": "e1" } },
            { "wait": { "ms": 1 } }
        ]);
        let v = ask(
            &desktop,
            json!({ "op": "act", "steps": steps, "stop_on_error": false, "background": true }),
        );
        let results: Vec<StepResult> = serde_json::from_value(v["ok"].clone()).expect("results");
        assert_eq!(results.len(), 2);
        for r in &results {
            assert_eq!(r.error, Some(ErrorCode::NeedsForeground), "{r:?}");
            assert_eq!(r.effect, Effect::Refused);
        }
        assert_eq!(desktop.status().seq, 0);
        // An older client would not know the code, so nothing of today gets it.
        let v = ask(
            &desktop,
            json!({ "op": "act", "steps": steps, "stop_on_error": false }),
        );
        assert!(!v.to_string().contains("needs_foreground"));
    }

    #[test]
    fn a_page_of_text_goes_through_the_door() {
        let engine = Reads::new(8192);
        let v = asked(
            &engine,
            json!({ "op": "read_text", "ref": "e3", "from": 9 }),
        );
        let page: TextPage = serde_json::from_value(v["ok"].clone()).expect("a page");
        assert_eq!((page.text.len(), page.next), (8192, Some(10)));
        assert_eq!(*engine.asked.lock().unwrap(), [("e3".to_string(), 9)]);
        for wrong in [
            json!({ "op": "read_text", "ref": "e3" }),
            json!({ "op": "read_text", "from": 0 }),
            json!({ "op": "read_text", "ref": "e3", "from": -1 }),
        ] {
            assert_eq!(asked(&engine, wrong)["err"]["code"], "invalid");
        }
        // An engine that reads no pages.
        let v = ask(
            &FakeDesktop::new(),
            json!({ "op": "read_text", "ref": "e3", "from": 0 }),
        );
        assert_eq!(v["err"]["code"], "unsupported");
    }

    // ------------------------------------------------- the strict client

    use crate::client::Door;
    use crate::{host, pipe, presence, strict};
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn pipe_name(name: &str) -> String {
        pipe::name_for(&format!("unit-strict-{name}-{}", std::process::id())).unwrap()
    }

    /// A real engine host with the pretend desktop, on a thread of this test.
    fn start_host(pipe: &str) -> std::thread::JoinHandle<i32> {
        let options = host::Options {
            pipe: pipe.to_string(),
            idle_exit_s: 60,
            state_dir: None,
            default_dir: None,
            old_dir: None,
            audit: Audit::off(),
            fake: true,
            presence: presence::Settings::read(None, None, None, None).unwrap().0,
            screen: None,
        };
        let running = std::thread::spawn(move || {
            host::run(options, || {
                Ok(Arc::new(FakeDesktop::new()) as Arc<dyn Desktop>)
            })
        });
        drop(connect(pipe));
        running
    }

    fn connect(pipe: &str) -> pipe::Stream {
        let begun = Instant::now();
        loop {
            match pipe::connect(pipe) {
                Ok(stream) => return stream,
                Err(_) if begun.elapsed() < Duration::from_secs(10) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("no connection: {e:?}"),
            }
        }
    }

    fn end_host(pipe: &str, running: std::thread::JoinHandle<i32>) {
        let mut door = Door::over(connect(pipe), "test").expect("a door");
        door.request("deskhawk/shutdown", Value::Null).unwrap();
        drop(door);
        assert_eq!(running.join().unwrap(), 0);
        let _ = std::fs::remove_file(format!("{pipe}.lock"));
    }

    #[test]
    fn a_strict_client_is_strict_on_every_connection_and_loses_its_task_with_the_host() {
        let pipe = pipe_name("whole");
        let running = start_host(&pipe);
        let remote = RemoteDesktop::strict_at(&pipe, "a", strict::KEPT).expect("a strict client");
        let all_strict = |task: Option<&str>| {
            let kept = remote.kept_greetings();
            assert!(!kept.is_empty());
            for greeting in kept {
                assert_eq!(greeting["strict"], json!(strict::KEPT), "{greeting}");
                assert_eq!(greeting["task"].as_str(), task, "{greeting}");
            }
        };
        all_strict(None);
        assert!(!remote.task_lost());

        let first = remote.start_task(Some(0x1002)).expect("a task");
        // Two calls at once need two connections.
        std::thread::scope(|threads| {
            for _ in 0..2 {
                threads.spawn(|| {
                    let result = remote.wait(u64::MAX, &WaitUntil::AnyChange, 300);
                    assert!(!result.expect("a wait").met);
                });
            }
        });
        assert_eq!(remote.kept_greetings().len(), 2);
        // The connection that started the task was greeted before it had one.
        assert!(remote
            .kept_greetings()
            .iter()
            .all(|g| g["strict"] == json!(strict::KEPT)
                && (g["task"] == json!(first) || g["task"].is_null())));

        assert_eq!(
            remote.narrow_apps(&["fakenotes".into(), "fakeedit".into()]),
            Ok(vec!["fakeedit".to_string(), "fakenotes".to_string()])
        );
        let wider = remote.narrow_apps(&["mail".into()]).expect_err("wider");
        assert_eq!(wider.code, ErrorCode::Refused);
        let answer = remote.ask_task_apps().expect("an answer");
        assert!(!answer.allows());
        assert_eq!(answer.answer, deskhawk_core::AppsAnswer::NotAsked);
        assert_eq!(remote.person_wrote("https://example.com"), Ok(()));

        // A new task has a new id and none of that. No connection of the old
        // one is kept.
        let second = std::thread::scope(|threads| {
            // A call of the old one that is still running takes its
            // connection with it.
            let running = threads.spawn(|| remote.wait(u64::MAX, &WaitUntil::AnyChange, 1000));
            std::thread::sleep(Duration::from_millis(300));
            let second = remote.start_task(None).expect("another task");
            assert!(running.join().unwrap().is_ok());
            second
        });
        assert_ne!(first, second);
        assert_eq!(remote.kept_greetings().len(), 1);
        assert!(remote.narrow_apps(&["mail".into()]).is_ok());

        // The next host does not know the task. Nothing goes on without it.
        end_host(&pipe, running);
        let pipe = pipe_name("next");
        let running = start_host(&pipe);
        remote.move_to(&pipe);
        let e = remote.windows().expect_err("the task is lost");
        assert_eq!(e.code, ErrorCode::Refused);
        assert!(remote.task_lost());
        let step = Step::Invoke {
            target: "e1".into(),
        };
        let results = remote.act(&[step], true);
        assert_eq!(results[0].effect, Effect::Failed);
        assert_eq!(remote.changes_since(0).1, 0);
        let mut other = Door::over(connect(&pipe), "other").expect("a door");
        let v = other.request(METHOD, json!({ "op": "changes", "since": 0 }));
        assert_eq!(v.unwrap()["ok"]["seq"], 0, "no step ran");
        drop(other);
        // A new task is a new start.
        remote.start_task(None).expect("a task at the new host");
        assert!(!remote.task_lost() && remote.windows().is_ok());
        drop(remote);
        end_host(&pipe, running);
    }

    #[test]
    fn a_program_that_needs_every_rule_does_not_start_with_this_build() {
        let pipe = pipe_name("rules");
        let running = start_host(&pipe);
        let missing: Vec<&str> = strict::ALL
            .iter()
            .copied()
            .filter(|rule| !strict::KEPT.contains(rule))
            .collect();
        let all = RemoteDesktop::strict_at(&pipe, "a", strict::ALL);
        match (all, missing.first()) {
            (Ok(_), None) => {}
            (Err(e), Some(rule)) => {
                assert_eq!(e.code, ErrorCode::Unsupported);
                assert!(e.message.contains(rule) && !e.message.contains('\n'), "{e}");
            }
            (Ok(_), Some(_)) => panic!("a rule is missing and nobody said so"),
            (Err(e), None) => panic!("{e}"),
        }
        end_host(&pipe, running);
    }

    /// A host that answers each greeting with `answer` and notes every line
    /// it gets, until the connection ends.
    fn answers_once(pipe: &str, answer: Value) -> std::thread::JoinHandle<Vec<Value>> {
        let mut listener = pipe::Listener::bind(pipe).expect("a pipe");
        let lock = format!("{pipe}.lock");
        std::thread::spawn(move || {
            let begun = Instant::now();
            let stream = loop {
                if let Some(stream) = listener.accept(100).unwrap() {
                    break stream;
                }
                assert!(begun.elapsed() < Duration::from_secs(10));
            };
            let (reader, mut writer) = stream.split().unwrap();
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let hello: Value = serde_json::from_str(&line).unwrap();
            let reply = json!({ "jsonrpc": "2.0", "id": hello["id"], "result": answer });
            writer.write_all(format!("{reply}\n").as_bytes()).unwrap();
            let mut rest = String::new();
            // The client closes the connection.
            let _ = reader.read_to_string(&mut rest);
            drop(listener);
            let _ = std::fs::remove_file(lock);
            let rest = rest.lines().map(|l| serde_json::from_str(l).unwrap());
            std::iter::once(hello).chain(rest).collect()
        })
    }

    #[test]
    fn a_strict_client_ends_with_an_older_host_in_one_line_and_asks_nothing_more() {
        for (name, answer, says) in [
            (
                "old",
                json!({ "pid": 1, "version": "0.2.1", "state": "ready", "client": "a" }),
                "0.2.1",
            ),
            (
                "less",
                json!({ "pid": 1, "version": "0.3.0", "strict": [strict::ALL[1]] }),
                strict::ALL[0],
            ),
        ] {
            let pipe = pipe_name(name);
            let host = answers_once(&pipe, answer);
            let needed = &strict::ALL[..2];
            let e = RemoteDesktop::strict_at(&pipe, "a", needed)
                .err()
                .expect("not strict");
            assert_eq!(e.code, ErrorCode::Unsupported);
            assert!(e.message.contains(says) && !e.message.contains('\n'), "{e}");
            let lines = host.join().unwrap();
            assert_eq!(lines.len(), 1, "nothing after the greeting: {lines:?}");
            assert_eq!(lines[0]["params"]["strict"], true);
        }
    }

    #[test]
    fn a_client_that_asks_for_nothing_greets_as_ever() {
        let pipe = pipe_name("lax");
        let host = answers_once(&pipe, json!({ "pid": 1 }));
        let door = Door::over(connect(&pipe), "cli").expect("a door");
        drop(door);
        assert_eq!(
            host.join().unwrap(),
            [json!({
                "jsonrpc": "2.0", "id": 1, "method": "deskhawk/hello",
                "params": { "client": "cli", "structured": true }
            })]
        );
    }

    #[test]
    fn a_client_that_is_not_strict_has_no_task() {
        let pipe = pipe_name("plain");
        let running = start_host(&pipe);
        let remote = RemoteDesktop::plain_at(&pipe, "a").expect("a client");
        assert_eq!(
            remote.start_task(None).unwrap_err().code,
            ErrorCode::Refused
        );
        assert_eq!(
            remote.person_wrote("a").unwrap_err().code,
            ErrorCode::Refused
        );
        assert!(remote.windows().is_ok());
        // The mark comes through the pipe, and an engine that says nothing
        // counts as read in part.
        let query = Query {
            text: "Add".into(),
            role: None,
            window: WindowSel::All,
        };
        let found = remote.search(&query, 5).expect("a search");
        assert!(found.in_part);
        assert_eq!(remote.find(&query, 5), Ok(found.hits));
        drop(remote);
        end_host(&pipe, running);
    }

    /// A host that answers every request with what `answer` makes of its
    /// params, until the connection ends. It gives back all that it was asked.
    fn answers(
        pipe: &str,
        answer: impl Fn(&Value) -> Value + Send + 'static,
    ) -> std::thread::JoinHandle<Vec<Value>> {
        let mut listener = pipe::Listener::bind(pipe).expect("a pipe");
        let lock = format!("{pipe}.lock");
        std::thread::spawn(move || {
            let begun = Instant::now();
            let stream = loop {
                if let Some(stream) = listener.accept(100).unwrap() {
                    break stream;
                }
                assert!(begun.elapsed() < Duration::from_secs(10));
            };
            let (reader, mut writer) = stream.split().unwrap();
            let mut asked = Vec::new();
            for line in BufReader::new(reader).lines().map_while(|line| line.ok()) {
                let request: Value = serde_json::from_str(&line).unwrap();
                let result = match request["method"].as_str() {
                    Some("deskhawk/hello") => json!({ "pid": 1, "version": "0.2.1" }),
                    Some("ping") => json!({}),
                    _ => answer(&request["params"]),
                };
                let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                writer.write_all(format!("{reply}\n").as_bytes()).unwrap();
                if request["method"] == METHOD {
                    asked.push(request["params"].clone());
                }
            }
            drop(listener);
            let _ = std::fs::remove_file(lock);
            asked
        })
    }

    /// The door of version 0.2.1: it passes over a field it does not know and
    /// does the steps in front, which is what must not happen.
    fn of_an_older_host(params: &Value) -> Value {
        match params["op"].as_str() {
            Some("act") => ask(&FakeDesktop::new(), params.clone()),
            op => json!({ "err": Error::invalid(format!(
                "unknown op \"{}\"",
                op.unwrap_or("")
            )) }),
        }
    }

    #[test]
    fn an_older_host_is_never_sent_steps_for_the_background() {
        let pipe = pipe_name("old-route");
        let host = answers(&pipe, of_an_older_host);
        let remote = RemoteDesktop::plain_at(&pipe, "a").expect("a client");
        let steps = [
            Step::Invoke {
                target: "e1".into(),
            },
            Step::Wait { ms: 1 },
        ];
        let results = remote.act_routed(&steps, true, Choice::Background);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].effect, Effect::Refused);
        assert_eq!(results[0].error, Some(ErrorCode::Unsupported));
        let said = &results[0].detail;
        assert!(said.contains("0.2.1") && !said.contains('\n'), "{said}");
        assert_eq!(results[1].effect, Effect::Skipped);
        // The same for a page of a text: one line that says what to do.
        let e = remote.read_text("e1", 0).unwrap_err();
        assert_eq!(e.code, ErrorCode::Unsupported);
        assert!(
            e.message.contains("0.2.1") && !e.message.contains('\n'),
            "{e}"
        );
        drop(remote);
        let asked = host.join().unwrap();
        assert!(
            asked.iter().all(|params| params["op"] != "act"),
            "{asked:?}"
        );
    }

    #[test]
    fn a_client_sends_the_three_values_as_three_values() {
        let pipe = pipe_name("three");
        let host = answers(&pipe, |params| ask(&FakeDesktop::new(), params.clone()));
        let remote = RemoteDesktop::plain_at(&pipe, "a").expect("a client");
        let step = [Step::Invoke {
            target: "e1".into(),
        }];
        assert_eq!(remote.act(&step, true)[0].effect, Effect::Confirmed);
        for (choice, code) in [
            (Choice::Unsaid, None),
            (Choice::Front, None),
            (Choice::Background, Some(ErrorCode::NeedsForeground)),
            (Choice::Background, Some(ErrorCode::NeedsForeground)),
        ] {
            assert_eq!(remote.act_routed(&step, true, choice)[0].error, code);
        }
        drop(remote);
        let asked = host.join().unwrap();
        let acts: Vec<&Value> = asked.iter().filter(|p| p["op"] == "act").collect();
        // Without a word for the way the request is the one of ever.
        let plain = json!({ "op": "act", "steps": step, "stop_on_error": true });
        assert_eq!((acts[0], acts[1]), (&plain, &plain));
        assert_eq!(acts[2]["background"], false);
        assert_eq!(
            (&acts[3]["background"], &acts[4]["background"]),
            (&json!(true), &json!(true))
        );
        // The host is asked once for each connection whether it knows the way.
        assert_eq!(asked.iter().filter(|p| p["op"] == "routes").count(), 1);
    }

    #[test]
    fn a_background_call_through_the_pipe_of_a_real_host_runs_no_step() {
        let pipe = pipe_name("quiet");
        let running = start_host(&pipe);
        let remote = RemoteDesktop::plain_at(&pipe, "a").expect("a client");
        let step = [Step::Invoke {
            target: "e1".into(),
        }];
        let results = remote.act_routed(&step, true, Choice::Background);
        assert_eq!(results[0].error, Some(ErrorCode::NeedsForeground));
        assert_eq!(results[0].step, "invoke e1");
        assert_eq!(remote.changes_since(0).1, 0, "no step ran");
        let results = remote.act_routed(&step, true, Choice::Front);
        assert_eq!(results[0].effect, Effect::Confirmed);
        // No page yet, and one line that says so.
        remote
            .see(&WindowSel::Focused, &SeeOptions::default())
            .expect("the window");
        let e = remote.read_text("e3", 0).unwrap_err();
        assert_eq!(e.code, ErrorCode::Unsupported);
        assert!(e.message.contains("on this system"), "{e}");
        assert_eq!(
            remote.read_text("e6", 0).unwrap_err().code,
            ErrorCode::Refused,
            "a password field"
        );
        drop(remote);
        end_host(&pipe, running);
    }
}
