# Testing the Linux backend

**Parts of it have run on Linux, in CI and on virtual displays only.** No person
has reported using this backend on their own Linux desktop.

What ran:

- On 2026-12-18 and 2026-12-20 CI jobs read a GTK calculator on a virtual
  display, pressed its buttons and took its picture (`docs/platforms.md`).
- On 2026-12-22 and 2026-12-23 the rows of section 12, except the one about
  Wayland, ran in a container with a virtual X11 display: `displays`,
  `look screen`, the window steps, `menu`, clicks, an app limit, the stop key
  and the pause on the person's input, for which a second X server around the
  first one stood in. The programs were made with GTK 3, GTK 4, Qt 5 and Qt 6.
  That section says which versions and window managers, and what came of it.
- On 2026-12-24 (UTC) `.github/scripts/linux-task-record.sh` ran ten tasks on
  GitHub's hosted machine, on commit `e4f8d32`: run 51673498983 of
  `.github/workflows/desktop-linux.yml`, started by hand. The system was Ubuntu
  24.04, and each task ran three times on a virtual X11 display (Xvfb with
  openbox) and in a headless Wayland session (weston 13), with Mousepad, Thunar,
  galculator and zenity. On X11 nine of them were carried out in every run.
  Renaming a folder in Thunar never was: `find` had no match for the folder,
  for the reason in "What is known to be missing". On
  Wayland picking from a short list and filling in a form were carried out in
  every run. The other eight stop there at `focus`, `menu` or `look`, which are
  not supported, or, for Thunar, at the same `find`. The script prints every
  command and its reply. It has not run in a GNOME or KDE session, on another
  distribution or on a person's own desktop.
- Only in a container, not on GitHub: earlier on that day, before `key enter`
  waited for a disabled default button, opening a letter by its path failed at
  times on X11, and the form failed once on Wayland, because the program did not
  answer the first reading in time. The second came back once more on that day.
  zenity 4.0.1 is on the accessibility bus in a Wayland session before it can
  answer. Up to commit `e4f8d32` one question that it missed then failed the
  reading, or kept its window out of the list for three seconds. Now a reading
  waits as long for that question as for its others, and a program that missed
  one is asked again as soon as it answers.

Sections 1 to 11 are written as a plan and report no run, but for the notes at
the end of section 6 and what the ten tasks used of them. So this file tells of
no run of `hover`, `drag`, `hold`, `click --with`, `open`, `paste`, `clipboard`
and `apps`. What was added to section 12 later is marked there as not run, but
for one row.

On GitHub-hosted Ubuntu runners:

- CI builds the crate and runs its unit tests (`.github/workflows/ci.yml`).
- A separate job (`.github/workflows/desktop-linux.yml`) drives galculator, a
  GTK calculator, through the `deskhawk` program on a virtual X11 desktop
  (Xvfb with openbox): reading its window, pressing buttons through their own
  actions and with the real pointer, a key press, `look`, the stop key, and the
  app limit with Mousepad open as the app outside it.
- A second job in that workflow drives galculator in a headless Wayland
  session (weston): reading and the buttons' own actions work, and a key press
  and `look` answer `unsupported`, as designed.

`docs/platforms.md` has the dates and results. Those jobs did not try a full
desktop environment (GNOME, KDE), other toolkits, scrolling, `open` or the
pause on a person's input; section 12 says which of these were tried on a
virtual display since. `hover`, `drag`, `hold` and `click --with` have been
tested only with a pretend desktop.

What is checked without a desktop, on Windows:

- `cargo check --target x86_64-unknown-linux-gnu --all-targets`: the whole
  crate, the Linux-only `src/os/` included, type-checks for Linux.
- `cargo test`: the pure modules and the engine over a scripted system pass
  on Windows.
- `cargo clippy --all-targets`: clean.

A statement below about what a command "should print" is what the code is meant
to do, not something that was seen, unless its section says that it ran. A step
that prints something else is a finding: please note the desktop, the session
type (`echo $XDG_SESSION_TYPE`), the toolkit of the app and the exact output.

## What you need

- A Linux desktop with the at-spi2 service (`at-spi2-core`; every
  mainstream desktop ships it) and Rust 1.95 or newer. No C libraries,
  `pkg-config` or C compiler are needed.
