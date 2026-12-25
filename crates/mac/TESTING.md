# Testing the macOS backend on a real Mac

**Run on macOS only in CI, against one app, and not all of it.** No person has
reported using this backend on their own Mac. On GitHub-hosted macOS runners:

- CI builds the crate and runs its unit tests (`.github/workflows/ci.yml`).
- A separate job (`.github/workflows/desktop-macos.yml`) drives the system
  Calculator through the `deskhawk` program. `docs/platforms.md` has the
  details. In short:
  - On 2026-12-18: `status`, `windows`, `see`, four `invoke` steps, one real
    key press and `look window`. With TextEdit open outside an app limit: the
    limit and its question box.
  - On 2026-12-20, with the same: a click with the real pointer, the pause
    while another program posted key presses, the stop key and the resume box,
    and `look` at the one allowed window with a window of TextEdit over it.
  - On 2026-12-24 the same with the code of 0.2.1, whose question box asks for
    a Yes twice: a script answered No, and then Yes both times.

Not run on a Mac:

- `displays`, `look screen 2` and the steps that place a window (`move`,
  `resize`, `maximize`, `minimize`, `restore`);
- `menu`, `paste`, `clipboard`, `apps` and `open`;
- scrolling, `hover`, `drag`, `hold` and `click --with`. The last four have been
  tested only with a pretend desktop.

Not checked either: the permission steps, because the runner had the
permissions already, a second display and a Retina display.

If you run the steps below, you are the first person to do so. Except where a
step names a CI run, every expected output is what the code is written to
print, not what anybody has seen it print. The CI jobs used the `deskhawk`
program and another app, and not the probe of these steps. Expect corrections
to be needed; the list at the end says where they are most likely.

## Before you start

- A Mac with macOS 14 or later for all steps. `look` needs macOS 14; the
  crate links ScreenCaptureKit, which Apple's documentation lists from
  macOS 12.3, so nothing is expected to start on an older system.
- Rust 1.95 or newer. Run every command inside `crates/mac`.
- A test app with nothing private in it: **TextEdit** with one new, empty
  document (Format > Make Plain Text is fine). Steps that click or type are
  aimed at that document only.
- The tester's console: `cargo run --example mac_probe`. It reads one command per
  line; `help` lists them. Titles, names and values print as lengths
  (`(12 chars)`) until you type `names on`. Leave names off whenever a private
  window is on screen, and turn them on only while TextEdit is the window you
  read.
- The product never asks for a permission and never opens System Settings.
  You grant each permission by hand. The entry in the list is the program
  that started the probe, which is usually your terminal app (not checked on
  a Mac). After changing a permission, quit the probe and the terminal and
  start again.
- Debug lines go to stderr when `DESKHAWK_DEBUG=1` is set. They hold counts
  and timings, no text from your apps.

## What to send back

For each step: passed or not, and the lines the probe printed with names
**off**. Counts, timings, role words, error codes and the product's own
messages are fine to share. Do not share window titles, names or values from
your own apps.

## The steps

### 1. Unit tests

```
cargo test
```

Expect `test result: ok.` with 0 failed. In CI on 2026-12-24, at commit
`176d424`, 325 passed: 319 of the 320 tests that pass on another system (one
only exists off macOS) plus six that only exist on a Mac (`mac::tests`). Newer
source can have more. Those six check when a menu item counts as one
without a shortcut, compare the accessibility names written out in `src/axnames.rs` with the ones
AppKit exports, list the displays and their scales, write to a pasteboard of
their own and look at its change count, and ask for the permission state and
the window list.
A failure of `the_names_written_out_match_the_ones_appkit_exports`
prints the pairs that differ: send those, they are system constants.

### 2. Status with nothing granted

Remove the terminal from Accessibility, Screen Recording and Input Monitoring
(System Settings > Privacy & Security; macOS 27.0 to 27.2 shows the first as
Device Control and Data Access), then:

```
cargo run --example mac_probe -- status windows "see focused"
```

Expect:

