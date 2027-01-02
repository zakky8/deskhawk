#!/usr/bin/env bash
# Runs the Linux backend against a real GTK app on a virtual X11 desktop.
# Usage: linux-desktop.sh PATH_TO_DESKHAWK
set -u
D="$1"
. "$(dirname "$0")/stop-proof.sh"
export DISPLAY=:99
Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
sleep 2
eval "$(dbus-launch --sh-syntax)"
export GTK_MODULES=gail:atk-bridge NO_AT_BRIDGE=0 GNOME_ACCESSIBILITY=1
openbox >/dev/null 2>&1 &
/usr/libexec/at-spi-bus-launcher --launch-immediately >/dev/null 2>&1 &
sleep 2
busctl --user set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
galculator >/dev/null 2>&1 &
sleep 4

fail=0
step() { echo; echo "\$ deskhawk $*"; "$D" "$@"; code=$?; echo "[exit $code]"; return $code; }

step status || fail=1
step windows || fail=1
step see --window galculator --max 120 | tee see.txt
grep -q 'button' see.txt || { echo "see listed no button"; fail=1; }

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
step act key 1 | tee key.txt
step look window galculator | tee look.txt

# ---- the app limit, with a second app outside it ----
refused() { # refused WORD args...: the command must fail and its output hold WORD
  word="$1"; shift
  echo; echo "\$ deskhawk $*   (must be refused: $word)"
  out=$("$D" "$@" 2>&1); code=$?; echo "$out"; echo "[exit $code]"
  echo "$out" >> refused.txt
  if [ $code -eq 0 ] || ! echo "$out" | grep -q "$word"; then echo "NOT refused as expected"; fail=1; fi
}
box() { # box [PID]: the question box, once it is there, for 30 seconds at
  # most, and no longer than the program that asks runs
  # xdotool ends with BadWindow when any window closes while it looks through them.
  # A limit of 0 would be none for timeout, so what is left is worked out once.
  box_until=$((SECONDS + 30))
  while left=$((box_until - SECONDS)); [ "$left" -gt 0 ]; do
    [ -z "${1:-}" ] || kill -0 "$1" 2>/dev/null || return
    [ -z "${1:-}" ] || [ "$left" -le 2 ] || left=2
    found=$(timeout "$left" xdotool search --sync --onlyvisible --name 'DeskHawk: let agents' | head -1)
    [ -z "$found" ] || { echo "$found"; return; }
    sleep 0.3
  done
}
closed() { # closed WINDOW: wait up to 3 seconds until that box is gone
  for _ in $(seq 1 15); do xdotool getwindowname "$1" >/dev/null 2>&1 || return 0; sleep 0.2; done
  return 1
}
press_yes() { # press_yes PID: a Yes is asked for twice, and counts after a second
  # The second box can have the window number of the first. Then the first seems
  # to stay, and the keys for that go to the second.
  for n in 1 2; do
    win=$(box "$1"); [ -n "$win" ] || break
    sleep 2
    xdotool windowactivate --sync "$win" key alt+y
    closed "$win" || { xdotool windowactivate --sync "$win" key Tab Return; closed "$win"; }
    echo "pressed Yes in box $n ($win)"
  done
  sleep 3
  if kill -0 "$1" 2>/dev/null; then echo "Yes could not be pressed"; pkill zenity; fail=1; fi
}

mousepad >/dev/null 2>&1 &
sleep 6
step windows | tee w2.txt
other=$(grep -iE '^window .*mousepad' w2.txt | head -1)
[ -n "$other" ] || { echo "the second app's window is not listed"; fail=1; }
rect=$(echo "$other" | grep -oE '\[-?[0-9]+,-?[0-9]+ [0-9]+x[0-9]+\]' | head -1)
read -r ox oy ow oh <<<"$(echo "$rect" | sed -E 's/\[(-?[0-9]+),(-?[0-9]+) ([0-9]+)x([0-9]+)\]/\1 \2 \3 \4/')"
px=$((ox + ow / 2)); py=$((oy + oh / 2))
echo "a point in the second app: $px,$py"

step limit galculator | tee limit.txt
grep -q '^limit: "galculator"' limit.txt || { echo "the limit was not set"; fail=1; }
step windows | tee w3.txt
grep -q 'outside the limit' w3.txt || { echo "no count of windows outside the limit"; fail=1; }
refused out_of_scope see --window Mousepad
refused out_of_scope act click "$px,$py"
refused out_of_scope act key a
refused out_of_scope look screen
step act invoke "$seven" | tee in.txt
grep -q 'confirmed' in.txt || { echo "a step inside the limit did not run"; fail=1; }

