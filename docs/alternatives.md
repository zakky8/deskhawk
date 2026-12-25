---
title: "Computer use tools for AI agents compared"
description: How DeskHawk, OpenAI Skydive, Freefall, agent-desktop, Windows-MCP, Cua Driver and others control desktop apps with AI, and when each is the better choice.
last_modified_at: 2026-12-25
---

# Computer use tools for AI agents compared

Last updated: 2026-12-25.

For a coding agent on Windows, the main open-source choices include agent-desktop (command line, skill and MCP), Windows-MCP (MCP server), Cua Driver (MCP and command line) and DeskHawk (command line and skill, and an optional MCP server). This page lists what each one gives the agent, how it connects, and when another tool is the better choice.

Each fact links to that project's own source at a fixed commit, with two exceptions: OpenAI Skydive is described from OpenAI's own pages, and "no analytics service found" is the result of a search explained at the end of the page. OpenAI's pages were read on 2026-12-25, Cua Driver and DeskDive on 2026-12-24, agent-desktop and Freefall on 2026-12-23, the others on 2026-12-18. These projects change daily, so follow the links for their current state. None of them was run for this page, so nothing here compares speed or quality.

## What DeskHawk does

- **What the agent gets on Windows:** controls as short lines of text. A window is read again when the system reports a change in it, and when the agent looks more than 100 ms after the last read. Every reply starts with what changed. A window with no controls is read from its picture on the PC and still arrives as text.
- **How an agent connects:** a command line and a skill file ([with Claude Code](claude-code-windows.md)). An optional [MCP server](mcp.md) with eleven tools, `deskhawk mcp`, is there for apps without a shell.
- **Telemetry:** none.
- **What it lacks:** a signed build, a voice mode tested with a live provider, and use by a person on macOS or Linux.

