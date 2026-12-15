//! USB I/O expander: an Arduino / ESP32 (or any board running
//! `firmware/expander`) on a COM port with up to 32 outputs and 32 inputs.
//!
//! Text lines, see firmware/expander/README.md:
//!   PlasmLogic → board:  `?`        who are you (board answers `MPX …`)
//!                `S<hex>`   set all outputs (bit 0 = output 1); sent on every
//!                           change and at least every 250 ms as a keep-alive
//!                `M<n>`     machine state for the board's status light, with
//!                           every `S`: 0 idle, 1 running, 2 paused, 3 E-STOP
//!   board → PlasmLogic:  `MPX <outputs> <inputs> [name]`  (name: BOARD_NAME in the sketch)
//!                `FW <firmware> (<chip>)`  right after (sketches from 19p on)
//!                `BD <board>`  the Arduino IDE's board (sketch 1.2 on; may be missing)
//!                `I<hex>`   inputs (bit 0 = input 1, 1 = closed / active),
//!                           on every change and at least every 250 ms
//! The board switches every output off when PlasmLogic has been silent for 1.5 s;
//! PlasmLogic treats a board silent for 2 s as lost (inputs read as off).

use mp_core::config::ExpanderConfig;
use mp_device::serial::{ComPort, Port};
use std::time::{Duration, Instant};

/// The IDE's board id made readable: `AVR_NANO` → `Nano`,
/// `ESP32C3_DEV` → `ESP32C3 DEV`.
pub fn board_name(id: &str) -> String {
    let s = id.strip_prefix("AVR_").unwrap_or(id).replace('_', " ");
    let mut out = String::new();
    for (i, w) in s.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let low = w.to_lowercase();
        // Words like NANO, MEGA2560, UNO: capitalised; others (ESP32C3, DEV) kept.
        if id.starts_with("AVR_") {
            let mut c = low.chars();
            if let Some(f) = c.next() {
                out.extend(f.to_uppercase());
                out.push_str(c.as_str());
            }
        } else {
            out.push_str(w);
        }
    }
    out
}

/// Port name of the simulated board (no hardware).
pub const SIM_PORT: &str = "SIM";
const KEEPALIVE: Duration = Duration::from_millis(250);
const LOST_AFTER: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Default)]
pub enum ExpLink {
    #[default]
    Off,
    Simulated,
    /// Port open, waiting for the board to answer.
    Waiting,
    Connected {
        name: String,
        outputs: u8,
        inputs: u8,
    },
    Error(String),
}

/// What the screen shows about the expander.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExpView {
    pub link: ExpLink,
    /// Outputs on (bit 0 = output 1).
    pub outputs: u32,
    /// Inputs active, after the NC setting (bit 0 = input 1).
    pub inputs: u32,
    /// Firmware name / version from the sketch (`FW` line; empty: an older
    /// sketch that doesn't send it).
    pub firmware: String,
    /// The board picked in the Arduino IDE (`BD` line; empty: not sent).
    pub board: String,
}

impl ExpView {
    /// Input n (1-based) is active.
    pub fn input(&self, n: u8) -> bool {
        n >= 1 && n <= 32 && self.inputs & (1 << (n - 1)) != 0
    }
}

pub struct Expander {
    port: Option<Box<dyn Port>>,
    opened: (String, u32),
    buf: Vec<u8>,
    pub view: ExpView,
    /// Raw input bits from the board (before NC).
    raw: u32,
    sent: Option<(u32, u8)>,
    last_send: Instant,
    last_rx: Instant,
    last_ask: Instant,
    retry_at: Instant,
    /// Simulated board: inputs forced on from the screen.
    pub sim_raw: u32,
    /// For tests: opens this instead of a COM port.
    #[cfg(test)]
    pub fake: Option<Box<dyn FnMut() -> Box<dyn Port> + Send>>,
}

