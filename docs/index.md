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

![On the left, deskhawk commands and their text replies: Calculator is opened, 127 × 46 = is pressed, and the reply reads Display is 5,842. On the right, a picture of the Calculator window showing 5,842](assets/demo.gif)

The recording is built from a real run on Windows 11 on 2026-12-20: the commands and their unedited replies on the left, and a picture of the Calculator window on the right. The commands were run from a script and return only the text. The whole task was 4 commands and 4,863 bytes of replies.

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
