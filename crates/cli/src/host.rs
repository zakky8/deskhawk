//! `deskhawk serve`: the engine host. One per desktop session.
//!
//! It starts the engine once and listens on the per-user named pipe. Every
//! door (a command-line call, or the proxy that `deskhawk mcp` is) is a client of it, so the stop key stops everything at once
//! and refs and the timeline outlive a single command. Each connection runs
//! the conversation of `server.rs`.
//!
//! A stop is written to the state folder, and the host does not end while
//! it is stopped and the stop is not on record. A host with a real engine
//! also writes the person's stop key to the default state folder and obeys
//! a stop recorded there, so the person's stop reaches every engine. That
//! holds for a press in a host that is stopped already too. On
//! Windows it also obeys, and never writes, what an older version left in the
//! folder that it used (see [`state::old_dir`]).
//!
//! Every connection reaches the engine through the app limit (see
//! [`crate::limit`]), which is kept in the same folders. The host itself asks
//! the person before the limit becomes wider, and before the clipboard is
//! read (see [`crate::clipboard`]).

use std::collections::HashMap;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant, SystemTime};

use deskhawk_core::{Desktop, Error, RunState, MAX_HOLD_MS};
use serde_json::{json, Value};

use crate::audit::Audit;
use crate::confirm::TimedAsk;
use crate::limit::{self, LimitStore, Limited};
use crate::pipe::{BindError, Listener};
use crate::question::Answer;
use crate::server::{self, Caller, HostLink};
use crate::tools::{CursorSlot, Session};
use crate::{apps, clipboard, confirm, format, presence, state};

/// The host exits after this long with no connection and no call.
pub const DEFAULT_IDLE_EXIT_S: u64 = 600;
/// Environment variable that replaces the default above; `--idle-exit-s`
/// replaces both. Tests set it so a host they lose track of soon exits.
pub const IDLE_VAR: &str = "DESKHAWK_IDLE_EXIT_S";
/// How often the accept loop looks at the clock, and at least how often the
/// engine is asked whether it was stopped.
const TICK_MS: u32 = 250;
/// A host that was told to shut down waits this long for calls in flight.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(50);
/// Then the longest `hold`, and some more, for a key or a button that is
/// still down. It is enough too for clipboard content that is not back yet.
const LAST_INPUT_GRACE: Duration = Duration::from_millis(MAX_HOLD_MS + 2_000);
/// The reason the guard of every engine gives for a stop made with the stop
/// key. A caller can give any reason, this one too, so a stop counts as the
/// person's only when no stop call was running when it was first seen.
const STOP_KEY_REASON: &str = "stop key";
/// Exit code of a host that refuses to run elevated.
const ELEVATED_EXIT: i32 = 3;

/// Asks the person at the PC a Yes/No question: the box's title, then its
/// text. True for Yes only, and an error when no box could be shown.
type Asker = Box<dyn Fn(&str, &str) -> Answer + Send + Sync>;

/// The same with a box that closes by itself after the time given. That is a
/// No.
type TimedAsker = Box<dyn Fn(&str, &str, Duration) -> Answer + Send + Sync>;

/// Why a host without a way to ask did not ask.
const NOBODY: &str = "this engine host has nobody to ask";

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What every connection shares.
struct Host {
    desktop: Arc<dyn Desktop>,
    /// The cursor of each client name; it outlives the connections.
    cursors: Mutex<HashMap<String, CursorSlot>>,
    connections: AtomicUsize,
    in_flight: AtomicUsize,
    last_activity: Mutex<Instant>,
    shutdown: AtomicBool,
    state_dir: Option<PathBuf>,
    /// The default state folder, for a host with a real engine; `None` with
    /// the fake desktop.
    default_dir: Option<PathBuf>,
    /// The default state folder of older versions, for a host with a real
    /// engine, when it is neither of the two above. It is only read.
    old_dir: Option<PathBuf>,
    /// The stop is written in the state folder, or was read from there.
    stop_recorded: AtomicBool,
    /// Why the stop is not on record, while it is not.
    record_problem: Mutex<Option<String>>,
    /// Whether the stop is the person's (made with the stop key), settled
    /// when the host first sees the engine stopped.
    persons_stop: Mutex<Option<bool>>,
    /// The presses of the stop key that the host knows of.
    presses_seen: AtomicU64,
    /// The person's stop is written in the default state folder, or need not
    /// be (it came from a record).
    default_recorded: AtomicBool,
    /// The last error writing to the default state folder, said once.
    default_problem: Mutex<Option<String>>,
    /// Calls that ask the engine to stop, running now.
    stop_calls: AtomicUsize,
    /// The app limit, kept in the same folders as the stop.
    limits: Arc<LimitStore>,
    /// Asks the person at the PC a Yes/No question. Without one, nobody is
    /// asked.
    ask: Asker,
    /// One change of the limit at a time, question included.
    limit_lock: Mutex<()>,
    audit: Option<Arc<Mutex<Audit>>>,
    /// Asks the person before the clipboard is read, and before a risky press.
    /// Without one, nobody is asked.
    ask_within: TimedAsk,
}

impl Host {
    fn new(
        desktop: Arc<dyn Desktop>,
        state_dir: Option<PathBuf>,
        default_dir: Option<PathBuf>,
        old_dir: Option<PathBuf>,
    ) -> Self {
        let old_dir = old_dir
            .filter(|old| state_dir.as_ref() != Some(old) && default_dir.as_ref() != Some(old));
        let limits = LimitStore::new(state_dir.clone(), default_dir.clone());
        let limits = Arc::new(limits.with_old(old_dir.clone()));
        Self {
            limits,
            ask: Box::new(|_, _| Err(NOBODY.into())),
            limit_lock: Mutex::new(()),
            audit: None,
            desktop,
            cursors: Mutex::new(HashMap::new()),
            connections: AtomicUsize::new(0),
            in_flight: AtomicUsize::new(0),
            last_activity: Mutex::new(Instant::now()),
            shutdown: AtomicBool::new(false),
            state_dir,
            default_dir,
            old_dir,
            stop_recorded: AtomicBool::new(false),
            record_problem: Mutex::new(None),
            persons_stop: Mutex::new(None),
            presses_seen: AtomicU64::new(0),
            default_recorded: AtomicBool::new(false),
            default_problem: Mutex::new(None),
            stop_calls: AtomicUsize::new(0),
            ask_within: Arc::new(|_, _, _| Err(NOBODY.into())),
        }
    }

    /// Ask the person with `ask` before the limit becomes wider.
    fn with_asker(mut self, ask: Asker) -> Self {
        self.ask = ask;
        self
    }

    /// Ask the person with `ask` before the clipboard is read, and before a
    /// risky press.
    fn with_timed_asker(mut self, ask: TimedAsker) -> Self {
        self.ask_within = Arc::from(ask);
        self.limits
            .confirm
            .ask_with(self.ask_within.clone(), clipboard::Waits::default());
        self
    }

    /// Write every change of the limit, every question, and every limit
    /// record written back, to this log.
    fn with_audit(mut self, audit: Arc<Mutex<Audit>>) -> Self {
        self.limits.log_to(audit.clone());
        self.audit = Some(audit);
        self
    }

    /// Obey the stops on record, before anyone connects: the host's own
    /// record, then those in the folders that every host shares.
    fn obey_records(&self) {
        if let Some(record) = self.state_dir.as_deref().and_then(state::read_stop) {
            // An old stop: it is on record and is not passed on again.
            self.stop_recorded.store(true, Ordering::SeqCst);
            self.default_recorded.store(true, Ordering::SeqCst);
            self.desktop.stop(&record.reason);
        }
        self.obey_shared_records();
    }

