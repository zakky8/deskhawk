//! Folders and files that only the user can open.
//!
//! On macOS and Linux the rights are given when the folder or file is made,
//! so there is no moment in which another user could open it. On Windows the
//! rights of the user's own folder count, and what is made in it takes them
//! over.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

/// The number in the name of the next new file.
static NEXT: AtomicU32 = AtomicU32::new(0);

/// Make the folder `dir`, and those above it that are missing, so that only
/// the user can open them. A folder that is there already keeps its rights,
/// but for the product's own folder (see [`crate::app_dir`]) and those in it:
/// older versions made these with wider ones.
pub(crate) fn make_dir(dir: &Path) -> io::Result<()> {
    make_missing(dir)?;
    #[cfg(unix)]
    if let Some(own) = crate::state::default_dir() {
        tighten(dir, &own);
    }
    Ok(())
}

fn make_missing(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    if let Some(above) = dir.parent() {
        make_missing(above)?;
    }
    match make_one_dir(dir) {
        // Another program made it in between.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
        done => done,
    }
}

#[cfg(unix)]
fn make_one_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    // A strict umask can have taken rights from the user too. Only then are
    // they set: a disk that knows no rights can refuse that.
    if lacks(&fs::metadata(dir)?, 0o700) {
        fs::set_permissions(dir, only_the_user(0o700))?;
    }
    Ok(())
}

/// Take the rights of others from `dir` and from the folders above it, up to
/// `own`, the product's own folder. Any other folder is left alone: one that
/// a variable names can be a folder that the user shares.
///
/// A fault is passed over: the files have rights of their own, and a stop
/// must be recorded all the same.
#[cfg(unix)]
fn tighten(dir: &Path, own: &Path) {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    use std::path::Component;
    let inside = |rest: &Path| rest.components().all(|c| matches!(c, Component::Normal(_)));
    if !dir.strip_prefix(own).is_ok_and(inside) {
        return;
    }
    for dir in dir.ancestors().take_while(|dir| dir.starts_with(own)) {
        // A link leads to a folder that this program may not have made.
        let opened = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(dir);
        let Ok(folder) = opened else { continue };
        if folder
            .metadata()
            .is_ok_and(|now| now.permissions().mode() & 0o077 != 0)
        {
            let _ = folder.set_permissions(only_the_user(0o700));
        }
    }
}

/// Does the user lack any of these rights?
#[cfg(unix)]
fn lacks(now: &fs::Metadata, rights: u32) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&now.permissions()) & rights != rights
}

#[cfg(not(unix))]
fn make_one_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir(dir)
}

#[cfg(unix)]
fn only_the_user(mode: u32) -> fs::Permissions {
    std::os::unix::fs::PermissionsExt::from_mode(mode)
}

/// Open a file that is written in its place, the log or the list of questions,
/// with these `options`. On macOS and Linux only the user can read it: a new
/// file is made that way, and one of an older version loses its wider rights
/// before anything is written. A link at that place, and all else that is not a
/// regular file, is refused on every system. The opening itself does not follow
/// a link, so one that comes in at the last moment is refused too.
pub(crate) fn open_in_place(options: &mut fs::OpenOptions, path: &Path) -> io::Result<fs::File> {
    let is_a_link = || {
        io::Error::other(format!(
            "{} is a link, and nothing is written through one",
            path.display()
        ))
    };
    let not_regular = || io::Error::other(format!("{} is not a regular file", path.display()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
        // Without `O_NONBLOCK` a named pipe at that place would hold the caller.
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let file = options.open(path).map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP) => is_a_link(),
            // A named pipe that nobody reads, and a socket.
            Some(libc::ENXIO | libc::EOPNOTSUPP) => not_regular(),
            _ => e,
        })?;
        let now = file.metadata()?;
        if !now.is_file() {
            return Err(not_regular());
        }
        if now.mode() & 0o777 != 0o600 {
            match file.set_permissions(only_the_user(0o600)) {
                // SAFETY: geteuid only returns a number and cannot fail.
                Err(e) if now.uid() != unsafe { libc::geteuid() } => return Err(e),
                // The user's own file: only a disk that knows no rights, or a
                // file that was made append-only, refuses it.
                _ => {}
            }
        }
        Ok(file)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        // This opens a link itself and not what it leads to. What was opened is
        // judged, and not the place: something else can be there by then.
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
        let link_there =
            || fs::symlink_metadata(path).is_ok_and(|now| now.file_type().is_symlink());
        let file = options.open(path).map_err(|e| match link_there() {
            true => is_a_link(),
            false => e,
        })?;
        let now = file.metadata()?;
        if now.file_type().is_symlink() {
            return Err(is_a_link());
        }
        if !now.is_file() || !crate::record::on_a_disk(&file) {
            return Err(not_regular());
        }
        Ok(file)
    }
}

