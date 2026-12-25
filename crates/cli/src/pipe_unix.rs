//! The engine host's socket on macOS and Linux: a listener for the host and
//! a stream for both ends. It offers what `pipe.rs` offers on Windows.
//!
//! The socket is a Unix domain socket inside a folder that only the current
//! user can enter. The folder is checked before every use: it must be a real
//! directory, owned by this user and closed to everyone else. A lock file
//! that the host holds for as long as it lives says whether one is running.
//!
//! Where the folder is comes from the system and the user's id, and from no
//! variable. Programs that start DeskHawk hand it a temporary folder of
//! their own or leave `XDG_RUNTIME_DIR` out, and a door that then looked in
//! another place than the host would start a second host.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::private;

/// The reading half of a connection.
pub struct Reader(UnixStream);

/// The writing half of a connection.
pub struct Writer(UnixStream);

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// One connected socket.
pub struct Stream(UnixStream);

impl Stream {
    /// A half for a reading thread and a half for a writing thread.
    pub fn split(self) -> io::Result<(Reader, Writer)> {
        let reading = self.0.try_clone()?;
        Ok((Reader(reading), Writer(self.0)))
    }
}

fn user_id() -> u32 {
    // SAFETY: `geteuid` takes no arguments, has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// Why an engine host running as root refuses to start.
pub const ELEVATED: &str = "the engine host does not run as root; start it as your own user";

/// Does this process run as root? Its socket would let a program of the
/// user who owns the socket folder drive a program with root's rights.
pub fn runs_elevated() -> io::Result<bool> {
    Ok(refuses_user(user_id()))
}

/// Only the effective user root is refused.
fn refuses_user(uid: u32) -> bool {
    uid == 0
}

/// What keeps a folder from being a private one of the user `me`.
fn fault_of(is_dir: bool, owner: u32, mode: u32, me: u32) -> Option<String> {
    if !is_dir {
        Some("it is not a real folder".into())
    } else if owner != me {
        Some("it belongs to another user".into())
    } else if mode & 0o077 != 0 {
        Some(format!(
            "it is open to other users (mode {:o})",
            mode & 0o7777
        ))
    } else {
        None
    }
}

fn not_private(dir: &Path, fault: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "{} is not a private folder of this user: {fault}",
            dir.display()
        ),
    )
}

/// Did the system itself refuse? An error that DeskHawk made has no code of
/// the system and does not count.
fn system_refused(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied && e.raw_os_error().is_some()
}

/// The folder must be a real directory of this user that nobody else can enter.
fn check_private(dir: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    let is_dir = meta.file_type().is_dir();
    match fault_of(is_dir, meta.uid(), meta.mode(), user_id()) {
        Some(fault) => Err(not_private(dir, &fault)),
        None => Ok(()),
    }
}

/// The folder that the system keeps for this user alone: on macOS the
/// user's temporary folder, which the system names whatever `TMPDIR` says.
#[cfg(target_os = "macos")]
fn per_user_dir(_uid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    let mut path = vec![0_u8; 1024];
    // SAFETY: `path` is valid for `path.len()` bytes for the life of the
    // call, which writes at most that many.
    let len = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            path.as_mut_ptr().cast(),
            path.len(),
        )
    };
    // The length counts the closing NUL; 0 means there is no such folder,
    // and more than was offered means the path was cut short.
    if len < 2 || len > path.len() {
        return None;
    }
    path.truncate(len - 1);
    Some(PathBuf::from(std::ffi::OsString::from_vec(path)))
}

/// The folder that the system keeps for this user alone: on Linux the one
/// the login service makes, which `XDG_RUNTIME_DIR` names in a login session.
#[cfg(not(target_os = "macos"))]
fn per_user_dir(uid: u32) -> Option<PathBuf> {
    Some(PathBuf::from(format!("/run/user/{uid}")))
}

/// The temporary folder that every user shares.
const SHARED_DIR: &str = "/tmp";

/// The folder to make the socket folder in: the user's own one when the
/// system has it and it is private, otherwise the shared one. Both answers
/// are the same for every process of the user, whatever variables it got.
///
/// A folder that the system does not let this process look at is not a
/// missing one: a sandbox around the process does that, and the host outside
/// it listens there. That is an error, so that no door takes the shared
/// folder and says that no host runs, or starts a second one.
fn base_of(per_user: Option<PathBuf>, shared: &Path) -> io::Result<PathBuf> {
    let Some(dir) = per_user else {
        return Ok(shared.to_path_buf());
    };
    match check_private(&dir) {
        Ok(()) => Ok(dir),
        Err(e) if system_refused(&e) => Err(e),
        Err(_) => Ok(shared.to_path_buf()),
    }
}

/// The private folder that holds the socket, made when it is missing.
fn socket_dir() -> io::Result<PathBuf> {
    // The user id in the name keeps users apart in the shared folder.
    let base = base_of(per_user_dir(user_id()), Path::new(SHARED_DIR))?;
    let dir = base.join(format!("deskhawk-{}", user_id()));
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    check_private(&dir)?;
    Ok(dir)
}

/// The full name of the host's socket for the part after `deskhawk-`.
pub fn name_for(suffix: &str) -> io::Result<String> {
    let path = socket_dir()?.join(format!("{suffix}.sock"));
    path.into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("the socket folder's path is not valid text"))
}

