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

A control line holds, in order: the ref, the role, the name, `= "value"` when the control has one, the rectangle as `[x,y WxH]` in screen pixels, state words such as `disabled`, `focused` or `checked`, and the actions the control supports.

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

Searches controls by text in every window, or in one window with `--window`.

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
| `set <ref> <text>` | Replace the text of an edit field |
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

After a step the engine waits until the screen has been quiet for 120 ms, or for 600 ms in a window read from its picture, so that the reply holds what the step caused.

Each step reports an effect:

| Effect | Meaning |
|---|---|
| `confirmed` | The step ran and the screen changed |
| `no_change` | The step ran and nothing changed |
| `unverified` | The step ran on a surface that reports no changes |
| `refused` | The engine did not run it: stopped, paused, or not allowed |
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

## The change list

Every reply starts with the changes on screen since the caller's last command. Each change has a position (`#413`), the time since the previous line, and what happened: a window opened, closed or came to the front; a control appeared, left, or changed its name, value, state or rectangle; focus moved.

When one list holds four or more changes that only moved or resized a control, the text output prints them as one line where the first of them was: `#4..#60 57 controls moved or resized`. The numbers are the lowest and highest positions folded and how many there were. The other changes print one per line in their order, and `--json` still lists every change.

An `act` reply lists each step's changes under that step. They are not repeated in the next reply.

Positions are kept per caller. When several agents use one PC, give each a name so they do not consume each other's changes: `--client NAME`, or the `DESKHAWK_CLIENT` variable.

Every command that lists changes takes `--changes all | off | SEL`. `all`, the default, lists the changes of every window, and `off` lists none. `SEL` is a window as `--window` takes it (`focused`, an id such as `0x2a0f1c`, or part of a title), and only the changes in its scope are listed: those of a window it picks in the window list at the start of the command or at its end, those of another window of the same app such as a dialog, a window's own changes whose title it matches (so a closed window is still reported), and changes that belong to no window. The changes left out are counted on one line after the list, `+3 in other windows`, or `+3 not shown` with `off`. In the JSON they are left out of `changes`, and `"changes_hidden": 3` stands next to it. Left-out changes still count as seen, so the next reply does not list them, and `wait` conditions still watch every window.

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
| `deskhawk serve [--idle-exit-s N] [--shutdown]` | Run the engine host, or end a running one. Ending the host does not undo a stop. The host refuses to run as administrator or root |
| `deskhawk skill [--install claude\|codex] [--dir PATH] [--force]` | Print the skill file that teaches an agent these commands, or install it |
| `deskhawk bench [--runs N] [--fixture PATH] [--sizes]` | Measure calls on this PC. Prints numbers only, never text from the screen. `--fixture` must name the `deskhawk-fixture` program in the folder of `deskhawk`; nothing else is started |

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
| `DESKHAWK_STATE_DIR` | Folder of the stop record. Default `%LOCALAPPDATA%\DeskHawk` on Windows, `~/Library/Application Support/DeskHawk` on macOS, `$XDG_STATE_HOME/deskhawk` or `~/.local/state/deskhawk` on Linux |
| `DESKHAWK_AUDIT_DIR` | Folder of the audit log, or `off`. Default: the folder `audit` inside the default state folder |
| `DESKHAWK_PIPE` | A bare name of 1 to 128 letters, digits, dots, dashes or underscores that replaces the variable part of the host's pipe or socket name. Used to run a separate host for tests |
| `DESKHAWK_NO_AUTOSTART` | Set to `1` and no command starts the host by itself |
| `DESKHAWK_IDLE_EXIT_S` | Seconds of idleness after which the host exits. Default 600; `0` is never |
| `DESKHAWK_DEBUG` | Set it to get method names and timings on standard error |
