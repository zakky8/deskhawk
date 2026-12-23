//! `open`: start an app, a file or a URL through the shell's open verb.
//!
//! The target is handed to the shell whole, as the thing to open. It is never
//! split into a program and arguments, so `open` cannot run a command line.
//!
//! Some targets are refused: network and device paths, URL schemes other
//! than a few plain ones, and script files. Programs, documents, folders and
//! shortcuts open as the shell opens them.

use deskhawk_scene::open::Platform;

use crate::Result;

/// Check and tidy a target with the shared rules for Windows (see
/// `deskhawk_scene::open`).
pub(crate) fn clean_target(target: &str) -> Result<&str> {
    deskhawk_scene::open::clean_target(target, Platform::Windows)
}

#[cfg(windows)]
pub use imp::open;

#[cfg(windows)]
mod imp {
    use std::sync::mpsc;
    use std::time::Duration;

    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use super::clean_target;
    use crate::{debug, winerr, Error, Result};

    /// How long the shell gets to answer.
    const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

    /// Open an app, file or URL through the shell's open verb.
    pub fn open(target: &str) -> Result<()> {
        let file = clean_target(target)?.to_owned();
        // The shell may hand the work to extensions that need a thread of
        // their own kind (a single-threaded COM apartment), and it can be
        // slow. A short-lived thread gives it both without touching the
        // caller's thread.
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("deskhawk-open".into())
            .spawn(move || {
                let _ = tx.send(shell_open(&file));
            })
            .map_err(|e| Error::os(format!("open: could not start a thread: {e}")))?;
        match rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(result) => result,
            Err(_) => Err(Error::timeout(format!(
                "open: the shell did not answer in {} s; the target may still open",
                OPEN_TIMEOUT.as_secs()
            ))),
        }
    }

    fn shell_open(file: &str) -> Result<()> {
        let wide: Vec<u16> = file.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: initialises COM for this thread only; balanced below.
        let com =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            // Finish before returning (this thread ends right after), and
            // report failures to the caller instead of showing a message box.
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpFile: PCWSTR(wide.as_ptr()),
            // No parameters and no directory: both stay null.
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: `info` is fully initialised and `wide` outlives the call.
        let result = unsafe { ShellExecuteExW(&mut info) };
        if com.is_ok() {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
        result.map_err(|e| {
            debug(|| format!("open: ShellExecuteExW failed: {:#010x}", e.code().0 as u32));
            let failed = winerr::os("open failed", &e);
            // Nothing of that name is told apart from a thing that is there
            // and did not open, such as one that the person said no to.
            match winerr::win32_code(&e) {
                Some(code) if [ERROR_FILE_NOT_FOUND.0, ERROR_PATH_NOT_FOUND.0].contains(&code) => {
                    Error::not_found(failed.message)
                }
                _ => failed,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorCode;

    #[test]
    fn the_windows_rules_apply() {
        assert_eq!(
            clean_target(" \"C:\\x\\notes.txt\" ").unwrap(),
            "C:\\x\\notes.txt"
        );
        let script = clean_target("C:\\x\\run.bat").unwrap_err();
        assert_eq!(
            (script.code, script.message.as_str()),
            (ErrorCode::Refused, "open: script files are not run")
        );
        let network = clean_target("\\\\server\\share\\a.txt").unwrap_err();
        assert_eq!(
            (network.code, network.message.as_str()),
            (
                ErrorCode::Refused,
                "open: network and device paths are not opened"
            )
        );
        assert_eq!(
            clean_target("ms-settings:display").unwrap(),
            "ms-settings:display"
        );
    }
}
