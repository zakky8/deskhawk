# Contributing

Thank you for helping. Three things are most useful right now:

- **One real task with your agent**, in Claude Code in a terminal, Codex or an MCP app. The maintainer reports one agent that has used DeskHawk with a model, Claude in the Claude desktop app; no other has.
- **Testing on macOS and Linux.** CI runs each backend against a calculator app, but no person has reported using them on their own desktop yet. A short first test with four read-only commands is in [issue 29](https://github.com/zakky8/deskhawk/issues/29). The full steps are in `crates/mac/TESTING.md` and `crates/linux/TESTING.md`.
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

Run them on a desktop you are not using for anything else at that moment. Those in `crates/win/tests/desktop.rs` need a part of the title of a Notepad window in `DESKHAWK_TEST_WINDOW` and fail without it; with `--no-fail-fast` before the first `--` the others run all the same. The paste tests use your clipboard and put its old content back; they need plain text on it.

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

### How pull requests are reviewed

- Once a maintainer has set up its sign-in (workload identity federation or a subscription token, described at the top of `.github/workflows/review.yml`), Claude reads the diff of a pull request that comes from a branch of this repository and posts what it finds. With workload identity federation it does so only for runs that the rule in the Claude Console accepts, today those started by the account of the repository owner. It does not read very large diffs, or pull requests from forks or Dependabot (GitHub gives those runs no secret).
- A review app (CodeAnt today) usually reviews a pull request by itself. It can leave out a later push; a maintainer then asks for the newest commit with the comment `@codeant-ai: review` and re-runs the check.
- The check "Automated review present" passes when one of them has finished a review of your newest commit. It can take close to an hour to give up.
- If it fails, no such review was found, GitHub could not be asked, or a newer commit has its own check. None of that says anything about your change. With a newer commit, look at its check; otherwise a maintainer asks for a review and re-runs the check, or reviews the change by hand (a review by hand does not turn the check green).
- Drafts are not reviewed. On a draft the check reports as "Automated review (starts when ready)" and looks for nothing. The check starts looking for a review when you mark the pull request ready. A pull request with a merge conflict starts no checks until the conflict is solved.
- An automated review can be wrong. Answer it or ignore it with a reason; a maintainer decides.

## Licence

By contributing you agree that your work is licensed under MIT or Apache-2.0, at the user's option, like the rest of the project.
