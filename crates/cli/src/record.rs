//! Reading the files that DeskHawk keeps, and those of an agent program that
//! it edits.
//!
//! Another program can put something else in the place of such a file. On
//! macOS and Linux to open a named pipe waits until somebody writes to it, so
//! every command would hang, and a device can give bytes without an end. There
//! only a regular file is read, or a link to one, and only up to a bound. All
//! else is an error at once, and each caller says what that means: a stop, a
//! limit that allows nothing.
//!
//! On Windows a named pipe is not made in a folder but in a place of its own,
//! and there all is read as before.

use std::fs;
use std::io::{self, Read as _};
use std::path::Path;

/// Most bytes of a record of DeskHawk's own. The longest limit that it writes
/// has 32 names of 64 characters.
pub(crate) const MOST: u64 = 64 * 1024;

/// Read a record of DeskHawk's own, the stop or the limit. When something is
/// there that cannot be read, `meaning` is what follows from it. On macOS and
/// Linux that is said on stderr, once for each record.
///
/// [`io::ErrorKind::NotFound`] is for nothing at all there. On Windows it can
/// also be a link that leads to nothing.
pub(crate) fn read_record(path: &Path, meaning: &str) -> io::Result<String> {
    let text = read_file(path, MOST).and_then(|bytes| {
        String::from_utf8(bytes).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            )
        })
    });
    #[cfg(unix)]
    let text = text.map_err(|e| match e.kind() {
        io::ErrorKind::NotFound
            if fs::symlink_metadata(path).is_ok_and(|now| now.file_type().is_symlink()) =>
        {
            io::Error::other("it is a link that leads to nothing")
        }
        _ => e,
    });
    if let Err(e) = &text {
        if e.kind() != io::ErrorKind::NotFound {
            report_once(path, e, meaning);
        }
    }
    text
}

/// Read a whole file of at most `most` bytes.
pub(crate) fn read_file(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    read_open(&mut open_to_read(path)?, most)
}

/// Read the rest of an open file, which may have at most `most` bytes.
pub(crate) fn read_open(file: &mut fs::File, most: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if cfg!(not(unix)) {
        file.read_to_end(&mut bytes)?;
        return Ok(bytes);
    }
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        let size = match most >> 20 {
            0 => format!("{} KiB", most >> 10),
            mib => format!("{mib} MiB"),
        };
        return Err(io::Error::other(format!("it is larger than {size}")));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn open_to_read(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let regular = |now: fs::Metadata| match now.is_file() {
        true => Ok(()),
        false => Err(io::Error::other("it is not a regular file")),
    };
    // Before it is opened, because to open a device can already do something.
    regular(fs::metadata(path)?)?;
    // And after, because something else can be there by then. Without
    // `O_NONBLOCK` a named pipe would hold the caller in between.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    regular(file.metadata()?)?;
    Ok(file)
}

#[cfg(not(unix))]
fn open_to_read(path: &Path) -> io::Result<fs::File> {
    fs::File::open(path)
}

/// Say on stderr that the file at `path` cannot be used, and what follows from
/// it. The host looks at its records four times a second, so each path is
/// named once in the life of this program. On Windows nothing is said.
pub(crate) fn report_once(path: &Path, why: &io::Error, meaning: &str) {
    #[cfg(unix)]
    {
        use std::collections::BTreeSet;
        use std::sync::Mutex;
        static SAID: Mutex<BTreeSet<std::path::PathBuf>> = Mutex::new(BTreeSet::new());
        let mut said = SAID.lock().unwrap_or_else(|p| p.into_inner());
        if said.insert(path.to_path_buf()) {
            crate::warn(&format!("cannot use {}: {why}; {meaning}", path.display()));
        }
    }
    #[cfg(not(unix))]
    let _ = (path, why, meaning);
}

#[cfg(all(test, unix))]
#[path = "record_tests.rs"]
mod tests;
