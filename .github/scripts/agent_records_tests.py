"""Tests of agent_records.py that install nothing and start no program.

Run by hand with `python -I .github/scripts/agent_records_tests.py`, on any
system. They need no package and no network.
"""

import contextlib
import importlib.util
import io
import pathlib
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

VERSIONS = types.SimpleNamespace(inspector="2.20.0", client="2.4.1")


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

    def test_the_two_clients_have_exact_versions_and_npm_runs_no_script(self):
        npm, _, pip = records.install_commands(self.work, VERSIONS)
        self.assertIn("--ignore-scripts", npm)
        self.assertEqual(npm[-1], "@modelcontextprotocol/inspector@2.20.0")
        self.assertEqual(pip[-1], "mcp==2.4.1")

    def test_each_command_of_an_install_is_given_that_environment(self):
        with tempfile.TemporaryDirectory() as folder:
            work = pathlib.Path(folder)
            with mock.patch.object(records.subprocess, "Popen") as npm, \
                 mock.patch.object(records.subprocess, "run") as run, \
                 mock.patch.dict(records.os.environ, self.PERSON, clear=True):
                npm.return_value.wait.return_value = 0
                records.install(work, VERSIONS)
                wanted = records.install_env(work, records.os.environ)
            calls = [*npm.call_args_list, *run.call_args_list]
            self.assertEqual(len(calls), 3)
            for call in calls:
                self.assertEqual(call.kwargs["env"], wanted)
                self.assertEqual(call.kwargs["cwd"], work)
            self.assertTrue(pathlib.Path(calls[0].kwargs["env"]["HOME"]).is_dir())

    def test_a_dry_run_runs_nothing_and_prints_no_value(self):
        said = io.StringIO()
        with mock.patch.object(records.subprocess, "Popen", side_effect=AssertionError), \
             mock.patch.object(records.subprocess, "run", side_effect=AssertionError), \
             mock.patch.dict(records.os.environ, self.PERSON, clear=True), \
             mock.patch.object(sys, "argv", ["agent_records.py", "--dry-run"]), \
             contextlib.redirect_stdout(said):
            self.assertEqual(records.main(), 0)
        self.assertIn("HTTPS_PROXY", said.getvalue())
        self.assertNotIn("proxy.example", said.getvalue())
        self.assertNotIn("GITHUB_TOKEN", said.getvalue())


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
            if "CODEX_HOME" in own:
                files[1] = own["CODEX_HOME"] / "AGENTS.md"
            if "GEMINI_CLI_HOME" in own:
                files = [own["GEMINI_CLI_HOME"] / path.relative_to(home) for path in files]
            if "COPILOT_HOME" in own:
                files = [own["COPILOT_HOME"] / path.relative_to(home / ".copilot") for path in files]
            for path in files:
                path = wrong(word, own, path) if wrong else path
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

    def test_the_known_difference_is_named_and_does_not_fail_the_run(self):
        record, line, code, said = self.part()
        self.assertEqual((code, record.odd), (0, []))
        self.assertIn("23 of 24 comparisons", line)
        self.assertEqual(len(record.known), 1)
        self.assertIn("known difference: `--install claude --prefer` does not follow", said)
        self.assertEqual("\n".join(record.lines).count("| **no match**, known |"), 1)

    def test_a_file_in_the_wrong_place_fails_the_run(self):
        def wrong(word, own, path):
            moved = word == "codex" and not own and path.name == "SKILL.md"
            return path.parents[2] / "elsewhere" / "SKILL.md" if moved else path

        record, line, code, said = self.part(wrong)
        self.assertEqual(code, 1)
        self.assertIn("21 of 24", line)
        self.assertIn("not as expected: codex, plain: the documented place of the skill", said)

    def test_another_wrong_place_in_the_known_case_fails_the_run(self):
        def wrong(word, own, path):
            moved = "CLAUDE_CONFIG_DIR" in own and path.name == "CLAUDE.md"
            return path.parent / "other" / "CLAUDE.md" if moved else path

        record, _, code, said = self.part(wrong)
        self.assertEqual((code, record.known), (1, []))
        self.assertIn("not as expected: claude, moved: the documented place of the instructions", said)

    def test_a_file_that_is_missing_fails_the_run(self):
        def wrong(word, own, path):
            missing = word == "gemini" and path.name == "GEMINI.md"
            return path.with_name("OTHER.md") if missing else path

        self.assertEqual(self.part(wrong)[2], 1)


if __name__ == "__main__":
    unittest.main()