- `platform macos state Ready`;
- `capabilities [wait,timeline]` and nothing else;
- `reason` holding three sentences, one per setting, each starting with the
  setting's name: `Accessibility is off: turn it on in System Settings >
  Privacy & Security > Accessibility.`, and `... is off for this app: ...` for
  Screen Recording and Input Monitoring. On macOS 27.0 to 27.2 the first one ends with
  `Device Control and Data Access.` From 27.3 on it goes on: never
  click Bypass System Protections, the address of the
  [install page](../../docs/install.md#mac-permission), and that it may be
  System & App Protection Override (untested). Say which version
  `sw_vers` prints;
- `windows` still lists windows (ids, rectangles, `accessible=false`); titles
  may have length 0 without Screen Recording;
- `see focused` prints `error NoAccess:` and the Accessibility sentence, and no
  hint about a more privileged process.

No system prompt may appear at any point. If one does, that is a failure.

### 3. Status with everything granted

On macOS 27.3 and later nobody has checked which entry DeskHawk needs. If
Accessibility alone is not enough there, either stop and report that, or follow
the steps on the [install page](../../docs/install.md#mac-permission). They allow
only the calculator, with Ask First, so leave out the steps below that read or
drive another app. Never click Bypass System Protections.

Grant all three, restart the terminal, run `status`. Expect capabilities to
hold `wait timeline see find act accessibility events look screen_recording
input_monitoring guard stop_key` and `reason -`.

Then grant only Accessibility and Screen Recording. Expect `guard` and
`stop_key` to be missing from the list, `reason` to hold the Input Monitoring
sentence, and `type hello` to print `effect=Refused ... error=Some(NoAccess)`:
without the watch on your own input the product does not send any.

### 4. Windows

With a few apps open, one window minimised and TextEdit in front: `windows`.

- Order is front to back; exactly one line has `focused=true`, and it is
  TextEdit's document.
- The minimised window is listed with `minimized=true`.
- Rectangles are in screen points with the origin at the top left of the main
  display. On a second display to the left, `x` is negative.
- With `names on`, titles and app names are right.
- The time printed is a few milliseconds; a second `windows` straight after is
  faster (a 30 ms cache).

### 5. Reading a window

Type a line into the TextEdit document by hand, then `names on` and
`see focused all`.

- `has_tree=true truncated=false`, `total` in the tens.
- `roles:` holds `window=1` and at least `edit`, `button`, `scrollbar` or
  `pane` entries; the three title-bar buttons are `button`s.
- The text area's line shows role `edit`, your text as `value`,
  and `set` among its actions.
- `read_ms` is under 100 for TextEdit.
- Run the same command again: every element keeps its ref (`e5` is still the
  text area) and `generation` does not go up. **This is the check for ref
  stability**, which rests on the system's hash of an element and, when that
  changes, on the element's kind, name, size and place.
- `see focused` (no `all`) lists only what can be acted on; `see focused 3`
  prints `shown 3` and `truncated=true`.
- Try one large window too (Finder in list view, or Safari on a long page):
  `truncated=true` is expected only above 5,000 elements or after 2 seconds.
  Note `total` and `read_ms`.

### 6. A password box is never read

Open any window that has a password box (the new password item sheet of
Keychain Access, or a sign-in page in Safari), type a made-up word into the
box, then `see focused all` with names **off**.

Expect `passwords: 1 (with a value: 0)` (or the number of boxes on screen and
always 0 with a value). The box's line shows `password=true value -`. With
`names on` the made-up word must not appear anywhere in the output. Then
`set <ref of the box> abc`: the `echo` in the printed line must not show
`abc`.

### 7. The timeline

Start the probe, `see focused` on TextEdit (this makes the window tracked),
then `changes` once to clear the list. Now, by hand:

| You do | `changes` then shows |
|---|---|
| type a word into the document | `element_changed` at least 1 |
| drag the window | `window_moved` 1 or more |
| minimise it, then bring it back | `window_minimized=1`, `window_restored=1` |
| click another app, then TextEdit | `window_focused=2` |
| open a second document, close it | `window_opened=1`, `window_closed=1` |
| start and quit Calculator | `window_opened` and `window_closed` for it |

`wait 10000` followed by a key press in the document should return
`met=true` in well under a second; with nothing happening it returns
`met=false waited_ms 10000`. With `DESKHAWK_DEBUG=1` a line
`events: observing 1 of 1 apps` shows the observer was registered.

### 8. Acting through accessibility

In the TextEdit document, with `names on`, find refs with `see focused`.

- `set <text area> hello from the probe` prints `effect=Confirmed
  route=pattern` and the document shows the text.
- `invoke <ref of the zoom button>` (the green one) prints `route=pattern`
  and the window changes size; a `window_moved` change is listed.
- Open Format > Font > Show Fonts, read that window, and try `toggle`,
  `select` and `expand` on a checkbox, a list row and a pop-up button there:
  each prints `route=pattern` and `effect=Confirmed` when the control changed.
- `invoke <ref>` on a ref from before the Fonts window closed prints
  `effect=Failed ... error=Some(StaleRef)`.

### 9. Real input

TextEdit's document in front, empty. Take your hands off the mouse and
keyboard as soon as you have pressed Return: the product waits until you
have been still for 1.5 seconds. `later 2000 <command>` runs a command two
seconds after Return.

- `click <text area>` prints `route=input effect=Confirmed` or `NoChange`,
  and the pointer is in the middle of the text area.
- `click <text area> right` opens a context menu. Press Escape by hand.
- `click <a button's ref>` moves the pointer there and prints `route=input`.
- `typeinto <text area> Grüße 123` types exactly that text.
- `key cmd+a` selects all; `key backspace` empties the document. `key win+a`
  and `key meta+a` do the same as `cmd+a`.
