# Changelog

All notable changes to this project are recorded in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- The step `paste <text> [--into <ref>]` puts a text of up to 100,000 characters into a field over the clipboard, for long or non-Latin text. The old clipboard content comes back however the step ends, and the step is refused when that content could not be put back whole. It is `confirmed` only when the field's own text shows what was pasted. It has been tested with a pretend clipboard only. See "The clipboard" in `docs/safety.md`.
- `deskhawk clipboard` prints the text on the clipboard once, after a Yes from the person at the PC in a box that closes as a No after 30 seconds. Content marked as not for clipboard history or viewers is not read.
- `deskhawk apps [TEXT]` lists the installed programs by their display names, under an app limit only those inside it.
- `open` also takes such a display name. Two programs with one name are an error that lists both.
- `deskhawk displays` lists the monitors with number, rectangle and scale, and `look screen N` looks at one of them, with `--out` for a picture. The skill pre-approves `deskhawk displays`.
- Steps that place one window: `move <window> X,Y`, `resize <window> WxH`, `maximize`, `minimize` and `restore`. The result gives the state and the rectangle before and after. At least 120 x 24 points of the title bar stay on a monitor; otherwise the step is refused and names the nearest value that is allowed. `minimize` says when it hid the last window of a program.
- The step `menu <window> "File" "Save As..."` opens a path of the window's menu bar through the items' own actions and presses the last item, at most 5 levels deep. The last item is pressed within 5 seconds or not at all. A disabled item, an item that is known to close the window or a tab, an item whose shortcut cannot be told, and one of two equal names are refused, and the menus are closed again.
- The window steps and `menu` are refused like real input: while the person uses the mouse or keyboard or holds a mouse button down, after a stop, and outside the app limit. On Linux they need X11. On Windows and macOS they have not been run yet; see [docs/status.md](docs/status.md#monitors-windows-and-menus).
- After an upgrade, run `deskhawk serve --shutdown` once: an engine host of the version before that is still running answers the new commands with `invalid`. `install.ps1` ends it by itself.

### Changed

- `open` reports `not_found` when there is nothing of that name: on Windows in place of `os`, and on Linux, for a plain word or a full path, at once and without starting `xdg-open`.
- What a step has to say is cut at 300 characters instead of 200, on its line and in the JSON, so that an error can name two programs.
- The window steps and `menu` have 800 characters for it, so that `menu` can list what a menu holds.
- For programs that use the crates: `Step` has a new variant, `Paste`, and `Desktop` has new optional methods for the clipboard and the installed programs.
- For programs that use the crates: `Step` also has the new variants `Arrange` and `Menu`, `LookTarget` has `Display`, and `Desktop` has the optional methods `displays` and `window_at_point`. `Bounds` has a new method, `window`, for the window steps and `menu`; as long as a type of your own does not have it, it refuses them.

### Fixed

- Windows: the engine host works from the system folder. It used to stay in the folder of the command that started it, where `open` with a bare name such as `notepad` could find another file of that name. A file or folder of your own needs its full path in `open`.
- An app with capitals in its name, such as `My Notes`, can be put in an app limit on Linux. The limit was set, and then hid that app like all others.
- Linux (X11): under an app limit, a step with the mouse at a point could land in a program outside the limit when its window is in no list, such as a plain terminal over the allowed window. The X server now names the window at the point, and the step is refused. A ref under such a window is refused as well.
- macOS and Linux (X11): a step with the mouse is refused at a point that is on no monitor, and on a ref that has its middle there. The system puts the pointer at the nearest edge then, and what was there got the click, also when it was outside the app limit.
- Linux (X11): no button is pressed when the pointer did not get to its point. A program can hold it inside its own window, as a game does, and the click went to that program.
- Linux (X11): a step could bring another window with the same title to the front and type into it, even one of a program outside the app limit. A window is now told by its program, its place and its title. One that cannot be told for sure is used only while it is in front.
- Linux (X11): an app that stopped answering no longer counts as the one in front while another window is. Under an app limit, text meant for it could go to the other one. A window that it closed is no longer taken for the next one that it opened.
- Linux: an app that stops answering keeps its windows, and their numbers, in `windows` for as long as it takes. While another app was slow to answer they were gone after three seconds and came back with new numbers.
- Linux (X11): `look` at a window is refused when it cannot be told which of the window manager's windows it is and its app does not say where it is either. The picture used to show what lay in the corner of the screen.
- Linux (X11): `type`, `key` and `hold` without a ref are refused as well when one window that is in no list came to the front in place of another like it while they waited, as with two plain terminals.
- Linux (X11): in a program made with GTK 4, a step with the mouse on a ref reaches that control or is refused. It used to go to the corner of the window and could press another control. Only GTK 4.4 to 4.12 tell right places. With 4.14 and later, which the current desktops have, every click on a ref is refused; `invoke`, `set`, `toggle`, `select`, the keyboard and `click X,Y` work.
- Linux: `invoke` on the window line or on a text of a GTK 4 program no longer runs the first command it offers. For the window that was the one that closes it, and the step said `confirmed`. An action whose name the program does not tell is not run either.
- Linux: the items in an open menu of a GTK 3 program are read, items of a menu that reaches past the window's edge are no longer `offscreen`, a minimised Qt window keeps its title in `windows`, a checked item in a Qt menu has the state word `checked`, and the controls of a GTK 4 program are no longer all `disabled`.
- Linux (X11): the stop key also works while a menu is open.
- Linux (X11): a step with the mouse on a ref is refused while an open menu, a tooltip or another popup of the same program is at the place of that control. The click went to what was in the popup. Only a popup that is a window of its own is seen: one that the program draws inside its own window, as programs made with GTK 3 are known to do with popovers, still gets the click. An item of the open menu, or of the open list of a combo box, can still be clicked, except in a program made with GTK 4, where `invoke` does it.
- Linux (X11): a click, a turn of the wheel, a text or a key that is cut short part-way, by your input or a stop for example, is `failed` and says how much went out. It was `refused`, which means that nothing ran.
- macOS: `type --into` is refused while the app says that a panel, a dialog or an alert of its own has the keyboard. The text could go there.
- Windows and macOS: when you go on, or a stop comes, after a step has asked its window to come to the front and before the window is there, the step is `failed` and says so. It was `refused`, which means that nothing ran.
- A name that a program fills up with spaces, as some do in their menus, is found by the name alone, in `find` too.

## [0.1.6] - 2026-12-23

### Added

- The close button of a window's own title bar has the state word `closes_window` and comes after the other matches in that window in `find`. `invoke`, `click` and `drag` on it are refused, because it closes the whole window, and so are a click at a point on it and a drag that would start or end there. `key alt+f4` (on macOS `cmd+w`, or `cmd+shift+w` in an app with tabs) does that on purpose. Windows and macOS; on macOS a point is refused only when the window could be read. On Linux nothing marks that button.
- On Windows that also covers `click`, `drag` and `type --into` on a picture item that lies on such a button. A button in a top corner, and a point or a picture item near one, is refused too when the window is too busy to say whether that is its close button. `invoke` on a button of a standard title bar, which is known by its id, is not asked about.
- `--changes none` lists no changes and only counts them, the same as `--changes off`.
- `hover <ref | X,Y>` rests the pointer on a control or a point and lists what that brought up, on Windows also a tooltip or menu that is a window of its own.
- `drag <ref | X,Y> to <ref | X,Y> [via X,Y]... [--right]` presses, moves in small steps and lets go. Under an app limit its whole way is checked, before it starts and before every move. One that ends early lets go where it began. On Windows it is refused when it starts or ends on a window of a program that runs as administrator, because the button would not come up there. On Windows, picture items (what the engine reads from the picture of a window that has no controls) take `hover` and `drag` too.
- `hold <chord> <ms>` keeps a key or chord down for 10 to 10,000 ms, and `click ... --with ctrl+shift` holds modifiers during a click. A modifier the person holds down already is left alone.
- What these steps press comes up again however they end: an error, a stop, the person's input, the time limit and a fault included. See "Keys and buttons that are held down" in `docs/safety.md`.
- The new steps are refused when another window came to the front, to their point or over their control while they waited, as described for the other steps under "Fixed". On Wayland, where a program cannot send input, they are refused as `unsupported`.

### Changed

- `click <ref>` is always a real mouse click. A left click used to run the control's own action when it had one, and that moves the keyboard focus on a web page where a click may not. So a click on a ref now moves the pointer and needs the control uncovered, and it is refused with `paused` while the person uses the mouse or keyboard. `invoke` and `select` run the control's own action as before. On macOS a right click no longer uses the app's "show menu" action. On Wayland, where the mouse cannot be used, one left click still runs the control's own action. The hint with `paused` now also names `invoke` and `set`.
- Real input goes out for one step at a time. When the calls of two agents overlap, a step waits up to three seconds for the other one and is then refused. Before, their input could mix.
- Under an app limit a step with real input is checked again right before the input goes out. It can wait for the person and for its turn first, and windows move in that time.
- `click` and a turn of the wheel are refused while the person holds a mouse button down, also when they keep the mouse still.
- For programs that use the crates: `Step` has three new variants and `Step::Click` a new field, `with`. `Desktop` has new optional methods; a backend of your own must implement `act_within`, or steps with real input are refused as `unsupported` under an app limit. An engine host of an older version ignores `with` and clicks without the modifiers, so start the host again after an update.

### Fixed

- A step that names no ref (`key`, `type`, and `click` or `scroll` at a point) is refused when another window came to the front, or to that point, while it waited for the person or for its turn. It used to act on whatever was there after the wait, also on a window the person had just changed to.
- `type --into` is refused when another window came to the front while the engine read the field's window, which can take 1.5 seconds. The other window used to get the whole text, and the reply showed no error.
- A click or a turn of the wheel on a ref is refused when another window, also a dialog of the same app, came over the control after the step took aim.
- `set` is `confirmed` only when the field then holds the wanted text. It used to be `confirmed` when anything else in the window changed. A field may tidy the text and still be `confirmed`: case and spaces, and in a text of one line a slash at the end, the format of a number, or the digits a float adds to it (`0.3` read back as `0.30000001192092896`). Line breaks inside the text must be kept, and a number that lost digits is not the same. A value of 4,096 characters or more is compared only as far as it is read. When it is not `confirmed`, the reply names the value the field has when it can be read (never that of a password field), with a hint for a combo box.
- `key` in a password field, and a click or a turn of the wheel where no window is, are `unverified`. They used to be `no_change`, although the engine cannot see that there.
- Under an app limit, a window that was inside the limit and has closed is reported as gone, and its refs as `stale_ref`, instead of `out_of_scope`. Windows of other apps answer as before.
- `wait element`, `wait text` and the same `wait-for` steps, with no `--window`, also look at the windows that own the focused one. They used to time out when the focus was in a dialog or a bubble and the control was in the main window. Windows only. There, `--gone` means gone from every one of these windows; name one with `--window` to wait on it alone.
- When such a wait on the focused window runs out of time, the reply says, on every system, that it looked there and how to look further. A `wait-for` step that runs out of time no longer says that the app did not answer.

### Tested

- Windows, with a real mouse and keyboard: on 2026-12-23, on Windows 11 (build 26300) on a desktop nobody was using, against the repository's test windows. Of the engine tests (the `real_` tests of `crates/win/tests/fixture.rs`) 11 were run and 11 passed, among them a click with a modifier and the refusal on the window's own close button, a hover over two buttons, a drag in a list and by the title bar, and a hold of a key. Of the input-level tests (`crates/input/tests/fixture_input.rs`) 13 were run and 13 passed, among them a hover, a drag of the window by its title bar, a drag that ends early and lets go where it began, a hold of a chord for its time, and a click with a modifier. None was skipped. Two more tests of that file were left out: one needs a person to move the mouse, one starts a program through the shell.
- The real hover test accepts `no_change` as well as `confirmed` and only prints what came up. So it is not asserted with real input that a tooltip that is a window of its own is read after a `hover`.
- Windows, on a real Chrome window, before the new steps were added: `invoke` on Restore and on Maximise went through, and `invoke` on the window's own Close was refused and left the window open. With a bubble of Chrome holding the focus, `wait element` for the address bar was met in about 0.1 s; 0.1.5 ran out of time.
- The desktop jobs in CI pass on this code: on Windows a file name set in Notepad's Save As dialog and a field set in a web form in Edge, both `confirmed`, on macOS Calculator, on Linux a GTK app on X11 and on Wayland. None of them uses `hover`, `drag`, `hold` or `click --with`, presses a window's close button, clicks a ref or waits for a control from a dialog.
- On macOS and Linux the new steps ran only in automatic tests with a pretend mouse and keyboard.
- The refusal for a busy window, the refusal when another window came over a control and the differences `set` allows for were checked in automatic tests only. A click on a ref was run with the real mouse on the test windows only, not on a real app.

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

[0.1.6]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.6
[0.1.5]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.5
[0.1.4]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.4
[0.1.3]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.3
[0.1.2]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.2
[0.1.1]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.1
[0.1.0]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.0
