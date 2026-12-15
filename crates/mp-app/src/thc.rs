//! Torch height control (THC): the control loop, plus the simulation's
//! uneven plate and arc-voltage model so it can be watched without a machine.
//!
//! The arc voltage rises with the torch height (~8 V/mm) and when the torch
//! slows down (corners: the kerf widens and the arc stretches). THC moves Z
//! to hold the voltage at the target, so the torch follows the plate.
//! Anti-dive holds Z while the machine is slower than the cut speed, or the
//! slow-down would be read as "too high" and the torch would dive.

use mp_core::config::ThcConfig;

/// Arc voltage model of the simulation: volts at 0 mm and per mm of height.
pub const SIM_V0: f64 = 75.0;
pub const SIM_V_PER_MM: f64 = 8.0;
/// Extra volts when the torch stands still (scaled by how much slower than
/// the cut speed it moves).
pub const SIM_V_SLOW: f64 = 18.0;
/// THC waits this long after the cut starts (arc settling) [s].
pub const THC_DELAY_S: f64 = 0.5;
/// No correction within ± this many volts of the target.
pub const DEADBAND_V: f64 = 1.0;
/// Z speed per volt of error [mm/s per V].
const GAIN: f64 = 2.5;
/// Fastest THC Z speed at THC speed 100 [mm/s] (doubled with High speed THC).
const MAX_ZS: f64 = 15.0;

/// The simulated sheet as it lies on the slats: tilted a little, bowed, with
/// a few heat bumps (up to a few mm), different on each start of PlasmLogic.
/// Seed 0 = flat (tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct SimSheet(pub u64);

impl SimSheet {
    /// A new sheet for this start.
    pub fn random() -> Self {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        SimSheet(t | 1)
    }

    /// Numbers -1..1 from the seed.
    fn nums(&self) -> [f64; 16] {
        let mut s = self.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut out = [0.0; 16];
        for v in &mut out {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            *v = (s >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
        }
        out
    }

    /// Height of the sheet's top above flat [mm] at machine X/Y.
    pub fn dz(&self, x: f64, y: f64) -> f64 {
        if self.0 == 0 {
            return 0.0;
        }
        use std::f64::consts::PI;
        let n = self.nums();
        let (x, y) = (x.max(0.0), y.max(0.0));
        // It lies on the slats, so it only rises: a tilt of up to 0.5 mm per
        // metre each way, a bow of up to 1 mm, and three heat bumps.
        let mut z = 0.5 * n[0].abs() * x / 1000.0 + 0.5 * n[1].abs() * y / 1000.0;
        z += n[2].abs() * (PI * x / 1400.0 + n[3]).sin().powi(2) * (PI * y / 1100.0).sin().powi(2);
        for k in 0..3 {
            let (cx, cy) = (600.0 + 550.0 * n[4 + k * 4], 450.0 + 400.0 * n[5 + k * 4]);
            let r = 140.0 + 60.0 * n[6 + k * 4];
            let h = 0.2 + 0.6 * n[7 + k * 4].abs();
            let d2 = ((x - cx).powi(2) + (y - cy).powi(2)) / (r * r);
            z += h * (-d2).exp();
        }
        z
    }
    /// Scatter of one touch-off (switch, spatter): up to ±0.04 mm.
    pub fn probe_noise(&self, k: u64) -> f64 {
        if self.0 == 0 {
            return 0.0;
        }
        SimSheet(self.0 ^ k.wrapping_mul(0xD1B5_4A32_D192_ED03)).nums()[0] * 0.04
    }
}

/// Height of the simulated plate's surface above flat [mm] at machine X/Y:
/// slow hills and valleys of about ±3 mm.
pub fn plate_dz(x: f64, y: f64) -> f64 {
    use std::f64::consts::TAU;
    2.0 * (TAU * x / 180.0).sin() * (TAU * y / 140.0 + 0.6).sin() + 0.8 * (TAU * x / 53.0 + 1.3).sin() + 0.5 * (TAU * y / 37.0).cos()
}

/// Simulated arc voltage for a torch `h` mm above the plate moving at
/// `speed_ratio` of the cut speed.
pub fn sim_volts(h: f64, speed_ratio: f64, t: f64) -> f64 {
    let noise = 0.35 * (t * 31.0).sin() * (t * 7.3).cos() + 0.2 * (t * 57.0).sin();
    SIM_V0 + SIM_V_PER_MM * h.max(0.0) + SIM_V_SLOW * (1.0 - speed_ratio.clamp(0.0, 1.0)) + noise
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThcState {
    /// Torch off, or THC not enabled for this cut.
    #[default]
    Off,
    /// Arc settling after the cut started.
    Waiting,
    /// Within the deadband: no correction needed.
    OnTarget,
    /// Moving Z up / down.
    Raising,
    Lowering,
    /// Anti-dive: slower than the cut speed, Z held.
    AntiDive,
    /// Voltage outside the window (arc lost, off the plate): Z held.
    OutOfWindow,
}

impl ThcState {
    pub fn label(self) -> &'static str {
        match self {
            ThcState::Off => "off",
            ThcState::Waiting => "waiting for the arc to settle",
            ThcState::OnTarget => "on target",
            ThcState::Raising => "raising",
            ThcState::Lowering => "lowering",
            ThcState::AntiDive => "anti-dive hold (slowing down)",
            ThcState::OutOfWindow => "hold – voltage outside the window",
        }
    }
}

/// What the screen shows about height control (simulation for now).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ThcView {
    /// Arc voltage (0 with the torch off).
    pub volts: f64,
    /// Voltage THC holds (0 = not set yet).
    pub target: f64,
    /// Machine Z of the plate surface under the torch.
    pub plate_z: f64,
    /// Torch tip above the plate surface [mm].
    pub height: f64,
    /// Speed / cut speed.
    pub speed_ratio: f64,
    pub state: ThcState,
    /// Total correction since the cut started [mm].
    pub offset: f64,
    /// The torch tip touched the plate.
    pub touching: bool,
}

