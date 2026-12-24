//! `deskhawk stop`: tell every engine host of this user that can be found to
//! stop, and put the stop on record for the next one.
//!
//! Nothing may hold it up. The record is written first; then the command's
//! own host is told, then all others at once. Each of the two parts has one
//! time limit for everything in it, [`STOP_WAIT`]. A record that got no
//! thread of its own is written last, because a disk that hangs would keep
//! the stop from the hosts.

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};

use crate::cli::show;
use crate::client::{self, Door};
use crate::{help, parse, print, state, Common, Fail};

/// How long a stop waits for its own engine host, and then for all others
/// together. A host takes a stop while its other calls run, so one that is
/// silent for so long is not at work.
const STOP_WAIT: Duration = Duration::from_secs(5);
/// How long a stop that is not on record yet keeps from asking the first
/// host. Writing takes a few milliseconds; on a disk that does not answer, a
/// host that runs is told all the same.
const RECORD_FIRST: Duration = Duration::from_millis(500);

/// Work that a stop has done in a thread of its own, so that nothing can hold
/// the stop up: not a program that never answers, answers without end or
/// does not even take the connection, and not a disk that hangs. A thread
/// that is still at work ends with this program.
struct Aside<T>(Result<mpsc::Receiver<T>, String>);

/// Why there is no result.
enum Missed {
    Late,
    /// It never ran, or broke off.
    NotDone(String),
}

impl<T: Send + 'static> Aside<T> {
    fn begin(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tell, result) = mpsc::channel();
        let thread = std::thread::Builder::new().spawn(move || {
            let _ = tell.send(work());
        });
        Self(match thread {
            Ok(_) => Ok(result),
            Err(e) => Err(format!("no thread could be started for it: {e}")),
        })
    }

    fn result(&self, until: Instant) -> Result<T, Missed> {
        let result = self.0.as_ref().map_err(|e| Missed::NotDone(e.clone()))?;
        let left = until.saturating_duration_since(Instant::now());
        result.recv_timeout(left).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => Missed::Late,
            mpsc::RecvTimeoutError::Disconnected => Missed::NotDone("it broke off".into()),
        })
    }
}

/// Look for `what`, until then.
fn find_in_time<T: Send + 'static>(
    what: &str,
    until: Instant,
    find: impl FnOnce() -> Result<T, Fail> + Send + 'static,
) -> Result<T, Fail> {
    Aside::begin(find).result(until).unwrap_or_else(|missed| {
        Err(Fail::Unreachable(match missed {
            Missed::Late => format!(
                "the look for {what} did not end within {} s",
                STOP_WAIT.as_secs()
            ),
            Missed::NotDone(why) => format!("cannot look for {what}: {why}"),
        }))
    })
}

/// A stop on its way to one place.
struct Told {
    place: String,
    /// `None` when nobody is there.
    answer: Aside<Result<Option<Value>, Fail>>,
}

impl Told {
    fn answer(self, until: Instant) -> Result<Option<Value>, Fail> {
        self.answer.result(until).unwrap_or_else(|missed| {
            Err(Fail::Unreachable(match missed {
                Missed::Late => format!(
                    "the engine host on {} did not answer within {} s",
                    self.place,
                    STOP_WAIT.as_secs()
                ),
                Missed::NotDone(why) => {
                    format!("cannot ask the engine host on {}: {why}", self.place)
                }
            }))
        })
    }
}

/// The record of a stop on its way to the disk.
struct Record {
    /// The state folder; the fake desktop can have none.
    dir: Option<PathBuf>,
    write: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    writing: Aside<Result<(), String>>,
    done: Option<Result<(), String>>,
}

/// Why a stop is not on record.
enum Unrecorded {
    Failed(String),
    /// Writing did not come to an end.
    Unfinished(String),
}

impl Record {
    fn begin(dir: Option<PathBuf>, reason: &str) -> Self {
        let (to, reason) = (dir.clone(), reason.to_string());
        Self::by(dir, move || record_stop(to.as_deref(), &reason))
    }

    fn by(
        dir: Option<PathBuf>,
        write: impl Fn() -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        let write: Arc<dyn Fn() -> Result<(), String> + Send + Sync> = Arc::new(write);
        let again = write.clone();
        Self {
            dir,
            write,
            writing: Aside::begin(move || again()),
            done: None,
        }
    }

    /// Give the writing this long before the first host is asked.
    fn wait(&mut self, until: Instant) {
        self.done = self.writing.result(until).ok();
    }

