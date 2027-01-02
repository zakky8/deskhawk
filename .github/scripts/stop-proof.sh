# Checks of `deskhawk stop` and of what the audit log keeps, for
# linux-desktop.sh, linux-wayland.sh and macos-desktop.sh, which source it.
#
# The script that sources it has D, fail and ref, and sets:
#   proof_app      the window of the calculator
#   proof_seven    what `ref` takes for its 7 button
#   proof_no_box   why nobody can answer the box of `resume`; empty when
#                  proof_yes PID presses Yes twice for that resume
# After each resume the fresh host must hold the stop key.
# For proof_stop_key and the cases with a second host it also has:
#   proof_press_key  press Ctrl+Alt+Shift+X from outside DeskHawk
# For proof_stop_typing it also has, for the window that is typed into:
#   typing_open N  open it for the Nth try; sets typing_window, and
#                  typing_before to what typing_chars would print
#   typing_grew    whether it holds more text than it did then
#   typing_chars   how many characters without line ends it holds, once it
#                  takes no more
#
# Each case prints `stop-proof: <case>: ok`, or a line for all that differed.

# docs/commands.md gives a stop "about 10 seconds at most". The rest is for
# the start of the program on a busy machine and for whole seconds.
proof_limit=12
proof_no_box=""
frozen=""
typist=""
proof_fresh=""

# macOS has no `timeout`; an alarm outlives the exec there.
bounded() { # bounded SECONDS COMMAND...: end the command after that time
  if command -v timeout >/dev/null 2>&1; then timeout "$@"
  else perl -e 'alarm shift; exec @ARGV or exit 127' "$@"; fi
}

# However the script ends, no typing goes on, no host stays frozen, and a
# host that was frozen is ended.
proof_end() {
  [ -n "$typist" ] && kill "$typist" 2>/dev/null
  [ -n "$frozen" ] && kill -0 "$frozen" 2>/dev/null || return 0
  kill -CONT "$frozen" 2>/dev/null
  bounded 20 "$D" serve --shutdown >/dev/null 2>&1
  kill -KILL "$frozen" 2>/dev/null
}
trap proof_end EXIT
trap 'exit 1' INT TERM HUP

proof() { # proof ARGS...: run deskhawk, for 30 seconds at most
  echo; echo "\$ deskhawk $*"
  began=$SECONDS
  out=$(bounded 30 "$D" "$@" 2>&1); code=$?
  took=$((SECONDS - began))
  echo "$out"; echo "[exit $code, $took s]"
}
proof_case() { proof_name="$1"; proof_bad=0; }
differs() { echo "stop-proof: $proof_name: $1"; proof_bad=1; fail=1; }
proof_done() { [ "$proof_bad" -ne 0 ] || echo "stop-proof: $proof_name: ok"; }
want_code() { [ "$code" -eq "$1" ] || differs "exit code $code and not $1"; }
want() { case "$out" in *"$1"*) ;; *) differs "the reply does not say: $1" ;; esac; }
want_not() { case "$out" in *"$1"*) differs "the reply says: $1" ;; esac; }
want_in_time() { [ "$took" -le "$proof_limit" ] || differs "the stop took $took s"; }

