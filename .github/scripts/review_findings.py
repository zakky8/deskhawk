"""Turn the model's answer into the review that the workflow posts.

usage: review_findings.py --events FILE --diff FILE --head COMMIT --exit-code N
                          [--errors FILE]

FILE of --events is what the command-line program printed with
`--output-format stream-json`. The diff is the one the model was given. The
answer is outside data, like the pull request it speaks about: it is checked,
cleaned and cut to length here, and only this script writes the marker that
says which commit was reviewed.

Writes three outputs for the next job to the file named by GITHUB_OUTPUT.
`review` and `plain` are two forms of the same review, each a JSON object on
one line: `review` has comments on lines, `plain` has everything in its text,
for the case that GitHub refuses a line. Both are empty when there is nothing
to post. `why` is `ok` or the reason there is no review.

Exit code: 0 also when there is no review, because that alone must not fail a
pull request. 2 for wrong arguments.
"""

import argparse
import json
import os
import re
import string
import sys
import unicodedata

MODEL = "claude-sonnet-5-6"
# The tools the session is started with, and two the program adds by itself:
# one hands over an answer that follows a schema, one ends the session.
TOOLS = {"Read", "Grep", "Glob", "StructuredOutput", "EndConversation"}

MARKER_NAME = "deskhawk-review"

MAX_FINDINGS = 30
MAX_SUMMARY = 1500
MAX_TITLE = 200
MAX_DETAIL = 1500
MAX_PATH = 200
# Names of files that the diff shows only as binary.
MAX_HIDDEN = 20
# Nobody misses these as text, so other files are named before them.
PICTURES = (
    ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".ico", ".icns", ".webp", ".avif", ".tif", ".tiff",
)
# GitHub takes 65,536 characters in one text.
MAX_BODY = 60_000
# Each form travels in an environment variable, and Linux allows 128 KiB for
# one of those.
MAX_FORM = 100_000

SEVERITIES = ("high", "medium", "low")

# A space of no width. Put inside a piece of text, it keeps GitHub from
# reading the text as a tag, a mention or a link, and is not seen.
GAP = "\u200b"
# Drawn as nothing or as a space, and not in one of the categories that
# clean() leaves out: joiners, fillers and selectors of a variant.
UNSEEN = re.compile(
    "[\u034f\u115f\u1160\u17b4\u17b5\u180b-\u180f\u2800\u3164\ufe00-\ufe0f\uffa0"
    "\U000e0100-\U000e01ef]"
)
EM_DASH = chr(0x2014)

SECRETS = re.compile(
    r"sk-ant-[\w-]+|gh[a-z]_[A-Za-z0-9]{16,}\w*|github_pat_\w+"
    # A signed token in three parts, such as GitHub's identity token, or a long
    # piece of one. It has to begin a word, so that `keyJson.data.value` stays.
    # In JSON text the letter of a line break or tab can stand before it.
    r"|(?:(?<![A-Za-z0-9])|(?<=\\[nrt]))(?-i:eyJ)"
    r"(?:[\w-]+\.[\w-]+\.[\w-]+|[\w-]{12,}(?:\.[\w-]*)?)"
    # The same without a word start, for a token that stands right behind a letter
    # or digit: its second part begins like the first, which ordinary code does not.
    r"|(?-i:eyJ[\w-]{1,512}\.eyJ[\w-]+(?:\.[\w-]*)?)"
    # The IDs of the sign-in: rule, service account, workspace, issuer, and the
    # organization, which is a UUID. GitHub masks only a whole one in the log.
    r"|(?:fdrl|svac|wrkspc|fdis)_[\w-]+"
    r"|[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}",
    re.IGNORECASE,
)
# What a token or an ID is made of.
WORD = string.ascii_letters + string.digits + "_-"
HUNK = re.compile(r"^@@ -\d+(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")


class NoReview(Exception):
    """There is no answer that may be posted. `why` is a short code."""

    def __init__(self, why, detail=""):
        super().__init__(why, detail)
        self.why = why
        self.detail = detail


def marker(head):
    """The first line of every review the workflow posts."""
    return f"<!-- {MARKER_NAME} commit={head} -->"


