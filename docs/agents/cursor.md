---
title: DeskHawk in Cursor
description: How to add DeskHawk to Cursor as an MCP server or through AGENTS.md, and what could not be confirmed or tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Cursor

Last updated: 2026-12-24.

**Status:** not tested. Cursor is a desktop app that needs a sign-in. Its documentation could not be reached from the test machine on 2026-12-24, so the lines below rest on a reading of that documentation one day earlier and on the vendor's public repositories, as marked.

A note on the name. On 2026-12-23 Cursor's documentation address sent a reader to pages on `docs.grok.com` that use the name Grok Build. The vendor's repositories read on 2026-12-24 (`cursor/plugins`, and the package `@cursor/sdk`) still say Cursor. This page says Cursor.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Cursor, from the vendor's download page.

## Standing instructions and the skill

Cursor's agent can run shell commands, so it can use DeskHawk through the skill text. It reads `AGENTS.md` at the root of a project, and rule files in `.cursor/rules/` ([`@cursor/sdk` README](https://www.npmjs.com/package/@cursor/sdk), version 1.7.0, read 2026-12-24 through the npm registry). The plain way is to put the skill text into the project:

```
deskhawk skill >> AGENTS.md
```

Whether Cursor reads a skill folder in your home folder could not be confirmed on a page of its documentation, so `deskhawk skill --install` has no target for Cursor. If your version documents one, `deskhawk skill --dir FOLDER` writes `FOLDER/deskhawk/SKILL.md`.

## MCP

The file is `~/.cursor/mcp.json` for all projects, or `.cursor/mcp.json` in one project ([documentation](https://docs.grok.com/build/agents-window/mcp), read 2026-12-23):

```json
{
  "mcpServers": {
    "deskhawk": {
      "type": "stdio",
      "command": "deskhawk",
      "args": ["mcp"]
    }
  }
}
```

The documentation's table says `type` is required while its examples leave it out; the vendor's own plugin files leave it out as well ([cursor/plugins](https://github.com/cursor/plugins), read 2026-12-24). With `type` the entry fits both.

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

The documentation read on 2026-12-23 says that the MCP settings of the app list each server with its tools. We have not seen that screen. The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## Not confirmed

- Whether the documentation address still leads to the Grok Build pages, and which name the product has today.
- The place of `mcp.json` on Windows, written out.
- A limit on the number of tools.
- A command of Cursor's command line program that adds a server, and the name of that program.

Back to [all agent programs](../agents.md).
