"""Check `deskhawk mcp` with the official MCP client for Python.

usage: mcp_conformance.py PROGRAM
       mcp_conformance.py target/debug/deskhawk

PROGRAM is a built DeskHawk. Install the client first, outside the repository:

    python -m venv venv
    venv/bin/python -m pip install "mcp>=2.4"      (venv\\Scripts on Windows)

Run by hand; no workflow runs it. It needs this package, the standard library
and Python 3.11 or newer, takes about a minute at most, and uses no network. It only ever starts
the pretend desktop (`--fake`), with folders and a pipe of its own, so it sees
and touches nothing on the real one and stops no engine that is in use.

The server is reached in two ways: `--fake mcp` answers by itself, and `mcp` in
front of an engine host (`--fake serve`) passes the lines on, which is what an
app gets. On each way the client speaks the revision with a handshake
(2025-11-25) and the one without (2026-07-28), and calls every tool with input
that is right and input that is wrong. What the client never sends, such as a
broken line or a call before the handshake, is written to the server directly.

Exit code: 0 when every check passed, 1 when one did not, 2 on wrong use.
"""

import asyncio
import base64
import contextlib
import datetime
import json
import os
import platform
import queue
import re
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from importlib import metadata

try:
    from mcp import Client, MCPError, StdioServerParameters, types
except ImportError:
    print("this check needs the package mcp, version 2.4 or newer", file=sys.stderr)
    sys.exit(2)

HANDSHAKE = ["2025-11-25", "2025-06-18"]
PER_REQUEST = "2026-07-28"
META = {
    "io.modelcontextprotocol/protocolVersion": PER_REQUEST,
    "io.modelcontextprotocol/clientCapabilities": {},
    "io.modelcontextprotocol/clientInfo": {"name": "conformance", "version": "1"},
}
# What every call may take before it counts as unanswered.
PATIENCE = 20
LONG_WAIT = {"until": {"window": "Never There"}, "timeout_ms": 45000}

# Each tool with input that is right and input that is wrong, in the order they
# are called. `act` gets the ref of a button that `find` returned. `limit` and
# `stop` come last: they hold for every call after them.
TOOLS = [
    ("windows", {}, {"all": True}),
    ("see", {"scope": "all", "max": 2000, "offscreen": True, "colors": True}, {"scope": "deep"}),
    ("find", {"query": "Add", "role": "button"}, {"query": 3}),
    ("act", {"steps": [{"invoke": None}]}, {"steps": []}),
    ("wait", {"until": {"change": True}, "timeout_ms": 100}, {"until": {}}),
    ("look", {"target": "screen", "max_px": 2048}, {"max_px": 1}),
    ("apps", {"text": "fake"}, {"text": 1}),
    ("clipboard", {}, {"now": True}),
    ("status", {}, {"stop": True}),
    ("limit", {"apps": ["fakeedit"]}, {"off": "yes"}),
    ("stop", {"reason": "the check is over"}, {"reason": 5}),
]
# Nobody can be asked on the pretend desktop, so the answer has to be a No.
REFUSED = {"clipboard"}


class Report:
    def __init__(self):
        self.passed = 0
        self.failed = 0

    def part(self, title):
        print(f"\n{title}")

    def check(self, what, ok, seen=""):
        self.passed += bool(ok)
        self.failed += not ok
        print(f"  {'ok  ' if ok else 'FAIL'} {what}" + ("" if ok else f": {str(seen)[:400]}"))