def clean(text, limit):
    """Make outside text safe to post: one paragraph, nothing active in it."""
    if not isinstance(text, str):
        return ""
    # Far more than is kept, so that a huge text costs no time. This cut can go
    # through an ID, and its first part would not be known as one, so the last
    # word goes too.
    if len(text) > limit * 4:
        text = text[: limit * 4]
        text = text[:-100] + text[-100:].rstrip(WORD)
    text = "".join(
        " " if c.isspace() else c
        for c in text
        # Control, invisible, private, unassigned and broken characters.
        if c.isspace() or not unicodedata.category(c).startswith("C")
    )
    text = UNSEEN.sub("", text)
    text = SECRETS.sub("[removed]", text)
    text = text.replace(EM_DASH, " - ")
    text = re.sub(r"`{3,}|~{3,}", "'''", text)
    text = re.sub(r" {2,}", " ", text).strip()
    if len(text) > limit:
        text = text[:limit].rstrip() + " [cut]"
    # From here on the text only grows by gaps.
    text = re.sub(MARKER_NAME, f"deskhawk-{GAP}review", text, flags=re.IGNORECASE)
    text = re.sub(r"<(?=[A-Za-z/!?])", "<" + GAP, text)
    text = re.sub(r"&(?=[#A-Za-z])", "&" + GAP, text)
    text = text.replace("@", "@" + GAP)
    text = text.replace("://", f":{GAP}//")
    text = re.sub(r"\b(www)\.", rf"\1{GAP}.", text, flags=re.IGNORECASE)
    text = re.sub(r"\](?=[(\[:])", "]" + GAP, text)
    text = text.replace("![", f"!{GAP}[")
    text = re.sub(r"#(?=\d)", "#" + GAP, text)
    text = re.sub(r"\b(gh-)(?=\d)", rf"\1{GAP}", text, flags=re.IGNORECASE)
    # Math between dollar signs, and a start that makes the paragraph a
    # heading, a quote, a list, a table or a rule.
    text = text.replace("$", "$" + GAP)
    text = re.sub(r"^(?=[#>+*_=|-]|\d+[.)])", GAP, text)
    return text


def no_command(text):
    """Cleaned text for the log and the job summary.

    The runner takes commands in two forms, `::name::` and `##[name]`.
    """
    text = text.replace("`", "'")
    text = re.sub(r":(?=:)", ": ", text)
    return re.sub(r"#(?=#\[)", "# ", text)


def log_text(text, limit=300):
    """Outside text for the log and the job summary."""
    return no_command(clean(text, limit))


BINARY = "Binary files "
DIFFER = " differ"


def name_of_binary(line):
    """The path in a line `Binary files a/x and b/x differ`."""
    pair = line.rstrip("\r")[len(BINARY) : -len(DIFFER)]
    if pair.startswith("/dev/null and "):
        name = pair[len("/dev/null and ") :]
    elif pair.endswith(" and /dev/null"):
        name = pair[: -len(" and /dev/null")]
    else:
        # A name can hold " and " itself. Without a rename both sides are
        # equally long, so the middle one parts them.
        half = (len(pair) - len(" and ")) // 2
        old, new = pair[:half], pair[half + len(" and ") :]
        if old.strip('"')[2:] != new.strip('"')[2:]:
            return pair
        name = new
    name = name.strip('"')
    return name[2:] if name.startswith(("a/", "b/")) else name


def read_diff(diff):
    """What a `git diff` shows: (lines of the new version for each file,
    files it calls binary and shows nothing of).

    The counts in the hunk headers decide what belongs to a hunk, so a
    changed line that itself looks like a header is not taken for one.
    """
    files = {}
    hidden = []
    shown = None
    old = new = number = 0
    for line in diff.split("\n"):
        if old > 0 or new > 0:
            sign = line[:1]
            if sign == "\\":
                continue
            if sign == "-":
                old -= 1
                continue
            if sign != "+":
                old -= 1
            new -= 1
            if shown is not None:
                shown.add(number)
            number += 1
            continue
        if line.startswith("diff --git "):
            shown = None
        elif line.startswith(BINARY) and line.rstrip("\r").endswith(DIFFER):
            hidden.append(name_of_binary(line))
        elif line.startswith("+++ "):
            # A path in quotes has characters no comment can be placed by.
            path = line[4:].rstrip("\t\r")
            shown = files.setdefault(path[2:], set()) if path.startswith("b/") else None
        else:
            hunk = HUNK.match(line)
            if hunk:
                old = int(hunk[1]) if hunk[1] is not None else 1
                number = int(hunk[2])
                new = int(hunk[3]) if hunk[3] is not None else 1
    return files, hidden


