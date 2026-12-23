"""Tests of the two scripts behind .github/workflows/review.yml.

Run with `python -I .github/scripts/review_tests.py`. They need git 2.41 or
later, no package, no network and no GitHub: the samples have the shape of
GitHub's real answers. The class SignIn runs the shell of the workflow with
stand-ins for curl and Claude Code. It needs Linux and jq, and is skipped elsewhere.
"""

import contextlib
import importlib.util
import io
import json
import os
import pathlib
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.dont_write_bytecode = True


def load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


findings = load("review_findings")
evidence = load("review_evidence")

HEAD = "a1" * 20
OLD = "b2" * 20
OWN = {"login": "github-actions[bot]", "type": "Bot"}
CODEANT = {"login": "codeant-ai[bot]", "type": "Bot"}
PERSON = {"login": "someone", "type": "User"}


def status_comment(*entries, user=CODEANT, heading="CodeAnt Review Status", number=1):
    listed = [
        {
            "run_id": "0123456789ab",
            "label": label,
            "commit": commit,
            "started": "2026-12-22T19:06:33.184474",
            "finished": "2026-12-22T19:08:36.150273" if done else None,
            "done": done,
        }
        for label, commit, done in entries
    ]
    body = (
        f'## <a href="https://codeant.ai/"><img src="x.svg" alt="CodeAnt" /></a>&nbsp; {heading}\n\n'
        "| Status | Commit |\n| --- | --- |\n\n"
        f"<!-- codeant-review-status:{json.dumps(listed)} -->"
    )
    return {"id": number, "user": user, "body": body, "updated_at": "2026-12-22T19:08:36Z"}


def own_review(commit, marked=None, user=OWN):
    body = evidence.marker(marked or commit) + "\n\n**Automated review**"
    return {"id": 2, "user": user, "state": "COMMENTED", "commit_id": commit, "body": body}


def check_run(title, conclusion="success", status="completed", sha=HEAD, app="coderabbitai"):
    return {
        "name": "CodeRabbit",
        "head_sha": sha,
        "status": status,
        "conclusion": conclusion,
        "app": {"slug": app},
        "output": {"title": title, "summary": ""},
    }


def jwt_like(head, body, sig):
    """A text with the shape of a signed token, built here so that no line of this file holds one."""
    import base64

    def part(value):
        raw = json.dumps(value, separators=(",", ":")).encode()
        return base64.urlsafe_b64encode(raw).decode().rstrip("=")

    return ".".join((part(head), part(body), sig))


class Decide(unittest.TestCase):
    def found(self, reviews=(), comments=(), checks=()):
        return evidence.decide(HEAD, reviews, comments, checks)[0]

    def test_nothing_there(self):
        self.assertEqual(evidence.decide(HEAD, [], [], []), ([], []))

    def test_own_marker_for_the_head(self):
        self.assertEqual(self.found([own_review(HEAD)]), ["this workflow"])

    def test_own_marker_for_an_older_commit(self):
        self.assertEqual(self.found([own_review(OLD)]), [])
        self.assertEqual(self.found([own_review(OLD, marked=HEAD)]), [])
        self.assertEqual(self.found([own_review(HEAD, marked=OLD)]), [])

    def test_own_marker_from_another_account(self):
        for user in (PERSON, CODEANT, {"login": "github-actions[bot]", "type": "User"}, None):
            self.assertEqual(self.found([own_review(HEAD, user=user)]), [])

    def test_only_the_full_commit_id_counts(self):
        # The same first 39 characters, and one character more or less.
        for near in (HEAD[:39] + "0", HEAD[:7], HEAD[:39], HEAD + "0"):
            self.assertEqual(self.found([own_review(near, marked=HEAD)]), [])
            self.assertEqual(self.found([own_review(HEAD, marked=near)]), [])
            self.assertEqual(self.found(comments=[status_comment(("Reviewed your PR", near, True))]), [])
            self.assertEqual(self.found(checks=[check_run("Finished", sha=near)]), [])
        longer = own_review(HEAD)
        longer["body"] = longer["body"].replace("-->", "--> more", 1)
        self.assertEqual(self.found([longer]), [])

    def test_own_marker_that_is_not_the_first_line(self):
        review = own_review(HEAD)
        review["body"] = "Quoted: " + review["body"]
        self.assertEqual(self.found([review]), [])
        review["body"] = "x\n" + evidence.marker(HEAD)
        self.assertEqual(self.found([review]), [])
        review["body"] = None
        self.assertEqual(self.found([review]), [])

    def test_codeant_finished_the_head(self):
        for label in evidence.CODEANT_FINISHED:
            self.assertEqual(self.found(comments=[status_comment((label, HEAD, True))]), ["CodeAnt"])

    def test_codeant_finished_an_older_commit(self):
        comment = status_comment(("Reviewed your PR", OLD, True))
        self.assertEqual(self.found(comments=[comment]), [])

    def test_codeant_has_only_started(self):
        comment = status_comment(
            ("Reviewing your PR", HEAD, False), ("Reviewed your PR", OLD, True)
        )
        found, notes = evidence.decide(HEAD, [], [comment], [])
        self.assertEqual(found, [])
        self.assertIn("not done", notes[0])

    def test_codeant_done_has_to_be_true(self):
        for done, finished in (("false", '"2026-12-22"'), ('"true"', '"2026-12-22"'), ("true", "null")):
            comment = status_comment(("Reviewed your PR", HEAD, True))
            comment["body"] = re.sub(
                r'"finished": .*?, "done": true',
                f'"finished": {finished}, "done": {done}',
                comment["body"],
            )
            self.assertIn(f'"done": {done}', comment["body"])
            self.assertEqual(self.found(comments=[comment]), [])

    def test_codeant_unknown_label(self):
        comment = status_comment(("Review skipped: limit\n::error::x", HEAD, True))
        found, notes = evidence.decide(HEAD, [], [comment], [])
        self.assertEqual(found, [])
        self.assertIn("Review skipped? limit", notes[0])
        self.assertNotIn("::", notes[0])
        self.assertNotIn("\n", notes[0])

    def test_codeant_notice_that_names_the_commit(self):
        notice = {"user": CODEANT, "body": f"Limit reached. Commit {HEAD} was not reviewed."}
        self.assertEqual(self.found(comments=[notice]), [])

    def test_codeant_status_text_inside_another_comment(self):
        entry = ("Reviewed your PR", HEAD, True)
        self.assertEqual(self.found(comments=[status_comment(entry, heading="CodeAnt Nitpicks")]), [])
        self.assertEqual(self.found(comments=[status_comment(entry, user=PERSON)]), [])
        moved = status_comment(entry)
        moved["body"] += "\n\nmore text"
        self.assertEqual(self.found(comments=[moved]), [])
        for before, after in (("Quoted: ", ""), ("", " quoted")):
            quoted = status_comment(entry)
            text, line = quoted["body"].rsplit("\n", 1)
            quoted["body"] = f"{text}\n{before}{line}{after}"
            self.assertEqual(self.found(comments=[quoted]), [])

    def test_only_the_oldest_codeant_status_comment_counts(self):
        real = status_comment(("Reviewed your PR", OLD, True), number=5)
        echo = status_comment(("Reviewed your PR", HEAD, True), number=9)
        self.assertEqual(self.found(comments=[real, echo]), [])
        self.assertEqual(self.found(comments=[echo, real]), [])
        # Also when the oldest one cannot be read.
        real["body"] = real["body"].replace("codeant-review-status", "something-else")
        self.assertEqual(self.found(comments=[real, echo]), [])
        # Other comments of the app before it do not hide it.
        other = {"id": 1, "user": CODEANT, "body": "## CodeAnt PR Risk"}
        self.assertEqual(self.found(comments=[other, echo]), ["CodeAnt"])
        quoting = {"id": 2, "user": CODEANT, "body": "Quoted: CodeAnt Review Status"}
        self.assertEqual(self.found(comments=[quoting, echo]), ["CodeAnt"])

    def test_codeant_reply_review_without_text(self):
        reply = {"user": CODEANT, "state": "COMMENTED", "commit_id": HEAD, "body": ""}
        self.assertEqual(self.found([reply]), [])

    def test_codeant_broken_status(self):
        comment = status_comment(("Reviewed your PR", HEAD, True))
        comment["body"] = comment["body"].replace('"done"', "done")
        self.assertEqual(self.found(comments=[comment]), [])

    def test_coderabbit(self):
        self.assertEqual(self.found(checks=[check_run("Finished")]), ["CodeRabbit"])
        for check in (
            check_run("Review rate limited", conclusion="neutral"),
            check_run("Review rate limited"),
            check_run("Review skipped", conclusion="skipped"),
            check_run("Review in progress", conclusion=None, status="in_progress"),
            check_run("Finished", conclusion="neutral"),
            check_run("Finished", sha=OLD),
            check_run("Finished", app="github-actions"),
            check_run("Finished", status="in_progress"),
            {**check_run("Finished"), "name": "Another check"},
        ):
            self.assertEqual(self.found(checks=[check]), [], check)


