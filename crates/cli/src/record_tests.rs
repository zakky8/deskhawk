//! What stands in the place of a file that DeskHawk reads need not be a file.
//! Each read here is made in a thread with a time limit, so that one that
//! waits fails its test and does not hold it.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(unix)]
pub(crate) use places::{named_pipe, soon};

use super::in_the_way;
use crate::confirm::{self, Confirm};
use crate::limit::{read_limit, write_limit, Allowed, LIMIT_FILE};
use crate::question::{Pace, FILE};
use crate::skill;
use crate::state::{clear_stops, read_stop, write_stop, STOP_FILE};

/// A new folder of this test.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("deskhawk-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Make `link` lead to the file `target`. Windows can refuse that to this
/// account. Then this is false, and it says that the test is skipped.
pub(crate) fn link_file(link: &Path, target: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    match made {
        Ok(()) => true,
        Err(e) if cfg!(windows) => {
            skipped(&format!("no link could be made: {e}"));
            false
        }
        Err(e) => panic!("no link could be made: {e}"),
    }
}

/// Call `write` for a second, while a thread puts by turns a file with the
/// text `text` and a link to `target` in the place `place`. Nothing may come
/// through the link, also when it comes between a look at the place and the
/// opening of it.
pub(crate) fn never_through_a_link(place: &Path, target: &Path, text: &str, write: &dyn Fn()) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    fs::write(target, text).unwrap();
    let next = place.with_extension("next");
    if !link_file(&next, target) {
        return;
    }
    let done = AtomicBool::new(false);
    let links = std::thread::scope(|scope| {
        let swaps = scope.spawn(|| {
            let mut links = 0;
            while !done.load(Ordering::Relaxed) {
                // Windows can refuse one of these while the place is open.
                links += u32::from(fs::rename(&next, place).is_ok());
                let _ = fs::remove_file(&next);
                if fs::write(&next, text).is_ok() {
                    let _ = fs::rename(&next, place);
                }
                let _ = fs::remove_file(&next);
                link_file(&next, target);
            }
            links
        });
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(1)
            && fs::read_to_string(target).is_ok_and(|now| now == text)
        {
            write();
        }
        done.store(true, Ordering::Relaxed);
        swaps.join().unwrap()
    });
    assert_eq!(fs::read_to_string(target).unwrap(), text, "{links} links");
    assert!(links > 0, "no link was ever in the place");
}

/// Say that this test, or the rest of it, did not run. Written to stderr
/// itself, because what `eprintln` prints is not shown when a test passes.
fn skipped(why: &str) {
    use std::io::Write as _;
    let test = std::thread::current();
    let name = test.name().unwrap_or("a test");
    let _ = writeln!(std::io::stderr(), "SKIPPED (in part) {name}: {why}");
}

/// A record is read to a bound only, and one that is longer counts as one
/// that cannot be read. The longest that is taken is read whole.
#[test]
fn a_record_that_is_too_large_is_not_read() {
    const MOST: usize = 64 * 1024;
    let dir = folder("rec-large");
    let padded = |text: &str, len: usize| format!("{text}{}", " ".repeat(len - text.len()));
    let stop = r#"{"t":"now","reason":"why"}"#;
    let limit = r#"{"t":"now","apps":["notes"]}"#;
    let notes = Allowed::Apps(BTreeSet::from(["notes".to_string()]));
    fs::write(dir.join(STOP_FILE), padded(stop, MOST)).unwrap();
    fs::write(dir.join(LIMIT_FILE), padded(limit, MOST)).unwrap();
    assert_eq!(read_stop(&dir).unwrap().reason, "why");
    assert_eq!(read_limit(&dir), notes);
    fs::write(dir.join(STOP_FILE), padded(stop, MOST + 1)).unwrap();
    fs::write(dir.join(LIMIT_FILE), padded(limit, MOST + 1)).unwrap();
    let why = read_stop(&dir).unwrap().reason;
    assert!(why.contains("larger than 64 KiB"), "{why}");
    match read_limit(&dir) {
        Allowed::Unreadable(why) => assert!(why.contains("larger than 64 KiB"), "{why}"),
        other => panic!("{other:?}"),
    }

    // The list of questions, as for one that is broken: a new one is begun.
    let pace = || Pace::new(Some(dir.clone()));
    assert_eq!(pace().ask("a title", || Ok(false)), Ok(false));
    let list = fs::read_to_string(dir.join(FILE)).unwrap();
    fs::write(dir.join(FILE), padded(&list, MOST)).unwrap();
    assert!(pace().may_ask("a title").is_err());
    fs::write(dir.join(FILE), padded(&list, MOST + 1)).unwrap();
    assert!(pace().may_ask("a title").is_ok());
    assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), "[]\n");

    // The files of an agent program are the person's own and may be longer.
    let own = dir.join("CLAUDE.md");
    fs::write(&own, padded("Be brief.", MOST + 1)).unwrap();
    assert_eq!(skill::set_prefer(&own, true), Ok(skill::Preferred::Added));
    let file = fs::File::create(&own).unwrap();
    file.set_len(16 * 1024 * 1024 + 1).unwrap();
    let why = skill::set_prefer(&own, true).unwrap_err();
    assert!(why.contains("larger than 16 MiB"), "{why}");
    let _ = fs::remove_dir_all(&dir);
}

