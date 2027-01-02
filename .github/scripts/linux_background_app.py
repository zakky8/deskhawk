#!/usr/bin/env python3
"""A small window for linux-background.sh, in GTK 3, GTK 4, Qt 5 or Qt 6.

Usage: linux_background_app.py gtk3|gtk4|qt5|qt6 TITLE

It has a button, a check box, a text field, a slider, a number field, a list,
a menu, a drop-down list, a part that folds and a scroll area. When it is up it
prints "ready" with the version of the toolkit. After that it prints a line for
each key press, button press and turn of the wheel that it receives ("got key a",
"got wheel down"), and takes commands on standard input, one per line:

  state   print "state {...}": what the program itself holds right now
  reset   put everything back to where it was at the start, print "reset"
  focus   the text field gets the focus inside this window, print "focus"
  quit    end

The state comes from the program's own objects and not from the accessibility
bus, so it can be compared with what the bus says.
"""
import json
import os
import sys

ROWS = [f"Row {n}" for n in range(1, 6)]
CHOICES = ["One", "Two", "Three"]
LINES = 40


def say(text):
    sys.stdout.write(text + "\n")
    sys.stdout.flush()


def gtk_version(Gtk):
    return f"GTK {Gtk.get_major_version()}.{Gtk.get_minor_version()}.{Gtk.get_micro_version()}"


class Window:
    """What the windows of all toolkits share: the commands and the counters."""

    def __init__(self):
        self.pressed = 0
        self.far = 0
        self.menu = ""
        # On Wayland no program can ask where the pointer is, so there the window reports its moves.
        self.tells_pointer = "WAYLAND_DISPLAY" in os.environ

    def command(self, line):
        line = line.strip()
        if line == "state":
            say("state " + json.dumps(self.state(), sort_keys=True))
        elif line == "reset":
            self.pressed, self.far, self.menu = 0, 0, ""
            self.show("nothing yet")
            self.reset()
            say("reset")
        elif line == "focus":
            self.focus_field()
            say("focus")
        elif line == "quit":
            os._exit(0)

    def press(self, *_):
        self.pressed += 1
        self.show(f"pressed {self.pressed}")
        say("got press")

    def press_far(self, *_):
        self.far += 1
        self.show(f"far {self.far}")
        say("got press of the far button")

    def chose(self, name):
        self.menu = name
        self.show(f"menu {name}")
        say(f"got menu {name}")

    def show(self, text):
        """What happened last, in the window, where another program can read it."""
        (self.last.setText if hasattr(self.last, "setText") else self.last.set_text)(text)


