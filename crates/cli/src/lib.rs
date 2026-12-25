//! `deskhawk`: the engine host, the command line, the skill and the bench.
//!
//! One engine host per desktop session (`deskhawk serve`) owns the engine.
//! Every other command is a short-lived client of it over a per-user named
//! pipe. With the hidden `--fake` flag the host serves a fake desktop.
//!
//! The commands and the skill are the main way in for an agent. The cargo
//! feature `mcp`, which is on by default, adds a second door for apps that
//! cannot run commands: `deskhawk mcp`, a proxy between an MCP client on
//! stdin and stdout and the host (`--fake mcp` serves the fake desktop
//! in-process). In that mode stdout carries JSON-RPC lines and nothing else.
//! A build without the feature has no MCP in it: no such command, no tool
//! list, no instructions.

// The tool replies, and with the `mcp` feature the tool schemas, are large
// `json!` literals.
#![recursion_limit = "256"]

#[cfg(any(windows, unix))]
mod apps;
mod audit;
#[cfg(any(windows, unix))]
mod bench;
#[cfg(any(windows, unix))]
mod cli;
#[cfg(any(windows, unix))]
mod client;
mod clipboard;
mod confirm;
#[cfg(any(windows, unix))]
mod demo;
mod fake;
mod format;
#[cfg(any(windows, unix))]
mod host;
mod limit;
mod names;
#[cfg(windows)]
mod pipe;
#[cfg(unix)]
#[path = "pipe_unix.rs"]
mod pipe;
mod presence;
mod private;
mod question;
mod record;
pub mod remote;
mod server;
mod shorthand;
mod skill;
mod state;
mod steps;
mod stop;
mod tools;
#[cfg(test)]
mod window_tests;

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use deskhawk_core::Desktop;

const HELP: &str = "\
Open-source computer use for AI agents: your agent reads a
Windows app as text, with no screenshot sent by default, then clicks, types and
gets back what changed.

Usage:
  deskhawk see [--window SEL] [--scope interactive|all|text] [--max N] [--offscreen] [--colors]
      Print one window as lines of controls. Each control has a ref such as e12.
  deskhawk windows
      List the windows, front to back.
  deskhawk displays
      List the monitors: number (1 is the main one), rectangle and scale.
  deskhawk find TEXT [--role ROLE] [--window SEL] [--max N]
      Search controls by text, in every window unless --window is given.
  deskhawk act STEP [then STEP]... [--keep-going]
      Run up to 32 steps and print what each one changed. Steps:
        click <ref | X,Y> [--right | --middle] [--double | --triple] [--with ctrl+shift]
        hover <ref | X,Y>     drag <ref | X,Y> to <ref | X,Y> [via X,Y]... [--right]
        invoke <ref>          set <ref> <text>        type <text> [--into <ref>]
        key <chord>           hold <chord> <ms>       scroll <ref | X,Y> <dy> [<dx>]
        toggle <ref> [on | off]   select <ref>   expand <ref>   collapse <ref>
        focus <window>        open <target>           wait <ms>
        wait-for <condition> [--timeout MS]
        paste <text> [--into <ref>]
        resize <window> <W>x<H>   move <window> <X,Y>
        maximize <window>     minimize <window>       restore <window>
        menu <window> <name> [<name> ...]
      Example: deskhawk act click e12 then type \"hello world\" --into e31 then key enter
      --json FILE reads the steps as a JSON array from FILE (- for standard
      input); --as-json prints the reply as JSON.
  deskhawk wait <condition> [--timeout MS]
      Conditions: change | quiet <ms> | element <text> [--role R] [--gone] [--window SEL]
                  | text <text> [--window SEL] | window <title> [--gone]
  deskhawk look [<ref> | window <SEL> | region X Y W H | screen [N]] [--out FILE.png [--force]] [--max-px N]
      Print the rectangle and the main colours. With --out, also save the PNG;
      a file that is already there is replaced only with --force.
  deskhawk status
      Print the engine's state.
  deskhawk stop [reason]
      Stop every action at once. Only the person at the PC can resume.
  deskhawk resume
      Ask the person at the PC, in a Yes/No box, whether agents may act again.
  deskhawk limit [SEL]... [--app NAME]... [--off]
      Without arguments, print the app limit. Otherwise let agents see and use
      only the apps of the windows the SELs pick now and the apps named, or
      with --off every app. A narrower limit is set at once; a wider one, or
      --off, only after the person at the PC answers Yes in a box. Outside
      the limit everything is refused with out_of_scope.
  deskhawk confirm [on | off]
      Without arguments, tell whether it is on. When it is on, a step that
      would press a control whose name says that it sends, deletes, pays or
      publishes waits for the person's Yes in a box. It goes by the name
      alone and cannot catch everything. On at once; off only after the
      person at the PC answers Yes in a box.
  deskhawk apps [TEXT]
      List the installed programs by the names the person knows them by, each
      with its app name as limit --app takes it, or only those with TEXT in
      one of the two. The step open takes the first name. Under an app limit
      only the programs inside it are listed.
  deskhawk clipboard
      Print the text on the clipboard, one time, after the person at the PC
      answers Yes in a box. The box closes after 30 seconds; that is a No.
  deskhawk demo
      See it work without an agent: opens Windows Calculator, works out 12 * 12
      with real key presses, reads the result, and prints the command for each
      step. It closes nothing. Windows only.
  deskhawk serve [--idle-exit-s N] [--presence on|off|record]
                 [--pace fast|follow|slow] [--shutdown]
      Run the engine host. The other commands start it when it is not running.
      --shutdown ends a running host instead; it does not undo a stop.
      --presence shows the person what agents do, on screen (Windows only):
      on (the default), off, or record, which screen recordings show too.
      With --pace follow or slow a step that has a place on screen waits,
      for a bounded time, until the pointer is there.
  deskhawk skill [--install claude|codex|gemini|copilot|agents [--prefer | --no-prefer]]
                 [--dir PATH] [--force]
      Print the skill file that teaches an agent these commands, or install it:
      for Claude Code, Codex, Gemini CLI or GitHub Copilot CLI, or with agents
      into ~/.agents/skills, the folder several agent programs share.
      --prefer also adds, if you want it, one line to the agent's own
      instructions file (~/.claude/CLAUDE.md, ~/.codex/AGENTS.md,
      ~/.gemini/GEMINI.md or ~/.copilot/copilot-instructions.md) that tells
      it to use the skill for desktop apps; --no-prefer takes it out again.
      The shared folder has no such file, so agents takes neither.
  deskhawk bench [--runs N] [--fixture PATH] [--sizes] [--json]
      Measure calls through the engine host on this PC. Prints numbers only,
      never a title or other text from the screen. With --fixture it starts
      that copy of deskhawk-fixture, presses its Add button N times and
      stops it again. --sizes prints only the sizes, in bytes, of what an
      agent is shown: the skill and one reply.
  deskhawk pilot [options...]
      Start the live pilot, a separate program (deskhawk-pilot) installed next
      to this one. Every option goes to it unchanged and its exit code is
      returned; see deskhawk pilot --help.
  deskhawk --version
  deskhawk --help

