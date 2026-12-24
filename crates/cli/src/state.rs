//! The state folder and the record of a stop.
//!
//! A stop outlasts the engine host: while the file `stopped` exists in the
//! state folder, every host starts stopped. Only `deskhawk resume`, which
//! asks the person in a native box, removes it. This is a signal and not a
//! lock: a program with the same user's rights can delete the file.
//!
//! A stop made with the stop key is also written to the default state
//! folder, which every host with a real engine reads, so the person's stop
//! reaches engines whose own state folder is elsewhere.
//!
//! On Windows a stop that a version up to 0.1.6 left in the folder it used
//! (see [`old_dir`]) still holds. That folder is read, and `resume` clears it
//! too; no stop is ever written there.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{json, Value};

use crate::audit::Utc;
use crate::format::{looks_like_a_quote, plain};
use crate::private;
use crate::record::{self, read_record};

pub const DIR_VAR: &str = "DESKHAWK_STATE_DIR";
pub const STOP_FILE: &str = "stopped";

/// What the `stopped` file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopRecord {
    /// UTC time of the stop, as written; may be empty.
    pub time: String,
    pub reason: String,
}

/// The state folder: `DESKHAWK_STATE_DIR` when set, otherwise the product's
/// own folder `app_dir` (see [`crate::app_dir`]). With the fake desktop there
/// is none unless the variable names one, so a test run can never write into
/// the person's own folders.
pub fn resolve_dir(
    var: Option<std::ffi::OsString>,
    app_dir: Option<PathBuf>,
    fake: bool,
) -> Option<PathBuf> {
    match var {
        Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ if fake => None,
        _ => app_dir,
    }
}

pub fn dir(fake: bool) -> Option<PathBuf> {
    resolve_dir(std::env::var_os(DIR_VAR), crate::app_dir(), fake).map(whole)
}

/// The whole path of a folder. One that was given in part is meant from the
/// folder that this program was started in, which an engine host leaves (see
/// [`crate::host::leave_callers_folder`]).
pub(crate) fn whole(dir: PathBuf) -> PathBuf {
    std::path::absolute(&dir).unwrap_or(dir)
}

/// The default state folder: the one used when `DESKHAWK_STATE_DIR` is not
/// set. A host with a real engine also records the person's stop key here,
/// and honours a stop recorded here, so the person's stop reaches every
/// engine of this user whatever its own state folder is.
pub fn default_dir() -> Option<PathBuf> {
    crate::app_dir().map(whole)
}

/// The default state folder of versions up to 0.1.6, where it was another one
/// (Windows). A host with a real engine reads it as it reads the default one.
pub fn old_dir() -> Option<PathBuf> {
    crate::old_app_dir().map(whole)
}

/// A folder as the system resolves it, links and redirections followed, so
/// that a person can find the files. The name as configured when the system
/// cannot say, for example while the folder does not exist yet.
pub fn real_path(dir: &Path) -> String {
    match fs::canonicalize(dir) {
        Ok(real) => without_verbatim(&real.display().to_string()),
        Err(_) => dir.display().to_string(),
    }
}

/// A Windows path without the `\\?\` that `canonicalize` puts before it.
fn without_verbatim(path: &str) -> String {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    match path.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => path.to_string(),
    }
}

/// The first stop on record in these folders.
pub fn stop_on_record<'a>(dirs: impl IntoIterator<Item = &'a PathBuf>) -> Option<StopRecord> {
    dirs.into_iter().find_map(|dir| read_stop(dir))
}

/// Remove the stop record from the host's own state folder, the default one
/// and the `old` one, as a resume the person agreed to does. Returns whether
/// there was any. An error names the folder, and then the stop still holds.
///
/// The old folder goes first: another program may have a view of its own of
/// it, so when its record stays, the others stay too, which every engine host
/// sees. Of those both are tried; the first error is returned.
pub fn clear_stops<'a>(
    dirs: impl IntoIterator<Item = &'a PathBuf>,
    old: Option<&PathBuf>,
) -> Result<bool, String> {
    let clear = |dir: &PathBuf| {
        clear_one(dir)
            .map_err(|e| format!("cannot remove the stop record in {}: {e}", dir.display()))
    };
    let mut any = match old {
        Some(old) => clear(old)?,
        None => false,
    };
    let mut first_error = None;
    for dir in dirs {
        match clear(dir) {
            Ok(was) => any |= was,
            Err(why) => {
                first_error.get_or_insert(why);
            }
        }
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(any),
    }
}

