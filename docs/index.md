---
title: "DeskHawk: give your agent the desktop, keep the stop key"
description: DeskHawk is an open-source computer use tool for AI agents on Windows. It reads apps as text, clicks and types, and reports what changed after each step.
---

<p>
  <img alt="DeskHawk" src="assets/brand/lockup-light-2x.png" width="320">
</p>

# Give your agent the desktop. Keep the stop key.

DeskHawk is an open-source computer use tool for AI agents on Windows. It reads an app's buttons and fields as text, clicks and types, and shows you each action as it runs.

**[Install](install.md)** · [See what has been tested](status.md)

In PowerShell on Windows 11:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
```

Open a new terminal and run `deskhawk demo`. It works out 12 * 12 in Windows Calculator, with no agent and no key. Close Calculator first, and leave mouse and keyboard alone while it runs.

The programs are not code-signed. Windows may warn you, and Smart App Control may block them: [check your download](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md#verify-a-download). The check does not lift a warning or a block.

![A screen recording. In Calculator the key 1 is already pressed, with an outline and a tick. Then 2 7 × 4 6 = are pressed one after the other, each with an outline and a pointer on it, and 5,842 appears. Then the word safety is typed into the file search of a GitHub page and the matching file shows. A badge at the top says what each step does and how it ended](assets/demo.gif)

Recorded on Windows 11 on 2026-12-23, not sped up, with one cut and short pauses between steps. A script chose the steps, not a model; `by claude` is only the name it gave.

## How it works

<picture>
  <source media="(max-width: 600px)" srcset="assets/xray-phone-light.png">
  <img alt="A drawing of the Calculator window with five outlined controls. Each is tied to its line in the reply of deskhawk see, for example the equals key to: e36 button Equals [1558,1218 513x143] invoke. The Memory recall key reads as disabled. Five of 41 control lines are shown, from a run of version 0.1.5 on 2026-12-20." src="assets/xray-light.png" width="100%">
</picture>

Names, values, states and places. After each step the reply says what changed and how the step ended: `confirmed`, `no_change`, `unverified`, `refused`, `failed`, or `skipped` after a failed or refused step, unless the agent passes `--keep-going`.

## Two modes

**Agent mode** works today. Your agent does the thinking, DeskHawk is its eyes and hands.

- **An agent with a shell:** `deskhawk skill --install claude` or `--install codex`; for another agent, give it the text of `deskhawk skill`. Only Claude in the Claude desktop app was tried. [Set it up](claude-code-windows.md)
- **An app over MCP:** `deskhawk mcp`. Automatic tests only, no real app tried. [Set it up](mcp.md)

**Assistant mode** is in the works and not released: you type or talk to DeskHawk itself. An experimental [voice pilot](pilot.md) exists and has never been connected to a live provider.

## The controls are yours

<picture>
  <source media="(max-width: 600px)" srcset="assets/controls-phone-light.png">
  <img alt="A line of time. The agent clicks. You use the mouse, and it waits, three seconds at most, then the step is refused. If you let go in time, it goes on 1.5 seconds after your last input. You press Ctrl+Alt+Shift+X, and every step is refused until your Yes in a box on the PC." src="assets/controls-light.png" width="100%">
</picture>

With Calculator open, `deskhawk limit Calculator` keeps agents inside it, and widening it needs your Yes. The engine and the command open no network connection and send no telemetry. What your agent reads can go to its model provider.

DeskHawk is not a sandbox. It does not ask before a send, a delete or a payment unless you run `deskhawk confirm on`, and that question misses some. [Safety](safety.md) · [Privacy](privacy.md)

## What has been tested

| Part | State |
|---|---|
| Windows 11 | Built and tested on one PC. CI runs on Windows Server |
| Windows 10 | Not tested |
| macOS | CI only. No person has reported using it |
| Linux | CI and virtual displays. No person has reported using it |
| Agents | Claude in the Claude desktop app. No other agent tried |
| MCP and voice | Automatic tests only |

[Dates, runs and gaps](status.md).

## Compared

Choose [another tool](alternatives.md) when you want a finished voice assistant today, a signed installer, an npm install, or documented macOS and Linux support. What reading costs, with the case where a screenshot is cheaper: [benchmarks](benchmarks.md#what-a-whole-task-costs-to-read).

[Commands](commands.md) · [What you see](presence.md) · [Architecture](architecture.md) · [Platforms](platforms.md) · [Questions](faq.md) · [Source](https://github.com/zakky8/deskhawk) · MIT OR Apache-2.0

<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@type": "SoftwareApplication",
  "name": "DeskHawk",
  "description": "Open-source computer use tool for AI agents on Windows. It reads apps as text, clicks and types, and reports what changed after each step.",
  "applicationCategory": "DeveloperApplication",
  "operatingSystem": "Windows 11",
  "softwareVersion": "0.2.1",
  "url": "https://zakky8.github.io/deskhawk/",
  "downloadUrl": "https://github.com/zakky8/deskhawk/releases/latest",
  "license": "https://github.com/zakky8/deskhawk/blob/main/LICENSE-MIT",
  "sameAs": "https://github.com/zakky8/deskhawk",
  "isAccessibleForFree": true,
  "offers": {
    "@type": "Offer",
    "price": "0",
    "priceCurrency": "USD"
  }
}
</script>
