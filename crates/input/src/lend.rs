//! Lends the clipboard to `paste`: a text takes the place of what is there,
//! and that comes back afterwards. Also the one read of `deskhawk clipboard`.
//!
//! Only content that can be put back byte for byte is moved: text, and what
//! editors and browsers put beside it. A picture, files, a format that is not
//! known here and content that its owner marked as not for clipboard history
//! stay where they are, and the paste is refused.
//!
//! A thread of its own does the work (`deskhawk_scene::lend`): the clipboard
//! belongs to a window that has to answer messages, and the program that owns
//! the old content may be asked for it and be slow. The rules and the order
//! are here and are tested with a pretend system; `imp` holds the system's
//! calls and nothing else.

use std::time::{Duration, Instant};

use deskhawk_core::MAX_GIVE_BACK_MS;
use deskhawk_scene::lend::{self, Keeper, Loan, Waits};
use deskhawk_scene::paste::{self, Back, Lent, CHANGED, MARKED, NOT_WHOLE};

use crate::{Error, Result};

/// The text formats that the system knows by number.
const CF_TEXT: u32 = 1;
const CF_OEMTEXT: u32 = 7;
const CF_UNICODETEXT: u32 = 13;
const CF_LOCALE: u32 = 16;

/// The marks that keep content out of clipboard history, of other devices and
/// of programs that watch the clipboard. The first counts by being there, the
/// other two when their number is zero.
const EXCLUDE: &str = "ExcludeClipboardContentFromMonitorProcessing";
const HISTORY: &str = "CanIncludeInClipboardHistory";
const CLOUD: &str = "CanUploadToCloudClipboard";
/// An older mark, from before Windows had these. It counts by being there.
const IGNORE: &str = "Clipboard Viewer Ignore";

/// Browsers put this name beside copied text, without any data.
const SMART_PASTE: &str = "WebKit Smart Paste Format";
/// Named formats that come with copied text and are nothing but bytes.
const WITH_TEXT: [&str; 7] = [
    "HTML Format",
    "Rich Text Format",
    "Rich Text Format Without Objects",
    "Chromium internal source URL",
    "Chromium internal source RFH token",
    "Chromium Web Custom MIME Data Format",
    SMART_PASTE,
];

/// More than this many bytes are not kept aside for a paste, and a longer
/// text is not read.
const MOST_KEPT: usize = 64 * 1024 * 1024;

/// Said in place of a text of more bytes than that.
const TOO_LONG: &str = "the text on the clipboard is longer than 64 MiB, so it was not read";

/// Between two tries to open the clipboard: other programs hold it for a
/// moment at a time. Also between two tries to put the old content back.
const AGAIN: Duration = Duration::from_millis(20);
/// How many times it is tried to put the old content back, once the clipboard
/// is open.
const TRIES: usize = 3;
/// How long a clipboard that others keep busy is tried.
const OPEN_WAIT: Duration = Duration::from_millis(900);
/// The same when the old content goes back, also after the caller was told.
const PATIENCE: Duration = Duration::from_millis(MAX_GIVE_BACK_MS);

/// The clipboard of this PC, for `deskhawk_scene::paste`.
pub struct Clipboard;

impl paste::Clipboard for Clipboard {
    fn lend(&self, text: &str) -> Result<Box<dyn Lent + '_>> {
        #[cfg(windows)]
        return Ok(Box::new(lend(
            &imp::System,
            text,
            OPEN_WAIT,
            Waits::DEFAULT,
        )?));
        #[cfg(not(windows))]
        {
            let _ = text;
            crate::unsupported("paste")
        }
    }
}

/// The number of the clipboard's present content.
#[cfg(windows)]
pub fn mark() -> Result<u64> {
    match imp::System.number() {
        0 => Err(Error::os("this program may not look at the clipboard")),
        number => Ok(number),
    }
}

/// The text on the clipboard, when it is still the content with that number.
#[cfg(windows)]
pub fn text(mark: u64) -> Result<String> {
    lend::read(move || read(&imp::System, mark, OPEN_WAIT))
}

/// A format that is on the clipboard, with its name when a program gave it
/// one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Format {
    id: u32,
    name: String,
}

/// The system's clipboard calls. Windows are plain numbers here, 0 is none.
trait Calls: Clone + Send + Sync + 'static {
    /// Make a window on this thread that can own the clipboard.
    fn window(&self) -> Result<isize>;
    fn destroy(&self, window: isize);
    /// Answer the messages that came for windows of this thread.
    fn pump(&self);
    /// Open the clipboard for this window.
    fn open(&self, window: isize) -> Result<()>;
    fn close(&self);
    /// The window of the program whose content it is.
    fn owner(&self) -> isize;
    /// Another number after every change.
    fn number(&self) -> u64;
    /// What is on it, in the order of the system. It must be open, as for
    /// everything below.
    fn formats(&self) -> Result<Vec<Format>>;
    /// How many bytes a text or named format has; `None` when there are none.
    /// Nothing is copied for this.
    fn size(&self, format: u32) -> Option<usize>;
    /// Those bytes. Asked for only once their size is known to be all right.
    fn get(&self, format: u32) -> Option<Vec<u8>>;
    /// Take everything off and make the window that opened it the owner.
    fn empty(&self) -> Result<()>;
    fn put(&self, format: u32, data: &[u8]) -> Result<()>;
    /// The number of a named format.
    fn register(&self, name: &str) -> Result<u32>;
}

