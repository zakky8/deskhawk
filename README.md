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

![A screen recording. In Calculator the keys 1 2 7 × 4 6 = are pressed one after the other, each with an outline around the key and a pointer on it, and 5,842 appears. Then the file search of a GitHub page is clicked, the word safety is typed into it and the matching file shows. A badge at the top of the screen says what each step does and how it ended](docs/assets/demo.gif)

A real screen recording on Windows 11 on 2026-12-23, not sped up, with one cut between the two scenes. A script ran the commands, with short pauses between them, and each click waited a moment for the pointer; no AI model chose the steps, and `by claude` on the screen is only the name the script gave as its caller. The outline, the pointer and the badge are DeskHawk's own and show the person at the PC what an agent does (**Windows only**; macOS and Linux have no such display). The commands themselves reply with text; what a whole task costs an agent to read is [measured here](docs/benchmarks.md#what-a-whole-task-costs-to-read).

- **Text in place of pictures.** An agent reads the real buttons, fields and values of a window by name.
- **Every action says what changed.** A reply starts with what is new since the agent last looked.
- **You see what it does.** On Windows a badge, a pointer and an outline show each step as it runs.
- **You stay in charge.** A stop key, a pause while you use the mouse or keyboard, and an app limit that an agent can narrow but not widen.
- **No telemetry.** The engine and the `deskhawk` command open no network connection.

## Quick start