class Gtk3Window(Window):
    def __init__(self, title):
        super().__init__()
        import gi

        gi.require_version("Gtk", "3.0")
        gi.require_version("Gdk", "3.0")
        from gi.repository import Gdk, GLib, Gtk

        self.Gtk, self.Gdk, self.GLib = Gtk, Gdk, GLib
        self.version = gtk_version(Gtk)
        self.win = Gtk.Window(title=title)
        self.win.set_default_size(760, 760)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        self.win.add(box)

        bar = self.bar = Gtk.MenuBar()
        self.menus = []
        for name, items in (("File", ["Save", "Print"]), ("Edit", ["Mark"])):
            top, menu = Gtk.MenuItem(label=name), Gtk.Menu()
            for item in items:
                entry = Gtk.MenuItem(label=item)
                entry.connect("activate", lambda _w, i=item: self.chose(i))
                menu.append(entry)
            top.set_submenu(menu)
            bar.append(top)
            self.menus.append(menu)
        box.pack_start(bar, False, False, 0)

        self.last = Gtk.Label(label="nothing yet")
        self.button = Gtk.Button(label="Press")
        self.button.connect("clicked", self.press)
        self.tick = Gtk.CheckButton(label="Tick")
        self.field = Gtk.Entry()
        self.level = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 100, 1)
        self.count = Gtk.SpinButton.new_with_range(0, 100, 1)
        self.choice = Gtk.ComboBoxText()
        for item in CHOICES:
            self.choice.append_text(item)
        self.details = Gtk.Expander(label="Details")
        self.details.add(Gtk.Label(label="Hidden text"))
        self.list = Gtk.ListBox()
        for row in ROWS:
            self.list.add(Gtk.Label(label=row))
        self.area = Gtk.ScrolledWindow()
        inner = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        for n in range(LINES):
            inner.pack_start(Gtk.Label(label=f"Line {n + 1}"), False, False, 2)
        far = Gtk.Button(label="Far")
        far.connect("clicked", self.press_far)
        inner.pack_start(far, False, False, 0)
        self.area.add(inner)
        named = {
            "Field": self.field, "Level": self.level, "Count": self.count,
            "Choice": self.choice, "List": self.list, "Area": self.area,
        }
        for name, widget in named.items():
            widget.get_accessible().set_name(name)
        self.parts = {"Press": self.button, "Tick": self.tick, "Details": self.details, **named}
        for widget in (self.last, self.button, self.tick, self.field, self.level, self.count,
                       self.choice, self.details, self.list):
            box.pack_start(widget, False, False, 0)
        box.pack_start(self.area, True, True, 0)

        self.win.connect("destroy", lambda *_: os._exit(0))
        self.win.connect("notify::is-active", lambda *_: say(f"got active {int(self.win.is_active())}"))
        Gdk.Event.handler_set(self.on_event)
        self.reset()

    def on_event(self, event, *_):
        kind, T = event.type, self.Gdk.EventType
        sent = " (marked as sent by a program)" if event.any.send_event else ""
        if kind == T.KEY_PRESS:
            say(f"got key {self.Gdk.keyval_name(event.key.keyval)}{sent}")
        elif kind == T.BUTTON_PRESS:
            say(f"got button {event.button.button}{sent}")
        elif kind == T.SCROLL:
            _ok, _dx, dy = event.get_scroll_deltas()
            way = event.scroll.direction
            dy = {self.Gdk.ScrollDirection.UP: -1.0, self.Gdk.ScrollDirection.DOWN: 1.0}.get(way, dy)
            say(f"got wheel {'down' if dy > 0 else 'up' if dy < 0 else 'end'}{sent}")
        elif kind in (T.ENTER_NOTIFY, T.LEAVE_NOTIFY, T.MOTION_NOTIFY) and self.tells_pointer:
            if event.get_seat() == self.Gdk.Display.get_default().get_default_seat():
                _ok, x, y = event.get_coords()
                say("got pointer " + ("out" if kind == T.LEAVE_NOTIFY else f"{x:.0f},{y:.0f}"))
        self.Gtk.main_do_event(event)

    def focus_name(self):
        focus = self.win.get_focus()
        for name, widget in self.parts.items():
            if focus is not None and (focus is widget or focus.is_ancestor(widget)):
                return name
        return "" if focus is None else type(focus).__name__

    def reset(self):
        # After popdown() alone the menu bar still holds the keyboard and the pointer.
        self.bar.deactivate()
        for menu in self.menus:
            menu.popdown()
        self.choice.popdown()
        self.tick.set_active(False)
        self.field.set_text("start")
        self.level.set_value(10)
        self.count.set_value(1)
        self.choice.set_active(0)
        self.details.set_expanded(False)
        self.list.select_row(self.list.get_row_at_index(0))
        self.area.get_vadjustment().set_value(0)
        self.button.grab_focus()

    def state(self):
        row = self.list.get_selected_row()
        marked = self.field.get_selection_bounds()
        return {
            "active": self.win.is_active(), "focus": self.focus_name(),
            "pressed": self.pressed, "far": self.far, "tick": self.tick.get_active(),
            "field": self.field.get_text(), "caret": self.field.get_position(),
            "marked": list(marked) if marked else [],
            "level": self.level.get_value(), "count": self.count.get_value(),
            "count_text": self.count.get_text(),
            "row": row.get_index() + 1 if row else 0,
            "choice": self.choice.get_active() + 1,
            "choice_open": self.choice.get_property("popup-shown"),
            "details": self.details.get_expanded(), "menu": self.menu,
            "menu_open": any(m.get_mapped() for m in self.menus),
            "scroll": round(self.area.get_vadjustment().get_value()),
            "places": self.places(),
        }

    def focus_field(self):
        self.field.grab_focus()
        self.field.set_position(-1)

    def places(self):
        out = {}
        for name, widget in self.parts.items():
            at = widget.translate_coordinates(self.win, 0, 0)
            size = widget.get_allocation()
            if at:
                out[name] = [at[0], at[1], size.width, size.height]
        return out

    def run(self):
        self.GLib.io_add_watch(sys.stdin, self.GLib.IO_IN | self.GLib.IO_HUP, self.on_input)
        self.win.show_all()
        # Report every move: GTK would join two that come close together.
        self.win.get_window().set_event_compression(False)
        self.Gtk.main()

    def on_input(self, *_):
        line = sys.stdin.readline()
        if not line:
            os._exit(0)
        self.command(line)
        return True


