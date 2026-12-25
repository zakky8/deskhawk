---
title: DeskHawk in Claude Desktop
description: How to add DeskHawk to the Claude desktop app as an MCP server, one request to try, and what is not tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Claude Desktop

Last updated: 2026-12-24.

**Status:** not tested. Claude Desktop is a desktop app that needs a sign-in, and the test machine has neither a desktop nor an account. The lines below come from the documentation named with them.

The chat side of the app has no shell on your PC and reads no skill folder from disk ([desktop app](https://code.claude.com/docs/en/desktop), read 2026-12-24), so MCP is the way in. The Code tab of the same app has a shell: use [the Claude Code page](claude-code.md) there. The Code tab also loads the servers in the file below.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Claude Desktop, from the vendor's download page, for macOS and Windows. For Linux the vendor has a beta package for Ubuntu 22.04 and Debian 12 or newer ([install](https://support.claude.com/en/articles/10065433-install-claude-desktop), read 2026-12-24).

## MCP

Open Settings, then Developer, then **Edit Config**. That opens `claude_desktop_config.json` wherever your install keeps it. Add:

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

If the file already has `mcpServers`, add only the `deskhawk` part inside it. Then quit the app completely and start it again.

The usual places of the file are `%APPDATA%\Claude\claude_desktop_config.json` on Windows, `~/Library/Application Support/Claude/claude_desktop_config.json` on macOS and `~/.config/Claude/claude_desktop_config.json` on Linux ([MCP documentation](https://modelcontextprotocol.io/docs/develop/connect-local-servers), read 2026-12-23). An app installed as a Windows package can keep it inside its own data, so open it with **Edit Config** ([Edit Config](https://claude.com/docs/connectors/building/mcp-apps/getting-started), read 2026-12-24).

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use the deskhawk tools to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

- After the restart, click the **+** button at the bottom of the chat box and choose **Connectors**. The documentation says that this shows the connected servers and their tools ([MCP documentation](https://modelcontextprotocol.io/docs/develop/connect-local-servers), read 2026-12-24).
- The app asks before a tool is used. Keep that question switched on.
- The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

We could not find a way to see a server's tools in this app without signing in, so none of this is checked.

Back to [all agent programs](../agents.md).
