//! The background route: steps that run while the person goes on working.
//!
//! A caller chooses it for a whole call. A step sent this way uses no real
//! keys and no real mouse, or it is refused with
//! [`ErrorCode::NeedsForeground`]. It never runs the other way instead, and a
//! step for the front never runs this way.
//!
//! Here is what holds on every system: the words, the refusals, and which
//! steps have no such way whatever control they are for. Whether a control
//! has one is for the engine to say.

use crate::{Effect, Error, ErrorCode, Step, StepResult, Target};

/// `StepResult.route` of a step done by the control's own action.
pub const BY_PATTERN: &str = "bg-pattern";
/// `StepResult.route` of a step done with messages posted to the control.
pub const BY_MESSAGE: &str = "bg-message";
/// `StepResult.route` of a step that was sent this way and did not run.
pub const NOT_RUN: &str = "background";

/// What the caller can do about a refusal.
pub const AGAIN: &str =
    "to let it use the foreground, send it again with --foreground (\"background\": false)";

/// How the refusal of a step begins whose control is in the program that the
/// person is working in at that moment.
pub const PERSON_IS_THERE: &str = "the person is in this program now";

/// Which way the steps of one call go. In JSON it is the field `background`:
/// left out or null, false, or true.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// The call does not say. The person's setting decides, and without one
    /// the steps run in front.
    #[default]
    Unsaid,
    Front,
    Background,
}

impl Choice {
    pub fn from_field(background: Option<bool>) -> Self {
        match background {
            None => Self::Unsaid,
            Some(false) => Self::Front,
            Some(true) => Self::Background,
        }
    }

    /// The value of the field. `None`: leave it out.
    pub fn field(self) -> Option<bool> {
        match self {
            Self::Unsaid => None,
            Self::Front => Some(false),
            Self::Background => Some(true),
        }
    }
}

/// The refusal of a step on this route. `why` can name a step to use instead.
pub fn needs_foreground(why: &str) -> Error {
    Error::new(ErrorCode::NeedsForeground, format!("{why}; {AGAIN}"))
}

/// The refusal of an engine that has no such route.
pub fn not_on_this_system() -> Error {
    needs_foreground("steps do not run in the background on this system")
}

/// The refusal of a step whose control is in the program that the person is
/// working in. An engine uses it for this case only: see [`waits_for_person`].
pub fn person_is_there() -> Error {
    needs_foreground(PERSON_IS_THERE)
}

/// Was this step refused only because the person is in that program? Then the
/// same step can be sent again once they have left it. After any other refusal
/// with this code only the foreground helps.
pub fn waits_for_person(result: &StepResult) -> bool {
    result.effect == Effect::Refused
        && result.error == Some(ErrorCode::NeedsForeground)
        && result
            .detail
            .strip_prefix(PERSON_IS_THERE)
            .is_some_and(|rest| rest.starts_with(';'))
}

/// The results of a call of which no step runs, for this reason. `echo` gives
/// a text for each step that is safe to log.
pub fn none_runs(
    steps: &[Step],
    stop_on_error: bool,
    why: &Error,
    echo: impl Fn(&Step) -> String,
) -> Vec<StepResult> {
    let result = |(index, step): (usize, &Step)| {
        let skipped = index > 0 && stop_on_error;
        StepResult {
            index,
            step: echo(step),
            effect: if skipped {
                Effect::Skipped
            } else {
                Effect::Refused
            },
            route: if skipped { "none" } else { NOT_RUN }.to_string(),
            detail: if skipped {
                "an earlier step did not succeed".to_string()
            } else {
                why.message.clone()
            },
            error: (!skipped).then_some(why.code),
            changes: Vec::new(),
            ms: 0.0,
        }
    };
    steps.iter().enumerate().map(result).collect()
}

