//! What a `paste` is refused for before it comes near the desktop or the
//! clipboard. Every step here names a ref that was never handed out, so even
//! one that got too far would find no field: nothing is typed, no window
//! opens, and the clipboard is not touched.
#![cfg(windows)]

use deskhawk_core::{Anywhere, Desktop, Effect, ErrorCode, Step, MAX_PASTE_CHARS};
use deskhawk_win::{GuardConfig, WinConfig, WinDesktop};

fn paste(text: &str, into: &str) -> Step {
    Step::Paste {
        text: text.into(),
        into: Some(into.into()),
    }
}

#[test]
fn a_paste_that_cannot_be_is_refused_before_anything_is_touched() {
    let desktop = WinDesktop::start(WinConfig {
        guard: GuardConfig {
            stop_hotkey: String::new(),
            watch_input: false,
            ..GuardConfig::default()
        },
        ..WinConfig::default()
    })
    .unwrap();
    let long = "x".repeat(MAX_PASTE_CHARS + 1);
    let run = |text: &str, into: &str| {
        let step = paste(text, into);
        let within = desktop.act_within(&step, &Anywhere).unwrap();
        let plain = desktop.act(&[step], true).swap_remove(0);
        assert_eq!((within.effect, within.error), (plain.effect, plain.error));
        assert_eq!((plain.route.as_str(), &plain.changes), ("none", &vec![]));
        plain
    };
    for (text, into, effect, error) in [
        ("", "e999999", Effect::Refused, ErrorCode::Invalid),
        ("a\0b", "e999999", Effect::Refused, ErrorCode::Invalid),
        (&long, "e999999", Effect::Refused, ErrorCode::Invalid),
        ("x", "no ref", Effect::Refused, ErrorCode::Invalid),
        ("x", "p1", Effect::Refused, ErrorCode::Unsupported),
        ("x", "e999999", Effect::Failed, ErrorCode::NotFound),
    ] {
        let result = run(text, into);
        assert_eq!(
            (result.effect, result.error),
            (effect, Some(error)),
            "{into}"
        );
    }

    desktop.stop("a test");
    let result = run("x", "e999999");
    assert_eq!(result.error, Some(ErrorCode::Stopped));
    assert_eq!(result.step, "paste <1 chars> into e999999");
}
