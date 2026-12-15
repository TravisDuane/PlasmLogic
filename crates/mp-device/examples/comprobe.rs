//! Talks to an I/O expander board the way PlasmLogic does (asks "?", reads lines).
//! Sends nothing that switches an output. Usage: comprobe COM5
use mp_device::serial::{ComPort, Port};
use std::time::{Duration, Instant};
fn main() {
    let name = std::env::args().nth(1).unwrap_or("COM5".into());
    let mut p = match ComPort::open(&name, 115200) { Ok(p) => p, Err(e) => { println!("open failed: {e} ({:?})", e.raw_os_error()); return } };
    println!("opened {name}");
    let t0 = Instant::now();
    let mut last = t0 - Duration::from_secs(9);
    let mut buf = [0u8; 256];
    while t0.elapsed() < Duration::from_secs(6) {
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            match p.write_all(b"?\n") { Ok(()) => println!("{:>5} ms  wrote ?", t0.elapsed().as_millis()), Err(e) => println!("{:>5} ms  write failed: {e} ({:?})", t0.elapsed().as_millis(), e.raw_os_error()) }
        }
        match p.read_some(&mut buf) {
            Ok(0) => {}
            Ok(n) => print!("{:>5} ms  read {n}: {}", t0.elapsed().as_millis(), String::from_utf8_lossy(&buf[..n]).replace('\n', "\n           ")),
            Err(e) => { println!("read failed: {e} ({:?})", e.raw_os_error()); break }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!();
}