impl Expander {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            port: None,
            opened: (String::new(), 0),
            buf: vec![],
            view: ExpView::default(),
            raw: 0,
            sent: None,
            last_send: now,
            last_rx: now,
            last_ask: now,
            retry_at: now,
            sim_raw: 0,
            #[cfg(test)]
            fake: None,
        }
    }

    fn close(&mut self, link: ExpLink) {
        self.port = None;
        self.sent = None;
        self.raw = 0;
        self.buf.clear();
        self.view.link = link;
        self.view.firmware.clear();
        self.view.board.clear();
    }

    fn open(&mut self, cfg: &ExpanderConfig) -> std::io::Result<Box<dyn Port>> {
        #[cfg(test)]
        if let Some(f) = &mut self.fake {
            return Ok(f());
        }
        Ok(Box::new(ComPort::open(&cfg.port, cfg.baud)?))
    }

    /// Open / read / keep alive; `want` = outputs to have on. Returns log lines.
    /// `mode`: machine state for the status light (see the module notes).
    pub fn tick(&mut self, cfg: &ExpanderConfig, want: u32, mode: u8) -> Vec<String> {
        let mut log = vec![];
        let now = Instant::now();
        let nc: u32 = cfg.inputs.iter().enumerate().filter(|(_, i)| i.nc).fold(0, |m, (k, _)| m | 1 << k);
        let used_in: u32 = if cfg.inputs.len() >= 32 { u32::MAX } else { (1u32 << cfg.inputs.len()) - 1 };
        let used_out: u32 = if cfg.outputs.len() >= 32 { u32::MAX } else { (1u32 << cfg.outputs.len()) - 1 };
        let want = want & used_out;
        if !cfg.enabled || cfg.port.trim().is_empty() {
            if self.port.is_some() {
                log.push("Expander: closed".into());
            }
            self.close(ExpLink::Off);
            self.view.outputs = 0;
            self.view.inputs = 0;
            return log;
        }
        if cfg.port == SIM_PORT {
            self.close(ExpLink::Simulated);
            self.view.outputs = want;
            self.view.inputs = (self.sim_raw ^ nc) & used_in;
            return log;
        }
        // Another port or speed picked: start again.
        if self.port.is_some() && self.opened != (cfg.port.clone(), cfg.baud) {
            self.close(ExpLink::Off);
        }
        if self.port.is_none() {
            if self.view.link == ExpLink::Simulated {
                self.view.link = ExpLink::Off;
            }
            if now < self.retry_at {
                self.view.inputs = 0;
                return log;
            }
            self.retry_at = now + RETRY;
            match self.open(cfg) {
                Ok(p) => {
                    self.port = Some(p);
                    self.opened = (cfg.port.clone(), cfg.baud);
                    self.view.link = ExpLink::Waiting;
                    self.last_rx = now;
                    self.last_ask = now - Duration::from_secs(10);
                    log.push(format!("Expander: {} opened, waiting for the board", cfg.port));
                }
                Err(e) => {
                    let msg = format!("{}: {}", cfg.port, describe(&e));
                    if self.view.link != ExpLink::Error(msg.clone()) {
                        log.push(format!("Expander: cannot open {msg}"));
                    }
                    self.close(ExpLink::Error(msg));
                    self.view.inputs = 0;
                    return log;
                }
            }
        }

        // Read whole lines.
        let mut failed = None;
        let mut tmp = [0u8; 256];
        loop {
            match self.port.as_mut().unwrap().read_some(&mut tmp) {
                Ok(0) => break,
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                Err(e) => {
                    failed = Some(describe(&e));
                    break;
                }
            }
            if self.buf.len() > 4096 {
                self.buf.clear();
            }
        }
        while let Some(i) = self.buf.iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line).trim().to_string();
            if let Some(rest) = line.strip_prefix("MPX") {
                let mut it = rest.split_whitespace();
                let outputs = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let inputs = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let name = it.collect::<Vec<_>>().join(" ");
                let link = ExpLink::Connected { name: if name.is_empty() { "board".into() } else { name.clone() }, outputs, inputs };
                if self.view.link != link {
                    log.push(format!("Expander connected: {} ({outputs} outputs, {inputs} inputs)", if name.is_empty() { "board" } else { &name }));
                    if (outputs as usize) < cfg.outputs.len() || (inputs as usize) < cfg.inputs.len() {
                        log.push(format!(
                            "Expander: the board has {outputs} outputs / {inputs} inputs, the settings list {} / {}",
                            cfg.outputs.len(),
                            cfg.inputs.len()
                        ));
                    }
                }
                self.view.link = link;
                self.sent = None;
                self.last_rx = now;
            } else if let Some(b) = line.strip_prefix("BD ") {
                let b = b.trim().to_string();
                if self.view.board != b && !b.is_empty() {
                    log.push(format!("Expander board: {}", board_name(&b)));
                }
                self.view.board = b;
                self.last_rx = now;
            } else if let Some(fw) = line.strip_prefix("FW ") {
                let fw = fw.trim().to_string();
                if self.view.firmware != fw {
                    log.push(format!("Expander firmware: {fw}"));
                }
                self.view.firmware = fw;
                self.last_rx = now;
            } else if let Some(hex) = line.strip_prefix('I') {
                if let Ok(v) = u32::from_str_radix(hex.trim(), 16) {
                    self.raw = v;
                    self.last_rx = now;
                }
            }
        }

        if let Some(e) = failed {
            log.push(format!("Expander: {} lost ({e})", cfg.port));
            self.close(ExpLink::Error(format!("{}: {e}", cfg.port)));
            self.view.inputs = 0;
            return log;
        }
        match self.view.link {
            // Boards that reset when the port opens (Uno, Nano) take ~2 s.
            ExpLink::Waiting => {
                if now.duration_since(self.last_ask) >= Duration::from_secs(1) {
                    self.last_ask = now;
                    self.write(b"?\n", &mut log, cfg);
                }
                if now.duration_since(self.last_rx) > Duration::from_secs(8) {
                    log.push(format!("Expander: no answer on {} – is the expander sketch on that board?", cfg.port));
                    self.close(ExpLink::Error(format!("{}: the board does not answer", cfg.port)));
                    self.view.inputs = 0;
                    return log;
                }
            }
            ExpLink::Connected { .. } if now.duration_since(self.last_rx) > LOST_AFTER => {
                log.push("Expander: the board stopped answering – inputs read as off, reconnecting".into());
                self.close(ExpLink::Error(format!("{}: the board stopped answering", cfg.port)));
                self.retry_at = now + Duration::from_millis(500);
                self.view.inputs = 0;
                return log;
            }
            _ => {}
        }
        if matches!(self.view.link, ExpLink::Connected { .. }) {
            if self.sent != Some((want, mode)) || now.duration_since(self.last_send) >= KEEPALIVE {
                let msg = format!("S{want:X}\nM{mode}\n");
                if self.write(msg.as_bytes(), &mut log, cfg) {
                    self.sent = Some((want, mode));
                    self.last_send = now;
                }
            }
            self.view.inputs = (self.raw ^ nc) & used_in;
            self.view.outputs = self.sent.map_or(0, |s| s.0);
        } else {
            self.view.inputs = 0;
            self.view.outputs = 0;
        }
        log
    }

    fn write(&mut self, data: &[u8], log: &mut Vec<String>, cfg: &ExpanderConfig) -> bool {
        let Some(p) = &mut self.port else { return false };
        match p.write_all(data) {
            Ok(()) => true,
            Err(e) => {
                let e = describe(&e);
                log.push(format!("Expander: {} lost ({e})", cfg.port));
                self.close(ExpLink::Error(format!("{}: {e}", cfg.port)));
                false
            }
        }
    }
}

