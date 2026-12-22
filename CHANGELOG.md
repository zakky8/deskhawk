# Changelog

All notable changes to this project are recorded in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- The close button of a window's own title bar has the state word `closes_window` and comes after the other matches in `find`. `invoke`, `click` and `drag` on it are refused, because it closes the whole window; `key alt+f4` (on macOS `cmd+w`, or `cmd+shift+w` in an app with tabs) does that on purpose. Windows and macOS; on Linux nothing marks that button.
- `--changes none` lists no changes and only counts them, the same as `--changes off`.
- `hover <ref | X,Y>` rests the pointer on a control or a point and lists what that brought up, on Windows also a tooltip or menu that is a window of its own.
- `drag <ref | X,Y> to <ref | X,Y> [via X,Y]... [--right]` presses, moves in small steps and lets go. Under an app limit its whole way is checked, before it starts and before every move. One that ends early lets go where it began. On Windows it is refused when it starts or ends on a window of a program that runs as administrator, because the button would not come up there.
- `hold <chord> <ms>` keeps a key or chord down for 10 to 10,000 ms, and `click ... --with ctrl+shift` holds modifiers during a click. A modifier the person holds down already is left alone.
- What these steps press comes up again however they end: an error, a stop, the person's input, the time limit and a fault included. See "Keys and buttons that are held down" in `docs/safety.md`.
- On Wayland, where a program cannot send input, the new steps are refused as `unsupported`. The loops all systems share and the macOS and Linux backends have automatic tests with a pretend mouse and keyboard. The Windows engine's own part is covered mainly by tests with the real ones, and those have not been run yet.

### Changed

- `click <ref>` is always a real mouse click. A left click used to run the control's own action when it had one, and that moves the keyboard focus on a web page where a click may not. So a click on a ref now moves the pointer and needs the control uncovered, and it is refused with `paused` while the person uses the mouse or keyboard. `invoke` and `select` run the control's own action as before. On macOS a right click no longer uses the app's "show menu" action. On Wayland, where the mouse cannot be used, one left click still runs the control's own action.
- A click at a point on a window's own close button is refused like one on its ref. Windows and macOS; on macOS only when the window could be read.
- Real input goes out for one step at a time. When the calls of two agents overlap, a step waits up to three seconds for the other one and is then refused. Before, their input could mix.
- Under an app limit a step with real input is checked again right before the input goes out. It can wait for the person and for its turn first, and windows move in that time.
- `click` and a turn of the wheel are refused while the person holds a mouse button down, also when they keep the mouse still.
- For programs that use the crates: `Step` has three new variants and `Step::Click` a new field, `with`. An engine host of an older version ignores `with` and clicks without the modifiers, so start the host again after an update.

### Fixed

- A step that names no ref (`key`, `type`, and `click` or `scroll` at a point) is refused when another window came to the front, or to that point, while it waited for the person or for its turn. It used to act on whatever was there after the wait, also on a window the person had just changed to. The new steps are refused in the same way.
- `type --into` is refused when another window came to the front while the engine read the field's window, which can take 1.5 seconds. The other window used to get the whole text, and the reply showed no error.
- `set` is `confirmed` only when the field then holds the wanted text. It used to be `confirmed` when anything else in the window changed. Otherwise the reply names the value the field has, with a hint for a combo box.
- `set` is not `confirmed` when a field of one line put the lines of the text together. A number that reads back with the digits a float adds to it (`0.3` as `0.30000001192092896`) is; one that lost digits is not.
- The reply to `set` never quotes the value of a password field, also when it could be read back.
- Windows: `invoke` and `click` on a button in a top corner are refused when the window is too busy to say whether that is its close button. It used to go through and could close the window. `invoke` on a button of a standard title bar, which is known by its id, is not asked about. A `drag` from or to such a button is refused in the same way, and so is a click or an end of a drag at a point or a picture item near a top corner.
- A click or a turn of the wheel on a ref is refused when another window, also a dialog of the same app, came over the control after the step took aim. The same holds for `hover` and for both ends of a `drag`.
- macOS: the refusal on a window's close button also names `cmd+shift+w`, because `cmd+w` closes only a tab in an app with tabs.
- Windows: `click` and `type --into` on a picture item that lies on a window's own close button are refused like a click at that point.
- `key` in a password field, and a click or a turn of the wheel where no window is, are `unverified`. They used to be `no_change`, although the engine cannot see that there.
- Under an app limit, a window that was inside the limit and has closed is reported as gone, and its refs as `stale_ref`, instead of `out_of_scope`. Windows of other apps answer as before.
- `wait element`, `wait text` and the same `wait-for` steps, with no `--window`, also look at the windows that own the focused one. They used to time out when the focus was in a dialog or a bubble and the control was in the main window. Windows only.
- When such a wait on the focused window runs out of time, the reply says that it looked there and how to look further. A `wait-for` step that runs out of time no longer says that the app did not answer.

## [0.1.5] - 2026-12-20

### Added

- `deskhawk skill --install claude|codex --prefer` also adds one marked line to the agent's own instructions file (`~/.claude/CLAUDE.md` or `~/.codex/AGENTS.md`) telling it to use the deskhawk skill for desktop apps. It runs only when you ask for it, and `--no-prefer` takes the line out again. A linked file is edited through its link, `CODEX_HOME` is honoured, and Codex's `AGENTS.override.md` is pointed out when it would hide the line.
- `install.ps1` and `install.sh` install a release after checking its SHA-256, without administrator rights or root.
- macOS: under an app limit, `look` takes its picture from a capture of the one allowed window alone, as on Windows. It needs macOS 14 or later.
- Release archives get signed build provenance, which `gh attestation verify` checks.