/// The open clipboard. Closed when dropped.
struct Open<'a, C: Calls>(&'a C);

impl<C: Calls> Drop for Open<'_, C> {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn open<C: Calls>(calls: &C, window: isize, patience: Duration) -> Result<Open<'_, C>> {
    let begun = Instant::now();
    loop {
        match calls.open(window) {
            Ok(()) => return Ok(Open(calls)),
            Err(e) if begun.elapsed() >= patience => return Err(e),
            Err(_) => {
                calls.pump();
                std::thread::sleep(AGAIN);
            }
        }
    }
}

/// One thing that was on the clipboard.
type Saved = (u32, Vec<u8>);

/// Did the owner mark the content as not for clipboard history, for other
/// devices or for viewers? A mark that cannot be read counts as set.
fn marked<C: Calls>(calls: &C, formats: &[Format]) -> bool {
    formats.iter().any(|format| {
        let named = |name: &str| format.name.eq_ignore_ascii_case(name);
        let allows = || {
            // The number has 4 bytes, and the system may round that up.
            let small = calls.size(format.id).is_some_and(|size| size <= 1024);
            let number = small.then(|| calls.get(format.id)).flatten();
            number.is_some_and(|number| number.len() >= 4 && number[..4] != [0; 4])
        };
        let set = named(EXCLUDE) || named(IGNORE);
        set || ((named(HISTORY) || named(CLOUD)) && !allows())
    })
}

/// Is this text, or something that comes with text and is only bytes?
fn text_only(format: &Format) -> bool {
    match format.id {
        CF_TEXT | CF_OEMTEXT | CF_UNICODETEXT | CF_LOCALE => true,
        // Named formats are plain memory. The others may be anything.
        0xC000..=0xFFFF => WITH_TEXT
            .iter()
            .chain(&[HISTORY, CLOUD])
            .any(|name| name.eq_ignore_ascii_case(&format.name)),
        _ => false,
    }
}

/// Everything on the clipboard, or a refusal when it could not be put back
/// whole. Names are looked at first: nothing is read of what stays anyway.
fn save<C: Calls>(calls: &C) -> Result<Vec<Saved>> {
    let formats = calls.formats()?;
    if !formats.iter().all(text_only) || marked(calls, &formats) {
        return Err(Error::refused(NOT_WHOLE));
    }
    let mut left = MOST_KEPT;
    let mut saved = Vec::new();
    for format in formats {
        let size = calls.size(format.id);
        if size.is_some_and(|size| size > left) {
            return Err(Error::refused(NOT_WHOLE));
        }
        let data = match size.and_then(|_| calls.get(format.id)) {
            Some(data) => data,
            // One zero byte stands for no data: the system drops a name
            // without data when the window that put it there is gone.
            None if format.name.eq_ignore_ascii_case(SMART_PASTE) => vec![0],
            None => return Err(Error::refused(NOT_WHOLE)),
        };
        left = left
            .checked_sub(data.len())
            .ok_or_else(|| Error::refused(NOT_WHOLE))?;
        saved.push((format.id, data));
    }
    Ok(saved)
}

