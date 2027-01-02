# Changelog

All notable changes to this project are recorded in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- Windows and Linux with X11: the stop key works when one engine host is stopped and another one runs. One host at a time can have the key there. Up to 0.2.2 a stopped host kept it until its process ended, and a host that started with a stop on record took it when it was free, so a press could stop nothing. Now a host gives the key up as soon as it is stopped, whatever stopped it, and a host that runs without the key tries for it every second (before: every 3 seconds). When a press still reaches a host that is stopped already, that host writes the stop to the default state folder, which stops every host that reads it, and keeps its own reason. The "Stop" in the menu of a stopped host's tray icon does the same. By the code macOS did not have this fault, because every host there sees the key by itself.

## [0.2.2] - 2026-12-25

An app limit now also refuses key shortcuts that the system answers itself. `deskhawk stop` is put on record first, reaches more engine hosts and says when it did not reach one. Of a typed text the audit log holds only the length. **`deskhawk wait` now ends with exit code 1 when its condition was not met, so a script that relied on 0 must be changed.** A window that could not be read no longer counts as one without the control. When you upgrade, run `deskhawk serve --shutdown` once before it (on Windows `install.ps1` does it by itself), and after it install the skill again with `--force`.

### Added

- `deskhawk skill --install gemini` and `--install copilot` write the skill where Gemini CLI and GitHub Copilot CLI read personal skills (`~/.gemini/skills/`, `~/.copilot/skills/`), and with `--prefer` add the one line to that program's own instructions file (`~/.gemini/GEMINI.md`, `~/.copilot/copilot-instructions.md`). `GEMINI_CLI_HOME` and `COPILOT_HOME` are followed as the two programs follow them.
- `deskhawk skill --install agents` writes the skill to `~/.agents/skills/`, the folder that several agent programs share. It has no instructions file, so `--prefer` is refused with it before anything is written.
- Documentation: a page for each of fourteen agent programs with the lines to add, one request to try and what was tested, and an index of them ([agent programs](https://zakky8.github.io/deskhawk/agents.html)).
- `deskhawk status` ends with the line `engine host listens on:`, and with `--json` has the field `host_listens_on`: the path of the engine host's socket. macOS and Linux only. The settings of a sandbox that takes a path need it. The MCP tool `status` is unchanged.
- macOS, opt-in: with `DESKHAWK_MAC_FULL_TREE=on`, `see`, `find` and `wait` ask an Electron app for its full list of controls, with the switch that Electron documents for assistive tools (`AXManualAccessibility`). A step does so too when its window is looked at first because `confirm` is on. Without it such an app can read as nearly empty. DeskHawk asks only the app whose window it reads, once, and only when the app has the switch and does not say that it is on. The first look at such an app waits for the controls, for up to about four seconds. The switch is turned off again when the engine host ends in the normal way, which can also end it for another assistive tool that had turned it on. It is off by default, and `deskhawk status` has a line that says whether it is on. Its automated tests use a pretend desktop; it has not been tried with a real Electron app ([details](https://github.com/zakky8/deskhawk/blob/main/docs/platforms.md#apps-that-show-few-controls)).

### Changed

- Under an app limit, the result of a `key` or `hold` step says when the keyboard is not in a window inside the limit afterwards.
- macOS: the message for the missing Accessibility permission names the entry for your version of macOS: Accessibility up to macOS 26, and Device Control and Data Access on 27.0 to 27.2. From 27.3 on it names Accessibility, warns you never to click Bypass System Protections, points to [the steps for 27.3](https://zakky8.github.io/deskhawk/install.html#mac-permission) on the install page, and says that the entry may be System & App Protection Override, which nobody has checked on a Mac. An error about a permission that is off no longer ends with the hint that the window belongs to a more privileged process. Before, it said Accessibility on every version. `deskhawk status` shows the whole message when more than one permission is missing; before, it cut it after 200 characters. The voice pilot shows up to 300 characters of it, in place of 160. The automated tests of the message also run on a hosted Mac in CI; nobody has reported seeing it on a Mac where the permission is off.
- The audit log holds only the length of a text that a step typed, set or waited for, such as `<12 chars>`, for every field. A single key that can be part of a text, such as `a` or `shift+7`, is `<1 key>` there, also in the `with` of a click; `enter` and `ctrl+s` are still named. What stands in the place of a control's ref or role and is none is a length as well. A window title in a step is cut to 60 characters in every line, and is written as the agent gave it under an app limit too. The line of a `focus`, `menu` or other window step has the id of the window it went on with as a field of its own, `"window"`, because a name can fit several. Before, the log could hold the first 60 characters of such a text, except what went into a password field or one where DeskHawk could not tell, and it named every key. The replies are the same as before, and log files that are there already are not changed.
- `deskhawk wait` ends with exit code 1 when its condition was not met in time, with and without `--json`. Before, it ended with 0, and a script that looked only at the exit code could not tell. **A script that relied on 0 must be changed:** let it take 1 from `wait` as "not met", or read the reply, which is the same as before. A condition that was met still gives 0. The MCP tool `wait` is unchanged: it gives a normal result, not an error, whose text says that the condition was not met.
- `install.ps1` and `install.sh` end by naming a first step that shows DeskHawk at work: `deskhawk demo` on Windows, and on macOS and Linux `deskhawk --fake demo`, on a pretend desktop, because the real demo runs on Windows only. Before, it was `deskhawk status`. The line about the skill comes after it. For a 0.1 version, which has no demo, they print the old line.
- `deskhawk --help` begins with the sentence that the README begins with.
- The messages for a wrong `--install` word and for `--prefer` without a fitting `--install` list the new words.
- macOS and Linux: the folder of the engine host's socket comes from the system and no longer follows `XDG_RUNTIME_DIR` and `TMPDIR`. It is `deskhawk-<user id>` in `/run/user/<user id>` on Linux, or in the user's temporary folder as the system names it on macOS, when that folder is private, and in `/tmp` otherwise. The check of the folder itself is unchanged: a real directory, owned by this user, closed to everyone else. Where the two variables had the system's own values the folder is the same as before. A host of 0.2.1 or older that runs in another folder than the new one (it was started with other values for them, or on Linux without `XDG_RUNTIME_DIR` where `/run/user/<user id>` exists) is not found by the new commands, also not by `serve --shutdown`; only `deskhawk stop` also looks in the folder that its own variables name. End it before the upgrade, with `deskhawk serve --shutdown` where the same values are set. Otherwise close the programs that run its MCP server: by default it ends by itself after ten minutes with no connection and no call. To keep a host apart, use `DESKHAWK_PIPE`, not these variables.
- Linux: a process that was not told its login session (`XDG_SESSION_ID` is not set) uses the engine host of the one session of this user that has one, when no host listens on the name `main`. Before, it started a second host beside it. In every other case the name is the one of before.
- macOS and Linux: `deskhawk stop` asks its own engine host first, as before, and then these other places: the user's own folder also when that one is not private, the folder that `XDG_RUNTIME_DIR` or the temporary folder names for the command itself, and `/tmp`. So it reaches a host of 0.2.0 or 0.2.1 that was started with the same values, and one that started before `/run/user/<user id>` existed. When neither `DESKHAWK_PIPE` nor `XDG_SESSION_ID` is set and no host listens on `main`, it stops the hosts of all sessions of the user. It prints one answer. A folder of another user, or one that is open to others, is never connected to. `deskhawk resume` lifts the stop for its own host only; another one that was stopped stays stopped until it ends.
- macOS and Linux: the refusal of a socket folder says which fault it has: it belongs to another user, it is open to other users (with its mode), or it is not a real folder.

### Fixed

- DeskHawk no longer says that a control is gone when it could not read the window, and no longer lets a search look complete then. Up to 0.2.1, on Windows, macOS and Linux, a wait for a control to be gone (`wait element ... --gone`, and the same wait as a step of `act`) could be met when the app did not answer, and `find` over all windows passed over such a window without a word. Now such a wait is not met and ends at its timeout, with and without an app limit. `find` names each window that it could not search, or not whole, and says why; with `--json` and in the MCP tool's data they are in the field `unread`, which is there only when there is such a window. **A script that waits for a control to be gone from a window that DeskHawk can never read, or never whole (more than 5,000 elements, or on macOS and Linux more than 120 levels deep), now gets "not met"** where it got "gone" before. A wait for a window to be closed (`wait window ... --gone`) is not met while macOS or Linux gives no list of windows, and on macOS also while a window without a title belongs to an app that does not tell its windows (without an app limit; under a limit such a window is not considered). On Windows a window without controls, which DeskHawk reads by its picture, can still count as not having the control while that picture is being read for the first time. Under an app limit, a hung window that was never listed before can also leave a `--window "*"` wait for "gone" met.
- An app limit now also refuses key chords that the system answers itself, for `key`, `hold` and `click --with`: on Windows every chord with the Windows key, Alt+Tab, Alt+Space, Alt+Esc, Ctrl+Esc, Ctrl+Shift+Esc and Ctrl+Alt+Delete, and the like on macOS and Linux ([the lists](docs/safety.md#the-app-limit)). Up to 0.2.1 only the window in front was checked, so with an allowed app in front `key win+e` was sent, although `open` of a file manager was refused. The refusal has the code `out_of_scope`. A `key` or `hold` step with a modifier key alone (Shift, Ctrl, Alt) is refused under a limit as well, because with Sticky Keys on it can act together with the key of a later step. Some shortcuts of the allowed app are lost under a limit, such as Ctrl+F5 on Linux; the page names them. Without a limit nothing changes. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. The lists come mostly from the systems' documentation; on hosted desktops three chords on each system were refused in `key` steps; of what they do with no limit, only Windows+R was tried there ([what was tested](docs/safety.md#what-has-been-checked)).
- A program that starts DeskHawk with a temporary folder of its own, or without `XDG_RUNTIME_DIR`, no longer makes a door look for the engine host in another place than the host listens, which started a second host or, where none could start, ended with exit code 3. On 2026-12-24, on Ubuntu 24.04 with the fake desktop and no model, the MCP server of GitHub Copilot CLI 1.0.129 connected with the plain entry in the case that had failed, and an MCP server that Codex 0.180.0 started reached the host of a terminal's session.
- macOS and Linux: when the system does not permit the connection to the engine host, which is usually what a sandbox around the command does, the message says so and names the socket. It no longer tells you to run `deskhawk serve`, which cannot help there. The exit code is 3 as before.
- `deskhawk stop` puts the stop on record before it asks any engine host, also when one runs. It waits for the disk half a second at most before it asks the first host, and when the system has no thread for the writing, the stop is written last, after the hosts were asked. Up to 0.2.1 it left no trace when its host could not be reached or cut it off.
- `deskhawk stop` ends with exit code 0 only when every place where it found a host answered that the engine is stopped, and the stop is on record. When a place cannot be asked, does not answer in time or answers anything else, the exit code is 3, and stderr names the first such place and says whether the stop is on record. When only the record is missing, stderr says why and the exit code is 1; when a place could not be asked as well, or writing the record did not come to an end, it is 3. Up to 0.2.1 any answer counted, also an empty one from another program, and exit code 0 did not say that the stop was on record.
- `deskhawk stop` that finds nobody says `no engine host was found`. Up to 0.2.1 it said `no engine host is running`, which it cannot know: a host under another name can run. A script that looks for the old words must be changed. When `DESKHAWK_STATE_DIR` names a folder for the command that is not the default one, one line on stderr says that a running host looks for a stop in the default folder, so that one that was not found may go on. The command does not write the stop there as well.
- `deskhawk serve --shutdown` and `deskhawk resume` wait only for the engine host that they asked to end. Without `XDG_SESSION_ID` they could wait 65 seconds for the host of a login session and then report a failure.
- macOS and Linux: when the system does not let a command look at the user's own folder, as in some sandboxes, that is said. Before, the command took `/tmp`, and could say that no host runs or start a second one.
- An engine host no longer hands `DESKHAWK_PIPE` on to the programs that it opens. In a terminal that it had opened, `deskhawk --fake`, which is for the pretend desktop, reached that host and with it the real desktop. A command typed there now looks for its engine host as in any other terminal, `deskhawk stop` too. The automated tests check that a program which a host process starts does not get the variable (macOS and Linux), and that a command which starts a host under the default name tells it that name as an argument and not in the variable (Linux). They use no real app, and there is none for Windows.
- `deskhawk stop` no longer waits for ever for an engine host that does not answer, for example a frozen one, or for another program that has a socket in one of the folders it looks in. It takes about 10 seconds at most: 5 for its own host, and then 5 for all other places together. A place that does not even take a connection does not keep it from the others, and a disk that does not take the record does not keep it from the hosts. In one case there is no limit: when the system starts no thread at all and the disk hangs too. Then stderr has said that the stop is not on record yet. When it ends with exit code 3 on a real desktop, its last line says what the person can do. It names the stop key only where a press can still help, with the words "if it is active" when the command cannot know that. On Wayland there is no stop key. On Windows and Linux, when the command's own host has stopped and holds the key, a press reaches no other host. In both cases the line names no key and says to use the stop command again or the stop tool. On 2026-12-24, on Ubuntu 24.04 with a virtual X11 desktop, a real engine host that was frozen during the stop obeyed the record in the default state folder when it ran again; no log of that run is published. The automated tests of the time limits run in CI on Windows, macOS and Linux, on GitHub's hosted machines, with stand-ins for a silent host; the ones that run the whole program are for macOS and Linux. On 2026-12-25 runs on GitHub's hosted machines froze a real engine host during a stop. The command ended with exit code 3 after 5 to 6 seconds, and the host obeyed the record when it ran again: [Windows](https://github.com/zakky8/deskhawk/actions/runs/51701074695), [macOS](https://github.com/zakky8/deskhawk/actions/runs/51701070829), [Linux, X11 and Wayland](https://github.com/zakky8/deskhawk/actions/runs/51703683674). Those runs were made from the branch of this change, before it was merged. The second 5 seconds, for all other places, have run only in the automated tests.
- The reply to a stop no longer ends with `warning: the stop is not on record (it has not been written yet)` when the stop is on record. The engine host made its reply before it wrote and checked its record. Now it does that first, so the warning comes only when the stop cannot be recorded.
- `deskhawk resume` says how it is with the fresh engine host. When a `deskhawk stop` came while the host was replaced, the reply begins with `stopped again` and gives the reason; up to 0.2.1 it said `resumed`. Such a reply does not mention the stop key, because nothing can act then. When the fresh host is ready to act and has no stop key, or does not tell, the reply says that. On Wayland it says that there is no stop key. The exit code is 0 in all these cases.
- `deskhawk serve --shutdown` no longer says that the engine host has exited when it cannot see the host's process, as from some sandboxes. It then says so and ends with exit code 1. On Linux it also waits for the threads that the process still has after its first one has ended.
- Linux with X11: the engine watches for your input before it tries to take the stop key, which can take 2 seconds, so what you do meanwhile counts for the pause too.
- On Wayland, `deskhawk status` and `deskhawk serve` no longer say that another program holds the stop key. No program can take such a key there. The line now is `stop key: not available on Wayland; use deskhawk stop or the stop tool`.
- An engine host that has no stop key no longer stays without it for good. Up to 0.2.1 a host tried to take the key once, at its start. After a Yes to `deskhawk resume` the fresh host could come up without it on Windows and then had none until it ended; `deskhawk status` said that another program holds the key, which was the old host. This showed in three runs on GitHub's hosted Windows machines on 2026-12-25: in one of the three fresh hosts that were asked in each of two runs ([first](https://github.com/zakky8/deskhawk/actions/runs/51710863288), [second](https://github.com/zakky8/deskhawk/actions/runs/51711975644)), and in one of four in a [third](https://github.com/zakky8/deskhawk/actions/runs/51720151588). The old host gives up its pipe before the key, and `resume` waited for the pipe only. Now `resume` and `deskhawk serve --shutdown` also wait for the old process to end, 20 seconds at most. A host that finds the key held tries again for 2 seconds while it starts, and then every 3 seconds for as long as it runs and is not stopped. A host that is stopped while it runs no longer tries; one that starts with a stop on record still takes a free key. For a host that runs, `deskhawk status` shows how it is at that moment, and says that another program or another DeskHawk engine host holds the key. On Linux with X11 the code had the same fault and has the same fix; no run showed the fault there. By the code macOS was not affected, because a host there does not take the key away from others. With the fix, all four hosts that `resume` started on each system had the key in the desktop runs of 2026-12-25: [Windows](https://github.com/zakky8/deskhawk/actions/runs/51719206994), [macOS](https://github.com/zakky8/deskhawk/actions/runs/51719207022) (second attempt; the first got no machine) and [Linux with X11](https://github.com/zakky8/deskhawk/actions/runs/51719206895). With the later tries, one press of the key stopped a host that `resume` had started on each system, and on Windows and X11 also a host that had started while the key was held: [Windows](https://github.com/zakky8/deskhawk/actions/runs/51744572000), [macOS](https://github.com/zakky8/deskhawk/actions/runs/51744572028) (third attempt: the first got no machine, the second failed once in another case, the stop while a step types, and passed on a re-run without a code change) and [Linux with X11](https://github.com/zakky8/deskhawk/actions/runs/51744572052). The press was made by software; no person has pressed the key.
- A command no longer reads a line without end from the program at the engine host's place, which could fill the memory. The greeting and the answer to `deskhawk stop` may have 4 MiB, and every other answer to a command 512 MiB. `deskhawk mcp` passes on lines of up to 64 MiB; the largest real one is a picture of 2048 by 2048 pixels, with about 17 MB. A longer line ends the program with a message that names the limit; `deskhawk mcp` then has exit code 3.
- `deskhawk --fake pilot` no longer starts the voice pilot on the real desktop. `--fake`, the switch for the built-in pretend desktop, was dropped without a word when it stood before `pilot`. Now the command starts nothing, says so in one line and exits with code 2. For the pilot's own pretend desktop, put `--desktop fake` after the word, with the pilot's other options, for example `deskhawk pilot --backend mock --text --desktop fake`.
- `--fake` right after an option that takes a value, as in `deskhawk --client --fake status` with the name forgotten, is a mistake with exit code 2. Before, options such as `--client`, `--changes` and `--window` took it as their value, and the command went to the real desktop. This holds for every option of every command. A text or a window that a step or a condition takes is still taken as written, so `deskhawk act type --fake` types that word on the real desktop: put `--fake` first. The words after `pilot` are read by the pilot itself, which now refuses `--fake` in the place of a value too, as in `deskhawk pilot --backend mock --client --fake`. Before, its `--client`, `--goal` and `--model` took it as their value, and the pilot worked on the real desktop unless `--desktop fake` was there as well.
- `install.ps1` leaves what is in your user `PATH` as it is and only adds its folder at the end. The kind of the value, plain or expanding, stays too. Before, it wrote names such as `%USERPROFILE%` back as fixed folders, dropped empty parts, and stored the value as a kind in which Windows does not replace such names. It also finds its folder there when it is written with such a name that Windows replaces, or with a backslash at the end, and does not add it twice. What an earlier version wrote back is not undone.
- `install.ps1 -Dir` takes a folder with a name such as `%LOCALAPPDATA%` in it, and `DESKHAWK_INSTALL_DIR` too: the name is replaced by the folder it stands for. Before, the programs went into a folder that was literally called `%LOCALAPPDATA%`.
- macOS and Linux: DeskHawk now writes its log and settings so that other users of the computer cannot read them. Before, the umask decided, and with the common 022 they could if they could open the folders above. Now a new folder has mode 700 and a new file mode 600 from the start. DeskHawk's own folder and the files in it that have wider rights lose them when DeskHawk next writes them; a folder of yours that `DESKHAWK_STATE_DIR` or `DESKHAWK_AUDIT_DIR` names keeps its rights. The log is not written when its place is taken by a symbolic link, a named pipe or anything else that is not a regular file; a named pipe there could hold the engine host for ever. In the place of a settings file or the list of questions, a link is replaced and not followed. On Windows the rights stay those of your user folder. See [docs/privacy.md](docs/privacy.md#what-it-keeps-on-your-pc), also for what this does not cover, such as older files in a folder that you named yourself or a disk that keeps no modes. The tests of this run on Linux and macOS in CI, on GitHub's hosted machines.
- macOS and Linux: a named pipe in the place of a file that DeskHawk reads or locks no longer makes a command wait for ever. This is about the stop record, the app limit, the lock file of the engine host, the consent of the voice pilot and the files that `deskhawk skill` edits. The engine host does not start on such a lock file, and `deskhawk serve` says why.
- Only a regular file of at most 64 KiB, or a link to one, is read as the stop record or the app limit. Anything else in its place counts as a stop, or as a limit that allows nothing. So does something in the place of the state folder that cannot be used as a folder, and on Windows a state folder on a drive or network share that is not there; the question before a risky press is on then too. A state folder that was never made is still no stop and no limit. Before, a link that leads to nothing in the place of the limit or of that folder was no limit, in the place of the folder also no stop, and on Windows a file in the place of the folder, or a missing drive or share, was neither.
- Windows: the log and the list of questions are no longer written through a link in their place. A link in the place of the list is replaced by a file, and with a link in the place of the log nothing is logged and DeskHawk says so once. Before, the file that the link led to was written: the log added its lines to it, and the list of questions replaced what it held.
- A wider limit is not written through a link in the place of the limit that 0.1.6 or older left. The limit stays as it is then, and the reply says so. Before, what the link led to was replaced.
- `deskhawk act --json FILE` reads no further than its bound of 1 MiB. Before, it read the whole file first.

### Known

- The scripts of the three desktop workflows call `deskhawk stop` against the real engine on GitHub's hosted machines, and look for typed text in the audit log. What each of them checks, and what is left out on Wayland, is on the [status page](docs/status.md#the-stop-command-and-the-audit-log-on-hosted-desktops).
- With Codex's default sandbox on Linux a `deskhawk` command cannot reach the engine host, and that includes `deskhawk stop`, which now also tries to put the stop on record; with default settings that sandbox does not let it (`Read-only file system`). The sandbox refused all three connections to a socket file that were tried, and DeskHawk does not go around a sandbox. What to do is on the Codex page.
- A process that was told its login session still does not look for a host on the name `main`. When a program that leaves `XDG_SESSION_ID` out starts the host first and a terminal comes second, the terminal would start a second host by the rules for the socket's name, as before; this was not run.
- A host that an MCP server starts gets only the variables that the agent program handed to the server. Whether a host that Codex's server starts sees a Linux desktop is not tested.
- The new place of the socket folder ran on Ubuntu 24.04 with the fake desktop. The code of `main` at commit `176d424` also ran with real apps on GitHub's hosted machines: the workflow "macOS desktop" passed with the system Calculator on 2026-12-25 ([run](https://github.com/zakky8/deskhawk/actions/runs/51687443047)), and the workflow "Linux desktop" passed with a GTK app on X11 and with one on Wayland on 2026-12-24 ([run](https://github.com/zakky8/deskhawk/actions/runs/51687442915)). The socket was in a folder under the system's temporary folder for the user on macOS and under `/run/user/<user id>` on Linux, also on Wayland, where the run's script had set `XDG_RUNTIME_DIR` to a new folder ([script](https://github.com/zakky8/deskhawk/blob/main/.github/scripts/linux-wayland.sh)). Those runs did not call `deskhawk stop` (the stop tried there was the stop key), did not change `TMPDIR` on macOS and did not cover the rule about `XDG_SESSION_ID`. With the fake desktop, two temporary folders led to one host ([record](https://github.com/zakky8/deskhawk/blob/main/records/2026-12-24-agent-programs-linux.md)). That record is of a build at commit `46676e8`, which is not in the history of this code; [what has changed since](https://github.com/zakky8/deskhawk/blob/main/docs/agents.md#the-programs) is on the page about agent programs. A stop of a host whose socket is in another folder has automatic tests with that desktop, and no run is on record.
- `deskhawk stop` does not find a host of 0.2.0 or 0.2.1 in a folder that only other values of `TMPDIR` or `XDG_RUNTIME_DIR` than its own name. It also does not ask a host of another name: with `XDG_SESSION_ID` set it asks that session's host and not one on `main`, and without it, where a host listens on `main`, only that one. Such a host still stops when it has a real engine, because it reads the default state folder all the time and the stop is on record there. That does not help when `DESKHAWK_STATE_DIR` names another folder for the command: a host that runs looks for a stop only in the default one. stderr says so then.
- When another user has made `/tmp/deskhawk-<user id>` and the system has no private folder for the user, every command refuses to use it and says why. Up to 0.2.1 a private folder that `XDG_RUNTIME_DIR` named was used there. No variable is followed again for that; the other user's folder has to be removed.
- The socket's folder can change while a host runs: a host that was started by cron or through `su` is in `/tmp` and a later login makes `/run/user/<user id>`, or the last logout removes `/run/user/<user id>` and the socket in it. Other commands can then start a second host. `deskhawk stop` still finds the first one in `/tmp`, but not one whose socket was removed.

## [0.2.1] - 2026-12-24

You can have DeskHawk ask you before a press that by its name sends, deletes, pays or publishes something. This is off until you turn it on. Five faults of the MCP server are fixed.

### Updating from 0.2.0

- Run `deskhawk serve --shutdown` once, so that the engine host of the old version ends. It does not know `deskhawk confirm`. `install.ps1` does it by itself.
- Run `deskhawk skill --install claude --force` (or `codex`) for the new skill file. `--force` replaces a file that you have edited.

### Added

- `deskhawk confirm on`: a step that would press a control whose name says that it sends, deletes, pays or publishes something runs only after a Yes from the person at the PC in a box that shows the name and the window. It is off until it is turned on, and turning it off needs a Yes too. It goes by names in ten languages and cannot catch everything: not a button without a name, a click on a picture item, a drag onto a control, Enter in a text field, or Enter on an item of an open menu. In a window that is too large to be read whole, clicks and some other steps are refused while it is on. Every risky press is refused for 30 seconds after a No or no answer, and any after four questions in a minute. See [docs/safety.md](docs/safety.md#the-question-before-a-risky-press). It has been tested with the fake desktop and a stand-in for the box. On a real desktop it has run only in a CI job on Windows, with one button of the project's own test window.
- The skill tells an agent to do what a `not pressed` reply says, and never to turn this question off.
- While it is on, `deskhawk status` has the line `asks first:`, and with `--json` the field `confirm`. The audit log gets a line for each question and for each change of the setting.

### Fixed

- `deskhawk mcp`, five places where it did not follow the protocol. A client can notice them:
  - A request that was not run, for example because too many were waiting, has the error code -31010 and no longer -32010, which is in a range that the protocol keeps for itself.
  - An error for a message whose id cannot be read has no `id`. Before, it was null.
  - An id must be a string or an integer. A number such as 1.5 is refused.
  - Tool arguments that are not an object are the protocol error -32602.
  - A request that is broken or longer than 4 MiB is answered under its own id when that can be read.
- macOS: a window that is nested deeper than 120 levels is marked as read only in part, as on Linux. Before, what lay deeper was left out without a word. Not run on a Mac.

### For programs that use the crates

- `Bounds` has the new method `item`, for the item that a `menu` step presses. Bounds that do not implement it allow no such press.
- `Bounds` has the new method `keys_held`, asked while a `hold` keeps its keys down. Bounds that do not implement it are asked `keyboard` then, as before.
- On Linux without a mouse to use, a `click` on a ref is done with the control's own action. `Bounds::step` is now asked about that `select` or `invoke`, not about the click.
- `menu::Menus` has the new method `may_press`, which every implementation must have.
- `deskhawk-core` has the module `risk`: `risk_of` tells from the role and the name of a control and the title of its window whether a press on it sends, deletes, pays or publishes something.
- `deskhawk-core` has the module `marks`: `is_mark` and `unseen` tell characters that are drawn on another one, and those that draw nothing.

### Known and not fixed

- Windows: right after a step opens a slow dialog, the next read can answer `timeout`. Try again a moment later: it can work once the app has answered the read before. 0.1.6 and 0.2.0 have the same rule. See [docs/platforms.md](docs/platforms.md#windows).
- With `deskhawk confirm on`, Enter or Space on an item of an open menu can go out without a question, most often on Windows. On macOS and Linux a control that did not answer while its window was read can be pressed without one.
- With it on, clicks are refused in a window of more than 5,000 elements, also where nothing risky is there. `invoke` works.
- With it on, the time of a call is not checked again for a step after the Yes to it. So a risky `menu`, or a risky `drag` or `hold` after a window step or a `menu`, can run after the 45 seconds of its call. An app that has stopped waiting by then may send the press again; a second press on that control needs another Yes while it still has a risky name, but an Enter that goes to a text field by then is not asked about.

### Tested

- Automated tests on Windows 11 on 2026-12-24, all without a window on the screen: the engine host and the command line with the fake desktop, and the parts for macOS and Linux with pretend desktops.
- The official MCP client for Python, on Linux only, with the five fixes before they were joined with the code of 0.2.0.
- The question before a risky press, on 2026-12-24 in a CI job on a hosted Windows desktop: `invoke` on the button `Delete` of the project's own test window. After a No the button was not pressed, after a Yes it was. A script answered the box. Not run on a real desktop: a press in a real program, a click on a point, a key, a menu, a drag, and anything of it on macOS or Linux. No person has seen the box.

## [0.2.0] - 2026-12-24

Agents can place windows, use menu bars, paste long texts, list and open installed programs and read the clipboard after a Yes. On Windows the person at the PC sees each step on the screen. There is an optional MCP server for apps without a shell. Several safety faults are fixed.

### Updating from 0.1.6

What you do once:

- Run `deskhawk serve --shutdown`, so that the engine host of the old version ends. `install.ps1` does it by itself.
- Run `deskhawk skill --install claude --force` (or `codex`) for the new skill file. `--force` replaces a file that you have edited.
- Update `deskhawk` and `deskhawk-pilot` together.

What behaves differently:

- Windows: the stop record, the app limit and the audit log are in `%USERPROFILE%\.deskhawk` (see "Security" below). A script of yours that names the old path needs the new one. The voice pilot asks for your consent once more.
- Windows and Linux with X11: a `scroll` that uses the control's own scrolling waits for the person like all real input, for up to three seconds, and is then `refused` with `paused`. Before, it ran at once. It still runs at once on an X server without XInput 2.1, where the person's input cannot be seen.
- `deskhawk limit`, `deskhawk resume`: when no question box could be shown, the reply says that the person was not asked and why. Before, that read as a No.
- `deskhawk limit`: a wider limit is refused while the engine is stopped, while the person uses the PC for longer than three seconds, and when a running step does not end within three seconds. Some names are refused that were taken before: with invisible characters, characters that change the direction of the text, signs that look like a double quote, two single quotes or accents side by side.
- A step that was cut short is `failed` in more cases where it was `refused`, which means that nothing ran.
- `open` answers `not_found` where it said `os`. On Windows and macOS a file or folder needs its full path.
- `deskhawk bench`: the numbers do not compare with those of 0.1.6.

### Added

Commands and steps:

- `deskhawk demo` shows DeskHawk at work without an agent: it opens Windows Calculator, works out 12 * 12 with real key presses, reads the result and prints the command for each step. It types only into a Calculator window that opened after it asked for one and that shows 0, and it closes nothing. Windows only. It ran to the end on one Windows 11 PC, in an earlier copy of this code. See [docs/status.md](docs/status.md#demo).
- The step `paste <text> [--into <ref>]` puts a text of up to 100,000 characters into a field over the clipboard, for long or non-Latin text. Its text stays on the clipboard until the field has shown it for 0.4 seconds, so that a field that changes by itself does not get your old clipboard content. The step is refused when the old content could not be put back whole. Otherwise that content is put back however the step ends, unless the engine host itself is ended by force. While another program keeps the clipboard busy this is tried for up to ten seconds on Windows, and three times in a row on macOS; when it fails the reply says so, and the content is lost. It is `confirmed` only when the field's own text shows what was pasted. See "The clipboard" in `docs/safety.md`.
- `deskhawk clipboard` prints the text on the clipboard once, after a Yes from the person at the PC in a box that closes as a No after 30 seconds. Content marked as not for clipboard history or viewers is not read, nor on Windows a text of more than 64 MiB. When the program that asked has left or cancelled before the box opens, the question is not put, logged or counted; when it leaves while the box is open, nothing is read.
- `deskhawk apps [TEXT]` lists the installed programs by their display names, under an app limit only those inside it. On Windows it leaves out entries that lead straight to a document, a script, an address or a network drive.
- `open` also takes such a display name. Two programs with one name are an error that lists both.
- `deskhawk displays` lists the monitors with number, rectangle and scale, and `look screen N` looks at one of them, with `--out` for a picture. The skill pre-approves `deskhawk displays`.
- Steps that place one window: `move <window> X,Y`, `resize <window> WxH`, `maximize`, `minimize` and `restore`. The result gives the state and the rectangle before and after. At least 120 x 24 points of the title bar stay on a monitor; otherwise the step is refused and names the nearest value that is allowed. `minimize` says when it hid the last window of a program.
- The step `menu <window> "File" "Save As..."` opens a path of the window's menu bar through the items' own actions and presses the last item, at most 5 levels deep. The last item is pressed within 5 seconds or not at all. A disabled item, an item that is known to close the window or a tab, an item whose shortcut cannot be told, and one of two equal names are refused, and the menus are closed again. On Windows a check mark that changes in a classic menu bar makes the step `confirmed`, and the system's own Close command is known by its number, whatever the item is called.
- The window steps and `menu` are refused like real input: while the person uses the mouse or keyboard or holds a mouse button down, after a stop, and outside the app limit. On Linux they need X11.
- What has run of these: on Windows 11 the window steps, `menu`, `displays`, `look screen N` and `paste`, on the project's own test window and in an earlier copy of this code; on Linux all but `paste`, `clipboard` and `apps`, on virtual displays; nothing on macOS. Opening a program by its display name and the clipboard question have not been run for real. `move`, `menu` and the rest are not part of the desktop jobs on GitHub. See [docs/status.md](docs/status.md#monitors-windows-and-menus).

For apps without a shell:

- `deskhawk mcp`: an optional MCP server on standard input and output, for apps that cannot run commands. The commands and the skill stay the first choice, because they cost fewer tokens. It is a proxy to the engine host and has eleven tools: `see`, `windows`, `find`, `act`, `wait`, `look`, `apps`, `clipboard`, `status`, `limit` and `stop`. `clipboard` asks the person before every reading; `limit` narrows the app limit at once and asks the person for anything wider; `stop` takes effect also while another call runs; no tool resumes. The tool list and the instructions are 8,929 bytes. It is the cargo feature `mcp`, now on by default; `--no-default-features --features engine` builds without it. No real MCP app has been tried with it. See `docs/mcp.md`.

What the person sees:

- Presence: on Windows the person at the PC sees what an agent does. A badge at the top of the screen says who is acting, what the step does, how it ended, with the reason or the value that was read back, and how to stop; DeskHawk's own pointer goes to each target, with a ring at the moment a click goes out; an outline with a sign marks the control and how the step ended; key caps show chords; a tray icon stays while the engine host runs, with "Stop" in its menu. `move`, `resize`, `maximize`, `minimize` and `restore` have an outline around the window; `menu` shows the path that is chosen, of a long one the first and the last name, and marks the item that is pressed. After a stop the badge says how to resume, also once, for about 10 seconds, when an engine host starts while a stop is on record. See `docs/presence.md`.
- Presence never shows the text of a `type`, `set` or `paste` step as it was sent, nor what is on the clipboard. A value is shown only once it was read back from the field, after a `paste` only when it is confirmed without any warning, and never for a password field or a field whose name says that it holds a secret, in English or with a common word for a password in German, Spanish, French, Portuguese or Dutch. Keys in a password field, single character keys and full paths or addresses are not shown. Signs in names from other programs that look like a quote are replaced.
- `DESKHAWK_PRESENCE` and `deskhawk serve --presence`: `on` (the default), `off`, or `record`, which screen recordings show too. `DESKHAWK_PACE` and `--pace`: `fast` (the default: no step waits for the pointer; looking up what to show takes about 1 ms, and about 40 ms at most when an app is slow to answer), `follow` or `slow` (a step waits for at most 250 or 1,200 ms, and looks at everything it relies on after that).
- `deskhawk status` has a line, and with `--json` a field, `presence`. It also says when Windows does not leave DeskHawk's windows out of screen capture (`presence_in_capture`), and when the drawing of presence has stopped working (`"presence_alive": false`); the host then writes one warning and one line in the audit log. Steps go on and none waits for the pointer any more.

Records, measurements and pages:

- The audit log names the caller: each line about a step, the app limit or the clipboard has a field `client` with the name given by `--client`, or by an MCP app as its `clientInfo.name`; `null` without one. It also gets a line at every start of an engine host, with its presence mode, and one for every question about reading the clipboard, with the answer, after a Yes whether the text was read or why not, and without the text. The line about a question for a wider limit says whether the caller had left (`caller_left`).
- `deskhawk status` names the state folder, with `--json` as `state_dir`. It and the audit log folder are shown as the system resolves them, links and redirections followed.
- `deskhawk bench` times `see` also after a pause of 150 ms before each call, and every element of the focused window, and it names the first call of each row apart from the rest. With `--json`, which it took and ignored before, it prints one JSON object.
- The Windows programs carry the DeskHawk icon and their version details: product name, description, version and copyright. The build writes them itself and needs no further tool; on other systems nothing changes.
- The skill tells the agent to ask the person before it sends, deletes, buys, closes unsaved work or types into a terminal, and names the app limit.
- `docs/privacy.md`: what DeskHawk sends over the network, what it keeps on the PC and how to delete it, and what the voice pilot sends.
- CI builds the documentation site as GitHub Pages does and fails on a page without exactly one main heading or a title, and on a broken internal link.

### Changed

- A `scroll` that uses the control's own scrolling waits for the person and for its turn on Windows and Linux, as the wheel does. On Wayland and on an X server without XInput 2.1, where the person's input cannot be seen, it does not wait for the person.
- A `menu` step reads the item again after it was held up, and does not press it when it changed.
- The Windows programs of a release hold the C runtime themselves, so they start on a PC without Microsoft's Visual C++ runtime. The release build fails if one of them needs it again.
- The reply of `deskhawk limit` marks window titles as untrusted screen data and shows an app given by name as `app "NAME"`. App names stand in quotes there, in `deskhawk status` and in a refusal by the limit. The refusal says that only the person at the PC can widen the limit; an agent can narrow it.
- The box that asks about a wider limit puts every app name in quotes, each new one on a line of its own, and lists all apps that would be allowed afterwards and those that would no longer be. One request can name at most 32 apps and add at most ten to a limit. On Windows the whole box is kept small enough for a screen of 1366 by 768 at 100% and one of 1920 by 1080 at 150%: long lists of the apps allowed now, and of those no longer allowed, are shortened to the first names and a count, and a request whose names are too long together is refused.
- A connection to the engine host can have at most 64 requests, of 4 MiB together, waiting behind a running call, and 16 open subscriptions; more are answered with an error. One request can be 4 MiB long; before, 8 MiB. An `act`, a limit or a clipboard request that still waits when its caller leaves is not run, a limit request also when it waits behind another caller's question box.
- A stop ends a running `wait` of an MCP app, normally within a second. Under an app limit it ends a `wait-for` step within about half a second; before, that ran until its time was up. The command `deskhawk wait` goes on as before.
- `deskhawk bench`: median, minimum and maximum no longer include the first call, so they do not compare with those of 0.1.6.
- The pilot draws no pointer of its own while the engine host shows one, and asks again after every new connection to a host. When a host that shows one takes over, the pilot hides its own. A 0.1.6 pilot does not ask, so with a newer host two pointers show.
- With presence on, a step on Windows that names a point on no screen is refused before it begins, with the same error as before. The wait for the person is three seconds in all, and with a pace of `follow` or `slow` the wait for the turn is longer by the time a step can be held up.
- Every left `click` on a ref without `--with`, single, double or triple and in any app on Windows, now asks the app one more question, which toolkit the control belongs to (not for picture items, which have no control, and not in DeskHawk's own windows): on a native button in a test window that made no measurable difference (median about 184 ms before and 183 ms after, with the time a step waits for its effect). In Chromium content a click on a control at its right place took about 35 ms longer than one on a native button. A control that cannot take the focus pays for the question too: as much when it is at its place, and at least about 100 ms when it is not. One that was corrected (see "Fixed") took about 230 ms longer, one whose place did not change about 345 ms, and one that went to the page and back about 440 ms. The slowest ordinary case, a control that has the focus and whose place does not change, takes at least about half a second longer. A slow app takes longer still, up to about 9 seconds for a correction, and `DESKHAWK_PACE` can hold a corrected click up twice. In an app that takes more than about half a second for each answer, such a click can now fail with `timeout` where 0.1.6 sent it, because this question and the one for the place have one second together, which the place had alone.
- `open` reports `not_found` when there is nothing of that name: on Windows in place of `os`, and on Linux, for a plain word or a full path, at once and without starting `xdg-open`.
- What a step has to say is cut at 300 characters instead of 200, on its line and in the JSON, so that an error can name two programs. The window steps and `menu` have 800 characters for it, so that `menu` can list what a menu holds.
- The documentation site loads no script from another site any more. The link marks beside headings are gone with it.
- The docs and source comments about macOS and Linux say what has run: unit tests and one calculator app in CI on hosted machines, for Linux also more programs on virtual displays, and no person's own desktop yet.

### Fixed

- On Windows a left `click` on a ref in a Chromium-based browser or app goes to the right place in more cases when the app reports the control at a wrong one, as seen after a page scrolled. The window is asked what is at the place. When it is not the control, the control gets the keyboard focus, or loses it to its page and gets it back, and its place is read again. A click on a control that was reported outside its window used to be refused; it now works when the focus makes the app report the right place. The place is not corrected when the control cannot take the focus, when it has the focus and no page above it that can take it was found in time, when the app limit does not allow the move, when it is a button of the title bar, when the app does not answer in time, when a fixed panel covers the control after a scroll, when the place does not change, in DeskHawk's own windows, when a key is held with `--with`, or when the app is not based on Chromium. When the app says that something else is at the place, the click still goes out. The detail says so only after the focus was moved; where it could not be moved, the detail says nothing. A place that was outside the window at first and is inside the control's own window when it is read last gets the click also when no focus was moved. A click can now also end without being sent: as `failed` when the app answers a call that moves the focus, or the search for the control's page, too late, when it answers the call that gives the focus to the page with an error, or when the control cannot be read again, and as `refused` when the app opens a window over the control, or in front of it, after the focus moved. As before, a window of the app that opens over the control while the step takes aim gets no click, and while you hold a mouse button nothing is clicked and no focus is moved.
- An app with capitals in its name, such as `My Notes`, can be put in an app limit on Linux. The limit was set, and then hid that app like all others.
- Linux: an app that stops answering keeps its windows, and their numbers, in `windows` for as long as it takes. While another app was slow to answer they were gone after three seconds and came back with new numbers.
- Linux (X11): in a program made with GTK 4, a step with the mouse on a ref reaches that control or is refused. It used to go to the corner of the window and could press another control. Only GTK 4.4 to 4.12 tell right places. With 4.14 and later, which the current desktops have, every click on a ref is refused; `invoke`, `set`, `toggle`, `select`, the keyboard and `click X,Y` work.
- Linux: `invoke` on the window line or on a text of a GTK 4 program no longer runs the first command it offers. For the window that was the one that closes it, and the step said `confirmed`. An action whose name the program does not tell is not run either.
- Linux: the items in an open menu of a GTK 3 program are read, items of a menu that reaches past the window's edge are no longer `offscreen`, a minimised Qt window keeps its title in `windows`, a checked item in a Qt menu has the state word `checked`, and the controls of a GTK 4 program are no longer all `disabled`.
- Linux (X11): a step with the mouse on a ref is refused while an open menu, a tooltip or another popup of the same program is at the place of that control. The click went to what was in the popup. Only a popup that is a window of its own is seen: one that the program draws inside its own window, as programs made with GTK 3 are known to do with popovers, still gets the click. An item of the open menu, or of the open list of a combo box, can still be clicked, except in a program made with GTK 4, where `invoke` does it.
- Linux (X11): a click, a turn of the wheel, a text or a key that is cut short part-way, by your input or a stop for example, is `failed` and says how much went out. It was `refused`, which means that nothing ran.
- Windows and macOS: when you go on, or a stop comes, after a step has asked its window to come to the front and before the window is there, the step is `failed` and says so. It was `refused`, which means that nothing ran.
- A name that a program fills up with spaces, as some do in their menus, is found by the name alone, in `find` too.

### Security

- Windows: the stop record, the app limit and the audit log are now in `%USERPROFILE%\.deskhawk`, no longer in `%LOCALAPPDATA%\DeskHawk`. A program started from a packaged app, such as the Claude desktop app, gets a private view of the old place, so a stop or a limit recorded there could be unknown to an engine started from a terminal. 0.1.6 has this fault. A stop or a limit in the old folder still holds, `deskhawk status` names it, and `deskhawk resume` and a wider limit change it there too. Old audit files stay where they are. That both sides see the new folder was measured with test files on one PC, not yet with DeskHawk itself.
- Windows: `paste --into` and `type --into` ask the app limit before they bring the window of the field to the front.
- When an app comes late to the paste keys, the field can hold what the person had copied. The badge then shows no value of that field, and none later until a `set` on it is confirmed. Until then a step for that whole window says `a window` in place of its title.
- Linux: a step that uses a control's own action, such as `invoke`, `set` or its own scrolling, asks the app limit and looks for a stop once more right before it acts, as on Windows.
- Linux (X11): the stop key also works while a menu is open.
- The question box of `deskhawk limit`, `deskhawk resume` and `deskhawk clipboard` is much less likely to take a key that was meant for another window as Yes. On Windows it is a window of DeskHawk's own, in the look of the system, and a Yes needs a pause of one second before each key or click. On macOS and Linux a Yes is asked for twice, and the box says that a Yes in the first second does not count. No person has seen the new box on a real screen yet. A CI job is written to show it on a hosted Windows desktop and answer it.
- After a No, or no answer, the same question waits 30 seconds, and at most four questions open in a minute. The 30 seconds begin when the box closes, however long it was open. When the clock is set back after that they begin again once. A question that is open is not put a second time. A question about the app limit is no longer put, logged or counted when the program that asked has already left or cancelled.
- A wider app limit is not asked for while the person uses the mouse or keyboard, as with the clipboard: the request waits up to three seconds and is then refused. It waits up to three seconds for a running step too, where it waited without an end.
- While the engine is stopped a wider app limit is not asked for and not set, also not after a Yes to a box that was open when the stop came. `deskhawk resume` comes first. A narrower limit can be set.
- When no question box can be shown, or the question has no room on the screen, the reply and the audit log say that the person was not asked and why. Before, that counted as a No.
- The box of `deskhawk resume` replaces signs that look like a quote in the reason on record, so that the reason cannot end its quotation and go on as if DeskHawk said it.
- An app name is refused in a limit when it has characters that are invisible, change the direction of the text or look like a double quote. So is one with two single quotes, or accents that look like one, side by side, or with more than two combining marks in a row. Bare names in replies no longer hold invisible or direction-changing characters.
- While an app limit is set, `deskhawk limit` answers a request that fails for one of its windows with one fixed sentence that does not say which or why, and the audit log gets a line. Before, the reply showed whether a window outside the limit had a given text in its title.
- The first app limit set while a batch of steps runs holds for the rest of that batch. Before, it held from the next command. The question box of `deskhawk limit` can now open between two steps of such a batch, and while it is open the steps left in a batch are refused also when no limit was set.
- `focus` by title, or on the focused window, is checked against the app limit by the very window it has picked, also when the limit is set while the step is held up.
- Under an app limit on Windows, a window of DeskHawk itself is never taken for one of an app: a point under one that lets clicks through counts for the window beneath, and a step is refused where DeskHawk's own window would get the click or has the keyboard.
- `set` on Windows asks the field right before it writes whether it is a password field now, so a field that became one after it was read has its text hidden in the result and the log. `type` into a ref asks the control with the keyboard in the same way right before the first key. Each asks for up to 300 ms, also with presence off. No answer in that time counts as a password field: the text is hidden and the result can be `unverified` where it was `confirmed` before.
- Windows: the engine host works from the system folder. It used to stay in the folder of the command that started it, where `open` with a bare name such as `notepad` could find another file of that name. A file or folder of your own needs its full path in `open`.
- Linux (X11): under an app limit, a step with the mouse at a point could land in a program outside the limit when its window is in no list, such as a plain terminal over the allowed window. The X server now names the window at the point, and the step is refused. A ref under such a window is refused as well.
- macOS and Linux (X11): a step with the mouse is refused at a point that is on no monitor, and on a ref that has its middle there. The system puts the pointer at the nearest edge then, and what was there got the click, also when it was outside the app limit.
- Linux (X11): no button is pressed when the pointer did not get to its point. A program can hold it inside its own window, as a game does, and the click went to that program.
- Linux (X11): a step could bring another window with the same title to the front and type into it, even one of a program outside the app limit. A window is now told by its program, its place and its title. One that cannot be told for sure is used only while it is in front.
- Linux (X11): an app that stopped answering no longer counts as the one in front while another window is. Under an app limit, text meant for it could go to the other one. A window that it closed is no longer taken for the next one that it opened.
- Linux (X11): `look` at a window is refused when it cannot be told which of the window manager's windows it is and its app does not say where it is either. The picture used to show what lay in the corner of the screen.
- Linux (X11): `type`, `key` and `hold` without a ref are refused as well when one window that is in no list came to the front in place of another like it while they waited, as with two plain terminals.
- macOS: `type --into` is refused while the app says that a panel, a dialog or an alert of its own has the keyboard. The text could go there.

### For programs that use the crates

- `Step` has the new variants `Paste`, `Arrange` and `Menu`, and `LookTarget` has `Display`.
- `Desktop` has new optional methods for the clipboard and the installed programs, and `displays` and `window_at_point`.
- `Desktop` has a new optional method, `watch_steps`, which tells a `StepWatcher` of every step as it begins and ends. A watcher that holds steps up says for how long at most (`holds_at_most`), for one call of `begins`, which can come twice: for a click on Windows whose place was wrong, and for a `menu` step right before the item is pressed. Its method `clicks`, which does nothing unless it is written, is called on Windows right before the first press of a click is handed to the system, with the point.
- `Bounds` has three new methods: `step`, for steps that send no real input, `program`, for a program that `open` starts by its display name and for the app of a `menu` step's window, and `window`, for the window steps and `menu`. Bounds that do not implement them allow none of those.
- `deskhawk-win` has `is_own_window`, `add_own_process`, `limited_window_at`, `limited_window_in_front` and `virtual_screen`.
- `deskhawk-input` has `click_telling`, which calls back right before the first press of a click, and `no_button_down`, which is an error while a mouse button is down.

### Tested

- Automated tests on Windows 11 on 2026-12-24, all without a window on the screen: the engine with stand-ins, the engine host and the command line with a built-in fake desktop, and the parts for macOS and Linux with pretend desktops.
- On a real Windows 11 desktop, in an earlier copy of this code and on the project's own test window (2026-12-23): the window steps, `menu`, `displays`, `look screen N` and `paste`. The badge, pointer and outline were seen in recordings.
- On virtual Linux displays (2026-12-22 and 2026-12-23): the window steps, `menu`, `displays`, `look screen N`, and the clicks in GTK 4 programs.
- Not seen or run yet: the new question box by a person, on any system; reading the clipboard with `deskhawk clipboard`; opening a program by its display name; the new state folder with DeskHawk itself inside a packaged app; anything new on a Mac; `paste`, `clipboard` and `apps` on macOS and Linux; any real MCP app; the voice pilot with a live provider.
- The Windows desktop job on GitHub is written to show the new question box and answer it. It has no step for `paste`, `clipboard`, `menu` or the window steps.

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

- `deskhawk limit`: an app limit that the engine host enforces for every client. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. While it is set, windows of other apps are left out of every list and change list, and reading or acting on them is refused with the new error code `out_of_scope`. A narrower limit is set at once; a wider one, or `--off`, only after the person at the PC answers Yes in a box. The limit is kept next to the stop record and outlasts the engine host.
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

[Unreleased]: https://github.com/zakky8/deskhawk/compare/v0.2.2...HEAD
[0.2.2]: https://github.com/zakky8/deskhawk/releases/tag/v0.2.2
[0.2.1]: https://github.com/zakky8/deskhawk/releases/tag/v0.2.1
[0.2.0]: https://github.com/zakky8/deskhawk/releases/tag/v0.2.0
[0.1.6]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.6
[0.1.5]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.5
[0.1.4]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.4
[0.1.3]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.3
[0.1.2]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.2
[0.1.1]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.1
[0.1.0]: https://github.com/zakky8/deskhawk/releases/tag/v0.1.0