- `key ctrl+alt+shift+x` sent by the product must **not** stop the product:
  `status` still prints `state Ready` afterwards. Only your own key press
  is the stop key.
- `click 400,300 left 2` double-clicks at that screen point.
- The product's own input must not pause the product: ten `type x` commands
  in a row all print `route=input` with no `Paused` error. If they pause, the
  tag on the product's events is not being seen by its own watch.

The probe has no commands for the steps that rest the pointer or keep
something down. Check them with the `deskhawk` program, again with your hands
off after Return. `deskhawk see` gives the refs and the points.

- `deskhawk act hover <a toolbar button>`: the pointer rests on it and its
  tooltip shows. Say whether the reply lists the tooltip and says
  `confirmed`, or says `no_change`.
- `deskhawk act drag <a point on the title bar> to <a point further down>`:
  the window goes along and stays there, and the reply says `confirmed` and
  lists its move.
- `deskhawk act drag <a point before a word> to <a point behind it>`: the word
  is selected.
- `deskhawk act hold a 1000`: the letter appears. Say how many times.
- In Finder, click one file by hand, then `deskhawk act click <another file>
  --with cmd`: both are selected.
- `deskhawk act hold shift 8000`, and press a letter key after two seconds:
  the step ends at once with `paused` and says how long it lasted. The next
  letter you type is a small one, so nothing stays down.
- Drag the window a long way, and move the mouse meanwhile: the window goes
  back to where it was, and the reply says that the button was let go there.
  The same with Control+Option+Shift+X in place of the mouse; then
  `deskhawk resume`.

### 10. Scroll direction

Put fifty lines into the document, scroll to the top by hand, then
`scroll <text area> 0 3`.

Expect the view to move **down** (later lines appear), by about three lines.
`scroll <text area> 0 -3` moves it back up. In a window with a horizontal
scroll bar, `scroll <ref> 3 0` moves the view to the **right**. If either
direction is reversed, `WHEEL_DOWN_SIGN` or `WHEEL_RIGHT_SIGN` in
`src/plan.rs` has the wrong sign: say which. Check with "natural scrolling"
both on and off in System Settings; the direction should not depend on it.

### 11. The pause and the stop key

- Wiggle the mouse and, within a second, enter `type hello` (typing the
  command and pressing Return is itself keyboard use, so the pause applies).
  Expect the text to appear about 1.5 seconds after your last key or mouse
  movement, not at once. Keep moving the mouse for four seconds after
  pressing Return: expect `effect=Refused ... error=Some(Paused)` and nothing
  typed.
- `status` prints `state Paused` (you have just typed it); `later 2500
  status` with your hands off prints `state Ready`.
