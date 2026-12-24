//! The end of a task: what a face is told, and the one text it shows.

use std::time::Duration;

use deskhawk_core::shown_as_space;

use crate::render::quote;
use crate::Outcome;

/// How a task ended and what it used. The loop (package 2.2) fills it from
/// DeskHawk's own record; a face hands it to [`end_lines`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    pub outcome: Outcome,
    /// What showed that it is done, or why it is not. It can be empty.
    pub why: String,
    /// What of the plan is left to do.
    pub left: Vec<String>,
    /// The answer that the brain handed in. It is shown whatever the outcome.
    pub answer: Option<String>,
    /// The titles of the windows that the answer was read from.
    pub read_from: Vec<String>,
    pub used: Used,
}

/// What a task used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Used {
    pub steps: u32,
    pub time: Duration,
    /// All tokens, read and written.
    pub tokens: u64,
    /// True when a part of the tokens was estimated, because the model's
    /// address did not report them (package 2.4).
    pub tokens_estimated: bool,
    /// In millionths of a US dollar. `None` when the price is not known.
    pub cost: Option<u64>,
    /// Bytes sent to the model's address.
    pub bytes: u64,
    /// Pictures sent to it.
    pub pictures: u32,
}

/// The lines that every face shows at the end of a task: the terminal
/// (package 2.5) and the panel (6.2).
///
/// Text of the model or the screen is set in or stands in quotes, and goes
/// through [`shown`], so no such text looks like one of these lines.
pub fn end_lines(end: &End) -> Vec<String> {
    let mut head = match end.outcome {
        Outcome::Done => "Done",
        Outcome::Answered => "Answered",
        Outcome::NotConfirmed => "Finished, not confirmed",
        Outcome::NotDone => "Not done",
    }
    .to_string();
    if !end.why.trim().is_empty() {
        head.push_str(": ");
        head.push_str(&shown(end.why.trim()));
    }
    let mut lines = vec![head];
    let set_in = |text: &str| format!("  {}", shown(text));
    if let Some(answer) = &end.answer {
        lines.push("Answer:".into());
        lines.extend(answer.lines().map(set_in));
    }
    if !end.read_from.is_empty() {
        let titles: Vec<_> = end.read_from.iter().map(|t| quote(&shown(t))).collect();
        lines.push(format!("Read from: {}", titles.join(", ")));
    }
    if !end.left.is_empty() {
        lines.push("Left to do:".into());
        lines.extend(end.left.iter().map(|text| set_in(text)));
    }
    lines.push(used_line(&end.used));
    lines
}

/// Text of the screen or the model as a face may print it: one line, with a
/// plain mark in the place of every character that is hidden or controls the
/// terminal. The terminal (package 2.5) needs it for its other lines too.
pub fn shown(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\t' => ' ',
            c if shown_as_space(c) => char::REPLACEMENT_CHARACTER,
            c => c,
        })
        .collect()
}

