#!/bin/bash
# Windows on the device must stay there when it rotates, folds or hides, and come back after it was unplugged.
. "$(dirname "$0")/lib.sh"
start_phone; start_host --grace 8
check "monitor appears" until_ok 15 has_device
W="global.get_window_actors().map(a => a.meta_window).filter(w => w.title && w.title.startsWith('t-'))"
DEV="Main.layoutManager.monitors.findIndex(m => m.x > 0)"
open() { local n; n=$(ev "$W.length"); python3 "$R/tests/window.py" "$@" > /dev/null 2>&1 & for _ in $(seq 50); do [ "$(ev "$W.length")" != "$n" ] && break; sleep .2; done; }
pointer() { ev "global._tp ??= imports.gi.Clutter.get_default_backend().get_default_seat().create_virtual_device(imports.gi.Clutter.InputDeviceType.POINTER_DEVICE); global._tp.notify_absolute_motion(imports.gi.GLib.get_monotonic_time(), $1, $2); 1" > /dev/null; sleep .5; }
pointer 300 300; open t-moved; open t-maximized
# Does what dragging and Super+Shift+Arrow do
ev "$W.filter(w => w.title != 't-x').forEach(w => { w.move_to_monitor($DEV); if (w.title == 't-maximized') w.maximize() }); 1" > /dev/null
X=$(ev "Main.layoutManager.monitors[$DEV].x"); pointer $((X + 200)) 300; open t-opened-there
pointer 300 300; open t-app-fullscreen fullscreen; sleep 1
stray() { ev "$W.filter(w => w.get_monitor() != $DEV).map(w => w.title).join(' ')" | tr -d "(),'\"" | sed 's/^true *//'; }
stay() { sleep 2.5; local s; s=$(stray); check "$1 ($(monitors)): $(ev "$W.length") windows stay${s:+, MOVED: $s}" [ -z "$s" ]; }
stay "start"
phone 1972 1248; stay "rotated"
phone 2448 1848; stay "unfolded"
phone 1848 2448; stay "unfolded and rotated"
phone 1248 1972; stay "folded"
for s in "1972 1248" "1248 1972" "2448 1848" "1248 1972"; do phone $s; sleep .15; done; stay "four changes in half a second"
phone 0 0; sleep 3; phone 2448 1848; stay "app hidden, shown unfolded"
rm "$T/plugged"; check "unplugged: removed at once" until_ok 2 no_device
touch "$T/plugged"; check "plugged in: back" until_ok 12 has_device
stay "after being unplugged"
phone 0 0; sleep 4; check "app hidden: kept for a while" has_device; check "then removed" until_ok 10 no_device
phone 2448 1848; check "app shown: back" until_ok 12 has_device
stay "after being removed"
M="$W.find(w => w.title == 't-moved')"; ev "$M.move_to_monitor(0); 1" > /dev/null; sleep 1
phone 1248 1972; sleep 2.5; check "a window moved away is left alone" [ "$(ev "$M.get_monitor()" | tr -dc 0-9)" = 0 ]
phone leave; check "extension reported no errors" bash -c "! grep -i 'android-usb-monitor@dev.monitor' '$T/shell.log'"
check "Disconnect removes it at once" until_ok 3 no_device
finish
