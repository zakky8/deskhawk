//! What `open` may open, on each system.
//!
//! Every backend hands its target to the system whole, as the thing to open;
//! none of them splits it into a program and arguments. This module decides
//! beforehand whether the target is opened at all.
//!
//! Some targets are refused: network and device paths, URL schemes other
//! than a few plain ones, and files that the system would run as scripts.
//! Programs, documents, folders, shortcuts and app names open as the system
//! opens them.

use deskhawk_core::{Error, Result};

/// The system a target is checked for. The schemes, the separators and the
/// script extensions differ between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

/// URL schemes opened on every system. `file:` is handled on its own.
const SCHEMES: &[&str] = &["http", "https", "mailto"];

/// Extensions of files that Windows would run.
const WINDOWS_SCRIPTS: &[&str] = &[
    "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "scr", "pif",
    "reg",
];

/// Extensions of files that macOS would run, or hand to an app that runs
/// them.
const MACOS_SCRIPTS: &[&str] = &[
    "command",
    "tool",
    "terminal",
    "scpt",
    "scptd",
    "applescript",
    "workflow",
    "action",
    "inetloc",
    "fileloc",
    "jar",
    "sh",
    "bash",
    "zsh",
];

/// Extensions of files that a Linux desktop would run, or hand to an app
/// that runs them.
const LINUX_SCRIPTS: &[&str] = &[
    "desktop", "sh", "bash", "zsh", "csh", "ksh", "fish", "run", "bin", "appimage", "jar",
];

impl Platform {
    /// The schemes opened besides `file:`.
    fn allows_scheme(self, s: &str) -> bool {
        let extra: &[&str] = match self {
            Platform::Windows => &["ms-settings"],
            Platform::MacOs => &["x-apple.systempreferences"],
            Platform::Linux => &[],
        };
        SCHEMES
            .iter()
            .chain(extra)
            .any(|ok| s.eq_ignore_ascii_case(ok))
    }

    fn scripts(self) -> &'static [&'static str] {
        match self {
            Platform::Windows => WINDOWS_SCRIPTS,
            Platform::MacOs => MACOS_SCRIPTS,
            Platform::Linux => LINUX_SCRIPTS,
        }
    }

    /// Windows takes `\` and `/`; macOS and Linux only `/`, and a backslash
    /// is an ordinary character in a name there.
    fn is_separator(self, c: char) -> bool {
        match self {
            Platform::Windows => c == '\\' || c == '/',
            Platform::MacOs | Platform::Linux => c == '/',
        }
    }
}

/// Check and tidy a target: surrounding white space and one pair of
/// surrounding double quotes are dropped. Empty targets and targets with
/// control characters are `Invalid`, and on Linux so is one that starts with
/// "-", which the opener would read as an option of its own. Network and
/// device paths, schemes other than `http`, `https`, `mailto`, the system's
/// settings scheme and a local `file:`, and script files are `Refused`.
pub fn clean_target(target: &str, platform: Platform) -> Result<&str> {
    let mut t = target.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t = t[1..t.len() - 1].trim();
    }
    if t.is_empty() {
        return Err(Error::invalid("open: nothing to open"));
    }
    if t.chars().any(char::is_control) {
        return Err(Error::invalid(
            "open: the target contains a control character",
        ));
    }
    if platform == Platform::Linux && t.starts_with('-') {
        return Err(Error::invalid(
            "open: the target starts with \"-\"; give a path such as ./-name",
        ));
    }
    match scheme(t) {
        None => check_path(t, platform)?,
        Some(s) if s.eq_ignore_ascii_case("file") => check_file_url(&t[s.len() + 1..], platform)?,
        Some(s) if platform.allows_scheme(s) => {}
        Some(s) => {
            return Err(Error::refused(format!(
                "open: the scheme \"{}\" is not opened",
                s.to_ascii_lowercase()
            )))
        }
    }
    Ok(t)
}

/// The URL scheme a target starts with: two or more characters, a letter
/// first, then letters, digits, `+`, `-` or `.`, then `:`. One letter before
/// the colon is a drive, not a scheme.
pub fn scheme(t: &str) -> Option<&str> {
    let colon = t.find(':')?;
    let s = &t[..colon];
    let mut chars = s.chars();
    let first = chars.next()?;
    let valid = s.len() >= 2
        && first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    valid.then_some(s)
}

/// A path: not a network or device path (two separators at the start, such
/// as `\\server\share`, `\\?\`, `\\.\` or `//server/share`), and not a
/// script.
fn check_path(path: &str, platform: Platform) -> Result<()> {
    let mut lead = path.chars().take(2);
    let sep = |c: char| platform.is_separator(c);
    if lead.next().is_some_and(sep) && lead.next().is_some_and(sep) {
        return Err(Error::refused(
            "open: network and device paths are not opened",
        ));
    }
    if is_script(path, platform) {
        return Err(Error::refused("open: script files are not run"));
    }
    Ok(())
}

