#!/usr/bin/env bash
# Runs the macOS backend against the system Calculator on the runner's desktop.
# Usage: macos-desktop.sh PATH_TO_DESKHAWK
set -u
D="$1"
. "$(dirname "$0")/stop-proof.sh"
fail=0
step() { echo; echo "\$ deskhawk $*"; "$D" "$@"; code=$?; echo "[exit $code]"; return $code; }

step status || fail=1
open -a Calculator
sleep 5
step windows || fail=1
step see --window Calculator --max 120 | tee see.txt
grep -q 'button' see.txt || { echo "see listed no button"; fail=1; }

ref() { grep -iE "^\s+e[0-9]+ button \"($1)\"" see.txt | head -1 | awk '{print $1}'; }
seven=$(ref '7|seven'); times=$(ref 'multiply|×|\*'); six=$(ref '6|six'); equals=$(ref 'equals|=')
echo "refs: 7=$seven times=$times 6=$six equals=$equals"
if [ -n "$seven" ] && [ -n "$six" ] && [ -n "$times" ] && [ -n "$equals" ]; then
  step act invoke "$seven" then invoke "$times" then invoke "$six" then invoke "$equals" | tee act.txt
  step see --window Calculator --scope all --max 200 | tee after.txt
  grep -q '42' after.txt act.txt || { echo "the result 42 was not found"; fail=1; }
else
  echo "could not find the four buttons"; fail=1
fi
step act key 1 | tee key.txt
step look window Calculator | tee look.txt

# ---- the app limit, with a second app outside it ----
refused() { # refused WORD args...: the command must fail and its output hold WORD
  word="$1"; shift
  echo; echo "\$ deskhawk $*   (must be refused: $word)"
  out=$("$D" "$@" 2>&1); code=$?; echo "$out"; echo "[exit $code]"
  echo "$out" >> refused.txt
  if [ $code -eq 0 ] || ! echo "$out" | grep -q "$word"; then echo "NOT refused as expected"; fail=1; fi
}
press() { # press BUTTON: click it in the question box; prints clicked or none
  osascript -e 'tell application "System Events"' \
    -e 'repeat with p in (every process whose name is "osascript")' \
    -e 'try' -e "click button \"$1\" of window 1 of p" -e 'return "clicked"' -e 'end try' \
    -e 'end repeat' -e 'end tell' -e 'return "none"' 2>/dev/null
}
press_soon() { for _ in $(seq 1 20); do [ "$(press "$1")" = "clicked" ] && return 0; sleep 1; done; return 1; }
box_with() { # box_with TEXT: is a question box open that shows this text? Prints yes or no
  osascript -e 'tell application "System Events"' \
    -e 'repeat with p in (every process whose name is "osascript")' \
    -e 'try' -e 'repeat with t in (every static text of window 1 of p)' \
    -e "if (value of t as text) contains \"$1\" then return \"yes\"" -e 'end repeat' -e 'end try' \
    -e 'end repeat' -e 'end tell' -e 'return "no"' 2>/dev/null
}
# A Yes is asked for twice, and each counts only when its box was open for a
# second: wait for the box, then two seconds, then press.
press_yes() {
  for text in 'Choose Yes only' 'once more'; do
    for _ in $(seq 1 20); do [ "$(box_with "$text")" = "yes" ] && break; sleep 1; done
    sleep 2
    press_soon Yes || return 1
  done
}

open -a TextEdit
sleep 6
step windows | tee w2.txt
# Put the second app's white window over the calculator. With no limit a
# picture of the calculator's place shows it; under the limit the picture is
# of the calculator alone and must not.
top_colour() { grep -m1 '^colors: ' "$1" | sed -E 's/^colors: (#[0-9A-Fa-f]{6}) ([^,%]*) [0-9]+%.*/\1 \2/'; }
calc=$(grep -iE '^window .*"Calculator"' w2.txt | head -1 | grep -oE '\[-?[0-9]+,-?[0-9]+ [0-9]+x[0-9]+\]' | head -1)
read -r cx cy cw ch <<<"$(echo "$calc" | sed -E 's/\[(-?[0-9]+),(-?[0-9]+) ([0-9]+)x([0-9]+)\]/\1 \2 \3 \4/')"
osascript -e 'tell application "TextEdit" to activate' \
  -e 'tell application "System Events" to tell process "TextEdit"' \
  -e "set position of window 1 to {$((cx - 20)), $((cy - 20))}" \
  -e "set size of window 1 to {$((cw + 40)), $((ch + 40))}" -e 'end tell'