- Press Control+Option+Shift+X anywhere. `status` prints `state Stopped` and
  `reason stop key`; every later command that acts prints
  `error=Some(Stopped)`. Restart the probe to go on.

### 12. Pictures

Needs Screen Recording.

- `look screen 800 /tmp/screen.png` prints `picture 800x...` with the main
  display's rectangle, and the file opens as a correct picture: colours
  right (a blue thing is blue, not orange), not upside down, not sheared.
- `look window:focused 0 /tmp/window.png` shows TextEdit's window only.
- `look <ref of the text area> 0 /tmp/element.png` shows the text area.
- `look 100,100,300,200 0 /tmp/region.png` prints `picture 300x200` on a
  plain display. On a Retina display the picture may be 600x400: say which
  you got. The picture must show the part of the screen that starts 100
  points right of and 100 points below the **top-left** corner of the main
  display. If it shows a part measured from the bottom-left corner, say so.
- The `colors:` line of a mostly white window starts with a white.
- On macOS 15.2 or later the capture goes through
  `captureImageInRect:completionHandler:`; on 14.0 to 15.1 through a display
  filter. If you can, run this step on both.
- With a second display, capture a region that lies on it, and one that
  spans both. On macOS before 15.2 the spanning capture returns only the
  part on one display, and `of rect` says which part.
- Without Screen Recording, each command prints `error NoAccess:` and the
  Screen Recording sentence.

The picture of one window alone, which `deskhawk look` uses under an app
limit, is not reachable from the probe. Check it with the `deskhawk`
program instead, with TextEdit open and one of its windows dragged over
part of Calculator:

- `deskhawk look window Calculator` with no limit: the colours include
  TextEdit's white where it covers Calculator.
- `deskhawk limit Calculator`, then `deskhawk look window Calculator`: the
  colours are Calculator's own, and the size on the `look` line is the
  window's frame with no shadow margin. On 2026-12-20 a CI job on a hosted
  macOS runner showed this for one window on one non-Retina display.
- The same on a Retina display, on a second display (also one to the left
  of the main one, at negative coordinates), and for a window on another
  Space or in full screen: say what came back. None of these was tried.
- Close Calculator between the two commands: expect an error, not a wait
  of more than five seconds.
- `deskhawk limit --off` asks you in a box; answer Yes to end the test.

### 13. Opening things

- `open https://example.com` opens the default browser.
- `open ~/Documents` opens the folder in Finder.
- `open com.apple.calculator` and `open Calculator` both start Calculator.
- `open no-such-app-zzz` prints `effect=Failed error=Some(NotFound)`.
- `open Calculator; say hi` does not speak: no shell is involved, and the
  whole text is looked up as an app name and not found.

Each successful one prints `route=shell` (the shared name for this route;
on macOS it is the workspace) and, when a new window appeared, lists a
`window_opened` change.

### 14. Two documents of one app

Open two TextEdit documents side by side, click into the left one by hand,
read the right one (`see title:<its title>`), then
`typeinto <text area of the right one> right side`.

Expect the right document to come forward and receive the text. If the text
lands in the left document, or the step is refused with "the system did not
let the window come to the front" or "another window of the app has the
keyboard", say which.

Then open File > Save on the right document (a sheet) and read the window
again: the sheet's controls are part of the window's tree, and
`typeinto <the name field> test` types into the sheet. Then press New Folder in
that sheet by hand, which opens a sheet on the sheet, read the window once
more, and type into its field the same way: that has to work too. If it is
refused with "another window of the app has the keyboard", say so. Cancel both
by hand.

### 15. An app that does not answer

Start Calculator, note its process id from `windows`, read it once, then in
another terminal `kill -STOP <pid>`. Now `see <its window id>`.

Expect an answer within about four seconds: either `error Timeout` or a
tree with `truncated=true`. The probe must not hang.
`windows` must still answer. Afterwards `kill -CONT <pid>`.

### 16. Stop

`stop`, then `status` and `type x`. Expect `state Stopped`, `reason the
tester typed stop`, and `effect=Refused error=Some(Stopped)`. Quit with `quit`; the probe must exit at once, which
shows its three threads ended.

