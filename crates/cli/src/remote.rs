//! The engine's own interface over the host's pipe.
//!
//! A program written against [`Desktop`] becomes a client of the engine host
//! through [`RemoteDesktop`]. Each trait method is one `deskhawk/desktop`
//! request, which [`serve`] answers on the host with the core types as JSON.
//! The replies of `tools/call` are text for a model to read; these are data
//! for a program.

use std::sync::Mutex;

use base64::Engine as _;
use deskhawk_core::{Desktop, Error, Look, Result, Step, WaitUntil, MAX_STEPS, MAX_WAIT_MS};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

use crate::audit::Audit;
use crate::format::plain;
use crate::tools::{self, FIND_MAX_CAP, LOOK_PX_CAP, LOOK_PX_MIN, SEE_MAX_CAP};

/// The request every [`RemoteDesktop`] call makes.
pub const METHOD: &str = "deskhawk/desktop";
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
        "find" => {
            let max: usize = arg(params, "max")?;
            value(&desktop.find(&arg(params, "query")?, max.clamp(1, FIND_MAX_CAP as usize))?)
        }
        "search" => {
            let max: usize = arg(params, "max")?;
            value(&desktop.search(&arg(params, "query")?, max.clamp(1, FIND_MAX_CAP as usize))?)
        }
        "act" => {
            let steps: Vec<Step> = arg(params, "steps")?;
            if steps.len() > MAX_STEPS {
                return Err(Error::invalid(format!(
                    "at most {MAX_STEPS} steps in one call"
                )));
            }
            let results = desktop.act(&steps, arg(params, "stop_on_error")?);
            audit
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .record(&crate::presence::client_now(), &steps, &results);
            value(&results)
        }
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
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    use deskhawk_core::place::Display;
    use deskhawk_core::{
        Change, Desktop, ElementColors, Error, FindHit, Found, LookTarget, MarkedLook, Query,
        Result, RunState, SeeOptions, Snapshot, Status, Step, StepResult, WaitResult, WaitUntil,
        WindowInfo, WindowSel,
    };
    use deskhawk_core::{Effect, ErrorCode, Look};
    use serde::de::DeserializeOwned;
    use serde_json::{json, Value};

    use super::{arg, look_from, METHOD};
    use crate::client::{self, Door};

    /// Connections kept open between calls.
    const IDLE_MAX: usize = 4;

    /// The engine host, seen as a [`Desktop`].
    ///
    /// Calls may come from several threads at once: each takes a connection
    /// of its own, so a long `wait` never holds up an `act`.
    pub struct RemoteDesktop {
        client: String,
        idle: Mutex<Vec<Door>>,
        opened: AtomicU64,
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
            let remote = Self {
                client: client.to_string(),
                idle: Mutex::new(Vec::new()),
                opened: AtomicU64::new(0),
            };
            let door = remote.open()?;
            remote.give_back(door);
            Ok(remote)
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

        fn open(&self) -> Result<Door> {
            let door = Door::open(false, &self.client)
                .map_err(|fail| Error::os(crate::fail_text(&fail)))?;
            self.opened.fetch_add(1, Ordering::SeqCst);
            Ok(door)
        }

        fn idle(&self) -> std::sync::MutexGuard<'_, Vec<Door>> {
            self.idle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        fn give_back(&self, door: Door) {
            let mut idle = self.idle();
            if idle.len() < IDLE_MAX {
                idle.push(door);
            }
        }

        /// A connection that is known to work: a kept one that still
        /// answers, or a new one.
        fn door(&self) -> Result<Door> {
            let kept = self.idle().pop();
            if let Some(mut door) = kept {
                if door.request("ping", Value::Null).is_ok() {
                    return Ok(door);
                }
            }
            self.open()
        }

        fn ask(&self, params: Value) -> Result<Value> {
            let mut door = self.door()?;
            let mut answer = door.request(METHOD, params).map_err(Error::os)?;
            self.give_back(door);
            if let Some(err) = answer.get("err") {
                return Err(serde_json::from_value(err.clone()).unwrap_or_else(|_| {
                    Error::os("the engine host sent an error that could not be read")
                }));
            }
            Ok(answer["ok"].take())
        }

        fn get<T: DeserializeOwned>(&self, params: Value) -> Result<T> {
            let v = self.ask(params)?;
            serde_json::from_value(v)
                .map_err(|e| Error::os(format!("the engine host's answer could not be read: {e}")))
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

        fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
            self.get(json!({ "op": "find", "query": query, "max": max }))
        }

        fn search(&self, query: &Query, max: usize) -> Result<Found> {
            match self.get(json!({ "op": "search", "query": query, "max": max })) {
                // A host of 0.2.1 or older knows `find` only.
                Err(e) if e.code == ErrorCode::Invalid && e.message.contains("unknown op") => {
                    Ok(Found {
                        hits: self.find(query, max)?,
                        unread: Vec::new(),
                    })
                }
                answer => answer,
            }
        }

        fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
            match self.get::<Vec<StepResult>>(
                json!({ "op": "act", "steps": steps, "stop_on_error": stop_on_error }),
            ) {
                Ok(results) if results.len() == steps.len() => results,
                Ok(_) => unanswered(
                    steps,
                    &Error::os("the engine host answered a different number of steps"),
                ),
                Err(e) => unanswered(steps, &e),
            }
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
                window: None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeDesktop, NOTES_ID};
    use deskhawk_core::{
        Effect, ErrorCode, Found, LookTarget, Query, SeeOptions, Snapshot, StepResult, WaitResult,
        WindowSel,
    };

    fn ask(desktop: &FakeDesktop, params: Value) -> Value {
        let audit = Mutex::new(Audit::off());
        serve(desktop, &audit, &params, &|| false)
    }

    #[test]
    fn a_search_names_the_window_that_did_not_answer() {
        let desktop = FakeDesktop::new();
        desktop.silence(NOTES_ID, true);
        let query = Query {
            text: "save".into(),
            role: None,
            window: WindowSel::All,
        };
        let v = ask(
            &desktop,
            json!({ "op": "search", "query": query, "max": 10 }),
        );
        let found: Found = serde_json::from_value(v["ok"].clone()).expect("what was found");
        assert_eq!(found.unread.len(), 1);
        assert_eq!(found.unread[0].window.id, NOTES_ID);
        assert_eq!(found.unread[0].why.code, deskhawk_core::ErrorCode::Timeout);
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

    /// The answer still has what was typed and set, and the log its length.
    #[test]
    fn typed_and_set_text_is_in_the_answer_and_not_on_the_disk() {
        use crate::audit::tests::{lines_without_the_text, TYPED};
        let set = |target: &str| Step::Set {
            target: target.into(),
            text: TYPED.into(),
        };
        let typed = |into: Option<&str>| Step::Type {
            text: TYPED.into(),
            into: into.map(String::from),
        };
        let steps = [
            set("e3"),
            typed(Some("e3")),
            typed(None),
            set("e404"),
            typed(Some("e3")),
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("deskhawk-unit-remote-typed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let audit = Mutex::new(Audit::at(dir.join("audit")));
        let desktop = FakeDesktop::new();
        let params = json!({ "op": "act", "steps": steps, "stop_on_error": false });
        let v =
            crate::presence::acting_as("a program", || serve(&desktop, &audit, &params, &|| false));
        let results: Vec<StepResult> = serde_json::from_value(v["ok"].clone()).unwrap();
        let shown: Vec<&str> = results.iter().map(|r| r.step.as_str()).collect();
        let quoted = format!("\"{TYPED}\"");
        assert_eq!(
            shown,
            [
                format!("set e3 {quoted}"),
                format!("type {quoted} into e3"),
                format!("type {quoted}"),
                // No such control, so nobody can tell whether it is for a
                // password.
                "set e404 <23 chars>".to_string(),
                format!("type {quoted} into e3"),
            ]
        );
        let lines = lines_without_the_text(&dir);
        let logged: Vec<&Value> = lines.iter().map(|l| &l["step"]).collect();
        assert_eq!(
            logged,
            [
                "set e3 <23 chars>",
                "type <23 chars> into e3",
                "type <23 chars>",
                "set e404 <23 chars>",
                "type <23 chars> into e3",
            ]
        );
        for (n, (line, r)) in lines.iter().zip(&results).enumerate() {
            assert_eq!(line["i"], n);
            assert_eq!(line["client"], "a program");
            assert!(line["t"].is_string() && line["ms"].is_number(), "{line}");
            assert_eq!(line["effect"], crate::format::effect_word(r.effect));
            assert_eq!(line["route"], r.route);
            assert_eq!(line["error"], json!(r.error.map(crate::format::code_word)));
        }
        assert_eq!(lines[0]["effect"], "confirmed");
        assert_eq!(lines[3]["error"], "stale_ref");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The id of the window is for the log: the answer has no field for it.
    #[test]
    fn the_window_of_a_step_is_in_the_log_and_not_in_the_answer() {
        use crate::audit::tests::files_under;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!(
                "deskhawk-unit-remote-window-{}",
                std::process::id()
            ));
        let _ = std::fs::remove_dir_all(&dir);
        let audit = Mutex::new(Audit::at(dir.join("audit")));
        let desktop = FakeDesktop::new();
        let steps = [Step::Focus {
            window: WindowSel::Title("Fake".into()),
        }];
        let id = desktop.act(&steps, true)[0].window.expect("a window");
        let params = json!({ "op": "act", "steps": steps, "stop_on_error": false });
        let v = serve(&desktop, &audit, &params, &|| false);
        assert!(
            v["ok"][0].is_object() && v["ok"][0].get("window").is_none(),
            "{v}"
        );
        let text = files_under(&dir).remove(0).1;
        let line: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(line["window"], crate::format::hex_id(id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same for what a step waits for, and for the keys that can be part
    /// of a text.
    #[test]
    fn waited_for_text_and_single_keys_are_in_the_answer_and_not_on_the_disk() {
        use crate::audit::tests::{lines_without_the_text, waits_and_keys, LikeAnEngine, TYPED};
        let table = waits_and_keys();
        let steps = json!(table.iter().map(|(step, ..)| step).collect::<Vec<_>>());
        let steps = crate::steps::steps(Some(&steps)).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("deskhawk-unit-remote-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let audit = Mutex::new(Audit::at(dir.join("audit")));
        let desktop = LikeAnEngine(FakeDesktop::new());
        let params = json!({ "op": "act", "steps": steps, "stop_on_error": false });
        let v = serve(&desktop, &audit, &params, &|| false);
        let results: Vec<StepResult> = serde_json::from_value(v["ok"].clone()).unwrap();
        let lines = lines_without_the_text(&dir);
        assert_eq!((lines.len(), results.len()), (table.len(), table.len()));
        for (n, (_, echo, logged)) in table.iter().enumerate() {
            assert_eq!(results[n].step, echo.replace("TYPED", TYPED));
            assert_eq!(lines[n]["step"], *logged);
            assert_eq!(lines[n]["route"], results[n].route);
            let effect = crate::format::effect_word(results[n].effect);
            assert_eq!(lines[n]["effect"], effect);
        }
        let _ = std::fs::remove_dir_all(&dir);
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
}
