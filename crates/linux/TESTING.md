# Testing the Linux backend

**Not run on Linux.** This crate has only been built and tested on Windows.
What has been checked there:

- `cargo check --target x86_64-unknown-linux-gnu --all-targets`: the whole
  crate, the Linux-only `src/os/` included, type-checks for Linux.
- `cargo test`: the pure modules and the engine over a scripted system pass
  on Windows.
- `cargo clippy --all-targets`: clean.

Nothing under `src/os/` has ever talked to an accessibility bus or an X
server. Every statement below about what a command "should print" is what
the code is meant to do, not something that was seen. A step that prints
something else is a finding: please note the desktop, the session type
(`echo $XDG_SESSION_TYPE`), the toolkit of the app and the exact output.

## What you need

- A Linux desktop with the at-spi2 service (`at-spi2-core`; every
  mainstream desktop ships it) and Rust 1.85 or newer. No C libraries,
  `pkg-config` or C compiler are needed.
- Two sessions to cover everything: one **X11**, one **Wayland**.
- A few apps of different toolkits. Suggestions: a GTK 3 app, a GTK 4 app
  (GNOME Text Editor, GNOME Calculator), a Qt app (KCalc, KWrite), Firefox,
  LibreOffice Calc for a large tree, and `zenity --password` for a password
  field.

Build and run the unit tests on the Linux machine first; this is also the
first time the tests of the pure modules run on Linux:

```
cd crates/linux
cargo test
cargo build --example linux_probe
```

`linux_probe` is a small driver in `examples/linux_probe.rs`. It prints counts, kinds
and timings; titles, names and values appear only with `--text`. Pick a
window with `--window <part of its title>`; without it the focused window
is used, which is usually the terminal you typed in. Set `DESKHAWK_DEBUG=1`
to get the engine's own counts and timings on stderr.

Run every command as `cargo run --example linux_probe -- <command>`; below only
the part after `--` is shown.

## 1. Start and capabilities

| Command | X11 session | Wayland session |
|---|---|---|
| `status` | `platform linux`, `state Ready`, capabilities `see find act wait look timeline events guard stop_key` | `platform linux`, `state Ready`, capabilities `see find act wait timeline events` |

- A missing `events` means the event connection or the registry
  registration failed. Note it and go on; waits then poll.
- A missing `guard` on X11 means the server has no XInput 2.1 or the raw
  event selection was refused. A missing `stop_key` means another program
  holds Ctrl+Alt+Shift+X or the layout has no `x` key.
- With no accessibility bus at all (`busctl --user status org.a11y.Bus`
  fails) the probe prints `start failed: Unsupported: the session has no
  accessibility bus ...`.

## 2. The accessibility switch

Read the switch first; its value on an untouched desktop is itself wanted:

```
busctl --user get-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled
```

Turn it off (`... set-property org.a11y.Bus /org/a11y/bus org.a11y.Status
IsEnabled b false`) and run `windows`. Expected: `NoAccess: the desktop's
accessibility switch is off, so apps do not publish their controls; turn it
on with: busctl --user set-property org.a11y.Bus /org/a11y/bus
org.a11y.Status IsEnabled b true`. The engine must not have changed the
switch: read it again. Turn it on with the printed command and run
`windows` again in the same way; it should list windows.

**To verify:** on some desktops the switch may be off by default while apps
still answer over AT-SPI. The engine then refuses to list anything until
the switch is on. Report what the default is and whether
`windows` would have worked with the check removed.

## 3. Windows

`windows --text`. Expected: one line per window of an accessible app with
id, pid, title, app name and rectangle.

- X11: the order is front to back as the window manager stacks them, the
  one focused window says `focused`, a minimized window says `minimized`,
  and rectangles are the windows' places on the screen.
- Wayland: the focused window is first; **rectangles start at 0,0**, because
  a Wayland app is not told where its window is.

To check: every visible app window is there exactly once; windows of apps
that do not speak AT-SPI are absent (they are not listed at all); the pid is
the app's (for a Flatpak app it is expected to be a proxy's); an open menu
or combo box of a GTK 3 app shows up as a window of its own while open.

## 4. Reading

`see --window <title> --text` for one app of each toolkit. Expected: an
element count, the time taken, counts by role in the shared words (`button`,
`edit`, `menuitem`, `checkbox`, `text`, `list`, ...), then the tree with a
ref (`e1`, `e2`, ...), role, name, value, rectangle and actions per element.

With `DESKHAWK_DEBUG=1` a line `read: N elements, A from a cache of B, T ms`
tells whether the app's bulk interface (`Cache.GetItems`) answered. Please
report A, B and T for each toolkit.

To check against what is on screen:

1. Roles: buttons are `button`, entry fields `edit`, check boxes
   `checkbox` with `toggle` among the actions, menu bar entries `menuitem`.