/// What follows `file:`. Only a file on this machine is opened: no host, or
/// `localhost`. Its path is then checked like any other, after the `%XX`
/// escapes are decoded, as the system decodes them.
fn check_file_url(rest: &str, platform: Platform) -> Result<()> {
    let sep = |c: char| platform.is_separator(c);
    let path = match rest.strip_prefix("//") {
        Some(authority_and_path) => {
            let end = authority_and_path
                .find(sep)
                .unwrap_or(authority_and_path.len());
            let host = percent_decoded(&authority_and_path[..end]);
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                return Err(Error::refused(
                    "open: network and device paths are not opened",
                ));
            }
            &authority_and_path[end..]
        }
        None => rest,
    };
    let path = percent_decoded(path);
    // `file:///C:/x` names `C:/x`; a path that still starts with two
    // separators after the host (`file:////server/share`) is a network path.
    let local = match path.strip_prefix(sep) {
        Some(after) if !after.starts_with(sep) => after,
        _ => path.as_str(),
    };
    check_path(local, platform)
}

/// Does the last part of the path end in a script's extension? The
/// comparison ignores case. On Windows, trailing dots and spaces, which
/// Windows drops from a file name, and a stream name after a colon are not
/// part of the extension.
fn is_script(path: &str, platform: Platform) -> bool {
    let name = path
        .rsplit(|c| platform.is_separator(c))
        .next()
        .unwrap_or(path);
    let name = match platform {
        Platform::Windows => {
            let name = name.split(':').next().unwrap_or(name);
            name.trim_end_matches(['.', ' '])
        }
        Platform::MacOs | Platform::Linux => name,
    };
    match name.rsplit_once('.') {
        Some((_, ext)) => platform
            .scripts()
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s)),
        None => false,
    }
}

