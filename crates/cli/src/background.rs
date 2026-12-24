//! `deskhawk background`: the person's choice whether steps run without
//! taking the front.
//!
//! [`Background`] is the setting as an engine host knows it. In this version
//! it is always off, and nobody can change it.

use std::path::PathBuf;

/// Its lines of the help.
pub(crate) const HELP: &str = "  deskhawk background [on|off]
      Show or change whether steps run in the background, for every program
      that does not say it in its call. Off, the default, means in front.
";

/// True once the command is finished. The help shows it from then on.
pub(crate) const READY: bool = false;

/// `deskhawk background ...`.
#[cfg(any(windows, unix))]
pub(crate) fn command(_rest: &[String]) -> Result<i32, crate::Fail> {
    Ok(crate::not_in_this_version("deskhawk background"))
}

/// Which way the steps of a call go that does not say it, as one engine host
/// knows it. The limit store keeps it beside `confirm`, in the same folders.
pub struct Background {
    #[allow(dead_code)] // The setting will be kept there.
    folders: Vec<PathBuf>,
}

impl Background {
    pub fn new(folders: Vec<PathBuf>) -> Self {
        Self { folders }
    }

    /// Do they run in the background? Off means in front.
    #[allow(dead_code)] // The limit asks it once the route is there.
    pub fn on(&self) -> bool {
        false
    }
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;
