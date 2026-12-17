// A virtual pen tablet. GNOME's remote desktop interface has no pen events, so they go through the kernel (uinput).
use std::collections::HashMap;
use std::io::{Error, Result, Write};
use std::os::fd::AsRawFd;
use std::time::Duration;
use zbus::{blocking::{Connection, Proxy}, zvariant::OwnedValue};

const MAX: i32 = 32767; const PRESSURE: i32 = 4095;
const EV_SYN: u16 = 0; const EV_KEY: u16 = 1; const EV_ABS: u16 = 3;
const PEN: u16 = 0x140; const RUBBER: u16 = 0x141; const TOUCH: u16 = 0x14a; const STYLUS: u16 = 0x14b; const STYLUS2: u16 = 0x14c;
// Message flags
pub const NEAR: u32 = 1; pub const DOWN: u32 = 2; const BUTTON: u32 = 4; const BUTTON2: u32 = 8; const ERASER: u32 = 16;

#[repr(C)] #[derive(Default)] struct Abs { code: u16, pad: u16, value: i32, min: i32, max: i32, fuzz: i32, flat: i32, res: i32 }
#[repr(C)] struct Setup { bus: u16, vendor: u16, product: u16, version: u16, name: [u8; 80], ff: u32 }
const fn iow(nr: u64, size: usize) -> u64 { (1 << 30) | ((size as u64) << 16) | (0x55 << 8) | nr }

pub struct Pen { f: std::fs::File, keys: [(u16, bool); 5] }
impl Pen {
    /// GNOME gives a tablet to the monitor whose vendor and serial are in the tablet's name.
    pub fn new(vendor: &str, serial: &str) -> Result<Pen> {
        let f = std::fs::OpenOptions::new().write(true).open("/dev/uinput")?;
        let ctl = |r: u64, v: u64| if unsafe { libc::ioctl(f.as_raw_fd(), r as _, v) } < 0 { Err(Error::last_os_error()) } else { Ok(()) };
        for e in [EV_KEY, EV_ABS] { ctl(iow(100, 4), e as u64)?; }
        for k in [PEN, RUBBER, TOUCH, STYLUS, STYLUS2] { ctl(iow(101, 4), k as u64)?; }
        ctl(iow(110, 4), 1)?;   // INPUT_PROP_DIRECT: drawn on the screen itself
        // Resolutions: 100 units per mm is only nominal, 57 units per radian makes the tilt degrees
        for (code, min, max, res) in [(0, 0, MAX, 100), (1, 0, MAX, 100), (0x18, 0, PRESSURE, 0), (0x1a, -90, 90, 57), (0x1b, -90, 90, 57)] {
            let a = Abs { code, min, max, res, ..Default::default() }; ctl(iow(4, size_of::<Abs>()), &a as *const _ as u64)?;
        }
        let mut s = Setup { bus: 6, vendor: 0x1209, product: 0x4d4f, version: 1, name: [0; 80], ff: 0 };
        let n = format!("{vendor} {serial} pen"); let n = &n.as_bytes()[..n.len().min(79)]; s.name[..n.len()].copy_from_slice(n);
        ctl(iow(3, size_of::<Setup>()), &s as *const _ as u64)?; ctl((0x55 << 8) | 1, 0)?;
        Ok(Pen { f, keys: [PEN, RUBBER, TOUCH, STYLUS, STYLUS2].map(|k| (k, false)) })
    }
    /// Position and pressure are 0 to 1, tilt is in degrees.
    pub fn event(&mut self, flags: u32, [x, y, p, tx, ty]: [f32; 5]) -> Result<()> {
        let mut v: Vec<u8> = vec![];
        let mut put = |t: u16, c: u16, x: i32| { v.extend([0; 16]); v.extend(t.to_ne_bytes()); v.extend(c.to_ne_bytes()); v.extend(x.to_ne_bytes()); };
        let on = |f: u32| flags & f == f; let near = on(NEAR);
        if near {
            put(EV_ABS, 0, (x.clamp(0.0, 1.0) * MAX as f32) as i32); put(EV_ABS, 1, (y.clamp(0.0, 1.0) * MAX as f32) as i32);
            put(EV_ABS, 0x1a, tx.clamp(-90.0, 90.0) as i32); put(EV_ABS, 0x1b, ty.clamp(-90.0, 90.0) as i32);
        }
        // libinput ignores the lightest 5%. The device has already decided what is a touch, so start above that.
        put(EV_ABS, 0x18, if near && on(DOWN) { ((0.055 + 0.945 * p.clamp(0.0, 1.0)) * PRESSURE as f32) as i32 } else { 0 });
        let want = [near && !on(ERASER), near && on(ERASER), near && on(DOWN), near && on(BUTTON), near && on(BUTTON2)];
        // The other end of the pen is another tool: the first one has to leave before it arrives
        if self.keys[0].1 && want[1] || self.keys[1].1 && want[0] { for k in &mut self.keys { if k.1 { put(EV_KEY, k.0, 0); k.1 = false } } put(EV_SYN, 0, 0); }
        for (k, w) in self.keys.iter_mut().zip(want) { if k.1 != w { put(EV_KEY, k.0, w as i32); k.1 = w } }
        put(EV_SYN, 0, 0); self.f.write_all(&v)
    }
}

type Ids = (String, String, String, String);
type Monitors = (u32, Vec<(Ids, Vec<(String, i32, i32, f64, f64, Vec<f64>, HashMap<String, OwnedValue>)>, HashMap<String, OwnedValue>)>,
    Vec<(i32, i32, f64, u32, bool, Vec<Ids>, HashMap<String, OwnedValue>)>, HashMap<String, OwnedValue>);
/// Vendor and serial of every virtual monitor.
pub fn monitors() -> zbus::Result<Vec<(String, String)>> {
    let c = Connection::session()?; let n = "org.gnome.Mutter.DisplayConfig";
    let p = Proxy::new(&c, n, "/org/gnome/Mutter/DisplayConfig", n)?;
    let r: Monitors = p.call("GetCurrentState", &())?;
    Ok(r.1.into_iter().map(|m| (m.0 .1, m.0 .3)).filter(|m| m.0 == "MetaVendor").collect())
}
/// Waits for a monitor that was not there before.
pub fn new_monitor(before: &[(String, String)]) -> zbus::Result<Option<(String, String)>> {
    for _ in 0..50 {
        if let Some(m) = monitors()?.into_iter().find(|m| !before.contains(m)) { return Ok(Some(m)) }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(None)
}
