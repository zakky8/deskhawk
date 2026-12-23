# Platforms

| System | Backend | How it was checked |
|---|---|---|
| Windows 11 (x64) | `crates/win` | Built and tested on one PC |
| macOS | `crates/mac` | Built and unit-tested in CI on a macOS runner; release programs built for `aarch64-apple-darwin` and `x86_64-apple-darwin`. The backend has run against the system Calculator on a hosted macOS runner in CI, and not yet on a person's own Mac |
| Linux | `crates/linux` | Built and unit-tested in CI on an Ubuntu runner; release programs built for `x86_64-unknown-linux-gnu`. The backend has run against a GTK calculator on a virtual X11 desktop in CI, and not yet on a person's own Linux desktop |

The `deskhawk` program holds the engine for the system it is built for. The cargo feature `engine`, on by default, builds the Windows, macOS or Linux backend into it; `--no-default-features` gives a program with the fake desktop only. It is built for all three systems. On macOS and Linux, CI runs the engine host over its Unix domain socket with the fake desktop; the backends that read a real desktop have only been run on Windows. Each of those backends also has its own test driver, `cargo run --example probe`, inside its folder.

On every system the engine host refuses to run with raised rights: as administrator on Windows (an elevated User Account Control token), as root on macOS and Linux. It exits with code 3. On Windows only a token elevated through User Account Control is refused; with User Account Control turned off there is no such token and the host runs. This refusal has not been tried with a real elevated process.

You need Rust 1.95 or newer on every system.

## Windows

**Implemented:** reading, acting, waiting, `look` and engine control, as described in [commands.md](commands.md). Controls are read through UI Automation; WinEvents mark windows dirty for the timeline. Real input, `open`, the stop key and the pause on the person's input come from `crates/input`. After a `hover`, a tooltip or menu that is a window of its own is read too. Windows whose accessibility tree is empty are read from their live picture as picture items (`pN`), with text read by the recogniser built into Windows. `see --colors` and `look` read colours from the screen.

