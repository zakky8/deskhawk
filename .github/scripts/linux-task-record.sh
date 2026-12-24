#!/usr/bin/env bash
# Records ten everyday tasks with real GTK apps, each run several times from a
# clean start, first on a virtual X11 desktop and then in a headless Wayland
# session. A task is a fixed list of deskhawk commands, as an agent would type
# them, with no model. Whether a run passed is decided by something outside
# DeskHawk: a file on disk, the text a dialog printed, the clipboard, a setting
# or a window size as the system tells it.
#
# Usage: linux-task-record.sh PATH_TO_DESKHAWK OUT_FOLDER [RUNS]
#
# It writes OUT_FOLDER/task-record-linux.json and OUT_FOLDER/task-record-linux.md
# and prints every command with its reply. A run that fails does not stop the
# script: it is recorded with the step that failed and the line of the reply
# that says why, and every note a reply gave is kept with its step. The record
# names the commit that the checkout around this script is on. An app that is
# not installed is recorded as "app not on this machine". The exit code is 0 unless the harness itself is broken: a tool it
# needs is missing, a desktop does not start, or the record cannot be written.
#
# TASK_RECORD_SCREENS (default "x11 wayland") and TASK_RECORD_TASKS (default:
# all ten) narrow a run on one's own machine.
set -u