/// Clipboard text ends its lines with CR and LF and ends with a zero.
fn clipboard_bytes(text: &str) -> Vec<u8> {
    let lines = text.replace("\r\n", "\n").replace('\r', "\n");
    lines
        .replace('\n', "\r\n")
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn text_of(data: &[u8]) -> String {
    let units = data
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|unit| *unit != 0);
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Take everything off the open clipboard and put this there.
fn fill<C: Calls>(calls: &C, content: &[Saved]) -> Result<()> {
    calls.empty()?;
    content
        .iter()
        .try_for_each(|(format, data)| calls.put(*format, data))
}

/// Put the old content on the open clipboard, from the start again when that
/// fails: it is nowhere else any more, and no other program can come between.
fn fill_with_the_old<C: Calls>(calls: &C, old: &[Saved]) -> Result<()> {
    let mut done = fill(calls, old);
    for _ in 1..TRIES {
        if done.is_ok() {
            break;
        }
        std::thread::sleep(AGAIN);
        done = fill(calls, old);
    }
    done
}

/// The window that owns the clipboard while our text is on it, and the old
/// content.
struct Owner<C: Calls> {
    calls: C,
    window: isize,
    text: String,
    old: Vec<Saved>,
    open_wait: Duration,
}

impl<C: Calls> Drop for Owner<C> {
    fn drop(&mut self) {
        self.calls.destroy(self.window);
    }
}

impl<C: Calls> Keeper for Owner<C> {
    type Ours = isize;

    /// All of it happens while nobody else can open the clipboard.
    fn take(&mut self, may_change: &dyn Fn() -> bool) -> Result<isize> {
        let calls = &self.calls;
        let marks = [EXCLUDE, HISTORY, CLOUD].map(|name| calls.register(name));
        let _open = open(calls, self.window, self.open_wait)?;
        self.old = save(calls)?;
        let mut ours = Vec::new();
        // The marks go first, so that the text is never there without them.
        for mark in marks {
            ours.push((mark?, 0u32.to_le_bytes().to_vec()));
        }
        ours.push((CF_UNICODETEXT, clipboard_bytes(&self.text)));
        if !may_change() {
            return Err(Error::timeout("the caller has left"));
        }
        fill(calls, &ours).map_err(|e| match fill_with_the_old(calls, &self.old) {
            Ok(()) => e,
            Err(lost) => Error::new(
                e.code,
                format!(
                    "{}; the old clipboard content is not back: {}",
                    e.message, lost.message
                ),
            ),
        })?;
        Ok(self.window)
    }

    fn tend(&mut self) {
        self.calls.pump();
    }

    fn give_back(&mut self) -> Result<Back> {
        let _open = open(&self.calls, self.window, PATIENCE)?;
        if self.calls.owner() != self.window {
            return Ok(Back::Newer);
        }
        fill_with_the_old(&self.calls, &self.old)?;
        Ok(Back::Old)
    }
}

fn lend<'a, C: Calls>(
    calls: &'a C,
    text: &str,
    open_wait: Duration,
    waits: Waits,
) -> Result<Loan<'a>> {
    if text.contains('\0') {
        return Err(Error::invalid(
            "clipboard text cannot contain a NUL character",
        ));
    }
    let start = {
        let (calls, text) = (calls.clone(), text.to_string());
        move || {
            Ok(Owner {
                window: calls.window()?,
                calls,
                text,
                old: Vec::new(),
                open_wait,
            })
        }
    };
    lend::lend(start, |window| calls.owner() == *window, waits)
}

/// The text, unless the content is another one than `mark` stands for or its
/// owner marked it as not for viewers.
fn read<C: Calls>(calls: &C, mark: u64, patience: Duration) -> Result<String> {
    let _open = open(calls, 0, patience)?;
    if calls.number() != mark {
        return Err(Error::refused(CHANGED));
    }
    let formats = calls.formats()?;
    if marked(calls, &formats) {
        return Err(Error::refused(MARKED));
    }
    if !formats.iter().any(|f| f.id == CF_UNICODETEXT) {
        return Ok(String::new());
    }
    let size = calls.size(CF_UNICODETEXT);
    if size.is_some_and(|size| size > MOST_KEPT) {
        return Err(Error::refused(TOO_LONG));
    }
    let data = size
        .and_then(|_| calls.get(CF_UNICODETEXT))
        .ok_or_else(|| Error::os("the program that copied this did not hand it over"))?;
    Ok(text_of(&data))
}

#[cfg(windows)]
mod imp {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{
        GetLastError, GlobalFree, SetLastError, ERROR_SUCCESS, HANDLE, HGLOBAL, HWND,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
        GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
        RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, HWND_MESSAGE, MSG,
        PM_REMOVE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    use super::{Calls, Format};
    use crate::{winerr, Result};

    #[derive(Clone, Copy)]
    pub struct System;

    fn hwnd(window: isize) -> HWND {
        HWND(window as *mut _)
    }

    impl Calls for System {
        fn window(&self) -> Result<isize> {
            // SAFETY: a window of a class that the system brings along. It is
            // only there for messages, so it is never shown. `destroy` ends
            // it on this same thread.
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    PCWSTR::null(),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            }
            .map(|window| window.0 as isize)
            .map_err(|e| winerr::os("a window for the clipboard", &e))
        }

        fn destroy(&self, window: isize) {
            // SAFETY: the window was made by this thread in `window`.
            let _ = unsafe { DestroyWindow(hwnd(window)) };
        }

        fn pump(&self) {
            let mut msg = MSG::default();
            // SAFETY: `msg` is a valid MSG; only messages of this thread are
            // taken and handed to its own windows.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
        }

        fn open(&self, window: isize) -> Result<()> {
            // SAFETY: `window` is none or belongs to this thread; the
            // matching close is in the drop of `Open`.
            unsafe { OpenClipboard((window != 0).then(|| hwnd(window))) }
                .map_err(|e| winerr::os("the clipboard is in use by another program", &e))
        }

        fn close(&self) {
            // SAFETY: this thread opened the clipboard.
            let _ = unsafe { CloseClipboard() };
        }

