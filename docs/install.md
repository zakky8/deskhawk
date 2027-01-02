---
title: Install on Windows, macOS and Linux
description: Install DeskHawk with PowerShell, Scoop, cargo or a release archive, check the download, and connect Claude Code or another agent.
last_modified_at: 2027-01-02
---

# Install DeskHawk

There are six ways to install DeskHawk. On Windows, use the install script unless you have a reason not to. Each section says what is checked and what is not. DeskHawk is built and tested on Windows 11. Windows 10 has not been tested.

## With the install script

Windows: press the Windows key, type `powershell` and press Enter. That opens PowerShell, a terminal: a window for typed commands. Paste this line there and press Enter:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1)))
```

macOS and Linux, in the app called Terminal or your own terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh | sh
```

Each script downloads the latest release archive for your system, checks it against `SHA256SUMS.txt` and stops if they differ, then copies the programs to `%LOCALAPPDATA%\Programs\DeskHawk` (and adds that folder to your user `PATH`, the list of folders where Windows looks for commands) or to `~/.local/bin`. Neither needs administrator rights or root. On Windows, if DeskHawk is already in that folder, the script first ends the running engine host, the part of DeskHawk that stays in the background, so that the files can be replaced. It adds the folder at the end of your user `PATH`, unless it is there already, and leaves the rest of it as it is. The kind of the value, plain or expanding, never changes. The download goes into a temporary folder that is removed at the end.