proof_status() { # the state, and from it the host and its folders
  proof status
  want_code 0
  proof_host=$(echo "$out" | sed -n 's/^engine host: process \([0-9][0-9]*\)$/\1/p')
  proof_state=$(echo "$out" | sed -n 's/^state folder: //p')
  proof_audit=$(echo "$out" | sed -n 's/^audit log: //p')
  [ -n "$proof_host" ] || differs "status names no engine host"
}
proof_stopped() { # proof_stopped REASON: status says so and a step is refused
  proof_status
  want "stopped ($1)"
  proof act focus "$proof_app"
  want_code 1
  want "stopped: $1"
}
has_stop_key() { # the status in $out lists it
  echo "$out" | grep -qE '^capabilities: (.* )?stop_key( |$)'
}
proof_works() { # a step runs
  proof see --window "$proof_app" --max 120
  echo "$out" > see.txt
  proof act invoke "$(ref "$proof_seven")"
  want_code 0
  want 'confirmed'
}
proof_on_record() { # proof_on_record REASON
  grep -qF -- "$1" "$proof_state/stopped" || differs "the stop is not on record in $proof_state"
}
proof_resume() { # the person lifts the stop, and a step runs again
  if [ -n "$proof_no_box" ]; then
    echo "stop-proof: resume after $proof_name: SKIPPED ($proof_no_box)"
    # The next case starts in a state folder of its own. This stop stays.
    proof serve --shutdown
    XDG_STATE_HOME=$(mktemp -d); export XDG_STATE_HOME
    return
  fi
  for _ in 1 2; do
    echo; echo "\$ deskhawk resume"
    bounded 90 "$D" resume > proof-resume.txt 2>&1 & asked=$!
    sleep 1
    # At most four boxes come up in a minute. For one more the reply comes at
    # once and says how long to wait.
    pause=$(sed -n 's/.*questions within a minute.* wait \([0-9][0-9]*\) seconds.*/\1/p' proof-resume.txt)
    [ -n "$pause" ] || break
    cat proof-resume.txt; wait "$asked"; sleep $((pause + 1))
  done
  proof_yes "$asked" || differs "the Yes of the resume box could not be pressed"
  wait "$asked"; code=$?
  out=$(cat proof-resume.txt); echo "$out"; echo "[exit $code]"
  want_code 0
  want 'resumed: '
  [ ! -e "$proof_state/stopped" ] || differs "the stop is on record after the resume"
  proof_status
  proof_fresh=$proof_host
  has_stop_key || differs "the host that resume started has no stop key"
  sleep 3
  proof_works
}

proof_stop_running() {
  proof_case 'stop with a running host'
  proof_status
  want_not 'stopped'
  was=$proof_host
  proof stop stop-proof-running
  want_code 0
  want 'stopped (stop-proof-running)'
  want_not 'not on record'
  want_in_time
  proof_on_record stop-proof-running
  proof_stopped stop-proof-running
  [ "$proof_host" = "$was" ] || differs "another host answered after the stop"
  proof_resume
  proof_done
}

proof_until() { # proof_until SECONDS COMMAND...: ask for the status until that holds
  until_s=$((SECONDS + $1)); shift
  while proof status; ! "$@"; do
    [ $SECONDS -lt $until_s ] || return 1
    sleep 1
  done
}
key_stopped() { echo "$out" | grep -qF 'stopped (stop key)'; }

# That status lists the key is not all: a press must stop the host too.
proof_stop_key() {
  proof_case 'stop key after a resume'
  proof_status
  want_not 'stopped'
  was=$proof_host
  [ "$was" = "$proof_fresh" ] || differs "this is not the host that resume started"
  proof_press_key
  proof_until 5 key_stopped || differs "a press of the stop key did not stop the engine"
  proof_stopped 'stop key'
  [ "$proof_host" = "$was" ] || differs "another host answered after the stop"
  proof_resume
  proof_done
}

