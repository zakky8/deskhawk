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
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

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
    let Ok(entries) = fs::read_dir(dir) else {
        return main;
    };
    let mut answering = Vec::new();
    for entry in entries.flatten() {
        let file = entry.file_name();
        let Some(suffix) = file.to_str().and_then(suffix_of) else {
            continue;
        };
        let of_a_session = suffix
            .strip_prefix(kind)
            .and_then(|rest| rest.strip_prefix("session-"))
            .is_some_and(usable_session);
        if of_a_session && probe(dir, suffix).is_ok() {
            answering.push(suffix.to_string());
        }
    }
    if answering.len() == 1 {
        answering.remove(0)
    } else {
        main
    }
}

/// Connect to the socket for `suffix` in `dir`, say nothing and close: the
/// check that [`exists`] makes. Only a socket of this user in a private
/// folder is ever connected to.
fn probe(dir: &Path, suffix: &str) -> Result<(), ConnectError> {
    let path = dir.join(format!("{suffix}.sock"));
    let name = path.to_str().ok_or(ConnectError::Absent)?;
    connect(name).map(|_| ())
}

fn lock_path(name: &str) -> PathBuf {
    PathBuf::from(format!("{name}.lock"))
}

/// Take the host's lock. `None` when a living host holds it.
fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)?;
    // SAFETY: the descriptor is open for the life of `file`; the call only
    // takes or fails to take an advisory lock on it.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let e = io::Error::last_os_error();
    if e.kind() == io::ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(e)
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
        let again = Listener::bind(&name).expect("a host after the first ended");
        drop(again);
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