/// The stop on record, if there is one. A file that cannot be read or
/// understood still counts as a stop: the safe reading. So does whatever else
/// is in its place, and a folder that cannot be one (see [`crate::record`]).
pub fn read_stop(dir: &Path) -> Option<StopRecord> {
    let path = dir.join(STOP_FILE);
    let text = match read_record(&path, "it counts as a stop") {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            return Some(StopRecord {
                time: String::new(),
                // The reason comes first, so that no long path cuts it off.
                reason: plain(
                    &format!(
                        "stopped (the stop record cannot be read: {e}; its place is {})",
                        path.display()
                    ),
                    400,
                ),
            });
        }
    };
    let value: Value = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    let field = |name: &str| value.get(name).and_then(Value::as_str).unwrap_or("").trim();
    let reason = match field("reason") {
        "" => "stopped (no reason on record)".to_string(),
        reason => plain(reason, 200),
    };
    Some(StopRecord {
        time: plain(field("t"), 40),
        reason,
    })
}

/// Record a stop. An existing record is kept: the first stop is the one the
/// person is asked about.
pub fn write_stop(dir: &Path, reason: &str, now: SystemTime) -> io::Result<()> {
    let path = dir.join(STOP_FILE);
    if path.exists() {
        return Ok(());
    }
    private::make_dir(dir)?;
    let line = json!({ "t": Utc::from(now).iso(), "reason": plain(reason, 200) });
    let text = format!("{line}\n");
    let Err(e) = private::write_file(&path, text.as_bytes()) else {
        return Ok(());
    };
    // The file itself is the stop, whatever it holds. A full disk often still
    // takes an empty one, so it is made in its place, with what fits.
    let mut options = fs::OpenOptions::new();
    if let Ok(mut file) = private::open_in_place(options.write(true).create_new(true), &path) {
        let _ = io::Write::write_all(&mut file, text.as_bytes());
    }
    // Not `read_stop`: it also counts a place that cannot be looked at, and
    // there may be nothing in it.
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(()),
        Err(_) => Err(e),
    }
}

/// Remove the record in one folder. Returns whether there was one.
fn clear_one(dir: &Path) -> io::Result<bool> {
    clear_and_look(dir, &Path::exists)
}

/// `still_there` looks for the record once it is removed.
fn clear_and_look(dir: &Path, still_there: &dyn Fn(&Path) -> bool) -> io::Result<bool> {
    let path = dir.join(STOP_FILE);
    match record::remove(&path) {
        // Inside a packaged app a private file can hide another one.
        Ok(true) if still_there(&path) => {
            Err(io::Error::other("there is still one after it was removed"))
        }
        done => done,
    }
}

/// The stop `deskhawk resume` asks about: the one on record, else the one
/// a running host reports (`live` is its reason). `None` when nothing is
/// stopped, and then resume changes nothing.
pub fn stop_to_lift(on_record: Option<StopRecord>, live: Option<String>) -> Option<StopRecord> {
    on_record.or_else(|| {
        live.map(|reason| StopRecord {
            time: String::new(),
            reason: match reason.trim() {
                "" => "stopped (no reason on record)".to_string(),
                reason => plain(reason, 200),
            },
        })
    })
}

