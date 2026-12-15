//! Typed stock-firmware commands. Confidence tags match docs/PROTOCOL.md;
//! anything not tagged [FW]/[BOTH] must be confirmed on hardware before use.

use crate::frame::{Reply, Request};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    // ---- immediate ----
    /// [FW] no effect; reply carries positions + queue depth.
    Poll,
    /// [FW] reply s0..s2 = version.
    Version,
    /// [BOTH] reply = diagnostics (arc voltage raw, flags).
    Diagnostics,
    /// [BOTH] clear stop flag, allow queued commands (host sends before work).
    Resume,
    /// [FW] clear stop flag only.
    ClearStop,
    /// [FW] clear run flag.
    ClearRun,
    /// [FW] set/reset output pins immediately. n = 1 (pin 11) or 2 (pin 10).
    OutputNow { n: u8, on: bool },
    /// [FW] 0xC8: controlled stop. The firmware ramps the speed index down to
    /// `speed` at its normal rate, then flushes the queue and sets its stopped
    /// flag (queued commands are ignored until `Resume`).
    SmoothStop { speed: u16 },
    /// [FW+HOST] 0xCD: load the parameter set (MyPlasm sends it on connect and
    /// whenever settings change). Stays in controller RAM until power-off.
    /// Also switches on input sampling (flags bits 0–7). See `cfg_bits`.
    LoadParams { config: u32, mode: i32, invert_inputs: u8 },
    /// [FW][CAPTURE] 0xCE: speed index offset (RAM 0x20000078), added to
    /// every move's speed index by the step timer. MyPlasm sends 0 on
    /// connect; it stays until power-off. PlasmLogic sends 0 with every parameter
    /// set: after a power cut the controller does not start at 0 (moves ran
    /// too fast, the motors stalled and lost steps).
    SpeedOffset { offset: i32 },
    /// [FW] 0xCF / 0xD0: set / clear flag 0x100. The RS485 poll then carries
    /// 2 instead of 0, which closes the Plasma Interface's "Plasma start"
    /// relay (and arms its arc-voltage logic: flag 0x1000 = arc voltage in
    /// range). Immediate, not queued; nothing in the firmware clears it on a
    /// stop, so the host must send `on: false` on every stop.
    PlasmaStart { on: bool },
    /// [FW] 0xCA: THC parameters. `s1` = arc-voltage scale: the firmware
    /// turns the interface's counts into `counts * factor / 8192` (also what
    /// its 21..199 arc-OK window and the 0xFE reply use). `s0` = THC target
    /// volts, `s4` = THC rate: with `s4 = 0` the firmware's own THC never
    /// moves Z, which is all we send.
    ArcScale { factor: i32 },
    /// [FW] 0xCA with the firmware THC on: target volts, arc scale, delay
    /// after each THC move starts (`p2`), rate (`p4` > 0, lower = faster).
    ThcParams { target: i32, factor: i32, delay: i32, rate: i32 },
    // ---- queued ----
    /// [FW][CAPTURE] 0x01: XY-only move in absolute steps; Z is left alone, so
    /// the controller's THC corrections stay. `thc`: firmware THC may move Z
    /// during it (after the 0xCA delay).
    XyMove { x: i32, y: i32, thc: bool, speed: u16 },
    /// [FW][CAPTURE] 0x06: set the X, Y, Z, A step counters.
    SetCounters { steps: [i32; 4] },
    /// [BENCH] 4-axis absolute move in steps. `speed` = index into the firmware speed table (0..=380, larger = faster; see `speed_table`). Above 380 the firmware reads past the table.
    MoveTo { steps: [i32; 4], speed: u16 },
    /// [FW] pin, [HOST] polarity: queued output on/off. n = 1 (torch) or 2.
    Output { n: u8, on: bool },
    /// [BOTH] wait for input 1 or 2 (2 = ARC OK).
    WaitInput { n: u8 },
    /// [HOST] dwell, units as the host's `p0` (believed ms).
    Dwell { ms: i32 },
    /// [FW] synchronisation marker.
    Sync,
    /// Escape hatch for experiments: raw command byte and params.
    Raw(Request),
}

