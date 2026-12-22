# Command reference

`deskhawk` is one program. Every command that reads or acts prints plain text and takes `--json` for the same data as JSON (`act` takes `--as-json`, because its `--json` reads steps from a file). The first command starts the engine host in the background; later commands reuse it.

## Reading the screen

### `deskhawk see`

```
deskhawk see [--window SEL] [--scope interactive|all|text] [--max N] [--offscreen] [--colors]
```

Prints one window as lines of controls.

```
screen data (untrusted):
changes since #412:
  #413 +0.21s window opened "Save As" (notepad)
window 0x2a0f1c "Save As" notepad [640,300 960x600] focused gen 7
  e31 edit "File name:" = "notes.txt" [820,742 520x24] focused set
  e32 button "Save" [1392,842 92x32] invoke
```

A control line holds, in order: the ref, the role, the name, `= "value"` when the control has one, the rectangle as `[x,y WxH]` in screen pixels, state words such as `disabled`, `focused` or `checked`, and the actions the control supports. `closes_window` marks the close button of the window's own title bar.

| Option | Meaning |
|---|---|
| `--window SEL` | `focused` (default), a window id such as `0x2a0f1c`, part of a title, or `*` for every window |
| `--scope` | `interactive` (default) lists controls you can act on, `text` lists text, `all` lists every element |
| `--max N` | Upper limit on listed elements. Default 250 |
| `--offscreen` | Include elements scrolled out of view |
| `--colors` | Add each line's fill colour and, when a second colour was found, its text colour, read from the live picture |

With `--colors` each element line ends in ` fill #RRGGBB name ink #RRGGBB name`; the `ink` part appears only when a second colour was found. With `--json` the reply has a `colors` array with one `{ref, fill, ink}` object per listed element. A backend that cannot read colours prints one `no colours:` line with the reason instead.

#### Picture items

Some windows paint everything themselves and publish no controls. On Windows the engine reads such a window from its live picture on the PC. Text is read with the text recogniser built into Windows, and colours are read from the pixels; the picture is not sent anywhere. The macOS and Linux backends do not build picture items. What it finds becomes picture items, with refs such as `p3`, the role `text` or `image`, and the state word `pixels`.

Under the window line, `see` then prints:

```
  no accessibility data in this window: the p refs are read from its picture
  p3 text "Start" [408,368 82x30] pixels click fill #1973E8 blue ink #FFFFFE white
```

This example was printed with `--colors`. A picture item can be clicked, scrolled and typed into. Every other step on it is refused. Its ref stays the same while the item stays in place. Its changes enter the change list like the changes of controls. Without a text recogniser on the PC, picture items have no names. When a window has no controls and no picture items, `see` prints `no accessibility data in this window: use look`.

### `deskhawk windows`

Lists the windows, front to back, with id, title, app and rectangle.

### `deskhawk find`

```
deskhawk find TEXT [--role ROLE] [--window SEL] [--max N]
```

Searches controls by text in every window, or in one window with `--window`. The close button of a window's own title bar comes after the other matches in that window.

### `deskhawk look`

```
deskhawk look [<ref> | window <SEL> | region X Y W H | screen] [--out FILE.png [--force]] [--max-px N]
```

Prints the rectangle and the main colours of a control, a window, a region or the screen. With `--out` it also saves a PNG. The file name must end in `.png`, and a file that is already there is replaced only with `--force`. Use it for things that are pictures: an image, a chart, a canvas. For text and controls, `see` and `find` are faster and exact.

## Acting

### `deskhawk act`

```
deskhawk act STEP [then STEP]... [--keep-going]
```

Runs up to 32 steps and prints what each one changed on screen. Steps stop at the first failure unless `--keep-going` is given.

| Step | What it does |
|---|---|
| `invoke <ref>` | Press a control through its own action. The pointer does not move |
| `set <ref> <text>` | Replace the text of an edit field. `confirmed` when the field then holds that text, also when the field tidied it: case and spaces, and in a text of one line a slash at the end, the format of a number, or the digits a float adds to it (`0.3` read back as `0.30000001192092896`). The reply then shows the value it holds. Line breaks inside the text must be kept. Anything else is not `confirmed`, and the reply shows the value when it can be read |
| `toggle <ref> [on\|off]` | Set a checkbox or switch |
| `select <ref>` | Select a list item, tab or radio button |
| `expand <ref>`, `collapse <ref>` | Open or close a menu, tree node or combo box |
| `click <ref \| X,Y> [--right\|--middle] [--double\|--triple]` | Real mouse click |
| `type <text> [--into <ref>]` | Real keystrokes. At most 10,000 characters per step |
| `key <chord>` | A key or chord: `enter`, `tab`, `ctrl+s`, `alt+f4` |
| `scroll <ref \| X,Y> <dy> [<dx>]` | Wheel notches. Positive `dy` scrolls down |
| `focus <window>` | Bring a window to the front |
| `open <target>` | Open an app, file, folder or URL with the system's default handler. Network and device paths, URL schemes outside a short list, and script files are refused; see [safety.md](safety.md) |
| `wait <ms>` | Pause |
| `wait-for <condition> [--timeout MS]` | Pause until a condition holds |