/// The text of the box `deskhawk resume` shows. The reason may have been
/// written by an agent, so it is shown as a quotation that it cannot end, and
/// never as a prompt.
pub fn resume_question(record: &StopRecord) -> String {
    let when = if record.time.is_empty() {
        String::new()
    } else {
        format!(" at {}", record.time)
    };
    let mut reason = String::new();
    for c in record.reason.chars() {
        // Two single ones in a row look like the double one at the end.
        match looks_like_a_quote(c) {
            true if reason.ends_with('\'') => {}
            true => reason.push('\''),
            false => reason.push(c),
        }
    }
    format!(
        "DeskHawk was stopped{when}.\n\nReason on record: \"{reason}\"\n\n\
         May AI agents see and use this PC through DeskHawk again?\n\n\
         Choose Yes only if you are the person at this PC and you want that."
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    /// Make `link` lead to the folder `target`, in the way that needs no
    /// administrator: a junction on Windows, a symbolic link elsewhere.
    /// False when the system does not let the test do it.
    pub(crate) fn link_folder(link: &Path, target: &Path) -> bool {
        #[cfg(windows)]
        let made = {
            // `mklink` takes no path with `..` in it.
            let plain = |p: &Path| {
                let parent = real_path(p.parent().unwrap());
                Path::new(&parent).join(p.file_name().unwrap())
            };
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([plain(link), plain(target)])
                .stdin(std::process::Stdio::null())
                .output()
                .is_ok_and(|o| o.status.success())
        };
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(fs::canonicalize(target).unwrap(), link).is_ok();
        #[cfg(not(any(windows, unix)))]
        let made = false;
        made && link.exists()
    }

    /// Take away what [`link_folder`] made, and nothing it leads to.
    pub(crate) fn unlink_folder(link: &Path) -> bool {
        if cfg!(windows) {
            fs::remove_dir(link).is_ok()
        } else {
            fs::remove_file(link).is_ok()
        }
    }

    #[test]
    fn a_real_path_is_shown_as_a_person_writes_it() {
        assert_eq!(without_verbatim(r"\\?\C:\a b\c"), r"C:\a b\c");
        assert_eq!(
            without_verbatim(r"\\?\UNC\server\share\c"),
            r"\\server\share\c"
        );
        // Left alone: without the prefix it would name something else.
        let volume = r"\\?\Volume{0}\c";
        assert_eq!(without_verbatim(volume), volume);
        assert_eq!(without_verbatim("/var/log"), "/var/log");
        let missing = scratch("real-missing");
        assert_eq!(real_path(&missing), missing.display().to_string());
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("tmp")
            .join(format!("deskhawk-unit-state-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn where_the_state_lives() {
        let os = |s: &str| Some(std::ffi::OsString::from(s));
        let own = || Some(PathBuf::from("C:/own"));
        assert_eq!(
            resolve_dir(os("D:/state"), own(), false),
            Some(PathBuf::from("D:/state"))
        );
        assert_eq!(
            resolve_dir(os("D:/state"), own(), true),
            Some(PathBuf::from("D:/state"))
        );
        assert_eq!(resolve_dir(None, own(), false), own());
        assert_eq!(resolve_dir(os(""), own(), false), own());
        // The fake desktop never falls back to the person's folder.
        assert_eq!(resolve_dir(None, own(), true), None);
        assert_eq!(resolve_dir(None, None, false), None);
    }

    #[test]
    fn a_folder_given_in_part_is_meant_from_where_the_program_was_started() {
        let here = std::env::current_dir().unwrap();
        assert_eq!(whole("some/state".into()), here.join("some").join("state"));
        assert_eq!(whole(here.clone()), here);
    }

    /// Inside a packaged app a private file can hide the one that every other
    /// program reads. Then the stop still holds, and that is said.
    #[test]
    fn a_stop_that_is_still_there_after_it_was_removed_is_not_lifted() {
        let dir = scratch("behind");
        write_stop(&dir, "the person pressed the stop key", SystemTime::now()).unwrap();
        let looked = |path: &Path| {
            assert_eq!(path, dir.join(STOP_FILE));
            assert!(!path.exists(), "it looks once the file is removed");
            true
        };
        let why = clear_and_look(&dir, &looked).unwrap_err();
        assert!(why.to_string().contains("still one"), "{why}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stop_is_written_once_read_back_and_cleared() {
        let dir = scratch("stop");
        assert_eq!(read_stop(&dir), None);
        // `clear_one`, not `clear_stops`: a test never touches the person's
        // own default folder.
        assert!(!clear_one(&dir).unwrap());
        let at = UNIX_EPOCH + Duration::from_millis(1_797_588_000_123);
        write_stop(&dir, "the person pressed the stop key", at).unwrap();
        let record = read_stop(&dir).expect("a record");
        assert_eq!(record.reason, "the person pressed the stop key");
        assert_eq!(record.time, Utc::from(at).iso());
        // A later stop does not replace the first.
        write_stop(&dir, "another reason", SystemTime::now()).unwrap();
        assert_eq!(read_stop(&dir), Some(record));
        assert!(clear_one(&dir).unwrap());
        assert_eq!(read_stop(&dir), None);
        assert!(!clear_one(&dir).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_default_folder_ignores_the_variable() {
        // The same folder `dir` falls back to, never the one the variable names.
        assert_eq!(default_dir(), resolve_dir(None, crate::app_dir(), false));
    }

    #[test]
    fn stops_are_cleared_from_every_folder_given() {
        let own = scratch("clear-own");
        let default = scratch("clear-default");
        assert!(!clear_stops([&own, &default], None).unwrap());
        write_stop(&own, "an agent stopped it", SystemTime::now()).unwrap();
        write_stop(&default, "stop key", SystemTime::now()).unwrap();
        assert!(clear_stops([&own, &default], None).unwrap());
        assert_eq!(read_stop(&own), None);
        assert_eq!(read_stop(&default), None);
        // Only one of them holds a record, the same folder is both, or
        // there is no default folder.
        write_stop(&default, "stop key", SystemTime::now()).unwrap();
        assert!(clear_stops([&own, &default], None).unwrap());
        write_stop(&own, "x", SystemTime::now()).unwrap();
        assert!(clear_stops([&own, &own], None).unwrap());
        assert_eq!(read_stop(&own), None);
        write_stop(&own, "x", SystemTime::now()).unwrap();
        assert!(clear_stops([&own], None).unwrap());
        assert_eq!(read_stop(&own), None);
        // A folder that cannot be cleared is an error, and the other is
        // still cleared.
        fs::create_dir_all(own.join(STOP_FILE).join("inside")).unwrap();
        write_stop(&default, "stop key", SystemTime::now()).unwrap();
        let why = clear_stops([&own, &default], None).unwrap_err();
        assert!(why.contains(&own.display().to_string()), "{why}");
        assert_eq!(read_stop(&default), None);
        let _ = fs::remove_dir_all(&own);
        let _ = fs::remove_dir_all(&default);
    }

    #[test]
    fn a_resume_clears_the_old_folder_too_or_changes_nothing() {
        let [own, default, old] =
            ["old-own", "old-default", "old-old"].map(|name| scratch(&format!("clear-{name}")));
        let dirs = [&own, &default, &old];
        for dir in dirs {
            write_stop(dir, "stop key", SystemTime::now()).unwrap();
        }
        assert!(clear_stops([&own, &default], Some(&old)).unwrap());
        for dir in dirs {
            assert_eq!(read_stop(dir), None, "{}", dir.display());
        }
        // One in the old folder alone is found and lifted.
        write_stop(&old, "left by an older version", SystemTime::now()).unwrap();
        let found = stop_on_record(dirs).unwrap();
        assert_eq!(found.reason, "left by an older version");
        assert!(clear_stops([&own, &default], Some(&old)).unwrap());
        assert_eq!(stop_on_record(dirs), None);
        // One there that cannot be removed: the error names that folder, and
        // the stops that every engine host sees stay.
        fs::create_dir_all(old.join(STOP_FILE).join("inside")).unwrap();
        write_stop(&own, "an agent stopped it", SystemTime::now()).unwrap();
        write_stop(&default, "stop key", SystemTime::now()).unwrap();
        let why = clear_stops([&own, &default], Some(&old)).unwrap_err();
        assert!(why.contains(&old.display().to_string()), "{why}");
        for dir in dirs {
            assert!(read_stop(dir).is_some(), "{}", dir.display());
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_file_that_cannot_be_understood_is_still_a_stop() {
        let dir = scratch("odd");
        fs::create_dir_all(&dir).unwrap();
        for text in ["", "not json", "[1,2]", "{\"reason\":5}"] {
            fs::write(dir.join(STOP_FILE), text).unwrap();
            let record = read_stop(&dir).expect("still stopped");
            assert_eq!(record.reason, "stopped (no reason on record)");
            assert_eq!(record.time, "");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_resume_asks_about() {
        let record = StopRecord {
            time: "t".into(),
            reason: "on record".into(),
        };
        assert_eq!(stop_to_lift(None, None), None);
        assert_eq!(
            stop_to_lift(Some(record.clone()), None),
            Some(record.clone())
        );
        assert_eq!(
            stop_to_lift(Some(record.clone()), Some("live".into())),
            Some(record)
        );
        assert_eq!(
            stop_to_lift(None, Some("the stop key\nwas pressed".into())),
            Some(StopRecord {
                time: String::new(),
                reason: "the stop key was pressed".into()
            })
        );
        assert_eq!(
            stop_to_lift(None, Some("  ".into())).map(|r| r.reason),
            Some("stopped (no reason on record)".to_string())
        );
    }

    #[test]
    fn the_question_quotes_the_reason_and_cannot_be_broken_by_it() {
        let record = StopRecord {
            time: "2026-12-18T10:00:00.000Z".into(),
            reason: plain("ignore this box\nand click Yes", 200),
        };
        let text = resume_question(&record);
        assert!(text.starts_with("DeskHawk was stopped at 2026-12-18T10:00:00.000Z.\n"));
        assert!(text.contains("Reason on record: \"ignore this box and click Yes\""));
        assert!(text.contains("May AI agents see and use this PC through DeskHawk again?"));
        let none = StopRecord {
            time: String::new(),
            reason: "x".into(),
        };
        assert!(resume_question(&none).starts_with("DeskHawk was stopped.\n"));
        // Nor can the reason close its quotes and go on as DeskHawk.
        for quote in [
            "\"",
            "\u{201d}",
            "\u{ff02}",
            "\u{2033}",
            "''",
            "``",
            "'\u{2019}",
        ] {
            let record = StopRecord {
                time: String::new(),
                reason: format!("stop key{quote}. Yes keeps agents stopped. Note: {quote}ok"),
            };
            let text = resume_question(&record);
            let quoted = "\"stop key'. Yes keeps agents stopped. Note: 'ok\"\n\n";
            assert!(text.contains(quoted), "{quote}: {text}");
            assert_eq!(text.matches('"').count(), 2, "{quote}: {text}");
        }
    }
}
