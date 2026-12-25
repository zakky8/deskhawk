---
title: MCP server for Windows desktop control
description: How to connect an app such as Claude Desktop, Cursor, Windsurf or Cline to DeskHawk over MCP, when the command line is the better choice, and what has been tested.
last_modified_at: 2026-12-24
---

# DeskHawk over MCP: an MCP server for Windows desktop control

Last updated: 2026-12-24.

`deskhawk mcp` is an MCP server on standard input and output. It lets an app that has no shell see and use Windows desktop apps through DeskHawk. It is optional: the command line and the skill do the same work for fewer tokens.

**What is tested:** an automatic test suite starts the program, talks to it over standard input and output as an MCP client does, and checks its replies against a built-in fake desktop. All 22 tests passed in CI on 2026-12-24 on hosted Windows Server 2025, macOS and Linux ([run](https://github.com/zakky8/deskhawk/actions/runs/51548030175)). More tests connect it to a running engine host, also with the fake desktop, and check the stop, the app limit, the questions to the person and the audit log. The official MCP client for Python has talked to it too, on Linux only and with the same fake desktop: see [the check with the official client](#has-it-been-checked-with-an-official-mcp-client). On 2026-12-24 six agent programs started the server on the same Linux system and two of them listed its tools, with no model behind them: see [agent programs](agents.md). **What is not:** the official client on Windows, macOS or a real desktop, a model using the tools through any real app, and the desktop apps on this page, so neither Claude Desktop nor Cursor, Windsurf or Cline. The settings below come from each app's own documentation, and nobody has reported using DeskHawk from any of them.

## Should I use MCP or the command line?

| <span class="sr-only">What is compared</span> | Command line and skill | MCP |
|---|---|---|
| Use it when | Your agent can run shell commands (Claude Code, Codex) | Your app has no shell |
| Added to every session | 275 characters: the skill's description | 8,929 bytes: the tool list (8,030) and the server's instructions (899) |
| Added when used | 6,499 bytes: the skill file, once in a session | Nothing more |
| Replies | Text | The same text. `look` also returns a picture unless the agent asks for none |
| Setup | `deskhawk skill --install claude` | One entry in the app's settings |

At three to four bytes a token, 8,929 bytes is about 2,230 to 2,980 tokens. That is an estimate; no tokenizer was run. An app that loads the whole tool list pays it in every session, also in one that never touches the desktop. Some clients load tool definitions only when they are needed; Claude Code does so by default, and its documentation still calls command-line tools more context-efficient than MCP servers ([source](https://code.claude.com/docs/en/costs), read 2026-12-23).

Measured on 2026-12-24. `deskhawk bench --sizes` prints them for your copy. What a reply costs is in the [benchmarks](benchmarks.md#what-mcp-adds).

## Which tools does it offer?

| Tool | What it does |
|---|---|
| `see` | Reads a window as lines of controls, each with a ref such as `e12` |
| `windows` | Lists the open windows, front to back: id, title, app and rectangle |
| `find` | Searches controls by text in every window, or in one |
| `act` | Runs 1 to 32 steps in order and reports what each one changed. It takes every step of [`deskhawk act`](commands.md#deskhawk-act), among them `paste` for a long text, `move`, `resize`, `maximize`, `minimize` and `restore` for a window, `menu` for a path in a window's menu bar, and `open` with the name of an installed program |
| `wait` | Waits until something changes or a condition holds, at most 45 seconds a call |
| `look` | Returns a picture of a control, window, area, the main screen or one monitor (`{"screen": 2}`), with its main colours. `"image": false` returns only the rectangle and the colours. The target `"displays"` lists the monitors as text |
| `apps` | Lists the installed programs by the names that `open` takes, or only those whose name contains `text` |
| `clipboard` | Returns the text on the clipboard, one time, after you answer Yes in a box on your screen |
| `status` | Reports the engine's state, the app limit, and the folders of the audit log and of the stop record. It changes nothing |
| `limit` | Without arguments, shows the app limit. With `windows` or `apps`, sets it; with `"off": true`, removes it |
| `stop` | Stops the engine for every agent that uses it, at once, with a `reason` if one is given, also while another call of the same app is running. A running `wait` then ends, normally within a second; after any other call, or while a question box this app asked for waits for you, the answer comes when that is over |

No tool can lift a stop; that takes `deskhawk resume` in a terminal and your Yes. A first or a narrower app limit is set at once. A wider one, or `off`, opens a box on your screen, and nothing changes unless you answer Yes. One request can name at most 32 apps and add at most ten to a limit, fewer when their names are so long that the box could not show them all on a small screen. While that box is open, no step that acts runs, for any agent. While the engine is stopped, no box opens and the limit cannot be made wider. `look` is the one tool that sends a picture to the model; the others return text.

What to know about some of them:

- `apps` prints one line for each program, which can be a hundred lines or more ([170 programs on one PC](status.md#paste-the-clipboard-and-installed-programs)). Giving it a `text` keeps the reply short.
- `clipboard` asks you for every single reading. No answer within 30 seconds is a No, and then the reply says nothing about what is on the clipboard. The text can be up to 100,000 characters long, and all of it goes to the model. It is written to no log.
- `clipboard` and a wider `limit` open no box while you use the mouse or keyboard, or while a step runs: after three seconds of waiting for each the call is refused, and the app can ask again.
- After a No, or no answer, the same question is not put again for 30 seconds, and all questions together are put at most four times a minute. The app is told how long to wait. When no box could be shown, the reply says that you were not asked. How the box takes a Yes: [the question box](safety.md#the-question-box).
- `paste` is real input. It goes over your clipboard and puts the old content back. It is refused in a password field, and when that could not be put back whole, such as a picture or files.
- Under an app limit, window steps, `menu` and `paste` need their window inside the limit, `apps` lists only the programs inside it, and no monitor is shown. The list of the monitors is, because it says nothing about any window. No limit covers the clipboard, so `clipboard` asks you with a limit and without one.

The rules of each are in the [commands](commands.md) and the [safety model](safety.md).

## Is it as safe as the command line?

It goes through the same engine host, so the same controls apply:

- `Ctrl+Alt+Shift+X` stops the engine: no step sends input after it. Only your Yes in the box that `deskhawk resume` shows lifts it through DeskHawk.
- Real input waits while you use the mouse or keyboard, and is refused after three seconds.
- An app limit holds for every tool of this server, whoever set it: windows outside it are refused, hidden or only counted. An agent can narrow it with the `limit` tool; only your Yes makes it wider. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools.
- Without an app limit an agent can open a terminal and type into it, so MCP does not keep a shell away from an app. Set `deskhawk limit` if that matters; it closes this way through DeskHawk only.
- Fields marked as password fields are listed without their values.
- Every step, and every change of the limit, is written to the local audit log with the name the app gives itself. That name is also what the badge on the screen shows. The app chooses it, so it is a label and not a proof. An app that gives no name, a name with "deskhawk" in it, or one of DeskHawk's own (`cli`, `bench`, `pilot`) is shown as `mcp`.
- The server opens no network connection. What the app then sends to its model provider is up to that app.

Text read from the screen is marked as untrusted, but a page or document can still try to mislead an agent. Keep your app's question before each tool call switched on. More: [safety model](safety.md).

## Set it up

If your coding app lets its agent run terminal commands, try the [skill text](install.md#any-other-agent) first: it costs fewer tokens. That is untested in these apps too.

Every agent program has a page of its own with the exact lines for it, and with what was tested: [agent programs](agents.md).

1. [Install DeskHawk](install.md) and check it with `deskhawk status` in a new terminal.
2. Add the entry below to your app's settings file. If the file already has `mcpServers`, add only the `deskhawk` part inside it.
3. Quit the app completely and start it again.

If the app cannot find `deskhawk`, use the full path. With the install script on Windows that is the following, with your user name and with doubled backslashes:

```
"command": "C:\\Users\\YOU\\AppData\\Local\\Programs\\DeskHawk\\deskhawk.exe"
```

### Things to know

- After `deskhawk resume` or `deskhawk serve --shutdown` the engine host ends, and the MCP server ends with it (exit code 3). If the app does not start it again by itself, restart the app.
- After an update from 0.1.6 or older, an engine host of the old version can still be running and answers `Method not found: initialize`. Run `deskhawk serve --shutdown` once.
- The engine host keeps running while an app holds its MCP connection open.
- After [`deskhawk confirm on`](commands.md#confirm) in a terminal, an `act` that would press a control with a risky name waits up to 30 seconds for your Yes, and after three seconds of waiting for each it is refused while you use the mouse or keyboard or while another step runs. When the app has left or cancelled by the time you answer, nothing is pressed. No tool changes this setting; `status` shows it.
- When the `limit` tool asks you, the app can give up waiting before you answer. The box stays open, and your answer still counts. With `clipboard` nothing is read for an app that has left by then.
- A stop or an app limit is kept in your profile folder, which an engine started inside an app that is installed as a Windows package and one started outside it both see. One that 0.1.6 or older saved inside such an app may be known only there. `deskhawk status` and the `status` tool name the folders in use; see the [safety model](safety.md#what-deskhawk-does-not-protect-against).
- Cancelling in the app does not end an `act` that has begun; the stop key or the `stop` tool does. An `act`, `limit` or `clipboard` that still waits for its turn when the app closes the connection is not run. You are not asked for an app that has left, or has cancelled its request, before the box opens.
- At most 64 requests, of 4 MiB together, can wait behind a running call, and 16 subscriptions can be open. More are answered with an error; a stop still gets through, as long as the app reads its replies. One request can be 4 MiB long. A longer one is not run, and is answered with an error too.
- `DESKHAWK_MCP_STRUCTURED=1` adds the reply's data as JSON next to the text. It is off because it makes replies about three times as long ([measured on two replies](benchmarks.md#what-mcp-adds)).

### Claude Desktop

Open Settings, then Developer, then **Edit Config**. The file is `%APPDATA%\Claude\claude_desktop_config.json` on Windows, `~/Library/Application Support/Claude/claude_desktop_config.json` on macOS and `~/.config/Claude/claude_desktop_config.json` on Linux ([MCP documentation](https://modelcontextprotocol.io/docs/develop/connect-local-servers), read 2026-12-23). An app that is installed as a Windows package can keep its file inside its own data instead, so open it with **Edit Config**. If the app does not find `deskhawk`, give the full path, as shown above.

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

The Code tab of the same app has a shell. There, use the skill: [Claude Code on Windows](claude-code-windows.md).

### Cursor

The file is `~/.cursor/mcp.json` for all projects, or `.cursor/mcp.json` in one project ([documentation](https://docs.grok.com/build/agents-window/mcp), read 2026-12-23). Cursor's own documentation address, `cursor.com/docs/context/mcp`, sends you to that page, which uses the name Grok Build. Its table says `type` is required, while its examples leave it out.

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

### Windsurf (now Devin Desktop)

Windsurf's documentation now lives at Devin Desktop. In Cascade's MCP menu choose **Open MCP config file**. It opens `%APPDATA%\devin\mcp_config.json` on Windows and `~/.config/devin/mcp_config.json` on macOS and Linux ([location](https://docs.devin.ai/windsurf/plugins/cascade/mcp), [format](https://docs.devin.ai/cli/extensibility/mcp/configuration), read 2026-12-23).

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

The same documentation also names `~/.codeium/windsurf/mcp_config.json`, which the editor's own MCP discovery reads. We could not confirm which file an older Windsurf version uses, so open it from the menu.

### Cline

In the Cline panel choose the **MCP Servers** icon, then **Configure**, then **Configure MCP Servers**. The Cline command line keeps its file at `~/.cline/data/settings/cline_mcp_settings.json` ([documentation](https://docs.cline.bot/mcp/configuring-mcp-servers), read 2026-12-23).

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

Leave `autoApprove` empty, so that Cline asks you before each call.

## Has it been checked with an official MCP client?

Yes, on 2026-12-24, on one system: Ubuntu 24.04 (x86-64), in a debug build from source, against the built-in fake desktop. The client was the MCP Python SDK, version 2.4.1 of the package `mcp`. The script is [mcp_conformance.py](https://github.com/zakky8/deskhawk/blob/main/.github/scripts/mcp_conformance.py). It is run by hand and not in CI, and all its 200 checks passed. It reaches the server in two ways: by itself, and in front of an engine host as an app does.

**What passed:**

- The client connected with the protocol revisions 2025-11-25 and 2026-07-28, read the instructions and listed the eleven tools. The older 2025-06-18 was checked with a handshake only.
- Every tool was called with input that is right and input that is wrong. `clipboard` was refused each time, because nobody can be asked on the fake desktop. No tool declares an output schema, so there was none to check a reply against.
- An unknown tool, a call before the handshake, broken lines, and a request of more than 4 MiB each got an error that the protocol allows.
- A `wait` of 45 seconds was cancelled, and the next call was answered within 5 seconds. When the input closed during a `wait`, the server ended with exit code 0.
- 40 calls at once each got their own answer. 60 tool lists at once, about 490 KB, arrived whole. `see` with every control was called too, but the fake desktop has so few that its reply was 1,006 bytes.

The command line mode of the MCP Inspector, version 2.20.0, also listed the tools on the same system and called all eleven; `clipboard` was refused.

Five faults were fixed, places where the server did not follow the protocol: the number of an error code, a null id in some errors, ids that are neither a string nor an integer, tool arguments that are not an object, and errors that did not say which request they were for. All 200 checks pass on the code with the fixes. Automated tests of the fixes passed in CI on hosted Windows Server 2025 on 2026-12-24 ([run](https://github.com/zakky8/deskhawk/actions/runs/51548030175)). On the same day the script ran twice on a debug build of the tag `v0.2.1`, with Python 3.13, and once on the code after it, at commit `46676e8`: all 200 checks passed each time ([record](https://github.com/zakky8/deskhawk/blob/main/records/2026-12-24-agent-programs-linux.md)). The runs on record are on Linux only.

**What the server does where the protocol leaves a choice:**

- An error for a message whose id cannot be read has no `id` at all. Plain JSON-RPC 2.0 writes a null there. The official Python client wants that null and refuses such a line, so the script reads these lines itself and not through the client. An app sees this only after it sent a broken message.
- In a line that is broken or longer than 4 MiB, an id of more than about 1,000 bytes counts as one that cannot be read. Such a line gets the code -32700.
- Tool arguments that are not an object are a protocol error, -32602, so the model may not see it. A mistake inside the arguments is a tool result with `isError`, which the model does see.
- `"arguments": null` counts as no arguments.

**Still untested:** a real desktop behind the official client, the official client on Windows and macOS, a large `see` reply through it, and a model using the tools through a real MCP app.

## Tell us how it went

If you try one of these apps, please [open an issue](https://github.com/zakky8/deskhawk/issues) with the app, its version and what happened, also when it worked.
