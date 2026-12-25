---
title: DeskHawk in Gemini CLI
description: How to add DeskHawk to Gemini CLI as a skill or as an MCP server, one request to try, and what was tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Gemini CLI

Last updated: 2026-12-24.

**Status:** tested on 2026-12-24 with Gemini CLI 0.74.1 on Ubuntu 24.04 (x86-64), with a debug build of the code after 0.2.1, which still called itself 0.2.1, and the built-in fake desktop behind it: the MCP server was added with the command below and connected, and Gemini CLI listed the skill. **Not tested:** its list of the server's tools, which needs a session and so a sign-in, Gemini CLI on Windows or macOS, and a model using DeskHawk through it.

The program's README says that since 2026-06-18 Gemini CLI is for enterprise licences, and that other plans moved to another program, Antigravity CLI ([README](https://github.com/google-gemini/gemini-cli#readme), read 2026-12-24). This page is about Gemini CLI only.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Gemini CLI: `npm install -g @google/gemini-cli` ([README](https://github.com/google-gemini/gemini-cli#readme)).

## The skill

```
deskhawk skill --install gemini
```

This writes `~/.gemini/skills/deskhawk/SKILL.md`, the folder Gemini CLI reads personal skills from ([skills](https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/skills.md), read 2026-12-24). A different file already there is kept unless you add `--force`. Add `--prefer` to put one marked line into `~/.gemini/GEMINI.md`, the file Gemini CLI reads in every session; `--no-prefer` takes it out again. When `GEMINI_CLI_HOME` is set, both files go into the `.gemini` folder inside it, as Gemini CLI does itself.

The word `gemini` is new in 0.2.2. With 0.2.1, `deskhawk skill --dir ~/.gemini/skills` writes the same file.

Things to know:

- Gemini CLI also reads `~/.agents/skills/`. After `deskhawk skill --install codex` or `--install agents` it finds the skill there. With both it lists the skill once, from `~/.agents/skills/`, and prints `Skill conflict detected`.
- Gemini CLI does not act on the skill's `allowed-tools` list, so its own approval settings decide when it asks before a command.
- If you gave the context file another name in Gemini CLI's settings, `GEMINI.md` is not read, and the line of `--prefer` is not either.

## MCP

```
gemini mcp add --scope user deskhawk deskhawk mcp
```

This writes the entry below to `~/.gemini/settings.json`. Without `--scope user` it goes into `.gemini/settings.json` of the current project ([MCP servers](https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md), read 2026-12-24).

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

- `gemini mcp list` should print `✓ deskhawk: deskhawk mcp (stdio) - Connected`. In a folder that Gemini CLI does not trust yet it prints `Disabled`: trust the folder when Gemini CLI asks at its start.
- `gemini skills list` should name `deskhawk` and the file it was read from.
- In a session, `/mcp` shows the server's tools.
- The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## What was checked

On 2026-12-24, in an empty test folder with its own home folder, without a model key and without signing in:

| Step | Result |
|---|---|
| `gemini mcp add --scope user deskhawk deskhawk mcp` | `MCP server "deskhawk" added to user settings. (stdio)` |
| `gemini mcp list`, folder not trusted | `deskhawk: deskhawk mcp (stdio) - Disabled` |
| `gemini mcp list`, folder trusted | `✓ deskhawk: deskhawk mcp (stdio) - Connected` |
| `deskhawk skill --install gemini --prefer`, then `gemini skills list` | `deskhawk [Enabled]`, read from `~/.gemini/skills/deskhawk/SKILL.md` |
| `deskhawk skill --install agents` after that, then `gemini skills list` | `Skill conflict detected`, then `deskhawk [Enabled]` once, read from `~/.agents/skills/deskhawk/SKILL.md` |
| `deskhawk skill --install gemini --prefer` with `GEMINI_CLI_HOME` set, then `gemini skills list` | read from `.gemini/skills/deskhawk/SKILL.md` inside that folder |

For the test the folder was trusted with the variable `GEMINI_CLI_TRUST_WORKSPACE=true`, which the documentation names for use without a person at the keyboard. Whether Gemini CLI then reads the line in `GEMINI.md` could not be seen without a session.

## Where these facts come from

Gemini CLI's documentation site could not be reached from the test machine on 2026-12-24. The pages were read in the folder `docs` of the program's repository, which the site is built from.

Back to [all agent programs](../agents.md).