- Two sessions to cover everything: one **X11**, one **Wayland**.
- A few apps of different toolkits. Suggestions: a GTK 3 app, a GTK 4 app
  (GNOME Text Editor, GNOME Calculator), a Qt app (KCalc, KWrite), Firefox,
  LibreOffice Calc for a large tree, and `zenity --password` for a password
  field.

Build and run the unit tests on the Linux machine first. They pass in CI on
Ubuntu:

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
   this is the least certain part of reading. In a GTK 4 app the rectangle is
   that of a control's contents, without its padding, and with version 4.14 or
   later every control is at `0,0 0x0`. See section 12.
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

Seen on 2026-12-24 in trials by hand in a container with Ubuntu 24.04, on a
virtual X11 display (Xvfb with openbox) and in a headless Wayland session
(weston 13). The run on GitHub that is named above has a part of it only: it
picks a row of a short GTK 4 list with `select`, and on X11 it saves with
`invoke` on the Save button and opens a path with `key enter`. What the code does
is held by the tests named with each point; their programs are pretend ones.

- A row of a GTK 4 list (zenity 4.0.1 with GTK 4.14.5) does not say that it
  can be chosen until the choice in its list has changed once, though its list
  chooses it when asked. Such a row is offered `select` all the same.
  Test: `a_read_offers_select_on_the_rows_of_a_gtk_4_list`.
- A GTK 4 list can hold rows that it does not show. A row then tells its place
  among those that are shown, and the list takes it as one among all it holds.
  Without a check, `Item-015` was chosen for `Item-029` among 300 rows in zenity
  that were scrolled down, and version 0.2.1 chose `Row-2` for `Row-4` in a small program with a filtered
  list box. So `select` first asks the list for a child after the last one it
  shows, and is refused when there is one. Tried on X11: a list of 4 rows, a
  list box of 6, a flow box and a side bar of 3 give the right one; a list of 300
  rows, at the top and scrolled, a filtered list box and a filtered flow box are
  refused. Tests: `a_row_of_a_gtk_4_list_with_hidden_rows_is_not_selected`,
  `a_gtk_4_list_tells_its_places_only_while_it_shows_every_row`.
- The tabs of a GTK 4.14.5 notebook and of a stack switcher answer for any
  number, also for one that no page has, and pages that are hidden count. The
  tab of a stack switcher is a button, so it is pressed. For the tab of a
  notebook the engine compares what the page in front tells with the number
  that the notebook gives it, and looks after the choice whether the tab is in
  front. On X11 every tab of a notebook with 4 pages was chosen from one or two
  other pages, with no page hidden and with each of the four hidden in turn.
  With none or the last one hidden the right page came each time. With another
  one hidden the step was refused and the page stayed, but for the one case in
  which no hidden page was before the tab or the page in front: there the right
  page came. In a stack switcher with 4 pages the right one came each time, with
  none, the first and the third page hidden. Tests:
  `a_tab_of_a_gtk_4_notebook_is_selected_or_the_page_stays`,
  `a_hidden_page_in_front_of_the_notebook_leaves_every_tab_alone`,
  `a_tab_that_is_a_button_is_pressed_whatever_pages_are_hidden`.
- The Save button of the GTK 3 file chooser (Mousepad 0.6.1) is disabled until
  a fraction of a second after the file name was set, and a GTK 3 button that
  is pressed while it is disabled answers yes and does nothing. `invoke`
  therefore gives a disabled control up to one second to be enabled. A control
  that stays disabled is pressed afterwards as before, and the answer of the
  program is taken as it comes. A small GTK 3 program that enabled its button
  under another name got no press, with `deskhawk confirm` off and on; under the
  same name it got one. That ran on X11. Tests:
  `a_control_that_stays_disabled_is_pressed_as_before_after_the_wait`,
  `the_bounds_are_asked_after_the_wait_for_a_disabled_control`.
- The Open button of the same file chooser comes on as late after a path was
  typed, and is marked as the default button also while it is disabled. So
  `key enter` waits up to a second while the default button of its window is
  disabled. `type <path> --into <field> then key enter` in one `act` opened the
  file in every try, and only in some without the wait. The field was the one
  that ctrl+l opens. A path that was typed over the file list, without ctrl+l,
  opened the file in no try, with the wait or without it. In one that was looked
  at, Enter went to the folder `/`. A line break inside a `type` step does not
  wait. Tests:
  `enter_waits_for_the_default_button_and_the_bounds_are_asked_after_that`,
  `only_enter_alone_waits_and_only_for_a_default_button_that_is_disabled`.

