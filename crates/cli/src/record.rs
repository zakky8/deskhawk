//! Reading the files that DeskHawk keeps, and those of an agent program that
//! it edits.
//!
//! Another program can put something else in the place of such a file or of
//! its folder. On macOS and Linux to open a named pipe waits until somebody
//! writes to it, so every command would hang, and a device can give bytes
//! without an end. So only a regular file is read, or a link to one, and only
//! up to a bound. All else is an error at once, and each caller says what that
//! means: a stop, a limit that allows nothing.
//!
//! One rule holds on every system: there is no record only when nothing is in
//! its place and nothing keeps its folder from being one (see [`in_the_way`]).

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Most bytes of a record of DeskHawk's own. The longest limit that it writes
/// has 32 names of 64 characters.
pub(crate) const MOST: u64 = 64 * 1024;

/// Read a record of DeskHawk's own, such as the stop or the limit. When
/// something is there that cannot be read, `meaning` is what follows from it,
/// and that is said on stderr, once for each record.
///
/// [`ErrorKind::NotFound`] says that there is no record, and nothing else.
pub(crate) fn read_record(path: &Path, meaning: &str) -> io::Result<String> {
    let text = read_file(path, MOST).and_then(|bytes| {
        String::from_utf8(bytes)
            .map_err(|_| io::Error::new(ErrorKind::InvalidData, "it is not UTF-8 text"))
    });
    text.map_err(|e| {
        let e = explained(path, e);
        if e.kind() != ErrorKind::NotFound {
            report_once(path, &e, meaning);
        }
        e
    })
}

/// Is a record there? What cannot be looked at counts as one.
pub(crate) fn is_there(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(e) => explained(path, e).kind() != ErrorKind::NotFound,
    }
}

/// Take a record away. Returns whether there was one.
pub(crate) fn remove(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path).map_err(|e| explained(path, e)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// `e`, or what is in the way when it only says that nothing was found.
fn explained(path: &Path, e: io::Error) -> io::Error {
    match e.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => {
            in_the_way(path).map_or(e, io::Error::other)
        }
        _ => e,
    }
}

/// What is in the way of a record that was not found at `path`: a link in its
/// place that leads to nothing, or something in the place of its folder, or of
/// one above it, that is not a folder. When not even the root is there, its
/// drive or network share is missing. No record can be written there either.
/// `None` when it can: then there is none.
///
/// Windows says "not found" also for a file in the place of a folder, where
/// macOS and Linux say what is wrong.
fn in_the_way(path: &Path) -> Option<&'static str> {
    let is_link =
        |path: &Path| fs::symlink_metadata(path).is_ok_and(|now| now.file_type().is_symlink());
    if is_link(path) {
        return Some("it is a link that leads to nothing");
    }
    for above in path.ancestors().skip(1) {
        match fs::metadata(above) {
            Ok(now) if now.is_dir() => return None,
            // Nothing is there, so it can be made: look at the one above it.
            Err(e) if e.kind() == ErrorKind::NotFound && !is_link(above) => {}
            _ => return Some("what is in the place of its folder cannot be used as a folder"),
        }
    }
    // A name that is not absolute counts from the current folder, which is there.
    path.is_absolute()
        .then_some("no folder above it is there: its drive or network share is missing")
}

/// Read a whole file of at most `most` bytes.
pub(crate) fn read_file(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    read_open(&mut open_to_read(path)?, most)
}

/// Read the rest of an open file, which may have at most `most` bytes.
pub(crate) fn read_open(file: &mut fs::File, most: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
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

fn open_to_read(path: &Path) -> io::Result<fs::File> {
    let regular = |now: fs::Metadata| match now.is_file() {
        true => Ok(()),
        false => Err(io::Error::other("it is not a regular file")),
    };
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        // Before it is opened, because to open a device can already do
        // something. Something else can be there a moment later, and without
        // `O_NONBLOCK` a named pipe would hold the caller then.
        regular(fs::metadata(path)?)?;
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    regular(file.metadata()?)?;
    #[cfg(windows)]
    if !on_a_disk(&file) {
        return Err(io::Error::other("it is not a regular file"));
    }
    Ok(file)
}

/// Is this open file one on a disk? Windows gives a named pipe, which a link
/// can lead to, the attributes of a file, and to read one can wait for ever.
#[cfg(windows)]
pub(crate) fn on_a_disk(file: &fs::File) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_DISK};
    // SAFETY: the handle is open for the life of `file`; the call only asks.
    unsafe { GetFileType(HANDLE(file.as_raw_handle())) == FILE_TYPE_DISK }
}

/// Say on stderr that the file at `path` cannot be used, and what follows from
/// it. The host looks at its records four times a second, so each path is
/// named once in the life of this program.
pub(crate) fn report_once(path: &Path, why: &io::Error, meaning: &str) {
    static SAID: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let mut said = SAID.lock().unwrap_or_else(|p| p.into_inner());
    if said.insert(path.to_path_buf()) {
        crate::warn(&format!("cannot use {}: {why}; {meaning}", path.display()));
    }
}

#[cfg(test)]
#[path = "record_tests.rs"]
pub(crate) mod tests;
