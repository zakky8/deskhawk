#!/usr/bin/env bash
# Runs the Linux backend against a GTK app in a headless Wayland session.
# On Wayland the backend reads and uses controls through AT-SPI; real input
# and pictures are not available and must say so.
# Usage: linux-wayland.sh PATH_TO_DESKHAWK
set -u
D="$1"
export XDG_RUNTIME_DIR="$(mktemp -d)"; chmod 700 "$XDG_RUNTIME_DIR"
unset DISPLAY
eval "$(dbus-launch --sh-syntax)"
weston --backend=headless-backend.so --socket=wl-deskhawk --width=1280 --height=800 >weston.log 2>&1 &
sleep 3
export WAYLAND_DISPLAY=wl-deskhawk XDG_SESSION_TYPE=wayland GDK_BACKEND=wayland
export GTK_MODULES=gail:atk-bridge NO_AT_BRIDGE=0 GNOME_ACCESSIBILITY=1
/usr/libexec/at-spi-bus-launcher --launch-immediately >/dev/null 2>&1 &
sleep 2
busctl --user set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
galculator >galculator.log 2>&1 &
sleep 5

fail=0
step() { echo; echo "\$ deskhawk $*"; "$D" "$@"; code=$?; echo "[exit $code]"; return $code; }
unsupported() {
  echo; echo "\$ deskhawk $*   (must say unsupported)"
  out=$("$D" "$@" 2>&1); code=$?; echo "$out"; echo "[exit $code]"
  if [ $code -eq 0 ] || ! echo "$out" | grep -q unsupported; then echo "NOT reported as unsupported"; fail=1; fi
}

step status | tee status.txt || fail=1
step windows || fail=1
step see --window galculator --max 120 | tee see.txt
grep -q 'button' see.txt || { echo "see listed no button"; fail=1; tail -5 weston.log galculator.log; }
ref() { grep -E "^\s+e[0-9]+ (push )?button \"$1\"" see.txt | head -1 | awk '{print $1}'; }
seven=$(ref 7); times=$(ref '\*|×|x'); six=$(ref 6); equals=$(ref '=')
echo "refs: 7=$seven times=$times 6=$six equals=$equals"
if [ -n "$seven" ] && [ -n "$six" ] && [ -n "$times" ] && [ -n "$equals" ]; then
  step act invoke "$seven" then invoke "$times" then invoke "$six" then invoke "$equals" | tee act.txt
  step see --window galculator --scope all --max 200 | tee after.txt
  grep -q '42' after.txt act.txt || { echo "the result 42 was not found"; fail=1; }
else
  echo "could not find the four buttons"; fail=1
fi
unsupported act key 1
unsupported look window galculator
"$D" serve --shutdown
exit $fail
