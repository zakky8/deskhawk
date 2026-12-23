# Testing the pilot against a live provider

**These steps have never been run against a live provider.** The project has
no API budget, so every provider detail in this crate was taken from the
providers' documentation (read on 2026-12-18) and checked only against test
servers on `127.0.0.1`. If you have a Google or an OpenAI key, you are the
first person to see whether the real service accepts what this code sends.
Expect something to need a correction; the list at the end says where.

## What runs, and what leaves your PC

The program is `deskhawk-pilot`. By default it drives **your real
desktop** through the engine of the `deskhawk` program next to it. For a
first test, use `--desktop fake`: the pilot then runs against a **fake
desktop** inside the program, one made-up window ("DeskHawk Fixture") with
a text field, an Add button, a checkbox and a list, and never reads or
touches your real windows. Every command below uses it.

With a real backend and `--desktop fake`, this is sent to the provider while
the session runs:

- text describing the fake window, and small synthetic pictures of it
  (160 x 120 pixels);
- what you type;
- in voice mode, **the sound from your microphone**. This is real.

Without `--desktop fake`, pictures and text of your real screen are sent
instead; see `docs/pilot.md` for the full list.

You pay for the session on your own key. A run with `--timeout-s 60` ends
after a minute at the latest.

## The key

Put the key in an environment variable of the terminal you test from.
**Never paste a key into a file, an issue, a chat or a commit.** The program
reads it from the environment, sends it only to the provider, and removes it
from every error text it prints.

| Backend | Variable |
|---|---|
| `google` | `GEMINI_API_KEY` (or `GOOGLE_API_KEY`) |
| `openai` | `OPENAI_API_KEY` |

PowerShell, without the key landing in the command history:

```powershell
$s = Read-Host "API key" -AsSecureString
$env:GEMINI_API_KEY = [System.Net.NetworkCredential]::new("", $s).Password
```

Git Bash:

```bash
read -rs GEMINI_API_KEY && export GEMINI_API_KEY
```

The planner (`ask_planner`) is separate. It is used only if
`ANTHROPIC_API_KEY` or `OPENAI_API_KEY` is set; Anthropic wins when both are.
Set `DESKHAWK_PLANNER=none` to leave it out of a test. Note that
`OPENAI_API_KEY` therefore turns the OpenAI planner on for any backend, and
the consent question then names OpenAI as a second receiver.

## The commands

Run them inside `crates/pilot`, in a terminal: the consent question is
asked only when standard input is a terminal, and a piped answer is never
read (the program then exits with code 3).

First, the run that needs no key and no network. It should always pass:

```
cargo run --bin deskhawk-pilot -- --backend mock --text --desktop fake --goal "press Add"
```

