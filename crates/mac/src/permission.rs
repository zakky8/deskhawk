//! Where a person allows what macOS calls Accessibility access. The entry of
//! System Settings that holds it has had three names, so the sentence depends
//! on the version of macOS.
//!
//! Sources, read on 2026-12-25:
//!
//! - <https://support.apple.com/en-us/148830>: with macOS 27.3 the access is
//!   called System & App Protection Override for apps that have no
//!   entitlement to provide assistive technologies. DeskHawk has none.
//! - <https://developer.apple.com/news/?id=oqng0zjk>: before that split the
//!   one setting was called Device Control and Data Access.
//! - <https://learn.microsoft.com/en-us/purview/endpoint-dlp-macos-27-changes>:
//!   it had that name in macOS 27, and Accessibility in the versions before.
//!
//! From 27.3 on there are two entries, that one and Accessibility. Apple's news
//! says that known apps, which it does not name, are not affected for now.
//! Which entry DeskHawk needs there has not been checked on a Mac. So the
//! sentence names Accessibility first, sends nobody to the other one without
//! the steps of issue 29, and warns of the button that ends the protection for all apps.

use std::sync::OnceLock;

/// Major and minor version of macOS.
pub(crate) type Version = (i64, i64);

macro_rules! off {
    ($place:literal) => {
        concat!(
            "Accessibility is off for this app: turn it on in System Settings > Privacy & Security",
            $place
        )
    };
}

macro_rules! maybe_override {
    () => {
        " From 27.3 it may be System & App Protection Override (unchecked): first read github.com/zakky8/deskhawk/issues/29, never click Bypass System Protections."
    };
}

const UNTIL_26: &str = off!(" > Accessibility.");
const SINCE_27_0: &str = off!(" > Device Control and Data Access.");
const SINCE_27_3: &str = concat!(off!(" > Accessibility."), maybe_override!());
const ANY: &str = concat!(
    off!(" > Accessibility (27.0-27.2: Device Control and Data Access)."),
    maybe_override!()
);

/// The sentence for a Mac with this version. All three names when the version
/// is not known, or is one that macOS may give in place of the real one: a
/// program built with an older SDK may be told a version such as 10.16 or 16
/// (from memory, not checked at a source).
fn sentence(version: Option<Version>) -> &'static str {
    match version {
        Some((11..=15 | 26, _)) => UNTIL_26,
        Some((27, 0..=2)) => SINCE_27_0,
        Some((27, 3..)) | Some((28.., _)) => SINCE_27_3,
        _ => ANY,
    }
}

/// What to turn on, and where, when this process may not use the
/// accessibility API.
pub(crate) fn no_accessibility() -> &'static str {
    static SAID: OnceLock<&'static str> = OnceLock::new();
    SAID.get_or_init(|| sentence(running()))
}

#[cfg(target_os = "macos")]
fn running() -> Option<Version> {
    let version = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
    Some((version.majorVersion as i64, version.minorVersion as i64))
}

#[cfg(not(target_os = "macos"))]
fn running() -> Option<Version> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "Privacy & Security > Accessibility.";
    const MIDDLE: &str = "Privacy & Security > Device Control and Data Access.";

    #[test]
    fn each_version_gets_the_entry_that_it_has() {
        for (version, entry) in [
            ((14, 0), OLD),
            ((15, 7), OLD),
            ((26, 0), OLD),
            ((26, 9), OLD),
            ((27, 0), MIDDLE),
            ((27, 2), MIDDLE),
        ] {
            let said = sentence(Some(version));
            assert!(said.ends_with(entry), "{version:?}: {said}");
        }
    }

    #[test]
    fn nobody_is_sent_to_the_override_without_the_doubt_and_the_steps() {
        for version in [Some((27, 3)), Some((27, 4)), Some((28, 0)), None] {
            let said = sentence(version);
            let first = said.find("> Accessibility").expect("it comes first");
            let other = said.find("System & App Protection Override").unwrap();
            assert!(first < other, "{version:?}: {said}");
            for part in [
                "From 27.3 it may be System & App Protection Override (unchecked)",
                "first read github.com/zakky8/deskhawk/issues/29",
                "never click Bypass System Protections",
            ] {
                assert!(said.contains(part), "{version:?}: {said}");
            }
            // The command line cuts an error after 300 characters, and the
            // warning stands at the end.
            assert!(said.len() <= 300, "{version:?}: {}", said.len());
        }
    }

    #[test]
    fn a_version_that_cannot_be_trusted_gets_every_entry() {
        for version in [None, Some((10, 16)), Some((16, 0)), Some((17, 3))] {
            let said = sentence(version);
            for name in [
                "> Accessibility (27.0-27.2: Device Control and Data Access).",
                "From 27.3 it may be System & App Protection Override",
            ] {
                assert!(said.contains(name), "{version:?}: {said}");
            }
        }
    }
}
