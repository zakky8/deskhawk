#!/usr/bin/env python3
"""Measures what can be done to a window that is not focused and not on top.

linux-background.sh starts it inside a desktop of its own; it is not meant to
be run on a desktop that somebody uses. For each toolkit it starts two windows
of linux_background_app.py: the front window has the focus and lies over the
right half of the back window. Each case then does one thing to the back
window, and the table says what came of it:

  state    did the back window do it? This is the window's own answer. When the
           accessibility bus says something else, that follows in brackets.
  focus    did the focus leave the front window?
  order    did the back window come to the front?
  pointer  did the pointer move?

"and back" means that it changed and was as before at the end. "not offered"
means that the control or the program has no such action: nothing was tried and
the other columns hold "-".

Exit code: 0 when every case ran, 1 when one could not run or when a control row
is wrong, which means that the table cannot be trusted, 2 for wrong arguments.
"""
import argparse
import json
import os
import re
import socket
import struct
import subprocess
import sys
import threading
import time

import gi
from gi.repository import Gio, GLib

HERE = os.path.dirname(os.path.abspath(__file__))
APP = os.path.join(HERE, "linux_background_app.py")
BACK, FRONT = "Back window", "Front window"
TOOLKITS = ("gtk3", "gtk4", "qt5", "qt6")
SPI = "org.a11y.atspi."


class Gone(Exception):
    """A control, an action or a tool that is not there: the case does not apply."""


class Ended(Exception):
    """One of the two windows went away."""


# ---- the two windows -------------------------------------------------------


class App:
    """One window of the test program: what it is told and what it says."""

    def __init__(self, toolkit, title):
        self.toolkit, self.title, self.lines = toolkit, title, []
        self.news = threading.Condition()
        self.proc = subprocess.Popen(
            [sys.executable, APP, toolkit, title], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
        self.pid, self.over = self.proc.pid, False
        threading.Thread(target=self.listen, daemon=True).start()
        self.version = self.wait_for("ready", 0, 20).split(" ", 1)[1]

    def listen(self):
        for line in self.proc.stdout:
            with self.news:
                self.lines.append(line.rstrip("\n"))
                self.news.notify_all()
        with self.news:
            self.over = True
            self.news.notify_all()

    def wait_for(self, start, since, seconds):
        """The first line from number `since` on that begins with `start`."""
        end = time.monotonic() + seconds
        with self.news:
            while True:
                for line in self.lines[since:]:
                    if line.startswith(start):
                        return line
                if self.over:
                    raise Ended(f"the program ended with code {self.proc.wait()}")
                left = end - time.monotonic()
                if left <= 0 or not self.news.wait(left):
                    raise RuntimeError(f"{self.toolkit}: no line that begins with {start!r}")

    def ask(self, command):
        since = len(self.lines)
        try:
            self.proc.stdin.write(command + "\n")
            self.proc.stdin.flush()
        except OSError:
            pass  # It ended; the next line says so.
        return self.wait_for(command, since, 5)

    def state(self):
        return json.loads(self.ask("state").split(" ", 1)[1])

    def heard(self, since):
        """What it received since then, without the lines about being active."""
        return [line[4:] for line in self.lines[since:]
                if line.startswith("got ") and not line.startswith("got active")]

    def quit(self):
        try:
            self.proc.stdin.write("quit\n")
            self.proc.stdin.flush()
            self.proc.wait(5)
        except (OSError, subprocess.TimeoutExpired):
            self.proc.kill()


# ---- the accessibility bus -------------------------------------------------


class Bus:
    """Plain calls on the accessibility bus, with nothing kept in between."""

    ROOT = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")
    STATES = {"checked": 4, "expanded": 10, "focused": 12, "selected": 23}

    def __init__(self):
        session = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        address = session.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus",
                                    "GetAddress", None, None, 0, 5000, None).unpack()[0]
        flags = Gio.DBusConnectionFlags
        self.bus = Gio.DBusConnection.new_for_address_sync(
            address, flags.AUTHENTICATION_CLIENT | flags.MESSAGE_BUS_CONNECTION, None, None)

    def raw(self, node, interface, method, args=None):
        return self.bus.call_sync(node[0], node[1], interface, method, args, None, 0, 4000, None).unpack()

    def call(self, node, interface, method, sign="", *args):
        packed = GLib.Variant(f"({sign})", args) if sign else None
        return self.raw(node, SPI + interface, method, packed)

    def tell(self, node, interface, method, sign="", *args):
        """A call that acts: says so when the program answers that it did not."""
        try:
            return "" if self.call(node, interface, method, sign, *args) != (False,) else "the call answers no"
        except GLib.Error as error:
            name = (Gio.DBusError.get_remote_error(error) or "").rsplit(".", 1)[-1]
            self.role(node)  # The control itself is still there and answers.
            if name in ("NotSupported", "UnknownMethod", "UnknownObject", "UnknownInterface"):
                raise Gone("the program does not have this call") from error
            raise

    def get(self, node, interface, prop):
        return self.raw(node, "org.freedesktop.DBus.Properties", "Get",
                        GLib.Variant("(ss)", (SPI + interface, prop)))[0]

    def set(self, node, interface, prop, value):
        self.raw(node, "org.freedesktop.DBus.Properties", "Set",
                 GLib.Variant("(ssv)", (SPI + interface, prop, value)))

    def program(self, pid, seconds=10):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            for node in self.call(self.ROOT, "Accessible", "GetChildren")[0]:
                try:
                    told = self.raw(("org.freedesktop.DBus", "/org/freedesktop/DBus"),
                                    "org.freedesktop.DBus", "GetConnectionUnixProcessID",
                                    GLib.Variant("(s)", (node[0],)))[0]
                    if told == pid and self.children(node):
                        return node
                except GLib.Error:
                    pass
            time.sleep(0.2)
        raise RuntimeError("the window is not on the accessibility bus")

    def children(self, node):
        return self.call(node, "Accessible", "GetChildren")[0]

    def role(self, node):
        return self.call(node, "Accessible", "GetRoleName")[0]

    def name(self, node):
        return self.get(node, "Accessible", "Name")

    def has(self, node, state):
        low, high = self.call(node, "Accessible", "GetState")[0]
        return bool((low | high << 32) >> self.STATES[state] & 1)

    def every(self, node, depth=0):
        """Every control below, parents first."""
        for child in self.children(node):
            yield child
            if depth < 14:
                try:
                    yield from self.every(child, depth + 1)
                except GLib.Error:
                    pass

    def find(self, program, name=None, roles=(), last=False):
        found = None
        for node in self.every(program):
            try:
                if (name is None or self.name(node) == name) and (not roles or self.role(node) in roles):
                    if not last:
                        return node
                    found = node
            except GLib.Error:
                pass
        if found is None:
            raise Gone(f"no {name or roles[0]} on the bus")
        return found

    def actions(self, node):
        if SPI + "Action" not in self.call(node, "Accessible", "GetInterfaces")[0]:
            return []
        return [a[0] for a in self.call(node, "Action", "GetActions")[0]]

    def act(self, node, *wanted):
        """Runs the first of the wanted actions that the control offers."""
        names = self.actions(node)
        for want in wanted:
            for n, name in enumerate(names):
                if name.lower() == want.lower():
                    return self.tell(node, "Action", "DoAction", "i", n)
        raise Gone("no such action on the bus")

    def needs(self, node, interface):
        if SPI + interface not in self.call(node, "Accessible", "GetInterfaces")[0]:
            raise Gone(f"no {interface} on the bus")
        return node


