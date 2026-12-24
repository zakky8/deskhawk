# deskhawk-scene

What the backends for Windows, macOS and Linux share: the scene model with its refs, the timeline of changes, the ranking of search results, key names, and the rules for `open`, `paste`, `set`, drags and held keys. It has no operating-system code.

This crate is a part of [DeskHawk](https://github.com/zakky8/deskhawk), a command line tool that lets AI agents see and use desktop apps as text. If you want to use DeskHawk, you do not need this crate: [Install](https://zakky8.github.io/deskhawk/install.html) says how to get the program.

Its types and functions can change in every release, also in a patch release. If you build on it, ask for one exact version.

## Licence

MIT OR Apache-2.0, at your option.