2. Values: an entry field shows its text as the value; a slider or spin
   button its number.
3. Rectangles (X11): an element's rectangle is where it is on the screen.
   `look` in step 9 gives a picture to compare with. Watch for a constant
   offset in GTK 3 and GTK 4 apps with client-side decorations (shadows):
   this is the least certain part of reading.
4. Rectangles (Wayland): relative to the window's own top-left corner.
5. A password field (`zenity --password`, then `see --window <its title>
   --text`): the field is marked `password`, has no value however much is
   typed into it, and the line `password fields: 1, of them with a value
   read: 0` is printed.
6. A large tree (LibreOffice Calc, a long web page): the read ends within
   about the 1.5 s deadline or returns `Timeout`; more than 5,000 elements
   gives `truncated true`.
7. A hung app: `kill -STOP <pid>` of an app, then `windows` (should still
   answer in well under a second and keep the app's windows) and `see` on
   it (should print `Timeout` after about 1.5 s, and at once when repeated
   within 3 s). `kill -CONT <pid>`; after 3 s `see` works again.

Browsers: Firefox and Chromium publish their page content only when they
believe an assistive tool is present. Hints that were **not** verified:
Chromium takes `--force-renderer-accessibility`; Qt apps take the
environment variable `QT_ACCESSIBILITY=1`.

## 5. Events and the timeline

`watch 30 --window <title> --text`, then change things in that window: type
in a field, tick a box, open a dialog, switch to another window and back,
minimize and restore it, move it, close a dialog.

Expected: lines such as `changed e12 edit value: ... -> ...`, `added ...`,
`focus on ...`, `window focused ...`, `window minimized`, `window restored`,
`window moved to ...`, `window opened ...`, `window closed ...`, each within
roughly 100 ms of the action. Nothing at all, or lines only once per second,
means events do not arrive and the engine is polling.

## 6. Accessibility actions

These must work the same on X11 and Wayland and must not move the pointer.

| Command | Expected |
|---|---|
| `invoke <button name> --window <title>` | `effect Confirmed, route pattern` and the changes the button caused |
| `toggle <check box name> --window <title>` | `effect Confirmed, route pattern`, a `states` change |
| `set <field name> hello --window <title>` | `effect Confirmed, route pattern`, the value changed to `hello` |
| `set <slider name> 30 --window <title>` | the slider moves to 30 |
| `click <list item or tab name> --window <title>` | Wayland only: `route pattern`, selected through its parent. On X11 a click is real input, see 7 |

Action names differ by toolkit; the engine picks one by name where a name
helps ("toggle", "expand") and takes the first otherwise. Report any control
where the wrong thing happened, with `see --text` output for it. Also
report any action that worked on screen but printed `Refused` with "the app
answered that it did not do the action".

## 7. Real input

X11:

| Command | Expected |
|---|---|
| `focus --window <title>` | the window comes to the front; `effect Confirmed` or `NoChange`, `route input` |
| `click <name of any element> --window <title>` | the pointer moves there and clicks; `route input` |
| `type "Hello, World 123"` (focus a text field during the countdown) | exactly that text appears |
| `type "äöü €"` | appears if the layout has those keys; otherwise `Refused: the keyboard layout has no key for N of the characters ...` and nothing is typed |
| `key ctrl+a` | everything in the field is selected |
| `scroll 3` (over something long) | scrolls down three notches |

To check: capitals and symbols with Caps Lock on and off; a second keyboard
layout active (group 2); AltGr characters; that no key stays held down
afterwards; that `focus` works under your window manager (GNOME, KDE and
Xfce each have their own focus-stealing rules; the request is sent as a
pager's, with no timestamp).

Wayland: every command of this table must print `effect Refused, error
Some(Unsupported)` with a detail that names the RemoteDesktop portal and
says the route is not built. Nothing may move or be typed.

`linux_probe` has no commands for the steps that rest the pointer or keep
something down. Check them with the `deskhawk` program, on X11 and with your
hands off after Return. `deskhawk see` gives the refs and the points.

| Command | Expected |
|---|---|
| `deskhawk act hover <a toolbar button>` | its tooltip shows. Say whether the reply lists it and says `confirmed`, or says `no_change` |
| `deskhawk act drag <a point on a title bar> to <another point>` | the window goes along and stays there; `confirmed`, with its move |
| `deskhawk act drag <a point before a word> to <a point behind it>` | the word is selected |
| `deskhawk act hold a 1000` | the letter appears. Say how many times |
| `deskhawk act click <a second list item> --with ctrl` | it is selected as well as the first |
| `deskhawk act hold shift 8000`, and press a letter key after two seconds | the step ends at once with `paused`; the next letter you type is a small one |
| a long drag of a window, and move the mouse meanwhile | the window goes back to where it was, and the reply says so |

On Wayland each of them is refused as `unsupported`, and nothing moves.

## 8. The guard (X11 only)

`guard 30`, then:

1. Move the mouse or press a key: `state Paused`, and `state Ready` about
   1.5 s after you stop.
2. While it runs, in a second terminal: `type "aaaaaaaaaaaaaaaaaaaaaaaa"`.
   The engine's own typing must **not** make the first terminal print
   `Paused`. If it does, the server does not mark XTEST events the way
   the code expects, and every input step will stop itself after one event.
3. Start a long `type` and move the mouse while it types: typing stops with
   `error Some(Paused)` and no key stays down.
4. Press Ctrl+Alt+Shift+X: `state Stopped Some("stop key")`. Try it with
   Caps Lock and Num Lock on, and with a second keyboard layout active.
   After it, every `invoke`, `click` and `type` prints `error Some(Stopped)`
   in that process.

On Wayland `guard 30` stays `Ready` whatever you do: neither exists there,
and `status` lists neither capability.

## 9. Look

- X11: `look /tmp/screen.png` saves the whole screen, `look /tmp/win.png
  --window <title>` one window. Open the files: the picture must be the
  screen as you see it (also with a compositor, on a second monitor, and on
  a 30-bit display if you have one), with the right colours.
- Wayland: `Unsupported: reading the screen on Wayland goes through the
  ScreenCast portal; that route is not built`.

## 10. Open

`open https://example.org`, `open /tmp`, `open /no/such/file`. Expected: the
first two open in the default apps with `route shell` (and `Confirmed` when
a window appeared within 5 s); the third prints `Failed` with
`Some(NotFound)`, and xdg-open is not started. So does a plain word such as
`gedit`. `open "-x"` prints `Invalid`. No shell is involved: `a; touch
/tmp/pwned` is not found either and creates no file. Make a file with the name
`/tmp/a; touch pwned.txt`: `open` with that name must hand it to xdg-open as
one argument.

## 11. Paste, the clipboard and the installed programs

`linux_probe` has no commands for these. Check them with the `deskhawk`
program, with a text editor open and your hands off after Return. `deskhawk
see` gives the refs. Copy a word that is not private first, in a program that
is no GTK 3 text view: that is the old content below.

X11:

| Command | Expected |
|---|---|
| `deskhawk act paste "Grüße, 世界" --into <the text field>` | exactly that text appears; `confirmed`, `paste <9 chars>`. Ctrl+V by hand then gives the old content, not the pasted text |
| the same after you copied a picture | refused, says to use `type`; Ctrl+V by hand still gives the picture |
| the same after you copied from a GTK 3 text view, such as Mousepad's | refused is expected. Say what happened |
| `deskhawk act paste abc --into <a password field>` | refused; the field stays empty |
| `deskhawk limit <the editor>`, another app in front, `deskhawk act paste abc` | refused with `out_of_scope`. `deskhawk limit --off` and Yes end that |
| a paste, then close the program that you copied from, then Ctrl+V by hand | the old content still comes: the engine host hands it out |
| the same, then copy something else and press Ctrl+V | what you copied last |
| `deskhawk clipboard` | a box asks. No: the reply says that nothing was read. Yes: it shows the word you copied. With no answer the box closes after 30 s, as a No |

To check with a clipboard manager running (KDE's Klipper for one): the pasted
text must not be in its list.

Wayland: `deskhawk act paste abc` and `deskhawk clipboard` print
`unsupported`, and no box opens.

Both: `deskhawk apps` lists the programs of the desktop's menu by their names
in your language, without the ones that need a terminal. `deskhawk act open
"<one of them>"` starts it. Then, with a window of that program open,
`deskhawk limit <its window>` and `deskhawk apps`: the program is in the list.
If it is not, send the `Exec` line of its desktop entry and the app name that
`deskhawk windows` prints.

## What is known to be missing

- Wayland: real input, bringing a window to the front, the guard, the stop
  key and `look` (the portal routes are not built).
- Windows of apps that do not speak AT-SPI are not listed, also on X11.
- Characters the active keyboard layout has no key for cannot be typed; the
  engine never changes the keyboard mapping to make room for them. Layouts
  that use the older per-script keysyms (Cyrillic, Greek, ...) are not
  matched, so their letters count as missing.
- An element's AT-SPI id (`aid`) is not read.
- `colors` and `look_marked` (optional operations of the trait) are not
  implemented.
- A window is matched to its X window by process id and title. Where that
  fails, the window is still read through AT-SPI but cannot be brought to
  the front, so input steps aimed at it are refused.
- `paste` and `clipboard` on Wayland (the Clipboard portal is not built).
- Clipboard content that its program hands over in parts (`INCR`), as it does
  with a long text: `paste` is refused over it, and `clipboard` does not read
  it.
- After a `paste` no clipboard manager is asked to keep the old content
  (`SAVE_TARGETS`). It is there for as long as the engine host runs.
