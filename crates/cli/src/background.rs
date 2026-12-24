//! `deskhawk background`: the person's choice whether steps run without
//! taking the front.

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
