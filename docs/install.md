---
title: Install on Windows, macOS and Linux
description: Install DeskHawk with PowerShell, Scoop, cargo or a release archive, check the download, and connect Claude Code or another agent.
---

# Install

There are six ways to install DeskHawk. On Windows, use the install script unless you have a reason not to. Each section says what is checked and what is not.

## With the install script

Windows, in PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
```

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh | sh
```

Each script downloads the latest release archive for your system, checks it against `SHA256SUMS.txt` and stops if they differ, then copies the programs to `%LOCALAPPDATA%\Programs\DeskHawk` (and adds that folder to your user `PATH`) or to `~/.local/bin`. Neither needs administrator rights or root. They are short; read [install.ps1](https://github.com/zakky8/deskhawk/blob/main/install.ps1) or [install.sh](https://github.com/zakky8/deskhawk/blob/main/install.sh) first if you like. CI runs both against the published release on GitHub-hosted Windows, Ubuntu and macOS runners; the case of a wrong checksum is run for `install.sh` only ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/install.yml)). The notes on signing below apply to these downloads too.

From 0.1.5 on, every release archive has signed build provenance. `gh attestation verify <file> --repo zakky8/deskhawk`, with the GitHub CLI signed in, confirms that a workflow of this repository built the file; it was run on the four 0.1.5 archives, and it failed, as it should, for a copy with one byte added. GitHub listed an attestation for every archive of 0.1.5 and 0.1.6 (read 2026-12-23), and the same workflow makes those of 0.2.0 and later. This is not code signing: Windows and macOS still show their warnings.

### After an upgrade

- Run `deskhawk serve --shutdown` once. An engine host of the old version that is still running does not know the new commands and refuses them, `deskhawk confirm` with `Method not found`. On Windows the install script ends it by itself.
- On macOS and Linux, from 0.2.1 or older to a later version: a host that was started with other values of `XDG_RUNTIME_DIR` or `TMPDIR` than the system's is not found by the new `deskhawk serve --shutdown`, which then says `no engine host is running`. Run it before the upgrade, where those values are set, or close the programs that run its MCP server; it then ends by itself after ten minutes.
- Run `deskhawk skill --install claude --force` (or the word you installed with) to get the new skill file. `--force` replaces a skill file that you have edited.
- Update `deskhawk` and `deskhawk-pilot` together.
- From 0.1.6 or older on Windows: the records have moved to `%USERPROFILE%\.deskhawk`. A stop or an app limit in the old folder still holds ([details](privacy.md#what-it-keeps-on-your-pc)).

## Windows, from a release

1. Download `deskhawk-<version>-windows-x64.zip` and `SHA256SUMS.txt` from the [latest release](https://github.com/zakky8/deskhawk/releases/latest).
2. Check the download: `Get-FileHash deskhawk-<version>-windows-x64.zip -Algorithm SHA256` must print the value in `SHA256SUMS.txt`.
3. Unzip it and put the folder on your `PATH`.

The programs are not code-signed, so Windows may show a warning the first time you run one.

The programs hold the Visual C++ runtime themselves. Those of 0.1.6 and older do not: if one of them says that `VCRUNTIME140.dll` is missing, install the current version.

## Windows, with Scoop

```
scoop bucket add deskhawk https://github.com/zakky8/deskhawk
scoop install deskhawk
```

The Scoop manifest installs the same release archive and checks its SHA-256. CI installs the published release with Scoop on a GitHub-hosted Windows runner and runs the installed program ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/install.yml)).

## macOS and Linux, from a release

The [latest release](https://github.com/zakky8/deskhawk/releases/latest) has `deskhawk-<version>-macos-arm64.tar.gz`, `deskhawk-<version>-macos-x64.tar.gz` and `deskhawk-<version>-linux-x64.tar.gz`. Check the download against `SHA256SUMS.txt` with `shasum -a 256` or `sha256sum`, unpack it, and put the folder on your `PATH`.

These programs are built in CI. The same source has run against a real calculator app in CI on macOS and on a virtual X11 desktop (see [Status](status.md)), but no person has reported using them on their own desktop. They are not signed or notarised, so macOS blocks a downloaded copy until you allow it; building from source avoids that. The Linux programs are built on Ubuntu 22.04, and `deskhawk-pilot` needs the ALSA library (`libasound2`) at run time. On macOS, grant your terminal the Accessibility permission. See the [platforms page](platforms.md) before you try them.

## Any system, with cargo

You need Rust 1.95 or newer. On Windows you also need the MSVC build tools.

```
cargo install --git https://github.com/zakky8/deskhawk --locked --tag v0.2.1 deskhawk
```

Without `--tag v0.2.1` you get the newest source.

## Any system, from source

```
git clone https://github.com/zakky8/deskhawk
cd deskhawk
cargo build --release -p deskhawk
```

The program is `target/release/deskhawk`. Put it on your `PATH`.

## Connect an agent

### Claude Code

```
deskhawk skill --install claude
```

This writes `~/.claude/skills/deskhawk/SKILL.md`. Start a new Claude Code session and ask for something in a desktop app, for example "open Notepad and type hello". Claude Code loads the skill when a task needs the desktop and runs `deskhawk` commands in its shell. The skill pre-approves the nine commands that read and act, `deskhawk act` among them, so Claude Code does not ask you before each of those ([what that means](safety.md#what-deskhawk-does-not-protect-against)); `limit`, `confirm`, `apps`, `clipboard`, `resume`, `serve`, `skill`, `bench`, `mcp` and `pilot` still ask you.

An agent can still reach for its own desktop tool first unless the request names DeskHawk. One standing line fixes that: "For anything in a desktop app or window on this computer, use the deskhawk skill." Putting that line in your `CLAUDE.md` is the way to make DeskHawk the default: `deskhawk skill --install claude --prefer` adds it in a marked block, only when you run it, and `--no-prefer` takes it out ([details](commands.md#skill)). Test results are on the [status page](status.md#claude-code).

### Codex

```
deskhawk skill --install codex
```

This writes `~/.agents/skills/deskhawk/SKILL.md`. Codex runs shell commands in a sandbox. On Linux its default sandbox stops a command from reaching the engine host, also one that runs in another terminal; what to do is on [the Codex page](agents/codex.md#on-linux-the-default-sandbox-blocks-the-commands). On Windows and macOS this is not tested: if a command ends with exit code 3 there, read its message; where it says to run `deskhawk serve`, do that in a normal terminal, leave it open, and try again.

### Gemini CLI and GitHub Copilot CLI

```
deskhawk skill --install gemini
deskhawk skill --install copilot
```

The first writes `~/.gemini/skills/deskhawk/SKILL.md`, the second `~/.copilot/skills/deskhawk/SKILL.md`. With `--prefer` each also adds the one line to that program's own instructions file, `~/.gemini/GEMINI.md` or `~/.copilot/copilot-instructions.md`. These two words are new after version 0.2.1. More: [Gemini CLI](agents/gemini-cli.md), [GitHub Copilot CLI](agents/copilot-cli.md).

### Every other program

Each agent program has a page with the lines to add and with what was tested: [agent programs](agents.md).

### Any other agent

For any other agent, print the skill with `deskhawk skill` and put the text where that agent reads its instructions, or write it to a folder with `deskhawk skill --dir PATH`. `deskhawk skill --install agents`, new after version 0.2.1, writes it to `~/.agents/skills/deskhawk/SKILL.md`, a folder that several agent programs read. `--install` never replaces a different file that is already there unless you add `--force`.

## Uninstall

1. If you used `--prefer`, take the line out: `deskhawk skill --install claude --no-prefer` (or with `codex`, `gemini` or `copilot`).
2. End the engine host: `deskhawk serve --shutdown`.
3. Delete the programs. With the install script on Windows that is the folder `%LOCALAPPDATA%\Programs\DeskHawk`; take it out of your user `PATH` too. On macOS and Linux it is `~/.local/bin/deskhawk` and `~/.local/bin/deskhawk-pilot`. With Scoop: `scoop uninstall deskhawk`. With cargo: `cargo uninstall deskhawk`.
4. Delete the skill folder: `~/.claude/skills/deskhawk` for Claude Code, `~/.agents/skills/deskhawk` for Codex and for `--install agents`, `~/.gemini/skills/deskhawk` for Gemini CLI, `~/.copilot/skills/deskhawk` for GitHub Copilot CLI.
5. Delete the records (audit log, a stop, an app limit). Where they are: [Privacy](privacy.md#what-it-keeps-on-your-pc).

Last updated: 2026-12-24