impl Command {
    pub fn request(&self) -> Request {
        use Command::*;
        match *self {
            Poll => Request::new(0xC9),
            Version => Request::new(0xFD),
            Diagnostics => Request::new(0xFE),
            Resume => Request::new(0xCB),
            ClearStop => Request::new(0xCC),
            ClearRun => Request::new(0xD7),
            SmoothStop { speed } => Request::new(200).with(4, speed as i32),
            LoadParams { config, mode, invert_inputs } => {
                Request::new(0xCD).with(0, config as i32).with(1, mode).with(2, invert_inputs as i32)
            }
            SpeedOffset { offset } => Request::new(0xCE).with(0, offset),
            PlasmaStart { on } => Request::new(if on { 0xCF } else { 0xD0 }),
            ArcScale { factor } => Request::new(0xCA).with(0, 0).with(1, factor).with(2, 0).with(4, 0),
            ThcParams { target, factor, delay, rate } => {
                Request::new(0xCA).with(0, target).with(1, factor).with(2, delay).with(4, rate.max(1))
            }
            XyMove { x, y, thc, speed } => {
                Request::new(0x01).with(0, x).with(1, y).with(2, thc as i32).with(4, speed.min(crate::speed_table::MAX_INDEX) as i32)
            }
            SetCounters { steps } => Request::new(0x06).with(0, steps[0]).with(1, steps[1]).with(2, steps[2]).with(3, steps[3]),
            OutputNow { n, on } => Request::new(match (n, on) {
                (1, true) => 0xD2,
                (1, false) => 0xD3,
                (_, true) => 0xD4,
                (_, false) => 0xD5,
            }),
            MoveTo { steps, speed } => {
                let mut r = Request::new(0x1E);
                r.p[..4].copy_from_slice(&steps);
                r.p[4] = speed.min(crate::speed_table::MAX_INDEX) as i32;
                r
            }
            Output { n, on } => Request::new(match (n, on) {
                (1, true) => 0x11,
                (1, false) => 0x12,
                (_, true) => 0x13,
                (_, false) => 0x14,
            }),
            WaitInput { n } => Request::new(0x18).with(0, n as i32),
            Dwell { ms } => Request::new(0x0A).with(0, ms),
            Sync => Request::new(100),
            Raw(r) => r,
        }
    }

    pub fn is_queued(&self) -> bool {
        let c = self.request().cmd;
        matches!(c, 0x01..=0x18 | 0x1E | 0x1F | 100)
    }
}

/// Decoded default reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    pub steps: [i32; 4],
    pub queued: u16,
    pub event: u8,
}

impl From<Reply> for Status {
    fn from(r: Reply) -> Self {
        Self {
            steps: [r.s[0], r.s[1], r.s[2], r.s[3]],
            queued: r.s[4] as u16,
            event: r.event,
        }
    }
}

/// Bits of the 0xCD `config` word (firmware RAM 0x20000020).
pub mod cfg_bits {
    /// [FW+HOST] RS485 plasma interface enabled. The firmware then expects a
    /// reply frame from the interface regularly and **brakes all motion**
    /// (flags 0x20000) whenever none arrives for ~30 poll periods.
    pub const RS485: u32 = 0x2_0000;
    /// [FW+HOST][CAPTURE] ohmic sensing through the Plasma Interface: the
    /// frame's bit 7 shows as flag 0x800 (ohmic contact) while the torch is
    /// off. MyPlasm sets it with its Ohmic checkbox (0x20006 → 0x30006).
    pub const RS485_OHMIC: u32 = 0x1_0000;
    /// [FW][CAPTURE] reverse the Z motor (DIR pin) in the firmware; bits
    /// 0–3 are X, Y, Z, A. MyPlasm sends 0x20006 (Y and Z).
    pub const REVERSE_Z: u32 = 0x4;
}

/// Controller flags word (firmware RAM 0x20000024), returned as `s2` of the
/// 0xFE diagnostics reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Diag {
    /// Raw arc voltage from the RS485 interface (after calibration; 999 = over range).
    pub arc_raw: i32,
    /// Second RS485 value (9999 when not available).
    pub aux_raw: i32,
    pub flags: u32,
}

impl Diag {
    /// Inputs 0–7 after the 0xCD polarity mask (only sampled once a parameter
    /// set has been loaded). Order as `mp_core::config::INPUT_NAMES`.
    pub fn input(&self, i: usize) -> bool {
        self.flags & (1 << i) != 0
    }
    /// Pin 11 (Out1) / pin 10 (Out2) output latch.
    pub fn output(&self, n: u8) -> bool {
        self.flags & if n == 1 { 0x4_0000 } else { 0x8_0000 } != 0
    }
    pub fn rs485_ok(&self) -> bool {
        self.flags & 0x400 != 0
    }
    pub fn arc_ok_rs485(&self) -> bool {
        self.flags & 0x800 != 0
    }
    /// Plasma Interface start is on (flag 0x100, set by 0xCF).
    pub fn plasma_start(&self) -> bool {
        self.flags & 0x100 != 0
    }
    /// Plasma Interface: torch on and arc voltage in range (21–199) for a
    /// moment – the interface's ARC OK.
    pub fn arc_on_rs485(&self) -> bool {
        self.flags & 0x1000 != 0
    }
    pub fn stopped(&self) -> bool {
        self.flags & 0x1_0000 != 0
    }
    pub fn braking(&self) -> bool {
        self.flags & 0x2_0000 != 0
    }
    /// A parameter set (0xCD) has been loaded since power-on; inputs are live.
    pub fn params_loaded(&self) -> bool {
        self.flags & 0x10_0000 != 0
    }
}

impl From<Reply> for Diag {
    fn from(r: Reply) -> Self {
        Self { arc_raw: r.s[0], aux_raw: r.s[1], flags: r.s[2] as u32 }
    }
}

/// Device motion queue size and the host's "nearly full" threshold.
pub const QUEUE_SIZE: u16 = 2400;
pub const QUEUE_HIGH_WATER: u16 = 2320;
