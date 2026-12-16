// Usage: monitor-host [--port 9918] [--scale S]
// Phone side must be reachable: adb forward tcp:9918 localabstract:monitor
mod enc;
use enc::{grid, Enc, Frame, BS};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::{atomic::{AtomicU64, Ordering::Relaxed}, mpsc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zbus::{blocking::{Connection, Proxy}, zvariant::{OwnedObjectPath, Value}};

const MAGIC: u32 = 0x4e4f4d32;
const FRAME: u32 = 1; const PING: u32 = 2;                                 // to phone
const HELLO: u32 = 1; const ACK: u32 = 2; const PONG: u32 = 3; const TOUCH: u32 = 4;  // from phone
const MAX_INFLIGHT: u32 = 2;
/// Above this many changed bytes a frame goes out in 6x6 and is sharpened to 4x4 afterwards.
const BUDGET: usize = 1_000_000;
const SETTLE: Duration = Duration::from_millis(30);

#[repr(C)] struct Desc { id: u64, fd: i32, w: u32, h: u32, stride: u32, offset: u32, modifier: u64, pts: i64 }
extern "C" {
    fn cap_start(node: u32, w: u32, h: u32, hz: u32, scale: f64, f: extern "C" fn(*const Desc), g: extern "C" fn(u64), s: extern "C" fn(f64)) -> i32;
    fn cap_resize(w: u32, h: u32, hz: u32, scale: f64);
    fn cap_release(id: u64);
}

#[derive(Clone, Copy, PartialEq, Debug)] struct Mode { w: u32, h: u32, hz: u32, dpi: u32 }
#[derive(Default)] struct Shared { pending: Option<Frame>, inflight: u32, hello: Option<Mode>, closed: bool, captured: u32,
    offset: Option<i64>, rtts: Vec<(i64, i64)>, lat: Vec<f64>, draw: Vec<f64>, read: Vec<f64> }
static S: Mutex<Option<Shared>> = Mutex::new(None);
static CV: Condvar = Condvar::new();
static ENC: OnceLock<Mutex<Enc>> = OnceLock::new();
static SCALE: AtomicU64 = AtomicU64::new(0);

fn with<T>(f: impl FnOnce(&mut Shared) -> T) -> T { let r = f(S.lock().unwrap().get_or_insert_default()); CV.notify_all(); r }
fn now() -> i64 { let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 }; unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) }; t.tv_sec * 1_000_000_000 + t.tv_nsec }

extern "C" fn on_frame(d: *const Desc) {
    let d = unsafe { &*d };
    let fd: OwnedFd = unsafe { BorrowedFd::borrow_raw(d.fd) }.try_clone_to_owned().unwrap();
    let f = Frame { id: d.id, fd, w: d.w, h: d.h, stride: d.stride, offset: d.offset, modifier: d.modifier, pts: d.pts };
    if let Some(old) = with(|s| { s.captured += 1; s.pending.replace(f) }) { unsafe { cap_release(old.id) } }
}
extern "C" fn on_gone(id: u64) {
    with(|s| if s.pending.as_ref().is_some_and(|f| f.id == id) { s.pending = None });
    ENC.get().unwrap().lock().unwrap().forget(id);
}
extern "C" fn on_scale(s: f64) { if f64::from_bits(SCALE.swap(s.to_bits(), Relaxed)) != s { eprintln!("GNOME scale {s}"); } }

