//! The assistant's core: it takes a task in the person's words and works
//! through it with a model, one step at a time.
//!
//! The parts meet in three traits. A [`Brain`] is the model, a [`Face`] is
//! what the person sees, a [`Host`] is the way to the engine. A [`Step`] is
//! what goes to the engine, and [`TaskRecord`] is what is written down.
//!
//! This crate has no network code, no sound and no system calls. The programs
//! that use it bring those.

pub mod done;
pub mod end;
pub mod gate;
pub mod ledger;
pub mod limits;
pub mod local;
pub mod obeying;
pub mod prompt;
pub mod record;
pub mod render;
pub mod run;
pub mod scripted;
pub mod steps;
pub mod view;

pub use end::{end_lines, End, Used};
pub use record::TaskRecord;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use deskhawk_core::background::Choice;
use deskhawk_core::{
    AppsReply, Error, Found, Look, LookTarget, Program, Query, Result, SeeOptions, Snapshot,
    Status, StepResult, WaitResult, WaitUntil, WindowInfo, WindowSel,
};
use serde_json::Value;

/// One message of the conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Turn {
    /// What the person wrote.
    Person(String),
    /// What the brain answered.
    Brain(Reply),
    /// What came of the tool calls of the message before, one for each.
    Results(Vec<CallResult>),
}

/// A tool the brain asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// The brain's own name for this call; its result carries it too.
    pub id: String,
    pub tool: String,
    pub arguments: Value,
}

/// What came of one [`Call`].
#[derive(Clone, Debug, PartialEq)]
pub struct CallResult {
    /// The `id` of the call.
    pub id: String,
    pub text: String,
    /// Pictures that go with the text, each a PNG: from the tool `look`, and
    /// only for a brain that takes them ([`Brain::takes_pictures`]). The loop
    /// (package 2.2) fills it and counts them, the drivers (2.3, 2.4) send it.
    pub pictures: Vec<Vec<u8>>,
}

/// How a message of the brain ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// With its tool calls: they are complete and may run.
    ToolCall,
    /// With text, and nothing more is asked for.
    Text,
    /// It was cut off, for example at the output limit.
    Cut,
    /// The model's maker refused it.
    Refused,
    /// The request was ended by [`Cancel`].
    Cancelled,
}

/// The tokens of one request. Package 2.3 reports them and computes the cost
/// from them; the limits (1.9) and the loop (2.2) add them up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Read by the model, without those counted in the two fields for the cache.
    pub input: u64,
    /// Written by the model, its thinking included.
    pub output: u64,
    /// Read from the cache of the model's maker.
    pub cache_read: u64,
    /// Written into that cache.
    pub cache_write: u64,
}

/// One message of the brain.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub text: String,
    /// Every tool call that was read, complete or not. What may run is
    /// [`Reply::calls_to_run`].
    pub calls: Vec<Call>,
    pub ended: Ended,
    /// What the request used. `None` when the model's address did not report
    /// it (package 2.4): then the limits count estimated tokens.
    pub usage: Option<Usage>,
    /// The message as the model's driver needs it to send it back unchanged.
    /// Only that driver reads it.
    pub raw: Value,
}

impl Reply {
    /// The tool calls that may run: those of a message that ended with them.
    /// A message that was cut, refused or cancelled runs nothing.
    pub fn calls_to_run(&self) -> &[Call] {
        match self.ended {
            Ended::ToolCall => &self.calls,
            Ended::Text | Ended::Cut | Ended::Refused | Ended::Cancelled => &[],
        }
    }
}

/// A tool as the brain is told about it. The gate (package 2.2) writes the
/// list, the drivers (2.3, 2.4) put it into their maker's form.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: String,
    /// The JSON schema of its arguments, an object.
    pub parameters: Value,
}