- The rows of a GTK 3 list or tree (`GtkTreeView`, GTK 3.24.41). Such a list
  says that it manages its cells itself, and there can be a million of them. So
  only those that show are asked for: the list is asked which cell is at points
  down its middle and along one row, and then for the places of the cells found.
  A cell counts when its middle is inside the list and the list names its row
  there; the ones under the column headers do not. The bounds are in
  `crates/linux/src/rows.rs`. On X11 this gave the rows, columns and marks of small
  programs with a plain list, one of 100,000 rows, one with 60 columns, a tree
  and a sorted list, of the list view of Thunar 4.18.8 and of the file chooser of
  Mousepad 0.6.1, also after scrolling. In the Wayland session the rows of a list
  and of a tree were read, and a click was refused. Tests: those of `rows.rs` and
  `a_read_holds_the_rows_of_a_gtk_3_list_that_show`.
- To activate a row of such a list hands that row to the program, and the
  program can take the selected one instead. In the file chooser of Mousepad
  `invoke` on one file opened the file that was selected before, and the step
  was `confirmed`. So `invoke` is refused unless the row is the only one that is
  selected. `click` and then `invoke` opened the right file in every try, and the
  right folder in Thunar. Test:
  `only_the_one_selected_row_of_a_gtk_3_list_is_activated`.
- Clicks and presses on named rows while the list was scrolled, sorted, or lost
  and got a row: each reached the row that it named or was not done. Test:
  `a_click_goes_to_a_row_only_while_that_is_still_there`.

A name with a dot in it, such as "window.close" or "clipboard.copy", is a
command of GTK 4. The engine takes none of those but the two that open and close
a row of a list.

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
says the route is not built. `focus` says instead that a program can ask for its
own window only, and is done at once where the window is in front already.
Nothing may move or be typed.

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
- Wayland: `Unsupported: on Wayland a program reads the screen through the
  desktop's ScreenCast portal`, and that this route is not built. Where the
  session has no portal, it says that too.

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

## 12. Monitors, windows and menus (X11 only)

These are commands of the `deskhawk` program, not of the probe: run
`cargo build -p deskhawk` in the root of the repository and use
`target/debug/deskhawk`. `W` stands for a part of the title of a window that
has a menu bar and nothing unsaved.

| Command | Expected |
|---|---|
| `displays` | One line for each monitor, the main one first, as `xrandr --listmonitors` has them |
| `look screen 2` | The second monitor alone. `look screen` shows all of them in one picture |
| `act move W 200,150` | `confirmed`, and `windows` shows the window there |
| `act resize W 130x40` | `unverified`, with the smallest size the window takes |
| `act resize W 50x50` | `refused`, because less than 120 points of the title bar would be left. The size it names is allowed |
| `act move W 90000,150` | `refused`. The position it names is accepted when you send it. A window manager can keep more of a large window on the monitor: openbox keeps a tenth of it, and the reply is `unverified` then, a little further in |
| `act maximize W`, then `act restore W` | `confirmed` twice, the window back in its old size |
| `act minimize W`, then `act restore W` | `confirmed` twice. For the last window of a program the first reply says so |
| Two windows of one program with one title: `act minimize` with the id of each | The right one goes. When both lay at the same place before the engine first listed them, or the program is made with GTK 4 and both have one size: `refused` |
| `act menu W File <an item with a visible result>` | `confirmed`, and what changed |
| `act menu W File Quit` | `refused`, the menu closed again, the program still there |
| `act menu W File nosuchitem` | `not_found` with the items that are there, the menu closed again |
| Any `act` above while you keep moving the mouse | `refused` with `paused` after three seconds, and nothing has moved or opened |
| Any `act` above while you hold a mouse button down and keep the mouse still | `refused` with `paused`, and nothing has moved or opened |
| `act menu W File nosuchitem`, and move the mouse as soon as the menu opens | The step ends, and the menu stays open |
| The stop key while a menu is open | Every step after it is `refused` with `stopped` |
| Take one monitor away after `displays`, then move `W` to where it was | `refused` |
| Any of them on Wayland | `unsupported` |
| `limit W`, then `act click X,Y` where an `xterm` lies over `W` | `refused` with `out_of_scope`, though `windows` does not list the `xterm`. With the `xterm` behind `W` the click runs |
| `act move W X,Y` so that `W` reaches past the right edge of the screen, then `act click` on a ref or a point beyond that edge | `refused`, and the pointer stays where it was |
| `act click X,Y` while a program keeps the pointer inside its own window, and X,Y is outside of it | `refused`, and no button was pressed |
| `act click <ref>` for each control of a GTK 4 program | That control is pressed, or the step is `refused` and says why. No other control is pressed |

