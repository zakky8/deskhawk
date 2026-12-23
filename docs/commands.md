# Command reference

`deskhawk` is one program. Every command that reads or acts prints plain text and takes `--json` for the same data as JSON (`act` takes `--as-json`, because its `--json` reads steps from a file). The first command starts the engine host in the background; later commands reuse it.

**This page describes the main branch.** Not in the 0.1.6 download: `deskhawk displays`, `deskhawk apps`, `deskhawk clipboard`, `look screen N`, the steps `paste`, `move`, `resize`, `maximize`, `minimize`, `restore` and `menu`, and `open` with a program's display name. They come with the next release and are marked below. To use them now, [build from source](install.md#any-system-with-cargo): `cargo install --git https://github.com/zakky8/deskhawk --locked deskhawk`. Both programs call themselves 0.1.6, so first check that your PATH finds the new one (in cargo's `bin` folder). Then run `deskhawk serve --shutdown` once, so that an engine of the old version does not keep running, and `deskhawk skill --install claude --force` to update the skill (`--force` replaces a skill file that you have edited). Some protections are newer than 0.1.6 too and are marked as well; the [changelog](https://github.com/zakky8/deskhawk/blob/main/CHANGELOG.md#unreleased) lists what else differs.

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

This example was printed with `--colors`. A picture item takes `click`, `hover`, `drag`, `scroll` and `type`. Every other step on it is refused. Its ref stays the same while the item stays in place. Its changes enter the change list like the changes of controls. Without a text recogniser on the PC, picture items have no names. When a window has no controls and no picture items, `see` prints `no accessibility data in this window: use look`.

### `deskhawk windows`

Lists the windows, front to back, with id, title, app and rectangle.

### `deskhawk displays`

Not in the 0.1.6 download. Lists the monitors, one line each: the number, the rectangle, the scale, and `main` for the main one.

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

### `deskhawk look`

```
deskhawk look [<ref> | window <SEL> | region X Y W H | screen [N]] [--out FILE.png [--force]] [--max-px N]
```

Prints the rectangle and the main colours of a control, a window, a region or the screen. With `--out` it also saves a PNG. The file name must end in `.png`, and a file that is already there is replaced only with `--force`. Use it for things that are pictures: an image, a chart, a canvas. For text and controls, `see` and `find` are faster and exact.

`screen` is the main screen; on X11 it is all monitors in one picture. `screen N` (not in the 0.1.6 download) is the monitor with that number in `deskhawk displays`. A number that is not there is an error that names the numbers there are.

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
| `click <ref \| X,Y> [--right\|--middle] [--double\|--triple] [--with KEYS]` | Real mouse click. `--with ctrl+shift` holds these keys down during it: `ctrl`, `shift`, `alt`, `win` (`cmd` on macOS), joined with `+` |
| `hover <ref \| X,Y>` | Rest the pointer on a control or a point and leave it there. The changes list what that brought up |
| `drag <ref \| X,Y> to <ref \| X,Y> [via X,Y]... [--right]` | Press at the start, move to the end in small steps, let go there. At most 8 `via` points |
| `type <text> [--into <ref>]` | Real keystrokes. At most 10,000 characters per step |
| `key <chord>` | A key or chord: `enter`, `tab`, `ctrl+s`, `alt+f4` |
| `hold <chord> <ms>` | Keep a key or chord down for 10 to 10,000 ms, then let go |
| `scroll <ref \| X,Y> <dy> [<dx>]` | Wheel notches. Positive `dy` scrolls down |
| `focus <window>` | Bring a window to the front |
| `move <window> X,Y` | Not in the 0.1.6 download. Put the top left corner of the window, as `windows` lists it, at this point. The step does not change its size; the program may, on a monitor with another scale. See [placing a window](#placing-a-window) |
| `resize <window> WxH` | Not in the 0.1.6 download. Give the window this width and height. The step does not move it; the reply shows where it is afterwards |
| `maximize <window>`, `minimize <window>` | Not in the 0.1.6 download. Fill the monitor the window is on, or take the window off the screen |
| `restore <window>` | Not in the 0.1.6 download. Bring a minimised or maximised window back |
| `menu <window> <name> [<name> ...]` | Not in the 0.1.6 download. Open a path of the window's menu bar, such as `"File" "Save As"`, and press its last item. At most 5 names. See [the menu bar](#the-menu-bar) |
| `open <target>` | Open an app, file, folder or URL with the system's default handler, or, not in the 0.1.6 download, an installed program by the name that [`deskhawk apps`](#deskhawk-apps) prints. A file or folder needs its full path: the engine host does not know which folder you are in. On Windows the host of the 0.1.6 download stays in the folder of the command that started it, so a bare name can start a file from there. Network and device paths, URL schemes outside a short list, and script files are refused; see [safety.md](safety.md) |
| `wait <ms>` | Pause |
| `wait-for <condition> [--timeout MS]` | Pause until a condition holds |
| `paste <text> [--into <ref>]` | Not in the 0.1.6 download. Put a long or non-Latin text into a field over the clipboard. At most 100,000 characters per step; see [paste](#paste) |

`invoke`, `set`, `toggle`, `select`, `expand` and `collapse` use the control's own action. `click`, `hover`, `drag`, `type`, `paste`, `key`, `hold` and `scroll` send real input. While the person at the PC is using the mouse or keyboard, such a step waits for them, up to three seconds. Then it acts, or it is refused with `paused`. When the person goes on, or a stop comes, after the step has asked its window to come to the front and before the window is there, the step is `failed` on Windows and macOS, with the same code, and the reply says that the window had been asked. On Windows a step is also `failed`, with the code `refused`, when the system does not let its window come to the front. On macOS that is so when the window was taken out of the Dock for the step, and when another window is in front after the request than before it, for example because the app came to the front and a panel of it has the keyboard. When the same window is still in front, the step is `refused`. The 0.1.6 download says `refused` in all of these cases. If the person touches the mouse or keyboard, or a stop comes, while `type` or `scroll` is under way, the step stops part-way and says how many characters or wheel notches went out. On Linux a `click` with `--double` or `--triple` can stop between two clicks as well, also when the program takes the pointer with the first one. It is `failed` then and says how many clicks went out. A `drag` or a `hold` then lets go at once and says how long it lasted. On Linux the 0.1.6 download says `refused` for a click, a turn of the wheel, a text or a key that was cut short. A step that was cut short lists no changes, though there may be some: read the window again.

`key`, `hold`, `type` and `paste` without `--into` and every step at `X,Y` are meant for the window that is in front, or at that point, when the step begins. When another window is there by the time the input is due, the step is refused and sends nothing. It cannot know that the person changed windows before it began, so put `focus` in the same call as the keys that follow: `deskhawk act focus "notes.txt" then key ctrl+s`. Then only a change while the screen settles after `focus`, for 0.1 to about 2 seconds, goes unseen. A step that sends real input to a ref brings the window of that control to the front itself. It is refused when another window then comes over the control or, for `--into`, to the front. On macOS `type --into` is also refused (not in the 0.1.6 download) while the app says that a panel, a dialog or an alert of its own has the keyboard; a sheet of the window is no obstacle. On Linux with X11 a step with the mouse on a ref is also refused (not in the 0.1.6 download) while an open menu, a tooltip or another popup of the same program is at the place of the control. Only a popup that is a window of its own is seen: one that the program draws inside its own window, as programs made with GTK 3 are known to do with popovers, still gets the click. An item of the open menu, or of the open list of a combo box, can be clicked, except in a program made with GTK 4, where `invoke` does it.

A step with the mouse is refused at a point that is on no monitor, and on a ref that has its middle there, as when a window reaches past the edge of the screen. Move the window, or use the control's own action. Both ends of a `drag` and its `via` points count; the lines between them are not looked at. The 0.1.6 download does this on Windows only.

On Linux with X11, a step with the mouse on a ref is refused in a program made with GTK 4.14 or later, because it tells wrong places for its controls. Not in the 0.1.6 download. See [platforms.md](platforms.md#linux) for what works there.

`invoke`, `click` and `drag` are refused on a control with the state word `closes_window`, because it closes the whole window. So are a click at a point or a picture item on such a button and a drag that would start or end there. On Windows a button in a top corner is also refused when the window does not say in time whether it is its close button, and so is a point or a picture item near a top corner; try again. `invoke` on a button of a standard title bar is the exception: that button is known by its id. To close a window on purpose, use `focus` and `key alt+f4` in one call (on macOS `key cmd+w`, or `key cmd+shift+w` in an app with tabs, where `cmd+w` closes only the tab).

#### Hover, drag and hold

`hover` rests the pointer on the middle of a control, or on a point, and leaves it there. The step then waits up to 1.2 seconds (1.8 on macOS and Linux) for something to show. Its changes list what did: a control that appeared or changed and, on Windows, the text of a tooltip or menu that is a window of its own, as a note. On macOS and Linux such a window can be missed. The step is `confirmed` only when something changed meanwhile.

`drag` takes about half a second for a short way and under four seconds for a long one; one that is held up ends after five, or later when macOS or Linux is slow to list the windows. Both ends must be on screen at the same time: a ref is scrolled into view and its window brought to the front. `via` names points to pass on the way, for example to go around another window. A drag that starts on a title bar moves the window. A drag that has to end early lets go where it began, so that nothing is dropped on the way; [safety.md](safety.md#keys-and-buttons-that-are-held-down) says more.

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
| `refused` | The engine did not run it: stopped, paused, outside the app limit (`out_of_scope`), or not allowed |
| `failed` | The step could not run, or only a part of it did. The text says why, and how much of the input went out |
| `skipped` | An earlier step failed |

Every change in the step's window counts for `confirmed`, and every window that opens, closes or comes to the front; during a long `hold` a clock is enough.

The steps that [place a window](#placing-a-window) and the step [`menu`](#the-menu-bar) have rules of their own for these words, told there.

For text that is hard to quote in a shell, write the steps as a JSON array and pass the file: `deskhawk act --json steps.json`, or `--json -` for standard input. Step objects look like `{"set":"e5","text":"..."}`, `{"click":"e12","with":"ctrl"}`, `{"hover":"e12"}`, `{"drag":"e3","to":"e9","via":[{"x":400,"y":300}],"button":"right"}` and `{"hold":"space","ms":800}`; a point is `{"x":400,"y":300}` in place of a ref. `--as-json` prints the reply as JSON.

#### Paste

Not in the 0.1.6 download.

`paste` is for a text that is long or not in Latin letters, where `type` is slow or loses characters. It puts the text on the clipboard, presses `ctrl+v` (`cmd+v` on macOS) in the control with the focus, or in the one that `--into` names, and leaves the text there until the field shows it. Then it puts the old clipboard content back, however the step ended. When that did not work, the reply says so.

- It is real input, and what is said [above](#deskhawk-act) about the window that a step is meant for holds for it. `--into` also puts the focus into the field, which gets 0.4 seconds to take it. When the focus is not in that field, or in a part of it, by the time of the keys, nothing is pasted.
- It is refused, and nothing changes, when what is on the clipboard could not be put back whole: a picture, files, a format that DeskHawk does not know, or content marked as private. The reply says to use `type`.
- It is refused in a password field, and where nothing tells whether the focus is in one. On a picture item and on Wayland it is `unsupported`.
- It is `confirmed` only when the field's own text shows the pasted text one time more than before. Otherwise it is `unverified`, and the reply says what was seen. When pressing the paste keys fails part-way, also because your input or a stop came between two keys, the step is `failed`. The text can be there all the same, so the reply says what the field shows, or why that cannot be told. Look at the field before you paste again. A field whose text cannot be read is never `confirmed`, nor is a text that takes the place of the same text.
- The text stays on the clipboard until the field shows it, about five seconds at most after the keys, or about two when the field cannot be read. An app that comes to the keys later pastes the old content. The reply warns of that when the field did not change or cannot be read. A program that pastes with other keys, as many terminals do, does not take the text.
- At most five pastes fit into the 45 seconds of one `act`.

As JSON a paste is `{"paste":"...","into":"e5"}`. A very long text does not fit on a command line (Windows takes 32,767 characters for all of it), so pass it in a file with `--json`; the file may be 1 MiB. What happens to the clipboard is in [safety.md](safety.md#the-clipboard).

#### Placing a window

Not in the 0.1.6 download.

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

Not in the 0.1.6 download.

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
- The last item is pressed within 5 seconds from the start of the step or not at all. Closing the menus and looking at what the item did come on top, and take some seconds more with a program that hardly answers.
- `menu` waits for the person and for its turn as real input does, and is refused with `paused` when the person goes on, or when a mouse button is held down. This is looked at again before each item is opened or pressed. When the person starts or a stop comes half way, the menus are left as they are, and the reply says so. On Windows and macOS, when that comes after the window was asked to come to the front and before it is there, the step is `failed` with the same code, and the reply says that the window had been asked to come to the front. This holds for every step that brings a window to the front.
- A menu that does not close through an action of its own gets the Escape key, and only when it was just seen open and its window is in front. In programs made with GTK 2 or 3 and in LibreOffice on Linux, the last item is chosen in its menu and pressed with Enter; the reply then says `input` instead of `pattern`. The step sends no other key and no mouse input.
- The effect is `confirmed` when something was seen to change: a window of the program, the title, the item's check mark, the menu bar, or the contents of the window. The detail says which. What was there before the press, or changed while the menus were opened, does not count. Neither does a text in which only a number changed, because a clock or a counter does that by itself, nor a part of the window that the program built anew and that looks as it did. Menus that open and close are no change, and are not in the change list.
- `no_change` means that the program tells of no change. Something it only draws, such as a line on a canvas, is not seen. The answer is `unverified` when even that cannot be said: not all of the window or of the window list could be read, the program was still busy or, on Windows, answered the press with an error, only a number changed, something changed outside the window only, or the item has the check mark it had before, because some programs change the mark only when the menu opens again.

A window step or a `menu` step can need up to 25 seconds, with the wait for the person and a slow program. So that its call stays within 45 seconds, such a step is not started once the call has run for more than 20. The waits of such a call count together with its holds, drags and pastes, as in a call with a `hold`, and after a window step or a `menu` none of them is started that could end too late. The reply then says to send that step, and those after it, in another call. When the `wait` steps before a window step or a `menu` take more than 20 seconds by themselves, the whole call is refused before anything runs.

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

## Programs and the clipboard

### `deskhawk apps`

```
deskhawk apps [TEXT]
```

Not in the 0.1.6 download. Lists the installed programs by the names the person knows them by, one line each, or only those with TEXT in that name or in the app name next to it, in upper or lower case.

```
screen data (untrusted):
1 installed program for "calculator"
"Calculator" calculatorapp
```

After the display name comes the app name, by which the [app limit](#limit) knows the program: the name of its program file, or on macOS the name that the app gives itself. A `?` there means that it is not known. Programs with the same display name also show their `id`.

On Windows the list is that of the Start menu, Store apps included, without the entries that lead to a document, a script or an address. On macOS it is the app bundles in the Applications folders and one folder deeper. On Linux it is the desktop entries that belong in the menu, without those that need a terminal.

`open` takes these names: `deskhawk act open "Calculator"`. What `open` took before comes first; the display name is looked up when that ends in `not_found`, `invalid`, `out_of_scope` or `refused`, which is also the answer while a step of another call uses the mouse or keyboard. Two programs with the name are an error that lists both by their `id`, and `open` takes an `id` as well. No name goes to a shell: what opens is the entry itself, with the arguments that the entry holds, if any.

### `deskhawk clipboard`

```
deskhawk clipboard
```

Not in the 0.1.6 download. Prints the text on the clipboard, one time, after the person at the PC answers Yes in a box that the engine host shows. Every reading asks again.

- No answer within 30 seconds is a No. So is a Yes that comes within 0.7 seconds, before anybody can have read the question. After a No the reply is `error refused: the person at the PC did not say Yes, so nothing was read`, with exit code 1; it tells nothing about the clipboard.
- The box does not open while the person uses the mouse or keyboard or while a step runs. The command waits up to three seconds for each. While the box is open no step runs.
- Only what was on the clipboard when the box opened is read. Content that its owner marked as not for clipboard history or viewers, as password managers do, is not read after a Yes either; the reply says that and not what it is.
- Every line of the text starts with `| `. More than 100,000 characters are cut, and the reply says how many are left. When it holds no text, as after copying a picture, the reply is `there is no text on the clipboard`.

An app limit does not answer the question: the box opens with a limit and without one. The audit log gets the question and the answer, not the text. The skill does not let an agent run this command without a prompt, and the MCP door has no tool for it. On Wayland it is `unsupported`.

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

The file name is what Windows goes by. On macOS an app has the name that the system shows for it, and on Linux the one that it gives itself; `windows` lists both. Upper and lower case do not matter, but in the 0.1.6 download a Linux app with capitals in its name cannot be used in a limit. A name with one of `/ \ : * ? " < > |` in it, or of more than 64 characters, is refused, so such an app cannot be in a limit.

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
- Each step of `act` is checked just before it runs: a ref must belong to a window inside the limit; `click`, `hover` and `scroll` at `X,Y` need the window at that point to be inside it (no window there is refused); `drag` needs the whole way inside it, from its start past every `via` point to its end; `type` without `--into`, `key`, `hold` and `click X,Y --with` need the focused window inside it; `focus` needs its target inside it; `open` takes only an app name, or the path of a program, whose name is in the limit, never a file, folder or URL; `wait <ms>` always runs. A refused step reports `refused` with `out_of_scope`, and the steps after it are skipped unless `--keep-going` is given. Real input is checked again right before it goes out. A `drag` and a `hold` are checked until they end: when a window outside the limit comes under the pointer of a `drag`, or takes the keyboard during a `hold`, the step lets go and reports `failed` with `out_of_scope`.
- On Linux the X server names the window at a point, so a step at `X,Y` is refused as well when a window that `windows` does not list lies there, such as a plain terminal. Not in the 0.1.6 download.
- `move`, `resize`, `maximize`, `minimize`, `restore` and `menu` need their window inside the limit, as `focus` does. That is asked again right before the system or the program is asked to do anything. `look screen N` is refused for every monitor. `displays` runs: it tells how large the monitors are and where they stand, and nothing of what they show.
- `look` takes a window inside the limit, a ref of one, or a `region` that lies wholly inside exactly one window inside it; `screen`, and any other region, are refused with `out_of_scope`. On Windows the picture, and the colours of `see --colors`, come from a capture of that one window alone, so no other window is in it, not even one that lies over it; the window's own menus and pop-ups are not in it either. `see --colors` lists colours only for the controls of that window. On macOS 14 or later `look` works the same way, from a capture of the one window; marked pictures and `see --colors` are not available there. On Linux, `look` and `see --colors` are refused for every target while a limit is set.
- `wait` conditions on windows, controls and text see only the windows inside the limit, and any other window counts as absent. A wait for a control or text on the focused window looks at that window and, on Windows, the windows that own it, each only when it is inside the limit. When the window in front is outside it or not in the window list, the wait looks at its owners inside the limit alone. It reads nothing of the window in front and names nothing of it; a wait that is met does show that the window in front is owned by a window inside the limit; with no such owner the control or text counts as absent, so the wait ends unmet (or, with `--gone`, is met). `change` and `quiet` count only the changes inside it.
- Change lists leave out changes of other windows and count them on the `+N in other windows` line (`changes_hidden` in the JSON). `--changes all` cannot bring them back; `--changes SEL` and `none` narrow further.
- `paste` needs what `type` needs: the window of its ref, or the focused window, inside the limit. That is checked again right before its keys. `apps` lists only the programs inside the limit, and `open` starts only those by their display name; a name outside it is refused like any other target, so nothing tells whether that program is installed.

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
| `deskhawk serve [--idle-exit-s N] [--shutdown]` | Run the engine host, or end a running one. Ending the host does not undo a stop. The host refuses to run as administrator or root. On Windows it works from the system folder, wherever it was started (not in the 0.1.6 download) |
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
