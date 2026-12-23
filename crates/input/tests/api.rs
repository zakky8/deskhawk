//! The public functions, as far as they can be checked without sending any
//! input, taking the focus, starting a program or touching the clipboard.
//! Everything here refuses before it reaches the desktop, does nothing, or
//! only reads the list of the Start menu.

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
    use std::time::Duration;

    use deskhawk_core::{Anywhere, Bounds, Error, Result};
    use deskhawk_scene::held::{Cut, Way};

    use super::*;

    /// Nothing may be pressed in a test that runs on its own, so whatever
    /// else goes wrong, this answer ends it.
    fn never() -> Result<()> {
        Err(Error::new(ErrorCode::Stopped, "not in a test"))
    }

    fn nothing_was_pressed(done: std::result::Result<(), Cut>, code: ErrorCode) {
        let cut = done.unwrap_err();
        assert_eq!((cut.why.code, cut.after), (code, None), "{}", cut.why);
    }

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
    fn a_click_with_modifiers_is_checked_like_one_without() {
        let ctrl = &input::parse_chord("ctrl+a").unwrap()[..1];
        for count in [0u8, 4] {
            let err = input::click_with(10, 10, MouseButton::Left, count, ctrl).unwrap_err();
            assert_eq!(err.code, ErrorCode::Invalid, "count {count}");
        }
        let err = input::click_with(1_000_000, 5, MouseButton::Left, 1, ctrl).unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid);
    }

    #[test]
    fn a_click_that_a_check_ends_is_not_told() {
        let ctrl = &input::parse_chord("ctrl+a").unwrap()[..1];
        let told = || panic!("no press goes out");
        for (x, count, with) in [
            (1_000_000, 1, &[][..]),
            (1_000_000, 2, ctrl),
            (10, 0, &[]),
            (10, 4, ctrl),
        ] {
            let done = input::click_telling(x, 5, MouseButton::Left, count, with, &told);
            assert_eq!(done.unwrap_err().code, ErrorCode::Invalid, "{x} {count}");
        }
    }

    #[test]
    fn a_hover_or_drag_with_a_point_on_no_screen_is_invalid_and_presses_nothing() {
        let far = (1_000_000, 1_000_000);
        assert_eq!(
            input::hover(far, (10, 10)).unwrap_err().code,
            ErrorCode::Invalid
        );
        for (from, via, to) in [
            (far, vec![], (10, 10)),
            ((10, 10), vec![far], (20, 20)),
            ((10, 10), vec![], far),
        ] {
            let way = Way::new(from, &via, to).unwrap();
            let done = input::drag(&way, MouseButton::Left, &never, &Anywhere, &never, &never);
            nothing_was_pressed(done, ErrorCode::Invalid);
        }
    }

    #[test]
    fn a_hold_that_may_not_begin_presses_nothing() {
        struct Outside;
        impl Bounds for Outside {
            fn points(&self, _: &[(i32, i32)]) -> Result<()> {
                Err(Error::new(ErrorCode::OutOfScope, "outside"))
            }
            fn keyboard(&self) -> Result<()> {
                self.points(&[])
            }
        }
        // A key that hardly any keyboard has and nothing listens to.
        let keys = input::parse_chord("f24").unwrap();
        let time = Duration::from_millis(10);
        nothing_was_pressed(
            input::hold(&keys, time, &never, &Anywhere, &never),
            ErrorCode::Stopped,
        );
        nothing_was_pressed(
            input::hold(&keys, time, &never, &Outside, &never),
            ErrorCode::OutOfScope,
        );
        let other_window = || Err(Error::refused("another window came to the front"));
        nothing_was_pressed(
            input::hold(&keys, time, &never, &Anywhere, &other_window),
            ErrorCode::Refused,
        );
    }

    #[test]
    fn a_huge_scroll_is_invalid() {
        // The last one has no positive twin.
        for much in [1001, -1001, i32::MIN] {
            for (dx, dy) in [(0, much), (much, 0)] {
                assert_eq!(
                    input::scroll_at(10, 10, dx, dy).unwrap_err().code,
                    ErrorCode::Invalid
                );
            }
        }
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
        assert_eq!(err.code, ErrorCode::NotFound);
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

    /// The list of this PC, asked for once more when it was late, as
    /// `deskhawk apps` does.
    fn programs() -> Vec<deskhawk_core::Program> {
        match input::programs() {
            Err(e) if e.code == ErrorCode::Timeout => input::programs().unwrap(),
            listed => listed.unwrap(),
        }
    }

    /// The real list. What it holds is this PC's own, so a failure says
    /// numbers and no names.
    #[test]
    fn the_start_menu_is_listed_in_order_and_without_doubles() {
        let begun = std::time::Instant::now();
        let programs = programs();
        println!(
            "{} programs in {} ms, {} of them without a known program file",
            programs.len(),
            begun.elapsed().as_millis(),
            programs.iter().filter(|p| p.app.is_empty()).count()
        );
        assert!(!programs.is_empty(), "the Start menu is never empty");
        let names: Vec<String> = programs.iter().map(|p| p.name.to_lowercase()).collect();
        assert!(names.is_sorted(), "not in the order of the names");
        let ids: std::collections::HashSet<&str> = programs.iter().map(|p| p.id.as_str()).collect();
        assert!(ids.len() == programs.len(), "two entries with one id");
        let good = |app: &str| app == app.to_lowercase() && !app.contains(['\\', '/']);
        assert!(programs.iter().all(|p| good(&p.app)), "a name with a path");
    }

    /// An entry that is there, and a last question that is answered with no:
    /// this goes as far as it can without starting a program. If the question
    /// ever stops being asked, it starts one, so it is run by hand only. The
    /// order is tested without the shell in `apps.rs`.
    #[test]
    #[ignore = "starts a program of this PC when it fails"]
    fn a_program_that_may_not_open_is_found_and_not_opened() {
        let programs = programs();
        let asked = std::cell::Cell::new(0);
        let no = || {
            asked.set(asked.get() + 1);
            Err(input::Error::refused("not now"))
        };
        let e = input::open_program(&programs[0], &no).unwrap_err();
        assert!(e.message == "not now" && asked.get() == 1, "{:?}", e.code);

        // Neither another id nor an entry that starts something else.
        for change in [true, false] {
            let mut other = programs[0].clone();
            if change {
                other.id.push('x');
            } else {
                other.app.push('x');
            }
            let e = input::open_program(&other, &no).unwrap_err();
            assert!(e.code == ErrorCode::NotFound, "{:?}", e.code);
        }
        assert_eq!(asked.get(), 1, "asked about something that is not there");
    }
}