SEL is \"focused\" (the default), a window id such as 0x2a0f1c, or part of a
window title; see and find also take \"*\" for every window.

Every command that reads or acts takes:
  --json          print the reply as JSON instead of text (act: --as-json)
  --client NAME   keep this caller's own position in the list of changes
  --changes all|none|SEL
                  list the changes of every window (all, the default), none, or
                  only those of the windows SEL picks and of their apps

Exit codes: 0 done; 1 the operation reported an error, or the condition of
wait was not met in time; 2 bad usage; 3 the engine host cannot be reached, or
refuses to run as administrator or root.

Environment:
  DESKHAWK_CLIENT        Default for --client (otherwise \"cli\").
  DESKHAWK_STATE_DIR     Folder of the stop record, the app limit and confirm.
                          Default: {STATE_DIR}
  DESKHAWK_AUDIT_DIR     Folder of the audit log, or \"off\".
                          Default: the folder \"audit\" inside that default.
  DESKHAWK_PIPE          A bare name that replaces the variable part of the host's
                          pipe or socket name; a host of its own for tests.
  DESKHAWK_NO_AUTOSTART  Set to 1 and no command starts the host by itself.
  DESKHAWK_IDLE_EXIT_S   Default for serve --idle-exit-s (otherwise 600; 0 is never).
  DESKHAWK_PRESENCE      Default for serve --presence (otherwise on). Read once, when
                          a command starts the host.
  DESKHAWK_PACE          Default for serve --pace (otherwise fast). Read then too.
  DESKHAWK_MAC_FULL_TREE On macOS: on, and an Electron app that is read is asked
                          for its full tree of controls (otherwise off). Read then
                          too.
  DESKHAWK_DEBUG         Set it to get method names and timings on stderr.
";

/// What the help adds in a build that has the MCP door.
#[cfg(feature = "mcp")]
const HELP_MCP: &str = "
For an app that speaks MCP and cannot run commands:
  deskhawk mcp
      Serve the Model Context Protocol on stdin and stdout, through the host.
      The app starts it; its tools do what the commands above do, and nothing
      in it resumes after a stop. An agent that can run commands needs only
      the commands and pays less for them. Tool results carry the text only; set DESKHAWK_MCP_STRUCTURED to 1 and
      they also carry structuredContent. bench --sizes also prints the sizes
      of the tool list and of the server instructions.
";
#[cfg(not(feature = "mcp"))]
const HELP_MCP: &str = "";

/// What `deskhawk mcp` says in a build without the MCP door.
#[cfg(not(feature = "mcp"))]
const NO_MCP: &str =
    "this build has no MCP door; agents use the deskhawk commands, see `deskhawk skill`";

/// The name of the product's own folder on macOS and Linux. For Windows see
/// [`windows_dirs`].
const APP_DIR: &str = if cfg!(target_os = "macos") {
    "DeskHawk"
} else {
    "deskhawk"
};

/// The default state folder, as the help text shows it.
const STATE_DIR_SHOWN: &str = if cfg!(windows) {
    "%USERPROFILE%\\.deskhawk"
} else if cfg!(target_os = "macos") {
    "~/Library/Application Support/DeskHawk"
} else {
    "$XDG_STATE_HOME/deskhawk, or ~/.local/state/deskhawk"
};

/// The product's own folder: per user, on this machine. It is the default
/// state folder, and the audit log is in it.
pub(crate) fn app_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return windows_dirs(
            std::env::var_os("USERPROFILE"),
            std::env::var_os("LOCALAPPDATA"),
        )
        .0;
    }
    data_home()
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join(APP_DIR))
}

/// The folder that versions up to 0.1.6 used on Windows, when it is not the
/// one that [`app_dir`] gives. A stop or a limit that is on record there still
/// holds; nothing new is written there.
pub(crate) fn old_app_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    windows_dirs(
        std::env::var_os("USERPROFILE"),
        std::env::var_os("LOCALAPPDATA"),
    )
    .1
}

/// The product's folder on Windows, and the one before it.
///
/// It is in the profile folder and not in `%LOCALAPPDATA%`, because a program
/// that was started from a packaged app, such as the Claude desktop app, gets
/// a view of its own of `%LOCALAPPDATA%`: a new file that it makes there is
/// private to the app, and a terminal does not see it. So a stop recorded by
/// an engine host inside the app did not reach one outside it. A new file in
/// the profile folder is seen by all. Measured on Windows 11 on 2026-12-24.
///
/// Without a profile folder the old folder stays the only one.
fn windows_dirs(
    profile: Option<OsString>,
    local: Option<OsString>,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let folder = |base: Option<OsString>, name: &str| {
        base.filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join(name))
    };
    let old = folder(local, "DeskHawk");
    match folder(profile, ".deskhawk") {
        Some(new) => (Some(new), old),
        None => (old, None),
    }
}

/// The folder that holds the product's own folder on macOS and Linux.
fn data_home() -> Option<OsString> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| {
            h.join("Library")
                .join("Application Support")
                .into_os_string()
        });
    }
    std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| home.map(|h| h.join(".local").join("state").into_os_string()))
}

/// The engine's state folder, as the engine host resolves it:
/// `DESKHAWK_STATE_DIR` when set, otherwise the product's own folder. `None`
/// when neither can be worked out.
pub fn state_dir() -> Option<PathBuf> {
    state::dir(false)
}

/// Read a record of the voice pilot in the state folder the way DeskHawk reads
/// its own: only a regular file, and not more than 64 KiB. `meaning` is what
/// follows when something else is there; it is said once on stderr.
#[doc(hidden)]
pub fn read_kept(path: &Path, meaning: &str) -> std::io::Result<String> {
    record::read_record(path, meaning)
}

/// Write a record of the voice pilot into the folder `dir` the way DeskHawk
/// writes its own: for the user alone, and never half of it.
#[doc(hidden)]
pub fn write_kept(dir: &Path, name: &str, text: &str) -> std::io::Result<()> {
    private::make_dir(dir)?;
    private::write_file(&dir.join(name), text.as_bytes())
}

/// True when this build can run the real engine.
pub(crate) const ENGINE_BUILT: bool = cfg!(all(
    feature = "engine",
    any(windows, target_os = "macos", target_os = "linux")
));

pub(crate) const NO_ENGINE: &str = "this build has no desktop engine: it was built without the engine feature, or for a system that has none. \
     Only the fake desktop works here, for example: deskhawk --fake status";

/// How a command ended when it did not succeed.
#[derive(Debug)]
pub(crate) enum Fail {
    /// The command line is wrong: exit code 2.
    Usage(String),
    /// The command ran and failed: exit code 1.
    Runtime(String),
    /// The engine host cannot be reached: exit code 3.
    Unreachable(String),
}

pub(crate) fn usage(text: impl Into<String>) -> Fail {
    Fail::Usage(text.into())
}