    /// A stop recorded in the default state folder, or left in the old one,
    /// stops this engine too. Asked at start and on every tick. Only a host
    /// with a real engine has such folders to read.
    fn obey_shared_records(&self) {
        let default = self.default_dir.as_deref().and_then(state::read_stop);
        let in_default = default.is_some();
        let old = || self.old_dir.as_deref().and_then(state::read_stop);
        let Some(record) = default.or_else(old) else {
            return;
        };
        if self.desktop.status().state != RunState::Stopped {
            if in_default {
                // Nothing to write there. The person's stop in the old folder
                // is passed on, because not every host may see that one.
                self.default_recorded.store(true, Ordering::SeqCst);
            }
            self.desktop.stop(&record.reason);
        }
    }

    /// Write the `stopped` file once the engine is stopped, whoever stopped
    /// it: a tool call, the stop key, or a record. Asked on every tick and
    /// after every call, so a write that failed is tried again.
    fn record_stop(&self) {
        let status = self.desktop.status();
        if status.state != RunState::Stopped {
            return;
        }
        let reason = status.reason.unwrap_or_else(|| "stopped".to_string());
        let presses = self.desktop.stop_key_presses();
        // Another thread can have seen a later press already.
        if self.presses_seen.fetch_max(presses, Ordering::SeqCst) < presses {
            self.person_stopped();
        }
        let persons = *locked(&self.persons_stop).get_or_insert_with(|| {
            reason == STOP_KEY_REASON && self.stop_calls.load(Ordering::SeqCst) == 0
        });
        if !self.stop_recorded.load(Ordering::SeqCst) {
            let outcome = match &self.state_dir {
                None => Err(
                    "there is no state folder to record it in; set DESKHAWK_STATE_DIR".to_string(),
                ),
                Some(dir) => state::write_stop(dir, &reason, SystemTime::now())
                    .map_err(|e| format!("cannot write it in {}: {e}", dir.display())),
            };
            let mut problem = locked(&self.record_problem);
            match outcome {
                Ok(()) => {
                    self.stop_recorded.store(true, Ordering::SeqCst);
                    *problem = None;
                }
                Err(why) => {
                    if problem.as_deref() != Some(why.as_str()) {
                        crate::warn(&format!("the stop is not on record: {why}"));
                    }
                    *problem = Some(why);
                }
            }
        }
        if persons && !self.default_recorded.load(Ordering::SeqCst) {
            match self.default_dir.as_deref() {
                None => self.default_recorded.store(true, Ordering::SeqCst),
                // Something else can have stopped this engine first.
                Some(dir) => match state::write_stop(dir, STOP_KEY_REASON, SystemTime::now()) {
                    Ok(()) => self.default_recorded.store(true, Ordering::SeqCst),
                    Err(e) => {
                        let why = format!("cannot record the stop key in {}: {e}", dir.display());
                        let mut said = locked(&self.default_problem);
                        if said.as_deref() != Some(why.as_str()) {
                            crate::warn(&why);
                        }
                        *said = Some(why);
                    }
                },
            }
        }
    }

    /// The person stops every engine, whatever had stopped this one before:
    /// that goes to the default state folder, also when an earlier stop is or
    /// was on record there.
    fn person_stopped(&self) {
        *locked(&self.persons_stop) = Some(true);
        self.default_recorded.store(false, Ordering::SeqCst);
    }

    /// Why the stop is not on record, while the engine is stopped and it is
    /// not; `None` otherwise.
    fn unrecorded_stop(&self) -> Option<String> {
        if self.stop_recorded.load(Ordering::SeqCst)
            || self.desktop.status().state != RunState::Stopped
        {
            return None;
        }
        Some(
            locked(&self.record_problem)
                .clone()
                .unwrap_or_else(|| "it has not been written yet".to_string()),
        )
    }

    /// The host may take its idle exit: never while a stop is not on record,
    /// since a new host would start without it, and never while what the
    /// person copied would leave the clipboard with it.
    fn may_idle_exit(&self) -> bool {
        self.unrecorded_stop().is_none() && !self.desktop.keeps_clipboard()
    }

    /// The person chose Stop in the tray icon's menu: a stop like the one of
    /// the stop key, on record in the same places.
    fn stop_from_menu(&self) {
        self.desktop.stop(STOP_KEY_REASON);
        self.person_stopped();
        self.record_stop();
    }

    fn touch(&self) {
        *locked(&self.last_activity) = Instant::now();
    }

    fn busy(&self) -> bool {
        self.connections.load(Ordering::SeqCst) > 0 || self.in_flight.load(Ordering::SeqCst) > 0
    }
}

impl HostLink for Host {
    fn hello(&self, client: &str) -> (CursorSlot, Value) {
        let slot = locked(&self.cursors)
            .entry(client.to_string())
            .or_default()
            .clone();
        let status = self.desktop.status();
        let info = json!({
            "pid": std::process::id(),
            "version": env!("CARGO_PKG_VERSION"),
            "state": format::state_word(status.state),
            "client": client,
        });
        (slot, info)
    }

    fn shutdown(&self) -> Result<(), String> {
        // One more try before refusing.
        self.record_stop();
        if let Some(why) = self.unrecorded_stop() {
            return Err(format!(
                "the engine is stopped and the stop could not be recorded ({why}); the engine host stays up so the stop holds"
            ));
        }
        self.shutdown.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop_requested(&self) {
        self.stop_calls.fetch_add(1, Ordering::SeqCst);
    }

    fn stop_request_done(&self) {
        // Settle whose stop it is while the call still counts as running.
        self.record_stop();
        self.stop_calls.fetch_sub(1, Ordering::SeqCst);
    }

    fn status_notes(&self) -> Vec<String> {
        // The call that asks may itself be the stop. It is recorded once more
        // when it has run, but the reply is made now.
        self.record_stop();
        let mut notes = Vec::new();
        if let Some(why) = self.unrecorded_stop() {
            notes.push(format!(
                "warning: the stop is not on record ({why}); the engine host stays up so the stop holds"
            ));
        }
        if let Some(old) = &self.old_dir {
            if state::read_stop(old).is_some() {
                notes.push(format!(
                    "a stop from an older version is on record in {}; it holds until the person resumes",
                    state::real_path(old)
                ));
            }
        }
        if let Some(old) = self.limits.old_record() {
            notes.push(format!(
                "a limit is on record in the folder that older versions used, {}; it holds too, until the person allows more",
                state::real_path(old)
            ));
        }
        notes
    }

    fn call_begun(&self) {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
    }

    fn call_handled(&self) {
        self.record_stop();
    }

    fn call_ended(&self) {
        self.touch();
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
    }

    fn limit(&self, params: &Value, caller: Caller<'_>) -> Value {
        // A change waits for one in progress, whose question may be open; a
        // request that only reads the limit does not.
        let changes = ["off", "windows", "apps"]
            .iter()
            .any(|key| params.get(*key).is_some_and(|v| !v.is_null()));
        let _one_at_a_time = changes.then(|| locked(&self.limit_lock));
        // The question of the one before may have been open for long, and
        // nobody is asked for a caller that has left meanwhile.
        if changes && (caller.gone)() {
            return Value::Null;
        }
        // The engine itself: a selector may pick a window outside the limit,
        // and only the person's Yes lets its app in.
        limit::answer_unless_gone(
            &self.limits,
            self.desktop.as_ref(),
            params,
            &*self.ask,
            &clipboard::Waits::default(),
            self.audit.as_deref(),
            caller,
        )
    }

    fn confirm(&self, params: &Value, caller: Caller<'_>) -> Value {
        // As for the limit: a change waits for one in progress.
        let changes = params.get("on").is_some_and(|v| !v.is_null());
        let _one_at_a_time = changes.then(|| locked(&self.limit_lock));
        if changes && (caller.gone)() {
            return Value::Null;
        }
        confirm::answer(
            &self.limits,
            self.desktop.as_ref(),
            params,
            &*self.ask,
            &clipboard::Waits::default(),
            self.audit.as_deref(),
            caller,
        )
    }

    fn apps(&self, params: &Value) -> Value {
        // Through the limit, like every connection.
        let limited = Limited::new(self.desktop.clone(), self.limits.clone(), false);
        apps::answer(&limited, params)
    }

    fn clipboard(&self, gone: &dyn Fn() -> bool) -> Value {
        // One question at a time. This one does not wait: another can stay
        // open for as long as the person likes.
        let _one_at_a_time = match self.limit_lock.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                return clipboard::failed(&Error::refused(
                    "another question is open at the PC, or the app limit is being changed; ask again later",
                ))
            }
        };
        // The engine itself: no limit lets the clipboard through, only the
        // person's Yes to this one reading.
        clipboard::answer(
            &self.limits,
            self.desktop.as_ref(),
            &*self.ask_within,
            &clipboard::Waits::default(),
            self.audit.as_deref(),
            gone,
        )
    }
}