class Ask(unittest.TestCase):
    """The calls to GitHub, with a stand-in for `gh api` and for the clock."""

    call_takes = 0

    def wait(self, answers, tries=1):
        return self.with_github(answers, lambda: evidence.wait("o/r", "7", HEAD, tries, 30))

    def with_github(self, answers, call):
        self.asked = []
        self.slept = []
        self.limits = []
        self.now = 1000.0

        def sleep(seconds):
            self.slept.append(seconds)
            self.now += seconds

        def ask(path, limit):
            self.asked.append(path)
            self.limits.append(limit)
            self.now += self.call_takes
            for part, answer in answers.items():
                if part in path:
                    if callable(answer):
                        answer = answer()
                    if isinstance(answer, Exception):
                        raise answer
                    return answer
            raise AssertionError(path)

        with mock.patch.object(evidence, "ask_github", ask):
            with mock.patch.object(evidence, "time") as clock:
                clock.sleep = sleep
                clock.monotonic = lambda: self.now
                return call()

    def answers(self, reviews=(), comments=(), checks=()):
        return {
            "/pulls/7/reviews": [list(reviews)],
            "/issues/7/comments": [list(comments)],
            "/check-runs": [{"total_count": len(checks), "check_runs": list(checks)}],
            # As GitHub answers for an old comment: commit_id has moved to the
            # newest commit, original_commit_id has not.
            "/pulls/7/comments": [
                [
                    {
                        "user": CODEANT,
                        "commit_id": HEAD,
                        "original_commit_id": OLD,
                        "in_reply_to_id": None,
                        "body": "**Suggestion:** x",
                    }
                ]
            ],
            "/pulls/7": [{"number": 7, "head": {"sha": HEAD}}],
        }

    def test_moved_inline_comment_does_not_count(self):
        older = {"user": CODEANT, "commit_id": OLD, "state": "COMMENTED", "body": ""}
        self.assertEqual(self.wait(self.answers([older])), ([], [], None, ""))
        self.assertFalse([path for path in self.asked if "/pulls/7/comments" in path])

    def test_waits_until_a_review_is_there(self):
        answers = self.answers()
        turns = iter([[[]], [[own_review(HEAD)]]])
        answers["/pulls/7/reviews"] = lambda: next(turns)
        self.assertEqual(self.wait(answers, tries=5)[0], ["this workflow"])
        self.assertEqual(self.slept, [30])

    def test_gives_up(self):
        self.assertEqual(self.wait(self.answers(), tries=3), ([], [], None, ""))
        self.assertEqual(self.slept, [30, 30])

    def test_stops_when_there_is_a_newer_commit(self):
        answers = self.answers()
        answers["/pulls/7"] = [{"head": {"sha": OLD}}]
        self.assertEqual(self.wait(answers, tries=9), ([], [], None, "newer"))
        self.assertEqual(self.slept, [30])

    def test_a_late_answer_of_github_is_not_a_newer_commit(self):
        answers = self.answers()
        turns = iter([OLD, HEAD, OLD, HEAD])
        answers["/pulls/7"] = lambda: [{"head": {"sha": next(turns)}}]
        self.assertEqual(self.wait(answers, tries=4), ([], [], None, ""))

    def test_an_error_between_two_late_answers(self):
        answers = self.answers()
        turns = iter([OLD, evidence.ApiError("HTTP 502"), OLD, HEAD])

        def answer():
            turn = next(turns)
            return turn if isinstance(turn, Exception) else [{"head": {"sha": turn}}]

        answers["/pulls/7"] = answer
        self.assertEqual(self.wait(answers, tries=4), ([], [], None, ""))

    def test_a_slow_github_does_not_outlast_the_deadline(self):
        self.call_takes = 20
        wait = lambda: evidence.wait("o/r", "7", HEAD, 9, 30, 200)
        self.assertEqual(self.with_github(self.answers(), wait), ([], [], None, "late"))
        # 80 seconds of calls, a pause, 80 of calls: 10 are left, less than a pause.
        self.assertEqual((len(self.asked), self.slept), (8, [30]))
        # Time runs out between two calls of the first try.
        wait = lambda: evidence.wait("o/r", "7", HEAD, 9, 30, 50)
        self.assertEqual(self.with_github(self.answers(), wait), ([], [], None, "late"))
        self.assertEqual(self.limits, [50, 30, 10])

    def test_one_call_has_a_limit(self):
        self.wait(self.answers())
        self.assertEqual(set(self.limits), {120})

    def test_main_ends_by_itself_before_the_step_does(self):
        self.call_takes = 60
        code, printed, summary = self.main(self.answers(), tries="26")
        self.assertEqual(code, 1)
        self.assertLessEqual(self.now - 1000, 28 * 60)
        self.assertIn("time for looking was used up", summary)
        self.assertRegex(printed, r"(?m)^::error::No finished automated review")
        answers = self.answers()
        answers["/check-runs"] = evidence.ApiError("HTTP 502")
        code, printed, _ = self.main(answers, tries="26")
        self.assertEqual(code, 1)
        self.assertRegex(printed, r"(?m)^::error::GitHub could not be asked")

    def test_main_takes_a_deadline(self):
        self.call_takes = 60
        self.assertEqual(self.main(self.answers(), "9", more=["--deadline", "100"])[0], 1)
        self.assertEqual(self.limits, [100, 40])

    def test_a_review_of_an_older_commit_is_still_seen(self):
        answers = self.answers([own_review(HEAD)])
        answers["/pulls/7"] = [{"head": {"sha": OLD}}]
        self.assertEqual(self.wait(answers, tries=9)[0], ["this workflow"])

    def test_newest_commit_cannot_be_read(self):
        for answer in ([], [{}], [{"head": None}], evidence.ApiError("HTTP 502")):
            answers = self.answers()
            answers["/pulls/7"] = answer
            found, _, error, ended = self.wait(answers, tries=3)
            self.assertEqual((found, ended), ([], ""))
            self.assertTrue(error)

    def test_what_is_asked(self):
        self.wait(self.answers())
        self.assertEqual(
            self.asked,
            [
                "repos/o/r/pulls/7/reviews?per_page=100",
                "repos/o/r/issues/7/comments?per_page=100",
                f"repos/o/r/commits/{HEAD}/check-runs?check_name=CodeRabbit&per_page=100",
                "repos/o/r/pulls/7",
            ],
        )

    def main(self, answers, tries="1", more=(), **environment):
        """main() as the workflow calls it: (exit code, printed, summary)."""
        printed = io.StringIO()
        with tempfile.TemporaryDirectory() as folder:
            summary = pathlib.Path(folder) / "summary"
            names = {"GITHUB_STEP_SUMMARY": str(summary), "STARS": "1"}
            names |= {"CLAUDE_WHY": "ok", "CLAUDE_POSTED": "true", **environment}
            arguments = ["--repo", "o/r", "--pr", "7", "--head", HEAD]
            arguments += ["--tries", tries, "--pause", "30", *more]
            with mock.patch.dict(os.environ, names), contextlib.redirect_stdout(printed):
                code = self.with_github(answers, lambda: evidence.main(arguments))
            return code, printed.getvalue(), summary.read_text(encoding="utf-8")

    def test_main_passes_with_a_review(self):
        code, printed, summary = self.main(self.answers([own_review(HEAD)]), tries="5")
        self.assertEqual(code, 0)
        self.assertNotIn("::error::", printed)
        self.assertIn("Finished review of this commit by: this workflow.", summary)
        self.assertEqual(self.slept, [])

    def test_main_fails_without_a_review(self):
        code, printed, summary = self.main(self.answers(), tries="4")
        self.assertEqual(code, 1)
        self.assertRegex(printed, r"(?m)^::error::No finished automated review")
        self.assertIn("No finished automated review", summary)
        self.assertEqual(self.slept, [30, 30, 30])

    def test_main_looks_at_least_once(self):
        self.assertEqual(self.main(self.answers([own_review(HEAD)]), tries="0")[0], 0)

    def test_main_fails_when_github_cannot_be_asked(self):
        answers = self.answers()
        answers["/pulls/7/reviews"] = evidence.ApiError("HTTP 502")
        code, printed, _ = self.main(answers, tries="2")
        self.assertEqual(code, 2)
        self.assertRegex(printed, r"(?m)^::error::GitHub could not be asked")
        self.assertEqual(self.slept, [30])

    def test_main_fails_quietly_on_an_older_commit(self):
        answers = self.answers()
        answers["/pulls/7"] = [{"head": {"sha": OLD}}]
        code, printed, summary = self.main(answers, tries="9", STARS="50")
        self.assertEqual(code, 1)
        self.assertNotIn("::", printed)
        self.assertIn("has a newer commit", summary)

    def test_main_prints_the_star_notice(self):
        code, printed, _ = self.main(self.answers([own_review(HEAD)]), STARS="10")
        self.assertEqual(code, 0)
        self.assertRegex(printed, r"(?m)^::notice::This repository has 10 stars")

    def test_main_refuses_wrong_arguments(self):
        good = {"--repo": "o/r", "--pr": "7", "--head": HEAD}
        for name, value in (
            ("--head", HEAD[:7]),
            ("--head", HEAD + "\n"),
            ("--head", HEAD + "0"),
            ("--head", "x" + HEAD),
            ("--head", "HEAD"),
            ("--pr", "7/x"),
            ("--repo", "o/r/x"),
            ("--repo", "o"),
            ("--pause", "-1"),
            ("--pause", "-60"),
        ):
            arguments = [part for pair in {**good, name: value}.items() for part in pair]
            with contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as ended:
                    self.with_github(self.answers([own_review(HEAD)]), lambda: evidence.main(arguments))
            self.assertEqual(ended.exception.code, 2, (name, value))
            self.assertEqual(self.asked, [])

    def test_the_call_of_gh(self):
        ended = mock.Mock(returncode=0, stdout=b"[1]\n[2]", stderr=b"")
        with mock.patch.object(evidence.subprocess, "run", return_value=ended) as run:
            self.assertEqual(evidence.ask_github("repos/o/r"), [[1], [2]])
        self.assertEqual(
            run.call_args.args, (["gh", "api", "--method", "GET", "--paginate", "repos/o/r"],)
        )
        self.assertEqual(run.call_args.kwargs["timeout"], 120)
        with mock.patch.object(evidence.subprocess, "run", return_value=ended) as run:
            evidence.ask_github("repos/o/r", 7)
        self.assertEqual(run.call_args.kwargs["timeout"], 7)

    def test_later_pages_are_read(self):
        answers = self.answers()
        answers["/pulls/7/reviews"] = [[own_review(OLD)], [own_review(HEAD)]]
        self.assertEqual(self.wait(answers)[0], ["this workflow"])

    def test_the_api_fails(self):
        for path in ("/pulls/7/reviews", "/issues/7/comments", "/check-runs"):
            answers = self.answers()
            answers[path] = evidence.ApiError("HTTP 502")
            self.assertEqual(self.wait(answers, tries=2), ([], [], "HTTP 502", ""))
        answers["/check-runs"] = [{"message": "Not Found"}]
        self.assertIsNotNone(self.wait(answers)[2])

    def test_the_api_fails_once(self):
        answers = self.answers()
        turns = iter([evidence.ApiError("HTTP 502"), [[]]])
        answers["/pulls/7/reviews"] = lambda: next(turns)
        self.assertEqual(self.wait(answers, tries=2), ([], [], None, ""))

    def test_gh_cannot_run_or_ends_with_an_error(self):
        for problem in (FileNotFoundError(), subprocess.TimeoutExpired("gh", 120)):
            with mock.patch.object(evidence.subprocess, "run", side_effect=problem):
                with self.assertRaises(evidence.ApiError):
                    evidence.ask_github("x")
        ended = mock.Mock(returncode=1, stdout=b"", stderr=b"gh: Not Found (HTTP 404)\nmore")
        with mock.patch.object(evidence.subprocess, "run", return_value=ended):
            with self.assertRaisesRegex(evidence.ApiError, "HTTP 404"):
                evidence.ask_github("x")

    def test_pages(self):
        self.assertEqual(evidence.pages_of("[1]\n[2] [3]"), [[1], [2], [3]])
        self.assertEqual(evidence.pages_of(""), [])
        with self.assertRaises(evidence.ApiError):
            evidence.pages_of("<html>")


