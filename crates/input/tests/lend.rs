//! The clipboard of the person, lent for a moment and given back, as the step
//! `paste` does it.
//!
//! Every test here is `#[ignore]`: the clipboard belongs to the person at the
//! PC. Copy some plain text first, then run them one at a time:
//!
//! ```text
//! cargo test -p deskhawk-input --test lend -- --ignored --test-threads=1
//! ```
//!
//! Rules these tests keep:
//! - Nothing that is on the clipboard is printed, and not how long it is. So
//!   no assertion shows what was read, not even where nothing should be.
//! - Content that could not be put back whole stays where it is: the test
//!   prints `skipped: ...` and returns.
//! - Nothing is copied while they run. If the person does, that newer content
//!   is left alone and the test fails.
#![cfg(windows)]

use deskhawk_input::{clipboard_mark, clipboard_text_if, Clipboard, ErrorCode};
use deskhawk_scene::paste::{Back, Clipboard as _, Lent, MARKED, NOT_WHOLE};

const OURS: &str = "a text of the DeskHawk tests\nof two lines, \u{4F60}\u{597D}";

fn lend(clipboard: &Clipboard) -> Option<Box<dyn Lent + '_>> {
    match clipboard.lend(OURS) {
        Ok(lent) => Some(lent),
        Err(e) => {
            assert_eq!(
                (e.code, e.message.as_str()),
                (ErrorCode::Refused, NOT_WHOLE)
            );
            println!("skipped: copy some plain text first");
            None
        }
    }
}

/// What is on the clipboard, for a comparison and never for a message.
fn text_now() -> String {
    clipboard_text_if(clipboard_mark().unwrap()).unwrap()
}

#[test]
#[ignore = "uses the person's clipboard"]
fn the_old_content_is_there_again_after_a_loan() {
    let clipboard = Clipboard;
    let Some(mut lent) = lend(&clipboard) else {
        return;
    };
    assert!(lent.ours());
    // Our text has the marks, so `deskhawk clipboard` does not read it.
    let read = clipboard_text_if(clipboard_mark().unwrap());
    let marked = matches!(&read, Err(e) if e.message == MARKED);
    assert!(marked, "a marked text was read, or not for its marks");
    assert_eq!(lent.give_back().unwrap(), Back::Old);
    assert!(!lent.ours());
    drop(lent);

    let before = text_now();
    assert!(before != OURS);
    // Once more, given back by the drop alone.
    let lent = lend(&clipboard).expect("what was put back can be lent again");
    assert!(lent.ours());
    drop(lent);
    assert!(text_now() == before, "the content is another one now");
}

#[test]
#[ignore = "uses the person's clipboard"]
fn a_text_is_read_only_while_it_is_the_one_that_was_asked_about() {
    let clipboard = Clipboard;
    let asked = clipboard_mark().unwrap();
    let Some(lent) = lend(&clipboard) else {
        return;
    };
    drop(lent);
    let read = clipboard_text_if(asked);
    let refused = matches!(&read, Err(e) if e.code == ErrorCode::Refused);
    assert!(refused, "newer content was read, or another error came");
}
