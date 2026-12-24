---
title: DeskHawk in Claude Code
description: How to add DeskHawk to Claude Code as a skill or as an MCP server, one request to try, and what was tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Claude Code

Last updated: 2026-12-24.

**Status:** tested on 2026-12-24 with Claude Code 2.1.358 on Ubuntu 24.04 (x86-64), with a debug build of the code after 0.2.1, which still calls itself 0.2.1, and the built-in fake desktop behind it: the MCP server was added with the command below and connected. No request went to a model in that test. **Not on record:** its list of the server's tools and its list of skills, because both need a session, and a session needs a sign-in. The maintainer reports that the Code tab of the Claude desktop app used the skill on Windows 11; no log is published: see [test status](../status.md#claude-code). **Not tested:** Claude Code in a terminal on Windows or macOS, and a model calling the MCP tools.

Claude Code has a shell, so the skill is the main way in. It costs fewer tokens than MCP.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Claude Code: `curl -fsSL https://claude.ai/install.sh | bash` on macOS and Linux, `irm https://claude.ai/install.ps1 | iex` in PowerShell on Windows, or `npm install -g @anthropic-ai/claude-code` ([setup](https://code.claude.com/docs/en/setup), read 2026-12-24).

## The skill

```
deskhawk skill --install claude
```

This writes `~/.claude/skills/deskhawk/SKILL.md`, the folder Claude Code reads personal skills from ([skills](https://code.claude.com/docs/en/skills), read 2026-12-24). A different file already there is kept unless you add `--force`. Add `--prefer` to put one marked line into `~/.claude/CLAUDE.md` that tells Claude to use the skill for desktop apps; `--no-prefer` takes it out again. When `CLAUDE_CONFIG_DIR` is set, the file is `CLAUDE.md` in that folder, as [Claude Code's page on memory](https://code.claude.com/docs/en/memory) says (read 2026-12-24); DeskHawk 0.2.1 does not follow that variable yet. The skill's `allowed-tools` list lets the reading and acting commands run without a question each time; Claude Code treats that list as approval ahead, not as a limit ([skills](https://code.claude.com/docs/en/skills)). More: [Claude Code on Windows](../claude-code-windows.md).

## MCP

Only needed where you want tools in place of commands.

```
claude mcp add --scope user deskhawk -- deskhawk mcp
```

This adds the entry below to `~/.claude.json` for all your projects. Without `--scope user` the server is added for the current project only ([MCP](https://code.claude.com/docs/en/mcp), read 2026-12-24).

```json
"deskhawk": {
  "type": "stdio",
  "command": "deskhawk",
  "args": ["mcp"],
  "env": {}
}
```

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

## Try it

Open the Calculator yourself. To keep the agent to that one app, run `deskhawk limit Calculator` in a terminal first. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

- The skill: type `/skills` in a session. The list should have `deskhawk`.
- MCP: run `claude mcp list` in a folder you have trusted. It should print `deskhawk: deskhawk mcp - ✔ Connected`. In a session, `/mcp` should show the server and its eleven tools.
- The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## What was checked

On 2026-12-24, in an empty test folder with its own home folder, without a model key:

| Step | Result |
|---|---|
| `claude mcp add --scope user deskhawk -- deskhawk mcp` | `Added stdio MCP server deskhawk with command: deskhawk mcp to user config` |
| `claude mcp list`, before the folder was trusted | `Not checked (folder not trusted; ...)`: run `claude` in the folder once and answer its question |
| `claude mcp list`, after the test had marked the folder as trusted | `deskhawk: deskhawk mcp - ✔ Connected` |
| `/mcp` and `/skills` in a session | not on record: a session was not used, because it needs a sign-in |

The server marks seven of its tools as read-only: see, windows, find, wait, look, apps and status.

Back to [all agent programs](../agents.md).