**Checked:** automatic tests cover the engine, the command line, the host and its named pipe, and picture items. A small set of tests that send real mouse and keyboard input to a test window was also run, on one PC. On 2026-12-18 a CI job ([desktop-windows.yml](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-windows.yml)) on a GitHub-hosted Windows Server 2025 runner typed into Notepad and read the text back, then set `deskhawk limit Notepad` with Character Map open: the other windows were counted and not named, reading Character Map and a click at a point in it were refused, the question box of `deskhawk limit --off` opened, a key press was refused while it was open, No kept the limit and Yes removed it. With a dark window of another app kept on top of Notepad, `look window Notepad` under the limit showed Notepad alone (97% white; 64% the covering window's colour with no limit). On 2026-12-20 a second job in the same workflow did three whole tasks: it typed into Notepad, pressed Ctrl+S, set the file name in the Save As dialog and pressed Save, and the file on disk held the text; it set a field on a web page in Edge to `6` and pressed the page's button, and the page's own script showed `Total: 42`; it pressed `Ctrl+Alt+Shift+X` from outside DeskHawk, `status` showed `stopped (stop key)`, a step was refused, No in the resume box kept the stop and Yes lifted it. The pause on the person's input cannot be shown by a script on Windows, because the guard ignores input that programs send. The runner's account has no elevated User Account Control token, so the refusal to run elevated could not be shown there. The loops behind `hover`, `drag`, `hold` and `click --with` that all systems share have automatic tests with a pretend mouse and keyboard. The Windows engine's own part of these steps, such as the refusal of a click at a point on a window's own close button, is covered mainly by tests that use the real mouse and keyboard. On 2026-12-23 these were run on Windows 11 (build 26300), on a desktop nobody was using, on the repository's test windows: 11 engine tests and 13 input-level tests, all passed. Among them were a click with a modifier, the refusal on the window's own close button, a hover over two buttons, a drag in a list and by the title bar, a drag that ends early and lets go where it began, and a hold of a key and of a chord. Two input-level tests were left out: one needs a person to move the mouse, one starts a program through the shell. The hover test also accepts that nothing changed, so reading a tooltip that is a window of its own is not asserted with real input. Numbers: [benchmarks.md](benchmarks.md).

**Windows only:** `wait element` and `wait text` on the focused window also look at the windows that own it. On macOS and Linux they look at the focused window alone.

**`paste`, `clipboard` and `apps`** are built and have automatic tests with a pretend clipboard; no test has used a real one, and no program has been opened from the list. What the Windows engine itself does in a `paste`, such as the last look at the window in front and at the app limit, has no automatic test, because there is no pretend desktop for it. Nor has what it asks right before it opens a program: its turn, the app limit, the person and a stop. `paste` presses `ctrl+v`. It moves the system's own text formats, HTML, RTF and what Chromium browsers put beside a text, and refuses to paste over anything else. A program that copies through OLE adds formats of its own, so text from such a program is expected to be refused as well; which programs that concerns has not been tried. `paste` into a picture item is `unsupported`, because a picture does not tell a password field from another one. `apps` lists the entries of the Start menu that start a program of this PC. It was run on one PC (2026-12-23). The first list after some hours can take several times as long as the next one, so `deskhawk apps` gives a list ten seconds, and asks once more when that was too short.

**The engine host works from the system folder** on Windows, not from the folder of the command that started it. So `open` needs the full path of a file or folder, and a program that `open` starts by a bare name begins in the system folder.

**Not implemented or not possible:**

- A program with normal rights cannot read or drive the User Account Control prompt, the lock screen and sign-in screen, or windows of programs running as administrator. These are reported as `no_access`. See [safety.md](safety.md).
- Without a text recogniser on the PC, picture items have no names.
- The named pipe's refusal of other accounts and remote clients is set when the pipe is created; it was not tested from a second account or a second PC.

**Permissions:** none beyond a normal user account. DeskHawk never asks for more rights.

**Build:**

```
cargo build --release -p deskhawk
cargo test --workspace -- --test-threads=1
```

The tests that send real input are marked `#[ignore]`. Run them with `-- --ignored --test-threads=1`, on a desktop you are not using for anything else at that moment.

## macOS

**Implemented:** the `Desktop` over the accessibility API (`AXUIElement`), Quartz window lists and events, real input through Quartz events, the guard and the stop key, `open`, and `look` through ScreenCaptureKit. Under an app limit, `look` captures the one allowed window alone through a ScreenCaptureKit filter for that window. The Windows backend's scene, timeline and find modules are reused unchanged.

**Checked:** on 2026-12-18 a CI job ([desktop-macos.yml](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-macos.yml)) ran the backend against the system Calculator on a GitHub-hosted macOS runner. `status`, `windows`, `see`, four `invoke` steps (7 × 6 = gave `42`), one real key press and `look window` worked. With TextEdit open and `deskhawk limit Calculator` set, TextEdit was counted and not named, reading it was refused, the question box of `deskhawk limit --off` opened, a key press was refused while it was open, No kept the limit and Yes removed it. On 2026-12-20 the same job, on a `macos-26-arm64` runner image, went further. A click at a button's centre with the real pointer was `confirmed`. While another program (System Events) posted key presses for eight seconds, `act key 1` was refused with `paused` after its three-second wait, and five seconds after they ended a key press ran. `Ctrl+Option+Shift+X`, pressed through System Events, stopped the engine; a step was refused, No in the resume box kept the stop and Yes lifted it. With a white TextEdit window placed over Calculator, `look window Calculator` came back 84% white with no limit and 59% black, 37% dark grey and 1% white under `deskhawk limit Calculator`, and `look` of one of its buttons worked. Not checked: a person's own Mac, the permission steps (the runner already had the permissions), scrolling, `hover`, `drag`, `hold` and `click --with` (automatic tests with a pretend desktop only), `open`, a second display and a Retina display.

**Not implemented:** `colors` (so `see --colors` has no colours) and marked pictures; both return `unsupported`. Picture items are not built. Other known gaps, from `crates/mac/TESTING.md`:

- The menu bar is not part of any window's tree and is not read.
- A sheet read through its own id gives a frame only; read the window it belongs to.
- Chromium and Electron apps may read as nearly empty, because the private attribute that makes them build their tree is not set.
- Typing into an element inside a popover that hangs outside its window may be refused as not in front.
- A tooltip that is a window of its own may be missed after a `hover`.
- A click or drag at a point on the close button of a window that could not be read is not refused.

**Coordinates** are screen points with the origin at the top left of the main display. On a Retina display one point is two pixels, so a PNG from `look` can be larger than its rectangle.

**`paste`, `clipboard` and `apps`** are compiled for macOS and tested against a pretend pasteboard; none of them has run on a Mac.

- `paste` presses `cmd+v`. It moves plain text, RTF, HTML, web archives and what Chromium browsers put beside a text, and refuses to paste over anything else.
- macOS lets no program lock the pasteboard. What another program copies in the instant between the last look at it and the write can be lost.
- What a `paste` puts back stays on this Mac: it is not offered to your other devices.
- From macOS 15.4 on the system may ask the person before a program reads the pasteboard. How `paste` and `clipboard` go together with that has not been tried.
- `apps` lists the app bundles in `/Applications`, `/System/Applications`, their `Utilities` folders and `~/Applications`, and one folder deeper. The app limit knows an app by the name that the app gives itself. That the window list uses the same name for every app is assumed and not checked.

**Permissions**, granted by hand in System Settings > Privacy & Security. The backend never asks for a permission and never opens System Settings. The entry in the list is the program that started it, usually the terminal app (not checked on a Mac).

| Permission | Needed for |
|---|---|
| Accessibility | Reading windows and controls; posting input events |
| Screen Recording | `look`; possibly window titles |
| Input Monitoring | The guard and the stop key (a listen-only event tap) |

Which permission covers which call is itself one of the things to confirm on a Mac. `look` needs macOS 14 or later.

## Linux

**Implemented:** the `Desktop` over AT-SPI through D-Bus; on X11, real input, the guard, the stop key and `look`; `open` through `xdg-open` with the target as one argument. The Windows backend's scene, timeline and find modules are reused unchanged. No C libraries, `pkg-config` or C compiler are needed to build.

**Checked:** on 2026-12-18 a CI job ([desktop-linux.yml](https://github.com/zakky8/deskhawk/blob/main/.github/workflows/desktop-linux.yml)) ran the backend against a GTK calculator (galculator) on a virtual X11 desktop: Xvfb with the openbox window manager on Ubuntu 22.04. `status`, `windows`, `see`, four `invoke` steps (7 × 6 = gave `42`), one real key press and `look window` worked. With a second app (Mousepad) open and `deskhawk limit galculator` set, the second app was counted and not named, reading it, a click at a point in it and a key press while it had the focus were refused, the question box of `deskhawk limit --off` (zenity) opened, a key press was refused while it was open, No kept the limit and Yes removed it. A second job ran galculator in a headless Wayland session (weston, GTK's Wayland backend): `status` listed `see find act wait timeline events`, the buttons were read, four `invoke` steps gave `42`, and a key press and `look` answered `unsupported`. On 2026-12-20 the X11 job went further. A click at a button's centre with the real pointer was `confirmed` and the display went from `17` to `179`. `Ctrl+Alt+Shift+X`, pressed with xdotool, stopped the engine; a step was refused, No in the resume box kept the stop and Yes lifted it. Not checked: a person's own desktop, a full desktop environment (GNOME, KDE), scrolling, `hover`, `drag`, `hold` and `click --with` (automatic tests with a pretend desktop only), `open`, and the pause on the person's input, which a script cannot show because the guard ignores input that programs send.

**X11 and Wayland differ.** On Wayland a client cannot send input to other apps, see the person's input, grab a key or read the screen without a portal, and the portal routes are not built. On Wayland, real input, bringing a window to the front, the guard, the stop key and `look` return `unsupported` and are left out of `status`. One left `click` on a ref, without `--with`, still works there: it runs the control's own select or invoke action. Element positions on Wayland are relative to their window, not to the screen.

**Not implemented:** `colors` and marked pictures. Picture items are not built. Other known gaps, from `crates/linux/TESTING.md`:

- Windows of apps that do not speak AT-SPI are not listed, also on X11.
- Characters the active keyboard layout has no key for cannot be typed.
- An element's AT-SPI id is not read.
- The close button of a window's own title bar is not marked (`closes_window`), so no step is refused on it, a `drag` included.
- A tooltip that is a window of its own may be missed after a `hover`.
- A window is matched to its X window by process id and title. Where that fails, input steps aimed at it are refused.

**Requirements:** the at-spi2 service (`at-spi2-core`) and the desktop's accessibility switch turned on. When the switch is off, the backend refuses to list windows and prints the `busctl` command that turns it on; it never changes the switch itself.

**`paste`, `clipboard` and `apps`** are compiled for Linux and tested against a pretend X server; none of them has run on Linux.

- `paste` and `clipboard` are for X11. On Wayland both are `unsupported`: only the app with the keyboard focus gets the clipboard there, and the Clipboard portal is not built. `apps`, and `open` by display name, do not depend on that.
- `paste` presses `ctrl+v`. It has to know which control has the focus and whether that is a password field, from what the app says over AT-SPI. Where that cannot be told it is refused.
- `paste` is refused over content that its program hands over in parts, as it does with a long text, and over forms that DeskHawk does not know. Text copied in a text view of GTK 3 is expected to have such a form.
- `clipboard` does not read what comes in parts, nor from a program that does not say when it copied: nobody could tell then whether the person said Yes to the same content.
- After a `paste` the engine host hands out the old content itself, until something else is copied or the host is ended. It does not ask a clipboard manager to keep that (`SAVE_TARGETS`).
- `apps` lists the desktop entries that the menu of the running desktop shows, without those that need a terminal. The app limit knows a program by the file name of what its entry starts, so every Flatpak app counts as `flatpak`. When a program gives another name to the accessibility bus than its file has, its windows and its entry do not match, and one of the two stays outside a limit that names the other.
- `open` answers `not_found` at once for a full path that is not there, and for a plain word that names no file in the folder where the engine host was started, instead of leaving that to `xdg-open`.

## How to help

Running a backend on a real desktop for the first time is the most useful thing anyone can do for this project.

- macOS: follow [crates/mac/TESTING.md](https://github.com/zakky8/deskhawk/blob/main/crates/mac/TESTING.md). Use a test app with nothing private in it.
- Linux: follow [crates/linux/TESTING.md](https://github.com/zakky8/deskhawk/blob/main/crates/linux/TESTING.md), in an X11 session and in a Wayland session if you can.
- Voice pilot: follow [crates/pilot/TESTING.md](https://github.com/zakky8/deskhawk/blob/main/crates/pilot/TESTING.md) with your own provider key.

Then open a "Tested on my system" issue with what worked and what did not. See [CONTRIBUTING.md](https://github.com/zakky8/deskhawk/blob/main/CONTRIBUTING.md).