class Report(unittest.TestCase):
    def report(self, found=(), error=None, why="ok", posted="true", stars=1):
        return evidence.report(HEAD, list(found), [], error, "", why, posted, stars)

    def test_exit_codes(self):
        self.assertEqual(self.report(["CodeAnt"])[3], 0)
        self.assertEqual(self.report()[3], 1)
        self.assertEqual(self.report(error="HTTP 502")[3], 2)

    def test_a_finished_claude_run_is_not_evidence(self):
        lines, _, problem, code = self.report(why="ok", posted="true")
        self.assertEqual(code, 1)
        self.assertIn("No finished automated review", problem)

    def test_an_api_error_is_not_called_a_missing_review(self):
        problem = self.report(error="HTTP 502")[2]
        self.assertIn("could not be asked", problem)
        self.assertNotIn("No finished", problem)

    def test_every_reason_has_its_own_text(self):
        shell = (HERE.parent / "workflows" / "review.yml").read_text(encoding="utf-8")
        named = set(re.findall(r"why=([a-z][a-z-]*)", shell)) | set(findings.REASONS)
        named |= set(re.findall(r":-([a-z][a-z-]*)\}", shell))
        self.assertEqual(named, set(evidence.CLAUDE))
        for why in ("", "::error::x"):
            self.assertIn("without saying why", self.report(why=why)[0][1])
            self.assertIn("cancelled by a re-run of an older run", self.report(why=why)[0][1])

    def test_asking_claude_again_is_named_where_it_can_help(self):
        for why in ("error", "time", "no-token", "incomplete", "sign-in-unreachable", "install", ""):
            self.assertIn("re-run all jobs to ask Claude again", self.report(why=why)[2])
        for why in ("fork", "empty", "too-large"):
            self.assertNotIn("ask Claude again", self.report(why=why)[2])
        # A re-run keeps the account of the first run and can be refused again.
        lines, _, problem, _ = self.report(why="sign-in-refused")
        self.assertNotIn("re-run all jobs", problem)
        self.assertIn("as the repository owner, look at the changes under .github/ and then start a new run", problem)
        self.assertIn("The Claude job says where to look.", lines[1])
        self.assertNotIn("reason is in the Console", lines[1])

    def test_not_posted_is_said(self):
        self.assertIn("could not be posted", self.report(posted="")[0][1])

    def test_star_notice(self):
        self.assertEqual(self.report(["CodeAnt"], stars=9)[1], "")
        self.assertIn("10 stars", self.report(["CodeAnt"], stars=10)[1])
        self.assertEqual(self.report(["CodeRabbit"], stars=10)[1], "")


