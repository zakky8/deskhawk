//! Window steps and menus on a real Mac, through the whole engine.
//!
//! Every test here is `#[ignore]`: they move a window that is on screen and
//! open its menus. They need TextEdit in English with one document and no
//! other window; a part of the title of that window goes into
//! `DESKHAWK_TEST_WINDOW`. TESTING.md, step 18, has the command. No title
//! and no text of the window is printed.
//!
//! Not run on macOS.

#![cfg(target_os = "macos")]

use std::sync::{Arc, Mutex, MutexGuard};

use deskhawk_core::place::Arrange;
use deskhawk_core::{Desktop, Effect, ErrorCode, Rect, Step, StepResult, WindowInfo, WindowSel};
use deskhawk_mac::{MacConfig, MacDesktop};

/// The window the tests use. One test at a time has it.
struct Trial {
    desktop: Arc<MacDesktop>,
    id: u64,
    _alone: MutexGuard<'static, ()>,
}

impl Trial {
    fn start() -> Trial {
        static ALONE: Mutex<()> = Mutex::new(());
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let title = std::env::var("DESKHAWK_TEST_WINDOW").expect("DESKHAWK_TEST_WINDOW is set");
        let desktop = MacDesktop::start(MacConfig::default()).expect("the engine starts");
        let found: Vec<u64> = desktop
            .windows()
            .expect("the windows are listed")
            .iter()
            .filter(|w| w.title.contains(&title))
            .map(|w| w.id)
            .collect();
        assert_eq!(found.len(), 1, "one window has that title");
        Trial {
            desktop,
            id: found[0],
            _alone: alone,
        }
    }

    fn one(&self, step: Step) -> StepResult {
        self.desktop.act(&[step], true).remove(0)
    }

    fn arrange(&self, to: Arrange) -> StepResult {
        let window = WindowSel::Id(self.id);
        self.one(Step::Arrange { window, to })
    }

    fn menu(&self, path: &[&str]) -> StepResult {
        self.one(Step::Menu {
            window: WindowSel::Id(self.id),
            path: path.iter().map(|name| name.to_string()).collect(),
        })
    }

    fn window(&self) -> WindowInfo {
        let list = self.desktop.windows().expect("the windows are listed");
        let mut list = list.into_iter().filter(|w| w.id == self.id);
        list.next().expect("the window is still there")
    }
}

/// The result without its detail, which can hold names.
fn outcome(r: &StepResult) -> (Effect, Option<ErrorCode>) {
    (r.effect, r.error)
}

const CONFIRMED: (Effect, Option<ErrorCode>) = (Effect::Confirmed, None);

#[test]
#[ignore = "moves a window of the desktop and opens its menus"]
fn a_window_goes_where_it_is_asked_to_and_back() {
    let trial = Trial::start();
    let main = trial.desktop.displays().expect("the monitors")[0].rect;
    let before = trial.window().rect;

    let (x, y) = (main.x + 150, main.y + 120);
    assert_eq!(outcome(&trial.arrange(Arrange::Move { x, y })), CONFIRMED);
    let at = trial.window().rect;
    assert_eq!(at, Rect::new(x, y, before.w, before.h));

    let (w, h) = (before.w + 60, before.h + 40);
    assert_eq!(outcome(&trial.arrange(Arrange::Resize { w, h })), CONFIRMED);
    assert_eq!(trial.window().rect, Rect::new(x, y, w, h));

    assert_eq!(outcome(&trial.arrange(Arrange::Maximize)), CONFIRMED);
    let full = trial.window().rect;
    assert!(full.w > w && full.h > h);
    assert_eq!(outcome(&trial.arrange(Arrange::Restore)), CONFIRMED);
    assert_eq!(trial.window().rect, Rect::new(x, y, w, h));

    let minimized = trial.arrange(Arrange::Minimize);
    assert_eq!(outcome(&minimized), CONFIRMED);
    assert!(minimized.detail.contains("this was the last window of"));
    assert!(trial.window().minimized);
    assert_eq!(outcome(&trial.arrange(Arrange::Restore)), CONFIRMED);
    assert!(!trial.window().minimized);

    // A place off every display is refused, and the window stays.
    let there = trial.window().rect;
    let away = trial.arrange(Arrange::Move { x: 90_000, y });
    assert_eq!(outcome(&away), (Effect::Refused, Some(ErrorCode::Refused)));
    assert_eq!(trial.window().rect, there);

    trial.arrange(Arrange::Resize {
        w: before.w,
        h: before.h,
    });
    trial.arrange(Arrange::Move {
        x: before.x,
        y: before.y,
    });
}

#[test]
#[ignore = "moves a window of the desktop and opens its menus"]
fn a_menu_without_the_item_is_closed_again() {
    let trial = Trial::start();
    let r = trial.menu(&["File", "no such item 7f3a"]);
    assert_eq!(outcome(&r), (Effect::Failed, Some(ErrorCode::NotFound)));
    assert!(r.detail.ends_with("; what was opened is closed again"));
}

#[test]
#[ignore = "moves a window of the desktop and opens its menus"]
fn the_item_that_ends_the_app_is_not_pressed() {
    let trial = Trial::start();
    let r = trial.menu(&["TextEdit", "Quit TextEdit"]);
    assert_eq!(outcome(&r), (Effect::Refused, Some(ErrorCode::Refused)));
    assert!(r.detail.contains("can close the whole window"));
    trial.window();
}

#[test]
#[ignore = "moves a window of the desktop and opens its menus"]
fn an_item_that_changes_the_window_is_confirmed_and_can_be_taken_back() {
    let trial = Trial::start();
    let before = trial.window().rect;
    // TextEdit: "Make Plain Text" in one document, "Make Rich Text" after it.
    let there = ["Make Plain Text", "Make Rich Text"];
    let done = there.map(|name| trial.menu(&["Format", name]));
    // Which of the two is in the menu depends on the document.
    assert!(done.iter().any(|r| r.effect == Effect::Confirmed));
    trial.arrange(Arrange::Resize {
        w: before.w,
        h: before.h,
    });
}

#[test]
#[ignore = "moves a window of the desktop and opens its menus"]
fn the_apple_menu_is_out_of_reach() {
    let trial = Trial::start();
    let r = trial.menu(&["Apple"]);
    assert_eq!(outcome(&r), (Effect::Failed, Some(ErrorCode::NotFound)));
}