# ---- the desktops ----------------------------------------------------------


class Seen:
    """What happened to focus, order and pointer from start to end."""

    def __init__(self, first):
        self.first, self.last, self.all = first, first, [first]

    def add(self, now):
        if now != self.last:
            self.last = now
            self.all.append(now)

    def word(self, part):
        begin, end = getattr(self.first, part), getattr(self.last, part)
        if end != begin:
            return "yes"
        return "and back" if any(getattr(now, part) != begin for now in self.all) else "no"


class Now:
    def __init__(self, focus, order, pointer):
        self.focus, self.order, self.pointer = focus, order, pointer

    def __eq__(self, other):
        return (self.focus, self.order, self.pointer) == (other.focus, other.order, other.pointer)


class X11:
    """Focus, order and pointer as the X server and the window manager tell them."""

    SIZE = {"back": (60, 60, 760, 780), "front": (460, 40, 820, 830)}
    HOME = (1390, 890)

    def __init__(self, back="half"):
        from Xlib import X, display
        from Xlib.protocol import event

        self.X, self.event, self.connect = X, event, display.Display
        self.d = display.Display()
        self.root = self.d.screen().root
        self.ids = {}
        self.half, self.hide = back == "half", back == "minimized"
        if back == "covered":
            self.SIZE = {**self.SIZE, "back": (470, 60, 760, 780)}

    def window(self, wid, d=None):
        return (d or self.d).create_resource_object("window", wid)

    def listed(self, d, prop):
        value = d.screen().root.get_full_property(d.intern_atom(prop), self.X.AnyPropertyType)
        return list(value.value) if value else []

    def adopt(self, which, app):
        """Finds the window of a program by its process id and puts it in its place."""
        for _ in range(100):
            for wid in self.listed(self.d, "_NET_CLIENT_LIST"):
                pid = self.window(wid).get_full_property(self.d.intern_atom("_NET_WM_PID"), self.X.AnyPropertyType)
                if pid and pid.value[0] == app.pid:
                    self.ids[which] = wid
                    x, y, w, h = self.SIZE[which]
                    self.window(wid).configure(x=x, y=y, width=w, height=h)
                    self.d.sync()
                    return
            time.sleep(0.1)
        raise RuntimeError(f"the {which} window did not appear")

    def owner(self, d, focus):
        """Which of the two windows a focused X window belongs to."""
        names = {wid: which for which, wid in self.ids.items()}
        for _ in range(12):
            if isinstance(focus, int):
                return "none"
            if focus.id in names:
                return names[focus.id]
            focus = focus.query_tree().parent
        return "other"

    def now(self, d=None):
        d = d or self.d
        names = {wid: which for which, wid in self.ids.items()}
        active = self.listed(d, "_NET_ACTIVE_WINDOW")
        active = names.get(active[0], "other") if active and active[0] else "none"
        try:
            keys = self.owner(d, d.get_input_focus().focus)
        except Exception:
            keys = "none"
        stack = [names[w] for w in self.listed(d, "_NET_CLIENT_LIST_STACKING") if w in names]
        at = d.screen().root.query_pointer()
        return Now((active, keys), stack[-1:] == ["back"], (at.root_x, at.root_y))

    def watch(self, seen, stop, ready):
        """Looks about once a millisecond, and hears of each move of focus and pointer in between.

        A change of the order that lasts less than about 3 milliseconds is not seen.
        """
        d, X = self.connect(), self.X
        d.screen().root.change_attributes(
            event_mask=X.PropertyChangeMask | X.PointerMotionMask | X.EnterWindowMask | X.LeaveWindowMask)
        front = self.window(self.ids["front"], d)
        front.change_attributes(event_mask=X.FocusChangeMask)
        d.sync()
        ready.set()
        while not stop.is_set():
            while d.pending_events():
                event = d.next_event()
                was = seen.last
                if event.type in (X.MotionNotify, X.EnterNotify, X.LeaveNotify):
                    seen.add(Now(was.focus, was.order, (event.root_x, event.root_y)))
                elif event.type == X.FocusOut and event.mode == X.NotifyNormal and event.detail != X.NotifyInferior:
                    seen.add(Now(("none", "none"), was.order, was.pointer))
            seen.add(self.now(d))
            time.sleep(0.001)
        d.close()

    def request(self, which, kind, *data):
        """Asks the window manager for something, as a task bar does."""
        message = self.event.ClientMessage(window=self.ids[which], client_type=self.d.intern_atom(kind),
                                           data=(32, [*data, 0, 0, 0, 0, 0][:5]))
        self.root.send_event(message, event_mask=self.X.SubstructureRedirectMask | self.X.SubstructureNotifyMask)
        self.d.sync()

    def activate(self, which):
        self.request(which, "_NET_ACTIVE_WINDOW", 2)

    def shows(self):
        """Is the back window anywhere on the screen, or is it minimised?"""
        state = self.window(self.ids["back"]).get_full_property(self.d.intern_atom("_NET_WM_STATE"),
                                                                self.X.AnyPropertyType)
        return not state or self.d.intern_atom("_NET_WM_STATE_HIDDEN") not in state.value

    def ready(self):
        """The front window has the focus and is on top, the pointer is at home."""
        for _ in range(60):
            now, shows = self.now(), self.shows()
            if now.focus == ("front", "front") and not now.order and now.pointer == self.HOME and shows != self.hide:
                return
            if shows == self.hide:
                self.request("back", "WM_CHANGE_STATE", 3)
            if now.pointer != self.HOME:
                self.root.warp_pointer(*self.HOME)
            if now.focus != ("front", "front") or now.order:
                self.activate("front")
            self.d.sync()
            time.sleep(0.1)
        raise RuntimeError(f"the desktop does not go back to its start: {now.focus} {now.order} {now.pointer}")

    def point(self, place, covered=False):
        """A point on a control of the back window, on its visible or its covered half."""
        origin = self.root.translate_coords(self.window(self.ids["back"]), 0, 0)
        return origin.x + (600 if covered else 200), origin.y + place[1] + min(place[3] // 2, 60)

    def popups(self):
        """Menus and lists that programs put above every window."""
        out = []
        for child in self.root.query_tree().children:
            try:
                about = child.get_attributes()
                size = child.get_geometry()
                if about.override_redirect and about.map_state == self.X.IsViewable and size.width > 20:
                    out.append(child.id)
            except Exception:
                pass
        return out

    def click_front(self, place):
        """The person clicks on a control of the front window."""
        origin = self.root.translate_coords(self.window(self.ids["front"]), 0, 0)
        self.fake(self.X.MotionNotify, x=origin.x + place[0] + place[2] // 2, y=origin.y + place[1] + place[3] // 2)
        self.press_button(1)

    def keys_held(self):
        """Does a program hold the whole keyboard, as an open menu does?"""
        X = self.X
        answer = self.root.grab_keyboard(False, X.GrabModeAsync, X.GrabModeAsync, X.CurrentTime)
        if answer == X.GrabSuccess:
            self.d.ungrab_keyboard(X.CurrentTime)
        self.d.sync()
        return answer == X.AlreadyGrabbed

    # ---- input ----

    def stray(self):
        self.root.warp_pointer(self.HOME[0] - 300, self.HOME[1] - 10)
        self.d.sync()
        self.root.warp_pointer(*self.HOME)
        self.d.sync()

    def fake(self, kind, detail=0, **at):
        self.d.xtest_fake_input(kind, detail, **at)
        self.d.sync()

    def press_key(self, name="a"):
        from Xlib import XK

        code = self.d.keysym_to_keycode(XK.string_to_keysym(name))
        self.fake(self.X.KeyPress, code)
        self.fake(self.X.KeyRelease, code)

    def press_button(self, button):
        self.fake(self.X.ButtonPress, button)
        self.fake(self.X.ButtonRelease, button)

    def second(self):
        """Another pointer and keyboard beside those of the person, as "xinput create-master" makes them.

        Its keyboard keeps the focus it is made with, which follows its own
        pointer: keys go to the window that pointer is on.
        """
        subprocess.run(["xinput", "create-master", "probe"], check=True)
        pair = X11.__new__(X11)
        pair.X, pair.event, pair.connect, pair.ids = self.X, self.event, self.connect, self.ids
        pair.d = self.connect()
        pair.root = pair.d.screen().root
        mine = pair.root.create_window(0, 0, 1, 1, 0, self.X.CopyFromParent)
        pair.d.sync()
        subprocess.run(["xinput", "set-cp", hex(mine.id), "probe pointer"], check=True)
        return pair

    def remove_second(self, pair):
        """Out of every window first: GTK 4 ends when a pointer vanishes inside its window."""
        pair.root.warp_pointer(*self.HOME)
        pair.d.sync()
        time.sleep(0.4)
        subprocess.run(["xinput", "remove-master", "probe pointer"], check=True)
        pair.d.close()

    def press_chord(self):
        """ctrl+a, which marks all the text of a field."""
        from Xlib import XK

        held = self.d.keysym_to_keycode(XK.XK_Control_L)
        self.fake(self.X.KeyPress, held)
        self.press_key()
        self.fake(self.X.KeyRelease, held)

    def send_around(self, wid, at, do):
        """Tells the program that the pointer came and that it has the focus, and takes both back after it.

        GTK 3 drops a sent click while it knows of no pointer in its window, and
        Qt asks to be brought forward while it knows of no focus.
        """
        X, event, win = self.X, self.event, self.window(wid)
        corner = self.root.translate_coords(win, 0, 0)
        how = {"mode": X.NotifyNormal, "detail": X.NotifyNonlinear}
        where = {"time": X.CurrentTime, "root": self.root, "window": win, "child": X.NONE, "root_x": at[0],
                 "root_y": at[1], "event_x": at[0] - corner.x, "event_y": at[1] - corner.y, "state": 0, "flags": 2}
        win.send_event(event.EnterNotify(**where, **how), event_mask=0, propagate=False)
        win.send_event(event.FocusIn(window=win, **how), event_mask=0, propagate=False)
        do()
        time.sleep(0.1)
        win.send_event(event.FocusOut(window=win, **how), event_mask=0, propagate=False)
        win.send_event(event.LeaveNotify(**where, **how), event_mask=0, propagate=False)
        self.d.sync()

    def send(self, wid, kind, detail, at=(0, 0), held=0):
        """An event sent straight to the program that owns the window; it carries the mark of a sent event."""
        win = self.window(wid)
        corner = self.root.translate_coords(win, 0, 0)
        made = kind(time=self.X.CurrentTime, root=self.root, window=win, same_screen=1, child=self.X.NONE,
                    root_x=at[0], root_y=at[1], event_x=at[0] - corner.x, event_y=at[1] - corner.y,
                    state=held, detail=detail)
        win.send_event(made, event_mask=0, propagate=False)
        self.d.sync()


class Wire:
    """A very small Wayland client: virtual keyboards and pointers, as sway lets programs make
    them (virtual-keyboard-unstable-v1 and wlr-virtual-pointer-unstable-v1)."""

    KEYMAP = (
        'xkb_keymap { xkb_keycodes "p" { minimum = 8; maximum = 10; <K1> = 9; <K2> = 10; };'
        ' xkb_types "p" { include "complete" }; xkb_compatibility "p" { include "complete" };'
        ' xkb_symbols "p" { key <K1> {[a]}; key <K2> {[Control_L]}; modifier_map Control {<K2>}; }; };\0').encode()

    def __init__(self):
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.socket.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))
        self.last, self.data, self.globals, self.seats, self.done = 1, b"", [], {}, set()
        self.registry = self.new()
        self.send(1, 1, struct.pack("=I", self.registry))
        self.wait()
        for name, kind in [g for g in self.globals if g[1] == "wl_seat"]:
            self.seats[self.bind(name, kind, 2)] = None
        self.wait()
        self.keyboards = self.only("zwp_virtual_keyboard_manager_v1")
        self.pointers = self.only("zwlr_virtual_pointer_manager_v1")

    def new(self):
        self.last += 1
        return self.last

    def send(self, target, number, body=b"", fd=None):
        message = struct.pack("=II", target, (len(body) + 8) << 16 | number) + body
        if fd is None:
            self.socket.sendall(message)
        else:
            socket.send_fds(self.socket, [message], [fd])

    @staticmethod
    def text(value):
        raw = value.encode() + b"\0"
        return struct.pack("=I", len(raw)) + raw + b"\0" * (-len(raw) % 4)

    def bind(self, name, kind, version):
        made = self.new()
        self.send(self.registry, 0, struct.pack("=I", name) + self.text(kind) + struct.pack("=II", version, made))
        return made

    def only(self, kind):
        for name, told in self.globals:
            if told == kind:
                return self.bind(name, kind, 1)
        raise Gone(f"the compositor has no {kind}")

    def wait(self):
        """Until the compositor has worked through everything that was sent."""
        call = self.new()
        self.send(1, 0, struct.pack("=I", call))
        while call not in self.done:
            more = self.socket.recv(65536)
            if not more:
                raise RuntimeError("the compositor closed the connection")
            self.data += more
            while len(self.data) >= 8:
                sender, word = struct.unpack_from("=II", self.data)
                size, number = word >> 16, word & 0xFFFF
                if len(self.data) < size:
                    break
                body, self.data = self.data[8:size], self.data[size:]
                if sender == 1 and number == 0:
                    raise RuntimeError(f"the compositor says: {body[12:].decode('utf-8', 'replace')}")
                if sender == self.registry and number == 0:
                    name, length = struct.unpack_from("=II", body)
                    self.globals.append((name, body[8:8 + length - 1].decode()))
                elif sender in self.seats and number == 1:
                    length = struct.unpack_from("=I", body)[0]
                    self.seats[sender] = body[4:4 + length - 1].decode()
                elif sender not in self.seats and sender != 1:
                    self.done.add(sender)

    def seat(self, name):
        return next(number for number, told in self.seats.items() if told == name)

    def keyboard(self, seat):
        made = self.new()
        self.send(self.keyboards, 0, struct.pack("=II", self.seat(seat), made))
        file = os.memfd_create("keymap")
        os.write(file, self.KEYMAP)
        self.send(made, 0, struct.pack("=II", 1, len(self.KEYMAP)), file)
        os.close(file)
        self.wait()
        return made

    def pointer(self, seat):
        made = self.new()
        self.send(self.pointers, 0, struct.pack("=II", self.seat(seat), made))
        self.wait()
        return made

    @staticmethod
    def time():
        return int(time.monotonic() * 1000) & 0xFFFFFFFF

    def key(self, keyboard, ctrl=False):
        """The letter a, alone or with ctrl, which marks all the text of a field."""
        for code, down in ((2, 1), (1, 1), (1, 0), (2, 0)) if ctrl else ((1, 1), (1, 0)):
            self.send(keyboard, 1, struct.pack("=III", self.time(), code, down))
            if code == 2:
                self.send(keyboard, 2, struct.pack("=IIII", 4 * down, 0, 0, 0))
            self.wait()

    def move(self, pointer, x, y):
        self.send(pointer, 1, struct.pack("=IIIII", self.time(), x, y, *Sway.SCREEN))
        self.send(pointer, 4)
        self.wait()

    def button(self, pointer, code=0x110):
        for down in (1, 0):
            self.send(pointer, 2, struct.pack("=III", self.time(), code, down))
            self.send(pointer, 4)
            self.wait()

    def wheel(self, pointer):
        self.send(pointer, 5, struct.pack("=I", 0))
        self.send(pointer, 7, struct.pack("=IIii", self.time(), 0, 15 * 256, 1))
        self.send(pointer, 4)
        self.wait()