class Workflow(unittest.TestCase):
    """Lines of review.yml that the promise of the check rests on.

    A test that fails here asks whether the change to the workflow is meant.
    """

    def setUp(self):
        text = (HERE.parent / "workflows" / "review.yml").read_text(encoding="utf-8")
        # A comment must not stand in for the line it speaks about.
        lines = [line for line in text.split("\n") if not line.lstrip().startswith("#")]
        self.text = "\n".join(lines)
        start = [self.text.index(f"\n  {job}:\n") for job in ("claude", "post", "present")]
        self.top = self.text[: start[0]]
        self.claude = self.text[start[0] : start[1]]
        self.post = self.text[start[1] : start[2]]
        self.present = self.text[start[2] :]

    def test_the_trigger(self):
        self.assertNotIn("pull_request_target", self.text)
        self.assertRegex(
            self.top,
            r"\non:\n  pull_request:\n"
            r"    types: \[opened, synchronize, ready_for_review, reopened\]\n\npermissions: \{\}\n",
        )

    def test_what_each_job_may_do(self):
        for job, allowed in (
            (self.claude, ["contents: read", "id-token: write"]),
            (self.post, ["pull-requests: write"]),
            (self.present, ["contents: read", "pull-requests: read", "checks: read"]),
        ):
            blocks = re.findall(r"\n    permissions:\n((?:      .*\n)+)", job)
            self.assertEqual([block.split("\n") for block in blocks], [[f"      {a}" for a in allowed] + [""]])
        self.assertEqual(len(re.findall(r"permissions:", self.text)), 4)
        self.assertEqual(self.text.count("id-token"), 1)

    def test_who_gets_the_token(self):
        self.assertIn("SAME_REPO: ${{ github.event.pull_request.head.repo.full_name == github.repository }}", self.claude)
        # Each step needs the one before, and the first of them the gate.
        self.assertEqual(
            re.findall(r"(?m)^ +if: (.*)$", self.claude),
            [
                "${{ !github.event.pull_request.draft }}",
                "steps.gate.outputs.why == 'ok'",
                "steps.checkout.outcome == 'success'",
                "steps.prepare.outcome == 'success'",
                "steps.install.outcome == 'success' && steps.gate.outputs.auth == 'federation'",
                "steps.install.outcome == 'success' &&"
                " (steps.signin.outcome == 'success' || steps.gate.outputs.auth == 'token')",
                "${{ !cancelled() }}",
            ],
        )
        ids = [f"ANTHROPIC_{name}_ID" for name in ("FEDERATION_RULE", "ORGANIZATION", "SERVICE_ACCOUNT")]
        given = [f"{name}: ${{{{ secrets.{name} }}}}" for name in (*ids, "ANTHROPIC_WORKSPACE_ID")]
        gate, signin, review = (self.step(name) for name in ("Can Claude be asked", "Check the sign-in", "Review"))
        lines = {step: [line.strip() for line in step.split("\n") if "secrets." in line] for step in (gate, signin, review)}
        # The gate only sees whether they are there.
        has = ("HAS_RULE", "HAS_ORGANIZATION", "HAS_ACCOUNT", "HAS_TOKEN")
        self.assertEqual(
            lines[gate],
            [f"{h}: ${{{{ secrets.{name} != '' }}}}" for h, name in zip(has, (*ids, "CLAUDE_CODE_OAUTH_TOKEN"))],
        )
        self.assertEqual(lines[signin], given)
        self.assertEqual(
            lines[review],
            [
                *given,
                "CLAUDE_CODE_OAUTH_TOKEN:"
                " ${{ steps.gate.outputs.auth == 'token' && secrets.CLAUDE_CODE_OAUTH_TOKEN || '' }}",
            ],
        )
        # And no other step or job sees any.
        self.assertEqual(self.text.count("secrets."), sum(map(len, lines.values())))

    def step(self, name):
        """One step of the first job, without its comments."""
        return re.search(rf"(?ms)^      - name: {re.escape(name)}\n.*?(?=^      - |\Z)", self.claude)[0]

    def test_the_order_of_the_gate(self):
        gate = self.step("Can Claude be asked")
        self.assertEqual(
            re.findall(r"(?:if|elif|else)\b[^\n]*?\bwhy=[^\n]*", gate),
            [
                'if [ "$SAME_REPO" != "true" ]; then why=fork',
                'if [ "${#missing[@]}" -eq 0 ]; then why=ok auth=federation',
                'elif [ "$HAS_TOKEN" = "true" ]; then why=ok auth=token',
                'elif [ "${#missing[@]}" -lt 3 ]; then why=incomplete',
                "else why=no-token",
            ],
        )
        for h, name in (("RULE", "FEDERATION_RULE"), ("ORGANIZATION", "ORGANIZATION"), ("ACCOUNT", "SERVICE_ACCOUNT")):
            self.assertIn(f'[ "$HAS_{h}" = "true" ] || missing+=(ANTHROPIC_{name}_ID)\n', gate)

    def test_claude_code_gets_one_way_to_sign_in(self):
        review = self.step("Review")
        both, federation = review[: review.index("\n            federation)")], review[review.index("\n            federation)") :]
        federation, token = federation.split("\n            token)")
        token = token[: token.index(";;")]

        def hidden(part):
            return {name for line in re.findall(r"hide\+?=\((.*?)\)", part) for name in re.findall(r"-u (\w+)", line)}

        self.assertEqual(
            hidden(both),
            {
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_PROFILE",
                "ANTHROPIC_IDENTITY_TOKEN",
                "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
                "ACTIONS_ID_TOKEN_REQUEST_URL",
            },
        )
        self.assertEqual(hidden(federation), {"CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_WORKSPACE_ID"})
        self.assertIn('if [ -z "$ANTHROPIC_WORKSPACE_ID" ]; then hide+=(-u ANTHROPIC_WORKSPACE_ID); fi\n', federation)
        self.assertEqual(
            hidden(token),
            {
                "ANTHROPIC_FEDERATION_RULE_ID",
                "ANTHROPIC_ORGANIZATION_ID",
                "ANTHROPIC_SERVICE_ACCOUNT_ID",
                "ANTHROPIC_WORKSPACE_ID",
                "ANTHROPIC_IDENTITY_TOKEN_FILE",
            },
        )
        self.assertEqual(self.text.count('"$RUNNER_TEMP/claude" \\\n            -p '), 1)

    def test_the_token_folder(self):
        review = self.step("Review")
        self.assertEqual(re.findall(r'(?m)^ +id=(.*)$', review), ['"$RUNNER_TEMP/id"'])
        self.assertIn('cd "$RUNNER_TEMP/work"\n', review)
        self.assertEqual(re.findall(r"IDENTITY_TOKEN_FILE=(.*)", review), ['"$id/token"'])
        self.assertRegex(review, r'umask 077\n +mkdir "\$id"\n')
        self.assertIn("printf '%s' \"$identity\" > \"$id/next\" && mv -f \"$id/next\" \"$id/token\"\n", review)
        self.assertIn("trap finish EXIT\n", review)
        self.assertIn('\n            while sleep 20 && kill -0 "$$"; do\n', review)
        self.assertIn('\n            if [ -n "$claude" ]; then kill "$claude" 2> /dev/null || true; fi\n', review)

    def test_no_token_can_reach_the_log(self):
        self.assertNotRegex(self.text, r"\bset -[a-z]*x|xtrace|bash -[a-z]*x")
        self.assertNotRegex(self.text, r"\b(printenv|declare -p|export -p)\b|\benv *(\n|\||>)")
        for call in re.findall(r"\bcurl (?:[^\n]*\\\n)*[^\n]*", self.text):
            self.assertRegex(call, r"\Acurl -f?sSL? --proto '=https' ")
            self.assertNotRegex(call, r" (-v|--verbose|--trace\S*|-i|--include|-D|--dump-header|-o /dev/std\w+)\b")
            # Not among the arguments, which other processes can read.
            self.assertNotRegex(call, r"REQUEST_TOKEN|\$identity|\$ANTHROPIC_")
        secret = r"\$\{?(identity|answer|ACTIONS_ID_TOKEN_REQUEST_TOKEN|ANTHROPIC_\w+|CLAUDE_CODE_OAUTH_TOKEN)\b"
        for line in self.text.split("\n"):
            self.assertNotRegex(line, r"\b(echo|tee|cat)\b.*" + secret)
            if re.search(r"\bprintf\b.*" + secret, line):
                self.assertRegex(line, r' \|$|> "\$id/next" && ')
        # Never handed on to a later step.
        self.assertNotIn("access_token", self.text)
        self.assertNotRegex(self.text, r"GITHUB_ENV|" + secret + r'[^\n]*GITHUB_(OUTPUT|STEP_SUMMARY)')
        self.assertIn("keep_fresh < /dev/null > /dev/null 2>&1 &\n", self.text)

    def test_errors_of_curl_and_jq(self):
        signin, review = self.step("Check the sign-in"), self.step("Review")
        # No call may hang until the step ends.
        self.assertEqual(re.findall(r"curl .*?--max-time (\d+)", signin), ["15", "20"])
        self.assertEqual(re.findall(r"curl .*?--max-time (\d+)", review), ["15"])
        self.assertEqual((signin.count("curl "), review.count("curl ")), (2, 1))
        # jq can quote what it could not read.
        for step in (signin, review):
            self.assertIn("jq -r '.value // empty' 2> /dev/null)\" || return 1\n", step)
        self.assertIn("""// "none")' 2> /dev/null)" || answer=""\n""", signin)

    def test_what_claude_code_said_is_not_in_the_log(self):
        # Only review_findings.py reads these files, and it cleans what it prints.
        self.assertEqual(
            [line.strip() for line in self.text.split("\n") if re.search(r"errors\.txt|events\.jsonl", line)],
            [
                '> "$RUNNER_TEMP/events.jsonl" 2> "$RUNNER_TEMP/errors.txt" &',
                '--events "$RUNNER_TEMP/events.jsonl" --errors "$RUNNER_TEMP/errors.txt" \\',
            ],
        )

    def test_the_folders_of_claude_code(self):
        # Outside the folder that the model may read.
        self.assertIn('\n          export CLAUDE_CONFIG_DIR="$RUNNER_TEMP/claude-config"\n', self.step("Review"))
        # Every line that names one of them. None can print what is in a file.
        lines = [
            line.strip()
            for line in self.text.split("\n")
            if re.search(r"CLAUDE_CONFIG_DIR|claude-config|\.config\b|anthropic/|\$\{?HOME\b", line)
        ]
        lines = [line for line in lines if not line.startswith("--settings ")]
        listing = 'find "$HOME/.config/anthropic" "$CLAUDE_CONFIG_DIR" -maxdepth 3 -type f -print 2> /dev/null |'
        self.assertEqual(
            lines,
            ['export CLAUDE_CONFIG_DIR="$RUNNER_TEMP/claude-config"', 'mkdir -p "$CLAUDE_CONFIG_DIR"', listing],
        )
        for line in lines:
            self.assertNotRegex(line, r"\b(cat|head|tail|less|more|xargs)\b|-exec|< ")
        # What the names go through: it reads the pipe, and no file.
        after = self.step("Review").split(listing + "\n")[1].split("\n")
        self.assertEqual(
            [line.strip() for line in after[:3]],
            [
                "LC_ALL=C tr -c 'A-Za-z0-9._/\\n-' '?' |",
                "sed -nE 's/[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}/ID/g; s/(fdrl|svac|wrkspc|fdis)_[A-Za-z0-9_-]+|sk-ant-[A-Za-z0-9_-]+/ID/g; 1,40p; $='",
                'exit "$code"',
            ],
        )

    def test_a_failure_does_not_end_the_claude_job(self):
        steps = re.findall(r"(?ms)^      - name: ([^\n]*)\n(.*?)(?=^      - |\Z)", self.claude)
        self.assertEqual(
            [
                (name, "\n        continue-on-error: true\n" in step, re.findall(r"(?m)^        timeout-minutes: (\d+)$", step))
                for name, step in steps
            ],
            [
                ("Can Claude be asked", False, []),
                ("Check out the merge commit", True, []),
                ("Make the change ready", True, ["5"]),
                ("Get Claude Code", True, ["5"]),
                ("Check the sign-in", True, ["3"]),
                ("Review", True, ["25"]),
                ("Result", True, []),
            ],
        )

    def test_both_steps_fetch_the_identity_token_alike(self):
        found = re.findall(r"(?ms)^          fetch_identity\(\) \{\n.*?^          \}\n", self.claude)
        self.assertEqual(len(found), 2)
        self.assertEqual(found[0], found[1])
        self.assertIn("&audience=https://api.anthropic.com\"", found[0])

    def test_a_missing_sign_in_is_a_warning(self):
        warned = re.search(r'(?m)^ +(.*)\) echo "::warning::\$line" ;;$', self.step("Result"))[1].split(" | ")
        silent = {"ok", "fork", "empty", "too-large"} | set(findings.REASONS)
        self.assertEqual(set(warned), set(evidence.CLAUDE) - silent)

    def test_a_new_push_ends_the_claude_job(self):
        self.assertIn(
            "\n    concurrency:\n"
            "      group: review-${{ github.event.pull_request.number }}\n"
            "      cancel-in-progress: true\n",
            self.claude,
        )
        self.assertEqual(self.text.count("concurrency:"), 1)

    def test_checkouts_keep_no_token(self):
        self.assertEqual(self.text.count("uses: "), 2)
        self.assertEqual(len(re.findall(r"uses: actions/checkout@[0-9a-f]{40} ", self.text)), 2)
        self.assertEqual(self.text.count("persist-credentials: false\n"), 2)

    def test_how_claude_is_called(self):
        call = self.claude[self.claude.index('env "${hide[@]}"') : self.claude.index(" &\n          claude=$!")]
        self.assertEqual(
            [line.strip().removesuffix(" \\") for line in call.split("\n")],
            [
                'env "${hide[@]}" timeout --kill-after=30s 22m "$RUNNER_TEMP/claude"',
                '-p "$(cat "$RUNNER_TEMP/tools/review_prompt.md")"',
                f"--model {findings.MODEL}",
                "--effort high",
                """--settings '{"switchModelsOnFlag": false, "permissions": {"deny": ["Read(//proc/**)", "Read(/'"$id"'/**)", "Read(/'"$CLAUDE_CONFIG_DIR"'/**)", "Read(~/.config/anthropic/**)"]}}'""",
                '--tools "Read,Grep,Glob"',
                '--disallowedTools "mcp__*"',
                "--permission-mode dontAsk",
                "--restricted",
                "--safe-mode",
                "--strict-mcp-config",
                "--max-turns 60",
                '--max-budget-usd "$MAX_REVIEW_USD"',
                "--no-session-persistence",
                "--output-format stream-json --verbose",
                '--json-schema "$(cat "$RUNNER_TEMP/tools/review_schema.json")"',
                '< "$RUNNER_TEMP/change.diff"',
                '> "$RUNNER_TEMP/events.jsonl" 2> "$RUNNER_TEMP/errors.txt"',
            ],
        )
        for name, value in (
            ("CLAUDE_CODE_SUBAGENT_MODEL", findings.MODEL),
            ("CLAUDE_CODE_SUBAGENT_MODEL_FORCE", '"1"'),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", findings.MODEL),
            ("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB", '"1"'),
            ("CLAUDE_CODE_DISABLE_FILE_MENTIONS", '"1"'),
            ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", '"1000000"'),
            ("MAX_REVIEW_USD", '"5"'),
        ):
            self.assertIn(f"\n          {name}: {value}\n", self.claude)

    def test_the_program_is_checked_before_it_may_run(self):
        self.assertRegex(self.claude, r"\n          CLAUDE_SHA256: [0-9a-f]{64}\n")
        check = self.claude.index(
            '\n          echo "$CLAUDE_SHA256  $RUNNER_TEMP/claude" | sha256sum --check --strict -\n'
        )
        self.assertLess(check, self.claude.index('chmod +x "$RUNNER_TEMP/claude"'))
        step = self.claude[self.claude.index("- name: Get Claude Code") : check]
        self.assertIn("set -euo pipefail\n", step)

    def test_what_the_model_gets(self):
        lines = [line.strip() for line in self.claude.split("\n")]
        copy = 'git --attr-source="$base" worktree add --quiet --detach "$RUNNER_TEMP/work/repo" "$HEAD_SHA"'
        self.assertIn("base=\"$(git rev-parse 'HEAD^1')\"", lines)
        for later in (
            'rm "$RUNNER_TEMP/work/repo/.git"',
            'find "$RUNNER_TEMP/work" -type l -delete',
            'find "$RUNNER_TEMP/work" -type f \\',
        ):
            self.assertLess(lines.index(copy), lines.index(later))
        self.assertEqual(
            lines[lines.index('find "$RUNNER_TEMP/work" -type f \\') + 1],
            "\\( -name .gitignore -o -name .ignore -o -name .rgignore \\) -delete",
        )

    def test_a_draft_reports_under_another_name(self):
        # Under the real name, a result on a draft would count as a passed check.
        self.assertEqual(
            re.findall(r"(?m)^    name: (.*)$", self.present),
            [
                "${{ github.event.pull_request.draft == true"
                " && 'Automated review (starts when ready)' || 'Automated review present' }}"
            ],
        )

    def test_a_draft_is_not_looked_at(self):
        steps = re.split(r"(?m)^      - ", self.present)[1:]
        self.assertEqual(len(steps), 3)
        draft, *real = steps
        for step, compared in ((draft, "== true"), (real[0], "!= true"), (real[1], "!= true")):
            self.assertEqual(
                re.findall(r"(?m)^        if: (.*)$", step),
                [f"${{{{ always() && github.event.pull_request.draft {compared} }}}}"],
            )
        # Fixed text only.
        run = draft[draft.index("        run: ") :]
        self.assertRegex(run, r'\A        run: echo "::notice::[A-Za-z .;]+"\n\Z')
        self.assertIn("uses: actions/checkout@", real[0])
        self.assertIn("review_evidence.py", real[1])

    def test_marking_a_draft_ready_starts_the_review(self):
        condition = re.search(r"(?m)^    if: (.*)$", self.claude)[1]
        self.assertEqual(condition, "${{ !github.event.pull_request.draft }}")
        types = re.search(r"(?m)^    types: \[(.*)\]$", self.top)[1].split(", ")
        self.assertEqual(sorted(types), ["opened", "ready_for_review", "reopened", "synchronize"])

    def test_no_script_is_told_about_drafts(self):
        self.assertNotIn("DRAFT:", self.text)
        script = (HERE / "review_evidence.py").read_text(encoding="utf-8")
        self.assertNotIn("draft", script.lower())

    def test_no_other_job_takes_the_real_name(self):
        # A skipped job under that name would count as a passed check on a draft.
        names = re.findall(r"(?m)^    name: (.*)$", self.text)
        self.assertEqual(names[:-1], ["Claude review", "Post the review"])

    def test_the_review_is_posted_only_when_there_is_one(self):
        self.assertIn(
            "\n    needs: claude\n"
            "    if: ${{ !cancelled() && needs.claude.outputs.review != '' }}\n",
            self.text,
        )

    def test_the_last_job_is_never_skipped(self):
        self.assertEqual(re.findall(r"(?m)^    if: (.*)$", self.present), ["${{ always() }}"])
        self.assertIn("\n    needs: [claude, post]\n", self.present)
        self.assertNotIn("continue-on-error", self.present)
        for name, value in (
            ("GH_TOKEN", "github.token"),
            ("HEAD_SHA", "github.event.pull_request.head.sha"),
            ("CLAUDE_WHY", "needs.claude.outputs.why"),
            ("CLAUDE_POSTED", "needs.post.outputs.posted"),
        ):
            self.assertIn(f"\n          {name}: ${{{{ {value} }}}}\n", self.present)

    def test_the_last_job_decides_with_the_script_alone(self):
        # The other run line is the one for drafts.
        self.assertEqual(self.present.count(" run: "), 2)
        self.assertEqual(
            self.present[self.present.index("        run: |\n") :],
            "        run: |\n"
            "          python3 -I .github/scripts/review_evidence.py \\\n"
            '            --repo "$REPO" --pr "$PR" --head "$HEAD_SHA" --tries 26 --pause 60\n',
        )

    def test_the_last_job_has_time_for_the_script(self):
        limits = [int(n) for n in re.findall(r"timeout-minutes: (\d+)", self.present)]
        self.assertEqual(limits, [40, 5, 32])
        # The script ends first, also when its last call began just before that.
        self.assertLess(evidence.DEADLINE, (limits[2] - 2) * 60)
        self.assertLess(25 * 60, evidence.DEADLINE)