    /// How it ended, for when all hosts have been asked. A failure is tried
    /// once more: a host that was told in the meantime may have written it,
    /// where this program is not let.
    fn settle(&mut self, until: Instant) -> Result<(), Unrecorded> {
        let done = match self.done.take() {
            Some(done) => Ok(done),
            None => self.writing.result(until),
        };
        match done {
            Ok(Ok(())) => Ok(()),
            Ok(Err(first)) => {
                let write = self.write.clone();
                match Aside::begin(move || write()).result(Instant::now() + RECORD_FIRST) {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(why)) => Err(Unrecorded::Failed(why)),
                    Err(_) => Err(Unrecorded::Failed(first)),
                }
            }
            Err(Missed::Late) => Err(Unrecorded::Unfinished(match &self.dir {
                Some(dir) => format!(
                    "writing it in {} did not end within {} s",
                    dir.display(),
                    STOP_WAIT.as_secs()
                ),
                None => "writing it did not end".to_string(),
            })),
            Err(Missed::NotDone(why)) => self.write_last(until, &why),
        }
    }

    /// Write a record that no thread has written, because of `why`. When there
    /// is still no thread for it, nothing can end a writing that hangs. So
    /// that comes after everything else, and is said before.
    fn write_last(&self, until: Instant, why: &str) -> Result<(), Unrecorded> {
        let write = self.write.clone();
        let last = Aside::begin(move || write());
        if last.0.is_err() {
            crate::warn(&format!(
                "the stop is not on record yet ({why}); writing it now, without a time limit"
            ));
            return (self.write)().map_err(Unrecorded::Failed);
        }
        match last.result(until.max(Instant::now() + RECORD_FIRST)) {
            Ok(done) => done.map_err(Unrecorded::Failed),
            Err(Missed::NotDone(again)) => {
                Err(Unrecorded::Failed(format!("cannot write it: {again}")))
            }
            Err(Missed::Late) => Err(Unrecorded::Unfinished(format!(
                "writing it could begin only after the engine hosts were asked ({why}), and did not end in time"
            ))),
        }
    }
}

/// What a stop has heard so far.
#[derive(Default)]
struct Heard {
    /// The first host that said it is stopped.
    answer: Option<Value>,
    /// That host is the command's own.
    from_own: bool,
    /// The first place that could not be asked, or gave no such answer.
    trouble: Option<Fail>,
}

impl Heard {
    fn take(&mut self, said: Result<Option<Value>, Fail>) {
        match said {
            Ok(Some(answer)) => {
                self.answer.get_or_insert(answer);
            }
            Ok(None) => {}
            Err(fail) => {
                self.trouble.get_or_insert(fail);
            }
        }
    }

    /// The command's own host says whether it holds the stop key. One that
    /// does not hold it leaves open whether another one does. One that does
    /// has stopped already, or there would be no answer. A press then reaches
    /// other hosts on macOS only, where each host listens for the key by
    /// itself. On Windows and X11 one program has it, and a press in a host
    /// that has stopped changes nothing.
    fn stop_key(&self) -> StopKey {
        let told = self
            .answer
            .as_ref()
            .filter(|_| self.from_own)
            .and_then(|a| a["structuredContent"]["capabilities"].as_array());
        if told.is_some_and(|all| all.iter().any(|c| c == "stop_key")) {
            if cfg!(target_os = "macos") {
                StopKey::Active
            } else {
                StopKey::HeldByStopped
            }
        } else {
            StopKey::of_this_session()
        }
    }

    fn nobody(&self) -> bool {
        self.answer.is_none() && self.trouble.is_none()
    }
}

/// Where the other hosts can be, and a failure for each folder that could
/// not be looked at.
type Others = (Vec<String>, Vec<Fail>);

/// What `deskhawk stop` was asked for.
struct Stop {
    client: String,
    reason: String,
    fake: bool,
    json: bool,
}

impl Stop {
    /// Tell the host at `place` to stop, through the door that `reach` opens.
    fn tell(&self, place: String, reach: fn(&str, &str) -> Result<Option<Door>, Fail>) -> Told {
        let (client, reason, to) = (self.client.clone(), self.reason.clone(), place.clone());
        Told {
            place,
            answer: Aside::begin(move || {
                reach(&client, &to)?
                    .map(|mut door| door.stop(&reason))
                    .transpose()
            }),
        }
    }

    /// Put the stop on record, then tell the command's own host, whose place
    /// `own` finds, and then all that `others` finds. No part waits for
    /// another program longer than [`STOP_WAIT`].
    fn carry_out(
        &self,
        mut record: Record,
        own: impl Fn() -> Result<String, Fail> + Clone + Send + 'static,
        others: impl FnOnce(Option<String>) -> Result<Others, Fail> + Send + 'static,
    ) -> Result<i32, Fail> {
        let ask_own = |until| {
            let place = find_in_time("the engine host's socket", until, own.clone())?;
            let said = self.tell(place.clone(), Door::existing_at).answer(until);
            Ok((place, said))
        };
        let mut heard = Heard::default();
        let own_until = Instant::now() + STOP_WAIT;
        // The next host here is to start stopped whatever comes now, and a
        // host that runs reads the default folder by itself.
        record.wait(Instant::now() + RECORD_FIRST);
        let mut known = None;
        match ask_own(own_until) {
            Ok((place, said)) => {
                known = Some(place);
                heard.take(said);
            }
            Err(fail) => heard.take(Err(fail)),
        }
        heard.from_own = heard.answer.is_some();

        let others_until = Instant::now() + STOP_WAIT;
        let find = move || others(known);
        let (places, failed) =
            find_in_time("the sockets of other engine hosts", others_until, find)
                .unwrap_or_else(|fail| (Vec::new(), vec![fail]));
        // All at once: together they take no longer than one.
        let told: Vec<Told> = places
            .into_iter()
            .map(|place| self.tell(place, Door::existing_elsewhere))
            .collect();
        for one in told {
            heard.take(one.answer(others_until));
        }
        failed.into_iter().for_each(|fail| heard.take(Err(fail)));

        let recorded = record.settle(own_until);
        if heard.nobody() && recorded.is_ok() {
            // A host may have come up in between, too late to read the record.
            heard.take(ask_own(others_until).and_then(|(_, said)| said));
            heard.from_own = heard.answer.is_some();
        }
        self.end(heard, record.dir.as_deref(), recorded)
    }

