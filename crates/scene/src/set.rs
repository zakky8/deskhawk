//! Judges a `set` step by the value its control has afterwards. What else
//! changed in the window meanwhile says nothing about it.

use deskhawk_core::{Effect, Element};

/// Every reader cuts a value at this many characters, or UTF-16 units.
const LONGEST_READ: usize = 4096;

/// What a `set` step wants, and what its control showed just before.
pub struct SetCheck {
    pub r: String,
    wanted: String,
    before: Option<String>,
    combobox: bool,
}

impl SetCheck {
    pub fn new(e: &Element, wanted: &str, before: Option<String>) -> SetCheck {
        SetCheck {
            r: e.r.clone(),
            wanted: wanted.to_string(),
            before,
            combobox: e.role == "combobox",
        }
    }

    /// The effect of the step, and the detail to show with it. `now` is the
    /// value read afterwards. `others` says whether anything else about the
    /// window changed. `unfinished` is the note of a call the app had not
    /// finished, otherwise empty. `shown` quotes a value for the detail.
    pub fn judge(
        &self,
        now: Option<&str>,
        others: bool,
        unfinished: &str,
        shown: impl Fn(&str) -> String,
    ) -> (Effect, String) {
        let (effect, note) = self.verdict(now, others, !unfinished.is_empty(), shown);
        let detail = match (unfinished, note.as_str()) {
            ("", _) => note,
            (_, "") => unfinished.to_string(),
            _ => format!("{unfinished}; {note}"),
        };
        (effect, detail)
    }

    fn verdict(
        &self,
        now: Option<&str>,
        others: bool,
        running: bool,
        shown: impl Fn(&str) -> String,
    ) -> (Effect, String) {
        let Some(now) = now else {
            let note = "its value could not be read back";
            return (Effect::Unverified, note.to_string());
        };
        let untouched = self.before.as_deref() == Some(now);
        if same_value(&self.wanted, now) {
            return if untouched {
                let note = format!("the value already was {}", shown(now));
                (Effect::NoChange, note)
            } else if now == self.wanted {
                (Effect::Confirmed, String::new())
            } else {
                (
                    Effect::Confirmed,
                    format!("the value now is {}", shown(now)),
                )
            };
        }
        // A field for tags takes a text and is empty again: it looks
        // untouched, but something else in the window changed.
        let emptied = now.is_empty() && others;
        let (effect, verb) = if untouched && !emptied && !running {
            (Effect::NoChange, "is still")
        } else {
            (Effect::Unverified, "now is")
        };
        let mut note = format!("the value {verb} {}", shown(now));
        if self.combobox && !running {
            note.push_str("; expand it and select an item, or click it and type");
        }
        (effect, note)
    }
}

/// Is this value the wanted text, give or take what a field tidies up: case,
/// spaces, a slash at the end, the format of a number?
fn same_value(wanted: &str, now: &str) -> bool {
    let (want, have) = (plain(wanted), plain(now));
    if want == have {
        return true;
    }
    if now.encode_utf16().count() >= LONGEST_READ {
        // The reader kept only the beginning. A cut can leave half a
        // character, which reads as U+FFFD, and Windows adds the dots.
        return want.starts_with(have.trim_end_matches(['…', '\u{FFFD}']));
    }
    number(&want).is_some_and(|n| Some(n) == number(&have))
}

fn plain(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let text = text.to_lowercase();
    match text.strip_suffix('/') {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        _ => text,
    }
}

