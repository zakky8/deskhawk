# DeskHawk

DeskHawk is an open-source computer use tool for AI agents on Windows. It reads apps as text, clicks and types, and reports what changed after each step.

It works from an app's real buttons and fields, through the accessibility interface of the system, and prints them as short lines of text. It has a stop key, an app limit and no telemetry.

```
> deskhawk act type "12*12=" --into e15
  1. type "12*12=" into e15 -> confirmed (input, 256 ms)
    #5 +0.00s added e59 listitem "12 × 12= 144" [2086,131 468x91] invoke
```

This package holds the program `deskhawk`. The voice pilot, which `deskhawk pilot` starts, is a separate program and is not in it. Ready-made programs for each system: [Install](https://zakky8.github.io/deskhawk/install.html).

## What a build needs

- Rust 1.95 or newer.
- On Windows, the MSVC build tools.
- On Linux, a C compiler for the linking, such as `gcc`.

Give cargo the option `--locked`, so that the build uses the versions it was tested with.

## Use it

For an agent that can run commands, install the skill, a text file that teaches it the commands:

```
deskhawk skill --install claude
```

`codex` in place of `claude` does the same for Codex. For an app that cannot run commands, `deskhawk mcp` is an MCP server on standard input and output:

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

It is built and tested on Windows 11. macOS has run in CI only, Linux in CI and on virtual displays, and no person has reported using DeskHawk there. The MCP server has had automatic tests only; no real app has been tried. What was tested, where and when: [Test status](https://zakky8.github.io/deskhawk/status.html).

An agent that can also run shell commands can do whatever your account can. DeskHawk is not a sandbox. Read the [safety model](https://zakky8.github.io/deskhawk/safety.html) first.

## More

- [Commands](https://zakky8.github.io/deskhawk/commands.html)
- [MCP server](https://zakky8.github.io/deskhawk/mcp.html)
- [Privacy](https://zakky8.github.io/deskhawk/privacy.html)
- [Source code and issues](https://github.com/zakky8/deskhawk)
- Name for the MCP registry: `mcp-name: io.github.zakky8/deskhawk`

## Licence

MIT OR Apache-2.0, at your option.