/// `%XX` escapes decoded; anything that is not a valid escape stays as it
/// is. Bytes that are not UTF-8 become U+FFFD.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::ErrorCode;
    use Platform::{Linux, MacOs, Windows};

    const ALL: [Platform; 3] = [Windows, MacOs, Linux];

    fn refused(t: &str, p: Platform) -> String {
        let e = clean_target(t, p).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{t:?} on {p:?}");
        e.message
    }

    fn opens(t: &str, p: Platform) {
        assert_eq!(clean_target(t, p).unwrap(), t, "{t:?} on {p:?}");
    }

    // ------------------------------------------------------- every system

    #[test]
    fn targets_are_trimmed_and_unquoted() {
        for p in ALL {
            assert_eq!(clean_target("  notepad  ", p).unwrap(), "notepad");
            assert_eq!(
                clean_target(" \" https://example.com/a b \" ", p).unwrap(),
                "https://example.com/a b"
            );
            // Only one surrounding pair goes; anything inside stays as written.
            assert_eq!(clean_target("a \"b\" c", p).unwrap(), "a \"b\" c");
            assert_eq!(
                clean_target("notepad.exe file.txt", p).unwrap(),
                "notepad.exe file.txt"
            );
            assert_eq!(
                clean_target("gedit; rm -rf ~", p).unwrap(),
                "gedit; rm -rf ~"
            );
        }
        assert_eq!(
            clean_target("\"C:\\Program Files\\App\\app.exe\"", Windows).unwrap(),
            "C:\\Program Files\\App\\app.exe"
        );
        assert_eq!(
            clean_target("\"/Users/a b/x.txt\"", MacOs).unwrap(),
            "/Users/a b/x.txt"
        );
        assert_eq!(
            clean_target("\"/home/me/My File.txt\"", Linux).unwrap(),
            "/home/me/My File.txt"
        );
    }

    #[test]
    fn empty_targets_are_invalid() {
        for p in ALL {
            for t in ["", "   ", "\"\"", "\"  \"", "\t\n"] {
                let e = clean_target(t, p).unwrap_err();
                assert_eq!(
                    (e.code, e.message.as_str()),
                    (ErrorCode::Invalid, "open: nothing to open"),
                    "{t:?} on {p:?}"
                );
            }
        }
    }

    #[test]
    fn control_characters_are_invalid() {
        for p in ALL {
            for t in [
                "a\nb",
                "a\tb",
                "a\0b",
                "note\u{7}pad",
                "x\u{1b}[0m",
                "a\u{85}b",
            ] {
                let e = clean_target(t, p).unwrap_err();
                assert_eq!(e.code, ErrorCode::Invalid, "{t:?} on {p:?}");
                assert_eq!(e.message, "open: the target contains a control character");
            }
        }
    }

    #[test]
    fn plain_urls_open_everywhere_and_settings_only_on_their_system() {
        for p in ALL {
            for t in [
                "https://example.com/a.js?x=1",
                "HTTP://example.com",
                "mailto:someone@example.com",
            ] {
                opens(t, p);
            }
        }
        opens("ms-settings:display", Windows);
        opens(
            "x-apple.systempreferences:com.apple.preference.security",
            MacOs,
        );
        assert_eq!(
            refused("ms-settings:display", MacOs),
            "open: the scheme \"ms-settings\" is not opened"
        );
        assert_eq!(
            refused("ms-settings:display", Linux),
            "open: the scheme \"ms-settings\" is not opened"
        );
        assert_eq!(
            refused("x-apple.systempreferences:x", Windows),
            "open: the scheme \"x-apple.systempreferences\" is not opened"
        );
        assert_eq!(
            refused("X-Apple.SystemPreferences:x", Linux),
            "open: the scheme \"x-apple.systempreferences\" is not opened"
        );
    }

    #[test]
    fn other_schemes_are_refused_and_named() {
        for p in ALL {
            for (t, scheme) in [
                ("shell:startup", "shell"),
                ("javascript:alert(1)", "javascript"),
                ("search-ms:query=x", "search-ms"),
                ("ms-msdt:/id", "ms-msdt"),
                ("vbscript:x", "vbscript"),
                ("Ftp://example.com", "ftp"),
                ("ms-settings2:x", "ms-settings2"),
                ("x.y+z:thing", "x.y+z"),
                ("smb://server/share", "smb"),
                ("ssh://host", "ssh"),
            ] {
                assert_eq!(
                    refused(t, p),
                    format!("open: the scheme \"{scheme}\" is not opened"),
                    "{t:?} on {p:?}"
                );
            }
            // A colon after other characters is no scheme.
            assert!(clean_target("my notes: draft.txt", p).is_ok());
            assert!(clean_target("1x:thing", p).is_ok());
        }
        // One letter is a drive.
        assert!(clean_target("C:notes.txt", Windows).is_ok());
    }

    #[test]
    fn bare_names_open_everywhere() {
        for p in ALL {
            for t in [
                "TextEdit",
                "notepad",
                "com.apple.TextEdit",
                "Google Chrome",
                "Safari.app",
                "readme.md",
                "my.batch.txt",
            ] {
                opens(t, p);
            }
        }
    }

    #[test]
    fn escapes_are_decoded_once_and_broken_ones_kept() {
        assert_eq!(percent_decoded("a%2Eb%2f%41"), "a.b/A");
        assert_eq!(percent_decoded("100%"), "100%");
        assert_eq!(percent_decoded("%zz%4"), "%zz%4");
        assert_eq!(percent_decoded("%252E"), "%2E");
        assert_eq!(percent_decoded("%FF"), "\u{FFFD}");
    }

    // ------------------------------------------------------------ Windows

    #[test]
    fn windows_programs_documents_folders_and_shortcuts_open() {
        for t in [
            "calc.exe",
            "C:\\Program Files\\App\\app.exe",
            "C:/Users/someone/Documents/report.docx",
            "D:\\photos",
            "..\\notes.txt",
            "C:\\Users\\someone\\Desktop\\App.lnk",
            "file:///C:/Users/someone/report.pdf",
            "file://localhost/C:/notes.txt",
            "FILE://LOCALHOST/C:/notes.txt",
            "file:C:/notes.txt",
            "C:\\scripts.bat\\readme.txt",
        ] {
            opens(t, Windows);
        }
    }

    #[test]
    fn windows_network_and_device_paths_are_refused() {
        for t in [
            "\\\\server\\share\\file.txt",
            "//server/share/file.txt",
            "\\/server/share",
            "/\\server\\share",
            "\\\\?\\C:\\Windows\\notepad.exe",
            "\\\\.\\PhysicalDrive0",
            "\"\\\\server\\share\"",
            "file://server/share/a.txt",
            "file:////server/share/a.txt",
            "file:\\\\server\\share",
            "file:%2F%2Fserver/share",
            "file://%73erver/share",
        ] {
            assert_eq!(
                refused(t, Windows),
                "open: network and device paths are not opened",
                "{t:?}"
            );
        }
    }

    #[test]
    fn windows_script_files_are_refused() {
        for t in [
            "run.bat",
            "C:\\x\\RUN.CMD",
            "C:/x/setup.ps1",
            "mod.psm1",
            "a.vbs",
            "a.VBE",
            "a.js",
            "a.jse",
            "a.wsf",
            "a.wsh",
            "a.hta",
            "a.scr",
            "a.pif",
            "a.reg",
            "run.bat.",
            "run.bat .",
            "C:\\x\\run.bat::$DATA",
            "\"C:\\Program Files\\x\\run.bat\"",
            "file:///C:/x/run.bat",
            "file:///C:/x/run%2Ebat",
            "file://localhost/C:/x/run.cmd",
            "file:C:/x/a.hta",
        ] {
            assert_eq!(
                refused(t, Windows),
                "open: script files are not run",
                "{t:?}"
            );
        }
        // The other systems' scripts are documents here.
        for t in ["run.sh", "a.command", "app.desktop"] {
            opens(t, Windows);
        }
    }

    #[test]
    fn a_leading_dash_is_a_name_on_windows_and_macos() {
        opens("-notes.txt", Windows);
        opens("-notes.txt", MacOs);
    }

    // -------------------------------------------------------------- macOS

    #[test]
    fn macos_files_apps_and_folders_open() {
        for t in [
            "/Users/a/notes.txt",
            "~/Documents",
            "~",
            "/Applications/Safari.app",
            "Safari.app",
            "com.apple.TextEdit",
            "org.mozilla.firefox",
            "file:///Users/a/x.txt",
            "file://localhost/Users/a/x.txt",
            "/Users/a/back\\slash.txt",
            // A backslash is part of the name, so this is no network path.
            "\\\\server\\share",
        ] {
            opens(t, MacOs);
        }
    }

    #[test]
    fn macos_network_paths_are_refused() {
        for t in [
            "//server/share/a.txt",
            "file://server/share/a.txt",
            "file:////server/share",
            "file://%73erver/x",
        ] {
            assert_eq!(
                refused(t, MacOs),
                "open: network and device paths are not opened",
                "{t:?}"
            );
        }
    }

    #[test]
    fn macos_script_files_are_refused() {
        for t in [
            "/Users/a/run.command",
            "run.tool",
            "/Users/a/x.terminal",
            "a.scpt",
            "a.scptd",
            "a.applescript",
            "/Users/a/Do It.workflow",
            "a.action",
            "link.inetloc",
            "link.fileloc",
            "app.jar",
            "/tmp/run.sh",
            "~/x.BASH",
            "x.Zsh",
            "file:///Users/a/run.command",
            "file:///Users/a/run%2Ecommand",
            "file://localhost/tmp/run.sh",
        ] {
            assert_eq!(refused(t, MacOs), "open: script files are not run", "{t:?}");
        }
        // Windows scripts are documents here.
        for t in ["run.bat", "a.ps1", "a.js"] {
            opens(t, MacOs);
        }
    }

    // -------------------------------------------------------------- Linux

    #[test]
    fn linux_files_and_names_open() {
        for t in [
            "/home/me/notes.txt",
            "~/Documents",
            "./notes.txt",
            "./-name",
            "gedit",
            "file:///home/me/x.pdf",
            "file://localhost/home/me/x.pdf",
            "/home/me/back\\slash.txt",
            "\\\\server\\share",
        ] {
            opens(t, Linux);
        }
    }

    #[test]
    fn linux_leading_dash_is_invalid() {
        for t in ["--help", " -x", "\"-x\"", "-"] {
            let e = clean_target(t, Linux).unwrap_err();
            assert_eq!(e.code, ErrorCode::Invalid, "{t:?}");
            assert_eq!(
                e.message,
                "open: the target starts with \"-\"; give a path such as ./-name"
            );
        }
    }

    #[test]
    fn linux_network_paths_are_refused() {
        for t in [
            "//server/share/a.txt",
            "file://server/share/a.txt",
            "file:////server/share",
            "file://%73erver/x",
        ] {
            assert_eq!(
                refused(t, Linux),
                "open: network and device paths are not opened",
                "{t:?}"
            );
        }
    }

    #[test]
    fn linux_script_files_are_refused() {
        for t in [
            "/home/me/app.desktop",
            "run.sh",
            "a.bash",
            "a.zsh",
            "a.csh",
            "a.ksh",
            "a.fish",
            "setup.run",
            "setup.bin",
            "/home/me/App.AppImage",
            "app.jar",
            "~/x.SH",
            "file:///home/me/app.desktop",
            "file:///home/me/run%2Esh",
            "file://localhost/tmp/run.sh",
        ] {
            assert_eq!(refused(t, Linux), "open: script files are not run", "{t:?}");
        }
        for t in ["run.bat", "a.command"] {
            opens(t, Linux);
        }
    }
}
