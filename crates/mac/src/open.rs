//! `open`: decide what a target is. Pure: the workspace call that opens it
//! lives in `mac/open.rs`.
//!
//! The target is handed to the workspace whole, as one thing to open. It is
//! never split into a program and arguments and never passed to a shell, so
//! `open` cannot run a command line.

use deskhawk_core::{Error, Program, Result};
use deskhawk_scene::open::Platform;

/// What kind of thing a target names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    /// An address with a scheme ("https://…", "mailto:…").
    Url(String),
    /// A file, folder or app bundle by path. A leading "~" still stands for
    /// the home folder here.
    Path(String),
    /// An app by bundle identifier ("com.apple.TextEdit").
    BundleId(String),
    /// An app by name ("TextEdit", "Safari.app").
    AppName(String),
}

/// Check and tidy a target with the shared rules for macOS (see
/// `deskhawk_scene::open`): white space and one pair of quotes dropped,
/// empty targets and control characters `Invalid`, network paths, other
/// schemes and script files `Refused`.
pub fn clean_target(target: &str) -> Result<&str> {
    deskhawk_scene::open::clean_target(target, Platform::MacOs)
}

fn looks_like_a_bundle_id(t: &str) -> bool {
    t.matches('.').count() >= 2
        && !t.to_ascii_lowercase().ends_with(".app")
        && !t.starts_with('.')
        && !t.ends_with('.')
        && !t.contains("..")
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Decide what a target is.
pub fn classify(target: &str) -> Result<OpenTarget> {
    let t = clean_target(target)?;
    if t.starts_with('/') || t == "~" || t.starts_with("~/") {
        return Ok(OpenTarget::Path(t.to_string()));
    }
    if t.starts_with("./") || t.starts_with("../") {
        return Err(Error::invalid("open: a file needs its full path"));
    }
    if deskhawk_scene::open::scheme(t).is_some() {
        return Ok(OpenTarget::Url(t.to_string()));
    }
    if looks_like_a_bundle_id(t) {
        return Ok(OpenTarget::BundleId(t.to_string()));
    }
    if t.contains('/') {
        return Err(Error::invalid("open: a file needs its full path"));
    }
    Ok(OpenTarget::AppName(t.to_string()))
}

/// Replace a leading "~" with the home folder.
pub fn expand_home(path: &str, home: &str) -> String {
    if path == "~" {
        home.to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{}/{rest}", home.trim_end_matches('/'))
    } else {
        path.to_string()
    }
}

/// The folders an app is looked for in, in order.
pub fn app_folders(home: &str) -> Vec<String> {
    let mut out: Vec<String> = [
        "/Applications",
        "/System/Applications",
        "/System/Applications/Utilities",
        "/Applications/Utilities",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if !home.is_empty() {
        out.push(format!("{}/Applications", home.trim_end_matches('/')));
    }
    out
}

/// The bundle file name an app name stands for, lower case: "TextEdit" and
/// "textedit.app" are both "textedit.app".
pub fn bundle_file_name(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    if lower.ends_with(".app") {
        lower
    } else {
        format!("{lower}.app")
    }
}

/// Is this the path of an app bundle?
pub fn is_bundle(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    name.len() > ".app".len() && name.ends_with(".app")
}

/// The app at this path as the person knows it. `shown` is what Finder writes
/// under it, with or without ".app"; `called` is what the app calls itself,
/// by which the window list names it.
pub fn program(path: &str, shown: &str, called: Option<String>) -> Option<Program> {
    let bare = |name: &str| {
        let name = name.trim();
        let end = name.len().saturating_sub(".app".len());
        match name.get(end..) {
            Some(kind) if kind.eq_ignore_ascii_case(".app") => name[..end].to_string(),
            _ => name.to_string(),
        }
    };
    let file = bare(path.rsplit('/').next()?);
    let name = match bare(shown) {
        name if name.is_empty() => file.clone(),
        name => name,
    };
    Some(Program {
        app: called.unwrap_or(file).trim().to_lowercase(),
        id: path.to_string(),
        name,
    })
    .filter(|program| !program.name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::ErrorCode;

    #[test]
    fn targets_are_tidied_and_checked_by_the_shared_rules() {
        assert_eq!(clean_target("  TextEdit ").unwrap(), "TextEdit");
        assert_eq!(
            clean_target("\"/Users/a b/x.txt\"").unwrap(),
            "/Users/a b/x.txt"
        );
        assert_eq!(clean_target("").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(clean_target("\"\"").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(clean_target("a\nb").unwrap_err().code, ErrorCode::Invalid);
    }

    #[test]
    fn scripts_network_paths_and_other_schemes_are_refused_before_classifying() {
        for (target, message) in [
            ("/Users/a/run.command", "open: script files are not run"),
            ("~/x.sh", "open: script files are not run"),
            ("./run.sh", "open: script files are not run"),
            (
                "file:///Users/a/run%2Ecommand",
                "open: script files are not run",
            ),
            (
                "//server/share",
                "open: network and device paths are not opened",
            ),
            (
                "file://server/share/a.txt",
                "open: network and device paths are not opened",
            ),
            (
                "smb://server/share",
                "open: the scheme \"smb\" is not opened",
            ),
            (
                "ms-settings:display",
                "open: the scheme \"ms-settings\" is not opened",
            ),
        ] {
            let e = classify(target).unwrap_err();
            assert_eq!(
                (e.code, e.message.as_str()),
                (ErrorCode::Refused, message),
                "{target}"
            );
        }
    }

    #[test]
    fn addresses_paths_bundle_ids_and_names_are_told_apart() {
        let cases = [
            (
                "https://example.com/a?b=c",
                OpenTarget::Url("https://example.com/a?b=c".into()),
            ),
            (
                "mailto:someone@example.com",
                OpenTarget::Url("mailto:someone@example.com".into()),
            ),
            (
                "file:///Users/a/x.txt",
                OpenTarget::Url("file:///Users/a/x.txt".into()),
            ),
            (
                "x-apple.systempreferences:com.apple.preference.security",
                OpenTarget::Url("x-apple.systempreferences:com.apple.preference.security".into()),
            ),
            (
                "/Users/a/notes.txt",
                OpenTarget::Path("/Users/a/notes.txt".into()),
            ),
            ("~/Documents", OpenTarget::Path("~/Documents".into())),
            ("~", OpenTarget::Path("~".into())),
            (
                "/Applications/Safari.app",
                OpenTarget::Path("/Applications/Safari.app".into()),
            ),
            (
                "com.apple.TextEdit",
                OpenTarget::BundleId("com.apple.TextEdit".into()),
            ),
            (
                "org.mozilla.firefox",
                OpenTarget::BundleId("org.mozilla.firefox".into()),
            ),
            ("TextEdit", OpenTarget::AppName("TextEdit".into())),
            ("Google Chrome", OpenTarget::AppName("Google Chrome".into())),
            ("Safari.app", OpenTarget::AppName("Safari.app".into())),
            ("notes.txt", OpenTarget::AppName("notes.txt".into())),
        ];
        for (target, want) in cases {
            assert_eq!(classify(target).unwrap(), want, "{target}");
        }
    }

    #[test]
    fn a_command_line_is_one_name_and_never_a_command() {
        // Whatever the text is, it stays one target: here an app name that
        // does not exist.
        assert_eq!(
            classify("rm -rf ~").unwrap(),
            OpenTarget::AppName("rm -rf ~".into())
        );
        assert_eq!(
            classify("TextEdit; say hi").unwrap(),
            OpenTarget::AppName("TextEdit; say hi".into())
        );
        assert_eq!(
            classify("a b:c").unwrap(),
            OpenTarget::AppName("a b:c".into())
        );
    }

    #[test]
    fn relative_paths_are_refused() {
        for target in ["./notes.txt", "../x", "bin/tool"] {
            assert_eq!(
                classify(target).unwrap_err().code,
                ErrorCode::Invalid,
                "{target}"
            );
        }
    }

    #[test]
    fn home_and_app_folders() {
        assert_eq!(
            expand_home("~/Documents/a.txt", "/Users/ada"),
            "/Users/ada/Documents/a.txt"
        );
        assert_eq!(expand_home("~", "/Users/ada/"), "/Users/ada/");
        assert_eq!(expand_home("/tmp/x", "/Users/ada"), "/tmp/x");
        let folders = app_folders("/Users/ada");
        assert_eq!(folders.first().map(String::as_str), Some("/Applications"));
        assert_eq!(
            folders.last().map(String::as_str),
            Some("/Users/ada/Applications")
        );
        assert_eq!(app_folders("").len(), 4);
        assert_eq!(bundle_file_name("TextEdit"), "textedit.app");
        assert_eq!(bundle_file_name(" Safari.APP "), "safari.app");
    }

    #[test]
    fn an_app_has_the_name_that_is_shown_and_the_one_its_windows_go_by() {
        let one = |path: &str, shown: &str, called: Option<&str>| {
            let p = program(path, shown, called.map(str::to_string)).unwrap();
            assert_eq!(p.id, path);
            (p.name, p.app)
        };
        let pair = |name: &str, app: &str| (name.to_string(), app.to_string());
        let path = "/Applications/Visual Studio Code.app";
        assert_eq!(
            one(path, "Visual Studio Code", Some("Code")),
            pair("Visual Studio Code", "code")
        );
        // Finder shows the ending when it is told to.
        assert_eq!(
            one("/System/Applications/Notes.app", "Notizen.app", None),
            pair("Notizen", "notes")
        );
        assert_eq!(one("/Applications/A.app", " ", None), pair("A", "a"));
        for path in ["/Applications/A.app", "/x/B.APP"] {
            assert!(is_bundle(path), "{path}");
        }
        for path in ["/Applications", "/x/.app", "/x/A.apps", "/A.app/Contents"] {
            assert!(!is_bundle(path), "{path}");
        }
    }
}
