# Contributing

Thank you for helping. Two things are most useful right now:

- **Testing on macOS and Linux.** CI runs each backend against a calculator app, but nobody has used them on their own desktop yet. The steps are in `crates/mac/TESTING.md` and `crates/linux/TESTING.md`.
- **Testing the voice pilot with your own API key.** It is built from the providers' documentation and has never talked to a live service. The steps are in `crates/pilot/TESTING.md`.

Open a "Tested on my system" issue with what worked and what did not.

## Build and test

You need Rust 1.95 or newer and, on Windows, the MSVC build tools. On Windows:

```
cargo build --workspace
cargo test --workspace -- --test-threads=1
```

Some tests send real mouse and keyboard input to a small test window. They are marked `#[ignore]` and run only on request:

```
cargo test --workspace -- --ignored --test-threads=1
```

Run them on a desktop you are not using for anything else at that moment. Those in `crates/win/tests/desktop.rs` need a part of the title of a Notepad window in `DESKHAWK_TEST_WINDOW` and fail without it; with `--no-fail-fast` before the first `--` the others run all the same.

On macOS and Linux, build and test as the `TESTING.md` of that backend says.

## Rules for changes

- **No network code** outside the pilot crate, and **no tracking** anywhere.
- **No new step or command that runs shell commands, edits the registry or deletes files.** The set of steps is small on purpose.
- **A number needs a run.** Every speed or size number is recorded in `docs/benchmarks.md` with the machine, the date and how it was measured. The README quotes only numbers from there.
- **Token cost counts.** The skill description and the text the commands print are read by an AI every time. Keep them short; the size tests fail when they grow.
- **Privacy in tests and benches.** Never print, log or save a window title or any text from a person's own apps. Counts and timings only.
- **Real input goes only to the test window**, and only after checking that it is in front.
- **No `unwrap()` on results from the operating system** outside tests. Every `unsafe` block is small and has a one-line safety comment.

## Pull requests

Say what you changed and how you tested it, on which system. If an AI assistant helped write the change, that is fine; you are still the one who ran it and stands behind it.

## Licence

By contributing you agree that your work is licensed under MIT or Apache-2.0, at the user's option, like the rest of the project.