    /// Say what came of it. Exit code 0 is for a stop that is on record in
    /// this command's state folder, when every place could be asked and every
    /// one where something was found answered that its engine is stopped.
    fn end(
        &self,
        heard: Heard,
        dir: Option<&Path>,
        recorded: Result<(), Unrecorded>,
    ) -> Result<i32, Fail> {
        // The fake desktop needs no record when its host has stopped.
        let none_needed = self.fake && dir.is_none() && heard.answer.is_some();
        let notes = self.notes(dir, &recorded, &heard, none_needed);
        notes.iter().for_each(|note| crate::warn(note));
        if let Some(answer) = &heard.answer {
            show(answer, self.json);
        }
        let key = heard.stop_key();
        if let Some(fail) = heard.trouble {
            return Err(self.with_the_stop_key(fail, key));
        }
        match recorded {
            Ok(()) => {}
            Err(_) if none_needed => {}
            Err(Unrecorded::Unfinished(why)) => {
                let fail = Fail::Unreachable(format!("the stop is not on record: {why}"));
                return Err(self.with_the_stop_key(fail, key));
            }
            Err(Unrecorded::Failed(why)) => {
                return Err(Fail::Runtime(match (&heard.answer, dir) {
                    (Some(_), _) => format!(
                        "{} engine host was stopped, but the stop is not on record: {why}",
                        if heard.from_own { "the" } else { "another" }
                    ),
                    (None, Some(_)) => why,
                    (None, None) => format!("no engine host was found, and {why}"),
                }))
            }
        }
        if heard.answer.is_none() {
            print(&if self.json {
                format!(
                    "{}\n",
                    json!({ "state": "stopped", "host_pid": null, "recorded": true })
                )
            } else {
                "no engine host was found; the stop is on record and the next one starts stopped\n"
                    .to_string()
            });
        }
        Ok(0)
    }

    /// What is said about the record: before a failure to ask some place, and
    /// when a host that runs does not read it.
    fn notes(
        &self,
        dir: Option<&Path>,
        recorded: &Result<(), Unrecorded>,
        heard: &Heard,
        none_needed: bool,
    ) -> Vec<String> {
        let mut notes = Vec::new();
        if none_needed {
            return notes;
        }
        let trouble = heard.trouble.is_some();
        match (recorded, dir) {
            (Err(Unrecorded::Failed(why) | Unrecorded::Unfinished(why)), _) if trouble => {
                notes.push(format!("the stop is not on record: {why}"));
            }
            (Ok(()), Some(dir)) => {
                if trouble {
                    notes.push(format!(
                        "the stop is on record in {}; the next engine host starts stopped",
                        dir.display()
                    ));
                }
                // A host reads its own folder only when it starts, and the
                // default one all the time. The stop is not written there as
                // well: a command with a folder of its own is often a test,
                // and must not stop the engine that the person uses.
                if !self.fake && state::default_dir().as_deref() != Some(dir) {
                    notes.push(format!(
                        "an engine host that is running looks for a stop in the default state folder and not in {}, so one that {} may go on",
                        dir.display(),
                        if trouble {
                            "did not answer or was not found"
                        } else {
                            "was not found"
                        }
                    ));
                }
            }
            _ => {}
        }
        notes
    }

    /// The person can still do what the command could not.
    fn with_the_stop_key(&self, fail: Fail, key: StopKey) -> Fail {
        match fail {
            Fail::Unreachable(why) if !self.fake => {
                Fail::Unreachable(format!("{why}\n{}", key.hint()))
            }
            fail => fail,
        }
    }
}

/// What is known about the stop key in this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopKey {
    Active,
    /// A host that has stopped holds it, so a press reaches no other one.
    HeldByStopped,
    /// On Wayland no program can take a key.
    #[cfg_attr(not(all(feature = "engine", target_os = "linux")), allow(dead_code))]
    NoneOnWayland,
    /// Only the engine host knows it, and it did not say.
    Unknown,
}

impl StopKey {
    /// Of a session without the word of a host. The backend decides in the
    /// same way whether to take the key at all.
    fn of_this_session() -> Self {
        #[cfg(all(feature = "engine", target_os = "linux"))]
        {
            use deskhawk_linux::session::{detect_session, SessionKind};

            let var = |name: &str| std::env::var(name).ok();
            let kind = detect_session(
                var("XDG_SESSION_TYPE").as_deref(),
                var("WAYLAND_DISPLAY").as_deref(),
                var("DISPLAY").as_deref(),
            );
            if kind == SessionKind::Wayland {
                return Self::NoneOnWayland;
            }
        }
        Self::Unknown
    }

