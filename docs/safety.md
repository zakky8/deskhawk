# Safety model

DeskHawk gives an AI agent the same reach on your desktop that you have with a mouse and keyboard. This page says what limits that reach, what does not, and what has been checked.

## What the person at the PC controls

**Stop key.** `Ctrl+Alt+Shift+X` stops every action at once. So does `deskhawk stop`. A stop is written to disk, so ending or restarting the engine does not lift it.

**Your stop reaches every engine.** A stop made with the stop key is also written to the default state folder (`%LOCALAPPDATA%\DeskHawk`). Every engine host of yours with a real engine reads that folder when it starts and four times a second after, and stops when it finds a stop there. A `stop` from a command is written only to that host's own state folder.

**A stop that is not on record keeps the engine up.** If the stop cannot be written (no state folder, or the folder cannot be written), the engine host says so in a warning line of `deskhawk status`, tries again four times a second, and does not exit: it refuses to shut down and does not end when idle. A new host would otherwise start without the stop.

**When the stop key does not work.** If another program holds `Ctrl+Alt+Shift+X`, the stop key cannot be registered. `deskhawk status` and a `deskhawk serve` run in a terminal then show this line: `stop key: not active (another program holds Ctrl+Alt+Shift+X); use "deskhawk stop"`.

**Resume is yours alone.** `deskhawk resume` shows a Yes/No box on the desktop. Only a Yes in that box lets agents act again. It removes the stop from the host's state folder and from the default one. No command an agent can run answers the box.

**Pause while you work.** When you touch the mouse or keyboard, steps that send real input are refused for 1.5 seconds after your last input. The agent's own input is tagged and does not count.

**Audit log.** Every step an agent runs is written as one line of JSON to `%LOCALAPPDATA%\DeskHawk\audit\YYYY-MM-DD.jsonl`: time, step, effect, route and duration. Set `DESKHAWK_AUDIT_DIR` to move it, or to `off` to disable it.