/// Counts a connection for as long as it lives, also when its thread panics.
struct Connected(Arc<Host>);

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.touch();
        self.0.connections.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The threads of this program end with it, wherever they are. So however
/// [`run`] ends, no step may have a key or a button down by then.
struct InputEnds(Arc<dyn Desktop>);

impl Drop for InputEnds {
    fn drop(&mut self) {
        self.0.end_input(LAST_INPUT_GRACE);
    }
}

pub struct Options {
    /// Full pipe name.
    pub pipe: String,
    /// Seconds without a connection or a call before the host exits; 0 never.
    pub idle_exit_s: u64,
    pub state_dir: Option<PathBuf>,
    /// The folder that every host with a real engine shares (see
    /// [`state::default_dir`]).
    pub default_dir: Option<PathBuf>,
    /// The folder that older versions used for it (see [`state::old_dir`]).
    pub old_dir: Option<PathBuf>,
    pub audit: Audit,
    /// The host serves the fake desktop, which reaches nothing on this
    /// machine, so it may also run elevated.
    pub fake: bool,
    /// How the host shows the person what agents do.
    pub presence: presence::Settings,
    /// Makes the screen that is shown on; none for the fake desktop.
    pub screen: Option<presence::Starter>,
}

/// Work from the system folder, which only an administrator can write to.
///
/// A door starts the host in the folder of its own caller, and that can be
/// any, a downloaded project for example. The Windows shell looks in the
/// folder a program works from first when `open` gives it a bare name, so a
/// file there would start in place of the program that was meant. The folders
/// in [`Options`] are whole before this is called.
///
/// On macOS an app is looked for in the Applications folders only. On Linux
/// a bare name is taken for a file, which opens with its default app. A host
/// there stays where it is.
pub fn leave_callers_folder() -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

        let mut path = [0_u16; 260];
        // SAFETY: the buffer is valid for the whole call.
        let length = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
        let system = path.get(..length).filter(|path| !path.is_empty());
        let system = system.ok_or_else(std::io::Error::last_os_error)?;
        std::env::set_current_dir(std::ffi::OsString::from_wide(system))?;
    }
    Ok(())
}

/// Why the host does not start, given whether it would run elevated.
fn elevation_refusal(elevated: std::io::Result<bool>) -> Option<String> {
    match elevated {
        Ok(false) => None,
        Ok(true) => Some(crate::pipe::ELEVATED.to_string()),
        Err(e) => Some(format!(
            "cannot tell whether the engine host would run elevated: {e}"
        )),
    }
}

