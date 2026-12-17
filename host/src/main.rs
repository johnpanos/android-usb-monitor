// Usage: monitor-host [--scale S] [--grace SECONDS] [--stats]
// Watches for USB devices. While the app is open on one, that device is a GNOME monitor.
// One child process (--device SERIAL) serves each device. --port N serves tools/fakephone.py instead.
mod adb;
mod auth;
mod enc;
mod pen;
use enc::{grid, Enc, Frame, BS};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{exit, Child, Command};
use std::sync::{atomic::{AtomicU64, Ordering::Relaxed}, mpsc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zbus::{blocking::{Connection, Proxy}, zvariant::{OwnedObjectPath, Value}};

const MAGIC: u32 = 0x4e4f4d32;
const FRAME: u32 = 1; const PING: u32 = 2; const STATS: u32 = 3;                                 // to phone
const HELLO: u32 = 1; const ACK: u32 = 2; const PONG: u32 = 3; const TOUCH: u32 = 4; const LEAVE: u32 = 5; const PEN: u32 = 6;  // from phone
const MAX_INFLIGHT: u32 = 2;
/// Above this many changed bytes a frame goes out in 6x6 and is sharpened to 4x4 afterwards.
const BUDGET: usize = 1_000_000;
/// When this much of the picture changes in several frames in a row (video, games), whole frames are sent: no search for
/// the sharp tiles that changed, and one upload on the device. With less, the unchanged part would only fill the cable.
const WHOLE: f64 = 0.9; const WHOLE_END: f64 = 0.75; const WHOLE_FRAMES: u32 = 3;
/// Pauses between the frames of a video are not the end of it.
const WHOLE_SETTLE: Duration = Duration::from_millis(100);
/// Clock-offset samples needed before latency figures are trusted.
const WARMUP: usize = 10;
const SETTLE: Duration = Duration::from_millis(30);

#[repr(C)] struct Desc { id: u64, fd: i32, w: u32, h: u32, stride: u32, offset: u32, modifier: u64, pts: i64 }
extern "C" {
    fn cap_start(node: u32, w: u32, h: u32, hz: u32, scale: f64, f: extern "C" fn(*const Desc), g: extern "C" fn(u64), s: extern "C" fn(f64)) -> i32;
    fn cap_resize(w: u32, h: u32, hz: u32, scale: f64);
    fn cap_release(id: u64);
}

#[derive(Clone, Copy, PartialEq, Debug)] struct Mode { w: u32, h: u32, hz: u32, dpi: u32, version: u32, pen: bool }
#[derive(Default)] struct Shared { pending: Option<Frame>, held: Option<Frame>, inflight: u32, hello: Option<Mode>, closed: bool, leave: bool, captured: u32,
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
    with(|s| if s.pending.as_ref().is_some_and(|f| f.id == id) { s.pending = None } else if s.held.as_ref().is_some_and(|f| f.id == id) { s.held = None });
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

/// Serves pen events once the monitor exists. Lives as long as the process: the tablet goes when the monitor does.
fn start_pen(name: String, before: Vec<(String, String)>) {
    std::thread::spawn(move || {
        let r = pen::new_monitor(&before).map_err(|e| e.to_string()).and_then(|m| m.ok_or("no monitor".into())).and_then(|(v, s)| pen::Pen::new(&v, &s).map_err(|e| format!("/dev/uinput: {e}")));
        let mut p = match r { Ok(p) => p, Err(e) => return eprintln!("{name}: the pen works as a finger, without pressure ({e})") };
        let (tx, rx) = mpsc::channel(); PENTX.lock().unwrap().replace(tx); println!("{name}: pen ready");
        for (flags, v) in rx { if let Err(e) = p.event(flags, v) { eprintln!("pen: {e}"); } }
    });
}

fn reader(mut s: TcpStream, touch: OnceLock<mpsc::Sender<[u32; 4]>>, rx: mpsc::Receiver<mpsc::Sender<[u32; 4]>>) {
    let mut b = [0u8; 64]; let mut size = (0.0, 0.0); let mut pen_down = false;
    while s.read_exact(&mut b).is_ok() {
        let u = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        let q = |i: usize| i64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
        if u(0) != MAGIC { break }
        let tap = |t: [u32; 4]| { if touch.get().is_none() { if let Ok(t) = rx.try_recv() { let _ = touch.set(t); } } if let Some(x) = touch.get() { let _ = x.send(t); } };
        match u(1) {
            HELLO => { let m = Mode { w: u(2), h: u(3), hz: u(4), dpi: u(5), version: u(6), pen: u(7) & 1 != 0 };
                size = (m.w as f32, m.h as f32); with(|s| s.hello = Some(m)) }
            LEAVE => with(|s| s.leave = true),
            ACK => with(|s| { s.inflight = s.inflight.saturating_sub(1);
                let (pts, recv, read, done) = (q(2), q(3), q(4), q(5));
                if let (Some(o), true) = (s.offset, pts > 0 && done > 0 && s.rtts.len() >= WARMUP) { s.lat.push((done - o - pts) as f64 / 1e6); s.read.push((read - recv) as f64 / 1e6); s.draw.push((done - read) as f64 / 1e6); } }),
            PONG => with(|s| { let (t0, t) = (q(2), now()); s.rtts.push((t - t0, q(3) - (t0 + t) / 2)); if s.rtts.len() > 40 { s.rtts.remove(0); }
                s.offset = s.rtts.iter().min().map(|x| x.1); }),
            TOUCH => tap([u(2), u(3), u(4), u(5)]),
            PEN => { let f = |i| f32::from_bits(u(i)); let down = u(2) & pen::DOWN != 0;
                let sent = PENTX.lock().unwrap().as_ref().is_some_and(|t| t.send((u(2), [f(3), f(4), f(5), f(6), f(7)])).is_ok());
                // Without a virtual tablet the pen still works as a finger
                if !sent && (down || pen_down) { tap([if !down { 2 } else if pen_down { 1 } else { 0 }, 15, (f(3) * size.0).to_bits(), (f(4) * size.1).to_bits()]); }
                pen_down = !sent && down; }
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

fn whole_header(e: &Enc, m: (u32, u32), seq: u32, pts: i64) -> Vec<u8> {
    let (gx, gy) = grid(m.0, m.1, 1); let mut v = vec![];
    for x in [MAGIC, FRAME, seq, e.whole().len() as u32, m.0, m.1, BS[1], 1] { v.extend(x.to_le_bytes()); }
    v.extend(pts.to_le_bytes()); v.resize(64, 0);
    for x in [0, 0, gx * 48, gy * 48] { v.extend((x as u16).to_le_bytes()); }
    v.resize(80, 0); v
}
/// Ends whole-frame mode: brings the sharp tiles, which it skipped, up to the last frame that was sent.
/// Returns false when that frame no longer exists.
fn catch_up(e: &mut Enc, tiles: usize) -> bool {
    let Some(f) = with(|s| s.held.take()) else { return false };
    e.encode(&f, 0); e.take_dirty(&mut vec![false; tiles]); unsafe { cap_release(f.id) } true
}

fn pct(v: &mut [f64], q: f64) -> f64 { if v.is_empty() { return 0.0 } v.sort_by(|a, b| a.total_cmp(b)); v[((v.len() - 1) as f64 * q) as usize] }

/// Keeps one child per attached device. Unplugging ends it, and the monitor with it.
fn watch(args: &[String]) -> ! {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or("/tmp".into());
    let lock = std::fs::File::create(format!("{dir}/monitor-host.lock")).expect("lock file");
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 { eprintln!("monitor-host is already running"); exit(1) }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || loop {
        // When the adb server itself goes away nothing was unplugged: the last list stands until there is a new one
        let e = adb::track(|l| { let _ = tx.send(l); });
        if e.kind() == std::io::ErrorKind::ConnectionRefused {
            if let Err(e) = Command::new("adb").arg("start-server").status() { eprintln!("cannot run adb: {e}"); }
        }
        std::thread::sleep(Duration::from_secs(2));
    });
    println!("watching for USB devices");
    let mut attached: Vec<String> = vec![];
    let mut kids: HashMap<String, (Option<Child>, Instant)> = HashMap::new();
    loop {
        if let Ok(l) = rx.recv_timeout(Duration::from_secs(1)) {
            for d in l.iter().filter(|d| !attached.contains(d)) { println!("{d}: attached"); }
            for d in attached.iter().filter(|d| !l.contains(d)) { println!("{d}: unplugged"); if let Some((Some(c), _)) = kids.get_mut(d) { let _ = c.kill(); } }
            attached = l;
        }
        for k in kids.values_mut() { if k.0.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) { *k = (None, Instant::now()); } }
        for d in &attached {
            let idle = kids.get(d).is_none_or(|k| k.0.is_none() && k.1.elapsed() > Duration::from_secs(2));
            if !idle { continue }
            let mut c = Command::new("/proc/self/exe");
            c.arg0("monitor-host").args(args).args(["--device", d]);
            unsafe { c.pre_exec(|| { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM); Ok(()) }); }
            match c.spawn() { Ok(c) => { kids.insert(d.clone(), (Some(c), Instant::now())); } Err(e) => eprintln!("{d}: {e}") }
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let opt = |n: &str| a.iter().position(|x| x == n).and_then(|i| a.get(i + 1).cloned());
    let port: Option<u16> = opt("--port").map(|p| p.parse().expect("--port"));
    let device = opt("--device");
    if port.is_none() && device.is_none() { watch(&a[1..]) }
    let mut name = device.clone().unwrap_or("test".into());
    let scale_opt: Option<f64> = opt("--scale").map(|s| s.parse().expect("--scale"));
    let grace = Duration::from_secs(opt("--grace").map_or(60, |s| s.parse().expect("--grace")));
    let stats = a.iter().any(|x| x == "--stats");
    // Android density 160 is a 1x phone UI; desktop widgets read well at about 180 per 1x
    let scale = |m: &Mode| scale_opt.unwrap_or(((m.dpi as f64 / 180.0) * 4.0).round().max(4.0) / 4.0);
    let _ = ENC.set(Mutex::new(Enc::new())); with(|_| ());
    let mut cur: Option<Mode> = None; let mut stale: Vec<bool> = vec![]; let mut size = (0, 0); let mut seq = 0u32;
    let (mut whole, mut streak, mut all_changed) = (false, 0u32, false);
    let mut touch_tx: Option<mpsc::Sender<[u32; 4]>> = None;
    // Since when nothing is showing the monitor (app closed or in the background, screen locked).
    // It is kept for a while, so that a glance at something else does not rearrange the desktop.
    let mut lost = Some(Instant::now());
    let expire = |name: &str, cur: &Option<Mode>, lost: &Option<Instant>| if cur.is_some() && lost.is_some_and(|t| t.elapsed() > grace) {
        println!("{name}: not in use for {} s, removing the monitor", grace.as_secs()); exit(0) };

    loop {
        // (Re)connect. The app says hello straight away, with size 0x0 while it has nothing on screen.
        let mut s = loop {
            let shown = name.clone();
            expire(&name, &cur, &lost);
            let c = match (&device, port) { (Some(d), _) => adb::open_app(d), (_, Some(p)) => TcpStream::connect(("127.0.0.1", p)), _ => unreachable!() };
            match c {
                Ok(mut s) => {
                    s.set_nodelay(true).unwrap();
                    match auth::handshake(&mut s, || expire(&shown, &cur, &lost)) {
                        Ok(n) => if !n.is_empty() { name = n },
                        Err(e) => {
                            // adb accepts and then hangs up when nothing is listening yet
                            if e.kind() != std::io::ErrorKind::UnexpectedEof { eprintln!("{name}: {e}"); }
                            std::thread::sleep(Duration::from_secs(1)); continue
                        }
                    } with(|s| { s.closed = false; s.hello = None; s.inflight = 0; s.rtts.clear(); s.offset = None; });
                    let (tx, rx) = mpsc::channel(); if let Some(t) = &touch_tx { tx.send(t.clone()).unwrap(); }
                    let r = s.try_clone().unwrap(); std::thread::spawn(move || reader(r, OnceLock::new(), rx));
                    CONNTX.lock().unwrap().replace(tx); break s
                }
                // Unplugged
                Err(e) if e.to_string().contains("not found") => exit(0),
                Err(_) => std::thread::sleep(Duration::from_secs(1)),
            }
        };
        println!("{name}: app connected");
        let (mut ping, mut report, mut motion) = (Instant::now(), Instant::now(), Instant::now() - SETTLE);
        let (mut sent, mut bytes, mut coarse, mut wholes, mut dt, mut et) = (0u32, 0usize, 0u32, 0u32, 0usize, vec![]);
        loop {
            expire(&name, &cur, &lost);
            let hidden = lost.is_some();
            let any_stale = !hidden && stale.iter().any(|&x| x);
            let g = S.lock().unwrap();
            let (mut g, _) = CV.wait_timeout_while(g, Duration::from_millis(if any_stale { 4 } else { 100 }), |s| { let s = s.as_ref().unwrap();
                !s.closed && !s.leave && s.hello.is_none() && (hidden || s.pending.is_none() || s.inflight >= MAX_INFLIGHT) }).unwrap();
            let sh = g.as_mut().unwrap();
            if sh.closed { break }
            if sh.leave { println!("{name}: disconnected on the device, removing the monitor"); exit(0) }
            let hello = sh.hello.take();
            let idle = sh.inflight == 0;
            let f = if !hidden && sh.inflight < MAX_INFLIGHT { sh.pending.take() } else { None };
            drop(g);

            if hello.is_some_and(|m| m.w == 0 || m.h == 0) {
                if cur.is_some() && lost.is_none() { println!("{name}: hidden"); }
                lost = lost.or(Some(Instant::now()));
            } else if let Some(m) = hello {
                println!("{name}: {}x{} at {} Hz, {} dpi", m.w, m.h, m.hz, m.dpi); lost = None;
                if cur.is_none() {
                    let before = if m.pen { pen::monitors().unwrap_or_default() } else { vec![] };
                    let (node, tx) = gnome().unwrap_or_else(|e| { eprintln!("{name}: GNOME refused the virtual monitor: {e}"); exit(1) });
                    touch_tx = Some(tx);
                    assert!(unsafe { cap_start(node, m.w, m.h, m.hz, scale(&m), on_frame, on_gone, on_scale) } >= 0, "pipewire");
                    if m.pen { start_pen(name.clone(), before) }
                } else if cur != Some(m) { unsafe { cap_resize(m.w, m.h, m.hz, scale(&m)) } }
                if let (Some(t), Some(c)) = (&touch_tx, CONNTX.lock().unwrap().as_ref()) { let _ = c.send(t.clone()); }
                cur = Some(m); stale.fill(true);   // a new surface starts out black
            }
            // Nothing to send while hidden: a backgrounded app may be frozen and stop reading
            let (Some(m), None) = (cur, lost) else { if let Some(f) = f { unsafe { cap_release(f.id) } } continue };
            let mut msgs = vec![];
            if let Some(f) = f {
                let t = Instant::now();
                let mut e = ENC.get().unwrap().lock().unwrap();
                if e.ensure_size(f.w, f.h) { size = (f.w, f.h); let g = grid(f.w, f.h, 0); stale = vec![true; (g.0 * g.1) as usize];
                    (whole, streak, all_changed) = (false, 0, false); if let Some(h) = with(|s| s.held.take()) { unsafe { cap_release(h.id) } } }
                if whole {
                    e.encode_whole(&f);
                    let g = grid(f.w, f.h, 1); let all = (g.0 * g.1) as usize; let n = e.take_dirty(&mut vec![false; all]); dt += n * 9 / 4;
                    if n as f64 >= all as f64 * WHOLE_END { streak = 0 } else { streak += 1 }
                    et.push(t.elapsed().as_secs_f64() * 1e3);
                    let mut ok = true;
                    if n > 0 && (f.w, f.h) == (m.w, m.h) {
                        motion = Instant::now(); let h = whole_header(&e, size, seq, f.pts);
                        with(|s| s.inflight += 1); seq += 1; sent += 1; coarse += 1; wholes += 1; bytes += h.len() + e.whole().len();
                        ok = s.write_all(&h).and_then(|_| s.write_all(e.whole())).is_ok();
                    }
                    if let Some(old) = with(|s| s.held.replace(f)) { unsafe { cap_release(old.id) } }
                    if streak >= WHOLE_FRAMES { (whole, streak) = (false, 0); all_changed = !catch_up(&mut e, stale.len()); }
                    if !ok { break }
                    drop(e);
                } else {
                e.encode(&f, 0);
                let mut d = vec![false; stale.len()]; let mut n = e.take_dirty(&mut d);
                if std::mem::take(&mut all_changed) { d.fill(true); n = d.len(); }
                dt += n;
                streak = if n as f64 >= d.len() as f64 * WHOLE { streak + 1 } else { 0 };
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
                if streak >= WHOLE_FRAMES { (whole, streak) = (true, 0); stale.fill(true); }
                drop(e); unsafe { cap_release(f.id) }
                et.push(t.elapsed().as_secs_f64() * 1e3);
                }
            } else if any_stale && idle && motion.elapsed() > if whole { WHOLE_SETTLE } else { SETTLE } && size == (m.w, m.h) {
                if whole { (whole, streak) = (false, 0); all_changed = !catch_up(&mut ENC.get().unwrap().lock().unwrap(), stale.len()); }
                // Picture has settled: replace coarse tiles with sharp ones, a budget at a time
                let mut left = BUDGET / 1024;
                let d: Vec<bool> = stale.iter_mut().map(|x| { let y = *x && left > 0; if y { left -= 1; *x = false } y }).collect();
                msgs.push(message(&ENC.get().unwrap().lock().unwrap(), 0, &d, size, seq, 0));
            }
            if ping.elapsed() > Duration::from_millis(if with(|s| s.rtts.len()) < WARMUP { 10 } else { 250 }) {
                ping = Instant::now(); let mut v = vec![];
                for x in [MAGIC, PING, 0, 0, 0, 0, 0, 0] { v.extend(x.to_le_bytes()); }
                v.extend(now().to_le_bytes()); v.resize(64, 0); if s.write_all(&v).is_err() { break }
            }
            for v in msgs { with(|s| s.inflight += 1); seq += 1; sent += 1; bytes += v.len(); if s.write_all(&v).is_err() { break } }
            if report.elapsed() > Duration::from_secs(1) {
                let el = report.elapsed().as_secs_f64(); report = Instant::now();
                let (mut l, mut dr, mut rd, cap) = with(|s| (std::mem::take(&mut s.lat), std::mem::take(&mut s.draw), std::mem::take(&mut s.read), std::mem::take(&mut s.captured)));
                if m.version >= 1 {
                    let mut v = vec![];
                    for x in [MAGIC, STATS, 0, 0, (sent as f64 / el).round() as u32, (pct(&mut l, 0.5).max(0.0) * 1e3) as u32, 0, 0] { v.extend(x.to_le_bytes()); }
                    v.resize(64, 0); if s.write_all(&v).is_err() { break }
                }
                if stats && sent > 0 { println!("{}x{} captured {:.0}/s sent {:.0}/s ({coarse} coarse, {wholes} whole) {:.0} MB/s, {} tiles/frame | encode {:.2} (p99 {:.2}) | transfer {:.2} draw {:.2} | GNOME frame -> drawn on phone {:.2} (p99 {:.2}) ms",
                    size.0, size.1, cap as f64 / el, sent as f64 / el, bytes as f64 / 1e6 / el, dt / et.len().max(1), pct(&mut et, 0.5), pct(&mut et, 0.99), pct(&mut rd, 0.5), pct(&mut dr, 0.5), pct(&mut l, 0.5), pct(&mut l, 0.99)); }
                (sent, bytes, coarse, wholes, dt) = (0, 0, 0, 0, 0); et.clear();
            }
        }
        println!("{name}: disconnected"); lost = lost.or(Some(Instant::now()));
    }
}
static PENTX: Mutex<Option<mpsc::Sender<(u32, [f32; 5])>>> = Mutex::new(None);
static CONNTX: Mutex<Option<mpsc::Sender<mpsc::Sender<[u32; 4]>>>> = Mutex::new(None);