FAKE_CURL = r"""#!/usr/bin/env python3
import json, os, pathlib, sys
fake = pathlib.Path(os.environ["FAKE"])
said = sys.stdin.read()
mode = (fake / "mode").read_text()
access = "sk-ant-" + "oat01-" + "ACCESS"
with open(fake / "calls", "a") as file:
    file.write(json.dumps([sys.argv[1:], said]) + "\n")
if "api.anthropic.com/v1/oauth/token" not in sys.argv[-1]:
    n = len((fake / "calls").read_text().splitlines())
    print({"null": '{"value": null}', "html": "<html>", "text": '{"value": "no-token"}'}.get(mode, json.dumps({"value": f"eyJid{n}.p{n}.s{n}"})))
elif mode == "down":
    print("curl: (6) Could not resolve host", file=sys.stderr)
    print("\n000", end="")
    sys.exit(6)
elif mode in ("400", "401", "403", "429", "503"):
    print('{"error": "BODY-OF-ANSWER"}\n' + mode, end="")
elif mode == "odd":
    print('{"expires_in": "' + access + '"}\n200', end="")
else:
    print('{"access_token": "' + access + '",\n "expires_in": 598}\n200', end="")
"""
FAKE_CLAUDE = r"""#!/usr/bin/env python3
import json, os, pathlib, sys, time
fake = pathlib.Path(os.environ["FAKE"])
seen, name = [], os.environ.get("ANTHROPIC_IDENTITY_TOKEN_FILE")
end = time.monotonic() + (60 if (fake / "mode").read_text() == "long" else 1)
modes = [oct(os.stat(p).st_mode & 0o777) for p in (name, os.path.dirname(name))] if name else []
own = pathlib.Path(os.environ["CLAUDE_CONFIG_DIR"])
sdk = pathlib.Path(os.environ["HOME"], ".config/anthropic")
for path in (own / ".credentials.json", own / "a/b/three", own / "a/b/c/four", sdk / "credentials/::error::x.json",
             sdk / "credentials/fdrl_01SECRETID.json", sdk / "sk-ant-oat01-ABC.json",
             own / "01234567-89ab-cdef-0123-456789abcdef.txt", *(own / f"many/{n}" for n in range(60))):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("FILE-SECRET")
print("OUT-SECRET", flush=True)
print("ERR-SECRET", file=sys.stderr, flush=True)
while time.monotonic() < end:
    # It goes on without the token file, so that only a signal ends it early.
    if name and os.path.exists(name):
        try:
            seen.append(pathlib.Path(name).read_text())
        except FileNotFoundError:
            pass
    (fake / "part").write_text(json.dumps([dict(os.environ), sys.argv[1:], modes, seen]))
    os.replace(fake / "part", fake / "claude")
    time.sleep(0.01)
sys.exit(3)
"""


@unittest.skipUnless(sys.platform == "linux" and shutil.which("jq"), "needs Linux and jq")
class SignIn(unittest.TestCase):
    """The shell of the sign-in, run with stand-ins for curl, sleep and Claude Code."""

    IDS = {
        "ANTHROPIC_FEDERATION_RULE_ID": "fdrl_SECRET",
        "ANTHROPIC_ORGANIZATION_ID": "org-SECRET",
        "ANTHROPIC_SERVICE_ACCOUNT_ID": "svac_SECRET",
        "ANTHROPIC_WORKSPACE_ID": "",
    }

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = pathlib.Path(folder.name)
        self.temp = self.folder / "temp"
        for name in ("bin", "temp/work", "temp/tools"):
            (self.folder / name).mkdir(parents=True)
        for name in ("tools/review_prompt.md", "tools/review_schema.json", "change.diff"):
            (self.temp / name).write_text("x", encoding="utf-8")
        for path, text in (
            (self.folder / "bin/curl", FAKE_CURL),
            (self.temp / "claude", FAKE_CLAUDE),
            (self.folder / "bin/sleep", f"#!/bin/sh\nexec {shutil.which('sleep')} 0.1\n"),
        ):
            path.write_text(text, encoding="utf-8")
            path.chmod(0o755)

    def start(self, step, mode="", **names):
        text = (HERE.parent / "workflows" / "review.yml").read_text(encoding="utf-8")
        shell = re.search(
            rf"(?ms)^      - name: {re.escape(step)}\n.*?^        run: \|\n(.*?)(?=^ {{0,8}}\S)", text
        )[1]
        (self.folder / "step.sh").write_text(textwrap.dedent(shell), encoding="utf-8")
        (self.folder / "mode").write_text(mode, encoding="utf-8")
        for name in ("out", "summary", "calls"):
            (self.folder / name).write_text("", encoding="utf-8")
        names = {
            "PATH": f"{self.folder / 'bin'}:{os.environ['PATH']}",
            "FAKE": str(self.folder),
            "HOME": str(self.folder / "home"),
            "RUNNER_TEMP": str(self.temp),
            "GITHUB_OUTPUT": str(self.folder / "out"),
            "GITHUB_STEP_SUMMARY": str(self.folder / "summary"),
            "ACTIONS_ID_TOKEN_REQUEST_URL": "https://id.example/?x=1",
            "ACTIONS_ID_TOKEN_REQUEST_TOKEN": "REQUEST-SECRET",
            **names,
        }
        # As the runner starts it. The output goes to a file, so that a process
        # that is left over cannot hold the test up.
        with open(self.folder / "log", "wb") as log:
            return subprocess.Popen(
                ["bash", "-e", str(self.folder / "step.sh")], env=names, stdout=log, stderr=subprocess.STDOUT
            )

    def read(self, name):
        return (self.folder / name).read_text(encoding="utf-8")

    def run_step(self, step, mode="", **names):
        code = self.start(step, mode, **names).wait(timeout=60)
        said = self.read("log") + self.read("summary") + self.read("out")
        self.assertNotRegex(said, r"SECRET|ACCESS|BODY-OF-ANSWER|eyJ")
        out = dict(line.split("=", 1) for line in self.read("out").splitlines())
        return code, out, said

    def calls(self):
        return [json.loads(line) for line in self.read("calls").splitlines()]

    def left(self):
        """The processes of this test that still run."""
        found, mark = [], f"FAKE={self.folder}".encode()
        for path in pathlib.Path("/proc").glob("[0-9]*/environ"):
            with contextlib.suppress(OSError):
                if mark in path.read_bytes().split(b"\0"):
                    found.append(int(path.parent.name))
        return found

    def until(self, true):
        end = time.monotonic() + 10
        while not true():
            self.assertLess(time.monotonic(), end, "waited too long")
            time.sleep(0.02)

    def test_the_gate(self):
        everything = {f"HAS_{name}": "true" for name in ("RULE", "ORGANIZATION", "ACCOUNT", "TOKEN")}
        none = dict.fromkeys(everything, "false")
        for same, has, why, auth in (
            ("false", everything, "fork", "none"),
            ("", everything, "fork", "none"),
            ("true", everything, "ok", "federation"),
            ("true", {**everything, "HAS_TOKEN": "false"}, "ok", "federation"),
            ("true", {**none, "HAS_TOKEN": "true"}, "ok", "token"),
            ("true", {**everything, "HAS_RULE": "false"}, "ok", "token"),
            ("true", {**none, "HAS_RULE": "true"}, "incomplete", "none"),
            ("true", none, "no-token", "none"),
        ):
            code, out, said = self.run_step("Can Claude be asked", SAME_REPO=same, **has)
            self.assertEqual((code, out), (0, {"why": why, "auth": auth}))
            lacks = [
                name
                for name, there in (
                    ("ANTHROPIC_FEDERATION_RULE_ID", has["HAS_RULE"]),
                    ("ANTHROPIC_ORGANIZATION_ID", has["HAS_ORGANIZATION"]),
                    ("ANTHROPIC_SERVICE_ACCOUNT_ID", has["HAS_ACCOUNT"]),
                )
                if there != "true"
            ]
            if same == "true" and len(lacks) in (1, 2):
                self.assertIn(f"::warning::The setup of workload identity federation is incomplete. Missing secrets: {' '.join(lacks)}.\n", said)
            else:
                self.assertNotIn("incomplete", said)

    def test_a_good_sign_in(self):
        for workspace in ("", "wrkspc_SECRET"):
            code, out, said = self.run_step("Check the sign-in", **{**self.IDS, "ANTHROPIC_WORKSPACE_ID": workspace})
            self.assertEqual((code, out), (0, {}))
            self.assertEqual(said, "Sign-in check: status 200, lifetime in seconds: 598\n")
            (asked, header), (sent, body) = self.calls()
            self.assertEqual(header, "Authorization: Bearer REQUEST-SECRET")
            self.assertEqual(asked[-1], "https://id.example/?x=1&audience=https://api.anthropic.com")
            self.assertNotRegex(" ".join(asked + sent), "SECRET|eyJ")
            expected = {
                "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
                "assertion": "eyJid1.p1.s1",
                "federation_rule_id": "fdrl_SECRET",
                "organization_id": "org-SECRET",
                "service_account_id": "svac_SECRET",
            }
            self.assertEqual(json.loads(body), expected | ({"workspace_id": workspace} if workspace else {}))

    def test_a_sign_in_that_fails(self):
        for mode, why, tries, text in (
            ("401", "sign-in-refused", 1, "refused with status 401. The rule in the Claude Console accepts only runs"),
            ("403", "sign-in-refused", 1, "refused with status 403. The rule in the Claude Console accepts only runs"),
            ("400", "sign-in-refused", 1, "The authentication history in the Claude Console does not list this."),
            ("down", "sign-in-unreachable", 3, "It was not refused."),
            ("429", "sign-in-unreachable", 3, "It was not refused."),
            ("503", "sign-in-unreachable", 3, "It was not refused."),
            ("odd", "sign-in-unreachable", 3, "It was not refused."),
            ("null", "no-identity", 3, "GitHub gave this job no identity token"),
            ("html", "no-identity", 3, "GitHub gave this job no identity token"),
            ("text", "no-identity", 3, "GitHub gave this job no identity token"),
        ):
            with self.subTest(mode):
                code, out, said = self.run_step("Check the sign-in", mode, **self.IDS)
                self.assertEqual((code, out), (1, {"why": why}))
                self.assertIn(text, self.read("summary"))
                bodies = [json.loads(said)["assertion"] for _, said in self.calls() if said.startswith("{")]
                self.assertEqual(len(bodies), 0 if why == "no-identity" else tries)
                # A used identity token is never sent again.
                self.assertEqual(len(set(bodies)), len(bodies))

    def claude(self):
        return json.loads(self.read("claude"))

    def test_the_review_with_federation(self):
        names = {**self.IDS, "ANTHROPIC_API_KEY": "", "CLAUDE_CODE_OAUTH_TOKEN": ""}
        code, out, said = self.run_step("Review", AUTH="federation", MAX_REVIEW_USD="7", **names)
        self.assertEqual((code, out), (3, {"code": "3"}))
        env, arguments, modes, seen = self.claude()
        kept = {n: v for n, v in env.items() if re.match("ANTHROPIC_|ACTIONS_|CLAUDE_CODE_OAUTH", n)}
        expected = {n: v for n, v in self.IDS.items() if v}
        self.assertEqual(kept, expected | {"ANTHROPIC_IDENTITY_TOKEN_FILE": str(self.temp / "id/token")})
        self.assertEqual(modes, ["0o600", "0o700"])
        settings = json.loads(arguments[arguments.index("--settings") + 1])
        self.assertEqual(
            settings["permissions"]["deny"],
            [
                "Read(//proc/**)",
                f"Read(/{self.temp}/id/**)",
                f"Read(/{env['CLAUDE_CONFIG_DIR']}/**)",
                "Read(~/.config/anthropic/**)",
            ],
        )
        self.assertEqual(env["CLAUDE_CONFIG_DIR"], str(self.temp / "claude-config"))
        self.assertEqual(arguments[arguments.index("--max-budget-usd") + 1], "7")
        # New ones while it runs, and never a part of one.
        self.assertGreater(len(set(seen)), 2)
        for token in seen:
            self.assertRegex(token, r"\AeyJid(\d+)\.p\1\.s\1\Z")
        self.assertRegex(said, r"Identity token: renewed [1-9]\d* times, failed 0 times\n")
        self.assertFalse((self.temp / "id").exists())
        # A child of the ended loop can take a moment to go.
        self.until(lambda: not self.left())

    def test_the_names_of_the_files_claude_code_left(self):
        # run_step looks for what is in them.
        said = self.run_step("Review", AUTH="federation", **self.IDS)[2]
        names = said.split("at most 40 names:\n")[1].splitlines()
        names = names[: next(n for n, line in enumerate(names) if not line.startswith("/"))]
        self.assertEqual(len(names), 40)
        # The folder with few files comes first, so the limit cannot hide it.
        sdk = f"{self.folder}/home/.config/anthropic"
        self.assertEqual(
            sorted(names[:3]),
            sorted([f"{sdk}/credentials/??error??x.json", f"{sdk}/credentials/ID.json", f"{sdk}/ID.json"]),
        )
        self.assertNotIn("four", said)
        self.assertNotIn("0123-456789abcdef", said)
        # An ID of the sign-in or a key in a name is left out too.
        self.assertNotIn("SECRETID", said)
        self.assertNotIn("oat01", said)
        # Only 40 names are printed, so the line after them says how many files there are:
        # 3 of the SDK, and of Claude Code 60, the credentials, the one with a UUID and "three".
        after = said.split("at most 40 names:\n")[1].splitlines()
        self.assertEqual(after[40], "66")

    def test_a_failed_renewal_keeps_the_old_token(self):
        step = self.start("Review", "long", AUTH="federation", **self.IDS)
        self.until(lambda: (self.folder / "claude").exists())
        (self.folder / "mode").write_text("null", encoding="utf-8")
        self.until(lambda: (self.temp / "id/failed").stat().st_size > 1)
        self.assertRegex((self.temp / "id/token").read_text(), r"\AeyJid\d+\.p\d+\.s\d+\Z")
        step.terminate()
        self.assertEqual(step.wait(timeout=10), 143)
        self.assertRegex(self.read("log"), r"failed [1-9]\d* times\n")
        self.until(lambda: not self.left())

    def test_no_identity_token_starts_no_review(self):
        code, out, _ = self.run_step("Review", "null", AUTH="federation", **self.IDS)
        self.assertEqual((code, out), (1, {"why": "no-identity"}))
        self.assertFalse((self.folder / "claude").exists())
        self.assertFalse((self.temp / "id").exists())

    def test_the_review_with_the_subscription_token(self):
        blank = dict.fromkeys(self.IDS, "")
        code, out, _ = self.run_step("Review", AUTH="token", CLAUDE_CODE_OAUTH_TOKEN="sub-SECRET", **blank)
        self.assertEqual((code, out), (3, {"code": "3"}))
        kept = {n: v for n, v in self.claude()[0].items() if re.match("ANTHROPIC_|ACTIONS_|CLAUDE_CODE_OAUTH", n)}
        self.assertEqual(kept, {"CLAUDE_CODE_OAUTH_TOKEN": "sub-SECRET"})
        self.assertEqual(self.calls(), [])
        self.assertEqual(self.run_step("Review", AUTH="none")[0], 1)

    def test_a_cancelled_review_leaves_nothing(self):
        for sent, code in ((signal.SIGINT, 130), (signal.SIGTERM, 143)):
            step = self.start("Review", "long", AUTH="federation", **self.IDS)
            self.until(lambda: (self.folder / "claude").exists())
            step.send_signal(sent)
            # The runner waits 7.5 seconds before it sends the next signal.
            self.assertEqual(step.wait(timeout=5), code)
            self.assertFalse((self.temp / "id").exists())
            self.until(lambda: not self.left())
            (self.folder / "claude").unlink()

    def test_a_killed_shell_ends_the_loop(self):
        step = self.start("Review", "long", AUTH="federation", **self.IDS)
        self.until(lambda: (self.folder / "claude").exists())
        step.kill()
        step.wait(timeout=5)
        self.until(lambda: not (self.temp / "id").exists())
        # The runner itself ends the program then.
        for process in self.left():
            with contextlib.suppress(OSError):
                os.kill(process, signal.SIGKILL)
        self.until(lambda: not self.left())

    def test_the_result_says_why(self):
        good = {"GATE": "ok", "PREPARE": "success", "INSTALL": "success", "SIGNIN": "success", "AUTH": "federation"}
        for changes, why in (
            ({"GATE": "incomplete"}, "incomplete"),
            ({"SIGNIN": "failure", "SIGNIN_WHY": "sign-in-refused"}, "sign-in-refused"),
            ({"SIGNIN": "failure"}, "sign-in-unreachable"),
            ({"REVIEW_WHY": "no-identity"}, "no-identity"),
        ):
            code, out, said = self.run_step("Result", **{**good, **changes})
            self.assertEqual((code, out), (0, {"why": why}))
            self.assertIn(f"::warning::Claude did not review this commit (reason: {why}).", said)
        (self.temp / "tools/review_findings.py").write_text("print('findings')", encoding="utf-8")
        for changes, way in (({}, "workload identity federation"), ({"AUTH": "token", "SIGNIN": "skipped"}, "the subscription token")):
            self.assertIn("findings\n", self.run_step("Result", HEAD_SHA=HEAD, **{**good, **changes})[2])
            self.assertIn(f"Way to sign in to Claude: {way}", self.read("summary"))


