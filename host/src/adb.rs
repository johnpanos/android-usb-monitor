// Minimal client for the local adb server, so no `adb forward` is needed.
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::time::Duration;

fn request(s: &mut TcpStream, m: &str) -> Result<()> {
    write!(s, "{:04x}{m}", m.len())?;
    let mut r = [0; 4]; s.read_exact(&mut r)?;
    if &r == b"OKAY" { return Ok(()) }
    Err(Error::other(block(s).unwrap_or_default()))
}
fn block(s: &mut TcpStream) -> Result<String> {
    let mut n = [0; 4]; s.read_exact(&mut n)?;
    let n = std::str::from_utf8(&n).ok().and_then(|n| usize::from_str_radix(n, 16).ok()).ok_or(ErrorKind::InvalidData)?;
    let mut b = vec![0; n]; s.read_exact(&mut b)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}
fn server() -> Result<TcpStream> {
    let port = std::env::var("ANDROID_ADB_SERVER_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(5037u16);
    let s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_nodelay(true)?; s.set_read_timeout(Some(Duration::from_secs(3)))?;
    Ok(s)
}

/// Opens a stream to the app on a device. Fails straight away when the app is not running.
pub fn open_app(serial: &str) -> Result<TcpStream> {
    let mut s = server()?;
    request(&mut s, &format!("host:transport:{serial}"))?;
    request(&mut s, "localabstract:monitor")?;
    s.set_read_timeout(None)?;
    Ok(s)
}

/// Calls `f` with the serials of authorised USB devices, now and on every change. Returns only on error.
pub fn track(mut f: impl FnMut(Vec<String>)) -> Error {
    let mut run = || -> Result<()> {
        let mut s = server()?;
        request(&mut s, "host:track-devices-l")?;
        s.set_read_timeout(None)?;
        loop {
            f(block(&mut s)?.lines().filter_map(|l| {
                let mut w = l.split_whitespace();
                let (serial, state) = (w.next()?, w.next()?);
                (state == "device" && w.any(|x| x.starts_with("usb:"))).then(|| serial.to_string())
            }).collect());
        }
    };
    run().unwrap_err()
}
