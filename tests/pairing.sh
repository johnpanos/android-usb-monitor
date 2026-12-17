#!/bin/bash
# Pairing is needed exactly once, and nothing without the key gets a monitor.
. "$(dirname "$0")/lib.sh"
opened() { [ "$(wc -c < "$T/windows-opened" 2>/dev/null || echo 0)" = "$1" ]; }
touch "$T/wrong-first"; start_phone; start_host --grace 2
check "pairs, after one wrong pattern" until_ok 25 has_device
check "the wrong pattern was refused" grep -q "wrong pattern" "$T/host.log"
check "one window opened" opened 1
phone drop; sleep 4; check "reconnects without asking" has_device
rm "$T/plugged"; until_ok 10 no_device; touch "$T/plugged"; check "replugged: connects without asking" until_ok 15 has_device
kill $HP; until_ok 10 no_device; start_host --grace 2; check "PC side restarted: connects without asking" until_ok 15 has_device
check "still only one window opened" opened 1
K=$(find "$T/data/monitor-host" -type f ! -name pc-id); check "key file is private" [ "$(stat -c %a "$K")" = 600 ]
kill $HP; until_ok 10 no_device
python3 - "$R/tools" "$HOST" "$T" <<'P' || FAILED=1
import os, socket, subprocess, sys, time
sys.path.insert(0, sys.argv[1]); import pairing
host, t = sys.argv[2:4]; D = b"fake-device-0001"; ok = True
def attempt(what, act, env={}, secs=6):
    """Runs a host against an impostor. It must never be sent anything but handshake messages, and never be accepted."""
    global ok
    s = socket.create_server(("127.0.0.1", 0)); s.settimeout(8); before = set(os.listdir(t + "/data/monitor-host"))
    p = subprocess.Popen([host, "--port", str(s.getsockname()[1])], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env={**os.environ, **env}); c, _ = s.accept(); c.settimeout(secs); got = b""
    try:
        act(c)
        while b := c.recv(4096): got += b
    except (OSError, EOFError, AssertionError, pairing.Refused): pass
    p.kill(); out = p.stdout.read().decode()
    good = "app connected" not in out and b"2MON" not in got and set(os.listdir(t + "/data/monitor-host")) == before
    ok &= good; print(("PASS  " if good else "FAIL  ") + what); good or print(out, got[:80])
def claim(c):     # says it knows the PC, without having the key
    pc = pairing.recv(c)[1][4:20]; raise_after = {pc: os.urandom(32)}
    pairing.send(c, 2, b"\1" + D + os.urandom(32) + b"Impostor"); pairing.recv(c); pairing.send(c, 5, os.urandom(32)); pairing.recv(c)
    hello = __import__("struct").pack("<8I", 0x4e4f4d32, 1, 1000, 1000, 60, 360, 1, 0).ljust(64, b"\0"); c.sendall(hello)
def guess(c): pairing.handshake(c, {}, lambda: bytes([0, 1, 2, 5, 8, 7]), device=b"impostor-device1")
def zero(c):      # a key share of 1 would make the key predictable
    pairing.recv(c); pairing.send(c, 2, b"\0" + D + os.urandom(32)); pairing.recv(c); pairing.send(c, 7); pairing.recv(c); pairing.send(c, 9, pairing.pad(1))
def old(c): c.sendall(__import__("struct").pack("<8I", 0x4e4f4d32, 1, 1000, 1000, 60, 360, 0, 0).ljust(64, b"\0"))
attempt("impostor without the key is refused", claim)
attempt("impostor guessing patterns is refused", guess)
attempt("predictable key share is refused", zero)
attempt("app without the handshake is refused", old)
sys.exit(not ok)
P
finish