/// The height-control decision: Z speed [mm/s] for an arc voltage `volts`
/// (target `target`) while moving at `speed_ratio` of the cut speed.
pub fn control(cfg: &ThcConfig, volts: f64, target: f64, speed_ratio: f64) -> (f64, ThcState) {
    if volts < cfg.voltage_min || volts > cfg.voltage_max {
        return (0.0, ThcState::OutOfWindow);
    }
    if speed_ratio < 1.0 - cfg.anti_dive_pct / 100.0 {
        return (0.0, ThcState::AntiDive);
    }
    let err = volts - target;
    if err.abs() <= DEADBAND_V {
        return (0.0, ThcState::OnTarget);
    }
    let max = MAX_ZS * (cfg.speed as f64 / 100.0) * if cfg.high_speed { 2.0 } else { 1.0 };
    let vz = (-(err - DEADBAND_V * err.signum()) * GAIN).clamp(-max, max);
    (vz, if vz > 0.0 { ThcState::Raising } else { ThcState::Lowering })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ThcConfig {
        ThcConfig { anti_dive_pct: 8.0, speed: 90, ..ThcConfig::default() }
    }

    #[test]
    fn too_high_lowers_too_low_raises() {
        let (vz, s) = control(&cfg(), 100.0, 95.0, 1.0);
        assert!(vz < 0.0 && s == ThcState::Lowering);
        let (vz, s) = control(&cfg(), 90.0, 95.0, 1.0);
        assert!(vz > 0.0 && s == ThcState::Raising);
        assert_eq!(control(&cfg(), 95.6, 95.0, 1.0).1, ThcState::OnTarget);
    }

    #[test]
    fn anti_dive_and_window_hold_z() {
        // A corner at 60 % speed: the voltage rises, but Z must not dive.
        assert_eq!(control(&cfg(), 110.0, 95.0, 0.6), (0.0, ThcState::AntiDive));
        assert_eq!(control(&cfg(), 230.0, 95.0, 1.0), (0.0, ThcState::OutOfWindow));
    }

    #[test]
    fn closed_loop_follows_the_plate() {
        // Cut along X at 2540 mm/min over the simulated plate: THC keeps the
        // height near 2.5 mm (95 V) although the plate moves ±3 mm.
        let c = cfg();
        let (mut x, y, dt, v) = (0.0, 100.0, 0.004, 2540.0 / 60.0);
        let mut z = plate_dz(x, y) + 2.5;
        let mut worst: f64 = 0.0;
        let mut t = 0.0;
        while x < 400.0 {
            x += v * dt;
            t += dt;
            let h = z - plate_dz(x, y);
            let (vz, _) = control(&c, sim_volts(h, 1.0, t), 95.0, 1.0);
            z += vz * dt;
            if x > 20.0 {
                worst = worst.max((h - 2.5).abs());
            }
        }
        assert!(worst < 0.6, "height error {worst:.2} mm");
    }
}
