# Publishing on crates.io

This page is for the owner of the project. Nothing has been published: `cargo install deskhawk` does not work today.

## Do not publish 0.2.1 from `main`

The code on `main` is not the code of release 0.2.1, but it still has that number. A version on crates.io can never be replaced. Raise the version first, make the release, then publish from the commit of its tag.

## Which crates, in which order

`cargo install deskhawk` needs nine crates. Each can go up only after those it needs.

| Order | Crate | Needs first | Files | Compressed |
|---|---|---|---|---|
| 1 | `deskhawk-core` | None | 20 | 114 KiB |
| 2 | `deskhawk-scene` | core | 17 | 66 KiB |
| 3 | `deskhawk-capture` | core | 18 | 59 KiB |
| 4 | `deskhawk-overlay` | core | 198 | 447 KiB |
| 5 | `deskhawk-input` | core, scene | 16 | 50 KiB |
| 6 | `deskhawk-win` | core, scene, capture, input | 25 | 150 KiB |
| 7 | `deskhawk-mac` | core, scene, capture | 45 | 191 KiB |
| 8 | `deskhawk-linux` | core, scene, capture | 47 | 242 KiB |
| 9 | `deskhawk` | core, scene, overlay, win, mac, linux | 49 | 508 KiB |

The limit of crates.io is 10 MB for each. `deskhawk-pilot` and `deskhawk-fixture` are never published; cargo refuses them.

All eleven names were free on 2026-12-24. The first to publish a name owns it. Publishing an empty crate only to keep a name is against the rules of crates.io.

## Rehearse

This packs the nine crates, builds each one from its package and stops before the upload. It needs no account.

```
cargo publish --dry-run --locked -p deskhawk-core -p deskhawk-scene -p deskhawk-capture -p deskhawk-overlay -p deskhawk-input -p deskhawk-win -p deskhawk-mac -p deskhawk-linux -p deskhawk
```

It must end with `aborting upload due to dry run` for `deskhawk`. The warnings about tests and examples that are not included are expected. A rehearsal of one crate alone works only for `deskhawk-core` until the crates it needs are on crates.io.

## Publish

Only the owner can do this. It needs an account on <https://crates.io> (sign in with GitHub), an e-mail address confirmed there, and a token with the scopes `publish-new` and `publish-update`. `cargo login` asks for the token; do not write it into the command.

1. crates.io takes five new crates at once from one account, then one more every 10 minutes. So publish five first:

   ```
   cargo publish --locked -p deskhawk-core -p deskhawk-scene -p deskhawk-capture -p deskhawk-overlay -p deskhawk-input
   ```

2. Then `deskhawk-win`, `deskhawk-mac`, `deskhawk-linux` and `deskhawk`, one command each, 10 minutes apart:

   ```
   cargo publish --locked -p deskhawk-win
   ```

3. Check it with `cargo install deskhawk --locked` and `deskhawk --version`.

When a command stops half-way, the crates it has uploaded stay. Run it again without those. For later versions one command with all nine works, because crates.io allows 30 updates at once.

A bad version can be hidden from new builds with `cargo yank`, which deletes nothing. A crate can be deleted within 72 hours after it was first published, and later only if few people use it and no other crate needs it.

## For every new version

- The version stands in nine places in the root `Cargo.toml`: once under `[workspace.package]` and once for each of the eight crates that others need. cargo stops with an error until they agree.
- When `skills/deskhawk/SKILL.md` changes, copy it to `crates/cli/assets/SKILL.md`. A test fails when the two differ.
- Leave the line `mcp-name: io.github.zakky8/deskhawk` in `crates/cli/README.md`. The MCP registry looks for it if DeskHawk is ever listed there as a crate, and a published version cannot get it afterwards.

## What was checked

On 2026-12-24, on Linux: the rehearsal above ended without an error, and the packages were also checked by the compiler for Windows and macOS, without making a program there. `cargo install` from crates.io itself cannot be tried before the crates are there.