/// The refusal of a step that has no background way on any control. `None`
/// when its control decides, and for a wait, which touches nothing.
pub fn no_way(step: &Step) -> Option<Error> {
    // An item read from a picture has a place and no action of its own.
    let item = |r: &str| {
        r.starts_with('p')
            .then_some("an item of a picture can only be reached with the real pointer")
    };
    let why = match step {
        Step::Wait { .. } | Step::WaitFor { .. } => None,
        Step::Invoke { target }
        | Step::Set { target, .. }
        | Step::Toggle { target, .. }
        | Step::Select { target }
        | Step::Expand { target, .. }
        | Step::Scroll {
            target: Target::Ref(target),
            ..
        } => item(target),
        Step::Type {
            text,
            into: Some(target),
        } => item(target).or_else(|| {
            text.contains(char::is_control).then_some(
                "a line break or a Tab in a typed text is a key press; use set, or invoke the button",
            )
        }),
        Step::Type { into: None, .. } => {
            Some("a text with no field named goes to the person's own window; use --into or set")
        }
        Step::Click { .. } => Some(
            "a click uses the real pointer; use invoke, toggle, select or expand on the ref",
        ),
        Step::Scroll { .. } => Some("a scroll at a point turns the real wheel; scroll a ref"),
        Step::Hover { .. } | Step::Drag { .. } => Some("this step uses the real pointer"),
        Step::Key { .. } | Step::Hold { .. } => {
            Some("keys go to the person's own window; use the control's own action")
        }
        Step::Paste { .. } => Some("a paste uses the person's clipboard and keys; use set"),
        Step::Focus { .. } => Some("this step brings a window to the front"),
        Step::Arrange { .. } => Some("a window that moves can cover the person's own"),
        Step::Menu { .. } => Some("an open menu takes the mouse and the keyboard"),
        Step::Open { .. } => Some("a program that starts can come to the front"),
    };
    why.map(needs_foreground)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MouseButton, WindowSel};

    fn on(r: &str) -> Target {
        Target::Ref(r.into())
    }

    fn invoke(r: &str) -> Step {
        Step::Invoke { target: r.into() }
    }

    fn scroll(target: Target) -> Step {
        Step::Scroll {
            target,
            dx: 0,
            dy: 1,
        }
    }

    fn typed(text: &str, into: Option<&str>) -> Step {
        Step::Type {
            text: text.into(),
            into: into.map(str::to_string),
        }
    }

    #[test]
    fn a_step_on_a_control_and_a_wait_are_for_the_engine_to_decide() {
        for step in [
            invoke("e1"),
            scroll(on("e1")),
            typed("two words", Some("e1")),
            Step::Set {
                target: "e1".into(),
                text: "two\nlines".into(),
            },
            Step::Toggle {
                target: "e1".into(),
                to: None,
            },
            Step::Select {
                target: "e1".into(),
            },
            Step::Expand {
                target: "e1".into(),
                open: true,
            },
            Step::Wait { ms: 1 },
        ] {
            assert_eq!(no_way(&step), None, "{step:?}");
        }
    }

    #[test]
    fn steps_that_need_the_pointer_the_keys_or_the_front_have_no_background_way() {
        let chord = || "ctrl+s".to_string();
        let window = || WindowSel::Focused;
        for step in [
            Step::Click {
                target: on("e1"),
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            },
            Step::Hover { target: on("e1") },
            Step::Drag {
                from: on("e1"),
                to: on("e2"),
                via: vec![],
                button: MouseButton::Left,
            },
            Step::Key { chord: chord() },
            Step::Hold {
                chord: chord(),
                ms: 10,
            },
            Step::Paste {
                text: "a".into(),
                into: Some("e1".into()),
            },
            Step::Focus { window: window() },
            Step::Arrange {
                window: window(),
                to: crate::place::Arrange::Minimize,
            },
            Step::Menu {
                window: window(),
                path: vec!["File".into()],
            },
            Step::Open {
                target: "notepad".into(),
            },
            scroll(Target::Point { x: 1, y: 1 }),
            scroll(on("p1")),
            invoke("p1"),
            typed("a", None),
            typed("a", Some("p1")),
            typed("a\n", Some("e1")),
            typed("a\tb", Some("e1")),
        ] {
            let e = no_way(&step).unwrap_or_else(|| panic!("{step:?}"));
            assert_eq!(e.code, ErrorCode::NeedsForeground, "{step:?}");
            assert!(e.message.ends_with(AGAIN), "{step:?}");
        }
    }

    #[test]
    fn the_choice_of_a_call_has_three_values_in_json_too() {
        assert_eq!(Choice::default(), Choice::Unsaid);
        for (choice, field) in [
            (Choice::Unsaid, None),
            (Choice::Front, Some(false)),
            (Choice::Background, Some(true)),
        ] {
            assert_eq!(choice.field(), field);
            assert_eq!(Choice::from_field(field), choice);
        }
    }

    #[test]
    fn only_the_refusal_for_the_persons_own_program_is_worth_a_wait() {
        let refused = |why: Error| none_runs(&[invoke("e1")], true, &why, |_| String::new());
        let there = refused(person_is_there()).remove(0);
        assert!(waits_for_person(&there), "{there:?}");
        for other in [
            not_on_this_system(),
            needs_foreground("a click uses the real pointer"),
            // It says so and is another refusal all the same.
            needs_foreground("not known whether the person is in this program now"),
            needs_foreground("the person is in this program nowhere"),
            Error::refused(person_is_there().message),
        ] {
            let result = refused(other).remove(0);
            assert!(!waits_for_person(&result), "{result:?}");
        }
        for effect in [Effect::Failed, Effect::Confirmed] {
            let ran = StepResult {
                effect,
                ..there.clone()
            };
            assert!(!waits_for_person(&ran), "{ran:?}");
        }
    }

    #[test]
    fn a_call_of_which_nothing_runs_has_one_result_for_each_step() {
        let steps = [invoke("e1"), invoke("e2")];
        let echo = |step: &Step| format!("{step:?}").len().to_string();
        let why = not_on_this_system();
        let went = |stop| {
            none_runs(&steps, stop, &why, echo)
                .into_iter()
                .map(|r| (r.index, r.effect, r.route, r.error))
                .collect::<Vec<_>>()
        };
        let code = Some(ErrorCode::NeedsForeground);
        let sent = NOT_RUN.to_string();
        assert_eq!(
            went(false),
            [
                (0, Effect::Refused, sent.clone(), code),
                (1, Effect::Refused, sent.clone(), code)
            ]
        );
        assert_eq!(
            went(true),
            [
                (0, Effect::Refused, sent, code),
                (1, Effect::Skipped, "none".to_string(), None)
            ]
        );
        assert!(none_runs(&[], true, &why, echo).is_empty());
    }
}
