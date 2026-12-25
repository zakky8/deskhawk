---
title: "Presence: see what an AI agent does on your PC"
description: The badge, pointer, outline and key caps DeskHawk shows on Windows while an agent works, what is never shown, and the settings for presence and pace.
last_modified_at: 2026-12-25
---

# Presence: seeing what an agent does

While an AI agent uses your PC through DeskHawk, DeskHawk shows you what it does. You see who is acting, what the step is, where it lands and how it ended, and you see how to stop it.

Presence is on by default. It works on Windows only for now. On macOS and Linux the engine host runs without it, and `deskhawk status` says `presence: not available on this system`.

## What you see

<p>
  <img alt="A frame of the recording: the badge at the top of the screen says by claude, Clicking Equals, and names the stop key. In Calculator, DeskHawk's pointer is on the equals key, which has an outline and a tick, and the display shows 5,842" src="assets/presence.png" width="1280" height="720">
</p>

| Part | What it means |
|---|---|
| The badge, at the top of the screen | An eye whose lens is the state, and under it one line: who is acting, what the step does and how it ended, the app limit if one is set (`Chrome only`), and the key that stops everything. While a step is at that place, the badge is at the bottom of the screen. It is almost clear while your mouse is over it |
| DeskHawk's own pointer | A steel blade: where a step acts. It is not your mouse pointer. It moves to each target, also for steps that do not use the mouse. For a click, a hover, a drag or a scroll its tip is where the input goes: the point the step names, or the middle of the control. For a step that uses the control's own action, such as `invoke` or `toggle`, it rests just inside the right edge |
| The agent's name beside the pointer | Who moves it. It is there while the pointer travels. It stays with the pointer only when the name is new, or when the pointer was not on screen before |
| A pen in place of the pointer | A step puts text into a field (`type`, `set` or `paste`). It is on the upper right corner of the outline, outside the text, and has no name beside it |
| A ring, small arrows or a line at the pointer | A click, a scroll and its direction, or the way of a drag |
| An outline around a control | The control the step acts on. For `move`, `resize`, `maximize`, `minimize` and `restore` it is around the window, and at the end it is where the window is then. For `menu` it is around the item that is pressed, once DeskHawk has found it. These steps have no pointer. The outline is just outside the control. Around something lower than 30 units and higher than about 9, such as a row of a list, it is on the control's own edges, so that it does not cut through the text around it. At the end its form changes, and a small sign at its lower right corner says how the step ended: see [below](#how-a-step-ended). A control lower than 23 units or narrower than 24, such as a link or a tight row, gets no sign, because the sign could cover the end of its text |
| Key caps, under the badge | A key or chord the step presses, such as `Ctrl+S` or `Enter` |
| The tray icon | DeskHawk's engine host is running. It stays until the host ends, and it shows the state. If another program takes it away, it comes back within about 20 seconds. Its menu has "Stop" |

All words about a step are in the badge. At the control there are none, apart from the name on its way, because they would cover what is around it.

How long each part stays:

| Part | Time |
|---|---|
| Pointer or pen | 0.4 seconds after it arrives or clicks, or 0.15 seconds after the step ends if that is sooner, but never before the ring or the arrows are over |
| Line of a drag | 0.25 seconds after the pointer has arrived |
| Outline, and the sign if there is one | About 0.8 seconds after the step ends; about 1.5 seconds when it was refused or failed |
| Key caps | About 0.8 seconds |
| Badge | About 10 seconds after the last step. It says `Ready` after 2.5 seconds |

