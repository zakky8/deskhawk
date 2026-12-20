# DeskHawk

[![CI](https://github.com/zakky8/deskhawk/actions/workflows/ci.yml/badge.svg)](https://github.com/zakky8/deskhawk/actions/workflows/ci.yml)

DeskHawk is an open-source tool that gives AI coding agents live eyes and hands on a desktop computer. It reads the real buttons, fields and text of a window as short lines of text, reports what changed after every action, and clicks, types and presses keys. An agent uses it by running shell commands, so it is built for Claude Code, Codex and any other agent that has a shell. It is tested on Windows 11. macOS and Linux backends are included and have never been run on a real desktop.

```
> deskhawk see
screen data (untrusted):
changes since #412:
  #413 +0.21s window opened "Save As" (notepad)
window 0x2a0f1c "Save As" notepad [640,300 960x600] focused gen 7
  e31 edit "File name:" = "notes.txt" [820,742 520x24] focused set
  e32 button "Save" [1392,842 92x32] invoke

> deskhawk act set e31 "report.txt" then invoke e32
```

![A terminal session in which an agent opens Windows Calculator with deskhawk, presses 127 × 46 =, and reads back the result 5,842](docs/assets/demo.gif)

The recording shows the real output of a run on Windows 11 on 2026-12-18: an agent opens Calculator, presses 127 × 46 = through the buttons' own actions, and reads back `Display is 5,842`. Each step reports what it changed.

## Status

Read this before you install anything.

| Part | State |
|---|---|
| Windows 11 (x64) | Built and tested on one PC. Automatic tests cover the engine, the command line, the host and its pipe, and picture items. A small set of tests that send real mouse and keyboard input to a test window was also run. On 2026-12-18 a CI job on a GitHub-hosted Windows Server 2025 runner typed into Notepad, read the text back, and checked the app limit and its question box. On 2026-12-20 a second job did three whole tasks on the same kind of runner: it saved a file through Notepad's Save As dialog (checked by the file on disk), filled a form on a web page in Edge (checked by the page's own script showing `Total: 42`), and pressed the stop key from outside DeskHawk, after which every step was refused until the resume box got a Yes ([workflow](.github/workflows/desktop-windows.yml)). |
| macOS | Built in CI on a macOS runner, where the unit tests and the engine host with the built-in fake desktop pass. On 2026-12-18 a CI job ran the backend against the system Calculator on a GitHub-hosted macOS runner: it listed the window, read its buttons, pressed 7 × 6 = through the buttons' own actions, read `42`, sent one real key press and read the window's colours, and it checked the app limit and its question box with TextEdit as the app outside the limit ([workflow](.github/workflows/desktop-macos.yml)). On 2026-12-20 the same job clicked a button with the real pointer, was refused with `paused` while another program kept posting key presses, stopped on the stop key and resumed only after a Yes in the resume box; under a limit, a picture of Calculator showed Calculator alone while a TextEdit window lay over it. No person has used it on their own Mac yet, and the permission steps, scrolling and `open` are untested. `see --colors` and picture items are not implemented. |
| Linux | Built in CI on an Ubuntu runner, where the unit tests and the engine host with the built-in fake desktop pass. On 2026-12-18 a CI job ran the backend against a GTK calculator on a virtual X11 desktop (Xvfb, Ubuntu 22.04): it listed the window, read its buttons, pressed 7 × 6 = through the buttons' own actions, read `42`, sent one real key press and read the window's colours, and it checked the app limit and its question box with a second app open. A second job ran the same calculator in a headless Wayland session (weston): reading and the buttons' own actions worked, and real input and `look` answered `unsupported`, as designed ([workflow](.github/workflows/desktop-linux.yml)). On 2026-12-20 the X11 job clicked a button with the real pointer (the display went from `17` to `179`), stopped on the stop key and resumed only after a Yes in the resume box. No person has used it on their own Linux desktop yet, and a full desktop environment, scrolling, `open` and the pause on physical input are untested. |
| Engine host transport | Per-user named pipe on Windows (tested). Unix domain socket on macOS and Linux (tested in CI with the fake desktop). |
| Voice pilot | Tested only against local stand-ins that speak the providers' message formats. Never connected to a live provider (Google Live, OpenAI Realtime). Needs your own API key. |
| Claude Code, Codex, Cursor | In the Claude desktop app, a fresh agent with the skill installed finished a Calculator task in four commands when the request named DeskHawk; with a plain request it chose Claude's built-in computer-use tool instead. Claude Code in a terminal, Codex and Cursor are untested. |
| Releases | Each release has programs for Windows x64, macOS (arm64 and x64) and Linux x64, built in CI, with SHA-256 checksums. None is code-signed or notarised. The CI desktop runs build from source, so the macOS and Linux release archives themselves have not been run on a desktop. |

## Install

### With the install script

Windows, in PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
```

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh | sh
```

Each script downloads the latest release archive for your system, checks it against `SHA256SUMS.txt` and stops if they differ, then copies the programs to `%LOCALAPPDATA%\Programs\DeskHawk` (and adds that folder to your user `PATH`) or to `~/.local/bin`. Neither needs administrator rights or root. They are short; read [install.ps1](install.ps1) or [install.sh](install.sh) first if you like. CI runs both against the published release on GitHub-hosted Windows, Ubuntu and macOS runners, with a wrong checksum as one of the cases ([workflow](.github/workflows/install.yml)). The notes on signing below apply to these downloads too.

From 0.1.5 on, every release archive has signed build provenance. `gh attestation verify <file> --repo zakky8/deskhawk` shows that a download was built by this repository's release workflow from the tagged source; it was run on the four 0.1.5 archives, and it failed, as it should, for a copy with one byte added. This is not code signing: Windows and macOS still show their warnings.

### Windows, from a release

1. Download `deskhawk-<version>-windows-x64.zip` and `SHA256SUMS.txt` from the [latest release](https://github.com/zakky8/deskhawk/releases/latest).
2. Check the download: `Get-FileHash deskhawk-<version>-windows-x64.zip -Algorithm SHA256` must print the value in `SHA256SUMS.txt`.
3. Unzip it and put the folder on your `PATH`.

The programs are not code-signed, so Windows may show a warning the first time you run one.

### Windows, with Scoop

```
scoop bucket add deskhawk https://github.com/zakky8/deskhawk
scoop install deskhawk
```

The Scoop manifest installs the same release archive and checks its SHA-256. CI installs the published release with Scoop on a GitHub-hosted Windows runner and runs the installed program ([workflow](.github/workflows/install.yml)).

### macOS and Linux, from a release

The [latest release](https://github.com/zakky8/deskhawk/releases/latest) has `deskhawk-<version>-macos-arm64.tar.gz`, `deskhawk-<version>-macos-x64.tar.gz` and `deskhawk-<version>-linux-x64.tar.gz`. Check the download against `SHA256SUMS.txt` with `shasum -a 256` or `sha256sum`, unpack it, and put the folder on your `PATH`.

These programs are built in CI. The same source has run against a real calculator app in CI on macOS and on a virtual X11 desktop (see [Status](#status)), but no person has reported using them on their own desktop. They are not signed or notarised, so macOS blocks a downloaded copy until you allow it; building from source avoids that. The Linux programs are built on Ubuntu 22.04, and `deskhawk-pilot` needs the ALSA library (`libasound2`) at run time. On macOS, grant your terminal the Accessibility permission. See the [platforms page](docs/platforms.md) before you try them.

### Any system, with cargo

You need Rust 1.95 or newer. On Windows you also need the MSVC build tools.

```
cargo install --git https://github.com/zakky8/deskhawk --locked deskhawk
```

### Any system, from source

```
git clone https://github.com/zakky8/deskhawk
cd deskhawk
cargo build --release -p deskhawk
```

The program is `target/release/deskhawk`. Put it on your `PATH`.

## Use it from Claude Code

```
deskhawk skill --install claude
```

This writes `~/.claude/skills/deskhawk/SKILL.md`. Start a new Claude Code session and ask for something in a desktop app, for example "open Notepad and type hello". Claude Code loads the skill when a task needs the desktop and runs `deskhawk` commands in its shell. The skill pre-approves the eight commands that read and act; `resume`, `serve`, `skill`, `bench` and `pilot` still ask you.

Tested on 2026-12-18 in the Claude desktop app's Code tab, on Windows 11, with the skill installed:

- **When the request named DeskHawk** ("using the deskhawk skill, open Calculator, work out 127 times 46..."), a fresh agent loaded the skill, ran four `deskhawk` commands, read `Display is 5,842` and closed Calculator. The whole run took about 22 seconds.
- **When the request did not name it**, a fresh agent chose Claude's built-in computer-use tool instead, in 2 of 2 runs. So in the desktop app, say "use deskhawk" in your request.
- **With one standing line of instruction**, the plain request worked. The line was "For anything in a desktop app or window on this computer, use the deskhawk skill." and it was given to the agent in its prompt, as a `CLAUDE.md` would give it. A fresh agent then loaded the skill, finished the task with four `deskhawk` commands and added `--changes Calculator` itself, in 1 of 1 run. Putting that line in your `CLAUDE.md` is the way to make DeskHawk the default: `deskhawk skill --install claude --prefer` adds it in a marked block, only when you run it, and `--no-prefer` takes it out ([details](docs/commands.md#skill)).

Claude Code in a terminal has not been tested. If you try it, please open a "Tested on my system" issue.

## Use it from Codex

```
deskhawk skill --install codex
```

This writes `~/.agents/skills/deskhawk/SKILL.md`. Not tested: Codex runs shell commands in a sandbox, and the sandbox may stop a command from reaching the engine host.

For any other agent, print the skill with `deskhawk skill` and put the text where that agent reads its instructions, or write it to a folder with `deskhawk skill --dir PATH`. `--install` never replaces a different file that is already there unless you add `--force`.

## What can an agent do with DeskHawk?

| Command | What it does |
|---|---|
| `deskhawk see` | Lists the controls of a window as text: role, name, value, position, state. Starts with what changed since the caller last looked. |
| `deskhawk windows` | Lists the open windows, front to back. |
| `deskhawk find TEXT` | Searches controls by text in every window, or in one. |
| `deskhawk act STEP [then STEP]...` | Runs up to 32 steps in one call: `invoke`, `set`, `toggle`, `select`, `expand`, `collapse`, `click`, `type`, `key`, `scroll`, `focus`, `open`, `wait`, `wait-for`. Each step reports what it changed. |
| `deskhawk wait` | Waits on the PC until something changes or a condition holds, then prints what changed. |
| `deskhawk look` | Prints the rectangle and main colours of a control, a window or a region, and saves a PNG only when asked with `--out`. |
| `deskhawk status`, `stop`, `resume` | Show the engine's state, stop every action, and ask the person at the PC to lift a stop. |
| `deskhawk limit` | Run by the person: lets agents see and use only the apps named. The engine refuses everything else. |

Every control has a ref such as `e32`. `invoke`, `set`, `toggle`, `select`, `expand` and `collapse` use the control's own action and do not move the pointer. `click`, `type`, `key` and `scroll` send real input.

Every reply starts with what changed on screen since the agent's last command, in every window. Add `--changes <window>` to a command to list only the changes of that window's app: changes in other windows are then reported as a count, such as `+3 in other windows`, without their titles or text.

To keep an agent inside some apps, run `deskhawk limit <window>` yourself, for example `deskhawk limit Calculator`. From then on the engine shows and touches only those apps, for every agent: other windows are left out of every list, and reading or acting on them is refused with `out_of_scope`. An agent can narrow the limit but not widen it; a wider limit, or `deskhawk limit --off`, needs your Yes in a box on the PC.

All commands, options, exit codes and environment variables: [docs/commands.md](docs/commands.md).

## Does DeskHawk send screenshots to the AI?

No. `see`, `find`, `act` and `wait` return text. The engine reads controls through the system's accessibility API, so the agent gets exact names, values, states and pixel positions instead of guessing them from a picture.

On Windows, a window that exposes no controls, such as a game or a canvas, is read from its live picture on the PC. Text recognition and colour reading run locally, and what they find becomes text lines with refs such as `p3`. `deskhawk look --out FILE.png` saves a picture of one control or area, for the cases where an agent has to judge what an image shows.

## How many tokens does DeskHawk cost?

| What the agent reads | Size |
|---|---|
| Skill description, loaded in every session | 275 characters |
| Skill file, loaded only when the skill is used | 6,499 bytes |
| `see` reply for the repository's test window, as text | 1,099 bytes |

A model pays roughly one token for four bytes of English text. These are byte counts; they were not counted with a model's tokenizer. The released program has no MCP server, so no tool list is loaded into a session that does not use it.

## How fast is it?

On one Windows 11 PC (AMD Ryzen 9 5980HX, release build, 30 runs, median, measured 2026-12-18 with `deskhawk bench`):

| Call | Time |
|---|---|
| `see`, focused window, 176 controls listed of 395 | 1.490 ms |
| `see`, test window, nothing changed | 0.209 ms |
| `act invoke`, whole call, including a 120 ms quiet window | 142.085 ms |
| A whole `deskhawk status`, process start to exit | 22.415 ms |

The first read of a window took 21 to 57 ms for two of the windows measured and 646 ms for a third. On a window read from its picture, a painted change reached the timeline in 125 to 134 ms in 3 runs. These are the tool's own times; the time a model takes to decide is not included. macOS and Linux have not been measured. Conditions and all numbers: [docs/benchmarks.md](docs/benchmarks.md).

## Is it safe? What can it not do?

- `Ctrl+Alt+Shift+X` or `deskhawk stop` stops every action. A stop is written to disk and survives a restart of the engine host. A stop made with the stop key reaches every engine host of your account. Only a Yes from the person at the PC, in the box `deskhawk resume` shows, lifts it. On 2026-12-20 CI jobs on hosted Windows, macOS and Linux (X11) machines pressed the key from outside DeskHawk: the engine stopped, a step was refused, No in the resume box kept the stop and Yes lifted it.
- Steps that send real input are refused while you use the mouse or keyboard. Your input or a stop cuts typing and scrolling short, and the step reports how far it got.
- `deskhawk limit` keeps agents inside the apps you name. On 2026-12-18 it was run on Windows 11 with Windows Calculator as the only allowed app: the window list showed Calculator and a count of the others, a click and a scroll at a point outside Calculator were refused, opening another app was refused, and a second engine host started with its own state folder obeyed the same limit. CI jobs on hosted Windows, macOS and Linux machines repeat the check with a second app open and answer the real question box: a key press sent through DeskHawk while the box was open was refused, No kept the limit and Yes removed it. On Windows, `look` and `see --colors` under a limit take their picture from a capture of the one allowed window alone; in the Windows CI job a window of another app lying over Notepad did not appear in it. On macOS 14 or later `look` does the same, and in the macOS CI job a TextEdit window lying over Calculator did not appear in it; on Linux `look` stays refused under a limit. A running engine host keeps its limit when the `limit` file is deleted or widened, writes it back and logs it. It is still not a lock: an agent with an unrestricted shell can stop the host and delete the file. See [docs/safety.md](docs/safety.md#the-app-limit).
- The engine host refuses to run as administrator (Windows) or as root (macOS, Linux) and exits with code 3. This refusal has not been tried with a real elevated process.
- `open` refuses network and device paths, most URL schemes and script files.
- Password fields are listed without their values.
- Every step is written to a local audit log.
- The engine and the `deskhawk` command open no network connection and send no telemetry. Only the voice pilot connects to the network, to the provider you configure.
- Screen text is marked as untrusted data in every reply. That lowers the risk of text on screen steering an agent; it does not remove it.

Windows does not let a program with normal rights read or drive the User Account Control prompt, the lock screen, or windows of programs running as administrator. DeskHawk reports these as `no_access`.

DeskHawk is not a sandbox. An agent that can also run shell commands can do whatever your account can. Read [docs/safety.md](docs/safety.md) and [SECURITY.md](SECURITY.md).

## How does it work?

One engine host runs per desktop session and owns the engine. Each `deskhawk` command is a short-lived client that connects to the host over a channel only your account can open, makes one call, prints the reply and exits. The first command starts the host in the background; later commands reuse it. The engine keeps a window's controls in memory and reads them again only when the system reports a change in that window. Every change goes into a timeline, and every reply starts with what changed since that caller last looked.

The voice pilot (`deskhawk-pilot`) is a separate program that connects a realtime voice model to the same engine. All network code of the project lives in it.

Details: [docs/architecture.md](docs/architecture.md).

## How is DeskHawk different from Cua Driver, Windows-MCP, Freefall, Opensky and DeskDive?

DeskHawk gives the agent controls as text, keeps them current from the system's change events, and is driven by shell commands with no MCP server and no telemetry. It has no signed build and no tested voice mode, and outside CI it has only been run on Windows. The table shows what each project's own source or docs said on 2026-12-18, at the linked commit. These projects change daily, so follow the links for their current state.

| Project | What the agent gets from the screen on Windows | How a coding agent connects | Telemetry | Where it is the better choice |
|---|---|---|---|---|
| DeskHawk | Controls as text, re-read only when the system reports a change. A picture is read on the PC only for windows with no controls. | Command line and a skill file | None | Your agent has a shell and you work on Windows |
| [Cua Driver](https://github.com/trycua/cua/tree/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver) | The accessibility tree and a screenshot by default; either can be turned off ([source](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/rust/crates/platform-windows/src/tools/get_window_state.rs#L366-L367)) | MCP server and command line ([docs](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/docs/content/docs/cua-driver/reference/mcp-tools/index.mdx#L12)) | On by default; can be turned off ([source](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/rust/crates/cua-driver/src/telemetry.rs#L6)) | You need macOS or Linux today ([README](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/README.md#L45-L46)) |
| [Windows-MCP](https://github.com/CursorTouch/Windows-MCP/tree/b4733e65edf49b401cb3dd507e6a8ef1daa4284d) | The accessibility tree as text, built again for every tool call ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/__main__.py#L226-L227)), with an optional screenshot | MCP server with 21 tools ([docs](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/CLAUDE.md#L7)), one of which runs any PowerShell command ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/tools/shell.py#L47-L48)) | On by default; can be turned off ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/__main__.py#L382)) | Your agent has no shell and speaks only MCP |
| [Freefall](https://github.com/walidboulanouar/freefall/tree/67d375713405aab12cea4bc5eadab121d822af71) | Screen pictures; accessibility elements are listed only when it is limited to one app ([README](https://github.com/walidboulanouar/freefall/blob/67d375713405aab12cea4bc5eadab121d822af71/README.md#L492)). Windows is a preview whose client refuses the mode that uses the real mouse and keyboard ([docs](https://github.com/walidboulanouar/freefall/blob/67d375713405aab12cea4bc5eadab121d822af71/clients/windows/README.md#L70-L71)) | MCP server ([README](https://github.com/walidboulanouar/freefall/blob/67d375713405aab12cea4bc5eadab121d822af71/README.md#L167)) | None, by its README ([README](https://github.com/walidboulanouar/freefall/blob/67d375713405aab12cea4bc5eadab121d822af71/README.md#L526)) | You are on a Mac, the system it ships for first ([README](https://github.com/walidboulanouar/freefall/blob/67d375713405aab12cea4bc5eadab121d822af71/README.md#L27)) |
| [Opensky](https://github.com/saadkamal/opensky/tree/e94a0f1e2f2aa6c7d9f093c74700654db13e12df) | Screenshots; a list of controls is added only when a setting is on ([source](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/app/main.js#L1679)), read by starting PowerShell ([source](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/app/controls/windows.js#L282)) | Its own command line, which passes requests to Opensky's own model ([docs](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/docs/cli.md#L3)) | No analytics service found in its source | You want a complete assistant with voice and signed Mac and Windows installers ([README](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/README.md#L38-L44)) |
| [DeskDive](https://github.com/lymvista/DeskDive/tree/75aff0b9a1c6b59b391aae12839881ed974a10f8) | A PNG of the screen ([source](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/src/mcp.rs#L216)) | MCP server with 6 tools ([source](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/src/mcp.rs#L216-L224)) | No analytics service found in its source | You are on Linux, where it is live-tested ([README](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/README.md#L221)) |

"No analytics service found" means a search of that repository for `posthog`, `sentry`, `mixpanel`, `analytics` and `telemetry` found no code that reports to one. If a cell is wrong or out of date, please open an issue.

## Questions

**Is DeskHawk a Skydive alternative?** Partly. The tested part gives coding agents such as Claude Code control of desktop apps on Windows through text commands. A speak-to-your-computer mode is included as the voice pilot, but it has never been connected to a live provider, so treat it as untested.

**Does it work with local models?** The command line does not care which model drives it. Any agent that can run a shell command and read its output can use it.

**Is there an MCP server?** Not in the released program. The command line and the skill are the way in.

More answers: [docs/faq.md](docs/faq.md).

## Help wanted

- **macOS and Linux.** Run the backends on a real desktop and report what works. The steps are in [crates/mac/TESTING.md](crates/mac/TESTING.md) and [crates/linux/TESTING.md](crates/linux/TESTING.md).
- **The voice pilot.** Try it with your own provider key. The steps are in [crates/pilot/TESTING.md](crates/pilot/TESTING.md).
- **Claude Code, Codex and Cursor.** Run a real task and report what happened.

How to build, test and send changes: [CONTRIBUTING.md](CONTRIBUTING.md). Platform details: [docs/platforms.md](docs/platforms.md). Changes: [CHANGELOG.md](CHANGELOG.md).

## Licence

MIT OR Apache-2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).

Last updated: 2026-12-18.