# A second host, on a socket and with a state folder of its own, starts while
# the first one holds the key, and says so. When the first one ends, the second
# must take the key by itself, and a press must stop it. Not for macOS, where
# both would have the key.
proof_key_let_go() {
  proof_case 'stop key let go by another host'
  proof_status
  want_not 'stopped'
  has_stop_key || differs "test setup: the first host has no stop key"
  first=$proof_host
  second_state=$(mktemp -d)
  second_host
  proof_status
  want 'stop key: not active (another program or another DeskHawk engine host holds Ctrl+Alt+Shift+X)'
  second=$proof_host
  [ "$second" != "$first" ] || differs "test setup: there is no second host"
  first_host
  proof serve --shutdown
  want_code 0
  second_host
  proof_until 10 has_stop_key || differs "the key was let go, and the host has no stop key"
  proof_press_key
  proof_until 5 key_stopped || differs "a press of the stop key did not stop the engine"
  proof_stopped 'stop key'
  [ "$proof_host" = "$second" ] || differs "another host answered than the one that had no key"
  proof serve --shutdown
  want_code 0
  first_host
  # This stop holds for every engine host.
  proof_stopped 'stop key'
  proof_resume
  proof_done
}
# A second host that is stopped has no use for the key. When the first one ends,
# the second must leave the key alone, so that the next host that runs has it.
proof_key_left_alone() {
  proof_case 'stop key and a stopped host'
  proof_status
  want_not 'stopped'
  has_stop_key || differs "test setup: the first host has no stop key"
  second_state=$(mktemp -d)
  second_host
  proof_status
  want 'stop key: not active (another program or another DeskHawk engine host holds Ctrl+Alt+Shift+X)'
  second=$proof_host
  proof stop stop-proof-second
  want_code 0
  first_host
  proof serve --shutdown
  want_code 0
  # Two of its tries would come in this time.
  sleep 3
  second_host
  proof_status
  want 'stopped (stop-proof-second)'
  want 'stop key: not active in this engine host, which is stopped'
  [ "$proof_host" = "$second" ] || differs "another host answered than the second one"
  first_host
  proof_status
  want_not 'stopped'
  has_stop_key || differs "a host that runs has no stop key while a stopped one is there"
  second_host
  proof serve --shutdown
  want_code 0
  first_host
  proof_done
}
# The host that has the key is stopped by a command, which the other one does
# not hear of. It must give the key up: the host that runs takes it by itself,
# and one press must stop that one. Not for macOS, where both have the key.
proof_key_given_up() {
  proof_case 'stop key of a stopped host'
  # So that the key is free for the second host.
  proof serve --shutdown
  want_code 0
  second_state=$(mktemp -d)
  second_host
  proof_status
  want_not 'stopped'
  has_stop_key || differs "test setup: the second host has no stop key"
  second=$proof_host
  first_host
  proof_status
  want_not 'stopped'
  want 'stop key: not active (another program or another DeskHawk engine host holds Ctrl+Alt+Shift+X)'
  first=$proof_host
  [ "$first" != "$second" ] || differs "test setup: there is no second host"
  second_host
  proof stop stop-proof-holder
  want_code 0
  want 'stopped (stop-proof-holder)'
  want 'stop key: not active in this engine host, which is stopped'
  first_host
  proof_until 10 has_stop_key || differs "the host that runs has no stop key while a stopped one is there"
  want_not 'stopped'
  proof_press_key
  proof_until 5 key_stopped || differs "a press of the stop key did not stop the host that runs"
  second_host
  proof_status
  want 'stopped (stop-proof-holder)'
  [ "$proof_host" = "$second" ] || differs "the stopped host is not there any more"
  first_host
  proof_stopped 'stop key'
  [ "$proof_host" = "$first" ] || differs "another host answered than the one that had no key"
  proof_resume
  proof_done
}
# The host that the case before has stopped is now the only one. X11 shows it a
# press all the same, and it must put the person's stop on record for every
# host.
proof_key_passed_on() {
  proof_case 'press of the stop key with a stopped host only'
  second_host
  proof_status
  want 'stopped (stop-proof-holder)'
  second=$proof_host
  first_host
  proof_status
  want_not 'stopped'
  [ "$proof_host" != "$second" ] || differs "test setup: there is no second host"
  proof serve --shutdown
  want_code 0
  [ ! -e "$proof_state/stopped" ] || differs "test setup: a stop is on record in $proof_state"
  proof_press_key
  until_s=$((SECONDS + 5))
  until [ -e "$proof_state/stopped" ] || [ $SECONDS -ge $until_s ]; do sleep 0.2; done
  proof_on_record 'stop key'
  second_host
  proof_status
  want 'stopped (stop-proof-holder)'
  [ "$proof_host" = "$second" ] || differs "another host answered than the stopped one"
  proof serve --shutdown
  want_code 0
  first_host
  # This status starts a host, which has only the record to go by.
  proof_stopped 'stop key'
  proof_resume
  proof_done
}
# A host that starts with a stop on record has no use for the key either,
# whether it starts beside a host that has it or while it is free.
proof_key_start_stopped() {
  proof_case 'stop key and a host that starts stopped'
  proof_status
  want_not 'stopped'
  has_stop_key || differs "test setup: the first host has no stop key"
  first=$proof_host
  second_state=$(mktemp -d)
  second_host
  proof stop stop-proof-on-record
  want_code 0
  want 'no engine host was found; the stop is on record'
  starts_stopped
  first_host
  proof_status
  [ "$proof_host" = "$first" ] || differs "another host answered than the first one"
  has_stop_key || differs "the host that runs has no stop key any more"
  proof serve --shutdown
  want_code 0
  second_host
  proof serve --shutdown
  want_code 0
  starts_stopped
  first_host
  proof_until 10 has_stop_key || differs "a host that started stopped keeps the key from one that runs"
  # proof_until does not note which host answers.
  proof_status
  want_not 'stopped'
  first=$proof_host
  [ "$first" != "$second" ] || differs "test setup: there is no host that runs"
  proof_press_key
  proof_until 5 key_stopped || differs "a press of the stop key did not stop the host that runs"
  second_host
  proof_status
  [ "$proof_host" = "$second" ] || differs "the host that started stopped is not there any more"
  proof serve --shutdown
  want_code 0
  first_host
  proof_stopped 'stop key'
  [ "$proof_host" = "$first" ] || differs "another host answered after the stop"
  proof_resume
  proof_done
}
starts_stopped() { # this status starts a host, which says how it is
  proof_status
  second=$proof_host
  want 'stopped (stop-proof-on-record)'
  want 'stop key: not active in this engine host, which is stopped'
}
second_host() {
  export DESKHAWK_PIPE=stop-proof-second DESKHAWK_STATE_DIR="$second_state"
}
first_host() { unset DESKHAWK_PIPE DESKHAWK_STATE_DIR; }