Six tests do a part of this by themselves. They move windows and click in them,
so they are marked `#[ignore]`; run them inside `crates/linux`:

```
cargo test --lib -- --ignored --test-threads=1
DESKHAWK_TEST_WINDOW="W" cargo test --test desktop -- --ignored
DESKHAWK_TEST_WINDOW="W" cargo test --test clicks -- --ignored
```

The first line runs two that show windows of their own for a moment; one of them
needs a window manager. The second line runs three that need a program whose
first menu has an item "Quit" and that has no other window. The last one clicks
every check box and switch of its window twice, so take a window where they
change nothing else. It fails where such a click is refused: in a program made
with GTK 4.14 or later, and with an older GTK 4 when the window has a switch. No
title and no text of the window is printed.

**Run on 2026-12-22 and 2026-12-23** in a container with Ubuntu 24.04.5: Xvfb
21.1.12 with one screen of 3200 x 1200, openbox 3.6.1, at-spi2-core 2.52.0, one
GTK 3.24.41 and one Qt 5.15.13 program. `xrandr --setmonitor` made two monitors
at 100% of it. Every row came out as written with both programs, except the one
about Wayland, which was not tried. The first five tests passed. The one that
clicks passed with a window of GTK 3.24.41, GTK 4.10.4, GTK 4.12.3, Qt 5.15.13
and Qt 6.4.2; those of GTK 4 had check boxes and no switch.

Both programs also went through the rows about windows and menus under xfwm4
4.18.0, metacity 3.52.0 and i3 4.23, and under openbox with `Xft.dpi` at 144
(150%). xfwm4 and metacity have rules of their own for a window near the edge of
the monitors: metacity keeps all of it on one, and the reply is `unverified`
with the place it got. i3 keeps its windows tiled. There `move` and `minimize`
are `no_change` after two seconds, `resize` to less is `unverified`, `maximize`
is `unsupported`, and `menu` works.

For the rows with the mouse and the stop key, a second X server (Xephyr
21.1.12) ran inside the first, with a window manager of its own. `xdotool` moved
the mouse and pressed the key of the outer server, so the inner one got them as
from a real device. Input that `xdotool` sends to the same server does not
count as the person's: the guard leaves out what programs send there.

The menus were also tried with Mousepad 0.6.1, Geany 2.0 and LibreOffice Writer
24.2.7, and the steps for a window and `menu` with one Qt 6.4.2 and one GTK
4.14.5 program. The one made with Qt 6 did as the one made with Qt 5. In the one
made with GTK 4 the steps for a window worked, and `menu` was `unsupported`.
Since then one item of the menu is asked once more, right before Enter or Escape
goes out, whether it still shows. That question has not run with a real program.

Mistakes in the reading showed up on the way and are corrected: the items in an
open GTK 3 menu were missing, those past the edge of the window counted as
hidden, a minimised Qt window had no title, a checked item in a Qt menu did
not say so, and every control of a GTK 4 program was called disabled.

**GTK 4, by version.** A program made with GTK 4 answers 0,0 when it is asked for
a place on the screen, so the engine asks for the place inside the window and
adds where the X server has that window. What the answer means changed twice.
This was seen on 2026-12-23 with small programs that also printed where GTK
itself had drawn each control:

| Version | What the program tells | What comes of it |
|---|---|---|
| 4.4.0, 4.6.9, 4.8.1, 4.10.4, 4.12.3 | The contents of the control, without its padding and border | Clicks reach the control. Where a picture is (a button with only an icon, a switch, a text field) the program does not say what lies there, so the click is refused |
| 4.14.5 | The whole control, but moved right and down by its padding, and on a page of a notebook or a stack by the margin of that page once more | No place is shown, and every click on a ref is refused |
| 4.16.3, 4.18.5, 4.20.1, 4.22.4, 4.24.1 | A place that leaves out the padding and borders of all that hold the control, up to 58 points off in the trial | The same |

