//! The engine host's named pipe: a listener for the host and a stream for
//! both ends.
//!
//! Every handle is opened for overlapped I/O and every read and write has its
//! own event, so a thread blocked in a read never holds up another thread's
//! write on the same pipe. The pipe is local: it rejects remote clients, its
//! access list names the current user only, and a client checks that the
//! pipe it reached belongs to that same user before it sends anything.

use std::cell::Cell;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::Duration;

use windows::core::{Error, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, SetHandleInformation, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE,
    ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    ERROR_PIPE_NOT_CONNECTED, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAGS,
    HANDLE_FLAG_INHERIT, HLOCAL, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, TokenElevationType, TokenElevationTypeFull, TokenUser,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, MessageBoxW, WindowFromPoint, GA_ROOT, GA_ROOTOWNER, IDYES,
    MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, PostQuitMessage, SetTimer};

/// Every DeskHawk pipe name starts with this.
pub const PREFIX: &str = r"\\.\pipe\deskhawk-";

/// The full name of the host's pipe for the part after `deskhawk-`.
pub fn name_for(suffix: &str) -> io::Result<String> {
    Ok(format!("{PREFIX}{suffix}"))
}
const BUFFER: u32 = 64 * 1024;

/// The Win32 error code inside a `windows` error, or 0.
fn code(e: &Error) -> u32 {
    let hr = e.code().0 as u32;
    if (hr >> 16) & 0x1FFF == 7 {
        hr & 0xFFFF
    } else {
        0
    }
}

fn io_error(e: Error) -> io::Error {
    match code(&e) {
        0 => io::Error::other(e.message()),
        c => io::Error::from_raw_os_error(c as i32),
    }
}

fn is(e: &Error, what: windows::Win32::Foundation::WIN32_ERROR) -> bool {
    code(e) == what.0
}

/// The other end has gone.
fn closed(e: &Error) -> bool {
    is(e, ERROR_BROKEN_PIPE) || is(e, ERROR_PIPE_NOT_CONNECTED) || is(e, ERROR_NO_DATA)
}

/// A kernel handle that is closed when dropped.
struct Owned(HANDLE);

// SAFETY: a pipe or event handle may be used from any thread; all use here
// goes through overlapped calls that carry their own state.
unsafe impl Send for Owned {}
// SAFETY: as above; the kernel serialises what needs it.
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and is closed exactly once, here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn new_event() -> io::Result<Owned> {
    // SAFETY: plain call; no name and no attributes. Manual reset, not set.
    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map(Owned)
        .map_err(io_error)
}

/// Run one overlapped read or write to its end and return the byte count.
fn overlapped(
    handle: HANDLE,
    event: HANDLE,
    start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
) -> windows::core::Result<u32> {
    let mut ov = OVERLAPPED {
        hEvent: event,
        ..Default::default()
    };
    match start(&mut ov) {
        Ok(()) => {}
        Err(e) if is(&e, ERROR_IO_PENDING) => {}
        Err(e) => return Err(e),
    }
    let mut done = 0_u32;
    // SAFETY: `ov` is the structure the operation was started with; it lives
    // on this stack frame, and waiting here (bWait) keeps it alive until the
    // operation has finished.
    unsafe { GetOverlappedResult(handle, &ov, &mut done, true) }?;
    Ok(done)
}

/// The reading half of a connection.
pub struct Reader {
    pipe: Arc<Owned>,
    event: Owned,
}