def name_hidden(hidden):
    """One sentence that names the files the diff showed nothing of.

    Pictures come last, so that many of them cannot push out a source file.
    """
    if not hidden:
        return ""
    hidden = sorted(hidden, key=lambda name: name.lower().endswith(PICTURES))
    names = [
        "`" + (clean(name, MAX_PATH).replace("`", "'") or "a file without a readable name") + "`"
        for name in hidden[:MAX_HIDDEN]
    ]
    more = f" and {len(hidden) - MAX_HIDDEN} more" if len(hidden) > MAX_HIDDEN else ""
    return "Not shown to the reviewer as text: " + ", ".join(names) + more + "."


def read_events(text):
    """The first `system/init` event, the last `result` event, and how often
    the conversation was summarised on the way because it had grown too long."""
    init = result = None
    summarised = 0
    for line in text.split("\n"):
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if not isinstance(event, dict):
            continue
        if event.get("type") == "system" and event.get("subtype") == "init" and init is None:
            init = event
        elif event.get("type") == "system" and event.get("subtype") == "compact_boundary":
            summarised += 1
        elif event.get("type") == "result":
            result = event
    return init, result, summarised


def models_used(result):
    usage = result.get("modelUsage")
    return sorted(usage) if isinstance(usage, dict) else []


def tokens_used(result):
    """The token counts of the run, added up over all its requests."""
    usage = result.get("modelUsage")
    counts = [u for u in usage.values() if isinstance(u, dict)] if isinstance(usage, dict) else []

    def total(name):
        return sum(u[name] for u in counts if type(u.get(name)) is int)

    return (
        f"input {total('inputTokens')}, written to the cache {total('cacheCreationInputTokens')},"
        f" read from the cache {total('cacheReadInputTokens')}, output {total('outputTokens')}"
    )


def answer_of(result, exit_code):
    """The checked structured answer, or NoReview."""
    if exit_code in (124, 137):
        raise NoReview("time", "the time limit ended the run")
    if result is None:
        raise NoReview("error", f"no result, exit code {exit_code}")
    if result.get("is_error") or result.get("subtype") != "success" or exit_code != 0:
        said = result.get("result") or result.get("errors") or result.get("subtype")
        raise NoReview("error", said if isinstance(said, str) else json.dumps(said))
    used = models_used(result)
    if not used or not all(re.fullmatch(re.escape(MODEL) + r"(\W.*)?", m) for m in used):
        raise NoReview("model", "models used: " + (", ".join(used) or "not reported"))
    answer = result.get("structured_output")
    if (
        not isinstance(answer, dict)
        or not isinstance(answer.get("summary"), str)
        or not isinstance(answer.get("findings"), list)
    ):
        raise NoReview("error", "the run ended without an answer in the asked form")
    return answer


def tidy(found):
    """One finding in a fixed shape, or None when it says nothing."""
    if not isinstance(found, dict):
        return None
    detail = clean(found.get("detail"), MAX_DETAIL)
    title = clean(found.get("title"), MAX_TITLE)
    if not (title or detail):
        return None
    path = found.get("file")
    path = path if isinstance(path, str) else ""
    path = path.removeprefix("./").removeprefix("repo/")
    line = found.get("line")
    severity = found.get("severity")
    return {
        "path": path,
        "line": line if type(line) is int and line > 0 else None,
        "severity": severity if severity in SEVERITIES else "low",
        "title": title or "Finding",
        "detail": detail,
    }


def text_of(found):
    return f"**{found['severity'].capitalize()}: {found['title']}**\n\n{found['detail']}"


def place_of(found):
    path = clean(found["path"], MAX_PATH).replace("`", "'") or "no file named"
    return f"`{path}`" + (f", line {found['line']}" if found["line"] else "")


