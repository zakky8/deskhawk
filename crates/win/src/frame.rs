//! What a window step hands to the system: the size with the invisible
//! borders, and what an app lets a person do with its window. Nothing here
//! asks the system, so these tests run on every one.

use deskhawk_core::place::Arrange;
use deskhawk_core::{Error, Rect, Result};

/// What an app lets a person do with its window: drag its borders, and use
/// the two boxes in its title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lets {
    pub resize: bool,
    pub maximize: bool,
    pub minimize: bool,
}

/// Refuse what the app does not let a person do either.
pub(crate) fn allowed(to: &Arrange, lets: &Lets) -> Result<()> {
    let what = match to {
        Arrange::Resize { .. } if !lets.resize => "resized",
        Arrange::Maximize if !lets.maximize => "maximized",
        Arrange::Minimize if !lets.minimize => "minimized",
        _ => return Ok(()),
    };
    Err(Error::refused(format!(
        "the app does not let this window be {what}"
    )))
}

/// The rectangle to ask for so that what shows of the window gets the size
/// or the place of the step. The borders a person drags a window by are
/// part of it and do not show: `whole` is the window with them, `shown` the
/// window without.
pub(crate) fn with_borders(to: &Arrange, whole: &Rect, shown: &Rect) -> Rect {
    let mut asked = *whole;
    match *to {
        Arrange::Move { x, y } => {
            asked.x = x - (shown.x - whole.x);
            asked.y = y - (shown.y - whole.y);
        }
        Arrange::Resize { w, h } => {
            asked.w = w + (whole.w - shown.w);
            asked.h = h + (whole.h - shown.h);
        }
        _ => {}
    }
    asked
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::ErrorCode;

    const MOVE: Arrange = Arrange::Move { x: -1500, y: 40 };
    const RESIZE: Arrange = Arrange::Resize { w: 800, h: 600 };

    #[test]
    fn what_shows_of_the_window_gets_the_size_and_the_place() {
        // Borders of 8 pixels at the left, the right and the bottom.
        let shown = Rect::new(100, 100, 640, 480);
        let whole = Rect::new(92, 100, 656, 488);
        assert_eq!(
            with_borders(&MOVE, &whole, &shown),
            Rect::new(-1508, 40, 656, 488)
        );
        assert_eq!(
            with_borders(&RESIZE, &whole, &shown),
            Rect::new(92, 100, 816, 608)
        );
        // One with a border at the top too.
        let whole = Rect::new(92, 92, 656, 496);
        assert_eq!(
            with_borders(&MOVE, &whole, &shown),
            Rect::new(-1508, 32, 656, 496)
        );
        // A window without such borders is asked for as it is.
        assert_eq!(
            with_borders(&RESIZE, &shown, &shown),
            Rect::new(100, 100, 800, 600)
        );
    }

    #[test]
    fn what_the_app_does_not_let_a_person_do_is_refused() {
        let all = Lets {
            resize: true,
            maximize: true,
            minimize: true,
        };
        let none = Lets {
            resize: false,
            maximize: false,
            minimize: false,
        };
        for to in [RESIZE, Arrange::Maximize, Arrange::Minimize] {
            assert!(allowed(&to, &all).is_ok());
            assert_eq!(allowed(&to, &none).unwrap_err().code, ErrorCode::Refused);
        }
        // A window without any of them can still be moved and restored.
        assert!(allowed(&MOVE, &none).is_ok());
        assert!(allowed(&Arrange::Restore, &none).is_ok());
        let fixed = Lets {
            resize: false,
            ..all
        };
        assert!(allowed(&RESIZE, &fixed).is_err());
        assert!(allowed(&Arrange::Minimize, &fixed).is_ok());
    }
}
