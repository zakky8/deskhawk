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
    /// A password field: its value is never quoted.
    masked: bool,
}

impl SetCheck {
    pub fn new(e: &Element, wanted: &str, before: Option<String>) -> SetCheck {
        SetCheck {
            r: e.r.clone(),
            wanted: wanted.to_string(),
            before,
            combobox: e.role == "combobox",
            masked: e.password,
        }
    }

    /// The effect of the step, and the detail to show with it. `now` is the
    /// value read afterwards. `others` says whether anything else about the
    /// window changed. `unfinished` is the note of a call the app had not
    /// finished, otherwise empty. `shown` quotes a value for the detail, or
    /// says only how long it is when its second argument is true.
    pub fn judge(
        &self,
        now: Option<&str>,
        others: bool,
        unfinished: &str,
        shown: impl Fn(&str, bool) -> String,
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
        shown: impl Fn(&str, bool) -> String,
    ) -> (Effect, String) {
        let shown = |value: &str| shown(value, self.masked);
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

/// Is this value the wanted text, give or take what a field tidies up: case
/// and spaces, and in a text of one line also a slash at the end and the
/// format of a number? Line breaks count, however they are written: a field
/// of one line that put several lines together holds another text.
fn same_value(wanted: &str, now: &str) -> bool {
    let want = lines(wanted);
    if now.encode_utf16().count() >= LONGEST_READ {
        // The reader kept only the beginning. A cut can leave half a
        // character, which reads as U+FFFD, and Windows adds the dots.
        let have = lines(now.trim_end_matches(['…', '\u{FFFD}']));
        let last = have.len() - 1;
        if want.len() > last && want[..last] == have[..last] && want[last].starts_with(&have[last])
        {
            return true;
        }
    }
    let have = lines(now);
    if want == have {
        return true;
    }
    let ([want], [have]) = (want.as_slice(), have.as_slice()) else {
        return false;
    };
    let (want, have) = (without_slash(want), without_slash(have));
    want == have || same_number(want, have)
}

/// Every way to write a line break, the one inside a paragraph included.
const BREAKS: [char; 7] = [
    '\n', '\r', '\u{B}', '\u{C}', '\u{85}', '\u{2028}', '\u{2029}',
];

/// The lines of a text, without case, spaces and tabs. Never empty.
fn lines(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n");
    text.trim()
        .split(BREAKS)
        .map(|line| {
            let kept: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            kept.to_lowercase()
        })
        .collect()
}

fn without_slash(text: &str) -> &str {
    match text.strip_suffix('/') {
        Some(rest) if !rest.is_empty() => rest,
        _ => text,
    }
}

/// More digits than this and a float no longer tells two numbers apart.
const FLOAT_DIGITS: usize = 15;

/// Two numbers that differ in format only, or by the digits a float adds
/// when a field keeps the number as one: `0.3` reads back as
/// `0.30000001192092896`, or as `0.300000012` in nine digits. Only digits
/// the field added are forgiven, and only when the value is what a short
/// float holds for the wanted number, written with as many digits as the
/// field shows, or is within the last digits of a long float. Digits it
/// dropped are not, `1234567.25` and `1234567.26` are two amounts, and in a
/// whole number, which is often an id, every digit counts.
fn same_number(want: &str, have: &str) -> bool {
    let (Some(want), Some(have)) = (number(want), number(have)) else {
        return false;
    };
    if want == have {
        return true;
    }
    let places = |n: &str| n.split_once('.').map_or(0, |(_, fraction)| fraction.len());
    let digits = |n: &str| n.bytes().filter(u8::is_ascii_digit).count();
    if places(&have) <= places(&want) || digits(&want) > FLOAT_DIGITS {
        return false;
    }
    let (Ok(a), Ok(b)) = (want.parse::<f64>(), have.parse::<f64>()) else {
        return false;
    };
    if !b.is_finite() {
        return false;
    }
    let short = f64::from(a as f32);
    let shown = significant(&have).saturating_sub(1);
    let printed = format!("{short:.shown$e}").parse::<f64>();
    printed.is_ok_and(|printed| printed == b) || last_digits(a, b, places(&want))
}

/// Is `b` the long float `a` give or take its last digits, and far closer to
/// it than the last decimal `a` was written with? `places` is how many
/// decimals that was.
fn last_digits(a: f64, b: f64, places: usize) -> bool {
    let near = a != 0.0 && a.to_bits().abs_diff(b.to_bits()) <= 4;
    near && (b - a).abs() < 0.1f64.powi(places as i32) * 1e-6
}

/// How many digits of a number count: all from its first that is not zero.
fn significant(number: &str) -> usize {
    let digits = number.bytes().filter(u8::is_ascii_digit);
    digits.skip_while(|digit| *digit == b'0').count()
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

    fn element(role: &str) -> Element {
        Element {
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
        }
    }

    fn check(role: &str, before: Option<&str>, wanted: &str) -> SetCheck {
        SetCheck::new(&element(role), wanted, before.map(String::from))
    }

    /// As the backends quote a value.
    fn quoted(text: &str, masked: bool) -> String {
        if masked {
            format!("<{} chars>", text.chars().count())
        } else {
            format!("\"{text}\"")
        }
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
    fn a_password_that_can_be_read_back_is_never_quoted() {
        for (before, wanted, now, note) in [
            ("", "hunter2", "HUNTER2", "the value now is <7 chars>"),
            ("", "hunter2", "hunt", "the value now is <4 chars>"),
            ("hunt", "hunter2", "hunt", "the value is still <4 chars>"),
            (
                "hunter2",
                "hunter2",
                "hunter2",
                "the value already was <7 chars>",
            ),
        ] {
            let mut c = check("edit", Some(before), wanted);
            c.masked = true;
            assert_eq!(judged(&c, Some(now), false).1, note);
        }
        let mut e = element("edit");
        assert!(!SetCheck::new(&e, "x", None).masked);
        e.password = true;
        assert!(SetCheck::new(&e, "x", None).masked);
    }

    #[test]
    fn what_a_field_tidies_up_is_still_the_wanted_text() {
        for (wanted, now) in [
            ("new york", " New  York"),
            ("a\r\nb", "a\nb"),
            ("a\nb", "a\rb"),
            ("a\nb", "a\u{B}b"),
            ("One\ttwo\nthree\n", "one two\r\n Three"),
            ("4111 1111", "41111111"),
            ("https://example.com", "https://Example.com/"),
            ("1234.5", "1,234.50"),
            ("1234567", "12,34,567"),
            ("+7", "7.00"),
            (".5", "0.5"),
            ("-3.10", "-3.1"),
            ("0.3", "0.30000001192092896"),
            ("-1,234.1", "-1234.0999755859375"),
            // A short float, written out in full or in nine or eight digits.
            ("0.3", "0.300000012"),
            ("0.3", "0.30000001"),
            ("0.1", "0.100000001"),
            ("1.1", "1.10000002"),
            ("1234.1", "1234.09998"),
            ("19.99", "19.9899998"),
            ("50000.3", "50000.30078125"),
            // The last digits of a sum of long floats.
            ("0.3", "0.30000000000000004"),
            ("3", "3.0000000000000004"),
            ("-0.3", "-0.30000000000000004"),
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
            // A field of one line put the lines together.
            ("a\nb", "ab"),
            ("a\nb", "a b"),
            ("a\n\nb", "a\nb"),
            // The slash and the number rule are for one line.
            ("a\nb/", "a\nb"),
            ("a\n1.0", "a\n1"),
            ("50", "50.4"),
            ("0.3", "0.30001"),
            // Whole numbers are often ids: every digit counts.
            ("4111111111111111", "4111111111111112"),
            // Two amounts, however close: neither is the other as a float.
            ("1234567.25", "1234567.26"),
            ("1234567.3", "1234567.26"),
            ("250000", "250000.0825"),
            ("1000000", "1000000.03"),
            ("50", "49.99999988"),
            ("5", "5.0000000001"),
            // Large numbers, where a float is coarse.
            ("10000000.1", "10000000.01"),
            ("100000000", "100000000.05"),
            ("99999999", "100000000.01"),
            ("16777217", "16777216.01"),
            ("1000000000000", "1000000000000.5"),
            ("411111111111111", "411111111111411.5"),
            ("1234567890.12", "1234567890.121"),
            ("999999999999999", "999999999999998.5"),
            ("999999999999998", "999999999999998.5"),
            ("999999999999999", "999999999999999.8"),
            ("411111111111.111", "411111111111.1113"),
            ("99999999999999.9", "99999999999999.98"),
            // Digits that the field dropped are never forgiven.
            ("0.333333", "0.33"),
            ("1234567.4321", "1234567"),
            ("1700000000.1234", "1700000000"),
            ("123456.789012", "123456.79"),
            ("0.30000000000000004", "0.3"),
            // More digits than a float tells apart.
            ("41111111111111111.5", "41111111111111112.500001"),
        ] {
            assert!(!same_value(wanted, now), "{wanted:?} {now:?}");
        }
        // Too long for a float at all.
        assert!(!same_value("5", &format!("{}.5", "9".repeat(400))));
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

        let wanted = "some words\n".repeat(1000);
        let kept: String = wanted.chars().take(LONGEST_READ).collect();
        assert!(same_value(&wanted, &format!("{kept}…")));
        assert!(same_value(&wanted.replace('\n', "\r\n"), &kept));
        assert!(!same_value(&wanted, &kept.replace('\n', " ")));
        assert!(!same_value(&wanted, &kept.replacen("words", "word", 1)));
        // Cut just after a line break.
        let wanted = format!("{}\nend", "x".repeat(LONGEST_READ - 1));
        assert!(same_value(&wanted, &wanted[..LONGEST_READ]));
    }
}
