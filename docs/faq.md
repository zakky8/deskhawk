---
title: "FAQ: AI agents and Windows desktop apps"
description: Short answers about what DeskHawk is, how to use it from Claude Code and Codex, what it sends, how fast it is and what it cannot do.
last_modified_at: 2026-12-25
---

# DeskHawk questions and answers

Last updated: 2026-12-25.

## What is DeskHawk?

DeskHawk is an open-source computer use tool for AI agents on Windows. It reads apps as text, clicks and types, and reports what changed after each step. It is built and tested on Windows 11. macOS has run in CI only, Linux in CI and on virtual displays. [Install it](install.md) with one line in PowerShell.

## Which DeskHawk is this?

The open-source program in the GitHub repository [zakky8/deskhawk](https://github.com/zakky8/deskhawk). You install it on your own PC and run it as the command `deskhawk`. It is not a website you sign in to and not a company. Other products and companies use the same name or one close to it; these pages are only about this program.

## How can an AI agent control Windows desktop apps?

Give it a tool that can read a window and act on it. With DeskHawk the agent runs `deskhawk see` to get the buttons and fields of a window as text, then `deskhawk act` to click or type, and reads what changed in the reply. An agent with a shell uses the command; for an app without one there is an [MCP server](mcp.md). Only Claude in the Claude desktop app (Code tab) has been tried with a model, as the maintainer reports; no log is published.

## Is there a free, open-source way for an AI agent to control Windows apps?

Yes. DeskHawk is free and open source under MIT OR Apache-2.0, and your agent runs it as a command. Other open-source choices for a coding agent on Windows include agent-desktop, Windows-MCP and Cua Driver. The comparison page also covers OpenAI Skydive, which is not open source, and Freefall, Opensky and DeskDive. None of these other tools was run for that comparison.

| Tool | Choose it when |
|---|---|
| DeskHawk | Your agent has a shell, you work on Windows, and you want an app limit that agents can narrow but only you can widen |
| agent-desktop | You want an npm install, a C library, or documented macOS and Linux support |
| Windows-MCP | Your agent speaks only MCP, or you want the MCP server to run PowerShell too |
| Cua Driver | You need macOS or Linux today |
| Freefall | You want a voice assistant on an Apple silicon Mac |
| Opensky | You want a complete assistant with voice and signed installers |
| DeskDive | You are on Linux |

Sources and dates for each tool: [comparison](alternatives.md).

## How do I give Claude Code control of my Windows PC?

Install DeskHawk, then run `deskhawk skill --install claude`. That writes a skill file to `~/.claude/skills/deskhawk/SKILL.md`. In a new Claude Code session, ask for something in a desktop app; Claude Code loads the skill and runs `deskhawk` commands in its shell. The maintainer reports (no transcript is published) that in a test with Claude in the Claude desktop app (Code tab), a fresh agent with the skill installed finished a Calculator task in four commands when the request named DeskHawk. When the request did not name it, the agent chose Claude's built-in computer-use tool, so say "use deskhawk" there, or run `deskhawk skill --install claude --prefer`, which adds one standing line, between two marker comments, to your `~/.claude/CLAUDE.md` telling Claude to use the skill for desktop apps (`--no-prefer` takes it out). With that line given to the agent, a plain request worked in 1 of 1 run. Claude Code in a terminal has not been tested with a model. Step by step: [Claude Code on Windows](claude-code-windows.md).

## Can Codex control Windows desktop apps with DeskHawk, also from WSL, VS Code or a remote session?

Not tested on Windows, neither with Codex nor from WSL, VS Code or a remote session. There is a skill for Codex: `deskhawk skill --install codex` writes it to `~/.agents/skills/deskhawk/SKILL.md`. The maintainer reports that one agent has used DeskHawk so far, Claude in the Claude desktop app (Code tab), on Windows 11; no log is published.

| Where | State |
|---|---|
| Codex | Not tested on Windows. It runs shell commands in a sandbox, which may stop a command from reaching the engine host. If a command ends with exit code 3, read its message; where it says to run `deskhawk serve`, do that in a normal terminal, leave it open, and try again. On Linux its default sandbox blocks the commands, and that does not help: see [the Codex page](agents/codex.md#on-linux-the-default-sandbox-blocks-the-commands) |
| WSL (Linux inside Windows) | Not tested |
| VS Code | Not tested |
| Remote session | Not tested. On Windows, input that a remote-control tool sends as software does not count as yours, so the agent does not wait for it. Use the stop key then |

More: [test status](status.md#codex) and [the pause while you work](safety.md#what-the-person-at-the-pc-controls).

## Does it work with Cursor, Grok or other agents?

Any agent that can run a shell command and read its output can use DeskHawk. Print the skill with `deskhawk skill` and put the text where the agent reads its instructions. No model has used DeskHawk through any of these. Eight agent programs were set up with it on Linux and checked without a model; each program has a page: [agent programs](agents.md).

## Does DeskHawk send screenshots to the AI?

Not by default. `see`, `find`, `act` and `wait` return text. `deskhawk look --out FILE.png` saves a picture to a file, only when the agent asks for it, and an agent could then open that file. Over [MCP](mcp.md), `look` returns the picture itself unless the agent asks for none.

## How does the accessibility tree compare with screenshots?

The accessibility tree is the list of controls that an app gives to screen readers, so an agent gets exact names, values, states and places as text. A screenshot shows everything that is visible, but the model must find the controls in the picture. DeskHawk reads the tree, and each reply says what changed.

| <span class="sr-only">What is compared</span> | Accessibility tree, as DeskHawk reads it | Screenshot |
|---|---|---|
| Shows | Buttons, fields, text and values that the app lists | All that is visible, also photos, charts and layout |
| Does not show | What a photo or a chart shows, and what the app draws but does not list | Names, values and states as text: the model reads them from the picture |
| Costs to read | The replies of a four-command Calculator task: an estimated 1,220 to 1,620 tokens, and 2,840 to 3,790 with the skill file | One 1280×800 picture: 1,334 tokens, calculated. No screenshot tool was run |

When the agent needs a picture, it can take one with [`deskhawk look`](commands.md#deskhawk-look). How the numbers were made: [benchmarks](benchmarks.md#what-a-whole-task-costs-to-read).

## What about apps without accessibility controls, such as games?

On Windows, DeskHawk reads a window without controls from its live picture on the PC. Text recognition and colour reading run locally, and what they find becomes lines of text that the agent can click, hover over, drag, scroll and type into. Reading and a click were measured on the project's own painted window; no game has been tried.

Without a text recogniser on the PC, these items have no names. [The question before a risky press](safety.md#the-question-before-a-risky-press) does not look at them. macOS and Linux do not have this. More: [picture items](commands.md#picture-items).

## Is there an MCP server?

Yes, as an option for apps without a shell, such as Claude Desktop: `deskhawk mcp`. The app starts it, and its eleven tools do what the commands do. It adds 8,929 bytes to a session. Six agent programs have started it on Linux, with no model behind them, and no model has used it through a real app yet. See [DeskHawk over MCP](mcp.md) for the setup and for what is untested.

## Why are the command line and the skill the first choice?

They cost the agent less context. A skill adds one short description to a session, 275 characters here, and the rest loads only when the skill is used. Claude Code's documentation on costs says command-line tools use less context than MCP servers ([code.claude.com/docs/en/costs](https://code.claude.com/docs/en/costs), read 2026-12-23).

## Is it safe to let an AI agent control my PC, and what can it see?

Not without risk: through DeskHawk an agent has the same reach on your desktop that you have with a mouse and keyboard. It can read your open windows, unless you set an app limit, and what it reads can go to its model's provider. DeskHawk is not a sandbox: an agent with a shell can do whatever your account can.

| Part | What to know |
|---|---|
| Stop key | After `Ctrl+Alt+Shift+X` no step sends input. CI jobs pressed it; no person has in a test |
| App limit | With Calculator open, `deskhawk limit Calculator` keeps DeskHawk's own steps in that app. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. |
| What is read | Titles of windows, names and values of controls, and text on the screen. Fields marked as password fields are listed without their values. The agent can also take a picture with `deskhawk look`, list the installed programs, and read the clipboard after your Yes. The key `ctrl+v` can paste the clipboard into a field without a question, and the agent can read it there |
| What is sent | The engine and the `deskhawk` command open no network connection and send no telemetry. Your agent can send what it reads to its provider |
| Sending and deleting | DeskHawk does not ask you first, unless you turn that on (see the next question) |
| Not tested | No person has seen the question boxes of this version on a real screen |

More: [safety model](safety.md) and [privacy](privacy.md).

## Can it ask me before the agent sends or deletes something?

Yes, when you run `deskhawk confirm on`. It is off by default. A press on a control whose name says that it sends, deletes, pays or publishes then waits for your Yes in a box. It goes by names, so it cannot catch everything: not Enter in the text field of a chat app, not a button without a name, not Enter on an item of an open menu. It can also ask when nothing is at stake. It has been tested with a pretend desktop, and on a real one only by a CI job on Windows, with one button of the project's own test window. No person has seen the box. The [safety page](safety.md#the-question-before-a-risky-press) has the whole list.

## Can I see what the agent does?

Yes, on Windows. A badge at the top of the screen says who is acting and what the step does, DeskHawk's own pointer and an outline show where, and a tray icon has a "Stop" entry. See [presence](presence.md).

## How do I stop it, or switch it off for good?

Press `Ctrl+Alt+Shift+X`, or run `deskhawk stop`: no step sends input after it. The stop is written to disk and survives a restart of the engine host. To lift it, run `deskhawk resume` and answer Yes in the box; no other DeskHawk command lifts it. To switch DeskHawk off for good, remove it in this order:

| Step | What to do on Windows |
|---|---|
| 1. Take out the standing line, if you used `--prefer` | `deskhawk skill --install claude --no-prefer --force` (or with `codex`, `gemini` or `copilot`). `--force` replaces the installed skill file, also one that you have edited |
| 2. End the engine host | `deskhawk serve --shutdown` |
| 3. Remove the program | With the install script: delete `%LOCALAPPDATA%\Programs\DeskHawk` and take it out of your user `PATH`. With Scoop: `scoop uninstall deskhawk` |
| 4. Remove the skill | Delete `~/.claude/skills/deskhawk` (Claude Code), `~/.agents/skills/deskhawk` (Codex and `--install agents`), `~/.gemini/skills/deskhawk` (Gemini CLI) or `~/.copilot/skills/deskhawk` (GitHub Copilot CLI) |
| 5. Delete the records | Delete `%USERPROFILE%\.deskhawk`. If you used 0.1.6 or older on Windows, delete [the old folder](privacy.md#what-it-keeps-on-your-pc) too. This also removes a stop or an app limit |

If another program holds the stop key, `deskhawk status` says so. A program running as you can delete the record of a stop ([safety model](safety.md#what-deskhawk-does-not-protect-against)). More, also for other systems: [uninstall](install.md#uninstall).

## Can it click the Windows admin prompt?

No. Windows does not let a program with normal rights read or drive the User Account Control prompt, the lock screen, or windows of programs running as administrator. DeskHawk reports these as `no_access`, and the engine host refuses to run when it was elevated through User Account Control. Where User Account Control is turned off, an administrator's programs have full rights and the host does not refuse.

## Can I stop the agent from seeing my other windows?

Yes, with `deskhawk limit`. Run `deskhawk limit Calculator` yourself and the engine shows and touches only that app, for every agent: other windows are left out of every list and change list, and reading them, clicking them or typing into them is refused with `out_of_scope`. An agent can make the limit narrower but not wider; a wider limit, or `deskhawk limit --off`, needs your Yes in a box on the PC.

Two things to know. The limit is a file in DeskHawk's state folder. A running engine host keeps its limit when that file is deleted or widened, and logs it, but the file is not a lock: an agent with an unrestricted shell could stop the host and delete the file. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. And an allowed terminal, file manager or browser gives an agent whatever that app can reach. The [safety page](safety.md#the-app-limit) lists every limit of the limit.

Separately, `--changes <window>` on a command only shortens what that reply lists. It is a convenience, not a permission.

## Does DeskHawk work on macOS or Linux?

Backends for both are in the source. CI builds them, runs their unit tests, and runs each against a real calculator app: the system Calculator on a hosted macOS runner, and a GTK calculator on a virtual X11 desktop. In both, DeskHawk read the buttons, pressed 7 × 6 = and read back 42, and kept to an app limit with a second app open. A third job runs the Linux backend in a headless Wayland session, where reading and the buttons' own actions work and real input and pictures answer `unsupported`. Each release has macOS and Linux programs. No person has reported using them on their own desktop yet. If you have a Mac or a Linux desktop, the [platforms page](platforms.md) says how to try them and report back.

## Is DeskHawk a Skydive alternative? Does it have voice control?

Not a full one. Skydive is OpenAI's own interface for controlling a computer with words. OpenAI's page says that it is in the ChatGPT desktop app for macOS and, by a note dated 2026-12-18, for Windows ([OpenAI](https://openai.com/index/meet-skydive/), read 2026-12-25). DeskHawk is a command-line tool that lets coding agents control desktop apps. Its voice mode, the [voice pilot](pilot.md), is experimental and has never been connected to a live provider.

## What is the difference between DeskHawk and agent-desktop?

Both are command-line tools that read the accessibility tree and return text instead of screenshots. [agent-desktop](https://github.com/vercel-labs/agent-desktop/tree/433a9ca3624e44ebdd56827e9b5017fb19803a32) returns JSON, installs with npm, has an MCP server and a C library, and documents macOS, Windows and Linux support ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md), read 2026-12-23). DeskHawk returns short lines of text that start with what changed in every window, reads windows without controls through local text recognition, and has an app limit that needs your Yes to widen. A search of agent-desktop's documents and source on 2026-12-23 found no app limit, stop key or text recognition, and its own FAQ says that it cannot see an app without an accessibility tree ([FAQ](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/docs/faq.md?plain=1#L9)). More tools: [comparison](alternatives.md).

## Does it work with local models?

The command line does not care which model drives it. If your agent runs on a local model and can run shell commands, it can use DeskHawk. No local model has been tested.

## How many tokens does it use?

In one run on 2026-12-20, the replies of a four-command Calculator task came to an estimated 1,220 to 1,620 tokens, about as much as one 1280×800 screenshot (1,334, calculated). With the skill file, which is read once in a session, the estimate is 2,840 to 3,790. The commands the agent writes are not counted, and no tokenizer was run. The method is on the [benchmarks page](benchmarks.md#what-a-whole-task-costs-to-read).

## How fast is it?

On one Windows 11 PC, a `see` of a focused window with 395 elements took 1.490 ms at the median for calls in quick succession, most of them answered from memory. A `see` more than 100 ms after the last read reads the window again. The slowest calls took 21 to 646 ms, depending on the window. In the same test an `act invoke` took 142.085 ms including a 120 ms wait for the screen to settle (30 runs, 2026-12-18, a release build from before 0.1.6; not measured again for 0.2.0, 0.2.1 or 0.2.2). The time a model takes to decide is not included. All numbers and conditions are on the [benchmarks page](benchmarks.md).

## What does it cost?

DeskHawk is free and open source under MIT OR Apache-2.0. The voice pilot needs your own key from a model provider, and that provider charges for its use.

## Is the Windows program signed?

No, and the macOS programs are not signed or notarised either. Each release lists SHA-256 checksums so you can check the download, and you can build the same programs from source. How: [Verify a download](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md#verify-a-download).