/// Creates the virtual monitor. Returns its PipeWire node and a channel for touch events.
fn gnome() -> zbus::Result<(u32, mpsc::Sender<[u32; 4]>)> {
    let c = Connection::session()?;
    let (rd, sc) = ("org.gnome.Mutter.RemoteDesktop", "org.gnome.Mutter.ScreenCast");
    let rp: OwnedObjectPath = Proxy::new(&c, rd, "/org/gnome/Mutter/RemoteDesktop", rd)?.call("CreateSession", &())?;
    let rs = Proxy::new(&c, rd, rp, "org.gnome.Mutter.RemoteDesktop.Session")?;
    let id: String = rs.get_property("SessionId")?;
    let p = HashMap::from([("remote-desktop-session-id", Value::from(id))]);
    let sp: OwnedObjectPath = Proxy::new(&c, sc, "/org/gnome/Mutter/ScreenCast", sc)?.call("CreateSession", &(p,))?;
    let ss = Proxy::new(&c, sc, sp, "org.gnome.Mutter.ScreenCast.Session")?;
    let p = HashMap::from([("cursor-mode", Value::from(1u32)), ("is-platform", Value::from(true))]);
    let stp: OwnedObjectPath = ss.call("RecordVirtual", &(p,))?;
    let st = Proxy::new(&c, sc, stp.clone(), "org.gnome.Mutter.ScreenCast.Stream")?;
    let mut sig = st.receive_signal("PipeWireStreamAdded")?;
    rs.call::<_, _, ()>("Start", &())?;
    let node: u32 = sig.next().expect("no stream").body().deserialize()?;
    let (tx, rx) = mpsc::channel::<[u32; 4]>();
    std::thread::spawn(move || for [act, slot, x, y] in rx {
        let k = f64::from_bits(SCALE.load(Relaxed)).max(0.1);
        let (x, y) = (f32::from_bits(x) as f64 / k, f32::from_bits(y) as f64 / k);
        let r = match act {
            0 => rs.call_noreply("NotifyTouchDown", &(stp.as_str(), slot, x, y)),
            1 => rs.call_noreply("NotifyTouchMotion", &(stp.as_str(), slot, x, y)),
            _ => rs.call_noreply("NotifyTouchUp", &(slot,)),
        };
        if let Err(e) = r { eprintln!("touch: {e}"); }
    });
    Ok((node, tx))
}

fn reader(mut s: TcpStream, touch: OnceLock<mpsc::Sender<[u32; 4]>>, rx: mpsc::Receiver<mpsc::Sender<[u32; 4]>>) {
    let mut b = [0u8; 64];
    while s.read_exact(&mut b).is_ok() {
        let u = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        let q = |i: usize| i64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
        if u(0) != MAGIC { break }
        match u(1) {
            HELLO => { let m = Mode { w: u(2), h: u(3), hz: u(4), dpi: u(5) }; println!("phone: {m:?}"); with(|s| s.hello = Some(m)) }
            ACK => with(|s| { s.inflight = s.inflight.saturating_sub(1);
                let (pts, recv, read, done) = (q(2), q(3), q(4), q(5));
                if let (Some(o), true) = (s.offset, pts > 0 && done > 0) { s.lat.push((done - o - pts) as f64 / 1e6); s.read.push((read - recv) as f64 / 1e6); s.draw.push((done - read) as f64 / 1e6); } }),
            PONG => with(|s| { let (t0, t) = (q(2), now()); s.rtts.push((t - t0, q(3) - (t0 + t) / 2)); if s.rtts.len() > 40 { s.rtts.remove(0); }
                s.offset = s.rtts.iter().min().map(|x| x.1); }),
            TOUCH => { if touch.get().is_none() { if let Ok(t) = rx.try_recv() { let _ = touch.set(t); } }
                if let Some(t) = touch.get() { let _ = t.send([u(2), u(3), u(4), u(5)]); } }
            _ => {}
        }
    }
    with(|s| s.closed = true);
}

/// Covers the set tiles with rectangles: horizontal runs, merged downwards when identical.
fn rects(set: &[bool], gx: usize) -> Vec<[usize; 4]> {
    let mut out: Vec<[usize; 4]> = vec![]; let mut open: Vec<usize> = vec![];
    for (y, row) in set.chunks(gx).enumerate() {
        let mut next = vec![]; let mut x = 0;
        while x < gx {
            if !row[x] { x += 1; continue }
            let x0 = x; while x < gx && row[x] { x += 1 }
            let i = open.iter().copied().find(|&i| out[i][0] == x0 && out[i][2] == x - x0);
            let i = i.unwrap_or_else(|| { out.push([x0, y, x - x0, 0]); out.len() - 1 });
            out[i][3] += 1; next.push(i);
        }
        open = next;
    }
    out
}

