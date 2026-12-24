"""Look for a finished automated review of one commit of a pull request.

usage: review_evidence.py --repo OWNER/NAME --pr NUMBER --head COMMIT
                          [--tries N] [--pause SECONDS] [--deadline SECONDS]

Reads GitHub's answers through `gh api` (only GET, so a read-only token is
enough) and asks again until a review is there, the tries or the time are used
up, or the commit is no longer the newest one of the pull request.

What counts, always for the full id of the commit:
- a review by github-actions[bot] on the commit that begins with this
  workflow's own marker for it;
- CodeAnt: in its oldest "CodeAnt Review Status" comment, an entry for the commit that
  is done and carries one of the labels it gives a finished review;
- CodeRabbit: its check run on the commit, ended with success and titled
  "Finished". It also reports a passing check for a review it skipped or had no
  allowance for, with other titles, and those do not count.

What does not count: inline comments (GitHub moves their commit_id to newer
commits), replies, reviews without text, and any other comment of an app.

Exit code: 0 a review was found, 1 none was found or the time was used up,
2 GitHub could not be asked or the arguments are wrong.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import time

OWN_LOGIN = "github-actions[bot]"
CODEANT_LOGIN = "codeant-ai[bot]"
# Seen on this repository's pull requests. A label that is not here is
# reported and not counted: it may stand for a review that was cut short.
CODEANT_FINISHED = ("Reviewed your PR", "Incremental review completed")
CODERABBIT_APP = "coderabbitai"
CODERABBIT_CHECK = "CodeRabbit"
CODERABBIT_FINISHED = "Finished"

# From this many stars on CodeRabbit is the free reviewer to use.
STARS_FOR_CODERABBIT = 10


# The step of the workflow has 32 minutes. Ending before that leaves time to
# say what is known.
DEADLINE = 28 * 60
# The longest one call may take.
CALL = 120


class ApiError(Exception):
    pass


class TimeUsedUp(Exception):
    pass


def marker(head):
    """Same text as in review_findings.py; the tests compare the two."""
    return f"<!-- deskhawk-review commit={head} -->"


def plain(text, limit=200):
    """Outside text for the log: one line, harmless characters only."""
    return re.sub(r"[^A-Za-z0-9 .,()/_-]", "?", str(text))[:limit]


def written_by(entry, login):
    user = entry.get("user") or {}
    return user.get("login") == login and user.get("type") == "Bot"


def own_review(head, reviews):
    return any(
        written_by(review, OWN_LOGIN)
        and review.get("commit_id") == head
        and (review.get("body") or "").split("\n", 1)[0].strip() == marker(head)
        for review in reviews
    )


def codeant_entries(comments):
    """The entries of CodeAnt's status comment, which it writes as JSON.

    It keeps one such comment and writes it before anything else. A later one
    with the same heading could be an answer that repeats somebody's text, so
    only the oldest is read.
    """
    for comment in sorted(comments, key=lambda comment: comment.get("id") or 0):
        if not written_by(comment, CODEANT_LOGIN):
            continue
        body = (comment.get("body") or "").strip()
        first = body.split("\n", 1)[0].strip()
        if not (first.startswith("## ") and first.endswith("CodeAnt Review Status")):
            continue
        last = body.rsplit("\n", 1)[-1].strip()
        data = re.fullmatch(r"<!-- codeant-review-status:(\[.*\]) -->", last)
        try:
            entries = json.loads(data[1]) if data else []
        except ValueError:
            entries = []
        return [entry for entry in entries if isinstance(entry, dict)]
    return []


def decide(head, reviews, comments, checks):
    """(who has a finished review of the commit, what was seen besides)"""
    found, notes = [], []
    if own_review(head, reviews):
        found.append("this workflow")

    for entry in codeant_entries(comments):
        if entry.get("commit") != head:
            continue
        if entry.get("done") is not True or not entry.get("finished"):
            notes.append("CodeAnt has started on this commit and is not done.")
        elif entry.get("label") in CODEANT_FINISHED:
            if "CodeAnt" not in found:
                found.append("CodeAnt")
        else:
            notes.append(f"CodeAnt lists this commit as: {plain(entry.get('label'))}")

    for check in checks:
        app = (check.get("app") or {}).get("slug")
        if (
            app != CODERABBIT_APP
            or check.get("name") != CODERABBIT_CHECK
            or check.get("head_sha") != head
        ):
            continue
        title = (check.get("output") or {}).get("title")
        if (
            check.get("status") == "completed"
            and check.get("conclusion") == "success"
            and title == CODERABBIT_FINISHED
        ):
            if "CodeRabbit" not in found:
                found.append("CodeRabbit")
        else:
            notes.append(f"CodeRabbit's check on this commit says: {plain(title)}")
    return found, notes


def ask_github(path, limit=CALL):
    """All pages of one GET call, as a list of the decoded pages."""
    try:
        run = subprocess.run(
            ["gh", "api", "--method", "GET", "--paginate", path],
            capture_output=True,
            timeout=limit,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise ApiError(type(error).__name__) from error
    if run.returncode != 0:
        said = run.stderr.decode("utf-8", "replace").strip().split("\n")[0]
        raise ApiError(plain(said) or f"gh ended with {run.returncode}")
    return pages_of(run.stdout.decode("utf-8", "replace"))


def pages_of(text):
    """Pages can come as one JSON value or as several one after the other."""
    decoder, pages, at = json.JSONDecoder(), [], 0
    text = text.strip()
    while at < len(text):
        try:
            page, at = decoder.raw_decode(text, at)
        except ValueError as error:
            raise ApiError("the answer is not JSON") from error
        pages.append(page)
        while at < len(text) and text[at].isspace():
            at += 1
    return pages


def entries_of(pages, key=None):
    entries = []
    for page in pages:
        part = page.get(key) if key and isinstance(page, dict) else page
        if not isinstance(part, list):
            raise ApiError("the answer does not have the expected form")
        entries += [entry for entry in part if isinstance(entry, dict)]
    return entries


def look(repo, pr, head, ask):
    return decide(
        head,
        entries_of(ask(f"repos/{repo}/pulls/{pr}/reviews?per_page=100")),
        entries_of(ask(f"repos/{repo}/issues/{pr}/comments?per_page=100")),
        entries_of(
            ask(
                f"repos/{repo}/commits/{head}/check-runs"
                f"?check_name={CODERABBIT_CHECK}&per_page=100"
            ),
            "check_runs",
        ),
    )


def newest_commit(repo, pr, ask):
    pages = ask(f"repos/{repo}/pulls/{pr}")
    try:
        return pages[0]["head"]["sha"]
    except (LookupError, TypeError) as error:
        raise ApiError("the answer does not have the expected form") from error


def wait(repo, pr, head, tries, pause, deadline=DEADLINE):
    """(found, notes, error, ended)

    error is set when the last try could not ask. ended is "newer" when the
    pull request has a newer commit, "late" when the time was used up, and else
    empty. The newer commit has to be seen twice in a row, because right after a
    push GitHub can still answer with the commit before.
    """
    end = time.monotonic() + deadline

    def ask(path):
        left = end - time.monotonic()
        if left <= 0:
            raise TimeUsedUp
        return ask_github(path, min(left, CALL))

    found, notes, error, older = [], [], None, 0
    for turn in range(tries):
        if turn:
            if end - time.monotonic() <= pause:
                return found, notes, error, "late"
            time.sleep(pause)
        try:
            found, notes = look(repo, pr, head, ask)
            if found:
                return found, notes, None, ""
            older = older + 1 if newest_commit(repo, pr, ask) != head else 0
            error = None
        except ApiError as problem:
            error = str(problem)
            older = 0
        except TimeUsedUp:
            return found, notes, error, "late"
        if older == 2:
            return found, notes, None, "newer"
    return found, notes, error, ""


# Why Claude did not post a review. The first job and the posting job say it.
CLAUDE = {
    "ok": "Claude finished a review.",
    "fork": "Claude was not asked: the pull request comes from a fork, and GitHub gives"
    " such a run no secrets.",
    "no-token": "Claude was not asked: neither way to sign in is set up for this run. It has"
    " neither the three ANTHROPIC_ secrets of workload identity federation nor"
    " CLAUDE_CODE_OAUTH_TOKEN. Either the repository has no such secrets, or GitHub withheld"
    " them, as it does for Dependabot.",
    "incomplete": "Claude was not asked: the setup of workload identity federation is"
    " incomplete, and there is no CLAUDE_CODE_OAUTH_TOKEN. The Claude job names the missing"
    " secrets.",
    "no-identity": "Claude was not asked: GitHub gave the job no identity token to sign in with.",
    "sign-in-refused": "Claude was not asked: the sign-in to the Claude API was refused. The"
    " Claude job says where to look. The rule in the Claude Console accepts only runs that the"
    " account of the repository owner started, and a re-run counts for the account that started"
    " the first run.",
    "sign-in-unreachable": "Claude was not asked: the Claude API gave no usable answer to the"
    " sign-in. That is not a refusal.",
    "setup": "Claude was not asked: the change could not be made ready for it.",
    "empty": "Claude was not asked: the change has no text to review.",
    "too-large": "Claude was not asked: the diff is larger than the limit of this workflow.",
    "install": "Claude was not asked: the program could not be downloaded, or its checksum"
    " was not the expected one.",
    "error": "The Claude run gave no finished review.",
    "time": "The Claude run did not finish in time.",
    "model": "The Claude run used another model than asked for, so its answer was not posted.",
}


def report(head, found, notes, error, ended, why, posted, stars):
    """(lines for the summary, notice, error line, exit code)"""
    claude = CLAUDE.get(
        why,
        "The Claude job ended without saying why it has no review. It may have been"
        " cancelled by a re-run of an older run.",
    )
    if why == "ok" and posted != "true":
        claude = "Claude finished a review, but it could not be posted."
    if why not in ("fork", "no-token", "ok") or (why == "ok" and posted != "true"):
        claude += " The log of this run says more."
    lines = [f"Commit: {head}", claude]
    lines += list(dict.fromkeys(notes))

    notice = ""
    if stars >= STARS_FOR_CODERABBIT and "CodeRabbit" not in found:
        notice = (
            f"This repository has {stars} stars. From {STARS_FOR_CODERABBIT} on, CodeRabbit"
            " is meant to be its free reviewer (https://github.com/apps/coderabbitai), and"
            " no finished CodeRabbit review of this commit was seen."
        )

    if found:
        lines.append(f"Finished review of this commit by: {', '.join(found)}.")
        return lines, notice, "", 0
    if ended == "newer":
        lines.append(
            "The pull request has a newer commit. This check on the older one decides"
            " nothing, so it stops looking."
        )
        return lines, "", "", 1
    if ended == "late":
        lines.append("The time for looking was used up before all tries were made.")
    if error:
        problem = (
            f"GitHub could not be asked for the reviews of commit {head[:12]} ({error})."
            " Whether there is one is not known. Re-run this job."
        )
        return lines + [problem], notice, problem, 1 if ended == "late" else 2
    if why in ("fork", "empty", "too-large"):
        # Asking again gives the same answer for these.
        again = ""
    elif why == "sign-in-refused":
        # A re-run keeps the account of the first run, so it can be refused again.
        again = (
            " or, as the repository owner, look at the changes under .github/ and then start a"
            " new run to ask Claude again (push a commit, or close and reopen the pull request),"
        )
    else:
        again = " or re-run all jobs to ask Claude again,"
    problem = (
        f"No finished automated review of commit {head[:12]} was found. This says nothing"
        " about the change itself. A maintainer can ask for one with the comment"
        " '@codeant-ai: review' (or '@coderabbitai full review' where CodeRabbit is"
        f" installed) and re-run this job when it is there,{again} or review the change by hand."
    )
    return lines + [problem], notice, problem, 1


def main(argv):
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--pr", required=True)
    parser.add_argument("--head", required=True)
    parser.add_argument("--tries", type=int, default=1)
    parser.add_argument("--pause", type=int, default=30)
    parser.add_argument("--deadline", type=int, default=DEADLINE)
    args = parser.parse_args(argv)
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", args.repo, re.ASCII):
        parser.error("--repo is not OWNER/NAME")
    if not re.fullmatch(r"[0-9]+", args.pr):
        parser.error("--pr is not a number")
    if not re.fullmatch(r"[0-9a-f]{40}", args.head):
        parser.error("--head is not a full commit id")
    if args.pause < 0:
        parser.error("--pause is less than 0")

    stars = os.environ.get("STARS", "")
    lines, notice, problem, code = report(
        args.head,
        *wait(args.repo, args.pr, args.head, max(args.tries, 1), args.pause, args.deadline),
        os.environ.get("CLAUDE_WHY", ""),
        os.environ.get("CLAUDE_POSTED", ""),
        int(stars) if stars.isdigit() else 0,
    )
    for line in lines:
        print(line)
    if notice:
        print(f"::notice::{notice}")
    if problem:
        print(f"::error::{problem}")
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8", newline="\n") as file:
            file.write("\n\n".join(lines) + "\n")
    return code


if __name__ == "__main__":
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8")
    sys.exit(main(sys.argv[1:]))