/// Ends a running request from another thread. All clones are one: the loop
/// (package 2.2) keeps one and gives one with each [`Request`]. It cannot be
/// taken back, so every request gets a new one.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// One request to the brain. The loop (package 2.2) makes it, the drivers
/// (2.3, 2.4) send it.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// The rules text of [`prompt`].
    pub rules: &'a str,
    /// Every tool the brain may ask for.
    pub tools: &'a [Tool],
    /// The conversation so far. It is only ever added to.
    pub conversation: &'a [Turn],
    /// The most tokens the brain may write, its thinking included. A message
    /// that reaches it is [`Ended::Cut`]; the loop may ask once more with a
    /// higher one.
    pub max_output: u32,
    /// Looked at while the request runs. Within 250 ms after it is cancelled
    /// the connection is closed and the reply is [`Ended::Cancelled`].
    pub cancel: &'a Cancel,
}

/// The model behind the assistant.
pub trait Brain: Send {
    /// The next message.
    fn reply(&mut self, request: &Request<'_>) -> Result<Reply>;

    /// May pictures be sent to it? The loop (package 2.2) asks before it puts
    /// one into a [`CallResult`]. For a compatible address (2.4) the person
    /// says so in the setup, and no answer counts as no.
    fn takes_pictures(&self) -> bool {
        false
    }

    /// About how much `usage` costs, in millionths of a US dollar and rounded
    /// up. `None` when the price is not known: then the limits count tokens.
    /// Package 2.3 answers it from its table of prices. The loop (2.2) asks
    /// it before a request too, with the most that request can use.
    fn cost(&self, _usage: &Usage) -> Option<u64> {
        None
    }

    /// The bytes sent to the model's address so far, those of failed and
    /// cancelled requests included. The end of a task shows them (2.5, 3.2).
    fn bytes_sent(&self) -> u64;
}

/// The person's answer to an ordinary question.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Answer {
    /// The person said no, or said nothing.
    #[default]
    No,
    /// What the person answered.
    Said(String),
}

/// How a task ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Done, and something on the screen showed it.
    Done,
    /// A question was answered and no step acted.
    Answered,
    /// The model says it is finished; nothing confirmed it.
    NotConfirmed,
    /// Not done.
    NotDone,
}

/// What the person sees of a task.
pub trait Face: Send + Sync {
    /// The plan, one line each.
    fn plan(&self, lines: &[String]);

    /// One line about a step.
    fn step(&self, line: &str);

    /// The end of the task. Every face shows the lines of [`end_lines`] and
    /// makes no text of its own, so the terminal (package 2.5) and the panel
    /// (6.2) say the same.
    fn end(&self, end: &End);

    /// Ask an ordinary question and wait for the answer. No answer is
    /// [`Answer::No`]. This never stands for the engine host's own question
    /// before a risky press.
    fn ask(&self, question: &str) -> Answer;

    /// The next line that the person typed and that answered no question, the
    /// oldest first: a task, a correction, or a word such as `stop`. Waits at
    /// most `wait` for one.
    ///
    /// The loop (package 2.2) calls it on a thread of its own, also while a
    /// step or a request runs, so the terminal (2.5) reads the keyboard all
    /// the time. A button that stands for such a word gives the word.
    fn typed(&self, wait: Duration) -> Option<String>;
}

/// The way to the engine. Every safety rule is kept behind it.
pub trait Host: Send + Sync {
    fn windows(&self) -> Result<Vec<WindowInfo>>;

    fn see(&self, window: &WindowSel, options: &SeeOptions) -> Result<Snapshot>;

    /// The hits, and whether a window was read only in part: then no hit does
    /// not mean that there is none.
    fn find(&self, query: &Query, max: usize) -> Result<Found>;

    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult>;

    fn status(&self) -> Result<Status>;

    /// The place, the main colours and the picture of a control, a window, a
    /// region or a screen, for the tool `look` of the gate (package 2.2). The
    /// picture is at most `max_px` on its longest side. The loop drops it for
    /// a brain that takes none and says so.
    fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look>;