sleep 2
step windows
step look window Calculator | tee look-open.txt
open_top=$(top_colour look-open.txt); echo "with no limit the main colour is: $open_top"
echo "$open_top" | grep -qi white || { echo "test setup: the second app does not cover the calculator"; fail=1; }

step limit Calculator | tee limit.txt
grep -q '^limit: "calculator"' limit.txt || { echo "the limit was not set"; fail=1; }
step look window Calculator | tee look-alone.txt
alone_top=$(top_colour look-alone.txt); echo "under the limit the main colour is: $alone_top"
grep -q '^look ' look-alone.txt || { echo "look of the allowed window failed under the limit"; fail=1; }
if [ -z "$alone_top" ] || echo "$alone_top" | grep -qi white; then echo "the picture taken under the limit is not of the calculator alone"; fail=1; fi
step look "$seven" | tee look-ref.txt
grep -q '^look ' look-ref.txt || { echo "look of a control of the allowed window failed under the limit"; fail=1; }
step windows | tee w3.txt
refused out_of_scope see --window TextEdit
refused out_of_scope look screen
step act invoke "$seven" | tee in.txt
grep -q 'confirmed' in.txt || { echo "a step inside the limit did not run"; fail=1; }

# Chords that macOS answers itself, with the allowed app in front: each is
# refused for that reason, and the same app stays in front. Which
# chords these are is decided from Apple's documentation: what they do without
# a limit is not tried here. Spotlight and Mission Control are no app of their
# own in this list, so for cmd+space and ctrl+up only the refusal is tested.
shown() {
  osascript -e 'tell application "System Events"' \
    -e 'set open_apps to name of (every process whose visible is true)' \
    -e 'set in_front to name of (first process whose frontmost is true)' \
    -e 'end tell' -e "set AppleScript's text item delimiters to \", \"" \
    -e 'return (open_apps as text) & "; in front: " & in_front' 2>&1
}
step act focus Calculator
sleep 1
for chord in cmd+space cmd+tab ctrl+up; do
  before=$(shown)
  refused 'out_of_scope.*the system answers this chord' act key "$chord"
  sleep 2
  after=$(shown)
  case "$before$after" in
    *"; in front: "*"; in front: "*)
      if [ "${before##*; in front: }" != "${after##*; in front: }" ]; then
        echo "after $chord another app is in front: $before / $after"; fail=1
        step act focus Calculator
      fi ;;
    *) echo "::warning::the apps could not be listed on this runner: $after" ;;
  esac
done
if grep -qi textedit w3.txt refused.txt in.txt; then echo "a reply named the app outside the limit"; fail=1; fi

# The question box. Pressing its buttons from this script needs the runner's
# Accessibility permission; when that fails the box is closed and it is said.
"$D" limit --off > off1.txt 2>&1 & pid=$!
sleep 4
refused question act key y
if press_soon No; then
  wait $pid; code=$?; cat off1.txt; echo "[exit $code]"
  { [ $code -eq 1 ] && grep -q 'the limit is unchanged' off1.txt; } || { echo "No did not keep the limit"; fail=1; }
  # After a No the question is not put again for 30 seconds.
  refused 'not asked again yet' limit --off
  sleep 31
  "$D" limit --off > off2.txt 2>&1 & pid=$!
  if press_yes; then
    wait $pid; code=$?; cat off2.txt; echo "[exit $code]"
    { [ $code -eq 0 ] && grep -q '^no limit' off2.txt; } || { echo "Yes did not remove the limit"; fail=1; }
  else
    echo "::warning::the Yes button could not be pressed on this runner"; pkill -f 'display dialog'; wait $pid
  fi
else
  echo "::warning::the question box could not be answered on this runner"; pkill -f 'display dialog'; wait $pid
  cat off1.txt
fi
step limit

