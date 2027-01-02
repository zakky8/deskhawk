---
title: "Status: what has been tested and what has not"
description: The dated record of what was tested on Windows, macOS and Linux, on which machines, and what remains unverified.
last_modified_at: 2027-01-02
---

# What has been tested in DeskHawk, and what has not

This page holds the full dated record of what has been tested, where, and what has not. The README has a short table of the main parts only and leaves several parts out.

## Windows 11 (x64)

Built and tested on one PC. Automatic tests cover the engine, the command line, the host and its pipe, and picture items. A small set of tests that send real mouse and keyboard input to a test window was also run. On 2026-12-18 a CI job on a GitHub-hosted Windows Server 2025 runner typed into Notepad, read the text back, and checked the app limit and its question box. On 2026-12-20 a second job did three whole tasks on the same kind of runner: it saved a file through Notepad's Save As dialog (checked by the file on disk), filled a form on a web page in Edge (checked by the page's own script showing `Total: 42`), and pressed the stop key from outside DeskHawk, after which every step was refused until the resume box got a Yes ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-windows.yml)). On 2026-12-25, on a GitHub-hosted machine, with the change of 0.2.2 that refuses [key chords the system answers](safety.md#the-app-limit) under an app limit, and before it was merged: Windows+R, Windows+E and Alt+Tab were refused and no window of another program appeared; before that, with no limit, Windows+R did open the Run box ([run](https://github.com/zakky8/deskhawk/actions/runs/51702946886)). The loops behind `hover`, `drag`, `hold` and `click --with` that all systems share have automatic tests with a pretend mouse and keyboard. The Windows engine's own part of these steps, such as the refusal of a click at a point on a window's own close button, is covered mainly by tests that use the real mouse and keyboard. On 2026-12-23 these were run on Windows 11 (build 26300) on the repository's test windows: 11 engine tests and 13 input-level tests, all passed. Two input-level tests were left out: one needs a person to move the mouse, one starts a program through the shell. Reading a tooltip that is a window of its own after a `hover` is not asserted with real input.

## Windows 10

Not tested.

## macOS

Built in CI on a macOS runner, where the unit tests and the engine host with the built-in fake desktop pass. On 2026-12-18 a CI job ran the backend against the system Calculator on a GitHub-hosted macOS runner: it listed the window, read its buttons, pressed 7 × 6 = through the buttons' own actions, read `42`, sent one real key press and read the window's colours, and it checked the app limit and its question box with TextEdit as the app outside the limit ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-macos.yml)). On 2026-12-20 the same job clicked a button with the real pointer, was refused with `paused` while another program kept posting key presses, stopped on the stop key and resumed only after a Yes in the resume box; under a limit, a picture of Calculator showed Calculator alone while a TextEdit window lay over it. On 2026-12-25, on a GitHub-hosted machine, with the change of 0.2.2 that refuses [key chords the system answers](safety.md#the-app-limit) under an app limit, and before it was merged: Command+Space, Command+Tab and Control+Up were refused and the same app stayed in front ([run](https://github.com/zakky8/deskhawk/actions/runs/51702947177)); for Command+Space and Control+Up only the refusal is shown. No person has reported using it on their own Mac, and the permission steps, scrolling and `open` are untested. `hover`, `drag`, `hold` and `click --with` have only been tested with a pretend desktop. `see --colors` and picture items are not implemented.

## Linux

Built in CI on an Ubuntu runner, where the unit tests and the engine host with the built-in fake desktop pass. On 2026-12-18 a CI job ran the backend against a GTK calculator on a virtual X11 desktop (Xvfb, Ubuntu 22.04): it listed the window, read its buttons, pressed 7 × 6 = through the buttons' own actions, read `42`, sent one real key press and read the window's colours, and it checked the app limit and its question box with a second app open. A second job ran the same calculator in a headless Wayland session (weston): reading and the buttons' own actions worked, and real input and `look` answered `unsupported`, as designed ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-linux.yml)). On 2026-12-20 the X11 job clicked a button with the real pointer (the display went from `17` to `179`), stopped on the stop key and resumed only after a Yes in the resume box. On 2026-12-25, on a GitHub-hosted machine, with the change of 0.2.2 that refuses [key chords the system answers](safety.md#the-app-limit) under an app limit, and before it was merged: on X11 with openbox, Super+E, Alt+Tab and Ctrl+Alt+T were refused and no new window appeared ([run](https://github.com/zakky8/deskhawk/actions/runs/51702946909)); the Wayland job has no such step, because keys are not supported there. No person has reported using it on their own Linux desktop, and a full desktop environment and `open` are untested. A turn of the wheel and the pause on physical input were tried by hand on 2026-12-23, see [Monitors, windows and menus](#monitors-windows-and-menus). `hover`, `drag`, `hold` and `click --with` have only been tested with a pretend desktop.

## The stop command and the audit log on hosted desktops

The scripts of the three desktop workflows ([Windows](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-windows.yml), [macOS](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-macos.yml), [Linux](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-linux.yml)) use the real engine on GitHub's hosted machines. The cases are written for what 0.2.2 does:

- `deskhawk stop` with a running engine host: the exit code, the time, the reason in `deskhawk status`, and a step that must be refused. Then the script answers Yes in the box of `deskhawk resume`, and a step must run again. After each `resume`, on Windows, macOS and X11, `deskhawk status` must list the stop key.
- The stop key after a `resume` (Windows, macOS and X11): the script presses it once, from outside DeskHawk. The host that `resume` started must stop and refuse a step.
- The same with no engine host running. The host that starts next must come up stopped.
- `deskhawk stop` against a host that the script has frozen: the command must end in time with exit code 3 and say that the stop is on record, and the record must be there while the host is still frozen. The host runs again after that and must obey it.
- `deskhawk stop` while a `type` step sends a long text into the test app (Windows, macOS and X11): the step must end early and say how much went out, the app must not hold more than that, and the next `type` step must be refused.
- A stop key that is held while an engine host starts: on Windows the script itself holds it, on X11 another engine host does. `deskhawk status` must first say that the stop key is not active. When the key is let go, the same host must list it within 10 seconds, and one press must stop that host.
- A second engine host that is stopped and has no stop key (Windows and X11): when the first host ends, the second must not take the key, and the next host that runs must have it.
- After 0.2.2 (not released yet), on Windows and X11: an engine host that has the stop key is stopped with `deskhawk stop`, while another one, with another pipe name and another state folder, runs without the key. The one that runs must list the key within 10 seconds, and one press must stop it. The stopped one must say that it has no stop key because it is stopped.
- After 0.2.2 (not released yet), on Windows and X11: an engine host that starts with a stop on record, once beside a host that has the key and once while the key is free. It must come up without the key, the host that runs must have it, and one press must stop that one.
- After 0.2.2 (not released yet), on X11 only: one press while the only engine host is a stopped one. That host must write the stop to the default state folder, and the next host must start stopped.
- A `type` and a `set` step with a text that is nowhere else: the text must not be in the audit log, nor the characters it begins with, and its length must be.

A case that differs fails the job. The log of a run has one line for each case that begins with `stop-proof:` and ends with `ok`, says what differed, or says `SKIPPED` and why. In the Wayland job nobody can answer the question box, so `deskhawk resume` is skipped there. Real input is not supported on Wayland, so there the `type` step is refused, and so is the `set` step, which names a button; the case looks at the log lines of the two refused steps.

On 2026-12-25 the cases ran from the branch of this change, before it was merged. They ended with `ok` on [Windows](https://github.com/zakky8/deskhawk/actions/runs/51710863288), [macOS](https://github.com/zakky8/deskhawk/actions/runs/51710863285) and [Linux](https://github.com/zakky8/deskhawk/actions/runs/51710863224), there on X11 and on Wayland, with `resume` skipped on Wayland. The `type` step that the stop cut short said that 80 (Windows), 112 (macOS) and 260 (X11) of its 10,000 characters had been typed, and the test app held exactly as many as the reply told, line ends not counted. A first set of runs, without the stop while a step types and with a less strict look at the record and the log, had ended with `ok` too ([Windows](https://github.com/zakky8/deskhawk/actions/runs/51701074695), [macOS](https://github.com/zakky8/deskhawk/actions/runs/51701070829), [Linux](https://github.com/zakky8/deskhawk/actions/runs/51703683674)). An [earlier Linux run](https://github.com/zakky8/deskhawk/actions/runs/51701066760) failed on X11: the script's search for the question box broke off, so nobody pressed Yes. The script now looks again. The last state of that change passed the same cases: [Windows](https://github.com/zakky8/deskhawk/actions/runs/51711975644), [macOS](https://github.com/zakky8/deskhawk/actions/runs/51711975632) (second attempt; the first got no machine) and [Linux](https://github.com/zakky8/deskhawk/actions/runs/51711975631), with `resume` skipped on Wayland. There the cut `type` step said 96 (Windows), 304 (macOS) and 300 (X11) of 10,000 characters, and the app held as many, line ends not counted. The first set of runs had no case of a stop while a step types.

In each of the two later Windows runs above, one host that `resume` had started had no stop key, and the scripts did not look for it ([what it was](safety.md#what-the-person-at-the-pc-controls)). On 2026-12-25 the scripts that do look ran with the fix, from its branch and before it was merged, and ended with `ok`: [Windows](https://github.com/zakky8/deskhawk/actions/runs/51719206994), [macOS](https://github.com/zakky8/deskhawk/actions/runs/51719207022) (second attempt; the first got no machine) and [Linux with X11](https://github.com/zakky8/deskhawk/actions/runs/51719206895). On each system all four hosts that `resume` started listed the stop key. On Windows the host also got the key that the script had held for 1.5 seconds; that case was another one than the one in the list above, and passes too when the host starts slowly. The fault did not come up after every `resume` before the fix, so these runs alone do not show that it is gone.

The cases with a press of the stop key (two on Windows and on X11, one on macOS) ran on 2026-12-25 on the last commit of a later change, before it was merged, and ended with `ok`: [Windows](https://github.com/zakky8/deskhawk/actions/runs/51744572000), [macOS](https://github.com/zakky8/deskhawk/actions/runs/51744572028) (third attempt) and [Linux with X11](https://github.com/zakky8/deskhawk/actions/runs/51744572052). The first attempt on macOS got no machine. The second failed in the case of a stop while a step types: for 40 seconds the script read no typed text in TextEdit, and after its stop it waited 3 seconds for the typing command and then ended it. The third passed without a change to the code. One press stopped the host that `resume` had started, on all three systems. On Windows and X11 a host that had started without the key took it within 10 seconds after it was let go, and one press stopped it. The press was made by software; no person has pressed the key.

The cases marked "after 0.2.2", three on X11 and two of them on Windows, ran on 2027-01-02 from the branch of that change, before it was merged, and ended with `ok`: [Windows](https://github.com/zakky8/deskhawk/actions/runs/53290833986) and [Linux with X11](https://github.com/zakky8/deskhawk/actions/runs/53290833828). One press stopped the host that ran, and the stopped one kept its own reason. Without the change the same cases failed on the same day ([Windows](https://github.com/zakky8/deskhawk/actions/runs/53288817097), [Linux with X11](https://github.com/zakky8/deskhawk/actions/runs/53288817146)): after 10 seconds the host that ran still had no stop key, and the press did not stop it. In the X11 case with only a stopped host no host ran: there the press went nowhere, and no stop was put on record. On X11 a stopped host sees the press too, so the runs there do not tell whether the press or the record of the stopped host reached the engine that ran first. The press was made by software. These cases do not run on macOS, and no desktop run there has had two hosts side by side.

No case types into a password field, and none has a second place that does not answer, so the second half of the 10 seconds has run only in automated tests.

## Engine host transport

Per-user named pipe on Windows (tested). Unix domain socket on macOS and Linux (tested in CI with the fake desktop). Its folder is another one since 0.2.2: where it is and what has run is on [the architecture page](architecture.md#the-engine-host-and-its-transport).

## Presence

What the person sees while an agent acts: a badge, a pointer, an outline and a tray icon ([presence](presence.md)). Windows only. What is shown for each step, what is never shown, the times and the settings have automatic tests with a stand-in for the screen and the fake desktop. On the real screen of one Windows 11 PC it has been seen in trial recordings.

Known limits: a voice pilot of version 0.1.6 does not ask whether the engine host shows a pointer, so with a newer host you see two; update both together. A step that still waits for the person or for its turn is not shown as pending. Names that suggest a secret are matched against a list of English words and the common words for a password in German, Spanish, French, Portuguese and Dutch. Other words of those languages, and names in any other language, are not recognised, and the list cannot be complete. Between reading a control's place and a real click on it the layout can shift inside the same window; the click then lands on what is there by then.

## Demo

The flow of `deskhawk demo` and its reasons to end early have automatic tests on the fake desktop. On 2026-12-24, in an earlier copy of this code, it ran four times to the end on one Windows 11 PC with an English Calculator, with presence on and off, in about 9 seconds each. It also ended as it should with a Calculator open and with the engine stopped. Not tried for real: an app limit, a person at the mouse or keyboard, another window coming to the front, a Calculator on another virtual desktop, Calculator in another language or mode, Windows 10. Under an app limit it is possible that the demo does not recognise the Calculator it opened; it then sends no key and says that Calculator is open already.

## Paste, the clipboard and installed programs

The step `paste`, the commands `deskhawk clipboard` and `deskhawk apps`, and `open` by a program's display name were built on 2026-12-23 for all three systems.

**Tests.** Almost everything about them is tested with stand-ins only: a pretend clipboard, a stand-in for the question box, the fake desktop, and pretend desktops for the macOS and Linux backends. For Windows, tests with stand-ins check that a stop, the person's input and the app limit are looked at last, right before a paste or an `open`.

**Run on Windows 11.** On 2026-12-23, in an earlier copy of this code, `paste` put text into a field of the project's own test window over the real clipboard, with and without naming the field, and reported no trouble with giving the old content back. That content was not compared. In two earlier runs the paste was refused, because the clipboard held something that DeskHawk does not move. The list of `deskhawk apps` was read on one PC and had 170 programs. Since then `paste` has run as unit tests only.

**Not run yet.** The clipboard has never been read for real by `deskhawk clipboard`. No program has been opened by its display name. None of it has run on macOS or Linux. What each system lacks is in [platforms.md](platforms.md).

## The question box

The box that asks for a wider app limit, for `resume` and for the clipboard was rebuilt for 0.2.0: a Yes needs a pause of one second, and the same question does not come back at once ([the rules](safety.md#the-question-box)). On Windows the rules and the box itself, kept hidden, have automatic tests. On macOS and Linux the rule that asks twice has automatic tests.

On 2026-12-24 CI jobs on hosted machines showed the new boxes for the limit and for `resume`, with the code of 0.2.1. A script answered them, and no person has seen them on a real screen:

- **Windows Server 2025** ([run](https://github.com/zakky8/deskhawk/actions/runs/51548030094)): a click on Yes in the first second, letters with a pause before each, and Tab and Space without a pause gave no Yes. No kept the limit, and the question was not put again at once. Tab and Enter with a pause before each, and a click on Yes after a pause, removed the limit. In the box for `resume` No kept the stop and Yes lifted it. The script sent these keys and clicks straight to the box, not through a mouse or keyboard.
- **macOS** ([run](https://github.com/zakky8/deskhawk/actions/runs/51548029945)) and **Ubuntu 22.04 with X11** ([run](https://github.com/zakky8/deskhawk/actions/runs/51548029742)): No kept the limit, and the question was not put again at once. The Yes that is asked for twice removed it. In the box for `resume` No kept the stop and the Yes, asked for twice, lifted it.

The same steps passed again with the code after 0.2.1: on Windows ([run](https://github.com/zakky8/deskhawk/actions/runs/51679391147)) and Linux ([run](https://github.com/zakky8/deskhawk/actions/runs/51687442915)) on 2026-12-24, on macOS ([run](https://github.com/zakky8/deskhawk/actions/runs/51687443047)) on 2026-12-25. These jobs have no step for `paste`, `clipboard` or `menu`, so the box for the clipboard has not been shown in a run. The CI runs of 2026-12-18 and 2026-12-20 on this page answered the plain box of the code before.

## The question before a risky press

`deskhawk confirm on` and what it does are new in 0.2.1 ([the rules, and what it misses](safety.md#the-question-before-a-risky-press)). It is off by default.

- **Unit tests** of the names, of the steps that are looked at, of the setting and of the replies passed on one Windows 11 PC on 2026-12-24, and the same day in CI on hosted Windows, macOS and Linux machines ([run](https://github.com/zakky8/deskhawk/actions/runs/51687442905), code after 0.2.1).
- **The pretend desktop.** All presses in these tests go to the built-in fake desktop, with a stand-in for the box. One more test runs the command itself against an engine host with that desktop.
- **A hosted Windows desktop.** On 2026-12-24 the Windows desktop job on GitHub turned the option on and asked for a press on the button `Delete` of the project's own test window with `invoke`. After a No the button was not pressed and the reply said so; after a Yes it was pressed. Then it turned the option off with a Yes. A script answered the real boxes, not a person ([workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-windows.yml)).
- **Not run on a real desktop:** a press in a real program, a click on a point, a key, a menu, a drag, and anything of it on macOS or Linux. No person has seen the box.

The five fixes of the MCP server are under [MCP](#mcp). The mark on a macOS window that is nested very deep has not run on a Mac.

## Monitors, windows and menus

This is about `displays`, `look screen N`, the steps `move`, `resize`, `maximize`, `minimize` and `restore`, and the step `menu`.

**In short.** They ran on a real Windows 11 desktop and on virtual Linux displays, against small test programs, and never on a Mac.

**Tests.** The rules are the same code on every system (`crates/core`) and are tested without a desktop. Pretend desktops for macOS, Linux and the command line test the rest: monitors with different scales, one of them left of the main one, one unplugged before the step, the person starting and a stop coming right before the action, and the app limit. There is no pretend desktop for Windows; tests with stand-ins check there that a step is looked at again after it was held up, and that the system's own Close command is refused by its number. The pretend desktops of macOS and Linux stand in for the calls to the system as well. So what the Linux engine asks inside such a call, right before the request goes out, was tried by hand only.

**Linux, X11.** On 2026-12-22 and 2026-12-23 all of it was run by hand and with the `#[ignore]` tests in a container with Ubuntu 24.04.5: Xvfb 21.1.12 with one screen set up as two monitors, the window manager openbox 3.6.1, at-spi2-core 2.52.0, and two small test programs, one made with GTK 3.24.41 and one with Qt 5.15.13. Both programs went through every step.

- `displays` listed both monitors, `look screen 1` and `look screen 2` gave the picture of each, and `look screen 3` named the numbers there are.
- `move`, `resize`, `maximize`, `minimize` and `restore` were `confirmed`, and `restore` gave each window its old place and size. A size below the window's smallest came back `unverified` with the size it got. A move that would have hidden the title bar was refused, and the place that the refusal named was accepted. openbox keeps a tenth of a window on the monitor in both directions, which can be more than this tool asks for: at the lowest place that this tool allows it put the window 8 pixels higher, and the reply was `unverified` with the real place. After one monitor was taken away, a move to it was refused.
- `menu` pressed items one and two menus deep. It told a changed text, a check mark and a chosen item of a group, and said `no_change` for an item that does nothing. "Quit", an item "Leave" that only its Ctrl+Q gives away, a disabled item and two items of one name were refused, and the menus were closed again. In three real programs it opened dialogs, set check marks and refused the items that close the window: Mousepad 0.6.1, Geany 2.0, and LibreOffice Writer 24.2.7, there up to three menus deep.
- Under `deskhawk limit` with one of the two programs allowed, `move` and `menu` for the other one and `look screen` with and without a number were refused. A terminal whose title was that of a window of the allowed program was not typed into and not minimised. After `deskhawk stop` every step was refused.
- Two windows of one program with the same title were told apart by their place. Steps for them were refused when they lay at the same place.
- Two more small programs were tried on 2026-12-23. One made with Qt 6.4.2 did as the one made with Qt 5. In one made with GTK 4.14.5 the steps for a window worked, and `menu` answered `unsupported`, because such a program offers no action that opens a menu.
- On 2026-12-23 both programs also went through every step under three more window managers, xfwm4 4.18.0, metacity 3.52.0 and i3 4.23, and under openbox at a scale of 150%. All but i3 did what was asked; near the edge of a monitor xfwm4 and metacity put the window where their own rule wants it, and the reply was `unverified` with that place. i3 keeps its windows tiled: `move` and `minimize` came back `no_change`, `maximize` `unsupported`, and `menu` worked.
- The text in the password fields of both programs was in no reply of `see` and in no file that the engine wrote.
- With a program that took 150 to 1,500 ms for each answer, `menu` gave up after 8.5 to 11.6 seconds, closing and looking included, and said so. Each run is in [benchmarks.md](benchmarks.md#a-menu-in-a-slow-program).
- The refusal while the person uses the PC was run in an X server inside the first one (Xephyr), whose input comes in as from a real mouse and keyboard. While the mouse moved, each of the six steps was refused with `paused` after 3 seconds, and at once while one of its buttons was held still; once it rested, they ran. When the mouse started or the stop key was pressed while a menu was open, the step ended and left the menu as it was.

**Changed after those runs and not run on an X server:** the refusal of a step with the mouse on a ref while a menu or another popup of the same program lies over the control, the replies of a click, a turn of the wheel, a text or a key that ends part-way, the refusal of a menu item when the question for its shortcut fails, and the `#[ignore]` test that takes the pointer between two clicks. The first three are covered by automatic tests without a display. The question whether a mouse button is down is the same as in those runs, but it no longer needs the XTEST extension; a server without that was not tried.

Not tried: a person at a real PC, a real monitor, the window managers of GNOME and KDE, a full desktop environment, Firefox, and Java programs.

**Clicks and names on Linux.** Three older gaps were closed at the same time and tried on the same virtual displays on 2026-12-23. Version 0.1.6 and older have them.

- Under an app limit, a click and a turn of the wheel at a point were refused where a terminal lay over the allowed window, though the terminal is in no list. They ran where it lay behind it, and in the open menu of the allowed program.
- An app that calls itself by a name with capitals could be put in a limit, and its window was then listed and read.
- In a program made with GTK 4 every control used to have the place of its window's corner. In one test window 18 of 20 clicks on a ref missed because of that, and 12 of these pressed another control. Now each click on a ref reached its control or was refused, with GTK 4.4.0, 4.6.9, 4.8.1, 4.10.4 and 4.12.3. In 4.14.5, 4.16.3, 4.18.5, 4.20.1, 4.22.4 and 4.24.1 the program itself tells wrong places, and every click on a ref was refused. The controls' own actions, the keyboard and clicks at a point worked there, tried with 4.22.4.

**Windows 11.** On 2026-12-23 all of it ran on a real desktop, on the project's own test window. That was an earlier copy of this code. On 2026-12-24 the `#[ignore]` tests of `crates/win/tests/real_steps.rs`, without the paste test, passed again on the code of version 0.2.0.

- `move`, `resize`, `maximize`, `minimize` and `restore` did what was asked, and the system's own answers agreed. A move that would hide the title bar was refused with the nearest place that is allowed.
- `displays` and `look screen N` agreed with the system.
- `menu` pressed items up to three menus deep, saw a check mark go on and off, refused a disabled item and three that close the window, and closed its menus again. Before a fix of that day it answered `no_change` when only the check mark had changed.

Not tried on Windows: any other program, a menu that is not a classic menu bar (such as those of WPF, Qt and browsers), and a program that hangs. The tests are in `crates/win/tests/real_steps.rs` and `crates/win/tests/desktop.rs`, marked `#[ignore]`; those in `desktop.rs` have not been run.

**macOS.** Nothing of this has been run on a Mac. The code type-checks and passes clippy. `crates/mac/tests/desktop.rs` holds tests for a real desktop, marked `#[ignore]`; nobody has run them.

## Voice pilot

Tested only against local stand-ins that speak the providers' message formats. Never connected to a live provider (Google Live, OpenAI Realtime). Needs your own API key.

## Claude Code

The maintainer reports that in tests with Claude in the Claude desktop app (Code tab), a fresh agent with the skill installed finished a Calculator task in four commands when the request named DeskHawk; with a plain request it chose Claude's built-in computer-use tool instead. No transcript is published. No other agent program has used DeskHawk with a model. Eight agent programs have been set up with it on Linux and checked without one: see [agent programs](agents.md).

The maintainer reports these runs of 2026-12-18 with Claude in the Claude desktop app (Code tab), on Windows 11, with the skill installed; no transcript is published:

- **When the request named DeskHawk** ("using the deskhawk skill, open Calculator, work out 127 times 46..."), a fresh agent loaded the skill, ran four `deskhawk` commands, read `Display is 5,842` and closed Calculator. The whole run took about 22 seconds.
- **When the request did not name it**, a fresh agent chose Claude's built-in computer-use tool instead, in 2 of 2 runs. So in the desktop app, say "use deskhawk" in your request.
- **With one standing line of instruction**, the plain request worked. The line was "For anything in a desktop app or window on this computer, use the deskhawk skill." and it was given to the agent in its prompt, as a `CLAUDE.md` would give it. A fresh agent then loaded the skill, finished the task with four `deskhawk` commands and added `--changes Calculator` itself, in 1 of 1 run. Putting that line in your `CLAUDE.md` is the way to make DeskHawk the default: `deskhawk skill --install claude --prefer` adds it in a marked block, only when you run it, and `--no-prefer` takes it out ([details](commands.md#skill)).

Claude Code in a terminal has not been tested with a model. On 2026-12-24 version 2.1.358 was set up on Linux with a fake desktop: it connected to `deskhawk mcp` ([details](agents/claude-code.md#what-was-checked)). If you try it, please open a "Tested on my system" issue.

## Codex

`deskhawk skill --install codex` writes `~/.agents/skills/deskhawk/SKILL.md`. On 2026-12-24 Codex 0.180.0 was set up on Linux with a fake desktop, without a model: it listed the skill and the eleven tools of `deskhawk mcp`. Codex runs shell commands in a sandbox, and on Linux its default sandbox stopped `deskhawk status` from reaching a running engine host (`Operation not permitted`, exit code 3); with network access allowed in the sandbox settings the command worked ([details](agents/codex.md#on-linux-the-default-sandbox-blocks-the-commands)). Codex on Windows and macOS is not tested.

## Cursor and other agents

No model has used DeskHawk through Cursor or any other agent program. On 2026-12-24 Gemini CLI 0.74.1, GitHub Copilot CLI 1.0.129, opencode 2.6.7 and Qwen Code 0.31.1 each started `deskhawk mcp` on Linux with a fake desktop; Copilot CLI also listed its eleven tools. goose 1.64.0 and Cline 3.0.77 on the command line listed the skill and showed the server's entry; they did not start the server. Cursor, Windsurf, Continue, Zed, VS Code and Claude Desktop are not tested. Each program has a page with the lines to add and what was run: [agent programs](agents.md). Any agent that can run a shell command and read its output can use DeskHawk; see [Install](install.md#any-other-agent).

## Releases

Each release has programs for Windows x64, macOS (arm64 and x64) and Linux x64, built in CI, with SHA-256 checksums. None is code-signed or notarised. The CI desktop runs build from source, so the macOS and Linux release archives themselves have not been run on a desktop.

From 0.1.5 on, the [release workflow](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/release.yml) also signs build provenance for every archive, a record of where and how it was built. `gh attestation verify` was run on the four archives of 0.1.5, and it failed, as it should, for a copy with one byte added. GitHub lists an attestation for every archive of 0.1.5, 0.1.6, 0.2.0 and 0.2.1 (read 2026-12-25), and of 0.2.2 (read 2027-01-02). `gh attestation verify` was also run on the four 0.2.2 archives on 2027-01-02 and passed for each. For the archives of 0.1.6, 0.2.0 and 0.2.1 no run of `gh attestation verify` is recorded. How to run it: [Install](install.md#with-the-install-script).

## Measurements

| What the agent reads | Size |
|---|---|
| Skill description, loaded in every session | 275 characters |
| Skill file, loaded only when the skill is used | 6,499 bytes |
| `see` reply for the repository's test window, as text | 1,099 bytes |

As a rule of thumb, a model pays about one token for four bytes of English text. These are byte counts; they were not counted with a model's tokenizer. The optional MCP server adds its tool list only to an app that is set up to use it: 8,030 bytes, and 899 for the instructions, together 8,929.

On one Windows 11 PC (AMD Ryzen 9 5980HX, release build, 30 runs, median, measured 2026-12-18 with `deskhawk bench`):

| Call | Time |
|---|---|
| `see`, focused window, 176 controls listed of 395 | 1.490 ms |
| `see`, test window, nothing changed | 0.209 ms |
| `act invoke`, whole call, including a 120 ms quiet window | 142.085 ms |
| A whole `deskhawk status`, process start to exit | 22.415 ms |

The `see` times are medians for calls in quick succession, most of them answered from memory. A `see` more than 100 ms after the last read reads the window again. The slowest `see` took 21 to 57 ms for two of the windows measured and 646 ms for a third. On a window read from its picture, a painted change reached the timeline in 125 to 134 ms in 3 runs. These are the tool's own times; the time a model takes to decide is not included. macOS and Linux have not been measured. Conditions and all numbers: [benchmarks.md](benchmarks.md).

## MCP

`deskhawk mcp` has eleven tools. On 2026-12-24 its automatic tests passed in CI on hosted Windows Server 2025, macOS and Linux ([run](https://github.com/zakky8/deskhawk/actions/runs/51548030175)), all against a built-in fake desktop: 22 that talk to the program over standard input and output, 3 that connect it to a running engine host, and unit tests of the stop, the app limit, the question box, the 32-step limit and the caller's name. It answers the protocol revisions 2025-06-18, 2025-11-25 and 2026-07-28. No model has used it through a real MCP app yet. On 2026-12-24 six agent programs started it on Linux and two of them listed its tools, without a model ([agent programs](agents.md)); the settings in [the MCP page](mcp.md) come from each app's documentation.

On 2026-12-24 the official MCP client for Python (the package `mcp`, version 2.4.1) was run against a debug build of the tag `v0.2.1` on Ubuntu 24.04, with the same fake desktop. It called every tool with right and with wrong input, over the revisions 2025-11-25 and 2026-07-28, with the server by itself and in front of an engine host. All 200 checks of [the script](https://github.com/zakky8/deskhawk/blob/main/.github/scripts/mcp_conformance.py) passed, in two runs ([record](https://github.com/zakky8/deskhawk/blob/main/records/2026-12-24-agent-programs-linux.md)). The record has one more run, on the code after 0.2.1 at commit `46676e8`; what changed in the program after that commit is on [the page about agent programs](agents.md#the-programs). Five faults were fixed before that, and automated tests of the fixes passed in CI on hosted Windows Server 2025. The script is not part of CI, and the official client has not been run on Windows, on macOS or against a real desktop. What was checked is listed on [the MCP page](mcp.md#has-it-been-checked-with-an-official-mcp-client).

## Safety checks

Each safety control and what has tested it. The full safety model and its table of checks are in [safety.md](safety.md).

- `Ctrl+Alt+Shift+X` or `deskhawk stop` stops the engine: no step sends input after it. A stop is written to disk and survives a restart of the engine host. A stop made with the stop key reaches every engine host of your account through a record in your profile folder. On Windows, 0.1.6 and older kept it where a host inside an app that is installed as a package and one outside it may not see each other's ([details](privacy.md#what-it-keeps-on-your-pc)). That both see the new folder was measured with test files on one Windows 11 PC on 2026-12-24, not yet with DeskHawk itself. Only a Yes from the person at the PC, in the box `deskhawk resume` shows, lifts it through DeskHawk. No person has pressed the key in a test. On 2026-12-20 CI jobs on hosted Windows, macOS and Linux (X11) machines pressed the key from outside DeskHawk: the engine stopped, a step was refused, No in the resume box kept the stop and Yes lifted it.
- Steps that send real input wait while you use the mouse or keyboard, and are refused after three seconds. Your input or a stop cuts typing and scrolling short, and the step reports how far it got.
- A mouse button or key that `drag`, `hold` or `click --with` holds goes up when the step ends, also after an error, a stop, your input, the time limit or a fault in the engine. Automatic tests check this with a pretend mouse and keyboard. On 2026-12-23 tests with real ones passed on Windows 11, among them a drag that ends early, a hold of a chord for its time and a click with a modifier; on macOS and Linux none has been run. A drag that ends early lets go where it began.
- `deskhawk limit` keeps DeskHawk's own steps inside the apps you name. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. On 2026-12-18 it was run on Windows 11 with Windows Calculator as the only allowed app: the window list showed Calculator and a count of the others, a click and a scroll at a point outside Calculator were refused, opening another app was refused, and a second engine host started with its own state folder obeyed the same limit. CI jobs on hosted Windows, macOS and Linux machines repeat the check with a second app open. On 2026-12-18 they answered the question box of 0.1.6 and older, and on 2026-12-24 [the new one](#the-question-box): a key press sent through DeskHawk while the box was open was refused, No kept the limit and Yes removed it. On Windows, `look` and `see --colors` under a limit take their picture from a capture of the one allowed window alone; in the Windows CI job a window of another app lying over Notepad did not appear in it. On macOS 14 or later `look` does the same, and in the macOS CI job a TextEdit window lying over Calculator did not appear in it; on Linux `look` stays refused under a limit. A running engine host keeps its limit when the `limit` file is deleted or widened, writes it back and logs it. It is still not a lock: an agent with an unrestricted shell can stop the host and delete the file. See [safety.md](safety.md#the-app-limit).
- The engine host refuses to run when it was elevated through User Account Control (Windows) or runs as root (macOS, Linux), and exits with code 3. Where User Account Control is turned off, an administrator's programs have full rights and the host does not refuse. This refusal has not been tried with a real elevated process.
- `open` refuses network and device paths, most URL schemes and script files of a fixed list of extensions. On Windows the engine host works from the system folder, so `open` takes nothing from the folder that a command was run in.
- `move`, `resize`, `maximize`, `minimize`, `restore` and `menu` are refused whenever real input is. A moved or resized window keeps part of its title bar on a monitor, and `menu` does not press an item that is known to close the window. See [monitors, windows and menus](#monitors-windows-and-menus).
- DeskHawk does not ask before a step that sends, deletes or buys something, unless the person has run `deskhawk confirm on`. That is off by default. It then asks before a press on a control whose name says that it sends, deletes, pays or publishes, and misses what no such name tells of, such as Enter in a chat field or a button without a name. What has run is under [the question before a risky press](#the-question-before-a-risky-press). The skill tells the agent to ask the person first.
- Every step is written to a local audit log.
- `paste` puts the old clipboard content back however it ends, unless the engine host itself is ended by force, and is refused when that content could not be put back whole. When another program keeps the clipboard busy, putting it back is tried for up to ten seconds on Windows; if that fails the reply says so and the content is lost. `deskhawk clipboard` prints the text on the clipboard only after a Yes from the person at the PC, for one reading. What has run is under [paste, the clipboard and installed programs](#paste-the-clipboard-and-installed-programs). See [safety.md](safety.md#the-clipboard).
- Screen text is marked as untrusted data in every reply. That lowers the risk of text on screen steering an agent; it does not remove it.

Last updated: 2027-01-02