fn message(e: &Enc, k: usize, set: &[bool], m: (u32, u32), seq: u32, pts: i64) -> Vec<u8> {
    let gx = grid(m.0, m.1, k).0 as usize; let (r, t, px) = (rects(set, gx), e.tiles(k), BS[k] * 8);
    let n: usize = r.iter().map(|r| r[2] * r[3] * 1024).sum();
    let mut v = Vec::with_capacity(64 + r.len() * 16 + n);
    for x in [MAGIC, FRAME, seq, n as u32, m.0, m.1, BS[k], r.len() as u32] { v.extend(x.to_le_bytes()); }
    v.extend(pts.to_le_bytes()); v.resize(64, 0);
    let mut off = 0u32;
    for q in &r { for x in q { v.extend((*x as u32 * px).to_le_bytes()[..2].iter()); } v.extend(off.to_le_bytes()); v.extend([0; 4]); off += (q[2] * q[3] * 1024) as u32; }
    // Tiles are stored one after another; the phone wants each rectangle row by row
    for q in &r { for ty in q[1]..q[1] + q[3] { for row in 0..8 { for tx in q[0]..q[0] + q[2] { v.extend(&t[ty * gx + tx][row * 128..row * 128 + 128]); } } } }
    v
}

fn pct(v: &mut [f64], q: f64) -> f64 { if v.is_empty() { return 0.0 } v.sort_by(|a, b| a.total_cmp(b)); v[((v.len() - 1) as f64 * q) as usize] }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let opt = |n: &str| a.iter().position(|x| x == n).map(|i| a[i + 1].clone());
    let port: u16 = opt("--port").map_or(9918, |p| p.parse().unwrap());
    let scale_opt: Option<f64> = opt("--scale").map(|s| s.parse().unwrap());
    // Android density 160 is a 1x phone UI; desktop widgets read well at about 180 per 1x
    let scale = |m: &Mode| scale_opt.unwrap_or(((m.dpi as f64 / 180.0) * 4.0).round().max(4.0) / 4.0);
    let _ = ENC.set(Mutex::new(Enc::new())); with(|_| ());
    let mut cur: Option<Mode> = None; let mut stale: Vec<bool> = vec![]; let mut size = (0, 0); let mut seq = 0u32;
    let mut touch_tx: Option<mpsc::Sender<[u32; 4]>> = None;

    loop {
        // (Re)connect. adb accepts even when the app is not running, so wait for its hello.
        let mut s = loop { match TcpStream::connect(("127.0.0.1", port)) {
            Ok(s) => {
                s.set_nodelay(true).unwrap(); with(|s| { s.closed = false; s.hello = None; s.inflight = 0; s.rtts.clear(); s.offset = None; });
                let (tx, rx) = mpsc::channel(); if let Some(t) = &touch_tx { tx.send(t.clone()).unwrap(); }
                let r = s.try_clone().unwrap(); std::thread::spawn(move || reader(r, OnceLock::new(), rx));
                let g = S.lock().unwrap();
                let (g, _) = CV.wait_timeout_while(g, Duration::from_secs(2), |s| { let s = s.as_ref().unwrap(); s.hello.is_none() && !s.closed }).unwrap();
                let s2 = g.as_ref().unwrap(); if s2.hello.is_some() && !s2.closed { drop(g); CONNTX.lock().unwrap().replace(tx); break s }
                drop(g); let _ = s.shutdown(std::net::Shutdown::Both); std::thread::sleep(Duration::from_millis(300));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        } };
        println!("connected");
        let (mut ping, mut report, mut motion) = (Instant::now(), Instant::now(), Instant::now() - SETTLE);
        let (mut sent, mut bytes, mut coarse, mut dt, mut et) = (0u32, 0usize, 0u32, 0usize, vec![]);
        loop {
            let any_stale = stale.iter().any(|&x| x);
            let g = S.lock().unwrap();
            let (mut g, _) = CV.wait_timeout_while(g, Duration::from_millis(if any_stale { 4 } else { 100 }), |s| { let s = s.as_ref().unwrap();
                !s.closed && s.hello.is_none() && !(s.pending.is_some() && s.inflight < MAX_INFLIGHT) }).unwrap();
            let sh = g.as_mut().unwrap();
            if sh.closed { break }
            let hello = sh.hello.take();
            let idle = sh.inflight == 0;
            let f = if sh.inflight < MAX_INFLIGHT { sh.pending.take() } else { None };
            drop(g);

            if let Some(m) = hello {
                if cur.is_none() {
                    let (node, tx) = gnome().expect("GNOME remote desktop API");
                    touch_tx = Some(tx);
                    assert!(unsafe { cap_start(node, m.w, m.h, m.hz, scale(&m), on_frame, on_gone, on_scale) } >= 0, "pipewire");
                } else if cur != Some(m) { unsafe { cap_resize(m.w, m.h, m.hz, scale(&m)) } }
                if let (Some(t), Some(c)) = (&touch_tx, CONNTX.lock().unwrap().as_ref()) { let _ = c.send(t.clone()); }
                cur = Some(m); stale.fill(true);   // a new surface starts out black
            }
            let m = cur.unwrap();
            let mut msgs = vec![];
            if let Some(f) = f {
                let t = Instant::now();
                let mut e = ENC.get().unwrap().lock().unwrap();
                if e.ensure_size(f.w, f.h) { size = (f.w, f.h); let g = grid(f.w, f.h, 0); stale = vec![true; (g.0 * g.1) as usize]; }
                e.encode(&f, 0);
                let mut d = vec![false; stale.len()]; let n = e.take_dirty(&mut d); dt += n;
                for (a, b) in stale.iter_mut().zip(&d) { *a |= *b; }
                if n * 1024 > BUDGET {
                    motion = Instant::now(); coarse += 1;
                    e.encode(&f, 1);
                    let ((gx, _), (cx, cy)) = (grid(f.w, f.h, 0), grid(f.w, f.h, 1));
                    let mut c = vec![false; (cx * cy) as usize];
                    for (i, _) in d.iter().enumerate().filter(|x| *x.1) {
                        let (x, y) = (i as u32 % gx * 32, i as u32 / gx * 32);
                        for yy in [y / 48, ((y + 31) / 48).min(cy - 1)] { for xx in [x / 48, ((x + 31) / 48).min(cx - 1)] { c[(yy * cx + xx) as usize] = true; } }
                    }
                    if (f.w, f.h) == (m.w, m.h) { msgs.push(message(&e, 1, &c, size, seq, f.pts)); }
                } else if n > 0 && (f.w, f.h) == (m.w, m.h) {
                    for (a, b) in stale.iter_mut().zip(&d) { if *b { *a = false } }
                    msgs.push(message(&e, 0, &d, size, seq, f.pts));
                }
                drop(e); unsafe { cap_release(f.id) }
                et.push(t.elapsed().as_secs_f64() * 1e3);
            } else if any_stale && idle && motion.elapsed() > SETTLE && size == (m.w, m.h) {
                // Picture has settled: replace coarse tiles with sharp ones, a budget at a time
                let mut left = BUDGET / 1024;
                let d: Vec<bool> = stale.iter_mut().map(|x| { let y = *x && left > 0; if y { left -= 1; *x = false } y }).collect();
                msgs.push(message(&ENC.get().unwrap().lock().unwrap(), 0, &d, size, seq, 0));
            }
            if ping.elapsed() > Duration::from_millis(250) {
                ping = Instant::now(); let mut v = vec![];
                for x in [MAGIC, PING, 0, 0, 0, 0, 0, 0] { v.extend(x.to_le_bytes()); }
                v.extend(now().to_le_bytes()); v.resize(64, 0); if s.write_all(&v).is_err() { break }
            }
            for v in msgs { with(|s| s.inflight += 1); seq += 1; sent += 1; bytes += v.len(); if s.write_all(&v).is_err() { break } }
            if report.elapsed() > Duration::from_secs(1) {
                let el = report.elapsed().as_secs_f64(); report = Instant::now();
                let (mut l, mut dr, mut rd, cap) = with(|s| (std::mem::take(&mut s.lat), std::mem::take(&mut s.draw), std::mem::take(&mut s.read), std::mem::take(&mut s.captured)));
                if sent > 0 { println!("{}x{} captured {:.0}/s sent {:.0}/s ({coarse} coarse) {:.0} MB/s, {} tiles/frame | encode {:.2} (p99 {:.2}) | transfer {:.2} draw {:.2} | GNOME frame -> drawn on phone {:.2} (p99 {:.2}) ms",
                    size.0, size.1, cap as f64 / el, sent as f64 / el, bytes as f64 / 1e6 / el, dt / et.len().max(1), pct(&mut et, 0.5), pct(&mut et, 0.99), pct(&mut rd, 0.5), pct(&mut dr, 0.5), pct(&mut l, 0.5), pct(&mut l, 0.99)); }
                (sent, bytes, coarse, dt) = (0, 0, 0, 0); et.clear();
            }
        }
        println!("disconnected");
    }
}
static CONNTX: Mutex<Option<mpsc::Sender<mpsc::Sender<[u32; 4]>>>> = Mutex::new(None);
