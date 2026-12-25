---
title: DeskHawk
description: DeskHawk is an open-source computer use tool for AI agents on Windows. It reads apps as text, clicks and types, and reports what changed after each step.
last_modified_at: 2026-12-25
---

<p>
  <img alt="DeskHawk" src="assets/brand/lockup-light-2x.png" width="320" height="62">
</p>

# DeskHawk: computer use for AI agents on Windows

**Give your agent the desktop. Keep the stop key.**

DeskHawk is an open-source computer use tool for AI agents on Windows. It reads apps as text, clicks and types, and reports what changed after each step. It is built and tested on Windows 11. macOS has run in CI only (automatic runs on GitHub's computers), Linux in CI and on virtual displays (screens that exist only in software). [Install it](install.md) with one line in PowerShell (a Windows program for typed commands); the install needs no administrator rights. On Windows you see each action as it runs.

**[Install](install.md)** · [See what has been tested](status.md)

On Windows 11, press the Windows key, type `powershell` and press Enter. That opens PowerShell, a terminal: a window for typed commands. Paste this line there and press Enter. It downloads the latest release, checks it against its checksum (a code computed from the contents of the file) and installs it:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
```

Open a new terminal and run `deskhawk demo`. It works out 12 * 12 in Windows Calculator, with no agent and no key, and prints the 144 that it read there. Close Calculator first, and leave mouse and keyboard alone while it runs.

The programs are not code-signed. Windows may warn you, and Smart App Control may block them: [check your download](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md#verify-a-download). The check does not lift a warning or a block.

<p>
  <img alt="A screen recording. In Calculator the key 1 is already pressed, with an outline and a tick. Then 2 7 × 4 6 = are pressed one after the other, each with an outline and a pointer on it, and 5,842 appears. Then the word safety is typed into the file search of a GitHub page and the matching file shows. A badge at the top says what each step does and how it ended" src="assets/demo.gif" width="960" height="540">
</p>

Recorded on Windows 11 on 2026-12-23, not sped up, with one cut and short pauses between steps. A script chose the steps, not a model; `by claude` is only the name it gave.

## How it works

<picture>
  <source media="(max-width: 600px)" srcset="assets/xray-phone-light.png" width="1008" height="2318">
  <img alt="A drawing of the Calculator window with five outlined controls. Each is tied to its line in the reply of deskhawk see, for example the equals key to: e36 button Equals [1558,1218 513x143] invoke. The Memory recall key reads as disabled. Five of 41 control lines are shown, from a run of version 0.1.5 on 2026-12-20." src="assets/xray-light.png" width="2024" height="1265">
</picture>

Names, values, states and places. After each step the reply says what changed and how the step ended: `confirmed`, `no_change`, `unverified`, `refused`, `failed`, or `skipped` after a failed or refused step, unless the agent passes `--keep-going`.

## Two modes

**Agent mode** works today. Your agent does the thinking, DeskHawk is its eyes and hands. A skill is a text file that teaches the agent the commands. MCP is a standard way for AI apps to use other programs.

- **An agent with a shell** (it can run typed commands): in a terminal, run `deskhawk skill --install claude` or `--install codex`; for another agent, give it the text of `deskhawk skill`. The maintainer reports that Claude in the Claude desktop app (Code tab) has used it (no log is published), and no other agent has; eight agent programs were set up with it on Linux and checked without a model. If you use that app, quit it completely and start it again, so that it finds `deskhawk`. Then start a new session in the Code tab and say: "Use deskhawk to open Calculator and work out 127 times 46." The answer is 5,842. The skill lets Claude click and type [without asking you each time](claude-code-windows.md#does-claude-ask-me-before-each-step). [Set it up](claude-code-windows.md)
- **An app over MCP:** `deskhawk mcp`. Automatic tests, and six agent programs started it on Linux without a model. No desktop app tried. [Set it up](mcp.md)

[Use DeskHawk from your agent program](agents.md): one page per program, with what was tested.

**Assistant mode** is in the works and not released: you type or talk to DeskHawk itself. An experimental [voice pilot](pilot.md) exists and has never been connected to a live provider.

## The controls are yours

<picture>
  <source media="(max-width: 600px)" srcset="assets/controls-phone-light.png" width="1008" height="1358">
  <img alt="A line of time. The agent clicks. You use the mouse, and it waits, three seconds at most, then the step is refused. If you let go in time, it goes on 1.5 seconds after your last input. You press Ctrl+Alt+Shift+X, and every step is refused until your Yes in a box on the PC." src="assets/controls-light.png" width="2024" height="695">
</picture>

`Ctrl+Alt+Shift+X` stops the engine, the part of DeskHawk that reads and acts, while it runs, and only your Yes in a box lifts the stop through DeskHawk. With Calculator open, `deskhawk limit Calculator` keeps DeskHawk's own steps inside it, and widening it needs your Yes. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. The engine and the command open no network connection and send no telemetry (data about your use, sent to the makers). What your agent reads can go to its model provider.

DeskHawk is not a sandbox (a closed-off space that holds a program in): an agent with a shell can do whatever your account can. It does not ask before a send, a delete or a payment unless you run `deskhawk confirm on`, and that question goes by names and misses some, such as Enter in a chat field. [Safety](safety.md) · [Privacy](privacy.md)

## What has been tested

CI means automatic runs on GitHub's computers.

| Part | State |
|---|---|
| Windows 11 | Built and tested on one PC. CI runs on Windows Server |
| Windows 10 | Not tested |
| macOS | CI only. No person has reported using it |
| Linux | CI and virtual displays. No person has reported using it |
| Agents | The maintainer reports a task done with Claude in the Claude desktop app (Code tab); no log is published. No other agent has used it with a model; eight programs were [set up on Linux without one](agents.md) |
| MCP | Automatic tests. Six agent programs started the server on Linux, without a model |
| Voice | Automatic tests only |

[Dates, runs and gaps](status.md).

## What DeskHawk is, and what it is not

DeskHawk is one thing: the open-source program in the GitHub repository [zakky8/deskhawk](https://github.com/zakky8/deskhawk). You install it on your own PC, and an agent runs it as the command `deskhawk`. It is free, under MIT OR Apache-2.0.

It is not a website you sign in to and not a company. It has no account and no paid plan. Other products and companies use the same name or one close to it; these pages are only about the program above.

## Compared

Choose [another tool](alternatives.md) when you want a finished voice assistant today, a signed installer, an npm install, or documented macOS and Linux support. What reading costs, with the case where a screenshot is cheaper: [benchmarks](benchmarks.md#what-a-whole-task-costs-to-read).

[Commands](commands.md) · [Agent programs](agents.md) · [What you see](presence.md) · [Architecture](architecture.md) · [Platforms](platforms.md) · [Questions](faq.md) · [Roadmap](roadmap.md) · [Source](https://github.com/zakky8/deskhawk) · MIT OR Apache-2.0
