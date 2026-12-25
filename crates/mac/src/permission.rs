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
//! the steps on the install page, and warns of the button that ends the
//! protection for all apps.

use std::sync::OnceLock;

/// Major and minor version of macOS.
pub(crate) type Version = (i64, i64);

macro_rules! off {
    ($place:literal) => {
        concat!(
            "Accessibility is off: turn it on in System Settings > Privacy & Security",
            $place
        )
    };
}

/// The warning comes first and the name of the override last, because the
/// message is cut in places (after 160 characters in the pilot, after 300 on
/// the command line, there also with words in front of it): whoever reads the
/// name has read the warning.
macro_rules! maybe_override {
    () => {
        " From 27.3 never click Bypass System Protections; read zakky8.github.io/deskhawk/install.html#mac-permission: it may be System & App Protection Override (untested)."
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

    /// Every version that gets a sentence of its own, and the unknown ones.
    const VERSIONS: [Option<Version>; 8] = [
        Some((14, 0)),
        Some((26, 0)),
        Some((27, 0)),
        Some((27, 3)),
        Some((27, 4)),
        Some((28, 0)),
        Some((10, 16)),
        None,
    ];

    /// `limit_tests.rs` in the `deskhawk` crate has the two long ones too, for
    /// the words that the command puts in front of them.
    #[test]
    fn the_sentences_word_for_word() {
        const FROM_27_3: &str = " From 27.3 never click Bypass System Protections; read zakky8.github.io/deskhawk/install.html#mac-permission: it may be System & App Protection Override (untested).";
        let start = "Accessibility is off: turn it on in System Settings > Privacy & Security";
        assert_eq!(
            sentence(Some((27, 3))),
            format!("{start} > Accessibility.{FROM_27_3}")
        );
        assert_eq!(
            sentence(None),
            format!(
                "{start} > Accessibility (27.0-27.2: Device Control and Data Access).{FROM_27_3}"
            )
        );
    }

    #[test]
    fn nobody_is_sent_to_the_override_without_the_doubt_and_the_steps() {
        for version in [Some((27, 3)), Some((27, 4)), Some((28, 0)), None] {
            let said = sentence(version);
            let mut from = 0;
            for part in [
                "> Accessibility",
                "From 27.3 never click Bypass System Protections",
                "read zakky8.github.io/deskhawk/install.html#mac-permission",
                "it may be System & App Protection Override (untested)",
            ] {
                let at = said[from..].find(part);
                from += at.unwrap_or_else(|| panic!("{version:?}: no {part:?} there: {said}"));
            }
        }
    }

    #[test]
    fn wherever_it_is_cut_the_override_never_stands_without_its_warning() {
        // What the program can put in front: nothing, the words of `confirm`,
        // and those of a step whose window had come to the front.
        for before in [
            "",
            "not pressed: what it would press could not be read (",
            "e12 could not be found again after its window came to the front: ",
        ] {
            for version in VERSIONS {
                let said = format!("{before}{}", sentence(version));
                assert!(said.is_ascii());
                for cut in 0..=said.len() {
                    let seen = &said[..cut];
                    assert!(
                        !seen.contains("System & App")
                            || seen.contains("never click Bypass System Protections;"),
                        "{version:?} cut at {cut}: {seen}"
                    );
                }
                // The command line shows all of it, with the words of
                // `confirm` at least the warning and the address, and
                // always the warning.
                let seen = &said[..said.len().min(300)];
                assert!(!before.is_empty() || seen == said, "{}", said.len());
                if said.contains("Bypass") {
                    assert!(seen.contains("System Protections;"), "{seen}");
                    let whole = seen.contains("#mac-permission:");
                    assert!(whole || before.starts_with("e12"), "{seen}");
                }
            }
        }
    }

    #[test]
    fn a_version_that_cannot_be_trusted_gets_every_entry() {
        for version in [None, Some((10, 16)), Some((16, 0)), Some((17, 3))] {
            assert_eq!(sentence(version), ANY, "{version:?}");
        }
    }
}
