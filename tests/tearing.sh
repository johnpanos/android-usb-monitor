#!/bin/bash
# Counts torn pictures during the fastest motion there is. Needs a connected device showing the desktop, and ffmpeg.
# Usage: tearing.sh SERIAL [seconds]. Turn "Smooth fast motion" off in the app to see the difference.
# PATTERN=split shows a torn picture every fifth frame, so then this must fail.
S=${1:?serial}; N=${2:-5}; cd "$(dirname "$0")/.."; T=$(mktemp -d); V=/data/local/tmp/tearing.mp4
trap 'kill -9 $W 2>/dev/null; adb -s "$S" shell rm -f $V; rm -rf "$T"' EXIT
# Foldables have two screens: use the one that is on, and make sure it stays the same one
active() { adb -s "$S" shell cmd display get-displays 2>/dev/null | grep -m1 'Display id 0' | grep -oE 'uniqueId "local:[0-9]+' | grep -oE '[0-9]+$'; }
D=$(active)
python3 tools/testpattern.py "${PATTERN:-flash}" 3600 > /dev/null 2>&1 & W=$!; sleep 1.5
adb -s "$S" shell screenrecord ${D:+--display-id "$D"} --size 720x720 --bit-rate 40M --time-limit "$N" $V || exit 2
kill -0 $W 2>/dev/null || { echo "the test window closed too early"; exit 2; }   # else this shows the desktop
[ "$D" = "$(active)" ] || { echo "the active screen changed during the test: run it again"; exit 2; }
adb -s "$S" pull $V "$T/v.mp4" > /dev/null 2>&1
# One column of pixels from the middle of every recorded frame
ffmpeg -v fatal -i "$T/v.mp4" -vf "crop=2:ih:iw/2:0" -fps_mode passthrough -pix_fmt rgb24 -f rawvideo "$T/raw" || exit 2
python3 - "$T/raw" <<'P'
import sys
b = open(sys.argv[1], "rb").read(); n = 720 * 2 * 3; seen = torn = 0; colors = set()
for i in range(n * 10, len(b) - n + 1, n):   # the first frames may still show the window opening
    px = [b[i + y * 6:i + y * 6 + 3] for y in range(720)]
    lit = [y for y in range(720) if max(px[y]) > 10]   # the recording has black bars when the shapes differ
    if not lit: continue
    a, z = lit[0] + 20, lit[-1] - 20; rows = [tuple(v > 127 for v in px[y]) for y in range(a, z)]
    parts = [c for c in set(rows) if rows.count(c) > 6]   # thinner is only the blur between two colors
    seen += 1; torn += len(parts) > 1; colors |= set(parts)
print(f"{seen} pictures, {len(colors)} colors, {torn} torn"); sys.exit(torn > 0 or len(colors) < 6 or seen < 60)
P
