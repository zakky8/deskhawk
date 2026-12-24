"""Make a record of what `deskhawk` does for agent programs, on this machine.

usage: agent_records.py OUT_FILE [--program PATH]
       agent_records.py records/agents-linux.md
       agent_records.py --dry-run

Run it from a checkout. It builds DeskHawk (or takes PATH), installs the two
official test clients into a temporary folder, runs four parts and writes every
command with its whole output to OUT_FILE:

- `deskhawk skill --install WORD` for every word it takes, each time with a
  fresh home folder: which files it writes, against the folder that the
  program's own documentation names.
- The MCP Inspector in its command line mode against `deskhawk mcp`.
- The client of the official MCP Python SDK against `deskhawk mcp`, and then
  mcp_conformance.py.
- Two engine hosts with two state folders: `status`, `stop` and `resume` from
  each, every answer and exit code held against the one that is right.

It only ever starts the pretend desktop (`--fake`), and stops no engine that is
in use. Every command of the four parts gets an environment made for it, with a
home folder of its own. Of yours it is handed only the folder of Node.js on PATH.

The installs of the two clients get an environment made for them too: PATH, a
language, and new folders for home, caches and temporary files. npm and pip are
told to use no settings file of yours, and so is the `npx` that calls the
Inspector; only a file `npmrc` inside npm's own folder cannot be turned off. Of
your variables the installs are handed only those in PASSED_ON, for a network
with a proxy or a certificate of its own; a proxy's address that has a sign-in
in it is left out. Nothing that is installed or run can read from your terminal.

What still runs with your own environment and home folder: `cargo build`, when
no PATH is given, and the questions for the commit and for the versions of
cargo, Node.js, npm and DeskHawk.

The two clients and every package that they need are locked, each to one version
and the checksums of its files, in the folder agent_records_lock:
package-lock.json for the Inspector (`npm ci`), requirements.txt for the
Python client (`pip --require-hashes`). A file with another checksum is refused.
npm runs no install script of a package, and pip takes only wheels, so no code of
a package runs while it is installed. Not locked: Node.js, npm, Python and the
pip that comes with it. To test another version, change package.json or
requirements.txt there and make the lock again (`npm install
--package-lock-only`; the command at the top of requirements.txt). What is
installed is then run, as you, by the parts. Your other variables and the place
of your home folder are not handed to it, but that is no sandbox: code that runs
as you can still read the files in your real home folder and, on Linux, the
variables of your other processes.

--dry-run prints the commands of the installs and the names of the variables
they get, never the value of one, and runs nothing. Run by hand on Linux or macOS; no
workflow runs it. Its tests are in agent_records_tests.py.

It needs cargo, Node.js 22.23.4 or newer with npm, Python 3.11 or newer, and
the network for the build and the two installs. After the build it takes less
than a minute.

Exit code: 0 when every part ran and nothing differed from what is expected, 1
when something did (the record says what), 2 when it could not run to its end,
for instance when the build or an install failed. OUT_FILE is then not written.
A difference that KNOWN names is printed and in the record, and counts as
expected.
"""

import argparse
import asyncio
import datetime
import hashlib
import json
import os
import platform
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import traceback
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SKILL = REPO / "skills" / "deskhawk" / "SKILL.md"
LOCKS = REPO / ".github" / "scripts" / "agent_records_lock"
PATIENCE = 60

