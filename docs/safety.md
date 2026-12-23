# Safety model

DeskHawk gives an AI agent the same reach on your desktop that you have with a mouse and keyboard. This page says what limits that reach, what does not, and what has been checked.

## What the person at the PC controls

**Stop key.** `Ctrl+Alt+Shift+X` stops every action at once. So does `deskhawk stop`. A stop is written to disk, so ending or restarting the engine does not lift it.

**Your stop reaches every engine.** A stop made with the stop key is also written to the default state folder (`%LOCALAPPDATA%\DeskHawk`). Every engine host of yours with a real engine reads that folder when it starts and four times a second after, and stops when it finds a stop there. A `stop` from a command is written only to that host's own state folder.

**A stop that is not on record keeps the engine up.** If the stop cannot be written (no state folder, or the folder cannot be written), the engine host says so in a warning line of `deskhawk status`, tries again four times a second, and does not exit: it refuses to shut down and does not end when idle. A new host would otherwise start without the stop.

**When the stop key does not work.** If another program holds `Ctrl+Alt+Shift+X`, the stop key cannot be registered. `deskhawk status` and a `deskhawk serve` run in a terminal then show this line: `stop key: not active (another program holds Ctrl+Alt+Shift+X); use "deskhawk stop"`.

**Resume is yours alone.** `deskhawk resume` shows a Yes/No box on the desktop. Only a Yes in that box lets agents act again. It removes the stop from the host's state folder and from the default one. No command an agent can run answers the box.

**Pause while you work.** When you touch the mouse or keyboard, no step sends real input until 1.5 seconds after your last input, and a `drag` or a `hold` that is under way lets go at once. A step that comes meanwhile waits for you, up to three seconds, and then acts or is refused. If you change to another window while it waits, a step that names no control does not act in yours: it is refused when your window is where its input would go; one that names a control brings that control's window to the front. A step that names no control and comes after your change acts in the window you are in. While you hold a mouse button down, even with the mouse still, no step uses the mouse. The agent's own input is tagged and does not count.

**Audit log.** Every step an agent runs is written as one line of JSON to `%LOCALAPPDATA%\DeskHawk\audit\YYYY-MM-DD.jsonl`: time, step, effect, route and duration. Set `DESKHAWK_AUDIT_DIR` to move it, or to `off` to disable it.

