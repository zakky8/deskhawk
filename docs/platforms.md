---
title: "Platforms: Windows, macOS and Linux support"
description: Which systems DeskHawk runs on, how each backend was checked, and what does not work yet on macOS and Linux.
last_modified_at: 2026-12-25
---

# DeskHawk on Windows, macOS and Linux

DeskHawk is built and tested on Windows 11. macOS has run in CI only, Linux in CI and on virtual displays. No person has reported using either on their own desktop.

| System | Backend | How it was checked |
|---|---|---|
| Windows 11 (x64) | `crates/win` | Built and tested on one PC |
| macOS | `crates/mac` | Built and unit-tested in CI on a macOS runner; release programs built for `aarch64-apple-darwin` and `x86_64-apple-darwin`. The backend has run against the system Calculator on a hosted macOS runner in CI, and not yet on a person's own Mac |
| Linux | `crates/linux` | Built and unit-tested in CI on an Ubuntu runner; release programs built for `x86_64-unknown-linux-gnu`. The backend has run against a GTK calculator on a virtual X11 desktop in CI, and not yet on a person's own Linux desktop |

The `deskhawk` program holds the engine for the system it is built for. The cargo feature `engine`, on by default, builds the Windows, macOS or Linux backend into it; `--no-default-features` gives a program with the fake desktop only. It is built for all three systems. On macOS and Linux, CI runs the engine host over its Unix domain socket with the fake desktop, and separate CI jobs drive one calculator app through the real backends on hosted machines (see the table above). What else has run on Linux, on virtual displays, is in [status.md](status.md#monitors-windows-and-menus). No person has reported using the macOS or Linux backend on their own desktop. Each of those backends also has its own test driver: `cargo run --example mac_probe` in `crates/mac`, and `cargo run --example linux_probe` in `crates/linux`.

On every system the engine host refuses to run with raised rights: as administrator on Windows (an elevated User Account Control token), as root on macOS and Linux. It exits with code 3. On Windows only a token elevated through User Account Control is refused; with User Account Control turned off there is no such token and the host runs. This refusal has not been tried with a real elevated process.

To build it, you need Rust 1.95 or newer on every system.

This page describes version 0.2.2. What came with it is marked "since 0.2.2" or "new in 0.2.2". The [changelog](https://github.com/zakky8/deskhawk/blob/main/CHANGELOG.md) lists what older versions lack. Windows 10 has not been tested.

## Windows

**Implemented:** reading, acting, waiting, `look` and engine control, as described in [commands.md](commands.md). Controls are read through UI Automation; WinEvents mark windows dirty for the timeline. Real input, `open`, the stop key and the pause on the person's input come from `crates/input`. After a `hover`, a tooltip or menu that is a window of its own is read too. Windows whose accessibility tree is empty are read from their live picture as picture items (`pN`), with text read by the recogniser built into Windows. `see --colors` and `look` read colours from the screen.

**Checked:** automatic tests cover the engine, the command line, the host and its named pipe, and picture items. A small set of tests that send real mouse and keyboard input to a test window was also run, on one PC. On 2026-12-18 a CI job ([desktop-windows.yml](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-windows.yml)) on a GitHub-hosted Windows Server 2025 runner typed into Notepad and read the text back, then set `deskhawk limit Notepad` with Character Map open: the other windows were counted and not named, reading Character Map and a click at a point in it were refused, the question box of `deskhawk limit --off` opened, a key press was refused while it was open, No kept the limit and Yes removed it. With a dark window of another app kept on top of Notepad, `look window Notepad` under the limit showed Notepad alone (97% white; 64% the covering window's colour with no limit). On 2026-12-20 a second job in the same workflow did three whole tasks: it typed into Notepad, pressed Ctrl+S, set the file name in the Save As dialog and pressed Save, and the file on disk held the text; it set a field on a web page in Edge to `6` and pressed the page's button, and the page's own script showed `Total: 42`; it pressed `Ctrl+Alt+Shift+X` from outside DeskHawk, `status` showed `stopped (stop key)`, a step was refused, No in the resume box kept the stop and Yes lifted it. On 2026-12-24 both jobs passed with the code of 0.2.1 and its new question box ([run](https://github.com/zakky8/deskhawk/actions/runs/51548030094), [what they tried](status.md#the-question-box)). The pause on the person's input cannot be shown by a script on Windows, because the guard ignores input that programs send. The runner's account has no elevated User Account Control token, so the refusal to run elevated could not be shown there. The loops behind `hover`, `drag`, `hold` and `click --with` that all systems share have automatic tests with a pretend mouse and keyboard. The Windows engine's own part of these steps, such as the refusal of a click at a point on a window's own close button, is covered mainly by tests that use the real mouse and keyboard. On 2026-12-23 these were run on Windows 11 (build 26300), on a desktop nobody was using, on the repository's test windows: 11 engine tests and 13 input-level tests, all passed. Among them were a click with a modifier, the refusal on the window's own close button, a hover over two buttons, a drag in a list and by the title bar, a drag that ends early and lets go where it began, and a hold of a key and of a chord. Two input-level tests were left out: one needs a person to move the mouse, one starts a program through the shell. The hover test also accepts that nothing changed, so reading a tooltip that is a window of its own is not asserted with real input. Numbers: [benchmarks.md](benchmarks.md).

**Windows only:** the badge, pointer, outline and tray icon that show the person what an agent does ([presence](presence.md)). They have automatic tests with a stand-in for the screen, and were seen on the real screen in trial recordings. Known limits are in [status.md](status.md#presence). On macOS and Linux the engine host runs without them and `deskhawk status` says so.

**Monitors, windows and menus:** `displays`, `look screen N`, `move`, `resize`, `maximize`, `minimize`, `restore` and `menu`. On 2026-12-23 they ran on a real Windows 11 desktop, on the project's own test window, in an earlier copy of this code ([what ran](status.md#monitors-windows-and-menus)). On 2026-12-24 their tests in `crates/win/tests/real_steps.rs` passed again on the code of version 0.2.0. No other program has been tried, and no menu but a classic menu bar. What to know:

- A window is not resized, maximised or minimised when its app does not let a person do that either (no border to drag, no such box in the title bar). A window of a more privileged program is refused with `no_access`, and the window steps refuse a handle that `windows` does not list, such as the taskbar.
- A program that hangs would move its window only when it wakes up. So the window is asked first whether it answers, and when it does not within a quarter of a second, nothing is asked of it. One that is busy and only takes what is sent to it directly passes as one that answers: the reply is `no_change` after 2 seconds then, or `unverified` for a `resize` to less width or height than the window has, and the program can still move its window later.
- A window that its program has hidden, as many do that live in the tray, is not there for `restore`.
- A window that fills the screen without being maximised, such as a video or a game, cannot be told from a normal one.
- An opened menu is looked for below its item, elsewhere in the window, and in a new window of the same program. When two came up at once the step is refused. It is known for classic menu bars only; where other kinds of app put their menus is the first thing to confirm.
- The menu of the title bar (Move, Size, Close) is not reached. Programs with a ribbon, or with a menu bar made of buttons, have no menu bar for `menu`.

**Windows only:** `wait element` and `wait text` on the focused window also look at the windows that own it. On macOS and Linux they look at the focused window alone.

**`paste`, `clipboard` and `apps`** have automatic tests with a pretend clipboard. `paste` has run once over the real clipboard, with and without naming the field, on the project's test window and in an earlier copy of this code (2026-12-23). The clipboard has never been read for real by `deskhawk clipboard`, and no program has been opened from the list. The last look of the Windows engine before a `paste` or an `open` (the app limit, the person, a stop) has tests with stand-ins. `paste` presses `ctrl+v`. It moves the system's own text formats, HTML, RTF and what Chromium browsers put beside a text, and refuses to paste over anything else. A program that copies through OLE adds formats of its own, so text from such a program is expected to be refused as well; which programs that concerns has not been tried. In two earlier runs of the test a paste was refused because the clipboard held something that is not moved. `paste` into a picture item is `unsupported`, because a picture does not tell a password field from another one. `apps` lists the entries of the Start menu that start a program of this PC. It was run on one PC (2026-12-23). The first list after some hours can take several times as long as the next one, so `deskhawk apps` gives a list ten seconds, and asks once more when that was too short.

**The engine host works from the system folder** on Windows, not from the folder of the command that started it. So `open` needs the full path of a file or folder, and a program that `open` starts by a bare name begins in the system folder.

**Not implemented or not possible:**

- A program with normal rights cannot read or drive the User Account Control prompt, the lock screen and sign-in screen, or windows of programs running as administrator. These are reported as `no_access`. See [safety.md](safety.md).
- Right after a step opens a slow dialog, the next read of that app can answer `timeout`, because the app has not answered the read before it yet. Try again a moment later: it can work once the app has answered that read. This was seen once, on 2026-12-24, with the Save As dialog of Notepad on a hosted machine, where the next read worked. Version 0.1.6 has the same rule.
- Without a text recogniser on the PC, picture items have no names.
- The named pipe's refusal of other accounts and remote clients is set when the pipe is created; it was not tested from a second account or a second PC.

**Permissions:** none beyond a normal user account. DeskHawk never asks for more rights.

**Build:**

```
cargo build --release -p deskhawk
cargo test --workspace -- --test-threads=1
```

The tests that send real input are marked `#[ignore]`. Run them with `-- --ignored --test-threads=1`, on a desktop you are not using for anything else at that moment.

The ignored tests in `crates/win/tests/desktop.rs` move a window of Notepad and need a part of its title in `DESKHAWK_TEST_WINDOW`. They fail without it, and `--no-fail-fast` before the first `--` runs the others all the same.

## macOS

**Implemented:** the `Desktop` over the accessibility API (`AXUIElement`), Quartz window lists and events, real input through Quartz events, the guard and the stop key, `open`, and `look` through ScreenCaptureKit. Under an app limit, `look` captures the one allowed window alone through a ScreenCaptureKit filter for that window. The Windows backend's scene, timeline and find modules are reused unchanged.

**Checked:** on 2026-12-18 a CI job ([desktop-macos.yml](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-macos.yml)) ran the backend against the system Calculator on a GitHub-hosted macOS runner. `status`, `windows`, `see`, four `invoke` steps (7 × 6 = gave `42`), one real key press and `look window` worked. With TextEdit open and `deskhawk limit Calculator` set, TextEdit was counted and not named, reading it was refused, the question box of `deskhawk limit --off` opened, a key press was refused while it was open, No kept the limit and Yes removed it. On 2026-12-20 the same job, on a `macos-26-arm64` runner image, went further. A click at a button's centre with the real pointer was `confirmed`. While another program (System Events) posted key presses for eight seconds, `act key 1` was refused with `paused` after its three-second wait, and five seconds after they ended a key press ran. `Ctrl+Option+Shift+X`, pressed through System Events, stopped the engine; a step was refused, No in the resume box kept the stop and Yes lifted it. With a white TextEdit window placed over Calculator, `look window Calculator` came back 84% white with no limit and 59% black, 37% dark grey and 1% white under `deskhawk limit Calculator`, and `look` of one of its buttons worked. On 2026-12-24 the job passed with the code of 0.2.1 and its new question box, which asks for a Yes twice ([run](https://github.com/zakky8/deskhawk/actions/runs/51548029945)). Not checked: a person's own Mac, the permission steps (the runner already had the permissions), scrolling, `hover`, `drag`, `hold` and `click --with` (automatic tests with a pretend desktop only), `open`, a second display and a Retina display.

**Monitors, windows and menus:** `displays`, `look screen N`, `move`, `resize`, `maximize`, `minimize`, `restore` and `menu` are written from Apple's documentation. They type-check and pass clippy for `aarch64-apple-darwin`, and everything above the system calls is tested with a pretend desktop. Nothing of it has been run on a Mac. What to know:

- Both kinds of step need Accessibility and Input Monitoring. Without Input Monitoring the engine cannot see that a person is at the keyboard, so it refuses them with `no_access`, as it does real input.
- macOS knows no maximised window. `maximize` gives the window the whole monitor it is on, apart from the menu bar and the Dock. It is not the full screen of the green button; a window in full screen has not been tried. When no app tells how high the menu bar is, the step is refused.
- `restore` brings a minimised window back. macOS does not tell where a maximised one was before. So it gets its old place only when this engine maximised it and has not seen it anywhere else since. A look at another Space, or hiding the app for a while, does not matter. Otherwise the step is refused; use `move` and `resize`, which work on such a window. When the monitor it was on is gone, the window is put on the one it fills, and the reply says that this is not its old place. One that gets only a part of its old place back is `unverified`.
- The app itself moves its window. When it does not answer the request in time, the reply is `unverified` and says that the app may still do it.
- What the system lists as a window and what the app calls one are matched by the app, the place and the title. When that leaves a doubt, most often with two of the same title at the same place, the window steps and `menu` are refused for both. Move one of them by hand first.
- `menu` uses the menu bar of the window's app, without the Apple menu. Each menu is really opened, because an app checks only then which items can be used. Before each item is opened or pressed the window has to be in front still, because the menu bar is that of the app in front. So `menu` is refused while a dialog, a floating panel or an alert of the app has the keyboard. When the app does not say which window has it, it is asked again while the step has time, and then the step ends with `timeout`. A sheet of the window itself is no obstacle. An item such as "Hide Notes" hides the app's windows and is not refused; "Hide Others" is, told by its id or its shortcut.
- A check mark that the app changes only when its menu opens is not seen. The reply is `unverified` then for an item that had a mark before, and `no_change` for one that had none.

**Not implemented:** `colors` (so `see --colors` has no colours) and marked pictures; both return `unsupported`. Picture items are not built. Other known gaps, from `crates/mac/TESTING.md`:

- The menu bar is not part of any window's tree, so `see` and `find` do not show it. Only `menu` reads it.
- A sheet read through its own id gives a frame only; read the window it belongs to.
- Chromium and Electron apps may read as nearly empty until they are asked for their full tree. Since 0.2.2 you can let DeskHawk ask Electron apps for it, with the switch that Electron documents ([below](#apps-that-show-few-controls)); this is off by default. Other apps built on Chromium, browsers among them, are read as before.
- Typing into an element inside a popover may be refused: as not in front when the popover hangs outside its window, and also when the app names the popover as the window with the keyboard.
- `type --into` is refused while the app says that a panel, a dialog or an alert of its own has the keyboard. When the app does not answer or names no window, the window list decides. It holds no floating panel and no alert, so the text can go there.
- `key`, `hold`, `type` and `paste` without a ref go to a floating panel or an alert of the app in front that has the keyboard.
- A tooltip that is a window of its own may be missed after a `hover`.
- A click or drag at a point on the close button of a window that could not be read is not refused.
- Under an app limit, a step at `X,Y` is checked against the list of windows. That list leaves out the floating panels and open menus of other programs, so a click there can land in one.

**Coordinates** are screen points with the origin at the top left of the main display. On a Retina display one point is two pixels, so a PNG from `look` can be larger than its rectangle.

**`paste`, `clipboard` and `apps`** are compiled for macOS and tested against a pretend pasteboard; none of them has run on a Mac.

- `paste` presses `cmd+v`. It moves plain text, RTF, HTML, web archives and what Chromium browsers put beside a text, and refuses to paste over anything else.
- macOS lets no program lock the pasteboard. What another program copies in the instant between the last look at it and the write can be lost.
- What a `paste` puts back stays on this Mac: it is not offered to your other devices.
- From macOS 15.4 on the system may ask the person before a program reads the pasteboard. How `paste` and `clipboard` go together with that has not been tried.
- `apps` lists the app bundles in `/Applications`, `/System/Applications`, their `Utilities` folders and `~/Applications`, and one folder deeper. The app limit knows an app by the name that the app gives itself. That the window list uses the same name for every app is assumed and not checked.

**Permissions**, granted by hand in System Settings > Privacy & Security. The backend never asks for a permission and never opens System Settings. Which program macOS lists there has not been checked on a Mac: probably the terminal app, and perhaps `deskhawk` itself. On macOS 27 the entry Accessibility may have [another name](install.md#mac-permission).

| Permission | Needed for |
|---|---|
| Accessibility | Reading windows and controls; posting input events |
| Screen Recording | `look`; possibly window titles |
| Input Monitoring | The guard and the stop key (a listen-only event tap) |

Which permission covers which call is itself one of the things to confirm on a Mac. `look` needs macOS 14 or later.

Since 0.2.2, `deskhawk status` and the errors name the entry for your version of macOS: Accessibility up to macOS 26, and Device Control and Data Access on 27.0 to 27.2. From 27.3 on they name Accessibility, warn you never to click Bypass System Protections, point to [the steps for 27.3](install.md#mac-permission), and say that the entry may be System & App Protection Override, which is untested. When they cannot tell the version, they say all of this. The automated tests of these messages also run on a hosted Mac in CI. Nobody has reported seeing one on a Mac where the permission is off.

### Apps that show few controls

An app built with Electron builds its full list of controls only when an assistive tool is there. For such tools Electron documents a switch on the app, the attribute `AXManualAccessibility` ([Electron](https://www.electronjs.org/docs/latest/tutorial/accessibility)). Since 0.2.2 DeskHawk can use it. That is opt-in, because it changes something in another app: set `DESKHAWK_MAC_FULL_TREE=on` before the engine host starts. Without the variable, with `off` and with any other value, DeskHawk does not set the switch in any app. A program that can run commands as you can also start the host with the variable set. The line `full tree of Electron apps:` in `deskhawk status` says whether it is on. Its automated tests use a pretend desktop, also on a hosted Mac in CI; it has not been tried with a real Electron app.

With `on`:

- When `see`, `find`, or `wait` for a text or a control reads a window, DeskHawk asks the app of that window, and no other, whether it has the switch and whether it is off. Only then does it turn it on, once for each running app. A step does the same when DeskHawk looks at its window first because [`confirm`](safety.md#the-question-before-a-risky-press) is on; when it has to search all windows for a control it does not know, it sets nothing in any of them. `find` over all windows reads all of them, so it asks every app that has one; an app limit keeps it to the apps inside the limit. After a stop no app is switched.
- An app without the switch, or one that says the switch is on already, is left as it is. By its current source Electron does not say so when another tool turned it on. Then DeskHawk turns it on again, and off at the end, also for that other tool; if you use one, leave this off. While VoiceOver runs, Electron ignores these requests.
- The first look at an app that was just switched waits until its controls are there. The code allows 2.2 to 4 seconds for that, plus the time of a last read; nobody has measured it on a Mac. `find` over all windows switches all apps first and then waits once; under an app limit it waits for one app after the other, and `wait` can take that much longer than its `--timeout`. When the app does not answer in that time, `find` in that one window says so if it has no hit, and a wait for a control to be gone is not met. Current versions of Electron themselves wait two seconds before they turn the full list on ([its source](https://github.com/electron/electron/blob/main/shell/browser/mac/electron_application.mm)).
- When the engine host ends by itself or by `deskhawk serve --shutdown`, it turns the switch off again in the apps where it turned it on and that still run. When the app does not answer just then, or the host is ended by force, the switch stays on until the app quits. The same can happen the other way round: when another host reads the same app, the one that ends first can turn the switch off under the other, which does not turn it on again until it is restarted.
- The full list costs the app some work. Electron says of the same setting in its own interface that it can slow an app down considerably ([Electron](https://www.electronjs.org/docs/latest/api/app)).

Versions of Electron from before May 2023 may say that the switch cannot be set; DeskHawk leaves such an app as it is ([the change in Electron](https://github.com/electron/electron/pull/38142)).

## Linux

**Implemented:** the `Desktop` over AT-SPI through D-Bus; on X11, real input, the guard, the stop key and `look`; `open` through `xdg-open` with the target as one argument. The Windows backend's scene, timeline and find modules are reused unchanged. No C libraries, `pkg-config` or C compiler are needed to build.

**Checked:** on 2026-12-18 a CI job ([desktop-linux.yml](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-linux.yml)) ran the backend against a GTK calculator (galculator) on a virtual X11 desktop: Xvfb with the openbox window manager on Ubuntu 22.04. `status`, `windows`, `see`, four `invoke` steps (7 × 6 = gave `42`), one real key press and `look window` worked. With a second app (Mousepad) open and `deskhawk limit galculator` set, the second app was counted and not named, reading it, a click at a point in it and a key press while it had the focus were refused, the question box of `deskhawk limit --off` (zenity) opened, a key press was refused while it was open, No kept the limit and Yes removed it. A second job ran galculator in a headless Wayland session (weston, GTK's Wayland backend): `status` listed `see find act wait timeline events`, the buttons were read, four `invoke` steps gave `42`, and a key press and `look` answered `unsupported`. On 2026-12-20 the X11 job went further. A click at a button's centre with the real pointer was `confirmed` and the display went from `17` to `179`. `Ctrl+Alt+Shift+X`, pressed with xdotool, stopped the engine; a step was refused, No in the resume box kept the stop and Yes lifted it. On 2026-12-24 both jobs passed with the code of 0.2.1, the X11 one with the new question box, which asks for a Yes twice ([run](https://github.com/zakky8/deskhawk/actions/runs/51548029742)). Not checked: a person's own desktop, a full desktop environment (GNOME, KDE), `hover`, `drag`, `hold` and `click --with` (automatic tests with a pretend desktop only), and `open`. These jobs had no turn of the wheel either, and not the pause on the person's input, which a script cannot show because the guard ignores input that programs send. Both were seen later, as the next paragraph says.

**Monitors, windows and menus:** `displays`, `look screen N`, `move`, `resize`, `maximize`, `minimize`, `restore` and `menu` work on X11 only. On Wayland they answer `unsupported`: Wayland lets no program place the window of another one, and DeskHawk cannot tell there whether the person is using the mouse or keyboard. Common desktops do have a signal for that: KDE's KWin, Sway and others offer the protocol [`ext-idle-notify-v1`](https://wayland.app/protocols/ext-idle-notify-v1), and GNOME has the D-Bus interface [`org.gnome.Mutter.IdleMonitor`](https://github.com/GNOME/mutter/blob/main/data/dbus-interfaces/org.gnome.Mutter.IdleMonitor.xml) (both read 2026-12-25). DeskHawk does not use them yet. On 2026-12-22 and 2026-12-23 the commands and steps named above were run on X11 in a container with Ubuntu 24.04: Xvfb set up as two monitors, the window managers openbox, xfwm4, metacity and i3, small programs made with GTK 3, GTK 4, Qt 5 and Qt 6, and Mousepad, Geany and LibreOffice Writer. A turn of the wheel at a point and the pause while the person uses the PC were seen there as well. What that showed is on the [status page](status.md#monitors-windows-and-menus), and how to repeat it in `crates/linux/TESTING.md`, section 12. What to know:

- The steps are requests to the window manager (`_NET_MOVERESIZE_WINDOW`, `_NET_WM_STATE`, `WM_CHANGE_STATE`). When the window manager does not list the request that `move`, `resize` or `maximize` needs, or the state by which a minimised window is told, the step answers `unsupported`. When it ignores a request, the answer is `no_change`, or `unverified` for a `resize` to less width or height than the window has. i3 does so for a window that it has tiled, and it does not list the request for `maximize`. xfwm4, metacity and openbox move a window back that would leave the monitors too far for their own rule; the answer is `unverified` then, with the place it really has. The window managers of GNOME and KDE were not tried.
- On an X server that does not tell of the person's input (no XInput 2.1) the window steps and `menu` are refused with `no_access`.
- X11 has one scale for all monitors, read from `Xft.dpi`.
- An X server without RandR 1.5, or one with every monitor switched off, as on a PC that is only seen over the network, names no monitor. Its whole screen counts as monitor 1 then.
- A window in full screen counts as maximised, and `restore` ends that too.
- While a dialog of the same program is in front and keeps the window behind it, `menu` is refused. So it is for a window on another desktop when the window manager does not bring it to the front.
- `menu` needs a way to send keys (XTEST) and answers `unsupported` without one: GTK 3 offers no action that closes a menu, so the engine presses Escape there.
- A program made with GTK 2 or 3, and LibreOffice, runs an item's command before it answers the request to press it, and stands still as soon as a key is pressed in a dialog that the command opens. So the engine chooses the item in its open menu and presses Enter. An item that stands in the menu bar itself is refused in such a program; use `click` on it.
- A program made with GTK 4 offers no action that opens a menu, so `menu` answers `unsupported` for its menu bar. The window steps work there.
- A program made with GTK 3 that never comes to rest can end itself when menus four levels deep are opened in it. The keyboard alone does the same to it while accessibility is on (seen with GTK 3.24.41).
- The menus of a page in a browser are not used, nor those of a program built on one; use `find` and `click`.
- A check mark that the program does not tell of, as in Mousepad's View menu, is not seen, and neither is what it only draws, such as line numbers beside the text. The reply is `no_change` then, with the words "the program tells of no change"; `look` shows the picture.

**X11 and Wayland differ.** On Wayland a client cannot send input to other apps, see the person's input, grab a key or read the screen without a portal, and the portal routes are not built. On Wayland, real input, bringing a window to the front, the guard, the stop key and `look` return `unsupported` and are left out of `status`. One left `click` on a ref, without `--with`, still works there: it runs the control's own select or invoke action. Element positions on Wayland are relative to their window, not to the screen.

**Not implemented:** `colors` and marked pictures. Picture items are not built. Other known gaps, from `crates/linux/TESTING.md`:

- Windows of apps that do not speak AT-SPI are not listed, also on X11.
- A step with the mouse at `X,Y` still knows of such a window: under an app limit it is refused where one is on top. The same goes for the title bar that the window manager draws, because that belongs to the window manager.
- An app has the name that it gives itself, capitals included. `deskhawk limit` takes it in any case, but not a name with one of `/ \ : * ? " < > |` in it.
- Characters the active keyboard layout has no key for cannot be typed.
- An element's AT-SPI id is not read.
- The close button of a window's own title bar is not marked (`closes_window`), so no step is refused on it, a `drag` included.
- A tooltip that is a window of its own may be missed after a `hover`.
- A window is matched to its X window by process id, title, place and size. That leaves a doubt when two windows of one program have one title and lie at the same place, or when the program does not tell where its windows are, as one made with GTK 4, and two of them have one title and one size. Two that had been told apart for at least a second by then stay told apart. The window steps are refused for both then. Every other step that has to bring the window to the front, and `look`, work only in the one that is in front, and `windows` can list each at the place of the other.
- A program in a sandbox (Flatpak, Snap) has another process id for AT-SPI than for the X server. Its window is then told by its title together with its place or its size, never when the X server knows it for a window of a program outside a sandbox, and never while another window could be it. This was tried with small test programs in a sandbox of the kind that Flatpak uses, not with an installed Flatpak or Snap program.

**What is refused on purpose.** The next five points are about steps that could reach something other than the control they name.

- When a program keeps the pointer inside its own window, as a game can, a step with the mouse outside of it presses no button and is refused. When it takes the pointer after the first click of two, or while the wheel turns, the step is `failed` and says how many clicks or wheel notches had gone out.
- An open menu, a tooltip or another popup of a program can lie over its own controls. Where that popup is a window of its own, a step with the mouse on the ref of such a control is refused. Close a menu first, for example with `key escape`; for a tooltip, rest the pointer somewhere else first with `hover X,Y`. A popup that the program draws inside its own window is not seen and still gets the click. Programs made with GTK 3 are known to do that with popovers; it was not tried here. On an item of the open menu itself, or of the open list of a combo box, the step works, also where the list reaches over another window of the same program. It does not in a program made with GTK 4 (see below), nor where the program lists the popup as a window of its own, which was not tried either. The X server does not tell what is in a popup, so the engine goes by the left and the right edge of the menu: where the program tells other ones, and in any other popup, a step on a ref is refused too. Use `invoke`, or `click X,Y`, which goes to what is on top. A click at a point in an open menu was run on a virtual display on 2026-12-23, before the last change to this code. The steps on a ref have been run with the pretend desktop only.
- **GTK 4.14 and later: no click on a ref.** A program made with GTK 4 tells where a control is inside its window only, and since version 4.14 it tells that wrongly: in 4.14 by the padding of the control and the margin of the page it is on, from 4.16 on by up to 58 pixels in the programs that were tried. So each control is listed at `0,0 0x0` there, and every step with the mouse on a ref is refused with that reason. What works is the control's own action (`invoke` on a button, `toggle` on a switch, `set` on a text field, `select` on a tab), the keyboard, and `click X,Y` with a point from a picture of `look`. Check boxes, radio buttons and drop-down lists have no action of their own, so they need one of the last two.
- GTK 4.4 to 4.12: the engine works out the place on the screen, and a `click` on a ref reaches that control or is refused. It is refused for what shows a picture or is a text field (a button with only an icon, a switch), because the program does not say what is there; `invoke`, `toggle` and `set` work. Up to 4.8 the program says of no control that it shows, so `see` lists them with `--offscreen` only. Which versions were tried is in `crates/linux/TESTING.md`; one whose first two numbers were not is treated like 4.14.
- In every program made with GTK 4, what is in an open menu or another popover is listed at `0,0 0x0`, and a click on it is refused. Use `invoke`, or the arrow keys and Enter. `type --into` fails there: use `set`, or give the field the focus first and then `type`. An element also offers commands of its window (`window.close`) or its text (`clipboard.copy`); DeskHawk never runs those, nor an action whose name the program does not tell, so the line of the window has no `invoke`.

**Requirements:** the at-spi2 service (`at-spi2-core`) and the desktop's accessibility switch turned on. When the switch is off, the backend refuses to list windows and prints the `busctl` command that turns it on; it never changes the switch itself.

**`paste`, `clipboard` and `apps`** are compiled for Linux and tested against a pretend X server; none of them has run on Linux.

- `paste` and `clipboard` are for X11. On Wayland both are `unsupported`: only the app with the keyboard focus gets the clipboard there, and the Clipboard portal is not built. `apps`, and `open` by display name, do not depend on that.
- `paste` presses `ctrl+v`. It has to know which control has the focus and whether that is a password field, from what the app says over AT-SPI. Where that cannot be told it is refused.
- `paste` is refused over content that its program hands over in parts, as it does with a long text, and over forms that DeskHawk does not know. Text copied in a text view of GTK 3 is expected to have such a form.
- `clipboard` does not read what comes in parts, nor from a program that does not say when it copied: nobody could tell then whether the person said Yes to the same content.
- After a `paste` the engine host hands out the old content itself, until something else is copied or the host is ended. It does not ask a clipboard manager to keep that (`SAVE_TARGETS`).
- `apps` lists the desktop entries that the menu of the running desktop shows, without those that need a terminal. The app limit knows a program by the file name of what its entry starts, so every Flatpak app counts as `flatpak`, and allowing it allows them all ([programs that start others](safety.md#the-app-limit)). When a program gives another name to the accessibility bus than its file has, its windows and its entry do not match, and one of the two stays outside a limit that names the other.
- `open` answers `not_found` at once for a full path that is not there, and for a plain word that names no file in the folder where the engine host was started, instead of leaving that to `xdg-open`.

## How to help

Running a backend on a real desktop for the first time is the most useful thing anyone can do for this project.

- macOS: follow [crates/mac/TESTING.md](https://github.com/zakky8/deskhawk/blob/main/crates/mac/TESTING.md). Use a test app with nothing private in it.
- Linux: follow [crates/linux/TESTING.md](https://github.com/zakky8/deskhawk/blob/main/crates/linux/TESTING.md), in an X11 session and in a Wayland session if you can.
- Voice pilot: follow [crates/pilot/TESTING.md](https://github.com/zakky8/deskhawk/blob/main/crates/pilot/TESTING.md) with your own provider key.

Then open a "Tested on my system" issue with what worked and what did not. See [CONTRIBUTING.md](https://github.com/zakky8/deskhawk/blob/main/CONTRIBUTING.md).