# ---- a real click that lands, the pause on the person's input, the stop key ----
# The second app lies over the calculator: bring the calculator to the front.
step act focus Calculator
step see --window Calculator --max 120 | tee see.txt
centre() { # centre REF: the middle of that control's rectangle in see.txt, as X,Y
  grep -E "^\s+$1 " see.txt | head -1 | sed -E 's/.*\[(-?[0-9]+),(-?[0-9]+) ([0-9]+)x([0-9]+)\].*/\1 \2 \3 \4/' | awk '{print int($1+$3/2) "," int($2+$4/2)}'
}
nine=$(ref '9|nine'); seven=$(ref '7|seven')
at=$(centre "$nine"); echo "the 9 button is at $at"
step act click "$at" | tee click.txt
grep -q 'click .* -> confirmed (input' click.txt || { echo "the real click did not land"; fail=1; }

# Key presses posted by another program stand in for the person's. A step
# waits up to three seconds for the person to stop, so they go on for longer.
( for _ in $(seq 1 40); do osascript -e 'tell application "System Events" to key code 124' > /dev/null 2>&1; sleep 0.2; done ) &
typing=$!
sleep 1
refused paused act key 1
kill $typing 2>/dev/null; wait $typing 2>/dev/null
sleep 5
step act key 1 | tee key2.txt
grep -q 'key 1 -> confirmed' key2.txt || { echo "a key press did not run five seconds after the input ended"; fail=1; }

step status | tee st0.txt
grep -q 'stop_key' st0.txt || { echo "the stop key is not active"; fail=1; }
# Ctrl+Option+Shift+X, pressed from outside DeskHawk.
proof_press_key() {
  osascript -e 'tell application "System Events" to keystroke "x" using {control down, option down, shift down}'
}
proof_press_key
sleep 2
step status | tee st1.txt
grep -q '^stopped:' st1.txt || { echo "the stop key did not stop the engine"; fail=1; }
refused stopped act invoke "$seven"

"$D" resume > r1.txt 2>&1 & pid=$!
if press_soon No; then
  wait $pid; cat r1.txt
  grep -q 'still stopped' r1.txt || { echo "No did not keep the stop"; fail=1; }
  sleep 31
  "$D" resume > r2.txt 2>&1 & pid=$!
  if press_yes; then
    wait $pid; cat r2.txt
    grep -q '^resumed' r2.txt || { echo "Yes did not lift the stop"; fail=1; }
    step status | tee st2.txt
    grep -qE '^capabilities: (.* )?stop_key( |$)' st2.txt || { echo "the host that resume started has no stop key"; fail=1; }
    sleep 5
    step see --window Calculator --max 120 | tee see.txt
    seven=$(ref '7|seven')
    step act invoke "$seven" | tee after-resume.txt
    grep -q 'confirmed' after-resume.txt || { echo "a step did not run after the resume"; fail=1; }
  else
    echo "the Yes button of the resume box could not be pressed"; fail=1; pkill -f 'display dialog'; wait $pid
  fi
else
  echo "the resume box could not be answered"; fail=1; pkill -f 'display dialog'; wait $pid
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
proof_app=Calculator; proof_seven='7|seven'
proof_yes() { press_yes || { pkill -f 'display dialog'; return 1; }; }
# TextEdit's own window. Its text is read through System Events and not
# through DeskHawk.
typing_now() {
  osascript -e 'tell application "System Events" to tell process "TextEdit"' \
    -e 'set held to value of text area 1 of scroll area 1 of window 1' -e 'end tell' \
    -e 'return held' 2>/dev/null > typing-now.txt || return 1
  tr -d '\r\n' < typing-now.txt | wc -c | tr -d ' '
}
typing_open() {
  typing_window=$("$D" windows | grep -iE '^window 0x[0-9a-f]+ .*" textedit \[' | head -1 | awk '{print $2}')
  typing_before=$(typing_now)
  [ -n "$typing_window" ] && [ -n "$typing_before" ]
}
typing_grew() { now=$(typing_now); [ "${now:-0}" -gt "$typing_before" ]; }
typing_chars() {
  now=-1
  for _ in $(seq 1 30); do
    was_now=$now; now=$(typing_now)
    if [ -n "$now" ] && [ "$now" = "$was_now" ]; then break; fi
    sleep 1
  done
  echo "$now"
}
proof_log textedit
proof_stop_running
proof_stop_key
proof_stop_typing
proof_stop_no_host
proof_stop_frozen

"$D" serve --shutdown
exit $fail