/// Run the host until it is idle for too long or is told to shut down.
/// `start_engine` is called once, after the pipe name is taken, so a second
/// `serve` never starts a second engine. Returns the process exit code.
pub fn run(
    options: Options,
    start_engine: impl FnOnce() -> Result<Arc<dyn Desktop>, String>,
) -> i32 {
    let refusal = if options.fake {
        None
    } else {
        elevation_refusal(crate::pipe::runs_elevated())
    };
    if let Some(why) = refusal {
        crate::warn(&why);
        return ELEVATED_EXIT;
    }
    let mut listener = match Listener::bind(&options.pipe) {
        Ok(listener) => listener,
        Err(BindError::Taken) => {
            crate::warn("already running");
            return 0;
        }
        Err(BindError::Os(e)) => {
            crate::warn(&format!("cannot open the engine host's pipe: {e}"));
            return 1;
        }
    };
    let epoch = Instant::now();
    let desktop = match start_engine() {
        Ok(desktop) => desktop,
        Err(why) => {
            crate::warn(&why);
            return 1;
        }
    };
    // Declared before the end of input, so that it is dropped after it: what a
    // step still presses shows for as long as it does.
    let (report, presence);
    let _input_ends = InputEnds(desktop.clone());
    let first = desktop.status();
    // Only a real engine shares the person's stop through the default folder.
    let real = first.platform != "fake";
    let default_dir = options.default_dir.filter(|_| real);
    let old_dir = options.old_dir.filter(|_| real);
    let audit = Arc::new(Mutex::new(options.audit));
    let fake = options.fake;
    let host = Arc::new(
        Host::new(desktop.clone(), options.state_dir, default_dir, old_dir)
            .with_audit(audit.clone())
            .with_asker(Box::new(move |title, question| {
                crate::cli::ask_person(fake, title, question)
            }))
            .with_timed_asker(Box::new(move |title, question, wait| {
                crate::cli::ask_person_within(fake, title, question, wait)
            })),
    );
    // A stop on record has the engine give the stop key up, and that is done
    // before anyone is answered.
    host.obey_records();
    if let Some(note) = format::stop_key_note(&desktop.status(), crate::on_wayland()) {
        crate::warn(note);
    }
    // Every connection reaches the engine through the limit. Points are
    // checked with the system's own hit test, except on the fake desktop.
    let limited = Arc::new(Limited::new(
        desktop.clone(),
        host.limits.clone(),
        first.platform != "fake",
    ));
    let pid = std::process::id();
    let (chosen, menu) = mpsc::channel();
    let limits = host.limits.clone();
    (report, presence) = presence::start(
        &options.presence,
        options.screen,
        desktop.clone(),
        Box::new(move || presence::limit_note(&limits.allowed())),
        chosen,
        drawing_stopped(audit.clone()),
    );
    if let Some(presence) = &presence {
        limited.tell(presence.watcher());
        let host = host.clone();
        let spawned = std::thread::Builder::new()
            .name("deskhawk-menu".into())
            .spawn(move || {
                while menu.recv().is_ok() {
                    host.stop_from_menu();
                }
            });
        if spawned.is_err() {
            crate::warn("cannot start a thread for the tray icon: its Stop does nothing");
        }
    }
    locked(&audit).note(json!({
        "host": "start",
        "pid": pid,
        "version": env!("CARGO_PKG_VERSION"),
        "presence": report.word,
    }));
    let idle = Duration::from_secs(options.idle_exit_s);
    let mut failures = 0_u32;
    let mut shutdown_since: Option<Instant> = None;

    loop {
        // At most every tick: has the stop key been pressed here, or has a
        // stop been recorded for every engine?
        host.obey_shared_records();
        host.record_stop();
        if let Some(presence) = &presence {
            presence.follow(&desktop.status());
        }
        if host.shutdown.load(Ordering::SeqCst) {
            let since = *shutdown_since.get_or_insert_with(Instant::now);
            if host.in_flight.load(Ordering::SeqCst) == 0 || since.elapsed() > SHUTDOWN_GRACE {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        if options.idle_exit_s > 0
            && !host.busy()
            && locked(&host.last_activity).elapsed() >= idle
            && host.may_idle_exit()
        {
            break;
        }
        let stream = match listener.accept(TICK_MS) {
            Ok(Some(stream)) => stream,
            Ok(None) => continue,
            Err(e) => {
                failures += 1;
                if failures > 20 {
                    crate::warn(&format!("the engine host's pipe keeps failing: {e}"));
                    return 1;
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        failures = 0;
        let Ok((reader, writer)) = stream.split() else {
            continue;
        };
        host.connections.fetch_add(1, Ordering::SeqCst);
        let connected = Connected(host.clone());
        let session = Session::shared(limited.clone(), audit.clone(), epoch, Some(pid))
            .with_limit(limited.clone())
            .with_presence(report.clone())
            .with_state_dir(host.state_dir.clone());
        let link: Arc<dyn HostLink> = host.clone();
        let spawned = std::thread::Builder::new()
            .name("deskhawk-connection".into())
            .spawn(move || {
                let _connected = connected;
                // Text only, until the connection asks for more.
                server::serve_on(session, BufReader::new(reader), writer, Some(link), false);
            });
        if spawned.is_err() {
            // The closure, and with it the count, was dropped unrun.
            crate::warn("cannot start a thread for a connection");
        }
    }
    // Free the name first, so a new host can take it while this one ends.
    drop(listener);
    host.record_stop();
    0
}

/// Say on the diagnostics and in the audit log that presence has stopped
/// drawing. Presence calls it once at most.
fn drawing_stopped(audit: Arc<Mutex<Audit>>) -> Box<dyn Fn() + Send + Sync> {
    Box::new(move || {
        crate::warn(&format!("presence: {}", presence::DRAWING_STOPPED));
        locked(&audit).note(json!({
            "host": "presence_stopped",
            "pid": std::process::id(),
        }));
    })
}

#[cfg(all(test, feature = "mcp"))]
#[path = "host_mcp_tests.rs"]
mod mcp_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDesktop;
    use deskhawk_core::MAX_GIVE_BACK_MS;
    use std::fs;
    use std::path::Path;

    /// A folder of this test's own under `target`; it never names the
    /// person's own folders.
    pub(super) fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("tmp")
            .join(format!("deskhawk-unit-host-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// A host on the fake desktop, as a host with a real engine would be
    /// when `default` is given.
    fn new_host(own: Option<&Path>, default: Option<&Path>) -> (Host, Arc<FakeDesktop>) {
        host_with_old(own, default, None)
    }

    /// The same with a folder of an older version.
    fn host_with_old(
        own: Option<&Path>,
        default: Option<&Path>,
        old: Option<&Path>,
    ) -> (Host, Arc<FakeDesktop>) {
        let desktop = Arc::new(FakeDesktop::new());
        let [own, default, old] = [own, default, old].map(|dir| dir.map(Path::to_path_buf));
        (Host::new(desktop.clone(), own, default, old), desktop)
    }

    fn reason(desktop: &FakeDesktop) -> Option<String> {
        desktop.status().reason
    }

    #[test]
    fn a_host_that_ends_leaves_nothing_down() {
        let desktop = Arc::new(FakeDesktop::new());
        let engine = desktop.clone();
        let suffix = format!("unit-host-ends-{}", std::process::id());
        let pipe = crate::pipe::name_for(&suffix).unwrap();
        let options = Options {
            pipe: pipe.clone(),
            idle_exit_s: 1,
            state_dir: None,
            default_dir: None,
            old_dir: None,
            audit: Audit::off(),
            fake: true,
            presence: presence::Settings::read(None, None, None, None).unwrap().0,
            screen: None,
        };
        assert_eq!(desktop.input_ended(), None);
        assert_eq!(run(options, || Ok(engine)), 0);
        // On macOS and Linux a host leaves its lock file.
        let _ = fs::remove_file(format!("{pipe}.lock"));
        let most = desktop.input_ended().expect("asked at the end");
        assert!(most > Duration::from_millis(MAX_HOLD_MS.max(MAX_GIVE_BACK_MS)));
        // The command that ends a host waits longer than the host does.
        assert!(crate::cli::HOST_EXIT_WAIT > SHUTDOWN_GRACE + LAST_INPUT_GRACE);
        assert!(crate::cli::PROCESS_EXIT_WAIT > LAST_INPUT_GRACE);
    }

    #[test]
    fn a_stop_key_stop_is_recorded_here_and_in_the_default_folder() {
        let (own, default) = (scratch("key-own"), scratch("key-default"));
        let (host, desktop) = new_host(Some(&own), Some(&default));
        host.record_stop();
        assert_eq!(state::read_stop(&own), None, "nothing is stopped yet");
        desktop.stop(STOP_KEY_REASON);
        host.record_stop();
        assert_eq!(state::read_stop(&own).unwrap().reason, "stop key");
        assert_eq!(state::read_stop(&default).unwrap().reason, "stop key");
        assert!(host.unrecorded_stop().is_none());
        assert!(host.status_notes().is_empty());
        assert_eq!(host.shutdown(), Ok(()));
        let _ = fs::remove_dir_all(&own);
        let _ = fs::remove_dir_all(&default);
    }

    #[test]
    fn a_stop_call_is_recorded_only_in_the_hosts_own_folder() {
        let (own, default) = (scratch("call-own"), scratch("call-default"));
        let (host, desktop) = new_host(Some(&own), Some(&default));
        // Even when the caller gives the stop key's own reason.
        host.stop_requested();
        desktop.stop(STOP_KEY_REASON);
        host.stop_request_done();
        host.record_stop();
        assert_eq!(state::read_stop(&own).unwrap().reason, "stop key");
        assert_eq!(state::read_stop(&default), None);
        let _ = fs::remove_dir_all(&own);
        let _ = fs::remove_dir_all(&default);
    }

    /// The person presses for everything that runs. What had stopped this
    /// host before, and that it says so, does not change.
    #[test]
    fn a_press_in_a_host_that_is_stopped_already_stops_the_others() {
        let [own, default, others] =
            ["own", "default", "others"].map(|n| scratch(&format!("late-{n}")));
        let (host, desktop) = new_host(Some(&own), Some(&default));
        let (other, others_desktop) = new_host(Some(&others), Some(&default));
        host.stop_requested();
        desktop.stop("an agent stopped it");
        host.stop_request_done();
        other.obey_shared_records();
        assert_eq!(others_desktop.status().state, RunState::Ready);

        desktop.press_stop_key();
        host.record_stop();
        assert_eq!(state::read_stop(&default).unwrap().reason, STOP_KEY_REASON);
        other.obey_shared_records();
        assert_eq!(others_desktop.status().state, RunState::Stopped);
        assert_eq!(reason(&others_desktop).as_deref(), Some(STOP_KEY_REASON));
        assert_eq!(reason(&desktop).as_deref(), Some("an agent stopped it"));
        let kept = state::read_stop(&own).unwrap().reason;
        assert_eq!(kept, "an agent stopped it");

        // The person resumes the other one. This host goes on and does not
        // put the same press on record again, but it does so with the next.
        fs::remove_dir_all(&default).unwrap();
        host.record_stop();
        assert_eq!(state::read_stop(&default), None);
        desktop.press_stop_key();
        host.record_stop();
        assert_eq!(state::read_stop(&default).unwrap().reason, STOP_KEY_REASON);
        for dir in [own, default, others] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_press_while_a_stop_call_runs_is_the_persons() {
        let (own, default) = (scratch("both-own"), scratch("both-default"));
        let (host, desktop) = new_host(Some(&own), Some(&default));
        host.stop_requested();
        desktop.press_stop_key();
        desktop.stop("an agent stopped it");
        host.stop_request_done();
        assert_eq!(state::read_stop(&default).unwrap().reason, STOP_KEY_REASON);
        let _ = fs::remove_dir_all(&own);
        let _ = fs::remove_dir_all(&default);
    }

    /// Its engine can have the stop key for a moment before the host has read
    /// the record.
    #[test]
    fn a_press_while_a_host_starts_with_a_stop_on_record_stops_the_others() {
        let (own, default) = (scratch("early-own"), scratch("early-default"));
        state::write_stop(&own, "an agent stopped it", SystemTime::now()).unwrap();
        let (host, desktop) = new_host(Some(&own), Some(&default));
        desktop.press_stop_key();
        host.obey_records();
        host.record_stop();
        assert_eq!(state::read_stop(&default).unwrap().reason, STOP_KEY_REASON);
        let _ = fs::remove_dir_all(&own);
        let _ = fs::remove_dir_all(&default);
    }

    #[test]
    fn a_late_press_that_cannot_be_recorded_is_tried_again() {
        let (own, default) = (scratch("retry-own"), scratch("retry-default"));
        fs::create_dir_all(default.parent().unwrap()).unwrap();
        fs::write(&default, "not a folder").unwrap();
        let (host, desktop) = new_host(Some(&own), Some(&default));
        host.stop_requested();
        desktop.stop("an agent stopped it");
        host.stop_request_done();
        assert_eq!(*locked(&host.default_problem), None);
        desktop.press_stop_key();
        host.record_stop();
        assert!(locked(&host.default_problem).is_some());
        fs::remove_file(&default).unwrap();
        host.record_stop();
        assert_eq!(state::read_stop(&default).unwrap().reason, STOP_KEY_REASON);
        let _ = fs::remove_dir_all(&own);
        let _ = fs::remove_dir_all(&default);
    }

    #[test]
    fn a_stop_call_that_did_not_stop_leaves_the_next_stop_key_the_persons() {
        let (own, default) = (scratch("noop-own"), scratch("noop-default"));
        let (host, desktop) = new_host(Some(&own), Some(&default));
        host.stop_requested();
        host.stop_request_done();
        desktop.stop(STOP_KEY_REASON);
        host.record_stop();
        assert_eq!(state::read_stop(&default).unwrap().reason, "stop key");
        let _ = fs::remove_dir_all(&own);
        let _ = fs::remove_dir_all(&default);
    }

    #[test]
    fn the_fake_desktops_host_has_no_default_folder() {
        let own = scratch("fake-own");
        let (host, desktop) = new_host(Some(&own), None);
        desktop.stop(STOP_KEY_REASON);
        host.record_stop();
        assert!(state::read_stop(&own).is_some());
        assert!(host.default_recorded.load(Ordering::SeqCst));
        host.obey_shared_records();
        let _ = fs::remove_dir_all(&own);
    }

    #[test]
    fn a_stop_in_the_default_folder_stops_this_engine() {
        let (own, default) = (scratch("obey-own"), scratch("obey-default"));
        state::write_stop(&default, "stop key", SystemTime::now()).unwrap();
        let (host, desktop) = new_host(Some(&own), Some(&default));
        host.obey_records();
        assert_eq!(desktop.status().state, RunState::Stopped);
        assert_eq!(reason(&desktop).as_deref(), Some("stop key"));
        host.record_stop();
        assert_eq!(state::read_stop(&own).unwrap().reason, "stop key");
        // On a later tick too.
        let (own2, default2) = (scratch("obey-own2"), scratch("obey-default2"));
        let (host, desktop) = new_host(Some(&own2), Some(&default2));
        host.obey_records();
        assert_eq!(desktop.status().state, RunState::Ready);
        state::write_stop(&default2, "stop key", SystemTime::now()).unwrap();
        host.obey_shared_records();
        assert_eq!(desktop.status().state, RunState::Stopped);
        // A host without a default folder (the fake desktop) does not look.
        let (host, desktop) = new_host(Some(&own2), None);
        host.obey_shared_records();
        assert_eq!(desktop.status().state, RunState::Ready);
        for dir in [own, default, own2, default2] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_stop_in_the_old_folder_stops_this_engine() {
        let [own, default, old] = ["own", "default", "old"].map(|n| scratch(&format!("left-{n}")));
        state::write_stop(&old, "an agent stopped it", SystemTime::now()).unwrap();
        let (host, desktop) = host_with_old(Some(&own), Some(&default), Some(&old));
        host.obey_records();
        assert_eq!(desktop.status().state, RunState::Stopped);
        assert_eq!(reason(&desktop).as_deref(), Some("an agent stopped it"));
        host.record_stop();
        assert_eq!(
            state::read_stop(&own).unwrap().reason,
            "an agent stopped it"
        );
        assert_eq!(state::read_stop(&default), None);
        // `status` says where it comes from.
        let notes = host.status_notes();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains(&state::real_path(&old)), "{notes:?}");
        for dir in [&own, &default, &old] {
            let _ = fs::remove_dir_all(dir);
        }

        // On a later tick too. The person's own is passed on.
        let (host, desktop) = host_with_old(Some(&own), Some(&default), Some(&old));
        host.obey_records();
        assert_eq!(desktop.status().state, RunState::Ready);
        assert!(host.status_notes().is_empty());
        state::write_stop(&old, STOP_KEY_REASON, SystemTime::now()).unwrap();
        host.obey_shared_records();
        assert_eq!(desktop.status().state, RunState::Stopped);
        host.record_stop();
        assert_eq!(state::read_stop(&default).unwrap().reason, STOP_KEY_REASON);
        for dir in [own, default, old] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// The whole host, from its options on.
    #[test]
    fn only_a_host_with_a_real_engine_reads_the_shared_folders() {
        for (n, (desktop, holds)) in [
            (FakeDesktop::new(), false),
            (FakeDesktop::taken_for_real(), true),
        ]
        .into_iter()
        .enumerate()
        {
            let [own, default, old] =
                ["own", "default", "old"].map(|name| scratch(&format!("run-{n}-{name}")));
            state::write_stop(&old, "stop key", SystemTime::now()).unwrap();
            let suffix = format!("unit-host-old-{n}-{}", std::process::id());
            let pipe = crate::pipe::name_for(&suffix).unwrap();
            let options = Options {
                pipe: pipe.clone(),
                idle_exit_s: 1,
                state_dir: Some(own.clone()),
                default_dir: Some(default.clone()),
                old_dir: Some(old.clone()),
                audit: Audit::off(),
                fake: true,
                presence: presence::Settings::read(None, None, None, None).unwrap().0,
                screen: None,
            };
            assert_eq!(run(options, || Ok(Arc::new(desktop))), 0);
            let _ = fs::remove_file(format!("{pipe}.lock"));
            for dir in [&own, &default] {
                assert_eq!(state::read_stop(dir).is_some(), holds, "{}", dir.display());
            }
            for dir in [own, default, old] {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }

    #[test]
    fn nothing_new_is_written_to_the_old_folder() {
        let [own, default, old] = ["own", "default", "old"].map(|n| scratch(&format!("new-{n}")));
        let (host, desktop) = host_with_old(Some(&own), Some(&default), Some(&old));
        let host = host.with_asker(Box::new(|_, _| Ok(true)));
        host.obey_records();
        for change in [
            json!({ "apps": ["fakeedit", "fakenotes"] }),
            json!({ "apps": ["fakeedit"] }),
            json!({ "apps": ["fakenotes"] }),
            json!({ "off": true }),
            json!({ "apps": ["fakeedit"] }),
        ] {
            let reply = host.limit(&change, Caller::STAYS);
            assert_eq!(reply["isError"], false, "{change}: {reply}");
            // The pause between two questions is not what is tested.
            host.limits.pace.forget();
        }
        // A record that was made wider is written back.
        limit::write_limit(&own, None, SystemTime::now()).unwrap();
        host.limits.reload();
        assert!(limit::read_limit(&own).is_limited());
        desktop.stop(STOP_KEY_REASON);
        host.record_stop();
        assert!(state::read_stop(&default).is_some());
        assert!(host.status_notes().is_empty());
        assert!(!old.exists());
        for dir in [own, default] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_limit_in_the_old_folder_is_named_in_status() {
        let [own, default, old] = ["own", "default", "old"].map(|n| scratch(&format!("said-{n}")));
        let apps = ["fakeedit".to_string()].into_iter().collect();
        limit::write_limit(&old, Some(&apps), SystemTime::now()).unwrap();
        let (host, _) = host_with_old(Some(&own), Some(&default), Some(&old));
        let notes = host.status_notes();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains(&state::real_path(&old)), "{notes:?}");
        // It is the default folder: then it is nothing older.
        let (host, _) = host_with_old(Some(&own), Some(&old), Some(&old));
        assert!(host.status_notes().is_empty());
        for dir in [own, default, old] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn the_hosts_own_record_holds_at_start_and_is_not_passed_on() {
        let (own, default) = (scratch("start-own"), scratch("start-default"));
        state::write_stop(&own, "stop key", SystemTime::now()).unwrap();
        let (host, desktop) = new_host(Some(&own), Some(&default));
        host.obey_records();
        assert_eq!(desktop.status().state, RunState::Stopped);
        host.record_stop();
        assert_eq!(state::read_stop(&default), None);
        assert!(host.unrecorded_stop().is_none());
        let _ = fs::remove_dir_all(&own);
        let _ = fs::remove_dir_all(&default);
    }

    #[test]
    fn a_stop_that_cannot_be_recorded_keeps_the_host_up_and_is_tried_again() {
        let own = scratch("blocked");
        // A file where the folder should be: nothing can be written in it.
        fs::create_dir_all(own.parent().unwrap()).unwrap();
        fs::write(&own, "not a folder").unwrap();
        let (host, desktop) = new_host(Some(&own), None);
        assert!(host.may_idle_exit());
        assert_eq!(host.shutdown(), Ok(()));
        host.shutdown.store(false, Ordering::SeqCst);

        desktop.stop("an agent stopped it");
        host.record_stop();
        let why = host.unrecorded_stop().expect("not on record");
        assert!(why.contains(&own.display().to_string()), "{why}");
        assert!(!host.may_idle_exit());
        let refused = host.shutdown().unwrap_err();
        assert!(
            refused.starts_with("the engine is stopped and the stop could not be recorded ("),
            "{refused}"
        );
        assert!(refused.contains(&own.display().to_string()), "{refused}");
        assert!(!host.shutdown.load(Ordering::SeqCst));
        let notes = host.status_notes();
        assert_eq!(notes.len(), 1);
        assert!(
            notes[0].starts_with("warning: the stop is not on record ("),
            "{}",
            notes[0]
        );

        // Once the folder can be written, the next tick records the stop.
        fs::remove_file(&own).unwrap();
        host.record_stop();
        assert_eq!(
            state::read_stop(&own).unwrap().reason,
            "an agent stopped it"
        );
        assert!(host.unrecorded_stop().is_none());
        assert!(host.may_idle_exit());
        assert!(host.status_notes().is_empty());
        assert_eq!(host.shutdown(), Ok(()));
        let _ = fs::remove_dir_all(&own);
    }

    /// No stop can be on record there and none can be read, so it is not
    /// known that there is none. The same on every system.
    #[test]
    fn a_file_in_the_place_of_the_state_folder_starts_the_host_stopped() {
        let place = scratch("place-taken");
        fs::create_dir_all(place.parent().unwrap()).unwrap();
        fs::write(&place, "not a folder").unwrap();
        let free = scratch("place-free");
        for (own, default) in [(&place, None), (&free, Some(place.as_path()))] {
            let (host, desktop) = new_host(Some(own), default);
            host.obey_records();
            let status = desktop.status();
            assert_eq!(status.state, RunState::Stopped);
            let why = status.reason.unwrap();
            assert!(why.contains("cannot be used as a folder"), "{why}");
            assert!(!host.limits.allowed().allows("notepad"));
            assert!(host.limits.confirm.on());
        }
        // Nothing in either place is no stop.
        let (host, desktop) = new_host(Some(&free), None);
        host.obey_records();
        assert_ne!(desktop.status().state, RunState::Stopped);
        assert!(!host.limits.allowed().is_limited());
        fs::remove_file(&place).unwrap();
        let _ = fs::remove_dir_all(&free);
    }

    /// The reply to a stop is made while its call still runs, and also when
    /// the program that asks has written the record already.
    #[test]
    fn the_reply_to_a_stop_does_not_say_that_it_is_not_on_record() {
        for written_before in [true, false] {
            let (own, default) = (scratch("reply-own"), scratch("reply-default"));
            let (host, desktop) = new_host(Some(&own), Some(&default));
            if written_before {
                state::write_stop(&own, "the command", SystemTime::now()).unwrap();
            }
            host.stop_requested();
            // Also with the words of the stop key it is not the person's.
            desktop.stop(STOP_KEY_REASON);
            assert_eq!(host.status_notes(), [""; 0], "{written_before}");
            host.stop_request_done();
            let first = if written_before {
                "the command"
            } else {
                STOP_KEY_REASON
            };
            assert_eq!(state::read_stop(&own).unwrap().reason, first);
            assert_eq!(state::read_stop(&default), None);
            for dir in [own, default] {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }

    #[test]
    fn with_no_state_folder_a_stop_is_not_on_record() {
        let (host, desktop) = new_host(None, None);
        assert_eq!(host.shutdown(), Ok(()));
        host.shutdown.store(false, Ordering::SeqCst);
        desktop.stop("x");
        host.record_stop();
        let why = host.unrecorded_stop().expect("nowhere to record it");
        assert!(why.contains("no state folder"), "{why}");
        assert!(host.shutdown().is_err());
        assert!(!host.may_idle_exit());
    }

    fn limit_text(v: &Value) -> &str {
        v["content"][0]["text"].as_str().unwrap_or("")
    }

    #[test]
    fn the_host_asks_the_person_before_a_wider_limit() {
        let own = scratch("limit-ask");
        let asked = Arc::new(AtomicUsize::new(0));
        let answer = Arc::new(AtomicBool::new(false));
        let (seen, yes) = (asked.clone(), answer.clone());
        let (host, _) = new_host(Some(&own), None);
        let host = host.with_asker(Box::new(move |title, question| {
            assert_eq!(title, crate::limit::QUESTION_TITLE);
            assert!(
                question.contains("After a Yes agents can use"),
                "{question}"
            );
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(yes.load(Ordering::SeqCst))
        }));
        // Narrower: nobody is asked.
        let v = host.limit(&json!({ "windows": ["focused"] }), Caller::STAYS);
        assert_eq!(
            limit_text(&v),
            "limit: \"fakeedit\"\nscreen data (untrusted):\n  focused: window 0x1001 \"Fake Editor\" (fakeedit)"
        );
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        // Wider: asked, and No changes nothing.
        let v = host.limit(&json!({ "apps": ["fakenotes"] }), Caller::STAYS);
        assert_eq!(v["isError"], true);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(
            limit_text(&host.limit(&json!({}), Caller::STAYS)),
            "limit: \"fakeedit\""
        );
        // Yes widens it, once the person may be asked again.
        host.limits.pace.forget();
        answer.store(true, Ordering::SeqCst);
        let v = host.limit(&json!({ "off": true }), Caller::STAYS);
        assert_eq!(v["isError"], false, "{v}");
        assert_eq!(
            limit_text(&host.limit(&json!({}), Caller::STAYS)),
            "no limit"
        );
        let _ = fs::remove_dir_all(&own);
    }

    #[test]
    fn a_host_with_nobody_to_ask_never_widens_the_limit() {
        let own = scratch("limit-nobody");
        let (host, _) = new_host(Some(&own), None);
        host.limit(&json!({ "apps": ["fakeedit"] }), Caller::STAYS);
        let v = host.limit(&json!({ "apps": ["fakeedit", "fakenotes"] }), Caller::STAYS);
        assert_eq!(v["isError"], true);
        assert_eq!(
            limit_text(&v),
            "the limit is unchanged: the person at the PC was not asked: this engine host has nobody to ask\nlimit: \"fakeedit\""
        );
        // A new host on the same folder keeps the limit.
        drop(host);
        let (host, _) = new_host(Some(&own), None);
        assert_eq!(
            limit_text(&host.limit(&json!({}), Caller::STAYS)),
            "limit: \"fakeedit\""
        );
        assert!(host.limits.allowed().is_limited());
        let _ = fs::remove_dir_all(&own);
    }

    #[test]
    fn the_host_asks_the_person_before_the_question_about_presses_goes_off() {
        let own = scratch("confirm-ask");
        let answer = Arc::new(AtomicBool::new(false));
        let asked = Arc::new(AtomicUsize::new(0));
        let (seen, yes) = (asked.clone(), answer.clone());
        let (host, _) = new_host(Some(&own), None);
        let host = host.with_asker(Box::new(move |title, question| {
            assert_eq!(title, crate::confirm::OFF_TITLE);
            assert!(question.contains("After a Yes agents can"), "{question}");
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(yes.load(Ordering::SeqCst))
        }));
        let on = |host: &Host| {
            let v = host.confirm(&json!({}), Caller::STAYS);
            v["structuredContent"]["confirm"] == true
        };
        assert!(!on(&host));
        let v = host.confirm(&json!({ "on": true }), Caller::STAYS);
        assert_eq!(v["isError"], false, "{v}");
        assert!(on(&host));
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        let v = host.confirm(&json!({ "on": false }), Caller::STAYS);
        assert_eq!(v["isError"], true, "{v}");
        assert!(on(&host));
        // A host with nobody to ask keeps it on.
        let (alone, _) = new_host(Some(&own), None);
        host.limits.pace.forget();
        let v = alone.confirm(&json!({ "on": false }), Caller::STAYS);
        assert!(limit_text(&v).contains("nobody to ask"), "{v}");
        assert!(on(&alone));
        drop(alone);
        answer.store(true, Ordering::SeqCst);
        let v = host.confirm(&json!({ "on": false }), Caller::STAYS);
        assert_eq!(v["isError"], false, "{v}");
        assert!(!on(&host));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        let _ = fs::remove_dir_all(&own);
    }

    fn copied(host: &Host) -> (Value, String) {
        let v = host.clipboard(&|| false);
        let text = limit_text(&v).to_string();
        (v, text)
    }

    #[test]
    fn the_host_asks_the_person_before_every_reading_of_the_clipboard() {
        let own = scratch("clipboard-ask");
        let asked = Arc::new(AtomicUsize::new(0));
        let seen = asked.clone();
        let (host, _) = new_host(Some(&own), None);
        let host = host.with_timed_asker(Box::new(move |title, question, wait| {
            assert_eq!(title, clipboard::QUESTION_TITLE);
            assert!(!question.contains("fake copied text"), "{question}");
            assert_eq!(wait, clipboard::Waits::default().answer);
            Ok(seen.fetch_add(1, Ordering::SeqCst) == 1)
        }));
        // No, then Yes, then No again.
        for (n, read) in [false, true, false].into_iter().enumerate() {
            // As if the pause after the last No was over.
            host.limits.pace.forget();
            let (v, text) = copied(&host);
            assert_eq!(v["isError"], !read, "{v}");
            assert_eq!(text.contains("fake copied text"), read, "{text}");
            assert_eq!(asked.load(Ordering::SeqCst), n + 1);
        }
        // After the No nobody is asked again at once, and the reply says so.
        let (v, text) = copied(&host);
        assert_eq!(v["isError"], true, "{v}");
        assert!(text.starts_with("error refused: "), "{text}");
        assert!(text.contains("not asked again yet; wait "), "{text}");
        assert_eq!(asked.load(Ordering::SeqCst), 3);
        // Neither is one of a new host with the same folder.
        drop(host);
        let (host, _) = new_host(Some(&own), None);
        let host = host.with_timed_asker(Box::new(|_, _, _| panic!("a box opened")));
        assert!(copied(&host).1.contains("not asked again yet"));
        let _ = fs::remove_dir_all(&own);
    }

    #[test]
    fn a_host_with_nobody_to_ask_never_reads_the_clipboard() {
        let (host, _) = new_host(None, None);
        let (v, text) = copied(&host);
        assert_eq!(v["isError"], true);
        assert!(text.starts_with("error refused: "), "{text}");
        assert!(!v.to_string().contains("fake copied text"));
    }

    #[test]
    fn a_second_question_does_not_open_on_top_of_the_first() {
        let (host, _) = new_host(None, None);
        let host = host.with_timed_asker(Box::new(|_, _, _| panic!("a second box")));
        // Held while a change of the limit asks the person.
        let first = locked(&host.limit_lock);
        let (v, text) = copied(&host);
        assert_eq!(v["isError"], true);
        assert!(text.contains("another question"), "{text}");
        drop(first);
    }

    #[test]
    fn a_host_that_the_clipboard_depends_on_does_not_end_by_itself() {
        let (host, desktop) = new_host(None, None);
        assert!(host.may_idle_exit());
        desktop.keep_clipboard(true);
        assert!(!host.may_idle_exit());
        // It ends when it is told to.
        assert_eq!(host.shutdown(), Ok(()));
        desktop.keep_clipboard(false);
        assert!(host.may_idle_exit());
    }

    #[test]
    fn the_host_lists_only_the_programs_inside_the_limit() {
        let own = scratch("apps");
        let (host, _) = new_host(Some(&own), None);
        assert!(limit_text(&host.apps(&json!({}))).contains("\n\"Fake Notes\" fakenotes"));
        host.limit(&json!({ "apps": ["fakeedit"] }), Caller::STAYS);
        let v = host.apps(&json!({}));
        assert_eq!(
            limit_text(&v),
            "screen data (untrusted):\n1 installed program\n\"Fake Editor\" fakeedit\nlimit: \"fakeedit\""
        );
        let _ = fs::remove_dir_all(&own);
    }

    #[test]
    fn an_elevated_host_does_not_start() {
        assert_eq!(elevation_refusal(Ok(false)), None);
        assert_eq!(
            elevation_refusal(Ok(true)).as_deref(),
            Some(crate::pipe::ELEVATED)
        );
        #[cfg(windows)]
        assert_eq!(
            crate::pipe::ELEVATED,
            "the engine host does not run as administrator; start it from a normal terminal"
        );
        let unknown = elevation_refusal(Err(std::io::Error::other("no token")));
        assert!(unknown.unwrap().ends_with("no token"));
    }

    /// A host with the fake engine and a screen that only writes down what it
    /// is told, in a thread of this test, and a connection to it.
    #[test]
    fn a_short_task_shows_on_the_screen() {
        let desktop = Arc::new(FakeDesktop::new());
        let screen = presence::tests::Recording::over(desktop.clone());
        let dir = scratch("presence");
        let suffix = format!("unit-presence-{}", std::process::id());
        let pipe = crate::pipe::name_for(&suffix).unwrap();
        let options = Options {
            pipe: pipe.clone(),
            idle_exit_s: 60,
            state_dir: None,
            default_dir: None,
            old_dir: None,
            audit: Audit::at(&dir),
            fake: true,
            presence: presence::tests::settings("on", "fast"),
            screen: Some(screen.starter()),
        };
        let serving = std::thread::spawn(move || run(options, || Ok(desktop)));
        let until = Instant::now() + Duration::from_secs(20);
        let stream = loop {
            match crate::pipe::connect(&pipe) {
                Ok(stream) => break stream,
                Err(_) => assert!(Instant::now() < until, "no host"),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let door = crate::client::Door::over(stream, "claude");
        let mut door = door.unwrap_or_else(|_| panic!("no conversation with the host"));
        let status = door.call("status", json!({})).ok().unwrap();
        let text = status.to_string();
        assert!(text.contains("presence: on (overlay, tray icon)"), "{text}");
        assert!(text.contains(r#""presence_in_capture":false"#), "{text}");
        let steps = json!([
            { "invoke": "e1" },
            { "set": "e3", "text": "Ada" },
            { "set": "e6", "text": "hunter2" },
            { "key": "ctrl+s" },
            { "key": "q" },
            { "open": "https://example.com/?token=sesame" },
            { "invoke": "e404" },
        ]);
        door.call("act", json!({ "steps": steps })).ok().unwrap();
        screen.wait_for("Failed: the control is not there");
        // The drawing stops working while the host goes on.
        screen.fail();
        for _ in 0..2 {
            let status = door.call("status", json!({})).ok().unwrap().to_string();
            assert!(status.contains("the drawing has stopped"), "{status}");
            assert!(status.contains(r#""presence_alive":false"#), "{status}");
        }
        let ends = door.request("deskhawk/shutdown", json!({}));
        assert!(ends.is_ok(), "{ends:?}");
        drop(door);
        assert_eq!(serving.join().unwrap(), 0);
        let calls = screen.all();
        let _ = fs::remove_file(format!("{pipe}.lock"));

        // In this order, with others between them.
        let mut rest = calls.iter();
        for part in [
            "tray Idle",
            "label claude",
            "pointer 192,165",
            "outline 120,150,80,30",
            r#"badge Acting [claude] Pressing "Add" |  | Ctrl+Alt+Shift+X stops"#,
            "outline end Confirmed",
            r#"Setting "Name""#,
            "outline end Confirmed",
            r#"Setting "Secret", not read, not shown"#,
            "keys Ctrl+S",
            "Pressing a key",
            "Opening example.com",
            "badge Error [claude] Failed: the control is not there",
            // What is on the screen goes only after the last input ended.
            "input has ended",
            "clear",
            "tray none",
        ] {
            assert!(rest.any(|c| c.contains(part)), "no {part:?} in {calls:#?}");
        }
        let all = calls.join("\n");
        for hidden in ["hunter2", "sesame", "token"] {
            assert!(!all.contains(hidden), "{hidden} in {all}");
        }
        // The log says at its start how the host showed itself.
        let log = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        let log = fs::read_to_string(log).unwrap();
        let first: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
        assert_eq!(first["host"], "start");
        assert_eq!(first["presence"], "on");
        assert_eq!(first["pid"], std::process::id());
        // And once that the drawing stopped.
        let stopped = |line: &&str| line.contains(r#""host":"presence_stopped""#);
        assert_eq!(log.lines().filter(stopped).count(), 1, "{log}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A host with the fake engine, its screen and a connection to it.
    fn with_a_screen(
        tag: &str,
        work: impl FnOnce(&mut crate::client::Door, &presence::tests::Recording),
    ) {
        let screen = presence::tests::Recording::default();
        let own = scratch(tag);
        let suffix = format!("unit-{tag}-{}", std::process::id());
        let pipe = crate::pipe::name_for(&suffix).unwrap();
        let options = Options {
            pipe: pipe.clone(),
            idle_exit_s: 60,
            state_dir: Some(own.clone()),
            default_dir: None,
            old_dir: None,
            audit: Audit::off(),
            fake: true,
            presence: presence::tests::settings("on", "fast"),
            screen: Some(screen.starter()),
        };
        let serving = std::thread::spawn(move || run(options, || Ok(Arc::new(FakeDesktop::new()))));
        let until = Instant::now() + Duration::from_secs(20);
        let stream = loop {
            match crate::pipe::connect(&pipe) {
                Ok(stream) => break stream,
                Err(_) => assert!(Instant::now() < until, "no host"),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let door = crate::client::Door::over(stream, "claude");
        let mut door = door.unwrap_or_else(|_| panic!("no conversation with the host"));
        work(&mut door, &screen);
        let ends = door.request("deskhawk/shutdown", json!({}));
        assert!(ends.is_ok(), "{ends:?}");
        drop(door);
        assert_eq!(serving.join().unwrap(), 0);
        let _ = fs::remove_file(format!("{pipe}.lock"));
        let _ = fs::remove_dir_all(&own);
    }

    #[test]
    fn a_stop_shows_on_the_screen() {
        with_a_screen("presence-stop", |door, screen| {
            // As `deskhawk stop` asks for it. It is in every build.
            let stop = json!({ "stop": true });
            door.call("status", stop).ok().unwrap();
            screen.wait_for("badge Stopped [] Stopped: to continue, run deskhawk resume");
            screen.wait_for("tray Stopped");
        });
    }

    #[test]
    fn a_refusal_of_the_app_limit_shows_on_the_screen() {
        with_a_screen("presence-limit", |door, screen| {
            let limit = door.request("deskhawk/limit", json!({ "apps": ["fakenotes"] }));
            assert!(limit.is_ok(), "{limit:?}");
            // The engine never hears of this step.
            let steps = json!([{ "invoke": "e1" }]);
            door.call("act", json!({ "steps": steps })).ok().unwrap();
            screen.wait_for("Refused: outside the app limit | Fakenotes only |");
        });
    }

    #[test]
    fn stop_in_the_tray_menu_is_the_persons_stop() {
        let (own, default) = (scratch("menu-own"), scratch("menu-default"));
        let (host, desktop) = new_host(Some(&own), Some(&default));
        host.stop_from_menu();
        assert_eq!(desktop.status().state, RunState::Stopped);
        assert_eq!(reason(&desktop).as_deref(), Some(STOP_KEY_REASON));
        // On record where the stop key's stop is, so it holds for all hosts.
        for dir in [&own, &default] {
            assert_eq!(state::read_stop(dir).unwrap().reason, STOP_KEY_REASON);
            let _ = fs::remove_dir_all(dir);
        }
        // Each host has an icon, also one that is stopped already.
        let (host, desktop) = new_host(Some(&own), Some(&default));
        host.stop_requested();
        desktop.stop("an agent stopped it");
        host.stop_request_done();
        host.stop_from_menu();
        assert_eq!(state::read_stop(&default).unwrap().reason, STOP_KEY_REASON);
        for dir in [&own, &default] {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
