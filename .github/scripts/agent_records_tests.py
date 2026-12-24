"""Tests of agent_records.py that install nothing and start no program.

Run with `python -I .github/scripts/agent_records_tests.py`, on any system; CI
runs them on Linux. They need no package and no network.
"""

import contextlib
import importlib.util
import io
import json
import pathlib
import re
import subprocess
import sys
import tempfile
import types
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("agent_records", HERE / "agent_records.py")
records = importlib.util.module_from_spec(spec)
spec.loader.exec_module(records)

class Installs(unittest.TestCase):
    """What the installs of the two clients get, and what they are."""

    # Made-up values, each with a word that must not come through.
    PERSON = {
        "HOME": "/home/person",
        "PATH": "/home/person/bin",
        "GITHUB_TOKEN": "made-up-secret",
        "NPM_TOKEN": "made-up-secret",
        "NPM_CONFIG_USERCONFIG": "/home/person/.npmrc",
        "PIP_INDEX_URL": "https://person:made-up-secret@packages.example",
        "SOME_API_KEY": "made-up-secret",
        "SSH_AUTH_SOCK": "/home/person/agent",
        "https_proxy": "http://person:made-up-secret@proxy.example:3128",
        "HTTPS_PROXY": "http://proxy.example:3128",
        "NO_PROXY": "localhost",
    }

    def setUp(self):
        self.work = pathlib.Path(tempfile.gettempdir()) / "deskhawk-records-test"
        self.env = records.install_env(self.work, self.PERSON)

    def test_nothing_of_the_person_comes_through_but_the_network(self):
        self.assertEqual(self.env["HTTPS_PROXY"], "http://proxy.example:3128")
        self.assertEqual(self.env["NO_PROXY"], "localhost")
        for name in ("GITHUB_TOKEN", "NPM_TOKEN", "PIP_INDEX_URL", "SOME_API_KEY", "SSH_AUTH_SOCK"):
            self.assertNotIn(name, self.env)
        self.assertNotIn("https_proxy", self.env, "its address has a sign-in")
        for name, value in self.env.items():
            self.assertNotIn("made-up-secret", value, name)
            self.assertNotIn("/home/person", value, name)

    def test_no_name_that_can_be_passed_on_is_that_of_a_secret(self):
        for name in [*records.PASSED_ON, *self.env]:
            for word in ("KEY", "TOKEN", "SECRET", "PASSW", "AUTH"):
                self.assertNotIn(word, name.upper())

    def test_every_folder_is_inside_the_folder_of_the_run(self):
        for name in ("HOME", "TMPDIR", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "NPM_CONFIG_CACHE",
                     "NPM_CONFIG_USERCONFIG", "NPM_CONFIG_GLOBALCONFIG", "PIP_CACHE_DIR"):
            self.assertIn(self.work, pathlib.Path(self.env[name]).parents, name)

    def test_npx_gets_the_settings_of_the_install(self):
        settings = records.npm_settings(self.work / "install")
        self.assertEqual({name: self.env[name] for name in settings}, settings)

    def test_the_two_installs_take_only_what_is_locked_and_run_no_script(self):
        npm, _, pip = records.install_commands(self.work)
        self.assertEqual(npm[:3], ["npm", "ci", "--ignore-scripts"])
        self.assertIn("--require-hashes", pip)
        self.assertEqual(pip[pip.index("--only-binary") + 1], ":all:")
        self.assertEqual(pip[-2:], ["-r", str(records.LOCKS / "requirements.txt")])

    def test_every_package_is_locked_to_a_version_and_a_checksum(self):
        lock = json.loads((records.LOCKS / "package-lock.json").read_text(encoding="utf-8"))
        wanted = json.loads((records.LOCKS / "package.json").read_text(encoding="utf-8"))
        root, *packages = lock["packages"].values()
        self.assertEqual(root["dependencies"], wanted["dependencies"])
        self.assertGreater(len(packages), 100)
        for package in packages:
            self.assertTrue(package["resolved"].startswith("https://registry.npmjs.org/"), package)
            self.assertTrue(package["integrity"].startswith("sha512-"), package)
        text = (records.LOCKS / "requirements.txt").read_text(encoding="utf-8")
        text = re.sub(r"^#.*\n", "", text, flags=re.M).replace("\\\n", "")
        lines = text.splitlines()
        self.assertGreater(len(lines), 20)
        for line in lines:
            self.assertRegex(line, r"^[a-z0-9-]+==[0-9][^ ]* .*--hash=sha256:[0-9a-f]{64}\b")

    def test_the_versions_come_from_the_locks(self):
        inspector, client = records.locked_versions()
        wanted = json.loads((records.LOCKS / "package.json").read_text(encoding="utf-8"))
        self.assertEqual(wanted["dependencies"], {"@modelcontextprotocol/inspector": inspector})
        self.assertRegex(client, r"^\d+\.\d+\.\d+$")

    def test_each_command_of_an_install_is_given_that_environment(self):
        with tempfile.TemporaryDirectory() as folder:
            work = pathlib.Path(folder)
            with mock.patch.object(records.subprocess, "Popen") as npm, \
                 mock.patch.object(records.subprocess, "run") as run, \
                 mock.patch.dict(records.os.environ, self.PERSON, clear=True):
                npm.return_value.wait.return_value = 0
                records.install(work)
                wanted = records.install_env(work, records.os.environ)
            calls = [*npm.call_args_list, *run.call_args_list]
            self.assertEqual(len(calls), 3)
            for call in calls:
                self.assertEqual(call.kwargs["env"], wanted)
                self.assertEqual(call.kwargs["cwd"], work)
                self.assertEqual(call.kwargs["stdin"], subprocess.DEVNULL)
            self.assertTrue(pathlib.Path(calls[0].kwargs["env"]["HOME"]).is_dir())
            for name in ("package.json", "package-lock.json"):
                copied = (work / "inspector" / name).read_bytes()
                self.assertEqual(copied, (records.LOCKS / name).read_bytes())

    def test_a_dry_run_runs_nothing_and_prints_no_value(self):
        said = io.StringIO()
        with mock.patch.object(records.subprocess, "Popen", side_effect=AssertionError), \
             mock.patch.object(records.subprocess, "run", side_effect=AssertionError), \
             mock.patch.dict(records.os.environ, self.PERSON, clear=True), \
             mock.patch.object(sys, "executable", "/home/person/python/bin/python3"), \
             mock.patch.object(sys, "argv", ["agent_records.py", "--dry-run"]), \
             contextlib.redirect_stdout(said):
            self.assertEqual(records.main(), 0)
        self.assertIn("HTTPS_PROXY", said.getvalue())
        self.assertIn("\npython3 -m venv ", said.getvalue())
        for word in ("proxy.example", "GITHUB_TOKEN", "/home/person", str(records.REPO)):
            self.assertNotIn(word, said.getvalue())


