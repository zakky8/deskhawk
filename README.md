<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/brand/lockup-dark-2x.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/brand/lockup-light-2x.png">
    <img alt="DeskHawk" src="docs/assets/brand/lockup-light-2x.png" width="400">
  </picture>
</h1>

<p align="center">
  <strong>DeskHawk is an open-source computer use CLI for AI agents.</strong><br>
  It lets AI coding agents such as Claude Code see Windows desktop apps as text, not screenshots, and control them.
</p>

<p align="center">
  <a href="https://github.com/zakky8/deskhawk/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/zakky8/deskhawk/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/zakky8/deskhawk/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/zakky8/deskhawk"></a>
  <a href="#licence"><img alt="Licence: MIT OR Apache-2.0" src="https://img.shields.io/badge/licence-MIT%20OR%20Apache--2.0-blue"></a>
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/install.md">Install</a> ·
  <a href="docs/commands.md">Commands</a> ·
  <a href="docs/safety.md">Safety</a> ·
  <a href="docs/platforms.md">Platforms</a> ·
  <a href="#faq">FAQ</a>
</p>

Tested on Windows 11. macOS and Linux are tested in CI only. Built for Claude Code and Codex. Tested in the Claude desktop app; Claude Code in a terminal and Codex are untested.

DeskHawk reads the real buttons, fields and text of a window as short lines of text, does clicks, typing and key presses, and every reply says what changed. Any agent that can run a shell command can use it; there is no MCP server and no telemetry. macOS and Linux backends are included; each has run against a real calculator app in CI, and no person has yet reported using them on their own desktop.

![A screen recording. In Calculator the keys 1 2 7 × 4 6 = are pressed one after the other, each with an outline around the key and a pointer on it, and 5,842 appears. Then the file search of a GitHub page is clicked, the word safety is typed into it and the matching file shows. A badge at the top of the screen says what each step does and how it ended](docs/assets/demo.gif)