class Sway:
    """Focus and order as sway tells them. It does not tell where the pointer is: the
    pointer rests over the front window, which says when it moves or leaves. A trip
    of a few milliseconds is not seen that way, one of 50 is."""

    SCREEN = (1400, 900)
    SIZE = X11.SIZE

    def __init__(self):
        self.ids, self.apps, self.place, self.read = {}, {}, "", 0
        self.others, self.half, self.hide = None, True, False
        self.wire = Wire()
        self.keys = self.wire.keyboard("seat0")
        self.mouse = self.wire.pointer("seat0")

    def ask(self, kind, text="", line=None):
        line = line or self.line()
        raw = text.encode()
        line.sendall(b"i3-ipc" + struct.pack("=II", len(raw), kind) + raw)
        return self.answer(line)

    @staticmethod
    def line():
        line = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        line.connect(os.environ["SWAYSOCK"])
        return line

    @staticmethod
    def answer(line):
        def take(size):
            data = b""
            while len(data) < size:
                more = line.recv(size - len(data))
                if not more:
                    raise RuntimeError("sway closed the connection")
                data += more
            return data

        return json.loads(take(struct.unpack_from("=I", take(14), 6)[0]))

    def tell(self, command):
        for done in self.ask(0, command):
            if not done["success"]:
                raise RuntimeError(f"sway: {command}: {done.get('error')}")

    def every(self, node=None):
        node = node or self.ask(4)
        yield node
        for child in node.get("nodes", []) + node.get("floating_nodes", []):
            yield from self.every(child)

    def adopt(self, which, app):
        for _ in range(100):
            for node in self.every():
                if node.get("pid") == app.pid:
                    self.ids[which], self.apps[which] = node["id"], app
                    self.place, self.read = "", 0
                    x, y, w, h = self.SIZE[which]
                    self.tell(f"[con_id={node['id']}] floating enable, border none, resize set {w} {h}, "
                              f"move absolute position {x} {y}")
                    return
            time.sleep(0.1)
        raise RuntimeError(f"the {which} window did not appear")

    def focus_of(self, name, line=None):
        names = {number: which for which, number in self.ids.items()}
        return next((names.get(seat["focus"], "other") for seat in self.ask(101, line=line)
                     if seat["name"] == name), "none")

    def now(self, line=None):
        names = {number: which for which, number in self.ids.items()}
        line = line or self.line()
        focus = self.focus_of("seat0", line)
        order = [names[node["id"]] for node in self.every(self.ask(4, line=line)) if node["id"] in names]
        return Now((focus, focus), order[-1:] == ["back"], self.pointer())

    def pointer(self):
        """Where the front window last had the pointer of the first seat."""
        lines = self.apps["front"].lines
        while self.read < len(lines):
            if lines[self.read].startswith("got pointer"):
                self.place = lines[self.read]
            self.read += 1
        return self.place

    def watch(self, seen, stop, ready):
        """Looks about every two milliseconds, and goes through every place the pointer was at in between."""
        line, told = self.line(), self.apps["front"].lines
        read = len(told)
        ready.set()
        while not stop.is_set():
            while read < len(told):
                if told[read].startswith("got pointer"):
                    seen.add(Now(seen.last.focus, seen.last.order, told[read]))
                read += 1
            seen.add(self.now(line))
            time.sleep(0.001)
        line.close()

    def activate(self, which):
        self.tell(f"[con_id={self.ids[which]}] focus")

    def ready(self):
        self.go_home()
        if self.others and self.focus_of("seat1") == "back":
            # The second seat keeps the focus it once got; over the front window it lets go.
            self.tell("focus_follows_mouse yes")
            self.wire.move(self.others[0], 20, 20)
            self.wire.move(self.others[0], *self.home())
            time.sleep(0.05)
            self.tell("focus_follows_mouse no")
            self.wire.move(self.others[0], 20, 20)
        for _ in range(60):
            now = self.now()
            told = [line for line in self.apps["front"].lines if line.startswith("got active")]
            if now.focus == ("front", "front") and not now.order and told[-1:] == ["got active 1"]:
                return
            if now.focus == ("front", "front"):
                # It has the focus but was told otherwise: only a new focus tells it again.
                self.activate("back")
            self.activate("front")
            time.sleep(0.1)
        raise RuntimeError("the desktop does not go back to its start")

    def point(self, place, covered=False):
        x, y = self.SIZE["back"][:2]
        return x + (600 if covered else 200), y + place[1] + min(place[3] // 2, 60)

    def popups(self):
        """Windows that the back program opened beside its first one. Other popups sway does not tell of."""
        return [node["id"] for node in self.every()
                if node.get("pid") == self.apps["back"].pid and node["id"] not in self.ids.values()]

    def click_front(self, place):
        """The person clicks on a control of the front window."""
        x, y = self.SIZE["front"][:2]
        self.wire.move(self.mouse, x + place[0] + place[2] // 2, y + place[1] + place[3] // 2)
        self.wire.button(self.mouse)

    def keys_held(self):
        return False

    def press_key(self):
        self.wire.key(self.keys)

    def stray(self):
        x, y = self.home()
        self.wire.move(self.mouse, x - 50, y - 50)
        time.sleep(0.05)
        self.go_home()

    def home(self):
        x, y, w, h = self.SIZE["front"]
        return x + w - 40, y + h - 40

    def go_home(self):
        self.wire.move(self.mouse, *self.home())

    def second(self):
        """The pointer and the keyboard of the second seat, or nothing when there is none."""
        if self.others is None and "seat1" in self.wire.seats.values():
            self.others = self.wire.pointer("seat1"), self.wire.keyboard("seat1")
        return self.others


# ---- one case --------------------------------------------------------------


class Bench:
    """The two windows, the bus and the desktop, and the table that grows."""

    def __init__(self, desk, label, toolkit, deskhawk):
        self.desk, self.label, self.toolkit, self.deskhawk = desk, label, toolkit, deskhawk
        self.bus, self.rows = Bus(), []
        self.back = App(toolkit, BACK)
        desk.adopt("back", self.back)
        self.front = App("gtk3", FRONT)
        desk.adopt("front", self.front)
        try:
            self.program = self.bus.program(self.back.pid)
        except RuntimeError:
            self.program = None
        # A window that the person has used before: Qt treats one without any input so far in its own way.
        desk.activate("back")
        time.sleep(0.3)
        desk.press_key()
        time.sleep(0.2)

    def close(self):
        self.back.quit()
        self.front.quit()

    def quiet(self, least=0.25, most=2.0):
        """Waits until neither window says anything new."""
        end = time.monotonic() + most
        count, since = -1, time.monotonic()
        while time.monotonic() < end:
            now = len(self.back.lines) + len(self.front.lines)
            if now != count:
                count, since = now, time.monotonic()
            elif time.monotonic() - since >= least:
                return
            time.sleep(0.02)

    def case(self, action, do, key, want, told=None, more=None):
        """Does one thing to the back window and writes one row.

        key and want: which part of the window's own state must be what.
        told: what the accessibility bus says about the same thing.
        more: a note about the state after it.
        """
        self.back.ask("reset")
        self.front.ask("reset")
        self.desk.ready()
        self.quiet()
        before = self.back.state()
        marks = len(self.back.lines), len(self.front.lines)
        seen, stop, ready = Seen(self.desk.now()), threading.Event(), threading.Event()
        watcher = threading.Thread(target=self.desk.watch, args=(seen, stop, ready))
        watcher.start()
        ready.wait(5)
        notes = []
        try:
            try:
                said = do()
            except GLib.Error as error:
                name = Gio.DBusError.get_remote_error(error) or error.message
                said = "the call answers " + name.rsplit(".", 1)[-1]
            if said:
                notes.append(said)
            # GTK 4 runs the click of a button a quarter of a second after it answered the call.
            self.quiet(0.6)
            after = self.back.state()
        except Gone as gone:
            self.row(action, "not offered", "-", "-", "-", str(gone))
            return
        except Ended as ended:
            self.row(action, "the program ended", "-", "-", "-", str(ended))
            raise
        finally:
            stop.set()
            watcher.join()
        seen.add(self.desk.now())
        done = before[key] != after[key] and (want(before[key], after[key]) if callable(want) else after[key] == want)
        state = "yes" if done else "no"
        if told:
            try:
                bus_says = bool(told())
            except (GLib.Error, Gone, IndexError):
                bus_says = False
            if bus_says != done:
                state += f" (bus: {'yes' if bus_says else 'no'})"
        for app, name, mark in ((self.back, "back", marks[0]), (self.front, "front", marks[1])):
            heard = [h for h in app.heard(mark) if re.match(r"key|button|wheel", h)]
            if heard:
                notes.append(f"{name} got " + ", ".join(dict.fromkeys(heard)))
        told_active = [line for line in self.front.lines[marks[1]:] if line.startswith("got active")]
        if more and more(after):
            notes.append(more(after))
        if self.desk.hide and self.desk.shows():
            notes.append("the window is no longer minimised")
        if after["menu_open"] or after["choice_open"]:
            notes.append("a popup is open above the front window" if self.desk.popups()
                         else "the program has a popup open")
            notes.append("the person's next key goes to the " + self.next_key())
            notes.append("their next click on the front window " + ("reaches it" if self.next_click() else "is lost"))
        if len(set(seen.last.focus)) == 2:
            notes.append("window manager and X server disagree about the focus")
        elif seen.word("focus") == "yes" and seen.last.focus[0] != "back":
            notes.append("focus went to another window")
        if seen.word("focus") == "no" and "got active 0" in told_active:
            stays = "" if told_active[-1] == "got active 1" else " and hears nothing else after it"
            notes.append("the front window was told that it is not active" + stays)
        self.row(action, state, seen.word("focus"), seen.word("order"), seen.word("pointer"), "; ".join(notes))

    def next_key(self):
        """Who gets a key that the person presses now, as the windows themselves tell it."""
        windows = (("back window", self.back), ("front window", self.front))
        marks = [len(app.lines) for _, app in windows]
        self.desk.press_key()
        self.quiet()
        got = [name for (name, app), mark in zip(windows, marks)
               if any(line.startswith("got key") for line in app.lines[mark:])]
        return " and the ".join(got) or ("popup, which holds the keyboard" if self.desk.keys_held() else "no window")

    def next_click(self):
        """Does a click of the person on the front window get there now?"""
        mark = len(self.front.lines)
        self.desk.click_front(self.front.state()["places"]["Press"])
        self.quiet()
        return any(line.startswith("got button") for line in self.front.lines[mark:])

    def row(self, action, state, focus, order, pointer, note=""):
        row = (self.back.version, self.label, action, state, focus, order, pointer, note)
        self.rows.append(row)
        print(" | ".join(row), flush=True)

    # ---- can the table see a change at all? ----

    def control_cases(self):
        self.case("control: nothing at all", lambda: "", "pressed", 1)
        self.case("control: window manager brings the back window forward",
                  lambda: self.desk.activate("back"), "active", True)
        self.case("control: focus goes to the back window and back", self.visit, "pressed", 1)
        self.case("control: pointer goes away and back", self.desk.stray, "pressed", 1)

    def visit(self):
        self.desk.activate("back")
        time.sleep(0.05)
        self.desk.activate("front")

    # ---- the calls on the accessibility bus ----

    def bus_cases(self):
        bus, program = self.bus, self.program
        if program is None:
            self.row("every call on the accessibility bus", "not offered", "-", "-", "-", self.absent())
            return

        def find(name=None, *roles):
            return bus.find(program, name, roles)

        button = find("Press", "push button", "button")
        tick = find("Tick", "check box", "checkbox")
        field, level, count = find("Field"), find("Level"), find("Count")
        choice = find(None, "combo box")
        details = find("Details", "toggle button", "button", "tree item")
        rows = find("List", "list box", "list")
        row3 = bus.children(rows)[2]
        line40 = find("Line 40")
        text = lambda: bus.call(field, "Text", "GetText", "ii", 0, bus.get(field, "Text", "CharacterCount"))[0]

        self.case("Action on a button", lambda: bus.act(button, "click", "press"), "pressed", 1)
        self.case("Action on a check box", lambda: bus.act(tick, "click", "toggle"), "tick", True,
                  lambda: bus.has(tick, "checked"))
        self.case("Action on a menu title",
                  lambda: bus.act(find("File"), "click", "showmenu"), "menu_open", True)
        self.case("Action on a menu item, menu not open",
                  lambda: bus.act(find("Save"), "click", "press"), "menu", "Save")
        self.case("Action on the window: win.save",
                  lambda: bus.act(bus.children(program)[0], "win.save"), "menu", "Save")
        self.case("Action on a list row", lambda: bus.act(row3, "toggle", "click", "activate"), "row", 3)
        self.case("Action on a drop-down list", lambda: self.open_choice(choice), "choice_open", True)
        self.case("Action on a part that folds", lambda: bus.act(details, "activate", "expand or contract"),
                  "details", True, lambda: bus.has(details, "expanded"))
        self.case("Action SetFocus on the text field", lambda: bus.act(field, "setfocus"), "focus", "Field")

        def edit(method, sign, *args):
            return lambda: bus.tell(bus.needs(field, "EditableText"), "EditableText", method, sign, *args)

        self.case("EditableText.SetTextContents", edit("SetTextContents", "s", "by the bus"), "field", "by the bus",
                  lambda: text() == "by the bus")
        self.case("EditableText.InsertText", edit("InsertText", "isi", 5, "ed", 2), "field", "started",
                  lambda: text() == "started")
        self.case("EditableText.DeleteText", edit("DeleteText", "ii", 0, 2), "field", "art", lambda: text() == "art")
        self.case("Text.SetCaretOffset",
                  lambda: bus.tell(field, "Text", "SetCaretOffset", "i", 2), "caret", 2,
                  lambda: bus.get(field, "Text", "CaretOffset") == 2)
        self.case("Text.AddSelection",
                  lambda: bus.tell(field, "Text", "AddSelection", "ii", 1, 3), "marked", [1, 3],
                  lambda: bus.call(field, "Text", "GetSelection", "i", 0) == (1, 3))
        self.case("Text.ScrollSubstringTo on a line out of view",
                  lambda: bus.tell(bus.needs(line40, "Text"), "Text", "ScrollSubstringTo", "iiu", 0, 4, 6),
                  "scroll", lambda _old, new: new > 0)

        def value(node, number):
            return lambda: bus.set(bus.needs(node, "Value"), "Value", "CurrentValue", GLib.Variant("d", number))

        self.case("Value on a slider", value(level, 42.0), "level", 42.0,
                  lambda: bus.get(level, "Value", "CurrentValue") == 42.0)
        self.case("Value on a number field", value(count, 7.0), "count", 7.0,
                  lambda: bus.get(count, "Value", "CurrentValue") == 7.0)
        self.case("Value on a scroll bar", lambda: self.scroll_by_value(), "scroll", lambda _old, new: new > 0)
        self.case("Selection.SelectChild on a list",
                  lambda: bus.tell(bus.needs(rows, "Selection"), "Selection", "SelectChild", "i", 2),
                  "row", 3, lambda: bus.has(row3, "selected"))
        self.case("Selection.ClearSelection on a list",
                  lambda: bus.tell(bus.needs(rows, "Selection"), "Selection", "ClearSelection"), "row", 0)
        self.case("Selection.SelectChild on a drop-down list",
                  lambda: bus.tell(bus.needs(choice, "Selection"), "Selection", "SelectChild", "i", 1),
                  "choice", 2)
        self.case("Component.GrabFocus on the text field",
                  lambda: bus.tell(field, "Component", "GrabFocus"), "focus", "Field",
                  lambda: bus.has(field, "focused"))
        self.case("Component.ScrollTo on a button out of view",
                  lambda: bus.tell(find("Far", "push button", "button"), "Component", "ScrollTo", "u", 6),
                  "scroll", lambda _old, new: new > 0)

    def absent(self):
        late = self.toolkit == "qt5" and isinstance(self.desk, Sway)
        return "the program is not on the bus" + (
            "; Qt 5 joins it on Wayland only when the bus starts after the program" if late else "")

    def open_choice(self, choice):
        """The drop-down list itself, or the button inside it that opens it."""
        for node in [choice, *self.bus.children(choice)]:
            try:
                return self.bus.act(node, "press", "showmenu", "click")
            except Gone:
                pass
        raise Gone("no such action on the bus")

    def scroll_by_value(self):
        """The scroll bar that has somewhere to go; the others have nothing to scroll."""
        for node in self.bus.every(self.program):
            if self.bus.role(node) == "scroll bar":
                most = self.bus.get(node, "Value", "MaximumValue")
                if most > 0:
                    self.bus.set(node, "Value", "CurrentValue", GLib.Variant("d", min(200.0, most)))
                    return ""
        raise Gone("no scroll bar with a value on the bus")

    # ---- the steps of deskhawk ----

    def run(self, *args):
        done = subprocess.run([self.deskhawk, *args], capture_output=True, text=True, timeout=60)
        return done.stdout + done.stderr

    def check_desktop(self):
        """No step before deskhawk sees both test windows: else it looks at another desktop."""
        ours = {self.back.pid, self.front.pid}
        for _ in range(10):
            told = self.run("windows", "--json")
            try:
                seen = {window["pid"] for window in json.loads(told[told.index("{"):])["windows"]}
            except (ValueError, KeyError):
                seen = set()
            if ours <= seen:
                return
            time.sleep(0.3)
        raise RuntimeError("deskhawk does not see the two test windows, so no step was sent")

    def listed(self):
        """What deskhawk see lists of the back window: ref, role, name and the rest of the line."""
        seen = self.run("see", "--window", BACK, "--scope", "all", "--offscreen", "--max", "400")
        return re.findall(r'^\s*(e\d+) (\w+) "([^"]*)"(.*)$', seen, re.MULTILINE)

    def ref(self, name, *roles):
        for ref, role, told, _ in self.listed():
            if told == name and (not roles or role in roles):
                return ref
        raise Gone(f"deskhawk see lists no {name}")

    def row_ref(self, name):
        """The ref of a list row: some toolkits write the text of the row into a control of its own."""
        row = None
        for ref, role, told, _ in self.listed():
            row = ref if role == "listitem" else row
            if told == name and row:
                return row
        raise Gone("deskhawk see lists no rows of this list")

    def fold_ref(self):
        """The part that folds. In Qt it is the row of a tree, and the tree has the same name."""
        for ref, role, told, _ in self.listed():
            if told == "Details" and role != "tree":
                return ref
        raise Gone("deskhawk see lists no rows of this tree")

    def choice_ref(self):
        """The drop-down list itself or the button inside it, whichever can be pressed."""
        inside = False
        for ref, role, _, rest in self.listed():
            inside = inside or role == "combobox"
            if inside and " invoke" in rest:
                return ref
        raise Gone("deskhawk see lists no drop-down list")

    def bar_ref(self):
        """The upright scroll bar: the one that has a value."""
        for ref, role, _, rest in self.listed():
            if role == "scrollbar" and rest.startswith(' = "'):
                return ref
        raise Gone("deskhawk see lists no scroll bar with a value")

    def step(self, *args):
        """Runs one step and says in few words what deskhawk answered."""
        answer = self.run("act", *args, "--as-json")
        try:
            step = json.loads(answer[answer.index("{"):])["steps"][0]
        except (ValueError, KeyError, IndexError):
            return "deskhawk: " + answer.strip().splitlines()[-1][:60]
        return f"deskhawk: {step.get('error') or step['effect']}, {step['route']}"

    def deskhawk_cases(self):
        if self.program is None:
            self.row("every step of deskhawk", "not offered", "-", "-", "-", self.absent())
            return
        self.check_desktop()
        places = self.back.state()["places"]

        def step(*args):
            return lambda: self.step(*[a() if callable(a) else a for a in args])

        def ref(name, *roles):
            return lambda: self.ref(name, *roles)

        at = lambda name: "{},{}".format(*self.desk.point(places[name]))
        self.case("invoke <button>", step("invoke", ref("Press", "button")), "pressed", 1)
        self.case("invoke <menu title>", step("invoke", ref("File", "menuitem")), "menu_open", True)
        self.case("invoke <drop-down list>", step("invoke", self.choice_ref), "choice_open", True)
        self.case("toggle <check box> on", step("toggle", ref("Tick", "checkbox"), "on"), "tick", True)
        self.case("set <text field>", step("set", ref("Field"), "by a step"), "field", "by a step")
        self.case("set <slider>", step("set", ref("Level"), "42"), "level", 42.0)
        self.case("set <number field>", step("set", ref("Count"), "7"), "count", 7.0, more=lambda now:
                  "only the text in it changed" if now["count_text"] == "7" and now["count"] != 7.0 else "")
        self.case("select <list row>", step("select", lambda: self.row_ref("Row 3")), "row", 3)
        self.case("expand <part that folds>", step("expand", self.fold_ref), "details", True)
        self.case("menu <window> File Save", step("menu", BACK, "File", "Save"), "menu", "Save")
        self.case("scroll <scroll bar>", step("scroll", self.bar_ref, "3"), "scroll",
                  lambda _old, new: new > 0)
        self.case("scroll <text in the scroll area>", step("scroll", ref("Line 3", "text"), "3"), "scroll",
                  lambda _old, new: new > 0)
        self.case("click <button>", step("click", ref("Press", "button")), "pressed", 1)
        if self.desk.half:
            self.case("click X,Y (visible part)", step("click", at("Press")), "pressed", 1)
            self.case("scroll X,Y (visible part)", step("scroll", at("Area"), "3"), "scroll",
                      lambda _old, new: new > 0)
        self.case("type <text>", step("type", "abc"), "field", lambda _old, new: "abc" in new)
        self.case("type <text> --into <field>", step("type", "abc", "--into", ref("Field")), "field",
                  lambda _old, new: "abc" in new)
        self.case("key a", step("key", "a"), "field", lambda _old, new: new != "start")
        self.case("paste <text> --into <field>", step("paste", "abc", "--into", ref("Field")), "field",
                  lambda _old, new: "abc" in new)
        self.case("focus <window>", step("focus", BACK), "active", True)

    # ---- input that does not go through the accessibility bus ----

    def x11_cases(self):
        desk, X, event = self.desk, self.desk.X, self.desk.event
        places = self.back.state()["places"]
        code = desk.d.keysym_to_keycode(ord("a"))
        wheel = lambda _old, new: new > 0
        back = desk.ids["back"]

        def with_field(do):
            """The text field has the focus inside the back window, so a letter has a place to go."""
            def both():
                self.bus_focus_inside()
                return do()
            return both

        def send_key(held=0):
            desk.send(back, event.KeyPress, code, held=held)
            desk.send(back, event.KeyRelease, code, held=held)

        def send_button(button, name):
            at = desk.point(places[name])
            desk.send(back, event.ButtonPress, button, at)
            desk.send(back, event.ButtonRelease, button, at)

        def send_whole(button, name, covered=False):
            at = desk.point(places[name], covered)

            def both():
                desk.send(back, event.ButtonPress, button, at)
                desk.send(back, event.ButtonRelease, button, at)

            desk.send_around(back, at, both)

        def warp(button, name, covered=False):
            x, y = desk.point(places[name], covered)
            desk.fake(X.MotionNotify, x=x, y=y)
            time.sleep(0.05)
            desk.press_button(button)
            time.sleep(0.05)
            desk.fake(X.MotionNotify, x=desk.HOME[0], y=desk.HOME[1])

        def borrow():
            old = desk.d.get_input_focus()
            desk.window(back).set_input_focus(X.RevertToParent, X.CurrentTime)
            desk.d.sync()
            time.sleep(0.15)
            desk.press_key()
            time.sleep(0.05)
            old.focus.set_input_focus(X.RevertToParent, X.CurrentTime)
            desk.d.sync()

        typed = lambda _old, new: "a" in new.replace("start", "", 1)
        self.case("XSendEvent: key", with_field(send_key), "field", typed)
        self.case("XSendEvent: ctrl+a", with_field(lambda: send_key(X.ControlMask)), "marked", [0, 5])
        self.case("XSendEvent: click", lambda: send_button(1, "Press"), "pressed", 1)
        self.case("XSendEvent: wheel", lambda: send_button(5, "Area"), "scroll", wheel)
        for covered, part in ((False, "visible part"), (True, "covered part")):
            self.case(f"XSendEvent: enter, focus in, click, focus out, leave ({part})",
                      lambda: send_whole(1, "Press", covered), "pressed", 1)
            self.case(f"XSendEvent: enter, focus in, wheel, focus out, leave ({part})",
                      lambda: send_whole(5, "Area", covered), "scroll", wheel)
        self.case("XTEST: key", with_field(desk.press_key), "field", typed)
        self.case("XTEST: wheel, pointer to the visible part and back", lambda: warp(5, "Area"), "scroll", wheel)
        self.case("XTEST: wheel, pointer to the covered part and back", lambda: warp(5, "Area", True), "scroll", wheel)
        self.case("XTEST: click, pointer to the visible part and back", lambda: warp(1, "Press"), "pressed", 1)
        self.case("XSetInputFocus, XTEST key, focus given back", with_field(borrow), "field", typed)

        pair = desk.second()

        def by_pair(do, name, covered=False):
            def there():
                pair.root.warp_pointer(*desk.HOME)
                pair.root.warp_pointer(*desk.point(places[name], covered))
                pair.d.sync()
                time.sleep(0.1)
                do()
                time.sleep(0.1)
                pair.root.warp_pointer(*desk.HOME)
                pair.d.sync()
            return there

        try:
            self.case("second pointer and keyboard: key, visible part", with_field(by_pair(pair.press_key, "Area")),
                      "field", typed)
            self.case("second pointer and keyboard: ctrl+a, visible part",
                      with_field(by_pair(pair.press_chord, "Area")), "marked", [0, 5])
            self.case("second pointer and keyboard: wheel, visible part",
                      by_pair(lambda: pair.press_button(5), "Area"), "scroll", wheel)
            self.case("second pointer and keyboard: wheel, covered part",
                      by_pair(lambda: pair.press_button(5), "Area", True), "scroll", wheel)
            self.case("second pointer and keyboard: click, visible part",
                      by_pair(lambda: pair.press_button(1), "Press"), "pressed", 1)
        finally:
            desk.remove_second(pair)

    def wayland_cases(self):
        desk, wire = self.desk, self.desk.wire
        places = self.back.state()["places"]
        wheel = lambda _old, new: new > 0
        typed = lambda _old, new: "a" in new.replace("start", "", 1)

        def with_field(do):
            def both():
                self.bus_focus_inside()
                return do()
            return both

        def first(do, name, covered=False):
            def there():
                x, y = desk.point(places[name], covered)
                wire.move(desk.mouse, x, y)
                wire.move(desk.mouse, x + 3, y + 3)
                time.sleep(0.1)
                do(desk.mouse)
                time.sleep(0.05)
                desk.go_home()
            return there

        self.case("virtual keyboard: key", with_field(lambda: wire.key(desk.keys)), "field", typed)
        self.case("virtual pointer: wheel, pointer to the visible part and back",
                  first(wire.wheel, "Area"), "scroll", wheel)
        self.case("virtual pointer: wheel, pointer to the covered part and back",
                  first(wire.wheel, "Area", True), "scroll", wheel)
        self.case("virtual pointer: click, pointer to the visible part and back",
                  first(wire.button, "Press"), "pressed", 1)
        if not desk.second():
            self.row("second seat", "not offered", "-", "-", "-", "sway made no second seat")
            return
        pointer, keys = desk.second()

        def second(do, name, covered=False, follow=False):
            def there():
                desk.tell(f"focus_follows_mouse {'yes' if follow else 'no'}")
                wire.move(pointer, 20, 20)
                x, y = desk.point(places[name], covered)
                wire.move(pointer, x, y)
                wire.move(pointer, x + 3, y + 3)
                time.sleep(0.2)
                do()
                time.sleep(0.1)
                wire.move(pointer, 20, 20)
                desk.tell("focus_follows_mouse no")
            return there

        self.case("second seat: key, visible part (focus follows the mouse)",
                  with_field(second(lambda: wire.key(keys), "Area", follow=True)), "field", typed)
        self.case("second seat: ctrl+a, visible part (focus follows the mouse)",
                  with_field(second(lambda: wire.key(keys, True), "Area", follow=True)), "marked", [0, 5])
        self.case("second seat: wheel, visible part", second(lambda: wire.wheel(pointer), "Area"), "scroll", wheel)
        self.case("second seat: wheel, covered part", second(lambda: wire.wheel(pointer), "Area", True),
                  "scroll", wheel)
        self.case("second seat: click, visible part", second(lambda: wire.button(pointer), "Press"), "pressed", 1)

    def bus_focus_inside(self):
        self.back.ask("focus")


# ---- all of it -------------------------------------------------------------


CONTROL = {
    "control: nothing at all": ("no", "no", "no", "no"),
    "control: window manager brings the back window forward": ("yes", "yes", "yes", "no"),
    "control: focus goes to the back window and back": ("no", "and back", "and back", "no"),
    "control: pointer goes away and back": ("no", "no", "no", "and back"),
}


def table(rows):
    head = ("toolkit", "display", "action", "state changed", "focus moved", "order changed", "pointer moved", "notes")
    print("| " + " | ".join(head) + " |")
    print("|" + "---|" * len(head))
    for row in rows:
        print("| " + " | ".join(cell.replace("|", "/") for cell in row) + " |")


def main():
    options = argparse.ArgumentParser()
    options.add_argument("deskhawk")
    options.add_argument("--display", choices=["x11", "wayland"], required=True)
    options.add_argument("--label", required=True)
    options.add_argument("--toolkits", default=",".join(TOOLKITS))
    options.add_argument("--parts", default="control,bus,deskhawk,input")
    options.add_argument("--back", choices=["half", "covered", "minimized"], default="half",
                         help="how much of the back window shows; the last two only on X11 and without the part input")
    chosen = options.parse_args()
    x11 = chosen.display == "x11"
    parts = {
        "control": Bench.control_cases, "bus": Bench.bus_cases, "deskhawk": Bench.deskhawk_cases,
        "input": Bench.x11_cases if x11 else Bench.wayland_cases,
    }
    for name in chosen.toolkits.split(","):
        if name not in TOOLKITS:
            options.error(f"no toolkit {name}: there are {', '.join(TOOLKITS)}")
    for name in chosen.parts.split(","):
        if name not in parts:
            options.error(f"no part {name}: there are {', '.join(parts)}")
    if chosen.back != "half" and (not x11 or "input" in chosen.parts):
        options.error("--back goes with --display x11 and --parts control,bus,deskhawk only")
    desk, rows, broken = X11(chosen.back) if x11 else Sway(), [], False
    try:
        for toolkit in chosen.toolkits.split(","):
            for part in chosen.parts.split(","):
                # New windows for every part, so that nothing of the last one is left.
                bench = Bench(desk, chosen.label, toolkit, chosen.deskhawk)
                try:
                    parts[part](bench)
                except Ended as ended:
                    bench.row(f"the rest of the part {part}", "not run", "-", "-", "-", str(ended))
                    broken = True
                finally:
                    bench.close()
                    rows += bench.rows
    finally:
        table(rows)
    for row in rows:
        if row[2] in CONTROL and row[3:7] != CONTROL[row[2]]:
            print(f"This control row is wrong, so do not trust the table: {' | '.join(row)}")
            broken = True
    sys.exit(1 if broken else 0)


if __name__ == "__main__":
    main()
