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


if __name__ == "__main__":
    unittest.main()
