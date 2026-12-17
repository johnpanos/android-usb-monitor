#!/bin/bash
# Pen position, pressure, tilt and eraser, from the app's messages to a window.
# Pen input goes through the kernel, so this uses the real desktop: a simulated monitor appears on it for about 10 seconds.
cd "$(dirname "$0")/.."; export T=$(mktemp -d) XDG_DATA_HOME PATTERN_FILE MONITOR_PAIR=$PWD/tests/monitor-pair; PATTERN_FILE=$T/pattern
trap 'trap "" TERM; kill $(jobs -p) 2>/dev/null; rm -rf "$T"' EXIT
mkfifo "$T/cmd"; python3 -u tools/fakephone.py 9932 --pen < "$T/cmd" > "$T/phone.log" 2>&1 & exec 7> "$T/cmd"; sleep .5
XDG_DATA_HOME=$T/data host/target/release/monitor-host --port 9932 > "$T/host.log" 2>&1 & sleep 4
python3 tests/pen.py 5 > "$T/seen" 2>/dev/null & W=$!; sleep 2
p() { echo "pen $*" >&7; sleep .12; }
#  flags: 1 near, 2 touching, 16 eraser   then x y pressure tiltx tilty
p 1 .2 .2 0 0 0; p 1 .25 .25 0 0 0; p 3 .25 .25 .02 30 0; p 3 .5 .5 .5 30 -20; p 3 .75 .25 1 -45 40; p 1 .75 .25 0 0 0; p 0 0 0 0 0 0
p 17 .4 .6 0 0 0; p 19 .4 .6 .5 0 0; p 17 .4 .6 0 0 0; p 0 0 0 0 0 0
wait $W; cat "$T/seen"; grep -iE 'pen|finger' "$T/host.log"
python3 - "$T/seen" <<'P'
import sys
E = [l.split() for l in open(sys.argv[1])]; bad = 0
def check(what, ok):
    global bad; bad |= not ok; print("PASS " if ok else "FAIL ", what)
near = lambda l, x, y: abs(float(l[1]) - x) < .02 and abs(float(l[2]) - y) < .02
pen = [l for l in E if l[6] != "eraser"]; d = [l for l in pen if l[0] == "down"]; m = [l for l in pen if l[0] == "motion"]
check("the lightest touch registers, at the right place", len(d) == 1 and near(d[0], .25, .25))
at = lambda x, y: next((l for l in m if near(l, x, y)), None)
a, b = at(.5, .5), at(.75, .25)
# GNOME 50 multiplies pressure by its curve, which makes half pressure a quarter for every pen
check("pressure follows the pen", bool(a and b) and .2 < float(a[3]) < .55 and float(b[3]) > .97)
# GTK reports 90 degrees as 1
check("tilt follows the pen, in both directions", bool(a and b) and abs(float(a[4]) - 30 / 90) < .05 and abs(float(a[5]) + 20 / 90) < .05 and abs(float(b[4]) + .5) < .05 and abs(float(b[5]) - 40 / 90) < .05)
check("the eraser is an eraser", any(l[0] == "down" and l[6] == "eraser" and near(l, .4, .6) for l in E)); sys.exit(bad)
P
