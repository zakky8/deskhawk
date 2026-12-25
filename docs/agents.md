---
title: Use DeskHawk from your agent program
description: One page per agent program on how to plug DeskHawk in, by shell commands, a skill or instruction file, or MCP, with what was tested on which date.
last_modified_at: 2026-12-25
---

# Use DeskHawk from your agent program

Last updated: 2026-12-25.

DeskHawk gives an agent eyes and hands for desktop apps. It has three ways in, and an agent program needs only one of them:

- **Shell commands.** An agent that can run a terminal command can run `deskhawk see` and `deskhawk act`. Nothing has to be set up in the agent program.
- **A skill or instruction file.** A short text that teaches the agent those commands. `deskhawk skill` prints it and can install it.
- **MCP.** `deskhawk mcp` is an MCP server on standard input and output with eleven tools, for a program without a shell. It costs more tokens than the commands.

**What is tested:** on 2026-12-24, on one Linux system, eight agent programs were set up with DeskHawk as their pages say, without a model. Six of them started `deskhawk mcp` and finished the MCP handshake, one only under a condition that its page names. Two of the six, Codex and GitHub Copilot CLI, also listed its eleven tools. The other two, goose and Cline, listed the skill and showed the server's entry; they did not start the server. **What is not:** a model using DeskHawk through any of them. No model key was used and nobody signed in, so no model called a tool in these tests. The maintainer reports that Claude Code's desktop app used the skill on Windows 11; no log is published: see [test status](status.md#claude-code).

## The programs

| Program | Shell commands | Instruction or skill file | MCP | Tested how and when |
|---|---|---|---|---|
| [Claude Code](agents/claude-code.md) | Yes | `deskhawk skill --install claude`: `~/.claude/skills/`, with `--prefer` a line in `~/.claude/CLAUDE.md` | `claude mcp add --scope user deskhawk -- deskhawk mcp` | 2026-12-24, version 2.1.358, Linux: server connected. Its tool list and the skill: not on record |
| [Claude Desktop](agents/claude-desktop.md) | No | None on disk | `claude_desktop_config.json`, opened from the app's settings | Not tested |
| [Codex](agents/codex.md) | Yes. On Linux its default sandbox blocks them | `deskhawk skill --install codex`: `~/.agents/skills/`, with `--prefer` a line in `~/.codex/AGENTS.md` | `codex mcp add deskhawk -- deskhawk mcp` | 2026-12-24, version 0.180.0, Linux: server added, eleven tools listed, skill listed, sandbox checked |
| [Gemini CLI](agents/gemini-cli.md) | Yes | `deskhawk skill --install gemini`: `~/.gemini/skills/`, with `--prefer` a line in `~/.gemini/GEMINI.md` | `gemini mcp add --scope user deskhawk deskhawk mcp` | 2026-12-24, version 0.74.1, Linux: server connected, skill listed. Its tool list: not tested |
| [GitHub Copilot CLI](agents/copilot-cli.md) | Yes | `deskhawk skill --install copilot`: `~/.copilot/skills/`, with `--prefer` a line in `~/.copilot/copilot-instructions.md` | `copilot mcp add deskhawk -- deskhawk mcp` | 2026-12-24, version 1.0.129, Linux: server connected, eleven tools listed, skill and instructions listed. See its page for one condition |
| [VS Code with GitHub Copilot](agents/vscode-copilot.md) | Yes | The same two files as Copilot CLI | `~/.copilot/mcp-config.json`, or `.mcp.json` in a project | Not tested in VS Code |
| [Cursor](agents/cursor.md) | Yes | `AGENTS.md` in a project | `~/.cursor/mcp.json` | Not tested |
| [Windsurf (Devin Desktop)](agents/windsurf.md) | Yes | `AGENTS.md` in a project, not confirmed | `mcp_config.json`, opened from the app | Not tested |
| [Cline](agents/cline.md) | Yes | `~/.cline/skills/`, or `deskhawk skill --install agents` | The file behind **Configure MCP Servers**, or `cline mcp add deskhawk --yes -- deskhawk mcp` | 2026-12-24, version 3.0.77 on the command line, Linux: the program lists the skill and shows the server's entry; it did not start the server |
| [Continue](agents/continue.md) | Yes, in agent mode | A file in `.continue/rules/` of a project | `~/.continue/config.yaml` | Not tested |
| [Zed](agents/zed.md) | Yes. Its sandbox may block them | `deskhawk skill --install agents`: `~/.agents/skills/` | `context_servers` in `settings.json` | Not tested |
| [goose](agents/goose.md) | Yes | `deskhawk skill --install agents`: `~/.agents/skills/` | `goose session --with-extension "deskhawk mcp"`, or `~/.config/goose/config.yaml` | 2026-12-24, version 1.64.0, Linux: the program lists the skill and shows the server's entry; it did not start the server |
| [opencode](agents/opencode.md) | Yes | `deskhawk skill --install agents`: `~/.agents/skills/` | `opencode mcp add deskhawk --global -- deskhawk mcp` | 2026-12-24, version 2.6.7, Linux: server connected; its service lists the skill. Its tool list: not tested |
| [Qwen Code](agents/qwen-code.md) | Yes | `deskhawk skill --install agents`: `~/.agents/skills/` | `qwen mcp add deskhawk deskhawk mcp` | 2026-12-24, version 0.31.1, Linux: server connected. Its tool list and the skill: not tested |

The words `gemini`, `copilot` and `agents` of `deskhawk skill --install` are new in 0.2.2. With 0.2.1, `deskhawk skill --dir FOLDER` with the folder of the row writes the same file.

Every test in the table ran on Ubuntu 24.04 (x86-64) with a debug build of the code after 0.2.1, which still called itself 0.2.1, in front of the built-in fake desktop, which has a few made-up windows and no real app. "Connected" means that the program started `deskhawk mcp` and finished the MCP handshake with it. "Tools listed" means that the program itself showed the names of the eleven tools. The pages have the main commands and what they printed; [the record](https://github.com/zakky8/deskhawk/blob/main/records/2026-12-24-agent-programs-linux.md) has every command with its output, and some runs with 0.2.1 itself.

The build of the code after 0.2.1 in that record is older than release 0.2.2. It was made from commit `46676e8`, on a work branch, and that commit is not in the history of this code. The program has changed since, and no record of these agent programs covers that. The [changelog](https://github.com/zakky8/deskhawk/blob/main/CHANGELOG.md) has all changes and names the runs there are. Five of them are about how a command and the engine host meet:

- No engine host hands `DESKHAWK_PIPE` on to the programs it opens. On macOS and Linux a command that starts a host under its default name tells it that name as an argument.
- `deskhawk stop` puts the stop on record before it asks any host. It waits for the disk half a second at most before it asks the first host, and when the system has no thread for the writing, the stop is written last, after the hosts were asked. It says so when it cannot record the stop, and counts only an answer that says that the engine is stopped. When nobody is found, it says `no engine host was found` in place of `no engine host is running`.
- `deskhawk stop` takes about 10 seconds at most when a host does not answer.
- On macOS and Linux a look at one socket takes at most a second when a command works out the name of its host, or a stop the names of the others, so a socket that does not take the connection keeps a stop from no other host.
- A command takes no line of more than 4 MiB from an engine host as a greeting or as the answer to a stop, and none of more than 512 MiB as any other answer. `deskhawk mcp` passes on no line of more than 64 MiB.

So the part "Two engine hosts" of the record shows the older `stop`.

## What the tests found

- **Codex on Linux, the commands:** with Codex's default sandbox a `deskhawk` command cannot reach the engine host, and that includes `deskhawk stop`. The sandbox refused all three connections to a socket file that were tried, so starting the host in another terminal does not help. [Details](agents/codex.md#on-linux-the-default-sandbox-blocks-the-commands).
- **Codex on Linux, MCP:** Codex hands an MCP server neither `XDG_RUNTIME_DIR` nor `XDG_SESSION_ID`, which DeskHawk 0.2.1 uses to find the engine host of a desktop session. [Details](agents/codex.md#on-a-linux-desktop).
- **GitHub Copilot CLI:** when the terminal has no `TMPDIR`, it starts an MCP server with a temporary folder of its own. On a system without `XDG_RUNTIME_DIR`, a server of DeskHawk 0.2.1 then looks for the engine host in the wrong place. [Details and a way around it](agents/copilot-cli.md#the-temporary-folder).
- **opencode:** `opencode mcp list` says that no server is configured for a few seconds after a server was added.

The second and the third come from the fact that DeskHawk 0.2.1 works out the place of the engine host's socket on Linux and macOS from variables that a program can change or leave out. Since 0.2.2 DeskHawk takes the place from the system: with a build of the code after 0.2.1, the same day and on the same system, Copilot CLI connected in the case that had failed, and a server that Codex started reached the host of a terminal's session. The folder is still checked as before: a real directory, owned by this user, closed to everyone else. The code of `main` at commit `176d424` also ran with real apps on GitHub's hosted machines: the workflow "macOS desktop" passed with the system Calculator on 2026-12-25 ([run](https://github.com/zakky8/deskhawk/actions/runs/51687443047)), and the workflow "Linux desktop" passed with a GTK app on X11 and with one on Wayland on 2026-12-24 ([run](https://github.com/zakky8/deskhawk/actions/runs/51687442915)). The socket was in a folder under the system's temporary folder for the user on macOS and under `/run/user/<user id>` on Linux, also on Wayland, where the run's script had set `XDG_RUNTIME_DIR` to a new folder ([script](https://github.com/zakky8/deskhawk/blob/main/.github/scripts/linux-wayland.sh)). Those runs did not call `deskhawk stop` (the stop tried there was the stop key), did not change `TMPDIR` on macOS and did not cover the rule about `XDG_SESSION_ID`. With the fake desktop, two temporary folders led to one host ([record](https://github.com/zakky8/deskhawk/blob/main/records/2026-12-24-agent-programs-linux.md)). A stop of a host whose socket is in another folder has automatic tests with that desktop, and no run is on record. No agent program was part of the two hosted runs.

The first is the sandbox doing what it is for, and DeskHawk will not go around it. Since 0.2.2 the message is another one: it names the sandbox and the socket's path, where 0.2.1 tells you to run `deskhawk serve`. A `deskhawk stop` that is refused there also tries to write the stop to the state folder. With default settings the sandbox does not let it: `Read-only file system`.

One case is still open. A process that was told its login session does not look for a host that a process without one started under the name `main`. When an MCP server from Codex starts the host first and a terminal comes second, there would be two hosts by the rules for the socket's name; this was not run.

## Any other agent

If the program can run terminal commands, it needs nothing but the text of the skill:

- `deskhawk skill` prints it. Put it where the program reads its standing instructions.
- `deskhawk skill --install agents` writes it to `~/.agents/skills/deskhawk/SKILL.md`. That folder is shared: the documentation of Codex, Gemini CLI, GitHub Copilot CLI, Zed, goose, opencode and Qwen Code names it as a place they read personal skills from, and Codex, Gemini CLI, GitHub Copilot CLI, goose and opencode found the skill there in the tests of 2026-12-24.
- `deskhawk skill --dir FOLDER` writes `FOLDER/deskhawk/SKILL.md`.

None of these replaces a different file that is already there unless you add `--force`. More: [the command reference](commands.md#skill).

If the program has no shell, add `deskhawk mcp` as a local MCP server over stdio. The entry most programs take is on [the MCP page](mcp.md#set-it-up).

## Two test clients

Two programs that are made for testing MCP servers have talked to `deskhawk mcp` too, on the same system:

- The official MCP client for Python, package `mcp` 2.4.1, through the script [mcp_conformance.py](https://github.com/zakky8/deskhawk/blob/main/.github/scripts/mcp_conformance.py): on 2026-12-24 all its 200 checks passed, twice, on a debug build of the tag `v0.2.1`, and once on the code after it. More: [the check with the official client](mcp.md#has-it-been-checked-with-an-official-mcp-client).
- The MCP Inspector 2.20.0, in its command line mode: it listed the eleven tools and called all eleven; `clipboard` was refused, because nobody can be asked on the fake desktop. Its check of the tool schemas gave no error and one warning: the argument `target` of the tool `look` says in its description what it takes, but names no type, because it takes either a word or an object.

## Programs without a page

These are left out. Where no other reason is given, we have no vendor page to take the lines from:

- **Roo Code:** its README says that the extension was shut down on May 15th ([notice](https://github.com/RooCodeInc/Roo-Code#readme)).
- **Amazon Q Developer CLI:** its README says that the open source project is no longer actively maintained and that the program is now Kiro CLI, a closed-source product ([notice](https://github.com/aws/amazon-q-developer-cli#readme)).
- **JetBrains AI Assistant and Junie, LM Studio, Amp.**
- **Antigravity CLI:** named in Gemini CLI's README as the program for plans other than enterprise ones.
- **The Grok Build terminal program and Devin CLI:** relatives of Cursor and Windsurf.

## Tell us how it went

If you try one of these programs, please [open an issue](https://github.com/zakky8/deskhawk/issues) with the program, its version, your system and what happened, also when it worked. That is how a "not tested" on this page turns into a date.
