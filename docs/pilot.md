---
title: Voice pilot (experimental)
description: An optional program that connects a realtime voice model to DeskHawk. Tested only against local stand-ins and never connected to a live provider.
last_modified_at: 2026-12-25
---

# The DeskHawk voice pilot

**Status: tested only against local stand-ins; never connected to a live
provider.** Every provider detail in the pilot comes from the providers'
documentation and has been checked only against stand-in servers on
the computer that ran the tests. Expect the first run with a real key to need a correction.

## What it is

The pilot is a realtime voice model that sees your desktop and acts on it
through the DeskHawk engine. You talk (or type), the model answers, and when
it decides to click, type or press something, it does that through the same
engine the `deskhawk` commands use.

It is a separate program, `deskhawk-pilot`. `deskhawk pilot [options...]`
starts the copy installed next to `deskhawk`, passes every option to it
unchanged and returns its exit code. If there is no such copy, `deskhawk
pilot` says so and exits with code 2.

While it runs, a small pointer of its own and a status pill show on screen
(Windows only): the pill says whether it is listening, thinking, acting,
speaking, paused or stopped, and the pointer moves to each control just
before a step acts on it, when the pilot knows where that control is. They
are left out of screen captures. `--no-overlay` turns them off.

**With an engine host that shows its own pointer.**

When the engine host already shows a pointer of its own (`presence: on` or
`record` in `deskhawk status`, see [presence](presence.md)), the pilot draws
no second one; its status pill stays. It asks before its first action, and again
after it opened a new connection to a host, for example because the first host
ended. While the host shows a pointer the pilot asks again at an action more than
two seconds after the last answer, and draws its own when the drawing of the host
has stopped working. When the new host shows a pointer and the first did not, the pilot takes
its own off the screen. When the host does not answer, the pilot asks again at
the next action; until it knows, it draws none.
Update `deskhawk` and `deskhawk-pilot` together: a 0.1.6 pilot does not ask,
so with a newer host you see two pointers.

## What is sent, to whom, and when

Nothing is sent before you agree. Before a session, the pilot names every
provider that would receive data (the realtime provider, and the planner's
provider if a planner is set up), says whether the microphone is used, and
waits; only the word `yes` goes on. Anything else ends the program with
exit code 3 and nothing sent.

The question is asked only of a person at a terminal. When it must be
asked and standard input is not a terminal (a pipe or a file), the pilot
does not read an answer from it: it says that consent must be given by a
person at a terminal and exits with code 3.

Your answer is kept for one combination: realtime provider, planner
provider (or none) and input (microphone or typing). A session that needs
a combination you have not agreed to asks again, for example when a
planner key appears in the environment, or when you used `--text` before
and now start a voice session. The answers are kept in the file
`pilot-consent.json` in the engine's state folder (`DESKHAWK_STATE_DIR`
names another one). Delete that file to be asked again.

While a session runs, this goes to the provider you chose (Google or
OpenAI):

- in voice mode, the sound from your microphone; in `--text` mode, what
  you type;
- pictures of the focused window, at most one a second and only when the
  screen changed, scaled to at most 1024 pixels on the longest side;
- text read from the screen: the names, roles and values of the controls
  in the focused window, short lines describing each change on the screen
  (windows opening, closing or taking focus, controls appearing or
  changing), and the results of the model's own searches, which can list
  the titles of other open windows;
- your goal, when you give one with `--goal`.

Whatever is visible may be in those pictures, including other apps and
private content. Password fields are sent as "password", never their value.

If a planner is set up (see the environment below), then each time the
model asks it a question, the question and the text of the focused window
go to that planner's provider (Anthropic or OpenAI).

Nothing is sent when the pilot is not running. With `--backend mock`
nothing leaves the PC at all. Each provider handles what it receives under
its own terms.

The model can click and type on your PC. The engine's stop key stops it at
once, and only you can resume it.

## Options

```
deskhawk-pilot --backend google|openai|mock [--text] [--goal "..."] [--timeout-s N]
               [--model ID] [--full-duplex] [--desktop real|fake] [--client NAME]
               [--no-overlay]
```

| Option | Meaning |
|---|---|
| `--backend google` | Google Live API. |
| `--backend openai` | OpenAI Realtime API. |
| `--backend mock` | A scripted model inside the program; no network. It only presses a named button in the test window titled "DeskHawk Fixture", and does nothing when that window is not open. |
| `--text` | No microphone and no speaker: you type, the model's words are printed. |
| `--goal "..."` | Give the model this goal; the session ends when it reports it done. |
| `--timeout-s N` | End the session after N seconds. Default 60 with `--goal`, none without. |
| `--model ID` | A model other than the backend's default (`gemini-live-1`, `gpt-realtime-2.1`). |
| `--full-duplex` | Keep the microphone open while the model speaks. Use headphones: there is no echo cancelling. |
| `--desktop real` | The default: this PC, through the engine of the `deskhawk` program next to the pilot. The engine host starts if it is not running. |
| `--desktop fake` | A made-up window inside the program. No real window is read or touched. |
| `--client NAME` | The name the engine keeps this session's changes under. Default `pilot`. |
| `--no-overlay` | Do not show the pointer and the status pill. |

Without `--goal`, type a line to send it; `quit` ends the session.

After a session the pilot prints the model's report, a count of steps, a
timeline and a block of statistics. The timeline and the statistics hold
kinds, counts and timings only, never text from the screen.

## Environment

| Variable | Use |
|---|---|
| `GEMINI_API_KEY`, `GOOGLE_API_KEY` | The key for `--backend google`. |
| `OPENAI_API_KEY` | The key for `--backend openai`. It also turns on the OpenAI planner, unless `ANTHROPIC_API_KEY` is set or `DESKHAWK_PLANNER` says otherwise. |
| `ANTHROPIC_API_KEY` | Turns on the Anthropic planner. |
| `DESKHAWK_PLANNER` | `anthropic`, `openai` or `none`: which planner to use, overriding the order above. |
| `DESKHAWK_STATE_DIR` | The state folder, where the consent record is kept. |
| `DESKHAWK_PIPE`, `DESKHAWK_NO_AUTOSTART` | How the engine host is found and whether it may be started, as for every `deskhawk` command. |
| `DESKHAWK_DEBUG` | Print each timeline line to stderr as it happens (kinds, counts and timings only). |

Keys are read from the environment, sent only to their provider over an
encrypted connection, and removed from every error text the program prints.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | The goal was reported done, or you ended the session. |
| 1 | The session failed: no connection to the engine or the provider, an error, or the time ran out. |
| 2 | Bad usage, no API key, or no `deskhawk` program next to the pilot. |
| 3 | Consent was not given, or could not be asked because standard input is not a terminal. |

## Trying it with your own key

If you have a Google or an OpenAI key and want to be the first to run the
pilot against the real service, `crates/pilot/TESTING.md` in the source
tree has the steps, what a working session prints, and what to report back.