class ExitCodes(unittest.TestCase):
    """A run that ends early has the exit code 2 and writes no record."""

    def end(self, *patches, given=()):
        said = io.StringIO()
        with tempfile.TemporaryDirectory() as folder:
            out = pathlib.Path(folder) / "record.md"
            with contextlib.ExitStack() as stack:
                for patch in patches:
                    stack.enter_context(patch)
                argv = ["agent_records.py", str(out), *given]
                stack.enter_context(mock.patch.object(sys, "argv", argv))
                stack.enter_context(mock.patch.object(records.platform, "system", lambda: "Linux"))
                stack.enter_context(contextlib.redirect_stderr(said))
                code = records.main()
            self.assertFalse(out.exists())
        self.assertIn("no record written", said.getvalue())
        return code

    def test_a_build_that_fails(self):
        failed = subprocess.CalledProcessError(101, ["cargo", "build"])
        self.assertEqual(self.end(mock.patch.object(records.subprocess, "run", side_effect=failed)), 2)

    def test_a_program_that_is_not_there(self):
        self.assertEqual(self.end(given=["--program", str(HERE / "no-such-program")]), 2)

    def test_an_install_that_fails(self):
        for npm_code, pip_failure in [(1, None), (0, subprocess.CalledProcessError(1, ["pip"]))]:
            with mock.patch.object(records.subprocess, "Popen") as npm:
                npm.return_value.wait.return_value = npm_code
                pip = mock.patch.object(records.subprocess, "run", side_effect=pip_failure)
                link = mock.patch.object(records.Path, "symlink_to")
                self.assertEqual(self.end(pip, link, given=["--program", __file__]), 2)

    def test_a_part_that_breaks(self):
        self.assertEqual(self.end(mock.patch.object(records, "make", side_effect=KeyError("x"))), 2)


