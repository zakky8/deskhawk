# Security

DeskHawk lets an AI agent read and use the desktop of the computer it runs on. Treat it as a program with the same power as the person at the keyboard.

## Reporting a problem

Use **Report a vulnerability** on the Security tab of this repository. It opens a private report that only the maintainers see. Do not open a public issue for a security problem.

Please include what you did, what happened, what you expected, your system and the DeskHawk version.

## What DeskHawk does to limit harm

- **Stop key.** `Ctrl+Alt+Shift+X` stops the engine: no step sends input after it, and the other engine hosts of your account follow within about a quarter of a second ([what may take a moment to end](docs/safety.md#what-the-person-at-the-pc-controls)). The hosts tell each other through a record in your profile folder. On Windows, 0.1.6 and older kept it where a host inside an app that is installed as a package, such as the Claude desktop app, and one outside it may not see each other's ([details](docs/privacy.md#what-it-keeps-on-your-pc)). That both see the new folder was measured with test files on one Windows 11 PC on 2026-12-24, not yet with DeskHawk itself. A stop is written to disk and survives a restart. Only a Yes from the person at the computer, in the box `deskhawk resume` shows, lifts it through DeskHawk; no flag skips the box. A program running as you can delete the record or press Yes ([safety model](docs/safety.md#what-deskhawk-does-not-protect-against)).
- **Hands off when you touch.** While you use the mouse or keyboard, steps that send real input wait up to three seconds and are then refused, and typing or scrolling under way stops part-way.
- **Questions for you in a box.** A wider app limit, a lifted stop and a look at the clipboard each need your Yes in a box on the PC. A Yes counts only after a pause of one second, so that keys you were typing are not taken for one, and an agent cannot put the box up over and over through DeskHawk. No DeskHawk command answers the box. Another program running as you, which an agent with a shell can start, can press Yes ([details](docs/safety.md#the-question-box)).
- **A question before a risky press, off by default.** After `deskhawk confirm on`, a press on a control whose name says that it sends, deletes, pays or publishes needs your Yes in such a box. It goes by names and cannot catch everything ([what it misses](docs/safety.md#the-question-before-a-risky-press)). Until you turn it on, DeskHawk does not ask before such a press.
- **Audit log.** Every step is written to a local file with its time, the caller's name, step, effect, route, error code and duration. After 0.2.1, a step for a whole window has the id of that window there too, and a text that a step typed, set or waited for is logged as its length only, for every field. Up to 0.2.1 only typed and set text was, and only for a password field or one where DeskHawk could not tell ([what the log can still hold](docs/privacy.md#what-it-keeps-on-your-pc)).
- **Fields that an app marks as password fields are never read back.** A field that does not tell the system it is one is read like any other.
- **No shell tool, no network listener, no tracking.** The engine and the command line contain no network library. Only the voice pilot, a separate program, connects to the internet, to the AI provider you choose, with a key you create. It has never been connected to a live provider.
- **Narrow `open` and `bench`.** `open` refuses network and device paths, URL schemes outside a short list, and script files of a fixed list of extensions. Others, such as `.py` or `.jar` on Windows, open with their default program ([details](docs/safety.md#limits-on-what-an-agent-can-ask-for)). `bench` starts only the `deskhawk-fixture` test program next to `deskhawk`.
- **Not elevated through User Account Control, not root.** On Windows the engine host refuses to run when it was started as administrator through User Account Control, on macOS and Linux when it runs as root. It exits with code 3. Where User Account Control is turned off, an administrator's programs have full rights and the host does not refuse. This refusal has not been tried with a real elevated process. On Windows, with normal rights, it cannot read or drive the User Account Control prompt, the lock screen or windows of programs running as administrator.
- **Screen text is labelled as data.** Text read from windows is marked as untrusted in every reply, because a web page or a document can contain text written to mislead an agent.
- **One engine per desktop session**, reached through a channel that only the same user can open.

## Verify a download

The programs are not code-signed. Windows SmartScreen judges a downloaded file by its reputation, and an unsigned file starts at zero again with every new version ([Microsoft](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation), read 2026-12-23). So Windows may warn you the first time you run one, and Smart App Control may block it. A warning does not say that a file is harmful, and the checks below do not make it go away. They tell you whether you have the file this repository published.

**1. Check the SHA-256 value.** Download the archive and `SHA256SUMS.txt` from the same [release](https://github.com/zakky8/deskhawk/releases/latest). In PowerShell, with the version you downloaded:

```powershell
(Get-FileHash .\deskhawk-0.2.1-windows-x64.zip -Algorithm SHA256).Hash
Get-Content .\SHA256SUMS.txt
```

The first value must match the one on the line with the same file name; capital and small letters do not matter. The install scripts and Scoop do this check for you. For macOS and Linux see [docs/install.md](docs/install.md#macos-and-linux-from-a-release).

**2. Check where it was built.** With the [GitHub CLI](https://cli.github.com/), signed in, for version 0.1.5 and later:

```
gh attestation verify deskhawk-0.2.1-windows-x64.zip --repo zakky8/deskhawk
```

This confirms that a workflow of this repository built the file. A changed file fails. It is stronger than the checksum, because the checksum file comes from the same place as the download.

**3. Or build it yourself.** With Rust 1.95 or newer, and on Windows the MSVC build tools:

```
cargo install --git https://github.com/zakky8/deskhawk --locked deskhawk
```

Add `--tag v0.2.1` to build a release instead of the newest source.

If check 1 or 2 says that the file does not match, do not run the file, and report it as described above.

## What it is not

DeskHawk is not a sandbox. An agent that can run shell commands on your account can already do anything you can. The protections above keep a well-behaved agent safe and visible; they do not contain a hostile one. Run agents you do not trust in a separate account or a virtual machine.

The full safety model, with what has and has not been tested, is in [docs/safety.md](docs/safety.md).

What DeskHawk sends over the network and what it keeps on the PC is in [docs/privacy.md](docs/privacy.md).
