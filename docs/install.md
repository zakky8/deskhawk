---
title: Install on Windows, macOS and Linux
description: Every way to install DeskHawk, with its command and whether it works today. Check the download, and connect Claude Code or another agent.
---

# Install

On Windows, use the install script unless you have a reason not to. The table lists every way and whether it works. The sections below say what is checked and what is not.

| Way | System | Command | State on 2026-12-24 |
|---|---|---|---|
| [Install script](#with-the-install-script) | Windows | `& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))` | Works today |
| [Install script](#with-the-install-script) | macOS, Linux | <code>curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh &#124; sh</code> | Works today |
| [Release archive](#windows-from-a-release) | Windows | `curl.exe -fLO https://github.com/zakky8/deskhawk/releases/download/v0.2.0/deskhawk-0.2.0-windows-x64.zip` | Works today |
| [Release archive](#macos-and-linux-from-a-release) | macOS, Apple silicon | `curl -fLO https://github.com/zakky8/deskhawk/releases/download/v0.2.0/deskhawk-0.2.0-macos-arm64.tar.gz` | Works today |
| [Release archive](#macos-and-linux-from-a-release) | macOS, Intel | `curl -fLO https://github.com/zakky8/deskhawk/releases/download/v0.2.0/deskhawk-0.2.0-macos-x64.tar.gz` | Works today |
| [Release archive](#macos-and-linux-from-a-release) | Linux | `curl -fLO https://github.com/zakky8/deskhawk/releases/download/v0.2.0/deskhawk-0.2.0-linux-x64.tar.gz` | Works today |
| [Scoop](#windows-with-scoop) | Windows | `scoop bucket add deskhawk https://github.com/zakky8/deskhawk`, then `scoop install deskhawk` | Works today |
| [cargo, from GitHub](#any-system-with-cargo) | Any | `cargo install --git https://github.com/zakky8/deskhawk --locked --tag v0.2.0 deskhawk` | Works today |
| [cargo, from a copy of the source](#any-system-from-source) | Any | `cargo install --path crates/cli --locked` | Works today |
| [cargo, from crates.io](#any-system-with-cargo) | Any | `cargo install deskhawk --locked` | Works after the owner publishes it |
| [winget](#windows-with-winget) | Windows | `winget install zakky8.DeskHawk` | Works after the owner publishes it |
| [MCP registry](#from-the-mcp-registry) | Apps that read the registry | No command: choose `io.github.zakky8/deskhawk` in the app | Works after the owner publishes it |

Version 0.2.0 is released, so no way here waits for a release.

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

From 0.1.5 on, every release archive has signed build provenance. `gh attestation verify <file> --repo zakky8/deskhawk`, with the GitHub CLI signed in, confirms that a workflow of this repository built the file; it was run on the four 0.1.5 archives, and it failed, as it should, for a copy with one byte added. GitHub listed an attestation for every archive of 0.1.5 and 0.1.6 (read 2026-12-23), and the same workflow makes those of 0.2.0. This is not code signing: Windows and macOS still show their warnings.

### After an upgrade

- Run `deskhawk serve --shutdown` once. An engine host of the old version that is still running does not know the new commands and answers them with `invalid`. On Windows the install script ends it by itself.
- Run `deskhawk skill --install claude --force` (or `codex`) to get the new skill file. `--force` replaces a skill file that you have edited.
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

## Windows, with winget

**Not yet.** DeskHawk is not in winget. When it is, this installs the same zip as above, with `deskhawk` and `deskhawk-pilot`:

```
winget install zakky8.DeskHawk
```

The files that describe the package are ready in [packaging/winget](https://github.com/zakky8/deskhawk/tree/main/packaging/winget). They were checked against Microsoft's schema, and nobody has installed DeskHawk with them yet.

## macOS and Linux, from a release

The [latest release](https://github.com/zakky8/deskhawk/releases/latest) has `deskhawk-<version>-macos-arm64.tar.gz`, `deskhawk-<version>-macos-x64.tar.gz` and `deskhawk-<version>-linux-x64.tar.gz`. Check the download against `SHA256SUMS.txt` with `shasum -a 256` or `sha256sum`, unpack it, and put the folder on your `PATH`.

These programs are built in CI. The same source has run against a real calculator app in CI on macOS and on a virtual X11 desktop (see [Status](status.md)), but no person has reported using them on their own desktop. They are not signed or notarised, so macOS blocks a downloaded copy until you allow it; building from source avoids that. The Linux programs are built on Ubuntu 22.04, and `deskhawk-pilot` needs the ALSA library (`libasound2`) at run time. On macOS, grant your terminal the Accessibility permission. See the [platforms page](platforms.md) before you try them.

## Any system, with cargo

You need Rust 1.95 or newer; [rustup](https://rustup.rs) installs it. On Windows you also need the MSVC build tools. On macOS you need Apple's command line tools (`xcode-select --install`). On Linux you need a C compiler, because Rust links with it. On Ubuntu and Debian:

```
sudo apt install gcc libc6-dev
```

Nothing else is needed to build `deskhawk` on Linux. To use it there, the desktop needs AT-SPI ([requirements](platforms.md#linux)).

```
cargo install --git https://github.com/zakky8/deskhawk --locked --tag v0.2.0 deskhawk
```

Without `--tag v0.2.0` you get the newest source.

On a bare Ubuntu 24.04 with only Rust and the two packages above, a build of 0.2.0 with cargo took 78 seconds on four processor cores, downloads included. The program is 5.6 MB.

From crates.io it is shorter, but **not yet:** DeskHawk is not published there.

```
cargo install deskhawk --locked
```

cargo installs `deskhawk` only. The voice pilot, `deskhawk-pilot`, is a program of its own; the release archives hold both.

## Any system, from source

```
git clone https://github.com/zakky8/deskhawk
cd deskhawk
cargo install --path crates/cli --locked
```

This needs the same as [with cargo](#any-system-with-cargo) and puts `deskhawk` into cargo's own folder, `~/.cargo/bin`. To build without installing, run `cargo build --release -p deskhawk`. The program is then `target/release/deskhawk`; put it on your `PATH`.

## From the MCP registry

**Not yet.** The [MCP registry](https://registry.modelcontextprotocol.io) is a list that apps can read to find MCP servers. It holds no programs. The entry for DeskHawk will be `io.github.zakky8/deskhawk` and will point to the package on crates.io, so you will need Rust for it. Until then, install DeskHawk in another way and [connect your app by hand](mcp.md).

## Connect an agent

### Claude Code

```
deskhawk skill --install claude
```

This writes `~/.claude/skills/deskhawk/SKILL.md`. Start a new Claude Code session and ask for something in a desktop app, for example "open Notepad and type hello". Claude Code loads the skill when a task needs the desktop and runs `deskhawk` commands in its shell. The skill pre-approves the nine commands that read and act, `deskhawk act` among them, so Claude Code does not ask you before each of those ([what that means](safety.md#what-deskhawk-does-not-protect-against)); `limit`, `apps`, `clipboard`, `resume`, `serve`, `skill`, `bench`, `mcp` and `pilot` still ask you.

An agent can still reach for its own desktop tool first unless the request names DeskHawk. One standing line fixes that: "For anything in a desktop app or window on this computer, use the deskhawk skill." Putting that line in your `CLAUDE.md` is the way to make DeskHawk the default: `deskhawk skill --install claude --prefer` adds it in a marked block, only when you run it, and `--no-prefer` takes it out ([details](commands.md#skill)). Test results are on the [status page](status.md#claude-code).

### Codex

```
deskhawk skill --install codex
```

This writes `~/.agents/skills/deskhawk/SKILL.md`. Not tested: Codex runs shell commands in a sandbox, and the sandbox may stop a command from reaching the engine host. If a command ends with exit code 3, run `deskhawk serve` in a normal terminal, leave it open, and try again.

### Any other agent

For any other agent, print the skill with `deskhawk skill` and put the text where that agent reads its instructions, or write it to a folder with `deskhawk skill --dir PATH`. `--install` never replaces a different file that is already there unless you add `--force`.

## Uninstall

1. If you used `--prefer`, take the line out: `deskhawk skill --install claude --no-prefer` (or `codex`).
2. End the engine host: `deskhawk serve --shutdown`.
3. Delete the programs. With the install script on Windows that is the folder `%LOCALAPPDATA%\Programs\DeskHawk`; take it out of your user `PATH` too. On macOS and Linux it is `~/.local/bin/deskhawk` and `~/.local/bin/deskhawk-pilot`. With Scoop: `scoop uninstall deskhawk`. With cargo: `cargo uninstall deskhawk`. With winget: `winget uninstall zakky8.DeskHawk`.
4. Delete the skill folder: `~/.claude/skills/deskhawk` for Claude Code, `~/.agents/skills/deskhawk` for Codex.
5. Delete the records (audit log, a stop, an app limit). Where they are: [Privacy](privacy.md#what-it-keeps-on-your-pc).

Last updated: 2026-12-24
