//! Which chords the system itself answers, whatever app is in front.
//!
//! An app limit looks at the window that has the keyboard. That says nothing
//! about a chord that never gets to that window: Windows+E opens a file
//! manager from inside any app. So a limit refuses these chords as well.
//!
//! The chords are the ones that the systems document as opening, showing or
//! switching to something outside the app in front, or as ending or locking
//! the session. Read on 2026-12-25:
//!
//! - Windows: "Keyboard shortcuts in Windows", support.microsoft.com. Alt+Space
//!   is the menu of the window in front there, but Copilot and other launchers
//!   take it for themselves, so it is refused as well.
//! - macOS: "Mac keyboard shortcuts", support.apple.com/102650. F3, F4 and
//!   F11 without another key, and Control with Left or Right, are not on it
//!   and are refused as well.
//! - Linux: GNOME Help "Useful keyboard shortcuts", docs.xfce.org/xfce/xfwm4
//!   "Keyboard shortcuts" and KDE "Common Keyboard Shortcuts". The desktops
//!   differ and the engine does not know which one runs, so all of them count.
//!
//! The rule goes by the keys that the parser found and not by the text, so
//! another spelling, order or case of a chord is the same chord. A chord with
//! one more modifier counts too: Shift only turns the direction of Alt+Tab.
//! A shortcut that a person or a program has set up is not known here.

use crate::keys::*;
use crate::open::Platform;
use deskhawk_core::Result;

const VK_D: u16 = 0x44;
const VK_H: u16 = 0x48;
const VK_Q: u16 = 0x51;
const VK_3: u16 = 0x33;
const VK_6: u16 = 0x36;
const VK_8: u16 = 0x38;
const VK_F3: u16 = VK_F1 + 2;
const VK_F4: u16 = VK_F1 + 3;
const VK_F5: u16 = VK_F1 + 4;
const VK_F8: u16 = VK_F1 + 7;
const VK_F11: u16 = VK_F1 + 10;
const VK_F24: u16 = VK_F1 + 23;

/// Why a chord of the system is not for the app in front.
pub const SYSTEM_CHORD: &str = "the system answers this chord, not the app in front";
/// Why a modifier alone is not sent.
pub const LONE_MODIFIER: &str =
    "a modifier key alone can act together with the key of another step";

/// Why an app limit does not let this chord out, or `None` when it is one for
/// the app in front. With no platform the chords of all systems count. A chord
/// that cannot be read is an error, so a caller that sends only after `None`
/// never sends it.
///
/// A modifier alone is not let out on any system. With Sticky Keys on it stays
/// down for the key of the next step, so Alt and then Tab are Alt+Tab, and
/// Shift pressed five times is what brings up the question of Windows whether
/// to turn that on. Each step is looked at alone, so the first half is refused.
pub fn kept_back(chord: &str, platform: Option<Platform>) -> Result<Option<&'static str>> {
    let keys = parse_chord(&with_mac_names(chord))?;
    if on_any(platform, |system| takes(&keys, system)) {
        return Ok(Some(SYSTEM_CHORD));
    }
    Ok(keys.iter().all(|k| k.modifier).then_some(LONE_MODIFIER))
}

/// The same for the modifiers that a click holds. They go down before the
/// click and up after it, so the Windows or Super key is a chord there too.
/// With Command a click stays a click in the app.
pub fn kept_back_with_click(
    with: &str,
    platform: Option<Platform>,
) -> Result<Option<&'static str>> {
    let keys = parse_modifiers(&with_mac_names(with))?;
    let win = keys.iter().any(|k| is_win(k.vk));
    let taken = on_any(platform, |system| win && system != Platform::MacOs);
    Ok(taken.then_some(SYSTEM_CHORD))
}

fn on_any(platform: Option<Platform>, takes: impl Fn(Platform) -> bool) -> bool {
    match platform {
        Some(system) => takes(system),
        None => [Platform::Windows, Platform::MacOs, Platform::Linux]
            .into_iter()
            .any(takes),
    }
}

fn is_win(vk: u16) -> bool {
    matches!(vk, VK_LWIN | VK_RWIN)
}

