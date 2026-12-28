#!/usr/bin/env bash
# A whole session between two copies of the installed program, each on a virtual screen
# of its own: one asks to connect by ID, the other accepts, then the picture, the
# keyboard, the mouse and the clipboard are checked. Leaves pictures and logs in $OUT.
set -u
OUT=${1:?where to put the pictures and logs}
mkdir -p "$OUT"
HOST=:91 VIEWER=:92
LOGS="$HOME/.local/share/uz.tezconnect.nexdesk/logs/profiles"
DATA="$HOME/.local/share/uz.tezconnect.nexdesk/profiles"
pids=()

finish() {
  DISPLAY=$HOST import -window root "$OUT/host.png"
  DISPLAY=$VIEWER import -window root "$OUT/viewer.png"
  cp -r "$LOGS" "$OUT/logs"
  kill "${pids[@]}" 2> /dev/null
}
trap finish EXIT

fail() { echo "::error::$1"; exit 1; }
# wait_for <seconds> <what> <command…>
wait_for() {
  local until=$((SECONDS + $1)) what=$2; shift 2
  until "$@" > /dev/null 2>&1; do
    [ $SECONDS -lt $until ] || fail "$what"
    sleep 0.3
  done
}
logged() { cat "$LOGS/$1"/*.log | grep -q "$2"; }

for profile in host viewer; do
  mkdir -p "$DATA/$profile"
  echo '{"language":"en","checkUpdates":false}' > "$DATA/$profile/settings.json"
done
for screen in $HOST $VIEWER; do
  Xvfb $screen -screen 0 1280x800x24 & pids+=($!)
done
sleep 1
for screen in $HOST $VIEWER; do
  DISPLAY=$screen openbox & pids+=($!)
done
DISPLAY=$HOST NEXDESK_PROFILE=host tezconnect > "$OUT/host.txt" 2>&1 & pids+=($!)
DISPLAY=$VIEWER NEXDESK_PROFILE=viewer tezconnect > "$OUT/viewer.txt" 2>&1 & pids+=($!)
wait_for 30 "the host copy did not start" logged host "device identity loaded"
wait_for 30 "no window" env DISPLAY=$VIEWER xdotool search --onlyvisible --name '^Tez Connect$'
sleep 4

id=$(cat "$LOGS"/host/*.log | grep -oP 'device identity loaded remote_id=\K[0-9 ]+' | tr -d ' ')
window=$(DISPLAY=$VIEWER xdotool search --onlyvisible --name '^Tez Connect$' | tail -1)
export DISPLAY=$VIEWER
xdotool windowactivate --sync "$window" mousemove --window "$window" 820 94 click 1
xdotool type --delay 40 "$id"
xdotool key Return

export DISPLAY=$HOST
wait_for 20 "no request window" xdotool search --onlyvisible --name 'wants to connect|connect'
sleep 3
import -window root "$OUT/request.png"
# "Decline" has the focus; "Accept" is next to it.
xdotool key Tab
sleep 0.3
xdotool key Return
wait_for 20 "the host shares no picture" logged host "stream started"
wait_for 30 "the viewer shows no picture" logged viewer "viewer UI: .*OpenH264\|viewer UI: the host allowed control"

# Something to type into on the host.
typed=$(mktemp)
xterm -geometry 80x20+300+300 -e "cat > $typed" & pids+=($!)
sleep 2
xdotool search --onlyvisible --class xterm windowactivate --sync
export DISPLAY=$VIEWER
sleep 2
import -window root "$OUT/session.png"
window=$(xdotool search --onlyvisible --name '^Tez Connect$' | tail -1)
xdotool windowactivate --sync "$window"
# Into the picture, on the terminal there.
xdotool mousemove --window "$window" 560 400 click 1
sleep 0.5
xdotool type --delay 60 "salom 123"
xdotool key Return
wait_for 10 "typing did not reach the host: $(cat "$typed")" grep -qx "salom 123" "$typed"

echo -n "from the host" | DISPLAY=$HOST xclip -selection clipboard
copied() { [ "$(DISPLAY=$1 timeout 2 xclip -selection clipboard -o 2> /dev/null)" = "$2" ]; }
wait_for 10 "text copied on the host did not arrive" copied $VIEWER "from the host"
echo -n "from the viewer" | DISPLAY=$VIEWER xclip -selection clipboard
wait_for 10 "text copied on the viewer did not arrive" copied $HOST "from the viewer"

# Long enough for the per-minute numbers in the log.
sleep 15
cat "$LOGS"/*/*.log | grep -E "WARN|ERROR" | grep -v "server" | head -20
echo "The session works."
