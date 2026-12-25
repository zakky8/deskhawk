---
title: "Architecture: engine host and backends"
description: How DeskHawk is built in Rust. One contract crate, a backend per system, an engine host on a local pipe, and the command line, skill and pilot on top.
last_modified_at: 2026-12-25
---

# DeskHawk architecture

DeskHawk is a Rust workspace. One contract crate defines what a desktop can do; each platform backend implements it; the engine host, the command line and the voice pilot are written against the contract only.

This page describes version 0.2.1. What is newer is marked "after 0.2.1". The [changelog](https://github.com/zakky8/deskhawk/blob/main/CHANGELOG.md) lists what older versions lack.

## The parts

| Part | Folder | What it does |
|---|---|---|
| Contract | `crates/core` | The shared types (windows, elements, changes, steps, effects, colours) and the `Desktop` trait. No operating-system code |
| Shared model | `crates/scene` | What the three backends have in common: refs, the timeline, `find`, key names, and the loops of `drag` and `hold`, which let go of everything however they end. No operating-system code |
| Windows backend | `crates/win` | The `Desktop` on Windows: UI Automation, WinEvents, the timeline, actions, picture items and `look` |
| macOS backend | `crates/mac` | The `Desktop` on macOS: the accessibility API, Quartz window lists and events, ScreenCaptureKit. Parts of it have run in CI against one calculator app on a hosted macOS runner; no person has reported using it on their own desktop |
| Linux backend | `crates/linux` | The `Desktop` on Linux: AT-SPI over D-Bus, input and `look` on X11. Run in CI against one calculator app, and with more programs on virtual displays; no person has reported using it on their own desktop |
| Capture | `crates/capture` | Picture work on Windows: live window capture, confirmed changes, text recognition, colours, regions and numbered marks |
| Input and guard | `crates/input` | Real mouse and keyboard input, `open`, the clipboard, and the guard that holds back input while the person uses the PC. Windows only |
| Engine host, command line, skill | `crates/cli` | The `deskhawk` program: the engine host, the commands, the skill file and the bench. It links the backend of the system it is built for |
| Voice pilot | `crates/pilot` | The `deskhawk-pilot` program: a realtime voice model that receives the screen as event text and frames and acts through the engine host. All network code of the product is in this crate |
| Overlay | `crates/overlay` | What the person sees while the pilot works: the tool's own pointer, a status pill and an input bar. While an agent works: a badge, the pointer, outlines, key caps and a tray icon. Windows only |
| Test windows | `crates/fixture` | A window of standard controls and a painted window with no controls, used by tests and the bench |

The rules of the steps that place a window or use its menu bar are in `crates/core` too (`place.rs`, `menu.rs`, and `closing.rs` for the items that close a window): where a window may go, what `menu` may press, and what a result may claim. A backend only asks its system. `risk.rs` and `risk_words.rs` tell from a name whether a press sends, deletes, pays or publishes something; the engine host asks the person first when `deskhawk confirm` is on (new in 0.2.1). The parts of the Linux backend that these steps use have run on a virtual X11 display; see [platforms.md](platforms.md#linux).

The skill file is `skills/deskhawk/SKILL.md`. It is built into the program and printed or installed by `deskhawk skill`.

The cargo feature `engine`, on by default, builds the backend of the target system (Windows, macOS or Linux) into `deskhawk`. A build with `--no-default-features` has the fake desktop only. The program is built for all three systems. On Windows it was tested on one PC and in CI, on macOS in CI only, on Linux in CI and on virtual displays ([status.md](status.md)).

## The contract

`crates/core` holds the `Desktop` trait. Its methods are `status`, `windows`, `see`, `find`, `act`, `changes_since`, `wait`, `look` and `stop`, plus three optional ones that return `unsupported` on a backend that lacks them: `colors`, `look_marked` and `act_within`, which runs one step with real input and asks right before the input goes out, and all through a `drag` or a `hold`, whether it is still inside the app limit. `owner_of` and `front` are optional as well, and return nothing on a backend that lacks them. `end_input` makes a host that is ending wait, for a limited time, until no key or button is down. There is no `resume` on the trait: only the person at the PC can resume.

All rectangles and points in the contract are physical screen pixels. The macOS backend uses screen points instead, the unit its system APIs share, and on Wayland the Linux backend reports element positions relative to their window.

More optional methods carry the clipboard and the installed programs; a backend that lacks them answers `unsupported`. `programs` and `open_program` list the installed programs and open one of them. `clipboard_mark` and `clipboard_text` read the clipboard; only the question of `deskhawk clipboard` in the engine host calls these two, and no connection reaches them through the app limit. `act_within` runs one step and asks the app limit again right before it acts. `keeps_clipboard` tells the host to stay for as long as the person's old clipboard content is handed out from it (X11).

`displays`, which lists the monitors, is optional in the same way. `window_at_point` names the window that a click would go to; a backend that does not write its own gets one that looks into the window list. The steps that place a window or use its menu bar go through `act_within` as well: the app limit is asked by the window, right before the system or the program is asked to do anything.

The order of a `paste`, its waits and the way the old content comes back are written once, in `crates/scene` (`paste.rs` and `lend.rs`), which has the code that the three backends share. How a system keeps the content and puts it back is in `crates/input/src/lend.rs` for Windows, `crates/mac/src/board.rs` for macOS and `crates/linux/src/selection.rs` for X11.

## One command, end to end

1. The agent runs `deskhawk act invoke e32` in its shell.
2. The program parses the command line. A mistake ends it with exit code 2 before anything is sent.
3. It connects to the engine host. If no host is running, it starts one in the background and waits up to 5 seconds for it. With `DESKHAWK_NO_AUTOSTART=1` it does not start one. A host that cannot be reached ends the command with exit code 3. So does a host that was elevated through User Account Control (Windows) or would run as root (macOS, Linux): it refuses to start.
4. It sends one call with the caller's name (`--client`, default `cli`).
5. The host runs the call on the engine. For `act`, `invoke`, `set`, `toggle`, `select` and `expand` run the control's own accessibility action, and `click`, `hover`, `drag`, `type`, `key` and `hold` are real input. So is `paste`, which presses the paste keys with its text on the clipboard. `scroll` uses the control's own scrolling where it has one, otherwise the wheel. Before real input, and all through a `drag` or a `hold`, the guard checks that the person is not using the mouse or keyboard. Right before the input goes out the engine also checks that the window which gets it is still the one the step was meant for. The steps that place a window or open its menus, and a `scroll` that uses the control's own scrolling, wait for the person and for their turn in the same way. On Wayland such a `scroll` does not wait for the person, whose input cannot be seen there. On an X server without XInput 2.1 it cannot be seen either. There real input does not wait for the person, and neither does such a `scroll`. After the step the engine waits for the screen to settle and collects the changes the step caused.
6. The host writes one audit line per step, then replies with the changes since this caller's last call and the result of each step.
7. The program prints the reply as text, or as JSON with `--json`, and exits with code 0, or 1 when the operation reported an error. After 0.2.1 (not released yet) it is also 1 when the condition of `wait` was not met in time; in 0.2.1 and older it is 0 then.

The host exits after 600 seconds with no connection and no call (`--idle-exit-s`, `DESKHAWK_IDLE_EXIT_S`; `0` is never). On X11 it stays longer when it hands out what the person had copied before a `paste`. Refs, the timeline and each caller's position live in the host, so they outlive a single command.

## The engine host and its transport

There is one host per desktop session. Every client talks to the same engine, so the stop key stops every client of that host at once. The first command starts the host in the folder it was run in, which can be any. On Windows the host then moves to the system folder: when `open` names a program without its folder, the shell looks first where the host works. See [safety.md](safety.md#limits-on-what-an-agent-can-ask-for).

| System | Transport | How it is kept private |
|---|---|---|
| Windows | A named pipe whose name holds the user's SID and the desktop session number | It rejects remote clients, its access list names the current user only, and a client checks that the pipe it reached belongs to that user before it sends anything. Tested |
| macOS, Linux | A Unix domain socket in a folder only the current user can enter (see below for where it is) | The folder is checked before every use: a real directory, owned by this user, closed to everyone else. A lock file held by the host says whether one is running. Tested in CI with the fake desktop |

`DESKHAWK_PIPE` replaces the variable part of the name, to run a separate host for tests.

After 0.2.1 (not released yet), on macOS and Linux the socket's folder is `deskhawk-<user id>`, in the folder that the system keeps for the user alone when that one is private: `/run/user/<user id>` on Linux, the user's temporary folder as the system names it on macOS. Otherwise it is in `/tmp`. No variable moves it. A sandbox that hides `/run/user/<user id>`, so that it looks as if it were not there, still leads to `/tmp`; one that refuses a look at it gives an error. Up to 0.2.1 the folder followed `XDG_RUNTIME_DIR` and `TMPDIR`, and a program that started DeskHawk with other values for them made a second host. Where the two variables had the system's own values, the folder is the same as before.

On Linux the session in the socket's name is the one that `XDG_SESSION_ID` names, and a process without that variable has the name `main`. One thing was added after 0.2.1: when no host listens on `main` and exactly one session of the user has a host that answers, a process without the variable uses that host and does not start a second one. With hosts in several sessions it has `main` as before. A process that has the variable is unchanged, so it still does not find a host that listens on `main`.

After 0.2.1 `deskhawk stop` is the one command that looks further. After its own place it asks these other folders: the user's own folder also when that one is not private, the folder that `XDG_RUNTIME_DIR` or the temporary folder names for the command itself, and `/tmp`. It makes none of them, and checks each as above before it connects. In each it asks for the name it has itself; without `DESKHAWK_PIPE` and `XDG_SESSION_ID` that is `main`, or every session that has a socket there when no host is on `main`. When something at `main` does not take the connection within a second, it asks that one and every session. The stop goes on record before any of this. The command waits for the disk half a second at most before it asks the first host, and when the system has no thread for the writing, the stop is written last, after the hosts were asked. The command takes about 10 seconds at most: 5 for its own place, and 5 for all the others together. Only an answer that says that the engine is stopped counts.

The new folder and the rule about the session ran on 2026-12-24 on Ubuntu 24.04 with the fake desktop. The code of `main` at commit `176d424` also ran with real apps on GitHub's hosted machines: the workflow "macOS desktop" passed with the system Calculator on 2026-12-25 ([run](https://github.com/zakky8/deskhawk/actions/runs/51687443047)), and the workflow "Linux desktop" passed with a GTK app on X11 and with one on Wayland on 2026-12-24 ([run](https://github.com/zakky8/deskhawk/actions/runs/51687442915)). The socket was in a folder under the system's temporary folder for the user on macOS and under `/run/user/<user id>` on Linux, also on Wayland, where the run's script had set `XDG_RUNTIME_DIR` to a new folder ([script](https://github.com/zakky8/deskhawk/blob/main/.github/scripts/linux-wayland.sh)). Those runs did not call `deskhawk stop` (the stop tried there was the stop key), did not change `TMPDIR` on macOS and did not cover the rule about `XDG_SESSION_ID`. With the fake desktop, two temporary folders led to one host ([record](https://github.com/zakky8/deskhawk/blob/main/records/2026-12-24-agent-programs-linux.md)). That record is of a build at commit `46676e8`, which is not in the history of this code; [what has changed since](agents.md#the-programs) is on the page about agent programs. A stop of a host whose socket is in another folder has automatic tests with that desktop, and no run is on record. After 0.2.1 (not released yet) `deskhawk status` names the place in its last line, `engine host listens on:`.

A stop is written to the host's state folder, so it survives a restart of the host. A stop made with the stop key is also written to the default state folder, which every engine host of that user reads four times a second, so it reaches all of them. On Windows a host also reads the folder that 0.1.6 and older used, and writes no new record there (see [privacy.md](privacy.md#what-it-keeps-on-your-pc)). See [safety.md](safety.md) and [SECURITY.md](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md).

The engine program has no network code. It has an MCP server on standard input and output, `deskhawk mcp`, a proxy to the same engine host. It is the cargo feature `mcp`, which is on by default; `--no-default-features --features engine` builds the program without it.

## The timeline

The timeline is a numbered ring buffer of changes, 4,096 entries by default in the Windows backend. A change is a window that opened, closed, came to the front, moved, was renamed, minimised or restored; a control that appeared, left or changed its name, value, state, enabled flag or rectangle; focus that moved; or a note. When a window changes too much to list element by element, one `rebuilt` entry gives the counts.

On Windows, WinEvents mark tracked windows dirty; the engine re-reads a dirty window and adds the difference to the timeline. A window becomes tracked when `see` reads it. Each caller name has its own position in the timeline, so several agents on one PC do not consume each other's changes. `wait` blocks on the PC until a condition holds, for at most 45 seconds.

Values of password fields never enter the timeline.

## Refs

A ref names one element for as long as it exists.

- `eN`: a control read through the accessibility API. A ref stays with its control while the control exists; a step that uses the ref of a control that is gone reports `stale_ref`.
- `pN`: a picture item, read from the live picture of a window whose accessibility tree is empty. It has the role `text` or `image` and the state word `pixels`. Its ref stays the same while the item stays in place. It takes `click`, `hover`, `drag`, `scroll` and `type`, nothing else.

Refs come only from `see` and `find`.

## The window's own close button

The button that closes the whole window has the state word `closes_window`, so that it is not mistaken for a "Close" inside the window. `find` lists it after the other matches in the window, and `invoke`, `click` and `drag` on its ref are refused, as is a click or an end of a drag at a point or a picture item on it. On Windows a standard title bar is known by its accessibility elements; for a bar the app draws itself, as in Chrome or Electron, the window is asked what is under the buttons in its top corners (`WM_NCHITTEST`, at most 100 ms). On macOS it is the button with the subrole `AXCloseButton`. On Linux nothing marks it. Not recognised: a bar drawn in a child window or in a web page, a minimized window that draws its own bar, and, in a read, a window that does not answer in time. So on Windows `invoke`, `click` and `drag` on an unmarked button in a top corner ask the window once more, for at most 250 ms, and are refused when it says "close" or does not answer. On macOS such a window is not asked again. `invoke` on a button of the standard title bar is not asked about: that button is known by its id, and an app that draws over the bar leaves it a place where another button is now. A click or an end of a drag at a point or a picture item asks the window as well, wherever that is. When no answer comes it is refused only near a top corner, at most 96 pixels from both edges on a screen at the normal scale.

## Picture items

On Windows, a window whose accessibility tree says nothing worth using is followed through its live picture (`crates/win/src/surface.rs`, built on `crates/capture`). The capture session sends a frame when the picture changes. The frame is split into 32x32 tiles and each tile is hashed, so only parts that really changed are read again. Text is recognised with the recogniser built into Windows, in the person's profile languages; colours are read from the pixels. Nothing here sends a picture anywhere.

A watcher costs a capture session and a thread, so only two windows are watched at once, and a watcher nobody asked about for 120 seconds ends.

After a step in such a window the engine waits for 600 ms of quiet instead of 120 ms, because a change reaches the timeline only after the picture has stood still and its changed parts have been read.

## Effect verdicts

Every step of `act` returns one effect:

| Effect | Meaning |
|---|---|
| `confirmed` | The step ran and the scene changed |
| `no_change` | The step ran and nothing changed before the settle deadline |
| `unverified` | The step ran; the backend could not observe its effect |
| `refused` | The engine did not run it: stopped, paused, or not allowed |
| `failed` | The step was attempted and failed |
| `skipped` | An earlier step failed and the call stops at the first failure |

A `set` is judged by the value of its control, not by what else changed: it is `confirmed` when that value is now the wanted text (case and spaces may differ, and in a text of one line also a slash at the end, the format of a number and the digits a float adds to it; line breaks inside the text must be the same), `no_change` when it stayed, and `unverified` when it is something else or cannot be read, as in a password field. The detail names the value the control has. The value of a password field is not read, and is never quoted.

A window step is judged by where the system says the window is afterwards, and a `menu` step by what changed between two looks at the window, one right before the press and one after it (`crates/core/src/place.rs` and `menu.rs`). Another change of the scene does not make either of them `confirmed`.

Each result also names its route (`pattern`, `input`, `window`, `clipboard`, `shell`, `wait` or `none`), the error code when there is one, the changes the step caused and its duration.

## The pilot and the overlay

The pilot (`crates/pilot`) joins a realtime voice backend to a `Desktop`. It has two network backends, written from the providers' documentation and never connected to a live service, a scripted backend for tests, five tools for the model, and a planner that a stronger model can answer. It asks for consent per combination of providers and input (microphone or typing), and only of a person at a terminal. It never writes a key to a log or an error. See [pilot.md](pilot.md).

The overlay (`crates/overlay`) draws; it decides nothing. Each element on screen, such as the badge, the pointer or the outline, is drawn in a small click-through window of its own that is left out of screen capture where Windows allows it, so the engine's own frames do not show it (except with `DESKHAWK_PRESENCE=record`). The overlay reports whether that worked, and the host passes it on in `status`. The tray icon is part of the taskbar and is not left out. The pilot's input bar is the one part that takes focus. One thread owns these windows; the tray icon runs on a thread of its own. How everything looks is decided in `src/style.rs`.

## Presence

The engine host shows the person each step ([presence.md](presence.md)). The engine tells a `StepWatcher` (in the contract) before a step acts and when it ends. The host's watcher (`crates/cli/src/presence.rs`) turns this into words on the acting thread and hands them to a thread of its own, which calls the overlay. So a step waits for the drawing only when `DESKHAWK_PACE` asks for it, and for a bounded time.

A step with a watcher runs in three parts. First the engine looks ahead: what the step will do, where, and whether it would be refused right now. A step refused here only ends and never begins; so does one at a point that is on no screen. A place outside every screen is left out of what the watcher is told. This part asks apps for at most about 40 ms (`NOTICE_DEADLINE` in `crates/win/src/actions.rs`; the measured time is in [presence.md](presence.md#settings)). Then it calls `begins`, which may wait. Then the step runs as it does without a watcher, from finding its control to its last checks before the input; nothing the look ahead read lets a step act. A click on Windows can call `begins` a second time, when the app had reported its control at a wrong place and now reports another; the stop is asked before that call, and which window is in front, the place and what covers it are read again after it. A `menu` step calls it a second time too, once the item to press is found, with the place of the item; after that call the item is read again, and it is not pressed when it changed. Right before the first press of a click is handed to the system, after all checks of the step and of the input layer, the Windows engine calls `clicks` with the point. A click that one of those checks ends is not told; only the system itself can still turn the press down. That call must return at once. Three things carry over, and they can only make a step stricter or keep it in order: the turn to send input, how long the step has waited for the person (both waits together last three seconds at most), and which window was at the step's point or had the keyboard, so that a window that came during the wait is refused. Every batch goes to the engine one step at a time, with or without an app limit, so that a limit set meanwhile holds for the next step and for one that is held up. Steps that the app limit refuses never reach the engine; the limit tells the watcher of those itself. The caller's name comes from its `hello` and is set for the thread while its call runs. The watcher never passes on the text of a step: after a `type`, `set` or `paste` it shows the value that the step's own changes name for that control, and none when the control's name says it holds a secret (`crates/cli/src/names.rs`).

The host adds `presence`, and `presence_in_capture` while something is shown, to the answer to `status`, and asks the drawing for the second one each time, so a client such as the pilot knows whether a pointer is shown already.

## Where to read next

- [commands.md](commands.md): every command and option.
- [platforms.md](platforms.md): what each platform has, and how it was checked.
- [safety.md](safety.md): what limits an agent's reach.
- [presence.md](presence.md): what the person sees while an agent acts.
- [benchmarks.md](benchmarks.md): measured numbers.
