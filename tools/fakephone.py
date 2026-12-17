#!/usr/bin/env python3
"""Stands in for the device app, for testing without hardware.
Usage: fakephone.py PORT [--pen] [--picture], then type "WIDTH HEIGHT [DPI]" to change shape, "0 0" to hide the app, "tap X Y" to touch, "leave" to disconnect, "drop" to cut the link.
With --picture it keeps the picture, and "picture" prints how much of it is sharp (4x4) and a checksum.
"pen FLAGS X Y PRESSURE TILTX TILTY" moves the pen (see host/src/pen.rs).
Connect the host with: monitor-host --port PORT. When the PC shows a pattern, type "draw 0 1 2 ..."."""
import os, pathlib, socket, struct, sys, threading, time
import pairing
MAGIC = 0x4e4f4d32
srv = socket.create_server(("127.0.0.1", int(sys.argv[1])))
shape = [1248, 1972, 360]; conn = None; keys = {}; drawn = []; frames = {}; lock = threading.Lock()
def send(b):
    with lock:
        if conn:
            try: conn.sendall(b.ljust(64, b"\0"))
            except OSError: pass
def hello(): send(struct.pack("<8I", MAGIC, 1, shape[0], shape[1], 120, shape[2], 1, "--pen" in sys.argv))
blocks = sharp = None
def keep(w, h, bs, rects, data):
    global blocks, sharp
    import numpy as np
    if blocks is None or blocks.shape[:2] != (h // 4 + 8, w // 4 + 8): blocks = np.zeros((h // 4 + 8, w // 4 + 8, 16), np.uint8); sharp = np.zeros(blocks.shape[:2], bool)
    for i in range(0, len(rects), 16):
        x, y, rw, rh, off = struct.unpack_from("<4HI", rects, i); to = np.s_[y // 4:(y + rh) // 4, x // 4:(x + rw) // 4]; sharp[to] = bs == 4
        if bs == 4: part = np.frombuffer(data, np.uint8, rw * rh, off).reshape(rh // 4, rw // 4, 16); t = blocks[to]; t[:] = part[:t.shape[0], :t.shape[1]]
def show():
    import hashlib
    a = np_visible(sharp); print(f"picture: {a.mean() * 100:.1f}% sharp, {hashlib.sha1(np_visible(blocks).tobytes()).hexdigest()}", flush=True)
def np_visible(a): return a[:shape[1] // 4, :shape[0] // 4]
def cmds():
    for l in sys.stdin:
        w = l.split()
        if w and w[0] == "tap":
            x, y = map(float, w[1:3]); send(struct.pack("<4I2f", MAGIC, 4, 0, 0, x, y)); time.sleep(.05); send(struct.pack("<4I", MAGIC, 4, 2, 0))
        elif w and w[0] == "draw": drawn.append(bytes(map(int, w[1:])))
        elif w and w[0] == "pen": send(struct.pack("<3I5f", MAGIC, 6, int(w[1]), *map(float, w[2:])))
        elif w and w[0] == "picture": show()
        elif w and w[0] == "leave": send(struct.pack("<2I", MAGIC, 5))
        elif w and w[0] == "drop": conn and conn.shutdown(socket.SHUT_RDWR)
        elif w: shape[:len(w)] = map(int, w); hello()
        print("frames by size:", frames, flush=True)
threading.Thread(target=cmds, daemon=True).start()
def rd(n):
    b = bytearray()
    while len(b) < n:
        c = conn.recv(n - len(b))
        if not c: raise EOFError
        b += c
    return b
while True:
    c, _ = srv.accept()
    def draw():
        # A test can also leave the pattern in a file, as tests/monitor-pair does
        f = os.environ.get("PATTERN_FILE")
        while not drawn and not (f and os.path.exists(f)): time.sleep(.05)
        if drawn: return drawn.pop(0)
        p = bytes(map(int, pathlib.Path(f).read_text().split())); os.remove(f); return p
    try:
        pairing.handshake(c, keys, draw, log=lambda m: print(m, flush=True)); conn = c; print("host connected", flush=True)
        hello()
        while True:
            h = rd(64); magic, ty, seq, n, w, hh, bs, nr = struct.unpack_from("<8I", h); t, = struct.unpack_from("<q", h, 32); t0 = time.monotonic_ns()
            assert magic == MAGIC
            if ty == 2: send(struct.pack("<4I2q", MAGIC, 3, 0, 0, t, t0)); continue
            if ty == 3: continue
            body = rd(nr * 16 + n); "--picture" in sys.argv and keep(w, hh, bs, body[:nr * 16], body[nr * 16:]); frames[f"{w}x{hh}"] = frames.get(f"{w}x{hh}", 0) + 1; t1 = time.monotonic_ns()
            send(struct.pack("<4I4q", MAGIC, 2, seq, 0, t, t0, t1, t1))
    except (EOFError, OSError, pairing.Refused): c.close(); conn = None; print("host disconnected", flush=True)
