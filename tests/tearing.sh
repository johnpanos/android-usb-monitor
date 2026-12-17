#!/bin/bash
# Counts torn pictures during the fastest motion there is. Needs a connected device showing the desktop.
# Usage: tearing.sh SERIAL [screenshots]. Turn "Smooth fast motion" off in the app to see the difference.
S=${1:?serial}; N=${2:-60}; cd "$(dirname "$0")/.."; T=$(mktemp -d); trap 'rm -rf $T' EXIT
# Foldables have two screens: use the one that is on, and make sure it stays the same one
active() { adb -s "$S" shell cmd display get-displays 2>/dev/null | grep -m1 'Display id 0' | grep -oE 'uniqueId "local:[0-9]+' | grep -oE '[0-9]+$'; }
D=$(active)
python3 tools/testpattern.py flash ${SECS:-$((N / 2 + 5))} > "$T/pattern" 2> /dev/null & sleep 3
for i in $(seq "$N"); do adb -s "$S" exec-out screencap ${D:+-d "$D"} > "$T/$i.raw" 2>/dev/null; done
wait; [ "$D" = "$(active)" ] || { echo "the active screen changed during the test: run it again"; exit 2; }
python3 - "$T" "$N" <<'P'
import sys, struct
t, n = sys.argv[1], int(sys.argv[2]); torn = seen = 0; colors = set()
for i in range(1, n + 1):
    b = open(f"{t}/{i}.raw", "rb").read(); w, h = struct.unpack_from("<2I", b); px = len(b) - w * h * 4
    if px < 12 or not w: continue
    # One column of pixels through the middle, away from the edges
    rows = [tuple(v > 127 for v in b[px + (y * w + w // 2) * 4:][:3]) for y in range(h // 20, h - h // 20, 8)]
    seen += 1; torn += len(set(rows)) > 1; colors |= set(rows)
print(open(t + "/pattern").read().strip()); print(f"{seen} pictures, {len(colors)} colors, {torn} torn"); sys.exit(torn > 0 or len(colors) < 4)
P
