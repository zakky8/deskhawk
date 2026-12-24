# The entry for the MCP registry

The [official MCP registry](https://registry.modelcontextprotocol.io) is a public list of MCP servers that apps and other lists read. `server.json` is the entry for DeskHawk's server, `deskhawk mcp`. **DeskHawk is not in the registry.** Only the owner can publish the entry.

The registry is a preview. Its documentation says that entries can be lost before the final version.

## Which route

The registry takes no plain zip. There are two routes without a package registry, and `server.json` uses the first.

| | Website only | A `.mcpb` file |
|---|---|---|
| What a person gets | A link to the [MCP page](https://zakky8.github.io/deskhawk/mcp.html), which says how to install DeskHawk and set up the app | An app that supports such files installs the server from the entry |
| What it needs | `websiteUrl` with an HTTPS address. No `packages` | A `.mcpb` file in a GitHub release of this repository, and its SHA-256 in `server.json` |
| Ready | Yes | No. No release has such a file, and the release workflow does not build one |

**Website only fits now.** A `.mcpb` file is a zip with a `manifest.json` (name, version, description, author, server) and the program. It should wait for two things: a release that builds it, and a test of `deskhawk mcp` in a real MCP app, which nobody has done yet. The entry would then get this block, with the real hash in it:

```json
"packages": [
  {
    "registryType": "mcpb",
    "identifier": "https://github.com/zakky8/deskhawk/releases/download/vVERSION/deskhawk-VERSION-windows-x64.mcpb",
    "version": "VERSION",
    "fileSha256": "SHA-256 OF THE FILE",
    "transport": { "type": "stdio" }
  }
]
```

The registry checks that the address is a release file on GitHub or GitLab, that it answers, and that the hash is there. It does not compare the hash; the apps do. The arguments that start the server (`mcp`) belong in the `manifest.json` of the `.mcpb` file.

If the crates are published one day, `registryType` `cargo` is a third route. It needs Rust on the PC of the person.

## What the owner does by hand

1. Get the tool `mcp-publisher` as the [quickstart](https://modelcontextprotocol.io/registry/quickstart) says.
2. Sign in. The command shows a code to enter at <https://github.com/login/device>.

   ```
   mcp-publisher login github
   ```

   Use the account `zakky8`. The sign-in is the check of the name: only that account may publish names that begin with `io.github.zakky8/`. A name after a domain, such as `com.example/deskhawk`, would need a DNS record or a file on that domain instead.
3. Publish.

   ```
   mcp-publisher publish packaging/mcp-registry/server.json
   ```

4. Sign out with `mcp-publisher logout`.

The registry has [terms of service](https://modelcontextprotocol.io/registry/terms-of-service). Among them: you must be 18 or older, and the texts of the entry go into the public domain (CC0).

## For a new version

Change `version` in `server.json` and publish again. A published version can never be changed, only hidden, so read the file first. To correct a text without a new release, a number such as `0.2.2-1` is allowed, but it counts as older than `0.2.2`.

## What was checked

On 2026-12-24: `server.json` is valid against the published schema of 2025-12-11, which was the current one. The registry's own validation code, run offline, accepts it and finds the setup text on the MCP page. No entry with `deskhawk` in its name was in the registry. Nothing was sent to it. `mcp-publisher validate` was not used, because it sends the file to the registry.