class Gtk4Window(Window):
    def __init__(self, title):
        super().__init__()
        import gi

        gi.require_version("Gtk", "4.0")
        gi.require_version("Gdk", "4.0")
        from gi.repository import Gdk, Gio, GLib, Gtk

        self.Gtk, self.Gdk, self.GLib = Gtk, Gdk, GLib
        self.version = gtk_version(Gtk)
        Gtk.init()
        self.win = Gtk.Window(title=title)
        self.win.set_default_size(760, 760)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        self.win.set_child(box)

        model, group = Gio.Menu(), Gio.SimpleActionGroup()
        for name, items in (("File", ["Save", "Print"]), ("Edit", ["Mark"])):
            menu = Gio.Menu()
            for item in items:
                action = Gio.SimpleAction.new(item.lower(), None)
                action.connect("activate", lambda _a, _p, i=item: self.chose(i))
                group.add_action(action)
                menu.append(item, f"win.{item.lower()}")
            model.append_submenu(name, menu)
        self.win.insert_action_group("win", group)
        self.bar = Gtk.PopoverMenuBar.new_from_model(model)
        box.append(self.bar)

        self.last = Gtk.Label(label="nothing yet")
        self.button = Gtk.Button(label="Press")
        self.button.connect("clicked", self.press)
        self.tick = Gtk.CheckButton(label="Tick")
        self.field = Gtk.Entry()
        self.level = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 100, 1)
        self.count = Gtk.SpinButton.new_with_range(0, 100, 1)
        self.choice = Gtk.DropDown.new_from_strings(CHOICES)
        self.details = Gtk.Expander(label="Details")
        self.details.set_child(Gtk.Label(label="Hidden text"))
        self.list = Gtk.ListBox()
        for row in ROWS:
            self.list.append(Gtk.Label(label=row))
        self.area = Gtk.ScrolledWindow(vexpand=True)
        inner = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        for n in range(LINES):
            inner.append(Gtk.Label(label=f"Line {n + 1}"))
        far = Gtk.Button(label="Far")
        far.connect("clicked", self.press_far)
        inner.append(far)
        self.area.set_child(inner)
        named = {
            "Field": self.field, "Level": self.level, "Count": self.count,
            "Choice": self.choice, "List": self.list, "Area": self.area,
        }
        for name, widget in named.items():
            widget.update_property([Gtk.AccessibleProperty.LABEL], [name])
        self.parts = {"Press": self.button, "Tick": self.tick, "Details": self.details, **named}
        for widget in (self.last, self.button, self.tick, self.field, self.level, self.count,
                       self.choice, self.details, self.list, self.area):
            box.append(widget)

        ears = Gtk.EventControllerLegacy()
        ears.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        ears.connect("event", self.on_event)
        self.win.add_controller(ears)
        self.win.connect("close-request", lambda *_: os._exit(0))
        self.win.connect("notify::is-active", lambda *_: say(f"got active {int(self.win.is_active())}"))
        self.reset()

    def on_event(self, controller, *_):
        event, T = controller.get_current_event(), self.Gdk.EventType
        kind = event.get_event_type()
        if kind == T.KEY_PRESS:
            say(f"got key {self.Gdk.keyval_name(event.get_keyval())}")
        elif kind == T.BUTTON_PRESS:
            say(f"got button {event.get_button()}")
        elif kind == T.SCROLL:
            way = event.get_direction()
            dy = {self.Gdk.ScrollDirection.UP: -1.0, self.Gdk.ScrollDirection.DOWN: 1.0}.get(way)
            dy = event.get_deltas()[1] if dy is None else dy
            say(f"got wheel {'down' if dy > 0 else 'up' if dy < 0 else 'end'}")
        return False

    def popovers(self, widget=None):
        """Every popover below the window that is open now."""
        out, child = [], (widget or self.win).get_first_child()
        while child is not None:
            if isinstance(child, self.Gtk.Popover) and child.get_mapped():
                out.append(child)
            out += self.popovers(child)
            child = child.get_next_sibling()
        return out

    def focus_name(self):
        focus = self.win.get_focus()
        for name, widget in self.parts.items():
            if focus is not None and (focus is widget or focus.is_ancestor(widget)):
                return name
        return "" if focus is None else type(focus).__name__

    def reset(self):
        for popover in self.popovers():
            popover.popdown()
        self.tick.set_active(False)
        self.field.set_text("start")
        self.level.set_value(10)
        self.count.set_value(1)
        self.choice.set_selected(0)
        self.details.set_expanded(False)
        self.list.select_row(self.list.get_row_at_index(0))
        self.area.get_vadjustment().set_value(0)
        self.button.grab_focus()

    def state(self):
        row = self.list.get_selected_row()
        marked = self.field.get_selection_bounds()
        open_now = self.popovers()
        return {
            "active": self.win.is_active(), "focus": self.focus_name(),
            "pressed": self.pressed, "far": self.far, "tick": self.tick.get_active(),
            "field": self.field.get_text(), "caret": self.field.get_position(),
            "marked": list(marked) if marked else [],
            "level": self.level.get_value(), "count": self.count.get_value(),
            "count_text": self.count.get_text(),
            "row": row.get_index() + 1 if row else 0,
            "choice": self.choice.get_selected() + 1,
            "choice_open": any(p.is_ancestor(self.choice) for p in open_now),
            "details": self.details.get_expanded(), "menu": self.menu,
            "menu_open": any(p.is_ancestor(self.bar) for p in open_now),
            "scroll": round(self.area.get_vadjustment().get_value()),
            "places": self.places(),
        }

    def focus_field(self):
        self.field.grab_focus()
        self.field.set_position(-1)

    def places(self):
        out = {}
        for name, widget in self.parts.items():
            ok, rect = widget.compute_bounds(self.win)
            if ok:
                out[name] = [round(v) for v in (rect.get_x(), rect.get_y(), rect.get_width(), rect.get_height())]
        return out

    def run(self):
        self.GLib.io_add_watch(sys.stdin, self.GLib.IO_IN | self.GLib.IO_HUP, Gtk3Window.on_input.__get__(self))
        self.win.present()
        self.GLib.MainLoop().run()


