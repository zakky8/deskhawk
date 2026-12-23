# Testing the macOS backend on a real Mac

**Not run on macOS.** This crate has only been built and tested on Windows.
It compiles for `aarch64-apple-darwin` and `x86_64-apple-darwin` (`cargo
check`, no linking), and the parts that do not touch the system pass
their unit tests on Windows. No line of `src/mac/` has ever been executed. If
you run the steps below, you are the first person to see whether any of it
works. Expect corrections to be needed; the list at the end says where they
are most likely.

Every expected output below is what the code is written to print, not what
anybody has seen it print.

## Before you start

- A Mac with macOS 14 or later for all steps. `look` needs macOS 14; the
  crate links ScreenCaptureKit, which Apple's documentation lists from
  macOS 12.3, so nothing is expected to start on an older system.
- Rust 1.85 or later. Run every command inside `crates/mac`.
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

Expect `test result: ok.` with 221 passed, 0 failed: 217 of the 218 tests
that pass on Windows (one only exists off macOS) plus four that only exist
on a Mac (`mac::tests`). Those four
compare the accessibility names written out in `src/axnames.rs` with the ones
AppKit exports, list the displays, write to a pasteboard of their own and look
at its change count, and ask for the permission state and the window list.
A failure of `the_names_written_out_match_the_ones_appkit_exports`
prints the pairs that differ: send those, they are system constants.

### 2. Status with nothing granted

Remove the terminal from Accessibility, Screen Recording and Input Monitoring
(System Settings > Privacy & Security), then:

```
cargo run --example mac_probe -- status windows "see focused"
```

Expect:

- `platform macos state Ready`;
- `capabilities [wait,timeline]` and nothing else;
- `reason` holding three sentences, one per setting, each starting with the
  setting's name: `Accessibility is off for this app: turn it on in System
  Settings > Privacy & Security > Accessibility.` and the same for Screen
  Recording and Input Monitoring;
- `windows` still lists windows (ids, rectangles, `accessible=false`); titles
  may have length 0 without Screen Recording;
- `see focused` prints `error NoAccess:` and the Accessibility sentence.

No system prompt may appear at any point. If one does, that is a failure.

### 3. Status with everything granted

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
let the window come to the front", say which.

Then open File > Save on the right document (a sheet) and read the window
again: the sheet's controls are part of the window's tree, and
`typeinto <the name field> test` types into the sheet. Cancel the sheet by
hand.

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

## Where corrections are most likely

None of these could be checked without a Mac.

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
   by order only.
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

## Known gaps

- The menu bar is not part of any window's tree and is not read. Menus that
  a control opens are read as children of that control.
- A sheet is listed by the system as a window of its own; read through its
  own id it gives a frame only. Read the window it belongs to.
- Chromium and Electron apps build their accessibility tree only when asked
  to by a private attribute; this crate does not set it, so such windows may
  read as nearly empty (`has_tree=false`).
- `colors` and `look_marked` are not implemented: they return `Unsupported`.
- Reading costs up to three calls to the app per element. Nothing was
  measured.
- Typing into an element inside a popover that hangs outside its window may
  be refused as "not in front".
