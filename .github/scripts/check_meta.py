"""Check what search engines read on the built documentation site.

usage: check_meta.py DOCS SITE CARGO_TOML
       check_meta.py docs _site Cargo.toml

DOCS is the source folder, SITE the built one. Every page must have a title
and a description that no other page has, a canonical link, and structured
data that parses, with no type name that begins with a small letter (ImageObject,
not imageObject). The version in the structured data of the home page must be
the one in CARGO_TOML. Every page in DOCS must have a last_modified_at, and it
must be the day of its "Last updated" line where it has one.

The README, the pages and llms.txt say how many agent programs were set up,
how many of them started the MCP server and how many listed its tools. Those
numbers must be the ones that follow from the newest record of such runs, in
the folder records beside DOCS. Only the wordings in COUNTS are read, with
numbers in digits or in words up to twelve: a count worded in another way, such
as "the other two", can be wrong and pass. The README and agents.md must state
each of the three counts; another page may leave one out.

Exit code: 0 when all is well, 1 with one line per problem, 2 on wrong use.
"""

import json
import re
import sys
from pathlib import Path


def first(pattern, text):
    hit = re.search(pattern, text, re.S | re.M)
    return hit.group(1).strip() if hit else ""


def types(data):
    """Every "@type" in structured data, however deep it lies."""
    if isinstance(data, dict):
        name = data.get("@type", [])
        yield from name if isinstance(name, list) else [name]
        data = list(data.values())
    if isinstance(data, list):
        for item in data:
            yield from types(item)


WORDS = "zero one two three four five six seven eight nine ten eleven twelve".split()
NUMBER = r"\b(%s|\d+)" % "|".join(WORDS)
# How the pages word each count. The words after "more" leave out Claude Code
# and Codex, which such a sentence names before it.
COUNTS = (
    ("set up", 0, NUMBER + r" (?:agent )?programs (?:were|have been) \[?set up"),
    ("set up", 2, NUMBER + r" more (?:agent )?programs were \[?set up"),
    ("started", 0, NUMBER + r" (?:agent programs|programs|of them)(?: have)? started"),
    ("listed", 0, NUMBER + r"(?: of them| of the six, [^.|]*?,)?(?: also)? listed its (?:eleven )?tools"),
)


def counts_on_record(record):
    """How many agent programs a record names, and what they did."""
    rows = [[cell.strip() for cell in line.strip("|").split(" | ")]
            for line in record.splitlines() if line.startswith("| ")]
    start = rows.index(["Program", "Version", "Installed from"]) + 1
    names = set()
    for row in rows[start:]:
        if row[:2] == ["Program", "What was looked at"]:
            break
        names.add(row[0])
    started, listed = set(), set()
    for row in rows[start:]:
        if len(row) == 3 and row[0] in names:
            tools = "tools of the server" in row[1] and row[2].isdigit() or "tools (" in row[2]
            if tools:
                listed.add(row[0])
            if tools or re.search(r"\bconnected\b", row[2], re.I):
                started.add(row[0])
    return {"set up": len(names), "started": len(started), "listed": len(listed)}


def count_problems(docs):
    root = Path(docs).resolve().parent
    records = sorted((root / "records").glob("*-agent-programs-*.md"))
    if not records:
        return ["records: no record of agent programs"]
    real = counts_on_record(records[-1].read_text(encoding="utf-8"))
    found = []
    pages = [root / "README.md", root / "docs" / "llms.txt", *sorted((root / "docs").rglob("*.md"))]
    for page in pages:
        name = page.relative_to(root).as_posix()
        text = " ".join(page.read_text(encoding="utf-8").split())
        read, kinds = set(), set()
        for kind, named, pattern in COUNTS:
            for hit in re.finditer(pattern, text, re.I):
                word = hit.group(1).lower()
                said = WORDS.index(word) if word in WORDS else int(word)
                read.add(hit.start())
                kinds.add(kind)
                if said + named != real[kind]:
                    found.append('%s: "%s", but %s has %d %s' % (name, hit.group(0), records[-1].name, real[kind], kind))
        for hit in re.finditer(NUMBER + r" (?:more )?agent programs", text, re.I):
            if hit.start() not in read:
                found.append('%s: "%s": this check does not know what is counted; word it as in COUNTS' % (name, hit.group(0)))
        if name in ("README.md", "docs/agents.md"):
            for kind in real:
                if kind not in kinds:
                    found.append("%s: no count of the agent programs that were %s" % (name, kind))
    return found


def problems(docs, site, cargo):
    found, seen = [], {}
    pages = sorted(Path(site).glob("*.html"))
    if not pages:
        return ["%s holds no HTML page" % site]
    versions = []
    for page in pages:
        text = page.read_text(encoding="utf-8")
        title = first(r"<title>(.*?)</title>", text)
        about = first(r'<meta name="description" content="(.*?)"', text)
        for kind, value in (("title", title), ("description", about)):
            if not value:
                found.append("%s: no %s" % (page.name, kind))
            elif (kind, value) in seen:
                found.append("%s: same %s as %s" % (page.name, kind, seen[kind, value]))
            seen.setdefault((kind, value), page.name)
        if not first(r'<link rel="canonical" href="(.*?)"', text):
            found.append("%s: no canonical link" % page.name)
        blocks = re.findall(r'<script type="application/ld\+json">(.*?)</script>', text, re.S)
        if not blocks:
            found.append("%s: no structured data" % page.name)
        for block in blocks:
            try:
                data = json.loads(block)
            except ValueError as e:
                found.append("%s: structured data does not parse: %s" % (page.name, e))
                continue
            for name in types(data):
                if re.match("[a-z]", re.split("[/#:]", str(name))[-1]):
                    found.append("%s: structured data has the type %s, which begins with a small letter" % (page.name, name))
            if page.name == "index.html":
                for item in data.get("@graph", [data]):
                    if "softwareVersion" in item:
                        versions.append(item["softwareVersion"])
    wanted = first(r'^version = "(.*?)"', Path(cargo).read_text(encoding="utf-8"))
    if versions != [wanted]:
        found.append("index.html: softwareVersion is %s, Cargo.toml says %s; set software_version in docs/_config.yml" % (versions, wanted))
    for source in sorted(Path(docs).glob("*.md")):
        text = source.read_text(encoding="utf-8")
        stamp = first(r"^last_modified_at: (\S+)$", text)
        shown = first(r"^Last updated: (\d{4}-\d\d-\d\d)", text)
        if not stamp:
            found.append("%s: no last_modified_at" % source.name)
        elif shown and shown != stamp:
            found.append("%s: last_modified_at is %s, the page says %s" % (source.name, stamp, shown))
    return found + count_problems(docs)


def main(args):
    if len(args) != 3:
        print("usage: check_meta.py DOCS SITE CARGO_TOML", file=sys.stderr)
        return 2
    found = problems(*args)
    for line in found:
        print(line)
    print("%d problems" % len(found))
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
