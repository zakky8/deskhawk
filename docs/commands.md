---
title: "Command reference: see, find, act, wait and more"
description: Every deskhawk command and option, the steps of act, the conditions of wait, and what each reply looks like.
last_modified_at: 2027-01-02
---

# DeskHawk command reference

`deskhawk` is one program. Every command that reads or acts prints plain text and takes `--json` for the same data as JSON (`act` takes `--as-json`, because its `--json` reads steps from a file). The first command starts the engine host in the background; later commands reuse it.

**This page describes version 0.2.2.** What came with it is marked "since 0.2.2" or "new in 0.2.2". The [changelog](https://github.com/zakky8/deskhawk/blob/main/CHANGELOG.md) says what older versions lack. `deskhawk confirm` is new in 0.2.1. After an upgrade, run `deskhawk serve --shutdown` once and `deskhawk skill --install claude --force`; see [Install](install.md#after-an-upgrade).

## In short

| Command | What it does |
|---|---|
| `deskhawk see` | Lists the controls of a window as text: role, name, value, position, state. Starts with what changed since the caller last looked. |
| `deskhawk windows` | Lists the open windows, front to back. |
| `deskhawk find TEXT` | Searches controls by text in every window, or in one. |
| `deskhawk act STEP [then STEP]...` | Runs up to 32 steps in one call: `invoke`, `set`, `toggle`, `select`, `expand`, `collapse`, `click`, `hover`, `drag`, `type`, `key`, `hold`, `scroll`, `focus`, `open`, `wait`, `wait-for`, `paste`. Each step reports what it changed. |
| `deskhawk act move`, `resize`, `maximize`, `minimize`, `restore` | Steps that place one window; the reply gives its rectangle or state before and after. |
| `deskhawk act menu WINDOW "File" "Save As"` | A step that opens a path of the window's menu bar and presses the last item. |
| `deskhawk wait` | Waits on the PC until something changes or a condition holds, then prints what changed. |
| `deskhawk look` | Prints the rectangle and main colours of a control, a window or a region, and saves a PNG only when asked with `--out`. |
| `deskhawk displays` | Lists the monitors: number, rectangle and scale. `deskhawk look screen 2` looks at one of them. |
| `deskhawk status`, `stop`, `resume` | Show the engine's state, stop the engine, and ask the person at the PC to lift a stop. |
| `deskhawk apps [TEXT]` | Lists the installed programs by their display names, which `open` takes too. |
| `deskhawk clipboard` | Prints the text on the clipboard once, after a Yes from the person at the PC. |
| `deskhawk limit` | Lets DeskHawk show and use only the apps named. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. An agent can narrow the limit; a wider one needs your Yes. |
| <code>deskhawk confirm [on &#124; off]</code> | Shows or sets whether you are asked before a press that by its name sends, deletes, pays or publishes. Off by default; turning it off again needs your Yes. |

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

With `--colors` each element line ends in `fill #RRGGBB name ink #RRGGBB name`; the `ink` part appears only when a second colour was found. With `--json` the reply has a `colors` array with one `{ref, fill, ink}` object per listed element. A backend that cannot read colours prints one `no colours:` line with the reason instead.

#### Picture items

Some windows paint everything themselves and publish no controls. On Windows the engine reads such a window from its live picture on the PC. Text is read with the text recogniser built into Windows, and colours are read from the pixels; the picture is not sent anywhere. The macOS and Linux backends do not build picture items. What it finds becomes picture items, with refs such as `p3`, the role `text` or `image`, and the state word `pixels`.

Under the window line, `see` then prints:

```
  no accessibility data in this window: the p refs are read from its picture
  p3 text "Start" [408,368 82x30] pixels click fill #1973E8 blue ink #FFFFFE white
```

This example was printed with `--colors`. A picture item takes `click`, `hover`, `drag`, `scroll` and `type`. Every other step on it is refused. Its ref stays the same while the item stays in place. Its changes enter the change list like the changes of controls. Without a text recogniser on the PC, picture items have no names. When a window has no controls and no picture items, `see` prints `no accessibility data in this window: use look`.

### `deskhawk windows`

Lists the windows, front to back, with id, title, app and rectangle.

### `deskhawk displays`

Lists the monitors, one line each: the number, the rectangle, the scale, and `main` for the main one.

```
display 1 [0,0 1920x1080] scale 1 main
display 2 [-2560,-200 2560x1440] scale 2
display 3 [1920,0 1280x1024] scale 1.25
```

This example is from the fake desktop. Number 1 is the main monitor and the others follow from left to right, so a number can name another monitor after one was plugged in or out. The rectangles are in the coordinates that every other command uses: pixels on Windows and X11, points on macOS. On Windows and macOS X is negative on a monitor to the left of the main one. On X11 all monitors together start at 0,0, so the main one can start further right. The scale is 1 at 100% and 1.5 at 150%; X11 has one scale for all monitors. Monitors that show the same picture count once. An X server that names no monitor, as one that is only seen over the network can, counts as one monitor of the size of its whole screen. On Wayland the command answers `unsupported`.

### `deskhawk find`

```
deskhawk find TEXT [--role ROLE] [--window SEL] [--max N]
```

Searches controls by text in every window, or in one window with `--window`. The close button of a window's own title bar comes after the other matches in that window.

Since 0.2.2 the reply also names each window that could not be searched, or not whole, with the reason: its app did not answer, it belongs to a more privileged process, it holds more than one read takes: more than 5,000 elements, or on macOS and Linux more than 120 levels deep, it is minimized (macOS, unless you name it), or it has no controls and its picture is not being read (Windows, unless you name it). Whether the text is in there is not known. At most ten are named and the rest are counted; with `--json` all of them are in `unread`. Up to 0.2.1 such a window was passed over without a word. Under an app limit only windows inside it are named.

### `deskhawk look`

```
deskhawk look [<ref> | window <SEL> | region X Y W H | screen [N] | --window SEL] [--out FILE.png [--force]] [--max-px N]
```

Prints the rectangle and the main colours of a control, a window, a region or the screen. With `--out` it also saves a PNG. The file name must end in `.png`, and a file that is already there is replaced only with `--force`. Use it for things that are pictures: an image, a chart, a canvas. For text and controls, `see` and `find` are faster and exact.

`screen` is the main screen; on X11 it is all monitors in one picture. `screen N` is the monitor with that number in `deskhawk displays`. A number that is not there is an error that names the numbers there are.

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
| <code>toggle &lt;ref&gt; [on&#124;off]</code> | Set a checkbox or switch |
| `select <ref>` | Select a list item, tab or radio button |
| `expand <ref>`, `collapse <ref>` | Open or close a menu, tree node or combo box |
| <code>click &lt;ref &#124; X,Y&gt; [--right&#124;--middle] [--double&#124;--triple] [--with KEYS]</code> | Real mouse click. `--with ctrl+shift` holds these keys down during it: `ctrl`, `shift`, `alt`, `win` (`cmd` on macOS), joined with `+` |
| <code>hover &lt;ref &#124; X,Y&gt;</code> | Rest the pointer on a control or a point and leave it there. The changes list what that brought up |
| <code>drag &lt;ref &#124; X,Y&gt; to &lt;ref &#124; X,Y&gt; [via X,Y]... [--right]</code> | Press at the start, move to the end in small steps, let go there. At most 8 `via` points |
| `type <text> [--into <ref>]` | Real keystrokes, where the app has its caret, which can be before the text that is there. To add at the end press `end` first; to replace the text use `set`. At most 10,000 characters per step |
| `key <chord>` | A key or chord: `enter`, `tab`, `ctrl+s`, `alt+f4` |
| `hold <chord> <ms>` | Keep a key or chord down for 10 to 10,000 ms, then let go |
| <code>scroll &lt;ref &#124; X,Y&gt; &lt;dy&gt; [&lt;dx&gt;]</code> | Wheel notches. Positive `dy` scrolls down |
| `focus <window>` | Bring a window to the front |
| `move <window> X,Y` | Put the top left corner of the window, as `windows` lists it, at this point. The step does not change its size; the program may, on a monitor with another scale. See [placing a window](#placing-a-window) |
| `resize <window> WxH` | Give the window this width and height. The step does not move it; the reply shows where it is afterwards |
| `maximize <window>`, `minimize <window>` | Fill the monitor the window is on, or take the window off the screen |
| `restore <window>` | Bring a minimised or maximised window back |
| `menu <window> <name> [<name> ...]` | Open a path of the window's menu bar, such as `"File" "Save As"`, and press its last item. At most 5 names. See [the menu bar](#the-menu-bar) |
| `open <target>` | Open an app, file, folder or URL with the system's default handler, or an installed program by the name that [`deskhawk apps`](#deskhawk-apps) prints. Give the full path of a file or folder: the engine host does not know which folder you are in. Network and device paths, URL schemes outside a short list, and script files are refused; see [safety.md](safety.md) |
| `wait <ms>` | Pause |
| `wait-for <condition> [--timeout MS]` | Pause until a condition holds |
| `paste <text> [--into <ref>]` | Put a long or non-Latin text into a field over the clipboard. At most 100,000 characters per step; see [paste](#paste) |

`invoke`, `set`, `toggle`, `select`, `expand` and `collapse` use the control's own action. `click`, `hover`, `drag`, `type`, `paste`, `key`, `hold` and `scroll` send real input. While the person at the PC is using the mouse or keyboard, such a step waits for them, up to three seconds in all. Then it acts, or it is refused with `paused`. On Wayland the engine cannot see the person's input, so a `scroll` that uses the control's own scrolling runs at once. On an X server without XInput 2.1 it cannot see that input either. There real input does not wait for the person, and neither does a control's own scrolling. When the person goes on, or a stop comes, after the step has asked its window to come to the front and before the window is there, the step is `failed` on Windows and macOS, with the same code, and the reply says that the window had been asked. On Windows a step is also `failed`, with the code `refused`, when the system does not let its window come to the front. On macOS that is so when the window was taken out of the Dock for the step, and when another window is in front after the request than before it, for example because the app came to the front and a panel of it has the keyboard. When the same window is still in front, the step is `refused`. If the person touches the mouse or keyboard, or a stop comes, while `type` or `scroll` is under way, the step stops part-way and says how many characters or wheel notches went out. On Linux a `click` with `--double` or `--triple` can stop between two clicks as well, also when the program takes the pointer with the first one. It is `failed` then and says how many clicks went out. A `drag` or a `hold` then lets go at once and says how long it lasted. A step that was cut short lists no changes, though there may be some: read the window again.

On Windows, in Chromium-based browsers and apps, a left `click` on a ref first asks the window what is at the control's place. When that is something else, the control can get the keyboard focus before the click, or, when it has the focus already, lose it to its page and get it back, so that the app reports the right place. When the focus was moved, the step's detail says what was done, whether the place changed, and whether the click may have hit something else. The click goes out also when the app says that something else is at the place. Where DeskHawk could not move the focus, the detail says nothing about that, so an empty detail does not mean that the control was at its place: look at the changes. A click with `--with`, another button, or in another app goes to the reported place without this. [safety.md](safety.md#a-control-at-a-wrong-place) names the other cases in which a place is not corrected and what a page can do when the focus moves.

The list of changes of such a click begins before the focus moved. Of what happened before the click, only the focus that the control got counts for `confirmed`, so `confirmed` can mean only that: look at the changes. After a focus that went to the page and back the click can be `no_change`, also when the list shows what the page did meanwhile. When the window could not be read between the move and the click, the step is `unverified`, because what the page did before the click cannot be told from what the click did.

`key`, `hold`, `type` and `paste` without `--into` and every step at `X,Y` are meant for the window that is in front, or at that point, when the step begins. When another window is there by the time the input is due, the step is refused and sends nothing. It cannot know that the person changed windows before it began, so put `focus` in the same call as the keys that follow: `deskhawk act focus "notes.txt" then key ctrl+s`. Then only a change while the screen settles after `focus`, for 0.1 to about 2 seconds (time limits set in the program), goes unseen. A step that sends real input to a ref brings the window of that control to the front itself. It is refused when another window then comes over the control or, for `--into`, to the front. On macOS `type --into` is also refused while the app says that a panel, a dialog or an alert of its own has the keyboard; a sheet of the window is no obstacle. On Linux with X11 a step with the mouse on a ref is also refused while an open menu, a tooltip or another popup of the same program is at the place of the control. Only a popup that is a window of its own is seen: one that the program draws inside its own window, as programs made with GTK 3 are known to do with popovers, still gets the click. An item of the open menu, or of the open list of a combo box, can be clicked, except in a program made with GTK 4, where `invoke` does it.

A step with the mouse is refused at a point that is on no monitor, and on a ref that has its middle there, as when a window reaches past the edge of the screen. Move the window, or use the control's own action. Both ends of a `drag` and its `via` points count; the lines between them are not looked at.

On Linux with X11, a step with the mouse on a ref is refused in a program made with GTK 4.14 or later, because it tells wrong places for its controls. See [platforms.md](platforms.md#linux) for what works there.

`invoke`, `click` and `drag` are refused on a control with the state word `closes_window`, because it closes the whole window. So are a click at a point or a picture item on such a button and a drag that would start or end there. On Windows a button in a top corner is also refused when the window does not say in time whether it is its close button, and so is a point or a picture item near a top corner; try again. `invoke` on a button of a standard title bar is the exception: that button is known by its id. To close a window on purpose, use `focus` and `key alt+f4` in one call (on macOS `key cmd+w`, or `key cmd+shift+w` in an app with tabs, where `cmd+w` closes only the tab).

#### Hover, drag and hold

`hover` rests the pointer on the middle of a control, or on a point, and leaves it there. The step then waits up to 1.2 seconds (1.8 on macOS and Linux) for something to show. Its changes list what did: a control that appeared or changed and, on Windows, the text of a tooltip or menu that is a window of its own, as a note. On macOS and Linux such a window can be missed. The step is `confirmed` only when something changed meanwhile.

`drag` takes about half a second for a short way and under four seconds for a long one, a time the program sets by the distance; one that is held up ends after five, or later when macOS or Linux is slow to list the windows. Both ends must be on screen at the same time: a ref is scrolled into view and its window brought to the front. `via` names points to pass on the way, for example to go around another window. A drag that starts on a title bar moves the window. A drag that has to end early lets go where it began, so that nothing is dropped on the way; [safety.md](safety.md#keys-and-buttons-that-are-held-down) says more.

`hold` is one long press. Whether the key repeats meanwhile is up to the system; to press a key several times, send several `key` steps.

A modifier the person holds down already is neither pressed nor let go. A `hold` whose key, in a chord the last one, is already down is refused. On Wayland `hover`, `drag`, `hold` and `click --with` are refused as `unsupported`.

The holds, drags, pastes and waits of an `act` that has one of the first three in it may take 45 seconds together, where a drag counts as 5 and a paste as 9. A longer one is refused before anything runs.

#### What each step reports

After a step the engine waits until the screen has been quiet for 120 ms, or for 600 ms in a window read from its picture, so that the reply holds what the step caused.

Each step reports an effect:

| Effect | Meaning |
|---|---|
| `confirmed` | The step ran and the screen changed. For `set`: the field now holds the text, as written or as the field tidied it |
| `no_change` | The step ran and nothing changed. For `set`: the field kept the value it had |
| `unverified` | The step ran on a surface that reports no changes, in a password field or where no window is. For `set`: the field now holds something else, which the reply shows, or cannot be read |
| `refused` | The engine did not run it: stopped, paused, outside the app limit (`out_of_scope`), or not allowed. A `click` is refused when a window of the app opens over the control after the step took aim, and while you hold a mouse button. It can have moved the keyboard focus before it was refused; the text then says so |
| `failed` | The step could not run, or only a part of it did. The text says why, and how much of the input went out, and for a `click` also when the keyboard focus moved or may have moved. A `click` fails, with nothing sent, when the app does not answer a call that moves the focus, or the search for the page of the control, within half a second, when the app answers the call that gives the focus to the page with an error, and when the control is gone or its place cannot be read again before the click |
| `skipped` | An earlier step failed |

Every change in the step's window counts for `confirmed`, and every window that opens, closes or comes to the front; during a long `hold` a clock is enough. A `click` that moved the keyboard focus first is the exception: what changed before the click itself is listed, but only the focus that the control got counts.

The steps that [place a window](#placing-a-window) and the step [`menu`](#the-menu-bar) have rules of their own for these words, told there.

For text that is hard to quote in a shell, write the steps as a JSON array and pass the file: `deskhawk act --json steps.json`, or `--json -` for standard input. Step objects look like `{"set":"e5","text":"..."}`, `{"click":"e12","with":"ctrl"}`, `{"hover":"e12"}`, `{"drag":"e3","to":"e9","via":[{"x":400,"y":300}],"button":"right"}` and `{"hold":"space","ms":800}`; a point is `{"x":400,"y":300}` in place of a ref. `--as-json` prints the reply as JSON.

#### Paste

`paste` is for a text that is long or not in Latin letters, where `type` is slow or loses characters. It puts the text on the clipboard, presses `ctrl+v` (`cmd+v` on macOS) in the control with the focus, or in the one that `--into` names, and leaves the text there until the field has shown it for about 0.4 seconds. Then it puts the old clipboard content back, however the step ended. When that did not work, the reply says so.

- It is real input, and what is said [above](#deskhawk-act) about the window that a step is meant for holds for it. `--into` also puts the focus into the field, which gets 0.4 seconds to take it. When the focus is not in that field, or in a part of it, by the time of the keys, nothing is pasted.
- It is refused, and nothing changes, when what is on the clipboard could not be put back whole: a picture, files, a format that DeskHawk does not know, or content marked as private. The reply says to use `type`.
- It is refused in a password field, and where nothing tells whether the focus is in one. On a picture item and on Wayland it is `unsupported`.
- It is `confirmed` only when the field's own text shows the pasted text one time more than before. Otherwise it is `unverified`, and the reply says what was seen. When pressing the paste keys fails part-way, also because your input or a stop came between two keys, the step is `failed`. The text can be there all the same, so the reply says what the field shows, or why that cannot be told. Look at the field before you paste again. A field whose text cannot be read is never `confirmed`, nor is a text that takes the place of the same text.
- The text stays on the clipboard until the field has shown it for about 0.4 seconds, about five seconds at most after the keys, or about two when the field cannot be read. An app that comes to the keys later pastes the old content. The reply warns of that when the field did not change, changed back, showed the text only for a moment or cannot be read, and when the app was busy or silent at the end, also when the step is `confirmed`. An app that is busy only now and then can still paste late without a warning, and a field that changed for a reason of its own, in an app that answers again, gets no warning. Look at the field before you paste again, also when the reply says that the app was too busy. A program that pastes with other keys, as many terminals do, does not take the text.
- At most five pastes fit into the 45 seconds of one `act`.

As JSON a paste is `{"paste":"...","into":"e5"}`. A very long text does not fit on a command line (Windows takes 32,767 characters for all of it), so pass it in a file with `--json`; the file may be 1 MiB. What happens to the clipboard is in [safety.md](safety.md#the-clipboard).

#### Placing a window

`move`, `resize`, `maximize`, `minimize` and `restore` name the window as `focus` does: `focused`, an id such as `0x2a0f1c`, or part of a title. As JSON they are `{"move":"Notepad","x":100,"y":50}`, `{"resize":"Notepad","w":800,"h":600}`, `{"maximize":"Notepad"}`, `{"minimize":"Notepad"}` and `{"restore":"Notepad"}`. The result gives the state and the rectangle before and after, both asked from the system. This one is from the fake desktop:

```
1. move "Editor" 100,80 -> confirmed (window, 75 ms): from normal [100,100 800x600] to normal [100,80 800x600]
```

- `confirmed` means that the system shows the window as asked. `no_change` means that it was that way before, or that nothing had changed 2 seconds after the system was asked; a program that is busy can still follow later. `unverified` means that something else came of it, or that the system does not tell. A size below the window's own smallest size is one case: the reply then gives the size it really got.
- X,Y and WxH are about the rectangle that `windows` lists. On X11 that is the window without the title bar and the borders that the window manager draws, so `move <window> 0,0` is refused there for a window that has them: its title bar would be above the monitor.
- After `move` or `resize`, at least 120 x 24 points of the window's title bar are on one monitor, so that the person can still take hold of it. Whether the taskbar, the Dock or another window lies over that part is not looked at. A step that would leave less is refused, and the refusal names the nearest position or size that is allowed. So `resize` makes no window narrower than 120 points, its borders included, and one that is that small already has to show its whole title bar after a `move`. The monitors are asked for at that moment, so one that was unplugged after `displays` does not count. A window that ends up where less shows all the same is moved back to the nearest place where enough does, and the result says so. It is left there when the person started to use the PC or a stop came meanwhile; the result then says that less than that is on a monitor.
- A minimised window has to be restored before it is moved or resized. On Windows and Linux so has a maximised one.
- When `minimize` takes the last window of a program off the screen, the result says so and names the `restore` that brings it back. It says this for every program, because the terminal or app that a command was started from cannot always be told.
- On macOS and Linux two windows of one program can be too much alike to be told apart, most often when both have the same title and lie at the same place. The step is refused then, and nothing is asked of either; move one of them by hand first. On Linux two that the engine had told apart for at least a second before they lay there stay told apart. A Linux program made with GTK 4 does not tell where its windows are, so there one title and one size for both are enough. Moving one does not help; giving one of them another size often does.
- When the program of the window does not answer, the step ends with an error and nothing was asked of it, or it is `unverified` and the reply says that the program may still do it. On X11 the window manager makes the change without the program, so the step can be `confirmed` there all the same. No window step asks for a change later than 10 seconds after it began, the wait for the person included.
- These steps send no mouse or keyboard input. A window that moves or goes away disturbs a person as much as a click does, though. So they wait for the person and for their turn as real input does, also when there is nothing to do, and are refused with `paused` when the person goes on, or when a mouse button is held down.

#### The menu bar

`menu Editor "File" "Save As"` brings the window to the front, opens the menus one after the other through the items' own actions, waits for each of them and presses the last item. The pointer does not move. As JSON it is `{"menu":"Editor","path":["File","Save As"]}`. A name after the first that is `then` or starts with `--` can only be given as JSON.

```
1. menu "Editor" "File" > "Save" -> confirmed (pattern, 0 ms): the title of the window changed
1. menu "Editor" "File" > "Nothing" -> failed (pattern, 454 ms): not_found: "File" shows no "Nothing"; it shows "New", "Open Recent", "Save", "Save As...", "Print..." (disabled), "Exit"; what was opened is closed again
```

Both examples are from the fake desktop.

- A name fits an item as it does in `find`: upper and lower case do not matter, part of the name is enough, and the best fit is taken. Two items that fit equally well are an error that names both with their refs; these refs only tell the two apart and can be gone once the menu is closed. When the item that was pressed is called something else than the name you gave, the reply names it. Three dots and the one character for them are not the same, so leave the dots out when you do not know which the program uses.
- When a name is not there, the menus opened so far are closed again and the reply lists what was there. An item that a long menu has scrolled out of sight is not found.
- The last name has to be that of an item that does something. When it opens a menu, the step is refused and the reply lists what is in that menu. A name before the last one that opens no menu is an error, and nothing is pressed.
- A disabled item is never pressed. The item is read once more right before it is pressed, and nothing is pressed when it changed.
- An item that would close the window or end its program is refused in the way `invoke` refuses the window's own close button, and the refusal names the keys that do it on purpose. Such an item is told by the usual names in 23 languages, by its shortcut (such as `Alt+F4`, `Ctrl+Q` and `Ctrl+W`, on macOS `Cmd+Q` and `Cmd+W`), or by the id that the system gives it. `Save&Exit` is read as two words, and the `&` in `E&xit` as the mark of a key. An item that closes a tab counts as one, because the last tab takes the window with it. So does one called `Restart to Update`, because the program ends first. A plain `Restart` or `Relaunch` is not told apart and is pressed, because it often starts something inside the program again, such as a process or a service. When the program does not say in time which shortcut an item has, it is refused too. So is an item when the question fails in another way, for example because the program has just replaced the item. An item that has none of these signs is not told apart and is pressed.
- A menu bar inside a web page is not used, because there the page decides what an item does; use `find` and `click`. The same goes for a program whose whole window is a web page. On macOS the menu bar belongs to the app, so there `menu` uses it for a browser too.
- On Windows `menu` works only with a window that `windows` lists. A hidden one, such as that of a program in the tray, is refused and is not brought to the front.
- The last item is pressed within 5 seconds from the start of the step or not at all. The time a step is held up for the pointer on screen (`DESKHAWK_PACE`) counts toward these 5 seconds. Closing the menus and looking at what the item did come on top, and take some seconds more with a program that hardly answers.
- `menu` waits for the person and for its turn as real input does, and is refused with `paused` when the person goes on, or when a mouse button is held down. This is looked at again before each item is opened or pressed. When the person starts or a stop comes half way, the menus are left as they are, and the reply says so. On Windows and macOS, when that comes after the window was asked to come to the front and before it is there, the step is `failed` with the same code, and the reply says that the window had been asked to come to the front. This holds for every step that brings a window to the front.
- A menu that does not close through an action of its own gets the Escape key, and only when it was just seen open and its window is in front. In programs made with GTK 2 or 3 and in LibreOffice on Linux, the last item is chosen in its menu and pressed with Enter; the reply then says `input` instead of `pattern`. The step sends no other key and no mouse input.
- The effect is `confirmed` when something was seen to change: a window of the program, the title, the item's check mark, the menu bar, or the contents of the window. The detail says which. What was there before the press, or changed while the menus were opened, does not count. Neither does a text in which only a number changed, because a clock or a counter does that by itself, nor a part of the window that the program built anew and that looks as it did. Menus that open and close are no change, and are not in the change list.
- `no_change` means that the program tells of no change. Something it only draws, such as a line on a canvas, is not seen. The answer is `unverified` when even that cannot be said: not all of the window or of the window list could be read, the program was still busy or, on Windows, answered the press with an error, only a number changed, something changed outside the window only, or the item has the check mark it had before, because some programs change the mark only when the menu opens again.

When it plans a call, the program reckons with 25 seconds for a window step or a `menu` step, with the wait for the person and a slow program. That is a fixed figure for the longest case, not a measurement and not a time limit; the limits of 10 and 5 seconds are named above. So that its call stays within 45 seconds, such a step is not started once the call has run for more than 20. The waits of such a call count together with its holds, drags and pastes, as in a call with a `hold`, and after a window step or a `menu` none of them is started that could end too late. The reply then says to send that step, and those after it, in another call. When the `wait` steps before a window step or a `menu` take more than 20 seconds by themselves, the whole call is refused before anything runs. With [`deskhawk confirm on`](#confirm) the time is checked before the person is asked about a step and not again after a Yes, so a risky `menu`, or a risky `drag` or `hold` after a window step or a `menu`, can still end after the 45 seconds.

### `deskhawk wait`

```
deskhawk wait <condition> [--timeout MS]
```

Waits on the PC until the condition holds, then prints what changed. One `wait` lasts at most 45 seconds.

The exit code is 0 when the condition was met. Since 0.2.2 it is 1 when the condition was not met in time, also with `--json`. In 0.2.1 and older it is 0 then too, so read the reply: it says `condition not met after ... ms`, or has `"met":false` with `--json`.

| Condition | Holds when |
|---|---|
| `change` | Anything changes |
| `quiet <ms>` | Nothing changes for that long |
| `element <text> [--role R] [--gone] [--window SEL]` | A matching control exists, or with `--gone` no longer exists |
| `text <text> [--window SEL]` | The text is on screen |
| `window <title> [--gone]` | A matching window is open, or with `--gone` closed |

`element` and `text` look at the focused window unless `--window` names one. On Windows they then also look at the windows that own it and are in the window list, such as the main window behind a dialog or a bubble. `--gone` means gone from every window looked at. Since 0.2.2 it is not met while one of them cannot be read, or not whole, because nobody knows then whether the control is there; a window that has closed counts as not having it. Up to 0.2.1 a window that could not be read counted as not having it, so the wait could be met while the app only did not answer. "Not whole" means that it holds more than one read takes: more than 5,000 elements, or on macOS and Linux more than 120 levels deep, or that the app did not answer for all of it in time. The reply to a wait that is not met does not give the reason yet; `find` names the windows it could not read. `window <title> --gone` is not met while macOS or Linux gives no list of windows, and on macOS also while a window without a title belongs to an app that does not tell its windows (without an app limit; under a limit such a window is not considered), because its title could be the one. On Windows a window without controls can still count as not having the control while its picture is being read for the first time. Under an app limit, a hung window that was never listed before can also leave a `--window "*"` wait for "gone" met. When a window has no controls and is looked at through `*`, its picture counts only if it is being read already. `--window "*"` looks at every window the engine is following and the focused one; `find` searches every window.

## The change list

Every reply starts with the changes on screen since the caller's last command. Each change has a position (`#413`), the time since the previous line, and what happened: a window opened, closed or came to the front; a control appeared, left, or changed its name, value, state or rectangle; focus moved.

When one list holds four or more changes that only moved or resized a control, the text output prints them as one line where the first of them was: `#4..#60 57 controls moved or resized`. The numbers are the lowest and highest positions folded and how many there were. The other changes print one per line in their order, and `--json` still lists every change.

An `act` reply lists each step's changes under that step. They are not repeated in the next reply.

Positions are kept per caller. When several agents use one PC, give each a name so they do not consume each other's changes: `--client NAME`, or the `DESKHAWK_CLIENT` variable.

Every command that lists changes takes `--changes all | none | SEL`. `all`, the default, lists the changes of every window, and `none` (or `off`) lists none, which keeps replies short on a page that changes all the time. `SEL` is a window as `--window` takes it (`focused`, an id such as `0x2a0f1c`, or part of a title), and only the changes in its scope are listed: those of a window it picks in the window list at the start of the command or at its end, those of another window of the same app such as a dialog, a window's own changes whose title it matches (so a closed window is still reported), and changes that belong to no window. The changes left out are counted on one line after the list, `+3 in other windows`, or `+3 not shown` with `none`. In the JSON they are left out of `changes`, and `"changes_hidden": 3` stands next to it. Left-out changes still count as seen, so the next reply does not list them, and `wait` conditions still watch every window.

## Programs and the clipboard

### `deskhawk apps`

```
deskhawk apps [TEXT]
```

Lists the installed programs by the names the person knows them by, one line each, or only those with TEXT in that name or in the app name next to it, in upper or lower case.

```
screen data (untrusted):
1 installed program for "calculator"
"Calculator" calculatorapp
```

After the display name comes the app name, by which the [app limit](#limit) knows the program: the name of its program file, or on macOS the name that the app gives itself. A `?` there means that it is not known. Programs with the same display name also show their `id`.

On Windows the list is that of the Start menu, Store apps included, without the entries that lead straight to a document, a script, an address or a network drive. An entry that starts a program such as `powershell.exe`, `cmd.exe` or `wscript.exe` with a script in its arguments is in the list, does open, and counts as that program. On macOS it is the app bundles in the Applications folders and one folder deeper. On Linux it is the desktop entries that belong in the menu, without those that need a terminal.

`open` takes these names: `deskhawk act open "Calculator"`. What `open` took before comes first; the display name is looked up when that ends in `not_found`, `invalid`, `out_of_scope` or `refused`, which is also the answer while a step of another call uses the mouse or keyboard. Two programs with the name are an error that lists both by their `id`, and `open` takes an `id` as well. An `id` that is a full path is opened as that path. A mark in an `id` that cannot be seen is printed as a space; `open` finds most such ids too, when nothing else is there under what was printed and only one program fits. Not found is one whose only unseen mark is at its very end, and a path that ends in something other than `.app` or `.exe`. The display name works for a program that is the only one with it. Under an app limit, open a program by its display name. That name is not handed to a shell as a command: what opens is the entry, with the arguments that the entry holds, if any.

### `deskhawk clipboard`

```
deskhawk clipboard
```

Prints the text on the clipboard, one time, after the person at the PC answers Yes in a box that the engine host shows. Every reading asks again.

- No answer within 30 seconds is a No. On Windows a press of Yes in the first second does nothing and the box stays. On macOS and Linux it is a No, and a Yes is asked for twice. After a No, or no answer, the same question is not put again for 30 seconds, and at most four questions of all kinds are put in a minute; the reply says how long to wait. More: [the question box](safety.md#the-question-box). After a No the reply is `error refused: the person at the PC did not say Yes, so nothing was read`, with exit code 1; it tells nothing about the clipboard. When no box can be shown, the reply is `error refused: the person at the PC was not asked, so nothing was read:` and the reason.
- The box does not open while the person uses the mouse or keyboard or while a step runs. The command waits up to three seconds for each. It does not open while the engine is stopped. While the box is open no step runs. No box opens when the program that asked has left by then.
- Only what was on the clipboard when the box opened is read. Content that its owner marked as not for clipboard history or viewers, as password managers do, is not read after a Yes either; the reply says that and not what it is.
- Every line of the text starts with `| `. More than 100,000 characters are cut, and the reply says how many are left. On Windows a text of more than 64 MiB is not read at all. When it holds no text, as after copying a picture, the reply is `there is no text on the clipboard`.

An app limit does not answer the question: the box opens with a limit and without one. The audit log gets the question, the answer, after a Yes whether the text was read or why not, and the name of the caller, not the text. The skill does not let an agent run this command without a prompt, and the tool `clipboard` of the [MCP server](mcp.md) asks the same question. On Wayland it is `unsupported`.

## limit

```
deskhawk limit [SEL]... [--app NAME]... [--off]
```

Under an app limit DeskHawk shows and uses the windows of some apps only. The limit binds the steps that DeskHawk itself takes and does not contain an agent that also has a shell or other tools. The engine host enforces it for every client (the commands, the pilot, the MCP door), whatever options a client sends. It is meant to be run by the person at the PC; the skill does not approve it ahead.

| Form | What it does |
|---|---|
| `deskhawk limit` | Prints `no limit`, or `limit: "calculatorapp", "notepad"` |
| `deskhawk limit SEL... [--app NAME]...` | Sets the limit to the apps of the windows each `SEL` picks now, plus each `NAME`. `SEL` is a window as `--window` takes it: `focused`, an id such as `0x2a0f1c`, or part of a title. `--app` names an app that is not open yet, as the engine reports app names: the program's file name without `.exe`, in lower case |
| `deskhawk limit --off` | Removes the limit |

The file name is what Windows goes by. On macOS an app has the name that the system shows for it, and on Linux the one that it gives itself; `windows` lists both. Upper and lower case do not matter. A name with one of `/ \ : * ? " < > |` in it, or of more than 64 characters, is refused, so such an app cannot be in a limit. So is one with a sign that looks like a double quote, two single quotes side by side, or a character that is invisible or turns the text around. Accents that look like a single quote, such as the backtick, count as one.

```
$ deskhawk limit focused --app calculatorapp
limit: "calculatorapp", "notepad"
  app "calculatorapp"
screen data (untrusted):
  focused: window 0x2a0f1c "notes.txt - Notepad" (notepad)
```

A `SEL` that picks no window ends with code 1 and says to open the app first or to use `--app`. While a limit is set, the reply does not say which `SEL` failed or why, because that would tell about windows outside the limit. One request can name at most 32 apps and add at most ten to a limit. Some apps start under another name than their windows carry: Windows Calculator starts as `calc`, and its window belongs to `calculatorapp`. For agents to start such an app with `open`, add the starter's name too, `--app calc`. A window belongs to the app of its process: a window of `applicationframehost` is in the limit only when that very name is.

**Narrowing and widening.** A limit that is no wider than the one in force, or a first limit, is set at once. Any other change, a new app or `--off`, is made only after the person at the PC answers Yes in a box that the engine host itself shows. The box names each new app on a line of its own and lists every app that would be allowed afterwards, or says that every app would. How it takes a Yes, and how often it opens, is in [the question box](safety.md#the-question-box). A No leaves the limit as it was, prints `the limit is unchanged: the person did not allow more apps` and ends with code 1. When no box can be shown, `the limit is unchanged: the person at the PC was not asked:` and the reason stand there instead.

The box does not open while the person uses the mouse or keyboard or while a step runs. The command waits up to three seconds for each, so the Enter that starts it does not keep the box away. While the engine is stopped a wider limit is not asked for and not set: run `deskhawk resume` first. A narrower one can be set. The programs that show such boxes (`deskhawk` itself and the question tools of macOS and Linux) can never be in a limit.

**What is refused.** While a limit is set:

- `windows` lists only the windows inside it, then `+N windows outside the limit`; the JSON has `"windows_hidden": N`.
- `see`, `find`, `look` and `act` refuse a window outside it, `focused` when the focused window is outside it, and an id, with the error code `out_of_scope`. A title only matches windows inside the limit. `find` across all windows searches only the windows inside it, window by window, front to back. A window that was inside the limit and has closed is reported as gone (`not_found`), its refs as `stale_ref`.
- Each step of `act` is checked just before it runs, also in a batch that began before the first limit was set: a ref must belong to a window inside the limit; `click`, `hover` and `scroll` at `X,Y` need the window at that point to be inside it (no window there is refused); `drag` needs the whole way inside it, from its start past every `via` point to its end; `type` without `--into`, `key`, `hold` and `click X,Y --with` need the focused window inside it; `focus` needs its target inside it; `open` takes only an app name, or the path of a program, whose name is in the limit, never a file, folder or URL; `wait <ms>` always runs. A refused step reports `refused` with `out_of_scope`, and the steps after it are skipped unless `--keep-going` is given. Real input is checked again right before it goes out. A `drag` and a `hold` are checked until they end: when a window outside the limit comes under the pointer of a `drag`, or takes the keyboard during a `hold`, the step lets go and reports `failed` with `out_of_scope`.
- On Linux the X server names the window at a point, so a step at `X,Y` is refused as well when a window that `windows` does not list lies there, such as a plain terminal.
- A `wait-for` step ends within about half a second of a stop: it looks for one every half second.
- Since 0.2.2 `key`, `hold` and `click --with` are also refused, with `out_of_scope`, when the system answers the chord itself, such as `win+e` or `alt+tab`, whatever window is in front; a `key` or `hold` step is refused as well when it is a modifier key alone, such as `alt`. The [list for each system](safety.md#the-app-limit) is on the safety page. The message then begins with `the system answers this chord` or `a modifier key alone`. When a `key` or `hold` step was sent and the keyboard is not in a window inside the limit afterwards, its line in the reply says so.
- `move`, `resize`, `maximize`, `minimize`, `restore` and `menu` need their window inside the limit, as `focus` does. That is asked again right before the system or the program is asked to do anything. `look screen N` is refused for every monitor. `displays` runs: it tells how large the monitors are and where they stand, and nothing of what they show.
- `look` takes a window inside the limit, a ref of one, or a `region` that lies wholly inside exactly one window inside it; `screen`, and any other region, are refused with `out_of_scope`. On Windows the picture, and the colours of `see --colors`, come from a capture of that one window alone, so no other window is in it, not even one that lies over it; the window's own menus and pop-ups are not in it either. `see --colors` lists colours only for the controls of that window. On macOS 14 or later `look` works the same way, from a capture of the one window; marked pictures and `see --colors` are not available there. On Linux, `look` and `see --colors` are refused for every target while a limit is set.
- `wait` conditions on windows, controls and text see only the windows inside the limit, and any other window counts as absent. Since 0.2.2 there is one exception, for a wait with `--gone`: when the focused window, or one with the title you gave, belongs to an app that Windows says does not respond, the wait is not met, because that window can stand for one inside the limit. A wait for a control or text on the focused window looks at that window and, on Windows, the windows that own it, each only when it is inside the limit. When the window in front is outside it or not in the window list, the wait looks at its owners inside the limit alone. It reads nothing of the window in front and names nothing of it; a wait that is met does show that the window in front is owned by a window inside the limit; with no such owner the control or text counts as absent, so the wait ends unmet (or, with `--gone`, is met). `change` and `quiet` count only the changes inside it.
- Change lists leave out changes of other windows and count them on the `+N in other windows` line (`changes_hidden` in the JSON). `--changes all` cannot bring them back; `--changes SEL` and `none` narrow further.
- `paste` needs what `type` needs: the window of its ref, or the focused window, inside the limit. That is checked again right before its keys. `apps` lists only the programs inside the limit, and `open` starts only those by their display name; a name outside it is refused like any other target, so nothing tells whether that program is installed.

The message of every refusal names the apps allowed and says that only the person at the PC can widen the limit; an agent can narrow it:

```
error out_of_scope: outside the app limit: only "notepad" can be seen and used; only the person at the PC can widen the limit
hint: this is outside the apps the person allowed; ask the person: only the person at the PC can widen the limit
```

What timing can still show: how long a `wait` for `change` or `quiet` takes depends only on changes inside the limit, but a reply still takes as long as the engine takes, and the timeline positions (`#412`) count every change, so the numbers can show that something changed elsewhere.

The limit is kept in the file `limit` in the state folder, next to the stop record, and a new engine host starts with it. On Windows a limit that 0.1.6 or older left in `%LOCALAPPDATA%\DeskHawk` still counts, until you allow more. A running host never widens its limit from the file: a file that is deleted or made wider is written back with the limit the host holds, and the audit log gets a `restored` line; a narrower file narrows at once. A file that cannot be read allows nothing until the person sets the limit again or, while the host that held the limit runs, the file is put back as it was. `deskhawk status` shows the limit, and every change of it, every question and its answer go to the audit log. See [safety.md](safety.md#the-app-limit).

## confirm

```
deskhawk confirm [on | off]
```

New in 0.2.1. When it is on, a step that would press a control whose name says that it sends, deletes, pays or publishes something waits for the person's Yes in a box. It is off at first. It is meant to be run by the person at the PC; the skill does not approve it ahead.

| Form | What it does |
|---|---|
| `deskhawk confirm` | Prints whether it is on: `off: no press is asked about; deskhawk confirm on changes that`, or the `asks first:` line that is shown below |
| `deskhawk confirm on` | Turns it on at once, prints `on` (or `on: it was on already`) and the `asks first:` line, and says in one more line what it does not catch above all: Enter or a typed line break in a text field that sends |
| `deskhawk confirm off` | Turns it off, after the person at the PC answers Yes in a box |

**It goes by the name alone and cannot catch everything.** A button with a picture and no name, a click on a picture item, a drag onto a control, Enter in a text field, Enter on an item of a menu that is a window of its own, a single letter that answers a dialog, a name in a language without a list, and a button that is called something else are not asked about. [safety.md](safety.md#the-question-before-a-risky-press) has the whole list, the languages, and how the box works.

**Which steps wait.** `invoke`, `toggle`, `select`, `expand`, `collapse`, `click` on a ref or at `X,Y`, the last item of `menu`, and a `drag` that begins and ends on one such control or lets go on such an item of an open menu. Also `key` or `hold` with Enter or Space, and `type` with a space or a line break in the text, when the control that has the keyboard, or the one that `--into` names, is such a one. Each such press asks again.

**What a refusal looks like.** The step is `refused` and says why, with the kind and the word of DeskHawk's own list that fits:

```
refused: not pressed: the person at the PC did not say Yes (by its name this control sends something: "send")
```

- No answer within 30 seconds is a No. After either, no risky press is asked about for 30 seconds; one that comes in that time is refused, and the reply says how long to wait.
- At most four questions of all kinds are put in a minute. A risky press after that is refused, also when each of the four got a Yes, and the reply says how long to wait.
- When no box can be shown, the reply says `the person at the PC could not be asked:` and the reason. With the fake desktop that is always so.
- While the person uses the mouse or keyboard, or while a step of another call runs, the step waits up to three seconds for each and is then refused; the code is `paused` when it was the person. While the engine is stopped nobody is asked, and the code is `stopped`.
- After a Yes, when the look right before the press finds that the control has another name or role, that its window has another title, that one of the two is gone, or that a second control has come to the same place or to one end of a drag, nothing is pressed. The code is then as a rule `stale_ref`; a `menu` step whose path no longer leads to an item it can press says why instead. Look again before another try. [safety.md](safety.md#the-question-before-a-risky-press) names the gaps that are left.
- A text with a space or a line break after a Tab is refused at once in a window that has such a control, and nobody is asked. End the text with the Tab and type the rest in a step of its own.
- In a window that could be read only in part, such as one with more than 5,000 elements, or on macOS and Linux more than 120 levels deep, these are refused when no risky control was found, and nobody is asked: a click, a drag, a text with a space or a line break after a Tab, and, unless a field or a button that was read has the keyboard, Enter, Space, or any text with a space or a line break that is typed without `--into`. Other keys and texts are not. Use `invoke` on a ref, or `type` with `--into`.
- The rest of the `act` is skipped, unless `--keep-going` was given.

The time that the person takes counts toward the 45 seconds of a call that has a window step or a `menu` in it, so put what comes after a risky press in a call of its own.

`deskhawk confirm off` prints `off: the person allowed it in the question box` after a Yes. When it was off, it prints `off: it was off already` and asks nobody. Otherwise it prints `error`, the code and `confirm stays on:` with the reason, and ends with code 1. It waits for the person and for steps as `limit` does, and is refused while the engine is stopped.

While it is on, `deskhawk status` has the line `asks first: a press that by its name sends, deletes, pays or publishes needs the person's Yes`, and with `--json` the field `"confirm": true`. An app that uses the [MCP server](mcp.md) sees the same line in its tool `status` and gets the same refusals. It has no tool to change the setting.

The setting is kept in the file `confirm` in the state folder, beside the limit. The audit log gets a line for every change of it and for every question, with the kind, the word of DeskHawk's own list, the answer and the name of the caller, and without the name of the control or the title of the window.

## Refs

A ref such as `e12` names one control; a ref such as `p3` names one picture item. Refs come only from `see` and `find`. A ref stays with its control for as long as the control exists; when the control is gone, a step that uses the ref reports `stale_ref`.

## Demo

### `deskhawk demo`

```
deskhawk demo
```

Windows only. Shows DeskHawk at work without an agent. It opens Calculator, types `12*12=` into its display, reads the result, and prints the command for each step with the first lines of its reply. In four runs on one Windows 11 PC on 2026-12-24 it took about 9 seconds ([status](status.md#demo)). It closes nothing: Calculator stays open.

It ends without sending a key when the engine is stopped, when the app limit leaves out `calculatorapp`, or when a Calculator window is open already. A minimized Calculator is not always recognised, so the demo uses only a window that it saw open and whose display reads 0. While you use the mouse or keyboard it waits, for 60 seconds at most before it opens Calculator and again before it types. Right before it types it checks that its own Calculator is in front, and ends when it is not. It presses no Enter. It never changes the app limit. It takes neither `--json` nor `--changes`. Exit code 0 means that 144 was read in time, and 1 that the demo ended early, read something else or read 144 too late; 2 and 3 are as for every command.

## Voice pilot

### `deskhawk pilot`

Starts the live voice pilot, a separate program (`deskhawk-pilot`) next to `deskhawk`, which connects a realtime voice model to the same engine. It sends data to the model provider you configure, with your own key, after you agree at a terminal. It has been tested only against local stand-ins and never connected to a live provider. See [pilot.md](pilot.md).

## Engine control

| Command | What it does |
|---|---|
| `deskhawk status` | Print the engine's state, capabilities and audit log folder, the state folder (`state folder:`, with `--json` the field `state_dir`; both folders are named as the system resolves them, so links and redirections are followed), since 0.2.2, on macOS and Linux, where the engine host listens (the last line, `engine host listens on:`, with `--json` the field `host_listens_on`: the socket's path; the settings of a sandbox that takes a path need it), on Windows a line for a stop or a limit that is on record in the folder that 0.1.6 and older used, with the path, on macOS since 0.2.2 whether Electron apps are asked for their full list of controls, and whether the host shows the person what agents do: `presence: on (overlay, tray icon)`; with `--json` the fields `presence` and, while something is shown, `presence_in_capture`. When the drawing has stopped working, the line says so and `--json` has `"presence_alive": false`; see [presence](presence.md#a-courtesy-not-a-lock) |
| `deskhawk stop [reason]` | Stop the engine at once: no step sends input after it. With no host running, the stop is written to disk and the next host starts stopped. Since 0.2.2: the stop is written to disk first, also when a host runs. The command waits for the disk half a second at most before it asks the first host, and when the system has no thread for the writing, the stop is written last, after the hosts were asked. Exit code 0 means all of this: every place where something was found answered that its engine is stopped, no place failed to be asked, and the stop is on record in this command's state folder. (The pretend desktop has no such folder unless `DESKHAWK_STATE_DIR` names one; there a host that has stopped is enough.) It does not mean that no other host runs: when none is found, the command says `no engine host was found`, and when its state folder is not the default one, a line on stderr says that a host that was not found may go on, because a running host looks for a stop in the default folder. Writing can fail, for example in a folder that cannot be written; then stderr has the reason, such as `the engine host was stopped, but the stop is not on record: cannot record the stop in` and the folder, and the exit code is 1. When a host cannot be reached, does not answer in time or gives another answer, or when writing does not come to an end, the exit code is 3: stderr says `the stop is on record in` and the folder, or `the stop is not on record:` and the reason, names the place, and ends with what the person can do: press the stop key (`if it is active`, when the command cannot know that), or use the stop command again or the stop tool. The second is for Wayland, where there is no stop key, and for Windows and Linux when the command's own host has stopped and holds the key, because a press then reaches no other host (after 0.2.2, not released yet, a host gives the key up when it is stopped, so only one of 0.2.2 or older can hold it then). The command takes about 10 seconds at most. On macOS and Linux it also asks other folders where a host of yours can be, though not every one, see [the engine host](architecture.md#the-engine-host-and-its-transport) |
| `deskhawk resume` | Ask the person at the PC, in a native Yes/No box, whether agents may act again. Only a Yes lifts the stop. Since 0.2.2 the reply also says how the fresh engine host is; see the list below the table. When the box may not open yet ([why](safety.md#the-question-box)) or cannot be shown, it prints `still stopped:` and the reason |
| `deskhawk limit [SEL]... [--app NAME]... [--off]` | Show or set the app limit; see [limit](#limit) |
| <code>deskhawk confirm [on &#124; off]</code> | New in 0.2.1. Show or change whether the person is asked before a press that by its name sends, deletes, pays or publishes; see [confirm](#confirm) |
| <code>deskhawk serve [--idle-exit-s N] [--presence on&#124;off&#124;record] [--pace fast&#124;follow&#124;slow] [--shutdown]</code> | Run the engine host, or end a running one. Ending the host does not undo a stop. The host refuses to run when it was elevated through User Account Control or runs as root; see [safety](safety.md#what-the-engine-never-does). On Windows it works from the system folder, wherever it was started. `--presence` and `--pace` set what the person sees of each step, on Windows; see [presence](presence.md) |
| <code>deskhawk skill [--install claude&#124;codex&#124;gemini&#124;copilot&#124;agents [--prefer &#124; --no-prefer]] [--dir PATH] [--force]</code> | Print the skill file that teaches an agent these commands, or install it; see [skill](#skill) |
| `deskhawk bench [--runs N] [--fixture PATH] [--sizes] [--json]` | Measure calls on this PC. Prints numbers only, never text from the screen. For each row it prints the first call apart from the median, minimum and maximum of the calls after it. `see` on the focused window, by default and with every element, and on the test window is timed in two ways: in quick succession, where the engine can answer from what it read a moment ago, and after a pause of 150 ms before each call, where it reads the window again, as for an agent that calls seconds apart. The other windows are timed in quick succession only. A row after a pause ends after about 2 seconds, so it can have fewer calls than `--runs`. With `--json` it prints one JSON object at the end: `version`, `time`, `platform`, `runs`, `host_pid`, `first_connect_ms`, `rows`, `sizes` and `notes`. A row has `section`, `name`, `n` (all calls), `first_ms`, and `median_ms`, `min_ms` and `max_ms` of the calls after the first, which are `null` when there are none; a row that is a part of the one before it has its name in `part_of`, and a row of one window has `elements` and `minimized`, and an `error` with its code when a later call for that window failed. `notes` holds the other lines of the plain form. With `--sizes` there are only `version`, `time`, `sizes` and `notes`, and `rows` is empty. `--fixture` must name the `deskhawk-fixture` program in the folder of `deskhawk`; nothing else is started |

What `deskhawk resume` prints after a Yes, since 0.2.2. The exit code is 0 in each of these cases, also for `stopped again`, so a script has to read the text:

- `resumed: a fresh engine host is running` and the number of its process. Nothing more follows when its stop key works. Otherwise a second line says that the stop key does not work now, that the host did not tell whether it works, or, on Wayland, that there is none.
- `stopped again` and the reason, when another stop came while the engine host was replaced. The second line says that the fresh host refuses every action, or that no engine host answered and the next one starts stopped. The stop key is not mentioned then.
- `resumed: the next command starts the engine host`, when no fresh host answered and no new stop is on record. Until a host runs, a press of the stop key does nothing.

## mcp

```
deskhawk mcp
```

Serves the Model Context Protocol on standard input and output, for an app that cannot run commands. The app starts it; you only add it to the app's settings. It is a proxy to the same engine host and starts one when none runs. Its tools are `see`, `windows`, `find`, `act`, `wait`, `look`, `apps`, `clipboard`, `status`, `limit` and `stop`; there is none for `resume`. `clipboard` asks the person before every reading. It ends with code 0 when the app closes its input, and with code 3 when the engine host ends or cannot be reached. An agent that can run commands needs only the commands, and they cost fewer tokens. Setup, sizes and what is untested: [DeskHawk over MCP](mcp.md).

## skill

`deskhawk skill --install claude` installs the skill for Claude Code. The other words are in the table below. An agent can still reach for its own desktop tool first unless the request names DeskHawk. If you want it to prefer the skill, add `--prefer`: after installing the skill, it adds this block to the agent's own instructions file, `~/.claude/CLAUDE.md` for Claude Code or `~/.codex/AGENTS.md` for Codex, making the file when it is missing:

```
<!-- deskhawk:prefer -->
For anything in a desktop app or window on this computer, use the deskhawk skill.
<!-- /deskhawk:prefer -->
```

This is your choice; nothing adds it unasked. The rest of the file is left as it is, and running it again changes nothing. `--no-prefer` takes the block out again (with the blank line before it). Both go only with `--install claude`, `codex`, `gemini` or `copilot`.

| Word | Skill file | Instructions file for `--prefer` | The program's own variable |
|---|---|---|---|
| `claude` | `~/.claude/skills/deskhawk/SKILL.md` | `~/.claude/CLAUDE.md` | |
| `codex` | `~/.agents/skills/deskhawk/SKILL.md` | `~/.codex/AGENTS.md` | `CODEX_HOME` in place of `~/.codex` |
| `gemini` | `~/.gemini/skills/deskhawk/SKILL.md` | `~/.gemini/GEMINI.md` | `GEMINI_CLI_HOME` in place of the home folder, for both files |
| `copilot` | `~/.copilot/skills/deskhawk/SKILL.md` | `~/.copilot/copilot-instructions.md` | `COPILOT_HOME` in place of `~/.copilot`, for both files |
| `agents` | `~/.agents/skills/deskhawk/SKILL.md` | None: `--prefer` is refused, and nothing is written | |

`gemini`, `copilot` and `agents` are new in 0.2.2. `agents` is for the programs that read the shared folder `~/.agents/skills/`; it writes the same file as `codex` and belongs to no one program, so it has no instructions file. Each place is the one that the program's own documentation names, with one exception: when `CLAUDE_CONFIG_DIR` is set, Claude Code's documentation names `CLAUDE.md` in that folder, but `--install claude --prefer` still writes to `~/.claude/CLAUDE.md`, so in that case add the block to the `CLAUDE.md` in that folder by hand. The sources, and which programs found the file in a test, are on the pages under [agent programs](agents.md). `--install` and `--dir` never replace a different file that is already there unless you add `--force`.

If the instructions file is a link, as in a dotfiles setup, the file it points to is edited and the link stays. For Codex, the folder that `CODEX_HOME` names is used in place of `~/.codex` when it is set. Codex reads `AGENTS.override.md` in place of `AGENTS.md` while that file is there and not empty; `--prefer` then says so, and does not touch the override file.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Done |
| 1 | The operation reported an error, and the text says which. Since 0.2.2, from `deskhawk wait` also: the condition was not met in time. In 0.2.1 and older `wait` ends with 0 then |
| 2 | The command was written wrongly |
| 3 | The engine host cannot be reached, or it refuses to run because it was elevated through User Account Control (Windows) or would run as root (macOS, Linux). Since 0.2.2, on macOS and Linux, a message that starts with `cannot reach the engine host: the system does not permit` usually means that a sandbox around the command refuses the connection; `deskhawk serve` does not help there, and DeskHawk has no way around a sandbox |

## Environment

| Variable | Meaning |
|---|---|
| `DESKHAWK_CLIENT` | Default for `--client`. Otherwise `cli` |
| `DESKHAWK_STATE_DIR` | Folder of the stop record, the app limit and the setting of `confirm`. Default `%USERPROFILE%\.deskhawk` on Windows, `~/Library/Application Support/DeskHawk` on macOS, `$XDG_STATE_HOME/deskhawk` or `~/.local/state/deskhawk` on Linux |
| `DESKHAWK_AUDIT_DIR` | Folder of the audit log, or `off`. Default: the folder `audit` inside the default state folder |
| `DESKHAWK_PIPE` | A bare name of 1 to 128 letters, digits, dots, dashes or underscores that replaces the variable part of the host's pipe or socket name. Used to run a separate host for tests |
| `DESKHAWK_NO_AUTOSTART` | Set to `1` and no command starts the host by itself |
| `DESKHAWK_IDLE_EXIT_S` | Seconds of idleness after which the host exits. Default 600; `0` is never |
| `DESKHAWK_PRESENCE` | `on` (default), `off` or `record`: whether the host shows the person what agents do. Read once, when a command starts the host. See [presence](presence.md) |
| `DESKHAWK_PACE` | `fast` (default), `follow` or `slow`: whether a step waits for the pointer on screen. Read once, when a command starts the host |
| `DESKHAWK_MAC_FULL_TREE` | macOS only, since 0.2.2. `off` (default) or `on`: whether DeskHawk asks an Electron app that it reads for its full list of controls. Any other value counts as `off`. Read once, when the host starts. See [apps that show few controls](platforms.md#apps-that-show-few-controls) |
| `DESKHAWK_MCP_STRUCTURED` | `1` adds the reply's data as JSON to the text of every MCP reply. Off by default; `deskhawk mcp` reads it when it starts. See [DeskHawk over MCP](mcp.md#things-to-know) |
| `DESKHAWK_DEBUG` | Set it to get method names and timings on standard error |