class Bed:
    """Folders, a pipe name and, for the second way, a pretend engine host."""

    def __init__(self, program, hosted):
        self.program = program
        self.hosted = hosted
        self.args = ["mcp"] if hosted else ["--fake", "mcp"]

    def __enter__(self):
        self.dir = tempfile.TemporaryDirectory(prefix="deskhawk-mcp-", ignore_cleanup_errors=True)
        self.env = {
            "DESKHAWK_PIPE": f"deskhawk-mcp-{uuid.uuid4().hex[:12]}",
            "DESKHAWK_STATE_DIR": os.path.join(self.dir.name, "state"),
            "DESKHAWK_AUDIT_DIR": os.path.join(self.dir.name, "audit"),
            "DESKHAWK_PRESENCE": "off",
            # Never start an engine by itself: that one would be real.
            "DESKHAWK_NO_AUTOSTART": "1",
        }
        self.host = None
        if self.hosted:
            self.host = subprocess.Popen(
                [self.program, "--fake", "serve"],
                env=self.whole_env(),
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            until = time.monotonic() + PATIENCE
            while self.command("--fake", "status") != 0:
                if self.host.poll() is not None or time.monotonic() > until:
                    self.__exit__()
                    sys.exit("the pretend engine host did not start")
                time.sleep(0.05)
        return self

    def __exit__(self, *_):
        if self.host:
            self.command("--fake", "serve", "--shutdown")
            try:
                self.host.wait(PATIENCE)
            except subprocess.TimeoutExpired:
                self.host.kill()
                self.host.wait()
        self.dir.cleanup()

    def whole_env(self):
        kept = {k: v for k, v in os.environ.items() if not k.upper().startswith("DESKHAWK_")}
        return kept | self.env

    def command(self, *args):
        done = subprocess.run([self.program, *args], env=self.whole_env(), capture_output=True)
        return done.returncode


# ------------------------------------------------------ with the client


def form(result):
    """What is wrong with the content of a tool's answer, or nothing."""
    if not result.content:
        return "no content"
    for block in result.content:
        if block.type == "text":
            if not block.text:
                return "an empty text"
        elif block.type == "image":
            data = base64.b64decode(block.data, validate=True)
            if block.mime_type != "image/png" or not data.startswith(b"\x89PNG\r\n\x1a\n"):
                return f"a picture that is no {block.mime_type}"
        else:
            return f"a block of the type {block.type}"
    return ""


def text_of(result):
    return "\n".join(b.text for b in result.content if b.type == "text")


async def refused(call):
    """The code of the protocol error that a request ends with."""
    try:
        return f"no error but {await call!r}"
    except MCPError as error:
        return error.code


async def with_client(bed, mode, report):
    unread = []

    async def message(received):
        if isinstance(received, Exception):
            unread.append(received)

    server = StdioServerParameters(command=bed.program, args=bed.args, env=bed.env)
    async with Client(
        server, mode=mode, message_handler=message, read_timeout_seconds=PATIENCE
    ) as client:
        wanted = HANDSHAKE[0] if mode == "legacy" else PER_REQUEST
        report.check(
            "the client and the server agree on the revision",
            client.protocol_version == wanted,
            client.protocol_version,
        )
        report.check(
            "the server gives its name",
            client.server_info and client.server_info.name == "deskhawk",
            client.server_info,
        )
        report.check(
            "it says that it has tools",
            client.server_capabilities.tools is not None,
            client.server_capabilities,
        )
        report.check("it gives instructions", client.instructions, client.instructions)

        listed = (await client.list_tools()).tools
        names = sorted(tool.name for tool in listed)
        report.check(
            f"it lists the {len(TOOLS)} tools", names == sorted(name for name, *_ in TOOLS), names
        )
        odd = [
            t.name for t in listed if t.input_schema.get("type") != "object" or not t.description
        ]
        report.check("each has a description and takes an object", not odd, odd)

        # `call_tool` itself checks an answer against the revision, and against
        # the output schema of a tool that declares one.
        ref = None
        for name, right, wrong in TOOLS:
            if name == "act":
                right = {"steps": [{"invoke": ref}]}
            result = await client.call_tool(name, right)
            text = text_of(result)
            bad = form(result) or (result.is_error != (name in REFUSED) and text)
            what = "is refused, as nobody can be asked" if name in REFUSED else "works"
            report.check(f"{name} {what} ({len(text.encode())} bytes of text)", not bad, bad)
            if name == "find":
                ref = (re.search(r"\be\d+\b", text) or [None])[0]
            result = await client.call_tool(name, wrong)
            text = text_of(result)
            field = next(iter(wrong))
            good = result.is_error and not form(result) and field in text and "Example: " in text
            report.check(f"{name} names the mistake in wrong input", good, text)
            if name == "status":
                await under_load(client, mode, report)
        result = await client.call_tool("act", {"steps": [{"invoke": ref}]})
        report.check(
            "after a stop, act is refused",
            result.is_error and "stopped" in text_of(result),
            text_of(result),
        )
    report.check("the client could read every line", not unread, unread)


async def under_load(client, mode, report):
    code = await refused(client.call_tool("no_such_tool", {}))
    report.check("an unknown tool is the error -32602", code == types.INVALID_PARAMS, code)

    with contextlib.suppress(TimeoutError):
        async with asyncio.timeout(0.5):
            await client.call_tool("wait", LONG_WAIT)
    begun = time.monotonic()
    result = await client.call_tool("status", {})
    took = time.monotonic() - begun
    report.check(
        "a wait of 45 s that is cancelled makes room for the next call",
        not result.is_error and took < 5,
        took,
    )

    async def find(n):
        return f'"nothing {n}"' in text_of(
            await client.call_tool("find", {"query": f"nothing {n}"})
        )

    own = await asyncio.gather(*(find(n) for n in range(40)))
    report.check("40 calls at once get each its own answer", all(own), own)
    lists = await asyncio.gather(*(client.session.list_tools() for _ in range(60)))
    size = sum(len(one.model_dump_json(by_alias=True, exclude_none=True)) for one in lists)
    full = all(len(one.tools) == len(TOOLS) for one in lists)
    report.check(f"60 tool lists at once arrive whole ({size // 1000} KB)", full, size)

    text = "x" * (4 * 1024 * 1024)
    code = await refused(client.call_tool("act", {"steps": [{"set": "e1", "text": text}]}))
    report.check("a request of more than 4 MiB gets its answer", code == types.PARSE_ERROR, code)

    if mode != "legacy":
        async with client.listen(tools_list_changed=True) as stream:
            honored = stream.honored.model_dump(exclude_none=True)
        report.check(
            "a subscription is taken, for nothing, as the list never changes", not honored, honored
        )
        result = await client.call_tool("status", {})
        report.check("and can be ended", not result.is_error, text_of(result))


# --------------------------------------------------- line by line, without it


def reserved(code):
    """Is this a code that a server may not make up (2026-07-28, Error Codes)?"""
    return -32768 <= code <= -32000


def misfit(message):
    """What keeps a line from being a message of the protocol, or nothing."""
    if message.get("jsonrpc") != "2.0":
        return "jsonrpc"
    if sum(key in message for key in ("result", "error", "method")) != 1:
        return "result, error or method"
    if "id" in message and (
        isinstance(message["id"], bool) or not isinstance(message["id"], (str, int))
    ):
        return "id"
    if "error" in message and "id" not in message:
        # The client would refuse this one: it wants a null here. The schema of
        # the protocol has a string, an integer or no id at all.
        error = message["error"]
        return (
            "" if isinstance(error["code"], int) and isinstance(error["message"], str) else "error"
        )
    types.jsonrpc_message_adapter.validate_python(message)
    return ""


class Lines:
    """The server as a process, and what it writes."""

    def __init__(self, bed):
        self.process = subprocess.Popen(
            [bed.program, *bed.args],
            env=bed.whole_env(),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
        self.written = queue.Queue()
        self.misfits = []
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.process.stdout:
            try:
                message = json.loads(line)
                why = misfit(message)
            except ValueError as error:
                message, why = {}, str(error)
            if why:
                self.misfits.append((why, line[:200]))
            self.written.put(message)
        self.written.put(None)

    def write(self, line):
        self.process.stdin.write(line.encode() + b"\n")
        self.process.stdin.flush()

    def send(self, method, params=None, id=None):
        message = {"jsonrpc": "2.0", "method": method}
        if id is not None:
            message["id"] = id
        if params is not None:
            message["params"] = params
        self.write(json.dumps(message))

    def next(self):
        """The next message, `None` when the server has closed its output."""
        try:
            return self.written.get(timeout=PATIENCE)
        except queue.Empty:
            return {}

    def ask(self, method, params=None, id=1):
        self.send(method, params, id)
        return self.next()

    def shake_hands(self, version=HANDSHAKE[0]):
        client = {"name": "conformance", "version": "1"}
        answer = self.ask(
            "initialize", {"protocolVersion": version, "capabilities": {}, "clientInfo": client}
        )
        self.send("notifications/initialized")
        return answer.get("result", {}).get("protocolVersion")

    def finish(self):
        """Close the input. Returns the exit code, the time it took and what was still written."""
        begun = time.monotonic()
        self.process.stdin.close()
        rest = []
        while message := self.next():
            rest.append(message)
        try:
            code = self.process.wait(PATIENCE)
        except subprocess.TimeoutExpired:
            self.process.kill()
            code = "none, it had to be killed"
        return code, time.monotonic() - begun, rest


def error_of(message):
    """The code of an error and the id it is for."""
    message = message or {}
    return message.get("error", {}).get("code"), message.get("id")


def line_by_line(bed, report):
    server = Lines(bed)
    for n, (method, params) in enumerate(
        [("tools/list", {}), ("tools/call", {"name": "windows", "arguments": {}})]
    ):
        answer = server.ask(method, params, n)
        report.check(
            f"{method} before the handshake is an error", error_of(answer) == (-32602, n), answer
        )
    answer = server.ask("ping", id="early")
    report.check("a ping before the handshake is answered", answer.get("result") == {}, answer)
    for version in HANDSHAKE:
        given = server.shake_hands(version)
        report.check(f"a handshake for {version} gets {version}", given == version, given)
    given = server.shake_hands("1999-01-01")
    report.check(
        "one for an unknown revision gets the newest with a handshake", given == HANDSHAKE[0], given
    )

    for what, line, wanted in [
        ("a line that is not JSON", "hello", (-32700, None)),
        ("half a line", '{"jsonrpc":"2.0","id":1,', (-32700, None)),
        ("a batch", '[{"jsonrpc":"2.0","id":1,"method":"ping"}]', (-32600, None)),
        ("a null as the id", '{"jsonrpc":"2.0","id":null,"method":"ping"}', (-32600, None)),
        ("a fraction as the id", '{"jsonrpc":"2.0","id":1.5,"method":"ping"}', (-32600, None)),
        ("no version of JSON-RPC", '{"id":2,"method":"ping"}', (-32600, 2)),
        (
            "half an emoji in a text",
            '{"jsonrpc":"2.0","id":3,"method":"ping","params":{"a":"\\ud83d"}}',
            (-32700, 3),
        ),
        (
            "params that are a list",
            '{"jsonrpc":"2.0","id":4,"method":"ping","params":[]}',
            (-32602, 4),
        ),
        ("an unknown method", '{"jsonrpc":"2.0","id":5,"method":"resources/list"}', (-32601, 5)),
        (
            "arguments that are a text",
            '{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"see","arguments":"x"}}',
            (-32602, 6),
        ),
        (
            "a cursor that it never gave",
            '{"jsonrpc":"2.0","id":7,"method":"tools/list","params":{"cursor":"x"}}',
            (-32602, 7),
        ),
    ]:
        server.write(line)
        answer = server.next()
        whose = "without an id" if wanted[1] is None else "with its id"
        report.check(
            f"{what} is the error {wanted[0]} {whose}",
            error_of(answer) == wanted and answer.get("id", 0) is not None,
            answer,
        )

    # The revision without a handshake.
    future = META | {"io.modelcontextprotocol/protocolVersion": "2099-01-01"}
    answer = server.ask("tools/list", {"_meta": future})
    data = answer.get("error", {}).get("data", {})
    good = (
        error_of(answer) == (-32022, 1)
        and PER_REQUEST in data.get("supported", [])
        and data.get("requested") == "2099-01-01"
    )
    report.check("a request of an unknown revision is the error -32022", good, answer)
    short = {k: v for k, v in META.items() if not k.endswith("clientCapabilities")}
    answer = server.ask("tools/list", {"_meta": short})
    report.check(
        "one that leaves out the client's capabilities is -32602",
        error_of(answer) == (-32602, 1),
        answer,
    )
    for n in range(17):
        server.send("subscriptions/listen", {"_meta": META, "notifications": {}}, f"listen {n}")
    answers = [server.next() for _ in range(17)]
    code, whose = error_of(answers[-1])
    good = (
        all("method" in a for a in answers[:-1])
        and whose == "listen 16"
        and code
        and not reserved(code)
    )
    report.check(f"a subscription too many is an error of its own ({code})", good, answers[-1])
    code, _, rest = server.finish()
    ended = [m["id"] for m in rest if m.get("result", {}).get("resultType") == "complete"]
    report.check(
        "the others are ended with a result when the input ends",
        len(ended) == 16 and code == 0,
        (code, rest),
    )
    report.check("every line fits the protocol", not server.misfits, server.misfits)

    # A call that runs, and one behind it.
    server = Lines(bed)
    server.shake_hands()
    server.send("tools/call", {"name": "wait", "arguments": LONG_WAIT}, "long")
    time.sleep(0.3)
    answer = server.ask("ping", id="now")
    report.check("a ping is answered while a call runs", answer.get("id") == "now", answer)
    for n in range(80):
        server.send("tools/list", {}, n)
    answers = [server.next() for _ in range(16)]
    codes = {error_of(a)[0] for a in answers}
    good = [a.get("id") for a in answers] == list(range(64, 80)) and not any(
        c is None or reserved(c) for c in codes
    )
    report.check(
        f"requests beyond 64 that wait are an error of its own ({codes})", good, answers[:2]
    )
    server.send("notifications/cancelled", {"requestId": "long", "reason": "the check moved on"})
    answers = [server.next() for _ in range(64)]
    report.check(
        "the 64 are answered in order once the call is cancelled",
        [a.get("id") for a in answers] == list(range(64)),
        answers[:1],
    )
    server.send("tools/call", {"name": "wait", "arguments": LONG_WAIT}, "last")
    time.sleep(0.3)
    code, took, rest = server.finish()
    report.check(
        "the end of the input ends a running call, and the server with code 0",
        code == 0 and took < 5,
        (code, took),
    )
    report.check(
        "that call is answered, and the cancelled one never",
        [m.get("id") for m in rest] == ["last"],
        rest,
    )
    report.check("every line fits the protocol", not server.misfits, server.misfits)


def main():
    if len(sys.argv) != 2 or sys.argv[1].startswith("-"):
        print(__doc__, file=sys.stderr)
        return 2
    program = os.path.abspath(sys.argv[1])
    if not os.path.isfile(program):
        print(f"{sys.argv[1]} is not a file", file=sys.stderr)
        return 2
    version = subprocess.run([program, "--version"], capture_output=True, text=True).stdout.strip()
    today = datetime.datetime.now(datetime.timezone.utc).date()
    print(
        f"{version}, with mcp {metadata.version('mcp')} on Python {platform.python_version()}, {platform.platform()}, {today}"
    )
    report = Report()
    for hosted, way in [(False, "the server by itself"), (True, "in front of an engine host")]:
        for mode, revision in [("legacy", HANDSHAKE[0]), ("auto", PER_REQUEST)]:
            report.part(f"{way}, {revision}, with the client")
            with Bed(program, hosted) as bed:
                asyncio.run(with_client(bed, mode, report))
        report.part(f"{way}, line by line")
        with Bed(program, hosted) as bed:
            line_by_line(bed, report)
    print(f"\n{report.passed} checks passed, {report.failed} failed")
    return 1 if report.failed else 0


if __name__ == "__main__":
    sys.exit(main())