class Diff(unittest.TestCase):
    """The `git diff` of the workflow, run on small repositories."""

    IGNORE = b'[submodule "d"]\n\tpath = vendor/d\n\turl = https://e.example/d\n\tignore = all\n'

    def git(self, *arguments, data=None):
        run = subprocess.run(
            ["git", *arguments], cwd=self.folder, env=self.names, input=data, capture_output=True, check=True
        )
        return run.stdout.decode("utf-8", "replace")

    def commit(self, files, submodule, *parents):
        """A commit of all files that are named. A submodule is only an id."""
        self.git("read-tree", "--empty")
        for name, data in files.items():
            blob = self.git("hash-object", "-w", "--stdin", data=data).strip()
            self.git("update-index", "--add", "--cacheinfo", f"100644,{blob},{name}")
        if submodule:
            self.git("update-index", "--add", "--cacheinfo", f"160000,{submodule},vendor/d")
        options = [part for parent in parents for part in ("-p", parent)]
        return self.git("commit-tree", self.git("write-tree").strip(), *options, "-m", "x").strip()

    def diff(self, base, change):
        """What the workflow shows of a pull request; both are (files, submodule)."""
        workflow = (HERE.parent / "workflows" / "review.yml").read_text(encoding="utf-8")
        command = re.search(r'\n +(git --attr-source="\$base" -c .*?) > "\$RUNNER_TEMP', workflow, re.DOTALL)
        with tempfile.TemporaryDirectory() as folder:
            self.folder = folder
            # Nothing of the person's own git setup.
            config = pathlib.Path(folder) / "config"
            config.write_text("[user]\nname = t\nemail = t@e.example\n", encoding="utf-8")
            self.names = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
            self.names |= {"GIT_CONFIG_GLOBAL": str(config), "GIT_CONFIG_NOSYSTEM": "1"}
            self.git("init", "-q")
            old = self.commit(*base)
            new = self.commit(*change, old)
            merge = self.commit(*change, old, new)
            self.git("checkout", "-q", "--force", "--detach", merge)
            words = shlex.split(command[1].replace("\\\n", " ").replace("$base", old))
            self.assertEqual(words[0], "git")
            return self.git(*words[1:])

    def test_a_submodule_cannot_be_hidden(self):
        one, two = "1" * 40, "2" * 40
        files = {"a.rs": b"a\n"}
        added = self.diff((files, None), ({**files, ".gitmodules": self.IGNORE}, one))
        self.assertIn(f"+Subproject commit {one}", added)
        files[".gitmodules"] = self.IGNORE
        moved = self.diff((files, one), (files, two))
        self.assertIn(f"-Subproject commit {one}\n+Subproject commit {two}", moved)

    def test_attributes_come_from_the_base(self):
        change = {"a.rs": b"new\n", ".gitattributes": b"*.rs -diff\n"}
        shown = self.diff(({"a.rs": b"old\n"}, None), (change, None))
        self.assertIn("-old\n+new\n", shown)
        shown = self.diff(({**change, "a.rs": b"old\n"}, None), ({"a.rs": b"new\n"}, None))
        self.assertEqual(findings.read_diff(shown)[1], ["a.rs"])

    def test_a_file_with_a_nul_byte_is_named(self):
        shown = self.diff(({"a.rs": b"old\n"}, None), ({"a.rs": b"n\0w\n", "i.png": b"\0"}, None))
        self.assertEqual(findings.read_diff(shown), ({}, ["a.rs", "i.png"]))


