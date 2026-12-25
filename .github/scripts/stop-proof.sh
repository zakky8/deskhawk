# Checks of `deskhawk stop` and of what the audit log keeps, for
# linux-desktop.sh, linux-wayland.sh and macos-desktop.sh, which source it.
#
# The script that sources it has D, fail and ref, and sets:
#   proof_app      the window of the calculator
#   proof_seven    what `ref` takes for its 7 button
#   proof_no_box   why nobody can answer the box of `resume`; empty when
#                  proof_yes PID presses Yes twice for that resume
#
# Each case prints `stop-proof: <case>: ok`, or a line for all that differed.

# docs/commands.md gives a stop "about 10 seconds at most". The rest is for
# the start of the program on a busy machine and for whole seconds.
proof_limit=12
proof_no_box=""
frozen=""

# macOS has no `timeout`; an alarm outlives the exec there.
bounded() { # bounded SECONDS COMMAND...: end the command after that time
  if command -v timeout >/dev/null 2>&1; then timeout "$@"
  else perl -e 'alarm shift; exec @ARGV or exit 127' "$@"; fi
}

# However the script ends, no host stays frozen, and a host that was frozen
# is ended.
proof_end() {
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
  echo; echo "\$ deskhawk resume"
  bounded 90 "$D" resume > proof-resume.txt 2>&1 & asked=$!
  proof_yes "$asked" || differs "the Yes of the resume box could not be pressed"
  wait "$asked"; code=$?
  out=$(cat proof-resume.txt); echo "$out"; echo "[exit $code]"
  want_code 0
  want 'resumed: '
  [ ! -e "$proof_state/stopped" ] || differs "the stop is on record after the resume"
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

proof_logged() { # proof_logged TEXT STEP: the log has the step and not the text
  if grep -rqF -- "$1" "$proof_audit"; then differs "the text of a step is in the audit log"; fi
  grep -rqF -- "\"step\":\"$2\"" "$proof_audit" || differs "the audit log has no line for: $2"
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
  proof_logged "$typed" "type <${#typed} chars>"
  proof_logged "$given" "set $control <${#given} chars>"
  proof_done
}
