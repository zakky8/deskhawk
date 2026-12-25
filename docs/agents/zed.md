---
title: DeskHawk in Zed
description: How to add DeskHawk to the Zed editor's agent as an MCP server or as a skill, what its sandbox means for the commands, and what is not tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Zed

Last updated: 2026-12-24.

**Status:** not tested. Zed is a desktop editor and has no command that lists an MCP server's tools without the app.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Zed: from its download page, with `winget install -e --id ZedIndustries.Zed` on Windows, `brew install --cask zed` on macOS, or `curl -f https://zed.dev/install.sh | sh` on Linux ([installation](https://github.com/zed-industries/zed/blob/main/docs/src/installation.md), read 2026-12-24).

## MCP

MCP is the way in to try first in Zed: see the next section for why. Open your settings file, `~/.config/zed/settings.json` or on Windows `%APPDATA%\Zed\settings.json`, and add ([MCP](https://github.com/zed-industries/zed/blob/main/docs/src/ai/mcp.md), read 2026-12-24):

```json
{
  "context_servers": {
    "deskhawk": {
      "command": "deskhawk",
      "args": ["mcp"],
      "env": {}
    }
  }
}
```

The key is `context_servers`, although the screens say MCP Servers. If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

## The skill and the sandbox

Zed reads skills from `~/.agents/skills/` and from `.agents/skills/` of a project ([skills](https://github.com/zed-industries/zed/blob/main/docs/src/ai/skills.md), read 2026-12-24):

```
deskhawk skill --install agents
```

The word `agents` is new in 0.2.2. With 0.2.1, `deskhawk skill --dir ~/.agents/skills` writes the same file.

Zed's own standing instructions are in `~/.config/zed/AGENTS.md`, on Windows `%APPDATA%\Zed\AGENTS.md`, and it reads `AGENTS.md` of a project ([instructions](https://github.com/zed-industries/zed/blob/main/docs/src/ai/instructions.md)). `deskhawk skill` does not edit that file.

Zed runs the agent's terminal commands in a sandbox. Its documentation says that a sandboxed command cannot open a Unix-domain socket, and that on Windows the sandbox is an AppContainer that some programs do not work in ([sandboxing](https://github.com/zed-industries/zed/blob/main/docs/src/ai/sandboxing.md), read 2026-12-24). DeskHawk's commands reach the engine host through such a socket on Linux and macOS, so they may be refused there. Zed can ask to run a command without the sandbox. None of this is tested.

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use the deskhawk tools to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

In Settings, AI, MCP Servers, the dot beside `deskhawk` should be green and say `Server is active`. Zed asks before a tool is used unless you allowed the tool; the key for one tool is `mcp:deskhawk:see` under `agent.tool_permissions.tools`. The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## Where these facts come from

Zed's documentation site could not be reached from the test machine on 2026-12-24. The pages were read in the folder `docs` of the editor's repository.

Back to [all agent programs](../agents.md).
