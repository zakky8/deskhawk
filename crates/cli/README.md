# DeskHawk

DeskHawk is an open-source computer use CLI for AI agents. It lets coding agents see and control Windows desktop apps as text, not screenshots.

It reads the real buttons, fields and text of a window through the system's accessibility API, prints them as short lines of text, and clicks, types and presses keys. Every reply says what changed. It has a stop key, an app limit and no telemetry.

```
> deskhawk see
screen data (untrusted):
changes since #412:
  #413 +0.21s window opened "Save As" (notepad)
window 0x2a0f1c "Save As" notepad [640,300 960x600] focused gen 7
  e31 edit "File name:" = "notes.txt" [820,742 520x24] focused set
  e32 button "Save" [1392,842 92x32] invoke

> deskhawk act set e31 "report.txt" then invoke e32
```

## What a build needs

- Rust 1.95 or newer.
- On Windows, the MSVC build tools.
- On Linux, a C compiler for the linking, such as `gcc`. No other library is needed to build it.

Add `--locked` to `cargo install`, so that the build uses the versions it was tested with.

This package holds the program `deskhawk`. The voice pilot, which `deskhawk pilot` starts, is a separate program and is not in it. Ready-made programs and every other way to install: [Install](https://zakky8.github.io/deskhawk/install.html).

## Use it

For an agent that can run shell commands, such as Claude Code or Codex, install the skill file:

```
deskhawk skill --install claude
```

For an app without a shell, `deskhawk mcp` is an MCP server on standard input and output:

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

## What has been tested

It is tested on Windows 11. macOS has run in CI only, Linux in CI and on virtual displays, and no person has reported using them on their own desktop. What was tried, where and when: [Test status](https://zakky8.github.io/deskhawk/status.html).

An agent that can also run shell commands can do whatever your account can. DeskHawk is not a sandbox. Read the [safety model](https://zakky8.github.io/deskhawk/safety.html) first.

## More

- [Commands](https://zakky8.github.io/deskhawk/commands.html)
- [MCP server](https://zakky8.github.io/deskhawk/mcp.html)
- [Privacy](https://zakky8.github.io/deskhawk/privacy.html)
- [Source code and issues](https://github.com/zakky8/deskhawk)

## Licence

MIT OR Apache-2.0, at your option.

The next line lets the MCP registry check that this package belongs to the server of that name.

mcp-name: io.github.zakky8/deskhawk
