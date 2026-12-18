"""Package the release programs for one target into dist/.

Usage: package.py TARGET NAME

TARGET is the Rust target triple the programs were built for, and NAME is the
label used in the archive name, for example `windows-x64`. The archive holds
the programs, the README, the changelog, both licences and the licence notices
of every package that is linked into the programs.
"""

import collections
import json
import os
import subprocess
import sys
import tarfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
LICENCE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")
DOCS = ["README.md", "CHANGELOG.md", "LICENSE-MIT", "LICENSE-APACHE"]


def metadata(target):
    out = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        cwd=ROOT,
    )
    return json.loads(out)


def linked_packages(md, roots):
    """Third-party packages reachable from `roots` through normal dependencies."""
    packages = {p["id"]: p for p in md["packages"]}
    nodes = {n["id"]: n for n in md["resolve"]["nodes"]}

    def is_proc_macro(package):
        return any("proc-macro" in t["kind"] for t in package["targets"])

    seen = set()
    stack = [i for i, p in packages.items() if p["name"] in roots]
    while stack:
        i = stack.pop()
        if i in seen:
            continue
        seen.add(i)
        for dep in nodes[i]["deps"]:
            if not any(k["kind"] is None for k in dep["dep_kinds"]):
                continue
            if is_proc_macro(packages[dep["pkg"]]):
                continue
            stack.append(dep["pkg"])
    third = [packages[i] for i in seen if packages[i]["source"] is not None]
    return sorted(third, key=lambda p: (p["name"].lower(), p["version"]))


def notices(third):
    parts = [
        "Third-party notices",
        "===================",
        "",
        "The DeskHawk programs in this archive contain code from the packages below.",
        "Each entry gives the package, its version, its licence and its source,",
        "followed by the licence files that the package ships.",
        "",
    ]
    for p in third:
        source = p.get("repository") or "https://crates.io/crates/" + p["name"]
        parts += ["-" * 78, "%s %s" % (p["name"], p["version"]),
                  "Licence: %s" % (p.get("license") or "(see files)"), "Source: %s" % source, ""]
        folder = os.path.dirname(p["manifest_path"])
        files = sorted(
            f for f in os.listdir(folder)
            if os.path.isfile(os.path.join(folder, f)) and f.upper().startswith(LICENCE_PREFIXES)
        )
        if not files:
            parts += ["(This package ships no licence file. See its source for the licence text.)", ""]
        for f in files:
            with open(os.path.join(folder, f), encoding="utf-8", errors="replace") as handle:
                parts += ["--- %s ---" % f, handle.read().strip(), ""]
    return "\n".join(parts) + "\n"


def main():
    target, name = sys.argv[1], sys.argv[2]
    windows = "windows" in target
    exe = ".exe" if windows else ""
    programs = ["deskhawk", "deskhawk-pilot"] + (["deskhawk-fixture"] if windows else [])
    release = os.path.join(ROOT, "target", target, "release")
    programs = [p for p in programs if os.path.isfile(os.path.join(release, p + exe))]
    if "deskhawk" not in programs:
        sys.exit("deskhawk was not built for " + target)

    md = metadata(target)
    version = next(p["version"] for p in md["packages"] if p["name"] == "deskhawk")
    third = linked_packages(md, set(programs))
    counts = collections.Counter(p.get("license") or "(none stated)" for p in third)

    folder = "deskhawk-%s-%s" % (version, name)
    dist = os.path.join(ROOT, "dist")
    os.makedirs(dist, exist_ok=True)
    entries = [(os.path.join(release, p + exe), p + exe, True) for p in programs]
    entries += [(os.path.join(ROOT, d), d, False) for d in DOCS]
    notice_bytes = notices(third).encode("utf-8")

    if windows:
        path = os.path.join(dist, folder + ".zip")
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
            for src, dst, _ in entries:
                z.write(src, folder + "/" + dst)
            z.writestr(folder + "/THIRD-PARTY-NOTICES.txt", notice_bytes)
    else:
        path = os.path.join(dist, folder + ".tar.gz")
        with tarfile.open(path, "w:gz") as t:
            for src, dst, program in entries:
                info = t.gettarinfo(src, folder + "/" + dst)
                info.mode = 0o755 if program else 0o644
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                with open(src, "rb") as handle:
                    t.addfile(info, handle)
            notice_path = os.path.join(dist, "THIRD-PARTY-NOTICES-%s.txt" % name)
            with open(notice_path, "wb") as handle:
                handle.write(notice_bytes)
            info = t.gettarinfo(notice_path, folder + "/THIRD-PARTY-NOTICES.txt")
            info.mode = 0o644
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            with open(notice_path, "rb") as handle:
                t.addfile(info, handle)
            os.remove(notice_path)

    print("%s: %d bytes, programs: %s" % (os.path.basename(path), os.path.getsize(path), ", ".join(programs)))
    print("%d third-party packages" % len(third))
    for licence, n in sorted(counts.items(), key=lambda kv: -kv[1]):
        print("  %3d  %s" % (n, licence))


if __name__ == "__main__":
    main()