# Chords that a desktop answers itself, with the allowed app in front: each is
# refused for that reason, no window comes up and the same one stays in front.
# Which chords these are is decided from the documentation of GNOME, KDE and
# Xfce; this desktop has only openbox, so it does not show what those three do.
shown() { xdotool search --onlyvisible --name '.+' 2>/dev/null | sort; }
front() { xdotool getactivewindow 2>/dev/null; }
step act focus galculator
sleep 1
for chord in win+e alt+tab ctrl+alt+t; do
  before=$(shown); had=$(front)
  [ -n "$had" ] || { echo "test setup: no window is in front"; fail=1; }
  refused 'out_of_scope.*the system answers this chord' act key "$chord"
  sleep 2
  # A window that has gone meanwhile is not the chord's doing.
  new=$(comm -13 <(echo "$before") <(shown)); has=$(front)
  for win in $new; do echo "after $chord a window came up: $win $(xdotool getwindowname "$win" 2>/dev/null)"; fail=1; done
  if [ "$had" != "$has" ]; then
    echo "after $chord another window is in front: $has instead of $had"; fail=1
    step act focus galculator
  fi
done
if grep -qi mousepad w3.txt refused.txt in.txt; then echo "a reply named the app outside the limit"; fail=1; fi

# The question box: DeskHawk cannot answer it, No keeps the limit, Yes removes it.
"$D" limit --off > off1.txt 2>&1 & pid=$!
win=$(box)
if [ -n "$win" ]; then
  refused question act key y
  xdotool windowactivate --sync "$win" key Escape
  wait $pid; code=$?; cat off1.txt; echo "[exit $code]"
  { [ $code -eq 1 ] && grep -q 'the limit is unchanged' off1.txt; } || { echo "No did not keep the limit"; fail=1; }
  step limit | tee l2.txt; grep -q '^limit: "galculator"' l2.txt || { echo "the limit changed after No"; fail=1; }

  # After a No the question is not put again for 30 seconds.
  refused 'not asked again yet' limit --off
  sleep 31
  "$D" limit --off > off2.txt 2>&1 & pid=$!
  press_yes $pid
  wait $pid; code=$?; cat off2.txt; echo "[exit $code]"
  { [ $code -eq 0 ] && grep -q '^no limit' off2.txt; } || { echo "Yes did not remove the limit"; fail=1; }
  step windows | tee w4.txt; grep -qi mousepad w4.txt || { echo "the second app is still hidden"; fail=1; }
else
  echo "the question box did not appear"; fail=1; kill $pid 2>/dev/null
fi

# ---- a real click that lands, and the stop key ----
# The second app lies over the calculator: bring the calculator to the front.
step act focus galculator
step see --window galculator --max 120 | tee see.txt
centre() { # centre REF: the middle of that control's rectangle in see.txt, as X,Y
  grep -E "^\s+$1 " see.txt | head -1 | sed -E 's/.*\[(-?[0-9]+),(-?[0-9]+) ([0-9]+)x([0-9]+)\].*/\1 \2 \3 \4/' | awk '{print int($1+$3/2) "," int($2+$4/2)}'
}
nine=$(ref 9); seven=$(ref 7)
at=$(centre "$nine"); echo "the 9 button is at $at"
step act click "$at" | tee click.txt
grep -q 'click .* -> confirmed (input' click.txt || { echo "the real click did not land"; fail=1; }
grep -qE -- '-> "[0-9.]*9"' click.txt || { echo "the display did not take the 9"; fail=1; }

step status | tee st0.txt
grep -q 'stop_key' st0.txt || { echo "the stop key is not active"; fail=1; }
# Ctrl+Alt+Shift+X, pressed from outside DeskHawk.
xdotool key ctrl+alt+shift+x
sleep 2
step status | tee st1.txt
grep -q '^stopped:' st1.txt || { echo "the stop key did not stop the engine"; fail=1; }
refused stopped act invoke "$seven"

"$D" resume > r1.txt 2>&1 & pid=$!
win=$(box)
if [ -n "$win" ]; then
  xdotool windowactivate --sync "$win" key Escape
  wait $pid; cat r1.txt
  grep -q 'still stopped' r1.txt || { echo "No did not keep the stop"; fail=1; }
  sleep 31
  "$D" resume > r2.txt 2>&1 & pid=$!
  press_yes $pid
  wait $pid; cat r2.txt
  grep -q '^resumed' r2.txt || { echo "Yes did not lift the stop"; fail=1; }
  step status | tee st2.txt
  grep -qE '^capabilities: (.* )?stop_key( |$)' st2.txt || { echo "the host that resume started has no stop key"; fail=1; }
  step see --window galculator --max 120 | tee see.txt
  seven=$(ref 7)
  step act invoke "$seven" | tee after-resume.txt
  grep -q 'confirmed' after-resume.txt || { echo "a step did not run after the resume"; fail=1; }
