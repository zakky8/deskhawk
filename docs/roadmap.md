---
title: "Roadmap: what is built, next and not planned"
description: What DeskHawk does today on Windows, macOS and Linux, what is being worked on, what is planned for 0.3.0, what is not planned, and how you can help.
last_modified_at: 2026-12-25
---

# DeskHawk roadmap

Last updated: 2026-12-25.

DeskHawk is an open-source computer use tool for AI agents on Windows. It reads apps as text, clicks and types, and reports what changed after each step.

This page says what is there today, what is planned and what is not. Plans have no dates here. They can change, and so can their order. What has run, and where, is in the [test status](status.md).

## Where DeskHawk is today

The latest release is 0.2.1, from 2026-12-24. An agent uses it through the command line or the optional [MCP server](mcp.md).

| Part | State |
|---|---|
| Windows | Used on one Windows 11 PC, and in automatic jobs on hosted Windows Server machines. Windows 10 is not tested |
| macOS | Ran in automatic jobs on hosted machines, with Calculator. Scrolling, `hover`, `drag`, `hold`, window steps, menus, paste and `open` have not run on a Mac. No person has reported using it on their own Mac |
| Linux | Ran on virtual X11 displays; `hover`, `drag`, `hold`, paste and `open` have not run there. On a virtual Wayland display, reading and pressing buttons ran; real mouse and keyboard input and pictures are not supported there. No person has reported using it on their own desktop |
| Agents | The maintainer reports that Claude in the Claude desktop app did a Calculator task when the request named DeskHawk; no log is published. No other agent has used it with a model. Eight agent programs were [set up on Linux without one](agents.md), and six of them started the MCP server. Claude Desktop, Cursor, VS Code, Windsurf, Continue and Zed are not tested |
| Stop key | Automatic jobs have pressed it on Windows, macOS and Linux with X11. No person has in a test. There is no stop key on Wayland |
| [Question before a risky press](safety.md#the-question-before-a-risky-press) | New in 0.2.1 and off by default. On a real desktop it has run in one automatic job, on one button |
| Badge and pointer | [On Windows](presence.md). Not on macOS or Linux |
| [Voice pilot](pilot.md) | Experimental. It has never been connected to a live provider |
| Downloads | Checksums and build provenance (a signed record of where and how a file was built). The programs are not code-signed |

### Changed since 0.2.1

These changes are in the source on `main` and not in a release yet. The [changelog](https://github.com/zakky8/deskhawk/blob/main/CHANGELOG.md) has the details and the rest.

- `deskhawk wait` ends with exit code 1 when its condition was not met in time. In 0.2.1 it ends with 0.
- The install scripts end by naming a demo: `deskhawk demo` on Windows, and on macOS and Linux `deskhawk --fake demo`, on a pretend desktop. In the 0.2.1 source their last line names `deskhawk status`. The one-line install takes the scripts from `main`, so it has this already. `install.ps1` also leaves names such as `%USERPROFILE%` in your PATH as they are.
- `deskhawk --fake pilot` starts nothing and says so. In 0.2.1 it drops `--fake`, the switch for the pretend desktop, and starts the voice pilot on the real one.
- The audit log holds only the length of a text that a step typed, set or waited for, for every field ([what it can still hold](privacy.md#what-it-keeps-on-your-pc)).
- `deskhawk stop` puts the stop on record before it asks any engine host, except when the disk takes more than half a second, which it does not wait for, or when the system has no thread for the writing, which then comes last, after the hosts were asked. It says when a host could not be reached. It takes about 10 seconds at most when a host does not answer; only that last writing has no time limit, when there is still no thread for it.
- On macOS and Linux DeskHawk writes its log and settings so that other users of the computer cannot read them ([what this does not cover](privacy.md#what-it-keeps-on-your-pc)).
- On macOS and Linux `deskhawk status` names the engine host's socket.
- `deskhawk skill --install` also takes `gemini`, `copilot` and `agents` ([the words](commands.md#skill)).
- On macOS and Linux the engine host's socket has its place from the system, so a command or MCP server that was started with other folder variables looks in the same place ([where it is](architecture.md#the-engine-host-and-its-transport)).

## Now

This is the work that comes first. None of it is on `main` yet.

- **Real agents on real apps.** The plan is to start with Claude Code in a terminal.
- **Reading after a slow dialog.** On Windows the read right after a slow dialog opens [can answer `timeout`](platforms.md#windows) today. The aim is that it returns the controls of the dialog.

## Next: planned for 0.3.0

None of this is in a release yet. A part that does not pass its tests is left out or moves to a later version.

- **A background mode,** as an option that is off by default. A step would work on a window behind yours without bringing it forward. In many kinds of apps it is not expected to work at the start. DeskHawk should then refuse and say why. It counts as released only after tests on a hosted Windows desktop have shown which steps work and that they leave the front window, the pointer and the typing there alone.
- **An assistant of DeskHawk's own.** You would type a task, and a model that you choose and pay for would carry it out under the same safety rules. It is planned for Windows, without voice, with a preview in a terminal on macOS and Linux. It counts as released only after it has finished real tasks with a live model. That has not happened yet.
- **A Yes from your own mouse or keyboard** on Windows. Today a program that runs as you [can press Yes](safety.md#the-question-box). The aim is that it no longer simply can. A setting for people who type or click through software would loosen this. It counts as released only after a person has given a Yes by hand in each box.
- **Clearer answers.** "Could not read" should never look like "not there".
- **Easier setup** for agent programs: one command that can also undo its change.
- **More real runs** of the macOS and Linux steps that have so far run on a pretend desktop only.

## Later, without a version

These are ideas for after 0.3.0.

- Talking to the assistant, once the typed one works.
- More of macOS and Linux, guided by reports.
- A run on a public benchmark for computer use, with raw results.
- Signed downloads.

## Not planned, and why

- **A shell inside DeskHawk's assistant.** It should act through steps that you can limit and stop.
- **An "always allow" for risky presses.** One Yes is for one press.
- **Silence as a Yes.** When nobody answers, nothing is allowed.
- **Running with administrator rights.** A mistake would then reach the whole PC.
- **Counting users from inside the program.** DeskHawk has [no telemetry](privacy.md) (data about your use, sent to the makers).

## How to help

You do not have to write code. The Mac and Linux test steps need Rust installed; the other rows do not. A report that something failed is as useful as one that it worked.

| You have | What helps | Start here |
|---|---|---|
| A Mac | Run the steps on your desktop | [macOS test steps](https://github.com/zakky8/deskhawk/blob/main/crates/mac/TESTING.md) |
| A Linux desktop | The same, in an X11 or a Wayland session | [Linux test steps](https://github.com/zakky8/deskhawk/blob/main/crates/linux/TESTING.md) |
| Claude Code | Run one real task, in a terminal if you can | [Install](install.md), then `deskhawk skill --install claude`. On Windows see [this page](claude-code-windows.md) |
| Codex | Run one real task | `deskhawk skill --install codex`, then [the install page](install.md#codex) |
| An MCP app | Connect it and run one real task | [MCP setup](mcp.md#set-it-up) |
| Another language | Read the risky words. Say what is missing or wrong | [The word lists](https://github.com/zakky8/deskhawk/blob/main/crates/core/src/risk_words.rs) |

Send words that are missing or wrong to [Discussions](https://github.com/zakky8/deskhawk/discussions). Send a test result with the form ["Tested on my system"](https://github.com/zakky8/deskhawk/issues/new?template=tested_on_my_system.yml). Use a test app with nothing private in it. Changes to code start with [CONTRIBUTING.md](https://github.com/zakky8/deskhawk/blob/main/CONTRIBUTING.md).

## Rules that every part must keep

1. **The stop key stays** wherever the system lets a program have one and no other program holds the same keys. DeskHawk lifts a stop only after a Yes in a box on your screen. A program running as you could press it.
2. **The app limit stays yours.** An agent can make it narrower. To widen it, DeskHawk asks you. It is not a lock against an agent with a free shell.
3. **Passwords are not read.** The value of a field that an app marks as a password field is left out.
4. **Test status is honest.** What has not been tested is called untested, and failures are published.

They lower the risk and do not remove it: [what DeskHawk does not protect against](safety.md#what-deskhawk-does-not-protect-against).
