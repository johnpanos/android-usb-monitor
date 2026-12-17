#!/bin/bash
# When nearly everything changes, whole frames are sent. Once the motion stops, every part must be sharp and up to date:
# the result must equal, byte for byte, what a session that never saw the motion shows.
. "$(dirname "$0")/lib.sh"
PHONE_ARGS=--picture; start_phone
picture() { phone picture; sleep 1; grep -ao 'picture: .*' "$T/phone.log" | tail -1; }
run() {
    : > "$T/host.log"; start_host --stats; until_ok 15 has_device; sleep 2
    python3 "$R/tools/testpattern.py" "$1" 12 > "$T/pattern.log" 2>&1 & local p=$!
    sleep 7.2; P=$(picture); sleep 2; P2=$(picture); wait $p; kill $HP; until_ok 10 no_device; sleep 1
}
run freeze; A=$P A2=$P2; N=$(grep -oE '[0-9]+ whole' "$T/host.log" | sort -n | tail -1)
run frozen; B=$P B2=$P2
echo "after motion:  $A (up to $N frames/s)"; echo "without motion: $B"
check "whole frames were sent during motion" [ "${N%% *}" -gt 0 ]
check "everything is sharp afterwards" grep -q '100.0% sharp' <<< "$A"
check "and identical to the same picture without motion" [ "$A" = "${B:-none}" ]
check "a small change afterwards too" [ "$A2" = "${B2:-none}" -a "$A2" != "$A" ]
finish
