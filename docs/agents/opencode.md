---
title: DeskHawk in opencode
description: How to add DeskHawk to opencode as an MCP server or as a skill, one request to try, and what was tested.
last_modified_at: 2026-12-24
---

# DeskHawk in opencode

Last updated: 2026-12-24.

**Status:** tested on 2026-12-24 with opencode 2.6.7 on Ubuntu 24.04 (x86-64), with a debug build of the code after 0.2.1, which still called itself 0.2.1, and the built-in fake desktop behind it: the MCP server was added with the command below and opencode showed it as connected, and its background service listed the skill. **Not tested:** its list of the server's tools, opencode 1, opencode on Windows or macOS, and a model using DeskHawk through it.

This page is about opencode 2. Version 1 has another package and another shape for the MCP entry.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. opencode 2: `npm i -g @opencode/cli@latest` ([README](https://github.com/anomalyco/opencode#readme), read 2026-12-24).

## The skill

opencode has a shell tool and reads skills from `~/.config/opencode/skills`, and for compatibility from `~/.agents/skills` and `~/.claude/skills` ([skills](https://github.com/anomalyco/opencode/blob/dev/services/site/src/docs/content/skills.mdx), read 2026-12-24):

```
deskhawk skill --install agents
```

The word `agents` is new in 0.2.2. With 0.2.1, `deskhawk skill --dir ~/.agents/skills` writes the same file.

Its standing instructions for all projects are in `~/.config/opencode/AGENTS.md`, and it reads `AGENTS.md` of a project ([instructions](https://github.com/anomalyco/opencode/blob/dev/services/site/src/docs/content/instructions.mdx)). `deskhawk skill` does not edit that file. opencode's documentation says that every agent starts with a rule that allows every action, and asks only before it reads a `.env` file, so a shell command runs without a question; its [permissions page](https://github.com/anomalyco/opencode/blob/dev/services/site/src/docs/content/permissions.mdx) shows how to make it ask. Do that before you let it use a desktop.

## MCP

```
opencode mcp add deskhawk --global -- deskhawk mcp
```

This writes the entry below to `~/.config/opencode/opencode.json`. Without `--global` it goes into the project ([MCP servers](https://github.com/anomalyco/opencode/blob/dev/services/site/src/docs/content/mcp-servers.mdx), read 2026-12-24).

```json
{
  "mcp": {
    "servers": {
      "deskhawk": {
        "type": "local",
        "command": ["deskhawk", "mcp"]
      }
    }
  }
}
```

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up). By default opencode 2 does not put a server's tools on the model's own tool list: the model reaches them through opencode's Code Mode. The documentation names `"codemode": false` in the entry to change that. Neither way is tested with a model.

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

- `opencode mcp list` should print `✓ deskhawk  connected`. Right after the server was added, and right after `opencode reload`, it printed `No MCP servers configured` in the test; when asked again a few seconds later it printed the line above.
- In the program, `/mcps` shows the servers.
- The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## What was checked

On 2026-12-24, in an empty test folder with its own home folder, without a model key and without signing in:

| Step | Result |
|---|---|
| `opencode mcp add deskhawk --global -- deskhawk mcp` | `MCP server "deskhawk" added to` the file `~/.config/opencode/opencode.json` |
| `opencode mcp list`, at once | `No MCP servers configured` |
| `opencode mcp list`, five seconds later | `✓ deskhawk  connected` |
| `deskhawk skill --install agents`, then `opencode api GET /api/skill` | lists the skill `deskhawk`, from `~/.agents/skills/deskhawk/SKILL.md` |

opencode started a background service of its own for this. `opencode service stop` ended it.

## Where these facts come from

opencode's documentation site could not be reached from the test machine on 2026-12-24. The pages were read in the program's repository, in the folder the site is built from.

Back to [all agent programs](../agents.md).
