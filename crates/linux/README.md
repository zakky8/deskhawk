# deskhawk-linux

The Linux backend of DeskHawk, built on AT-SPI over D-Bus, with real input and pictures on X11. It has run only in CI and on virtual displays. No person has reported using it on their own desktop. On other systems `start` returns `Unsupported`.

This crate is a part of [DeskHawk](https://github.com/zakky8/deskhawk), a command line tool that lets AI agents see and use desktop apps as text. To use DeskHawk, install the program from the crate [`deskhawk`](https://crates.io/crates/deskhawk) or in [another way](https://zakky8.github.io/deskhawk/install.html).

It is published because the program needs it. Its types and functions can change in every release, also in a patch release, so ask for one exact version if you build on it.

## Licence

MIT OR Apache-2.0, at your option.