/// Can a login session's number be part of a socket's name?
fn usable_session(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The part of a full name that [`name_for`] was given.
pub fn suffix_of(name: &str) -> Option<&str> {
    Path::new(name).file_name()?.to_str()?.strip_suffix(".sock")
}

/// The login session that this process was told it is in.
pub fn told_session() -> Option<String> {
    std::env::var("XDG_SESSION_ID")
        .ok()
        .filter(|id| usable_session(id))
}

/// The default name: one host per login session where the system numbers
/// them, otherwise one per user. The fake desktop gets names of its own, so
/// a fake host can never be mistaken for the real one.
pub fn default_suffix(fake: bool) -> io::Result<String> {
    Ok(suffix_in(&socket_dir()?, told_session().as_deref(), fake))
}

/// The default name among the sockets in `dir`.
///
/// A process that was told its session has the host of that session. One
/// that was not told (a program that started it left `XDG_SESSION_ID` out)
/// has the name `main`, with one exception: when nothing is at `main` and
/// exactly one session of this user has a host that answers, it takes that
/// host, where it used to start a second one beside it.
///
/// That exception is the only thing this adds to the names of before. With
/// hosts in several sessions, with a folder that cannot be read and with a
/// socket that the system does not let this process reach, the name is
/// `main` as before, and the door's own connection says what is wrong. Only
/// the folder itself can fail to be found, in [`socket_dir`] before this.
fn suffix_in(dir: &Path, session: Option<&str>, fake: bool) -> String {
    let kind = if fake { "fake-" } else { "" };
    if let Some(session) = session {
        return format!("{kind}session-{session}");
    }
    let main = format!("{kind}main");
    // Only a `main` that is plainly not there lets another host be taken.
    if !matches!(probe(dir, &main), Err(ConnectError::Absent)) {
        return main;
    }
    let sessions = sessions_in(dir, fake).unwrap_or_default();
    // All at once: together they take no longer than one.
    let looks: Vec<_> = sessions.iter().map(|s| Probe::begin(dir, s)).collect();
    let mut answering: Vec<String> = sessions
        .into_iter()
        .zip(looks)
        .filter_map(|(suffix, look)| look.end().is_ok().then_some(suffix))
        .collect();
    if answering.len() == 1 {
        answering.remove(0)
    } else {
        main
    }
}

/// The names of login sessions that have a socket in `dir`, whether a host
/// is behind it or not. Those of the fake desktop and of a real one are
/// never mixed.
fn sessions_in(dir: &Path, fake: bool) -> io::Result<Vec<String>> {
    let kind = if fake { "fake-" } else { "" };
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let file = entry?.file_name();
        let Some(suffix) = file.to_str().and_then(suffix_of) else {
            continue;
        };
        let of_a_session = suffix
            .strip_prefix(kind)
            .and_then(|rest| rest.strip_prefix("session-"))
            .is_some_and(usable_session);
        if of_a_session {
            found.push(suffix.to_string());
        }
    }
    Ok(found)
}

/// Every folder where a host of this user can have its socket, for
/// `deskhawk stop`. A host keeps the folder it started with, so one that
/// runs can be in another folder than the one a door takes now:
///
/// - the user's own folder, also when it is not private: 0.2.0 and 0.2.1
///   took it then too;
/// - the one that 0.2.0 and 0.2.1 took from their variables, `runtime`
///   (`XDG_RUNTIME_DIR`) or else `temp` (the temporary folder);
/// - the shared one, for a host that started before the user's own existed.
///
/// None is made, and whether one may be used is asked later.
fn folders_of_hosts(
    per_user: Option<PathBuf>,
    runtime: Option<PathBuf>,
    temp: PathBuf,
    shared: &Path,
) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = Vec::new();
    let bases = per_user.into_iter().chain(runtime);
    for base in bases.chain([temp, shared.to_path_buf()]) {
        let folder = base.join(format!("deskhawk-{}", user_id()));
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// Was `dir` out of reach because it is below a folder that its owner,
/// another user, closed to everyone else? No host of this user can be in
/// there. `XDG_RUNTIME_DIR` names such a folder after `su`.
fn below_a_closed_folder(dir: &Path) -> bool {
    for above in dir.ancestors().skip(1) {
        match fs::metadata(above) {
            Ok(meta) => return meta.uid() != user_id() && meta.mode() & 0o011 == 0,
            Err(e) if system_refused(&e) => {}
            Err(_) => return false,
        }
    }
    false
}

/// The places other than `own` where a host of this user can listen, and
/// the folders that could not be looked at because of an error of the
/// system.
pub struct Places {
    pub names: Vec<String>,
    pub failed: Vec<(PathBuf, io::Error)>,
}

/// Look for them. `chosen` is the name that the person gave with a variable.
pub fn other_places(chosen: Option<&str>, fake: bool, own: Option<&str>) -> Places {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty());
    let folders = folders_of_hosts(
        per_user_dir(user_id()),
        runtime.map(PathBuf::from),
        std::env::temp_dir(),
        Path::new(SHARED_DIR),
    );
    let session = told_session();
    places_in(&folders, chosen, session.as_deref(), fake, own)
}

/// In each private folder: the chosen name, else the one of the session,
/// else `main`. A process that was told neither cannot say which session it
/// means, so where nothing is at `main` it gets every session there. Where
/// the look at `main` does not end, it gets that one and every session: a
/// stop is for a host that may be there, and for those that surely are.
fn places_in(
    folders: &[PathBuf],
    chosen: Option<&str>,
    session: Option<&str>,
    fake: bool,
    own: Option<&str>,
) -> Places {
    let mut places = Places {
        names: Vec::new(),
        failed: Vec::new(),
    };
    // One folder can have two paths, as `/tmp` has on macOS.
    let identity = |dir: &Path| fs::metadata(dir).map(|meta| (meta.dev(), meta.ino())).ok();
    let own = own.map(Path::new);
    let own_folder = own.and_then(Path::parent).and_then(identity);
    let mut seen = Vec::new();
    let kind = if fake { "fake-" } else { "" };
    let main = format!("{kind}main");
    let mut looks = Vec::new();
    for folder in folders {
        if let Err(e) = check_private(folder) {
            let nobody_there = e.raw_os_error().is_none()
                || matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                )
                || (system_refused(&e) && below_a_closed_folder(folder));
            if !nobody_there {
                places.failed.push((folder.clone(), e));
            }
            continue;
        }
        let this = identity(folder);
        if seen.contains(&this) {
            continue;
        }
        seen.push(this);
        // All at once: one that does not end keeps no other folder waiting.
        let look = (chosen, session) == (None, None);
        looks.push((folder, this, look.then(|| Probe::begin(folder, &main))));
    }
    for (folder, this, look) in looks {
        let suffixes = match (chosen, session, look.map(Probe::end)) {
            (Some(chosen), _, _) => vec![chosen.to_string()],
            (None, Some(session), _) => vec![format!("{kind}session-{session}")],
            (None, None, at_main) => {
                let nobody = matches!(at_main, Some(Err(ConnectError::Absent)));
                let mut there = Vec::new();
                if nobody || matches!(&at_main, Some(Err(e)) if took_too_long(e)) {
                    there = sessions_in(folder, fake).unwrap_or_else(|e| {
                        places.failed.push((folder.clone(), e));
                        Vec::new()
                    });
                }
                if !nobody {
                    there.insert(0, main.clone());
                }
                there
            }
        };
        for suffix in suffixes {
            let socket = folder.join(format!("{suffix}.sock"));
            let is_own = this == own_folder && socket.file_name() == own.and_then(Path::file_name);
            // A path that is no text was never the name of a host.
            if let (false, Some(name)) = (is_own, socket.to_str()) {
                places.names.push(name.to_string());
            }
        }
    }
    places
}