DIFF = """\
diff --git a/src/a.rs b/src/a.rs
index 111..222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,4 +1,5 @@ fn main() {
 one
-two
+two changed
++++ b/not/a/header.rs
 three
 four
@@ -20 +21,2 @@
-old
+new
+newer
\\ No newline at end of file
diff --git a/gone.rs b/gone.rs
deleted file mode 100644
--- a/gone.rs
+++ /dev/null
@@ -1 +0,0 @@
-x
diff --git a/icon.png b/icon.png
Binary files a/icon.png and b/icon.png differ
diff --git a/hidden.rs b/hidden.rs
Binary files /dev/null and b/hidden.rs differ
diff --git "a/odd\\tname.rs" "b/odd\\tname.rs"
--- "a/odd\\tname.rs"
+++ "b/odd\\tname.rs"
@@ -0,0 +1 @@
+x
"""


def finding(**changes):
    base = {"file": "src/a.rs", "line": 2, "severity": "medium", "title": "T", "detail": "D"}
    return {**base, **changes}


def built(*found, summary="Fine."):
    texts = findings.build({"summary": summary, "findings": list(found)}, DIFF, HEAD)
    return tuple(json.loads(text) for text in texts)


class Clean(unittest.TestCase):
    def test_marker(self):
        for text in (
            findings.marker(HEAD),
            findings.marker(HEAD).upper(),
            findings.marker(HEAD).replace("-review", "-re\u200bview"),
            findings.marker(HEAD).replace("<!--", "<\u2060!--"),
            findings.marker(HEAD).replace("-review", "-re\u3164view"),
        ):
            cleaned = findings.clean(text, 500)
            self.assertNotIn("<!--", cleaned)
            self.assertNotIn("deskhawk-review", cleaned.lower())

    def test_mentions(self):
        for text in ("@name", "ask @org/team", "`@name`", "a@b.example", "@\u200b@name", "&#64;name"):
            cleaned = findings.clean(text, 500)
            self.assertIsNone(re.search(r"@[A-Za-z0-9]|&#", cleaned), cleaned)

    def test_html_links_and_references(self):
        text = "<!-- hidden --> <img src=x> </p> [a](https://e.example) ![b](//e) www.e.example #12 GH-3 [r]: x"
        cleaned = findings.clean(text, 500)
        self.assertIsNone(re.search(r"<[A-Za-z/!?]|://|www\.|\]\(|\]:|!\[|#\d|GH-\d", cleaned), cleaned)

    def test_math_and_blocks(self):
        self.assertEqual(findings.clean("$\\phantom{x}$", 99), "$\u200b\\phantom{x}$\u200b")
        for text in ("# a", "> a", "- a", "+ a", "* a", "1. a", "12) a", "=== a", "| a", "___"):
            for start in ("", " \n", "\u200b"):
                self.assertEqual(findings.clean(start + text, 99), "\u200b" + text)
        self.assertEqual(findings.clean("a - b * c 1. d", 99), "a - b * c 1. d")

    def test_unseen_characters(self):
        for code in (0x34F, 0x115F, 0x2800, 0x3164, 0xFFA0, 0xFE0F, 0xE0100, 0xAD, 0x2066, 0x378, 0xE000):
            self.assertEqual(findings.clean(f"a{chr(code)}b", 99), "ab", hex(code))

    def test_log_text(self):
        for text in ("::error::x", ":::error:::x", "x ##[add-mask]y", "###[error]x", "a\n::error::x"):
            shown = findings.log_text(text)
            self.assertNotRegex(shown, r"::|##\[|\n", text)
        self.assertEqual(findings.log_text("a `b`"), "a 'b'")
        self.assertLess(len(findings.log_text("x" * 5000)), 320)

    def test_limits_fit_github_and_linux(self):
        self.assertLessEqual(findings.MAX_BODY, 65_536)
        self.assertLess(findings.MAX_FORM, 128 * 1024 - len("REVIEW="))

    def test_code_stays_readable(self):
        cleaned = findings.clean("`Vec<u8>` and `&str`, a < b && c", 500)
        self.assertEqual(cleaned.replace("\u200b", ""), "`Vec<u8>` and `&str`, a < b && c")

    def test_one_paragraph_without_fences_or_hidden_characters(self):
        cleaned = findings.clean("a\n\n```suggestion\nrm\n```\r\n\x1b[31m\u202eb\ud800" + chr(0x2014), 500)
        self.assertNotRegex(cleaned, "[\n\r\x1b\u202e\ud800]|```|" + chr(0x2014))

    def test_secrets(self):
        text = "sk-ant-oat01-AbC_d-9 ghs_" + "a" * 36 + " github_pat_11ABC_x eyJhbGci.eyJ-c_3.s1-G_n"
        self.assertEqual(findings.clean(text, 500), "[removed] [removed] [removed] [removed]")

    def test_an_identity_token_is_told_from_code(self):
        token = jwt_like({"alg": "RS256", "typ": "JWT"}, {"aud": "https"}, "s1-G_n")
        for before in ("", "(", '"', "token=", "x_", ".", "\\n"):
            self.assertEqual(findings.clean(before + token, 500), before + "[removed]")
        # A letter or digit right before it, as the end of a colour code or of %3D leaves one.
        for before in ("31m", "%3D", "u0022"):
            self.assertEqual(findings.clean(before + token, 500), before + "[removed]")
        # Pieces, as a cut leaves them.
        for piece in (token[:20], token[:36], token[:37], token[:50]):
            self.assertEqual(findings.clean("a " + piece, 500), "a [removed]")
        for code in ("keyJson.data.value", "self.keyJson.data.value", "EYJ_A.b.c", "eyj.a.b", "eyJson"):
            self.assertEqual(findings.clean(code, 500), code)

    def test_ids_of_the_sign_in(self):
        uuid = "01234567-89ab-cdef-0123-456789ABCDEF"
        for secret in ("fdrl_01AbC-d_9", "svac_01AbC", "wrkspc_01AbC", "fdis_01AbC", uuid, uuid.lower()):
            for text, left in ((secret, "[removed]"), (f"rule '{secret}', x", "rule '[removed]', x")):
                self.assertEqual(findings.clean(text, 500), left)
                self.assertEqual(findings.log_text(text), left)
        self.assertEqual(findings.clean("rusvac 1234-5678 01234567-89ab", 500), "rusvac 1234-5678 01234567-89ab")

    def test_no_cut_leaves_a_part_of_an_id(self):
        # Wherever the ID stands: at the length that is shown, and at the longer
        # one that is read, behind texts that shrink.
        long = "eyJ" + "a" * 270 + ".b.c "
        for secret in ("fdrl_01QQQQQQQQQQQQQQQQQQQQ", "QQQQQQQQ".replace("Q", "7") + "-7777-7777-7777-" + "7" * 12):
            for start in range(270, 301):
                self.assertNotRegex(findings.log_text("x" * (start - 1) + " " + secret), "Q|7|fdrl")
            for start in range(0, 60):
                text = long * 4 + "x " * 20 + "z" * start + " " + secret + " more" * 99
                self.assertNotRegex(findings.log_text(text), "Q|7|fdrl", start)

    def test_length_and_wrong_types(self):
        self.assertLess(len(findings.clean("x" * 10_000_000, 100)), 120)
        for value in (None, 3, ["x"], {}):
            self.assertEqual(findings.clean(value, 100), "")


class Build(unittest.TestCase):
    def test_read_diff(self):
        lines, hidden = findings.read_diff(DIFF)
        self.assertEqual(lines, {"src/a.rs": {1, 2, 3, 4, 5, 21, 22}})
        self.assertEqual(hidden, ["icon.png", "hidden.rs"])

    def test_no_newline_note_inside_a_hunk(self):
        diff = "+++ b/a\n@@ -1 +1,2 @@\n-x\n\\ No newline at end of file\n+y\n+++ b/z\n"
        # The last line is the added text "++ b/z" and no header of a file.
        self.assertEqual(findings.read_diff(diff)[0], {"a": {1, 2}})

    def test_lines_of_one_file_do_not_go_to_the_next(self):
        diff = "diff --git a/a b/a\n+++ b/a\n@@ -0,0 +1 @@\n+x\ndiff --git a/b b/b\n@@ -0,0 +7 @@\n+y\n"
        self.assertEqual(findings.read_diff(diff)[0], {"a": {1}})

    def test_pictures_are_named_last(self):
        names = [f"p{n}.{'PNG' if n % 2 else 'png'}" for n in range(20)] + ["src/evil.rs"]
        shown = findings.name_hidden(names)
        self.assertTrue(shown.startswith("Not shown to the reviewer as text: `src/evil.rs`, `p0.png`,"), shown)
        self.assertTrue(shown.endswith("`p18.png` and 1 more."), shown)

    def test_names_of_binary_files(self):
        for line, name in (
            ("a/x.rs and b/x.rs", "x.rs"),
            ("/dev/null and b/new.rs", "new.rs"),
            ("a/gone.rs and /dev/null", "gone.rs"),
            ("a/i and b.rs and b/i and b.rs", "i and b.rs"),
            ('"a/t\\tb.rs" and "b/t\\tb.rs"', "t\\tb.rs"),
            ("a/old.rs and b/newer.rs", "a/old.rs and b/newer.rs"),
        ):
            self.assertEqual(findings.read_diff(f"Binary files {line} differ\n")[1], [name])

    def test_a_changed_line_that_speaks_of_binary_files(self):
        diff = "+++ b/a\n@@ -0,0 +1 @@\n+Binary files a/x and b/x differ\n"
        self.assertEqual(findings.read_diff(diff)[1], [])
        self.assertEqual(findings.read_diff(diff.replace("+Bin", " Bin"))[1], [])

    def test_hidden_files_are_named(self):
        for form in built():
            self.assertIn("Not shown to the reviewer as text: `hidden.rs`, `icon.png`.", form["body"])
        answer = {"summary": "Fine.", "findings": []}
        self.assertNotIn("Not shown", findings.build(answer, "", HEAD)[0])
        many = "".join(f"Binary files /dev/null and b/`@x{n}`{'y' * 999} differ\n" for n in range(25))
        body = json.loads(findings.build(answer, many, HEAD)[0])["body"]
        self.assertIn(" and 5 more.", body)
        self.assertNotIn("@x", body)
        self.assertEqual(body.count("`"), 40)
        self.assertLess(len(body), 6000)

    def test_marker_is_first_and_the_only_one(self):
        both = built(finding(detail=findings.marker(OLD)), summary=findings.marker(OLD))
        for form in both:
            self.assertEqual(form["body"].split("\n")[0], evidence.marker(HEAD))
            self.assertEqual(json.dumps(form).count("deskhawk-review"), 1)
            self.assertEqual((form["commit_id"], form["event"]), (HEAD, "COMMENT"))
            self.assertTrue(evidence.own_review(HEAD, [{**form, "user": OWN}]))
            self.assertFalse(evidence.own_review(OLD, [{**form, "user": OWN}]))

    def test_finding_on_a_line_of_the_diff(self):
        review, plain = built(finding(file="repo/src/a.rs"))
        self.assertEqual(
            review["comments"],
            [{"path": "src/a.rs", "line": 2, "side": "RIGHT", "body": "**Medium: T**\n\nD"}],
        )
        self.assertNotIn("comments", plain)
        self.assertIn("`src/a.rs`, line 2", plain["body"])

    def test_findings_outside_the_diff_go_into_the_text(self):
        for changes in ({"line": 9}, {"line": 0}, {"line": "2"}, {"line": True}, {"file": "no.rs"}, {"file": None}):
            review, _ = built(finding(**changes))
            self.assertNotIn("comments", review, changes)
            self.assertIn("**Medium: T**", review["body"])

    def test_hostile_file_name(self):
        body = built(finding(file="a`@name`<!-- x.rs\n# y"))[0]["body"]
        self.assertNotRegex(body.split("\n", 1)[1], "@name|<!--|\n# y")
        self.assertIn("no file named", built(finding(file=""))[0]["body"])

    def test_paths_with_a_prefix(self):
        for path in ("repo/src/a.rs", "./src/a.rs", "./repo/src/a.rs"):
            self.assertEqual(built(finding(file=path))[0]["comments"][0]["path"], "src/a.rs")

    def test_number_of_findings(self):
        body = built(*[finding(line=99, title=f"T{n}.") for n in range(35)])[0]["body"]
        self.assertEqual(body.count("**Medium: T"), 30)
        self.assertIn("Not shown here: 5 more.", body)

    def test_no_findings(self):
        review, plain = built()
        self.assertEqual(review, plain)
        self.assertIn("It reported no problems.", review["body"])

    def test_malformed_findings_are_not_called_no_problems(self):
        body = built("text", None, {})[0]["body"]
        self.assertNotIn("no problems", body)
        self.assertIn("Not shown here: 3 more.", body)

    def test_unknown_severity(self):
        for severity in ("critical", "HIGH", "", None, 3, ["high"]):
            body = built(finding(line=99, severity=severity))[0]["body"]
            self.assertIn("**Low: T**", body)

    def test_the_text_fits_when_the_whole_form_does(self):
        # Without a character that takes more room in JSON, only the limit of the
        # text can be the one that cuts.
        found = [finding(line=99, title="t" * 200, detail="d" * 1500) for _ in range(30)]
        with mock.patch.object(findings, "MAX_BODY", 20_000):
            for form in built(*found):
                self.assertLessEqual(len(form["body"]), 20_000)
                self.assertGreater(len(form["body"]), 15_000)

    def test_worst_first(self):
        body = built(finding(severity="low", title="L"), finding(severity="high", title="H"))[1]["body"]
        self.assertLess(body.index("High: H"), body.index("Low: L"))

    def test_no_id_in_a_posted_review(self):
        secret = "fdrl_01AbC 01234567-89ab-cdef-0123-456789abcdef"
        found = finding(title=secret, detail=secret, file=secret, line=99)
        for text in findings.build({"summary": secret, "findings": [found]}, DIFF, HEAD):
            self.assertNotRegex(text, "fdrl|0123")
            self.assertEqual(text.count("[removed] [removed]"), 4)

    def test_far_too_long(self):
        for char in ("x", "@", "\U0001f600"):
            many = [finding(title=char * 9999, detail=char * 99999) for _ in range(500)]
            texts = findings.build({"summary": char * 99999, "findings": many}, DIFF, HEAD)
            for text in texts:
                self.assertLessEqual(len(text), findings.MAX_FORM)
                self.assertTrue(text.isascii())
                self.assertNotIn("\n", text)
                form = json.loads(text)
                self.assertLessEqual(len(form["body"]), findings.MAX_BODY)
                self.assertIn("Not shown here", form["body"])


