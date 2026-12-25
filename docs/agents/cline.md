---
title: DeskHawk in Cline
description: How to add DeskHawk to Cline, in VS Code or on the command line, as an MCP server or through its rules and skills, and what is not tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Cline

Last updated: 2026-12-24.

**Status:** on 2026-12-24, on Ubuntu 24.04 (x86-64), Cline 3.0.77 on the command line added the server and listed it and the skill; it did not start the server. **Not tested:** the VS Code extension, Cline on Windows or macOS, and a model using DeskHawk through it.

The vendor's documentation says that Cline is joining Replit, that new sign-ups closed on 2026-12-16 and that Cline accounts wind down ([notice](https://github.com/cline/cline/blob/main/docs/joining-replit.mdx), read 2026-12-24). Check the state of the program before you set it up.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Cline: the extension in VS Code, or the command line program with `npm install -g cline` ([install](https://github.com/cline/cline/blob/main/docs/getting-started/installing-cline.mdx), read 2026-12-24).

## Rules and the skill

Cline can run terminal commands. It reads skills from `~/.cline/skills/`, and its program also searches `~/.agents/skills/` ([skills](https://github.com/cline/cline/blob/main/docs/customization/skills.mdx), read 2026-12-24; the second folder is from the program's source, not from that page). Either of these writes the skill:

```
deskhawk skill --dir ~/.cline/skills
deskhawk skill --install agents
```

The word `agents` is new in 0.2.2; with 0.2.1 use the first line. For one project, Cline also reads `AGENTS.md` and the files in `.clinerules/` ([rules](https://github.com/cline/cline/blob/main/docs/customization/cline-rules.mdx)).

## MCP

In the Cline panel choose the **MCP Servers** icon, then **Configure**, then **Configure MCP Servers**, and add the entry below. The documentation names this button and no path for the extension's file, so open it with the button. The command line program keeps it at `~/.cline/data/settings/cline_mcp_settings.json` ([MCP](https://github.com/cline/cline/blob/main/docs/mcp/mcp-overview.mdx), read 2026-12-24).

```json
{
  "mcpServers": {
    "deskhawk": {
      "command": "deskhawk",
      "args": ["mcp"],
      "disabled": false,
      "autoApprove": []
    }
  }
}
```

Leave `autoApprove` empty, so that Cline asks you before each call. On the command line this adds the server; in the test it wrote the command and its arguments inside an object `transport`:

```
cline mcp add deskhawk --yes -- deskhawk mcp
```

The documentation says that the command line program approves tools without asking by default. Change that before you let it use a desktop.

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

In the extension, the **MCP Servers** view lists the server and its tools. `cline config mcp` lists the configured servers, not their tools. The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## Where these facts come from

Cline's documentation site could not be reached from the test machine on 2026-12-24. The pages were read in the folder `docs` of the program's repository.

Back to [all agent programs](../agents.md).