**The app limit is yours to widen.** `deskhawk limit` lets agents see and use only the apps you name. See [the app limit](#the-app-limit) below.

## The app limit

`deskhawk limit SEL... [--app NAME]...` sets a list of apps; `deskhawk limit --off` removes it. The [command reference](commands.md#limit) shows the forms and the replies.

**What it guarantees.** While a limit is set, the engine host shows and touches nothing outside it, for every client: the commands, the pilot, the MCP door and the engine's own door. No option a client sends widens it, `--changes all` included. Windows of other apps are left out of the window list, out of `find` and out of the change lists; reading them, acting on them and waiting on them is refused with `out_of_scope`, or treated as if they were not there. No reply, error, hint or status line names the title, app, text or rectangle of a window outside the limit. Every change of the limit, every question about one and its answer, and every refused step go to the audit log; a refused step is logged with its own echo, never with the title of a window.

**How it is enforced.** The engine host puts the limit between the engine and every connection. A window is inside it when its app (the program's file name, in lower case) is in the list. The steps of an `act` are checked one at a time, each just before it runs: a ref must belong to a window inside the limit (a ref the host has never shown is refused), a point must lie on a window inside it (on Windows the system's own hit test names the window there), keys and typing need the focused window inside it, and `open` starts only a program whose name is in the list. `look` and `see --colors` are refused for every target, because on Windows a picture is taken from the screen and could show a window that lies over the one asked for. Picture items are still read: they come from the picture of that one window, which holds nothing of the windows over it.

**Narrowing is free; widening needs you.** A first limit, or one that allows no app the current one does not, is set at once. Anything wider, `--off` included, is set only after a Yes in a box that the engine host shows itself, from its own process, with No as the default button. A client cannot skip the box: the host decides whether a change is wider, so there is no request a client could send that widens the limit without it. With the fake desktop, and where no box can be shown (no desktop, no `zenity` or `kdialog` on Linux), the answer is No. The box's own program cannot be in a limit, so no agent can press its Yes button through DeskHawk: a click on it, or a key while it has the focus, is outside the limit. While the box is open the host runs no step at all, for any client, and the box does not open until a step that is already running has ended, so a key sent just before the box appears cannot land on it.

**The limit outlasts the host.** It is written to the file `limit` in the state folder, next to the stop record, and a new host starts with it. A host with a real engine also obeys a limit in the default state folder, and a change is written to both, so a host started with `DESKHAWK_STATE_DIR` pointing elsewhere is limited too; when both folders hold a limit, only what both allow is allowed. A file that cannot be read or understood allows nothing: `deskhawk status` and every refusal say so, until you set the limit again.

**What it does not cover.**

- **Files in the state folder.** A program running as you can edit or delete the `limit` file, and the host follows the change within a quarter of a second. The engine cannot prevent that. The skill tells agents never to touch those files.
- **An agent with a shell.** It can start an engine host of its own with other environment variables: another state folder, another default folder (`LOCALAPPDATA`), another pipe name. That host reads no limit. This is the same boundary as for the stop: DeskHawk limits what goes through the host you run.
- **Input from outside DeskHawk.** The box is an ordinary window. A program running as you that sends mouse or keyboard input by other means can press Yes, as it can in the resume box.
- **What an allowed app can reach.** The limit knows app names only. Any program whose file is called `notepad.exe` counts as `notepad`, wherever it lies. An allowed terminal, file manager, browser or remote-desktop window reaches everything that app can reach, so allowing one of them gives most of the reach back.
- **Races.** A step is checked just before it runs, and the engine then acts. Real keys go to whatever has the focus at the instant of each keystroke, and a click goes to whatever window is at the point at that instant, so a window that comes to the front in between can receive them. The Windows engine checks again just before a click on a ref or a point that the window there has not changed, which narrows this for clicks; it does not for keys.
- **What counts and timing show.** `+N windows outside the limit`, the `+N in other windows` line, the timeline numbers (`#412`) and the number of tracked windows in `status` show that other windows exist and change, though not what they are.
- **Probing with `deskhawk limit`.** A selector that matches no window ends with an error at once; one that matches a window outside the limit opens your question box instead. So the command tells whether some window title contains a text, one answer at a time, and each such answer puts a box in front of you.
- **A batch begun with no limit** runs as one batch: a limit set while it runs holds from the next command. Once a limit is set, each step is checked as it runs, so a narrower limit set during a batch holds for its next step.
- **macOS and Linux** check a point against the window list, which leaves out some windows such as menus and panels. This has not been run on a real Mac or Linux desktop.
- **The pilot** works from pictures of the screen, which the limit refuses, so it cannot see while a limit is set.

## Limits on what an agent can ask for

- **Typing is bounded.** One `type` step holds at most 10000 characters. A longer text is refused before anything is typed; the agent must split it. This holds for every way a step reaches the engine host.
- **`open` is narrow.** It starts programs and opens documents, folders and shortcuts with their default app. It refuses network and device paths (`\\server\share`, `\\?\`, `//server`), URL schemes other than `http`, `https`, `mailto` and `ms-settings`, `file:` URLs that name another computer, and script files (`.bat .cmd .ps1 .psm1 .vbs .vbe .js .jse .wsf .wsh .hta .scr .pif .reg`).

  The same rules apply on macOS and Linux, where only `/` separates folders. A path that starts with `//` is refused as a network path. The schemes allowed are `http`, `https` and `mailto`, plus `x-apple.systempreferences` on macOS; `file:` must name this computer. On macOS, files ending in `.command .tool .terminal .scpt .scptd .applescript .workflow .action .inetloc .fileloc .jar .sh .bash .zsh` are refused; on Linux, files ending in `.desktop .sh .bash .zsh .csh .ksh .fish .run .bin .appimage .jar`, and any target that starts with `-`. Two limits remain on every system: a bare name such as `notepad` or `gedit` is resolved by the system, which on Windows and Linux can still start a program or script it finds on its search path (macOS looks an app name up in the Applications folders only), and an executable file with no extension, or with one not in the list, is not caught.
- **The MCP door passes MCP only.** In builds that have it (it is off by default), its proxy passes `initialize`, `ping`, `tools/list`, `tools/call` and notifications to the engine host, and answers everything else itself, so an MCP client cannot shut the host down.
- **`bench` starts only its own test window.** It runs `deskhawk-fixture` from the folder of the `deskhawk` program and nothing else, and it starts nothing while the engine is stopped.

## What the engine never does

- **Reads a password.** A password field is listed without its value. Text typed into one is logged as its length only.
- **Runs a shell command.** There is no command-execution step. `open` hands one target to the system's open action with no arguments.
- **Listens on the network.** The engine and the `deskhawk` command open no network connection. They talk over a named pipe that only your Windows account can open and that refuses remote clients. Each command checks the pipe's owner after it opens the pipe and before it sends anything.
- **Sends telemetry.** There is none.
- **Runs elevated.** The engine host refuses to start when it is elevated through User Account Control (started from an administrator terminal) and exits with code 3. On macOS and Linux it refuses to run as root. A host of the fake desktop, which is used by the tests and reaches nothing on the machine, is the one exception.

## What Windows itself blocks

A program with normal rights cannot read or drive:

- the User Account Control prompt,
- the lock screen and sign-in screen,
- windows of programs running as administrator.

DeskHawk reports these as `no_access`.

## What DeskHawk does not protect against

**The agent's other tools.** DeskHawk limits what goes through DeskHawk. An agent that also has a shell can do whatever the shell allows. Set that boundary in the agent itself.

**Commands the skill allows.** The skill lets an agent run eight commands without a prompt for each one: `deskhawk see`, `windows`, `find`, `act`, `wait`, `look`, `status` and `stop`. Every other command asks first.

**An agent that can run shell commands.** It can set environment variables for its commands: another state folder, another pipe name, the audit log turned off or moved. It can also end the engine host. So the stop key and the audit log bind agents that use only the commands above.

**Other programs running as you.** A hostile program running under your account can pose as the engine host or delete the stop record. The stop record is a signal, not a lock.

**`open` starts programs.** A program or document that `open` starts runs with your rights, and the default app of a document decides what opening it does.

**Text on screen that gives orders.** A web page, a document or a chat message can hold text written to steer an agent. Every reply marks its content as `screen data (untrusted)`, and the skill file tells the agent to treat it as data. That lowers the risk; it does not remove it. Watch what an agent does on pages you do not trust.

**Mistakes.** An agent can click the wrong button. The reply to every action shows what changed, which helps the agent notice, and the audit log lets you see what happened afterwards.

## The voice pilot

The pilot is a separate program. It is the only part that connects to the network, and it connects only to the model provider you configure, with a key you supply. While it runs, your microphone audio and the screen pictures it takes go to that provider. The engine and the `deskhawk` command work without it.

## What has been checked

| Claim | Status |
|---|---|
| A stop refuses every later action | Tested on Windows |
| A stop survives an engine restart | Automated test |
| A stop key stop is written to the default folder, and a stop there stops other engines | Automated test with a pretend engine and test folders |
| A host whose stop is not on record does not exit | Automated test |
| The app limit hides and refuses windows of other apps in every command, and survives a host restart | Automated tests with the fake desktop. Run once on Windows 11 on 2026-12-18 with Windows Calculator as the only allowed app: the window list, reading, button presses, a click at a point inside Calculator, a refused click and scroll at a point outside it, a refused `open`, and a second host with its own state folder obeying the limit. Not run on macOS or Linux |
| A wider limit needs a Yes; No and no answer change nothing | Automated tests with a stand-in for the box. The real box has not been shown in a test |
| A limit file that cannot be read allows nothing | Automated test |
| Password values are never read | Automated test |
| `type` over 10000 characters is refused | Automated test |
| `open` refuses network paths, other schemes and scripts | Automated tests of the check for Windows, macOS and Linux. Not run against the shell |
| The pipe refuses other accounts and remote clients | Set when the pipe is created. Not tested from a second account or a second PC |
| The host refuses to run elevated | The decision is unit-tested. Not yet run from an administrator terminal |
| Pause on physical input | Automated test with simulated input. Not yet confirmed by a person at the keyboard |
| No network connection from the engine or command | Source review: neither depends on a network library |
| macOS and Linux | The checks that need no desktop run in CI on both. Nothing has been run on a real Mac or Linux desktop by anyone yet |

## Reporting a problem

See [SECURITY.md](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md).
