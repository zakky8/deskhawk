---
title: DeskHawk in GitHub Copilot CLI
description: How to add DeskHawk to GitHub Copilot CLI as a skill or as an MCP server, what its private temporary folder means, and what was tested.
last_modified_at: 2026-12-24
---

# DeskHawk in GitHub Copilot CLI

Last updated: 2026-12-24.

**Status:** tested on 2026-12-24 with GitHub Copilot CLI 1.0.129 on Ubuntu 24.04 (x86-64), with a debug build of the code after 0.2.1, which still called itself 0.2.1, and the built-in fake desktop behind it: the MCP server was added with the command below, and in a session without a sign-in the program showed it as connected with its eleven tools. It also listed the skill and the instructions line. With DeskHawk 0.2.1 or older one thing must hold for the plain entry to connect: see [the temporary folder](#the-temporary-folder). The code after 0.2.1 was tested the same day in the case that failed, and the plain entry connected. **Not tested:** Copilot CLI on Windows or macOS, and a model using DeskHawk through it.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Copilot CLI: `npm install -g @github/copilot` (Node.js 22 or later), or `winget install GitHub.Copilot` on Windows ([install](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli), read 2026-12-24 in its source, the repository `github/docs`).

## The skill

```
deskhawk skill --install copilot
```

This writes `~/.copilot/skills/deskhawk/SKILL.md`, one of the two folders Copilot CLI reads personal skills from; the other is `~/.agents/skills/` ([command reference](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference), read 2026-12-24 in the same repository). A different file already there is kept unless you add `--force`. Add `--prefer` to put one marked line into `~/.copilot/copilot-instructions.md`, the file Copilot CLI reads for all your repositories ([instructions](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-custom-instructions)); `--no-prefer` takes it out again. When `COPILOT_HOME` is set, both files go into that folder, as Copilot CLI does itself.

The word `copilot` is new in 0.2.2. With 0.2.1, `deskhawk skill --dir ~/.copilot/skills` writes the same file.

GitHub's documentation warns that leaving a tool out of a skill's `allowed-tools` list does not guarantee a question before the tool is used ([skills](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-skills)). How Copilot CLI reads the entries in DeskHawk's skill, such as `Bash(deskhawk see*)`, we did not find documented, and it is not tested.

## MCP

```
copilot mcp add deskhawk -- deskhawk mcp
```

This writes the entry below to `~/.copilot/mcp-config.json` ([MCP servers](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-mcp-servers)):

```json
{
  "mcpServers": {
    "deskhawk": {
      "tools": ["*"],
      "type": "local",
      "command": "deskhawk",
      "args": ["mcp"]
    }
  }
}
```

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

### The temporary folder

When your terminal has no `TMPDIR`, which is usual on Linux, Copilot CLI gives an MCP server a temporary folder of its own: in the test the server's `TMPDIR` was a new folder such as `/tmp/copilot-620c...`. When the terminal had a `TMPDIR`, the server got the same one.

Since 0.2.2 DeskHawk takes the folder of the engine host's socket from the system and reads no variable for it. With a build of the code after 0.2.1, made before that release, the plain entry connected without `XDG_RUNTIME_DIR` and without `TMPDIR` in the terminal, so with 0.2.2 or later you need nothing below.

DeskHawk 0.2.1 and older keep the socket on Linux and macOS in the folder that `XDG_RUNTIME_DIR` names, and in the temporary folder when that variable is not set. With 0.2.1:

- With `XDG_RUNTIME_DIR` set, as a desktop login on Linux normally sets it, the plain entry connected.
- Without it and without a `TMPDIR` in the terminal, the server did not find the engine host that a terminal had started, and Copilot CLI reported `MCP server process exited before completing the MCP initialize handshake (exit code 3)`.

If you see that message with 0.2.1 or older, give the server your terminal's temporary folder. `echo $TMPDIR` in a terminal prints it; when that prints nothing, it is `/tmp`:

```
copilot mcp remove deskhawk
copilot mcp add deskhawk --env TMPDIR=/tmp -- deskhawk mcp
```

With that entry the server connected in the test. macOS has no `XDG_RUNTIME_DIR`, but it gives every program a `TMPDIR`, which Copilot CLI passed on in the test on Linux; whether the plain entry connects on macOS is not tested, with either version. Windows uses a named pipe and no temporary folder; that is not tested either.

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

- `copilot mcp list` and `copilot mcp get deskhawk` show the entry. They read the settings only and do not start the server.
- In a session, `/mcp get deskhawk` shows the status and the tools. It did so in the test before any sign-in.
- `copilot skill list` should name `deskhawk` under `Personal skills`, and `copilot instruction list` the file with the line of `--prefer`.
- The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## What was checked

On 2026-12-24, in an empty test folder with its own home folder, without a model key and without signing in:

| Step | Result |
|---|---|
| `copilot mcp add deskhawk -- deskhawk mcp` | `Added server "deskhawk"` |
| DeskHawk 0.2.1: a session with `XDG_RUNTIME_DIR` set, then `/mcp get deskhawk` | `"status": "connected"`, `tools (11)`: act, apps, clipboard, find, limit, look, see, status, stop, wait, windows |
| DeskHawk 0.2.1: a session with neither `XDG_RUNTIME_DIR` nor `TMPDIR`, then `/mcp get deskhawk` | `"status": "failed"`, exit code 3, `cannot reach the engine host` |
| The same session with a build of the code after 0.2.1, then `/mcp get deskhawk` | `"status": "connected"`, `tools (11)` |
| DeskHawk 0.2.1: the entry with `--env TMPDIR=/tmp`, without `XDG_RUNTIME_DIR`, then `/mcp get deskhawk` | `"status": "connected"`, `tools (11)` |
| `deskhawk skill --install copilot --prefer`, then `copilot skill list` | `Personal skills: deskhawk` |
| `copilot instruction list` | `Home copilot-instructions.md`, from `~/.copilot/copilot-instructions.md` |
| The last two with `COPILOT_HOME` set | both read from that folder |
| A script as MCP server that writes down three of its variables, with `XDG_RUNTIME_DIR`, `XDG_SESSION_ID` and `TMPDIR` set in the terminal | all three as in the terminal |
| The same with no `TMPDIR` in the terminal | the first two as in the terminal, `TMPDIR` a new folder `/tmp/copilot-...` |

The failing session ran as the user root, which the engine host refuses, so the server could not start a host of its own either. Another user would most likely get a second engine host in that private folder: with the fake desktop, two temporary folders gave one user two hosts with 0.2.1, and one host with the code after it. A real desktop in that case is not tested.

## Good to know

Copilot CLI has a desktop feature of its own, the built-in server `computer-use`, which is off by default; `copilot mcp list` showed it as `computer-use (local, disabled)` in the test. It is a different thing from DeskHawk; this page does not compare them.

Back to [all agent programs](../agents.md).