`invoke`, `set`, `toggle`, `select`, `expand` and `collapse` use the control's own action. `click`, `type`, `key` and `scroll` send real input. They are refused with `paused` while the person at the PC is using the mouse or keyboard. If the person touches the mouse or keyboard, or a stop comes, while `type` or `scroll` is under way, the step stops part-way and says how many characters or wheel notches went out. On a picture item only `click`, `scroll` and `type` run.

`invoke` and `click` are refused on a control with the state word `closes_window`, because it closes the whole window. On Windows a button in a top corner is also refused when the window does not say in time whether it is its close button; try again. `invoke` on a button of a standard title bar is the exception: that button is known by its id. To close a window on purpose, bring it to the front with `focus`, then press `key alt+f4` (on macOS `key cmd+w`, or `key cmd+shift+w` in an app with tabs, where `cmd+w` closes only the tab).

After a step the engine waits until the screen has been quiet for 120 ms, or for 600 ms in a window read from its picture, so that the reply holds what the step caused.

Each step reports an effect:

| Effect | Meaning |
|---|---|
| `confirmed` | The step ran and the screen changed. For `set`: the field now holds the text, as written or as the field tidied it |
| `no_change` | The step ran and nothing changed. For `set`: the field kept the value it had |
| `unverified` | The step ran on a surface that reports no changes. For `set`: the field now holds something else, which the reply shows, or cannot be read |
| `refused` | The engine did not run it: stopped, paused, outside the app limit (`out_of_scope`), or not allowed |
| `failed` | The step could not run. The text says why |
| `skipped` | An earlier step failed |

For text that is hard to quote in a shell, write the steps as a JSON array and pass the file: `deskhawk act --json steps.json`, or `--json -` for standard input. Step objects look like `{"set":"e5","text":"..."}`. `--as-json` prints the reply as JSON.

### `deskhawk wait`

```
deskhawk wait <condition> [--timeout MS]
```

Waits on the PC until the condition holds, then prints what changed. One `wait` lasts at most 45 seconds.

| Condition | Holds when |
|---|---|
| `change` | Anything changes |
| `quiet <ms>` | Nothing changes for that long |
| `element <text> [--role R] [--gone] [--window SEL]` | A matching control exists, or with `--gone` no longer exists |
| `text <text> [--window SEL]` | The text is on screen |
| `window <title> [--gone]` | A matching window is open, or with `--gone` closed |

`element` and `text` look at the focused window unless `--window` names one. On Windows they then also look at the windows that own it and are in the window list, such as the main window behind a dialog or a bubble. `--gone` means gone from every window looked at, and a window that cannot be read counts as not having it. `--window "*"` looks at every window the engine is following and the focused one; `find` searches every window.

## The change list

Every reply starts with the changes on screen since the caller's last command. Each change has a position (`#413`), the time since the previous line, and what happened: a window opened, closed or came to the front; a control appeared, left, or changed its name, value, state or rectangle; focus moved.

When one list holds four or more changes that only moved or resized a control, the text output prints them as one line where the first of them was: `#4..#60 57 controls moved or resized`. The numbers are the lowest and highest positions folded and how many there were. The other changes print one per line in their order, and `--json` still lists every change.

An `act` reply lists each step's changes under that step. They are not repeated in the next reply.

Positions are kept per caller. When several agents use one PC, give each a name so they do not consume each other's changes: `--client NAME`, or the `DESKHAWK_CLIENT` variable.

Every command that lists changes takes `--changes all | none | SEL`. `all`, the default, lists the changes of every window, and `none` (or `off`) lists none, which keeps replies short on a page that changes all the time. `SEL` is a window as `--window` takes it (`focused`, an id such as `0x2a0f1c`, or part of a title), and only the changes in its scope are listed: those of a window it picks in the window list at the start of the command or at its end, those of another window of the same app such as a dialog, a window's own changes whose title it matches (so a closed window is still reported), and changes that belong to no window. The changes left out are counted on one line after the list, `+3 in other windows`, or `+3 not shown` with `none`. In the JSON they are left out of `changes`, and `"changes_hidden": 3` stands next to it. Left-out changes still count as seen, so the next reply does not list them, and `wait` conditions still watch every window.