/// It is said once in each program, however often the record is read. The
/// test runs again in a process of its own, whose stderr it reads.
#[test]
fn a_record_that_is_not_read_is_reported_once() {
    const DIR: &str = "DESKHAWK_TEST_NOT_A_RECORD";
    if let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) {
        for _ in 0..3 {
            assert!(read_stop(&dir).is_some());
            assert!(read_limit(&dir).is_limited());
            let _ = Pace::new(Some(dir.clone())).may_ask("a title");
        }
        return;
    }
    let dir = folder("rec-said");
    for name in [STOP_FILE, LIMIT_FILE, FILE] {
        fs::create_dir(dir.join(name)).unwrap();
    }
    let test = "record::tests::a_record_that_is_not_read_is_reported_once";
    let done = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env(DIR, &dir)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{said}");
    for (name, meaning) in [
        (STOP_FILE, "counts as a stop"),
        (LIMIT_FILE, "nothing is allowed"),
        (FILE, "the pause after a question"),
    ] {
        let path = dir.join(name).display().to_string();
        let lines: Vec<_> = said.lines().filter(|l| l.contains(&path)).collect();
        assert_eq!(lines.len(), 1, "{name}: {said}");
        assert!(lines[0].contains(meaning), "{said}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// All three records in `dir` read as the strict side, the stop for the reason
/// `why`, and none can be written or counts as taken away.
fn reads_as_the_strict_side(dir: &PathBuf, why: &str) {
    let (shown, now) = (dir.display(), SystemTime::now());
    let reason = read_stop(dir).map(|stop| stop.reason).unwrap_or_default();
    assert!(reason.contains(why), "{shown}: {reason}");
    let path = dir.join(STOP_FILE).display().to_string();
    assert!(reason.contains(&path), "{path}: {reason}");
    let limit = read_limit(dir);
    assert!(
        matches!(limit, Allowed::Unreadable(_)),
        "{shown}: {limit:?}"
    );
    assert!(Confirm::new(vec![dir.clone()]).on(), "{shown}");
    assert!(clear_stops([dir], None).is_err(), "{shown}");
    assert!(write_limit(dir, None, now).is_err(), "{shown}");
    assert!(confirm::record(dir, false, now).is_err(), "{shown}");
    assert!(write_stop(dir, "why", now).is_err(), "{shown}");
    // What Windows goes by, which says only that nothing was found.
    assert!(in_the_way(&dir.join(STOP_FILE)).is_some(), "{shown}");
}

/// The root of a drive that is not there.
#[cfg(windows)]
pub(crate) fn missing_drive() -> PathBuf {
    let is_free = |root: &PathBuf| {
        fs::metadata(root).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    };
    let mut roots = ('A'..='Z').rev().map(|c| PathBuf::from(format!(r"{c}:\")));
    roots.find(is_free).expect("a drive letter that is free")
}

/// A folder that was never made has one above it. On a drive that is not there
/// not even the root is, so it is not known that there is no stop.
#[cfg(windows)]
#[test]
fn a_folder_on_a_drive_that_is_not_there_is_a_stop_and_allows_nothing() {
    let root = missing_drive();
    for dir in [root.join("state"), root.join("one").join("two"), root] {
        reads_as_the_strict_side(&dir, "its drive or network share is missing");
    }
}

/// Such a name counts from the current folder, which is there.
#[test]
fn a_name_that_is_not_absolute_has_nothing_in_the_way() {
    let dir = PathBuf::from("deskhawk-never-made").join("one");
    assert_eq!(in_the_way(&dir.join(STOP_FILE)), None);
    assert_eq!(read_stop(&dir), None);
}

/// Something else than a folder in the place of the folder of the records, or
/// of one above it. It is not known that there is no stop, and none could be
/// written, so all three records read as the strict side, and none counts as
/// taken away.
#[test]
fn a_place_that_can_be_no_folder_is_a_stop_and_allows_nothing() {
    let base = folder("rec-place");
    let file = base.join("file");
    fs::write(&file, "not a folder").unwrap();
    let (gone, link) = (base.join("gone"), base.join("link"));
    fs::create_dir(&gone).unwrap();
    let linked = crate::state::tests::link_folder(&link, &gone);
    fs::remove_dir(&gone).unwrap();
    assert!(linked || cfg!(windows), "only Windows can refuse a link");
    let mut dirs = vec![file.clone(), file.join("one").join("two")];
    if linked {
        dirs.extend([link.clone(), link.join("one")]);
    } else {
        skipped("no link to a folder could be made");
    }
    let now = SystemTime::now();
    for dir in &dirs {
        reads_as_the_strict_side(dir, "cannot be used as a folder");
    }
    if linked {
        assert!(crate::state::tests::unlink_folder(&link));
    }

    // A folder without a record, and one that is not made yet, have none.
    for dir in [base.clone(), base.join("one").join("two")] {
        let shown = dir.display();
        assert_eq!(read_stop(&dir), None, "{shown}");
        assert_eq!(read_limit(&dir), Allowed::Every, "{shown}");
        assert!(!Confirm::new(vec![dir.clone()]).on(), "{shown}");
        assert_eq!(clear_stops([&dir], None), Ok(false), "{shown}");
        write_limit(&dir, None, now).unwrap();
        confirm::record(&dir, false, now).unwrap();
        assert_eq!(in_the_way(&dir.join(STOP_FILE)), None, "{shown}");
    }
    let _ = fs::remove_dir_all(&base);
}

/// On Windows a link can lead to a named pipe, which has no end and counts as
/// a file there. It is refused like one on macOS and Linux.
#[cfg(windows)]
#[test]
fn a_link_to_a_named_pipe_of_windows_holds_nobody() {
    let dir = folder("rec-win-pipe");
    let name = format!(r"\\.\pipe\deskhawk-rec-{}", std::process::id());
    let Ok(_pipe) = crate::pipe::Listener::bind(&name) else {
        panic!("no pipe was made");
    };
    if link_file(&dir.join(STOP_FILE), Path::new(&name)) {
        let of = dir.clone();
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(read_stop(&of)));
        let got = wait.recv_timeout(std::time::Duration::from_secs(5));
        let reason = got.expect("the pipe held the reader").unwrap().reason;
        assert!(reason.contains("not a regular file"), "{reason}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// What only macOS and Linux have in a folder.
#[cfg(unix)]
mod places {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::confirm::CONFIRM_FILE;
    use crate::question::OPEN_FILE;

    /// The reason of a stop whose record cannot be read.
    const NOT_READ: &str = "stopped (the stop record cannot be read: ";

    /// What `read` gives, which must come within a second.
    pub(crate) fn soon<T: Send + 'static>(
        what: &str,
        read: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || done.send(read()));
        match wait.recv_timeout(Duration::from_secs(1)) {
            Ok(got) => got,
            Err(e) => panic!("{what}: no answer within a second ({e})"),
        }
    }

    pub(crate) fn named_pipe(path: &Path) {
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is a text that ends in a zero and lives long enough.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    }

    /// Everything that is not a regular file, each in the place `name` of a new
    /// folder: what it is, and the folder.
    fn not_files(test: &str, name: &str) -> Vec<(&'static str, PathBuf)> {
        type Put = fn(&Path, &Path);
        let puts: [(&str, Put); 8] = [
            ("a named pipe", |place, _| named_pipe(place)),
            ("a link to a named pipe", |place, other| {
                named_pipe(other);
                symlink(other, place).unwrap();
            }),
            ("a folder", |place, _| fs::create_dir(place).unwrap()),
            ("a link to a folder", |place, other| {
                fs::create_dir(other).unwrap();
                symlink(other, place).unwrap();
            }),
            ("a socket", |place, _| {
                drop(UnixListener::bind(place).unwrap());
            }),
            ("a link to a device", |place, _| {
                symlink("/dev/null", place).unwrap();
            }),
            ("a link to nothing", |place, other| {
                symlink(other, place).unwrap();
            }),
            ("a link to itself", |place, _| {
                symlink(place, place).unwrap();
            }),
        ];
        puts.into_iter()
            .enumerate()
            .map(|(n, (what, put))| {
                let dir = folder(&format!("{test}{n}"));
                put(&dir.join(name), &dir.join("other"));
                (what, dir)
            })
            .collect()
    }

    /// Look at all of them before any fails the test, so that it names each.
    fn all_hold(found: Vec<(&'static str, bool)>) {
        let wrong: Vec<_> = found.iter().filter(|(_, ok)| !ok).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// [`soon`], and `None` when nothing came.
    fn maybe<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || done.send(read()));
        wait.recv_timeout(Duration::from_secs(1)).ok()
    }

    #[test]
    fn whatever_is_in_the_place_of_the_stop_record_is_a_stop() {
        let found = not_files("rec-stop", STOP_FILE)
            .into_iter()
            .map(|(what, dir)| {
                let of = dir.clone();
                let record = maybe(move || read_stop(&of)).flatten();
                let _ = fs::remove_dir_all(&dir);
                (what, record.is_some_and(|r| r.reason.starts_with(NOT_READ)))
            });
        all_hold(found.collect());
    }

    #[test]
    fn whatever_is_in_the_place_of_the_limit_allows_nothing() {
        let found = not_files("rec-limit", LIMIT_FILE)
            .into_iter()
            .map(|(what, dir)| {
                let of = dir.clone();
                let limit = maybe(move || read_limit(&of));
                let _ = fs::remove_dir_all(&dir);
                (what, matches!(limit, Some(Allowed::Unreadable(_))))
            });
        all_hold(found.collect());
    }

    #[test]
    fn whatever_is_in_the_place_of_the_setting_turns_it_on() {
        let found = not_files("rec-conf", CONFIRM_FILE)
            .into_iter()
            .map(|(what, dir)| {
                let of = dir.clone();
                let on = maybe(move || Confirm::new(vec![of]).on());
                let _ = fs::remove_dir_all(&dir);
                (what, on == Some(true))
            });
        all_hold(found.collect());
    }

    /// A file takes the place of all but a folder, so that the pause holds in
    /// every program. Beside a folder it holds in the program that asked.
    #[test]
    fn whatever_is_in_the_place_of_the_questions_holds_nobody() {
        for name in [FILE, OPEN_FILE] {
            let found = not_files("rec-ask", name).into_iter().map(|(what, dir)| {
                let of = dir.clone();
                let held = maybe(move || {
                    let this = Pace::new(Some(of.clone()));
                    let asked = this.ask("a title", || Ok(false)) == Ok(false);
                    let other = Pace::new(Some(of));
                    let paused = |pace: &Pace| pace.may_ask("a title").is_err();
                    (asked && paused(&this), paused(&other))
                });
                let is_file = fs::symlink_metadata(dir.join(name)).is_ok_and(|now| now.is_file());
                let shared = what != "a folder";
                let _ = fs::remove_dir_all(&dir);
                // The other file says only that a box is open.
                let other = shared || name == OPEN_FILE;
                (what, held == Some((true, other)) && is_file == shared)
            });
            all_hold(found.collect());
        }
    }

    /// It is looked at before it is opened: to open a device can already do
    /// something. A program that waits for a reader of a pipe tells.
    #[test]
    fn what_is_no_file_is_not_even_opened() {
        let dir = folder("rec-closed");
        let pipe = dir.join(STOP_FILE);
        named_pipe(&pipe);
        let (to, (begun, wait)) = (pipe.clone(), mpsc::channel());
        let writer = std::thread::spawn(move || {
            let _ = begun.send(());
            drop(fs::OpenOptions::new().write(true).open(to));
            let _ = begun.send(());
        });
        wait.recv().unwrap();
        // Long enough for it to wait in the opening.
        std::thread::sleep(Duration::from_millis(100));
        let of = dir.clone();
        assert!(soon("stop", move || read_stop(&of)).is_some());
        let still = wait.recv_timeout(Duration::from_millis(200));
        assert!(still.is_err(), "the pipe was opened");
        // Let the writer go.
        drop(fs::File::open(&pipe).unwrap());
        writer.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    /// A pipe can take the place of the file after it was looked at and before
    /// it is opened. That holds nobody either, and nothing is read from it.
    #[test]
    fn a_pipe_that_comes_in_between_holds_nobody() {
        let dir = folder("rec-race");
        let (place, kept) = (dir.join(LIMIT_FILE), dir.join("kept"));
        let apps = BTreeSet::from(["notes".to_string()]);
        write_limit(&dir, Some(&apps), SystemTime::now()).unwrap();
        fs::copy(&place, &kept).unwrap();
        let until = std::time::Instant::now() + Duration::from_millis(500);
        let swap = {
            let (dir, place) = (dir.clone(), place.clone());
            std::thread::spawn(move || {
                let next = dir.join("next");
                while std::time::Instant::now() < until {
                    named_pipe(&next);
                    fs::rename(&next, &place).unwrap();
                    fs::hard_link(&kept, &next).unwrap();
                    fs::rename(&next, &place).unwrap();
                }
            })
        };
        let (of, (done, wait)) = (dir.clone(), mpsc::channel());
        std::thread::spawn(move || {
            let mut odd = None;
            while std::time::Instant::now() < until {
                match read_limit(&of) {
                    Allowed::Apps(found) if found == apps => {}
                    Allowed::Unreadable(why) if why.contains("not a regular file") => {}
                    other => odd = Some(other),
                }
            }
            let _ = done.send(odd);
        });
        let odd = wait.recv_timeout(Duration::from_secs(10));
        swap.join().unwrap();
        assert_eq!(odd, Ok(None), "a timeout: a pipe held the reader");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Of a file without an end in sight no more is read than tells so.
    #[test]
    fn a_huge_file_is_not_read_through() {
        let dir = folder("rec-huge");
        for name in [STOP_FILE, LIMIT_FILE] {
            // It has a size and takes no room on the disk.
            let file = fs::File::create(dir.join(name)).unwrap();
            file.set_len(1 << 40).unwrap();
        }
        let of = dir.clone();
        let stop = soon("stop", move || read_stop(&of)).unwrap().reason;
        let of = dir.clone();
        let limit = soon("limit", move || read_limit(&of)).line();
        for said in [stop, limit] {
            assert!(said.contains("larger than 64 KiB"), "{said}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// `skill --install` and `--prefer` read files in folders that `HOME` and
    /// `CODEX_HOME` name. They change nothing that they cannot read.
    #[test]
    fn the_skill_commands_wait_for_no_named_pipe() {
        let base = folder("rec-skill");
        let (pipe, link) = (base.join("AGENTS.md"), base.join("link.md"));
        named_pipe(&pipe);
        symlink(&pipe, &link).unwrap();
        named_pipe(&base.join("AGENTS.override.md"));
        for path in [&pipe, &link] {
            for force in [false, true] {
                let of = path.clone();
                let why = soon("install", move || skill::install(&of, force)).unwrap_err();
                assert!(why.contains("not a regular file"), "{why}");
            }
            for on in [false, true] {
                let of = path.clone();
                let why = soon("prefer", move || skill::set_prefer(&of, on)).unwrap_err();
                assert!(why.contains("not a regular file"), "{why}");
                assert!(why.contains("nothing was changed"), "{why}");
            }
        }
        assert_eq!(soon("override", move || skill::codex_override(&pipe)), None);
        assert_eq!(fs::read_dir(&base).unwrap().count(), 3, "nothing was made");
        let _ = fs::remove_dir_all(&base);
    }

    /// A link to a regular file is still read: a person can keep the file in
    /// another place.
    #[test]
    fn a_record_behind_a_link_is_read() {
        let base = folder("rec-link");
        let (dir, real) = (base.join("dir"), base.join("real"));
        fs::create_dir(&dir).unwrap();
        let now = SystemTime::now();
        let apps = BTreeSet::from(["notes".to_string()]);
        write_stop(&real, "why", now).unwrap();
        write_limit(&real, Some(&apps), now).unwrap();
        for name in [STOP_FILE, LIMIT_FILE] {
            symlink(real.join(name), dir.join(name)).unwrap();
        }
        assert_eq!(read_stop(&dir).unwrap().reason, "why");
        assert_eq!(read_limit(&dir), Allowed::Apps(apps));
        let _ = fs::remove_dir_all(&base);
    }
}
