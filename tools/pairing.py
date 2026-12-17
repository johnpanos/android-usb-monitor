"""The device's half of the pairing handshake (see host/src/auth.rs), for tests."""
import hashlib, hmac, os, struct
P = int("FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3BE39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA051015728E5A8AACAA68FFFFFFFFFFFFFFFF", 16)
sha = lambda *p: hashlib.sha256(b"".join(p)).digest()
mac = lambda k, *p: hmac.new(k, b"".join(p), hashlib.sha256).digest()
pad = lambda n: n.to_bytes(256, "big")
class Refused(Exception): pass

def send(s, t, p=b""): s.sendall(struct.pack("<BH", t, len(p)) + p)
def recv(s):
    def rd(n):
        b = b""
        while len(b) < n:
            c = s.recv(n - len(b))
            if not c: raise EOFError
            b += c
        return b
    t, n = struct.unpack("<BH", rd(3)); return t, rd(n)

def handshake(s, keys, draw, device=b"fake-device-0001", name=b"Test device", log=lambda m: None):
    """keys: dict of saved keys, updated when paired. draw() returns the pattern someone read off the PC."""
    t, hello = recv(s); assert t == 1 and hello[:4] == b"MON2"; pc = hello[4:20]
    mine = bytes([pc in keys]) + device + os.urandom(32) + name; T = hello + mine; send(s, 2, mine); t, p = recv(s)
    if t == 3:
        if hmac.compare_digest(p, mac(keys[pc], b"pc", T)):
            send(s, 5, mac(keys[pc], b"device", T)); t, p = recv(s)
            if t == 6: log("known PC"); return
        else: log("PC sent a wrong proof"); send(s, 4); t, p = recv(s)
    assert t == 4; send(s, 7)
    while True:
        t, p = recv(s)
        if t == 8:
            pattern = draw()
            g = pow(int.from_bytes(b"".join(sha(bytes([i]), b"monitor pair", T, pattern) for i in range(9)), "big"), 2, P)
            x = int.from_bytes(os.urandom(32), "big"); B = pad(pow(g, x, P)); send(s, 9, B)
        elif t == 10: k = sha(T, p, B, pad(pow(int.from_bytes(p, "big"), x, P))); send(s, 11, mac(k, b"device"))
        elif t == 12: log("wrong pattern")
        elif t == 13: raise Refused("cancelled")
        elif t == 6: assert hmac.compare_digest(p, mac(k, b"pc")); keys[pc] = mac(k, b"key"); log("paired"); return