proof_stop_no_host() {
  proof_case 'stop with no host'
  proof_status
  want_not 'stopped'
  was=$proof_host
  proof serve --shutdown
  want_code 0
  want "(process $was) has exited"
  proof stop stop-proof-no-host
  want_code 0
  want 'no engine host was found; the stop is on record'
  want_in_time
  proof_on_record stop-proof-no-host
  # This status starts a host, which has only the record to go by.
  proof_stopped stop-proof-no-host
  [ "$proof_host" != "$was" ] || differs "no fresh host was started"
  proof_resume
  proof_done
}

# One `act` with 31 `type` steps of 10,000 characters. By the pauses between
# its keys alone that takes over half a minute, so it is still at work when the
# stop comes, however slow the machine is. The stop is sent once the field has
# taken some of the text. It can fall between two steps: then no step was cut,
# and the case is tried again.
proof_stop_typing() {
  proof_case 'stop while a step types'
  awk 'BEGIN {
    for (i = 0; i < 200; i++) text = text sprintf("7qz%04d0123456789abcdefghijkmnopqrstuvwxyz0123456\\n", i)
    printf "[{\"focus\":\"WINDOW\"}"
    for (i = 0; i < 31; i++) printf ",{\"type\":\"%s\"}", text
    print "]" }' > proof-steps.txt
  for try in 1 2 3; do
    proof_status
    want_not 'stopped'
    was=$proof_host
    typing_open "$try" || { differs "test setup: the window to type into was not found"; return; }
    sed "s/WINDOW/$typing_window/" proof-steps.txt > proof-steps.json
    echo; echo "\$ deskhawk act --json proof-steps.json   (31 times 10000 characters)"
    "$D" act --changes none --json proof-steps.json > proof-typing.txt 2>&1 & typist=$!
    seen=""; until_s=$((SECONDS + 30))
    while [ -z "$seen" ] && [ $SECONDS -lt $until_s ] && kill -0 "$typist" 2>/dev/null; do
      if typing_grew; then seen=yes; else sleep 0.1; fi
    done
    [ -n "$seen" ] || differs "test setup: no typed text came into the field"
    kill -0 "$typist" 2>/dev/null || differs "the typing ended before the stop"
    proof stop stop-proof-typing
    want_code 0
    want 'stopped (stop-proof-typing)'
    want_not 'not on record'
    want_in_time
    proof_on_record stop-proof-typing
    until_s=$((SECONDS + 3))
    while kill -0 "$typist" 2>/dev/null && [ $SECONDS -lt $until_s ]; do sleep 0.2; done
    if kill "$typist" 2>/dev/null; then differs "the typing step went on for 3 s after the stop"; fi
    wait "$typist"; code=$?; typist=""
    out=$(cat proof-typing.txt); echo "$out" | cut -c1-300; echo "[exit $code]"
    want_code 1
    want 'stop-proof-typing'
    cut=$(echo "$out" | grep -E '^ *[0-9]+\. type .*stop-proof-typing; [0-9]+ of 10000 characters had been typed' |
      sed -E 's/.*; ([0-9]+) of 10000 characters had been typed.*/\1/' | head -1)
    whole=$(echo "$out" | grep -E '^ *[0-9]+\. type .*\(input, ' | grep -vc 'characters had been typed')
    told=$((whole * 10000 + ${cut:-0}))
    told=$((told - told / 50))   # every 50th is a line end
    proof_stopped stop-proof-typing
    [ "$proof_host" = "$was" ] || differs "another host answered after the stop"
    proof act type 7qzafter
    want_code 1
    want 'stopped: stop-proof-typing'
    after=$(typing_chars)
    grown=$((${after:-0} - typing_before))
    echo "without line ends, the reply says that $told characters went out, and the field has $grown more"
    if [ "$grown" -le 0 ] || [ "$grown" -ge 303800 ]; then differs "the field took $grown of 303800 characters"; fi
    [ "$grown" -le "$told" ] || differs "more was typed than the reply says"
    [ "$grown" -ge "$told" ] || echo "note: the app did not take all that was sent"
    proof_no_text
    proof_resume
    if [ -n "$cut" ] || [ "$proof_bad" -ne 0 ]; then break; fi
    echo "try $try: the stop fell between two type steps"
  done
  [ -n "$cut" ] || differs "no try cut a step short, so none says how far it got"
  proof_done
}