        fn owner(&self) -> isize {
            // SAFETY: a plain query. Content without an owner is an error.
            unsafe { GetClipboardOwner() }.map_or(0, |window| window.0 as isize)
        }

        fn number(&self) -> u64 {
            // SAFETY: a plain query.
            u64::from(unsafe { GetClipboardSequenceNumber() })
        }

        fn formats(&self) -> Result<Vec<Format>> {
            let mut formats = Vec::new();
            let mut id = 0;
            loop {
                // SAFETY: the clipboard is open. Zero is the end of the list
                // or an error; the last error, cleared before, tells which.
                let last = unsafe {
                    SetLastError(ERROR_SUCCESS);
                    id = EnumClipboardFormats(id);
                    GetLastError()
                };
                if id == 0 {
                    return if last == ERROR_SUCCESS {
                        Ok(formats)
                    } else {
                        Err(winerr::os("reading the clipboard", &last.into()))
                    };
                }
                let mut name = [0u16; 256];
                // SAFETY: the name is written into the buffer, cut to its
                // length. A format without a name gives 0.
                let len = unsafe { GetClipboardFormatNameW(id, &mut name) };
                formats.push(Format {
                    id,
                    name: String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0)]),
                });
            }
        }

        fn size(&self, format: u32) -> Option<usize> {
            // SAFETY: the clipboard is open; the handle belongs to it. Text
            // and named formats, the only ones asked for, are global memory,
            // of which this only asks the size. For no memory that is 0.
            let size = unsafe { GlobalSize(HGLOBAL(GetClipboardData(format).ok()?.0)) };
            (size > 0).then_some(size)
        }

        fn get(&self, format: u32) -> Option<Vec<u8>> {
            // SAFETY: the clipboard is open; the handle belongs to it and
            // stays valid until it is closed, which is after the last use.
            let handle = unsafe { GetClipboardData(format) }.ok()?;
            let memory = HGLOBAL(handle.0);
            // SAFETY: text and named formats, the only ones asked for, are
            // global memory.
            let start = unsafe { GlobalLock(memory) } as *const u8;
            if start.is_null() {
                return None;
            }
            // SAFETY: the block is locked and `GlobalSize` bytes long.
            let data = unsafe { std::slice::from_raw_parts(start, GlobalSize(memory)) }.to_vec();
            // SAFETY: balances the lock above.
            let _ = unsafe { GlobalUnlock(memory) };
            (!data.is_empty()).then_some(data)
        }

        fn empty(&self) -> Result<()> {
            // SAFETY: the clipboard is open for a window of this thread.
            unsafe { EmptyClipboard() }.map_err(|e| winerr::os("emptying the clipboard", &e))
        }

        fn put(&self, format: u32, data: &[u8]) -> Result<()> {
            // SAFETY: a plain allocation; freed below unless the clipboard
            // takes it.
            let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) }
                .map_err(|e| winerr::os("allocating clipboard memory", &e))?;
            // SAFETY: `memory` was just allocated with room for `data`. The
            // clipboard is open and owned by a window of this thread. When it
            // takes the block the block is the system's, else it is freed.
            unsafe {
                let start = GlobalLock(memory) as *mut u8;
                let stored = if start.is_null() {
                    Err(winerr::last("writing clipboard memory"))
                } else {
                    std::ptr::copy_nonoverlapping(data.as_ptr(), start, data.len());
                    let _ = GlobalUnlock(memory);
                    SetClipboardData(format, Some(HANDLE(memory.0)))
                        .map_err(|e| winerr::os("writing the clipboard", &e))
                };
                if stored.is_err() {
                    let _ = GlobalFree(Some(memory));
                }
                stored.map(drop)
            }
        }

        fn register(&self, name: &str) -> Result<u32> {
            // SAFETY: the name is a zero-terminated string that lives through
            // the call.
            match unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) } {
                0 => Err(winerr::last("naming a clipboard format")),
                id => Ok(id),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, MutexGuard};

    use super::*;
    use crate::ErrorCode;

    /// More than the slowest machine needs for a step. Nothing waits for this
    /// long unless something is wrong.
    const AMPLE: Duration = Duration::from_secs(10);
    const PATIENT: Waits = Waits {
        read: AMPLE,
        write: AMPLE,
        back: AMPLE,
    };
    /// A wait that a test wants to see end.
    const SHORT: Duration = Duration::from_millis(60);
    const OPEN: Duration = Duration::from_millis(40);

    fn lend<'a>(fake: &'a Fake, text: &str, waits: Waits) -> Result<Loan<'a>> {
        super::lend(fake, text, OPEN, waits)
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Item {
        format: Format,
        data: Option<Vec<u8>>,
    }

    #[derive(Default)]
    struct State {
        on: Vec<Item>,
        owner: isize,
        number: u64,
        opened: Option<isize>,
        /// Another program has it open.
        held: bool,
        /// The windows that are there.
        windows: Vec<isize>,
        names: Vec<String>,
        /// The formats whose bytes were asked for.
        asked: Vec<u32>,
        /// These say that they have so many bytes.
        sizes: Vec<(u32, usize)>,
        emptied: usize,
        pumped: usize,
        /// The owner hands nothing over until the test lets it.
        stuck: bool,
        /// So many writes work, then `broken` of them do not.
        writes: usize,
        broken: usize,
        /// The next write panics.
        panics: bool,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<State>>);

    impl Fake {
        /// Some program has copied this: a number or a name, and bytes.
        fn with(content: &[(u32, &str, Option<&[u8]>)]) -> Self {
            let fake = Self::default();
            fake.state().writes = usize::MAX;
            fake.copy(content);
            fake
        }

        fn state(&self) -> MutexGuard<'_, State> {
            self.0.lock().unwrap_or_else(|p| p.into_inner())
        }

        fn copy(&self, content: &[(u32, &str, Option<&[u8]>)]) {
            let on: Vec<Item> = content
                .iter()
                .map(|(id, name, data)| Item {
                    format: Format {
                        id: if name.is_empty() {
                            *id
                        } else {
                            self.register(name).unwrap()
                        },
                        name: name.to_string(),
                    },
                    data: data.map(<[u8]>::to_vec),
                })
                .collect();
            let mut state = self.state();
            state.on = on;
            state.owner = 77;
            state.number += 1;
        }

        fn on(&self) -> Vec<Item> {
            self.state().on.clone()
        }

        /// Wait until the lending thread is done.
        fn done(&self) {
            let begun = Instant::now();
            while !self.state().windows.is_empty() {
                assert!(begun.elapsed() < AMPLE, "it never ends");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    impl Calls for Fake {
        fn window(&self) -> Result<isize> {
            self.state().windows.push(5);
            Ok(5)
        }
        fn destroy(&self, window: isize) {
            self.state().windows.retain(|w| *w != window);
        }
        fn pump(&self) {
            self.state().pumped += 1;
        }
        fn open(&self, window: isize) -> Result<()> {
            let mut state = self.state();
            if state.held || state.opened.is_some() {
                return Err(Error::os("in use"));
            }
            state.opened = Some(window);
            Ok(())
        }
        fn close(&self) {
            assert!(self.state().opened.take().is_some());
        }
        fn owner(&self) -> isize {
            self.state().owner
        }
        fn number(&self) -> u64 {
            self.state().number
        }
        fn formats(&self) -> Result<Vec<Format>> {
            let state = self.state();
            assert!(state.opened.is_some());
            Ok(state.on.iter().map(|item| item.format.clone()).collect())
        }
        fn size(&self, format: u32) -> Option<usize> {
            let state = self.state();
            assert!(state.opened.is_some());
            let said = state.sizes.iter().find(|(id, _)| *id == format);
            let item = state.on.iter().find(|i| i.format.id == format)?;
            said.map(|(_, size)| *size)
                .or(item.data.as_ref().map(Vec::len))
        }
        fn get(&self, format: u32) -> Option<Vec<u8>> {
            {
                let mut state = self.state();
                assert!(state.opened.is_some());
                state.asked.push(format);
            }
            let begun = Instant::now();
            while self.state().stuck && begun.elapsed() < AMPLE {
                std::thread::sleep(Duration::from_millis(1));
            }
            let state = self.state();
            state
                .on
                .iter()
                .find(|i| i.format.id == format)?
                .data
                .clone()
        }
        fn empty(&self) -> Result<()> {
            let mut state = self.state();
            state.owner = state.opened.expect("it is open");
            state.on.clear();
            state.emptied += 1;
            state.number += 1;
            Ok(())
        }
        fn put(&self, format: u32, data: &[u8]) -> Result<()> {
            let mut state = self.state();
            assert!(!std::mem::take(&mut state.panics), "on purpose");
            assert_eq!(state.opened, Some(state.owner), "only the owner writes");
            if state.writes == 0 && state.broken > 0 {
                state.broken -= 1;
                return Err(Error::os("no room"));
            }
            state.writes = state.writes.saturating_sub(1);
            let name = format
                .checked_sub(0xC000)
                .map_or_else(String::new, |i| state.names[i as usize].clone());
            state.on.push(Item {
                format: Format { id: format, name },
                data: Some(data.to_vec()),
            });
            Ok(())
        }
        fn register(&self, name: &str) -> Result<u32> {
            let mut state = self.state();
            let known = state
                .names
                .iter()
                .position(|n| n.eq_ignore_ascii_case(name));
            let at = known.unwrap_or_else(|| {
                state.names.push(name.into());
                state.names.len() - 1
            });
            Ok(0xC000 + at as u32)
        }
    }

    /// What a browser leaves on the clipboard.
    fn copied() -> Fake {
        Fake::with(&[
            (0, "HTML Format", Some(b"Version:0.9 <b>old</b>\0\0")),
            (CF_UNICODETEXT, "", Some(b"o\0l\0d\0\0\0")),
            (0, "Chromium internal source URL", Some(b"x")),
            (0, HISTORY, Some(&[1, 0, 0, 0])),
            (CF_LOCALE, "", Some(&[9, 4, 0, 0])),
            (CF_TEXT, "", Some(b"old\0")),
        ])
    }

    fn error<T>(result: Result<T>) -> Error {
        match result {
            Ok(_) => panic!("it went through"),
            Err(e) => e,
        }
    }

    #[test]
    fn the_old_content_comes_back_byte_for_byte_and_in_its_order() {
        let fake = copied();
        let before = fake.on();
        let mut loan = lend(&fake, "new", PATIENT).unwrap();
        assert!(loan.ours());
        assert_ne!(fake.on(), before);
        assert_eq!(loan.give_back().unwrap(), Back::Old);
        assert_eq!(fake.on(), before);
        fake.done();
        assert!(fake.state().opened.is_none());
    }

    #[test]
    fn an_empty_clipboard_is_empty_again() {
        let fake = Fake::with(&[]);
        let mut loan = lend(&fake, "new", PATIENT).unwrap();
        assert!(!fake.on().is_empty());
        assert_eq!(loan.give_back().unwrap(), Back::Old);
        assert!(fake.on().is_empty());
    }

    #[test]
    fn the_text_has_every_mark_before_it_is_there() {
        let fake = copied();
        let _loan = lend(&fake, "a\nb", PATIENT).unwrap();
        let on: Vec<(String, Vec<u8>)> = fake
            .on()
            .into_iter()
            .map(|i| (i.format.name, i.data.unwrap()))
            .collect();
        let zero = vec![0; 4];
        assert_eq!(
            on,
            [
                (EXCLUDE.to_string(), zero.clone()),
                (HISTORY.to_string(), zero.clone()),
                (CLOUD.to_string(), zero),
                (String::new(), b"a\0\r\0\n\0b\0\0\0".to_vec()),
            ]
        );
    }

    #[test]
    fn content_that_is_more_than_text_is_refused_and_nothing_is_read_or_changed() {
        // Pictures, sound, files, a palette, what its owner draws itself,
        // private and drawing numbers, and names that are not known here.
        for number in [2, 3, 8, 9, 12, 14, 15, 17, 0x80, 0x81, 0x200, 0x300] {
            let fake = Fake::with(&[
                (CF_UNICODETEXT, "", Some(b"o\0\0\0")),
                (number, "", Some(b"x")),
            ]);
            let before = fake.on();
            let e = error(lend(&fake, "new", PATIENT));
            assert_eq!(
                (e.code, e.message.as_str()),
                (ErrorCode::Refused, NOT_WHOLE)
            );
            fake.done();
            assert_eq!(fake.on(), before, "{number}");
            let state = fake.state();
            assert_eq!((state.asked.len(), state.emptied), (0, 0), "{number}");
        }
        for name in ["DataObject", "Ole Private Data", "Embed Source", "x"] {
            let fake = Fake::with(&[(0, name, Some(b"x"))]);
            assert_eq!(error(lend(&fake, "new", PATIENT)).message, NOT_WHOLE);
            fake.done();
            assert_eq!(fake.state().emptied, 0, "{name}");
        }
    }

    #[test]
    fn marked_content_is_refused_with_the_same_words() {
        for (name, data) in [
            (EXCLUDE, Some(&[1u8, 0, 0, 0][..])),
            (EXCLUDE, None),
            (IGNORE, Some(&[0, 0, 0, 0][..])),
            (IGNORE, None),
            (HISTORY, Some(&[0, 0, 0, 0][..])),
            (CLOUD, Some(&[0, 0, 0, 0][..])),
            // Marks that cannot be read.
            (HISTORY, Some(&[1][..])),
            (CLOUD, None),
            // The case of a name does not count.
            ("canincludeinclipboardhistory", Some(&[0, 0, 0, 0][..])),
        ] {
            let fake = Fake::with(&[(CF_UNICODETEXT, "", Some(b"o\0\0\0")), (0, name, data)]);
            let e = error(lend(&fake, "new", PATIENT));
            assert_eq!(
                (e.code, e.message.as_str()),
                (ErrorCode::Refused, NOT_WHOLE)
            );
            fake.done();
            assert_eq!(fake.state().emptied, 0, "{name}");

            let mark = fake.number();
            let e = error(read(&fake, mark, OPEN));
            assert_eq!((e.code, e.message.as_str()), (ErrorCode::Refused, MARKED));
            assert!(!fake.state().asked.contains(&CF_UNICODETEXT), "{name}");
        }
    }

    #[test]
    fn a_format_that_is_not_handed_over_cannot_be_kept() {
        let fake = Fake::with(&[
            (CF_UNICODETEXT, "", Some(b"o\0\0\0")),
            (0, "HTML Format", None),
        ]);
        assert_eq!(error(lend(&fake, "new", PATIENT)).message, NOT_WHOLE);
        fake.done();
        assert_eq!(fake.state().emptied, 0);

        // The one name that never has data comes back as a name.
        let fake = Fake::with(&[
            (CF_UNICODETEXT, "", Some(b"o\0\0\0")),
            (0, SMART_PASTE, None),
        ]);
        let mut loan = lend(&fake, "new", PATIENT).unwrap();
        assert_eq!(loan.give_back().unwrap(), Back::Old);
        let on = fake.on();
        assert_eq!(on.len(), 2);
        assert_eq!(on[1].format.name, SMART_PASTE);
    }

    #[test]
    fn more_than_is_kept_aside_is_refused() {
        let most = vec![0; MOST_KEPT];
        let fake = Fake::with(&[
            (CF_TEXT, "", Some(&most)),
            (CF_LOCALE, "", Some(&[9, 4, 0, 0])),
        ]);
        let refused = lend(&fake, "new", PATIENT);
        assert_eq!(error(refused).message, NOT_WHOLE);
        fake.done();
        assert_eq!(fake.state().emptied, 0);
        // The one that is too much is not even copied.
        assert_eq!(fake.state().asked, [CF_TEXT]);
    }

    /// Its size is asked first, and that much is never copied.
    #[test]
    fn what_is_too_large_is_not_copied() {
        let fake = copied();
        fake.state().sizes = vec![(CF_UNICODETEXT, MOST_KEPT + 1)];
        assert_eq!(error(lend(&fake, "new", PATIENT)).message, NOT_WHOLE);
        fake.done();
        assert_eq!(fake.state().emptied, 0);
        assert!(!fake.state().asked.contains(&CF_UNICODETEXT));

        let e = error(read(&fake, fake.number(), OPEN));
        assert_eq!((e.code, e.message.as_str()), (ErrorCode::Refused, TOO_LONG));
        assert!(!fake.state().asked.contains(&CF_UNICODETEXT));
        // One byte less, and it is read.
        fake.state().sizes = vec![(CF_UNICODETEXT, MOST_KEPT)];
        assert_eq!(read(&fake, fake.number(), OPEN).unwrap(), "old");

        // A mark is a small number. One that is not cannot be read, and
        // counts as set.
        let mark = fake.register(HISTORY).unwrap();
        fake.state().sizes = vec![(mark, MOST_KEPT)];
        fake.state().asked.clear();
        assert_eq!(error(read(&fake, fake.number(), OPEN)).message, MARKED);
        assert_eq!(fake.state().asked, [0; 0]);
    }

    #[test]
    fn a_write_that_fails_leaves_the_old_content_there() {
        for works in 0..4 {
            let fake = copied();
            let before = fake.on();
            {
                let mut state = fake.state();
                (state.writes, state.broken) = (works, 1);
            }
            assert_eq!(error(lend(&fake, "new", PATIENT)).message, "no room");
            fake.done();
            assert_eq!(fake.on(), before, "{works}");
        }
        // Both fail: that is told.
        let fake = copied();
        {
            let mut state = fake.state();
            (state.writes, state.broken) = (1, 1 + TRIES);
        }
        let e = error(lend(&fake, "new", PATIENT));
        assert!(e.message.contains("is not back"), "{}", e.message);
    }

    #[test]
    fn old_content_that_is_not_taken_is_tried_again_from_the_start() {
        const { assert!(TRIES > 1) };
        for fails in 0..=TRIES {
            for works in [0, 2] {
                let fake = copied();
                let before = fake.on();
                let mut loan = lend(&fake, "new", PATIENT).unwrap();
                {
                    let mut state = fake.state();
                    (state.writes, state.broken) = (works, fails);
                }
                let back = loan.give_back();
                if fails < TRIES {
                    assert_eq!(back.unwrap(), Back::Old, "{fails}");
                    assert_eq!(fake.on(), before, "{fails}");
                } else {
                    assert_eq!(error(back).message, "no room");
                }
                fake.done();
                // Once for our text, and once for every try.
                assert_eq!(fake.state().emptied, 1 + TRIES.min(fails + 1));
            }
        }
        // The same when our own text was not taken.
        let fake = copied();
        let before = fake.on();
        {
            let mut state = fake.state();
            (state.writes, state.broken) = (3, TRIES);
        }
        assert_eq!(error(lend(&fake, "new", PATIENT)).message, "no room");
        fake.done();
        assert_eq!(fake.on(), before);
    }

    #[test]
    fn a_panic_after_the_first_change_gives_the_old_content_back() {
        let fake = copied();
        let before = fake.on();
        fake.state().panics = true;
        assert!(lend(&fake, "new", PATIENT).is_err());
        fake.done();
        assert_eq!(fake.on(), before);
        assert_eq!(fake.state().emptied, 2);
        assert!(fake.state().opened.is_none());
    }

    #[test]
    fn what_another_program_copied_since_is_left_alone() {
        let fake = copied();
        let mut loan = lend(&fake, "new", PATIENT).unwrap();
        fake.copy(&[(CF_UNICODETEXT, "", Some(b"n\0\0\0"))]);
        let newer = fake.on();
        assert!(!loan.ours());
        assert_eq!(loan.give_back().unwrap(), Back::Newer);
        assert_eq!(fake.on(), newer);
    }

    #[test]
    fn a_loan_that_is_dropped_gives_the_old_content_back() {
        let fake = copied();
        let before = fake.on();
        drop(lend(&fake, "new", PATIENT).unwrap());
        fake.done();
        assert_eq!(fake.on(), before);
    }

    #[test]
    fn a_clipboard_that_is_in_use_is_not_waited_for_for_long() {
        let fake = copied();
        fake.state().held = true;
        let begun = Instant::now();
        assert_eq!(error(lend(&fake, "new", PATIENT)).message, "in use");
        // Giving back may wait for longer than this, lending may not.
        assert!(begun.elapsed() < PATIENCE / 2);
        fake.done();
        assert_eq!(fake.state().emptied, 0);
    }

    #[test]
    fn after_the_caller_has_left_nothing_is_written() {
        let fake = copied();
        let before = fake.on();
        fake.state().stuck = true;
        let waits = Waits {
            read: SHORT,
            ..PATIENT
        };
        let begun = Instant::now();
        let e = error(lend(&fake, "new", waits));
        assert_eq!(e.code, ErrorCode::Timeout);
        assert!(begun.elapsed() < PATIENT.write, "nothing is being written");
        // The thread may be slower than the caller, but it does start to read.
        while fake.state().asked.is_empty() {
            assert!(begun.elapsed() < AMPLE, "it never reads");
            std::thread::sleep(Duration::from_millis(1));
        }
        fake.state().stuck = false;
        fake.done();
        assert_eq!(fake.state().emptied, 0);
        assert_eq!(fake.on(), before);
    }

    #[test]
    fn old_content_that_finds_no_way_back_is_tried_again_after_the_caller_was_told() {
        let fake = copied();
        let before = fake.on();
        let waits = Waits {
            back: SHORT,
            ..PATIENT
        };
        let mut loan = lend(&fake, "new", waits).unwrap();
        fake.state().held = true;
        assert_eq!(error(loan.give_back()).code, ErrorCode::Timeout);
        assert_ne!(fake.on(), before);
        fake.state().held = false;
        fake.done();
        assert_eq!(fake.on(), before);
    }

    #[test]
    fn the_window_answers_messages_while_the_text_is_lent() {
        let fake = copied();
        let _loan = lend(&fake, "new", PATIENT).unwrap();
        let begun = Instant::now();
        while fake.state().pumped < 2 {
            assert!(begun.elapsed() < AMPLE, "never");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn lines_end_as_on_the_clipboard() {
        for (text, on) in [
            ("a\nb", "a\r\nb"),
            ("a\r\nb\r\n", "a\r\nb\r\n"),
            ("a\rb", "a\r\nb"),
            ("\n\n", "\r\n\r\n"),
            ("\u{1F600} \u{4F60}", "\u{1F600} \u{4F60}"),
            ("", ""),
        ] {
            let data = clipboard_bytes(text);
            assert_eq!(text_of(&data), on, "{text:?}");
            assert_eq!(data[data.len() - 2..], [0, 0]);
        }
        let fake = copied();
        assert_eq!(error(lend(&fake, "a\0b", PATIENT)).code, ErrorCode::Invalid);
    }

    #[test]
    fn the_text_is_read_only_while_it_is_what_was_asked_about() {
        let read = |fake: &Fake, mark| read(fake, mark, OPEN);
        let fake = copied();
        let mark = fake.number();
        assert_eq!(read(&fake, mark).unwrap(), "old");
        assert_eq!(fake.number(), mark);

        fake.copy(&[(CF_UNICODETEXT, "", Some(b"n\0\0\0"))]);
        let e = error(read(&fake, mark));
        assert_eq!((e.code, e.message.as_str()), (ErrorCode::Refused, CHANGED));

        // A picture has no text.
        fake.copy(&[(2, "", Some(b"x"))]);
        assert_eq!(read(&fake, fake.number()).unwrap(), "");
    }

    #[test]
    fn a_busy_clipboard_is_given_up_before_the_caller_leaves() {
        assert!(OPEN_WAIT < Waits::DEFAULT.read && PATIENCE > Waits::DEFAULT.back);
        assert!(OPEN_WAIT.as_millis() < u128::from(deskhawk_core::MAX_CLIPBOARD_MS));
    }
}