Text mode (no microphone, no speaker; the model's words are printed):

```
cargo run --bin deskhawk-pilot -- --backend google --text --desktop fake --goal "press Add" --timeout-s 60
cargo run --bin deskhawk-pilot -- --backend openai --text --desktop fake --goal "press Add" --timeout-s 60
```

Voice mode (default microphone and speaker; say "press Add"):

```
cargo run --bin deskhawk-pilot -- --backend google --desktop fake --timeout-s 120
cargo run --bin deskhawk-pilot -- --backend openai --desktop fake --timeout-s 120
```

The other options: `--client NAME` names the session to the engine (default
`pilot`), `--no-overlay` hides the pointer and the status pill that the
real desktop shows. `--help` lists them all with the exit codes.

To try the mock against the real engine without any key, build the engine
and the test window, start the window, and run the mock without
`--desktop fake`. The mock acts only in the window titled "DeskHawk
Fixture"; when it is not open, the mock says so and does nothing.

```
cargo build -p deskhawk -p deskhawk-fixture -p deskhawk-pilot
../../target/debug/deskhawk-fixture --timeout-s 60
../../target/debug/deskhawk-pilot --backend mock --text --goal "press Add"
```

In a session without `--goal`, a typed line is sent as text and `quit` ends
the session. `--model ID` picks a model other than the default
(`gemini-live-1`, `gpt-realtime-2.1`). Setting `DESKHAWK_DEBUG=1` prints each
timeline line to stderr as it happens (kinds, counts and timings only).

Voice mode is half-duplex: the microphone is shut while the model speaks and
for 200 ms after, because there is no echo cancelling. You cannot talk over
the model. To try interrupting it, put on headphones and add `--full-duplex`.

On Google's native-audio models the answer is always speech. In `--text`
mode the sound is dropped and the transcript is printed instead; you are
still billed for the audio.

## The consent prompt

Before a session whose combination of realtime provider, planner provider
(or none) and input (microphone or typing) you have not agreed to, the
program prints this and waits. Only the word `yes` goes on. (Text mode says
"What you type" and "The microphone is not used."; without a planner key the
planner line says that no planner is set up.)

```
The pilot is about to connect to Google (Gemini Live API), model gemini-live-1.
Data will go to: Google (Gemini Live API) and Anthropic. The microphone is open for the whole session.

While the pilot is on:
- Your voice from the microphone, and pictures of this PC's screen (about one a second while it changes), are sent to Google (Gemini Live API).
- Text read from the screen (names of windows and controls, and what they hold) is sent too.
- Whatever is visible on the screen may be in those pictures, including other apps and private content.
- When the model asks the planner a question, the question and the text of the focused window go to Anthropic.
- Each provider handles that data under its own terms. Nothing is sent when the pilot is off.
- The model can click and type on this PC. The stop key stops it at once.

This answer covers this combination only; a session with another provider, another planner
or the microphone instead of typing (or the other way round) asks again.

Type yes to allow this on this PC, or anything else to cancel:
```

The prompt is written for the real desktop, where the screen is your own.
With `--desktop fake` the "screen" is the fake window described above.

The answers are kept per combination in
`%USERPROFILE%\.deskhawk\pilot-consent.json` (or in the folder named by
`DESKHAWK_STATE_DIR`). Delete that file to be asked again. Anything but
`yes` ends the program with "cancelled. Nothing was sent." and exit code 3.

## What a working session prints

This is the mock run, as printed on the build machine:

```
pilot says: Pressed Add.

report: Pressed Add.
fake desktop: 1 act calls, 1 steps run, 1 items in the list

timeline:
+     0 ms  ready: setup accepted
+     0 ms  scene digest sent: 5 element lines (250 bytes)
+     0 ms  goal sent (9 bytes)
+     0 ms  tool call see
+     0 ms  tool result see: ok in 0 ms (65 bytes)
+     0 ms  tool call find
+     0 ms  tool result find: ok in 0 ms (90 bytes)
+     1 ms  tool call act (1 steps)
+     1 ms  tool result act: ok in 0 ms (57 bytes)
+    22 ms  frame sent: 160x120, 1319 bytes, 2 marks
+    51 ms  event text sent: 2 changes in 2 lines (137 bytes)
+    51 ms  tool call say
+    51 ms  say (12 bytes), done
+    51 ms  closed

--- pilot session stats (counts and timings only) ---
backend: mock  model: mock  mode: text
setup_accepted: true  ready_ms: 0
end: goal_done  done: true  elapsed_ms: 155
tool_calls: 4  refused: 0  results_dropped: 0  errors: 0  reconnects: 0
turns: 1 (marks in ms after the turn began)
turn 1: began_ms=0 speech_end=+0 first_tool_call=+0 action_done=+1 first_audio_out=- first_text_out=- complete=-
bytes_sent: audio=0 frames=1319 event_text=137 other_text=373 tool_results=217
bytes_received: audio=0  frames_sent: 1  frames_skipped: 0
--- end ---
```

With a real provider a good run should show the same shape, slower:
`ready: setup accepted` within a second or two, at least one `tool call act`
followed by `tool result act: ok`, the line
`fake desktop: 1 act calls, 1 steps run, 1 items in the list`, a
`report:` line with the model's own sentence, and exit code 0. Lines that
start with `model:` are the model's words; lines that start with `[pilot]`
(on stderr) are the program's own notices and errors. Against the real
desktop the `fake desktop:` line reads `engine: N act calls, M steps`.

Signs of trouble: `setup_accepted: false`; a `[pilot] ... could not connect`
or `... connection lost` line; `end: timeout`; `end: backend_error`;
`report: none`.

## What to report back

Please send these, and nothing that holds your key. The stats block is made
to be pasted whole: it holds no text from the screen and no key.

| What | Where to find it |
|---|---|
| Backend and model id | the `backend:` line of the stats block |
| System | Windows version; for voice mode, the microphone and speaker used |
| Text or voice mode | the `backend:` line (`mode:`) |
| Was setup accepted | `setup_accepted:` and `ready_ms:` |
| Did a tool call arrive and run | the `tool call ...` and `tool result ...` timeline lines, and the `fake desktop:` line |
| Timing marks and byte counts | the whole stats block, from `--- pilot session stats` to `--- end ---` |
| How it ended | the `end:` line and the exit code |
| Any error text | every `[pilot]` line and the `last error:` line. The program removes the key; look once more before you paste |

## Where a correction is most likely needed

Each item below could not be confirmed from the documentation and sits
behind one constant or one function, named here.

| If you see | Look at |
|---|---|
| Google refuses setup | `setup_message` in `src/gemini_live.rs`: `PARAMETERS_FIELD` (try `"parameters"`), `sessionResumption`, `contextWindowCompression` |
| Google accepts setup, then errors when the screen changes, or answers every screen event aloud | `CONTEXT_TEXT_VIA_CLIENT_CONTENT` in `src/gemini_live.rs` |
| Google never reports the end of your speech (`speech_end` stays `-` in voice mode) | `voiceActivity` in `decode_server`, `src/gemini_live.rs` |
| OpenAI refuses `session.update` | `session_update` in `src/openai_realtime.rs`: `TRANSCRIBE_MODEL`, `TURN_DETECTION`, the `language` value |
| OpenAI refuses the frame | `encode_image` in `src/openai_realtime.rs`; the documentation names `gpt-realtime-2` for image input, not 2.1 |
| OpenAI closes at the handshake | the header list in `target()` in `src/openai_realtime.rs` (no `OpenAI-Beta` header is sent) |
| The Anthropic planner answers HTTP 400 | `REFUSAL_FALLBACK` and `EFFORT` in `src/planner/anthropic.rs` |
| The OpenAI planner answers HTTP 400 | `EFFORT` and `DEFAULT_MODEL` in `src/planner/openai.rs` |

The header comment of `src/gemini_live.rs` and `src/openai_realtime.rs`
lists every documented fact the code relies on, with the page it came from.