Choose it when your agent has a shell, you work on Windows, and you want an [app limit](safety.md#the-app-limit) that agents can narrow but only you can widen.

## When to choose agent-desktop instead

It is the closest tool to DeskHawk: a command line that reads the accessibility tree and returns text instead of screenshots. Choose it when you want an npm install, a C library, or documented macOS and Linux support.

- **What the agent gets on Windows:** the accessibility tree as JSON, with a ref for every element the agent can act on ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md?plain=1#L12)), read through UI Automation ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md?plain=1#L148)). Screenshots are a separate command ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md?plain=1#L132)).
- **How an agent connects:** command line, a skill ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md?plain=1#L101-L105)), an MCP server that serves every command as a tool ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md?plain=1#L118)), and a C library ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md?plain=1#L156)).
- **Install:** `npm install -g agent-desktop` ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md?plain=1#L19)).
- **Systems:** macOS 13 or later, Windows 10 1809 or later, Ubuntu 24.04 or later ([README](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/README.md?plain=1#L145-L149)).
- **Telemetry:** no analytics service found in the program's source. Its documentation website uses one ([source](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/apps/docs/package.json#L21)).
- **Source read:** [agent-desktop](https://github.com/vercel-labs/agent-desktop/tree/433a9ca3624e44ebdd56827e9b5017fb19803a32), 2026-12-23

DeskHawk's replies start with what changed in every window, it reads windows without controls through local text recognition, and it has an app limit that needs your Yes to widen. A search of agent-desktop's documents and source on 2026-12-23 found no app limit, stop key or text recognition under the usual words, and its own FAQ says that it cannot see an app without an accessibility tree ([FAQ](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/docs/faq.md?plain=1#L9)). It has an optional agent cursor with a click ripple, an outline and a label ([documentation](https://github.com/vercel-labs/agent-desktop/blob/433a9ca3624e44ebdd56827e9b5017fb19803a32/apps/docs/content/docs/commands/system.mdx?plain=1#L116-L136)); DeskHawk shows its badge, pointer and outline by default, on Windows only.

## When to choose Cua Driver instead

Choose it when you need macOS or Linux today. DeskHawk's macOS backend has run in CI only, its Linux backend in CI and on virtual displays.

- **What the agent gets on Windows:** By default its MCP server offers the tools `apps`, `computer`, `browser` and `recording`, and `computer` returns a screenshot with numbered controls ([documentation](https://github.com/trycua/cua/blob/202c54051f97dd5f1533a4377aa9bb3860662232/libs/cua-driver/rust/Skills/cua-driver/SKILL.md?plain=1#L42-L45)). The separate `get_window_state` tool, on the command line and in the full MCP tool list (`--legacy-mcp`), returns the accessibility tree and a screenshot by default; either can be turned off ([documentation](https://github.com/trycua/cua/blob/202c54051f97dd5f1533a4377aa9bb3860662232/libs/cua-driver/rust/Skills/cua-driver/SKILL.md?plain=1#L47), [source](https://github.com/trycua/cua/blob/202c54051f97dd5f1533a4377aa9bb3860662232/libs/cua-driver/rust/crates/platform-windows/src/tools/get_window_state.rs#L325-L326))
- **How an agent connects:** MCP server and command line ([docs](https://github.com/trycua/cua/blob/202c54051f97dd5f1533a4377aa9bb3860662232/docs/content/docs/cua-driver/reference/mcp-tools/index.mdx?plain=1#L12))
- **Telemetry:** On by default; can be turned off ([source](https://github.com/trycua/cua/blob/202c54051f97dd5f1533a4377aa9bb3860662232/libs/cua-driver/rust/crates/cua-driver/src/telemetry.rs#L6-L8))
- **Better when:** You need macOS or Linux today ([README](https://github.com/trycua/cua/blob/202c54051f97dd5f1533a4377aa9bb3860662232/libs/cua-driver/README.md?plain=1#L44))
- **Source read:** [Cua Driver](https://github.com/trycua/cua/tree/202c54051f97dd5f1533a4377aa9bb3860662232/libs/cua-driver), 2026-12-24

## When to choose Windows-MCP instead

Choose it when your agent speaks only MCP (no model has used DeskHawk's MCP server through a real MCP app yet), or when you want the MCP server to run PowerShell too. DeskHawk has no tool that runs shell commands.

- **What the agent gets on Windows:** The accessibility tree as text, built again for every tool call ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/__main__.py#L226-L227)), with an optional screenshot
- **How an agent connects:** MCP server with 21 tools ([docs](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/CLAUDE.md?plain=1#L7)), one of which runs any PowerShell command ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/tools/shell.py#L47-L48))
- **Telemetry:** On by default; can be turned off ([source](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/src/windows_mcp/__main__.py#L382))
- **What the person sees:** amber edges around the screen and a countdown box before the agent takes control ([README](https://github.com/CursorTouch/Windows-MCP/blob/b4733e65edf49b401cb3dd507e6a8ef1daa4284d/README.md), "Desktop control")
- **Better when:** Your agent has no shell and speaks only MCP
- **Source read:** [Windows-MCP](https://github.com/CursorTouch/Windows-MCP/tree/b4733e65edf49b401cb3dd507e6a8ef1daa4284d), 2026-12-18

## When to choose OpenAI Skydive instead

Choose it when you have a ChatGPT plan that includes it and want to type or talk to a finished assistant now. DeskHawk's assistant mode is not released.

- **What it works from:** a live video of the whole desktop ([OpenAI](https://openai.com/index/meet-skydive/)).
- **How you use it:** you type or talk in the ChatGPT desktop app for macOS or Windows ([help page](https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows)).
- **How another agent connects:** none of the pages read describes a way.
- **Who gets it:** ChatGPT Pro outside the European Economic Area, the United Kingdom and Switzerland, and Business with a Premium seat. There is a holiday trial for Plus (outside the same places) and Business Standard with a fixed end, 2 January 2027 at 10 a.m. Pacific time ([promo page](https://help.openai.com/en/articles/20001753-skydive-holiday-promo)).
- **Source read:** OpenAI's own pages, 2026-12-25. It was not run, and the two have not been measured against each other.

## When to choose Freefall instead

Choose it when you want a voice assistant on an Apple silicon Mac. It was not run.

- **What the agent gets on Windows:** A picture of the screen. Its Windows client reads accessibility elements from the windows of the app a session is bound to, and a full-screen session binds none ([client README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md?plain=1#L13-L17), [same file](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md?plain=1#L53)). Windows is a preview: the Start menu entry only plans ([script](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/packaging/freefall.cmd#L12-L13)), a command can act inside the one bound app, and the mode that uses the real mouse and keyboard is refused ([client README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/clients/windows/README.md?plain=1#L71-L75))
- **How an agent connects:** MCP server. Its observe tool returns the latest screen frame, and with no app connected it runs in dry-run only ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md?plain=1#L371-L384))
- **Telemetry:** None, by its README ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md?plain=1#L529))
- **Better when:** You want a voice assistant on an Apple silicon Mac, with your choice of model ([README](https://github.com/walidboulanouar/freefall/blob/9c4912dd4ae3ff9a6736c58af90fafb826fee931/README.md?plain=1#L23-L29))
- **Source read:** [Freefall](https://github.com/walidboulanouar/freefall/tree/9c4912dd4ae3ff9a6736c58af90fafb826fee931), 2026-12-23

## When to choose Opensky instead

Choose it when you want a complete assistant with voice and signed installers. DeskHawk has no signed build, and its voice mode has never been connected to a live provider.

- **What the agent gets on Windows:** Screenshots; a list of controls is added only when a setting is on ([source](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/app/main.js#L1679)), read by starting PowerShell ([source](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/app/controls/windows.js#L282))
- **How an agent connects:** Its own command line, which sends requests to the model provider you choose ([docs](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/docs/cli.md?plain=1#L44))
- **Telemetry:** No analytics service found in its source
- **Better when:** You want a complete assistant with voice and signed Mac and Windows installers ([README](https://github.com/saadkamal/opensky/blob/e94a0f1e2f2aa6c7d9f093c74700654db13e12df/README.md?plain=1#L38-L44))
- **Source read:** [Opensky](https://github.com/saadkamal/opensky/tree/e94a0f1e2f2aa6c7d9f093c74700654db13e12df), 2026-12-18

## When to choose DeskDive instead

Choose it when you are on Linux. No person has reported using DeskHawk on their own Linux desktop.

- **What the agent gets on Windows:** A JPEG of the screen ([source](https://github.com/lymvista/DeskDive/blob/d05fa9a9a4c071d33da37b86f848d7123b40ce1e/src/mcp.rs#L253))
- **How an agent connects:** MCP server with 6 tools ([source](https://github.com/lymvista/DeskDive/blob/d05fa9a9a4c071d33da37b86f848d7123b40ce1e/src/mcp.rs#L253-L270))
- **Telemetry:** No analytics service found in its source
- **Better when:** You are on Linux; its README lists Linux X11, Linux Wayland, macOS on Apple silicon and Windows 10/11 as verified ([README](https://github.com/lymvista/DeskDive/blob/d05fa9a9a4c071d33da37b86f848d7123b40ce1e/README.md?plain=1#L141-L148)). On native Wayland it captures the screen but does not send mouse or keyboard input ([docs](https://github.com/lymvista/DeskDive/blob/d05fa9a9a4c071d33da37b86f848d7123b40ce1e/docs/wayland.md?plain=1#L44))
- **Source read:** [DeskDive](https://github.com/lymvista/DeskDive/tree/d05fa9a9a4c071d33da37b86f848d7123b40ce1e), 2026-12-24

## How the telemetry lines were checked

"No analytics service found" means a search of that repository for `posthog`, `sentry`, `mixpanel`, `analytics` and `telemetry` found no code in the program that reports to one.

If something here is wrong or out of date, please [open an issue](https://github.com/zakky8/deskhawk/issues).
