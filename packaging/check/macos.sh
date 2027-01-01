#!/usr/bin/env bash
# The platform checklist on a macOS runner, against published installers:
#   macos.sh <new dmg> <previous dmg> <speech wav> <output dir>
# Every check is recorded in <output dir>/results.md and the script goes on,
# so one failure doesn't hide the next. Changes the machine (TCC, audio
# devices): for throwaway runners only.
set -uo pipefail
[ "${GITHUB_ACTIONS:-}" = true ] || { echo "only for a CI runner" >&2; exit 1; }

new=$1 prev=$2 speech=$3 out=$4
here=$(cd "$(dirname "$0")" && pwd)
app=/Applications/ears.app
bin=$app/Contents/MacOS/ears
id=dev.dvjn.ears
data="$HOME/Library/Application Support/$id"
mkdir -p "$out"
echo "| check | result | detail |
|---|---|---|" > "$out/results.md"

record() { # name, ok|FAIL|info, detail
  echo "== $1: $2 ${3:-}"
  echo "| $1 | $2 | $(echo "${3:-}" | tr '\n|' ' /' | cut -c1-400) |" >> "$out/results.md"
}
check() { # name, command...
  local name=$1 got; shift
  if got=$("$@" 2>&1); then record "$name" ok "$got"; else record "$name" FAIL "$got"; fi
}
shot() { screencapture -x "$out/$1.png"; }
pid() { pgrep -x ears | head -1 | grep .; }
windows() { /tmp/windows "$(pid)"; }
has_window() { windows | grep "layer=0 "; }
running() { ps -o pid=,etime=,command= -p "$(pid)"; }
wait_for() { # seconds, command...
  local end=$((SECONDS + $1)); shift
  until "$@"; do [ $SECONDS -lt $end ] || return 1; sleep 0.5; done
}
# macOS has no timeout(1), and dialogs can block open and osascript.
limit() { perl -e 'alarm shift; exec @ARGV' "$@"; }
install_dmg() {
  local mnt; mnt=$(mktemp -d)
  # The image shows the license first: answer it.
  yes | PAGER=cat hdiutil attach -nobrowse -mountpoint "$mnt" "$1" > "$out/hdiutil.txt" 2>&1
  [ -d "$mnt/ears.app" ] || { tail -5 "$out/hdiutil.txt"; return 1; }
  if [ -e "$app" ]; then mv "$app" "$(mktemp -d)/"; fi
  cp -R "$mnt/ears.app" /Applications/ || return 1
  ls "$mnt"; hdiutil detach -quiet "$mnt"
  /usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist"
}
launch() { limit 20 open -a "$app" --stderr "$out/ears.log"; wait_for 15 pid; sleep 4; }
not_running() { ! pgrep -x ears >/dev/null; }
quit() { pkill -x ears; wait_for 10 not_running; }
set_json() { # jq filter over settings.json, while ears isn't running
  jq "$1" "$data/settings.json" > /tmp/settings.json && cp /tmp/settings.json "$data/settings.json"
}
grant() { # TCC service
  local d
  for d in "/Library/Application Support/com.apple.TCC/TCC.db" "$HOME/Library/Application Support/com.apple.TCC/TCC.db"; do
    sudo sqlite3 "$d" "INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, flags) VALUES ('$1', '$id', 0, 2, 3, 1, 0);"
  done
}
history_len() { jq length "$data/history.json" 2>/dev/null || echo 0; }
longer_history() { [ "$(history_len)" -gt "$1" ]; }
# Dictate the clip: toggle, play it, and let the silence stop end it.
dictate() { # name
  local before player; before=$(history_len)
  "$bin" toggle; sleep 2
  afplay "$speech" & player=$!
  sleep 5; shot "$1-recording"; windows > "$out/$1-windows.txt"
  check "$1: overlay while recording" grep size=720x200 "$out/$1-windows.txt"
  wait $player
  if wait_for 40 longer_history "$before"; then
    record "$1: text" ok "$(jq -r '.[0]' "$data/history.json")"
  else
    record "$1: text" FAIL "$(tail -5 "$out/ears.log")"
  fi
  sleep 1; shot "$1-done"
}

swiftc -o /tmp/windows "$here/windows.swift"
record "system" info "$(sw_vers -productVersion) $(uname -m), $(csrutil status)"
touch "$out/ears.log"

# --- The previous release, then its settings ---
check "previous release installs" install_dmg "$prev"
launch
check "previous release runs" running
quit
set_json '.settings.auto_type = false | .settings.silence_stop_secs = 4 | .settings.history_limit = 7
  | .settings.stt_servers[0].name = "Mine" | .settings.stt_servers[0].api_key = "k-123"'
echo '["an older dictation"]' > "$data/history.json"

