---
title: "Privacy: what is sent and what stays on your PC"
description: What DeskHawk sends over the network, what it keeps on your PC and how to delete it, and what the optional voice pilot sends to the AI provider you choose.
last_modified_at: 2026-12-24
---

# Privacy: what DeskHawk sends and keeps

**The `deskhawk` program sends nothing over the internet.** It has no telemetry, no update check and no account. It keeps a log of agents' steps on your own PC, which you can turn off or delete. Two things around it do send data: the AI agent you run it with, and the optional voice pilot.

Last updated: 2026-12-24. The statements about the programs were checked in the source code on that day.

## What your AI agent receives

DeskHawk prints what it reads from your windows to the agent that ran the command: window titles, the names and values of controls, and text on screen. The agent can then send it to its AI provider, under that provider's terms. DeskHawk has no part in that and cannot take it back. An app connected through [MCP](mcp.md) gets the same text, and a picture when it uses `look` without asking for none.

- Values of password fields are never read. A field that does not tell the system it is a password field is read like any other.
- `deskhawk clipboard` gives the agent the text on your clipboard, each time only after your Yes in a box on the PC. `key ctrl+v` puts that text into a field without a question, where the agent can read it.
- `deskhawk apps` gives the agent the list of the programs installed on your PC. Under an app limit it lists only those inside it.
- [`deskhawk limit`](commands.md#limit) keeps agents to the apps you name. The [safety page](safety.md#the-app-limit) says what that does not cover.

## What the `deskhawk` program sends

Nothing to this project, and nothing to anyone else. The engine and the commands contain no HTTP, TLS or WebSocket library. They talk to each other through a named pipe on Windows and a Unix socket on macOS and Linux.

Four cases to know about:

- `deskhawk act open` with a web address hands it to your browser, which then loads the page.
- On Linux with X11, DeskHawk connects to the display that your session names in `DISPLAY`. If you have set that to another computer, this traffic goes there.
- On Linux, DeskHawk connects to the message bus (D-Bus) that your session names in `DBUS_SESSION_BUS_ADDRESS`, and to the accessibility bus whose address it gets there. DeskHawk does not choose these addresses. Normally they are on the same PC; if one is a network address (`tcp:`), this traffic goes there.
- `deskhawk look --out FILE.png` writes the picture to the path it is given. A path on a network share sends the picture there.

## What it keeps on your PC

Its records are in one folder of your user account:

| System | Folder |
|---|---|
| Windows | `%USERPROFILE%\.deskhawk` |
| macOS | `~/Library/Application Support/DeskHawk` |
| Linux | `$XDG_STATE_HOME/deskhawk`, or `~/.local/state/deskhawk` |

**On Windows there can be an older folder.** Up to 0.1.6 the folder was `%LOCALAPPDATA%\DeskHawk`. DeskHawk still obeys a stop or an app limit in it and writes no new record there. Its old audit files stay until you delete them. When 0.1.6 or older was started from an app that is installed as a Windows package, such as the Claude desktop app, the old folder can be inside that app's own data: `%LOCALAPPDATA%\Packages\<the app's package folder>\LocalCache\Local\DeskHawk`. For the Claude desktop app the name of the package folder starts with `AnthropicPBC.Claude_`. This was seen on 2026-12-23 on one Windows 11 PC, where a terminal outside the app saw no `%LOCALAPPDATA%\DeskHawk` at all. Microsoft [describes](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes) the cause (read 2026-12-23): Windows can put new files that a packaged app makes in `AppData` in a private place for that app. That is why the folder moved. If you used an older version both ways, look in both places. The reply of `status` holds these paths, and with them your Windows account name; an agent that calls it passes them to its model provider.

`DESKHAWK_STATE_DIR` and `DESKHAWK_AUDIT_DIR` can name other folders. An app limit, and a stop made with the stop key, are then still written to the folder above as well. On macOS and Linux the engine also has a socket and an empty lock file in a private folder: [where it is](architecture.md#the-engine-host-and-its-transport).

| File | What is in it |
|---|---|
| `audit/YYYY-MM-DD.jsonl` | The audit log, one file a day: every step an agent ran or was refused, every start of the engine, every change of the app limit, or question about one, with the names of the apps, and every question about reading the clipboard, with your answer, whether the text was read, and the name of the caller, and without the text. After `deskhawk confirm on` (new in 0.2.1) also every question before a risky press, with its kind, the word of DeskHawk's own list that fits, your answer and the name of the caller, and without the name of the control or the title of the window |
| `stopped` | Only while DeskHawk is stopped: the time and the reason |
| `limit` | Only while an app limit is set: the time and the names of the allowed apps |
| `confirm` | New in 0.2.1. Only while you are asked before a risky press (`deskhawk confirm on`): the time and that it is on |
| `questions` | The last questions put to you in a box: the title of the box, when it opened and closed, whether it is open, and whether you said Yes. No app name and no text of the clipboard. Entries older than about a minute go when the next question is looked at |
| `questions.open` | Always empty: a program that shows you a box holds it open meanwhile |
| `pilot-consent.json` | Only if you agreed to a voice pilot session: the providers, microphone or typing, and the time |

**Who can read these files.**

- **Windows:** DeskHawk sets no rights of its own. The rights of the folder that they are in count, normally those of your user folder.
- **macOS and Linux, after 0.2.1:** only you, and root. A folder that DeskHawk makes has mode 700 and a file mode 600, whatever your umask is. The folder in the table above, and `audit` in it, lose wider rights that an older version gave them when DeskHawk next writes there, and a file when it is next written. So an audit file of an earlier day keeps its mode, but nobody else can get to it in that folder once the folder has mode 700. A folder that you name with one of the two variables and that is there already keeps its rights, and only the files that DeskHawk writes in it are closed to others; older files there keep their mode. If the folder in the table, or `audit` in it, is itself a link, the folder it leads to keeps its rights too. `deskhawk-pilot` does not set a mode for `pilot-consent.json`; the folder in the table protects it once the engine has written there, and in a folder that you name with `DESKHAWK_STATE_DIR` your umask decides. A disk that knows no such modes, such as one with FAT, cannot keep them. DeskHawk writes your own files all the same there, and wherever the mode of a file or folder of yours cannot be changed. But it does not write the log or the list of questions to a file of another user whose mode it cannot change.
- **macOS and Linux, 0.2.1 and older:** your umask decided. With the common 022 other users of the computer could read the files if they could open the folders above.

The automated tests of this run on Linux and macOS in CI, on GitHub's hosted machines.

**The audit log says what an agent did, and after 0.2.1 not what it typed.** A line about a step has the time, the name the caller gave itself, the step, its effect, how it was done, an error code and the duration. After 0.2.1 the line of a `focus`, `resize`, `move`, `maximize`, `minimize`, `restore` or `menu` step also has the id of the window it went on with, such as `"window":"0x2a0f1c"`, or `null` when the step ended before that. A line about the app limit has the caller's name too. The step is written as the agent gave it, with each text cut to 60 characters. After 0.2.1 these are left out, for every field:

- **A text that was typed, set or waited for.** Of the text of a `type` or `set` step, and of what a `wait_for` step looks for (a text, the name of a control or a part of a window's title), only the length is written, such as `<12 chars>`. Of the text of a `paste` only the length was ever written.
- **A key that can be part of a text**, in a `key` or `hold` step or in the `with` of a `click`. The line says `<1 key>` for a letter, a digit, a sign or the space, alone or with Shift, with Ctrl and Alt together, and on a Mac with Option. Other keys and shortcuts are named, such as `enter` or `ctrl+s`. What is not a key at all is written as its length.
- **What stands in the place of a control's ref or role and is none.** A ref such as `e12` or `p3`, and a role that DeskHawk knows, such as `button`, are written. Of anything else there only the length is.

**What can still hold a text that an agent used.** In the log: a window title or a menu name in a step, what an `open` step was given, whatever it is and also when the step failed or was refused, and, while a limit is set, the first ten window titles or ids of a limit request refused because of its windows. Each is cut to 60 characters. The log also has the name the caller gave itself and the app names of a limit, each of at most 64 characters. Outside the log: the file `limit`, with the app names, the file `stopped`, with up to 200 characters of the reason an agent gave when it stopped DeskHawk, and a picture saved with `deskhawk look --out`.

**Older log files are not changed.** Up to 0.2.1 the log could also have the first 60 characters of a text that was typed, set or waited for, and it named every key. For a password field, and where DeskHawk could not tell whether a field is one, it had just the length of what was typed or set there. Such lines stay until you delete the files.

The log does not hold the replies: no list of controls, no picture and no text that DeskHawk read from a window or from the clipboard.

**How long it is kept.** Until you delete it. DeskHawk never deletes audit files.

**How to turn the log off.** Set `DESKHAWK_AUDIT_DIR` to `off` before the engine starts.

**How to delete everything.** Look up the folders with `deskhawk status`, which names the state folder and the audit log where they really are. Run `deskhawk serve --shutdown`, then delete the folder. If you used 0.1.6 or older on Windows, delete `%LOCALAPPDATA%\DeskHawk` too, and the `DeskHawk` folder inside the data of an app installed as a Windows package if the engine was ever started from one (see [above](#what-it-keeps-on-your-pc)). This also removes a stop or an app limit that is set, and turns off the question before a risky press. Removing the programs does not remove the folder. How to remove the programs too: [uninstall](install.md#uninstall).

Some files are written elsewhere, and only when a command asks for it: `deskhawk look --out FILE.png` saves a picture, and `deskhawk skill --install` or `--dir` writes the skill file for your agent. With `--prefer` it also adds a marked block to the agent's instruction file.

## The voice pilot

`deskhawk-pilot` is a separate program and does nothing until you start it. It needs an API key of your own. The project has tested it only against local stand-ins and has never connected it to a live provider.

Before it first connects, it names every provider that would receive data and goes on only if you type `yes`. It remembers that answer for the same combination of providers and input.

While a session runs, it sends to the provider you chose, Google or OpenAI:

- the sound from your microphone, or what you type when you start it with `--text`;
- pictures of the focused window, at most one a second and only when the screen changed. Whatever is visible there can be in them;
- text from the screen: names, roles and values of controls, titles of windows and what changed. Values of password fields are left out;
- your goal, if you gave one;
- your API key, to sign in.

If you also set up a planner, the model's questions to it and the text of the focused window go to the planner's provider, Anthropic or OpenAI, with your key for it.

The connections are encrypted. Each provider handles what it receives under its own terms. With `--backend mock` the pilot connects to no provider. Details: [the voice pilot](pilot.md).

## The install scripts

[install.ps1](https://github.com/zakky8/deskhawk/blob/main/install.ps1) and [install.sh](https://github.com/zakky8/deskhawk/blob/main/install.sh) download two files from this repository's GitHub releases: the archive for your system and `SHA256SUMS.txt`. When you name no version, they first ask GitHub which release is the latest. They add no information about you. GitHub sees your IP address, as with any download, and the name of the archive says which system it is for.

## This website

These pages are hosted by GitHub Pages. GitHub [says](https://docs.github.com/en/pages/getting-started-with-github-pages/what-is-github-pages) that it logs visitors' IP addresses for security purposes. The project has added no analytics, and the pages run no script.

## Questions

Ask in the [discussions](https://github.com/zakky8/deskhawk/discussions), also when something on this page is wrong. For a security problem, follow the [security policy](https://github.com/zakky8/deskhawk/blob/main/SECURITY.md) instead.
