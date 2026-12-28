#!/usr/bin/env bash
# The same session with a Wayland host: one copy runs on a headless GNOME desktop and
# shares it through the portal, the other connects from a virtual X11 screen.
# Leaves pictures and logs in $OUT. Started inside dbus-run-session, with the variables
# of the desktop already set (see build-linux.yml), so that D-Bus passes them on.
set -u
OUT=${1:?where to put the pictures and logs}
mkdir -p "$OUT"
HERE=$(dirname "$(readlink -f "$0")")
VIEWER=:92
LOGS="$HOME/.local/share/uz.tezconnect.nexdesk/logs/profiles"
DATA="$HOME/.local/share/uz.tezconnect.nexdesk/profiles"
pids=()
shots=0

gnome() { timeout 40 python3 "$HERE/gnome.py" "$@"; }
shot() { shots=$((shots + 1)); gnome shot "$OUT/$(printf %02d $shots)-$1.png" 2>> "$OUT/gnome-py.txt"; }
finish() {
  shot end
  timeout 10 pw-dump > "$OUT/pw-dump.json" 2>&1
  DISPLAY=$VIEWER import -window root "$OUT/viewer.png"
  cp -r "$LOGS" "$OUT/logs"
  kill "${pids[@]}" 2> /dev/null
}
trap finish EXIT
fail() { echo "::error::$1"; exit 1; }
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

gsettings set org.gnome.desktop.interface toolkit-accessibility true
gsettings set org.gnome.shell welcome-dialog-last-shown-version 999
dbus-monitor --session "path_namespace=/org/gnome/Mutter" "path_namespace=/org/freedesktop/portal" > "$OUT/dbus.txt" 2>&1 & pids+=($!)
pipewire > "$OUT/pipewire.txt" 2>&1 & pids+=($!)
wireplumber > "$OUT/wireplumber.txt" 2>&1 & pids+=($!)
gnome-shell --headless --wayland --wayland-display "$WAYLAND_DISPLAY" --virtual-monitor 1280x800 --unsafe-mode \
  > "$OUT/gnome-shell.txt" 2>&1 & pids+=($!)
wait_for 60 "GNOME did not start" test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
Xvfb $VIEWER -screen 0 1280x800x24 & pids+=($!)
sleep 6
DISPLAY=$VIEWER openbox & pids+=($!)
# GNOME starts in its overview, where programs get no input.
gnome key Escape
sleep 1
shot desktop

# A desktop session tells its programs where XWayland is; here it is read from the log.
xwayland=$(grep -oP 'Using public X11 display \K:[0-9]+' "$OUT/gnome-shell.txt" | head -1)
xauth=$(ls "$XDG_RUNTIME_DIR"/.mutter-Xwaylandauth.* 2> /dev/null | head -1)
echo "XWayland: ${xwayland:-none} ${xauth:-no key}"

DISPLAY=$xwayland XAUTHORITY=$xauth NEXDESK_PROFILE=host tezconnect > "$OUT/host.txt" 2>&1 & pids+=($!)
env -u WAYLAND_DISPLAY DISPLAY=$VIEWER GDK_BACKEND=x11 XDG_SESSION_TYPE=x11 NEXDESK_PROFILE=viewer \
  tezconnect > "$OUT/viewer.txt" 2>&1 & pids+=($!)
wait_for 30 "the host copy did not start" logged host "device identity loaded"
wait_for 30 "no viewer window" env DISPLAY=$VIEWER xdotool search --onlyvisible --name '^Tez Connect$'
sleep 6
shot host-window

# Consent ahead of time: the desktop's window comes now and not at the connection.
gnome press Allow || fail "the home page has no Allow button"
sleep 5
shot portal
gnome tree > "$OUT/tree-portal.txt" 2>&1
# The virtual screen, the switch for control, then the button.
python3 "$HERE/portal-dialog.py" > "$OUT/portal-dialog.txt" 2>&1
sleep 2
shot answered
wait_for 15 "the desktop's answer did not arrive" test -s "$DATA/host/screen-share.token"

id=$(cat "$LOGS"/host/*.log | grep -oP 'device identity loaded remote_id=\K[0-9 ]+' | tr -d ' ')
window=$(DISPLAY=$VIEWER xdotool search --onlyvisible --name '^Tez Connect$' | tail -1)
DISPLAY=$VIEWER xdotool windowactivate --sync "$window" mousemove --window "$window" 820 94 click 1
DISPLAY=$VIEWER xdotool type --delay 40 "$id"
DISPLAY=$VIEWER xdotool key Return

sleep 6
shot request
gnome press Allow "connection request" || fail "the request has no Allow button"
wait_for 20 "the host shares no picture" logged host "stream started"
wait_for 30 "the viewer shows no picture" logged viewer "viewer UI: the host allowed control"

typed=$(mktemp)
foot -e sh -c "cat > $typed" > "$OUT/foot.txt" 2>&1 & pids+=($!)
sleep 4
shot terminal
DISPLAY=$VIEWER import -window root "$OUT/session.png"
window=$(DISPLAY=$VIEWER xdotool search --onlyvisible --name '^Tez Connect$' | tail -1)
DISPLAY=$VIEWER xdotool windowactivate --sync "$window" mousemove --window "$window" 560 400 click 1
sleep 0.5
# This machine has no keyboard: GNOME makes one at the first key and loses that key.
DISPLAY=$VIEWER xdotool key shift
sleep 0.5
DISPLAY=$VIEWER xdotool type --delay 60 "salom 123"
DISPLAY=$VIEWER xdotool key Return
wait_for 10 "typing did not reach the host: $(cat "$typed")" grep -qx "salom 123" "$typed"

echo -n "from the host" | wl-copy
copied() { [ "$(DISPLAY=$VIEWER timeout 2 xclip -selection clipboard -o 2> /dev/null)" = "from the host" ]; }
wait_for 10 "text copied on the host did not arrive" copied
echo -n "from the viewer" | DISPLAY=$VIEWER xclip -selection clipboard
pasted() { [ "$(timeout 2 wl-paste -n 2> /dev/null)" = "from the viewer" ]; }
wait_for 10 "text copied on the viewer did not arrive" pasted
[ -s "$DATA/host/screen-share.token" ] || fail "the desktop would ask again next time"
echo "The Wayland session works."