# Where each program's own documentation says that it reads a personal skill
# and its standing instructions, read by hand on 2026-12-24; this script does
# not read the pages again. "~" is the home folder, and "$X" the variable with
# which the program lets a person move its folder. A row: what it is about, the
# place, the address, and the words there without the marks of bold text and
# links.
CODEX_SOURCE = (
    "https://github.com/openai/codex/blob/1c48bf80c58773e3fd012667fa450b66cd5092c0/codex-rs/"
)
DOCS = {
    "claude": [
        (
            "skill",
            "~/.claude/skills",
            "https://code.claude.com/docs/en/skills",
            "Personal | `~/.claude/skills/<skill-name>/SKILL.md` | All your projects on this machine",
        ),
        (
            "instructions",
            "$CLAUDE_CONFIG_DIR/CLAUDE.md",
            "https://code.claude.com/docs/en/memory",
            "`~/.claude/CLAUDE.md`, or `CLAUDE.md` in the directory you set as `CLAUDE_CONFIG_DIR`",
        ),
    ],
    "codex": [
        (
            "skill",
            "~/.agents/skills",
            CODEX_SOURCE + "ext/skills/src/host_roots.rs#L162",
            "home_dir.join(AGENTS_DIR_NAME).join(SKILLS_DIR_NAME)",
        ),
        (
            "instructions",
            "$CODEX_HOME/AGENTS.md",
            CODEX_SOURCE + "codex-home/src/instructions/mod.rs",
            "Loads user instructions from a Codex home directory.",
        ),
    ],
    "gemini": [
        (
            "skill",
            "$GEMINI_CLI_HOME/.gemini/skills",
            "https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/skills.md",
            "User skills: Located in `~/.gemini/skills/` or the `~/.agents/skills/` alias.",
        ),
        (
            "instructions",
            "$GEMINI_CLI_HOME/.gemini/GEMINI.md",
            "https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/gemini-md.md",
            "Location: `~/.gemini/GEMINI.md` (in your user home directory).",
        ),
    ],
    "copilot": [
        (
            "skill",
            "$COPILOT_HOME/skills",
            "https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference",
            "for example, `~/.copilot/skills/my-skill/SKILL.md`. Personal skills are available in "
            "all your sessions.",
        ),
        (
            "instructions",
            "$COPILOT_HOME/copilot-instructions.md",
            "https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference",
            "`copilot-instructions.md` | File | Personal custom instructions (applied to all sessions)",
        ),
    ],
    "agents": [
        (
            "skill",
            "~/.agents/skills",
            "https://github.com/aaif-goose/goose/blob/main/documentation/docs/guides/context-engineering/using-skills.md",
            "a global skill called `code-review` goes in `~/.agents/skills/code-review/SKILL.md`",
        ),
        (
            "skill",
            "~/.agents/skills",
            "https://github.com/zed-industries/zed/blob/main/docs/src/ai/skills.md",
            "copy the skill's folder into `~/.agents/skills/` for global use",
        ),
        (
            "skill",
            "~/.agents/skills",
            "https://github.com/anomalyco/opencode/blob/dev/services/site/src/docs/content/skills.mdx",
            "Global compatibility | `~/.claude/skills`, `~/.agents/skills`",
        ),
        (
            "skill",
            "~/.agents/skills",
            "https://github.com/QwenLM/qwen-code/blob/main/docs/users/features/skills.md",
            "Qwen Code also reads personal Skills from `~/.agents/skills/`.",
        ),
    ],
}
# Each of those variables: what it stands for when it is not set, and where the
# program's documentation says what it moves.
OWN_VARIABLE = {
    "claude": ("CLAUDE_CONFIG_DIR", "~/.claude", *DOCS["claude"][1][2:]),
    "codex": (
        "CODEX_HOME",
        "~/.codex",
        CODEX_SOURCE + "codex-home/src/instructions/mod.rs",
        "Creates a provider rooted at the supplied absolute Codex home directory.",
    ),
    "gemini": (
        "GEMINI_CLI_HOME",
        "~",
        "https://github.com/google-gemini/gemini-cli/blob/main/docs/reference/configuration.md",
        "The CLI will create a `.gemini` folder inside this directory.",
    ),
    "copilot": (
        "COPILOT_HOME",
        "~/.copilot",
        "https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference",
        "`COPILOT_HOME` replaces the entire `~/.copilot` path.",
    ),
}

# Comparisons that are known not to match: the word, what it is about, the
# program's variable that is set, and where the file is written all the same.
# They are named in the record and do not make the run fail. Any other place
# does.
KNOWN = {
    ("claude", "instructions", "CLAUDE_CONFIG_DIR", "~/.claude/CLAUDE.md"): (
        "`--install claude --prefer` does not follow `CLAUDE_CONFIG_DIR`"
    ),
}

# Each tool with input that is right. "REF" is a ref that `find` returned.
# `limit` and `stop` come last: they hold for every call after them.
CALLS = [
    ("windows", {}),
    ("see", {}),
    ("find", {"query": "Add", "role": "button"}),
    ("act", {"steps": [{"invoke": "REF"}]}),
    ("wait", {"until": {"window": "Fake Editor"}, "timeout_ms": 1000}),
    ("look", {"target": "screen"}),
    ("apps", {"text": "fake"}),
    ("status", {}),
    ("clipboard", {}),
    ("limit", {"apps": ["fakeedit"]}),
    ("stop", {"reason": "test"}),
]
# Nobody can be asked on the pretend desktop, so the answer has to be a No.
REFUSED = {"clipboard"}