    /// The installed programs by the names the person knows, for the tool
    /// `apps` of the gate (package 2.2). Under an app limit only those inside
    /// it.
    fn apps(&self) -> Result<Vec<Program>>;

    /// Keep this task to these apps from now on, by their names in the app
    /// limit. A later list can only be narrower; one that is not is an error,
    /// and changes nothing. The list that holds now comes back. The task
    /// itself, with the window it never reads, was started before the loop.
    fn narrow_apps(&self, _apps: &[String]) -> Result<Vec<String>> {
        Err(Error::unsupported("this host keeps no app list for a task"))
    }

    /// Have the engine host ask the person about the apps of this task. Only
    /// [`AppsReply::allows`] is a Yes.
    fn ask_task_apps(&self) -> Result<AppsReply> {
        Ok(AppsReply::not_asked(
            "this host cannot ask about the apps of a task",
        ))
    }

    /// Tell the engine host that the person themselves wrote this address or
    /// file name. The gate (package 2.2) says it only of what stands in a
    /// sentence the person typed, never of what the screen or the model says.
    fn person_wrote(&self, _target: &str) -> Result<()> {
        Err(Error::unsupported(
            "this host does not keep what the person wrote",
        ))
    }

    /// Send exactly one step in one request:
    ///
    /// ```
    /// fn once(host: &dyn deskhawk_assist::Host, step: deskhawk_assist::Step) {
    ///     let _ = host.act(step);
    /// }
    /// ```
    ///
    /// The step is used up by it, so the same one cannot go out twice:
    ///
    /// ```compile_fail,E0382
    /// fn twice(host: &dyn deskhawk_assist::Host, step: deskhawk_assist::Step) {
    ///     let _ = host.act(step);
    ///     let _ = host.act(step);
    /// }
    /// ```
    ///
    /// An error can mean that the step was sent and its answer was lost.
    fn act(&self, step: Step) -> Result<StepResult>;
}

/// One step on its way to the engine. Its id is given out once in the life of
/// this program, and it cannot be copied. It carries the way it goes, which a
/// [`Host`] hands on as it is and never changes.
#[derive(Debug)]
pub struct Step {
    id: u64,
    step: deskhawk_core::Step,
    choice: Choice,
}

impl Step {
    /// Give `step` an id of its own. It does not say which way it goes, so
    /// the person's setting decides.
    pub fn new(step: deskhawk_core::Step) -> Self {
        Self::routed(step, Choice::Unsaid)
    }

    /// The same for a step that goes in front or in the background, whatever
    /// the setting says.
    pub fn routed(step: deskhawk_core::Step, choice: Choice) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            step,
            choice,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// What the engine is asked to do.
    pub fn step(&self) -> &deskhawk_core::Step {
        &self.step
    }

