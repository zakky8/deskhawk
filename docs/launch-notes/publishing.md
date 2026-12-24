---
title: Publishing DeskHawk
description: The commands with which the owner publishes DeskHawk on crates.io, in the MCP registry and in winget.
published: false
---

# Publishing DeskHawk

This page is for the owner of the project. It has the commands that put DeskHawk 0.2.0 into the package registries. Nothing on it has been published yet. The line `published: false` above keeps the page off the documentation site; anyone can still read it on GitHub.

Every command works in PowerShell on Windows, in the root folder of this repository. Start from `main`, after the packaging work is merged, with nothing uncommitted: `cargo publish` refuses a folder with changes.

| Step | What it does | Needs | Can it be undone? |
|---|---|---|---|
| [1. crates.io](#1-cratesio) | `cargo install deskhawk --locked` works | A crates.io account with a verified e-mail address, and a token | No. A version stays for good; `cargo yank` only hides it from new builds |
| [2. MCP registry](#2-mcp-registry) | Apps find the MCP server | Step 1, and a GitHub sign-in as `zakky8` | No. The entry of a version cannot be changed |
| [3. winget](#3-winget) | `winget install zakky8.DeskHawk` works | A GitHub account and a review by Microsoft | By another pull request |
| [4. Say so](#4-say-so) | The pages tell people | Steps 1 to 3 | Yes |

Step 3 does not depend on steps 1 and 2.

## 1. crates.io

### Which crates, and are the names free?

`cargo install deskhawk` needs nine crates. All nine names were free when the index of crates.io was read on 2026-12-24. A name belongs to whoever publishes it first.

| Order | Crate | Needs these crates first | Files | Compressed size |
|---|---|---|---|---|
| 1 | `deskhawk-core` | None | 16 | 94 kB |
| 2 | `deskhawk-scene` | core | 17 | 68 kB |
| 3 | `deskhawk-capture` | core | 18 | 61 kB |
| 4 | `deskhawk-input` | core, scene | 16 | 51 kB |
| 5 | `deskhawk-overlay` | core | 198 | 457 kB |
| 6 | `deskhawk-win` | core, scene, capture, input | 25 | 153 kB |
| 7 | `deskhawk-mac` | core, scene, capture | 45 | 195 kB |
| 8 | `deskhawk-linux` | core, scene, capture | 47 | 247 kB |
| 9 | `deskhawk` | core, scene, win, mac, linux, overlay | 47 | 477 kB |

`deskhawk-pilot` and `deskhawk-fixture` are not published. Their names are free too, and nothing keeps them for the project.

### Once: the account

1. Sign in on <https://crates.io> with GitHub.
2. Open <https://crates.io/settings/profile>, enter an e-mail address and confirm it from the mail you get.
3. Open <https://crates.io/settings/tokens> and make a token with the scopes `publish-new` and `publish-update`. Give it an end date.
4. Run this and paste the token when cargo asks for it. Do not write the token into the command.

   ```
   cargo login
   ```

### Rehearse

This packs all nine crates, builds each one from its own package and stops before the upload:

```
cargo publish --dry-run --locked -p deskhawk-core -p deskhawk-scene -p deskhawk-capture -p deskhawk-input -p deskhawk-overlay -p deskhawk-win -p deskhawk-mac -p deskhawk-linux -p deskhawk
```

It must end with `warning: aborting upload due to dry run` for `deskhawk`. The warnings that tests and examples are ignored are expected: they are not in the packages.

Also run this. It must list only `Cargo.toml` files, readme and licence files, `crates/cli/assets/SKILL.md` and `crates/cli/src/skill.rs`:

```
git diff --stat v0.2.0 -- crates
```

If it lists other source files, the code has moved on since the release. Then publish the next version instead, so that 0.2.0 on crates.io is the 0.2.0 that people download.

### Publish

crates.io takes five new crates at once from one account, then one more every 10 minutes. So the first command publishes five, and the other four go one at a time.

```
cargo publish --locked -p deskhawk-core -p deskhawk-scene -p deskhawk-capture -p deskhawk-input -p deskhawk-overlay
```

Wait 10 minutes.

```
cargo publish --locked -p deskhawk-win
```

Wait 10 minutes.

```
cargo publish --locked -p deskhawk-mac
```

Wait 10 minutes.

```
cargo publish --locked -p deskhawk-linux
```

Wait 10 minutes.

```
cargo publish --locked -p deskhawk
```

- When crates.io answers that you have published too many new crates, the message names the time from which you can go on. Run the same command again then.
- When the first command stops half-way, the crates it has uploaded stay. Run it again without those.

### Check

```
cargo install deskhawk --locked
```

```
deskhawk --version
```

Then open <https://crates.io/crates/deskhawk>. The readme there must end with the line `mcp-name: io.github.zakky8/deskhawk`. Step 2 needs it.

### If something is wrong

A published version cannot be replaced. Correct the fault, raise the version and publish again. `cargo yank --version 0.2.0 deskhawk` keeps new builds from choosing a bad version; it deletes nothing. The owner of a crate can delete it on crates.io within 72 hours after it was first published.

## 2. MCP registry

The [official MCP registry](https://registry.modelcontextprotocol.io) reads `server.json` in the root folder of this repository. The file names the crate `deskhawk` 0.2.0 on crates.io and the argument `mcp`, so step 1 has to be done first. The registry is a preview: its documentation says that entries can be lost before the final version.

Get the publisher tool once. In PowerShell, in the root folder of this repository:

```powershell
$arch = if ([System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -eq "Arm64") { "arm64" } else { "amd64" }; Invoke-WebRequest -Uri "https://github.com/modelcontextprotocol/registry/releases/latest/download/mcp-publisher_windows_$arch.tar.gz" -OutFile "mcp-publisher.tar.gz"; tar xf mcp-publisher.tar.gz mcp-publisher.exe; rm mcp-publisher.tar.gz
```

Check the file, sign in, publish. The sign-in shows a code to enter at <https://github.com/login/device>. Sign in as `zakky8`: the name of the server starts with `io.github.zakky8/`, and only that account may use it.

```
./mcp-publisher validate
```

```
./mcp-publisher login github
```

```
./mcp-publisher publish
```

Look at the result:

```
curl.exe "https://registry.modelcontextprotocol.io/v0.1/servers?search=io.github.zakky8/deskhawk"
```

Delete `mcp-publisher.exe` when you are done, so that it does not get into a commit.

What to know before you publish:

- The registry takes packages from crates.io, npm, PyPI, NuGet and container registries, and MCPB bundles. It does not take a plain zip. A person who finds DeskHawk there therefore needs Rust and builds it. An MCPB bundle would need no Rust, but the release workflow does not build one.
- `server.json` says that DeskHawk is for Windows, because no person has used it on macOS or Linux.
- No real MCP app has been tried with DeskHawk yet ([MCP page](../mcp.md)).

## 3. winget

The manifests are in [packaging/winget](https://github.com/zakky8/deskhawk/tree/main/packaging/winget). The [page next to them](https://github.com/zakky8/deskhawk/blob/main/packaging/winget/README.md) has the commands to fill in the address and the hash, to validate, to try the package on your PC and to submit it.

The submission is one pull request to microsoft/winget-pkgs. Microsoft's checks install the package and scan it with several antivirus programs, and a moderator reads it. DeskHawk is not code-signed and sends keys and clicks to other apps, so a scan may stop it.

## 4. Say so

After each step, change the state in the table of [install.md](../install.md) to "Works today" and take the "Not yet" out of its section. The install part of the README does not name crates.io, winget or the MCP registry yet.

## For every later release

The version stands in nine places in the root `Cargo.toml` and in two in `server.json`. cargo stops with an error until the nine agree. For 0.3.0, for example:

```powershell
(Get-Content Cargo.toml -Raw).Replace('0.2.0', '0.3.0') | Set-Content Cargo.toml -NoNewline -Encoding ascii
(Get-Content server.json -Raw).Replace('"version": "0.2.0"', '"version": "0.3.0"') | Set-Content server.json -NoNewline -Encoding ascii
cargo metadata --format-version 1 | Out-Null
```

The last line brings `Cargo.lock` up to date. Then:

1. When `skills/deskhawk/SKILL.md` has changed, copy it: `cp skills/deskhawk/SKILL.md crates/cli/assets/SKILL.md`. A test fails when the two differ.
2. Raise the version before you push the tag. The release workflow takes the names of the archives from `Cargo.toml` and does not compare them with the tag. With the old number in `Cargo.toml`, the archives get the old name and the install scripts do not find them.
3. Update `bucket/deskhawk.json` after the release. The workflow that tests the installers starts at the release and tests Scoop with whatever the bucket names, so until then it tests the version before.
4. Publish all nine crates with one command. For crates that exist, crates.io allows 30 new versions at once.

   ```
   cargo publish --locked -p deskhawk-core -p deskhawk-scene -p deskhawk-capture -p deskhawk-input -p deskhawk-overlay -p deskhawk-win -p deskhawk-mac -p deskhawk-linux -p deskhawk
   ```

5. Run `./mcp-publisher login github` and `./mcp-publisher publish` again.
6. Follow "For the next version" on the winget page.

## The release build of 0.2.0

The release workflow was read, and its run for the tag `v0.2.0` was looked at on 2026-12-24. Nothing in it broke:

- No version is written in the workflow. The archives are `deskhawk-0.2.0-windows-x64.zip`, `deskhawk-0.2.0-macos-arm64.tar.gz`, `deskhawk-0.2.0-macos-x64.tar.gz` and `deskhawk-0.2.0-linux-x64.tar.gz`, the names that the install scripts and the Scoop bucket ask for. `SHA256SUMS.txt` lists all four, and GitHub holds a build attestation for each.
- The static C runtime for Windows ran on GitHub for the first time and worked. The three programs were taken from the public zip and looked at again: none asks for the Visual C++ runtime.

## Decisions

- **Nine crates and not one.** cargo publishes a crate only when everything it depends on is on crates.io. Putting all of it into one crate would have changed the source far beyond packaging.
- **Exact versions between the crates** (`=0.2.0`). The crates change together and do not keep their interfaces stable between releases.
- **A copy of the skill file and of the licences in the crates.** A package holds only files from its own folder. A test guards the copy of the skill file.
- **The pilot is not published.** `cargo install deskhawk` does not need it, and on Linux it needs the ALSA headers to build.
- **The crates.io version is 0.2.0,** the version that is already released. The program code is the same; only the packaging differs.
- **The winget values stay placeholders in the repository.** They were asked for as placeholders before 0.2.0 was out. The winget page has the block that fills them from the published release, and the values themselves.
- **The MCP entry points to crates.io,** because the registry takes none of the files that the release has.

Last updated: 2026-12-24