# --- Gatekeeper, as for a browser download ---
check "new release installs over it" install_dmg "$new"
check "bundle signature valid" codesign --verify --deep --strict --verbose=2 "$app"
record "signature" info "$(codesign -dvv "$app" 2>&1)"
record "architecture" info "$(lipo -archs "$bin")"
mkdir /tmp/quarantined; ditto "$app" /tmp/quarantined/ears.app
xattr -w com.apple.quarantine "0083;$(printf %x "$(date +%s)");Safari;" /tmp/quarantined/ears.app
limit 20 open /tmp/quarantined/ears.app & sleep 12
shot browser-download
dialog=$(limit 20 osascript -e 'tell application "System Events" to get value of static texts of windows of (processes whose name is "CoreServicesUIAgent")' 2>&1)
# "could not verify" has an Open Anyway in the settings, "damaged" hasn't.
check "browser download can be allowed" grep "could not verify" <<< "$dialog"
limit 20 osascript -e 'tell application "System Events" to tell process "CoreServicesUIAgent" to click (every button of every window whose name is "Cancel" or name is "Done")' > /dev/null 2>&1
pkill -x ears; wait_for 10 not_running

# --- Start ---
launch
check "starts" running
sleep 20
check "stays running" running
shot started
/tmp/windows all > "$out/started-windows.txt"
check "tray icon" limit 20 osascript -e 'tell application "System Events" to get {name, title} of menu bar items of menu bar 2 of process "ears"'
check "settings kept" jq -ce '.settings | select(.silence_stop_secs == 4 and .history_limit == 7 and .stt_servers[0].name == "Mine" and .stt_servers[0].api_key == "k-123") | {silence_stop_secs, history_limit, stt_selected}' "$data/settings.json"
check "history kept" jq -ce 'select(.[0] == "an older dictation")' "$data/history.json"

# --- Second launches ---
first=$(pid)
"$bin"; sleep 3
check "second launch opens the window" has_window
check "still one instance" test "$(pgrep -x ears | tr '\n' ' ')" = "$first "
shot main-window
quit; launch
limit 20 open -a "$app"; sleep 3
check "opening the app again shows the window" has_window
shot reopened
quit

# --- A new user: no settings, and the microphone prompt ---
mv "$data" /tmp/old-data
launch
check "settings file created" ls -l "$data/settings.json"
"$bin" toggle; sleep 5
shot microphone-prompt
record "microphone prompt" info "$(limit 20 osascript -e 'tell application "System Events" to get value of static texts of windows of (processes whose name is "UserNotificationCenter")' 2>&1)"
limit 20 osascript -e 'tell application "System Events" to tell process "UserNotificationCenter" to click (first button of window 1 whose name is "Allow" or name is "OK")'
sleep 3; shot microphone-allowed
record "toggle with no audio" info "$(tail -5 "$out/ears.log")"
quit

# --- Unreadable files are kept aside ---
mode() { stat -f '%Lp' "$1"; }
for broken in '{"settings": {"stt_servers": [{"api_key": "one"},]}}' '{"settings": "two"}'; do
  echo "$broken" > "$data/settings.json"; chmod 644 "$data/settings.json"
  echo '["a","b' > "$data/history.json"
  launch; quit
done
check "broken settings: first copy" grep '"one"' "$data/settings.json.bad"
check "broken settings: second copy" grep '"two"' "$data/settings.json.bad.2"
check "broken history: first copy" grep '"a","b' "$data/history.json.bad"
check "broken history: second copy" grep '"a","b' "$data/history.json.bad.2"
check "broken settings: defaults written" jq -c '.settings.stt_servers' "$data/settings.json"
check "only the user can read settings" test "$(mode "$data/settings.json") $(mode "$data/settings.json.bad") $(mode "$data/history.json.bad")" = "600 600 600"

# --- One instance ---
count() { pgrep -x ears | wc -l | tr -d ' '; }
sock="${TMPDIR:-/tmp}/dev.dvjn.ears.sock"
launch; limit 20 osascript -e 'tell application "ears" to quit'; wait_for 10 not_running
record "socket after a normal quit" info "$(ls "$sock" 2>&1); still running: $(count)"
pkill -x ears; wait_for 10 not_running
# Launches at once, $2 rounds of $1, with no socket there or with the one a
# killed ears left. Counted after the 5 seconds a launch may wait for the lock.
burst() { # launches, rounds, none|old
  local round n log counts= bad=0 ready=0
  for round in $(seq "$2"); do
    if [ "$3" = none ]; then
      mv "$sock" /tmp/old.sock 2>/dev/null; mv "${sock%.sock}.lock" /tmp/old.lock 2>/dev/null
      [ ! -e "$sock" ] && ready=$((ready + 1))
    else
      [ -S "$sock" ] && ready=$((ready + 1))
    fi
    log="$out/launches-$1-$3-$round.log"
    for n in $(seq "$1"); do "$bin" 2>> "$log" & done
    sleep 7
    n=$(count); counts="$counts$n "
    if [ "$n" != 1 ]; then
      bad=$((bad + 1)); echo "round $round: $n left"; ps -axo pid,lstart,command | grep "[M]acOS/ears"; cat "$log"
    fi
    pkill -9 -x ears; wait_for 10 not_running
  done
  record "$1 launches at once, $3 socket: left per round" info "$counts"
  check "$1 launches at once, $3 socket: as meant before each round" test "$ready" = "$2"
  if [ $bad = 0 ]; then record "$1 launches at once, $3 socket: one left" ok "0 of $2 rounds failed"
  else record "$1 launches at once, $3 socket: one left" FAIL "$bad of $2 rounds failed"; fi
}
burst 2 20 none
burst 6 10 none
burst 2 20 old
burst 6 10 old
"$bin" 2> "$out/starting.log" & sleep 0.1; "$bin" toggle; sleep 6
check "toggle while starting: one instance" test "$(count)" = 1
check "toggle while starting: records" grep "capture started" "$out/starting.log"
quit

