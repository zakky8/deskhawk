---
title: DeskHawk
description: DeskHawk is an open-source computer use CLI. It lets Claude Code and other AI coding agents control Windows desktop apps as text, without screenshots.
---

<p>
  <img alt="DeskHawk" src="assets/brand/lockup-light-2x.png" width="400">
</p>

# DeskHawk: a computer use CLI for AI agents

**DeskHawk is an open-source computer use CLI for AI agents. It lets Claude Code and other coding agents see and control Windows desktop apps as text, not screenshots.**

DeskHawk is a desktop automation tool for AI coding agents. It reads the real buttons, fields and text of a window through the system's accessibility API (UI Automation on Windows), prints them as short lines of text, and clicks, types and presses keys. Every reply says what changed. Any agent that can run a shell command can use it, and it sends no telemetry.

It is tested on Windows 11, with Claude in the Claude desktop app. Claude Code in a terminal, Codex and four more agent programs have been set up with it on Linux and checked without a model; no model has used it through them. macOS has run in CI only, Linux in CI and on virtual displays, and no person has reported using them on their own desktop ([test status](status.md)).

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

![A screen recording. In Calculator the keys 1 2 7 × 4 6 = are pressed one after the other, each with an outline around the key and a pointer on it, and 5,842 appears. Then the file search of a GitHub page is clicked, the word safety is typed into it and the matching file shows. A badge at the top of the screen says what each step does and how it ended](assets/demo.gif)

A real screen recording on Windows 11 on 2026-12-23, not sped up, with one cut between the two scenes. A script ran the commands, with short pauses between them, and each click waited a moment for the pointer; no AI model chose the steps, and `by claude` on the screen is only the name the script gave as its caller. The outline, the pointer and the badge are DeskHawk's own and [show the person at the PC what an agent does](presence.md) (**Windows only**). The commands themselves reply with text; what a whole task costs an agent to read is [measured here](benchmarks.md#what-a-whole-task-costs-to-read).

## Get it

- [Every way to install](install.md), and how to connect an agent
- [Control Windows desktop apps from Claude Code](claude-code-windows.md)
- [Source code](https://github.com/zakky8/deskhawk#readme)
- [Latest release](https://github.com/zakky8/deskhawk/releases/latest): four archives, for Windows x64, macOS arm64, macOS x64 and Linux x64, with SHA-256 checksums, not code-signed

Windows, in PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
```

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh | sh
```

## Documentation

- [Questions and answers](faq.md)
- [Test status: what was tested, where and when](status.md)
- [Computer use tools compared](alternatives.md)
- [Command reference](commands.md)
- [Use DeskHawk from your agent program](agents.md): one page per program, with what was tested
- [MCP server for apps without a shell](mcp.md)
- [Architecture](architecture.md)
- [Safety model](safety.md)
- [Privacy: what is sent and what is kept](privacy.md)
- [Presence: seeing what an agent does](presence.md)
- [Benchmarks](benchmarks.md)
- [Platforms: Windows, macOS, Linux](platforms.md)
- [The voice pilot](pilot.md)

## Licence

MIT OR Apache-2.0, at your option.

<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@type": "SoftwareApplication",
  "name": "DeskHawk",
  "description": "Open-source computer use CLI for AI agents. It lets Claude Code and other coding agents see and control Windows desktop apps as text, not screenshots.",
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
