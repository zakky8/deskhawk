# Security

DeskHawk lets an AI agent read and use the desktop of the computer it runs on. Treat it as a program with the same power as the person at the keyboard.

## Reporting a problem

Use **Report a vulnerability** on the Security tab of this repository. It opens a private report that only the maintainers see. Do not open a public issue for a security problem.

Please include what you did, what happened, what you expected, your system and the DeskHawk version.

## What DeskHawk does to limit harm

- **Stop key.** `Ctrl+Alt+Shift+X` stops every action at once, in every engine host of your account. A stop is written to disk and survives a restart. Only a Yes from the person at the computer, in the box `deskhawk resume` shows, lifts it; no flag skips the box.
- **Hands off when you touch.** While you use the mouse or keyboard, steps that send real input are refused, and typing or scrolling under way stops part-way.
- **Audit log.** Every step is written to a local file with its time, step, effect, route and duration. Text typed into a password field is logged as a length only.
- **Password fields are never read back.**
- **No shell tool, no network listener, no tracking.** The engine and the command line contain no network library. Only the voice pilot, a separate program, connects to the internet, to the AI provider you choose, with a key you create. It has never been connected to a live provider.
- **Narrow `open` and `bench`.** `open` refuses network and device paths, URL schemes outside a short list, and script files. `bench` starts only the `deskhawk-fixture` test program next to `deskhawk`.
- **Never elevated.** The engine host refuses to run as administrator on Windows or as root on macOS and Linux, and exits with code 3. This refusal has not been tried with a real elevated process. On Windows, with normal rights, it cannot read or drive the User Account Control prompt, the lock screen or windows of programs running as administrator.
- **Screen text is labelled as data.** Text read from windows is marked as untrusted in every reply, because a web page or a document can contain text written to mislead an agent.
- **One engine per desktop session**, reached through a channel that only the same user can open.

## What it is not

DeskHawk is not a sandbox. An agent that can run shell commands on your account can already do anything you can. The protections above keep a well-behaved agent safe and visible; they do not contain a hostile one. Run agents you do not trust in a separate account or a virtual machine.

The full safety model, with what has and has not been tested, is in [docs/safety.md](docs/safety.md).