/// What a failed command would print.
pub(crate) fn fail_text(fail: &Fail) -> String {
    match fail {
        Fail::Usage(text) | Fail::Runtime(text) | Fail::Unreachable(text) => text.clone(),
    }
}

/// Run the command line of this process and exit with its code.
pub fn main() {
    let code = match run(std::env::args_os().skip(1).collect()) {
        Ok(code) => code,
        Err(Fail::Usage(text)) => {
            warn(&format!("{text}\nTry: deskhawk --help"));
            2
        }
        Err(Fail::Runtime(text)) => {
            warn(&text);
            1
        }
        Err(Fail::Unreachable(text)) => {
            warn(&text);
            3
        }
    };
    std::process::exit(code);
}

/// One diagnostic line on stderr. A closed stderr is not an error: `eprintln!`
/// would panic there.
pub(crate) fn warn(text: &str) {
    let _ = writeln!(std::io::stderr().lock(), "deskhawk: {text}");
}

/// Is this a Wayland session, where no program can take the stop key? The
/// Linux backend decides in the same way whether to take the key at all.
pub(crate) fn on_wayland() -> bool {
    #[cfg(all(feature = "engine", target_os = "linux"))]
    {
        use deskhawk_linux::session::{detect_session, SessionKind};

        let var = |name: &str| std::env::var(name).ok();
        let kind = detect_session(
            var("XDG_SESSION_TYPE").as_deref(),
            var("WAYLAND_DISPLAY").as_deref(),
            var("DISPLAY").as_deref(),
        );
        kind == SessionKind::Wayland
    }
    #[cfg(not(all(feature = "engine", target_os = "linux")))]
    false
}

/// Write to stdout in one piece. A reader that has gone away is not an error.
pub(crate) fn print(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

/// The name a caller may give itself: 1 to 64 letters, digits, dots, dashes
/// or underscores.
pub(crate) fn is_client_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The options every command shares.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Common {
    /// The hidden `--fake`: the fake desktop.
    pub fake: bool,
    /// Print structured content instead of text.
    pub json: bool,
    /// `--client NAME`.
    pub client: Option<String>,
    /// `--changes all|none|SEL`, as given.
    pub changes: Option<String>,
    pub help: bool,
}

impl Common {
    /// Take one of the shared options. Returns false when `name` is not one.
    pub fn take(&mut self, name: &str, value: Option<&str>) -> bool {
        match (name, value) {
            ("--fake", None) => self.fake = true,
            ("--json" | "--as-json", None) => self.json = true,
            ("--help" | "-h", None) => self.help = true,
            ("--client", Some(v)) => self.client = Some(v.to_string()),
            _ => return false,
        }
        true
    }

    /// Take `--changes VALUE`. The same value twice is one value; two
    /// different values are a mistake.
    pub fn take_changes(&mut self, value: &str) -> Result<(), Fail> {
        tools::ChangeView::parse(value).map_err(|why| usage(format!("--changes: {why}")))?;
        match &self.changes {
            Some(given) if given != value => {
                Err(usage("--changes is given twice with different values"))
            }
            _ => {
                self.changes = Some(value.to_string());
                Ok(())
            }
        }
    }

    /// The name of this caller's cursor in the host.
    pub fn client_name(&self) -> Result<String, Fail> {
        let name = match &self.client {
            Some(name) => name.clone(),
            None => std::env::var("DESKHAWK_CLIENT")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "cli".to_string()),
        };
        if is_client_name(&name) {
            Ok(name)
        } else {
            Err(usage(
                "--client: a name is 1 to 64 letters, digits, dots, dashes or underscores, for example --client claude",
            ))
        }
    }
}

/// The word after the option `name`, as its value. When that word is `--fake`
/// the value was forgotten: taken as the value, the switch would be lost and
/// the command would go to the real desktop.
pub(crate) fn value_after<'a>(name: &str, next: Option<&'a str>) -> Result<&'a str, String> {
    match next {
        None => Err(format!("{name} needs a value")),
        Some("--fake") => Err(format!("{name} needs a value, not the switch --fake")),
        Some(value) => Ok(value),
    }
}

/// Options and positional arguments of one command.
pub(crate) struct Parsed {
    pub options: HashMap<&'static str, String>,
    pub flags: Vec<&'static str>,
    pub positional: Vec<String>,
}

impl Parsed {
    pub fn text(&self, name: &str) -> Option<&str> {
        self.options.get(name).map(String::as_str)
    }

    pub fn number(&self, name: &str, min: u64, max: u64) -> Result<Option<u64>, Fail> {
        match self.text(name) {
            None => Ok(None),
            Some(v) => match v.parse::<u64>() {
                Ok(n) if n >= min => Ok(Some(n.min(max))),
                _ => Err(usage(format!(
                    "{name}: must be a whole number of at least {min}, for example {name} {}",
                    min.max(10)
                ))),
            },
        }
    }
}

