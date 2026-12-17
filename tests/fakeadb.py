"""Stands in for the adb server: one USB device exists while the file $T/plugged does. Its app is tools/fakephone.py on port 9931."""
import socket, threading, os, time
up=lambda: os.path.exists(os.environ["T"]+"/plugged")
def blk(t): return f"{len(t):04x}{t}".encode()
def serve(c):
    def req():
        n=c.recv(4,socket.MSG_WAITALL); return c.recv(int(n,16),socket.MSG_WAITALL).decode() if n else ""
    r=req()
    if r=="host:track-devices-l":
        c.sendall(b"OKAY"); last=None
        while True:
            t="FAKE1                  device usb:4-1 product:x model:y device:z transport_id:3\nFAKEWIFI               device product:x transport_id:4\n" if up() else ""
            if t!=last:
                try: c.sendall(blk(t))
                except OSError: return
                last=t
            time.sleep(.2)
    if not up(): c.sendall(b"FAIL"+blk("device 'FAKE1' not found")); return c.close()
    c.sendall(b"OKAY"); assert req()=="localabstract:monitor"
    p=socket.create_connection(("127.0.0.1",9931)); c.sendall(b"OKAY")
    def pump(a,b):
        try:
            while d:=a.recv(65536): b.sendall(d)
        except OSError: pass
        for x in (a,b):
            try: x.shutdown(2)
            except OSError: pass
    threading.Thread(target=pump,args=(c,p),daemon=True).start(); threading.Thread(target=pump,args=(p,c),daemon=True).start()
    while up(): time.sleep(.1)
    for x in (c,p):
        try: x.shutdown(2)
        except OSError: pass
s=socket.create_server(("127.0.0.1",int(os.environ["ANDROID_ADB_SERVER_PORT"])))
while True: threading.Thread(target=serve,args=(s.accept()[0],),daemon=True).start()
