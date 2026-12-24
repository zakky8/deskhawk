//! `deskhawk assistant`: starts the assistant, which is in the program
//! `deskhawk-pilot` next to this one.

#[cfg(any(windows, unix))]
use std::path::Path;

#[cfg(any(windows, unix))]
use crate::{cli, Common, Fail};

/// Its lines of the help.
pub(crate) const HELP: &str = "  deskhawk assistant [\"TASK\"] [options...]
      Give a task in your own words, or start a conversation. It is part of
      deskhawk-pilot, a separate program installed next to this one. Every
      option goes to it unchanged and its exit code is returned.
";

/// True once the assistant is finished. The help shows it from then on.
pub(crate) const READY: bool = false;

/// `deskhawk assistant ...`.
#[cfg(any(windows, unix))]
pub(crate) fn command(rest: &[String], common: &Common) -> Result<i32, Fail> {
    if !READY {
        return Ok(crate::not_in_this_version("deskhawk assistant"));
    }
    let this = std::env::current_exe()
        .map_err(|e| Fail::Runtime(format!("cannot find this program's own file: {e}")))?;
    Ok(start(&this, &words(rest, common)))
}

/// Run `deskhawk-pilot` with these words from the folder of the program at
/// `this`, never through the PATH, and return its exit code. A missing
/// program is one line and code 2.
#[cfg(any(windows, unix))]
fn start(this: &Path, words: &[String]) -> i32 {
    let program = cli::pilot_program(this);
    if !program.is_file() {
        crate::warn(
            "the assistant needs the program deskhawk-pilot, and it is not installed next to this one",
        );
        return 2;
    }
    cli::run_pilot(&program, words)
}

/// The words the pilot gets: `assistant` first, then those given, unchanged.
/// A `--fake` that stood before the command follows the word `assistant`, so
/// that the task never runs on the real desktop instead. Given in both
/// places it is there twice.
#[cfg(any(windows, unix))]
pub(crate) fn words(rest: &[String], common: &Common) -> Vec<String> {
    let mut words = vec!["assistant".to_string()];
    if common.fake {
        words.push("--fake".to_string());
    }
    words.extend_from_slice(rest);
    words
}

#[cfg(all(test, any(windows, unix)))]
mod tests {
    use super::*;

    fn given(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// A new folder of this test.
    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("deskhawk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_word_comes_first_and_the_rest_is_unchanged() {
        let common = Common::default();
        assert_eq!(words(&[], &common), ["assistant"]);
        assert_eq!(
            words(&given(&["a \"b\" c", "--help", ""]), &common),
            ["assistant", "a \"b\" c", "--help", ""]
        );
    }

    #[test]
    fn with_no_program_beside_this_one_it_ends_with_2() {
        let dir = folder("no-assistant");
        assert_eq!(
            start(&dir.join("deskhawk"), &given(&["assistant", "--help"])),
            2
        );
        // A folder of that name is no program.
        std::fs::create_dir(cli::pilot_program(&dir.join("deskhawk"))).unwrap();
        assert_eq!(start(&dir.join("deskhawk"), &[]), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A script stands in for the pilot. It tells by its exit code whether
    /// the words reached it.
    #[cfg(unix)]
    #[test]
    fn the_program_beside_this_one_is_started_with_the_words() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("assistant");
        let program = cli::pilot_program(&dir.join("deskhawk"));
        let script = "#!/bin/sh\n[ \"$1|$2|$#\" = \"assistant|a b|2\" ] && exit 7\nexit 1\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            start(&dir.join("deskhawk"), &given(&["assistant", "a b"])),
            7
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
