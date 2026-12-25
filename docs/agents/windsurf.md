---
title: DeskHawk in Windsurf (Devin Desktop)
description: How to add DeskHawk to Windsurf, now called Devin Desktop, as an MCP server, and what could not be confirmed or tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Windsurf (Devin Desktop)

Last updated: 2026-12-24.

**Status:** not tested. It is a desktop app that needs a sign-in. Its documentation could not be reached from the test machine on 2026-12-24, so the lines below rest on a reading of that documentation one day earlier, as marked.

On 2026-12-23 Windsurf's documentation was at `docs.devin.ai`, under the name Devin Desktop. This page keeps both names.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. The app, from the vendor's download page.

## Standing instructions

The agent can run terminal commands. The vendor's terminal program, Devin CLI, reads its rules from `AGENTS.md` ([README](https://github.com/CognitionAI/devin-cli#readme), read 2026-12-24); that the desktop app does the same could not be confirmed on a page we could read. To try it, put the skill text into a project:

```
deskhawk skill >> AGENTS.md
```

`deskhawk skill --install` has no target for this app, because we could not confirm its skill folder.

## MCP

In the agent's MCP menu choose **Open MCP config file**. On 2026-12-23 the documentation said that this opens `%APPDATA%\devin\mcp_config.json` on Windows and `~/.config/devin/mcp_config.json` on macOS and Linux ([location](https://docs.devin.ai/windsurf/plugins/cascade/mcp), [format](https://docs.devin.ai/cli/extensibility/mcp/configuration), read 2026-12-23). Add:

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

The same documentation also names `~/.codeium/windsurf/mcp_config.json`. We could not confirm which file a given version reads, so open the file from the menu and do not go by a path.

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

We have not seen this app's screens and could not confirm where it shows a server's tools. The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## Not confirmed

- Which `mcp_config.json` a current version reads.
- Where rules and skills for the desktop app go.
- A limit on the number of tools.

Back to [all agent programs](../agents.md).