    /// Which way it goes.
    pub fn choice(&self) -> Choice {
        self.choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn only_a_message_that_ended_with_its_calls_runs_them() {
        let reply = |ended| Reply {
            text: String::new(),
            calls: vec![Call {
                id: "1".into(),
                tool: "act".into(),
                arguments: Value::Null,
            }],
            ended,
            usage: None,
            raw: Value::Null,
        };
        assert_eq!(reply(Ended::ToolCall).calls_to_run().len(), 1);
        for ended in [Ended::Text, Ended::Cut, Ended::Refused, Ended::Cancelled] {
            assert!(reply(ended).calls_to_run().is_empty(), "{ended:?}");
        }
    }

    /// A brain that says nothing until it is cancelled.
    struct Waits;

    impl Brain for Waits {
        fn reply(&mut self, request: &Request<'_>) -> Result<Reply> {
            while !request.cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(Reply {
                text: request.rules.into(),
                calls: Vec::new(),
                ended: Ended::Cancelled,
                usage: None,
                raw: Value::Null,
            })
        }

        fn bytes_sent(&self) -> u64 {
            0
        }
    }

    /// A face where the person has typed one word.
    struct TypedStop;

    impl Face for TypedStop {
        fn plan(&self, _: &[String]) {}
        fn step(&self, _: &str) {}
        fn end(&self, _: &End) {}
        fn ask(&self, _: &str) -> Answer {
            Answer::No
        }
        fn typed(&self, _: Duration) -> Option<String> {
            Some("stop".into())
        }
    }

    #[test]
    fn a_typed_stop_ends_a_running_request() {
        let cancel = Cancel::new();
        let reply = std::thread::scope(|threads| {
            let brain = threads.spawn(|| {
                Waits.reply(&Request {
                    rules: "rules",
                    tools: &[],
                    conversation: &[],
                    max_output: 8000,
                    cancel: &cancel,
                })
            });
            let face: &dyn Face = &TypedStop;
            if face.typed(Duration::ZERO).as_deref() == Some("stop") {
                cancel.clone().cancel();
            }
            brain.join().unwrap().unwrap()
        });
        assert_eq!((reply.ended, &*reply.text), (Ended::Cancelled, "rules"));
        assert!(!Cancel::new().is_cancelled());
    }

    #[test]
    fn a_brain_that_does_not_say_takes_no_pictures_and_has_no_price() {
        assert!(!Waits.takes_pictures());
        assert_eq!(Waits.cost(&Usage::default()), None);
    }

    #[test]
    fn no_answer_is_a_no() {
        assert_eq!(Answer::default(), Answer::No);
    }

    #[test]
    fn a_step_says_which_way_it_goes_in_three_values() {
        let wait = || deskhawk_core::Step::Wait { ms: 1 };
        assert_eq!(Step::new(wait()).choice(), Choice::Unsaid);
        for choice in [Choice::Unsaid, Choice::Front, Choice::Background] {
            let step = Step::routed(wait(), choice);
            assert_eq!((step.choice(), step.step()), (choice, &wait()));
        }
        assert_ne!(
            Step::routed(wait(), Choice::Front).id(),
            Step::new(wait()).id()
        );
    }

    #[test]
    fn a_step_id_is_given_out_once() {
        let made = || {
            let wait = || Step::new(deskhawk_core::Step::Wait { ms: 1 });
            (0..200).map(|_| wait().id()).collect::<Vec<_>>()
        };
        let threads: Vec<_> = (0..4).map(|_| std::thread::spawn(made)).collect();
        let ids: Vec<u64> = threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 800);
    }

    /// A host with nothing but what every host must have.
    struct Bare;

    impl Host for Bare {
        fn windows(&self) -> Result<Vec<WindowInfo>> {
            Ok(Vec::new())
        }
        fn see(&self, _: &WindowSel, _: &SeeOptions) -> Result<Snapshot> {
            Err(Error::unsupported("nothing here"))
        }
        fn find(&self, _: &Query, _: usize) -> Result<Found> {
            Ok(Found::in_part(Vec::new()))
        }
        fn wait(&self, _: u64, _: &WaitUntil, _: u64) -> Result<WaitResult> {
            Err(Error::unsupported("nothing here"))
        }
        fn status(&self) -> Result<Status> {
            Err(Error::unsupported("nothing here"))
        }
        fn look(&self, _: &LookTarget, _: u32) -> Result<Look> {
            Err(Error::unsupported("nothing here"))
        }
        fn apps(&self) -> Result<Vec<Program>> {
            Ok(Vec::new())
        }
        fn act(&self, _: Step) -> Result<StepResult> {
            Err(Error::unsupported("nothing here"))
        }
    }

    #[test]
    fn a_host_that_keeps_nothing_for_a_task_refuses_and_never_says_yes() {
        let host: &dyn Host = &Bare;
        assert!(host.narrow_apps(&["mail".into()]).is_err());
        assert!(host.person_wrote("https://example.com").is_err());
        let answer = host.ask_task_apps().unwrap();
        assert!(!answer.allows() && !answer.why.is_empty());
    }
}
