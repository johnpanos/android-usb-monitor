// Proves to each side that the other one is the paired device, before anything else is sent.
// The first time, the PC shows a random pattern and the user draws it on the device. The pattern is short, so it
// is never used as a key: it picks the generator of a Diffie-Hellman exchange (SPEKE), which gives an impostor one
// guess per pattern and nothing to try offline. Both sides then keep a random-looking 256-bit key for next time.
const P: &[u8] = b"FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3BE39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA051015728E5A8AACAA68FFFFFFFFFFFFFFFF";
use hmac::{Hmac, KeyInit, Mac};
use num_bigint::BigUint;
use sha2::{Digest, Sha256};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// Every message is: type u8, length u16, payload
const PC: u8 = 1; const DEVICE: u8 = 2; const PC_PROOF: u8 = 3; const PAIR: u8 = 4; const DEVICE_PROOF: u8 = 5; const OK: u8 = 6;
const START: u8 = 7; const SHOWN: u8 = 8; const DEVICE_SHARE: u8 = 9; const PC_SHARE: u8 = 10; const CHECK: u8 = 11; const WRONG: u8 = 12; const CANCEL: u8 = 13;
const DOTS: usize = 6;
const TRIES: u32 = 5;

fn random<const N: usize>() -> [u8; N] { let mut b = [0; N]; std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).expect("/dev/urandom"); b }
fn mac(k: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> { let mut m = Hmac::<Sha256>::new_from_slice(k).unwrap(); for p in parts { m.update(p); } m }
fn tag(k: &[u8], parts: &[&[u8]]) -> [u8; 32] { mac(k, parts).finalize().into_bytes().into() }
fn pad(n: &BigUint) -> [u8; 256] { let b = n.to_bytes_be(); let mut o = [0; 256]; o[256 - b.len()..].copy_from_slice(&b); o }
fn bad(m: &str) -> Error { Error::new(ErrorKind::InvalidData, m) }

fn send(s: &mut TcpStream, t: u8, p: &[u8]) -> Result<()> { let mut v = vec![t]; v.extend((p.len() as u16).to_le_bytes()); v.extend(p); s.write_all(&v) }
/// Waits for one message. `tick` runs a few times a second and can give up by returning false.
fn recv(s: &mut TcpStream, mut tick: impl FnMut() -> bool) -> Result<Option<(u8, Vec<u8>)>> {
    s.set_read_timeout(Some(Duration::from_millis(250)))?;
    let mut t = [0];
    loop {
        match s.read(&mut t) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(_) => break,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => if !tick() { return Ok(None) },
            Err(e) => return Err(e),
        }
    }
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut n = [0; 2]; s.read_exact(&mut n)?; let n = u16::from_le_bytes(n) as usize;
    if n > 1024 { return Err(bad("the app sent something unexpected. Is it up to date?")) }
    let mut b = vec![0; n]; s.read_exact(&mut b)?; Ok(Some((t[0], b)))
}
fn soon(s: &mut TcpStream) -> Result<(u8, Vec<u8>)> { let t = Instant::now(); recv(s, || t.elapsed() < Duration::from_secs(5))?.ok_or(ErrorKind::TimedOut.into()) }

fn dir() -> PathBuf {
    let d = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".local/share")).join("monitor-host");
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d); d
}
/// Replaces the file in one step, so a crash cannot leave half a key behind.
fn save(name: &str, b: &[u8]) -> Result<()> {
    let (f, t) = (dir().join(name), dir().join(format!("{name}.{}", std::process::id())));
    let mut o = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&t)?; o.write_all(b)?; o.sync_all()?;
    std::fs::rename(t, f)
}
fn pc_id() -> Result<[u8; 16]> {
    if let Some(b) = std::fs::read(dir().join("pc-id")).ok().and_then(|b| b.try_into().ok()) { return Ok(b) }
    let b = random::<16>(); save("pc-id", &b)?; Ok(b)
}