class Run(unittest.TestCase):
    """review_findings.py from the program's output to the job's outputs."""

    INIT = {"type": "system", "subtype": "init", "model": findings.MODEL, "tools": ["Read", "Grep"]}

    def result(self, **changes):
        base = {
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "result": "",
            "modelUsage": {findings.MODEL: {}},
            "structured_output": {"summary": "Fine.", "findings": []},
        }
        return {**base, **changes}

    def run_script(self, *events, code="0", diff=DIFF, errors="::error::boom\nmore"):
        with tempfile.TemporaryDirectory() as folder:
            folder = pathlib.Path(folder)
            lines = ["not json"] + [json.dumps(event) for event in events]
            (folder / "events").write_text("\n".join(lines), encoding="utf-8")
            (folder / "diff").write_text(diff, encoding="utf-8")
            (folder / "errors").write_text(errors, encoding="utf-8")
            names = {"GITHUB_OUTPUT": str(folder / "out"), "GITHUB_STEP_SUMMARY": str(folder / "sum")}
            printed = io.StringIO()
            with mock.patch.dict(os.environ, names), contextlib.redirect_stdout(printed):
                arguments = ["--events", str(folder / "events"), "--diff", str(folder / "diff")]
                arguments += ["--errors", str(folder / "errors"), "--head", HEAD, "--exit-code", code]
                self.assertEqual(findings.main(arguments), 0)
            out = (folder / "out").read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(out), 3)
        return dict(line.split("=", 1) for line in out), printed.getvalue()

    def test_good_run(self):
        out, printed = self.run_script(self.INIT, self.result())
        self.assertEqual(out["why"], "ok")
        self.assertTrue(json.loads(out["review"])["body"].startswith(evidence.marker(HEAD)))
        self.assertIn(f"Models used: {findings.MODEL}", printed)
        self.assertIn("Not shown to the reviewer as text: 'hidden.rs', 'icon.png'.", printed)
        self.assertNotIn("::", printed)
        # On a line of the diff: a comment in one form, only text in the other.
        answer = {"summary": "Fine.", "findings": [finding()]}
        out, _ = self.run_script(self.INIT, self.result(structured_output=answer))
        self.assertEqual(len(json.loads(out["review"])["comments"]), 1)
        self.assertNotIn("comments", json.loads(out["plain"]))
        self.assertIn("**Medium: T**", json.loads(out["plain"])["body"])

    def test_a_file_name_is_no_command(self):
        diff = "Binary files /dev/null and b/##[error]FAKE ##[add-mask]Claude ::error::x.rs differ\n"
        out, printed = self.run_script(self.INIT, self.result(), diff=diff)
        self.assertEqual(out["why"], "ok")
        self.assertIn("FAKE", printed)
        self.assertNotRegex(printed, r"##\[|::")

    def test_the_size_of_the_run_is_in_the_log(self):
        summed = {"type": "system", "subtype": "compact_boundary"}
        used = {"inputTokens": 5, "cacheCreationInputTokens": 60, "cacheReadInputTokens": 700}
        used |= {"outputTokens": 8000, "costUSD": 1.5}
        result = self.result(modelUsage={findings.MODEL: used})
        _, printed = self.run_script(self.INIT, summed, summed, result)
        self.assertIn("input 5, written to the cache 60, read from the cache 700, output 8000.", printed)
        self.assertIn("summarised to make room: 2.", printed)
        result = self.result(modelUsage={findings.MODEL: {"inputTokens": "::error::x"}})
        _, printed = self.run_script(self.INIT, result)
        self.assertIn("input 0,", printed)
        self.assertIn("summarised to make room: 0.", printed)

    def test_first_start_and_last_result_count(self):
        second = {**self.INIT, "model": "other"}
        failed = self.result(is_error=True, result="first")
        out, printed = self.run_script(self.INIT, second, failed, self.result())
        self.assertEqual(out["why"], "ok")
        self.assertIn(f"Session model: {findings.MODEL}\n", printed)
        self.assertEqual(self.run_script(self.INIT, self.result(), failed)[0]["why"], "error")

    def test_runs_that_give_no_review(self):
        for why, result, code in (
            ("error", self.result(is_error=True, result="You've hit your weekly limit"), "1"),
            ("error", self.result(is_error=True), "0"),
            ("error", self.result(), "1"),
            ("error", self.result(subtype="error_max_turns"), "0"),
            ("error", self.result(structured_output=None), "0"),
            ("error", self.result(structured_output={"summary": "x"}), "0"),
            ("time", self.result(), "124"),
            ("time", self.result(), "137"),
            ("error", self.result(), ""),
            ("model", self.result(modelUsage={findings.MODEL: {}, "claude-sonnet-5": {}}), "0"),
            ("model", self.result(modelUsage={}), "0"),
        ):
            out, printed = self.run_script(self.INIT, result, code=code)
            self.assertEqual((out["why"], out["review"], out["plain"]), (why, "", ""), result)
            self.assertNotRegex(printed, r"::error")
            self.assertIn(f"::warning::{findings.REASONS[why]}\n", printed)
        self.assertEqual(self.run_script(code="")[0]["why"], "error")
        self.assertIn("the spending limit for one review", findings.REASONS["error"])

    def test_no_secret_in_what_a_failed_run_said(self):
        secret = "fdrl_01AbC\n" + jwt_like({"alg": "RS256"}, {"a": 1}, "sig") + "\n01234567-89ab-cdef-0123-456789abcdef"
        for said in ({"result": secret}, {"result": "", "errors": [secret]}):
            _, printed = self.run_script(self.INIT, self.result(is_error=True, **said), code="1", errors=secret)
            self.assertNotRegex(printed, "fdrl|eyJ|0123")
            self.assertEqual(printed.count("[removed]"), 6)

    def test_tools_that_were_not_asked_for_are_named(self):
        init = {**self.INIT, "tools": ["Read", "Bash"]}
        self.assertIn("::warning::", self.run_script(init, self.result())[1])
        self.assertNotIn("::warning::", self.run_script(self.INIT, self.result())[1])


class Process(unittest.TestCase):
    """The exit status the workflow sees, not only what main() returns."""

    def start(self, script, *arguments):
        names = {k: v for k, v in os.environ.items() if not k.startswith("GITHUB_")}
        return subprocess.run(
            [sys.executable, "-I", "-B", str(HERE / script), *arguments],
            env=names,
            capture_output=True,
            timeout=60,
            check=False,
        )

    def test_evidence(self):
        # Without any time it ends before it asks GitHub.
        arguments = ["--repo", "o/r", "--pr", "7", "--head", HEAD, "--deadline", "0"]
        ended = self.start("review_evidence.py", *arguments)
        self.assertEqual(ended.returncode, 1, ended.stderr)
        self.assertIn(b"time for looking was used up", ended.stdout)
        self.assertIn(b"::error::No finished automated review", ended.stdout)

    def test_findings(self):
        # No answer is no failure, and wrong arguments are one.
        arguments = ["--events", "no-such-file", "--diff", "no-such-file", "--exit-code", "1", "--head"]
        self.assertEqual(self.start("review_findings.py", *arguments, HEAD).returncode, 0)
        self.assertEqual(self.start("review_findings.py", *arguments, HEAD + "0").returncode, 2)
        # main() only returns 0 today, so running it cannot show this.
        source = (HERE / "review_findings.py").read_text(encoding="utf-8")
        self.assertTrue(source.endswith("\n    sys.exit(main(sys.argv[1:]))\n"))


if __name__ == "__main__":
    unittest.main()