/// `1,234.50`, `+1234.5` and `1234.500` are all `1234.5`. A comma counts
/// only where it groups digits, so `1,5` is no number here.
fn number(text: &str) -> Option<String> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let groups: Vec<&str> = whole.split(',').collect();
    let grouped = match groups.as_slice() {
        [_] => true,
        // Groups of two before the last one are the Indian way.
        [first, middle @ .., last] => {
            (1..=3).contains(&first.len())
                && middle.iter().all(|g| (2..=3).contains(&g.len()))
                && last.len() == 3
        }
        [] => false,
    };
    let whole = groups.concat();
    let numeric = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !grouped || !numeric(&whole) || !numeric(fraction) || whole.len() + fraction.len() == 0 {
        return None;
    }
    let whole = if whole.is_empty() { "0" } else { &whole };
    let fraction = fraction.trim_end_matches('0');
    Some(if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(role: &str, before: Option<&str>, wanted: &str) -> SetCheck {
        let e = Element {
            r: "e7".into(),
            role: role.into(),
            name: "Device type".into(),
            value: None,
            rect: Default::default(),
            depth: 1,
            enabled: true,
            focused: false,
            offscreen: false,
            password: false,
            states: vec![],
            actions: vec!["set".into()],
            aid: String::new(),
        };
        SetCheck::new(&e, wanted, before.map(String::from))
    }

    fn quoted(text: &str) -> String {
        format!("\"{text}\"")
    }

    fn judged(c: &SetCheck, now: Option<&str>, others: bool) -> (Effect, String) {
        c.judge(now, others, "", quoted)
    }

    #[test]
    fn a_value_that_stayed_is_no_change_whatever_else_changed() {
        let c = check("edit", Some("old"), "new");
        for others in [false, true] {
            assert_eq!(
                judged(&c, Some("old"), others),
                (Effect::NoChange, "the value is still \"old\"".to_string())
            );
        }
        let c = check("combobox", Some("Nest Hub Max"), "Responsive");
        assert_eq!(
            judged(&c, Some("Nest Hub Max"), true),
            (
                Effect::NoChange,
                "the value is still \"Nest Hub Max\"; expand it and select an item, or click it and type"
                    .to_string()
            )
        );
    }

    #[test]
    fn only_the_wanted_value_is_confirmed() {
        let c = check("edit", Some("old"), "new");
        assert_eq!(
            judged(&c, Some("new"), false),
            (Effect::Confirmed, String::new())
        );
        // As the field wrote it.
        assert_eq!(
            judged(&c, Some("NEW"), false),
            (Effect::Confirmed, "the value now is \"NEW\"".to_string())
        );
        // Something else, for example a text cut to the field's length.
        assert_eq!(
            judged(&c, Some("ne"), true),
            (Effect::Unverified, "the value now is \"ne\"".to_string())
        );
        // It was there before the step: nothing was changed.
        let c = check("edit", Some("new"), "new");
        assert_eq!(
            judged(&c, Some("new"), true),
            (
                Effect::NoChange,
                "the value already was \"new\"".to_string()
            )
        );
    }

    #[test]
    fn what_cannot_be_told_is_unverified() {
        // A password, or a control that is gone.
        let c = check("edit", None, "new");
        assert_eq!(
            judged(&c, None, true),
            (
                Effect::Unverified,
                "its value could not be read back".to_string()
            )
        );
        // A field that takes the text and is empty again.
        let c = check("edit", Some(""), "tag");
        assert_eq!(judged(&c, Some(""), true).0, Effect::Unverified);
        assert_eq!(judged(&c, Some(""), false).0, Effect::NoChange);
        // The app had not finished: the value may still come.
        let c = check("combobox", Some("old"), "new");
        assert_eq!(
            c.judge(Some("old"), false, "the app had not finished", quoted),
            (
                Effect::Unverified,
                "the app had not finished; the value now is \"old\"".to_string()
            )
        );
        assert_eq!(
            c.judge(Some("new"), false, "the app had not finished", quoted),
            (Effect::Confirmed, "the app had not finished".to_string())
        );
    }

    #[test]
    fn what_a_field_tidies_up_is_still_the_wanted_text() {
        for (wanted, now) in [
            ("new york", " New  York"),
            ("a\r\nb", "a\nb"),
            ("4111 1111", "41111111"),
            ("https://example.com", "https://Example.com/"),
            ("1234.5", "1,234.50"),
            ("1234567", "12,34,567"),
            ("+7", "7.00"),
            (".5", "0.5"),
            ("-3.10", "-3.1"),
        ] {
            assert!(same_value(wanted, now), "{wanted:?} {now:?}");
        }
        for (wanted, now) in [
            ("1.5", "15"),
            ("1,5", "15"),
            ("1.234", "1,234"),
            ("5", "-5"),
            ("007", "7"),
            ("5", "50"),
            ("/", ""),
            ("0", ""),
            (".", ""),
            ("Responsive", "Nest Hub Max"),
        ] {
            assert!(!same_value(wanted, now), "{wanted:?} {now:?}");
        }
    }

    #[test]
    fn a_long_text_is_compared_as_far_as_the_reader_kept_it() {
        let wanted = "word ".repeat(2000);
        let kept: String = wanted.chars().take(LONGEST_READ).collect();
        assert!(same_value(&wanted, &kept));
        assert!(same_value(&wanted, &format!("{kept}…")));
        assert!(!same_value(&wanted, &format!("X{kept}")));
        // A short text that is only the beginning is another text.
        assert!(!same_value(&wanted, "word word"));
    }
}