# --- Dictation through a virtual microphone ---
brew install --quiet --cask blackhole-2ch >/dev/null 2>&1
brew install --quiet switchaudio-osx >/dev/null 2>&1
sudo killall coreaudiod; sleep 5
SwitchAudioSource -t input -s "BlackHole 2ch"; SwitchAudioSource -t output -s "BlackHole 2ch"
limit 20 osascript -e 'set volume output volume 100' -e 'set volume input volume 100'
record "audio devices" info "$(SwitchAudioSource -a)"
grant kTCCServiceMicrophone
python3 "$here/fake_stt.py" 18080 "$out/server.log" "Hello from the fake server." &
server=$!
set_json '.settings.stt_servers[0].url = "http://127.0.0.1:18080/v1" | .settings.stt_servers[0].api_key = "k"
  | .settings.stt_servers[0].model = "fake-stt" | .settings.stt_servers[0].kind = "openai"'
launch
dictate server
record "server: requests" info "$(cat "$out/server.log")"
check "server: copied" sh -c 'pbpaste | grep "Hello from the fake server"'
sleep 10; shot after-notification
check "only the user can read the history" test "$(mode "$data/history.json")" = 600
check "no temporary files left" sh -c "! ls '$data' | grep tmp"
check "no dialog after the notification" sh -c "! /tmp/windows $(pid) | grep -v layer=25"
quit

# --- https servers: a good certificate is accepted, a bad one refused ---
for url in https://huggingface.co https://self-signed.badssl.com; do
  set_json ".settings.stt_servers[0].url = \"$url/v1\""
  before=$(wc -l < "$out/ears.log")
  launch; "$bin" toggle; sleep 1; afplay "$speech"; sleep 12; quit
  record "https: $url" info "$(tail -n "+$((before + 1))" "$out/ears.log" | tail -5)"
done
set_json '.settings.stt_servers[0].url = "http://127.0.0.1:18080/v1"'

# --- Typing into another app ---
grant kTCCServiceAccessibility
grant kTCCServicePostEvent
set_json '.settings.auto_type = true'
launch
touch /tmp/typed.txt; limit 20 open -e /tmp/typed.txt; sleep 4
dictate typing
typed=$(limit 20 osascript -e 'tell application "System Events" to get value of text area 1 of scroll area 1 of window 1 of process "TextEdit"' 2>&1)
record "typing: permissions" info "$(sudo sqlite3 "/Library/Application Support/com.apple.TCC/TCC.db" "select service, auth_value from access where client = '$id'") TextEdit has: $typed"
check "typing: reached TextEdit" test "$typed" = "Hello from the fake server."
pkill -x TextEdit
quit
kill $server

# --- This device ---
if grep -qa tinyasr-models "$bin"; then
  set_json '.settings.stt_selected = "device" | .settings.auto_type = false'
  launch
  wait_for 120 test -e "$data/tinyasr-models/silero_vad.onnx"; sleep 5
  check "device: model downloaded" ls -l "$data/tinyasr-models"
  dictate device
  "$bin"; sleep 2; shot device-window
  quit
  # No network but local sockets, and the model loaded from disk.
  sandbox-exec -p '(version 1)(allow default)(deny network-outbound (remote ip))' "$bin" 2>> "$out/ears.log" &
  sleep 6
  dictate offline

  # The microphone goes away while recording.
  before=$(history_len)
  "$bin" toggle; sleep 2; afplay "$speech" & sleep 4
  sudo mv /Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver /tmp/; sudo killall coreaudiod
  sleep 20; shot unplugged
  record "microphone unplugged mid-dictation" info "history $before -> $(history_len): $(jq -r '.[0]' "$data/history.json"); $(tail -4 "$out/ears.log")"
  check "unplugged: still running" running
  quit
else
  record "this device" info "not in this release"
fi

# --- Uninstall: the app goes to the trash, the data stays ---
mv "$app" ~/.Trash/
check "uninstalled" test ! -e "$app"
cp ~/Library/Logs/DiagnosticReports/ears* "$out/" 2>/dev/null
check "no crash reports" sh -c '! ls ~/Library/Logs/DiagnosticReports | grep -i ears'
cat "$out/results.md" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
