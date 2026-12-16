// Usage: link-bench adb|aoa-switch|aoa <4x4.astc> <6x6.astc>
// adb: needs `adb forward tcp:9917 localabstract:monbench`. aoa-switch: put the phone in accessory mode.
use futures_lite::future::block_on;
use nusb::transfer::{Control, ControlType, Queue, Recipient, RequestBuffer};
use std::{io::{Read, Write}, net::TcpStream, time::{Duration, Instant}};

enum Link { Tcp(TcpStream), Usb { out: Queue<Vec<u8>>, inp: Queue<RequestBuffer> } }
impl Link {
    fn send(&mut self, h: &[u8], p: &[u8]) {
        match self {
            Link::Tcp(s) => { s.write_all(h).unwrap(); s.write_all(p).unwrap(); }
            Link::Usb { out, .. } => {
                // Header goes as its own short packet; payload in multiples of the phone's 16 KiB reads
                for c in std::iter::once(h).chain(p.chunks(256 * 1024)) {
                    while out.pending() >= 16 { block_on(out.next_complete()).into_result().unwrap(); }
                    out.submit(c.to_vec());
                }
            }
        }
    }
    fn ack(&mut self) -> Ack {
        let mut b = [0u8; 56];
        match self {
            Link::Tcp(s) => s.read_exact(&mut b).unwrap(),
            Link::Usb { inp, .. } => {
                let r = block_on(inp.next_complete()).into_result().unwrap();
                b.copy_from_slice(&r[..56]); inp.submit(RequestBuffer::new(1024));
            }
        }
        let i = |o: usize| i64::from_le_bytes(b[o..o + 8].try_into().unwrap()) as f64 / 1e6;
        Ack { read: i(8), gpu: i(16), swap: i(24), present: i(32), up: i(40) }
    }
}
struct Ack { read: f64, gpu: f64, swap: f64, present: f64, up: f64 }

fn hdr(ty: u32, seq: u32, len: usize, w: u32, h: u32, bs: u32, front: u32) -> Vec<u8> {
    let mut v: Vec<u8> = [0x4e4f4d31, ty, seq, len as u32, w, h, bs, front].iter().flat_map(|x: &u32| x.to_le_bytes()).collect();
    v.resize(64, 0); v
}
fn p(v: &mut [f64], q: f64) -> f64 { if v.is_empty() { return f64::NAN } v.sort_by(|a, b| a.total_cmp(b)); v[((v.len() - 1) as f64 * q) as usize] }