/// How long one [`probe`] may take. The system connects to a host at once,
/// also while the host works or is frozen, as long as its queue has room.
/// With a full queue the call does not return on Linux.
const PROBE_WAIT: Duration = Duration::from_secs(1);

/// Connect to the socket for `suffix` in `dir`, say nothing and close: the
/// check that [`exists`] makes. Only a socket of this user in a private
/// folder is ever connected to. One that does not take the connection within
/// [`PROBE_WAIT`] is an error of the kind `TimedOut`, not a missing host.
fn probe(dir: &Path, suffix: &str) -> Result<(), ConnectError> {
    Probe::begin(dir, suffix).end()
}

/// A [`probe`] under way, in a thread of its own that nobody waits for once
/// its time is over.
struct Probe {
    met: mpsc::Receiver<Result<(), ConnectError>>,
    until: Instant,
}

impl Probe {
    fn begin(dir: &Path, suffix: &str) -> Self {
        let path = dir.join(format!("{suffix}.sock"));
        let (tell, met) = mpsc::channel();
        let look = move || {
            let name = path.to_str().ok_or(ConnectError::Absent);
            let _ = tell.send(name.and_then(connect).map(|_| ()));
        };
        // Without a thread `tell` is gone, and nothing is known either.
        let _ = std::thread::Builder::new().spawn(look);
        Self {
            met,
            until: Instant::now() + PROBE_WAIT,
        }
    }

    fn end(self) -> Result<(), ConnectError> {
        let left = self.until.saturating_duration_since(Instant::now());
        let too_long = |_| Err(ConnectError::Os(io::ErrorKind::TimedOut.into()));
        self.met.recv_timeout(left).unwrap_or_else(too_long)
    }
}

fn took_too_long(e: &ConnectError) -> bool {
    matches!(e, ConnectError::Os(e) if e.kind() == io::ErrorKind::TimedOut)
}

fn lock_path(name: &str) -> PathBuf {
    PathBuf::from(format!("{name}.lock"))
}

/// Take the host's lock. `None` when a living host holds it.
fn try_lock(path: &Path) -> io::Result<Option<File>> {
    // What the system says names no file.
    let named = |e: io::Error| match e.raw_os_error() {
        Some(_) => io::Error::new(e.kind(), format!("the lock file {}: {e}", path.display())),
        None => e,
    };
    // A named pipe in its place would hold the host here before it listens.
    let mut options = OpenOptions::new();
    let file = private::open_in_place(options.create(true).truncate(false).write(true), path)
        .map_err(named)?;
    // SAFETY: the descriptor is open for the life of `file`; the call only
    // takes or fails to take an advisory lock on it.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let e = io::Error::last_os_error();
    if e.kind() == io::ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(named(e))
    }
}

/// Why the host could not take its socket name.
#[derive(Debug)]
pub enum BindError {
    /// Another host already listens on the name.
    Taken,
    Os(io::Error),
}

/// The host's end: accepts one connection after another.
pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
    /// Held until the host ends: the sign that one is running.
    _lock: File,
}

impl Listener {
    /// Take the name. Fails with [`BindError::Taken`] when a host already
    /// has it.
    pub fn bind(name: &str) -> Result<Self, BindError> {
        let path = PathBuf::from(name);
        let dir = path
            .parent()
            .ok_or_else(|| BindError::Os(io::Error::other("the socket has no folder")))?;
        check_private(dir).map_err(BindError::Os)?;
        let lock = try_lock(&lock_path(name))
            .map_err(BindError::Os)?
            .ok_or(BindError::Taken)?;
        // The lock is ours, so no host is alive: a socket file still there
        // was left by one that died.
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(BindError::Os(e)),
        }
        let listener = UnixListener::bind(&path).map_err(BindError::Os)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(BindError::Os)?;
        listener.set_nonblocking(true).map_err(BindError::Os)?;
        Ok(Self {
            listener,
            path,
            _lock: lock,
        })
    }

    /// Wait up to `timeout_ms` for the next client. `None` when none came.
    pub fn accept(&mut self, timeout_ms: u32) -> io::Result<Option<Stream>> {
        let mut waiting = libc::pollfd {
            fd: self.listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout = i32::try_from(timeout_ms).unwrap_or(i32::MAX);
        // SAFETY: `waiting` is one valid pollfd for the life of the call.
        let ready = unsafe { libc::poll(&mut waiting, 1, timeout) };
        if ready < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted {
                Ok(None)
            } else {
                Err(e)
            };
        }
        if ready == 0 {
            return Ok(None);
        }
        match self.listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                Ok(Some(Stream(stream)))
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Why a door could not reach the host.
#[derive(Debug)]
pub enum ConnectError {
    /// No host listens on the name.
    Absent,
    /// The socket exists and is not this user's: nothing was sent to it.
    NotOurs,
    Os(io::Error),
}

/// Connect to the host on `name`.
pub fn connect(name: &str) -> Result<Stream, ConnectError> {
    let path = Path::new(name);
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ConnectError::Absent),
        Err(e) => return Err(ConnectError::Os(e)),
    };
    let private = path.parent().is_some_and(|dir| check_private(dir).is_ok());
    if meta.uid() != user_id() || !private {
        return Err(ConnectError::NotOurs);
    }
    match UnixStream::connect(path) {
        Ok(stream) => Ok(Stream(stream)),
        // A socket file with nobody behind it: its host died.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Err(ConnectError::Absent)
        }
        Err(e) => Err(ConnectError::Os(e)),
    }
}