**The app limit is yours to widen.** `deskhawk limit` lets agents see and use only the apps you name. See [the app limit](#the-app-limit) below.

## The app limit

`deskhawk limit SEL... [--app NAME]...` sets a list of apps; `deskhawk limit --off` removes it. The [command reference](commands.md#limit) shows the forms and the replies.

**What it guarantees.** While a limit is set, the engine host shows and touches nothing outside it, for every client: the commands, the pilot, the MCP door and the engine's own door. No option a client sends widens it, `--changes all` included. Windows of other apps are left out of the window list, out of `find` and out of the change lists; reading them, acting on them and waiting on them is refused with `out_of_scope`, or treated as if they were not there. On Windows, a wait for a control or text on the focused window also looks at the windows that own it, but only at those inside the limit; when the window in front is outside the limit or not in the window list, only its owners inside the limit are looked at. Nothing of the window in front is read or named; a wait that is met does show that it is owned by a window inside the limit. No reply, error, hint or status line names the title, app, text or rectangle of a window outside the limit. Every change of the limit, every question about one and its answer, and every refused step go to the audit log; a refused step is logged with its own echo, never with the title of a window.

**How it is enforced.** The engine host puts the limit between the engine and every connection. A window is inside it when its app (the program's file name, in lower case) is in the list. The steps of an `act` are checked one at a time, each just before it runs: a ref must belong to a window inside the limit (a ref the host has never shown is refused), a point must lie on a window inside it (on Windows the system's own hit test names the window there), keys and typing need the focused window inside it, and `open` starts only a program whose name is in the list. Real input is checked again right before it goes out, because its step can wait for you and for its turn first. A `drag` and a `hold` take a while, so they are checked until they end. Before the button of a drag goes down, its whole way must lie on windows inside the limit: both ends, every point in between and the straight lines that join them (checked every few pixels). The limit is asked again before every move and before the button is let go, and ten times a second during a `hold`. When a window outside the limit comes under the pointer of a `drag`, or takes the keyboard during a `hold`, the step [lets go](#keys-and-buttons-that-are-held-down). `look` (with or without marks) and `see --colors` take their picture on Windows from a capture of the one window asked for (Windows Graphics Capture), never from the screen, so a window lying over it is not in the picture; the window's own menus and pop-ups, which are windows of their own, are not in it either. `look` takes a window inside the limit, an element of one, or a region that lies wholly inside exactly one window inside the limit; the screen, and any other region, are refused. On macOS 14 or later `look` works the same way, from a capture of the one window; marked pictures and `see --colors` are not available there. On Linux, `look` and `see --colors` are refused for every target while a limit is set. On Windows, picture items too are read from the picture of their one window.

**Narrowing is free; widening needs you.** A first limit, or one that allows no app the current one does not, is set at once. Anything wider, `--off` included, is set only after a Yes in a box that the engine host shows itself, from its own process, with No as the default button. A client cannot skip the box: the host decides whether a change is wider, so there is no request a client could send that widens the limit without it. With the fake desktop, and where no box can be shown (no desktop, no `zenity` or `kdialog` on Linux), the answer is No. The box's own program cannot be in a limit, so no agent can press its Yes button through DeskHawk: a click on it, or a key while it has the focus, is outside the limit. While the box is open the host runs no step at all, for any client, and the box does not open until a step that is already running has ended, so a key sent just before the box appears cannot land on it.

**The limit outlasts the host.** It is written to the file `limit` in the state folder, next to the stop record, and a new host starts with it. A host with a real engine also obeys a limit in the default state folder, and a change is written to both, so a host started with `DESKHAWK_STATE_DIR` pointing elsewhere is limited too; when both folders hold a limit, only what both allow is allowed. A file that cannot be read or understood allows nothing: `deskhawk status` and every refusal say so, until you set the limit again or, while the host that held the limit runs, the file is put back as it was. A host started on such a file widens only through the box.

**A running host never widens from the file.** The host holds the limit it last accepted: the one on record when it started, each one set with `deskhawk limit`, and each narrower one it finds in the file. It reads the file four times a second and allows only what both the file and the held limit allow. A file made narrower narrows the limit at once, and that narrower limit is then held. A file that is deleted, or edited to allow more, does not widen the limit: the host writes the held limit back to it and writes one `"limit":"restored"` line to the audit log for each such change. A file that cannot be read is left as it is and allows nothing; put back as it was, it works again. Only a Yes in the question box widens the limit of a running host.

**Two hosts share the default folder.** A widening approved through the box of one host does not reach another host that is running: that host keeps its held limit, and since it finds the default folder's file wider than that, it writes its own limit back there, which then narrows the first host too. Approve a widening through each running host, or restart the other host after the change.

**What it does not cover.**

- **Files in the state folder.** A program running as you can edit or delete the `limit` file. A running host does not widen from that: it writes its held limit back and logs it. But a host that is stopped and started again after the file was deleted starts with no limit, because the engine cannot tell a deleted file from no limit, and a host started while the file is wider starts with that. The file is not a lock against a program running as you. The skill tells agents never to touch those files.
- **An agent with a shell.** It can start an engine host of its own with other environment variables: another state folder, another default folder (`LOCALAPPDATA`), another pipe name. That host reads no limit. This is the same boundary as for the stop: DeskHawk limits what goes through the host you run.
- **Input from outside DeskHawk.** The box is an ordinary window. A program running as you that sends mouse or keyboard input by other means can press Yes, as it can in the resume box.
- **What an allowed app can reach.** The limit knows app names only. Any program whose file is called `notepad.exe` counts as `notepad`, wherever it lies. An allowed terminal, file manager, browser or remote-desktop window reaches everything that app can reach, so allowing one of them gives most of the reach back.
- **Races.** A step is checked just before it runs, real input again right before it goes out, and the engine then acts; inside one `type` or `scroll` the limit is not asked again. Real keys go to whatever has the focus at the instant of each keystroke, and a click goes to whatever window is at the point at that instant, so a window that comes to the front in between can receive them. A last look right before the input goes out narrows this: the window in front (for keys) or at the point (for the mouse) must still be the one that was there when the step began or, on a ref, when it took aim. A window that comes between two steps of one call, while the screen settles after the first, is not noticed. On Windows and macOS a dialog that the app had already put over the control by then can get the click. In the same way a window that comes under the pointer of a `drag` between a check and the move after it can get that one move, and one that takes the keyboard during a `hold` has the key for up to a tenth of a second. A long `type` does not notice a window that takes the keyboard after its input began, with or without an app limit. A `hold` notices one only under an app limit, and only when that window is outside it. On Linux the window list that is asked can be a tenth of a second old.
- **What counts and timing show.** `+N windows outside the limit`, the `+N in other windows` line, the timeline numbers (`#412`) and the number of tracked windows in `status` show that other windows exist and change, though not what they are.
- **Probing with `deskhawk limit`.** A selector that matches no window ends with an error at once; one that matches a window outside the limit opens your question box instead. So the command tells whether some window title contains a text, one answer at a time, and each such answer puts a box in front of you.
- **A batch begun with no limit** runs as one batch: a limit set while it runs holds from the next command. Once a limit is set, each step is checked as it runs, so a narrower limit set during a batch holds for its next step.
- **macOS and Linux** check a point against the window list, which leaves out some windows such as menus and panels. This has not been run on a real Mac or Linux desktop.
- **The pilot** looks at the focused window. Under a limit on Windows it sees that window when it is inside the limit, from the capture of that window alone; otherwise it cannot see.
- **What a window capture holds.** It holds what the window itself draws, child windows of other programs that the window hosts included. A CI run with a plain window (Notepad) under a covering window showed nothing of the covering window. Whether a system backdrop that blurs what is behind a window (acrylic) can show blurred parts of other windows in such a capture has not been checked. Where Windows cannot turn off the yellow capture border, it shows around the window on screen while the picture is taken.

## Keys and buttons that are held down

`drag` holds a mouse button for at most five seconds, `hold` a key or a chord for at most ten, and `click --with` holds modifiers during one click. On macOS and Linux a drag, or a hold under an app limit, can end later than that when the system is slow to list the windows, because the time is looked at only in between. No step only presses or only lets go, so an agent cannot leave anything pressed between two commands.

**What that allows.** A drag does what your own does: it moves a window or a slider, selects text, and moves or copies a file that it drops on a folder, often without a question. A held key can do more than a short press, for example in a game or in a program with push-to-talk.

**Everything comes up again.** What a step has pressed is let go when the step ends, however it ends: done, an error, a stop, your own input, the time limit or a fault in the engine. The engine looks for a stop and for your input before every move of a drag and all through a hold. A release that the system does not take is tried again. If that does not help, the reply says that the key or button may still be down; pressing it once yourself frees it, and on Windows the engine goes on trying for about ten minutes, as long as its host runs. An engine host that ends waits for the step first.

**A drag that ends early lets go where it began,** not where the pointer is. A thing that is dropped where it came from normally stays as it was, while a drop at the pointer would land on whatever has just come up there. Only when the start is outside the app limit by then does it let go at the last point that was inside. What a drag did on its way, such as a line in a drawing, stays. A window that covers the start by then gets the release, one outside the app limit only when it covers the pointer too, and a drag that began on a button or a link can count as a click on it, also after a stop.

**Your own keys stay yours.** A modifier you hold down already is neither pressed nor let go. A key that you press while a step holds it comes up when you let go of it.

**One step at a time.** Real input goes out for one step at a time, so a key that one agent holds does not change what another one types. A step of another call waits up to three seconds and is then refused. This holds within one engine host, and a new host can start while one that is ending still holds a key; a step that uses a control's own action, such as `invoke`, does not wait for its turn.

**What remains.** The first key you press while a step holds `ctrl` arrives together with it, because that key press is what ends the hold. If the engine host crashes hard or is ended from outside during a hold or a drag, in Task Manager for example, the key or button stays down until it is pressed once. A click `--with ctrl+shift` or `--with alt+shift` can switch the keyboard layout, as when you press these keys.

## Limits on what an agent can ask for

- **Typing is bounded.** One `type` step holds at most 10000 characters. A longer text is refused before anything is typed; the agent must split it. This holds for every way a step reaches the engine host.
- **Holding is bounded.** A `drag` ends within 5 seconds ([on a slow system later](#keys-and-buttons-that-are-held-down)) and passes at most 8 points on its way, a `hold` lasts at most 10 seconds, and the holds, drags and waits of one call that has a `hold` or a `drag` end within 45 seconds together. A longer one is refused before anything is pressed. This holds for every way a step reaches the engine host. The waits for you and for a turn (up to 6 seconds a step), a `hover` and the quiet time after each step come on top of the 45 seconds.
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

DeskHawk reports these as `no_access`. While one of them is in front, `drag`, `hold` and `click --with` are refused before anything is pressed, because the release would not arrive either. So is a `drag` that starts or ends on such a window.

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
| The stop key stops the engine, and only a Yes in the resume box lifts it | On 2026-12-20 CI jobs on hosted Windows Server 2025, macOS and Ubuntu 22.04 (X11) machines pressed the stop key from outside DeskHawk: `status` showed `stopped (stop key)`, a step was refused, the job's script answered No in the resume box, which kept the stop, then Yes, after which a step ran. No person has pressed it in a test |
| A stop survives an engine restart | Automated test |
| A stop key stop is written to the default folder, and a stop there stops other engines | Automated test with a pretend engine and test folders |
| A host whose stop is not on record does not exit | Automated test |
| The app limit hides and refuses windows of other apps in every command, and survives a host restart | Automated tests with the fake desktop. Run once on Windows 11 on 2026-12-18 with Windows Calculator as the only allowed app: the window list, reading, button presses, a click at a point inside Calculator, a refused click and scroll at a point outside it, a refused `open`, and a second host with its own state folder obeying the limit. CI jobs repeat the refusals on hosted Windows, macOS and Linux machines with a second app open |
| A wider limit needs a Yes; No and no answer change nothing | Automated tests with a stand-in for the box. On 2026-12-18 CI jobs showed the real box on hosted Windows Server 2025, macOS and Ubuntu 22.04 (X11, zenity) machines: the job's script answered No, which kept the limit, then Yes, which removed it. No person has answered it in a test |
| No step runs while the question box is open | Automated test. In the same CI jobs a key press sent through DeskHawk while the real box was open was refused on all three systems |
| A picture taken under a limit shows the one window alone | Automated tests of the rules with the fake desktop. On 2026-12-18 a CI job on a hosted Windows Server 2025 machine put a dark window of another app over Notepad and kept it on top: with no limit `look window Notepad` came back 64% that window's colour; under `deskhawk limit Notepad` it came back 97% white with none of that colour, a region under the covering window was 100% white, and `see --colors` listed Notepad's own colours. One app and one covering window; a window with a blurred (acrylic) backdrop has not been tried. On 2026-12-20 a CI job on a hosted macOS machine put a white TextEdit window over Calculator: with no limit `look window Calculator` came back 84% white; under `deskhawk limit Calculator` it came back 59% black and 37% dark grey, with 1% white |
| A running host keeps its limit when the file is deleted or widened | Automated tests, and one run with the fake desktop: the file was deleted, the limit stayed, the file was written back and one `restored` line was logged |
| A limit file that cannot be read allows nothing | Automated test |
| What `drag`, `hold` and `click --with` press comes up again after the end, an error, a stop, the person's input, the time limit and a fault in the engine | Automated tests with a pretend mouse and keyboard: of the code that all three systems share, and of the macOS and Linux backends. On 2026-12-23 the tests with a real mouse and keyboard were run on Windows 11, on the repository's test windows, and passed, among them a drag, a drag that ends early and lets go where it began, a hold of a chord for its time and a click with a modifier. Not run with a real mouse and keyboard on macOS or Linux |
| Under an app limit, real input is refused when a window outside it has come to its place. A `drag` ends when such a window comes under the pointer, a `hold` when it takes the keyboard | Automated tests with pretend desktops |
| Real input is refused when another window came to its place while the step waited for you or for its turn, or read the window | Automated tests with pretend desktops for macOS and Linux. On Windows only the comparison of the windows is tested, not that it comes last |
| A modifier the person holds down is neither pressed nor let go | Automated test with a pretend keyboard |
| Password values are never read | Automated test |
| `type` over 10000 characters is refused | Automated test |
| `open` refuses network paths, other schemes and scripts | Automated tests of the check for Windows, macOS and Linux. Not run against the shell |
| The pipe refuses other accounts and remote clients | Set when the pipe is created. Not tested from a second account or a second PC |
| The host refuses to run elevated | The decision is unit-tested. Not yet run from an administrator terminal |
| Pause on physical input | Automated test with simulated input. On 2026-12-20 a CI job on a hosted macOS machine had another program post key presses for eight seconds: a key press through DeskHawk was refused with `paused` after its three-second wait, and one sent five seconds after they ended ran. On Windows and Linux the guard ignores input that programs send, so a script cannot stand in for a person there. Not yet confirmed by a person at the keyboard |
| No network connection from the engine or command | Source review: neither depends on a network library |
| macOS and Linux | The checks that need no desktop run in CI on both. Nothing has been run on a real Mac or Linux desktop by anyone yet |

## Reporting a problem

See [SECURITY.md](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md).
