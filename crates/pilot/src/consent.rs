//! Consent before anything leaves the PC.
//!
//! A live session sends the person's voice or typed words, and pictures and
//! text of their screen, to a provider for as long as it runs; with a planner
//! set up, the text of the focused window also goes to the planner's
//! provider. Before a session the person is told who will receive what, and
//! whether the microphone is used, and must type `yes` at a terminal.
//!
//! The answer is kept for one combination: the realtime provider, the
//! planner's provider (or none) and the input (microphone or typing). A
//! session that needs a combination not yet agreed to asks again. The record
//! lives in a folder the caller names (the engine's state folder) and holds
//! those names and a time; nothing about the screen.
//!
//! [`Consent`] is the proof that the person agreed. Only this module makes
//! one, and [`crate::backend::connect`] and [`crate::planner::from_consent`]
//! need it, so no caller can connect by forgetting to ask.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use crate::backend::BackendKind;
use crate::planner::PlannerKind;

pub const FILE_NAME: &str = "pilot-consent.json";
/// The version of the record. A record of another version is not read, so
/// every question is asked again.
const RECORD_VERSION: u64 = 2;

/// How the person talks to the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Voice from the microphone.
    Microphone,
    /// Typed text; the microphone stays closed.
    Text,
}

impl Input {
    /// The input of a session: text when `text_only`, else the microphone.
    pub fn for_session(text_only: bool) -> Self {
        if text_only {
            Input::Text
        } else {
            Input::Microphone
        }
    }

    fn name(self) -> &'static str {
        match self {
            Input::Microphone => "microphone",
            Input::Text => "text",
        }
    }
}

/// What one session sends, and to whom: the thing the person agrees to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub backend: BackendKind,
    pub planner: Option<PlannerKind>,
    pub input: Input,
}

impl Scope {
    /// The key of this combination in the record, such as
    /// `gemini+anthropic+microphone`.
    fn key(&self) -> String {
        format!(
            "{}+{}+{}",
            self.backend.name(),
            self.planner.map_or("none", PlannerKind::name),
            self.input.name()
        )
    }
}

/// Proof that the person agreed to one [`Scope`]. Only this module makes
/// one: by reading a stored yes, by asking, or for the mock backend, which
/// sends nothing anywhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Consent {
    scope: Scope,
}

impl Consent {
    pub fn backend(&self) -> BackendKind {
        self.scope.backend
    }

    pub fn planner(&self) -> Option<PlannerKind> {
        self.scope.planner
    }

    pub fn input(&self) -> Input {
        self.scope.input
    }
}

/// What the person is shown before a session whose combination they have
/// not agreed to yet.
pub fn consent_text(scope: &Scope, model: &str) -> String {
    let provider = scope.backend.provider();
    let (sound, microphone) = match scope.input {
        Input::Text => (
            "What you type, and pictures of this PC's screen (about one a second while it changes),",
            "The microphone is not used.",
        ),
        Input::Microphone => (
            "Your voice from the microphone, and pictures of this PC's screen (about one a second while it changes),",
            "The microphone is open for the whole session.",
        ),
    };
    let receivers = match scope.planner {
        Some(planner) => format!("{provider} and {}", planner.provider()),
        None => provider.to_string(),
    };
    let planner_line = match scope.planner {
        Some(planner) => format!(
            "- When the model asks the planner a question, the question and the text of the focused window go to {}.\n",
            planner.provider()
        ),
        None => "- No planner is set up: nothing goes to a second provider.\n".to_string(),
    };
    format!(
        "The pilot is about to connect to {provider}, model {model}.\n\
         Data will go to: {receivers}. {microphone}\n\
         \n\
         While the pilot is on:\n\
         - {sound} are sent to {provider}.\n\
         - Text read from the screen (names of windows and controls, and what they hold) is sent too.\n\
         - Whatever is visible on the screen may be in those pictures, including other apps and private content.\n\
         {planner_line}\
         - Each provider handles that data under its own terms. Nothing is sent when the pilot is off.\n\
         - The model can click and type on this PC. The stop key stops it at once.\n\
         \n\
         This answer covers this combination only; a session with another provider, another planner\n\
         or the microphone instead of typing (or the other way round) asks again.\n\
         \n\
         Type yes to allow this on this PC, or anything else to cancel: "
    )
}

