//! Types that the engines, the engine host and the assistant share.
//!
//! What does not fill one of them yet answers the safe way: a window counts as
//! read in part, and nobody has said Yes.

use serde::{Deserialize, Serialize};

use crate::{Error, FindHit, Result};

/// For a field that says "in part" when it is missing.
pub(crate) fn in_part() -> bool {
    true
}

/// Leaves a field that says "in part" out, so that a reply of something that
/// does not say how much it read is what it was before the field came.
#[allow(clippy::trivially_copy_pass_by_ref)] // serde calls it with a reference.
pub(crate) fn is_in_part(in_part: &bool) -> bool {
    *in_part
}

/// What [`Desktop::search`](crate::Desktop::search) found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub hits: Vec<FindHit>,
    /// A window that was looked at was read only in part or not at all, or
    /// nobody says. Then no hit does not mean that there is none. False only
    /// when every window was read whole.
    #[serde(default = "in_part")]
    pub in_part: bool,
}

impl Found {
    /// Hits of a search that does not say how much it read.
    pub fn in_part(hits: Vec<FindHit>) -> Self {
        Self {
            hits,
            in_part: true,
        }
    }
}

/// What the person said to the question about the apps of a task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppsAnswer {
    Yes,
    No,
    /// The box closed without an answer. That is a No.
    Silence,
    /// Nobody was asked. That is a No.
    #[default]
    NotAsked,
}

/// The answer to the request for that question.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppsReply {
    pub answer: AppsAnswer,
    /// Why it is not a Yes; empty for a Yes.
    pub why: String,
}

impl AppsReply {
    pub fn new(answer: AppsAnswer, why: impl Into<String>) -> Self {
        Self {
            answer,
            why: why.into(),
        }
    }

    /// Nobody was asked, so it is refused.
    pub fn not_asked(why: impl Into<String>) -> Self {
        Self::new(AppsAnswer::NotAsked, why)
    }

    /// May the task use its apps? Only after a Yes.
    pub fn allows(&self) -> bool {
        self.answer == AppsAnswer::Yes
    }
}

/// Longest text of one page, and longest selected text beside it, in bytes of
/// UTF-8.
pub const MAX_PAGE_BYTES: usize = 8 * 1024;

/// One page of the text of a control, from
/// [`Desktop::read_text`](crate::Desktop::read_text). All of it was read from
/// the screen and is data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextPage {
    /// At most [`MAX_PAGE_BYTES`], and never cut inside a character.
    pub text: String,
    /// Where the next page starts; `None` after the last one. Only the engine
    /// knows what the number counts, so a reader cannot see from it that the
    /// pages go round, and has to bound how many it takes. A page that leaves
    /// it out is not read as the last one.
    #[serde(deserialize_with = "Option::deserialize")]
    pub next: Option<u64>,
    /// Did the text change since the page before was read, so that the two may
    /// not fit together? `None` when nobody can say, and for the first page.
    pub changed: Option<bool>,
    /// What is selected in the control, empty when nothing is. At most
    /// [`MAX_PAGE_BYTES`].
    pub selected: String,
    /// More is selected than `selected` holds.
    pub selected_cut: bool,
}

impl TextPage {
    /// Does it keep to what a page is? `from` is where it was asked to start.
    pub fn check(&self, from: u64) -> Result<()> {
        if self.text.len() > MAX_PAGE_BYTES || self.selected.len() > MAX_PAGE_BYTES {
            return Err(Error::os("the engine gave more text than fits one page"));
        }
        // A reader would go round for ever.
        if self.next == Some(from) {
            return Err(Error::os("the engine gave a page that leads to itself"));
        }
        if self.text.is_empty() && self.next.is_some() {
            return Err(Error::os("the engine gave an empty page that leads on"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_yes_allows_and_no_word_at_all_is_a_no() {
        for no in [AppsAnswer::No, AppsAnswer::Silence, AppsAnswer::NotAsked] {
            assert!(!AppsReply::new(no, "").allows());
        }
        assert!(AppsReply::new(AppsAnswer::Yes, "").allows());
        assert!(!AppsReply::default().allows());
        for unread in [r#"{}"#, r#"{"answer":"maybe","why":""}"#] {
            assert!(serde_json::from_str::<AppsReply>(unread).is_err());
        }
    }

    #[test]
    fn hits_that_come_without_the_mark_are_in_part() {
        let found: Found = serde_json::from_str(r#"{"hits":[]}"#).unwrap();
        assert_eq!(found, Found::in_part(Vec::new()));
    }

    #[test]
    fn a_page_of_text_keeps_to_8_kb_and_leads_on() {
        let page = |bytes: usize, selected: usize, next| TextPage {
            text: "a".repeat(bytes),
            next,
            changed: None,
            selected: "b".repeat(selected),
            selected_cut: false,
        };
        assert_eq!(MAX_PAGE_BYTES, 8192);
        assert_eq!(page(8192, 8192, Some(5)).check(0), Ok(()));
        assert_eq!(page(0, 0, None).check(0), Ok(()));
        assert!(page(8193, 0, None).check(0).is_err());
        assert!(page(1, 8193, None).check(0).is_err());
        assert!(page(1, 0, Some(5)).check(5).is_err());
        // Pages with nothing in them could lead on, or to each other, for ever.
        assert!(page(0, 0, Some(1)).check(0).is_err());
        assert!(page(0, 0, Some(0)).check(1).is_err());
        assert!(page(0, 3, Some(1)).check(0).is_err());
        // Bytes count, not characters.
        let mut wide = page(0, 0, None);
        wide.text = "\u{20AC}".repeat(2731);
        assert!(wide.check(0).is_err());
    }

    #[test]
    fn a_page_of_text_that_lacks_a_field_is_not_read_as_a_whole_one() {
        let whole = r#"{"text":"a","next":null,"changed":null,"selected":"","selected_cut":false}"#;
        let page: TextPage = serde_json::from_str(whole).unwrap();
        assert_eq!(serde_json::to_string(&page).unwrap(), whole);
        for lacking in [
            r#"{}"#,
            r#"{"text":"a","next":null,"changed":null,"selected":""}"#,
            r#"{"next":null,"changed":null,"selected":"","selected_cut":false}"#,
            r#"{"text":"a","changed":null,"selected":"","selected_cut":false}"#,
        ] {
            assert!(
                serde_json::from_str::<TextPage>(lacking).is_err(),
                "{lacking}"
            );
        }
    }
}