else
  echo "the resume box did not appear"; fail=1; kill $pid 2>/dev/null
fi

# ---- the option that makes an agent prefer the skill ----
# The runner's own home folder stands in for a person's.
mkdir -p "$HOME/.claude"
printf 'Be brief.\n' > "$HOME/.claude/CLAUDE.md"
step skill --install claude --prefer | tee prefer1.txt
grep -q 'use the deskhawk skill' "$HOME/.claude/CLAUDE.md" || { echo "the line was not added"; fail=1; }
grep -q '^Be brief\.$' "$HOME/.claude/CLAUDE.md" || { echo "the file's own text was lost"; fail=1; }
test -f "$HOME/.claude/skills/deskhawk/SKILL.md" || { echo "the skill was not installed"; fail=1; }
step skill --install claude --prefer | tee prefer2.txt
grep -q 'already in' prefer2.txt || { echo "a second run did not say the line is there"; fail=1; }
[ "$(grep -c 'deskhawk:prefer' "$HOME/.claude/CLAUDE.md")" = 2 ] || { echo "a second run added the block again"; fail=1; }
step skill --install claude --no-prefer
printf 'Be brief.\n' | cmp - "$HOME/.claude/CLAUDE.md" || { echo "taking the line out did not give the file back as it was"; fail=1; }
# A linked file, as a dotfiles setup has it: the link stays, its target is edited.
mkdir -p dotfiles && printf 'Be brief.\n' > dotfiles/CLAUDE.md
ln -sf "$PWD/dotfiles/CLAUDE.md" "$HOME/.claude/CLAUDE.md"
step skill --install claude --prefer
test -L "$HOME/.claude/CLAUDE.md" || { echo "the link was replaced by a file"; fail=1; }
grep -q 'use the deskhawk skill' dotfiles/CLAUDE.md || { echo "the linked file was not edited"; fail=1; }
# Codex: its own folder setting, and the file it reads in place of AGENTS.md.
mkdir -p codex-home && printf 'Use tabs.\n' > codex-home/AGENTS.override.md
CODEX_HOME="$PWD/codex-home" "$D" skill --install codex --prefer | tee prefer3.txt
grep -q 'use the deskhawk skill' codex-home/AGENTS.md || { echo "the line did not go into CODEX_HOME"; fail=1; }
grep -q '^note: Codex reads' prefer3.txt || { echo "the override file was not pointed out"; fail=1; }

# ---- typed text in the audit log, and `deskhawk stop` ----
proof_app=galculator; proof_seven=7
proof_yes() { press_yes "$1"; }
# The keys go down and up 50 ms apart. By itself xdotool takes 6, and a host
# that only sees the raw events can ask too late which modifiers are down.
proof_press_key() { xdotool key --delay 100 ctrl+alt+shift+x; }
# Each try types into an empty file of its own. Ctrl+S, pressed from outside
# DeskHawk, comes after all that was typed, so the saved file has all of it.
typing_open() {
  typing_before=0
  typing_file="$(mktemp -d)/proof-typed-$1.txt"; : > "$typing_file"
  mousepad "$typing_file" >/dev/null 2>&1 &
  for _ in $(seq 1 30); do
    typing_window=$(timeout 10 "$D" windows | grep -E "^window 0x[0-9a-f]+ \".*proof-typed-$1" | head -1 | awk '{print $2}')
    [ -z "$typing_window" ] || return 0
    sleep 0.5
  done
  return 1
}
typing_grew() { timeout 20 "$D" see --window "$typing_window" --scope all --max 200 | grep -qF 7qz; }
typing_chars() {
  for _ in $(seq 1 10); do
    win=$(timeout 10 xdotool search --onlyvisible --name "$(basename "$typing_file")" | head -1)
    [ -z "$win" ] || break
    sleep 0.5
  done
  [ -n "$win" ] || return
  timeout 10 xdotool windowactivate --sync "$win" key ctrl+s
  size=-1
  for _ in $(seq 1 30); do
    was_size=$size; size=$(wc -c < "$typing_file")
    if [ "$size" -eq "$was_size" ] && [ "$size" -gt 0 ]; then break; fi
    sleep 1
  done
  tr -d '\r\n' < "$typing_file" | wc -c | tr -d ' '
}
proof_log mousepad
proof_stop_running
proof_stop_key
proof_stop_typing
proof_stop_no_host
proof_key_left_alone
proof_key_let_go
proof_key_given_up
proof_key_passed_on
proof_key_start_stopped
proof_stop_frozen

"$D" serve --shutdown
exit $fail