class Record:
    """The text of the record, and the commands that go into it."""

    def __init__(self, work):
        self.work = Path(work)
        self.lines = []
        self.odd = []
        self.known = []

    def say(self, *lines):
        self.lines.extend(lines)

    def clean(self, text):
        """The text without the names of this machine's folders, and in plain dashes."""
        for folder, name in [(self.work, "$WORK"), (REPO, "$REPO")]:
            text = text.replace(str(folder), name)
        text = re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]", "", text)
        return text.replace("\u2014", "[long dash]").replace("\r\n", "\n").replace("\r", "\n")

    def block(self, text, kind=""):
        text = self.clean(text).rstrip("\n")
        fence = "```"
        while fence in text:
            fence += "`"
        self.say(fence + kind, *(line.rstrip() for line in text.split("\n")), fence, "")

    def env(self, extra):
        """What a command gets: nothing of this shell but where programs are."""
        node = os.path.dirname(shutil.which("node") or "/usr/bin/node")
        home = self.work / "home"
        home.mkdir(exist_ok=True)
        path = os.pathsep.join([str(self.work / "bin"), node, "/usr/bin", "/bin"])
        return {"HOME": str(home), "PATH": path, "LANG": "C.UTF-8", **extra}

    def run(self, args, env=None, cwd=None, quiet_stdout=False, timeout=PATIENCE, also=None):
        """Run a command, write it and its whole output down, and return both.

        The variables in `also` are not written down here: the caller does.
        """
        env = {k: str(v) for k, v in (env or {}).items()}
        try:
            done = subprocess.run(
                args,
                env=self.env({**(also or {}), **env}),
                cwd=cwd or self.work,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT if not quiet_stdout else subprocess.PIPE,
                text=True,
                errors="replace",
                timeout=timeout,
            )
            out, code = done.stdout, done.returncode
            if quiet_stdout:
                out = done.stderr
        except subprocess.TimeoutExpired as late:
            out = (late.stdout or b"").decode(errors="replace")
            code = f"none, ended after {timeout} seconds"
        shown = " ".join([f"{k}={v}" for k, v in env.items()] + [shlex.join(map(str, args))])
        if quiet_stdout:
            shown += " > /dev/null"
        self.block(f"$ {shown}\n{out.rstrip()}\n[exit code {code}]".replace("\n\n[exit", "\n[exit"))
        return out, code

    def expect(self, what, good, seen=""):
        if not good:
            self.odd.append(f"{what}: {self.clean(str(seen))[:300]}")
            self.say(f"**Not as expected:** {what}", "")

    def table(self, head, rows):
        cell = lambda value: self.clean(str(value)).replace("|", "\\|").replace("\n", " ")
        self.say("| " + " | ".join(head) + " |", "|" + "---|" * len(head))
        self.say(*("| " + " | ".join(map(cell, row)) + " |" for row in rows), "")


# ------------------------------------------------------------------ the skill


def words_of_install():
    """The words that `--install` takes, as the program's source lists them."""
    source = (REPO / "crates" / "cli" / "src" / "skill.rs").read_text(encoding="utf-8")
    listed = re.search(r'INSTALL_WORDS: &str = "([^"]+)"', source).group(1)
    return re.split(r", | or ", listed)


def files_under(folder):
    return sorted(p for p in Path(folder).rglob("*") if p.is_file())


def show_files(record, folder):
    """Each file with its size and its first lines."""
    found = files_under(folder)
    if not found:
        record.block(f"no file under {folder}")
    for path in found:
        data = path.read_bytes()
        same = ", the same bytes as skills/deskhawk/SKILL.md" if data == SKILL.read_bytes() else ""
        head = "\n".join(line[:160] for line in data.decode("utf-8").split("\n")[:4])
        record.block(f"{path} ({len(data)} bytes{same}), its first lines:\n{head}")
    return found


def place(documented, word, home, moved):
    """The documented place as a path, with `moved` as the program's variable."""
    if word in OWN_VARIABLE:
        name, default, *_ = OWN_VARIABLE[word]
        documented = documented.replace(f"${name}", str(moved) if moved else default)
    return Path(documented.replace("~", str(home), 1))


def known_difference(word, kind, variable, home, wrote):
    """What KNOWN says of a file that was written to `wrote`, if anything."""
    for (its_word, its_kind, its_variable, there), what in KNOWN.items():
        if (word, kind, variable) == (its_word, its_kind, its_variable):
            if wrote == Path(there.replace("~", str(home), 1)):
                return what
    return None