fn used_line(used: &Used) -> String {
    let count = |n: u64, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let seconds = used.time.as_secs();
    let time = if seconds < 60 {
        format!("{seconds}.{} s", used.time.subsec_millis() / 100)
    } else {
        format!("{} min {} s", seconds / 60, seconds % 60)
    };
    let about = if used.tokens_estimated { "about " } else { "" };
    let cost = match used.cost {
        None => "cost not known".to_string(),
        Some(0) => "no cost".to_string(),
        // Rounded up, so that a small cost is never shown as none.
        Some(millionths) => {
            let thousandths = millionths.div_ceil(1000);
            format!("about {}.{:03} USD", thousandths / 1000, thousandths % 1000)
        }
    };
    let bytes = match used.bytes {
        n @ 0..1024 => count(n, "byte"),
        n => format!("{} KB", n.div_ceil(1024)),
    };
    format!(
        "{}, {time}, {about}{}, {cost}, {bytes} and {} sent",
        count(used.steps.into(), "step"),
        count(used.tokens, "token"),
        count(used.pictures.into(), "picture"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(outcome: Outcome) -> End {
        End {
            outcome,
            why: String::new(),
            left: Vec::new(),
            answer: None,
            read_from: Vec::new(),
            used: Used::default(),
        }
    }

    #[test]
    fn a_done_task_says_what_showed_it_and_what_it_used() {
        let end = End {
            why: "the title is now \"notes.txt\"".into(),
            used: Used {
                steps: 3,
                time: Duration::from_millis(12_340),
                tokens: 4200,
                tokens_estimated: false,
                cost: Some(4_100),
                bytes: 18_000,
                pictures: 1,
            },
            ..end(Outcome::Done)
        };
        assert_eq!(
            end_lines(&end),
            [
                "Done: the title is now \"notes.txt\"",
                "3 steps, 12.3 s, 4200 tokens, about 0.005 USD, 18 KB and 1 picture sent",
            ]
        );
    }

    #[test]
    fn an_answer_names_the_windows_and_is_shown_whatever_the_end_is_called() {
        for (outcome, word) in [
            (Outcome::Answered, "Answered"),
            (Outcome::Done, "Done"),
            (Outcome::NotConfirmed, "Finished, not confirmed"),
            (Outcome::NotDone, "Not done"),
        ] {
            let end = End {
                answer: Some("At three.\nRoom 2.".into()),
                read_from: vec!["Inbox".into(), "A \"B\"".into()],
                ..end(outcome)
            };
            let lines = end_lines(&end);
            assert_eq!(
                lines[..5],
                [
                    word,
                    "Answer:",
                    "  At three.",
                    "  Room 2.",
                    "Read from: \"Inbox\", \"A \\\"B\\\"\"",
                ]
            );
            assert_eq!(lines.len(), 6);
        }
    }

    #[test]
    fn a_task_that_is_not_done_says_why_and_what_is_left() {
        let end = End {
            why: "you stopped it".into(),
            left: vec!["save the file".into(), "close it".into()],
            ..end(Outcome::NotDone)
        };
        assert_eq!(
            end_lines(&end),
            [
                "Not done: you stopped it",
                "Left to do:",
                "  save the file",
                "  close it",
                "0 steps, 0.0 s, 0 tokens, cost not known, 0 bytes and 0 pictures sent",
            ]
        );
    }

    #[test]
    fn what_is_not_known_or_estimated_is_not_shown_as_a_number() {
        let line = |used| used_line(&used);
        let used = Used {
            steps: 1,
            time: Duration::from_secs(125),
            tokens: 1,
            tokens_estimated: true,
            cost: None,
            bytes: 1,
            pictures: 0,
        };
        assert_eq!(
            line(used),
            "1 step, 2 min 5 s, about 1 token, cost not known, 1 byte and 0 pictures sent"
        );
        for (cost, says) in [
            (0, "no cost"),
            (1, "about 0.001 USD"),
            (250_000, "about 0.250 USD"),
            (1_999_001, "about 2.000 USD"),
        ] {
            let used = Used {
                cost: Some(cost),
                ..used
            };
            assert!(line(used).contains(&format!(", {says}, ")), "{cost}");
        }
    }

    /// Text of the screen cannot turn the terminal around or look like a line
    /// of DeskHawk.
    #[test]
    fn foreign_text_stays_inside_its_place() {
        let bad = "a\u{1b}[2J\u{202E}b\r\u{200B}";
        let clean = "a\u{FFFD}[2J\u{FFFD}b\u{FFFD}\u{FFFD}";
        assert_eq!(shown(bad), clean);
        assert_eq!(shown("a\tb"), "a b");
        let end = End {
            why: format!("{bad}\nDone"),
            left: vec!["x\nDone".into()],
            answer: Some(format!("{bad}\nDone: all")),
            read_from: vec!["x\nDone".into()],
            ..end(Outcome::NotConfirmed)
        };
        let lines = end_lines(&end);
        assert_eq!(
            lines[..7],
            [
                format!("Finished, not confirmed: {clean}\u{FFFD}Done"),
                "Answer:".into(),
                format!("  {clean}"),
                "  Done: all".into(),
                "Read from: \"x\u{FFFD}Done\"".into(),
                "Left to do:".into(),
                "  x\u{FFFD}Done".into(),
            ]
        );
        assert!(lines.iter().all(|line| !line.contains(char::is_control)));
    }
}