### 17. Paste, the clipboard and the installed programs

The probe has no commands for these. Check them with the `deskhawk` program,
with TextEdit in front and your hands off the mouse and keyboard after
Return. `deskhawk see --window TextEdit` gives the refs. Copy a word that is
not private first: that is the old content below.

- `deskhawk act paste "Grüße, 世界" --into <text area>`: the document shows
  exactly that text, and the reply says `confirmed` and `paste <9 chars>`.
  Press Cmd+V by hand: the old content comes, not the pasted text.
- Copy a picture, and paste again: the step is refused and says to use
  `type`. Cmd+V by hand still gives the picture.
- Copy text with colours from a web page, paste a word into TextEdit through
  `deskhawk`, then press Cmd+V in a document that takes rich text: the colours
  are still there.
- `deskhawk act paste abc --into <a password box>`: refused, and the box
  stays empty.
- `deskhawk limit TextEdit`, another app in front, `deskhawk act paste abc`:
  refused with `out_of_scope`. `deskhawk limit --off` and Yes end that.
- `deskhawk clipboard`: a box asks. No: the reply says that nothing was read.
  Yes: it shows the word you copied. With no answer the box closes after 30
  seconds, and the reply is that of a No.
- `deskhawk apps` lists the apps of the Applications folders by the names that
  Finder shows. `deskhawk act open "<one of them>"` starts it. Try one whose
  file has another name than Finder shows.
- With a window of that app open, `deskhawk limit <its window>` and then
  `deskhawk apps`: the app is in the list. If it is not, send what its
  `Info.plist` has for `CFBundleDisplayName` and `CFBundleName`, and the app
  name that `deskhawk windows` prints.

Say at which of these steps macOS itself asked you about the pasteboard, if
at any, and what the reply was then.

### 18. Monitors, windows and menus

These are commands of the `deskhawk` program, not of the probe: run
`cargo build -p deskhawk` in the root of the repository and use
`target/debug/deskhawk`. They need Accessibility and Input Monitoring, and
`look screen 2` needs Screen Recording. Have TextEdit in English open with one
new, empty document, called `Untitled` here.

- `displays` prints one line for each display, the main one first, in points.
  A Retina display has `scale 2`; a display to the left has a negative X.
- `look screen 2` gives the second display alone.
- `act move Untitled 200,150`, then `act resize Untitled 700x500`: both
  `confirmed`, and `windows` shows the same rectangle.
- `act resize Untitled 130x40`: `unverified`, with the smallest size
  TextEdit gives the window.
- `act move Untitled 90000,150`: `refused`, and the position it names is
  accepted when you send it.
- `act maximize Untitled` fills the display apart from the menu bar and the
  Dock, with the Dock at the bottom, at a side and hidden. `act restore
  Untitled` puts the window back where it was. When you moved it by hand in
  between, `restore` answers `no_change`; when you maximised it yourself, it is
  `refused`.
- `act maximize Untitled`, hide TextEdit with Cmd+H, click it in the Dock, then
  `act restore Untitled`: the window is back where it was. The same with a look
  at another Space in place of Cmd+H.
- On a MacBook with a camera in its display, while the Dock and the app in
  front are on a second display: `act maximize` of a window on the built-in one
  is `confirmed`. If it is `unverified`, send the rectangle that it gives.
- `act minimize Untitled` is `confirmed` and says that this was the last
  window of TextEdit; `act restore Untitled` brings it back.
- `act menu Untitled Format "Make Plain Text"`: `confirmed`, and what
  changed. The menu may flash by. `act menu Untitled Format "Make Rich Text"`
  takes it back.
- `act menu Untitled TextEdit "Quit TextEdit"` and `act menu Untitled File
  Close`: `refused`, the menu closed again, TextEdit still there.
- `act menu Untitled File nosuchitem`: `not_found` with the items that are
  there, and the menu closed again.
- Open Format > Font > Show Fonts and click into the search field of that panel,
  then `act menu Untitled Edit "Select All"`: the document comes to the front
  and its text is selected, or the step is `refused` and says that another
  window of the app has the keyboard. It must not select anything in the panel.
  The same while an alert of TextEdit is open: `refused`.