/// Random dots, never jumping over one that is not part of the pattern yet (it would be hit while drawing).
fn pattern() -> Vec<u8> {
    'again: loop {
        let mut v: Vec<u8> = vec![];
        while v.len() < DOTS {
            let [r] = random::<1>(); if r >= 252 { continue } let d = r % 9;   // 252 is a multiple of 9: no bias
            if v.contains(&d) { continue 'again }
            if let Some(&l) = v.last() {
                let ((x, y), (a, b)) = ((l % 3, l / 3), (d % 3, d / 3));
                if (x + a) % 2 == 0 && (y + b) % 2 == 0 && !v.contains(&((y + b) / 2 * 3 + (x + a) / 2)) { continue 'again }
            }
            v.push(d);
        }
        return v
    }
}
fn generator(t: &[u8], pattern: &[u8], p: &BigUint) -> BigUint {
    let b: Vec<u8> = (0..9u8).flat_map(|i| Sha256::new().chain_update([i]).chain_update(b"monitor pair").chain_update(t).chain_update(pattern).finalize().to_vec()).collect();
    BigUint::from_bytes_be(&b).modpow(&BigUint::from(2u8), p)
}

/// The window that shows the pattern. Closes with this value.
struct Window(Child);
impl Window {
    fn open(name: &str) -> Result<Window> {
        let exe = std::env::var_os("MONITOR_PAIR").map(PathBuf::from).unwrap_or_else(|| std::env::current_exe().unwrap_or_default().with_file_name("monitor-pair"));
        let mut w = Window(Command::new(&exe).stdin(Stdio::piped()).spawn().map_err(|e| Error::other(format!("cannot open the pairing window ({}): {e}", exe.display())))?);
        w.tell(&format!("name {name}")); Ok(w)
    }
    fn tell(&mut self, l: &str) { let _ = writeln!(self.0.stdin.as_mut().unwrap(), "{l}"); }
    fn is_open(&mut self) -> bool { matches!(self.0.try_wait(), Ok(None)) }
}
impl Drop for Window { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }

/// Returns the device's name once both sides have proved themselves. `tick` runs while waiting for the user.
pub fn handshake(s: &mut TcpStream, tick: impl Fn()) -> Result<String> {
    let mut t = b"MON2".to_vec(); t.extend(pc_id()?); t.extend(random::<32>());
    send(s, PC, &t)?;
    let (ty, d) = soon(s)?;
    if ty != DEVICE || d.len() < 49 { return Err(bad("the app sent something unexpected. Is it up to date?")) }
    t.extend(&d);
    let id: String = d[1..17].iter().map(|b| format!("{b:02x}")).collect();
    let name: String = String::from_utf8_lossy(&d[49..]).chars().filter(|c| !c.is_control()).take(40).collect();
    let key = std::fs::read(dir().join(&id)).ok().filter(|k| k.len() == 32 && d[0] == 1);
    if let Some(k) = key {
        send(s, PC_PROOF, &tag(&k, &[b"pc", &t]))?;
        let (ty, m) = soon(s)?;
        if ty == DEVICE_PROOF && mac(&k, &[b"device", &t]).verify_slice(&m).is_ok() { send(s, OK, &[])?; s.set_read_timeout(None)?; return Ok(name) }
        println!("{name}: the saved pairing was not accepted");
        if ty != PAIR { send(s, PAIR, &[])?; }
    } else { send(s, PAIR, &[])?; }

    println!("{name}: not paired yet, waiting for the app to be in front");
    loop {
        let wait = |s: &mut TcpStream| loop { if let Some((START, _)) = recv(s, || { tick(); true })? { return Ok::<_, Error>(()) } };
        wait(s)?;
        let key = match pair(s, &t, &name, &tick) { Ok(k) => k, Err(e) => { let _ = send(s, CANCEL, &[]); return Err(e) } };
        if let Some(k) = key { save(&id, &k)?; s.set_read_timeout(None)?; println!("{name}: paired"); return Ok(name) }
        send(s, CANCEL, &[])?;
    }
}

/// None when either side gave up.
fn pair(s: &mut TcpStream, t: &[u8], name: &str, tick: &impl Fn()) -> Result<Option<[u8; 32]>> {
    let p = BigUint::parse_bytes(P, 16).unwrap(); let one = BigUint::from(1u8);
    let mut w = Window::open(name)?;
    for n in 0..TRIES {
        let pat = pattern();
        if n > 0 { w.tell("wrong"); }
        w.tell(&format!("pattern {}", pat.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(" ")));
        send(s, SHOWN, &[])?;
        let since = Instant::now();
        let b = match recv(s, || { tick(); w.is_open() && since.elapsed() < Duration::from_secs(180) })? {
            Some((DEVICE_SHARE, b)) if b.len() == 256 => BigUint::from_bytes_be(&b),
            Some((CANCEL, _)) | None => { println!("{name}: pairing cancelled"); return Ok(None) }
            _ => return Err(bad("unexpected message while pairing")),
        };
        if b <= one || b >= &p - &one { return Err(bad("invalid key share")) }
        let x = BigUint::from_bytes_be(&random::<32>());
        let a = pad(&generator(t, &pat, &p).modpow(&x, &p));
        let k: [u8; 32] = Sha256::new().chain_update(t).chain_update(a).chain_update(pad(&b)).chain_update(pad(&b.modpow(&x, &p))).finalize().into();
        send(s, PC_SHARE, &a)?;
        let (ty, m) = soon(s)?;
        if ty == CHECK && mac(&k, &[b"device"]).verify_slice(&m).is_ok() {
            send(s, OK, &tag(&k, &[b"pc"]))?;
            w.tell("done"); std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(4)); drop(w) });
            return Ok(Some(tag(&k, &[b"key"])))
        }
        println!("{name}: wrong pattern"); send(s, WRONG, &[])?;
    }
    // Slows down an app that keeps guessing
    drop(w); let t = Instant::now(); while t.elapsed() < Duration::from_secs(30) { tick(); std::thread::sleep(Duration::from_millis(250)); }
    Ok(None)
}