The program makes the same mistake when it is asked what lies at a point, so
nothing it says can put a wrong place right. A version whose first two numbers
are not in the table counts as a wrong one. To add one, compare the places as
above, also on a page with a margin and in a list that is scrolled half a row,
and put it into `counts` in `src/places.rs`.

- `act click` went through every control of two windows for each version, one
  with the title bar of the window manager and one that draws its own, and with
  4.6.9 and 4.12.3 also under xfwm4 with shadows.
- With 4.22.4, `invoke`, `toggle`, `set`, `select`, the keyboard, `click X,Y` on
  a check box and a menu button, and `invoke` on an item of the open menu worked.
- What is in an open menu or another popover has no place in any version. A
  click on it is refused; `invoke`, or the arrow keys and Enter, choose it.
- `gtk4-widget-factory` 4.14.5 ended itself when `GetActions` was asked of one
  of its buttons. So the engine asks for the names one by one with `GetName`,
  and never asks such a program for the shortcuts of its menu items.
- That and the places make reading such a window slower: a small one takes about
  twice as long. The numbers are in `docs/benchmarks.md`, under "Linux".
- Programs made with 4.4 to 4.8 say of no control that it shows. `see` lists
  them with `--offscreen` only, as it did before.
- A web page in a window of WebKitGTK 2.52.6 told none of its elements.
- What holds the control is asked for its place as well, one after the other. A
  call with many clicks deep inside a window of a busy GTK 4.4 to 4.12 program
  can take longer than 45 seconds for that reason.

**Added after those runs, and not run yet, but for the row that says so:**

| Command | Expected |
|---|---|
| Open a menu of `W` by hand, then `act click` on the ref of a control that lies below it | `refused`, because a popup of the program is at that place. The menu stays open, and no item of it is pressed |
| The same menu, then `see W` and `act click` on the ref of one of its items | That item is pressed. Say so when it is `refused`: the engine knows an open menu by its left and right edge, and both have to be where the program tells them, give or take 32 pixels |
| The same with an open combo box and an item of its list. Also with one that has to be scrolled into view, and with a list that reaches past the edge of its dialog over another window of the program | The same |
| `act hover` on a control whose tooltip then lies over another control, and `act click` on the ref of that one | `refused`. After `act hover` somewhere else, and with the tooltip gone, the same click presses it |
| `act click X,Y` on an item of the open menu | That item is pressed. This ran on 2026-12-23, with an app limit on, before the last change to this code, and not since |
| `act click X,Y --double` on a program that takes the pointer with the first click | `failed`, and `1 of 2 clicks had been sent` |

The first line of tests above has a hold of the pointer that begins between two
clicks since then. That part was not run either.

Most worth trying next: the window managers of GNOME and KDE (Mutter, KWin),
Firefox, a Java program, a real Flatpak or Snap program, and two real monitors.

## What is known to be missing

- `select` in a list of a GTK 4 program that holds rows it does not show, see
  section 6. A list of 300 rows was one, also at its top.
- `select` on most tabs of a GTK 4 notebook that has a hidden page which is not
  its last one, see section 6. The step is refused. Another page can show for a
  moment before the one from before is asked for again.
- Of a GTK 3 list or tree (`GtkTreeView`) only the rows that show are read, up
  to a bound, see section 6. The others are marked by `more_rows_not_read`.
- `select` on a row of such a list, and the check mark in a cell: the list
  answers no to the first and tells nothing of the second.
- The rows of a list that manages them itself and is no table, such as the
  places in the GTK 3 file chooser (a `GtkListBox`). It has the state word
  `rows_not_read`, and a `find` without a match names it.
- The items of the icon view and the compact view of Thunar 4.18.8. The view
  reports no children and names nothing at any point that it is asked about, and
  its app has no object for them in its cache. The source code says why (read
  2026-12-24): `exo-icon-view.c` of exo 4.18.0 hands its description of the icons
  to the ATK registry, and `gtk_widget_real_get_accessible` of GTK 3.24.41 looks
  there only for a widget whose class has no description of its own. This one
  has that of the container it is derived from. The view has the state word
  `contents_not_told`, and a `find` without a match names it. So has any other
  part of a window that shows, takes the focus, is 64 pixels or more in both
  directions and has no name, child, text, value, selection or action. In a
  program made with GTK 4.14 or later none is marked, because the size is not
  known there.