/// Is a host listening on this name? The check is a connection that says
/// nothing and closes.
pub fn exists(name: &str) -> bool {
    connect(name).is_ok()
}

/// A process that is expected to end.
pub struct Ending(u32);

impl Ending {
    /// `None` when no such process is seen from here.
    pub fn of(pid: u32) -> Option<Self> {
        runs(pid).then_some(Self(pid))
    }

    /// Wait for its end, for `wait` at most. Has it ended?
    pub fn ended_within(&self, wait: Duration) -> bool {
        let begun = Instant::now();
        while runs(self.0) {
            if begun.elapsed() >= wait {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        true
    }
}

/// Does this process still run? One that has ended and that the program which
/// started it has not asked about yet (`deskhawk mcp` can be that program)
/// keeps its number, and does not run.
#[cfg(not(target_os = "macos"))]
fn runs(pid: u32) -> bool {
    // Its other threads, which it can have for a moment after its first one
    // has ended. A folder that cannot be read lists none.
    let threads = || fs::read_dir(format!("/proc/{pid}/task")).map_or(0, Iterator::count);
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| stat_runs(&stat, threads))
}

/// The same from the text of `/proc/<pid>/stat`, which tells about the first
/// thread only, and the number of threads, that one included. What the
/// process holds is given back when the last of them has ended.
#[cfg(not(target_os = "macos"))]
fn stat_runs(stat: &str, threads: impl FnOnce() -> usize) -> bool {
    // The state is the letter after the name, which stands in brackets and
    // can hold any character.
    let state = stat
        .rsplit(')')
        .next()
        .and_then(|s| s.trim().chars().next());
    match state {
        None | Some('X') => false,
        Some('Z') => threads() > 1,
        Some(_) => true,
    }
}

/// The same on macOS, which names the program of a running process only.
#[cfg(target_os = "macos")]
fn runs(pid: u32) -> bool {
    let Ok(pid) = libc::c_int::try_from(pid) else {
        return false;
    };
    let mut path = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is as long as the call is told.
    unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) > 0 }
}

/// Nothing to do here: the host is started with no share in this program's
/// input or output.
pub fn keep_std_handles_private() {}

/// A text as an AppleScript string literal.
fn applescript_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Ask the person a Yes/No question in a native box. No is the default
/// button. The box tells nothing about keys, so a Yes is asked for twice, see
/// [`crate::question::yes_twice`]. Returns true for Yes only, and an
/// error when no box can be shown.
pub fn ask_yes_no(title: &str, question: &str) -> crate::question::Answer {
    ask(title, question, None)
}

/// The same with a box that closes by itself after `wait`, which is a No.
pub fn ask_yes_no_within(title: &str, question: &str, wait: Duration) -> crate::question::Answer {
    ask(title, question, Some(wait))
}

/// Run a program that shows a box, and take its answer. `None` when the box
/// was still open after `wait`: the program is ended, and the box with it.
/// An error means that the program did not start.
fn answer_of(command: &mut Command, wait: Option<Duration>) -> io::Result<Option<Output>> {
    let mut program = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(wait) = wait {
        let opened = Instant::now();
        loop {
            match program.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if opened.elapsed() < wait => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    let _ = program.kill();
                    let _ = program.wait();
                    return Ok(None);
                }
            }
        }
    }
    Ok(program.wait_with_output().ok())
}

/// Is the word that was typed a Yes?
fn typed_yes(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("yes")
}

fn ask(title: &str, question: &str, wait: Option<Duration>) -> crate::question::Answer {
    let begun = Instant::now();
    crate::question::yes_twice(question, wait, &|| begun.elapsed(), &|text, left| {
        show_box(title, text, left)
    })
}

/// What a program that shows a box answered. `is_yes` looks at its output when
/// it ended well. A box that was closed because its time was up is a No.
fn told(out: Option<Output>, is_yes: impl Fn(&str) -> bool) -> crate::question::Answer {
    let Some(out) = out else {
        return Ok(false);
    };
    if out.status.success() {
        return Ok(is_yes(&String::from_utf8_lossy(&out.stdout)));
    }
    crate::question::no_or_no_box(
        cfg!(target_os = "macos"),
        out.status.code(),
        &String::from_utf8_lossy(&out.stderr),
    )
}