/// Split a command's arguments. `valued` options take a value, as
/// `--name value` or `--name=value`; `flags` take none. The shared options
/// go into `common`. After `--` everything is positional.
pub(crate) fn parse(
    command: &str,
    args: &[String],
    valued: &[&'static str],
    flags: &[&'static str],
    positionals: usize,
    common: &mut Common,
) -> Result<Parsed, Fail> {
    let mut p = Parsed {
        options: HashMap::new(),
        flags: Vec::new(),
        positional: Vec::new(),
    };
    let mut it = args.iter();
    let mut literal = false;
    while let Some(arg) = it.next() {
        if literal || !arg.starts_with("--") {
            if arg == "-h" && !literal {
                common.help = true;
                continue;
            }
            p.positional.push(arg.clone());
            continue;
        }
        if arg == "--" {
            literal = true;
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (arg.as_str(), None),
        };
        if let Some(known) = valued.iter().copied().find(|k| *k == name) {
            let value = match inline {
                Some(v) => v.to_string(),
                None => value_after(known, it.next().map(String::as_str))
                    .map_err(usage)?
                    .to_string(),
            };
            if p.options.insert(known, value).is_some() {
                return Err(usage(format!("{known} is given twice")));
            }
        } else if let Some(known) = flags.iter().copied().find(|k| *k == name) {
            if inline.is_some() {
                return Err(usage(format!("{known} takes no value")));
            }
            p.flags.push(known);
        } else if name == "--client" || name == "--changes" {
            let value = match inline {
                Some(v) => v.to_string(),
                None => value_after(name, it.next().map(String::as_str))
                    .map_err(usage)?
                    .to_string(),
            };
            if name == "--changes" {
                common.take_changes(&value)?;
            } else {
                common.take("--client", Some(&value));
            }
        } else if inline.is_some() || !common.take(name, None) {
            return Err(usage(format!(
                "{command}: unknown option {}",
                format::plain(name, 40)
            )));
        }
    }
    if p.positional.len() > positionals {
        return Err(usage(match positionals {
            0 => format!("{command} takes no further arguments"),
            _ => format!("{command}: too many arguments (put a text of several words in quotes)"),
        }));
    }
    Ok(p)
}

/// Set to 1 and MCP tool results also carry `structuredContent`.
#[cfg(feature = "mcp")]
pub(crate) const MCP_STRUCTURED_VAR: &str = "DESKHAWK_MCP_STRUCTURED";

/// Does this MCP session want `structuredContent` next to the text? Off by
/// default: it says the same thing a second time, and the model pays twice.
#[cfg(feature = "mcp")]
pub(crate) fn mcp_structured() -> bool {
    std::env::var(MCP_STRUCTURED_VAR).is_ok_and(|v| v == "1")
}

/// The engine: the fake desktop, or the real one with its guard (the stop
/// key, and the pause while the person uses the mouse or keyboard).
pub(crate) fn start_engine(fake: bool) -> Result<Arc<dyn Desktop>, String> {
    if fake {
        return Ok(Arc::new(fake::FakeDesktop::new()));
    }
    real_engine()
}

/// `on` or `off`: may the engine on macOS switch on the full accessibility
/// tree of an app that it reads? Off unless the person turns it on: it changes
/// something in another app. Read once, when the host starts.
pub(crate) const FULL_TREE_VAR: &str = "DESKHAWK_MAC_FULL_TREE";

/// What the variable asks for, and a warning when that is neither word. Only
/// `on` turns it on.
#[cfg(any(test, all(feature = "engine", target_os = "macos")))]
fn full_tree_wanted(value: Option<&str>) -> (bool, Option<String>) {
    let word = value.unwrap_or_default().trim();
    if word.eq_ignore_ascii_case("on") {
        return (true, None);
    }
    let known = word.is_empty() || word.eq_ignore_ascii_case("off");
    let warning = (!known).then(|| {
        format!(
            "{FULL_TREE_VAR} must be on or off, not {}; it counts as off",
            format::plain(word, 40)
        )
    });
    (false, warning)
}

/// How the engine starts on macOS.
#[cfg(all(feature = "engine", target_os = "macos"))]
fn mac_config() -> deskhawk_mac::MacConfig {
    let value = std::env::var_os(FULL_TREE_VAR);
    let value = value.as_ref().map(|value| value.to_string_lossy());
    let (config, warning) = mac_config_for(value.as_deref());
    if let Some(warning) = warning {
        warn(&warning);
    }
    config
}

/// The macOS engine's settings for this value of the variable, and what to
/// warn about.
#[cfg(all(feature = "engine", target_os = "macos"))]
fn mac_config_for(value: Option<&str>) -> (deskhawk_mac::MacConfig, Option<String>) {
    let (full_tree, warning) = full_tree_wanted(value);
    let config = deskhawk_mac::MacConfig {
        full_tree,
        ..deskhawk_mac::MacConfig::default()
    };
    (config, warning)
}

#[cfg(all(test, feature = "engine", target_os = "macos"))]
#[test]
fn the_word_on_reaches_the_macos_engine() {
    assert!(mac_config_for(Some("on")).0.full_tree);
    assert!(!mac_config_for(Some("off")).0.full_tree);
    assert!(!mac_config_for(None).0.full_tree);
}

/// The engine of the system this was built for.
#[cfg(all(
    feature = "engine",
    any(windows, target_os = "macos", target_os = "linux")
))]
fn real_engine() -> Result<Arc<dyn Desktop>, String> {
    #[cfg(windows)]
    let started = deskhawk_win::WinDesktop::start(deskhawk_win::WinConfig::default())
        .map(|engine| -> Arc<dyn Desktop> { engine });
    #[cfg(target_os = "macos")]
    let started =
        deskhawk_mac::MacDesktop::start(mac_config()).map(|engine| -> Arc<dyn Desktop> { engine });
    #[cfg(target_os = "linux")]
    let started = deskhawk_linux::start(deskhawk_linux::LinuxConfig::default());
    started.map_err(|e| {
        format!(
            "cannot start the engine: {}: {}",
            format::code_word(e.code),
            e.message
        )
    })
}

#[cfg(not(all(
    feature = "engine",
    any(windows, target_os = "macos", target_os = "linux")
)))]
fn real_engine() -> Result<Arc<dyn Desktop>, String> {
    Err(NO_ENGINE.to_string())
}

fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// `deskhawk skill`: print the skill file, or write it where an agent
/// looks for skills.
fn skill_command(rest: &[String], common: &mut Common) -> Result<i32, Fail> {
    let p = parse(
        "skill",
        rest,
        &["--install", "--dir"],
        &["--force", "--prefer", "--no-prefer"],
        0,
        common,
    )?;
    if common.help {
        return help();
    }
    let Some(request) = skill_request(&p)? else {
        print(skill::TEXT);
        return Ok(0);
    };
    // Every mistake in the command line is caught above, before the home
    // folder is looked up.
    let mut out = String::new();
    // The folder a program's own variable names, such as CODEX_HOME.
    let own_home = request
        .place
        .home_variable()
        .and_then(std::env::var_os)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let done = skill_install(
        &request,
        home_dir().as_deref(),
        own_home.as_deref(),
        &mut out,
    );
    print(&out);
    done.map(|()| 0)
}

/// What `deskhawk skill` was asked to write.
#[derive(Debug, PartialEq, Eq)]
struct SkillRequest {
    place: skill::Place,
    force: bool,
    /// `Some(true)` for `--prefer`, `Some(false)` for `--no-prefer`.
    prefer: Option<bool>,
}

/// Check the options of `deskhawk skill`. `None`: print the skill.
fn skill_request(p: &Parsed) -> Result<Option<SkillRequest>, Fail> {
    let prefer = match (
        p.flags.contains(&"--prefer"),
        p.flags.contains(&"--no-prefer"),
    ) {
        (true, true) => {
            return Err(usage(
                "skill takes one of --prefer and --no-prefer, not both",
            ))
        }
        (true, false) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    };
    let place = match (p.text("--install"), p.text("--dir")) {
        (Some(_), Some(_)) => {
            return Err(usage("skill takes one of --install and --dir, not both"))
        }
        (Some(word), None) => {
            let Some(place) = skill::Place::from_word(word) else {
                return Err(usage(format!(
                    "--install: must be {}",
                    skill::INSTALL_WORDS
                )));
            };
            // Refused here, before anything is written: the shared folder
            // has no instructions file of its own.
            if let (skill::Place::Agents, Some(on)) = (&place, prefer) {
                let option = if on { "--prefer" } else { "--no-prefer" };
                return Err(usage(format!(
                    "{option} goes with --install {}, not with --install agents",
                    skill::PREFER_WORDS
                )));
            }
            place
        }
        (None, dir) => {
            if let Some(on) = prefer {
                let option = if on { "--prefer" } else { "--no-prefer" };
                return Err(usage(format!(
                    "{option} goes with --install {}, not alone or with --dir",
                    skill::PREFER_WORDS
                )));
            }
            match dir {
                Some(dir) => skill::Place::Dir(PathBuf::from(dir)),
                None => return Ok(None),
            }
        }
    };
    Ok(Some(SkillRequest {
        place,
        force: p.flags.contains(&"--force"),
        prefer,
    }))
}

