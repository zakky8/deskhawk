//! The installed programs of this system, and starting one of them.
//!
//! Not run on Linux. What a desktop entry says is read in `crate::entries`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, Program, Result};

use crate::entries::{self, Entry, Menu};

/// The whole of one list may take this long.
const LIST_WAIT: Duration = Duration::from_secs(7);

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Is this program there? One that is named without a folder is looked for
/// where the system would look for it.
fn there(program: &str) -> bool {
    let runs = |path: &Path| {
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return runs(Path::new(program));
    }
    var("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| runs(&dir.join(program))))
}

fn all() -> Result<impl Iterator<Item = (String, Entry)>> {
    let folders = entries::folders(
        var("XDG_DATA_HOME").as_deref(),
        var("HOME").as_deref(),
        var("XDG_DATA_DIRS").as_deref(),
    );
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(var);
    let menu = Menu {
        locale: &locale.unwrap_or_default(),
        desktops: &var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
        there: &there,
    };
    let found = entries::all(&folders, &menu, Instant::now() + LIST_WAIT)?;
    Ok(found.into_iter())
}

pub fn list() -> Result<Vec<Program>> {
    let program = |(id, entry): (String, Entry)| Program {
        name: entry.name,
        app: entry.app,
        id,
    };
    Ok(all()?.map(program).collect())
}

/// Find the program again and start it. `ready` is asked right before that.
pub fn open(program: &Program, ready: &dyn Fn() -> Result<()>) -> Result<()> {
    // The entry may have changed since it was listed. The app limit was
    // asked about the program that it named then.
    let (_, entry) = all()?
        .find(|(id, entry)| *id == program.id && entry.app == program.app)
        .ok_or_else(|| Error::not_found("this program is no longer installed"))?;
    let [name, args @ ..] = &entry.command[..] else {
        return Err(Error::invalid("its desktop entry names no program"));
    };
    let mut command = Command::new(name);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Its own group: what ends the engine host does not end the program.
        .process_group(0);
    if let Some(folder) = &entry.folder {
        command.current_dir(folder);
    }
    ready()?;
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            Error::not_found("the program that its desktop entry names is not there")
        }
        _ => Error::os("the program could not be started"),
    })?;
    // Collected when it ends, so that it does not stay behind as a zombie.
    let _ = std::thread::Builder::new()
        .name("deskhawk-open".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}