fn takes(keys: &[Key], system: Platform) -> bool {
    let held = |vk: u16| keys.iter().any(|k| k.modifier && k.vk == vk);
    let (ctrl, shift, alt) = (held(VK_CONTROL), held(VK_SHIFT), held(VK_MENU));
    let win = keys.iter().any(|k| is_win(k.vk));
    // 0 for a modifier alone.
    let key = keys.iter().find(|k| !k.modifier).map_or(0, |k| k.vk);
    match system {
        // Start, and every shortcut of the Windows key. Switching windows,
        // Start by Ctrl+Esc, the Task Manager and the security screen, and
        // Alt+Space for Copilot and other launchers. Alt+F4 acts on the window
        // in front, which the limit checks.
        Platform::Windows => {
            win || match key {
                VK_TAB | VK_SPACE => alt,
                VK_ESCAPE => alt || ctrl,
                VK_DELETE => ctrl && alt,
                _ => false,
            }
        }
        // Command is what apps use for their own shortcuts here, so its
        // chords are named one by one.
        Platform::MacOs => match key {
            // Pressed twice, Command alone opens Siri where that is set.
            0 => win,
            // Spotlight, Siri, the character viewer; the app switcher; Force
            // Quit; VoiceOver and the accessibility shortcuts.
            VK_SPACE | VK_TAB | VK_ESCAPE => win,
            VK_F5 => win || ctrl,
            // Mission Control and the spaces.
            VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN => ctrl,
            // The keys of Mission Control and Launchpad, and Show Desktop.
            // Whether they come as such from here was not tried.
            VK_F3 | VK_F4 | VK_F11 => true,
            // The keyboard goes to the menu bar, the Dock, the next window or
            // the status menus, while the same window stays in front.
            VK_F1..=VK_F8 => ctrl,
            // Pictures of the screen.
            VK_3..=VK_6 => win && shift,
            // Lock the screen, log out.
            VK_Q => win && (shift || ctrl),
            // Show or hide the Dock; hide all other apps.
            VK_D | VK_H => win && alt,
            // The colours and the contrast of the whole screen.
            VK_8 | VK_OEM_COMMA | VK_OEM_PERIOD => win && ctrl && alt,
            _ => false,
        },
        // Each desktop fills Ctrl+Alt in its own way: a terminal, a file
        // manager, the lock, the log-out box, workspaces, text consoles.
        Platform::Linux => {
            win || (ctrl && alt)
                || match key {
                    // Alt+Space, F1, F2 and F3 are launchers and finders.
                    VK_TAB | VK_SPACE => alt,
                    VK_ESCAPE => alt || ctrl,
                    VK_F1..=VK_F24 => ctrl || (alt && key <= VK_F3),
                    _ => false,
                }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::ErrorCode;
    use Platform::{Linux, MacOs, Windows};

    fn all(chords: &str, system: Platform, taken: bool) {
        for chord in chords.split_whitespace() {
            let got = kept_back(chord, Some(system)).unwrap_or_else(|e| panic!("{chord}: {e}"));
            assert_eq!(got, taken.then_some(SYSTEM_CHORD), "{chord} on {system:?}");
            // One that any system takes is taken where the system is unknown.
            if taken {
                assert_eq!(kept_back(chord, None), Ok(Some(SYSTEM_CHORD)), "{chord}");
            }
        }
    }

    #[test]
    fn what_windows_answers_itself() {
        all(
            "win win+e win+r win+1 win+d win+tab win+space win+shift+s win+ctrl+right \
             alt+tab alt+shift+tab ctrl+alt+tab alt+esc alt+shift+esc alt+space alt+shift+space \
             ctrl+esc ctrl+shift+esc ctrl+alt+delete",
            Windows,
            true,
        );
        // These go to the app in front.
        all(
            "a enter esc tab shift+tab ctrl+tab ctrl+shift+tab ctrl+s ctrl+shift+s ctrl+alt+s \
             alt+f alt+f4 alt+enter shift+space ctrl+space f1 f4 f11 ctrl+f4 delete ctrl+delete \
             ctrl+shift+delete alt+left ctrl+left",
            Windows,
            false,
        );
    }

    #[test]
    fn what_macos_answers_itself() {
        all(
            "cmd cmd+space cmd+alt+space ctrl+cmd+space cmd+shift+space \
             cmd+tab cmd+shift+tab cmd+alt+esc cmd+alt+shift+esc \
             ctrl+up ctrl+down ctrl+left ctrl+right ctrl+shift+up \
             f3 f4 f11 cmd+f3 alt+f3 ctrl+f1 ctrl+f2 ctrl+f3 ctrl+f4 ctrl+f8 ctrl+shift+f6 \
             cmd+f5 cmd+alt+f5 cmd+shift+3 cmd+shift+4 cmd+shift+5 cmd+shift+6 \
             cmd+ctrl+shift+4 ctrl+cmd+q cmd+shift+q cmd+alt+shift+q cmd+alt+d \
             cmd+alt+h ctrl+alt+cmd+8 ctrl+alt+cmd+, ctrl+alt+cmd+.",
            MacOs,
            true,
        );
        // Command is the ordinary modifier of an app here.
        all(
            "a enter esc tab ctrl+tab cmd+c cmd+s cmd+shift+s cmd+q cmd+alt+q cmd+h cmd+w \
             cmd+d cmd+3 cmd+shift+2 cmd+shift+7 cmd+` cmd+left cmd+up alt+left shift+up up \
             space ctrl+space alt+tab f1 f5 f12 ctrl+a ctrl+f9 cmd+8 cmd+, \
             cmd+alt+8 cmd+shift+h ctrl+alt+space",
            MacOs,
            false,
        );
    }

    #[test]
    fn what_a_linux_desktop_answers_itself() {
        all(
            "win win+a win+l win+shift+pageup alt+tab alt+shift+tab ctrl+alt+tab alt+esc \
             ctrl+esc ctrl+shift+esc alt+space alt+f1 alt+f2 alt+f3 \
             ctrl+alt+t ctrl+alt+delete ctrl+alt+f1 ctrl+alt+f12 ctrl+alt+left ctrl+alt+l \
             ctrl+alt+d ctrl+alt+backspace ctrl+alt+shift+r ctrl+f1 ctrl+f9 ctrl+f12",
            Linux,
            true,
        );
        all(
            "a enter esc tab ctrl+tab ctrl+s ctrl+shift+s alt+f alt+f4 alt+left ctrl+left \
             f1 f2 f11 shift+f10 ctrl+space ctrl+delete alt+insert alt+delete",
            Linux,
            false,
        );
    }

    /// With Sticky Keys on, the first of two steps is a modifier alone.
    #[test]
    fn a_modifier_alone_is_kept_back_everywhere() {
        for system in [Some(Windows), Some(MacOs), Some(Linux), None] {
            for lone in [
                "shift",
                "Ctrl",
                "control",
                "ALT",
                "option",
                "opt",
                "shift+SHIFT",
            ] {
                assert_eq!(kept_back(lone, system), Ok(Some(LONE_MODIFIER)), "{lone}");
            }
            for win in ["win", "meta", "cmd", "Command"] {
                assert_eq!(kept_back(win, system), Ok(Some(SYSTEM_CHORD)), "{win}");
            }
            // The key that would be the second step is an ordinary one.
            assert_eq!(kept_back("tab", system), Ok(None));
        }
    }

    /// Every order, case and name of the same keys has the same answer.
    #[test]
    fn no_spelling_goes_around_it() {
        for (system, spellings) in [
            (
                Windows,
                &[
                    "win+e",
                    "WIN+E",
                    "e+win",
                    " Win + e ",
                    "meta+e",
                    "Cmd+E",
                    "command+e",
                    "win+win+e",
                    "win+shift+e",
                    "shift+e+win",
                ][..],
            ),
            (
                Windows,
                &["tab+alt", "ALT+TAB", "shift+tab+alt", "option+tab"],
            ),
            (
                Windows,
                &["escape+control", "Ctrl+Escape", "shift+esc+ctrl"],
            ),
            (
                MacOs,
                &[
                    "command+space",
                    "space+cmd",
                    "win+space",
                    "META+Space",
                    "Command + SPACE",
                ],
            ),
            (MacOs, &["opt+command+esc", "escape+option+cmd"]),
            (MacOs, &["up+control", "CTRL+UP"]),
            (
                Linux,
                &["del+alt+ctrl", "control+alt+del", "alt+ctrl+delete"],
            ),
        ] {
            for chord in spellings {
                assert_eq!(
                    kept_back(chord, Some(system)),
                    Ok(Some(SYSTEM_CHORD)),
                    "{chord:?}"
                );
            }
        }
    }

    /// The parser has no name for these keys, so no step can send them. Who
    /// adds such a name must say in `takes` what a limit does with it.
    #[test]
    fn keys_without_a_name_are_refused_as_unreadable() {
        for chord in [
            "printscreen",
            "prtscn",
            "print",
            "alt+printscreen",
            "fn",
            "globe",
            "fn+a",
            "f25",
            "volumeup",
            "mute",
            "playpause",
            "browserhome",
            "launchmail",
            "sleep",
            "power",
            "super+e",
            "lwin+e",
            "rwin+e",
            "ralt+tab",
            "altgr+tab",
            "",
            "win+",
            "win+shift",
            "win+e+r",
            "0x5b",
            "vk_lwin",
        ] {
            for system in [Some(Windows), Some(MacOs), Some(Linux), None] {
                let e = kept_back(chord, system).expect_err(chord);
                assert_eq!(e.code, ErrorCode::Invalid, "{chord:?}");
            }
        }
    }

    #[test]
    fn a_click_with_the_windows_key() {
        for with in ["win", "ctrl+win", "META+shift", "command"] {
            assert_eq!(
                kept_back_with_click(with, Some(Windows)),
                Ok(Some(SYSTEM_CHORD))
            );
            assert_eq!(
                kept_back_with_click(with, Some(Linux)),
                Ok(Some(SYSTEM_CHORD))
            );
            assert_eq!(kept_back_with_click(with, None), Ok(Some(SYSTEM_CHORD)));
            assert_eq!(kept_back_with_click(with, Some(MacOs)), Ok(None));
        }
        for with in ["ctrl", "ctrl+shift", "alt"] {
            assert_eq!(kept_back_with_click(with, None), Ok(None), "{with}");
        }
        assert!(kept_back_with_click("win+e", None).is_err());
    }
}