fn read_record(dir: &Path) -> Map<String, Value> {
    // What cannot be read holds no answer.
    deskhawk::read_kept(&dir.join(FILE_NAME), "the pilot asks you again")
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(|v| v.get("version").and_then(Value::as_u64) == Some(RECORD_VERSION))
        .and_then(|v| v.get("allowed").and_then(Value::as_object).cloned())
        .unwrap_or_default()
}

/// Has the person agreed to this combination on this PC?
pub fn has_consent(dir: &Path, scope: &Scope) -> bool {
    read_record(dir)
        .get(&scope.key())
        .and_then(|p| p.get("allowed"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn write_record(dir: &Path, allowed: Map<String, Value>) -> io::Result<()> {
    let body = json!({"version": RECORD_VERSION, "allowed": allowed});
    let text = serde_json::to_string_pretty(&body).map_err(io::Error::other)?;
    deskhawk::write_kept(dir, FILE_NAME, &text)
}

/// Remember that the person agreed to this combination.
pub fn record_consent(dir: &Path, scope: &Scope) -> io::Result<()> {
    let mut allowed = read_record(dir);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    allowed.insert(scope.key(), json!({"allowed": true, "at_unix_s": now}));
    write_record(dir, allowed)
}

/// Forget the answer for this combination; the question is asked again.
pub fn revoke_consent(dir: &Path, scope: &Scope) -> io::Result<()> {
    let mut allowed = read_record(dir);
    if allowed.remove(&scope.key()).is_none() {
        return Ok(());
    }
    write_record(dir, allowed)
}

/// Show the text and read the answer. Only `yes` allows.
pub fn ask(
    scope: &Scope,
    model: &str,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> io::Result<bool> {
    output.write_all(consent_text(scope, model).as_bytes())?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(line.trim().eq_ignore_ascii_case("yes"))
}

/// The whole step, with the answer read from `input`: nothing to ask for the
/// mock backend; otherwise the stored answer, or the question. Returns the
/// proof when the session may start.
pub fn ensure(
    dir: Option<&Path>,
    scope: Scope,
    model: &str,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> io::Result<Option<Consent>> {
    let consent = Consent { scope };
    if scope.backend == BackendKind::Mock {
        return Ok(Some(Consent {
            scope: Scope {
                planner: None,
                ..scope
            },
        }));
    }
    if dir.is_some_and(|d| has_consent(d, &scope)) {
        return Ok(Some(consent));
    }
    if !ask(&scope, model, input, output)? {
        return Ok(None);
    }
    if let Some(d) = dir {
        // A folder that cannot be written only means the question comes again.
        if let Err(e) = record_consent(d, &scope) {
            writeln!(output, "(could not remember this answer: {e})")?;
        }
    }
    Ok(Some(consent))
}

/// Why no consent was given at the terminal.
#[derive(Debug)]
pub enum Refusal {
    /// The person answered something other than `yes`.
    Declined,
    /// Standard input is not a terminal, so no person can be asked.
    NotATerminal,
    /// The question could not be shown or the answer not read.
    Io(io::Error),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Declined => f.write_str("cancelled. Nothing was sent."),
            Refusal::NotATerminal => f.write_str(
                "consent must be given by a person at a terminal, and standard input is not one. Nothing was sent.",
            ),
            Refusal::Io(e) => write!(f, "could not ask for consent: {e}. Nothing was sent."),
        }
    }
}

/// [`ensure`] for a program: a stored answer is used as it is; a question is
/// asked only when standard input is a terminal, so a piped `yes` never
/// counts as the person's.
pub fn ensure_at_terminal(
    dir: Option<&Path>,
    scope: Scope,
    model: &str,
) -> Result<Consent, Refusal> {
    let needs_question =
        scope.backend != BackendKind::Mock && !dir.is_some_and(|d| has_consent(d, &scope));
    if needs_question && !io::stdin().is_terminal() {
        return Err(Refusal::NotATerminal);
    }
    match ensure(
        dir,
        scope,
        model,
        &mut io::stdin().lock(),
        &mut io::stderr(),
    ) {
        Ok(Some(consent)) => Ok(consent),
        Ok(None) => Err(Refusal::Declined),
        Err(e) => Err(Refusal::Io(e)),
    }
}

/// The person's yes for a Google text session with this planner, given
/// through [`ensure`] with a reader; nothing is stored.
#[cfg(test)]
pub(crate) fn agreed_for_tests(planner: Option<PlannerKind>) -> Consent {
    let scope = Scope {
        backend: BackendKind::GeminiLive,
        planner,
        input: Input::Text,
    };
    let answer = ensure(
        None,
        scope,
        "m",
        &mut io::Cursor::new("yes\n"),
        &mut Vec::new(),
    );
    answer.ok().flatten().expect("yes allows")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::path::PathBuf;

    /// A named pipe in the place of the record, or of the new file that the
    /// pilot once wrote beside it, holds nobody. It is no consent, and an
    /// answer takes its place, in a file that only the user can read.
    #[cfg(unix)]
    #[test]
    fn a_named_pipe_holds_nobody_and_is_no_consent() {
        use std::os::unix::fs::{symlink, FileTypeExt as _, PermissionsExt as _};
        for (n, name) in [FILE_NAME, "pilot-consent.json.tmp"].iter().enumerate() {
            for linked in [false, true] {
                let dir = temp_dir(&format!("pipe-{n}-{linked}"));
                std::fs::create_dir_all(&dir).unwrap();
                let (place, other) = (dir.join(name), dir.join("other"));
                let pipe = if linked { &other } else { &place };
                let made = std::process::Command::new("mkfifo").arg(pipe).status();
                assert!(made.unwrap().success());
                assert!(pipe.symlink_metadata().unwrap().file_type().is_fifo());
                if linked {
                    symlink(&other, &place).unwrap();
                }
                let of = dir.clone();
                let (done, wait) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let scope = Scope {
                        backend: BackendKind::GeminiLive,
                        planner: None,
                        input: Input::Text,
                    };
                    let before = has_consent(&of, &scope);
                    let kept = record_consent(&of, &scope).is_ok();
                    let _ = done.send((before, kept, has_consent(&of, &scope)));
                });
                let got = wait.recv_timeout(std::time::Duration::from_secs(1));
                assert_eq!(got, Ok((false, true, true)), "{name}, linked: {linked}");
                let kept = dir.join(FILE_NAME).symlink_metadata().unwrap();
                assert!(kept.is_file());
                assert_eq!(
                    kept.permissions().mode() & 0o777,
                    0o600,
                    "for the user alone"
                );
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let unique = format!(
            "deskhawk-pilot-consent-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        std::env::temp_dir().join(unique)
    }

    fn scope(backend: BackendKind, planner: Option<PlannerKind>, input: Input) -> Scope {
        Scope {
            backend,
            planner,
            input,
        }
    }

    const GEMINI_VOICE: Scope = Scope {
        backend: BackendKind::GeminiLive,
        planner: None,
        input: Input::Microphone,
    };

    #[test]
    fn the_text_names_every_receiver_and_the_microphone() {
        let t = consent_text(&GEMINI_VOICE, "gemini-live-1");
        assert!(t.contains("Google (Gemini Live API)"));
        assert!(t.contains("gemini-live-1"));
        assert!(t.contains("Your voice from the microphone"));
        assert!(t.contains("The microphone is open for the whole session."));
        assert!(t.contains("pictures of this PC's screen"));
        assert!(t.contains("No planner is set up"));
        assert!(t.contains("Type yes"));
        let t = consent_text(
            &scope(
                BackendKind::OpenAiRealtime,
                Some(PlannerKind::Anthropic),
                Input::Text,
            ),
            "gpt-realtime-2.1",
        );
        assert!(
            t.contains("Data will go to: OpenAI (Realtime API) and Anthropic."),
            "{t}"
        );
        assert!(t.contains("What you type"));
        assert!(t.contains("The microphone is not used."));
        assert!(!t.contains("Your voice"));
        assert!(t.contains("the text of the focused window go to Anthropic"));
    }

    #[test]
    fn only_yes_allows() {
        for (answer, allowed) in [
            ("yes\n", true),
            ("YES\r\n", true),
            ("y\n", false),
            ("\n", false),
            ("no\n", false),
            ("", false),
        ] {
            let mut out = Vec::new();
            let got = ask(&GEMINI_VOICE, "m", &mut Cursor::new(answer), &mut out).unwrap();
            assert_eq!(got, allowed, "{answer:?}");
            assert!(String::from_utf8(out).unwrap().contains("Type yes"));
        }
    }

    #[test]
    fn the_answer_is_remembered_per_combination() {
        let dir = temp_dir("remember");
        assert!(!has_consent(&dir, &GEMINI_VOICE));

        let mut out = Vec::new();
        let c = ensure(
            Some(&dir),
            GEMINI_VOICE,
            "m",
            &mut Cursor::new("yes\n"),
            &mut out,
        )
        .unwrap();
        assert_eq!(c.map(|c| c.backend()), Some(BackendKind::GeminiLive));
        assert!(has_consent(&dir, &GEMINI_VOICE));
        assert!(!has_consent(
            &dir,
            &scope(BackendKind::OpenAiRealtime, None, Input::Microphone)
        ));

        // the second time nothing is asked: no input is read, nothing is written
        let mut out = Vec::new();
        assert!(ensure(
            Some(&dir),
            GEMINI_VOICE,
            "m",
            &mut Cursor::new(""),
            &mut out
        )
        .unwrap()
        .is_some());
        assert!(out.is_empty());

        // a planner key that appears later is a new combination: asked again
        let with_planner = scope(
            BackendKind::GeminiLive,
            Some(PlannerKind::OpenAi),
            Input::Microphone,
        );
        assert!(!has_consent(&dir, &with_planner));
        let mut out = Vec::new();
        assert!(ensure(
            Some(&dir),
            with_planner,
            "m",
            &mut Cursor::new("no\n"),
            &mut out
        )
        .unwrap()
        .is_none());
        assert!(String::from_utf8(out).unwrap().contains("go to OpenAI"));
        assert!(!has_consent(&dir, &with_planner), "a refusal is not stored");

        revoke_consent(&dir, &GEMINI_VOICE).unwrap();
        assert!(!has_consent(&dir, &GEMINI_VOICE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_yes_for_typing_does_not_cover_the_microphone() {
        let dir = temp_dir("input");
        let typing = scope(BackendKind::OpenAiRealtime, None, Input::Text);
        let mut out = Vec::new();
        assert!(
            ensure(Some(&dir), typing, "m", &mut Cursor::new("yes\n"), &mut out)
                .unwrap()
                .is_some()
        );
        let voice = scope(BackendKind::OpenAiRealtime, None, Input::Microphone);
        assert!(!has_consent(&dir, &voice));
        let mut out = Vec::new();
        assert!(
            ensure(Some(&dir), voice, "m", &mut Cursor::new(""), &mut out)
                .unwrap()
                .is_none()
        );
        assert!(String::from_utf8(out)
            .unwrap()
            .contains("Your voice from the microphone"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_record_holds_no_screen_text() {
        let dir = temp_dir("record");
        record_consent(
            &dir,
            &scope(
                BackendKind::OpenAiRealtime,
                Some(PlannerKind::Anthropic),
                Input::Text,
            ),
        )
        .unwrap();
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["allowed"]["openai+anthropic+text"]["allowed"], true);
        assert!(
            v["allowed"]["openai+anthropic+text"]["at_unix_s"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(v["allowed"].as_object().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_record_of_the_old_shape_asks_again() {
        let dir = temp_dir("old");
        std::fs::create_dir_all(&dir).unwrap();
        let old = r#"{"version": 1, "providers": {"gemini": {"allowed": true, "at_unix_s": 1}}}"#;
        std::fs::write(dir.join(FILE_NAME), old).unwrap();
        assert!(!has_consent(&dir, &GEMINI_VOICE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_mock_backend_asks_nothing_and_has_no_planner() {
        let mut out = Vec::new();
        let mock = scope(BackendKind::Mock, Some(PlannerKind::Anthropic), Input::Text);
        let c = ensure(None, mock, "mock", &mut Cursor::new(""), &mut out)
            .unwrap()
            .unwrap();
        assert!(out.is_empty());
        assert_eq!(
            c.planner(),
            None,
            "a mock consent never reaches a network planner"
        );
    }

    #[test]
    fn a_broken_record_means_no_consent() {
        let dir = temp_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE_NAME), "{not json").unwrap();
        assert!(!has_consent(&dir, &GEMINI_VOICE));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