    /// The last line of a stop that may not have arrived.
    fn hint(self) -> String {
        let key = crate::format::STOP_KEY;
        match self {
            Self::Active => format!(
                "If an agent still acts, the person at the PC can press the stop key: {key}."
            ),
            Self::HeldByStopped => "If an agent still acts, use the stop command again or the stop tool: the stop key belongs to the engine host that has stopped already.".to_string(),
            Self::NoneOnWayland => "If an agent still acts, use the stop command again or the stop tool: there is no stop key on Wayland.".to_string(),
            Self::Unknown => format!(
                "If an agent still acts, the person at the PC can press the stop key, if it is active: {key}."
            ),
        }
    }
}

/// `deskhawk stop [reason]`. It never starts an engine: with no host
/// running nothing is acting, and the stop goes on record for the next one.
///
/// On macOS and Linux it also asks the other places where a host of this
/// user can be (see [`client::other_places`]). A place that fails, or does
/// not answer in time, does not keep the stop from the others; the first
/// failure is what the command ends with.
pub fn run(rest: &[String], mut common: Common) -> Result<i32, Fail> {
    let p = parse("stop", rest, &[], &[], 64, &mut common)?;
    if common.help {
        return help();
    }
    let stop = Stop {
        client: common.client_name()?,
        reason: p.positional.join(" ").trim().to_string(),
        fake: common.fake,
        json: common.json,
    };
    // A mistake in the command is told before anything is written.
    client::chosen_suffix()?;
    let fake = stop.fake;
    stop.carry_out(
        Record::begin(state::dir(fake), &stop.reason),
        move || client::pipe_name(fake),
        move |own| client::other_places(fake, own.as_deref()),
    )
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

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::format::STOP_KEY;
    use crate::pipe;

    const REAL: Stop = Stop {
        client: String::new(),
        reason: String::new(),
        fake: false,
        json: false,
    };

    /// The stop of a test, with an empty folder for its record.
    fn asked(tag: &str, fake: bool) -> (Stop, PathBuf) {
        let dir = std::env::temp_dir().join(format!("deskhawk-stop-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let stop = Stop {
            client: "test".into(),
            reason: "the test".into(),
            fake,
            json: false,
        };
        (stop, dir)
    }

    /// A place of this test's own, and what listens there.
    fn listening(tag: &str) -> (String, pipe::Listener) {
        let place = pipe::name_for(&format!("test-stop-{tag}-{}", std::process::id())).unwrap();
        let listener = pipe::Listener::bind(&place).expect("a free name");
        (place, listener)
    }

    /// Answers one client with `result` and returns what it asked and when.
    fn answering(
        mut listener: pipe::Listener,
        result: Value,
    ) -> std::thread::JoinHandle<Vec<(Value, Instant)>> {
        std::thread::spawn(move || {
            let mut asked = Vec::new();
            let Ok(Some(stream)) = listener.accept(20_000) else {
                return asked;
            };
            let (reader, mut writer) = stream.split().unwrap();
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                let ask: Value = serde_json::from_str(&line).unwrap();
                let reply = json!({ "jsonrpc": "2.0", "id": ask["id"], "result": result });
                asked.push((ask, Instant::now()));
                let _ = writer.write_all(format!("{reply}\n").as_bytes());
            }
            asked
        })
    }

    fn stopped() -> Value {
        json!({
            "content": [{ "type": "text", "text": "stopped" }],
            "structuredContent": { "state": "stopped" },
            "isError": false,
        })
    }

    fn no_others(_: Option<String>) -> Result<Others, Fail> {
        Ok((Vec::new(), Vec::new()))
    }

    /// The text of exit code 3.
    fn unreachable(end: Result<i32, Fail>) -> String {
        match end {
            Err(Fail::Unreachable(why)) => why,
            Ok(code) => panic!("exit code {code}"),
            Err(fail) => panic!("{}", crate::fail_text(&fail)),
        }
    }

    /// On every system: a host that never takes the call, and a look for it
    /// that takes its time. The numbers are the ones on the pages.
    #[test]
    fn a_stop_is_on_record_first_and_ends_within_its_two_time_limits() {
        let (stop, dir) = asked("limits", false);
        let (own, _silent) = listening("own");
        let (other, _silent_too) = listening("other");
        let slowly = Duration::from_secs(2);
        let (place, record) = (own.clone(), dir.join(state::STOP_FILE));
        let (folder, left_out) = (dir.clone(), own.clone());
        let begun = Instant::now();
        let end = stop.carry_out(
            Record::by(Some(dir.clone()), move || {
                // A disk that is not the fastest.
                std::thread::sleep(Duration::from_millis(100));
                record_stop(Some(&folder), "the test")
            }),
            move || {
                assert!(record.exists(), "a host is looked for before the record");
                std::thread::sleep(slowly);
                Ok(place.clone())
            },
            move |own| {
                assert_eq!(own, Some(left_out), "it would be asked twice");
                std::thread::sleep(slowly);
                Ok((vec![other], Vec::new()))
            },
        );
        let took = begun.elapsed();
        let why = unreachable(end);
        let says = format!("the engine host on {own} did not answer within 5 s\n");
        assert!(why.starts_with(&says), "{why}");
        assert!(took >= Duration::from_millis(9_900), "{took:?}");
        assert!(took < Duration::from_millis(11_500), "{took:?}");
        assert_eq!(state::read_stop(&dir).unwrap().reason, "the test");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The look itself can hang in the system.
    #[test]
    fn a_look_that_does_not_end_is_told_and_the_others_are_asked() {
        let (stop, dir) = asked("look", false);
        let (place, listener) = listening("look");
        let host = answering(listener, stopped());
        let end = stop.carry_out(
            Record::begin(Some(dir.clone()), "the test"),
            || {
                std::thread::sleep(Duration::from_secs(30));
                Ok(String::new())
            },
            move |own| {
                assert_eq!(own, None);
                Ok((vec![place], Vec::new()))
            },
        );
        let says = "the look for the engine host's socket did not end within 5 s\n";
        let why = unreachable(end);
        assert!(why.starts_with(says), "{why}");
        assert_eq!(host.join().unwrap().len(), 2);

        // The one for the others: the command's own host has been told.
        let (place, listener) = listening("look-own");
        let host = answering(listener, stopped());
        let end = stop.carry_out(
            Record::begin(Some(dir.clone()), "the test"),
            move || Ok(place.clone()),
            |_| {
                std::thread::sleep(Duration::from_secs(30));
                no_others(None)
            },
        );
        let says = "the look for the sockets of other engine hosts did not end within 5 s\nIf ";
        let why = unreachable(end);
        assert!(why.starts_with(says), "{why}");
        assert_eq!(host.join().unwrap().len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Only a host whose engine has stopped is a success. Anything can
    /// listen at a place and answer.
    #[test]
    fn an_answer_that_does_not_say_stopped_is_no_success() {
        let state = |state: &str| json!({ "structuredContent": { "state": state } });
        let mut failed = stopped();
        failed["isError"] = json!(true);
        let mut odd = stopped();
        odd["isError"] = json!("no");
        let text = json!({ "content": [{ "type": "text", "text": "stopped" }] });
        let wrong = [
            json!({}),
            Value::Null,
            json!([]),
            state("ready"),
            failed,
            odd,
            text,
        ];
        for (n, result) in wrong.into_iter().enumerate() {
            for elsewhere in [false, true] {
                let tag = format!("wrong{n}{elsewhere}");
                let (stop, dir) = asked(&tag, false);
                let (place, listener) = listening(&tag);
                let host = answering(listener, result.clone());
                let nobody = pipe::name_for(&format!("test-stop-no-{}", std::process::id()));
                let own = if elsewhere {
                    nobody.unwrap()
                } else {
                    place.clone()
                };
                let others = if elsewhere {
                    vec![place.clone()]
                } else {
                    Vec::new()
                };
                let end = stop.carry_out(
                    Record::begin(Some(dir.clone()), "the test"),
                    move || Ok(own.clone()),
                    move |_| Ok((others, Vec::new())),
                );
                let why = unreachable(end);
                let says =
                    format!("the program on {place} did not answer that its engine is stopped\n");
                assert!(why.starts_with(&says), "{result}: {why}");
                assert!(state::read_stop(&dir).is_some(), "{result}");
                assert_eq!(host.join().unwrap().len(), 2);
                std::fs::remove_dir_all(&dir).unwrap();
            }
        }
        for (n, right) in [stopped(), state("stopped")].into_iter().enumerate() {
            let tag = format!("right{n}");
            let (stop, dir) = asked(&tag, false);
            let (place, listener) = listening(&tag);
            let host = answering(listener, right);
            let end = stop.carry_out(
                Record::begin(Some(dir.clone()), "the test"),
                move || Ok(place.clone()),
                no_others,
            );
            assert!(matches!(end, Ok(0)));
            let asked = host.join().unwrap();
            assert_eq!(
                asked[1].0["params"],
                json!({ "name": "status", "arguments": { "stop": true, "reason": "the test" } })
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// A disk that hangs, as one in a network can.
    #[test]
    fn a_record_that_is_never_written_keeps_no_host_waiting_and_is_told() {
        let hangs = || {
            std::thread::sleep(Duration::from_secs(30));
            Ok(())
        };
        std::thread::scope(|scope| {
            for with_host in [true, false] {
                scope.spawn(move || {
                    let (stop, dir) = asked(&format!("hangs{with_host}"), false);
                    let (place, listener) = listening(&format!("hangs{with_host}"));
                    let host = with_host.then(|| answering(listener, stopped()));
                    let begun = Instant::now();
                    let end = stop.carry_out(
                        Record::by(Some(dir.clone()), hangs),
                        move || Ok(place.clone()),
                        no_others,
                    );
                    let took = begun.elapsed();
                    let why = unreachable(end);
                    let says = format!(
                        "the stop is not on record: writing it in {} did not end within 5 s\n",
                        dir.display()
                    );
                    assert!(why.starts_with(&says), "{why}");
                    assert!(took < Duration::from_millis(6_500), "{took:?}");
                    if let Some(host) = host {
                        let asked = host.join().unwrap();
                        let after = asked[1].1.duration_since(begun);
                        assert!(after < Duration::from_secs(2), "asked after {after:?}");
                    }
                    std::fs::remove_dir_all(&dir).unwrap();
                });
            }
        });
    }

    /// The same disk when the system had no thread for the writing: no host
    /// waits for the record, which then comes last.
    #[test]
    fn a_record_without_a_thread_keeps_no_host_waiting_and_is_told() {
        for hangs in [true, false] {
            let (stop, dir) = asked(&format!("last{hangs}"), false);
            let (place, listener) = listening(&format!("last{hangs}"));
            let host = answering(listener, stopped());
            let (tell, written) = mpsc::channel();
            let record = Record {
                dir: Some(dir.clone()),
                write: Arc::new(move || {
                    let _ = tell.send(Instant::now());
                    if hangs {
                        std::thread::sleep(Duration::from_secs(30));
                    }
                    Ok(())
                }),
                writing: Aside(Err("no thread could be started for it: none left".into())),
                done: None,
            };
            let begun = Instant::now();
            let end = stop.carry_out(record, move || Ok(place.clone()), no_others);
            let took = begun.elapsed();
            let asked = host.join().unwrap()[1].1;
            let after = asked.duration_since(begun);
            assert!(after < Duration::from_secs(2), "asked after {after:?}");
            assert!(took < Duration::from_millis(6_500), "{took:?}");
            assert!(written.recv().unwrap() > asked, "the record held it up");
            if hangs {
                let why = unreachable(end);
                let says = "the stop is not on record: writing it could begin only after the engine hosts were asked (no thread could be started for it: none left), and did not end in time\n";
                assert!(why.starts_with(says), "{why}");
            } else {
                assert!(matches!(end, Ok(0)));
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// With a host that has stopped, too: the next one would not.
    #[test]
    fn a_record_that_fails_is_tried_again_and_told() {
        for (tag, fails, with_host) in [
            ("once", 1, true),
            ("once-alone", 1, false),
            ("always", 9, true),
            ("always-alone", 9, false),
        ] {
            let (stop, dir) = asked(tag, false);
            let (place, listener) = listening(tag);
            let host = if with_host {
                Some(answering(listener, stopped()))
            } else {
                drop(listener);
                None
            };
            let tries = AtomicUsize::new(0);
            let end = stop.carry_out(
                Record::by(Some(dir.clone()), move || {
                    if tries.fetch_add(1, Ordering::SeqCst) < fails {
                        return Err("the disk is full".into());
                    }
                    Ok(())
                }),
                move || Ok(place.clone()),
                no_others,
            );
            match end {
                Ok(0) => assert_eq!(fails, 1, "{tag}"),
                Err(Fail::Runtime(why)) => {
                    assert_eq!(fails, 9, "{tag}: {why}");
                    let stopped = "the engine host was stopped, but the stop is not on record: ";
                    let before = if with_host { stopped } else { "" };
                    assert_eq!(why, format!("{before}the disk is full"));
                }
                _ => panic!("{tag}"),
            }
            if let Some(host) = host {
                host.join().unwrap();
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// A host that read its folder just before the record was there, and
    /// listens just after it was asked for.
    #[test]
    fn a_host_that_comes_up_meanwhile_is_told() {
        let (stop, dir) = asked("late", false);
        let place = pipe::name_for(&format!("test-stop-late-{}", std::process::id())).unwrap();
        let looks = Arc::new(AtomicUsize::new(0));
        let (tell, hosts) = mpsc::channel();
        let own = {
            let (looks, place) = (looks.clone(), place.clone());
            move || {
                if looks.fetch_add(1, Ordering::SeqCst) == 1 {
                    let listener = pipe::Listener::bind(&place).expect("a free name");
                    tell.send(answering(listener, stopped())).unwrap();
                }
                Ok(place.clone())
            }
        };
        let end = stop.carry_out(Record::begin(Some(dir.clone()), "the test"), own, no_others);
        assert!(matches!(end, Ok(0)));
        assert_eq!(looks.load(Ordering::SeqCst), 2);
        assert_eq!(hosts.recv().unwrap().join().unwrap().len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Somewhere a host may run that nobody could ask.
    #[test]
    fn a_folder_that_could_not_be_looked_at_is_no_success() {
        let (stop, dir) = asked("folder", false);
        let place = pipe::name_for(&format!("test-stop-folder-{}", std::process::id())).unwrap();
        let end = stop.carry_out(
            Record::begin(Some(dir.clone()), "the test"),
            move || Ok(place.clone()),
            |_| Ok((Vec::new(), vec![Fail::Unreachable("no look there".into())])),
        );
        assert!(unreachable(end).starts_with("no look there\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The fake desktop has no folder unless a variable names one.
    #[test]
    fn the_fake_desktop_needs_no_record_when_its_host_has_stopped() {
        let (stop, dir) = asked("fake", true);
        let (place, listener) = listening("fake");
        let host = answering(listener, stopped());
        let own = place.clone();
        let own = move || Ok(own.clone());
        let end = stop.carry_out(Record::begin(None, "the test"), own, no_others);
        assert!(matches!(end, Ok(0)));
        host.join().unwrap();
        let own = move || Ok(place.clone());
        let end = stop.carry_out(Record::begin(None, "the test"), own, no_others);
        let says = "no engine host was found, and there is no state folder to record the stop in";
        assert!(matches!(end, Err(Fail::Runtime(why)) if why == says));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_a_thread_the_cause_is_told_and_the_record_is_written() {
        let told = Told {
            place: "there".into(),
            answer: Aside(Err("no thread could be started for it: none left".into())),
        };
        let says =
            "cannot ask the engine host on there: no thread could be started for it: none left";
        assert!(matches!(told.answer(Instant::now()), Err(Fail::Unreachable(why)) if why == says));

        let (_, dir) = asked("no-thread", false);
        let mut record = Record::begin(Some(dir.clone()), "the test");
        record.wait(Instant::now() + STOP_WAIT);
        std::fs::remove_file(dir.join(state::STOP_FILE)).unwrap();
        record.writing = Aside(Err("none left".into()));
        record.done = None;
        assert!(record.settle(Instant::now()).is_ok());
        assert!(state::read_stop(&dir).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A host that runs reads the default folder all the time and its own
    /// only when it starts. One that was silent must not be taken for one
    /// that will find the stop.
    #[test]
    fn a_record_that_no_running_host_reads_is_told() {
        let mut heard = Heard::default();
        heard.take(Err(Fail::Unreachable("silent".into())));
        let mut answered = Heard::default();
        answered.take(Ok(Some(stopped())));
        let lines = |fake, dir: &Path| {
            let stop = Stop { fake, ..REAL };
            stop.notes(Some(dir), &Ok(()), &heard, false)
        };
        let elsewhere = std::env::temp_dir().join("deskhawk-elsewhere");
        let first = format!(
            "the stop is on record in {}; the next engine host starts stopped",
            elsewhere.display()
        );
        assert_eq!(lines(true, &elsewhere), [first.as_str()]);
        let told = lines(false, &elsewhere);
        assert_eq!(told[0], first);
        let not_read = format!(
            "an engine host that is running looks for a stop in the default state folder and not in {}, so one that ",
            elsewhere.display()
        );
        let both = format!("{not_read}did not answer or was not found may go on");
        assert_eq!(told[1..], [both]);
        // A host with another name can run and was not found, also when the
        // command's own one answered.
        for heard in [&Heard::default(), &answered] {
            let notes = |fake, dir: &Path, recorded| {
                Stop { fake, ..REAL }.notes(Some(dir), &recorded, heard, false)
            };
            let missed = format!("{not_read}was not found may go on");
            assert_eq!(notes(false, &elsewhere, Ok(())), [missed]);
            assert!(notes(true, &elsewhere, Ok(())).is_empty());
            // The command ends with this cause and says it once.
            let failed = Err(Unrecorded::Failed("the disk is full".into()));
            assert!(notes(false, &elsewhere, failed).is_empty());
            if let Some(default) = state::default_dir() {
                assert!(notes(false, &default, Ok(())).is_empty());
            }
        }
        if let Some(default) = state::default_dir() {
            assert_eq!(lines(false, &default).len(), 1);
        }
        let why = || "the disk is full".to_string();
        for not_there in [Unrecorded::Failed(why()), Unrecorded::Unfinished(why())] {
            let told = REAL.notes(Some(&elsewhere), &Err(not_there), &heard, false);
            assert_eq!(told, ["the stop is not on record: the disk is full"]);
        }
    }

    #[test]
    fn a_stop_that_may_not_have_arrived_ends_with_the_stop_key() {
        let fail = || Fail::Unreachable("silent".into());
        let press = "the person at the PC can press the stop key";
        for (key, says) in [
            (StopKey::Active, format!("{press}: {STOP_KEY}.")),
            (
                StopKey::Unknown,
                format!("{press}, if it is active: {STOP_KEY}."),
            ),
        ] {
            assert_eq!(
                crate::fail_text(&REAL.with_the_stop_key(fail(), key)),
                format!("silent\nIf an agent still acts, {says}")
            );
        }
        // The fake desktop has no stop key.
        let fake = Stop { fake: true, ..REAL };
        let said = crate::fail_text(&fake.with_the_stop_key(fail(), StopKey::Active));
        assert_eq!(said, "silent");
    }

    /// A line that names a key which does nothing would cost the person time
    /// when it counts.
    #[test]
    fn no_stop_key_is_named_where_a_press_does_nothing() {
        for (key, why) in [
            (StopKey::NoneOnWayland, "there is no stop key on Wayland"),
            (
                StopKey::HeldByStopped,
                "the stop key belongs to the engine host that has stopped already",
            ),
        ] {
            let fail = Fail::Unreachable("silent".into());
            let said = crate::fail_text(&REAL.with_the_stop_key(fail, key));
            assert_eq!(
                said,
                format!("silent\nIf an agent still acts, use the stop command again or the stop tool: {why}.")
            );
            assert!(!said.contains(STOP_KEY), "{said}");
        }
    }

    /// Only the command's own host is taken at its word, and only for a yes:
    /// when it does not hold the key, another host can. That host has stopped,
    /// so its key helps against another one on macOS only.
    #[test]
    fn a_host_that_holds_the_stop_key_makes_the_hint_certain() {
        let heard = |capabilities: Value, from_own| {
            let mut answer = stopped();
            answer["structuredContent"]["capabilities"] = capabilities;
            Heard {
                answer: Some(answer),
                from_own,
                trouble: None,
            }
        };
        let here = StopKey::of_this_session();
        assert_ne!(here, StopKey::Active);
        let held = if cfg!(target_os = "macos") {
            StopKey::Active
        } else {
            StopKey::HeldByStopped
        };
        assert_eq!(heard(json!(["see", "stop_key"]), true).stop_key(), held);
        assert_eq!(heard(json!(["see", "stop_key"]), false).stop_key(), here);
        assert_eq!(heard(json!(["see"]), true).stop_key(), here);
        assert_eq!(Heard::default().stop_key(), here);
    }

    /// Later failures are often the same one again. The first is the one of
    /// the command's own place when that failed.
    /// Whatever stands in the place of the record, the command does not wait,
    /// writes through no link, and says that the stop is on record. The next
    /// host reads one there.
    #[test]
    fn a_stop_is_on_record_when_no_file_is_in_the_records_place() {
        use crate::record::tests::link_file;
        type Put = fn(&Path, &Path) -> bool;
        let puts: &[(&str, Put)] = &[
            ("a folder", |place, _| std::fs::create_dir(place).is_ok()),
            ("a link to nothing", |place, dir| {
                link_file(place, &dir.join("nothing"))
            }),
            ("a link to a file", |place, dir| {
                link_file(place, &dir.join("mine"))
            }),
            #[cfg(unix)]
            ("a named pipe", |place, _| {
                crate::record::tests::named_pipe(place);
                true
            }),
        ];
        for (n, (what, put)) in puts.iter().enumerate() {
            let (_, dir) = asked(&format!("no-file-{n}"), false);
            std::fs::write(dir.join("mine"), "my own").unwrap();
            let state = dir.join("state");
            std::fs::create_dir(&state).unwrap();
            if put(&state.join(state::STOP_FILE), &dir) {
                let to = state.clone();
                let recorded = Aside::begin(move || record_stop(Some(&to), "the test"));
                let recorded = recorded.result(Instant::now() + STOP_WAIT);
                assert!(matches!(recorded, Ok(Ok(()))), "{what}");
                assert!(state::read_stop(&state).is_some(), "{what}");
                let mine = std::fs::read_to_string(dir.join("mine")).unwrap();
                assert_eq!(mine, "my own", "{what}");
                assert!(!dir.join("nothing").exists(), "{what}");
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Where no record can be written the command says so and names the
    /// folder. A host that starts there is stopped all the same.
    #[test]
    fn a_stop_is_not_on_record_where_no_folder_can_be() {
        let (_, dir) = asked("no-folder", false);
        let file = dir.join("file");
        std::fs::write(&file, "not a folder").unwrap();
        let places = [
            file.clone(),
            file.join("state"),
            #[cfg(windows)]
            crate::record::tests::missing_drive().join("state"),
        ];
        for place in places {
            let why = record_stop(Some(&place), "the test").unwrap_err();
            let shown = place.display().to_string();
            assert!(why.contains(&shown), "{shown}: {why}");
            assert!(state::read_stop(&place).is_some(), "{shown}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stop_ends_with_its_first_failure() {
        let mut heard = Heard::default();
        for why in ["the first", "the second"] {
            heard.take(Err(Fail::Unreachable(why.into())));
        }
        assert!(matches!(heard.trouble, Some(Fail::Unreachable(why)) if why == "the first"));
    }

    /// A folder that is not this user's alone is refused for every command,
    /// and a stop goes on record then. Without the right to give a folder to
    /// another user, and without a look into `/tmp` or `/run/user` that
    /// another program may be using: a folder that others can enter is
    /// refused as one of another user is.
    #[cfg(unix)]
    #[test]
    fn a_stop_that_is_refused_at_the_socket_folder_goes_on_record() {
        use std::os::unix::fs::PermissionsExt;

        let (stop, dir) = asked("refused", false);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let socket = dir.join("main.sock");
        let host = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        host.set_nonblocking(true).unwrap();
        let state = dir.join("state");
        let end = stop.carry_out(
            Record::begin(Some(state.clone()), "the test"),
            move || Ok(socket.to_str().unwrap().to_string()),
            no_others,
        );
        let why = unreachable(end);
        assert!(why.starts_with("cannot reach the engine host ("), "{why}");
        assert!(host.accept().is_err(), "nothing was sent there");
        assert_eq!(state::read_stop(&state).unwrap().reason, "the test");
        // The record and its folder are for this user alone.
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let record = state.join(state::STOP_FILE);
        assert_eq!((mode(&state), mode(&record)), (0o700, 0o600));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