/// Take away a link, a named pipe or the like from the place of a file that is
/// to be opened with [`open_in_place`]. What a link leads to stays as it is.
/// When it cannot be taken away, the opening is refused.
pub(crate) fn clear_the_place(path: &Path) {
    if fs::symlink_metadata(path).is_ok_and(|now| !now.is_file() && !now.is_dir()) {
        let gone = fs::remove_file(path);
        // Windows takes a link to a folder away as a folder. Only the link goes.
        if cfg!(windows) && gone.is_err() {
            let _ = fs::remove_dir(path);
        }
    }
}

/// Write a settings file at `path` so that only the user can read it.
///
/// A new file is written beside it and takes its place. So a reader has the
/// old text or the new one and never half of it, the text is never in a file
/// with wider rights, and a link at that place is replaced and not followed.
///
/// A program that is killed in between leaves its new file behind. That one
/// has the same rights and is never read, and its name is passed over.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path names no file"))?;
    let mut options = fs::OpenOptions::new();
    // `create_new` takes no file and no link that is there already.
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut tries = 0;
    let (mut file, fresh) = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut new = name.to_os_string();
        new.push(format!(".{}-{n}.new", std::process::id()));
        let fresh = path.with_file_name(new);
        match options.open(&fresh) {
            Ok(file) => break (file, fresh),
            // Left by an earlier program that had the same process id.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(e) => return Err(e),
        }
    };
    // As for a new folder.
    #[cfg(unix)]
    let ready = file.metadata().and_then(|now| match lacks(&now, 0o600) {
        true => file.set_permissions(only_the_user(0o600)),
        false => Ok(()),
    });
    #[cfg(not(unix))]
    let ready = Ok(());
    let written = ready.and_then(|()| file.write_all(bytes));
    drop(file);
    let done = written.and_then(|()| fs::rename(&fresh, path));
    if done.is_err() {
        let _ = fs::remove_file(&fresh);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::tests::{link_file, never_through_a_link};

    /// A new folder of this test.
    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("deskhawk-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_folder_and_a_file_are_made_and_written_again() {
        let base = folder("private");
        let dir = base.join("one").join("two");
        make_dir(&dir).unwrap();
        make_dir(&dir).unwrap();
        let file = dir.join("file");
        for text in ["first, and longer", "second"] {
            write_file(&file, text.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
        // Nothing else is left behind, also when the writing fails.
        assert!(write_file(&dir, b"x").is_err());
        let left = |dir: &Path| fs::read_dir(dir).unwrap().count();
        assert_eq!((left(&dir), left(dir.parent().unwrap())), (1, 1));
        let _ = fs::remove_dir_all(&base);
    }

    /// A reader has the old text or the new one, never a half of either, and
    /// what else names the old file keeps it.
    #[test]
    fn a_new_file_takes_the_place_of_the_old_one() {
        let base = folder("private-replace");
        let (file, other) = (base.join("file"), base.join("other"));
        fs::write(&file, "old").unwrap();
        fs::hard_link(&file, &other).unwrap();
        let mut open = fs::File::open(&file).unwrap();
        write_file(&file, b"new").unwrap();
        assert_eq!(io::read_to_string(&mut open).unwrap(), "old");
        assert_eq!(fs::read_to_string(&other).unwrap(), "old");
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(fs::read_dir(&base).unwrap().count(), 2);
        drop(open);
        let _ = fs::remove_dir_all(&base);
    }

    /// Files that a killed program left behind do not stand in the way.
    #[test]
    fn a_new_file_that_was_left_behind_is_passed_over() {
        let base = folder("private-left");
        let file = base.join("file");
        let next = NEXT.load(Ordering::Relaxed);
        // Other tests can take numbers meanwhile, so there are some more.
        for n in next..next + 20 {
            let left = format!("file.{}-{n}.new", std::process::id());
            fs::write(base.join(left), "left").unwrap();
        }
        write_file(&file, b"text").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "text");
        assert_eq!(fs::read_dir(&base).unwrap().count(), 21);
        let _ = fs::remove_dir_all(&base);
    }

    /// Take the names that [`write_file`] would try next for the file `name`,
    /// more of them than it passes over, so that it fails.
    fn take_names(base: &Path, name: &str) {
        let next = NEXT.load(Ordering::Relaxed);
        // Other tests that do this take some hundreds of numbers meanwhile.
        for n in next..next + 1_000 {
            let left = format!("{name}.{}-{n}.new", std::process::id());
            fs::write(base.join(left), "left").unwrap();
        }
    }

    /// A stop holds also when its record cannot be put in place in one step.
    #[test]
    fn a_stop_is_on_record_when_no_new_file_can_take_its_place() {
        let base = folder("private-stop");
        take_names(&base, "stopped");
        assert!(write_file(&base.join("stopped"), b"x").is_err());
        take_names(&base, "stopped");
        let done = crate::state::write_stop(&base, "why", std::time::SystemTime::now());
        assert_eq!(crate::state::read_stop(&base).unwrap().reason, "why");
        done.unwrap();
        let _ = fs::remove_dir_all(&base);
    }

    /// A limit or a setting that is on record stays when a new one cannot be
    /// written, and the caller is told.
    #[test]
    fn a_failed_write_leaves_the_limit_and_the_setting_as_they_were() {
        use crate::{confirm, limit};
        let base = folder("private-kept");
        let now = std::time::SystemTime::now();
        let apps = |name: &str| std::collections::BTreeSet::from([name.to_string()]);
        limit::write_limit(&base, Some(&apps("notes")), now).unwrap();
        confirm::record(&base, true, now).unwrap();
        take_names(&base, limit::LIMIT_FILE);
        assert!(limit::write_limit(&base, Some(&apps("other")), now).is_err());
        let kept = limit::read_limit(&base);
        assert_eq!(kept, limit::Allowed::Apps(apps("notes")));
        take_names(&base, confirm::CONFIRM_FILE);
        assert!(confirm::record(&base, true, now).is_err());
        assert!(confirm::Confirm::new(vec![base.clone()]).on());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// Set for the run of the next test in a process with umask 0.
    #[cfg(unix)]
    const LOOSE: &str = "DESKHAWK_TEST_LOOSE_UMASK";

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_open_them() {
        use std::os::unix::fs::PermissionsExt as _;
        let base = folder("private-modes");
        let old = base.join("old");
        fs::write(&old, "old").unwrap();
        if std::env::var_os(LOOSE).is_some() {
            assert_eq!(mode(&old), 0o666, "the umask is not 0");
        }

        let dir = base.join("one").join("two");
        make_dir(&dir).unwrap();
        assert_eq!((mode(&dir), mode(&base.join("one"))), (0o700, 0o700));
        let file = dir.join("file");
        write_file(&file, b"text").unwrap();
        assert_eq!(mode(&file), 0o600);

        // An older file with wider rights: whoever has it open does not get
        // the new text.
        fs::set_permissions(&old, fs::Permissions::from_mode(0o666)).unwrap();
        let mut open = fs::File::open(&old).unwrap();
        write_file(&old, b"new").unwrap();
        assert_eq!(mode(&old), 0o600);
        assert_eq!(fs::read_to_string(&old).unwrap(), "new");
        assert_eq!(io::read_to_string(&mut open).unwrap(), "old");

        // A link is replaced; what it names stays as it is.
        let link = base.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        write_file(&link, b"other").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_file());
        assert_eq!(mode(&link), 0o600);
        assert_eq!(fs::read_to_string(&file).unwrap(), "text");
        let _ = fs::remove_dir_all(&base);
    }

    /// Run one test of this file again in a process of its own, because the
    /// umask belongs to the whole process. The new one starts with `umask`
    /// and has `var` set.
    #[cfg(unix)]
    fn again(test: &str, var: &str, umask: libc::mode_t) {
        again_at_home(test, var, umask, None);
    }

    /// The same, with `home` as the user's home folder.
    #[cfg(unix)]
    fn again_at_home(test: &str, var: &str, umask: libc::mode_t, home: Option<&Path>) {
        use std::os::unix::process::CommandExt as _;
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        again
            .args(["--exact", &format!("private::tests::{test}")])
            .env(var, "1");
        if let Some(home) = home {
            again.env("HOME", home).env_remove("XDG_STATE_HOME");
        }
        // SAFETY: umask only sets a number of the new process and cannot fail.
        unsafe {
            again.pre_exec(move || {
                libc::umask(umask);
                Ok(())
            });
        }
        let done = again.output().unwrap();
        let said = String::from_utf8_lossy(&done.stdout);
        assert!(done.status.success(), "{said}");
        assert!(said.contains("1 passed"), "{said}");
    }

    #[cfg(unix)]
    #[test]
    fn a_loose_umask_changes_nothing() {
        again("only_the_user_can_open_them", LOOSE, 0);
    }

    /// With a umask that takes the user's own rights away, the user still
    /// gets them.
    #[cfg(unix)]
    #[test]
    fn a_strict_umask_changes_nothing() {
        const STRICT: &str = "DESKHAWK_TEST_STRICT_UMASK";
        if std::env::var_os(STRICT).is_none() {
            return again("a_strict_umask_changes_nothing", STRICT, 0o077);
        }
        let base = folder("private-strict");
        // SAFETY: umask only sets a number of this process, which runs this
        // one test, and cannot fail.
        unsafe { libc::umask(0o777) };
        let dir = base.join("one").join("two");
        make_dir(&dir).unwrap();
        let file = dir.join("file");
        write_file(&file, b"text").unwrap();
        assert_eq!((mode(&dir), mode(&base.join("one"))), (0o700, 0o700));
        assert_eq!(mode(&file), 0o600);
        assert_eq!(fs::read_to_string(&file).unwrap(), "text");
        let _ = fs::remove_dir_all(&base);
    }

    /// Write one of each file that this program keeps in its folder `dir`,
    /// in the way the program does it, and return them.
    #[cfg(unix)]
    fn write_all_of(dir: &Path) -> Vec<std::path::PathBuf> {
        use crate::{audit, confirm, limit, question, state};
        let now = std::time::SystemTime::now();
        state::write_stop(dir, "a reason", now).unwrap();
        let apps = std::collections::BTreeSet::from(["notes".to_string()]);
        limit::write_limit(dir, Some(&apps), now).unwrap();
        confirm::record(dir, true, now).unwrap();
        let pace = question::Pace::new(Some(dir.to_path_buf()));
        assert_eq!(pace.ask("a title", || Ok(true)), Ok(true));
        audit::Audit::at(dir.join("audit")).note(serde_json::json!({ "a": "line" }));
        let mut files: Vec<_> = [
            state::STOP_FILE,
            limit::LIMIT_FILE,
            confirm::CONFIRM_FILE,
            question::FILE,
            question::OPEN_FILE,
        ]
        .map(|name| dir.join(name))
        .into();
        let logs = fs::read_dir(dir.join("audit")).unwrap();
        files.extend(logs.map(|entry| entry.unwrap().path()));
        assert_eq!(files.len(), 6);
        files
    }

    /// Every file of the state folder, new and then left by an older version
    /// with wider rights, in the product's own folder of a pretend home.
    #[cfg(unix)]
    #[test]
    fn whatever_is_kept_is_for_the_user_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        const HOME: &str = "DESKHAWK_TEST_PRETEND_HOME";
        if std::env::var_os(HOME).is_none() {
            for umask in [0o022, 0o000, 0o077] {
                let home = folder(&format!("private-home-{umask:o}"));
                // What is there already is not DeskHawk's to change.
                fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
                let test = "whatever_is_kept_is_for_the_user_alone";
                again_at_home(test, HOME, umask, Some(&home));
                assert_eq!(mode(&home), 0o755);
                let _ = fs::remove_dir_all(&home);
            }
            return;
        }
        let own = crate::state::default_dir().unwrap();
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        assert!(own.starts_with(&home));
        let wrong = |files: &[std::path::PathBuf]| -> Vec<String> {
            let dirs = [own.clone(), own.join("audit")].map(|dir| (dir, 0o700));
            let files = files.iter().map(|file| (file.clone(), 0o600));
            dirs.into_iter()
                .chain(files)
                .filter(|(path, right)| mode(path) != *right)
                .map(|(path, _)| format!("{} {:o}", path.display(), mode(&path)))
                .collect()
        };
        let files = write_all_of(&own);
        assert_eq!(wrong(&files), [""; 0], "new ones");

        // As an older version left them. A stop on record is not written
        // again, so that one goes first.
        for dir in [&own, &own.join("audit")] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
        for file in &files {
            fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
        }
        fs::remove_file(own.join(crate::state::STOP_FILE)).unwrap();
        let above = own.parent().unwrap();
        fs::set_permissions(above, fs::Permissions::from_mode(0o755)).unwrap();
        let files = write_all_of(&own);
        assert_eq!(wrong(&files), [""; 0], "older ones");
        assert_eq!(mode(above), 0o755, "the folder above is left alone");
        let log = fs::read_to_string(files.last().unwrap()).unwrap();
        assert_eq!(log.lines().count(), 2, "the older line is kept");
    }

    /// Only the product's own folder and those in it are tightened.
    #[cfg(unix)]
    #[test]
    fn a_folder_of_the_user_keeps_its_rights() {
        use std::os::unix::fs::PermissionsExt as _;
        let base = folder("private-tighten");
        let own = base.join("own");
        let audit = own.join("audit");
        let other = base.join("other");
        for dir in [&base, &own, &audit, &other] {
            fs::create_dir_all(dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
        tighten(&other, &own);
        tighten(&own.join("..").join("other"), &own);
        // A link inside the own folder that leads out of it.
        let link = own.join("link");
        std::os::unix::fs::symlink(&other, &link).unwrap();
        tighten(&link, &own);
        assert_eq!((mode(&other), mode(&base)), (0o755, 0o755));
        assert_eq!((mode(&own), mode(&audit)), (0o700, 0o755));
        tighten(&audit, &own);
        assert_eq!(mode(&audit), 0o700);
        // Through the front door too: this folder is not the product's own.
        make_dir(&other).unwrap();
        assert_eq!(mode(&other), 0o755);
        let _ = fs::remove_dir_all(&base);
    }

    /// The list of questions is written over in its place, so a link there
    /// would empty the file it leads to.
    #[test]
    fn the_list_of_questions_is_not_written_through_a_link() {
        let base = folder("private-questions");
        let target = base.join("target");
        fs::write(&target, "mine").unwrap();
        let link = base.join(crate::question::FILE);
        let open = base.join(crate::question::OPEN_FILE);
        if !link_file(&link, &target) || !link_file(&open, &target) {
            return;
        }
        let pace = || crate::question::Pace::new(Some(base.clone()));
        assert_eq!(pace().ask("a title", || Ok(false)), Ok(false));
        assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
        // Files took the place of the links, so the pause holds in every
        // program and not only in the one that asked.
        for path in [&link, &open] {
            assert!(fs::symlink_metadata(path).unwrap().is_file());
        }
        assert!(pace().may_ask("a title").is_err());
        let _ = fs::remove_dir_all(&base);
    }

    /// Windows takes such a link away as a folder and not as a file.
    #[test]
    fn a_link_to_a_folder_in_the_place_of_the_questions_is_replaced() {
        let base = folder("private-questions-folder");
        let target = base.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("mine"), "mine").unwrap();
        for name in [crate::question::FILE, crate::question::OPEN_FILE] {
            assert!(crate::state::tests::link_folder(&base.join(name), &target));
        }
        let pace = || crate::question::Pace::new(Some(base.clone()));
        assert_eq!(pace().ask("a title", || Ok(false)), Ok(false));
        assert!(pace().may_ask("a title").is_err(), "the pause holds");
        for name in [crate::question::FILE, crate::question::OPEN_FILE] {
            assert!(fs::symlink_metadata(base.join(name)).unwrap().is_file());
        }
        let left = fs::read_dir(&target).unwrap().count();
        assert_eq!(left, 1, "what the links lead to stays");
        let _ = fs::remove_dir_all(&base);
    }

    /// The place is not looked at first and opened then: a link that comes in
    /// between would be followed.
    #[test]
    fn a_link_that_comes_in_between_is_not_followed() {
        let base = folder("private-swap");
        let (place, target) = (base.join("place"), base.join("target"));
        never_through_a_link(&place, &target, "mine", &|| {
            let mut options = fs::OpenOptions::new();
            if let Ok(mut file) = open_in_place(options.create(true).append(true), &place) {
                let _ = file.write_all(b"a line");
            }
        });
        let _ = fs::remove_dir_all(&base);
    }

    /// A place that cannot be looked at is read as a stop. That alone must not
    /// pass for a stop that was written: it can be free a moment later.
    #[cfg(unix)]
    #[test]
    fn a_stop_that_was_not_written_is_an_error() {
        let base = folder("private-stop-closed");
        fs::set_permissions(&base, only_the_user(0o000)).unwrap();
        // For root no folder is closed.
        let closed = fs::read_dir(&base).is_err();
        let now = std::time::SystemTime::now();
        let done = crate::state::write_stop(&base, "why", now);
        fs::set_permissions(&base, only_the_user(0o700)).unwrap();
        if closed {
            assert!(done.is_err(), "it says that the stop is on record");
            assert_eq!(crate::state::read_stop(&base), None);
        }
        let _ = fs::remove_dir_all(&base);
    }

    /// A link that leads to nothing in the place of the stop record counts as
    /// a stop, and is replaced by a file when one can be written.
    #[test]
    fn a_link_to_nothing_in_the_place_of_a_stop_is_a_stop() {
        use crate::state::{read_stop, write_stop};
        let base = folder("private-stop-link");
        let path = base.join("stopped");
        if link_file(&path, &base.join("nothing")) {
            let now = std::time::SystemTime::now();
            assert!(read_stop(&base).is_some());
            take_names(&base, "stopped");
            write_stop(&base, "why", now).unwrap();
            assert!(read_stop(&base).is_some(), "no new file could be made");
            for left in fs::read_dir(&base).unwrap().map(|e| e.unwrap().path()) {
                if left.extension().is_some_and(|e| e == "new") {
                    fs::remove_file(left).unwrap();
                }
            }
            write_stop(&base, "why", now).unwrap();
            assert_eq!(read_stop(&base).unwrap().reason, "why");
            assert!(!base.join("nothing").exists());
        }
        let _ = fs::remove_dir_all(&base);
    }
}