- Click into that search field again, then `act type hello --into <text area>`:
  the document gets the text, or the step is `refused` in the same way. Nothing
  may go into the panel. Then the same with the document alone and nothing else
  of TextEdit open: it must not be refused.
- Two files with one name, from two folders, open in two windows of the same
  size, both moved to the same place: the window steps and `menu` are
  `refused`. Move one of them by hand, and they run.
- Any of these steps while you keep moving the mouse: `refused` with
  `paused` after three seconds, and nothing has moved or opened.
- `act menu Untitled File nosuchitem`, and move the mouse as soon as the menu
  opens: the step ends, and the menu stays open.
- Move the window past the right edge of the display, then `act click` on a
  point beyond that edge: `refused`, and the pointer stays where it was.

Five tests do a part of this by themselves. They move the window, so they are
marked `#[ignore]`:

```
DESKHAWK_TEST_WINDOW="Untitled" cargo test --test desktop -- --test-threads=1 --ignored
```

## Where corrections are most likely

No person has checked these on a Mac. The CI job on Calculator touches some of
them and settles none of them for other apps.

1. **Scroll sign** (step 10).
2. **Ref stability** (step 5): whether the system's hash of an element stays
   the same between two reads, and differs between two elements.
3. **Notifications** (step 7): observers are registered on the app's element
   only; whether changes deep inside a window then arrive is not known. If
   they do not, changes are still found while somebody waits, by re-reading.
4. **Which permission does what**: that a listen-only event tap needs Input
   Monitoring, and that posting events needs Accessibility.
5. **Bulk reads**: whether a missing attribute comes back as an error value
   or as a null inside the bulk answer. Both are handled.
6. **Window titles and minimised windows** from the Quartz window list:
   whether titles need Screen Recording, and what rectangle a minimised
   window reports.
7. **Matching a Quartz window to its accessibility window** is done by
   rectangle and title, because the public API has no id that links them.
   Two windows of one app with the same title, size and place are told apart
   by order only. The window steps and `menu` (step 18) refuse those.
8. **The app and the window in front**: the app is taken from the
   system-wide accessibility element, then from the workspace, which can be
   out of date in a program without a main run loop. Whether a window takes
   the key presses is taken from the app's focused-window attribute where
   the app answers, else from the order of the window list (step 14).
9. **Captures**: which corner `captureImageInRect:completionHandler:`
   measures its rectangle from (the top-left is assumed), the pixel layout
   of the picture (BGRA is expected; three other 32-bit layouts are read),
   Retina scale, and calling these APIs from a thread that is not the main
   one.
10. **Some accessibility names** not exported by the crates read on
    2026-12-18 (step 1 checks the others): `AXScrollToVisible`,
    `AXTextLink`, `AXTabButton`, and the web roles used by browsers.
11. **The pasteboard** (step 17): it is used from a thread that is not the
    main one. The code expects that clearing returns the change count that
    the pasteboard has from then on, and that writing does not change it
    (step 1 checks that on a pasteboard of its own).
12. **The pasteboard from macOS 15.4 on**: whether the system asks the person
    when `paste` keeps the old content or `clipboard` reads, how long the call
    then takes, and what it returns after a no.
13. **The name of an app under a limit** (step 17): the window list is
    expected to use the name that the app's bundle gives.
14. **Whether a menu shows** (step 18) is taken from the item's `AXSelected`
    and from the rectangle of the menu below it. Whether an item in the menu
    bar has `AXSelected`, and whether that rectangle is empty while the menu is
    closed, is not known.
15. **Opening and closing a menu** (step 18): an app is thought not to answer
    the press before its menu closes, so the engine waits 0.3 seconds for the
    answer and then reads. Whether an app answers at all while its menu is
    open, whether `AXPress` opens a menu inside a menu, and whether a menu takes
    `AXCancel` or needs the Escape key that is sent otherwise, is not known.
    Before Escape the menu is looked at up to three times, again each time that
    listing the windows took longer than 0.1 seconds; when all three took
    longer, no key goes out and the menu stays open. This has run on the
    pretend desktop only.
