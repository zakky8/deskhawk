//! `deskhawk add`: sets up an agent program to use DeskHawk, and takes it back.

/// Its lines of the help.
pub(crate) const HELP: &str = "  deskhawk add <program> [--undo]
      Set up an agent program to use DeskHawk. It shows the change first and
      keeps a copy of the file. --undo takes the change back.
";

/// True once the command is finished. The help shows it from then on.
pub(crate) const READY: bool = false;

/// `deskhawk add ...`.
#[cfg(any(windows, unix))]
pub(crate) fn command(_rest: &[String]) -> Result<i32, crate::Fail> {
    Ok(crate::not_in_this_version("deskhawk add"))
}