/// Install the skill for `request`, with `home` as the home folder and
/// `own_home` as the folder the program's own variable names (such as
/// `CODEX_HOME`), and add or remove the prefer line. What to print goes
/// into `out`, also when a later step fails.
fn skill_install(
    request: &SkillRequest,
    home: Option<&Path>,
    own_home: Option<&Path>,
    out: &mut String,
) -> Result<(), Fail> {
    let path = skill::destination(&request.place, home, own_home).map_err(Fail::Runtime)?;
    let done = skill::install(&path, request.force).map_err(Fail::Runtime)?;
    out.push_str(&format!(
        "{} {}\n",
        match done {
            skill::Installed::Written => "wrote",
            skill::Installed::Unchanged => "already up to date:",
            skill::Installed::Replaced => "replaced",
        },
        path.display()
    ));
    let Some(on) = request.prefer else {
        return Ok(());
    };
    let file = skill::prefer_file(&request.place, home, own_home).map_err(Fail::Runtime)?;
    let shown = file.display();
    let agent = request.place.word().unwrap_or("claude");
    out.push_str(&match skill::set_prefer(&file, on).map_err(Fail::Runtime)? {
        skill::Preferred::Added => format!(
            "added to {shown}:\n  {}\nTo take it out: deskhawk skill --install {agent} --no-prefer\n",
            skill::PREFER_LINE
        ),
        skill::Preferred::AlreadyThere => {
            format!("the deskhawk line is already in {shown}; nothing changed\n")
        }
        skill::Preferred::Removed => format!("removed the deskhawk line from {shown}\n"),
        skill::Preferred::NotThere => format!("no deskhawk line in {shown}; nothing changed\n"),
    });
    if on && request.place == skill::Place::Codex {
        if let Some(other) = skill::codex_override(&file) {
            out.push_str(&format!(
                "note: Codex reads {} in place of that file while it is there\n",
                other.display()
            ));
        }
    }
    Ok(())
}

pub(crate) fn help() -> Result<i32, Fail> {
    print(&format!(
        "deskhawk {}: {}{HELP_MCP}",
        env!("CARGO_PKG_VERSION"),
        HELP.replace("{STATE_DIR}", STATE_DIR_SHOWN)
    ));
    Ok(0)
}

fn run(args: Vec<OsString>) -> Result<i32, Fail> {
    let mut words = Vec::with_capacity(args.len());
    for arg in args {
        words.push(
            arg.into_string()
                .map_err(|_| usage("an argument is not valid Unicode text"))?,
        );
    }
    // Options before the command.
    let mut common = Common::default();
    let mut at = 0;
    while let Some(word) = words.get(at) {
        if word == "--version" || word == "-V" {
            print(&format!("deskhawk {}\n", env!("CARGO_PKG_VERSION")));
            return Ok(0);
        }
        if word == "--client" {
            let value = value_after(word, words.get(at + 1).map(String::as_str)).map_err(usage)?;
            common.client = Some(value.to_string());
            at += 2;
        } else if let Some(value) = word.strip_prefix("--client=") {
            common.client = Some(value.to_string());
            at += 1;
        } else if word == "--changes" {
            let value = value_after(word, words.get(at + 1).map(String::as_str)).map_err(usage)?;
            common.take_changes(value)?;
            at += 2;
        } else if let Some(value) = word.strip_prefix("--changes=") {
            common.take_changes(value)?;
            at += 1;
        } else if common.take(word, None) {
            at += 1;
        } else {
            break;
        }
    }
    if common.help {
        return help();
    }
    let Some(command) = words.get(at).cloned() else {
        return Err(usage("no command given"));
    };
    let rest = &words[at + 1..];
    match command.as_str() {
        #[cfg(feature = "mcp")]
        "mcp" => {
            parse("mcp", rest, &[], &[], 0, &mut common)?;
            if common.help {
                return help();
            }
            if common.fake {
                // In-process: the fake desktop needs no host, and the
                // protocol tests keep their meaning.
                let epoch = std::time::Instant::now();
                let desktop = start_engine(true).map_err(Fail::Runtime)?;
                let audit = crate::audit::Audit::from_env(true);
                // The app limit holds here too, read from the same folder.
                let store = Arc::new(limit::LimitStore::new(state::dir(true), None));
                let limited = Arc::new(limit::Limited::new(desktop, store, false));
                let session = tools::Session::new(limited.clone(), audit, epoch)
                    .with_limit(limited)
                    .with_state_dir(state::dir(true));
                return Ok(server::run(session, mcp_structured()));
            }
            hosted(&command, rest, common)
        }
        // One line, whatever follows the word: there is nothing to explain
        // about a door this build does not have.
        #[cfg(not(feature = "mcp"))]
        "mcp" => {
            let _ = writeln!(std::io::stderr().lock(), "{NO_MCP}");
            Ok(2)
        }
        "skill" => skill_command(rest, &mut common),
        "see" | "windows" | "find" | "act" | "wait" | "look" | "status" | "stop" | "resume"
        | "limit" | "confirm" | "serve" | "bench" | "pilot" | "apps" | "clipboard" | "displays"
        | "demo" => hosted(&command, rest, common),
        other => Err(usage(format!(
            "unknown command: {}",
            format::plain(other, 40)
        ))),
    }
}

/// The commands that need the engine host or its pipe.
#[cfg(any(windows, unix))]
fn hosted(command: &str, rest: &[String], common: Common) -> Result<i32, Fail> {
    cli::run(command, rest, common)
}