[ $# -ge 2 ] || { echo "usage: linux-task-record.sh PATH_TO_DESKHAWK OUT_FOLDER [RUNS]" >&2; exit 2; }
D="$1"; OUT="$2"; RUNS="${3:-3}"
broken() { echo "harness broken: $*" >&2; exit 2; }

[ -x "$D" ] || broken "$D is not a program that can be run"
case "$D" in /*) ;; *) D="$PWD/$D" ;; esac
case "$RUNS" in ''|*[!0-9]*|0) broken "RUNS must be a number above 0, not '$RUNS'" ;; esac
[ "$(id -u)" -ne 0 ] || broken "the engine host of DeskHawk does not run as root: run this script as a normal user"
mkdir -p "$OUT" || broken "the folder $OUT cannot be made"
OUT="$(cd "$OUT" && pwd)" || broken "the folder $OUT cannot be entered"

SCREENS="${TASK_RECORD_SCREENS:-x11 wayland}"
TASKS="${TASK_RECORD_TASKS:-note-save replace-word menu-uppercase make-folder rename-folder calculator pick-from-list fill-form settings-checkbox window-picture}"
LAUNCHER=/usr/libexec/at-spi-bus-launcher

need="python3 dbus-launch busctl od"
for s in $SCREENS; do
  case "$s" in
    x11) need="$need Xvfb openbox xdotool xclip" ;;
    wayland) need="$need weston" ;;
    *) broken "TASK_RECORD_SCREENS names '$s'; it takes x11 and wayland" ;;
  esac
done
for tool in $need; do command -v "$tool" >/dev/null 2>&1 || broken "$tool is not installed"; done
[ -x "$LAUNCHER" ] || broken "$LAUNCHER is not installed (package at-spi2-core)"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/dhrec.XXXXXX")" || broken "no temporary folder"
RES="$WORK/results"; mkdir -p "$RES"
harness_failed=0

# The commit of the checkout this script is in, and whether tracked files in it
# differ from that. Empty where git does not tell: the record says so then.
SOURCE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
commit=$(git -C "$SOURCE" rev-parse --verify HEAD 2>/dev/null) || commit=""
changed=""
if [ -n "$commit" ]; then
  if left=$(git -C "$SOURCE" status --porcelain --untracked-files=no 2>/dev/null); then
    if [ -n "$left" ]; then changed=yes; else changed=no; fi
  fi
fi

# ---- the tasks: what each one is, and the program it needs ----
sentence() {
  case "$1" in
    note-save) echo "Write a shopping note in the text editor and save it as a new file." ;;
    replace-word) echo "Open a letter in the text editor through the Open dialog, replace the word fox with cat, and save it." ;;
    menu-uppercase) echo "Make all the text of an open file upper case through the editor's Edit menu and save it through the File menu." ;;
    make-folder) echo "Make a new folder named Reports in the file manager." ;;
    rename-folder) echo "Rename the folder Drafts to Final in the file manager." ;;
    calculator) echo "Work out 7 times 6 in the calculator and copy the result." ;;
    pick-from-list) echo "Pick Banana in a dialog with a list and confirm it." ;;
    fill-form) echo "Fill in a form with a name and an email address and confirm it." ;;
    settings-checkbox) echo "Turn on line numbers in the settings dialog of the text editor." ;;
    window-picture) echo "Save a picture of the calculator window as a PNG file." ;;
    *) return 1 ;;
  esac
}
app_of() {
  case "$1" in
    note-save|replace-word|menu-uppercase|settings-checkbox) echo mousepad ;;
    make-folder|rename-folder) echo thunar ;;
    calculator|window-picture) echo galculator ;;
    pick-from-list|fill-form) echo zenity ;;
  esac
}
for t in $TASKS; do sentence "$t" >/dev/null || broken "TASK_RECORD_TASKS names '$t', which is no task"; done

# ---- one desktop per run, started as linux-desktop.sh and linux-wayland.sh start theirs ----
started=""   # the processes this run started itself
start_x11() {
  export DISPLAY=:99
  unset WAYLAND_DISPLAY
  export XDG_SESSION_TYPE=x11 GDK_BACKEND=x11
  Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
  started="$started $!"
  sleep 2
  eval "$(dbus-launch --sh-syntax)"
  export GTK_MODULES=gail:atk-bridge NO_AT_BRIDGE=0 GNOME_ACCESSIBILITY=1
  openbox >/dev/null 2>&1 &
  started="$started $!"
  "$LAUNCHER" --launch-immediately >/dev/null 2>&1 &
  started="$started $!"
  sleep 2
  busctl --user set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
}
start_wayland() {
  unset DISPLAY
  eval "$(dbus-launch --sh-syntax)"
  weston --backend=headless-backend.so --socket=wl-deskhawk --width=1280 --height=800 >weston.log 2>&1 &
  started="$started $!"
  sleep 3
  export WAYLAND_DISPLAY=wl-deskhawk XDG_SESSION_TYPE=wayland GDK_BACKEND=wayland
  export GTK_MODULES=gail:atk-bridge NO_AT_BRIDGE=0 GNOME_ACCESSIBILITY=1
  "$LAUNCHER" --launch-immediately >/dev/null 2>&1 &
  started="$started $!"
  sleep 2
  busctl --user set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
}
# End everything the run started: the engine host, the app, the desktop and
# the session bus with the services it started.
stop_all() {
  "$D" serve --shutdown >/dev/null 2>&1
  for pid in $started; do kill "$pid" 2>/dev/null; done
  [ -n "${DBUS_SESSION_BUS_PID:-}" ] && kill -- "-$DBUS_SESSION_BUS_PID" "$DBUS_SESSION_BUS_PID" 2>/dev/null
  for _ in $(seq 1 25); do
    alive=0
    for pid in $started; do kill -0 "$pid" 2>/dev/null && alive=1; done
    [ $alive -eq 0 ] && break
    sleep 0.2
  done
  for pid in $started; do kill -9 "$pid" 2>/dev/null; done
  wait 2>/dev/null
}

# ---- counted commands ----
ncmd=0; nbytes=0; t_first=""; t_last=""; out=""; code=0; typed=""
failed_step=""; error_line=""; notes=""
now() { date +%s.%N; }
# as_typed ARGS...: the words as a person would type them, with quotes around
# a word that needs them.
as_typed() {
  local word line=""
  for word in "$@"; do
    case "$word" in ''|*[!A-Za-z0-9_./:,+=@%^-]*) word="\"${word//\"/\\\"}\"" ;; esac
    line="$line $word"
  done
  printf '%s' "${line# }"
}
# dh ARGS...: one deskhawk command of the task. Its reply is in $out, its exit
# code in $code. Every call counts, a second try too.
dh() {
  ncmd=$((ncmd + 1))
  [ -n "$t_first" ] || t_first=$(now)
  typed="deskhawk $(as_typed "$@")"
  echo; echo "\$ $typed"
  out=$("$D" "$@" 2>&1); code=$?
  t_last=$(now)
  nbytes=$((nbytes + $(printf '%s' "$out" | wc -c)))
  printf '%s\n[exit %s]\n' "$out" "$code"
  # A note says what the reply does not hold, such as rows that were not read.
  notes="$notes$(printf '%s\n' "$out" | sed -n "s/^ *note: /$ncmd /p")"$'\n'
}
# The line of the last reply that says why it failed.
why_line() {
  line=$(printf '%s\n' "$out" | grep -m1 -E -- '-> (refused|failed)|^error |condition not met|^no match|^hint: ' | sed -E 's/^ +//')
  [ -n "$line" ] || line=$(printf '%s\n' "$out" | tail -n 1)
  printf '%s' "$line"
}
# short TEXT: the text with the run's own home folder written as ~, so that
# the same failure reads the same in every run.
short() { local home_sign='~'; printf '%s' "${1//"$HOME"/$home_sign}"; }
fail_here() { # fail_here ["why"]: the last command is the step that failed
  failed_step=$(short "step $ncmd: $typed")
  error_line=$(short "${1:-$(why_line)}")
  echo "FAILED at $failed_step"; echo "  $error_line"
  return 1
}
# step ARGS...: a command that has to work. It failed when its exit code is
# not 0, when a step of an act was refused, failed or skipped, and when a wait
# ended unmet. The reply is read for that too, because wait exits with 1 then
# only after version 0.2.1, and with 0 up to it.
step() {
  dh "$@"
  if [ "$code" -ne 0 ]; then fail_here; return 1; fi
  if printf '%s\n' "$out" | grep -qE -- '^ *[0-9]+\. .* -> (refused|failed|skipped)'; then fail_here; return 1; fi
  if printf '%s\n' "$out" | grep -q 'condition not met'; then fail_here; return 1; fi
  return 0
}
# ref PATTERN: the ref of the first control line of the last reply whose text
# after the ref matches, such as: ref 'button "Save"'
ref() { printf '%s\n' "$out" | grep -m1 -E "^ +e[0-9]+ $1" | awk '{print $1}'; }
# nth_ref N PATTERN: the same for the Nth such line.
nth_ref() { printf '%s\n' "$out" | grep -E "^ +e[0-9]+ $2" | sed -n "${1}p" | awk '{print $1}'; }
# have NAME REF: a ref the task needs was in the last reply. When it was not,
# the command that should have shown it is the step that failed.
have() {
  [ -n "$2" ] && return 0
  if printf '%s\n' "$out" | grep -q '^no match'; then fail_here; else fail_here "the reply has no line for $1"; fi
  return 1
}

# ---- the outside checks ----
check_why=""
# settled FILE: wait up to 5 seconds until the file is there and no longer grows
settled() {
  for _ in $(seq 1 25); do
    [ -s "$1" ] && { a=$(wc -c <"$1"); sleep 0.2; [ "$a" = "$(wc -c <"$1")" ] && return 0; }
    sleep 0.2
  done
  [ -e "$1" ]
}
# holds FILE TEXT: the file holds exactly TEXT, with or without a last line break
holds() {
  settled "$1" || { check_why="the file $(basename "$1") is not on disk"; return 1; }
  got=$(cat "$1")
  [ "$got" = "$2" ] && return 0
  check_why="the file $(basename "$1") holds \"$(printf '%s' "$got" | head -c 120 | tr '\n' '|')\", not \"$(printf '%s' "$2" | tr '\n' '|')\""
  return 1
}
# The text a dialog printed when it closed, and the exit code it ended with.
dialog_said() { # dialog_said TEXT
  for _ in $(seq 1 25); do kill -0 "$app_pid" 2>/dev/null || break; sleep 0.2; done
  if kill -0 "$app_pid" 2>/dev/null; then check_why="the dialog is still open"; return 1; fi
  wait "$app_pid"; ended=$?
  [ "$ended" -eq 0 ] || { check_why="the dialog ended with code $ended, not 0"; return 1; }
  got=$(cat "$R/dialog.out")
  [ "$got" = "$1" ] && return 0
  check_why="the dialog printed \"$got\", not \"$1\""
  return 1
}

DOCS=""   # the folder with the task's files, inside the run's own home folder
app_pid=""
launch() { "$@" >"$R/app.log" 2>&1 & app_pid=$!; started="$started $app_pid"; }
launch_dialog() { "$@" >"$R/dialog.out" 2>"$R/app.log" & app_pid=$!; started="$started $app_pid"; }

# ---- task 1: write a note and save it ----
setup_note_save() { launch mousepad; }
steps_note_save() {
  step wait window Mousepad --timeout 20000 || return 1
  step see --window Mousepad || return 1
  text=$(ref 'edit '); have "the text field" "$text" || return 1
  step act set "$text" "Buy milk and bread" then focus Mousepad then key ctrl+s || return 1
  step wait window "Save As" --timeout 10000 || return 1
  step see --window "Save As" || return 1
  name=$(ref 'edit '); save=$(ref 'button "Save"')
  have "the name field" "$name" || return 1; have "the Save button" "$save" || return 1
  step act set "$name" "$DOCS/note.txt" then invoke "$save" || return 1
  step wait window "Save As" --gone --timeout 10000 || return 1
}
check_note_save() { holds "$DOCS/note.txt" "Buy milk and bread"; }

# ---- task 2: open a file, replace a word, save ----
setup_replace_word() {
  printf 'The quick brown fox\njumps over the lazy dog\n' >"$DOCS/letter.txt"
  launch mousepad
}
steps_replace_word() {
  step wait window Mousepad --timeout 20000 || return 1
  step act focus Mousepad then key ctrl+o || return 1
  step wait window "Open File" --timeout 10000 || return 1
  step act focus "Open File" then key ctrl+l || return 1
  step see --window "Open File" || return 1
  place=$(ref 'edit '); have "the location field" "$place" || return 1
  step act type "$DOCS/letter.txt" --into "$place" then key enter || return 1
  step wait window letter.txt --timeout 10000 || return 1
  step act menu Mousepad Search "Find and Replace" || return 1
  step wait window "Find and Replace" --timeout 10000 || return 1
  step see --window "Find and Replace" || return 1
  from=$(nth_ref 1 'edit '); to=$(nth_ref 2 'edit '); all=$(ref 'checkbox "Replace all in:"')
  replace=$(ref 'button "Replace"'); close=$(ref 'button "Close"')
  have "the search field" "$from" || return 1; have "the replace field" "$to" || return 1
  have "the box Replace all in" "$all" || return 1
  have "the Replace button" "$replace" || return 1; have "the Close button" "$close" || return 1
  step act set "$from" fox then set "$to" cat then toggle "$all" on || return 1
  step act invoke "$replace" then invoke "$close" || return 1
  step act focus letter.txt then key ctrl+s || return 1
}
check_replace_word() { sleep 1; holds "$DOCS/letter.txt" "$(printf 'The quick brown cat\njumps over the lazy dog')"; }

# ---- task 3: use the menus ----
setup_menu_uppercase() {
  printf 'meeting at ten\n' >"$DOCS/memo.txt"
  launch mousepad "$DOCS/memo.txt"
}
steps_menu_uppercase() {
  step wait window memo.txt --timeout 20000 || return 1
  step act menu Mousepad Edit "Select All" || return 1
  step act menu Mousepad Edit Convert "To Uppercase" || return 1
  step act menu Mousepad File Save || return 1
}
check_menu_uppercase() { sleep 1; holds "$DOCS/memo.txt" "MEETING AT TEN"; }

# ---- task 4: make a folder ----
setup_make_folder() {
  printf 'a list\n' >"$DOCS/list.txt"
  launch thunar "$DOCS"
}
steps_make_folder() {
  step wait window Thunar --timeout 20000 || return 1
  step act menu Thunar File "Create Folder" || return 1
  step wait window "Create New Folder" --timeout 10000 || return 1
  step see --window "Create New Folder" || return 1
  name=$(ref 'edit '); create=$(ref 'button "Create"')
  have "the name field" "$name" || return 1; have "the Create button" "$create" || return 1
  step act set "$name" Reports then invoke "$create" || return 1
  step wait window "Create New Folder" --gone --timeout 10000 || return 1
}
check_make_folder() {
  for _ in $(seq 1 25); do [ -d "$DOCS/Reports" ] && return 0; sleep 0.2; done
  check_why="there is no folder Reports on disk"; return 1
}

# ---- task 5: rename a folder ----
setup_rename_folder() {
  mkdir "$DOCS/Drafts"
  launch thunar "$DOCS"
}
steps_rename_folder() {
  step wait window Thunar --timeout 20000 || return 1
  step find Drafts --window Thunar || return 1
  item=$(ref '[a-z]+ "Drafts"'); have "the folder Drafts" "$item" || return 1
  step act click "$item" then key F2 || return 1
  step wait window Rename --timeout 10000 || return 1
  step see --window Rename || return 1
  name=$(ref 'edit '); rename=$(ref 'button "Rename"')
  have "the name field" "$name" || return 1; have "the Rename button" "$rename" || return 1
  step act set "$name" Final then invoke "$rename" || return 1
  step wait window Rename --gone --timeout 10000 || return 1
}
check_rename_folder() {
  for _ in $(seq 1 25); do [ -d "$DOCS/Final" ] && [ ! -e "$DOCS/Drafts" ] && return 0; sleep 0.2; done
  check_why="on disk the folder is still Drafts, or there is no folder Final"; return 1
}

# ---- task 6: the calculator ----
setup_calculator() { launch galculator; }
steps_calculator() {
  step wait window galculator --timeout 20000 || return 1
  step see --window galculator --max 120 || return 1
  seven=$(ref '(push )?button "7"'); times=$(ref '(push )?button "(\*|×|x)"'); six=$(ref '(push )?button "6"'); equals=$(ref '(push )?button "="')
  have "the 7 button" "$seven" || return 1; have "the times button" "$times" || return 1
  have "the 6 button" "$six" || return 1; have "the equals button" "$equals" || return 1
  step act invoke "$seven" then invoke "$times" then invoke "$six" then invoke "$equals" || return 1
  step act menu galculator Edit Copy || return 1
}
check_calculator() {
  if [ "$SCREEN" != x11 ]; then check_why="the clipboard cannot be read from outside in this session"; return 1; fi
  got=$(timeout 5 xclip -o -selection clipboard 2>/dev/null)
  [ "$got" = 42 ] && return 0
  check_why="the clipboard holds \"$(printf '%s' "$got" | head -c 60)\", not \"42\""; return 1
}

# ---- task 7: a dialog with a list ----
setup_pick_from_list() { launch_dialog zenity --list --title="Pick a fruit" --text="Which fruit?" --column=Fruit Apple Banana Cherry; }
steps_pick_from_list() {
  step wait window "Pick a fruit" --timeout 20000 || return 1
  step find Banana --window "Pick a fruit" || return 1
  row=$(ref '[a-z]+ "Banana"'); have "the row Banana" "$row" || return 1
  step find OK --role button --window "Pick a fruit" || return 1
  ok=$(ref 'button "OK"'); have "the OK button" "$ok" || return 1
  step act select "$row" then invoke "$ok" || return 1
  step wait window "Pick a fruit" --gone --timeout 10000 || return 1
}
check_pick_from_list() { dialog_said Banana; }

# ---- task 8: a form ----
setup_fill_form() { launch_dialog zenity --forms --title="New contact" --text="Add a contact" --add-entry=Name --add-entry=Email; }
steps_fill_form() {
  step wait window "New contact" --timeout 20000 || return 1
  step see --window "New contact" || return 1
  name=$(nth_ref 1 'edit '); mail=$(nth_ref 2 'edit '); ok=$(ref 'button "OK"')
  have "the name field" "$name" || return 1; have "the email field" "$mail" || return 1; have "the OK button" "$ok" || return 1
  step act set "$name" "Ada Lovelace" then set "$mail" "ada@example.org" then invoke "$ok" || return 1
  step wait window "New contact" --gone --timeout 10000 || return 1
}
check_fill_form() { dialog_said "Ada Lovelace|ada@example.org"; }

# ---- task 9: a checkbox in a settings dialog ----
setup_settings_checkbox() { launch mousepad; }
steps_settings_checkbox() {
  step wait window Mousepad --timeout 20000 || return 1
  step act menu Mousepad Edit Preferences || return 1
  step wait window Preferences --timeout 10000 || return 1
  step find "line numbers" --window Preferences || return 1
  box=$(ref 'checkbox "[^"]*[Ll]ine numbers'); have "the box for line numbers" "$box" || return 1
  step act toggle "$box" on || return 1
}
check_settings_checkbox() {
  command -v gsettings >/dev/null 2>&1 || { check_why="gsettings is not installed, so the setting cannot be read"; return 1; }
  for _ in $(seq 1 25); do
    got=$(gsettings get org.xfce.mousepad.preferences.view show-line-numbers 2>/dev/null)
    [ "$got" = true ] && return 0
    sleep 0.2
  done
  check_why="the setting show-line-numbers reads \"$got\", not \"true\""; return 1
}

# ---- task 10: a picture of a window ----
setup_window_picture() { launch galculator; }
steps_window_picture() {
  step wait window galculator --timeout 20000 || return 1
  step look window galculator --out "$DOCS/calculator.png" || return 1
}
check_window_picture() {
  settled "$DOCS/calculator.png" || { check_why="the file calculator.png is not on disk"; return 1; }
  [ "$(od -An -tx1 -N8 "$DOCS/calculator.png" | tr -d ' \n')" = 89504e470d0a1a0a ] || { check_why="calculator.png is not a PNG file"; return 1; }
  png="$(od -An -tu1 -j16 -N8 "$DOCS/calculator.png" | awk '{print $1*16777216+$2*65536+$3*256+$4 "x" $5*16777216+$6*65536+$7*256+$8}')"
  if [ "$SCREEN" != x11 ]; then check_why="the size of the window cannot be read from outside in this session"; return 1; fi
  # The window that has the focus: a tooltip of the calculator has its name too.
  win=$(xdotool getactivewindow 2>/dev/null)
  [ "$(xdotool getwindowname "$win" 2>/dev/null)" = galculator ] || { check_why="the calculator is not the window in front"; return 1; }
  real=$(xdotool getwindowgeometry "$win" 2>/dev/null | awk '/Geometry/ {print $2}')
  [ -n "$real" ] && [ "$png" = "$real" ] && return 0
  check_why="the picture is $png and the window is ${real:-not found}"; return 1
}

# ---- one run ----
put() { printf '%s' "$2" >"$RD/$1"; }
run_one() { # run_one SCREEN TASK N
  SCREEN="$1"; task="$2"; n="$3"; fn=${task//-/_}
  RD="$RES/$SCREEN/$task/$n"; mkdir -p "$RD"
  put task "$task"; put sentence "$(sentence "$task")"; put run "$n"
  echo; echo "===== $SCREEN, $task, run $n of $RUNS: $(sentence "$task")"
  app=$(app_of "$task")
  if ! command -v "$app" >/dev/null 2>&1; then
    echo "$app is not installed: recorded as app not on this machine"
    put result "app not on this machine"; put app "$app"
    return 0
  fi
  R="$WORK/$SCREEN-$task-$n"; mkdir -p "$R/home/Documents" || return 2
  (
    export HOME="$R/home"
    XDG_RUNTIME_DIR="$(mktemp -d "$WORK/rt.XXXXXX")" || exit 2
    export XDG_RUNTIME_DIR; chmod 700 "$XDG_RUNTIME_DIR"
    unset XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME DBUS_SESSION_BUS_ADDRESS DBUS_SESSION_BUS_PID
    unset DESKHAWK_STATE_DIR DESKHAWK_AUDIT_DIR DESKHAWK_PIPE DESKHAWK_CLIENT DESKHAWK_NO_AUTOSTART
    DOCS="$HOME/Documents"
    cd "$R" || exit 2
    "start_$SCREEN"
    # A display that another program has would be used with its windows on it.
    for pid in $started; do
      kill -0 "$pid" 2>/dev/null && continue
      echo "a part of the desktop did not stay up: is display :99 in use?"
      stop_all; exit 2
    done
    ready=$("$D" status 2>&1)
    if ! printf '%s\n' "$ready" | grep -q ': ready'; then
      echo "the desktop or the engine did not start:"; printf '%s\n' "$ready"
      stop_all; exit 2
    fi
    "setup_$fn"
    result=passed
    if "steps_$fn"; then
      if "check_$fn"; then
        echo; echo "outside check: passed"
      else
        result=failed; failed_step="the outside check"; error_line=$(short "$check_why")
        echo; echo "outside check: FAILED: $check_why"
      fi
    else
      result=failed
    fi
    put result "$result"; put commands "$ncmd"; put bytes "$nbytes"
    put seconds "$(awk -v a="${t_first:-0}" -v b="${t_last:-0}" 'BEGIN { printf "%.2f", b - a }')"
    put failed_step "$failed_step"; put error_line "$error_line"; put notes "$(short "$notes")"
    echo "run: $result, $ncmd commands, $nbytes bytes of replies"
    stop_all
    exit 0
  )
}

# ---- every screen, every task, every run ----
for SCREEN in $SCREENS; do
  for task in $TASKS; do
    for n in $(seq 1 "$RUNS"); do
      run_one "$SCREEN" "$task" "$n"
      rc=$?
      if [ $rc -ne 0 ]; then
        # One more try with a new desktop, then the harness counts as broken.
        echo "the run could not start; one more try"
        rm -rf "$WORK/$SCREEN-$task-$n"
        run_one "$SCREEN" "$task" "$n" || { harness_failed=1; echo "harness broken: no desktop for $SCREEN, $task, run $n"; break 3; }
      fi
    done
  done
done

# ---- the record ----
version=$("$D" --version 2>/dev/null | awk '{print $2}')
python3 - "$RES" "$OUT" "$RUNS" "${version:-unknown}" "$SCREENS" "$TASKS" "$harness_failed" "$commit" "$changed" <<'PY' || harness_failed=1
import json, os, re, statistics, subprocess, sys, datetime

res, out, runs, version, screens, tasks, harness_failed, commit, changed = sys.argv[1:10]
runs = int(runs)
names = {"x11": "X11", "wayland": "Wayland"}

def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return None

def os_release():
    fields = {}
    for line in (read("/etc/os-release") or "").splitlines():
        key, _, value = line.partition("=")
        fields[key] = value.strip().strip('"')
    return fields

def package(name):
    try:
        got = subprocess.run(["dpkg-query", "-W", "-f=${Version}", name],
                             capture_output=True, text=True, timeout=20)
        return got.stdout.strip() or None if got.returncode == 0 else None
    except (OSError, subprocess.SubprocessError):
        return None

system = os_release()
record = {
    "record": "DeskHawk task record for Linux",
    "deskhawk_version": version,
    # The checkout around the script. Whoever runs it builds the program from
    # that: the program itself does not tell its commit.
    "commit": commit or None,
    "files_changed_since_commit": {"yes": True, "no": False}.get(changed),
    "date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "system": {
        "name": system.get("NAME", "unknown"),
        "version": system.get("VERSION", system.get("VERSION_ID", "unknown")),
        "kernel": os.uname().release,
        "machine": os.uname().machine,
    },
    "packages": {p: package(p) for p in
                 ["mousepad", "thunar", "galculator", "zenity", "libgtk-3-0", "libgtk-3-0t64",
                  "libgtk-4-1", "at-spi2-core", "openbox", "xvfb", "weston"]},
    "runs_per_task": runs,
    "complete": harness_failed == "0",
    "screens": [],
}
record["packages"] = {k: v for k, v in record["packages"].items() if v}

for screen in screens.split():
    rows = []
    for task in tasks.split():
        for n in range(1, runs + 1):
            d = os.path.join(res, screen, task, str(n))
            result = read(os.path.join(d, "result"))
            if result is None:
                continue
            row = {
                "screen": names[screen],
                "task": task,
                "sentence": read(os.path.join(d, "sentence")) or "",
                "run": n,
                "result": result,
            }
            if result == "app not on this machine":
                row["app"] = read(os.path.join(d, "app")) or ""
            else:
                row["commands"] = int(read(os.path.join(d, "commands")) or 0)
                row["reply_bytes"] = int(read(os.path.join(d, "bytes")) or 0)
                row["seconds"] = float(read(os.path.join(d, "seconds")) or 0)
                row["failed_step"] = read(os.path.join(d, "failed_step")) or None
                row["error_line"] = read(os.path.join(d, "error_line")) or None
                notes = [line.partition(" ") for line in (read(os.path.join(d, "notes")) or "").splitlines()]
                row["notes"] = [{"step": int(step), "note": note} for step, _, note in notes if step]
            rows.append(row)
    record["screens"].append({"screen": names[screen], "runs": rows})

with open(os.path.join(out, "task-record-linux.json"), "w", encoding="utf-8") as f:
    json.dump(record, f, indent=2, ensure_ascii=False)
    f.write("\n")

def number(x):
    return str(int(x)) if float(x).is_integer() else f"{x:.1f}"

def cell(text):
    return text.replace("|", "\\|").replace("\n", " ")

lines = ["# DeskHawk task record for Linux", ""]
times = "once" if runs == 1 else f"{runs} times"
source = f"commit {commit}" if commit else "commit not known"
if changed == "yes":
    source += " with changed files"
elif commit and not changed:
    source += ", changed files not known"
lines.append(f"DeskHawk {version} ({source}) on {record['system']['name']} "
             f"{record['system']['version']}, {record['date']}. Each task was run {times}, every run in a new desktop "
             "with a new home folder, a new engine host and a newly started app.")
lines.append("")
lines.append("A task is a fixed list of deskhawk commands with no model. A run passed when a check "
             "outside DeskHawk found the result: a file on disk, the text a dialog printed, the "
             "clipboard, a setting or a window size as the system tells it. The medians are over "
             "the runs that passed. Bytes are those of all replies of a run, seconds run from its "
             "first command to the end of its last.")
if harness_failed != "0":
    lines += ["", "**This record is not complete: the harness broke before the last run.**"]
for part in record["screens"]:
    rows = part["runs"]
    lines += ["", f"## {part['screen']}", "",
              "| Task | Passed | Median commands | Median bytes | Median seconds | Failure |",
              "|---|---|---|---|---|---|"]
    passed_runs = counted_runs = absent = 0
    for task in tasks.split():
        mine = [r for r in rows if r["task"] == task]
        if not mine:
            continue
        label = f"`{task}`: {mine[0]['sentence']}"
        if all(r["result"] == "app not on this machine" for r in mine):
            absent += 1
            lines.append(f"| {cell(label)} | app not on this machine ({mine[0].get('app', '')}) | | | | |")
            continue
        good = [r for r in mine if r["result"] == "passed"]
        bad = [r for r in mine if r["result"] == "failed"]
        passed_runs += len(good)
        counted_runs += len(good) + len(bad)
        if good:
            med = [number(statistics.median(r[k] for r in good)) for k in ("commands", "reply_bytes")]
            med.append(f"{statistics.median(r['seconds'] for r in good):.1f}")
        else:
            med = ["", "", ""]
        # One failure is counted once however long it took: two texts that
        # differ only in their milliseconds or in the numbers of their elements
        # are the same, and the first is shown. A note of the failing step is
        # part of it.
        why = {}
        for r in bad:
            text = f"{r['failed_step']}: {r['error_line']}"
            at = re.match(r"step (\d+):", r["failed_step"] or "")
            told = [n["note"] for n in r["notes"] if at and n["step"] == int(at.group(1))]
            text += "".join(f" (note: {note})" for note in told)
            alike = re.sub(r"\be\d+\b", "eN", re.sub(r"\d+ ms", "N ms", text))
            same = why.setdefault(alike, [text, 0])
            same[1] += 1
        failure = "; ".join(f"{count} of {len(mine)} runs: {text}" for text, count in why.values())
        lines.append(f"| {cell(label)} | {len(good)} of {len(mine)} | {med[0]} | {med[1]} | {med[2]} | {cell(failure)} |")
    total = f"**Total: {passed_runs} of {counted_runs} runs passed"
    if absent:
        total += f"; {absent} tasks not run: app not on this machine"
    lines += ["", total + ".**"]
with open(os.path.join(out, "task-record-linux.md"), "w", encoding="utf-8") as f:
    f.write("\n".join(lines) + "\n")
PY

if [ -s "$OUT/task-record-linux.md" ]; then echo; cat "$OUT/task-record-linux.md"; else harness_failed=1; fi
rm -rf "$WORK"
[ "$harness_failed" -eq 0 ] || { echo "harness broken: the record is not complete" >&2; exit 2; }
exit 0
