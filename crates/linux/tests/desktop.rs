//! Window steps and menus on a real X11 desktop, through the whole engine.
//!
//! Every test here is `#[ignore]`: they move a window that is on screen and
//! open its menus. They need a program that has a menu bar whose first menu
//! has an item "Quit", and that has no other window; a part of the title of
//! its window goes into `DESKHAWK_TEST_WINDOW`. TESTING.md, section 12, has
//! the command. No title and no text of the window is printed.

#![cfg(target_os = "linux")]

use std::sync::{Arc, Mutex, MutexGuard};

use deskhawk_core::place::Arrange;
use deskhawk_core::{
    Desktop, Effect, Element, ErrorCode, Rect, Scope, SeeOptions, Step, StepResult, WindowInfo,
    WindowSel,
};
use deskhawk_linux::{LinuxConfig, LinuxDesktop};

/// The window the tests use. One test at a time has it.
struct Trial {
    desktop: Arc<LinuxDesktop>,
    id: u64,
    _alone: MutexGuard<'static, ()>,
}

impl Trial {
    fn start() -> Trial {
        static ALONE: Mutex<()> = Mutex::new(());
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let title = std::env::var("DESKHAWK_TEST_WINDOW").expect("DESKHAWK_TEST_WINDOW is set");
        let desktop = LinuxDesktop::start(LinuxConfig::default()).expect("the engine starts");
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

    fn items(&self) -> Vec<Element> {
        let all = SeeOptions {
            scope: Scope::All,
            offscreen: true,
            max: 1000,
        };
        let seen = self.desktop.see(&WindowSel::Id(self.id), &all);
        let elements = seen.expect("the window is read").elements;
        elements
            .into_iter()
            .filter(|e| e.role == "menuitem")
            .collect()
    }

    /// The name of the first item of the menu bar.
    fn first_menu(&self) -> String {
        let shown = self.items().into_iter().find(|e| !e.offscreen);
        shown.expect("a menu bar").name
    }

    /// How many items show: with all menus closed, those of the menu bar.
    fn showing(&self) -> usize {
        self.items().iter().filter(|e| !e.offscreen).count()
    }
}

fn confirmed(r: &StepResult) {
    assert_eq!((r.effect, r.error), (Effect::Confirmed, None));
}

#[test]
#[ignore = "moves a window of the desktop and opens its menus"]
fn a_window_goes_where_it_is_asked_to_and_back() {
    let trial = Trial::start();
    let main = trial.desktop.displays().expect("the monitors")[0].rect;
    let before = trial.window().rect;

    let (x, y) = (main.x + 150, main.y + 120);
    confirmed(&trial.arrange(Arrange::Move { x, y }));
    let at = trial.window().rect;
    assert_eq!(at, Rect::new(x, y, before.w, before.h));

    let (w, h) = (before.w + 60, before.h + 40);
    confirmed(&trial.arrange(Arrange::Resize { w, h }));
    assert_eq!(trial.window().rect, Rect::new(x, y, w, h));

    confirmed(&trial.arrange(Arrange::Maximize));
    let full = trial.window().rect;
    assert!(full.w > w && full.h > h);
    confirmed(&trial.arrange(Arrange::Restore));
    assert!(trial.window().rect.w < full.w);

    let minimized = trial.arrange(Arrange::Minimize);
    confirmed(&minimized);
    assert!(minimized.detail.contains("this was the last window of"));
    assert!(trial.window().minimized);
    confirmed(&trial.arrange(Arrange::Restore));
    assert!(!trial.window().minimized);

    // A place off every monitor is refused, and the window stays.
    let there = trial.window().rect;
    let away = trial.arrange(Arrange::Move { x: 90_000, y });
    assert_eq!(
        (away.effect, away.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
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
    let first = trial.first_menu();
    let closed = trial.showing();
    let r = trial.menu(&[&first, "no such item 7f3a"]);
    assert_eq!(
        (r.effect, r.error),
        (Effect::Failed, Some(ErrorCode::NotFound))
    );
    assert!(r.detail.ends_with("; what was opened is closed again"));
    assert_eq!(trial.showing(), closed);
}

#[test]
#[ignore = "moves a window of the desktop and opens its menus"]
fn the_item_that_ends_the_program_is_not_pressed() {
    let trial = Trial::start();
    let first = trial.first_menu();
    let r = trial.menu(&[&first, "Quit"]);
    assert_eq!(
        (r.effect, r.error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );
    assert!(r.detail.contains("can close the whole window"));
    trial.window();
}