fn frames(l: &mut Link, name: &str, data: &[u8], w: u32, h: u32, bs: u32, hz: Option<f64>, n: usize, front: u32) {
    // Scroll one block row per frame, wrapping: every block changes but nothing flashes
    let row = (w.div_ceil(bs) * 16) as usize; let len = row * h.div_ceil(bs) as usize; let rows = data.len() / row;
    let wrap = [data, data].concat(); let mut up = vec![];
    let (mut rtt, mut rd, mut gpu, mut sw, mut pr) = (vec![], vec![], vec![], vec![], vec![]);
    let start = Instant::now(); let mut next = start; let mut t_first = start; let mut late = 0;
    for i in 0..n + 60 {
        if i == 60 { t_first = Instant::now(); }
        if let Some(hz) = hz {
            next += Duration::from_secs_f64(1.0 / hz); let t = Instant::now();
            if t > next { if i >= 60 { late += 1 } next = t } else { std::thread::sleep(next - t) }
        }
        let t = Instant::now();
        let o = i % rows * row;
        l.send(&hdr(2, i as u32, len, w, h, bs, front), &wrap[o..o + len]);
        let a = l.ack();
        if i >= 60 { rtt.push(t.elapsed().as_secs_f64() * 1e3); rd.push(a.read); gpu.push(a.gpu); up.push(a.up); sw.push(a.swap); if a.present > 0.0 { pr.push(a.present) } }
    }
    let fps = n as f64 / t_first.elapsed().as_secs_f64();
    println!("{name}\n   {fps:.0} fps, {late} late | round trip median {:.2} p99 {:.2} ms | transfer {:.2} | upload {:.2} | upload+draw {:.2} (p99 {:.2}) | swap {:.2} | header received -> on screen {:.1} (p99 {:.1}, n={})",
        p(&mut rtt, 0.5), p(&mut rtt, 0.99), p(&mut rd, 0.5), p(&mut up, 0.5), p(&mut gpu, 0.5), p(&mut gpu, 0.99), p(&mut sw, 0.5), p(&mut pr, 0.5), p(&mut pr, 0.99), pr.len());
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a[1] == "aoa-switch" {
        let d = nusb::list_devices().unwrap().find(|d| d.vendor_id() == 0x04e8 && d.product_string().map_or(false, |s| s.contains("Android"))).expect("phone").open().unwrap();
        let c = |request, index| Control { control_type: ControlType::Vendor, recipient: Recipient::Device, request, value: 0, index };
        let t = Duration::from_secs(1); let mut v = [0u8; 2];
        d.control_in_blocking(c(51, 0), &mut v, t).unwrap(); println!("AOA protocol {}", u16::from_le_bytes(v));
        for (i, s) in ["monitor", "astc-bench", "ASTC link benchmark", "1", "", "1"].iter().enumerate() {
            d.control_out_blocking(c(52, i as u16), format!("{s}\0").as_bytes(), t).unwrap();
        }
        d.control_out_blocking(c(53, 0), &[], t).unwrap(); return;
    }
    let mut l = if a[1] == "adb" { let s = TcpStream::connect("127.0.0.1:9917").unwrap(); s.set_nodelay(true).unwrap(); Link::Tcp(s) } else {
        let di = nusb::list_devices().unwrap().find(|d| d.vendor_id() == 0x18d1 && (0x2d00..=0x2d01).contains(&d.product_id())).expect("accessory");
        println!("USB speed {:?}", di.speed());
        let i = di.open().unwrap().claim_interface(0).unwrap();
        let (mut o, mut n) = (0, 0);
        for e in i.descriptors().next().unwrap().endpoints() { if e.address() & 0x80 != 0 { n = e.address() } else { o = e.address() } }
        let mut inp = i.bulk_in_queue(n); for _ in 0..4 { inp.submit(RequestBuffer::new(1024)); }
        Link::Usb { out: i.bulk_out_queue(o), inp }
    };
    let f: Vec<Vec<u8>> = a[2..4].iter().map(|x| std::fs::read(x).unwrap()[16..].to_vec()).collect();
    let mut r = vec![];
    for i in 0..1000 { let t = Instant::now(); l.send(&hdr(0, i, 0, 0, 0, 0, 0), &[]); l.ack(); if i >= 100 { r.push(t.elapsed().as_secs_f64() * 1e3) } }
    println!("ping: median {:.3} p99 {:.3} ms", p(&mut r, 0.5), p(&mut r, 0.99));
    let t = Instant::now(); let n = 200;
    // Two in flight, so the pipe never idles
    for i in 0..n { l.send(&hdr(1, i, f[0].len(), 0, 0, 0, 0), &f[0]); if i > 0 { l.ack(); } } l.ack();
    println!("throughput: {:.0} MB/s", n as f64 * f[0].len() as f64 / 1e6 / t.elapsed().as_secs_f64());
    let s = 16384;
    frames(&mut l, "small update, 256x64 px 4x4, 120 Hz", &f[0][..s * 8], 256, 64, 4, Some(120.0), 600, 0);
    frames(&mut l, "full tablet frame 6x6, 120 Hz", &f[1], 2960, 1848, 6, Some(120.0), 600, 0);
    frames(&mut l, "full tablet frame 4x4, 60 Hz", &f[0], 2960, 1848, 4, Some(60.0), 300, 0);
    frames(&mut l, "full tablet frame 4x4, flat out", &f[0], 2960, 1848, 4, None, 300, 0);
    frames(&mut l, "small update, front buffer, 120 Hz", &f[0][..s * 8], 256, 64, 4, Some(120.0), 600, 1);
    frames(&mut l, "full tablet frame 6x6, front buffer, 120 Hz", &f[1], 2960, 1848, 6, Some(120.0), 600, 1);
    l.send(&hdr(3, 0, 0, 0, 0, 0, 0), &[]);
    if let Link::Usb { out, .. } = &mut l { while out.pending() > 0 { block_on(out.next_complete()).into_result().unwrap(); } }
}
