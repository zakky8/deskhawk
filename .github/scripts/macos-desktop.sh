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
"$D" serve --shutdown
exit $fail