def part_skill(record):
    record.say("## `deskhawk skill --install`", "")
    record.say(
        "Every run has a fresh `HOME`. The runs with the program's own variable for its folder have "
        "a second fresh folder that this variable names. No other variable for a folder is set. The "
        "files listed are all the files under both folders afterwards.",
        "",
    )
    words = words_of_install()
    rows, installs, refusals, matches = [], 0, 0, 0
    for word in words:
        record.say(f"### `{word}`", "")
        own = OWN_VARIABLE.get(word, [None])[0]
        # Without --prefer, with it, and with it and the program's variable.
        for case, variable in [("plain", None), ("prefer", None), ("moved", own)]:
            if case == "moved" and not own:
                continue
            base = record.work / "skill" / f"{word}-{case}"
            home, moved = base / "home", base / "own" if variable else None
            home.mkdir(parents=True)
            env = {"HOME": home}
            if variable:
                moved.mkdir()
                env[variable] = moved
            prefer = [] if case == "plain" else ["--prefer"]
            _, code = record.run(["deskhawk", "skill", "--install", word, *prefer], env, cwd=home)
            found = show_files(record, base)
            if prefer and not own:
                refusals += code == 2
                record.expect(f"--prefer is refused for {word}", code == 2 and not found, code)
                rows.append([f"`{word}` with `--prefer`", "refused, no file", "", "", ""])
                continue
            installs += code == 0
            record.expect(f"{word}, {case}: exit code 0", code == 0, code)
            for kind, documented, address, quote in DOCS[word]:
                if kind == "instructions" and not prefer:
                    continue
                if variable and variable in documented:
                    address, quote = OWN_VARIABLE[word][2:]
                wanted = place(documented, word, home, moved)
                if kind == "skill":
                    wanted = wanted / "deskhawk" / "SKILL.md"
                wrote = next((p for p in found if p.name == wanted.name), None)
                match = wrote == wanted
                matches += match
                run = f"`{word}`" + (" with `--prefer`" if prefer else "")
                known = known_difference(word, kind, variable, home, wrote)
                if match:
                    verdict = "match"
                elif known:
                    verdict = "**no match**, known"
                    record.known.append(known)
                else:
                    verdict = "**no match**"
                    record.expect(f"{word}, {case}: the documented place of the {kind}", False, wrote)
                rows.append(
                    [
                        run + (f" and `{variable}`" if variable else ""),
                        f"{kind}: `{wrote}`",
                        f"`{wanted}`",
                        f'{address} "{quote}"',
                        verdict,
                    ]
                )
    record.say("### Against the documentation", "")
    record.say(
        "The addresses were read by hand on 2026-12-24; those on GitHub and docs.github.com in the "
        "repositories the sites are built from. Marks of bold text and links are left out of the "
        "words. Codex's documentation site could not be reached from the machine of that day, so "
        "its rows quote the source of the program itself. Claude Code's page on skills names no "
        "variable that moves the folder of the skills.",
        "",
    )
    record.table(["Run", "Written", "Documented place", "Where, and the words there", ""], rows)
    compared = sum(1 for row in rows if row[4])
    return (
        f"{len(words)} words ({', '.join(words)}): {installs} installs with exit code 0, "
        f"{refusals} refused (`--prefer` with agents); {matches} of {compared} comparisons with a "
        "documented place match"
    )


# ---------------------------------------------------------- the engine's host


