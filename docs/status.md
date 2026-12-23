# Status in detail

This page holds the full dated record of what has been tested, where, and what has not; the README has a one-line summary of each part.

## Windows 11 (x64)

Built and tested on one PC. Automatic tests cover the engine, the command line, the host and its pipe, and picture items. A small set of tests that send real mouse and keyboard input to a test window was also run. On 2026-12-18 a CI job on a GitHub-hosted Windows Server 2025 runner typed into Notepad, read the text back, and checked the app limit and its question box. On 2026-12-20 a second job did three whole tasks on the same kind of runner: it saved a file through Notepad's Save As dialog (checked by the file on disk), filled a form on a web page in Edge (checked by the page's own script showing `Total: 42`), and pressed the stop key from outside DeskHawk, after which every step was refused until the resume box got a Yes ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-windows.yml)). The loops behind `hover`, `drag`, `hold` and `click --with` that all systems share have automatic tests with a pretend mouse and keyboard. The Windows engine's own part of these steps, such as the refusal of a click at a point on a window's own close button, is covered mainly by tests that use the real mouse and keyboard. On 2026-12-23 these were run on Windows 11 (build 26300) on the repository's test windows: 11 engine tests and 13 input-level tests, all passed. Two input-level tests were left out: one needs a person to move the mouse, one starts a program through the shell. Reading a tooltip that is a window of its own after a `hover` is not asserted with real input.

## macOS

Built in CI on a macOS runner, where the unit tests and the engine host with the built-in fake desktop pass. On 2026-12-18 a CI job ran the backend against the system Calculator on a GitHub-hosted macOS runner: it listed the window, read its buttons, pressed 7 × 6 = through the buttons' own actions, read `42`, sent one real key press and read the window's colours, and it checked the app limit and its question box with TextEdit as the app outside the limit ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-macos.yml)). On 2026-12-20 the same job clicked a button with the real pointer, was refused with `paused` while another program kept posting key presses, stopped on the stop key and resumed only after a Yes in the resume box; under a limit, a picture of Calculator showed Calculator alone while a TextEdit window lay over it. No person has used it on their own Mac yet, and the permission steps, scrolling and `open` are untested. `hover`, `drag`, `hold` and `click --with` have only been tested with a pretend desktop. `see --colors` and picture items are not implemented.

## Linux

Built in CI on an Ubuntu runner, where the unit tests and the engine host with the built-in fake desktop pass. On 2026-12-18 a CI job ran the backend against a GTK calculator on a virtual X11 desktop (Xvfb, Ubuntu 22.04): it listed the window, read its buttons, pressed 7 × 6 = through the buttons' own actions, read `42`, sent one real key press and read the window's colours, and it checked the app limit and its question box with a second app open. A second job ran the same calculator in a headless Wayland session (weston): reading and the buttons' own actions worked, and real input and `look` answered `unsupported`, as designed ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-linux.yml)). On 2026-12-20 the X11 job clicked a button with the real pointer (the display went from `17` to `179`), stopped on the stop key and resumed only after a Yes in the resume box. No person has used it on their own Linux desktop yet, and a full desktop environment, scrolling, `open` and the pause on physical input are untested. `hover`, `drag`, `hold` and `click --with` have only been tested with a pretend desktop.

## Engine host transport

Per-user named pipe on Windows (tested). Unix domain socket on macOS and Linux (tested in CI with the fake desktop).

## Paste, the clipboard and installed programs

The step `paste`, the commands `deskhawk clipboard` and `deskhawk apps`, and `open` by a program's display name were built on 2026-12-23 for all three systems. Everything about them is tested with stand-ins only: a pretend clipboard, a stand-in for the question box, the fake desktop, and pretend desktops for the macOS and Linux backends. What the Windows engine itself does in a `paste` has no automatic test. Not run yet: a paste with real keys and a real clipboard, the real box of `deskhawk clipboard`, opening a program by its display name, and any of it on macOS or Linux. The list of `deskhawk apps` was read on one Windows 11 PC. What each system lacks is in [platforms.md](platforms.md).

## Voice pilot

Tested only against local stand-ins that speak the providers' message formats. Never connected to a live provider (Google Live, OpenAI Realtime). Needs your own API key.

## Claude Code

In the Claude desktop app, a fresh agent with the skill installed finished a Calculator task in four commands when the request named DeskHawk; with a plain request it chose Claude's built-in computer-use tool instead. Claude Code in a terminal, Codex and Cursor are untested.

Tested on 2026-12-18 in the Claude desktop app's Code tab, on Windows 11, with the skill installed:

- **When the request named DeskHawk** ("using the deskhawk skill, open Calculator, work out 127 times 46..."), a fresh agent loaded the skill, ran four `deskhawk` commands, read `Display is 5,842` and closed Calculator. The whole run took about 22 seconds.
- **When the request did not name it**, a fresh agent chose Claude's built-in computer-use tool instead, in 2 of 2 runs. So in the desktop app, say "use deskhawk" in your request.
- **With one standing line of instruction**, the plain request worked. The line was "For anything in a desktop app or window on this computer, use the deskhawk skill." and it was given to the agent in its prompt, as a `CLAUDE.md` would give it. A fresh agent then loaded the skill, finished the task with four `deskhawk` commands and added `--changes Calculator` itself, in 1 of 1 run. Putting that line in your `CLAUDE.md` is the way to make DeskHawk the default: `deskhawk skill --install claude --prefer` adds it in a marked block, only when you run it, and `--no-prefer` takes it out ([details](commands.md#skill)).

Claude Code in a terminal has not been tested. If you try it, please open a "Tested on my system" issue.

## Codex

`deskhawk skill --install codex` writes `~/.agents/skills/deskhawk/SKILL.md`. Not tested: Codex runs shell commands in a sandbox, and the sandbox may stop a command from reaching the engine host.

## Cursor and other agents

Untested. Any agent that can run a shell command and read its output can use DeskHawk; see [Install](install.md#any-other-agent).

## Releases

Each release has programs for Windows x64, macOS (arm64 and x64) and Linux x64, built in CI, with SHA-256 checksums. None is code-signed or notarised. The CI desktop runs build from source, so the macOS and Linux release archives themselves have not been run on a desktop.

## Measurements

| What the agent reads | Size |
|---|---|
| Skill description, loaded in every session | 275 characters |
| Skill file, loaded only when the skill is used | 6,499 bytes |
| `see` reply for the repository's test window, as text | 1,099 bytes |

A model pays roughly one token for four bytes of English text. These are byte counts; they were not counted with a model's tokenizer. The released program has no MCP server, so no tool list is loaded into a session that does not use it.

On one Windows 11 PC (AMD Ryzen 9 5980HX, release build, 30 runs, median, measured 2026-12-18 with `deskhawk bench`):

| Call | Time |
|---|---|
| `see`, focused window, 176 controls listed of 395 | 1.490 ms |
| `see`, test window, nothing changed | 0.209 ms |
| `act invoke`, whole call, including a 120 ms quiet window | 142.085 ms |
| A whole `deskhawk status`, process start to exit | 22.415 ms |

The first read of a window took 21 to 57 ms for two of the windows measured and 646 ms for a third. On a window read from its picture, a painted change reached the timeline in 125 to 134 ms in 3 runs. These are the tool's own times; the time a model takes to decide is not included. macOS and Linux have not been measured. Conditions and all numbers: [benchmarks.md](benchmarks.md).

## Safety checks

Each safety control and what has tested it. The full safety model and its table of checks are in [safety.md](safety.md).

- `Ctrl+Alt+Shift+X` or `deskhawk stop` stops every action. A stop is written to disk and survives a restart of the engine host. A stop made with the stop key reaches every engine host of your account. Only a Yes from the person at the PC, in the box `deskhawk resume` shows, lifts it. On 2026-12-20 CI jobs on hosted Windows, macOS and Linux (X11) machines pressed the key from outside DeskHawk: the engine stopped, a step was refused, No in the resume box kept the stop and Yes lifted it.
- Steps that send real input wait while you use the mouse or keyboard, and are refused after three seconds. Your input or a stop cuts typing and scrolling short, and the step reports how far it got.
- A mouse button or key that `drag`, `hold` or `click --with` holds goes up when the step ends, also after an error, a stop, your input, the time limit or a fault in the engine. Automatic tests check this with a pretend mouse and keyboard. On 2026-12-23 tests with real ones passed on Windows 11, among them a drag that ends early, a hold of a chord for its time and a click with a modifier; on macOS and Linux none has been run. A drag that ends early lets go where it began.
- `deskhawk limit` keeps agents inside the apps you name. On 2026-12-18 it was run on Windows 11 with Windows Calculator as the only allowed app: the window list showed Calculator and a count of the others, a click and a scroll at a point outside Calculator were refused, opening another app was refused, and a second engine host started with its own state folder obeyed the same limit. CI jobs on hosted Windows, macOS and Linux machines repeat the check with a second app open and answer the real question box: a key press sent through DeskHawk while the box was open was refused, No kept the limit and Yes removed it. On Windows, `look` and `see --colors` under a limit take their picture from a capture of the one allowed window alone; in the Windows CI job a window of another app lying over Notepad did not appear in it. On macOS 14 or later `look` does the same, and in the macOS CI job a TextEdit window lying over Calculator did not appear in it; on Linux `look` stays refused under a limit. A running engine host keeps its limit when the `limit` file is deleted or widened, writes it back and logs it. It is still not a lock: an agent with an unrestricted shell can stop the host and delete the file. See [safety.md](safety.md#the-app-limit).
- The engine host refuses to run as administrator (Windows) or as root (macOS, Linux) and exits with code 3. This refusal has not been tried with a real elevated process.
- `open` refuses network and device paths, most URL schemes and script files. On Windows the engine host works from the system folder, so `open` takes nothing from the folder that a command was run in.
- Every step is written to a local audit log.
- `paste` puts the old clipboard content back however it ends, and is refused when that content could not be put back whole. `deskhawk clipboard` prints the text on the clipboard only after a Yes from the person at the PC, for one reading. Both are tested with a pretend clipboard only. See [safety.md](safety.md#the-clipboard).
- Screen text is marked as untrusted data in every reply. That lowers the risk of text on screen steering an agent; it does not remove it.

Last updated: 2026-12-23
