//! Clicks by ref on a real X11 desktop, through the whole engine.
//!
//! The test is `#[ignore]`: it clicks every check box and switch that shows
//! in a window, twice each. A part of the title of the window goes into
//! `DESKHAWK_TEST_WINDOW`. TESTING.md, section 12, has the command. No title
//! and no text of the window is printed.

#![cfg(target_os = "linux")]

use deskhawk_core::{
    Desktop, Effect, Element, MouseButton, Scope, SeeOptions, Step, Target, WindowSel,
};
use deskhawk_linux::{LinuxConfig, LinuxDesktop};

fn boxes(desktop: &LinuxDesktop, id: u64) -> Vec<Element> {
    let shown = SeeOptions {
        scope: Scope::All,
        offscreen: false,
        max: 1000,
    };
    let seen = desktop.see(&WindowSel::Id(id), &shown);
    let elements = seen.expect("the window is read").elements;
    let states = |e: &Element| e.states.iter().any(|s| s == "checked" || s == "unchecked");
    let is_box = |e: &Element| e.role == "checkbox" && e.enabled && states(e);
    elements.into_iter().filter(is_box).collect()
}

#[test]
#[ignore = "clicks the check boxes of a window of the desktop"]
fn a_click_on_a_ref_goes_to_that_control_and_no_other() {
    let title = std::env::var("DESKHAWK_TEST_WINDOW").expect("DESKHAWK_TEST_WINDOW is set");
    let desktop = LinuxDesktop::start(LinuxConfig::default()).expect("the engine starts");
    let windows = desktop.windows().expect("the windows are listed");
    let mut windows = windows.iter().filter(|w| w.title.contains(&title));
    let id = windows.next().expect("a window has that title").id;
    assert!(windows.next().is_none(), "one window has that title");

    let count = boxes(&desktop, id).len();
    assert!(count > 0, "it shows a check box");
    for clicked in 0..count {
        for _ in 0..2 {
            let before = boxes(&desktop, id);
            let step = Step::Click {
                target: Target::Ref(before[clicked].r.clone()),
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            };
            let r = desktop.act(&[step], true).remove(0);
            assert_eq!((r.effect, r.error), (Effect::Confirmed, None));
            let after = boxes(&desktop, id);
            for (n, (old, new)) in before.iter().zip(&after).enumerate() {
                assert_eq!(old.states != new.states, n == clicked, "box {n}");
            }
        }
    }
}
