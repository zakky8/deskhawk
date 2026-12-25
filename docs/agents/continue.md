---
title: DeskHawk in Continue
description: How to add DeskHawk to Continue as an MCP server or through a rules file, and what is not tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Continue

Last updated: 2026-12-24.

**Status:** not tested. The editor extension needs a desktop, and the command line program shows MCP servers only inside a session.

The program's README says that its repository is no longer actively maintained and is read-only, after a final release 2.0.0 ([README](https://github.com/continuedev/continue#readme), read 2026-12-24). The lines below describe that last state.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Continue: the extension for VS Code or a JetBrains IDE ([install](https://github.com/continuedev/continue/blob/main/docs/ide-extensions/install.mdx), read 2026-12-24).

## Rules

In agent mode Continue can run terminal commands. Its documented place for standing text is a Markdown file in `.continue/rules/` of a project ([rules](https://github.com/continuedev/continue/blob/main/docs/customize/deep-dives/rules.mdx), read 2026-12-24):

```
mkdir -p .continue/rules
deskhawk skill > .continue/rules/deskhawk.md
```

Continue's documentation does not describe skills, so `deskhawk skill --install` has no target for it.

## MCP

MCP works in agent mode only. Add the server to the list `mcpServers` in `~/.continue/config.yaml`, on Windows `%USERPROFILE%\.continue\config.yaml` ([MCP](https://github.com/continuedev/continue/blob/main/docs/customize/deep-dives/mcp.mdx), read 2026-12-24):

```yaml
mcpServers:
  - name: DeskHawk
    command: deskhawk
    args:
      - mcp
```

For one project, a file such as `.continue/mcpServers/deskhawk.yaml` does the same. It needs three more lines at its top:

```yaml
name: DeskHawk
version: 0.0.1
schema: v1
mcpServers:
  - name: DeskHawk
    command: deskhawk
    args:
      - mcp
```

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

Use agent mode. By default it asks before it uses a tool; keep that. We could not find a documented screen that lists a server's tools. The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## Where these facts come from

Continue's documentation site could not be reached from the test machine on 2026-12-24. The pages were read in the folder `docs` of the program's repository.

Back to [all agent programs](../agents.md).
