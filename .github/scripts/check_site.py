"""Check the built documentation site.

usage: check_site.py FOLDER SITE_URL
       check_site.py _site https://zakky8.github.io/deskhawk

FOLDER is the built site and SITE_URL is where it is served. Every HTML page
must have exactly one h1 and a title that is not empty, and every link to the
site itself must lead to a file, and to an anchor on that page, that exist in
FOLDER. The links read are the href of a and link and the src of img and
script; other places that can hold an address (srcset, meta tags) are not
read. Links to other sites are not followed: nothing here uses the network.
A link to a numbered line of a Markdown file on GitHub must have ?plain=1:
GitHub shows such a file rendered and ignores the line without it.

Exit code: 0 when all is well, 1 with one line per problem, 2 on wrong use.
"""

import os
import re
import sys
from html.parser import HTMLParser
from urllib.parse import parse_qs, unquote, urljoin, urlsplit

LINKS = {"a": "href", "link": "href", "img": "src", "script": "src"}


class Page(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.h1 = 0
        self.title = ""
        self.anchors = set()
        self.links = []  # (line, address)
        self._in_head = False
        self._in_title = False

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if attrs.get("id"):
            self.anchors.add(attrs["id"])
        if tag == "a" and attrs.get("name"):
            self.anchors.add(attrs["name"])
        if tag == "head":
            self._in_head = True
        elif tag == "h1":
            self.h1 += 1
        elif tag == "title" and self._in_head:
            self._in_title = True
        address = attrs.get(LINKS.get(tag, ""))
        if address is not None:
            self.links.append((self.getpos()[0], address.strip()))

    def handle_endtag(self, tag):
        if tag == "title":
            self._in_title = False
        elif tag == "head":
            self._in_head = False

    def handle_data(self, data):
        if self._in_title:
            self.title += data


def read_site(folder):
    """Every file of the site by its path, and every HTML page parsed."""
    files, pages = set(), {}
    for base, _, names in os.walk(folder):
        for name in names:
            full = os.path.join(base, name)
            path = os.path.relpath(full, folder).replace(os.sep, "/")
            files.add(path)
            if name.lower().endswith((".html", ".htm")):
                page = Page()
                with open(full, encoding="utf-8") as handle:
                    page.feed(handle.read())
                page.close()
                pages[path] = page
    return files, pages


def file_for(path, files):
    """The file GitHub Pages serves for a path below the site's root."""
    if path == "" or path.endswith("/"):
        candidates = [path + "index.html"]
    else:
        candidates = [path, path + ".html", path + "/index.html"]
    return next((c for c in candidates if c in files), None)


def misses_its_line(target):
    """Whether GitHub opens this address at the top of a rendered page."""
    return (
        target.netloc.lower() in ("github.com", "www.github.com")
        and "/blob/" in target.path
        and target.path.lower().endswith((".md", ".markdown", ".mdx"))
        and re.match(r"L\d", target.fragment) is not None
        and "1" not in parse_qs(target.query).get("plain", [])
    )


def problems(folder, site_url):
    files, pages = read_site(folder)
    if not pages:
        return ["%s holds no HTML page" % folder], 0
    site_url = site_url.rstrip("/") + "/"
    site = urlsplit(site_url)
    found = []
    for path, page in sorted(pages.items()):
        if page.h1 != 1:
            found.append("%s: %d h1 headings, expected 1" % (path, page.h1))
        if not page.title.strip():
            found.append("%s: no title" % path)
        for line, address in page.links:
            where = "%s:%d: link to %s" % (path, line, address)
            try:
                target = urlsplit(urljoin(site_url + path, address))
                # An address with a host of its own, whatever the case of its
                # scheme, and also one that begins with two slashes.
                full = bool(urlsplit(address).netloc)
            except ValueError as e:
                found.append("%s: %s" % (where, e))
                continue
            if misses_its_line(target):
                found.append("%s: a line of a Markdown file needs ?plain=1 before the #" % where)
            if target.scheme not in ("http", "https") or target.netloc.lower() != site.netloc.lower():
                continue
            if target.path + "/" == site.path:
                name = ""
            elif target.path.startswith(site.path):
                name = unquote(target.path[len(site.path):])
            elif full:
                continue  # another site on the same host
            else:
                found.append("%s: leaves the site, which is served below %s" % (where, site.path))
                continue
            hit = file_for(name, files)
            if hit is None:
                found.append("%s: no such page or file" % where)
                continue
            anchor = unquote(target.fragment.split(":~:")[0])
            if anchor and anchor != "top" and hit in pages and anchor not in pages[hit].anchors:
                found.append("%s: %s has no such anchor" % (where, hit))
    return found, len(pages)


def main(args):
    if len(args) != 2:
        print("usage: check_site.py FOLDER SITE_URL", file=sys.stderr)
        return 2
    found, count = problems(*args)
    for line in found:
        print(line)
    print("%d pages checked, %d problems" % (count, len(found)))
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
