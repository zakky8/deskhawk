---
title: DeskHawk in VS Code with GitHub Copilot
description: How to add DeskHawk to GitHub Copilot's agent in Visual Studio Code as a skill or as an MCP server, and what is not tested.
last_modified_at: 2026-12-24
---

# DeskHawk in VS Code with GitHub Copilot

Last updated: 2026-12-24.

**Status:** not tested in VS Code, which is a desktop app and needs a sign-in for its agent. VS Code's documentation says that it reads the same Copilot files as GitHub Copilot CLI. The skill, the instructions and an entry with `"type": "local"` were tested with Copilot CLI on Linux: see [its page](copilot-cli.md). An entry with `"type": "stdio"`, as below, was not. That is a test of the files, not of VS Code.

VS Code's documentation changed in 2026. What it used to call agent mode is now the Local harness, which the documentation calls deprecated, to be removed in February 2027. The documentation now describes the Copilot harness, whose runtime is shared with Copilot CLI and comes with VS Code ([agent harnesses](https://code.visualstudio.com/docs/agents/run/agent-harnesses), read 2026-12-24 in its source, the repository `microsoft/vscode-docs`). This page follows the Copilot harness.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Visual Studio Code, from its download page. Its agent needs a sign-in to GitHub Copilot, or another provider's account or a key of your own ([setup](https://code.visualstudio.com/docs/setup/copilot), read 2026-12-24).

## The skill

The agent has a shell tool, so the skill works here as a text. VS Code reads personal skills from `~/.copilot/skills/` and project skills from `.github/skills/` ([skills reference](https://code.visualstudio.com/docs/agents/reference/agent-skills-reference), read 2026-12-24):

```
deskhawk skill --install copilot
```

Add `--prefer` to put one marked line into `~/.copilot/copilot-instructions.md`, which the Copilot harness reads for every project ([instructions reference](https://code.visualstudio.com/docs/agents/reference/custom-instructions-reference)). To see that VS Code found them, run **Chat: Open Customizations** and look under **Skills** and **Instructions**.

The word `copilot` is new in 0.2.2. With 0.2.1, `deskhawk skill --dir ~/.copilot/skills` writes the same file.

Two things to know. The shell tool does not load your shell profile unless the setting `chat.agentHost.shellTool.initScript.enabled` is on, so `deskhawk` must be on the `PATH` without it. And VS Code's list of skill fields has no `allowed-tools`, so expect a question before each command.

## MCP

Put this into `~/.copilot/mcp-config.json` for all projects, or into `.mcp.json` at the root of one project ([MCP configuration](https://code.visualstudio.com/docs/agents/reference/mcp-configuration), read 2026-12-24):

```json
{
  "mcpServers": {
    "deskhawk": {
      "type": "stdio",
      "command": "deskhawk",
      "args": ["mcp"],
      "tools": ["*"]
    }
  }
}
```

Or run **MCP: Add Server**, choose **Command (stdio)**, and as the place **Global**, then **Copilot Global**. Copilot CLI writes `"type": "local"` into the same file; GitHub's documentation for it names both words. The older file `.vscode/mcp.json`, with the top-level key `servers`, is for the Local harness.

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up). If the server does not connect with DeskHawk 0.2.1 or older, read [the temporary folder](copilot-cli.md#the-temporary-folder): whether VS Code does the same as Copilot CLI there is not tested.

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

- Run **MCP: List Servers**, choose `deskhawk`, then **Show Output**. The **Tools** tab of **Chat: Open Customizations** lists the tools the session has.
- VS Code's own documentation says that adding a configuration alone does not confirm that a session can use the server, and tells you to check with a tool call. Look for the call to `see` in the chat.
- The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## Good to know

VS Code has a desktop feature of its own for the Copilot harness on macOS and Windows, off by default ([tools](https://code.visualstudio.com/docs/agents/run/tools)). It is a different thing from DeskHawk; this page does not compare them.

## Where these facts come from

VS Code's documentation site could not be reached from the test machine on 2026-12-24. The pages were read in the repository the site is built from, where each carries the date on which it was approved, 2026-12-15 or later for the pages named here.

Back to [all agent programs](../agents.md).
