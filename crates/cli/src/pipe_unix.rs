//! The engine host's socket on macOS and Linux: a listener for the host and
//! a stream for both ends. It offers what `pipe.rs` offers on Windows.
//!
//! The socket is a Unix domain socket inside a folder that only the current
//! user can enter. The folder is checked before every use: it must be a real
//! directory, owned by this user and closed to everyone else. A lock file
//! that the host holds for as long as it lives says whether one is running.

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

fn not_private(dir: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} is not a private folder of this user", dir.display()),
    )
}

/// The folder must be a real directory of this user that nobody else can enter.
fn check_private(dir: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() || meta.uid() != user_id() || meta.mode() & 0o077 != 0 {
        return Err(not_private(dir));
    }
    Ok(())
}

/// The private folder that holds the socket, made when it is missing.
fn socket_dir() -> io::Result<PathBuf> {
    // `XDG_RUNTIME_DIR` is per user on Linux; the temporary folder is per
    // user on macOS. The user id in the name keeps users apart where it is not.
    let base = match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => std::env::temp_dir(),
    };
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

/// The default name: one host per login session where the system numbers
/// them, otherwise one per user.
pub fn default_suffix() -> io::Result<String> {
    let session = std::env::var("XDG_SESSION_ID").unwrap_or_default();
    let usable = !session.is_empty()
        && session.len() <= 32
        && session.bytes().all(|b| b.is_ascii_alphanumeric());
    Ok(if usable {
        format!("session-{session}")
    } else {
        "main".to_string()
    })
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
