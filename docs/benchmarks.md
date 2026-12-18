# Benchmarks

Every number on this page was measured on one PC, with `deskhawk bench` unless a section says otherwise. Run it on yours:

```
cargo build --release
target/release/deskhawk bench --runs 30 --fixture target/release/deskhawk-fixture.exe
```

`bench` prints counts and timings only. It never prints a window title or any text from the screen.

## Test machine

| | |
|---|---|
| Date | 2026-12-18 |
| CPU | AMD Ryzen 9 5980HX, 8 cores, 16 threads |
| Memory | 15 GB usable |
| System | Windows 11, build 26300 |
| Display scaling | 150% |
| Build | release profile, Rust 1.95.0 |
| Runs | 30 per measurement |

Timings are wall-clock milliseconds for one whole call, seen from the caller.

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

The maximum in each row is the first call. The engine reads a window from the system once, keeps the result in memory, and reads again only after the system reports a change in that window. A first read took 21 to 57 ms for the 54-element and 395-element windows. The first read of the 108-element window took 646 ms; the cause was not investigated.

## Acting

| Measurement | Median | Min | Max |
|---|---|---|---|
| `act invoke`, whole call | 142.085 | 140.954 | 160.032 |
| Time from `act` returning to the change being readable | 0.091 | 0.080 | 0.120 |

An action returns after the screen has been quiet for 120 ms, so that the reply holds everything the action caused. About 22 ms of the median is the action and the read that follows it; the rest is that quiet window.

All 30 presses landed, and all 30 replies listed the change the press caused.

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

| Item | Size |
|---|---|
| Skill description, loaded in every session | 275 characters |
| Skill file, loaded when the skill is used | 6,423 bytes |
| `see` reply for the test window, text | 1,099 bytes |
| The same reply as JSON | 2,595 bytes |

A model pays roughly one token for four bytes of English text.

## What is not measured here

- macOS and Linux. Nobody has run the bench on either.
- The time a model takes to decide. That depends on the model, not on this tool.
- The voice pilot against a live provider.
