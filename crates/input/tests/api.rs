//! The public functions, as far as they can be checked without sending any
//! input, taking the focus, starting a program or touching the clipboard.
//! Everything here refuses before it reaches the desktop, or does nothing.

use deskhawk_input as input;
use deskhawk_input::ErrorCode;
#[cfg(windows)]
use deskhawk_input::MouseButton;

#[test]
fn a_chord_parses_through_the_public_function() {
    let keys = input::parse_chord("Ctrl+Shift+S").unwrap();
    assert_eq!(keys.len(), 3);
    assert!(keys[0].modifier && keys[1].modifier && !keys[2].modifier);
    assert_eq!((keys[0].vk, keys[1].vk, keys[2].vk), (0x11, 0x10, 0x53));
    assert_eq!(input::parse_chord("").unwrap_err().code, ErrorCode::Invalid);
}

#[test]
fn the_tag_and_the_default_configuration_are_as_published() {
    assert_eq!(input::INPUT_TAG, 0x5045_5247);
    let config = input::GuardConfig::default();
    assert_eq!(config.stop_hotkey, "ctrl+alt+shift+x");
    assert_eq!(config.pause_ms, 1500);
    assert!(config.watch_input);
}

#[cfg(windows)]
mod windows_only {
    use super::*;

    #[test]
    fn a_bad_chord_is_invalid_and_presses_nothing() {
        for chord in ["", "ctrl+", "ctrl+shift", "a+b", "ctrl+nonsense"] {
            assert_eq!(
                input::press(chord).unwrap_err().code,
                ErrorCode::Invalid,
                "{chord:?}"
            );
        }
    }

    #[test]
    fn a_click_count_outside_1_to_3_is_invalid() {
        for count in [0u8, 4, 200] {
            let err = input::click_at(10, 10, MouseButton::Left, count).unwrap_err();
            assert_eq!(err.code, ErrorCode::Invalid, "count {count}");
        }
    }

    #[test]
    fn a_point_on_no_screen_is_invalid_and_moves_nothing() {
        input::ensure_dpi_aware();
        input::ensure_dpi_aware();
        for (x, y) in [
            (1_000_000, 1_000_000),
            (-1_000_000, 5),
            (i32::MAX, i32::MIN),
        ] {
            assert_eq!(input::move_to(x, y).unwrap_err().code, ErrorCode::Invalid);
            assert_eq!(
                input::click_at(x, y, MouseButton::Left, 1)
                    .unwrap_err()
                    .code,
                ErrorCode::Invalid
            );
            assert_eq!(
                input::scroll_at(x, y, 0, 1).unwrap_err().code,
                ErrorCode::Invalid
            );
        }
    }

    #[test]
    fn a_huge_scroll_is_invalid() {
        assert_eq!(
            input::scroll_at(10, 10, 0, 1001).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(
            input::scroll_at(10, 10, -1001, 0).unwrap_err().code,
            ErrorCode::Invalid
        );
    }

    #[test]
    fn typing_nothing_does_nothing() {
        assert!(input::type_text("").is_ok());
        // "\r" alone is dropped, so this sends no event either.
        assert!(input::type_text("\r").is_ok());
    }

    #[test]
    fn open_refuses_empty_targets_and_control_characters() {
        for target in ["", "   ", "\"\"", "notepad\nfoo", "a\u{0}b"] {
            assert_eq!(
                input::open(target).unwrap_err().code,
                ErrorCode::Invalid,
                "{target:?}"
            );
        }
    }

    /// The shell is asked for a file that does not exist. It is told to show
    /// no message box, so the only result is the error.
    #[test]
    fn open_reports_a_shell_failure_with_its_code() {
        let missing =
            std::env::temp_dir().join(format!("deskhawk-no-such-file-{}.none", std::process::id()));
        assert!(!missing.exists());
        let err = input::open(&missing.to_string_lossy()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Os);
        assert!(
            err.message.contains("code 2") || err.message.contains("code 3"),
            "{}",
            err.message
        );
    }

    #[test]
    fn clipboard_text_with_a_nul_is_invalid_and_leaves_the_clipboard_alone() {
        assert_eq!(
            input::set_clipboard_text("a\0b").unwrap_err().code,
            ErrorCode::Invalid
        );
    }
}