- A program made with GTK 3 hears nothing while a dialog is open that an action
  of its own opened from inside the press (`gtk_dialog_run`), and the first key
  in that dialog hung it for as long as it was watched. Seen on
  2026-12-24 with a small program with one such button, on X11 (openbox) and on
  Wayland (mutter 46.2 with a pretend keyboard). `invoke`
  can end there; its reply then warns. A click that closed the dialog left the
  program well, and a `click` on the button in place of `invoke` led to no such
  state. `menu` presses its item with a key for this reason.
- Wayland: real input, bringing a window to the front, the guard, the stop
  key and `look`. The reasons are in `docs/platforms.md`. weston 13.0.0, started
  as in the workflow, offers neither xdg-activation, ext-idle-notify nor a seat,
  and the session has no portal.
- Wayland: `displays`, `look screen N`, `move`, `resize`, `maximize`,
  `minimize`, `restore` and `menu`.
- Windows of apps that do not speak AT-SPI are not listed, also on X11.
- Characters the active keyboard layout has no key for cannot be typed; the
  engine never changes the keyboard mapping to make room for them. Layouts
  that use the older per-script keysyms (Cyrillic, Greek, ...) are not
  matched, so their letters count as missing.
- An element's AT-SPI id (`aid`) is not read.
- `colors` and `look_marked` (optional operations of the trait) are not
  implemented.
- A window is matched to its X window by process id, title, place and size.
  Where that leaves a doubt, the window is still read through AT-SPI, but steps
  that place it or have to bring it to the front are refused, and so is
  `look` at it while it is not in front. Two that are alike stay told apart
  once they had been for a second, and no longer than the lists agree with it.
  One for which no X window is left at all gets no picture either way, unless
  its program says where on the screen it is.
- A program in a sandbox has no X window under the process id that AT-SPI knows.
  Its window is told by the title together with the place or the size, and not
  while another window could be it. By the title alone it is only listed, and
  only where one of each is left. This was tried with windows that were given a
  wrong process id, and with two small GTK 4.14.5 programs, each in a process
  namespace of its own (bubblewrap 0.9.0) with `xdg-dbus-proxy` 0.1.5 between it
  and the accessibility bus. No installed Flatpak or Snap program was tried.
- No click on a ref in a program made with GTK 4.14 or later, and none on what is
  in a popover of any GTK 4 program: see section 12. `type --into` fails in all
  of them, because the program lets nobody else set the focus.
- An app whose name has one of `/ \ : * ? " < > |` in it cannot be put in an app
  limit.
- The items of a closed GTK 3 menu are not read; `see` shows them while the
  menu is open.
- Of the popups that can lie over a control, a step with the mouse on a ref sees
  only one that is a window of its own. A popup that the program draws inside its
  own window still gets the click. GTK 3 is known to do that with popovers, such
  as the menu behind a button in a title bar; it was not tried here.
- A popup that its program lists as a window of its own, as section 3 expects of a
  GTK 3 menu or combo box, counts as another window. A step with the mouse on a
  ref of the window below is refused there, also when the control is in that
  popup. One on a ref of the popup itself is refused where it cannot be told which
  X window that is. Not tried.
- An item of a menu that has closed is not told from any other control. Where its
  program goes on telling a place for it, a step with the mouse on its ref goes
  to what lies there now. Not tried.
- Only for a program made with GTK 4 is a place turned from the program's points
  into pixels. What a GTK 3 or a Qt program tells when it is drawn larger
  (`GDK_SCALE=2`, `QT_SCALE_FACTOR=2`) is not proven. If it tells points, a step
  with the mouse on a ref goes to another place of the same window. The 150% in
  section 12 was `Xft.dpi`, which is another setting.
- `paste` and `clipboard` on Wayland (the Clipboard portal is not built).
- Clipboard content that its program hands over in parts (`INCR`), as it does
  with a long text: `paste` is refused over it, and `clipboard` does not read
  it.
- After a `paste` no clipboard manager is asked to keep the old content
  (`SAVE_TARGETS`). It is there for as long as the engine host runs.