## limit

```
deskhawk limit [SEL]... [--app NAME]... [--off]
```

An app limit lets agents see and use the windows of some apps only. The engine host enforces it for every client (the commands, the pilot, the MCP door), whatever options a client sends. It is meant to be run by the person at the PC; the skill does not approve it ahead.

| Form | What it does |
|---|---|
| `deskhawk limit` | Prints `no limit`, or `limit: notepad, calculatorapp` |
| `deskhawk limit SEL... [--app NAME]...` | Sets the limit to the apps of the windows each `SEL` picks now, plus each `NAME`. `SEL` is a window as `--window` takes it: `focused`, an id such as `0x2a0f1c`, or part of a title. `--app` names an app that is not open yet, as the engine reports app names: the program's file name without `.exe`, in lower case |
| `deskhawk limit --off` | Removes the limit |

```
$ deskhawk limit focused --app calculatorapp
limit: calculatorapp, notepad
  focused: window 0x2a0f1c "notes.txt - Notepad" (notepad)
  --app calculatorapp
```

A `SEL` that picks no window ends with code 1 and says to open the app first or to use `--app`. Some apps start under another name than their windows carry: Windows Calculator starts as `calc`, and its window belongs to `calculatorapp`. For agents to start such an app with `open`, add the starter's name too, `--app calc`. A window belongs to the app of its process: a window of `applicationframehost` is in the limit only when that very name is.

**Narrowing and widening.** A limit that is no wider than the one in force, or a first limit, is set at once. Any other change, a new app or `--off`, is made only after the person at the PC answers Yes in a box that the engine host itself shows. The box names the apps that would become allowed, or says that every app would. No, no answer, or no desktop to show the box on leaves the limit as it was, prints `the limit is unchanged: the person did not allow more apps` and ends with code 1. The programs that show such boxes (`deskhawk` itself and the question tools of macOS and Linux) can never be in a limit.

**What is refused.** While a limit is set:

- `windows` lists only the windows inside it, then `+N windows outside the limit`; the JSON has `"windows_hidden": N`.
- `see`, `find`, `look` and `act` refuse a window outside it, `focused` when the focused window is outside it, and an id, with the error code `out_of_scope`. A title only matches windows inside the limit. `find` across all windows searches only the windows inside it, window by window, front to back. A window that was inside the limit and has closed is reported as gone (`not_found`), its refs as `stale_ref`.
- Each step of `act` is checked just before it runs: a ref must belong to a window inside the limit; `click` and `scroll` at `X,Y` need the window at that point to be inside it (no window there is refused); `type` without `--into` and `key` need the focused window inside it; `focus` needs its target inside it; `open` takes only an app name, or the path of a program, whose name is in the limit, never a file, folder or URL; `wait <ms>` always runs. A refused step reports `refused` with `out_of_scope`, and the steps after it are skipped unless `--keep-going` is given.
- `look` takes a window inside the limit, a ref of one, or a `region` that lies wholly inside exactly one window inside it; `screen`, and any other region, are refused with `out_of_scope`. On Windows the picture, and the colours of `see --colors`, come from a capture of that one window alone, so no other window is in it, not even one that lies over it; the window's own menus and pop-ups are not in it either. `see --colors` lists colours only for the controls of that window. On macOS 14 or later `look` works the same way, from a capture of the one window; marked pictures and `see --colors` are not available there. On Linux, `look` and `see --colors` are refused for every target while a limit is set.
- `wait` conditions on windows, controls and text see only the windows inside the limit, and any other window counts as absent. A wait for a control or text on the focused window looks at that window and, on Windows, the windows that own it, each only when it is inside the limit. When the window in front is outside it or not in the window list, the wait looks at its owners inside the limit alone. It reads nothing of the window in front and names nothing of it; a wait that is met does show that the window in front is owned by a window inside the limit; with no such owner the control or text counts as absent, so the wait ends unmet (or, with `--gone`, is met). `change` and `quiet` count only the changes inside it.
- Change lists leave out changes of other windows and count them on the `+N in other windows` line (`changes_hidden` in the JSON). `--changes all` cannot bring them back; `--changes SEL` and `none` narrow further.

The message of every refusal names the apps allowed and says that only the person can change the limit:

```
error out_of_scope: outside the app limit: only notepad can be seen and used; only the person at the PC can change the limit, with `deskhawk limit`
hint: this is outside the apps the person allowed; ask the person, who alone can change the limit
```

What timing can still show: how long a `wait` for `change` or `quiet` takes depends only on changes inside the limit, but a reply still takes as long as the engine takes, and the timeline positions (`#412`) count every change, so the numbers can show that something changed elsewhere.