class SkillPlaces(unittest.TestCase):
    """The rule that a file in the wrong place makes the run fail."""

    FILES = {
        "claude": (".claude/skills", ".claude/CLAUDE.md"),
        "codex": (".agents/skills", ".codex/AGENTS.md"),
        "gemini": (".gemini/skills", ".gemini/GEMINI.md"),
        "copilot": (".copilot/skills", ".copilot/copilot-instructions.md"),
        "agents": (".agents/skills", None),
    }

    def part(self, wrong=None):
        """Run the part with a stand-in for `deskhawk`. `wrong` can move a file."""

        def stand_in(record, args, env=None, cwd=None, **_):
            word, prefer = args[3], "--prefer" in args
            skill, instructions = self.FILES[word]
            if prefer and not instructions:
                return "", 2
            home = pathlib.Path(env["HOME"])
            files = [home / skill / "deskhawk" / "SKILL.md"]
            files += [home / instructions] if prefer else []
            own = {name: value for name, value in env.items() if name != "HOME"}
            if "CLAUDE_CONFIG_DIR" in own:
                files[1] = own["CLAUDE_CONFIG_DIR"] / "CLAUDE.md"
            if "CODEX_HOME" in own:
                files[1] = own["CODEX_HOME"] / "AGENTS.md"
            if "GEMINI_CLI_HOME" in own:
                files = [own["GEMINI_CLI_HOME"] / path.relative_to(home) for path in files]
            if "COPILOT_HOME" in own:
                files = [own["COPILOT_HOME"] / path.relative_to(home / ".copilot") for path in files]
            for path in files:
                places = wrong(word, own, path) if wrong else path
                for path in places if isinstance(places, list) else [places]:
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text("made up", encoding="utf-8")
            return "", 0

        with tempfile.TemporaryDirectory() as folder:
            record = records.Record(pathlib.Path(folder).resolve())
            with mock.patch.object(records.Record, "run", stand_in):
                line = records.part_skill(record)
        said = io.StringIO()
        with contextlib.redirect_stdout(said):
            code = records.exit_code(record)
        return record, line, code, said.getvalue()

    def test_every_file_in_its_place_is_a_good_run(self):
        record, line, code, said = self.part()
        self.assertEqual((code, record.odd, said), (0, [], ""))
        self.assertIn("24 of 24 comparisons", line)

    def test_a_file_in_the_wrong_place_fails_the_run(self):
        def wrong(word, own, path):
            moved = word == "codex" and not own and path.name == "SKILL.md"
            return path.parents[2] / "elsewhere" / "SKILL.md" if moved else path

        record, line, code, said = self.part(wrong)
        self.assertEqual(code, 1)
        self.assertIn("22 of 24", line)
        self.assertIn("not as expected: codex, plain: the skill in the documented place and", said)

    def test_a_folder_that_is_not_followed_fails_the_run(self):
        def wrong(word, own, path):
            left = "CLAUDE_CONFIG_DIR" in own and path.name == "CLAUDE.md"
            return path.parents[1] / "home" / ".claude" / "CLAUDE.md" if left else path

        _, line, code, said = self.part(wrong)
        self.assertEqual(code, 1)
        self.assertIn("23 of 24", line)
        self.assertIn("not as expected: claude, moved: the instructions in the documented", said)

    def test_a_second_file_beside_the_right_one_fails_the_run(self):
        for name in ("SKILL.md", "notes.txt"):
            # "zzz" sorts after the right place and "0" before it.
            for folder in ("zzz", "0"):
                def wrong(word, own, path):
                    twice = word == "gemini" and not own and path.name == "SKILL.md"
                    return [path, path.parents[3] / folder / name] if twice else path

                self.assertEqual(self.part(wrong)[2], 1, (name, folder))

    def test_a_file_that_is_missing_fails_the_run(self):
        def wrong(word, own, path):
            missing = word == "gemini" and path.name == "GEMINI.md"
            return path.with_name("OTHER.md") if missing else path

        self.assertEqual(self.part(wrong)[2], 1)


