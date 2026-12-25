#!/usr/bin/env bash
# Measures what works on Linux in a window that is not focused and not on top.
# It starts a desktop of its own that nobody sees, puts two small windows on it
# and acts on the one behind. For each display it prints a table: did it work,
# and did the focus, the order of the windows or the pointer change?
# One display takes about four minutes.
#
# Usage: [WM=xfwm4] linux-background.sh PATH_TO_DESKHAWK [x11|wayland|both] [OPTIONS]
#   WM       the window manager for x11: openbox (the default), xfwm4 or metacity
#   OPTIONS  go to linux_background_probe.py, for example --toolkits gtk4 --parts bus
#
# Packages (Ubuntu): xvfb openbox xinput x11-utils sway dbus at-spi2-core
#   python3-gi python3-xlib python3-pyqt5 python3-pyqt6 gir1.2-gtk-3.0
#   gir1.2-gtk-4.0 qtwayland5 qt6-wayland, and the window manager you choose
set -u
D="$(realpath -e "${1:?the path to deskhawk}")" || exit 2
shift
KIND=both
case "${1:-}" in
  x11 | wayland | both) KIND="$1"; shift ;;
  "" | --*) ;;
  *) echo "the second argument is x11, wayland or both, not $1"; exit 2 ;;
esac
WM="${WM:-openbox}"
[ "$KIND" = wayland ] || command -v -- "$WM" >/dev/null || { echo "there is no window manager $WM here"; exit 2; }
HERE="$(cd "$(dirname "$0")" && pwd)"
[ "$(id -u)" -ne 0 ] || { echo "start this as a normal user: the engine host does not run as root"; exit 2; }

# The Python that the packages above belong to, which need not be the first one found.
PY=""
for p in python3 /usr/bin/python3 /usr/bin/python3.[0-9]*; do
  "$p" -c 'import gi, Xlib, PyQt5.sip, PyQt6.sip' >/dev/null 2>&1 && { PY="$p"; break; }
done
[ -n "$PY" ] || { echo "no python3 here has gi, Xlib, PyQt5 and PyQt6"; exit 2; }

# An engine host of this run only. Without a name of its own the run would reach the
# engine host of this user, which acts on the desktop that they are using.
unset "${!DESKHAWK_@}"
export DESKHAWK_PIPE="background-$$"

ROOM="$(mktemp -d /tmp/background-XXXXXX)"
PIDS=()
DRIVER=""
clean() {
  [ -n "$DRIVER" ] && kill "$DRIVER" 2>/dev/null
  "$D" serve --shutdown >/dev/null 2>&1
  for ((n = ${#PIDS[@]} - 1; n >= 0; n--)); do kill "${PIDS[n]}" 2>/dev/null; done
  sleep 0.5
  rm -r "${ROOM:?}"
}
trap clean EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Settings and state of this run only: nothing of the user is read or written.
fresh() {
  export HOME="$ROOM/$1/home" XDG_RUNTIME_DIR="$ROOM/$1/run"
  export XDG_CONFIG_HOME="$HOME/config" XDG_STATE_HOME="$HOME/state" XDG_DATA_HOME="$HOME/data" XDG_CACHE_HOME="$HOME/cache"
  mkdir -p "$HOME" "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
  unset DISPLAY WAYLAND_DISPLAY SWAYSOCK XDG_SESSION_TYPE GDK_BACKEND QT_QPA_PLATFORM
  unset AT_SPI_BUS_ADDRESS NO_AT_BRIDGE GTK_A11Y GTK_MODULES QT_ACCESSIBILITY
  export GSK_RENDERER=cairo QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 PYTHONDONTWRITEBYTECODE=1
  { read -r DBUS_SESSION_BUS_ADDRESS; read -r pid; } < <(dbus-daemon --session --fork --print-address=1 --print-pid=1)
  export DBUS_SESSION_BUS_ADDRESS; PIDS+=("$pid")
}
reach() { # the accessibility bus, switched on
  /usr/libexec/at-spi-bus-launcher --launch-immediately >/dev/null 2>&1 & PIDS+=($!)
  for _ in $(seq 1 50); do
    busctl --user set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true 2>/dev/null && return
    sleep 0.1
  done
  echo "no accessibility bus"; exit 1
}
version() { "$1" --version 2>/dev/null | grep -o '[0-9]\+\.[0-9.]*[0-9]' | head -1; }
measure() { # in the background, so that a signal to this script ends it at once
  "$PY" "$HERE/linux_background_probe.py" "$D" "$@" & DRIVER=$!
  wait "$DRIVER"; code=$?; DRIVER=""
  "$D" serve --shutdown >/dev/null 2>&1
  return $code
}

on_x11() {
  fresh x11
  # Without -noreset the server forgets everything when its last client leaves.
  Xvfb -noreset -displayfd 3 -screen 0 1400x900x24 3>"$ROOM/number" >/dev/null 2>&1 & PIDS+=($!)
  for _ in $(seq 1 50); do [ -s "$ROOM/number" ] && break; sleep 0.1; done
  DISPLAY=":$(cat "$ROOM/number")"; export DISPLAY XDG_SESSION_TYPE=x11 GDK_BACKEND=x11 QT_QPA_PLATFORM=xcb
  reach
  # Qt 5 looks for the address of the accessibility bus on the root window.
  address="$(busctl --user call org.a11y.Bus /org/a11y/bus org.a11y.Bus GetAddress | sed 's/^s "//; s/"$//')"
  xprop -root -f AT_SPI_BUS 8s -set AT_SPI_BUS "$address"
  "$WM" >/dev/null 2>&1 & PIDS+=($!)
  sleep 1.5
  measure --display x11 --label "X11, $WM $(version "$WM")" "$@"
}

on_wayland() {
  fresh wayland
  cat > "$ROOM/sway.conf" <<'CONF'
output * resolution 1400x900
focus_follows_mouse no
mouse_warping none
default_border none
default_floating_border none
seat seat0 fallback true
CONF
  export SWAYSOCK="$XDG_RUNTIME_DIR/sway.sock"
  WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman sway -c "$ROOM/sway.conf" >/dev/null 2>&1 & PIDS+=($!)
  for _ in $(seq 1 50); do
    WAYLAND_DISPLAY="$(cd "$XDG_RUNTIME_DIR" && ls | grep '^wayland-[0-9]*$' | head -1)"
    [ -n "$WAYLAND_DISPLAY" ] && [ -S "$SWAYSOCK" ] && break; sleep 0.1
  done
  export WAYLAND_DISPLAY XDG_SESSION_TYPE=wayland GDK_BACKEND=wayland QT_QPA_PLATFORM=wayland
  swaymsg 'seat seat1 fallback false' >/dev/null
  reach
  measure --display wayland --label "Wayland, sway $(version sway)" "$@"
}

fail=0
if [ "$KIND" != wayland ]; then on_x11 "$@" || fail=$?; fi
if [ "$KIND" != x11 ]; then on_wayland "$@" || fail=$?; fi
exit $fail