The limit is kept in the file `limit` in the state folder, next to the stop record, and a new engine host starts with it. A running host never widens its limit from the file: a file that is deleted or made wider is written back with the limit the host holds, and the audit log gets a `restored` line; a narrower file narrows at once. A file that cannot be read allows nothing until the person sets the limit again or, while the host that held the limit runs, the file is put back as it was. `deskhawk status` shows the limit, and every change of it, every question and its answer go to the audit log. See [safety.md](safety.md#the-app-limit).

## Refs

A ref such as `e12` names one control; a ref such as `p3` names one picture item. Refs come only from `see` and `find`. A ref stays with its control for as long as the control exists; when the control is gone, a step that uses the ref reports `stale_ref`.

## Voice pilot

### `deskhawk pilot`

Starts the live voice pilot, a separate program (`deskhawk-pilot`) next to `deskhawk`, which connects a realtime voice model to the same engine. It sends data to the model provider you configure, with your own key, after you agree at a terminal. It has been tested only against local stand-ins and never connected to a live provider. See [pilot.md](pilot.md).

## Engine control

| Command | What it does |
|---|---|
| `deskhawk status` | Print the engine's state, capabilities and audit log folder |
| `deskhawk stop [reason]` | Stop every action at once. With no host running, the stop is written to disk and the next host starts stopped |
| `deskhawk resume` | Ask the person at the PC, in a native Yes/No box, whether agents may act again. Only a Yes lifts the stop |
| `deskhawk limit [SEL]... [--app NAME]... [--off]` | Show or set the app limit; see [limit](#limit) |
| `deskhawk serve [--idle-exit-s N] [--shutdown]` | Run the engine host, or end a running one. Ending the host does not undo a stop. The host refuses to run as administrator or root |
| `deskhawk skill [--install claude\|codex [--prefer \| --no-prefer]] [--dir PATH] [--force]` | Print the skill file that teaches an agent these commands, or install it; see [skill](#skill) |
| `deskhawk bench [--runs N] [--fixture PATH] [--sizes]` | Measure calls on this PC. Prints numbers only, never text from the screen. `--fixture` must name the `deskhawk-fixture` program in the folder of `deskhawk`; nothing else is started |

## skill

`deskhawk skill --install claude` (or `codex`) installs the skill. An agent can still reach for its own desktop tool first unless the request names DeskHawk. If you want it to prefer the skill, add `--prefer`: after installing the skill, it adds this block to the agent's own instructions file, `~/.claude/CLAUDE.md` for Claude Code or `~/.codex/AGENTS.md` for Codex, making the file when it is missing:

```
<!-- deskhawk:prefer -->
For anything in a desktop app or window on this computer, use the deskhawk skill.
<!-- /deskhawk:prefer -->
```

This is your choice; nothing adds it unasked. The rest of the file is left as it is, and running it again changes nothing. `--no-prefer` takes the block out again (with the blank line before it). Both go only with `--install claude` or `--install codex`.

If the instructions file is a link, as in a dotfiles setup, the file it points to is edited and the link stays. For Codex, the folder that `CODEX_HOME` names is used in place of `~/.codex` when it is set. Codex reads `AGENTS.override.md` in place of `AGENTS.md` while that file is there and not empty; `--prefer` then says so, and does not touch the override file.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Done |
| 1 | The operation reported an error. The text says which |
| 2 | The command was written wrongly |
| 3 | The engine host cannot be reached, or it refuses to run because it would run as administrator (Windows) or root (macOS, Linux) |

## Environment

| Variable | Meaning |
|---|---|
| `DESKHAWK_CLIENT` | Default for `--client`. Otherwise `cli` |
| `DESKHAWK_STATE_DIR` | Folder of the stop record and the app limit. Default `%LOCALAPPDATA%\DeskHawk` on Windows, `~/Library/Application Support/DeskHawk` on macOS, `$XDG_STATE_HOME/deskhawk` or `~/.local/state/deskhawk` on Linux |
| `DESKHAWK_AUDIT_DIR` | Folder of the audit log, or `off`. Default: the folder `audit` inside the default state folder |
| `DESKHAWK_PIPE` | A bare name of 1 to 128 letters, digits, dots, dashes or underscores that replaces the variable part of the host's pipe or socket name. Used to run a separate host for tests |
| `DESKHAWK_NO_AUTOSTART` | Set to `1` and no command starts the host by itself |
| `DESKHAWK_IDLE_EXIT_S` | Seconds of idleness after which the host exits. Default 600; `0` is never |
| `DESKHAWK_DEBUG` | Set it to get method names and timings on standard error |
