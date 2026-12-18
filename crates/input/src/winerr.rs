//! Turns Windows errors into DeskHawk errors.

use crate::Error;

/// The Win32 error number carried by a Windows error, when it has one.
pub(crate) fn win32_code(e: &windows::core::Error) -> Option<u32> {
    let hr = e.code().0 as u32;
    // 0x8007xxxx is a Win32 error number wrapped as an HRESULT.
    (hr & 0xFFFF_0000 == 0x8007_0000).then_some(hr & 0xFFFF)
}

/// `what: message (code N)` as an `Os` error.
pub(crate) fn os(what: &str, e: &windows::core::Error) -> Error {
    let message = e.message();
    let message = message.trim();
    match win32_code(e) {
        Some(code) => Error::os(format!("{what}: {message} (code {code})")),
        None => Error::os(format!(
            "{what}: {message} (code {:#010x})",
            e.code().0 as u32
        )),
    }
}

/// The calling thread's last Windows error as an `Os` error.
pub(crate) fn last(what: &str) -> Error {
    os(what, &windows::core::Error::from_thread())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HRESULT;

    #[test]
    fn win32_errors_show_their_number() {
        let e = windows::core::Error::from_hresult(HRESULT(0x8007_0002_u32 as i32));
        assert_eq!(win32_code(&e), Some(2));
        let err = os("open failed", &e);
        assert_eq!(err.code, crate::ErrorCode::Os);
        assert!(err.message.starts_with("open failed: "), "{}", err.message);
        assert!(err.message.ends_with("(code 2)"), "{}", err.message);
    }

    #[test]
    fn other_errors_show_the_hresult() {
        let e = windows::core::Error::from_hresult(HRESULT(0x8000_4005_u32 as i32));
        assert_eq!(win32_code(&e), None);
        assert!(os("x", &e).message.ends_with("(code 0x80004005)"));
    }
}