16. **The Apple menu** is thought to be the first item of the menu bar. It is
    left out by that place and by the name `Apple`.
17. **What a maximised window fills** (step 18): the Dock's place is the
    rectangle of the list in the Dock's own accessibility tree, and the menu
    bar's height is that of the `AXMenuBar` of the app in front, else of the
    window's own app. What the first gives while the Dock is hidden, and the
    second while the menu bar hides itself, is not known. That height is used
    for every display: one with a camera in it has a higher menu bar, and a
    window there may end below the display and not count as maximised.
18. **The window in front while a menu is open** (step 18): it is asked for
    before each item is opened or pressed. If the system names no window then,
    or the menu itself, every `menu` step ends with a refusal. If the app does
    not answer then, every one ends with `timeout` once its 5 seconds are over.
19. **A window in full screen** (step 18): what `AXPosition` and `AXSize` do to
    it is not known.
20. **Dialogs and panels over the window** (step 18): `menu` runs when the
    app's `AXFocusedWindow` is its window or a sheet of it. When the app says
    that it has no such window, it runs when its window is the first in the
    window list, which holds no floating panel. When the app does not answer, it
    is asked again until the time of the step is up, and that ends the step.
    `type --into` is refused when the attribute names another window that is no
    sheet of its own. Whether that attribute names a sheet, a panel or an alert
    at all, whether the sheet's `AXParent` is the window (for a sheet on a
    sheet: the sheet below it), and which subroles alerts and panels have, is
    not known.
21. **The app's list of its windows** (step 18): in which order `AXWindows`
    has them, and whether those of another Space are in it, is not known.
22. **How long reading takes** (step 18): each item of a menu is asked on its
    own, and a `menu` step has 5 seconds to press the last one.
23. **"Hide Others"** (step 18) is told by the id `hideOtherApplications:` or by
    the shortcut Cmd+Option+H. Which id a program gives it that has an action
    of its own for it is not known.
24. **A window that is out of sight** (step 18): the list of all windows is
    expected to hold those of another Space and of a hidden app, and no window
    that has closed. An app can also keep one that it closed, to show it again.
25. **How long one element is waited for** (step 17): `paste` sets this on the
    element of the field while another command may be asking the same one. That
    this does no more than shorten the other's wait is assumed.

## Known gaps

- The menu bar is not part of any window's tree, so `see` and `find` do not
  show it; only `menu` reads it. Menus that a control opens are read as
  children of that control.
- A sheet is listed by the system as a window of its own; read through its
  own id it gives a frame only. Read the window it belongs to.
- Chromium and Electron apps build their accessibility tree only when asked
  to, so such windows may read as nearly empty (`has_tree=false`). With
  `DESKHAWK_MAC_FULL_TREE=on` this crate sets the attribute that Electron
  documents for it (`AXManualAccessibility`, see `src/wake.rs`) and no other.
  That is off by default, type-checked and tested against a pretend desktop
  only. To test it: start an Electron app and run `deskhawk see` on its window.
  Then run `deskhawk serve --shutdown`, set the variable to `on` and run `see`
  twice. Send how many controls each showed and how long the second one took.
  `deskhawk status` then has `full_tree` among the capabilities.
- `colors` and `look_marked` are not implemented: they return `Unsupported`.
- Reading costs up to three calls to the app per element. Nothing was
  measured.
- Typing into an element inside a popover that hangs outside its window may
  be refused as "not in front". So may typing into any popover, should the app
  name that as the window with the keys.
- `type --into` is refused when the app says that a dialog, a floating panel or
  an alert of its own has the keys. When the app does not answer, or names no
  window, the window list decides, and it does not hold the last two. So the
  text can go there still. `paste --into` asks whether the field has the focus.
- `key`, `hold`, `type` and `paste` without a ref go to a floating panel or an
  alert of the app in front that has the keys, also when it came up while the
  step waited: they are only refused when another window of the list came to
  the front, `paste` also when the app names another ordinary window.
- Under an app limit a step at `X,Y` is checked against the window list, which
  holds the windows of layer 0 only. A floating panel or an open menu of
  another program is in a higher layer, so a click there can land in it. To
  close this the system would have to be asked which window is at the point.