class Host:
    """An engine host of the pretend desktop with folders of its own."""

    def __init__(self, record, name, pipe=True):
        base = record.work / "hosts" / name
        self.record = record
        self.name = name
        self.state = base / "state"
        base.mkdir(parents=True, exist_ok=True)
        # Never start an engine by itself: that one would be real.
        self.env = {"DESKHAWK_STATE_DIR": self.state, "DESKHAWK_NO_AUTOSTART": "1"}
        if pipe:
            self.env["DESKHAWK_PIPE"] = f"records-{name}-{os.getpid()}"
        self.process = None

    def ask(self, *args):
        """Run a command quietly, for its exit code alone."""
        env = self.record.env({k: str(v) for k, v in self.env.items()})
        command = ["deskhawk", "--fake", *args]
        return subprocess.run(command, env=env, stdin=subprocess.DEVNULL, capture_output=True).returncode

    def start(self):
        env = {k: str(v) for k, v in self.env.items()}
        shown = " ".join([f"{k}={v}" for k, v in env.items()] + ["deskhawk --fake serve &"])
        self.process = subprocess.Popen(
            ["deskhawk", "--fake", "serve"],
            env=self.record.env(env),
            cwd=self.record.work,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        until = time.monotonic() + PATIENCE
        while self.ask("status") != 0:
            if self.process.poll() is not None or time.monotonic() > until:
                raise RuntimeError("the pretend engine host did not start")
            time.sleep(0.05)
        self.record.block(f"$ {shown}\n[runs as process {self.process.pid}]")

    def run(self, *args):
        return self.record.run(["deskhawk", "--fake", *args], self.env)

    def shut_down(self):
        """End the host as a person would, and hold that against the record."""
        done = self.run("serve", "--shutdown")
        try:
            code = self.process.wait(10)
        except subprocess.TimeoutExpired:
            code = "none, it still runs after 10 seconds"
        self.record.expect(f"host {self.name}: `serve --shutdown` ends it", (done[1], code) == (0, 0), code)

    def end(self):
        if self.process and self.process.poll() is None:
            self.ask("serve", "--shutdown")
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()


# -------------------------------------------------------- the two MCP clients


def ref_in(text):
    return (re.search(r"\be\d+\b", text) or ["e1"])[0]


def with_ref(arguments, ref):
    return json.loads(json.dumps(arguments).replace('"REF"', json.dumps(ref)))


def counted(record, who, listed, results):
    good = [name for name, error in results if not error]
    refused = [name for name, error in results if error]
    record.expect(f"{who}: every tool is called", sorted(listed) == sorted(n for n, _ in results), listed)
    record.expect(f"{who}: only {sorted(REFUSED)} is refused", set(refused) == REFUSED, refused)
    line = (
        f"{len(listed)} tools listed, {len(results)} calls made, {len(good)} answered without an "
        f"error, {len(refused)} with one ({', '.join(refused) or 'none'})"
    )
    record.say(f"**Count:** {line}.", "")
    return line


def npm_settings(base):
    """What tells npm and npx to use nothing from outside `base`."""
    return {
        "NPM_CONFIG_CACHE": str(base / "cache" / "npm"),
        # Two files that are never made: no settings from outside.
        "NPM_CONFIG_USERCONFIG": str(base / "npmrc-user"),
        "NPM_CONFIG_GLOBALCONFIG": str(base / "npmrc-global"),
        "NPM_CONFIG_IGNORE_SCRIPTS": "true",
        "NPM_CONFIG_UPDATE_NOTIFIER": "false",
    }


def part_inspector(record, version):
    # Offline, so that npx can run nothing but what the lock installed.
    also = {**npm_settings(record.work / "install"), "NPM_CONFIG_OFFLINE": "true"}
    record.say(f"## The MCP Inspector {version}, command line mode", "")
    record.say(
        "Installed with `npm ci --ignore-scripts` from the lock file "
        "`.github/scripts/agent_records_lock/package-lock.json`, in an environment made for it, and "
        "called as its README says, `npx @modelcontextprotocol/inspector --cli COMMAND --method "
        "METHOD`. The server is `deskhawk mcp` in front of an engine host with the pretend desktop, "
        "as an app would get it; `-e` hands it the names of that host's folder and socket. Each call "
        "of `npx` also got these variables, which are not repeated below: "
        + ", ".join(f"`{name}={record.clean(value)}`" for name, value in also.items())
        + ".",
        "",
    )
    host = Host(record, "inspector")
    try:
        host.start()
        pairs = [word for k, v in host.env.items() for word in ("-e", f"{k}={v}")]
        call = ["npx", "@modelcontextprotocol/inspector", "--cli", *pairs, "deskhawk", "mcp"]
        folder = record.work / "inspector"
        _, code = record.run([*call, "--method", "initialize"], cwd=folder, also=also)
        record.expect("the Inspector connects", code == 0, code)
        out, code = record.run([*call, "--method", "tools/list"], cwd=folder, also=also)
        record.expect("the Inspector lists the tools", code == 0, code)
        listed = [tool["name"] for tool in first_json(out).get("tools", [])]
        record.say("The same with the Inspector's check of the schemas in full, its list left out:", "")
        strict = [*call, "--method", "tools/list", "--strict"]
        _, code = record.run(strict, cwd=folder, quiet_stdout=True, also=also)
        record.expect("the Inspector's check of the schemas passes", code == 0, code)
        ref, results = "e1", []
        for name, arguments in CALLS:
            given = json.dumps(with_ref(arguments, ref))
            out, code = record.run(
                [*call, "--method", "tools/call", "--tool-name", name, "--tool-args-json", given],
                cwd=folder,
                also=also,
            )
            answer = first_json(out)
            results.append((name, code != 0 or answer.get("isError") is not False))
            if name == "find":
                ref = ref_in(out)
    finally:
        host.end()
    return counted(record, "the Inspector", listed, results)


def first_json(text):
    """The first JSON object in an output that can have other lines after it."""
    start = text.find("{")
    try:
        return json.JSONDecoder().raw_decode(text[start:])[0] if start >= 0 else {}
    except ValueError:
        return {}


async def client_main():
    """Runs in the client's own Python: list the tools and call each once."""
    from mcp import Client, StdioServerParameters

    env = {k: v for k, v in os.environ.items() if k.startswith("DESKHAWK_") or k in ("HOME", "PATH")}
    server = StdioServerParameters(command="deskhawk", args=["mcp"], env=env)
    results = []
    dump = lambda model: json.dumps(
        model.model_dump(mode="json", by_alias=True, exclude_none=True), indent=2, ensure_ascii=False
    )
    async with Client(server, read_timeout_seconds=20) as client:
        print(f"connected, revision {client.protocol_version}, server {client.server_info}")
        listed = await client.list_tools()
        print(f"\n>>> list_tools()\n{dump(listed)}")
        ref = "e1"
        for name, arguments in CALLS:
            arguments = with_ref(arguments, ref)
            result = await client.call_tool(name, arguments)
            print(f"\n>>> call_tool({name!r}, {arguments!r})\n{dump(result)}")
            results.append((name, bool(result.is_error)))
            if name == "find":
                ref = ref_in(dump(result))
    print("\n" + json.dumps({"listed": [t.name for t in listed.tools], "results": results}))


def part_sdk(record, version):
    record.say(f"## The client of the official MCP Python SDK, `mcp` {version}", "")
    record.say(
        "Installed from PyPI into a virtual environment, with `--require-hashes` from "
        "`.github/scripts/agent_records_lock/requirements.txt`. This script calls itself with "
        "`--sdk-client` there: it starts `deskhawk mcp` with the SDK's `Client`, lists the tools "
        "and calls each one once. The engine host behind it has the pretend desktop.",
        "",
    )
    python = record.work / "client" / "bin" / "python"
    host = Host(record, "sdk")
    try:
        host.start()
        out, code = record.run([python, Path(__file__).resolve(), "--sdk-client"], host.env)
    finally:
        host.end()
    record.expect("the client ran to its end", code == 0, code)
    last = first_json(out.strip().split("\n")[-1])
    line = counted(record, "the SDK's client", last.get("listed", []), last.get("results", []))

    record.say("### The checks of mcp_conformance.py", "")
    record.say("The same client through the script that the repository has for it.", "")
    script = REPO / ".github" / "scripts" / "mcp_conformance.py"
    out, code = record.run([python, script, record.work / "bin" / "deskhawk"], timeout=240)
    record.expect("every check of mcp_conformance.py passed", code == 0, code)
    checks = (re.search(r"\d+ checks passed, \d+ failed", out) or ["no count"])[0]
    return line, checks


# ----------------------------------------------------------------- two hosts


def state_files(record, *hosts):
    lines = []
    for host in hosts:
        found = files_under(host.state) if host.state.exists() else []
        lines += [f"{p}: {p.read_text(errors='replace').strip()}" for p in found]
        lines += [] if found else [f"{host.state}: no file"]
    record.block("\n".join(lines))


def state_of(out):
    return (re.search(r"on fake: (\w+)", out) or [None, "?"])[1]


def answered(record, what, done, state, host):
    """`status` or `stop` ended with 0, and that host answered, in that state."""
    out, code = done
    seen = state_of(out)
    record.expect(f"{what}: exit code 0", code == 0, code)
    record.expect(f"{what}: {state}", seen == state, seen)
    its_own = [f"engine host: process {host.process.pid}", f"state folder: {host.state}"]
    lines = out.splitlines()
    record.expect(f"{what}: answered by host {host.name}", all(line in lines for line in its_own), out)
    return seen


def said(record, what, done, words, wanted=0):
    """A command ended with the code `wanted` and said `words`."""
    out, code = done
    record.expect(f"{what}: exit code {wanted}", code == wanted, code)
    record.expect(f"{what}: says {words!r}", words in out, out)
    return code


def on_record(record, when, stopped, others=()):
    """The stop is in the state folders `stopped` and in none of the `others`."""
    for host in (*stopped, *others):
        there, wanted = (host.state / "stopped").is_file(), host in stopped
        what = f"{when}: {'a' if wanted else 'no'} stop on record in the folder of {host.name}"
        record.expect(what, there == wanted, there)


# What `resume` says. Nobody can be asked on the pretend desktop.
STILL_STOPPED = "still stopped: the person was not asked"
NOT_STOPPED = "deskhawk is not stopped"


def part_hosts(record):
    record.say("## Two engine hosts, two state folders", "")
    seen = {}

    record.say("### Each host with a name of its own", "")
    record.say(
        "`DESKHAWK_STATE_DIR` names the state folder and `DESKHAWK_PIPE` the host's socket, both "
        "different for the two hosts. A command is run \"from\" a folder by giving it the two "
        "variables of that host.",
        "",
    )
    a, b = Host(record, "a"), Host(record, "b")
    try:
        a.start()
        b.start()
        for host in (a, b):
            answered(record, f"host {host.name} at the start", host.run("status"), "ready", host)
        record.say("A stop from the first folder, then the state of both:", "")
        when = "after a stop from A"
        answered(record, "a stop from A", a.run("stop", "test"), "stopped", a)
        seen["own names, stop from A: host A"] = answered(
            record, f"host a {when}", a.run("status"), "stopped", a
        )
        seen["host B"] = answered(record, f"host b {when}", b.run("status"), "ready", b)
        state_files(record, a, b)
        on_record(record, when, [a], [b])
        record.say("`resume` from each folder. The first is stopped and the second is not:", "")
        said(record, "resume from A", a.run("resume"), STILL_STOPPED)
        said(record, "resume from B", b.run("resume"), NOT_STOPPED)
        seen["host A after resume"] = answered(
            record, "host a after resume", a.run("status"), "stopped", a
        )
        record.say("A stop from the second folder, `resume`, and the state of both:", "")
        when = "after a stop from B and resume"
        answered(record, "a stop from B", b.run("stop", "test"), "stopped", b)
        said(record, "resume from B after its stop", b.run("resume"), STILL_STOPPED)
        seen["host B after a stop from B and resume"] = answered(
            record, f"host b {when}", b.run("status"), "stopped", b
        )
        answered(record, f"host a {when}", a.run("status"), "stopped", a)
        state_files(record, a, b)
        on_record(record, when, [a, b])
        record.say("The first host ends and a new one starts on the same folder:", "")
        a.shut_down()
        said(record, "status from A without a host", a.run("status"), "cannot reach the engine host", 3)
        a.start()
        seen["host A after a restart"] = answered(
            record, "host a after a restart", a.run("status"), "stopped", a
        )
    finally:
        a.end()
        b.end()

    record.say("### Both folders with the default name", "")
    record.say("Three more fresh folders, this time without `DESKHAWK_PIPE`:", "")
    c, d, e = (Host(record, name, pipe=False) for name in "cde")
    if c.ask("status") == 0:
        record.say("Left out: another pretend host already has the default name on this machine.", "")
        record.expect("no other pretend host has the default name", False, "this half was left out")
        return seen
    try:
        c.start()
        record.say("The second host, on the other folder, while the first one runs:", "")
        seen["same name: exit code of the second serve"] = said(
            record, "a second serve with the same name", d.run("serve"), "already running"
        )
        for host in (c, d):
            what = f"status from {host.name} with one host"
            answered(record, what, host.run("status"), "ready", c)
        record.say("A stop from the second folder, whose variable names another folder:", "")
        when = "after a stop from D"
        answered(record, "a stop from D", d.run("stop", "test"), "stopped", c)
        seen["the one host after a stop from the other folder"] = answered(
            record, f"host c {when}", c.run("status"), "stopped", c
        )
        state_files(record, c, d, e)
        # In the folder of the command, and in that of the host that it reached.
        on_record(record, when, [c, d], [e])
        said(record, "resume from D", d.run("resume"), STILL_STOPPED)
        said(record, "resume from C", c.run("resume"), STILL_STOPPED)
        record.say("Without any host, a stop from the third folder and a new host there:", "")
        c.shut_down()
        said(record, "a stop from E without a host", e.run("stop", "test"), "the stop is on record")
        state_files(record, e)
        on_record(record, "after a stop from E without a host", [e])
        e.start()
        seen["a host started after a stop without one"] = answered(
            record, "host e after a stop without a host", e.run("status"), "stopped", e
        )
    finally:
        c.end()
        d.end()
        e.end()
    return seen


# ------------------------------------------------------------------ the whole


def output_of(*args):
    try:
        how = {"capture_output": True, "text": True, "stdin": subprocess.DEVNULL}
        done = subprocess.run(args, cwd=REPO, timeout=PATIENCE, **how)
        return (done.stdout.strip() or done.stderr.strip()).split("\n")[0]
    except (OSError, subprocess.TimeoutExpired):
        return "not here"


def system_name():
    try:
        name = platform.freedesktop_os_release()["PRETTY_NAME"]
    except OSError:
        name = platform.platform()
    return f"{name}, {platform.system()} {platform.release()}, {platform.machine()}"


def header(record, program, built):
    today = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    changed = output_of("git", "status", "--porcelain", "--untracked-files=no")
    record.table(
        ["", ""],
        [
            ["Date", today],
            ["Commit", output_of("git", "rev-parse", "HEAD") + (", with changes" if changed else "")],
            ["System", system_name() + f", as user id {os.geteuid()}"],
            ["Program", f"{output_of(program, '--version')}, {built}"],
            ["Its SHA-256", hashlib.sha256(Path(program).read_bytes()).hexdigest()],
            ["Tools", f"{output_of('cargo', '--version')}; Node.js {output_of('node', '--version')}; "
             f"npm {output_of('npm', '--version')}; Python {platform.python_version()}"],
        ],
    )
    record.say(
        "In commands and outputs `$WORK` stands for the temporary folder of the run and `$REPO` for "
        "the checkout, colour codes are left out, and `[long dash]` stands for that character. "
        "Nothing else is changed. Each command got only the variables shown before it or "
        "named at the head of its part, `PATH`, `LANG` and, where none is shown, an empty `HOME` made "
        "for the run. `deskhawk` is the "
        "program named above. Every engine is the pretend desktop: a few made-up windows, no real "
        "app and no model.",
        "",
    )


# The only variables of the person that an install gets, when they are set.
PROXIES = ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"]
PASSED_ON = [
    *PROXIES,
    "NO_PROXY",
    *(name.lower() for name in [*PROXIES, "NO_PROXY"]),
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "PIP_CERT",
]


def install_env(work, given):
    """What the two installs get, out of the variables `given`. Makes no folder."""
    base = work / "install"
    programs = [os.path.dirname(shutil.which(name) or "") for name in ("npm", "node")]
    path = [folder for folder in programs if folder] + ["/usr/bin", "/bin"]
    env = {
        "PATH": os.pathsep.join(dict.fromkeys(path)),
        "LANG": "C.UTF-8",
        "HOME": str(base / "home"),
        "TMPDIR": str(base / "tmp"),
        "XDG_CACHE_HOME": str(base / "cache"),
        "XDG_CONFIG_HOME": str(base / "config"),
        **npm_settings(base),
        "PIP_CACHE_DIR": str(base / "cache" / "pip"),
        "PIP_CONFIG_FILE": os.devnull,
    }
    for name in PASSED_ON:
        value = given.get(name)
        if value and not (name.upper() in PROXIES and "@" in value):
            env[name] = value
    return env


def locked_versions():
    """The versions of the Inspector and of the Python client in the lock files."""
    lock = json.loads((LOCKS / "package-lock.json").read_text(encoding="utf-8"))
    inspector = lock["packages"]["node_modules/@modelcontextprotocol/inspector"]["version"]
    wanted = (LOCKS / "requirements.txt").read_text(encoding="utf-8")
    return inspector, re.search(r"^mcp==([^ ;\\]+)", wanted, re.M).group(1)


def install_commands(work):
    """The commands of the two installs, both from the lock files."""
    npm = ["npm", "ci", "--ignore-scripts", "--no-fund", "--no-audit"]
    pip = [str(work / "client" / "bin" / "python"), "-m", "pip", "install", "-q"]
    pip += ["--disable-pip-version-check", "--require-hashes", "--only-binary", ":all:"]
    return [
        [*npm, "--prefix", str(work / "inspector")],
        [sys.executable, "-m", "venv", str(work / "client")],
        [*pip, "-r", str(LOCKS / "requirements.txt")],
    ]


def install(work):
    """The two clients, from npm and PyPI."""
    env = install_env(work, os.environ)
    for name in ("HOME", "TMPDIR", "XDG_CACHE_HOME", "XDG_CONFIG_HOME"):
        Path(env[name]).mkdir(parents=True)
    (work / "inspector").mkdir()
    for name in ("package.json", "package-lock.json"):
        shutil.copyfile(LOCKS / name, work / "inspector" / name)
    # In `work`, so that no settings file of the folder this was started in counts.
    how = {"env": env, "cwd": work, "stdin": subprocess.DEVNULL}
    first, *others = install_commands(work)
    npm = subprocess.Popen(first, **how)
    try:
        for command in others:
            subprocess.run(command, check=True, **how)
    finally:
        code = npm.wait()
    if code != 0:
        raise subprocess.CalledProcessError(code, first)


def dry_run():
    """Say what the installs would run, and with which variables."""
    for command in install_commands(Path("$WORK")):
        # The name of this Python alone: its folder can name the person.
        words = [Path(word).name if word == sys.executable else word for word in command]
        print(" ".join(words).replace(str(REPO), "$REPO"))
    print("variables:", ", ".join(sorted(install_env(Path("$WORK"), os.environ))))


def exit_code(record):
    """Say what differed. Only what is not known makes the run fail."""
    for line in record.known:
        print(f"known difference: {line}")
    for line in record.odd:
        print(f"not as expected: {line}")
    return 1 if record.odd else 0


def make(out, given):
    """Build, install, run the four parts and write the record. Returns the exit code."""
    if given:
        program, built = given.resolve(), "given to the script"
    else:
        build = ["cargo", "build", "--locked", "-p", "deskhawk"]
        subprocess.run(build, cwd=REPO, check=True, stdin=subprocess.DEVNULL)
        target = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
        program, built = target / "debug" / "deskhawk", "`cargo build --locked -p deskhawk`"
    if not program.is_file():
        raise FileNotFoundError(f"{program} is not a file")

    work = Path(tempfile.mkdtemp(prefix="deskhawk-records-")).resolve()
    record = Record(work)
    try:
        (work / "bin").mkdir()
        (work / "bin" / "deskhawk").symlink_to(program)
        install(work)
        inspector_version, client_version = locked_versions()
        header(record, program, built)
        at = len(record.lines)
        skill = part_skill(record)
        inspector = part_inspector(record, inspector_version)
        sdk, checks = part_sdk(record, client_version)
        hosts = part_hosts(record)
        summary = Record(work)
        summary.say("## Counts", "")
        rows = [
            ["`deskhawk skill --install`", skill],
            ["MCP Inspector", inspector],
            ["MCP Python SDK", sdk],
            ["mcp_conformance.py", checks],
            ["Two engine hosts", "; ".join(f"{what}: {state}" for what, state in hosts.items())],
            ["Known differences", "; ".join(record.known) or "none"],
            ["Not as expected", "; ".join(record.odd) or "nothing"],
        ]
        summary.table(["Part", "Result"], rows)
        record.lines[at:at] = summary.lines
        title = "# Record: DeskHawk and agent programs, without a model"
        made = "Made by `.github/scripts/agent_records.py`."
        out.parent.mkdir(parents=True, exist_ok=True)
        text = "\n".join([title, "", made, "", *record.lines]).rstrip("\n") + "\n"
        out.write_text(text, encoding="utf-8")
    finally:
        shutil.rmtree(work, ignore_errors=True)
    print(f"written: {out}")
    return exit_code(record)


def main():
    if sys.argv[1:] == ["--sdk-client"]:
        asyncio.run(client_main())
        return 0
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("out", type=Path, metavar="OUT_FILE", nargs="?")
    parser.add_argument("--dry-run", action="store_true", help="print the installs, run nothing")
    parser.add_argument("--program", type=Path, help="a built deskhawk; otherwise it is built")
    args = parser.parse_args()
    if args.dry_run:
        dry_run()
        return 0
    if args.out is None:
        parser.error("OUT_FILE is missing")
    if platform.system() == "Windows":
        print("this script runs on Linux and macOS only", file=sys.stderr)
        return 2
    try:
        return make(args.out.resolve(), args.program)
    except (OSError, subprocess.SubprocessError) as why:
        print(f"could not run to its end, no record written: {why}", file=sys.stderr)
    except Exception:
        traceback.print_exc()
        print("could not run to its end, no record written", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
