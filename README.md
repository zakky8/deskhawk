# DeskHawk

DeskHawk gives an AI coding agent eyes and hands on a desktop. The agent runs shell commands: `deskhawk see` reads a window as short lines of text, `deskhawk act` clicks, types and presses keys, and `deskhawk wait` blocks until something on screen changes. A skill file teaches the agent these commands. One background engine host per desktop session keeps a live model of the screen, so every reply starts with what changed since the agent last looked. Any agent that can run a shell command can use it.

## Status

Read this before you install anything.

| Part | State |
|---|---|
| Windows 11 (x64) | Built and tested on one PC. Automatic tests cover the engine, the command line, the host and its pipe, and picture items. A small set of tests that send real mouse and keyboard input to a test window was also run. |
| macOS | Backend built into `deskhawk` and compile-checked for `aarch64-apple-darwin` and `x86_64-apple-darwin`. Never run on a Mac. `see --colors` and picture items are not implemented. |
| Linux | Backend built into `deskhawk` and compile-checked for `x86_64-unknown-linux-gnu`. Never run on a Linux desktop. |
| Engine host transport | Per-user named pipe on Windows (tested). Unix domain socket on macOS and Linux (compile-checked only, never run). |
| Voice pilot | Tested only against local stand-ins that speak the providers' message formats. Never connected to a live provider (Google Live, OpenAI Realtime). Needs your own API key. |
| Claude Code, Codex, Cursor | The command line was exercised by hand and by tests. Use inside these agents has not been verified end to end by a person. |
| Releases | None. No prebuilt binaries, no signed installer. Build from source. |

One `deskhawk` program holds the engine for the system it is built for: Windows, macOS or Linux. It is built for all three and tested on Windows only. See [docs/platforms.md](docs/platforms.md).

## Quick start (Windows)

You need Rust 1.95 or newer and the MSVC build tools.

Clone this repository, then build:

```
cargo build --release -p deskhawk
```

The program is `target/release/deskhawk`. Put it on your `PATH`, then read the focused window:

```
deskhawk see
```

```
screen data (untrusted):
changes since #412:
  #413 +0.21s window opened "Save As" (notepad)
window 0x2a0f1c "Save As" notepad [640,300 960x600] focused gen 7
  e31 edit "File name:" = "notes.txt" [820,742 520x24] focused set
  e32 button "Save" [1392,842 92x32] invoke
```

Each control has a ref such as `e32`. Act on it:

```
deskhawk act invoke e32
deskhawk act set e31 "report.txt" then key enter
```

The first command starts the engine host in the background; later commands reuse it. `Ctrl+Alt+Shift+X` stops every action at once.

### Give the skill to an agent

```
deskhawk skill                    # print the skill file
deskhawk skill --install claude   # write ~/.claude/skills/deskhawk/SKILL.md
deskhawk skill --install codex    # write ~/.agents/skills/deskhawk/SKILL.md
deskhawk skill --dir PATH         # write PATH/deskhawk/SKILL.md
```

`--install` never replaces a different file that is already there unless you add `--force`. For other agents, print the skill and put it where the agent reads instructions.

All commands, options, exit codes and environment variables: [docs/commands.md](docs/commands.md).

## How it works

The engine host runs once per desktop session and owns the engine. Each `deskhawk` command is a short-lived client that connects to the host over a channel only your account can open, makes one call, prints the reply and exits. The engine reads controls through the platform accessibility API, keeps them in memory, and re-reads a window only when the system reports a change in it. Every change goes into a numbered timeline, and each caller keeps its own position in it.

On Windows, a window whose accessibility tree is empty is read from its live picture: text recognition and colour reading run on the PC, and what they find becomes picture items with refs such as `p3`.

Every step of `act` reports an effect: `confirmed`, `no_change`, `unverified`, `refused`, `failed` or `skipped`, with the changes it caused.

The voice pilot is a separate program that connects a realtime voice model to the same engine.

Details: [docs/architecture.md](docs/architecture.md).

## Safety

- `Ctrl+Alt+Shift+X` or `deskhawk stop` stops every action. A stop is written to disk and survives a restart of the engine host. A stop made with the stop key reaches every engine host of your account. Only a Yes from the person at the PC, in the box `deskhawk resume` shows, lifts it.
- Steps that send real input are refused while you use the mouse or keyboard. Your input or a stop cuts typing and scrolling short, and the step reports how far it got.
- The engine host refuses to run as administrator (Windows) or as root (macOS, Linux) and exits with code 3. This refusal has not been tried with a real elevated process.
- `open` refuses network and device paths, most URL schemes and script files.
- Password fields are listed without their values.
- Every step is written to a local audit log.
- The engine and the `deskhawk` command open no network connection and send no telemetry. Only the voice pilot connects to the network, to the provider you configure.
- Screen text is marked as untrusted data in every reply. That lowers the risk of text on screen steering an agent; it does not remove it.

DeskHawk is not a sandbox. An agent that can also run shell commands can do whatever your account can. Read [docs/safety.md](docs/safety.md) and [SECURITY.md](SECURITY.md).

## Measured

On one Windows 11 PC (AMD Ryzen 9 5980HX, release build, 30 runs, median):

| Call | Time |
|---|---|
| `see`, focused window, 176 controls listed of 395 | 1.490 ms |
| `see`, test window, nothing changed | 0.209 ms |
| `act invoke`, whole call, including a 120 ms quiet window | 142.085 ms |
| A whole `deskhawk status`, process start to exit | 22.415 ms |

The first read of a window took 21 to 57 ms for two of the windows measured and 646 ms for a third. On a window read from its picture, a painted change reached the timeline in 125 to 134 ms in 3 runs. macOS and Linux have not been measured. Conditions and all numbers: [docs/benchmarks.md](docs/benchmarks.md).

## Help wanted

- **macOS and Linux.** Run the backends on a real desktop and report what works. The steps are in [crates/mac/TESTING.md](crates/mac/TESTING.md) and [crates/linux/TESTING.md](crates/linux/TESTING.md).
- **The voice pilot.** Try it with your own provider key. The steps are in [crates/pilot/TESTING.md](crates/pilot/TESTING.md).

How to build, test and send changes: [CONTRIBUTING.md](CONTRIBUTING.md). Platform details: [docs/platforms.md](docs/platforms.md). Changes: [CHANGELOG.md](CHANGELOG.md).

## Licence

MIT OR Apache-2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