class TwoHosts(unittest.TestCase):
    """The rule that a wrong state, host or exit code makes the run fail."""

    def part(self, wrong=None, taken=False):
        """Run the part with stand-ins for the hosts. `wrong` can change an answer."""
        listening = {}  # the host's name for others: the host

        class StandIn:
            def __init__(self, record, name, pipe=True):
                self.record, self.name = record, name
                self.state = record.work / name / "state"
                self.pipe = name if pipe else "main"
                self.process, self.stopped = None, False

            def stop_on_record(self):
                self.state.mkdir(parents=True, exist_ok=True)
                (self.state / "stopped").write_text("made up", encoding="utf-8")

            def ask(self, *args):
                return 0 if taken else 3

            def start(self):
                self.process = types.SimpleNamespace(pid=100 + ord(self.name))
                self.stopped = (self.state / "stopped").is_file()
                listening[self.pipe] = self

            def shut_down(self):
                listening.pop(self.pipe)

            def end(self):
                if listening.get(self.pipe) is self:
                    self.shut_down()

            def run(self, *args):
                host, word = listening.get(self.pipe), args[0]
                if word == "stop":
                    self.stop_on_record()
                    if host:
                        host.stopped = True
                        host.stop_on_record()
                done = self.answer(word, host)
                return wrong(self.name, word, listening, done) or done if wrong else done

            def answer(self, word, host):
                if word == "serve":
                    return "deskhawk: already running", 0
                if word == "resume":
                    says = "still stopped: the person was not asked: nobody"
                    return says if host.stopped else "deskhawk is not stopped: nothing", 0
                if not host:
                    says = "no engine host was found; the stop is on record and the next"
                    return (says, 0) if word == "stop" else ("cannot reach the engine host (x)", 3)
                state = "stopped (test)" if host.stopped else "ready"
                return (f"deskhawk 0 on fake: {state}\nstate folder: {host.state}\n"
                        f"engine host: process {host.process.pid}"), 0

        with tempfile.TemporaryDirectory() as folder:
            record = records.Record(pathlib.Path(folder).resolve())
            with mock.patch.object(records, "Host", StandIn):
                records.part_hosts(record)
        return record.odd

    def test_hosts_that_do_as_documented_are_a_good_run(self):
        self.assertEqual(self.part(), [])

    def test_a_stop_that_reaches_the_wrong_host_fails_the_run(self):
        def wrong(name, word, listening, done):
            if (name, word) == ("a", "stop"):
                listening["a"].stopped, listening["b"].stopped = False, True

        odd = self.part(wrong)
        self.assertIn("host a after a stop from A: stopped: ready", odd)
        self.assertIn("host b after a stop from A: ready: stopped", odd)

    def test_a_host_that_comes_up_ready_after_a_stop_fails_the_run(self):
        started = []

        def wrong(name, word, listening, done):
            if (name, word) == ("a", "status") and not listening.get("a"):
                started.append(name)
            elif (name, word) == ("a", "status") and started:
                return done[0].replace("stopped (test)", "ready"), done[1]

        self.assertEqual(self.part(wrong), ["host a after a restart: stopped: ready"])

    def test_every_answer_counts(self):
        """Each command in turn ends with another code, or says nothing."""
        calls = []
        self.part(lambda *call: calls.append(call[:2]))
        self.assertGreater(len(calls), 20)
        for bad in (lambda done: (done[0], 9), lambda done: ("", done[1])):
            for turn in range(len(calls)):
                left = iter(range(len(calls)))
                odd = self.part(lambda *call: bad(call[3]) if next(left) == turn else None)
                self.assertNotEqual(odd, [], (turn, calls[turn]))

    def test_a_default_name_that_is_taken_fails_the_run(self):
        """That half of the part is then left out, so not every part ran."""
        odd = self.part(taken=True)
        self.assertEqual(odd, ["no other pretend host has the default name: this half was left out"])


if __name__ == "__main__":
    unittest.main()