In PowerShell on Windows 11 (Windows 10 has not been tested):

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
```

Then open a new terminal, so that `deskhawk` is on the PATH, and choose one of three paths. Scoop, cargo, source, macOS and Linux: [every way to install](docs/install.md).

**See it work first.** `deskhawk demo` opens Windows Calculator, works out 12 * 12 with real key presses and reads the result, in about ten seconds, with no agent and no API key. It prints the command for each step. (Windows only.)

### 1. Claude Code, Codex and any agent with a shell

Give Claude Code the skill:

```
deskhawk skill --install claude
```

Start a new session and ask:

> Use deskhawk to open Calculator and work out 127 times 46.

Name DeskHawk in the request, or Claude may pick its own computer-use tool. To make DeskHawk the default, install with `--prefer`, which adds one line, between two marker comments, to your `~/.claude/CLAUDE.md`; `--no-prefer` takes it out. The skill lets Claude run nine `deskhawk` commands, `deskhawk act` among them, without asking you each time ([what that means](docs/safety.md#what-deskhawk-does-not-protect-against)).

For Codex: `deskhawk skill --install codex`. More: [Claude Code on Windows](docs/claude-code-windows.md), [other agents](docs/install.md#connect-an-agent).

Every agent program has a page of its own, with what was tested and when: [docs/agents.md](docs/agents.md).

### 2. Apps without a shell, over MCP (optional)

The app starts `deskhawk mcp`, a server on standard input and output with eleven tools. Add this to the app's MCP settings:

```json
{
  "mcpServers": {
    "deskhawk": {
      "command": "deskhawk",
      "args": ["mcp"]
    }
  }
}
```

It adds 8,929 bytes of tool descriptions and instructions to every session, against 275 characters for the skill, so use path 1 when your agent can run commands. Automatic tests talk to the server as an MCP client does. On 2026-12-24 six agent programs started it on Linux, and three of them listed its tools, with no model behind them. No model has used it through a real app yet, and no desktop app such as Claude Desktop, Cursor, Windsurf or Cline has been tried. Where the settings file is for each: [docs/mcp.md](docs/mcp.md).

### 3. Voice (experimental)

`deskhawk pilot` starts a separate program that connects a realtime voice model to DeskHawk, with your own key. It has been tested only against local stand-ins and has never been connected to a live provider, so expect the first real run to need a correction. What it sends and how to set it up: [docs/pilot.md](docs/pilot.md).

### What has been tested

Tested on Windows 11. macOS has run in CI only, Linux in CI and on virtual displays. Claude in the Claude desktop app's Code tab is the only agent that has used it so far. Claude Code in a terminal, Codex and four more agent programs have been set up with it on Linux and checked without a model. The programs are not code-signed ([verify a download](SECURITY.md#verify-a-download)). All of it, with dates: [test status](docs/status.md).

## What it is

DeskHawk is a desktop automation tool for AI coding agents. It reads the real buttons, fields and text of a window through the system's accessibility API (UI Automation on Windows), prints them as short lines of text, and clicks, types and presses keys. Every reply says what changed. It has a stop key, an app limit and no telemetry.

## What you see while an agent works

Windows only.

![A frame of the recording: the badge at the top of the screen says by claude, Clicking Equals, and names the stop key. In Calculator, DeskHawk's pointer is on the equals key, which has an outline and a tick, and the display shows 5,842](docs/assets/presence.png)

- **A badge** at the top of the screen says who is acting, what the step does, how it ended and which key stops everything.
- **DeskHawk's own pointer** goes to where a step acts. It is not your mouse pointer.
- **An outline** goes around the control. When the step ends its form changes, and a small sign says how: a tick for confirmed, two bars for no change, a ring for not verified, a slash for refused, a cross for failed. A very small control gets no sign.
- **Key caps** under the badge show a key or chord such as `Ctrl+S`.
- **A tray icon** shows that the engine is running. Its menu has "Stop", which does what the stop key does.

It does not show the text of a `type`, `set` or `paste` step while it is sent, what is on the clipboard, anything of a password field, or that an agent is reading a window. It is a courtesy, not a lock: an agent with a shell can start the engine without it.

Every part, the settings and the full list of what is never shown: [docs/presence.md](docs/presence.md).

## Why text instead of screenshots

The agent gets exact names, values, states and positions, and does not have to guess them from a picture. This is what one step gives it to read:

| One step | Size | Input tokens | Time |
|---|---|---|---|
| `see` reply for the repository's small test window | 1,099 bytes | about 275 to 370 (estimate) | 0.28 ms right after a change |
| Average reply in a Calculator run of 4 commands, 2026-12-20 | 1,216 bytes | about 300 to 405 (estimate) | not timed |
| One 1280×800 screenshot | | 1,334 (calculated) | not measured |
| One 1920×1080 screenshot | | 2,691 (calculated) | not measured |

- **Estimates:** bytes divided by 4 and by 3. No tokenizer was run. A window with many controls gives a longer reply.
- **Screenshots:** a calculation, not a measurement of another tool. [Anthropic's vision guide](https://platform.claude.com/docs/en/build-with-claude/vision#evaluate-image-size) (read 2026-12-23) gives the cost of an image as `⌈width / 28⌉ × ⌈height / 28⌉` tokens. Claude 4.7 and later models take a 1920×1080 image at full size (2,691 tokens); older models scale it down first (1,560 tokens).
- **Times:** medians of 30 runs on one Windows 11 PC, each a whole call to a running engine host as the caller sees it, measured on 2026-12-18 with a build from before 0.1.6; they were not measured again for 0.2.0 or 0.2.1. Starting the `deskhawk` program adds about 22 ms per command, and an action waits 120 ms for the screen to settle.
- **A large window:** `see` on a window of 395 elements took 1.49 ms at the median for calls in quick succession, most of them answered from memory. A `see` more than 100 ms after the last read reads the window again. The slowest call took 57 ms on that window and 646 ms on another.
- **A whole task:** the four replies of that Calculator run come to 4,863 bytes, about 1,220 to 1,620 tokens (estimate), or about what one screenshot costs. The skill file (6,499 bytes, read once when used) and the commands the agent writes are not counted.
- `see`, `find`, `act` and `wait` return text. One `act` call runs up to 32 steps, and each step reports what it changed.
- The skill adds a 275-character description to every session. The 6,499-byte skill file loads only when a task needs the desktop.
- In a test in the Claude desktop app, an agent finished a Calculator task in four `deskhawk` commands when the request named DeskHawk.
- In CI, saving a file through Notepad's Save As dialog took 8 commands and 3,261 bytes of replies, roughly 800 to 1,100 tokens (estimate). No screenshot-based tool was run, so none of this is a measured saving ([how this was measured](docs/benchmarks.md#what-a-whole-task-costs-to-read)).

Methods and all numbers: [docs/benchmarks.md](docs/benchmarks.md).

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

### Commands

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
| `deskhawk status`, `stop`, `resume` | Show the engine's state, stop the engine, and ask the person at the PC to lift a stop. |
| `deskhawk apps [TEXT]` | Lists the installed programs by their display names, which `open` takes too. |
| `deskhawk clipboard` | Prints the text on the clipboard once, after a Yes from the person at the PC. |
| `deskhawk limit` | Lets agents see and use only the apps named. The engine refuses everything else. An agent can narrow the limit; a wider one needs your Yes. |
| `deskhawk confirm [on \| off]` | Shows or sets whether you are asked before a press that by its name sends, deletes, pays or publishes. Off by default; turning it off again needs your Yes. |

Every control has a ref such as `e32`. `invoke`, `set`, `toggle`, `select`, `expand` and `collapse` use the control's own action and do not move the pointer. `click`, `hover`, `drag`, `type`, `paste`, `key`, `hold` and `scroll` send real input. On Windows, a window with no controls, such as a game or a canvas, is read from its picture on the PC and still arrives as text. That was measured on the project's own painted window only.

Every command and option: [docs/commands.md](docs/commands.md).

## Safety

- **Stop key.** `Ctrl+Alt+Shift+X` or `deskhawk stop` stops the engine: no step sends input after it. Only a Yes from the person at the PC, in the box `deskhawk resume` shows, lifts it through DeskHawk ([details](SECURITY.md#what-deskhawk-does-to-limit-harm)). CI jobs have pressed the key; no person has in a test.
- **It yields to you.** Steps that send real input wait while you use the mouse or keyboard, and are refused after three seconds. So do the steps that place a window or use its menu bar.
- **App limit.** With Calculator open, `deskhawk limit Calculator` keeps agents inside that app. An agent can narrow the limit but not widen it; a wider limit, or `deskhawk limit --off`, needs your Yes in a box on the PC.
- **No raised rights.** The engine host refuses to run when it was elevated through User Account Control (Windows) or runs as root (macOS, Linux). With User Account Control turned off it does not refuse ([details](docs/safety.md#what-the-engine-never-does)).
- **Password fields.** Fields marked as password fields are listed without their values.
- **A question before a risky press, off by default.** DeskHawk does not ask you before a step that sends, deletes or buys something, unless you run `deskhawk confirm on`. Then a press on a control whose name says that it sends, deletes, pays or publishes needs your Yes in a box. It goes by names, so it misses some, such as Enter in a chat field or a button without a name ([what it misses](docs/safety.md#the-question-before-a-risky-press)). The skill also tells the agent to ask you first, which is advice and not a lock.
- **The clipboard.** `paste` puts your old clipboard content back, and refuses when it holds something it could not put back. When another program keeps the clipboard busy, putting it back can still fail; the reply then says so. `deskhawk clipboard` reads the clipboard only after your Yes in a box on the PC, once for each Yes. An agent can still see what you copied without that question: `key ctrl+v` in a text field pastes it, and `see` then shows the field.
- **No telemetry.** The engine and the `deskhawk` command open no network connection. Only the voice pilot connects to the network, to the provider you configure.
- **Not a sandbox.** An agent that can also run shell commands can do whatever your account can.

What each control covers and how it was tested: [docs/safety.md](docs/safety.md). What is sent and what is kept: [docs/privacy.md](docs/privacy.md). Reporting a problem: [SECURITY.md](SECURITY.md).

## Status

- **Windows 11:** built and tested on one PC and in CI.
- **Windows 10:** not tested.
- **macOS:** CI only, against one calculator app.
- **Linux:** CI against one calculator app, and more programs on virtual displays.
- No person has reported using macOS or Linux on their own desktop.
- **Window steps, `menu`, `displays` and `paste`**: on Windows run only against the project's own test window, in an earlier copy of this code.
- **The question box** for a wider limit, a resume and the clipboard: no person has seen it on a real screen. A CI job is written to show it on a hosted Windows desktop and answer it.
- **The question before a risky press**: automatic tests with a pretend desktop. On a real one, a CI job on Windows tried it with one button of the project's own test window, and a script answered the box. No person has seen the box.
- **Agents:** Claude in the Claude desktop app finished a Calculator task in four commands. Others are untested.
- **MCP:** no model has used the server through a real MCP app. Six agent programs have started it on Linux, without a model.
- **Voice pilot:** experimental, never connected to a live provider.
- **Downloads:** SHA-256 checksums and build provenance, but no code signature.

Dates, runs and gaps: [docs/status.md](docs/status.md).

## Compared with other desktop-agent tools

DeskHawk gives the agent controls as text and is driven by shell commands, with an optional MCP server and no telemetry. It has no signed build and no voice mode tested with a live provider, and nobody has reported using it on their own macOS or Linux desktop.

The table shows what each project's own source or docs said at the linked commit. agent-desktop and Freefall were read on 2026-12-23, the others on 2026-12-18. These projects change daily, so follow the links for their current state.

| Project | What the agent gets from the screen on Windows | How a coding agent connects | Telemetry | Where it is the better choice |
|---|---|---|---|---|
| DeskHawk | Controls as text; a reply starts with what changed. A window with no controls is read from its picture on the PC and still arrives as text | Command line and a skill file. An optional [MCP server](docs/mcp.md) for apps without a shell | None | Your agent has a shell, you work on Windows, and you want an app limit that only you can widen |
| [agent-desktop](https://github.com/vercel-labs/agent-desktop/tree/433a9ca3624e44ebdd56827e9b5017fb19803a32) | The accessibility tree as JSON, with a ref for every element it can act on ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md#L12)); screenshots are a separate command ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md#L132)) | Command line, a skill ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md#L101-L105)) and an MCP server ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md#L118)) | No analytics service found in the program's source. Its documentation website uses one ([source](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/apps/docs/package.json#L21)) | You want an npm install ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md#L19)), a C library ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md#L156)), or documented macOS and Linux support ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md#L145-L149)) |
| [Cua Driver](https://github.com/trycua/cua/tree/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver) | The accessibility tree and a screenshot by default; either can be turned off ([source](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/rust/crates/platform-windows/src/tools/get_window_state.rs#L366-L367)) | MCP server and command line ([docs](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/docs/content/docs/cua-driver/reference/mcp-tools/index.mdx#L12)) | On by default; can be turned off ([source](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/rust/crates/cua-driver/src/telemetry.rs#L6)) | You need macOS or Linux today ([README](https://github.com/trycua/cua/blob/afa160b60648a5f5bca5a78b4eff3ad8cdb3ad99/libs/cua-driver/README.md#L45-L46)) |
| [Windows-MCP](https://github.com/CursorTouch/Windows-MCP/tree/b4733e65edf49b401cb3dd507e6a8ef1daa4284d) | The accessibility tree as text, built again for every tool call ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/__main__.py#L226-L227)), with an optional screenshot | MCP server with 21 tools ([docs](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/CLAUDE.md#L7)), one of which runs any PowerShell command ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/tools/shell.py#L47-L48)) | On by default; can be turned off ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/__main__.py#L382)) | Your agent has no shell and speaks only MCP |
| [Freefall](https://github.com/walidboulanouar/freefall/tree/9c4912dd4ae3ff9a6736c58af90fafb826fee931) | A picture of the screen. Its Windows client reads accessibility elements from the windows of the app a session is bound to, and a full-screen session binds none ([client README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md#L13-L17), [same file](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md#L53)). Windows is a preview: the Start menu entry only plans ([script](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/packaging/freefall.cmd#L12-L13)), a command can act inside the one bound app, and the mode that uses the real mouse and keyboard is refused ([client README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md#L71-L75)) | MCP server. Its observe tool returns the latest screen frame, and with no app connected it runs in dry-run only ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md#L371-L384)) | None, by its README ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md#L529)) | You want a voice assistant on an Apple silicon Mac, with your choice of model ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md#L23-L29)) |
| [Opensky](https://github.com/saadkamal/opensky/tree/e94a0f1e2f2aa6c7d9f093c74700654db13e12df) | Screenshots; a list of controls is added only when a setting is on ([source](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/app/main.js#L1679)), read by starting PowerShell ([source](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/app/controls/windows.js#L282)) | Its own command line, which sends requests to the model provider you choose ([docs](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/docs/cli.md#L44)) | No analytics service found in its source | You want a complete assistant with voice and signed Mac and Windows installers ([README](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/README.md#L38-L44)) |
| [DeskDive](https://github.com/lymvista/DeskDive/tree/75aff0b9a1c6b59b391aae12839881ed974a10f8) | A PNG of the screen ([source](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/src/mcp.rs#L216)) | MCP server with 6 tools ([source](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/src/mcp.rs#L216-L224)) | No analytics service found in its source | You are on Linux, where it is live-tested ([README](https://github.com/lymvista/DeskDive/blob/75aff0b9a1c6b59b391aae12839881ed974a10f8/README.md#L221)) |

"No analytics service found" means a search of that repository for `posthog`, `sentry`, `mixpanel`, `analytics` and `telemetry` found no code in the program that reports to one. None of these projects was run for this table. When to choose each one: [docs/alternatives.md](docs/alternatives.md). If a cell is wrong or out of date, please open an issue.

## How it works

One engine host runs per desktop session. Each `deskhawk` command connects to it over a channel only your account can open, makes one call, prints the reply and exits. The host keeps a window's controls in memory, so a reply can start with what changed since that caller last looked. It reads them again when the system reports a change, and for a `see` that comes more than 100 ms after the last read.

Details: [docs/architecture.md](docs/architecture.md).

## FAQ

### Is DeskHawk an alternative to OpenAI's Skydive?

Not a full one. Skydive is OpenAI's own interface for controlling a computer with words. OpenAI's page says, in a note dated 2026-12-18, that it is available in the ChatGPT desktop app for Windows ([OpenAI](https://openai.com/index/meet-skydive/), read 2026-12-23). DeskHawk is a command-line tool that lets coding agents control desktop apps. Its voice mode, the voice pilot, is experimental and has never been connected to a live provider.

### Does it work with local models?

It does not depend on a model. Any agent that can run a shell command and read its output can use it. No local model has been tested.

### Is there an MCP server?

Yes, as an option for apps without a shell: `deskhawk mcp`. The command line and the skill stay the first choice, because they cost fewer tokens ([docs/mcp.md](docs/mcp.md)).

More answers: [docs/faq.md](docs/faq.md).

## Help wanted

- **macOS and Linux.** Run it on a real desktop and report what works: [macOS steps](crates/mac/TESTING.md), [Linux steps](crates/linux/TESTING.md).
- **Voice pilot.** Experimental, and it has never run against a live provider. Testers with a Google or OpenAI key are wanted: [steps](crates/pilot/TESTING.md).
- **Claude Code in a terminal, Codex, Cursor and others.** Run a real task and report what happened.

How to build, test and send changes: [CONTRIBUTING.md](CONTRIBUTING.md). Changes: [CHANGELOG.md](CHANGELOG.md).

## Licence

MIT OR Apache-2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).

Last updated: 2026-12-24
