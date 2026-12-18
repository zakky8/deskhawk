//! The clipboard, as Unicode text (`CF_UNICODETEXT`).

use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

use crate::{winerr, Error, Result};

const CF_UNICODETEXT: u32 = 13;
/// Only one program can have the clipboard open. Others hold it for a moment
/// at a time, so a few short tries get through.
const OPEN_TRIES: u32 = 10;
const OPEN_WAIT: Duration = Duration::from_millis(20);

/// The open clipboard. Closed when dropped.
struct Clipboard;

impl Clipboard {
    fn open() -> Result<Clipboard> {
        let mut last = None;
        for attempt in 0..OPEN_TRIES {
            if attempt > 0 {
                std::thread::sleep(OPEN_WAIT);
            }
            // SAFETY: no owner window is given; the matching close is in Drop.
            match unsafe { OpenClipboard(None) } {
                Ok(()) => return Ok(Clipboard),
                Err(e) => last = Some(e),
            }
        }
        Err(match last {
            Some(e) => winerr::os("the clipboard is in use by another program", &e),
            None => Error::os("the clipboard could not be opened"),
        })
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard in `open`.
        let _ = unsafe { CloseClipboard() };
    }
}

/// The text on the clipboard, or an empty string when it holds no text.
pub fn clipboard_text() -> Result<String> {
    let _clipboard = Clipboard::open()?;
    // SAFETY: plain query while the clipboard is open.
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_err() {
        return Ok(String::new());
    }
    // SAFETY: the clipboard is open; the handle belongs to the clipboard and
    // stays valid until it is closed, which is after this function's last use.
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) }
        .map_err(|e| winerr::os("reading the clipboard", &e))?;
    let memory = HGLOBAL(handle.0);
    // SAFETY: `memory` is a global memory handle from the clipboard.
    let start = unsafe { GlobalLock(memory) } as *const u16;
    if start.is_null() {
        return Err(winerr::last("reading the clipboard"));
    }
    // SAFETY: the block is locked and `GlobalSize` bytes long; only whole
    // UTF-16 units inside it are read, up to the first NUL.
    let text = unsafe {
        let units = std::slice::from_raw_parts(start, GlobalSize(memory) / 2);
        let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..len])
    };
    // SAFETY: balances the lock above.
    let _ = unsafe { GlobalUnlock(memory) };
    Ok(text)
}

/// Replace the clipboard's content with this text. The text is stored as it
/// is given; line ends are not changed.
pub fn set_clipboard_text(text: &str) -> Result<()> {
    if text.contains('\0') {
        return Err(Error::invalid(
            "clipboard text cannot contain a NUL character",
        ));
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: a plain allocation; freed below unless the clipboard takes it.
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) }
        .map_err(|e| winerr::os("allocating clipboard memory", &e))?;
    let free = |memory: HGLOBAL| {
        // SAFETY: the block is ours: the clipboard did not take it.
        let _ = unsafe { GlobalFree(Some(memory)) };
    };

    // SAFETY: `memory` was just allocated with room for `wide.len()` units.
    let copied = unsafe {
        let dest = GlobalLock(memory) as *mut u16;
        if dest.is_null() {
            false
        } else {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dest, wide.len());
            let _ = GlobalUnlock(memory);
            true
        }
    };
    if !copied {
        let err = winerr::last("writing clipboard memory");
        free(memory);
        return Err(err);
    }

    let clipboard = match Clipboard::open() {
        Ok(c) => c,
        Err(e) => {
            free(memory);
            return Err(e);
        }
    };
    // SAFETY: the clipboard is open on this thread. On success the system owns
    // `memory`; on failure it is still ours and is freed.
    let stored = unsafe {
        EmptyClipboard().and_then(|_| SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0))))
    };
    drop(clipboard);
    match stored {
        Ok(_) => Ok(()),
        Err(e) => {
            free(memory);
            Err(winerr::os("writing the clipboard", &e))
        }
    }
}