### Tested

- Windows, in CI: a file saved through Notepad's Save As dialog, a form on a web page in Edge filled in and submitted, and the stop key followed by the resume box (No kept the stop, Yes lifted it).
- macOS, in CI: a click with the real pointer, the pause while another program posted key presses, the stop key and the resume box, and a picture of Calculator alone under a limit with a TextEdit window over it.
- Linux (X11), in CI: a click with the real pointer, the stop key and the resume box.
- Both install scripts on hosted Windows, Ubuntu and macOS runners, including a download with a wrong checksum.

## [0.1.4] - 2026-12-19

### Changed

- Under an app limit on Windows, `look` (also with marks) and `see --colors` work again for a window inside the limit, an element of one, or a region wholly inside one. The picture comes from a capture of that one window alone, so no other window is in it. The screen and other regions stay refused, and so does every picture on macOS and Linux.
- A running engine host no longer widens its limit when the `limit` file is deleted or edited to allow more: it keeps the limit it holds, writes it back to the file and logs a `restored` line. Only a Yes in the question box widens it.

### Fixed

- `deskhawk-pilot --version` (and `-V`) prints `deskhawk-pilot <version>` instead of "unknown argument".
- Two tests of the pause on physical input no longer fail on a slow machine.

### Tested

- CI desktop jobs on hosted Windows, macOS and Linux machines now set an app limit with a second app open and answer the real question box: No keeps the limit, Yes removes it, and a key press sent while the box is open is refused.
- A Windows desktop job types into Notepad, and checks that a picture taken under a limit does not show a window of another app lying over it.
- A Linux job runs the backend in a headless Wayland session: reading and the controls' own actions work; real input and `look` answer `unsupported`.

## [0.1.3] - 2026-12-18

### Added

- `deskhawk limit`: an app limit that the engine host enforces for every client. While it is set, windows of other apps are left out of every list and change list, and reading or acting on them is refused with the new error code `out_of_scope`. A narrower limit is set at once; a wider one, or `--off`, only after the person at the PC answers Yes in a box. The limit is kept next to the stop record and outlasts the engine host.
- CI runs the Linux backend against a GTK calculator on a virtual X11 desktop and the macOS backend against the system Calculator, and installs the published release with Scoop on a Windows runner.
- CI re-runs jobs that were cancelled before their first step because no hosted runner was free.

## [0.1.2] - 2026-12-18

### Added

- `--changes all | off | SEL` on every command that lists changes: list only the changes of one window and its app, or none, and count the rest on one line (`changes_hidden` in the JSON).

### Changed

- The skill text says that the changes at the top of a reply cover every window, not only the one a command names.

## [0.1.1] - 2026-12-18

### Added

- Release archives for macOS (arm64 and x64) and Linux x64, built in CI next to the Windows one. They have never been run on a real desktop.
- A Scoop manifest for Windows and a `cargo install` line for every system.
- A recording in the README of a real run on Windows Calculator.

### Changed

- CI now builds and tests on macOS and Linux as well as Windows.
- In text output, four or more changes in one list that only move or resize controls print as one line, such as `#4..#60 57 controls moved or resized`; the JSON output still lists every change.

### Fixed

- Two tests spelled the Windows name of the data folder and failed on Linux.

## [0.1.0] - 2026-12-18

### Added

- `deskhawk` command line: `see`, `windows`, `find`, `look`, `act`, `wait`, `status`, `stop`, `resume`, `serve`, `skill`, `bench` and `pilot`, with text or JSON output and fixed exit codes.
- Engine host: one per desktop session, started by the first command, reached over a per-user named pipe on Windows and a Unix domain socket on macOS and Linux. It refuses to run as administrator or root.
- Timeline of screen changes, with a separate position for each caller name, so every reply starts with what changed since that caller last looked.
- `act` with up to 32 steps per call and an effect for each step: `confirmed`, `no_change`, `unverified`, `refused`, `failed` or `skipped`.
- Windows backend over UI Automation and WinEvents, tested on one Windows 11 PC.
- Picture items on Windows: a window with no controls is read from its live picture, with text recognition and colour reading on the PC. Refs `pN`, state word `pixels`; items can be clicked, scrolled and typed into.
- `see --colors`: each element line's fill and text colour.
- `look --out FILE.png`: saves a PNG, and replaces an existing file only with `--force`.
- Safety controls: the stop key `Ctrl+Alt+Shift+X`, a stop that is written to disk and reaches every engine host of the user, resume only through a Yes/No box for the person at the PC, refusal of real input while the person uses the mouse or keyboard, at most 10,000 characters per `type` step, an `open` step that refuses network paths, most URL schemes and scripts, password values never read, and a local audit log.
- Skill file for agents, printed or installed with `deskhawk skill`.
- macOS backend, built into `deskhawk`, compile-checked only, never run on a Mac.
- Linux backend, built into `deskhawk`, compile-checked only, never run on a Linux desktop.
- Voice pilot (`deskhawk-pilot`) with two realtime provider backends, tested only against local stand-ins and never connected to a live provider. It asks for consent at a terminal before anything is sent.
- Overlay for the pilot on Windows: the tool's own pointer, a status pill and an input bar.
- `deskhawk bench` and the measurements in `docs/benchmarks.md`.

[0.1.5]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.5
[0.1.4]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.4
[0.1.3]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.3
[0.1.2]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.2
[0.1.1]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.1
[0.1.0]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.0