/// A COM port error, with what usually causes it.
fn describe(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        // ERROR_SEM_TIMEOUT: Windows could not hand the data over.
        Some(121) => "the board is not taking data (os error 121): it has no expander sketch, has crashed, or – on an \
                      ESP32-C3/S3 with USB on the chip – was built without Tools → \"USB CDC On Boot: Enabled\""
            .into(),
        Some(2) => "no such port (os error 2) – unplugged, or another COM number".into(),
        Some(5) => "the port is in use by another program (os error 5) – close the Arduino serial monitor".into(),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A board in memory: what PlasmLogic wrote, and what the board will send.
    #[derive(Clone, Default)]
    struct Fake {
        to_ng: Arc<Mutex<Vec<u8>>>,
        from_ng: Arc<Mutex<Vec<u8>>>,
    }

    impl Port for Fake {
        fn read_some(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let mut v = self.to_ng.lock().unwrap();
            let n = v.len().min(buf.len());
            buf[..n].copy_from_slice(&v[..n]);
            v.drain(..n);
            Ok(n)
        }
        fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
            self.from_ng.lock().unwrap().extend_from_slice(data);
            Ok(())
        }
    }

    /// A real board: `NG_EXP_PORT=COM5 cargo test -p mp-app real_board -- --ignored --nocapture`.
    /// Connects as PlasmLogic does for 6 s (sends only "all outputs off" and the idle light).
    #[test]
    #[ignore]
    fn real_board() {
        let port = std::env::var("NG_EXP_PORT").unwrap_or("COM5".into());
        let cfg = ExpanderConfig { enabled: true, port, ..Default::default() };
        let mut e = Expander::new();
        let t0 = Instant::now();
        let mut last = ExpLink::Off;
        while t0.elapsed() < Duration::from_secs(6) {
            for l in e.tick(&cfg, 0, 0) {
                println!("{:>5} ms  log: {l}", t0.elapsed().as_millis());
            }
            if e.view.link != last {
                last = e.view.link.clone();
                println!("{:>5} ms  link: {last:?}", t0.elapsed().as_millis());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(e.view.link, ExpLink::Connected { .. }), "{:?}", e.view.link);
    }

    #[test]
    fn handshake_outputs_inputs_and_nc() {        let fake = Fake::default();
        let f2 = fake.clone();
        let mut e = Expander::new();
        e.fake = Some(Box::new(move || Box::new(f2.clone())));
        let mut cfg = ExpanderConfig { enabled: true, port: "COM9".into(), ..Default::default() };
        cfg.inputs[1].nc = true;

        e.tick(&cfg, 0b101, 0);
        assert_eq!(e.view.link, ExpLink::Waiting);
        assert_eq!(String::from_utf8_lossy(&fake.from_ng.lock().unwrap()), "?\n", "asks who it is");
        assert_eq!(e.view.outputs, 0, "nothing switched before the board answers");

        fake.to_ng.lock().unwrap().extend_from_slice(b"MPX 8 4 Nano\nFW PlasmLogic expander 1.2 (ATmega328P)\nBD AVR_NANO\nI1\n");
        fake.from_ng.lock().unwrap().clear();
        let log = e.tick(&cfg, 0b101, 0);
        assert!(log.iter().any(|l| l.contains("Nano")), "{log:?}");
        assert_eq!(e.view.link, ExpLink::Connected { name: "Nano".into(), outputs: 8, inputs: 4 });
        assert_eq!(e.view.firmware, "PlasmLogic expander 1.2 (ATmega328P)");
        assert_eq!(board_name(&e.view.board), "Nano");
        assert_eq!(board_name("AVR_MEGA2560"), "Mega2560");
        assert_eq!(board_name("ESP32C3_DEV"), "ESP32C3 DEV");
        assert_eq!(String::from_utf8_lossy(&fake.from_ng.lock().unwrap()), "S5\nM0\n");
        assert_eq!(e.view.outputs, 0b101);
        // Input 1 closed; input 2 is NC and open, so it counts as on.
        assert_eq!(e.view.inputs, 0b011);
        assert!(e.view.input(1) && e.view.input(2) && !e.view.input(3));

        // No resend without a change until the keep-alive is due.
        fake.from_ng.lock().unwrap().clear();
        e.tick(&cfg, 0b101, 0);
        assert!(fake.from_ng.lock().unwrap().is_empty());
        e.tick(&cfg, 0b1000_0001, 1);
        assert_eq!(String::from_utf8_lossy(&fake.from_ng.lock().unwrap()), "S81\nM1\n");
    }

    #[test]
    fn silent_board_is_lost_and_simulation_needs_no_port() {
        let fake = Fake::default();
        let f2 = fake.clone();
        let mut e = Expander::new();
        e.fake = Some(Box::new(move || Box::new(f2.clone())));
        let cfg = ExpanderConfig { enabled: true, port: "COM9".into(), ..Default::default() };
        e.tick(&cfg, 0, 0);
        fake.to_ng.lock().unwrap().extend_from_slice(b"MPX 8 4\nIF\n");
        e.tick(&cfg, 0, 0);
        assert!(matches!(e.view.link, ExpLink::Connected { .. }) && e.view.inputs == 0xF);
        e.last_rx = Instant::now() - Duration::from_secs(3);
        let log = e.tick(&cfg, 0, 0);
        assert!(matches!(e.view.link, ExpLink::Error(_)) && e.view.inputs == 0, "{log:?}");

        let sim = ExpanderConfig { enabled: true, port: SIM_PORT.into(), ..Default::default() };
        let mut e = Expander::new();
        e.sim_raw = 0b10;
        e.tick(&sim, 0b11, 0);
        assert_eq!((e.view.link.clone(), e.view.outputs, e.view.inputs), (ExpLink::Simulated, 0b11, 0b10));
    }
}