A real screen recording on Windows 11 on 2026-12-23, not sped up, with one cut between the two scenes. A script ran the commands, with short pauses between them, and each click waited a moment for the pointer; no AI model chose the steps, and `by claude` on the screen is only the name the script gave as its caller. **Not in the 0.1.6 download and not on the main branch yet:** the outline, the pointer and the badge, which show the person at the PC what an agent does. They are planned for the next release, on Windows only. (The small pointer and the status pill of the separate voice pilot are something else.) The commands themselves reply with text; what a whole task costs an agent to read is [measured here](docs/benchmarks.md#what-a-whole-task-costs-to-read).

## Quick start

On Windows 11:

1. Install DeskHawk. In PowerShell:

   ```powershell
   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
   ```

   If `VCRUNTIME140.dll` is reported missing, see [the install page](docs/install.md#windows-from-a-release).

2. Open a new terminal, so that `deskhawk` is on the PATH, and give Claude Code the skill:

   ```
   deskhawk skill --install claude --prefer
   ```

   `--prefer` adds a short marked block to your `~/.claude/CLAUDE.md`, one line that tells Claude to use DeskHawk for anything in a desktop app; without it, Claude may pick its own computer-use tool. `--no-prefer` takes the block out.

3. Start a new Claude Code session (tested in the Claude desktop app's Code tab; Claude Code in a terminal is untested) and ask: open Calculator and work out 127 times 46.

To check it by hand, run `deskhawk status` and `deskhawk see`.

macOS and Linux, CI-tested only (PATH and permission notes are in [docs/install.md](docs/install.md)): `curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh | sh`

Codex, untested: `deskhawk skill --install codex --prefer`

[Other ways to install](docs/install.md): release archives, Scoop, cargo and source, with checksum, provenance and signing notes.

## Why text instead of screenshots

The engine reads controls through the system's accessibility API, so the agent gets exact names, values, states and pixel positions instead of guessing them from a picture.

- `see`, `find`, `act` and `wait` return text. A `see` reply for the repository's test window is 1,099 bytes.
- The skill adds a 275-character description to every session. The 6,499-byte skill file loads only when a task needs the desktop.
- On one Windows 11 PC, a `see` of the focused window took 1.490 ms at the median ([benchmarks](docs/benchmarks.md)).
- One `act` call runs up to 32 steps, and each step reports what it changed.
- In a test in the Claude desktop app, an agent finished a Calculator task in four `deskhawk` commands when the request named DeskHawk.
- The replies of a whole task are small. Opening Calculator, pressing 127 × 46 = and reading the result took 4 commands and 4,863 bytes of replies (limited to Calculator). In CI, saving a file through Notepad's Save As dialog took 8 commands and 3,261 bytes. Estimated from bytes, with no tokenizer run, that is roughly 1,200 to 1,600 and 800 to 1,100 tokens. The skill file, read once in a session, and the commands the agent writes are not counted. For scale, by the formula in Anthropic's vision guide one image costs about 1,300 tokens at 1280×800 and 2,691 at 1920×1080 on current Claude models. So the replies of a whole task come to about what one screenshot costs. No screenshot-based tool was run, so this is not a measured saving ([how this was measured](docs/benchmarks.md#what-a-whole-task-costs-to-read)).

## What an agent can do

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

**Not in the 0.1.6 download:** `deskhawk displays`, `deskhawk apps`, `deskhawk clipboard`, `look screen N`, the steps `paste`, `move`, `resize`, `maximize`, `minimize`, `restore` and `menu`, and `open` with a program's display name. They are on the main branch and come with the next release. To use them now, [build from source](docs/install.md#any-system-with-cargo): `cargo install --git https://github.com/zakky8/deskhawk --locked deskhawk`. Both programs call themselves 0.1.6, so first check that your PATH finds the new one (in cargo's `bin` folder). Then run `deskhawk serve --shutdown` once, so that an engine of the old version does not keep running, and `deskhawk skill --install claude --force` to update the skill (`--force` replaces a skill file that you have edited).

| Command | What it does |
|---|---|
| `deskhawk see` | Lists the controls of a window as text: role, name, value, position, state. Starts with what changed since the caller last looked. |
| `deskhawk windows` | Lists the open windows, front to back. |
| `deskhawk find TEXT` | Searches controls by text in every window, or in one. |
| `deskhawk act STEP [then STEP]...` | Runs up to 32 steps in one call: `invoke`, `set`, `toggle`, `select`, `expand`, `collapse`, `click`, `hover`, `drag`, `type`, `key`, `hold`, `scroll`, `focus`, `open`, `wait`, `wait-for`, `paste`. Each step reports what it changed. |
| `deskhawk act move`, `resize`, `maximize`, `minimize`, `restore` | Steps that place one window; the reply gives its rectangle or state before and after. |
| `deskhawk act menu WINDOW "File" "Save As"` | A step that opens a path of the window's menu bar and presses the last item. |
| `deskhawk wait` | Waits on the PC until something changes or a condition holds, then prints what changed. |
| `deskhawk look` | Prints the rectangle and main colours of a control, a window or a region, and saves a PNG only when asked with `--out`. |
| `deskhawk displays` | Lists the monitors: number, rectangle and scale. `deskhawk look screen 2` looks at one of them. |
| `deskhawk status`, `stop`, `resume` | Show the engine's state, stop every action, and ask the person at the PC to lift a stop. |
| `deskhawk apps [TEXT]` | Lists the installed programs by their display names, which `open` takes too. |
| `deskhawk clipboard` | Prints the text on the clipboard once, after a Yes from the person at the PC. |
| `deskhawk limit` | Run by the person: lets agents see and use only the apps named. The engine refuses everything else. |

Every control has a ref such as `e32`. `invoke`, `set`, `toggle`, `select`, `expand` and `collapse` use the control's own action and do not move the pointer. `click`, `hover`, `drag`, `type`, `paste`, `key`, `hold` and `scroll` send real input.

Every reply starts with what changed on screen since the agent's last command, in every window. Add `--changes <window>` to a command to list only the changes of that window's app: changes in other windows are then reported as a count, such as `+3 in other windows`, without their titles or text.

On Windows, a window that exposes no controls, such as a game or a canvas, is read from its live picture on the PC. Text recognition and colour reading run locally, and what they find becomes text lines with refs such as `p3`.

All commands, options, exit codes and environment variables: [docs/commands.md](docs/commands.md).

## Safety

- `Ctrl+Alt+Shift+X` or `deskhawk stop` stops every action. Only a Yes from the person at the PC, in the box `deskhawk resume` shows, lifts it.
- Steps that send real input wait while you use the mouse or keyboard, and are refused after three seconds.
- So do the steps that place a window or use its menu bar (not in the 0.1.6 download). They have been run on Linux (X11) only, not yet on Windows or macOS.
- `deskhawk limit <window>` keeps agents inside the apps you name. An agent can narrow the limit but not widen it; a wider limit, or `deskhawk limit --off`, needs your Yes in a box on the PC.
- The engine host refuses to run as administrator (Windows) or as root (macOS, Linux).
- The engine and the `deskhawk` command open no network connection and send no telemetry. Only the voice pilot connects to the network, to the provider you configure.
- Password fields are listed without their values.
- `paste` (not in the 0.1.6 download) puts your old clipboard content back, and refuses when it could not. `deskhawk clipboard` (not in the 0.1.6 download) reads the clipboard only after your Yes in a box on the PC, once for each Yes. An agent can still see what you copied without that question: `key ctrl+v` in a text field pastes it, and `see` then shows the field.
- DeskHawk is not a sandbox. An agent that can also run shell commands can do whatever your account can.

Read [docs/safety.md](docs/safety.md) and [SECURITY.md](SECURITY.md).

## Status

| Part | State |
|---|---|
| Windows 11 (x64) | Built and tested on one PC and in CI. Not done: the refusal to run as administrator has not been tried with a real elevated process. |
| macOS | Runs against the system Calculator in CI. Not done: no person has used it on their own Mac; `see --colors` and picture items are not implemented. |
| Linux | Runs against a GTK calculator on a virtual X11 desktop in CI; reading also works in headless Wayland. Not done: no person has used it on their own Linux desktop; a full desktop environment is untested. |
| Voice pilot | Tested only against local stand-ins. Not done: never connected to a live provider. |
| Claude Code, Codex, Cursor | In the Claude desktop app, an agent finished a Calculator task in four commands when the request named DeskHawk. Not done: Claude Code in a terminal, Codex and Cursor are untested. |
| Releases | Programs for Windows x64, macOS (arm64 and x64) and Linux x64, with SHA-256 checksums. Not done: none is code-signed or notarised. |

Full dated detail: [docs/status.md](docs/status.md).

## Compared with other desktop-agent tools

DeskHawk gives the agent controls as text, keeps them current from the system's change events, and is driven by shell commands with no MCP server and no telemetry. It has no signed build and no tested voice mode, and outside CI it has only been run on Windows. The table shows what each project's own source or docs said on 2026-12-18 (Freefall: 2026-12-23), at the linked commit. These projects change daily, so follow the links for their current state.

| Project | What the agent gets from the screen on Windows | How a coding agent connects | Telemetry | Where it is the better choice |
|---|---|---|---|---|
| DeskHawk | Controls as text, re-read only when the system reports a change. A picture is read on the PC only for windows with no controls. | Command line and a skill file | None | Your agent has a shell and you work on Windows |
| [Cua Driver](https://github.com/trycua/cua/tree/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver) | The accessibility tree and a screenshot by default; either can be turned off ([source](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/rust/crates/platform-windows/src/tools/get_window_state.rs#L366-L367)) | MCP server and command line ([docs](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/docs/content/docs/cua-driver/reference/mcp-tools/index.mdx#L12)) | On by default; can be turned off ([source](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/rust/crates/cua-driver/src/telemetry.rs#L6)) | You need macOS or Linux today ([README](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/README.md#L45-L46)) |
| [Windows-MCP](https://github.com/CursorTouch/Windows-MCP/tree/b4733e65edf49b401cb3dd507e6a8ef1daa4284d) | The accessibility tree as text, built again for every tool call ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/__main__.py#L226-L227)), with an optional screenshot | MCP server with 21 tools ([docs](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/CLAUDE.md#L7)), one of which runs any PowerShell command ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/tools/shell.py#L47-L48)) | On by default; can be turned off ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/__main__.py#L382)) | Your agent has no shell and speaks only MCP |
| [Freefall](https://github.com/walidboulanouar/freefall/tree/9c4912dd4ae3ff9a6736c58af90fafb826fee931) | A picture of the screen. Its Windows client reads accessibility elements from the windows of the app a session is bound to, and a full-screen session binds none ([client README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md#L13-L17), [same file](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md#L53)). Windows is a preview: the Start menu entry only plans ([script](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/packaging/freefall.cmd#L12-L13)), a command can act inside the one bound app, and the mode that uses the real mouse and keyboard is refused ([client README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md#L71-L75)) | MCP server. Its observe tool returns the latest screen frame, and with no app connected it runs in dry-run only ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md#L371-L384)) | None, by its README ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md#L529)) | You want a voice assistant on an Apple silicon Mac, with your choice of model ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md#L23-L29)) |
| [Opensky](https://github.com/saadkamal/opensky/tree/e94a0f1e2f2aa6c7d9f093c74700654db13e12df) | Screenshots; a list of controls is added only when a setting is on ([source](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/app/main.js#L1679)), read by starting PowerShell ([source](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/app/controls/windows.js#L282)) | Its own command line, which passes requests to Opensky's own model ([docs](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/docs/cli.md#L3)) | No analytics service found in its source | You want a complete assistant with voice and signed Mac and Windows installers ([README](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/README.md#L38-L44)) |
| [DeskDive](https://github.com/lymvista/DeskDive/tree/75aff0b9a1c6b59b391aae12839881ed974a10f8) | A PNG of the screen ([source](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/src/mcp.rs#L216)) | MCP server with 6 tools ([source](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/src/mcp.rs#L216-L224)) | No analytics service found in its source | You are on Linux, where it is live-tested ([README](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/README.md#L221)) |

"No analytics service found" means a search of that repository for `posthog`, `sentry`, `mixpanel`, `analytics` and `telemetry` found no code that reports to one. The Freefall row was read on 2026-12-23 at the linked commit. Freefall was not run. If a cell is wrong or out of date, please open an issue.

## How it works

One engine host runs per desktop session and owns the engine. Each `deskhawk` command is a short-lived client that connects to the host over a channel only your account can open, makes one call, prints the reply and exits. The first command starts the host in the background; later commands reuse it. The engine keeps a window's controls in memory and reads them again only when the system reports a change in that window. Every change goes into a timeline, and every reply starts with what changed since that caller last looked.

The voice pilot (`deskhawk-pilot`) is a separate program that connects a realtime voice model to the same engine. All network code of the project lives in it.

Details: [docs/architecture.md](docs/architecture.md).

## FAQ

**Is DeskHawk an alternative to OpenAI's Skydive?** Not a full one. Skydive is OpenAI's own interface for controlling a computer with words. DeskHawk is a command-line tool that lets coding agents control desktop apps. Its voice mode, the voice pilot, is experimental and has never been connected to a live provider.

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

Last updated: 2026-12-23