#[cfg(not(any(windows, unix)))]
fn hosted(_command: &str, _rest: &[String], common: Common) -> Result<i32, Fail> {
    if common.help {
        return help();
    }
    Err(usage(NO_ENGINE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_full_tree_is_off_unless_the_variable_says_on() {
        for off in [None, Some(""), Some(" "), Some("off"), Some(" Off ")] {
            assert_eq!(full_tree_wanted(off), (false, None), "{off:?}");
        }
        assert_eq!(full_tree_wanted(Some("on")), (true, None));
        assert_eq!(full_tree_wanted(Some(" ON ")), (true, None));
        for unknown in ["1", "true", "no", "yes", "onn"] {
            let (on, warning) = full_tree_wanted(Some(unknown));
            assert!(!on, "{unknown}");
            assert!(warning.unwrap().contains(unknown), "{unknown}");
        }
    }

    fn parsed(args: &[&str]) -> Result<(Parsed, Common), String> {
        let mut common = Common::default();
        parse(
            "see",
            &words(args),
            &["--window", "--max"],
            &["--offscreen"],
            1,
            &mut common,
        )
        .map(|p| (p, common))
        .map_err(|f| match f {
            Fail::Usage(t) | Fail::Runtime(t) | Fail::Unreachable(t) => t,
        })
    }

    #[test]
    fn on_windows_the_folder_is_in_the_profile_and_the_old_one_is_known() {
        let os = |s: &str| Some(OsString::from(s));
        let new = PathBuf::from("C:/me").join(".deskhawk");
        let old = PathBuf::from("C:/me/local").join("DeskHawk");
        assert_eq!(
            windows_dirs(os("C:/me"), os("C:/me/local")),
            (Some(new.clone()), Some(old.clone()))
        );
        assert_eq!(windows_dirs(os("C:/me"), None), (Some(new), None));
        // Without a profile the old folder is the one in use, so it is not
        // also the one before it.
        for none in [None, os("")] {
            assert_eq!(
                windows_dirs(none.clone(), os("C:/me/local")),
                (Some(old.clone()), None)
            );
            assert_eq!(windows_dirs(none.clone(), none), (None, None));
        }
    }

    /// Only the names are looked at; nothing in the folders is.
    #[test]
    fn the_help_names_the_folder_that_is_used() {
        let shown = STATE_DIR_SHOWN.rsplit(['/', '\\']).next().unwrap();
        let used = app_dir().unwrap();
        assert_eq!(used.file_name().unwrap(), shown);
        if cfg!(windows) {
            let old = old_app_dir().unwrap();
            assert_eq!(old.file_name().unwrap(), "DeskHawk");
            assert_ne!(old, used);
        } else {
            assert_eq!(old_app_dir(), None);
        }
    }

    #[test]
    fn options_values_flags_and_positionals() {
        let (p, common) =
            parsed(&["--window", "Save As", "--max=40", "text", "--offscreen"]).unwrap();
        assert_eq!(p.text("--window"), Some("Save As"));
        assert_eq!(p.number("--max", 1, 100).ok().flatten(), Some(40));
        assert_eq!(p.flags, ["--offscreen"]);
        assert_eq!(p.positional, words(&["text"]));
        assert_eq!(common, Common::default());
        // After `--` nothing is an option.
        let (p, _) = parsed(&["--", "--window"]).unwrap();
        assert_eq!(p.positional, words(&["--window"]));
        assert!(p.options.is_empty());
        // A value may look like an option.
        assert_eq!(
            parsed(&["--window", "--max"]).unwrap().0.text("--window"),
            Some("--max")
        );
    }

    #[test]
    fn the_shared_options_are_taken_anywhere() {
        let (p, common) =
            parsed(&["--json", "--window", "x", "--client", "claude", "--fake"]).unwrap();
        assert_eq!(p.text("--window"), Some("x"));
        assert_eq!(
            common,
            Common {
                fake: true,
                json: true,
                client: Some("claude".into()),
                changes: None,
                help: false
            }
        );
        assert_eq!(common.client_name().ok().as_deref(), Some("claude"));
        let (_, common) = parsed(&["--client=a.b-c_1", "--help"]).unwrap();
        assert_eq!(common.client.as_deref(), Some("a.b-c_1"));
        assert!(common.help);
        assert!(parsed(&["-h"]).unwrap().1.help);
        assert_eq!(
            parsed(&["--client"]).err().unwrap(),
            "--client needs a value"
        );
        for bad in ["two words", "a/b", &"x".repeat(65)] {
            let common = Common {
                client: Some(bad.to_string()),
                ..Common::default()
            };
            assert!(matches!(common.client_name(), Err(Fail::Usage(_))), "{bad}");
        }
    }

    #[test]
    fn the_changes_option_is_shared_and_checked() {
        let (p, common) = parsed(&["--changes", "Save As", "--window", "x"]).unwrap();
        assert_eq!(p.text("--window"), Some("x"));
        assert_eq!(common.changes.as_deref(), Some("Save As"));
        let (_, common) = parsed(&["--changes=off", "--json", "--changes", "off"]).unwrap();
        assert_eq!(common.changes.as_deref(), Some("off"));
        assert!(common.json);
        assert_eq!(
            parsed(&["--changes"]).err().unwrap(),
            "--changes needs a value"
        );
        assert_eq!(
            parsed(&["--changes", "off", "--changes=all"])
                .err()
                .unwrap(),
            "--changes is given twice with different values"
        );
        for bad in ["", "*"] {
            assert!(
                parsed(&["--changes", bad])
                    .err()
                    .unwrap()
                    .starts_with("--changes: must be all, none"),
                "{bad:?}"
            );
        }
        // Before the command word, too.
        for args in [
            &["--changes"][..],
            &["--changes", "*", "see"],
            &["--changes", "a", "--changes=b", "see"],
            &["--changes=off", "--fake"],
        ] {
            let os: Vec<OsString> = args.iter().map(OsString::from).collect();
            assert!(matches!(run(os), Err(Fail::Usage(_))), "{args:?}");
        }
        let os: Vec<OsString> = ["--changes", "off"].iter().map(OsString::from).collect();
        assert!(matches!(run(os), Err(Fail::Usage(t)) if t == "no command given"));
    }

    #[test]
    fn mistakes_on_the_command_line() {
        assert_eq!(
            parsed(&["--window"]).err().unwrap(),
            "--window needs a value"
        );
        assert_eq!(
            parsed(&["--window", "a", "--window", "b"]).err().unwrap(),
            "--window is given twice"
        );
        assert_eq!(
            parsed(&["--offscreen=yes"]).err().unwrap(),
            "--offscreen takes no value"
        );
        assert_eq!(
            parsed(&["--colour"]).err().unwrap(),
            "see: unknown option --colour"
        );
        assert!(parsed(&["one", "two"])
            .err()
            .unwrap()
            .contains("too many arguments"));
        let (p, _) = parsed(&["--max", "lots"]).unwrap();
        assert!(
            matches!(p.number("--max", 1, 100), Err(Fail::Usage(t)) if t.contains("--max: must be a whole number"))
        );
        let (p, _) = parsed(&["--max", "0"]).unwrap();
        assert!(p.number("--max", 1, 100).is_err());
        let (p, _) = parsed(&["--max", "5000"]).unwrap();
        assert_eq!(p.number("--max", 1, 100).ok().flatten(), Some(100));
    }

    #[test]
    fn unknown_commands_and_missing_commands_are_usage_errors() {
        for args in [
            &[][..],
            &["fly"],
            &["--fake"],
            &["--client"],
            &["--fake", "see", "a", "b"],
        ] {
            let os: Vec<OsString> = args.iter().map(OsString::from).collect();
            assert!(matches!(run(os), Err(Fail::Usage(_))), "{args:?}");
        }
        #[cfg(feature = "mcp")]
        assert!(matches!(
            run(vec!["--fake".into(), "mcp".into(), "extra".into()]),
            Err(Fail::Usage(_))
        ));
    }

    /// The help begins with the sentence of the README, in lines that fit a
    /// terminal of 80 columns, the program's name and version included.
    #[test]
    fn the_help_begins_with_what_the_readme_says() {
        let (about, _) = HELP.split_once("\n\n").unwrap();
        assert_eq!(
            about.replace('\n', " "),
            "Open-source computer use for AI agents: your agent reads a Windows app as text, with no screenshot sent by default, then clicks, types and gets back what changed."
        );
        let shown = format!("deskhawk {}: {about}", env!("CARGO_PKG_VERSION"));
        assert!(shown.lines().all(|line| line.len() <= 80), "{shown}");
    }

    /// The program people get says nothing of MCP; the build with that door
    /// adds its own paragraph at the end.
    #[test]
    fn the_help_mentions_mcp_only_in_a_build_that_has_it() {
        let lower = HELP.to_lowercase();
        assert!(!lower.contains("mcp") && !lower.contains("model context"));
        assert!(!HELP.contains("--fake"));
        assert_eq!(HELP_MCP.contains("deskhawk mcp"), cfg!(feature = "mcp"));
        assert_eq!(HELP_MCP.is_empty(), !cfg!(feature = "mcp"));
        assert!(!NO_ENGINE.to_lowercase().contains("mcp"));
    }

    fn skill_words(args: &[&str]) -> Result<Option<SkillRequest>, String> {
        let mut common = Common::default();
        parse(
            "skill",
            &words(args),
            &["--install", "--dir"],
            &["--force", "--prefer", "--no-prefer"],
            0,
            &mut common,
        )
        .and_then(|p| skill_request(&p))
        .map_err(|f| match f {
            Fail::Usage(t) => t,
            other => panic!("not a usage error: {other:?}"),
        })
    }

    #[test]
    fn prefer_goes_only_with_an_install_that_has_an_instructions_file() {
        assert_eq!(skill_words(&[]), Ok(None));
        assert_eq!(
            skill_words(&["--install", "codex", "--prefer"]),
            Ok(Some(SkillRequest {
                place: skill::Place::Codex,
                force: false,
                prefer: Some(true),
            }))
        );
        assert_eq!(
            skill_words(&["--no-prefer", "--install=claude", "--force"]),
            Ok(Some(SkillRequest {
                place: skill::Place::Claude,
                force: true,
                prefer: Some(false),
            }))
        );
        assert_eq!(
            skill_words(&["--dir", "x"]),
            Ok(Some(SkillRequest {
                place: skill::Place::Dir("x".into()),
                force: false,
                prefer: None,
            }))
        );
        for (args, says) in [
            (&["--prefer"][..], "--prefer goes with --install claude, codex, gemini or copilot, not alone or with --dir"),
            (&["--no-prefer"], "--no-prefer goes with --install claude, codex, gemini or copilot, not alone or with --dir"),
            (&["--dir", "x", "--prefer"], "--prefer goes with --install claude, codex, gemini or copilot, not alone or with --dir"),
            (&["--dir", "x", "--no-prefer"], "--no-prefer goes with --install claude, codex, gemini or copilot, not alone or with --dir"),
            (&["--install", "agents", "--prefer"], "--prefer goes with --install claude, codex, gemini or copilot, not with --install agents"),
            (&["--install", "agents", "--no-prefer"], "--no-prefer goes with --install claude, codex, gemini or copilot, not with --install agents"),
            (&["--install", "claude", "--prefer", "--no-prefer"], "skill takes one of --prefer and --no-prefer, not both"),
            (&["--install", "emacs", "--prefer"], "--install: must be claude, codex, gemini, copilot or agents"),
            (&["--install", "Gemini"], "--install: must be claude, codex, gemini, copilot or agents"),
            (&["--install", "claude", "--dir", "x", "--prefer"], "skill takes one of --install and --dir, not both"),
        ] {
            assert_eq!(skill_words(args), Err(says.to_string()), "{args:?}");
        }
    }

    #[test]
    fn install_takes_gemini_copilot_and_agents() {
        for word in ["gemini", "copilot", "agents"] {
            assert!(
                matches!(skill_words(&["--install", word]), Ok(Some(_))),
                "--install {word}"
            );
        }
        assert_eq!(
            skill_words(&["--install", "gemini", "--prefer"]),
            Ok(Some(SkillRequest {
                place: skill::Place::Gemini,
                force: false,
                prefer: Some(true),
            }))
        );
        assert_eq!(
            skill_words(&["--install=copilot", "--no-prefer", "--force"]),
            Ok(Some(SkillRequest {
                place: skill::Place::Copilot,
                force: true,
                prefer: Some(false),
            }))
        );
        assert_eq!(
            skill_words(&["--install", "agents"]),
            Ok(Some(SkillRequest {
                place: skill::Place::Agents,
                force: false,
                prefer: None,
            }))
        );
    }

    /// The whole command for the places added after Claude Code and Codex,
    /// against a home folder of this test: each writes only its own two
    /// files, and never over a person's own text without --force.
    #[test]
    fn gemini_copilot_and_agents_write_only_where_each_program_reads() {
        let home = scratch_home("more-places");
        let run = |place: skill::Place, prefer: Option<bool>, force: bool, own: Option<&Path>| {
            let mut out = String::new();
            let request = SkillRequest {
                place,
                force,
                prefer,
            };
            let done = skill_install(&request, Some(&home), own, &mut out);
            (done.map_err(|f| fail_text(&f)), out)
        };
        fn files_under(dir: &Path, base: &Path, found: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    files_under(&path, base, found);
                } else {
                    let rel = path.strip_prefix(base).unwrap();
                    found.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let all_files = |base: &Path| {
            let mut found = Vec::new();
            files_under(base, base, &mut found);
            found.sort();
            found
        };
        let line = skill::PREFER_LINE;

        // Gemini CLI: its skills folder and its GEMINI.md, nothing else.
        let gemini_md = home.join(".gemini").join("GEMINI.md");
        std::fs::create_dir_all(gemini_md.parent().unwrap()).unwrap();
        std::fs::write(&gemini_md, "My own notes.\n").unwrap();
        let (done, out) = run(skill::Place::Gemini, Some(true), false, None);
        assert_eq!(done, Ok(()));
        assert!(
            out.ends_with(&format!(
            "added to {}:\n  {line}\nTo take it out: deskhawk skill --install gemini --no-prefer\n",
            gemini_md.display()
        )),
            "{out}"
        );
        assert_eq!(
            all_files(&home),
            [".gemini/GEMINI.md", ".gemini/skills/deskhawk/SKILL.md"]
        );
        // The person's own text is kept, and comes back byte for byte.
        let with_line = std::fs::read_to_string(&gemini_md).unwrap();
        assert!(with_line.starts_with("My own notes.\n") && with_line.contains(line));
        assert_eq!(
            run(skill::Place::Gemini, Some(false), false, None).0,
            Ok(())
        );
        assert_eq!(
            std::fs::read_to_string(&gemini_md).unwrap(),
            "My own notes.\n"
        );

        // Copilot CLI: its skills folder and its copilot-instructions.md.
        let (done, out) = run(skill::Place::Copilot, Some(true), false, None);
        assert_eq!(done, Ok(()));
        let copilot_md = home.join(".copilot").join("copilot-instructions.md");
        assert!(out.ends_with(&format!(
            "added to {}:\n  {line}\nTo take it out: deskhawk skill --install copilot --no-prefer\n",
            copilot_md.display()
        )), "{out}");
        assert_eq!(
            all_files(&home),
            [
                ".copilot/copilot-instructions.md",
                ".copilot/skills/deskhawk/SKILL.md",
                ".gemini/GEMINI.md",
                ".gemini/skills/deskhawk/SKILL.md",
            ]
        );

        // The shared folder: one file, and no instructions file is touched.
        let (done, out) = run(skill::Place::Agents, None, false, None);
        let shared = home
            .join(".agents")
            .join("skills")
            .join("deskhawk")
            .join("SKILL.md");
        assert_eq!(
            (done, out),
            (Ok(()), format!("wrote {}\n", shared.display()))
        );
        assert_eq!(all_files(&home).len(), 5);
        assert!(!home.join(".codex").exists());

        // A person's own file in any of the three places is never replaced
        // without --force, and then nothing else is done either.
        for (place, file) in [
            (
                skill::Place::Gemini,
                home.join(".gemini")
                    .join("skills")
                    .join("deskhawk")
                    .join("SKILL.md"),
            ),
            (
                skill::Place::Copilot,
                home.join(".copilot")
                    .join("skills")
                    .join("deskhawk")
                    .join("SKILL.md"),
            ),
            (skill::Place::Agents, shared.clone()),
        ] {
            std::fs::write(&file, "the person's own skill").unwrap();
            let before = all_files(&home);
            let prefer = (place != skill::Place::Agents).then_some(true);
            let (done, out) = run(place.clone(), prefer, false, None);
            assert!(
                done.unwrap_err().contains("exists and is different"),
                "{place:?}"
            );
            assert_eq!(out, "", "{place:?}");
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                "the person's own skill"
            );
            assert_eq!(all_files(&home), before, "{place:?}");
            let (done, out) = run(place.clone(), None, true, None);
            assert_eq!(
                (done, out),
                (Ok(()), format!("replaced {}\n", file.display()))
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), skill::TEXT);
        }

        // Each program's own variable moves its files, and then nothing new
        // is written under the home folder.
        let before = all_files(&home);
        let moved = scratch_home("more-places-moved");
        assert_eq!(
            run(skill::Place::Gemini, Some(true), false, Some(&moved)).0,
            Ok(())
        );
        assert_eq!(
            all_files(&moved),
            [".gemini/GEMINI.md", ".gemini/skills/deskhawk/SKILL.md"]
        );
        let _ = std::fs::remove_dir_all(&moved);
        assert_eq!(
            run(skill::Place::Copilot, Some(true), false, Some(&moved)).0,
            Ok(())
        );
        assert_eq!(
            all_files(&moved),
            ["copilot-instructions.md", "skills/deskhawk/SKILL.md"]
        );
        assert_eq!(all_files(&home), before);
        let _ = std::fs::remove_dir_all(&moved);
        let _ = std::fs::remove_dir_all(&home);
    }

    fn scratch_home(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("tmp")
            .join(format!("deskhawk-unit-home-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The whole command, against a home folder of this test.
    #[test]
    fn install_with_prefer_and_no_prefer_says_what_it_did() {
        let home = scratch_home("prefer");
        let run = |place: skill::Place, prefer: Option<bool>| {
            let mut out = String::new();
            let request = SkillRequest {
                place,
                force: false,
                prefer,
            };
            let done = skill_install(&request, Some(&home), None, &mut out);
            (done.map_err(|f| fail_text(&f)), out)
        };
        let skill_file = home
            .join(".claude")
            .join("skills")
            .join("deskhawk")
            .join("SKILL.md");
        let claude_md = home.join(".claude").join("CLAUDE.md");
        let line = skill::PREFER_LINE;
        let (s, c) = (skill_file.display(), claude_md.display());

        assert_eq!(
            run(skill::Place::Claude, Some(true)),
            (
                Ok(()),
                format!(
                    "wrote {s}\nadded to {c}:\n  {line}\nTo take it out: deskhawk skill --install claude --no-prefer\n"
                )
            )
        );
        assert_eq!(
            run(skill::Place::Claude, Some(true)),
            (
                Ok(()),
                format!("already up to date: {s}\nthe deskhawk line is already in {c}; nothing changed\n")
            )
        );
        assert_eq!(
            run(skill::Place::Claude, None),
            (Ok(()), format!("already up to date: {s}\n"))
        );
        assert_eq!(
            run(skill::Place::Claude, Some(false)),
            (
                Ok(()),
                format!("already up to date: {s}\nremoved the deskhawk line from {c}\n")
            )
        );
        assert_eq!(
            run(skill::Place::Claude, Some(false)),
            (
                Ok(()),
                format!("already up to date: {s}\nno deskhawk line in {c}; nothing changed\n")
            )
        );
        assert_eq!(std::fs::read(&claude_md).unwrap(), b"");

        // Codex: its own file, and the skill where Codex looks.
        let agents_md = home.join(".codex").join("AGENTS.md");
        let (done, out) = run(skill::Place::Codex, Some(true));
        assert_eq!(done, Ok(()));
        assert!(out.ends_with(&format!(
            "added to {}:\n  {line}\nTo take it out: deskhawk skill --install codex --no-prefer\n",
            agents_md.display()
        )));
        assert!(std::fs::read_to_string(&agents_md).unwrap().contains(line));

        // A skill file that differs and no --force: nothing else is done.
        std::fs::write(&skill_file, "the person's own notes").unwrap();
        let (done, out) = run(skill::Place::Claude, Some(true));
        assert!(done.unwrap_err().contains("exists and is different"));
        assert_eq!(out, "");
        assert_eq!(std::fs::read(&claude_md).unwrap(), b"");

        // The skill is installed, then the instructions file is refused:
        // what was done is still printed.
        std::fs::remove_file(&skill_file).unwrap();
        std::fs::write(&claude_md, b"caf\xe9\n").unwrap();
        let (done, out) = run(skill::Place::Claude, Some(true));
        assert!(done.unwrap_err().contains("not UTF-8"));
        assert_eq!(out, format!("wrote {s}\n"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_help_shows_the_step_paste_and_the_commands_apps_and_clipboard() {
        assert!(HELP.contains("        paste <text> [--into <ref>]\n"));
        assert!(HELP.contains("\n  deskhawk apps [TEXT]\n"));
        assert!(HELP.contains("\n  deskhawk clipboard\n"));
        // The box closes after as long as the help says.
        assert_eq!(clipboard::Waits::default().answer.as_secs(), 30);
        assert!(HELP.contains("The box closes after 30 seconds; that is a No."));
    }

    #[test]
    fn the_help_shows_prefer() {
        assert!(HELP.contains(
            "deskhawk skill [--install claude|codex|gemini|copilot|agents [--prefer | --no-prefer]]\n"
        ));
        // Every word --install takes is in the help, with its file.
        for word in ["claude", "codex", "gemini", "copilot", "agents"] {
            assert!(skill::Place::from_word(word).is_some(), "{word}");
        }
        for file in [
            "~/.claude/CLAUDE.md",
            "~/.codex/AGENTS.md",
            "~/.gemini/GEMINI.md",
            "~/.copilot/copilot-instructions.md",
            "~/.agents/skills",
        ] {
            assert!(HELP.contains(file), "{file}");
        }
        assert!(HELP.contains("--no-prefer takes it out"));
    }
}
