---
title: "FAQ: AI agents and Windows desktop apps"
description: Short answers about what DeskHawk is, how to use it from Claude Code and Codex, what it sends, how fast it is and what it cannot do.
last_modified_at: 2026-12-24
---

# DeskHawk questions and answers

Last updated: 2026-12-24.

## What is DeskHawk?

DeskHawk is an open-source computer use tool for AI agents on Windows. It reads apps as text, clicks and types, and reports what changed after each step. It is built and tested on Windows 11. macOS has run in CI only, Linux in CI and on virtual displays. [Install it](install.md) with one line in PowerShell.

## Which DeskHawk is this?

The open-source program in the GitHub repository [zakky8/deskhawk](https://github.com/zakky8/deskhawk). You install it on your own PC and run it as the command `deskhawk`. It is not a website you sign in to and not a company. Other products and companies use the same name or one close to it; these pages are only about this program.

## How can an AI agent control Windows desktop apps?

Give it a tool that can read a window and act on it. With DeskHawk the agent runs `deskhawk see` to get the buttons and fields of a window as text, then `deskhawk act` to click or type, and reads what changed in the reply. An agent with a shell uses the command; for an app without one there is an [MCP server](mcp.md). Only Claude in the Claude desktop app (Code tab) has been tried.

## How do I give Claude Code control of my Windows PC?

Install DeskHawk, then run `deskhawk skill --install claude`. That writes a skill file to `~/.claude/skills/deskhawk/SKILL.md`. In a new Claude Code session, ask for something in a desktop app; Claude Code loads the skill and runs `deskhawk` commands in its shell. In a test with Claude in the Claude desktop app (Code tab), a fresh agent with the skill installed finished a Calculator task in four commands when the request named DeskHawk. When the request did not name it, the agent chose Claude's built-in computer-use tool, so say "use deskhawk" there, or run `deskhawk skill --install claude --prefer`, which adds one standing line, between two marker comments, to your `~/.claude/CLAUDE.md` telling Claude to use the skill for desktop apps (`--no-prefer` takes it out). With that line given to the agent, a plain request worked in 1 of 1 run. Claude Code in a terminal has not been tested. Step by step: [Claude Code on Windows](claude-code-windows.md).

## Can Codex use desktop apps on Windows with DeskHawk?

Not tested. `deskhawk skill --install codex` writes the skill to `~/.agents/skills/deskhawk/SKILL.md`. Codex runs shell commands in a sandbox, and that sandbox may stop a command from reaching the engine host. If a command ends with exit code 3, run `deskhawk serve` in a normal terminal, leave it open, and try again.

## Does it work with Cursor, Grok or other agents?

Any agent that can run a shell command and read its output can use DeskHawk. Print the skill with `deskhawk skill` and put the text where the agent reads its instructions. None of these has been tested.

## Does DeskHawk send screenshots to the AI?

Not by default. `see`, `find`, `act` and `wait` return text. `deskhawk look --out FILE.png` saves a picture to a file, only when the agent asks for it, and an agent could then open that file. Over [MCP](mcp.md), `look` returns the picture itself unless the agent asks for none.

## How is this different from computer use that works from screenshots?

A screenshot tool sends the model a picture and the model guesses where to click. DeskHawk reads the controls the app itself exposes, so the agent gets exact names, values, states and positions as text, and every action reports what it changed. Several steps can go in one call. Judging what a photo or a chart shows still needs a picture.

## What happens with apps that expose no controls, such as games?

On Windows, DeskHawk reads such a window from its live picture on the PC. Text recognition and colour reading run locally, and what they find becomes text lines the agent can click, scroll and type into. This was measured on the project's own painted window; no game has been tried. It is not implemented on macOS or Linux.

## Is there an MCP server?

Yes, as an option for apps without a shell, such as Claude Desktop: `deskhawk mcp`. The app starts it, and its eleven tools do what the commands do. It adds 8,929 bytes to a session. No real MCP app has been tried with it yet. See [DeskHawk over MCP](mcp.md) for the setup and for what is untested.

## Why are the command line and the skill the first choice?

They cost the agent less context. A skill adds one short description to a session, 275 characters here, and the rest loads only when the skill is used. Claude Code's documentation on costs says command-line tools use less context than MCP servers ([code.claude.com/docs/en/costs](https://code.claude.com/docs/en/costs), read 2026-12-23).

## Is DeskHawk safe? Does it send my screen anywhere?

The engine and the `deskhawk` command open no network connection and send no telemetry. `Ctrl+Alt+Shift+X` stops the engine: no step sends input after it. Only a Yes from the person at the PC lifts a stop through DeskHawk. DeskHawk does not ask before a step that sends or deletes something, unless you turn that on (see the next question). It is not a sandbox: an agent that can also run shell commands can do whatever your account can. See the [safety model](safety.md).

## Can it ask me before the agent sends or deletes something?

Yes, when you run `deskhawk confirm on`. It is off by default. A press on a control whose name says that it sends, deletes, pays or publishes then waits for your Yes in a box. It goes by names, so it cannot catch everything: not Enter in the text field of a chat app, not a button without a name, not Enter on an item of an open menu. It can also ask when nothing is at stake. It has been tested with a pretend desktop, and on a real one only by a CI job on Windows, with one button of the project's own test window. No person has seen the box. The [safety page](safety.md#the-question-before-a-risky-press) has the whole list.

## Can I see what the agent does?

Yes, on Windows. A badge at the top of the screen says who is acting and what the step does, DeskHawk's own pointer and an outline show where, and a tray icon has a "Stop" entry. See [presence](presence.md).

## How do I stop it?

Press `Ctrl+Alt+Shift+X`, or run `deskhawk stop`. The stop is written to disk and survives a restart of the engine host. `deskhawk resume` shows a Yes/No box to the person at the PC. No other DeskHawk command lifts a stop; a program running as you can delete the record ([safety model](safety.md#what-deskhawk-does-not-protect-against)).

## Can it click the Windows admin prompt?

No. Windows does not let a program with normal rights read or drive the User Account Control prompt, the lock screen, or windows of programs running as administrator. DeskHawk reports these as `no_access`, and the engine host refuses to run when it was elevated through User Account Control. Where User Account Control is turned off, an administrator's programs have full rights and the host does not refuse.

## Can I stop the agent from seeing my other windows?

Yes, with `deskhawk limit`. Run `deskhawk limit Calculator` yourself and the engine shows and touches only that app, for every agent: other windows are left out of every list and change list, and reading them, clicking them or typing into them is refused with `out_of_scope`. An agent can make the limit narrower but not wider; a wider limit, or `deskhawk limit --off`, needs your Yes in a box on the PC.

Two things to know. The limit is a file in DeskHawk's state folder. A running engine host keeps its limit when that file is deleted or widened, and logs it, but the file is not a lock: an agent with an unrestricted shell could stop the host and delete the file. So the limit holds for agents that reach the desktop through DeskHawk's commands. And an allowed terminal, file manager or browser gives an agent whatever that app can reach. The [safety page](safety.md#the-app-limit) lists every limit of the limit.

Separately, `--changes <window>` on a command only shortens what that reply lists. It is a convenience, not a permission.

## Does DeskHawk work on macOS or Linux?

Backends for both are in the source. CI builds them, runs their unit tests, and runs each against a real calculator app: the system Calculator on a hosted macOS runner, and a GTK calculator on a virtual X11 desktop. In both, DeskHawk read the buttons, pressed 7 × 6 = and read back 42, and kept to an app limit with a second app open. A third job runs the Linux backend in a headless Wayland session, where reading and the buttons' own actions work and real input and pictures answer `unsupported`. Each release has macOS and Linux programs. No person has reported using them on their own desktop yet. If you have a Mac or a Linux desktop, the [platforms page](platforms.md) says how to try them and report back.

## Is DeskHawk a Skydive alternative? Does it have voice control?

Not a full one. Skydive is OpenAI's own interface for controlling a computer with words. OpenAI's page says, in a note dated 2026-12-18, that it is available in the ChatGPT desktop app for Windows ([OpenAI](https://openai.com/index/meet-skydive/), read 2026-12-23). DeskHawk is a command-line tool that lets coding agents control desktop apps. Its voice mode, the [voice pilot](pilot.md), is experimental and has never been connected to a live provider.

## What is the difference between DeskHawk and agent-desktop?

Both are command-line tools that read the accessibility tree and return text instead of screenshots. [agent-desktop](https://github.com/vercel-labs/agent-desktop/tree/433a9ca3624e44ebdd56827e9b5017fb19803a32) returns JSON, installs with npm, has an MCP server and a C library, and documents macOS, Windows and Linux support ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md), read 2026-12-23). DeskHawk returns short lines of text that start with what changed in every window, reads windows without controls through local text recognition, and has an app limit that needs your Yes to widen. A search of agent-desktop's documents and source on 2026-12-23 found no app limit, stop key or text recognition, and its own FAQ says that it cannot see an app without an accessibility tree ([FAQ](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/docs/faq.md#L9)). More tools: [comparison](alternatives.md).

## Does it work with local models?

The command line does not care which model drives it. If your agent runs on a local model and can run shell commands, it can use DeskHawk. No local model has been tested.

## How many tokens does it use?

In one run on 2026-12-20, the replies of a four-command Calculator task came to an estimated 1,220 to 1,620 tokens, about as much as one 1280×800 screenshot (1,334, calculated). With the skill file, which is read once in a session, the estimate is 2,840 to 3,790. The commands the agent writes are not counted, and no tokenizer was run. The method is on the [benchmarks page](benchmarks.md#what-a-whole-task-costs-to-read).

## How fast is it?

On one Windows 11 PC, a `see` of a focused window with 395 elements took 1.490 ms at the median for calls in quick succession, most of them answered from memory. A `see` more than 100 ms after the last read reads the window again. The slowest calls took 21 to 646 ms, depending on the window. In the same test an `act invoke` took 142.085 ms including a 120 ms wait for the screen to settle (30 runs, 2026-12-18, a release build from before 0.1.6; not measured again for 0.2.0 or 0.2.1). The time a model takes to decide is not included. All numbers and conditions are on the [benchmarks page](benchmarks.md).

## What does it cost?

DeskHawk is free and open source under MIT OR Apache-2.0. The voice pilot needs your own key from a model provider, and that provider charges for its use.

## Is the Windows program signed?

No, and the macOS programs are not signed or notarised either. Each release lists SHA-256 checksums so you can check the download, and you can build the same programs from source. How: [Verify a download](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md#verify-a-download).