/// The writing half of a connection.
pub struct Writer {
    pipe: Arc<Owned>,
    event: Owned,
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let handle = self.pipe.0;
        // SAFETY: `buf` and the OVERLAPPED outlive the operation, because
        // `overlapped` waits for its end before it returns.
        match overlapped(handle, self.event.0, |ov| unsafe {
            ReadFile(handle, Some(buf), None, Some(ov))
        }) {
            Ok(n) => Ok(n as usize),
            Err(e) if closed(&e) => Ok(0),
            Err(e) => Err(io_error(e)),
        }
    }
}

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let handle = self.pipe.0;
        // SAFETY: `buf` and the OVERLAPPED outlive the operation, because
        // `overlapped` waits for its end before it returns.
        match overlapped(handle, self.event.0, |ov| unsafe {
            WriteFile(handle, Some(buf), None, Some(ov))
        }) {
            Ok(n) => Ok(n as usize),
            Err(e) if closed(&e) => Err(io::ErrorKind::BrokenPipe.into()),
            Err(e) => Err(io_error(e)),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        // Nothing is buffered on this side. The bytes stay readable by the
        // other end after this handle closes.
        Ok(())
    }
}

/// One connected pipe.
pub struct Stream {
    pipe: Arc<Owned>,
}

impl Stream {
    /// A half for a reading thread and a half for a writing thread.
    pub fn split(self) -> io::Result<(Reader, Writer)> {
        Ok((
            Reader {
                pipe: self.pipe.clone(),
                event: new_event()?,
            },
            Writer {
                pipe: self.pipe,
                event: new_event()?,
            },
        ))
    }
}

/// The current user's security identifier.
struct UserSid {
    /// The TOKEN_USER structure, in storage aligned for it.
    buffer: Vec<u64>,
}

impl UserSid {
    fn current() -> io::Result<Self> {
        let mut token = HANDLE::default();
        // SAFETY: the pseudo-handle of this process is always valid; `token`
        // receives a handle that `Owned` closes.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
            .map_err(io_error)?;
        let token = Owned(token);
        let mut needed = 0_u32;
        // SAFETY: a size query: no buffer, length 0; the call fails and
        // writes the size it needs.
        let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut needed) };
        if needed == 0 {
            return Err(io_error(Error::from_thread()));
        }
        let mut buffer = vec![0_u64; (needed as usize).div_ceil(8)];
        // SAFETY: the buffer is at least `needed` bytes and aligned for
        // TOKEN_USER.
        unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        }
        .map_err(io_error)?;
        Ok(Self { buffer })
    }

    fn psid(&self) -> PSID {
        // SAFETY: `GetTokenInformation` filled the buffer with a TOKEN_USER,
        // whose SID pointer points into the same buffer.
        unsafe { (*self.buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    /// The form `S-1-5-21-...`.
    fn text(&self) -> io::Result<String> {
        let mut out = PWSTR::null();
        // SAFETY: the SID is valid for the life of `self`; `out` receives a
        // string allocated with LocalAlloc.
        unsafe { ConvertSidToStringSidW(self.psid(), &mut out) }.map_err(io_error)?;
        // SAFETY: `out` is the NUL-terminated string the call just returned.
        let text = unsafe { out.to_string() };
        // SAFETY: freeing the allocation made by the call above, once.
        let _ = unsafe { LocalFree(Some(HLOCAL(out.0.cast()))) };
        text.map_err(|_| io::Error::other("the user's SID is not valid text"))
    }
}

/// Why an elevated engine host refuses to start.
pub const ELEVATED: &str =
    "the engine host does not run as administrator; start it from a normal terminal";

/// Does this process run with an administrator's full token, elevated
/// through UAC? Its pipe would let any normal process of the same user
/// drive a program with those rights.
pub fn runs_elevated() -> io::Result<bool> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of this process is always valid; `token`
    // receives a handle that `Owned` closes.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(io_error)?;
    let token = Owned(token);
    let mut kind = TOKEN_ELEVATION_TYPE::default();
    let mut written = 0_u32;
    // SAFETY: `kind` is a TOKEN_ELEVATION_TYPE, the length passed is its
    // size, and both it and `written` outlive the call.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevationType,
            Some((&mut kind as *mut TOKEN_ELEVATION_TYPE).cast()),
            std::mem::size_of::<TOKEN_ELEVATION_TYPE>() as u32,
            &mut written,
        )
    }
    .map_err(io_error)?;
    Ok(refuses_elevation(kind))
}

