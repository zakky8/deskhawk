#!/usr/bin/env bash
# Runs the macOS backend against the system Calculator on the runner's desktop.
# Usage: macos-desktop.sh PATH_TO_DESKHAWK
set -u
D="$1"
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

open -a TextEdit
sleep 6
step windows | tee w2.txt
step limit Calculator | tee limit.txt
grep -q '^limit: calculator' limit.txt || { echo "the limit was not set"; fail=1; }
step windows | tee w3.txt
refused out_of_scope see --window TextEdit
refused out_of_scope look screen
step act invoke "$seven" | tee in.txt
grep -q 'confirmed' in.txt || { echo "a step inside the limit did not run"; fail=1; }
if grep -qi textedit w3.txt refused.txt in.txt; then echo "a reply named the app outside the limit"; fail=1; fi

# The question box. Pressing its buttons from this script needs the runner's
# Accessibility permission; when that fails the box is closed and it is said.
"$D" limit --off > off1.txt 2>&1 & pid=$!
sleep 4
refused question act key y
if press_soon No; then
  wait $pid; code=$?; cat off1.txt; echo "[exit $code]"
  { [ $code -eq 1 ] && grep -q 'the limit is unchanged' off1.txt; } || { echo "No did not keep the limit"; fail=1; }
  "$D" limit --off > off2.txt 2>&1 & pid=$!
  if press_soon Yes; then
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
step see --window Calculator --max 120 | tee see.txt
centre() { # centre REF: the middle of that control's rectangle in see.txt, as X,Y
  grep -E "^\s+$1 " see.txt | head -1 | sed -E 's/.*\[(-?[0-9]+),(-?[0-9]+) ([0-9]+)x([0-9]+)\].*/\1 \2 \3 \4/' | awk '{print int($1+$3/2) "," int($2+$4/2)}'
}
nine=$(ref '9|nine'); seven=$(ref '7|seven')
at=$(centre "$nine"); echo "the 9 button is at $at"
step act click "$at" | tee click.txt
grep -q 'click .* -> confirmed (input' click.txt || { echo "the real click did not land"; fail=1; }

# A key press posted by another program stands in for the person's.
osascript -e 'tell application "System Events" to key code 124'
refused paused act key 1
sleep 5
step act key 1 | tee key2.txt
grep -q 'paused' key2.txt && { echo "still paused five seconds after the input"; fail=1; }

step status | tee st0.txt
grep -q 'stop_key' st0.txt || { echo "the stop key is not active"; fail=1; }
# Ctrl+Option+Shift+X, pressed from outside DeskHawk.
osascript -e 'tell application "System Events" to keystroke "x" using {control down, option down, shift down}'
sleep 2
step status | tee st1.txt
grep -q 'stopped' st1.txt || { echo "the stop key did not stop the engine"; fail=1; }
refused stopped act invoke "$seven"

"$D" resume > r1.txt 2>&1 & pid=$!
if press_soon No; then
  wait $pid; cat r1.txt
  grep -q 'still stopped' r1.txt || { echo "No did not keep the stop"; fail=1; }
  "$D" resume > r2.txt 2>&1 & pid=$!
  if press_soon Yes; then
    wait $pid; cat r2.txt
    grep -q '^resumed' r2.txt || { echo "Yes did not lift the stop"; fail=1; }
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

"$D" serve --shutdown
exit $fail