fn show_box(title: &str, question: &str, wait: Option<Duration>) -> crate::question::Answer {
    if cfg!(target_os = "macos") {
        let script = format!(
            "display dialog {} with title {} buttons {{\"No\", \"Yes\"}} default button \"No\" cancel button \"No\" with icon caution",
            applescript_string(question),
            applescript_string(title)
        );
        let mut command = Command::new("osascript");
        command.arg("-e").arg(script);
        return match answer_of(&mut command, wait) {
            Ok(out) => told(out, |text| text.contains("button returned:Yes")),
            Err(e) => Err(format!(
                "the question could not be shown (osascript did not start: {e})"
            )),
        };
    }
    let mut zenity = Command::new("zenity");
    zenity.args([
        "--question",
        "--default-cancel",
        "--no-markup",
        "--title",
        title,
        "--text",
        question,
    ]);
    if let Ok(out) = answer_of(&mut zenity, wait) {
        return told(out, |_| true);
    }
    // kdialog shows text that contains a tag as rich text, and has no
    // switch for plain text; without angle brackets there is no tag.
    let plain = question.replace('<', "\u{2039}").replace('>', "\u{203a}");
    // Its Yes/No box has no switch for the default button, so Enter could be
    // a Yes there. The person types the word instead.
    let plain = format!("{plain}\n\nTo say Yes, type yes and press Enter. Anything else is a No.");
    let mut kdialog = Command::new("kdialog");
    kdialog.args(["--title", title, "--inputbox", plain.as_str()]);
    match answer_of(&mut kdialog, wait) {
        Ok(out) => told(out, typed_yes),
        Err(_) => {
            Err("the question could not be shown (neither zenity nor kdialog is installed)".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_process_runs_until_its_last_thread_has_ended() {
        let stat = |state: &str| format!("7 (a) Z b) {state} 1 7 7 0 -1");
        for (state, threads, runs) in [
            ("S", 1, true),
            ("R", 3, true),
            // The first thread has ended, and others have not.
            ("Z", 2, true),
            ("Z", 1, false),
            // The folder of the threads is gone too.
            ("Z", 0, false),
            ("X", 1, false),
        ] {
            assert_eq!(
                stat_runs(&stat(state), || threads),
                runs,
                "{state} {threads}"
            );
        }
        assert!(!stat_runs("", || 1));
        assert!(runs(std::process::id()));
    }
    use std::io::{BufRead, BufReader};

    /// A socket name in a private folder of this test's own.
    fn test_name(tag: &str) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("deskhawk-test-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .expect("a private folder");
        let name = dir
            .join("host.sock")
            .into_os_string()
            .into_string()
            .expect("a text path");
        (dir, name)
    }

    /// With programs that show nothing in the place of the one that shows
    /// the box.
    #[test]
    fn a_box_that_nobody_answers_is_closed() {
        let begun = Instant::now();
        let mut open = Command::new("sleep");
        let late = answer_of(open.arg("60"), Some(Duration::from_millis(100)));
        assert!(late.expect("a program").is_none());
        assert!(begun.elapsed() < Duration::from_secs(30));

        for wait in [None, Some(Duration::from_secs(30))] {
            let mut answered = Command::new("echo");
            let out = answer_of(answered.arg("Yes"), wait).expect("a program");
            let out = out.expect("an answer");
            assert!(out.status.success() && out.stdout == b"Yes\n");
        }
        assert!(answer_of(&mut Command::new("deskhawk-no-such-box"), None).is_err());
    }

    #[test]
    fn only_the_whole_word_is_a_yes() {
        assert!(typed_yes("yes\n") && typed_yes(" Yes "));
        for text in ["", "\n", "y", "yes please", "no", "yess"] {
            assert!(!typed_yes(text), "{text:?}");
        }
    }

    #[test]
    fn only_root_is_refused() {
        assert!(refuses_user(0));
        assert!(!refuses_user(1));
        assert!(!refuses_user(501));
        assert!(!refuses_user(u32::MAX));
        assert_eq!(runs_elevated().unwrap(), user_id() == 0);
    }

    #[test]
    fn nobody_listening_is_absent() {
        let (dir, name) = test_name("absent");
        assert!(matches!(connect(&name), Err(ConnectError::Absent)));
        assert!(!exists(&name));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_name_can_be_taken_once_and_again_after_the_host_ends() {
        let (dir, name) = test_name("once");
        let first = Listener::bind(&name).expect("the first host");
        assert!(matches!(Listener::bind(&name), Err(BindError::Taken)));
        drop(first);
        // A program that another test starts at this moment has a copy of the
        // lock until it runs, which is a few milliseconds.
        let begun = Instant::now();
        let again = loop {
            match Listener::bind(&name) {
                Err(BindError::Taken) if begun.elapsed() < Duration::from_secs(5) => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                end => break end.expect("a host after the first ended"),
            }
        };
        drop(again);
        let _ = fs::remove_dir_all(dir);
    }

    /// The lock file is only ever a regular file. A named pipe there held the
    /// host before it listened, so every command gave up and left one behind.
    #[test]
    fn a_lock_that_is_no_file_is_refused_at_once() {
        for linked in [false, true] {
            let (dir, name) = test_name(&format!("no-lock-{linked}"));
            let (lock, pipe) = (lock_path(&name), dir.join("pipe"));
            let place = if linked { &pipe } else { &lock };
            crate::record::tests::named_pipe(place);
            if linked {
                std::os::unix::fs::symlink(&pipe, &lock).expect("a link");
            }
            let said = crate::record::tests::soon("bind", move || match Listener::bind(&name) {
                Err(BindError::Os(e)) => e.to_string(),
                Err(BindError::Taken) => "taken".into(),
                Ok(_) => "bound".into(),
            });
            let why = ["is not a regular file", "is a link"][usize::from(linked)];
            assert!(said.contains(why), "{said}");
            assert!(said.contains(".lock"), "{said}");
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// Of a folder there the system says only that it is one.
    #[test]
    fn a_folder_in_the_place_of_the_lock_is_named() {
        let (dir, name) = test_name("folder-lock");
        let lock = lock_path(&name);
        fs::create_dir(&lock).expect("a folder");
        let said = match Listener::bind(&name) {
            Err(BindError::Os(e)) => e.to_string(),
            _ => panic!("it was taken as a lock"),
        };
        assert!(said.contains(&lock.display().to_string()), "{said}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn accept_times_out_when_nobody_comes() {
        let (dir, name) = test_name("timeout");
        let mut listener = Listener::bind(&name).expect("a host");
        assert!(listener.accept(30).expect("a quiet wait").is_none());
        drop(listener);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn lines_go_both_ways() {
        let (dir, name) = test_name("lines");
        let mut listener = Listener::bind(&name).expect("a host");
        let client = {
            let name = name.clone();
            std::thread::spawn(move || {
                let (reader, mut writer) = connect(&name)
                    .expect("a connection")
                    .split()
                    .expect("two halves");
                writer.write_all(b"hello\n").expect("a line out");
                let mut line = String::new();
                BufReader::new(reader)
                    .read_line(&mut line)
                    .expect("a line back");
                line
            })
        };
        let stream = listener.accept(5000).expect("an accept").expect("a client");
        let (reader, mut writer) = stream.split().expect("two halves");
        let mut line = String::new();
        BufReader::new(reader)
            .read_line(&mut line)
            .expect("the client's line");
        assert_eq!(line, "hello\n");
        writer.write_all(b"welcome\n").expect("a line out");
        assert_eq!(client.join().expect("the client thread"), "welcome\n");
        drop(listener);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_users_own_folder_is_taken_only_when_it_is_private() {
        let (dir, _) = test_name("base");
        let shared = Path::new("/shared");
        let taken = |own| base_of(own, shared).expect("a folder");
        assert_eq!(taken(Some(dir.clone())), dir);
        // Open to others.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o750)).expect("new permissions");
        assert_eq!(taken(Some(dir.clone())), shared);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("new permissions");
        // A link to a private folder is not a folder.
        let link = dir.join("link");
        let real = dir.join("real");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&real)
            .expect("a private folder");
        std::os::unix::fs::symlink(&real, &link).expect("a link");
        assert_eq!(taken(Some(real.clone())), real);
        assert_eq!(taken(Some(link)), shared);
        // A file, a folder that is not there, and a system that has none.
        let file = dir.join("file");
        fs::write(&file, b"").expect("a file");
        assert_eq!(taken(Some(file)), shared);
        assert_eq!(taken(Some(dir.join("none"))), shared);
        assert_eq!(taken(None), shared);
        let _ = fs::remove_dir_all(dir);
    }

    /// In a sandbox that hides the user's own folder the host outside still
    /// listens there: that is an error, and not "there is no such folder".
    #[test]
    fn a_folder_that_the_system_hides_is_not_a_missing_one() {
        if user_id() == 0 {
            return; // No mode keeps root out.
        }
        let (dir, _) = test_name("hidden");
        let own = dir.join("own");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).expect("new permissions");
        let refused = base_of(Some(own.clone()), Path::new("/shared"));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("new permissions");
        assert!(system_refused(&refused.expect_err("a refusal")));
        let missing = base_of(Some(own), Path::new("/shared")).expect("a folder");
        assert_eq!(missing, Path::new("/shared"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_refused_folder_is_refused_with_the_true_reason() {
        let (dir, _) = test_name("reason");
        let said = |dir: &Path| {
            let e = check_private(dir).expect_err("a refusal");
            assert!(!system_refused(&e), "DeskHawk's own refusal");
            e.to_string()
        };
        let refusal = |dir: &Path, fault: &str| {
            format!(
                "{} is not a private folder of this user: {fault}",
                dir.display()
            )
        };

        let link = dir.join("link");
        std::os::unix::fs::symlink(&dir, &link).expect("a link");
        assert_eq!(said(&link), refusal(&link, "it is not a real folder"));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o750)).expect("new permissions");
        assert_eq!(
            said(&dir),
            refusal(&dir, "it is open to other users (mode 750)")
        );
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("new permissions");
        check_private(&dir).expect("a private folder");

        // Another user's folder: root's own, for everyone but root.
        let another = "it belongs to another user";
        if user_id() != 0 {
            assert_eq!(said(Path::new("/")), refusal(Path::new("/"), another));
        }
        assert_eq!(fault_of(true, 1, 0o700, 2).as_deref(), Some(another));
        assert_eq!(fault_of(true, 1, 0o777, 2).as_deref(), Some(another));
        assert_eq!(fault_of(true, 2, 0o700, 2), None);
        let _ = fs::remove_dir_all(dir);
    }

    /// No variable is read on the way, so no program that starts DeskHawk
    /// can move the folder: `tests/pipe.rs` runs doors with other variables.
    #[test]
    fn the_socket_folder_is_in_the_users_own_folder_or_in_the_shared_one() {
        let uid = user_id();
        let dir = socket_dir().expect("the socket folder");
        assert_eq!(
            dir.file_name().and_then(|name| name.to_str()),
            Some(format!("deskhawk-{uid}").as_str())
        );
        let base = dir.parent().expect("a folder around it");
        let own = per_user_dir(uid);
        assert!(
            base == Path::new(SHARED_DIR) || Some(base) == own.as_deref(),
            "{dir:?}"
        );
        check_private(&dir).expect("a private folder");
        assert_eq!(socket_dir().expect("the same again"), dir);
    }

    /// A host on the socket for `suffix` in `dir`.
    fn host_on(dir: &Path, suffix: &str) -> Listener {
        let path = dir.join(format!("{suffix}.sock"));
        Listener::bind(path.to_str().expect("a text path")).expect("a host")
    }

    #[test]
    fn a_process_that_was_told_its_session_has_the_host_of_that_session() {
        let (dir, _) = test_name("told");
        assert_eq!(suffix_in(&dir, Some("7"), false), "session-7");
        assert_eq!(suffix_in(&dir, Some("7"), true), "fake-session-7");
        // Whatever else runs: sessions that are told apart stay apart.
        let _main = host_on(&dir, "main");
        let _other = host_on(&dir, "session-3");
        let _fake = host_on(&dir, "fake-main");
        assert_eq!(suffix_in(&dir, Some("7"), false), "session-7");
        assert_eq!(suffix_in(&dir, Some("7"), true), "fake-session-7");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_process_that_was_not_told_its_session_takes_the_one_host_that_runs() {
        let (dir, _) = test_name("untold");
        // No host: the name that one would be started on, as before.
        assert_eq!(suffix_in(&dir, None, false), "main");
        assert_eq!(suffix_in(&dir, None, true), "fake-main");

        // None of these is the host of a session: a socket that its host
        // left behind, a name that somebody chose, session names that no
        // login service gives, and a host of the fake desktop.
        drop(UnixListener::bind(dir.join("session-1.sock")).expect("a socket"));
        assert!(dir.join("session-1.sock").exists());
        let _chosen = host_on(&dir, "test-1");
        let _odd = host_on(&dir, "session-a.b");
        let _empty = host_on(&dir, "session-");
        let _fake = host_on(&dir, "fake-session-9");
        assert_eq!(suffix_in(&dir, None, false), "main");
        // The fake desktop has its own, and never the real one's.
        assert_eq!(suffix_in(&dir, None, true), "fake-session-9");

        // The host of the one session that has one.
        let seven = host_on(&dir, "session-7");
        assert_eq!(suffix_in(&dir, None, false), "session-7");
        assert_eq!(suffix_in(&dir, None, true), "fake-session-9");

        // A host on `main` is where such a process always went.
        let main = host_on(&dir, "main");
        assert_eq!(suffix_in(&dir, None, false), "main");
        drop(main);
        assert_eq!(suffix_in(&dir, None, false), "session-7");

        // Hosts in two sessions: it does not guess, and has `main` as before.
        let three = host_on(&dir, "session-3");
        assert_eq!(suffix_in(&dir, None, false), "main");
        assert_eq!(suffix_in(&dir, None, true), "fake-session-9");
        drop(seven);
        assert_eq!(suffix_in(&dir, None, false), "session-3");
        drop(three);
        assert_eq!(suffix_in(&dir, None, false), "main");
        let _ = fs::remove_dir_all(dir);
    }

    /// The folder for the hosts of this user in `base`, made with this mode.
    fn hosts_folder(base: &Path, mode: u32) -> PathBuf {
        let dir = base.join(format!("deskhawk-{}", user_id()));
        fs::create_dir_all(&dir).expect("a folder");
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).expect("new permissions");
        dir
    }

    /// The three ways for a host to be in another folder than the one that
    /// a door takes, with folders of the test's own for the system's.
    #[test]
    fn a_stop_looks_in_every_folder_where_a_host_can_be() {
        let (dir, _) = test_name("folders");
        let base = |name: &str, mode| {
            let base = dir.join(name);
            fs::create_dir(&base).expect("a folder");
            fs::set_permissions(&base, fs::Permissions::from_mode(mode)).expect("new permissions");
            base
        };
        let (runtime, temp) = (base("runtime", 0o700), base("temp", 0o700));
        let (shared, open) = (base("shared", 0o1777), base("open", 0o755));
        let private = base("private", 0o700);
        let found = |folders: &[PathBuf], own: Option<&str>| {
            let places = places_in(folders, None, Some("7"), true, own);
            assert!(places.failed.is_empty());
            places.names
        };
        let socket = |base: &Path| {
            let folder = base.join(format!("deskhawk-{}", user_id()));
            let socket = folder.join("fake-session-7.sock");
            socket.to_str().expect("a text path").to_string()
        };

        // a. An older host followed one of the two variables.
        let folders = folders_of_hosts(None, Some(runtime.clone()), temp.clone(), &shared);
        assert!(found(&folders, None).is_empty(), "nothing there yet");
        assert_eq!(fs::read_dir(&runtime).expect("a folder").count(), 0);
        for base in [&runtime, &temp, &shared] {
            hosts_folder(base, 0o700);
        }
        let own = socket(&shared);
        assert_eq!(
            found(&folders, Some(&own)),
            [socket(&runtime), socket(&temp)]
        );
        // b. The user's own folder is not private, so a door takes the shared
        // one; an older host is in it all the same.
        assert_eq!(
            base_of(Some(open.clone()), &shared).expect("a folder"),
            shared
        );
        hosts_folder(&open, 0o700);
        let folders = folders_of_hosts(Some(open.clone()), None, shared.clone(), &shared);
        assert_eq!(found(&folders, Some(&own)), [socket(&open)]);
        // c. The user's own folder came later than the host in the shared one.
        assert_eq!(
            base_of(Some(private.clone()), &shared).expect("a folder"),
            private
        );
        hosts_folder(&private, 0o700);
        let folders = folders_of_hosts(Some(private.clone()), None, shared.clone(), &shared);
        assert_eq!(found(&folders, Some(&socket(&private))), [own]);

        // The same folder by another path is not asked twice, and one that
        // others can enter, or a link, not at all.
        let link = dir.join("link");
        std::os::unix::fs::symlink(&shared, &link).expect("a link");
        let folders = folders_of_hosts(None, None, link, &shared);
        assert_eq!((folders.len(), found(&folders, None).len()), (2, 1));
        hosts_folder(&shared, 0o750);
        assert!(found(&folders, None).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stop_without_a_session_asks_every_session_where_no_main_is() {
        let (dir, _) = test_name("sessions");
        let names = |chosen, session, fake, own: Option<&str>| {
            let folders = std::slice::from_ref(&dir);
            let own = own.map(|name| dir.join(name).to_str().expect("a text path").to_string());
            let places = places_in(folders, chosen, session, fake, own.as_deref());
            let mut names: Vec<String> = places
                .names
                .iter()
                .filter_map(|name| suffix_of(name).map(String::from))
                .collect();
            names.sort();
            names
        };
        let _three = host_on(&dir, "session-3");
        let _seven = host_on(&dir, "session-7");
        let _fake = host_on(&dir, "fake-session-9");
        let _chosen = host_on(&dir, "test-1");
        assert_eq!(names(None, None, false, None), ["session-3", "session-7"]);
        assert_eq!(names(None, None, true, None), ["fake-session-9"]);
        assert_eq!(
            names(None, None, false, Some("session-7.sock")),
            ["session-3"]
        );
        // Told its session or a name, it asks for that one alone.
        assert_eq!(names(None, Some("3"), false, None), ["session-3"]);
        assert_eq!(names(Some("test-1"), Some("3"), true, None), ["test-1"]);
        let _main = host_on(&dir, "main");
        assert_eq!(names(None, None, false, None), ["main"]);
        assert_eq!(names(None, None, true, None), ["fake-session-9"]);
        let _ = fs::remove_dir_all(dir);
    }

    /// A folder that the system hides is said, unless another user closed
    /// the one around it: no host of this user can be in there.
    #[test]
    fn a_folder_that_a_stop_cannot_look_at_is_told() {
        if user_id() == 0 {
            return; // No mode keeps root out.
        }
        let (dir, _) = test_name("told-folder");
        let hidden = dir.join("deskhawk");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).expect("new permissions");
        let folders = [hidden.clone(), Path::new("/root/x/deskhawk").to_path_buf()];
        let places = places_in(&folders, Some("main"), None, false, None);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("new permissions");
        assert!(places.names.is_empty());
        assert_eq!(places.failed.len(), 1);
        assert_eq!(places.failed[0].0, hidden);
        assert!(system_refused(&places.failed[0].1));
        let _ = fs::remove_dir_all(dir);
    }

    /// A socket on `suffix` in `dir` whose queue is full. The system neither
    /// takes nor refuses another connection to it. macOS refuses one there.
    #[cfg(target_os = "linux")]
    fn full_queue(dir: &Path, suffix: &str) -> (UnixListener, UnixStream) {
        let path = dir.join(format!("{suffix}.sock"));
        let listener = UnixListener::bind(&path).expect("a socket");
        // SAFETY: a plain call on a socket that is open for all of it.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
        let first = UnixStream::connect(&path).expect("the one that fits");
        (listener, first)
    }

    /// Finding the name of a host must not hang on one socket, for no
    /// command and least of all for a stop.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_socket_that_takes_no_connection_holds_up_no_look() {
        let (dir, _) = test_name("full-queue");
        let (other, _) = test_name("full-queue-too");
        let begun = Instant::now();
        let _three = host_on(&dir, "session-3");
        let _five = full_queue(&dir, "session-5");
        let _six = full_queue(&dir, "session-6");
        // The one session whose host answers is taken.
        assert_eq!(suffix_in(&dir, None, false), "session-3");

        // Something is at `main`, and nobody can say what: the name stays.
        let _main = full_queue(&dir, "main");
        let _main_too = full_queue(&other, "main");
        assert!(matches!(probe(&dir, "main"), Err(e) if took_too_long(&e)));
        assert_eq!(suffix_in(&dir, None, false), "main");
        // A stop is for that one and for every session beside it.
        let folders = [dir.clone(), other.clone()];
        let asked = Instant::now();
        let places = places_in(&folders, None, None, false, None);
        let took = asked.elapsed();
        assert!(took < Duration::from_millis(1_800), "{took:?} for both");
        let mut names: Vec<_> = places.names.iter().filter_map(|n| suffix_of(n)).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["main", "main", "session-3", "session-5", "session-6"]
        );
        assert!(places.failed.is_empty());
        // Four looks of one second each, however many sockets each has.
        let took = begun.elapsed();
        assert!(took < Duration::from_millis(5_500), "{took:?}");
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(other);
    }

    /// Without a name to ask for, a stop needs the list of what is in a
    /// folder. When it cannot have that, it says so and is not at an end.
    #[test]
    fn a_folder_whose_sockets_cannot_be_listed_is_told() {
        if user_id() == 0 {
            return; // No mode keeps root out.
        }
        let (dir, _) = test_name("unlisted");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o300)).expect("new permissions");
        let places = places_in(std::slice::from_ref(&dir), None, None, false, None);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("new permissions");
        assert!(places.names.is_empty());
        assert_eq!(places.failed.len(), 1);
        assert_eq!(places.failed[0].0, dir);
        let _ = fs::remove_dir_all(dir);
    }

    /// Whatever is wrong, the name is the one of before and the door's own
    /// connection reports it: finding the name has no failure of its own.
    #[test]
    fn what_cannot_be_looked_at_leaves_the_name_as_it_was() {
        // A folder that is not there cannot be read.
        let (dir, _) = test_name("unread");
        let gone = dir.join("gone");
        assert_eq!(suffix_in(&gone, None, false), "main");
        assert_eq!(suffix_in(&gone, Some("7"), false), "session-7");

        // Something at `main` that is no host this process may use: the
        // folder is open to others, so nothing in it is connected to.
        let _seven = host_on(&dir, "session-7");
        let main = host_on(&dir, "main");
        assert_eq!(suffix_in(&dir, None, false), "main");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("new permissions");
        assert!(matches!(probe(&dir, "main"), Err(ConnectError::NotOurs)));
        assert_eq!(suffix_in(&dir, None, false), "main");
        // And without it, no host of a session in such a folder is taken.
        drop(main);
        assert!(matches!(
            probe(&dir, "session-7"),
            Err(ConnectError::NotOurs)
        ));
        assert_eq!(suffix_in(&dir, None, false), "main");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("new permissions");
        assert_eq!(suffix_in(&dir, None, false), "session-7");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_letters_and_digits_make_a_session_name() {
        for id in ["7", "c2", "42abcXYZ", &"9".repeat(32)] {
            assert!(usable_session(id), "{id:?}");
        }
        for id in ["", "a b", "7/..", "a.b", "a-b", "\u{e9}", &"9".repeat(33)] {
            assert!(!usable_session(id), "{id:?}");
        }
    }

    #[test]
    fn the_part_of_a_name_that_was_chosen_comes_back_from_it() {
        for suffix in ["main", "fake-session-7", "a.b", "a.sock"] {
            let name = name_for(suffix).expect("a name");
            assert_eq!(suffix_of(&name), Some(suffix));
        }
        assert_eq!(suffix_of("/tmp/deskhawk-1/main.sock.lock"), None);
    }

    /// A host that was killed leaves its socket file. Nobody is behind it, so
    /// it is no failure: a door may start a host and a stop goes on record.
    #[test]
    fn the_socket_of_a_host_that_died_counts_as_nobody() {
        let (dir, name) = test_name("died");
        drop(UnixListener::bind(&name).expect("a socket"));
        assert!(Path::new(&name).exists());
        assert!(matches!(connect(&name), Err(ConnectError::Absent)));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_folder_open_to_others_is_refused() {
        let (dir, name) = test_name("open");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("new permissions");
        assert!(matches!(Listener::bind(&name), Err(BindError::Os(_))));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_applescript_string_escapes_quotes_and_backslashes() {
        assert_eq!(
            applescript_string(r#"say "hi" \ now"#),
            r#""say \"hi\" \\ now""#
        );
    }
}