Then each part fades within about 0.2 seconds, the line of a drag within 0.35. The next step can take its place sooner, and what is still there 2.5 seconds after the last step goes then. When the refusal of another agent puts the last line off (see [below](#the-words)), the times count from that line, so the badge, and what is left of the pointer and the outline, stay longer. When you take over, or stop the agent, while the pointer is on screen, it goes back to the eye.

A click in the middle of a control covers the control's own name for that moment. The outline can cover letters until it goes, mainly in two places. In a row lower than about 23 units, and in the row above it, it can cover parts of letters that reach down, such as g and p. At both ends of a link inside a line of text it can cover the edges of the letters next to the line, and a bracket, comma or full stop that touches the link can be hidden whole.

### The state in the eye

| Lens | State |
|---|---|
| A dark opening, no light | Idle: `DeskHawk Ready`, and the line that says how the last step ended |
| Amber with a round pupil | A step acts |
| Amber with three dots | A step waits |
| Pale with two upright slots | Paused, because you use the mouse or keyboard |
| Closed | Stopped |
| Red with a cross | A step failed |
| Red with a slash | A step was refused |

The eye, the words and the width of the line change together, within a few frames. The tray icon shows the same states as a small flat drawing.

The stop key is at the right end of the line, after a small square that stands for "stop". For the first 8 seconds after the badge appears, and while paused, the word `Stop` is there in place of the square. While nothing runs, and after a stop, no key is there.

### How a step ended

<picture>
  <source media="(max-width: 600px)" srcset="assets/outcomes-phone-light.png" width="1008" height="1022">
  <img alt="One button with the five outlines a step can end with. Closed amber and a tick, confirmed: it ran, and the screen changed. White dashes and two bars, no_change: it ran, and nothing changed. Closed white and a ring, unverified: it ran, and the result could not be confirmed. Red corners and a slash, refused: it was held back, for example by a stop. Red with a gap and a cross, failed: it could not run, or only in part." src="assets/outcomes-light.png" width="2024" height="537">
</picture>

| Outline | Sign on its corner, if there is one | The badge says |
|---|---|---|
| Amber, open at the upper right | None yet | What the step does |
| Amber, closed | A tick | `Confirmed` |
| White dashes | Two bars | `No change` |
| White, closed | A ring | `Not verified` |
| Red, only the four corners | A slash | `Refused`, or `Paused`, and why |
| Red, with a break at the top | A cross | `Failed`, and why |

A control that is lower than 23 units or narrower than 24 gets no sign (a unit is one pixel at a display scale of 100%). There the form of the outline and the words in the badge say how the step ended.

No state and no result is told by colour alone. In a high-contrast theme of Windows all of it is drawn flat in the colours of that theme. With animation effects off nothing glides or fades, the times stay the same, and the name beside the pointer shows only when it is new.

### The words

The badge shows who is acting as `by NAME`. The word "by" is DeskHawk's own, so that a name that reads like the app limit or the stop hint is still seen to be a name. NAME is what the agent gave with `--client` or `DESKHAWK_CLIENT`. Without one the badge says `by agent`, and for the voice pilot `by pilot`. The name is what the caller says it is; nothing checks it.

The line of the badge has every word there is about a step. While a step runs it says what the step does: `Clicking "Save"`, `Typing in "File name"`, `Pasting text in "Notes"`, `Moving "Calculator" to 100,200`, `Choosing "File" > "Save As..." in "notes.txt - Notepad"`, `Waiting 2 s`. Of a menu path the last name, which is the one that is pressed, has the most room. A path of more than two names shows only the first and the last: `Choosing "View" > … > "Bottom" in "Visual Studio Code"`. Where a text is not read, it says so: `Typing in "Password", not read, not shown`, and at the end `Confirmed: typed in "Password", not read, not shown`. The app limit is left out of these lines, so that the words have room.

About 0.15 seconds after the last step has ended, the badge says how: `Confirmed: clicked "Save"`, `No change: pressed Ctrl+A`, `Not verified: typed in "File name"` or, with a value that was read back, `Confirmed: "File name" is "notes.md"`. A `type` or `set` that is not confirmed gives a value too, as what was read and no more: `Not verified: "File name" reads "notes.md"`. A `paste` gives a value only when it is confirmed without any warning. Otherwise the field can hold what you had copied before, so the badge says only where the text was to go: `Not verified: pasted text in "Notes"`. Nobody acts then, so the state is idle again and `DeskHawk` stands in place of the agent's name. When a step follows within that time, or another one still runs, the end is not said. When another agent's refusal is already on the badge as the step ends, the end is said after it, and then stays for its own 2.5 seconds. An `open` that finds no file or address and then opens the program with that name is one step: that the first try found nothing is not said. When several programs have the name, none opens, and the badge says `Refused: more than one program has this name`.

When a step is refused or fails, the badge says why at once, in a few words: `Paused: you are using the PC`, `Refused: outside the app limit`, `Failed: "Save" is not there`, `Refused: its title bar would be off the screens`, `Refused: it would close the window` or `Failed: the menu item is not there`. The reasons are DeskHawk's own sentences. The full text of an error can quote the screen, so only the agent gets it. When a control is gone before the step begins, DeskHawk does not know its name any more, and the badge says `Failed: the control is not there`. After a stop it says only `Stopped: to continue, run deskhawk resume`. That command asks you in a box; an agent is told not to run it. No name stands beside that line, because the last agent need not be who stopped DeskHawk. An engine host that starts while a stop is on record shows the line once, for about 10 seconds.

A step shows once it is about to act. While it still waits for you to stop using the mouse or keyboard, or for the step of another agent, nothing says that it is pending.

When two agents act at the same time, the step that began last is on screen. When it ends, the badge goes back to the one that still runs; it says that nothing goes on only when no step runs. A refusal or a failure of one agent stays in the badge for about 2.5 seconds, also when a step of the other runs, begins or ends in that time; the pointer and the outline then already show the new step. The next step of a caller with the same name, or a newer refusal, replaces it at once. The name counts, not the connection, because every `deskhawk` command is a connection of its own. So all callers that give no name count as one.

With two agents at once some things pass too quickly to be seen. When the step of one agent ends while a step of the other runs, that other step is drawn again at once, so the sign for the end may not show, and the badge does not say the value that was read back.

The ring of a click shows when the click goes out. A click that is refused before that has no ring; the outline and the badge say how it ended. A click also has no ring while the step of another agent is on screen, or while the pointer is still where such a step had it because a refusal is on the badge. The line of a drag shows when the step begins, which is before the input goes out. If the drag is refused after that, the outline and the badge say so.

"Stop" in the tray menu does what the stop key does: it stops the engine, and no step sends input after it. Only your Yes in the box of `deskhawk resume` lifts it through DeskHawk. Nothing in presence can resume, widen the app limit or answer a question for you.

Text in quotes in the badge comes from the program on screen or from the agent. It is cut and put on one line, and characters that hide or reorder text are taken out. Signs that look like the quotes around a name become `'`, and so does a row of them. Angle quotes and corner brackets stay as they are: they cannot close such a quote. One colon at the end of a control's name is left out. Words outside quotes are DeskHawk's own, apart from the name of who is acting, an app name in the note that is only plain letters, digits, dots, hyphens and underscores, and the plain name or web host of an `open`. Any other app name in the note stands in quotes, because an agent may name an app for a tighter limit and could choose one that reads like words of DeskHawk.

## What presence never shows

- **The text of a `type`, `set` or `paste` step as it was sent.** While the step runs you see only that something is typed. A value is shown when the step has ended (`Confirmed: "File name" is "notes.md"`), and only when DeskHawk has read it back from that same field. Of a value longer than 24 characters it is the end. DeskHawk reads at most 4,096 characters of a value; when the text of a field reaches that, no value shows, because the end is not known.
- **What is on the clipboard.** Not that it was put back, and not what `deskhawk clipboard` reads. An app that is late can paste what you had copied in place of the agent's text. After such a paste the badge shows no value of the field. Later steps on that field show no value either, until a `set` on it is confirmed without any warning; when the paste named no field, this holds for every field of that window for as long as the window is there. While such a field is remembered, a step for its whole window, such as `menu` or `focus`, says `a window` in place of the title, because an app can name its window after its text. DeskHawk remembers 32 such fields. When there are more, it first forgets one whose window the engine reported as closed, which it also does for a window that is only hidden. When there is no such field, the badge shows no value and no title of a step for a whole window until the engine host starts again. A step that waits for a window still shows the part of the title that the agent gave, also while such a field is remembered; the agent can have read it in the title. This does not cover an agent that presses `ctrl+v` itself: a later step on that field can show its text. Nor does it cover an app that puts the text into the name of a control: a step on that control shows its name. `deskhawk clipboard` asks you in a box of its own; the badge does not say that the box is open. A step that an agent tries meanwhile is refused with `a question waits for your answer`.
- **What an agent reads.** `see`, `find`, `windows`, `displays`, `apps` and `look` are not steps, and nothing shows while an agent uses them.
- **Anything of a password field.** Its value is never read, so there is nothing to show, and keys pressed in it show no caps.
- **Single character keys.** A letter, digit, sign or space, alone or with Shift, shows as `Pressing a key`, because it can be part of a text. So does one with Ctrl and Alt together, which types characters on many keyboards.
- **Full paths and addresses.** An `open` shows the name of the program, the name of the file, or the host of a web address with its port if one is given, and nothing else of it. For a link that is not a web address it shows the kind of link, such as `Opening a "mailto" link`. Of a host name longer than 40 characters it shows the end, because the end is the site it belongs to, with `…` in front. When fewer than three parts of the host would be whole then, such as `co.uk`, it shows the end of the part before them too. A port that is a number above 65535 is left out. When the address holds an `@`, its port is not a number, or its host is not plain letters, digits, dots and hyphens, it says only `Opening a web page`. A target that `open` refuses, such as `localhost:8080/x` or an unknown kind of link, never begins; the badge says only that it was refused. It says only `Opening a file` when the target
  - begins with a single word before a slash, such as `localhost/...`, `intranet/...` or `docs/...`, or with an address in brackets such as `[::1]/...`: without `http://` DeskHawk opens these as files. A first part with a dot in it counts as a web host before a slash, and as a folder before a backslash (`my.folder\report.txt`); of the folder the name of the file shows if it has an ending;
  - looks like a program with arguments, such as `tool.exe --password ...` or `script.py draft`. A program and a word without an ending or a dash, such as `notepad draft`, cannot be told from a name with a space in it and is shown;
  - has one of `? # = & @ % : ;` in its name, or, when there is no folder before the name, any other unusual sign.

The names of a menu path are shown (of a long path the first and the last), also when an item is the name or the path of a file that was open before. The title of a window is shown too.

What a wait waits for is shown as the agent gave it, such as `Waiting for "Saved"`, also when it is a text that the agent has typed before.

One limit remains. Some programs draw a field as dots but do not tell Windows that it is a password field. DeskHawk reads the value of such a field like any other, so the badge can show it. The agent gets that value too. As a second lock, DeskHawk shows no value for a field whose name says that it holds a secret. The names are English, with the common words for a password in German, Spanish, French, Portuguese and Dutch. Case, accents, digits at the end of a word, full-width letters and unseen characters make no difference. A value is left out when the name holds one of these:

  - anywhere, also written apart or inside a longer word: password, passwd, passcode, passphrase, passkey, secret, token, credential, one-time, card number, credit card, license key, social security, security answer, security question; security, verification, confirmation, authentication, authenticator, auth, access, login, recovery, backup or SMS code; API, access, private, encryption, recovery, signing, SSH or master key; seed or recovery phrase;
  - anywhere in the same way, in other languages: Passwort, Kennwort and geheim (German; geheim also Dutch), contraseña and clave (Spanish), mot de passe (French), senha, palavra-passe and palavras-passe (Portuguese), wachtwoord (Dutch);
  - as a word, at the start or end of a word, at the end of a run of capitals (`userPINcode`), or letter by letter (`txtpin`, `pincode`, `P.I.N.`): PIN, OTP, PWD, CVV, CVC, CVN, CSC, SSN, 2FA, MFA. Ordinary words such as `Pink`, `Spin` or `Pinterest` do not count;
  - pass, as a word or at the end of one (`user_pass`), but not `Compass` or `Bypass`;
  - letters of two scripts in one word, or letters in a special style, because such a name can only look like another one.

This leaves out some harmless values too, for example of a field named `Palabras clave` (Spanish for keywords) or `Enclave`. And the list cannot be complete. Not recognised are a whole word in the look-alike letters of another script, digits in the place of letters (`P1N`, `Passw0rd`), other words of those five languages, names in any other language, any other name such as `PUK`, and a field with no name at all.

## Settings

The engine host reads the settings once, when it starts. The first `deskhawk` command starts the host, so set the variables where that command runs. To change them later, end the host with `deskhawk serve --shutdown` and run any command again.

| Variable | Flag of `deskhawk serve` | Values |
|---|---|---|
| `DESKHAWK_PRESENCE` | `--presence` | `on` (default), `off`, `record` |
| `DESKHAWK_PACE` | `--pace` | `fast` (default), `follow`, `slow` |

The flag wins over the variable. An unknown value is an error for the flag; for the variable it is ignored, with a warning on the host's standard error.

**`record` is for making demo videos.** In the default mode DeskHawk asks Windows to leave the badge, the pointer, the outline and the key caps out of screen capture. Then a screen recording, a picture from `look` and the colours from `see --colors` do not contain them. Where Windows refuses that, `deskhawk status` says `visible to screen capture`. The tray icon and its open menu belong to the taskbar, so they can be in a recording and in a picture from `look screen` in every mode. With `record` the windows are not left out. A recording then shows them. So can a picture from `look` without an app limit, and colours read while the outline or the pointer is over a control can be DeskHawk's own. A picture of one window alone does not contain them; it is used under an app limit and for windows with no controls.

**Pace.** With `fast` no step waits for the pointer, which catches up. Finding out what to show still takes a moment: about 1 ms for a step on a control of a small test window (95 of 100 under 2.5 ms, measured on one PC), and about 40 ms at most when the app is slow to answer; the outline is then left out. With `follow` a step that has a place on screen also waits until the pointer is there, for at most 250 ms. With `slow` the pointer is slower and such a step waits for at most 1,200 ms. A step without a place, such as an `open`, a `key`, a `hold` or a wait, does not wait. Nor does a `paste`, a `menu` or a step for a whole window. A step that sends real input and waits for the pointer keeps its turn meanwhile; `invoke`, `set`, `toggle`, `select` and `expand` take no turn. So a step of another call that needs a turn waits for its turn up to that much longer before it is refused ([one step at a time](safety.md#keys-and-buttons-that-are-held-down)). A click on Windows can be held up twice, when the app first reported its control at a wrong place. The steps that place a window and `menu` have a fixed time, 10 and 5 seconds, which includes this hold and the wait for you; so with `slow` more of them are given up in time, and then nothing is asked of the program or pressed.

The screen can change in that time. So the step looks for its control, its place, what covers it, whether it is a password field, a stop, your own input and the app limit after the wait, not before it. It can still be refused then, act where the control has moved to, or have its text hidden. Up to 0.2.1 that goes for the log too; after 0.2.1 (not released yet) the log never holds a typed text ([privacy](privacy.md#what-it-keeps-on-your-pc)).

A step at a point that is on no screen is refused before anything shows. A control that lies wholly outside the rectangle around all screens gets no pointer and no outline. That rectangle can have corners where no screen is, when the screens differ in size; a control there gets them, and you do not see them. When a step acts on a control or at a point whose place is not known, the pointer goes away rather than stay at the control before. It also goes when a step of another agent has no place.

A voice pilot of version 0.1.6 with a newer engine host shows two pointers, the pilot's own and that of the host. Update both programs together.

When the engine host was started again with presence on during a session of the [voice pilot](pilot.md), the pilot's own pointer and that of the host can be on screen together for the one call that makes the new connection.

## A courtesy, not a lock

Presence tells you what goes on. It does not hold anything back. A program with a shell can start an engine host with presence off, or end the one that runs. Where to look:

- `deskhawk status` has a line such as `presence: on (overlay, tray icon)` or `presence: off (DESKHAWK_PRESENCE)`. With `--json` the field is `presence`: `on`, `record`, `off` or `unavailable`. While something is shown, `presence_in_capture` says whether a picture of the screen can contain DeskHawk's windows. It is asked for at every `status`, so it is as things are then; only if the drawing does not answer within 0.2 seconds is it the last known answer.
- When the drawing has stopped working, because something in it failed, because it was busy with one thing for 5 seconds, or because more than about 1,000 things waited for it, that line says `presence: on, but the drawing has stopped: restart the engine host to get it back (the stop key still works)`, and `--json` has `"presence_alive": false`; the field is there only then. Steps still run, none waits for the pointer any more, and the tray icon with its "Stop" may be gone. `deskhawk serve --shutdown` ends the host, and the next command starts a new one.
- The [audit log](safety.md) gets a line at every start of an engine host, with `"presence"` in it, and one line with `"host":"presence_stopped"` when a host first finds that its drawing has stopped working.

The stop key, the pause while you work and the app limit do not depend on presence. They work the same with it off.

## How the recording was made

The recording in the README was made on Windows 11 on 2026-12-23. It is not sped up and has one cut, between the two scenes. It starts right after the first click: the 1.33 seconds before are trimmed off. A script ran the commands with short pauses between them, one `act` for each key. Each click waited a moment for the pointer. No AI model chose the steps. `by claude` on the screen is only the name that the script gave as its caller. The outline, the pointer and the badge are DeskHawk's own and were let into the recording with `DESKHAWK_PRESENCE=record`.
