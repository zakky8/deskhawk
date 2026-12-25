---
title: Control Windows desktop apps from Claude Code
description: How to let Claude Code control Windows desktop apps with a command-line tool that reads controls as text. Setup, an example, and what is untested.
last_modified_at: 2026-12-25
---

# How to let Claude Code control Windows desktop apps

Last updated: 2026-12-25.

Install DeskHawk, run `deskhawk skill --install claude`, start a new session and ask Claude to use deskhawk for something in a desktop app. Claude then runs `deskhawk` commands that read the app's controls as text and act on them, with no screenshot needed at each step.

**What is tested:** Claude in the Claude desktop app (Code tab), on Windows 11, as the maintainer reports; no log is published. **What is not:** Claude Code in a terminal with a model. Without one, version 2.1.358 connected to `deskhawk mcp` on Linux on 2026-12-24 ([details](agents/claude-code.md#what-was-checked)). If you try it in a terminal, please [tell us what happened](https://github.com/zakky8/deskhawk/issues).

## Does Claude Code have its own computer use on Windows?

In the Claude desktop app, yes. In the terminal, no: Claude Code's documentation says computer use there needs macOS, and sends Windows users to the desktop app ([source](https://code.claude.com/docs/en/computer-use), read 2026-12-23).

## Set it up

1. Install DeskHawk. Press the Windows key, type `powershell` and press Enter. That opens PowerShell, a terminal: a window for typed commands. Paste this line there and press Enter. It downloads the latest release, checks it against its checksum and installs it:

   ```powershell
   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
   ```

   When it worked, its last two lines begin with `Next: 'deskhawk demo'` and `Then: 'deskhawk skill --install claude'`. [Other ways to install](install.md) include Scoop, cargo and building from source.

2. Open a new terminal, so that `deskhawk` is on the PATH (the list of folders where Windows looks for commands), and install the skill. If you use the Claude desktop app, quit it completely and start it again, so that it finds the new PATH too.

   ```
   deskhawk skill --install claude
   ```

   It writes one file, `~/.claude/skills/deskhawk/SKILL.md`, and prints `wrote` and its path. `~` is your user folder, `%USERPROFILE%`. The file teaches Claude the commands.

3. Start a new Claude Code session, in the desktop app in the Code tab, and ask for [the example below](#example-work-out-127-times-46-in-calculator).

To check DeskHawk by hand, run `deskhawk status` in a terminal: its first line should end in `ready`, or in `paused` when you have just typed. `deskhawk see` prints the controls of the window in front, one on each line. `deskhawk demo` works out a sum in Calculator without an agent ([what each one shows](install.md#check-that-it-works)).

## Does Claude ask me before each step?

Not for the commands that read and act. The skill has an `allowed-tools` line that lets Claude run nine commands without Claude Code's own question: `deskhawk see`, `windows`, `find`, `act`, `wait`, `look`, `displays`, `status` and `stop`. With `deskhawk act` Claude can click and type in every app you have open, a terminal window among them. DeskHawk does not ask you before a step that sends, deletes or buys something, unless you run `deskhawk confirm on`. Then it asks before a press on a control with such a name, and [misses some](safety.md#the-question-before-a-risky-press), such as Enter in a chat field. The skill tells Claude to ask you first, which is advice and not a lock. If that is too much, set an [app limit](#can-i-keep-claude-inside-one-app), or take the `deskhawk act` line out of the skill file.

The line approves commands in Claude Code's Bash tool. On Windows Claude Code can run a command in PowerShell instead, and may then ask you; that has not been tried.

## Example: work out 127 times 46 in Calculator

Ask:

> Use deskhawk to open Calculator and work out 127 times 46.

The maintainer reports a test on 2026-12-18 with Claude in the Claude desktop app (Code tab), for which no transcript is published: a fresh agent loaded the skill, ran four `deskhawk` commands, read `Display is 5,842` and closed Calculator. The run took about 22 seconds, the model's own time included.

A scripted run of a similar task on 2026-12-20 took 4 commands and 4,863 bytes of replies. That is an estimated 1,220 to 1,620 tokens (the pieces of text a model counts), about what one screenshot costs. The skill file, read once in a session, is not counted; with it the estimate is 2,840 to 3,790 tokens, two to three times one 1280×800 screenshot ([how this was worked out](benchmarks.md#what-a-whole-task-costs-to-read)).

## Why does Claude use its own tool instead?

With the skill installed and a request that did not name DeskHawk, Claude chose its built-in computer-use tool in 2 of 2 runs on 2026-12-18 ([status](status.md#claude-code)). There are two ways around that:

- Say "use deskhawk" in the request.
- Run `deskhawk skill --install claude --prefer`. It adds one line, between two marker comments, to your `~/.claude/CLAUDE.md` that tells Claude to use the skill for desktop apps. With that line given to the agent, a plain request worked in 1 of 1 run on the same day. `--no-prefer` takes it out.

## Can I keep Claude inside one app?

Yes. Run `deskhawk limit Calculator` yourself with Calculator open. DeskHawk then shows and touches only that app, and widening the limit needs your Yes in a box on the PC. To see that it holds for Claude too, ask Claude to run `deskhawk limit`: it prints the limit in force. The limit is kept in your profile folder, which an engine inside the desktop app and one outside it both see; that was measured with test files, not yet with DeskHawk itself. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. The [safety page](safety.md#the-app-limit) says what else it does not cover. `Ctrl+Alt+Shift+X` stops the engine: no step sends input after it.

## When is the built-in tool the better choice?

- When the task needs a judgement about a picture, such as a photo, a chart or a layout.
- When you want something that comes with the app and needs no install.

Other tools for the same job: [computer use tools compared](alternatives.md).

## Does it work in the chat of Claude Desktop, without the Code tab?

Not tested. The program has an optional [MCP server](mcp.md), `deskhawk mcp`, for apps without a shell. It has not been tried with Claude Desktop.
