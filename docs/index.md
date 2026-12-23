---
title: DeskHawk
description: DeskHawk gives AI coding agents live eyes and hands on a desktop computer. It reads real controls as text, reports what changed after every action, and clicks, types and presses keys.
---

# DeskHawk

DeskHawk is an open-source tool that gives AI coding agents live eyes and hands on a desktop computer. It reads the real buttons, fields and text of a window as short lines of text, reports what changed after every action, and clicks, types and presses keys. An agent uses it by running shell commands, so it is built for Claude Code, Codex and any other agent that has a shell. It is tested on Windows 11. macOS and Linux backends are included; each has run against a real calculator app in CI, and no person has yet reported using them on their own desktop.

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

A real screen recording on Windows 11 on 2026-12-23, not sped up, with one cut between the two scenes. A script ran the commands, with short pauses between them, and each click waited a moment for the pointer; no AI model chose the steps, and `by claude` on the screen is only the name the script gave as its caller. **Not in the 0.1.6 download and not on the main branch yet:** the outline, the pointer and the badge, which show the person at the PC what an agent does. They are planned for the next release, on Windows only. (The small pointer and the status pill of the separate voice pilot are something else.) The commands themselves reply with text; what a whole task costs an agent to read is [measured here](benchmarks.md#what-a-whole-task-costs-to-read).

## Get it

- [Source code, install steps and current status](https://github.com/zakky8/deskhawk#readme)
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
- [Command reference](commands.md)
- [Architecture](architecture.md)
- [Safety model](safety.md)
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
  "description": "Open-source tool that gives AI coding agents live eyes and hands on a desktop computer. It reads real controls as text, reports what changed after every action, and clicks, types and presses keys.",
  "applicationCategory": "DeveloperApplication",
  "operatingSystem": "Windows 11",
  "softwareVersion": "0.1.6",
  "url": "https://zakky8.github.io/deskhawk/",
  "downloadUrl": "https://github.com/zakky8/deskhawk/releases/latest",
  "license": "https://github.com/zakky8/deskhawk#licence",
  "isAccessibleForFree": true,
  "offers": {
    "@type": "Offer",
    "price": "0",
    "priceCurrency": "USD"
  }
}
</script>
