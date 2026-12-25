---
title: DeskHawk in Codex
description: How to add DeskHawk to the Codex command line program as a skill or as an MCP server, what its Linux sandbox blocks, and what was tested.
last_modified_at: 2026-12-24
---

# DeskHawk in Codex

Last updated: 2026-12-24.

**Status:** tested on 2026-12-24 with Codex 0.180.0 (the command line program) on Ubuntu 24.04 (x86-64), with a debug build of the code after 0.2.1, which still called itself 0.2.1, and the built-in fake desktop behind it: the MCP server was added with the command below, Codex listed its eleven tools, and it listed the skill. No request went to a model. The tests also found that DeskHawk's commands fail inside Codex's default sandbox on Linux, and that Codex leaves out two variables that DeskHawk 0.2.1 needs to find its engine host on a Linux desktop: see below. **Not tested:** Codex on Windows or macOS, its editor extension and desktop app, and a model using DeskHawk through Codex.

## What to install

1. [DeskHawk](../install.md). Check it with `deskhawk status` in a new terminal.
2. Codex: `npm install -g @openai/codex`, or `brew install --cask codex` ([README](https://github.com/openai/codex#readme), read 2026-12-24).

## The skill

```
deskhawk skill --install codex
```

This writes `~/.agents/skills/deskhawk/SKILL.md`, where Codex looks for personal skills. A different file already there is kept unless you add `--force`. Add `--prefer` to put one marked line into `~/.codex/AGENTS.md` (or into `AGENTS.md` in the folder `CODEX_HOME` names); `--no-prefer` takes it out again. Codex reads `AGENTS.override.md` in place of `AGENTS.md` while that file has text, and the command tells you when that is so.

### On Linux, the default sandbox blocks the commands

Codex runs shell commands in a sandbox. With its default settings on Linux, a `deskhawk` command inside it cannot reach the engine host, even when the host runs:

```
$ codex sandbox -- deskhawk status
deskhawk: cannot reach the engine host: the system does not permit a connection to /tmp/deskhawk-0/main.sock (Operation not permitted (os error 1)). A sandbox around this command usually does that, and `deskhawk serve` does not help. Ask the person to let this command run outside the sandbox, or to allow it in the settings of the program that runs it. Do not try another way around it.
```

That is the message since 0.2.2, printed in the test by a build of the code before that release. DeskHawk 0.2.1 says `cannot reach the engine host (Operation not permitted (os error 1))` and then tells you to run `deskhawk serve`, which is the wrong advice here. The exit code is 3 with both. `deskhawk stop` was refused in the same way in the test: inside this sandbox a command cannot stop the engine over the connection. Since 0.2.2 `deskhawk stop` also tries to write the stop to the state folder, which an engine host with a real desktop reads when it is the default one. With default settings the sandbox does not let it: `Read-only file system`. The stop key is not a command and does not pass through the sandbox; on Wayland there is no stop key.

Running `deskhawk serve` in another terminal does not help, because the sandbox refuses the connection itself. In a second test it refused all three connections tried, also to a file that does not exist. The commands worked in the test with these two settings, here as lines for `~/.codex/config.toml` (the test gave the same two with `-c` on the command line):

```toml
sandbox_mode = "workspace-write"

[sandbox_workspace_write]
network_access = true
```

That lets every command Codex runs use the network, not only `deskhawk`. Decide whether you want that. DeskHawk has no other way in for a sandboxed command and will not add one: a way around the sandbox would defeat it. Since 0.2.2, `deskhawk status` in a normal terminal ends with the line `engine host listens on:` and the socket's path, for a program whose sandbox settings take a path. The MCP way below needed no such change in the test, but see what it needs on a Linux desktop. How the sandbox of Codex on Windows and macOS treats DeskHawk is not tested.

## MCP

```
codex mcp add deskhawk -- deskhawk mcp
```

This adds the lines below to `~/.codex/config.toml`:

```toml
[mcp_servers.deskhawk]
command = "deskhawk"
args = ["mcp"]
```

If the program cannot find `deskhawk`, give the full path in place of the bare name: see [the MCP page](../mcp.md#set-it-up).

### On a Linux desktop

Codex hands an MCP server only some of your terminal's variables. In the test the server's process got `TMPDIR`, and neither `XDG_RUNTIME_DIR` nor `XDG_SESSION_ID`.

DeskHawk 0.2.1 and older use those two on Linux to find the engine host of your desktop session. Without them the server looks in another place than a terminal does, which can give two engine hosts for one user. That was not run with these two variables; with 0.2.1 and the fake desktop, two temporary folders gave one user two hosts.

Since 0.2.2 DeskHawk takes the socket's folder from the system, and a server that was not told its session uses the engine host of yours that is running, when one session has one. In the test, with a build of the code after 0.2.1, the plain entry reached a host that a terminal with both variables had started, and no second host was started. So with 0.2.2 or later, run `deskhawk status` in a terminal of your desktop first, which starts the host there, and then start Codex within ten minutes: a host with no connection and no call ends after that.

When no host is running, the server starts one itself, and that host gets only the variables that Codex handed on. Whether such a host sees your desktop is not tested. This line hands variables on by name, and did so for these two in the test. With 0.2.1 or older you need it in any case:

```toml
[mcp_servers.deskhawk]
command = "deskhawk"
args = ["mcp"]
env_vars = ["XDG_RUNTIME_DIR", "XDG_SESSION_ID"]
```

On the test machine, which has neither variable, the plain entry connected with the code after 0.2.1. A real Linux desktop behind either entry is not tested.

## Try it

Open the Calculator yourself. To keep DeskHawk's own steps to that one app, run `deskhawk limit Calculator` in a terminal first; this does not contain an agent that also has a shell or other tools. Then ask:

```
Use deskhawk to read what the Calculator window shows. Do not click anything.
```

## How to see that it works

- `codex mcp list` shows the entry as `enabled`. It reads the settings only and does not start the server. `Unsupported` in its last column is about sign-in to a server, which DeskHawk does not have.
- In a session, `/mcp` shows the server and its tools, and `/skills` the skill.
- The answer should name what the Calculator's display shows. With the skill the agent runs `deskhawk see`; over MCP it calls the tool `see`. Each call is also a line in the audit log, in the folder that `deskhawk status` names.

## What was checked

On 2026-12-24, with its own home folder, without a model key and without signing in:

| Step | Result |
|---|---|
| `codex mcp add deskhawk -- deskhawk mcp` | `Added global MCP server 'deskhawk'.` |
| `codex mcp list` | `deskhawk  deskhawk  mcp  -  -  enabled  Unsupported` |
| The request `mcpServerStatus/list` to `codex app-server` | server `deskhawk`, version 0.2.1, 11 tools: act, apps, clipboard, find, limit, look, see, status, stop, wait, windows |
| `deskhawk skill --install codex`, then the request `skills/list` | skill `deskhawk`, scope user, enabled, no errors |
| `codex sandbox -- deskhawk status`, default settings, DeskHawk 0.2.1 | exit code 3, `cannot reach the engine host (Operation not permitted (os error 1))` |
| The same with a build of the code after 0.2.1 | exit code 3, `cannot reach the engine host: the system does not permit a connection to /tmp/deskhawk-0/main.sock`, and no advice to run `deskhawk serve` |
| `codex sandbox -- deskhawk stop` with that build | exit code 3, `the stop is not on record: cannot record the stop in` the state folder: `Read-only file system (os error 30)`, then the same message |
| The same with the two settings above | `deskhawk 0.2.1 on fake: ready` |
| A small test program in `codex sandbox` that connects to a socket file in the project folder, to one in `/tmp` and to one that does not exist | `Operation not permitted` for all three; with the two settings above the first two connected |
| A script as MCP server that writes down three of its variables, with all three set in the terminal | `XDG_RUNTIME_DIR` and `XDG_SESSION_ID` not set, `TMPDIR` as in the terminal |
| The same with the line `env_vars` above | all three as in the terminal |
| With a build of the code after 0.2.1: a host on the name of login session 7, started from a terminal that has both variables; then the plain entry and the request `mcpServerStatus/list` | server `deskhawk`, 11 tools; one engine host before and after |

`codex app-server` is an interface that Codex itself marks as experimental. It was used because it lists a server's tools without a session, which needs a sign-in.

## Where these facts come from

Codex's documentation site could not be reached from the test machine on 2026-12-24. The file names and commands above come from the program's own repository ([openai/codex](https://github.com/openai/codex), read 2026-12-24) and from the runs in the table.

Back to [all agent programs](../agents.md).