The command downloads and runs a script because one pasted line then does the download, the check and the copying; to read the script before you run it, open [install.ps1](https://github.com/zakky8/deskhawk/blob/main/install.ps1) or [install.sh](https://github.com/zakky8/deskhawk/blob/main/install.sh).

CI runs both against the published release on GitHub-hosted Windows, Ubuntu and macOS runners, and then `deskhawk --fake demo`, on a pretend desktop, on each; the case of a wrong checksum is run for `install.sh` only ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/install.yml)). The notes on signing below, for [Windows](#windows-from-a-release) and for [macOS](#macos-and-linux-from-a-release), apply to these downloads too.

When it worked, the script prints `DeskHawk <version> is installed in <folder>`. Its last two lines name the first thing to try (`deskhawk demo` on Windows; on macOS and Linux `deskhawk --fake demo`, on a pretend desktop) and then `deskhawk skill --install claude`. The demo is in 0.2.0 and newer; when you install a 0.1 version, the last line begins with `Next: 'deskhawk status'` instead. If the checksum differs, it says that nothing was installed.

From 0.1.5 on, every release archive has signed build provenance, a record of where and how it was built. `gh attestation verify <file> --repo zakky8/deskhawk`, with the GitHub CLI signed in, confirms that a workflow of this repository built the file; it was run on the four 0.1.5 archives, where it also failed, as it should, for a copy with one byte added, and on the four 0.2.2 archives. GitHub lists an attestation for every archive of 0.1.5, 0.1.6, 0.2.0 and 0.2.1 (read 2026-12-25), and of 0.2.2 (read 2027-01-02). This is not code signing: Windows and macOS still show their warnings.

### Options of the install scripts

**Windows.** Put an option at the end of the line:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/zakky8/deskhawk/main/install.ps1))) -Version 0.2.2
```

| Option | What it does | Example |
|---|---|---|
| `-Version` | Installs the release you name, not the latest | `-Version 0.2.2` |
| `-Dir` | Installs into the folder you name. Give the full path. A name such as `%LOCALAPPDATA%` in it is replaced by the folder it stands for, and that folder goes on your `PATH` | `-Dir "$HOME\DeskHawk"` |
| `-NoPath` | Leaves your user `PATH` as it is | `-NoPath` |

Two environment variables do the same as the first two options. Set them in the same terminal before you paste the line. An option wins over its variable.

| Variable | Same as | Example |
|---|---|---|
| `DESKHAWK_VERSION` | `-Version` | `$env:DESKHAWK_VERSION = '0.2.2'` |
| `DESKHAWK_INSTALL_DIR` | `-Dir` | `$env:DESKHAWK_INSTALL_DIR = "$HOME\DeskHawk"` |

**macOS and Linux.** `install.sh` takes a version after `sh -s --` and reads the same two variables. A version given after `sh -s --` wins over the variable. The script never changes your `PATH`; it tells you when the folder is not on it. One example each:

```sh
curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh | sh -s -- 0.2.2
curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh | DESKHAWK_VERSION=0.2.2 sh
curl -fsSL https://raw.githubusercontent.com/zakky8/deskhawk/main/install.sh | DESKHAWK_INSTALL_DIR="$HOME/bin" sh
```

For a version that does not exist, both scripts stop with an error before any program is copied.

### Check that it works

Open a new terminal: one that was open before the install does not know the new `PATH`. On macOS and Linux, add `~/.local/bin` to your `PATH` first if the script said so, and turn on what the system asks for: permissions on [macOS](platforms.md#macos), the accessibility switch on [Linux](platforms.md#linux). Without them `deskhawk see` can fail, and on a Mac the first line of `deskhawk status` ends with what is missing. Then type:

| Command | What you should see |
|---|---|
| `deskhawk demo` | Windows only. Close Calculator first and leave mouse and keyboard alone. Calculator opens, `12*12=` is typed, and the 144 on its display is printed. It has run on one Windows 11 PC only ([status](status.md#demo)); to see it work anywhere else, use `deskhawk --fake demo`, on a pretend desktop |
| `deskhawk --fake demo` | Any system. The same sum on a pretend desktop: nothing shows on the screen and no key is real. The steps and the 144 are printed. Before a second run, end the pretend desktop with `deskhawk --fake serve --shutdown` |
| `deskhawk status` | A first line with the version and the system that ends in `ready`, or in `paused` when you have just typed; then a few lines on the engine and its folders |
| `deskhawk see` | The controls of the window in front, here the terminal itself, one on each line ([how to read them](commands.md#deskhawk-see)) |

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

The programs are not code-signed (they carry no signature that names their maker). Windows may warn you the first time you run one, and Smart App Control may block them: [check your download](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md#verify-a-download). The check does not lift a warning or a block.

The programs hold the Visual C++ runtime themselves. Those of 0.1.6 and older do not: if one of them says that `VCRUNTIME140.dll` is missing, install the current version.

## Windows, with Scoop

Scoop is an installer for Windows that you use from a terminal. If you have it:

```
scoop bucket add deskhawk https://github.com/zakky8/deskhawk
scoop install deskhawk
```

The Scoop manifest installs the same release archive and checks its SHA-256. CI installs the published release with Scoop on a GitHub-hosted Windows runner and runs the installed program ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/install.yml)).

## macOS and Linux, from a release

The [latest release](https://github.com/zakky8/deskhawk/releases/latest) has `deskhawk-<version>-macos-arm64.tar.gz`, `deskhawk-<version>-macos-x64.tar.gz` and `deskhawk-<version>-linux-x64.tar.gz`. Check the download against `SHA256SUMS.txt` with `shasum -a 256` or `sha256sum`, unpack it, and put the folder on your `PATH`.

These programs are built in CI. The same source has run against a real calculator app in CI on macOS and on a virtual X11 desktop (see [Status](status.md)), but no person has reported using them on their own desktop. They are not signed or notarised, so macOS can stop a downloaded copy until you allow it ([below](#when-macos-stops-the-program)); building from source avoids that. The Linux programs are built on Ubuntu 22.04, and `deskhawk-pilot` needs the ALSA library (`libasound2`) at run time. See the [platforms page](platforms.md) before you try them.

### Mac permission

DeskHawk cannot read a window without the Accessibility permission. You turn it on by hand in System Settings > Privacy & Security. Which program macOS lists there for a command that you run in a terminal has not been checked on a Mac: probably the terminal app, and perhaps `deskhawk` itself. If neither is in the list, Apple's page says how to add an app ([Apple](https://support.apple.com/guide/mac-help/allow-accessibility-apps-to-access-your-mac-mh43185/mac), read 2026-12-25). The other permissions are on the [platforms page](platforms.md#macos).

On macOS 27 the entry has another name. On 27.0 to 27.2 it is shown as Device Control and Data Access ([Microsoft's page for its own Mac program](https://learn.microsoft.com/en-us/purview/endpoint-dlp-macos-27-changes)). In 27.3 Apple split it into two entries, System & App Protection Override and Accessibility, and says that apps it already knows are not affected for now, without naming them ([Apple](https://developer.apple.com/news/?id=oqng0zjk)). Its page about 27.3 says that the access gets the name System & App Protection Override for apps without an entitlement to provide assistive technologies ([Apple](https://support.apple.com/en-us/148830); all read 2026-12-25). DeskHawk has no such entitlement, but nobody has checked on a Mac which entry it needs on 27.3.

On 27.3 and later:

1. Allow it under **Accessibility** first, run `deskhawk serve --shutdown`, open the terminal again and run `deskhawk status`.
2. If that is not enough, the safe choice is to stop there and say so in [issue 29](https://github.com/zakky8/deskhawk/issues/29).
3. To go on, use System & App Protection Override only if macOS lets you pick single apps (**Choose Apps**). Do it for the terminal only, pick only the app that you want to try, such as the calculator, and choose **Ask First** ([Apple's steps](https://support.apple.com/en-us/149699)). If you cannot pick only that app, turn off again what you turned on there.
4. Never click **Bypass System Protections**. Apple says that an app can then fully control your Mac and apps.

### When macOS stops the program

Check the download against `SHA256SUMS.txt` first, and go on only when it matches. Apple describes these steps for an app from an unknown developer ([steps](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac), [what the warning means](https://support.apple.com/en-us/102445), read 2026-12-25):

1. Try to open it once, so that macOS shows its warning.
2. Open System Settings > Privacy & Security and scroll down to Security.
3. Click **Open Anyway**. Apple says that the button is there for about an hour after you tried.
4. Confirm, with your login password when macOS asks for it.

Apple's two pages speak of apps and do not name commands that run in a terminal. Nobody has reported these steps with DeskHawk on a Mac. On a Mac that an administrator manages the choice can be missing. In CI, on a hosted macOS machine, the copy that `install.sh` had downloaded ran without them ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/install.yml)); whether that is so on your Mac is not known.

## Any system, with cargo

cargo is the build tool that comes with Rust. You need Rust 1.95 or newer. On Windows you also need the MSVC build tools.

```
cargo install --git https://github.com/zakky8/deskhawk --locked --tag v0.2.2 deskhawk
```

Without `--tag v0.2.2` you get the newest source.

## Any system, from source

```
git clone https://github.com/zakky8/deskhawk
cd deskhawk
cargo build --release -p deskhawk
```

The program is `target/release/deskhawk`. Put it on your `PATH`.

## Connect an agent

### Claude Code

In a terminal:

```
deskhawk skill --install claude
```

This writes `~/.claude/skills/deskhawk/SKILL.md`, a text file that teaches Claude the commands, and prints `wrote` and its path (`already up to date:` when the same file is there). `~` is your home folder, on Windows `%USERPROFILE%`. If you use the Claude desktop app, quit it completely and start it again, so that it finds the new `PATH`. Start a new Claude Code session, in the desktop app in the Code tab, and ask:

> Use deskhawk to open Calculator and work out 127 times 46.

Calculator should open, and the answer is 5,842. The maintainer reports that this worked with Claude in the Claude desktop app (Code tab); no log is published. In a terminal it is not tested with a model. [More on Claude Code on Windows](claude-code-windows.md).

Claude Code loads the skill when a task needs the desktop and runs `deskhawk` commands in its shell. The skill pre-approves the nine commands that read and act, `deskhawk act` among them, so Claude Code does not ask you before each of those ([what that means](safety.md#what-deskhawk-does-not-protect-against)); for the others, such as `limit`, `confirm`, `apps`, `clipboard`, `resume`, `demo`, `serve`, `skill`, `bench`, `mcp` and `pilot`, it still asks you.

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

The first writes `~/.gemini/skills/deskhawk/SKILL.md`, the second `~/.copilot/skills/deskhawk/SKILL.md`. With `--prefer` each also adds the one line to that program's own instructions file, `~/.gemini/GEMINI.md` or `~/.copilot/copilot-instructions.md`. These two words are new in 0.2.2. More: [Gemini CLI](agents/gemini-cli.md), [GitHub Copilot CLI](agents/copilot-cli.md).

### Every other program

Each agent program has a page with the lines to add and with what was tested: [agent programs](agents.md).

### Any other agent

For any other agent, print the skill with `deskhawk skill` and put the text where that agent reads its instructions, or write it to a folder with `deskhawk skill --dir PATH`. `deskhawk skill --install agents`, new in 0.2.2, writes it to `~/.agents/skills/deskhawk/SKILL.md`, a folder that several agent programs read. `--install` never replaces a different file that is already there unless you add `--force`.

## Uninstall

1. If you used `--prefer`, take the line out: `deskhawk skill --install claude --no-prefer --force` (or with `codex`, `gemini` or `copilot`). `--force` replaces the installed skill file, also one that you have edited.
2. End the engine host: `deskhawk serve --shutdown`.
3. Delete the programs. With the install script on Windows that is the folder `%LOCALAPPDATA%\Programs\DeskHawk`; take it out of your user `PATH` too. On macOS and Linux it is `~/.local/bin/deskhawk` and `~/.local/bin/deskhawk-pilot`. If you named another folder, they are there. With Scoop: `scoop uninstall deskhawk`. With cargo: `cargo uninstall deskhawk`.
4. Delete the skill folder: `~/.claude/skills/deskhawk` for Claude Code, `~/.agents/skills/deskhawk` for Codex and for `--install agents`, `~/.gemini/skills/deskhawk` for Gemini CLI, `~/.copilot/skills/deskhawk` for GitHub Copilot CLI.
5. Delete the records (audit log, a stop, an app limit). Where they are: [Privacy](privacy.md#what-it-keeps-on-your-pc).

Last updated: 2027-01-02