# The last case: it leaves the stop on record.
proof_stop_frozen() {
  proof_case 'stop against a frozen host'
  proof_status
  want_not 'stopped'
  [ -n "$proof_host" ] || return
  frozen=$proof_host
  kill -STOP "$frozen"
  sleep 1
  case "$(ps -o stat= -p "$frozen")" in T*) ;; *) differs "the host is not frozen" ;; esac
  proof stop stop-proof-frozen
  # Read while the host still cannot have written it.
  proof_on_record stop-proof-frozen
  kill -CONT "$frozen"
  want_code 3
  want 'the stop is on record in '
  want 'did not answer within 5 s'
  want 'If an agent still acts, '
  want_in_time
  proof_on_record stop-proof-frozen
  # The stop did not reach it over its socket. It looks for a record in the
  # default state folder four times a second.
  sleep 2
  proof_stopped stop-proof-frozen
  [ "$proof_host" = "$frozen" ] || differs "another host answered than the one that was frozen"
  proof serve --shutdown
  want_code 0
  proof_done
}

# Every text that is typed or set here begins with 7qz, which is nowhere else.
# So this finds a text that the log has cut too.
proof_no_text() {
  if grep -rqF 7qz "$proof_audit"; then differs "the text of a step, or its beginning, is in the audit log"; fi
}
proof_logged() { # proof_logged STEP: the log has a line for this step
  grep -rqF -- "\"step\":\"$1\"" "$proof_audit" || differs "the audit log has no line for: $1"
}
# proof_log APP: type into that app's window and set its text, read both back.
# proof_log: without an app both steps are refused, and are lines all the same.
proof_log() {
  proof_case 'typed text and the audit log'
  proof_status
  typed="7qz$(date +%s)typed"; given="7qz$(date +%s)setting"
  if [ $# -eq 0 ]; then
    proof act type "$typed"
    want_code 1
    want 'unsupported'
    control=$(ref "$proof_seven")
    proof act set "$control" "$given"
    want_code 1
  else
    proof windows
    window=$(echo "$out" | grep -iE "^window 0x[0-9a-f]+ .*\" $1 \[" | head -1 | awk '{print $2}')
    [ -n "$window" ] || { differs "test setup: no window of $1"; return; }
    proof act focus "$window" then type "$typed"
    want_code 0
    proof see --window "$window" --scope all --max 200
    want "$typed"
    control=$(echo "$out" | grep -E '^ +e[0-9]+ (edit|document|text) .*\].* set( |$)' | head -1 | awk '{print $1}')
    [ -n "$control" ] || { differs "test setup: no field of $1 can be set"; return; }
    proof act set "$control" "$given"
    want_code 0
    proof see --window "$window" --scope all --max 200
    want "$given"
  fi
  proof_no_text
  proof_logged "type <${#typed} chars>"
  proof_logged "set $control <${#given} chars>"
  proof_done
}
