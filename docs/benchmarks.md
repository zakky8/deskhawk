---
title: "Benchmarks: speed and reply size"
description: Measured times and reply sizes for reading and controlling Windows apps as text, with the test machine, date and command.
last_modified_at: 2026-12-24
---

# DeskHawk benchmarks: speed and reply size

On one Windows 11 PC, reading a focused window with 395 elements took 1.490 ms at the median for calls in quick succession, most of them answered from memory; the slowest calls took 21 to 646 ms, depending on the window. The replies of a four-command Calculator task come to an estimated 1,220 to 1,620 tokens, not counting the commands the agent writes or the skill file, which is read once in a session. The times are from 2026-12-18, with a build from before 0.1.6, and were not measured again for 0.2.0, 0.2.1 or 0.2.2. The Calculator task is one run of 2026-12-20.

Every number on this page was measured on one PC, with `deskhawk bench` unless a section says otherwise. Run it on yours:

```
cargo build --release
target/release/deskhawk bench --runs 30 --fixture target/release/deskhawk-fixture.exe
```

`bench` prints counts and timings only. It never prints a window title or any text from the screen. Add `--json` to get the same as one JSON object (the fields are in [commands.md](commands.md#engine-control)).

## Test machine

| Condition | Value |
|---|---|
| Date | 2026-12-18 |
| CPU | AMD Ryzen 9 5980HX, 8 cores, 16 threads |
| Memory | 15 GB usable |
| System | Windows 11, build 26300 |
| Display scaling | 150% |
| Build | a build from before 0.1.6, release profile, Rust 1.95.0 |
| Runs | 30 per measurement |

Timings are wall-clock milliseconds for one whole call, seen from the caller. They were not measured again for 0.2.0, 0.2.1 or 0.2.2.

## Reading

| Measurement | Median | Min | Max |
|---|---|---|---|
| `see`, focused window, 176 controls listed of 395 | 1.490 | 1.227 | 57.053 |
| `see`, every element of a 395-element window | 2.640 | 2.177 | 53.008 |
| `see`, every element of a 108-element window | 0.620 | 0.585 | 645.993 |
| `see`, every element of a 54-element window | 0.349 | 0.307 | 21.359 |
| `see`, test window, nothing changed | 0.209 | 0.191 | 25.580 |
| `see`, test window, right after a change | 0.283 | 0.224 | 0.460 |
| `windows` | 0.301 | 0.237 | 0.416 |
| `status` | 0.071 | 0.056 | 0.108 |

The engine keeps a window's last read in memory. For up to 100 ms it answers `see` from there, unless the system has reported a change in that window. After that, `see` reads the window again. `bench` makes its calls one right after the other, so most of them are answered from memory, and the medians are for calls like that. A `see` that comes later pays for a new read, and the maximum of its row is the better guide to that cost. `windows` and `status` read no window's controls. These tables include the first call of each row; today's `bench` reports it apart and leaves it out of the median, the minimum and the maximum, so its numbers do not compare with these. Which call set each maximum was not recorded. The slowest `see` took 21 to 57 ms for the 54-element and 395-element windows. It took 646 ms for the 108-element window; the cause was not investigated.

## Acting

| Measurement | Median | Min | Max |
|---|---|---|---|
| `act invoke`, whole call | 142.085 | 140.954 | 160.032 |
| Time from `act` returning to the change being readable | 0.091 | 0.080 | 0.120 |

An action returns after the screen has been quiet for 120 ms, so that the reply holds everything the action caused. About 22 ms of the median is the action and the read that follows it; the rest is that quiet window.

All 30 presses landed, and all 30 replies listed the change the press caused.

The README quotes one reply of `deskhawk demo` on the same PC, 2026-12-24: its `type` step of six characters took 256 ms. It is a single run.

## Picture items

A window with no controls is read from its picture (see [commands.md](commands.md#picture-items)). These numbers come from the repository's painted test window, a window with no controls, on the same PC. They come from a few single runs, not from `bench`, so there are too few for a median. The change times are from a debug build, the click times from the release build. Times are milliseconds.

| Measurement | Runs | Times |
|---|---|---|
| A change painted in the window, from the message that changes the picture until `wait` returned with it | 3 | 125, 128, 134 |
| `act click p3`, a real click on a picture item: the step's own time, as the reply reports it, with effect `confirmed` | 2 | 713, 741 |

The change times come from the test `a_change_in_the_picture_reaches_the_timeline`. The click times include a fixed 600 ms quiet period: after a step in a window read from its picture, the engine waits for the picture to stand still and for its changed parts to be read before it replies.

Text in the picture is read with the text recogniser built into Windows. Without one, picture items have no names.

## Process start

| Measurement | Median | Min | Max |
|---|---|---|---|
| A whole `deskhawk status`, process start to exit | 22.415 | 20.287 | 25.290 |
| First connection, including starting the host | 35.678 | | |

## Size of what an agent reads

What one step gives an agent to read:

| One step | Size | Input tokens |
|---|---|---|
| `see` reply for the repository's small test window | 1,099 bytes | about 275 to 370 (estimate) |
| Average reply in a Calculator run of 4 commands, 2026-12-20 | 1,216 bytes | about 300 to 405 (estimate) |
| One 1280×800 screenshot | | 1,334 (calculated) |
| One 1920×1080 screenshot | | 2,691 (calculated) |

The estimates are bytes divided by 4 and by 3; no tokenizer was run. A window with many controls gives a longer reply. The screenshots are a calculation and not a measurement of another tool. Claude 4.7 and later models take a 1920×1080 image at full size. Older models scale it down first, to 1,560 tokens ([Anthropic's vision guide](https://platform.claude.com/docs/en/build-with-claude/vision#evaluate-image-size), read 2026-12-23).

The parts, in bytes:

| Item | Size |
|---|---|
| Skill description, loaded in every session | 275 characters |
| Skill file, loaded when the skill is used | 6,499 bytes |
| `see` reply for the test window, text | 1,099 bytes |
| The same reply as JSON | 2,595 bytes |

As a rule of thumb, a model pays about one token for four bytes of English text. That was not measured here.

### What MCP adds

The program also has an optional [MCP server](mcp.md). An app that uses it loads the tool list and the instructions in every session. Measured on 2026-12-24 ([record](https://github.com/zakky8/deskhawk/blob/main/records/2026-12-24-agent-programs-linux.md)):

| Item | Size |
|---|---|
| Tool list, eleven tools | 8,030 bytes |
| Instructions | 899 bytes |
| Both, in every session | 8,929 bytes |

A reply carries the same text as the command and is wrapped in one JSON message. These replies were measured on 2026-12-23 in an earlier build, and come from the built-in fake desktop, which has two small windows:

| Reply | Command | MCP message | Of that, text | MCP with `DESKHAWK_MCP_STRUCTURED=1` |
|---|---|---|---|---|
| `see`, the focused window | 467 bytes | 583 bytes | 466 bytes | 1,802 bytes |
| `act`, two steps | 245 bytes | 353 bytes | 244 bytes | 1,027 bytes |

Nothing is sent twice unless `DESKHAWK_MCP_STRUCTURED=1` asks for the data as JSON next to the text. To repeat the first table, run `deskhawk bench --sizes`. For the second, start `deskhawk mcp`, send it a `tools/call` for `see` and one for `act`, and count the bytes of each line it answers with; your own windows give other numbers.

## What a whole task costs to read

<picture>
  <source media="(max-width: 600px)" srcset="assets/cost-phone-light.png" width="1008" height="1321">
  <img alt="Bars of estimated input tokens. One look at a small window: 275 to 370. The replies of a whole Calculator task: 1,220 to 1,620. The same task with the skill file: 2,840 to 3,790. One 1280×800 screenshot: 1,334, calculated. The commands the agent writes are not counted, and no screenshot tool was run." src="assets/cost-light.png" width="2024" height="790">
</picture>

These are the replies of every command in a task, added up. The command lines the agent writes are not counted, and neither is the skill file above, which is read once.

| Task | Where | Commands | Replies in total |
|---|---|---|---|
| Save a file through Notepad's Save As dialog | CI, hosted Windows Server 2025 runner, 2026-12-20 | 8 | 3,261 bytes |
| Fill in a form on a web page in Edge and read the result | The same CI run | 5 | 1,516 bytes |
| Open Calculator, press 127 × 46 =, read the result | Windows 11, the test machine above, 2026-12-20 | 4 | 4,863 bytes |

The CI job prints the first two lines on every run ([windows-tasks.ps1](https://github.com/zakky8/deskhawk/blob/main/.github/scripts/windows-tasks.ps1)). The third was run from a script on the test machine on 2026-12-20. It is not the run in the README's recording, which was made on 2026-12-23: its script sent one `act` command for each key, and its replies were not measured. The run of 2026-12-20 had `deskhawk limit Calculator` set, its first command used `--changes off` and the others `--changes Calculator`, so changes in other windows are not in its replies. The CI tasks ran with no limit and the default `--changes`.

In tokens these are estimates, because no tokenizer was run: at four bytes a token the three tasks come to about 820, 380 and 1,220 tokens, and at three bytes a token to about 1,090, 510 and 1,620. Replies are full of numbers and punctuation, so the higher figure may be the closer one.

For scale, Anthropic's vision guide gives the cost of an image as `⌈width / 28⌉ × ⌈height / 28⌉` visual tokens and lists a 1920×1080 image at 2,691 tokens on Claude 4.7 and later models ([source](https://platform.claude.com/docs/en/build-with-claude/vision), read 2026-12-23). Tools that work from screenshots often send a smaller image: by the same formula 1280×800 is `46 × 29` = 1,334 tokens. So the replies of each whole task above come to about what one screenshot costs: less than a full-HD one, and for the Calculator task about the same as a 1280×800 one. With the skill file counted (6,499 bytes, about 1,600 to 2,200 tokens, read once in a session), the Calculator task comes to about 2,840 to 3,790 tokens, two to three times one 1280×800 screenshot. How many screenshots a screenshot-based agent would need for the same tasks was not measured, and no other tool was run, so none of this is a measured saving.

## Linux, on a virtual machine

These numbers come from another machine than the one at the top of this page, and not from `bench`. They were measured on 2026-12-23 and show what two parts of the Linux backend take.

| Condition | Value |
|---|---|
| CPU | 4 cores of an Intel Xeon at 2.10 GHz, as a virtual machine |
| Memory | 15 GB |
| System | Ubuntu 24.04.5, X11 on Xvfb 21.1.12 without a real screen, openbox 3.6.1 |
| Build | Rust 1.95.0 |

### Reading a window

One read of a whole window, as the engine host prints it when `DESKHAWK_DEBUG` is set. "Before" is the program as it was before it worked out where the controls of a GTK 4 program are. Both builds read the same open window: two engine hosts of each took turns, with eight calls of `see` for each host, and the first read of each host is left out. That makes 13 or 14 reads for each number. Release profile, milliseconds.

| Window | Elements | Before: median (min, max) | Now: median (min, max) |
|---|---|---|---|
| GNOME Text Editor 46.3, made with GTK 4.14.5 | 66 | 11.6 (9.7, 14.7) | 21.4 (17.2, 23.0) |
| A large table, made with GTK 4.14.5 | 4,080 | 458.9 (423.5, 531.8) | 560.4 (510.5, 694.2) |
| A small form, made with GTK 3.24.41 | 7 | 1.8 (1.3, 2.4) | 1.9 (1.2, 3.6) |

### A menu in a slow program

A small GTK 3 program takes the given time for every answer from the moment its first menu opens. `menu` was asked for an item two menus deep. It gave up in each run, pressed nothing, and said that the menu may still be open. The time is that of the whole step, as the reply gives it, with closing the menu and the last look at the window. Three runs each, debug build, seconds.

| Time for each answer | Whole step |
|---|---|
| 150 ms | 8.5, 8.5, 8.6 |
| 400 ms | 8.9, 8.9, 8.9 |
| 700 ms | 11.6, 8.9, 11.6 |
| 1,500 ms | 9.6, 9.6, 9.5 |

## What is not measured here

- Any other tool. The token figures above compare DeskHawk's replies with the published cost of one image, not with a run of a screenshot-based agent.
- Exact token counts. They are estimated from bytes.
- macOS and Linux. Nobody has run the bench on either.
- The time a model takes to decide. That depends on the model, not on this tool.
- The voice pilot against a live provider.
