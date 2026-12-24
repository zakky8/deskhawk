"""Fail when a program or crate takes in a package that nobody wrote down.

usage: check_deps.py [--target TRIPLE]

`deskhawk` has no network code and no sound, and the assistant's core,
`deskhawk-assist`, has neither. This check asks cargo for every package that
goes into the two, build scripts included, with their default features, and
compares the names with the lists below. A new package fails until a person
has looked at it and written its name here. A few names fail even when they
are written down. It sees names only: network code on the standard library,
or a new feature of a package in the list, does not show here.

It asks for the system it runs on; --target asks for another one that has
lists here. It builds nothing and needs no package of its own.

Exit code: 0 when every package is known, 1 when one is not, 2 when cargo
fails or names nothing, or there is no list for that system (2 also when both
happen).
"""

import argparse
import os
import platform
import subprocess
import sys

WINDOWS = "x86_64-pc-windows-msvc"
LINUX = "x86_64-unknown-linux-gnu"
MACOS = "aarch64-apple-darwin"
MACOS_INTEL = "x86_64-apple-darwin"

# Network and sound. They belong to deskhawk-pilot alone.
NEVER = ("ureq", "rustls", "tokio-tungstenite", "cpal")

# What `deskhawk` needs on a Mac, whichever processor it has.
MAC_PROGRAM = """
    block2 deskhawk-mac libc objc2 objc2-app-kit objc2-application-services
    objc2-core-foundation objc2-core-graphics objc2-encode objc2-foundation
    objc2-screen-capture-kit
"""

# What the assistant's core needs on every system.
ASSIST = """
    deskhawk-assist deskhawk-core itoa memchr proc-macro2 quote serde
    serde_core serde_derive serde_json syn unicode-ident zmij
"""

# What `deskhawk` needs on every system.
PROGRAM = """
    adler2 base64 bitflags cfg-if crc32fast deskhawk deskhawk-capture
    deskhawk-core deskhawk-overlay deskhawk-scene fdeflate flate2 itoa memchr
    miniz_oxide png proc-macro2 quote serde serde_core serde_derive serde_json
    simd-adler32 syn unicode-ident zmij
"""

KNOWN = {
    "deskhawk": {
        WINDOWS: PROGRAM + """
            deskhawk-input deskhawk-win windows windows-collections
            windows-core windows-future windows-implement windows-interface
            windows-link windows-numerics windows-reference windows-result
            windows-strings windows-threading windows-time
        """,
        LINUX: PROGRAM + """
            async-broadcast async-channel async-executor async-io async-lock
            async-process async-recursion async-signal async-task async-trait
            atomic-waker atspi atspi-common autocfg blocking concurrent-queue
            crossbeam-utils deskhawk-linux endi enumflags2 enumflags2_derive
            equivalent errno event-listener event-listener-strategy fastrand
            futures-core futures-io futures-lite gethostname hashbrown hex
            indexmap libc linux-raw-sys ordered-stream parking
            pin-project-lite piper polling proc-macro-crate rustix serde_repr
            signal-hook-registry slab static_assertions toml_datetime
            toml_edit toml_parser tracing tracing-attributes tracing-core uuid
            winnow x11rb x11rb-protocol zbus zbus-lockstep
            zbus-lockstep-macros zbus_macros zbus_names zbus_xml zcheapstr
            zvariant zvariant_derive zvariant_utils
        """,
        MACOS: PROGRAM + MAC_PROGRAM,
        MACOS_INTEL: PROGRAM + MAC_PROGRAM,
    },
    "deskhawk-assist": {
        WINDOWS: ASSIST,
        LINUX: ASSIST,
        MACOS: ASSIST,
        MACOS_INTEL: ASSIST,
    },
}

HERE = {"Windows": WINDOWS, "Linux": LINUX, "Darwin": MACOS}
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")


class NoTree(Exception):
    pass


def packages(crate, target):
    """The names of all packages that go into `crate` on `target`."""
    command = [
        # Cargo names itself in CARGO for the programs it starts.
        os.environ.get("CARGO") or "cargo",
        "tree", "--locked", "-p", crate, "--target", target,
        "-e", "normal,build", "--prefix", "none",
    ]
    try:
        done = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8")
    except (OSError, UnicodeDecodeError) as e:
        raise NoTree("cargo cannot be asked: %s" % e) from None
    if done.returncode != 0:
        raise NoTree("cargo tree ended with %d" % done.returncode)
    names = {line.split()[0] for line in done.stdout.splitlines() if line.strip()}
    if crate not in names:
        raise NoTree("cargo tree did not name the crate itself")
    return names


def main(arguments):
    parser = argparse.ArgumentParser(description="Compare the packages with the written lists.")
    parser.add_argument("--target", default=HERE.get(platform.system()))
    target = parser.parse_args(arguments).target
    code = 0
    for crate, lists in KNOWN.items():
        if target not in lists:
            print("%s: there is no list for the system %s" % (crate, target))
            code = 2
            continue
        try:
            names = packages(crate, target)
        except NoTree as e:
            print("%s, %s: %s" % (crate, target, e))
            code = 2
            continue
        never = sorted(names.intersection(NEVER))
        unknown = sorted(names.difference(lists[target].split(), NEVER))
        if never:
            print("%s, %s: FAILED, must never be here: %s" % (crate, target, ", ".join(never)))
        if unknown:
            print("%s, %s: FAILED, not in the list: %s" % (crate, target, ", ".join(unknown)))
        if never or unknown:
            code = max(code, 1)
        else:
            print("%s, %s: ok, %d packages, all in the list" % (crate, target, len(names)))
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
