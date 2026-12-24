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
/// the user can open them. A folder that is there already keeps its rights.
#[allow(dead_code)] // The log and the settings come through here later.
pub(crate) fn make_dir(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    if let Some(above) = dir.parent() {
        make_dir(above)?;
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
    // A strict umask can have taken rights from the user too.
    fs::set_permissions(dir, only_the_user(0o700))
}

#[cfg(not(unix))]
fn make_one_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir(dir)
}

#[cfg(unix)]
fn only_the_user(mode: u32) -> fs::Permissions {
    std::os::unix::fs::PermissionsExt::from_mode(mode)
}

/// Write a settings file at `path` so that only the user can read it.
///
/// A new file is written beside it and takes its place. So a reader has the
/// old text or the new one and never half of it, the text is never in a file
/// with wider rights, and a link at that place is replaced and not followed.
///
/// A program that is killed in between leaves its new file behind. That one
/// has the same rights and is never read, and its name is passed over.
#[allow(dead_code)] // The settings come through here later.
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
    // A strict umask can have taken rights from the user too.
    #[cfg(unix)]
    let ready = file.set_permissions(only_the_user(0o600));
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
        use std::os::unix::process::CommandExt as _;
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        again
            .args(["--exact", &format!("private::tests::{test}")])
            .env(var, "1");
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
}