def build(answer, diff, head):
    """Both forms of the review, as the JSON text GitHub's API takes."""
    files, hidden = read_diff(diff)
    findings = [f for f in map(tidy, answer["findings"][: MAX_FINDINGS * 4]) if f]
    findings.sort(key=lambda f: SEVERITIES.index(f["severity"]))
    total = max(len(findings), len(answer["findings"]))
    kept = findings[:MAX_FINDINGS]
    summary = clean(answer["summary"], MAX_SUMMARY)

    def review(on_lines):
        placed = [f for f in kept if on_lines and f["line"] in files.get(f["path"], ())]
        rest = [f for f in kept if f not in placed]
        parts = [
            marker(head),
            f"**Automated review of commit {head[:12]}**",
            summary or "The review came without a summary.",
        ]
        if hidden:
            parts.append(name_hidden(hidden))
        if not total:
            parts.append("It reported no problems.")
        elif placed:
            parts.append(f"Comments on lines of the change: {len(placed)}.")
        for found in rest:
            parts.append(place_of(found) + "\n\n" + text_of(found))
        if total > len(kept):
            parts.append(f"Not shown here: {total - len(kept)} more.")
        form = {"commit_id": head, "event": "COMMENT", "body": "\n\n".join(parts)}
        if placed:
            form["comments"] = [
                {"path": f["path"], "line": f["line"], "side": "RIGHT", "body": text_of(f)}
                for f in placed
            ]
        return form

    while True:
        forms = review(True), review(False)
        # ASCII only: one byte for each character, and no line break.
        texts = tuple(json.dumps(form, separators=(",", ":")) for form in forms)
        if all(len(text) <= MAX_FORM for text in texts) and all(
            len(form["body"]) <= MAX_BODY for form in forms
        ):
            return texts
        # The texts above are capped, so this ends long before nothing is left.
        kept = kept[:-1]


REASONS = {
    "error": "The Claude run gave no finished review. Usual causes: a sign-in"
    " that ran out or was refused, used up credits or a used up or ended subscription,"
    " the spending limit for one review (MAX_REVIEW_USD in review.yml), a request the model"
    " declined, an error.",
    "time": "The Claude run did not finish in time.",
    "model": f"The Claude run used a model other than {MODEL}, so its answer is not posted.",
}


def main(argv):
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--events", required=True)
    parser.add_argument("--diff", required=True)
    parser.add_argument("--head", required=True)
    parser.add_argument("--exit-code", required=True)
    parser.add_argument("--errors")
    args = parser.parse_args(argv)
    if not re.fullmatch(r"[0-9a-f]{40}", args.head):
        parser.error("--head is not a full commit id")

    def read(path):
        try:
            with open(path, encoding="utf-8", errors="replace", newline="") as file:
                return file.read()
        except OSError:
            return ""

    code = int(args.exit_code) if args.exit_code.isdigit() else 1
    init, result, summarised = read_events(read(args.events))
    lines = []
    if init:
        tools = [t for t in init.get("tools") or [] if isinstance(t, str)]
        lines.append(f"Session model: {log_text(init.get('model'))}")
        lines.append(f"Session tools: {log_text(', '.join(tools))}")
        more = sorted(set(tools) - TOOLS)
        if more:
            print(f"::warning::The session had tools that were not asked for: {log_text(', '.join(more))}")
    if result:
        lines.append(f"Models used: {log_text(', '.join(models_used(result))) or 'not reported'}")
        lines.append(f"Tokens, all requests together: {tokens_used(result)}.")
        lines.append(f"Times the conversation was summarised to make room: {summarised}.")
    review = plain = ""
    diff = read(args.diff)
    try:
        review, plain = build(answer_of(result, code), diff, args.head)
        why = "ok"
        lines.append(f"The Claude run finished with a review of commit {args.head[:12]}.")
        if hidden := name_hidden(read_diff(diff)[1]):
            lines.append(no_command(hidden))
    except NoReview as none:
        why = none.why
        lines.append(REASONS[why])
        # Other checks can be green because an app covers, so say it loudly.
        print(f"::warning::{REASONS[why]}")
        lines.append(f"It said: {log_text(none.detail)}")
        if args.errors and (said := log_text(read(args.errors))):
            lines.append(f"Error output: {said}")

    for line in lines:
        print(line)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8", newline="\n") as file:
            file.write("\n\n".join(lines) + "\n")
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a", encoding="utf-8", newline="\n") as file:
            file.write(f"why={why}\nreview={review}\nplain={plain}\n")
    return 0


if __name__ == "__main__":
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8")
    sys.exit(main(sys.argv[1:]))