class QtWindow(Window):
    def __init__(self, title, version):
        super().__init__()
        if version == 5:
            from PyQt5 import QtCore, QtGui, QtWidgets as W
        else:
            from PyQt6 import QtCore, QtGui, QtWidgets as W

        self.QtCore, self.QtGui = QtCore, QtGui
        self.version = f"Qt {QtCore.qVersion()}"
        self.app = W.QApplication(["background-probe"])
        self.win = W.QMainWindow()
        self.win.setWindowTitle(title)
        self.win.resize(760, 760)
        middle = W.QWidget()
        box = W.QVBoxLayout(middle)
        self.win.setCentralWidget(middle)

        self.menus = []
        for name, items in (("File", ["Save", "Print"]), ("Edit", ["Mark"])):
            menu = self.win.menuBar().addMenu(name)
            for item in items:
                menu.addAction(item).triggered.connect(lambda _on=False, i=item: self.chose(i))
            self.menus.append(menu)

        self.last = W.QLabel("nothing yet")
        self.button = W.QPushButton("Press")
        self.button.clicked.connect(self.press)
        self.tick = W.QCheckBox("Tick")
        self.field = W.QLineEdit()
        self.level = W.QSlider(QtCore.Qt.Orientation.Horizontal)
        self.level.setRange(0, 100)
        self.count = W.QSpinBox()
        self.count.setRange(0, 100)
        self.choice = W.QComboBox()
        self.choice.addItems(CHOICES)
        self.details = W.QTreeWidget()
        self.details.setHeaderHidden(True)
        self.details.setFixedHeight(60)
        self.branch = W.QTreeWidgetItem(self.details, ["Details"])
        W.QTreeWidgetItem(self.branch, ["Hidden text"])
        self.list = W.QListWidget()
        self.list.addItems(ROWS)
        self.list.setFixedHeight(110)
        self.area = W.QScrollArea()
        inner = W.QWidget()
        lines = W.QVBoxLayout(inner)
        for n in range(LINES):
            lines.addWidget(W.QLabel(f"Line {n + 1}"))
        far = W.QPushButton("Far")
        far.clicked.connect(self.press_far)
        lines.addWidget(far)
        self.area.setWidget(inner)
        self.area.setWidgetResizable(True)
        self.parts = {
            "Press": self.button, "Tick": self.tick, "Field": self.field, "Level": self.level,
            "Count": self.count, "Choice": self.choice, "Details": self.details, "List": self.list,
            "Area": self.area,
        }
        box.addWidget(self.last)
        for name, widget in self.parts.items():
            if name not in ("Press", "Tick"):
                widget.setAccessibleName(name)
            box.addWidget(widget)

        outer = self

        class Ears(QtCore.QObject):
            """Hears each event once, where the window gets it from the system."""

            def eventFilter(self, target, event):
                T = QtCore.QEvent.Type
                if isinstance(target, QtGui.QWindow):
                    if event.type() == T.KeyPress:
                        say(f"got key {outer.key_name(event)}")
                    elif event.type() == T.MouseButtonPress:
                        say(f"got button {outer.number(event.button())}")
                    elif event.type() == T.Wheel:
                        dy = -event.angleDelta().y()
                        say(f"got wheel {'down' if dy > 0 else 'up' if dy < 0 else 'end'}")
                return False

        self.ears = Ears()
        self.app.installEventFilter(self.ears)
        self.app.focusWindowChanged.connect(lambda w: say(f"got active {int(w is not None)}"))
        self.reset()

    @staticmethod
    def key_name(event):
        """The name that GTK gives the key; those without a letter have a number of their own in Qt."""
        named = {0x01000000: "Escape", 0x01000004: "Return", 0x01000020: "Shift_L",
                 0x01000021: "Control_L", 0x01000023: "Alt_L"}
        if event.text() and event.text().isprintable():
            return event.text()
        return named.get(event.key()) or (chr(event.key()).lower() if 32 < event.key() < 127 else hex(event.key()))

    def number(self, button):
        B = self.QtCore.Qt.MouseButton
        return {B.LeftButton: 1, B.MiddleButton: 2, B.RightButton: 3}.get(button, 0)

    def focus_name(self):
        focus = self.win.focusWidget()
        for name, widget in self.parts.items():
            if focus is not None and (focus is widget or widget.isAncestorOf(focus)):
                return name
        return "" if focus is None else type(focus).__name__

    def reset(self):
        for menu in self.menus:
            menu.close()
        self.choice.hidePopup()
        self.tick.setChecked(False)
        self.field.setText("start")
        self.field.deselect()
        self.level.setValue(10)
        self.count.setValue(1)
        self.choice.setCurrentIndex(0)
        self.branch.setExpanded(False)
        self.list.setCurrentRow(0)
        self.area.verticalScrollBar().setValue(0)
        self.button.setFocus()

    def state(self):
        start = self.field.selectionStart()
        marked = [start, start + len(self.field.selectedText())] if self.field.hasSelectedText() else []
        rows = self.list.selectedIndexes()
        return {
            "active": self.win.isActiveWindow(), "focus": self.focus_name(),
            "pressed": self.pressed, "far": self.far, "tick": self.tick.isChecked(),
            "field": self.field.text(), "caret": self.field.cursorPosition(), "marked": marked,
            "level": float(self.level.value()), "count": float(self.count.value()),
            "count_text": self.count.text(),
            "row": rows[0].row() + 1 if rows else 0,
            "choice": self.choice.currentIndex() + 1,
            "choice_open": self.choice.view().isVisible(),
            "details": self.branch.isExpanded(), "menu": self.menu,
            "menu_open": any(m.isVisible() for m in self.menus),
            "scroll": self.area.verticalScrollBar().value(),
            "places": self.places(),
        }

    def focus_field(self):
        self.field.setFocus()
        self.field.end(False)

    def places(self):
        out, zero = {}, self.QtCore.QPoint(0, 0)
        for name, widget in self.parts.items():
            at = widget.mapTo(self.win, zero)
            out[name] = [at.x(), at.y(), widget.width(), widget.height()]
        return out

    def run(self):
        note = self.QtCore.QSocketNotifier(0, self.QtCore.QSocketNotifier.Type.Read)
        note.activated.connect(self.on_input)
        self.win.show()
        self.app.exec()

    def on_input(self, *_):
        line = sys.stdin.readline()
        if not line:
            os._exit(0)
        self.command(line)


def main():
    toolkit, title = sys.argv[1], sys.argv[2]
    kinds = {"gtk3": Gtk3Window, "gtk4": Gtk4Window,
             "qt5": lambda name: QtWindow(name, 5), "qt6": lambda name: QtWindow(name, 6)}
    window = kinds[toolkit](title)
    say(f"ready {window.version}")
    window.run()


if __name__ == "__main__":
    main()