/// Only a token elevated through UAC is refused. The default type (UAC off,
/// or a standard user) and the limited one (an administrator's filtered
/// token, as in a normal terminal) are not.
fn refuses_elevation(kind: TOKEN_ELEVATION_TYPE) -> bool {
    kind == TokenElevationTypeFull
}

/// The part of the default pipe name after `deskhawk-`: the user's SID and
/// the number of the desktop session.
pub fn default_suffix() -> io::Result<String> {
    let sid = UserSid::current()?.text()?;
    let mut session = 0_u32;
    // SAFETY: plain calls; `session` is a valid place for the result.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.map_err(io_error)?;
    Ok(format!("{sid}-{session}"))
}

/// A security descriptor owned by the current user that lets only that user
/// in.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn user_only() -> io::Result<Self> {
        let sid = UserSid::current()?.text()?;
        // Owner: the user. Access list: protected, one entry, all access for
        // the user.
        let sddl = HSTRING::from(format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is a valid NUL-terminated string; `sd` receives a
        // descriptor allocated with LocalAlloc, freed in `drop`.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(io_error)?;
        Ok(Self(sd))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: freeing the LocalAlloc allocation made in `user_only`, once.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}

/// Why the host could not take its pipe name.
#[derive(Debug)]
pub enum BindError {
    /// Another host already listens on the name.
    Taken,
    Os(io::Error),
}

/// The host's end: accepts one connection after another.
pub struct Listener {
    name: HSTRING,
    descriptor: Descriptor,
    /// The instance the next client will reach.
    instance: Owned,
    event: Owned,
    /// Boxed so its address stays the same while a connect is pending.
    ov: Box<OVERLAPPED>,
    connecting: bool,
}

// SAFETY: the raw pointers inside (the descriptor and the OVERLAPPED's
// event) are owned by this value and used by one thread at a time.
unsafe impl Send for Listener {}

