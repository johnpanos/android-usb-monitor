#!/bin/bash
# The real app and pairing window, end to end. Usage: app.sh SERIAL [folder for screenshots]
# Removes the app's saved settings and pairings on that device.
S=${1:?serial of an emulator or device}; OUT=${2:-}; . "$(dirname "$0")/lib.sh"
A="adb -s $S"; a() { $A shell "$@"; }
screen() { a cmd display get-displays 2>/dev/null | grep -m1 "Display id 0" | grep -oE 'uniqueId "local:[0-9]+' | grep -oE '[0-9]+$'; }
snap() { [ -n "$OUT" ] && { sleep 1.2; $A exec-out screencap -d "$(screen)" -p 2>/dev/null > "$OUT/$1.png"; }; }
ui() { a uiautomator dump /sdcard/ui.xml > /dev/null 2>&1; a cat /sdcard/ui.xml | tr '>' '>\n' | sed 's/></>\n</g'; }
shows() { ui | grep -qF "$1"; }
hidden() { ! shows "$1"; }
center() { ui | grep -F "\"$1\"" | head -1 | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/' | awk '{print int(($1+$3)/2), int(($2+$4)/2)}'; }
tap() { a input tap $(center "$1"); }
# The real window, with its instructions copied to a file
cat > "$T/pair" <<P
#!/bin/bash
echo x >> $T/windows-opened; tee -a $T/said | exec $R/host/target/release/monitor-pair
P
chmod +x "$T/pair"; export MONITOR_PAIR=$T/pair
draw() { # one stroke through the given dots
    local x0 y0 x1 y1 i=0 c="" x y; read -r x0 y0 < <(center "Top left"); read -r x1 y1 < <(center "Bottom right")
    for d in "$@"; do x=$((x0 + (x1 - x0) * (d % 3) / 2)); y=$((y0 + (y1 - y0) * (d / 3) / 2)); c+="input motionevent $([ $i = 0 ] && echo DOWN || echo MOVE) $x $y;"; i=1; done
    a "$c input motionevent UP $x $y"
}
pattern() { grep '^pattern' "$T/said" | tail -1 | cut -d' ' -f2-; }
said() { [ "$(grep -c '^pattern' "$T/said" 2>/dev/null)" = "$1" ]; }
a pm clear dev.monitor.app > /dev/null; a am start -W -n dev.monitor.app/.MainActivity > /dev/null
host() { mkdir -p "$T/run"; ln -sf "/run/user/$(id -u)"/{pipewire-0,"$WAYLAND_DISPLAY"} "$T/run/"; XDG_RUNTIME_DIR=$T/run $HOST --device "$S" --stats "$@" >> "$T/host.log" 2>&1 & HP=$!; }
host --grace 5
check "pairing window opens by itself" until_ok 20 said 1; sleep 1.5
snap pair-draw; [ -n "$OUT" ] && shot "$OUT/pc-pair.png"
P=($(pattern)); draw "${P[5]}" "${P[4]}" "${P[3]}" "${P[2]}" "${P[1]}" "${P[0]}"
check "a wrong pattern gets a new one" until_ok 10 said 2; sleep 1; snap pair-again; [ -n "$OUT" ] && shot "$OUT/pc-again.png"
check "no monitor yet" no_device
draw $(pattern); check "the right pattern connects" until_ok 15 has_device
sleep .5; [ -n "$OUT" ] && shot "$OUT/pc-done.png"
check "the gesture is explained once" until_ok 10 shows "Your monitor is ready"; snap ready; tap "Show desktop"; sleep 2; snap desktop
a input keyevent BACK; check "Back opens the controls" until_ok 8 shows "Monitor controls"; snap controls
a input keyevent BACK; sleep 1; check "Back closes them" hidden "Monitor controls"
a am force-stop dev.monitor.app; sleep 2; a am start -W -n dev.monitor.app/.MainActivity > /dev/null; sleep 5
check "app restarted: connects without asking" has_device
kill $HP; until_ok 8 no_device; host --grace 5; check "PC side restarted: connects without asking" until_ok 12 has_device
check "only one pairing window was ever opened" [ "$(wc -l < "$T/windows-opened")" = 1 ]
sleep 2; a input keyevent BACK; until_ok 8 shows "Monitor controls"; tap Disconnect; check "Disconnect removes the monitor at once" until_ok 4 no_device; snap disconnected
host --grace 5; sleep 3; check "and it stays away" no_device   # the watcher starts the host again
tap Connect; check "Connect brings it back" until_ok 12 has_device
finish
