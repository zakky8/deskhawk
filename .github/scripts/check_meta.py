"""Check what search engines read on the built documentation site.

usage: check_meta.py DOCS SITE CARGO_TOML
       check_meta.py docs _site Cargo.toml

DOCS is the source folder, SITE the built one. Every page must have a title
and a description that no other page has, a canonical link, and structured
data that parses, with no type name that begins with a small letter (ImageObject,
not imageObject). The version in the structured data of the home page must be
the one in CARGO_TOML. Every page in DOCS must have a last_modified_at, and it
must be the day of its "Last updated" line where it has one.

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
    return found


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