fn create_instance(name: &HSTRING, descriptor: &Descriptor, first: bool) -> Result<Owned, Error> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0 .0,
        bInheritHandle: false.into(),
    };
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: the name is NUL-terminated and `attributes` (with the
    // descriptor it points to) is valid for the length of the call.
    let handle = unsafe {
        CreateNamedPipeW(
            name,
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            Some(&attributes),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
        return Err(Error::from_thread());
    }
    Ok(Owned(handle))
}

impl Listener {
    /// Take the name. Fails with [`BindError::Taken`] when a host already
    /// has it.
    pub fn bind(name: &str) -> Result<Self, BindError> {
        let name = HSTRING::from(name);
        let descriptor = Descriptor::user_only().map_err(BindError::Os)?;
        let instance = create_instance(&name, &descriptor, true).map_err(|e| {
            if is(&e, ERROR_ACCESS_DENIED) || is(&e, ERROR_PIPE_BUSY) {
                BindError::Taken
            } else {
                BindError::Os(io_error(e))
            }
        })?;
        let event = new_event().map_err(BindError::Os)?;
        let ov = Box::new(OVERLAPPED {
            hEvent: event.0,
            ..Default::default()
        });
        Ok(Self {
            name,
            descriptor,
            instance,
            event,
            ov,
            connecting: false,
        })
    }

    /// Wait up to `timeout_ms` for the next client. `None` when none came.
    pub fn accept(&mut self, timeout_ms: u32) -> io::Result<Option<Stream>> {
        if !self.connecting {
            *self.ov = OVERLAPPED {
                hEvent: self.event.0,
                ..Default::default()
            };
            // SAFETY: the OVERLAPPED is boxed in `self` and stays put until
            // the connect has finished or was cancelled (see `drop`).
            match unsafe { ConnectNamedPipe(self.instance.0, Some(&mut *self.ov)) } {
                Ok(()) => return self.hand_over().map(Some),
                // A client was already there; it may even have left again,
                // which the connection's first read will show.
                Err(e) if is(&e, ERROR_PIPE_CONNECTED) || is(&e, ERROR_NO_DATA) => {
                    return self.hand_over().map(Some)
                }
                Err(e) if is(&e, ERROR_IO_PENDING) => self.connecting = true,
                Err(e) => return Err(io_error(e)),
            }
        }
        // SAFETY: the event handle is ours and open.
        let waited = unsafe { WaitForSingleObject(self.event.0, timeout_ms) };
        if waited == WAIT_TIMEOUT {
            return Ok(None);
        }
        if waited != WAIT_OBJECT_0 {
            return Err(io_error(Error::from_thread()));
        }
        self.connecting = false;
        let mut done = 0_u32;
        // SAFETY: the same OVERLAPPED the connect was started with; the
        // event is set, so the operation has finished.
        match unsafe { GetOverlappedResult(self.instance.0, &*self.ov, &mut done, false) } {
            Ok(()) => self.hand_over().map(Some),
            Err(e) => {
                // This instance is spent; listen on a fresh one.
                self.instance =
                    create_instance(&self.name, &self.descriptor, false).map_err(io_error)?;
                Err(io_error(e))
            }
        }
    }

    /// Give the connected instance away and listen on a new one.
    fn hand_over(&mut self) -> io::Result<Stream> {
        let next = create_instance(&self.name, &self.descriptor, false).map_err(io_error)?;
        let connected = std::mem::replace(&mut self.instance, next);
        Ok(Stream {
            pipe: Arc::new(connected),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if self.connecting {
            let mut done = 0_u32;
            // SAFETY: cancel the pending connect and wait for it to end, so
            // the kernel no longer uses the OVERLAPPED when it is freed.
            unsafe {
                let _ = CancelIoEx(self.instance.0, Some(&*self.ov));
                let _ = GetOverlappedResult(self.instance.0, &*self.ov, &mut done, true);
            }
        }
    }
}

/// Why a door could not reach the host.
#[derive(Debug)]
pub enum ConnectError {
    /// No host listens on the name.
    Absent,
    /// The pipe exists and is not this user's: nothing was sent to it.
    NotOurs,
    Os(io::Error),
}

/// Does the pipe behind `handle` belong to the current user?
fn owned_by_user(handle: HANDLE) -> io::Result<bool> {
    let me = UserSid::current()?;
    let mut owner = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `owner` and `sd` are valid places for the results; `sd` is
    // freed below and `owner` points into it.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut sd),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status.0 as i32));
    }
    // SAFETY: both SIDs are valid: `owner` until `sd` is freed, `me` for its
    // own life.
    let same = !owner.0.is_null() && unsafe { EqualSid(owner, me.psid()) }.is_ok();
    // SAFETY: freeing the descriptor the call above allocated, once.
    let _ = unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    Ok(same)
}

/// Connect to the host on `name`.
pub fn connect(name: &str) -> Result<Stream, ConnectError> {
    let wide = HSTRING::from(name);
    for _ in 0..20 {
        // SAFETY: the name is NUL-terminated; no template and no attributes.
        // The security flags let the server identify this client and nothing
        // more.
        let opened = unsafe {
            CreateFileW(
                &wide,
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        };
        match opened {
            Ok(handle) => {
                let pipe = Owned(handle);
                return match owned_by_user(pipe.0) {
                    Ok(true) => Ok(Stream {
                        pipe: Arc::new(pipe),
                    }),
                    Ok(false) => Err(ConnectError::NotOurs),
                    Err(e) => Err(ConnectError::Os(e)),
                };
            }
            Err(e) if is(&e, ERROR_FILE_NOT_FOUND) => return Err(ConnectError::Absent),
            Err(e) if is(&e, ERROR_PIPE_BUSY) => {
                // Every instance is taken for a moment: wait for a free one.
                // SAFETY: the name is NUL-terminated.
                let _ = unsafe { WaitNamedPipeW(&wide, 500) };
            }
            Err(e) => return Err(ConnectError::Os(io_error(e))),
        }
    }
    Err(ConnectError::Os(io::Error::other(
        "the engine host is busy",
    )))
}

/// Is there a pipe of this name at all? Opens no connection.
pub fn exists(name: &str) -> bool {
    let wide = HSTRING::from(name);
    // SAFETY: the name is NUL-terminated. The call only waits (1 ms at most)
    // for a free instance; "not found" means no instance exists.
    if unsafe { WaitNamedPipeW(&wide, 1) }.as_bool() {
        return true;
    }
    !is(&Error::from_thread(), ERROR_FILE_NOT_FOUND)
}

/// Stop child processes from inheriting this process's own stdin, stdout and
/// stderr. A detached engine host that held a copy of them would keep a
/// caller waiting for the end of this program's output for as long as the
/// host lives.
pub fn keep_std_handles_private() {
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain calls on this process's own standard handles; a
        // missing or invalid handle makes the calls fail, which is ignored.
        unsafe {
            if let Ok(handle) = GetStdHandle(which) {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
        }
    }
}

/// Ask the person a Yes/No question in a native box. No is the default
/// button. Returns true for Yes only.
pub fn ask_yes_no(title: &str, question: &str) -> bool {
    let title = HSTRING::from(title);
    let question = HSTRING::from(question);
    // SAFETY: both strings are NUL-terminated and outlive the call; no owner
    // window.
    let answer = unsafe {
        MessageBoxW(
            None,
            &question,
            &title,
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
        )
    };
    answer == IDYES
}

thread_local! {
    /// The box of this thread was open for as long as it may be.
    static LATE: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn too_late(_: HWND, _: u32, _: usize, _: u32) {
    LATE.set(true);
    // SAFETY: a plain call. It ends the box, whose message loop runs this.
    unsafe { PostQuitMessage(0) };
}

/// [`ask_yes_no`] with a box that closes by itself after `wait`. That is a
/// No, and so is anything that goes wrong.
pub fn ask_yes_no_within(title: &str, question: &str, wait: Duration) -> bool {
    let (title, question) = (title.to_string(), question.to_string());
    let ms = wait.as_millis().min(i32::MAX as u128) as u32;
    // A thread of its own: the timer and the end of the message loop are
    // this box's alone.
    let asking = std::thread::Builder::new()
        .name("deskhawk-question".into())
        .spawn(move || {
            // SAFETY: no window; the timer calls a function of this program
            // on this thread.
            let timer = unsafe { SetTimer(None, 0, ms, Some(too_late)) };
            // Without it the box could stay open for ever.
            if timer == 0 {
                return false;
            }
            let yes = ask_yes_no(&title, &question);
            // SAFETY: this thread's own timer.
            let _ = unsafe { KillTimer(None, timer) };
            yes && !LATE.get()
        });
    asking.is_ok_and(|asking| asking.join().unwrap_or(false))
}

/// The top-level window under a screen point, as the system hit-tests it,
/// and the top of its owner chain (a menu's or a dialog's main window), as
/// window ids. 0 when there is none.
pub fn window_at(x: i32, y: i32) -> (u64, u64) {
    // SAFETY: takes a plain point.
    with_owner(unsafe { WindowFromPoint(POINT { x, y }) })
}

/// The same for the window in front, which has the keyboard.
pub fn window_in_front() -> (u64, u64) {
    // SAFETY: a plain call without arguments.
    with_owner(unsafe { GetForegroundWindow() })
}

fn with_owner(window: HWND) -> (u64, u64) {
    if window.is_invalid() {
        return (0, 0);
    }
    let id = |h: HWND| h.0 as usize as u64;
    // SAFETY: GetAncestor accepts any handle value.
    unsafe {
        (
            id(GetAncestor(window, GA_ROOT)),
            id(GetAncestor(window, GA_ROOTOWNER)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    fn name(tag: &str) -> String {
        format!("{PREFIX}unit-{}-{tag}", std::process::id())
    }

    #[test]
    fn the_default_name_has_the_users_sid_and_the_session() {
        let suffix = default_suffix().unwrap();
        assert!(suffix.starts_with("S-1-"), "not a SID");
        let session = suffix.rsplit('-').next().unwrap();
        assert!(session.parse::<u32>().is_ok());
        assert!(suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    }

    #[test]
    fn only_a_token_elevated_through_uac_is_refused() {
        use windows::Win32::Security::{TokenElevationTypeDefault, TokenElevationTypeLimited};
        assert!(refuses_elevation(TokenElevationTypeFull));
        assert!(!refuses_elevation(TokenElevationTypeDefault));
        assert!(!refuses_elevation(TokenElevationTypeLimited));
        assert!(!refuses_elevation(TOKEN_ELEVATION_TYPE(0)));
        // The query itself works here, whatever its answer.
        assert!(runs_elevated().is_ok());
    }

    #[test]
    fn nobody_listening_is_absent() {
        assert!(matches!(
            connect(&name("absent")),
            Err(ConnectError::Absent)
        ));
    }

    #[test]
    fn a_name_can_be_taken_once() {
        let name = name("once");
        let first = Listener::bind(&name).unwrap();
        assert!(matches!(Listener::bind(&name), Err(BindError::Taken)));
        drop(first);
        // Free again after the first listener has gone.
        assert!(Listener::bind(&name).is_ok());
    }

    #[test]
    fn accept_times_out_when_nobody_comes() {
        let mut listener = Listener::bind(&name("timeout")).unwrap();
        assert!(listener.accept(30).unwrap().is_none());
        assert!(listener.accept(30).unwrap().is_none());
    }

    #[test]
    fn lines_go_both_ways_while_a_read_is_blocked() {
        let name = name("duplex");
        let mut listener = Listener::bind(&name).unwrap();
        let server = std::thread::spawn(move || {
            let stream = listener.accept(5000).unwrap().expect("a client");
            let (reader, mut writer) = stream.split().unwrap();
            // The reader blocks in its own thread while this one writes.
            let echo = std::thread::spawn(move || {
                let mut lines = Vec::new();
                for line in BufReader::new(reader).lines() {
                    lines.push(line.unwrap());
                }
                lines
            });
            std::thread::sleep(std::time::Duration::from_millis(100));
            writer.write_all(b"hello from the host\n").unwrap();
            let lines = echo.join().unwrap();
            // A second client reaches the next instance.
            let second = listener.accept(5000).unwrap().is_some();
            (lines, second)
        });
        let (reader, mut writer) = connect(&name).unwrap().split().unwrap();
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "hello from the host\n");
        let big = "x".repeat(300_000);
        writer.write_all(b"one\n").unwrap();
        writer.write_all(big.as_bytes()).unwrap();
        writer.write_all(b"\n").unwrap();
        drop(writer);
        drop(reader);
        let _second = connect(&name).unwrap();
        let (lines, second) = server.join().unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "one");
        assert_eq!(lines[1].len(), 300_000);
        assert!(second);
    }

    #[test]
    fn what_was_written_can_be_read_after_the_writer_closed() {
        let name = name("late");
        let mut listener = Listener::bind(&name).unwrap();
        let client = connect(&name).unwrap();
        let stream = listener.accept(5000).unwrap().expect("the client");
        let (_reader, mut writer) = stream.split().unwrap();
        writer.write_all(b"last words\n").unwrap();
        drop(writer);
        drop(_reader);
        let (reader, _writer) = client.split().unwrap();
        let mut text = String::new();
        BufReader::new(reader).read_to_string(&mut text).unwrap();
        assert_eq!(text, "last words\n");
    }

    #[test]
    #[ignore = "opens a question box on the desktop for a second"]
    fn a_box_that_nobody_answers_is_closed() {
        let begun = std::time::Instant::now();
        let wait = Duration::from_secs(1);
        let question = "This box closes by itself after a second. Please leave it.";
        assert!(!ask_yes_no_within("DeskHawk: a test", question, wait));
        assert!(begun.elapsed() > wait / 2 && begun.elapsed() < wait * 10);
    }
}
