---
title: DeskHawk in Qwen Code
description: How to add DeskHawk to Qwen Code as an MCP server or as a skill, one request to try, and what was tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Qwen Code

Last updated: 2026-12-24.

**Status:** tested on 2026-12-24 with Qwen Code 0.31.1 on Ubuntu 24.04 (x86-64), with a debug build of the code after 0.2.1, which still called itself 0.2.1, and the built-in fake desktop behind it: the MCP server was added with the command below and connected. **Not tested:** its list of the server's tools, whether it finds the skill, Qwen Code on Windows or macOS, and a model using DeskHawk through it.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Qwen Code: `npm install -g @qwen-code/qwen-code@latest`, with Node.js 22 or later ([quickstart](https://github.com/QwenLM/qwen-code/blob/main/docs/users/quickstart.md), read 2026-12-24).

## The skill

Qwen Code has a shell tool and reads personal skills from `~/.qwen/skills/` and from `~/.agents/skills/` ([skills](https://github.com/QwenLM/qwen-code/blob/main/docs/users/features/skills.md), read 2026-12-24):

```
deskhawk skill --install agents
```

The word `agents` is new in 0.2.2. With 0.2.1, `deskhawk skill --dir ~/.agents/skills` writes the same file.

Its standing instructions for all projects are in `~/.qwen/QWEN.md`, and it reads `AGENTS.md` of a project ([memory](https://github.com/QwenLM/qwen-code/blob/main/docs/users/features/memory.md)). `deskhawk skill` does not edit that file. The same skills page says that Qwen Code ignores an `allowed-tools` list written for another agent, so its own approval mode decides when it asks.

## MCP

```
qwen mcp add deskhawk deskhawk mcp
```

This writes the entry below to `~/.qwen/settings.json` ([MCP](https://github.com/QwenLM/qwen-code/blob/main/docs/users/features/mcp.md), read 2026-12-24):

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

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

- `qwen mcp list` should print `✓ deskhawk: deskhawk mcp (stdio) - Connected`.
- In a session, `/mcp` opens a list of the servers with their tools, and `/skills` the skills.
- The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## What was checked

On 2026-12-24, in an empty test folder with its own home folder, without a model key and without signing in:

| Step | Result |
|---|---|
| `qwen mcp add deskhawk deskhawk mcp` | `MCP server "deskhawk" added to user settings. (stdio)` |
| `qwen mcp list` | `✓ deskhawk: deskhawk mcp (stdio) - Connected` |

Qwen Code has no command that lists skills.

## Where these facts come from

The pages were read in the folder `docs` of the program's repository, `QwenLM/qwen-code`.

Back to [all agent programs](../agents.md).
