//! Machine-level API. The app talks only to `MachineDriver`, so supporting
//! another controller means writing one more implementation of it.

use crate::command::{Command, Status, QUEUE_HIGH_WATER};
use crate::frame::{Link, LinkStats};
use crate::plan::{self, Item, Kin};
use crate::transport::Transport;
use crate::Result;
use mp_core::config::MachineConfig;
use mp_core::toolpath::Op;
use mp_core::Point;
use std::time::{Duration, Instant};

/// How long the motion queue may stay full without draining before we give up.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Height-controlled cuts are queued in pieces of about this long [s] ...
pub const THC_PIECE_S: f64 = 0.04;
/// ... but at least this long [mm].
pub const THC_PIECE_MIN_MM: f64 = 1.5;

pub trait MachineDriver {
    fn firmware_version(&mut self) -> Result<String>;
    fn status(&mut self) -> Result<Status>;
    fn link_stats(&self) -> LinkStats;
    /// Stream operations to the controller, respecting its queue depth.
    /// `progress` gets the index of the op just sent; return `false` to abort.
    /// Returns `Ok(false)` if aborted.
    fn run(&mut self, ops: &[Op], progress: &mut dyn FnMut(usize) -> bool) -> Result<bool>;
    fn set_output_now(&mut self, n: u8, on: bool) -> Result<()>;
}

/// Driver for the stock MyPlasm controller firmware.
pub struct StockDriver<T: Transport> {
    pub link: Link<T>,
    pub cfg: MachineConfig,
    /// Machine position in mm tracked on the host (the controller works in steps).
    pos: [f64; 3],
    /// Step counters at machine 0 (homing sets it; queued 0x06 can renumber
    /// the counters, see `renumber_z`).
    pub origin: [i32; 4],
    /// Controller THC for the job being compiled: cuts become XY-only moves
    /// (0x01) and the firmware moves Z. Set by the app per job.
    pub fw_thc: bool,
    /// Height map the cuts follow, and the plate Z the job's heights are
    /// measured from (work Z 0, or the last probe's map height).
    pub zmap: Option<(mp_core::heightmap::HeightMap, f64)>,
    /// Ops (by tag) the map leaves alone: scribe / marker paths when they
    /// don't follow it.
    pub zmap_skip: Vec<bool>,
    /// Z is homed: its counter is real, so moves stop at the top of travel.
    pub z_homed: bool,
    /// Cuts in short pieces (Z nudges while running take effect sooner).
    pub fine_cuts: bool,
}

impl<T: Transport> StockDriver<T> {
    pub fn new(t: T, cfg: MachineConfig) -> Self {
        Self { link: Link::new(t), cfg, pos: [0.0; 3], origin: [0; 4], fw_thc: false, zmap: None, zmap_skip: vec![], fine_cuts: false, z_homed: false }
    }

    pub fn send(&mut self, c: Command) -> Result<Status> {
        Ok(self.link.transact(c.request())?.into())
    }

    pub fn kin(&self) -> Kin {
        Kin::new([self.cfg.x.steps_per_mm(), self.cfg.y.steps_per_mm(), self.cfg.z.steps_per_mm()])
            .with_corners(self.cfg.corner_full_speed_deg, self.cfg.corner_slowdown)
            .with_accel([self.cfg.x.accel, self.cfg.y.accel, self.cfg.z.accel])
            .with_origin(self.origin, self.cfg.homing.dual_y)
            // Z's reverse is done in the firmware (0xCD bit 2), so its
            // counter always counts up with Z going up: the firmware THC
            // and its "never below counter 0" floor depend on that.
            .with_reverse([
                self.cfg.x.invert_dir,
                self.cfg.y.invert_dir,
                false,
                self.cfg.y.invert_dir ^ self.cfg.homing.y2_reverse,
            ])
    }

    /// Rapid path speed from `a` to `b` [mm/min]: as fast as each moving
    /// axis's max speed allows.
    fn rapid_feed(&self, a: [f64; 3], b: [f64; 3]) -> f64 {
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len < 1e-9 {
            return self.cfg.x.max_speed;
        }
        [&self.cfg.x, &self.cfg.y, &self.cfg.z]
            .iter()
            .zip(d)
            .filter(|(_, di)| di.abs() > 1e-9)
            .map(|(ax, di)| ax.max_speed / (di.abs() / len))
            .fold(f64::INFINITY, f64::min)
    }

    /// Plan `ops` (machine coordinates) into queued firmware commands, each
    /// tagged with `tag_offset + index` of the op it came from. Moves get
    /// host-planned braking at corners and before stops (see `plan`).
    pub fn compile(&self, start: [f64; 3], ops: &[Op], tag_offset: usize) -> Vec<(Command, usize)> {
        let mut items = vec![];
        // Controller THC: tags of cuts (and whether THC is on for them).
        let fw = self.fw_thc && self.cfg.thc.controller_thc_blocked(self.cfg.homing.dual_y).is_none();
        let mut fw_cut: std::collections::HashMap<usize, bool> = Default::default();
        let mut p = start;
        // Height map (not with controller THC, which owns Z): every height
        // is moved by the plate's rise at that XY; `base` = the height
        // asked for, before the map.
        let zmap = if fw { None } else { self.zmap.as_ref() };
        let floor = self.cfg.z.soft_min;
        let dz = |x: f64, y: f64, tag: usize| match zmap {
            Some((m, r)) if !self.zmap_skip.get(tag).copied().unwrap_or(false) => m.at(x, y) - r,
            _ => 0.0,
        };
        let mut base = p[2] - dz(p[0], p[1], tag_offset);
        for (i, op) in ops.iter().enumerate() {
            let tag = tag_offset + i;
            match *op {
                Op::Rapid(Point { x, y }) | Op::RapidAbs(Point { x, y }) => {
                    let feed = self.rapid_feed(p, [x, y, p[2]]);
                    p = [x, y, p[2]];
                    items.push((Item::Move { to: p, feed }, tag));
                }
                Op::Z { height, feed } => {
                    base = height;
                    p[2] = if zmap.is_some() { (height + dz(p[0], p[1], tag)).max(floor) } else { height };
                    items.push((Item::Move { to: p, feed }, tag));
                }
                Op::ZAtLeast { height, feed } => {
                    // Already above the travel height: stay there.
                    let h = if zmap.is_some() { (height + dz(p[0], p[1], tag)).max(floor) } else { height };
                    if p[2] < h - 1e-6 {
                        p[2] = h;
                        items.push((Item::Move { to: p, feed }, tag));
                    }
                    base = p[2] - dz(p[0], p[1], tag);
                }
                Op::Park { x, y, z } => {
                    p[2] = z.unwrap_or(self.cfg.z.soft_max);
                    base = p[2];
                    items.push((Item::Move { to: p, feed: self.cfg.z.max_speed }, tag));
                    if x.is_some() || y.is_some() {
                        let to = [x.unwrap_or(p[0]), y.unwrap_or(p[1]), p[2]];
                        let feed = self.rapid_feed(p, to);
                        p = to;
                        items.push((Item::Move { to: p, feed }, tag));
                    }
                }
                Op::ZTop { feed } => {
                    p[2] = self.cfg.z.soft_max;
                    base = p[2];
                    items.push((Item::Move { to: p, feed }, tag));
                }
                Op::Cut { to, feed, thc } => {
                    let mz = |x: f64, y: f64| if zmap.is_some() { (base + dz(x, y, tag)).max(floor) } else { p[2] };
                    let end = [to.x, to.y, mz(to.x, to.y)];
                    // Height control: short pieces, so the host can put its
                    // Z correction on each one as it streams them.
                    if fw {
                        fw_cut.insert(tag, thc);
                    }
                    let n = if thc && self.cfg.thc.interface_enabled && !fw {
                        let len = (end[0] - p[0]).hypot(end[1] - p[1]);
                        let piece = (feed / 60.0 * THC_PIECE_S).max(THC_PIECE_MIN_MM);
                        ((len / piece).ceil() as usize).max(1)
                    } else {
                        1
                    };
                    // Following the map: pieces short enough to track the plate.
                    let len = (end[0] - p[0]).hypot(end[1] - p[1]);
                    let n = if zmap.is_some() || self.fine_cuts { n.max((len / mp_core::heightmap::MAP_PIECE_MM).ceil() as usize) } else { n };
                    for j in 1..=n {
                        let t = j as f64 / n as f64;
                        let (qx, qy) = (p[0] + (end[0] - p[0]) * t, p[1] + (end[1] - p[1]) * t);
                        let q = if j == n { end } else { [qx, qy, mz(qx, qy)] };
                        items.push((Item::Move { to: q, feed }, tag));
                    }
                    p = end;
                }
                // Probing uses jump-table commands not decoded yet: skipped,
                // and the job keeps the programmed heights.
                Op::ProbeMaterial => log::warn!("material probing not implemented for stock firmware yet"),
                // Plasma Interface: 0xCF / 0xD0 are immediate commands; the
                // streamer sends them once the machine stands still and
                // waits for the arc itself (flag 0x1000).
                Op::TorchOn { .. } if self.cfg.thc.torch_via_rs485() => {
                    items.push((Item::Other(Command::PlasmaStart { on: true }), tag));
                }
                Op::TorchOff if self.cfg.thc.torch_via_rs485() => {
                    items.push((Item::Other(Command::PlasmaStart { on: false }), tag));
                }
                Op::TorchOn { wait_arc_ok } => {
                    items.push((Item::Other(Command::Output { n: 1, on: true }), tag));
                    if wait_arc_ok {
                        items.push((Item::Other(Command::WaitInput { n: 2 }), tag));
                    }
                }
                Op::TorchOff => items.push((Item::Other(Command::Output { n: 1, on: false }), tag)),
                Op::Dwell { ms } => items.push((Item::Other(Command::Dwell { ms: ms as i32 }), tag)),
                Op::Output { n, on } => items.push((Item::Other(Command::Output { n, on }), tag)),
                // Expander ops run host-side between chunks.
                Op::PathStart { .. } | Op::ExpOutput { .. } | Op::ExpWait { .. } => {}
                // Logic ops are run by the host (HwJob), never compiled.
                Op::SkipUnless { .. } | Op::Skip(_) | Op::Halt { .. } | Op::Warn(_) | Op::SetVar { .. } => {}
            }
        }
        // Z never past the top of travel (Z soft limit max, the home switch)
        // nor below the lowest Z, whatever the heights, map or probe say.
        let (lo, hi) = (self.cfg.z.soft_min.min(self.cfg.z.soft_max), self.cfg.z.soft_max);
        for (it, _) in items.iter_mut().filter(|_| self.z_homed) {
            if let Item::Move { to, .. } = it {
                to[2] = to[2].clamp(lo, hi);
            }
        }
        let out = plan::plan(start, &items, &self.kin());
        if fw_cut.is_empty() {
            return out;
        }
        // Cuts as XY-only moves: Z stays where the firmware THC put it. THC
        // only on pieces near the cut speed (anti-dive: corners and slow
        // ends hold the height).
        let mut cruise: std::collections::HashMap<usize, f64> = Default::default();
        for (c, tag) in &out {
            if let (Command::MoveTo { speed, .. }, true) = (c, fw_cut.contains_key(tag)) {
                let e = cruise.entry(*tag).or_insert(0.0);
                *e = e.max(crate::speed_table::steps_per_s(*speed));
            }
        }
        let keep = 1.0 - self.cfg.thc.anti_dive_pct.clamp(0.0, 100.0) / 100.0;
        out.into_iter()
            .map(|(c, tag)| match (c, fw_cut.get(&tag)) {
                (Command::MoveTo { steps, speed }, Some(&thc)) => {
                    let fast = crate::speed_table::steps_per_s(speed) >= cruise.get(&tag).copied().unwrap_or(0.0) * keep - 1e-9;
                    (Command::XyMove { x: steps[0], y: steps[1], thc: thc && fast, speed }, tag)
                }
                (c, _) => (c, tag),
            })
            .collect()
    }

    /// Renumber the Z step counter (queued 0x06) so it reads 0 at machine Z
    /// `z0` and counts up from there. The position does not change. The
    /// firmware THC never takes Z below counter 0, so with `z0` = the lowest
    /// Z it can't drive the torch into the slats. Only while standing still.
    pub fn renumber_z(&mut self, z0: f64) -> Result<()> {
        let st = self.send(Command::Poll)?;
        if st.queued != 0 {
            return Err(crate::DeviceError::Other("can't renumber Z while moving".into()));
        }
        let kin = self.kin();
        let want = -kin.sign[2] * (z0 * kin.spm[2]).round() as i32;
        let delta = want - self.origin[2];
        if delta == 0 {
            return Ok(());
        }
        let mut s = st.steps;
        s[2] += delta;
        self.send(Command::Resume)?;
        self.send(Command::SetCounters { steps: s })?;
        for _ in 0..50 {
            if self.send(Command::Poll)?.steps[2] == s[2] {
                self.origin[2] = want;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(crate::DeviceError::Other("controller did not take the new Z count".into()))
    }

    /// Controller THC on for a job: target volts and rate (0xCA).
    pub fn load_fw_thc(&mut self, target: f64) -> Result<()> {
        let t = &self.cfg.thc;
        let c = Command::ThcParams { target: target.round() as i32, factor: t.arc_scale_factor(), delay: t.fw_delay.max(0), rate: t.fw_rate() };
        self.send(c).map(|_| ())
    }

    /// Send a queued command, waiting while the controller's queue is nearly full.
    /// Fails if the queue makes no progress for `STALL_TIMEOUT` (machine stopped,
    /// E-stop, waiting for an ARC OK that never comes, ...).
    fn queue(&mut self, c: Command) -> Result<()> {
        let mut last = (u16::MAX, Instant::now());
        loop {
            let st = self.send(Command::Poll)?;
            if st.queued < QUEUE_HIGH_WATER {
                break;
            }
            if st.queued != last.0 {
                last = (st.queued, Instant::now());
            } else if last.1.elapsed() > STALL_TIMEOUT {
                return Err(crate::DeviceError::Other(format!(
                    "controller queue stalled at {} entries for {:?}",
                    st.queued, STALL_TIMEOUT
                )));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.send(c).map(|_| ())
    }

    /// Current machine position in mm, from the controller's step counters
    /// (index 0/1/2 = X/Y/Z, verified on the board's PUL/DIR LEDs).
    pub fn position_mm(&mut self) -> Result<([f64; 3], Status)> {
        let st = self.send(Command::Poll)?;
        Ok((self.kin().mm(st.steps), st))
    }

    /// Planned absolute move [mm] that ends with a controlled stop (step jog,
    /// "go to" buttons).
    pub fn move_planned(&mut self, to: [f64; 3], feed: f64) -> Result<()> {
        self.send(Command::Resume)?;
        let cmds = plan::plan(self.pos, &[(Item::Move { to, feed }, 0)], &self.kin());
        for (c, _) in cmds {
            self.queue(c)?;
        }
        self.pos = to;
        Ok(())
    }

    /// Start a continuous jog toward `target` [mm] at `feed`: queues the first
    /// `MAX_SEG_STEPS`-sized piece. Long jogs are streamed piece by piece with
    /// `jog_segment` while the key is held; end with `smooth_stop`.
    pub fn jog_start(&mut self, target: [f64; 3], feed: f64) -> Result<()> {
        self.send(Command::Resume)?;
        let from = self.pos;
        let to = self.jog_piece(from, target, f64::INFINITY);
        self.jog_segment(from, to, feed).map(|_| ())
    }

    /// The point at most `max_mm` (and `MAX_SEG_STEPS`) from `from` toward `target`.
    pub fn jog_piece(&self, from: [f64; 3], target: [f64; 3], max_mm: f64) -> [f64; 3] {
        let kin = self.kin();
        let d: Vec<f64> = (0..3).map(|i| target[i] - from[i]).collect();
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let n = (0..3).map(|i| (d[i] * kin.spm[i]).abs()).fold(0.0, f64::max);
        if len < 1e-9 {
            return target;
        }
        let max_by_steps = len * plan::MAX_SEG_STEPS as f64 / n.max(1.0);
        let l = len.min(max_mm).min(max_by_steps);
        if l >= len {
            return target;
        }
        [from[0] + d[0] / len * l, from[1] + d[1] / len * l, from[2] + d[2] / len * l]
    }

    /// Queue one straight jog piece `from` → `to` [mm] at `feed` (no ramp
    /// planning: the firmware ramps up to the index and runs on through the
    /// next piece at the same index). Returns the controller status.
    pub fn jog_segment(&mut self, from: [f64; 3], to: [f64; 3], feed: f64) -> Result<Status> {
        let kin = self.kin();
        let d: Vec<f64> = (0..3).map(|i| to[i] - from[i]).collect();
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let n = (0..3).map(|i| (d[i] * kin.spm[i]).abs()).fold(0.0, f64::max);
        if n < 1.0 {
            return self.send(Command::Poll);
        }
        let speed = crate::speed_table::index_for(feed / 60.0 * n / len);
        let st = self.send(Command::MoveTo { steps: kin.steps(to), speed })?;
        self.pos = to;
        Ok(st)
    }

    /// Controlled stop: the firmware brakes at its normal ramp rate, then
    /// throws away the rest of its queue (0xC8, see docs/PROTOCOL.md).
    pub fn smooth_stop(&mut self) -> Result<()> {
        self.send(Command::SmoothStop { speed: plan::STOP_INDEX }).map(|_| ())
    }

    /// Torch (and marker) off now, then a controlled stop of all motion.
    pub fn halt(&mut self) -> Result<()> {
        // The interface's plasma start is not cleared by any stop in the
        // firmware: always switch it off first.
        if self.cfg.thc.interface_enabled {
            self.send(Command::PlasmaStart { on: false })?;
        }
        self.send(Command::OutputNow { n: 1, on: false })?;
        let marker = self.cfg.io.marker_output();
        if marker != 1 && !self.cfg.io.during_work_outputs().contains(&marker) {
            self.send(Command::OutputNow { n: marker, on: false })?;
        }
        if let Some(pen) = self.cfg.io.pen_output() {
            if pen != 1 && !self.cfg.io.during_work_outputs().contains(&pen) {
                self.send(Command::OutputNow { n: pen, on: false })?;
            }
        }
        // Firmware THC off at once.
        if self.fw_thc {
            self.load_arc_scale()?;
        }
        self.smooth_stop()
    }

    /// Fire / stop the torch now: the Plasma Interface's plasma start when it
    /// fires the torch, else OUT1. Off always clears both, so a torch can't
    /// be left on by the other route.
    pub fn set_torch_now(&mut self, on: bool) -> Result<()> {
        if self.cfg.thc.torch_via_rs485() {
            self.send(Command::PlasmaStart { on })?;
            if on {
                return Ok(());
            }
            if self.cfg.io.out1 != mp_core::config::OutputMode::PlasmaOnOff {
                return Ok(());
            }
        }
        self.send(Command::OutputNow { n: 1, on }).map(|_| ())
    }

    /// Load our parameter set (0xCD) into the controller. This replaces
    /// whatever MyPlasmCNC.exe left there, e.g. an enabled RS485 interface
    /// with no unit attached, which makes the firmware brake every ~0.75 s.
    pub fn load_params(&mut self) -> Result<()> {
        use crate::command::cfg_bits;
        let mut config = 0;
        if self.cfg.thc.interface_enabled {
            config |= cfg_bits::RS485;
            // Ohmic contact over RS485 (for cutting or the height map).
            if self.cfg.sensing.ohmic || self.cfg.height_map.sense == mp_core::heightmap::MapSense::Ohmic {
                config |= cfg_bits::RS485_OHMIC;
            }
        }
        // Z reverse in the firmware (see `kin`).
        if self.cfg.z.invert_dir {
            config |= cfg_bits::REVERSE_Z;
        }
        let invert = self.cfg.io.inputs_nc.iter().enumerate().fold(0u8, |m, (i, &nc)| m | ((nc as u8) << i));
        self.send(Command::LoadParams { config, mode: 0, invert_inputs: invert })?;
        // Speeds exactly as sent (see Command::SpeedOffset).
        self.send(Command::SpeedOffset { offset: 0 })?;
        self.load_arc_scale()
    }

    /// Set the firmware's arc-voltage scale (0xCA) from the settings, so it
    /// reports torch volts. Also switches the firmware's own THC off.
    pub fn load_arc_scale(&mut self) -> Result<()> {
        self.send(Command::ArcScale { factor: self.cfg.thc.arc_scale_factor() }).map(|_| ())
    }

    /// Controller flags, inputs and RS485 values (0xFE).
    pub fn diagnostics(&mut self) -> Result<crate::command::Diag> {
        Ok(self.link.transact(Command::Diagnostics.request())?.into())
    }

    /// Tell the host-side position tracker where the machine is (after polling).
    pub fn set_tracked_position(&mut self, mm: [f64; 3]) {
        self.pos = mm;
    }

    pub fn tracked_position(&self) -> [f64; 3] {
        self.pos
    }
}

impl<T: Transport> MachineDriver for StockDriver<T> {
    fn firmware_version(&mut self) -> Result<String> {
        let r = self.link.transact(Command::Version.request())?;
        Ok(format!("{}.{}.{}", r.s[0], r.s[1], r.s[2]))
    }

    fn status(&mut self) -> Result<Status> {
        self.send(Command::Poll)
    }

    fn link_stats(&self) -> LinkStats {
        self.link.stats
    }

    fn run(&mut self, ops: &[Op], progress: &mut dyn FnMut(usize) -> bool) -> Result<bool> {
        self.send(Command::Resume)?;
        let cmds = self.compile(self.pos, ops, 0);
        for (c, tag) in cmds {
            self.queue(c)?;
            if !progress(tag) {
                return Ok(false);
            }
        }
        self.queue(Command::Sync)?;
        Ok(true)
    }

    /// The controller's output pin `n` (1 = OUT1, 2 = OUT2), now.
    fn set_output_now(&mut self, n: u8, on: bool) -> Result<()> {
        self.send(Command::OutputNow { n, on }).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::SimController;
    use mp_core::config::CutParams;
    use mp_core::{Job, Polyline};

    fn square_job() -> Vec<Op> {
        let sq = Polyline::new(vec![
            Point::new(10., 10.),
            Point::new(60., 10.),
            Point::new(60., 60.),
            Point::new(10., 60.),
            Point::new(10., 10.),
        ]);
        let mut cfg = MachineConfig::default();
        cfg.sensing.floating_switch = false;
        cfg.thc.wait_arc_ok = true;
        Job { paths: vec![sq] }.to_ops(&cfg, &CutParams::default())
    }

    /// Travel height is a minimum: Z already higher stays where it is.
    #[test]
    fn travel_height_is_a_minimum() {
        let d = StockDriver::new(SimController::new(), MachineConfig::default());
        let ops = [Op::ZAtLeast { height: 10.0, feed: 600.0 }, Op::Rapid(Point::new(50.0, 0.0))];
        let moves = |z: f64| d.compile([0.0, 0.0, z], &ops, 0).len();
        assert!(moves(5.0) > moves(40.0), "low: Z goes up first; high: straight to the move");
        assert_eq!(moves(40.0), moves(10.0), "at or above the height: no Z move");
    }

    #[test]
    fn homed_z_never_goes_past_the_top() {
        let mut d = StockDriver::new(SimController::new(), MachineConfig::default());
        d.z_homed = true;
        let ops = [Op::ZAtLeast { height: 15.0, feed: 600.0 }, Op::Z { height: 30.0, feed: 600.0 }];
        let top = d.cfg.z.soft_max;
        for c in d.compile([0.0, 0.0, -20.0], &ops, 0) {
            if let Command::MoveTo { steps, .. } = c.0 {
                assert!(d.kin().mm(steps)[2] <= top + 0.01, "Z {} past the top", d.kin().mm(steps)[2]);
            }
        }
    }

    #[test]
    fn version_via_sim() {
        let mut d = StockDriver::new(SimController::new(), MachineConfig::default());
        assert_eq!(d.firmware_version().unwrap(), "1.2.49");
    }

    #[test]
    fn job_streams_and_ends_at_last_point_with_torch_off() {
        let cfg = MachineConfig::default();
        let mut d = StockDriver::new(SimController::new(), cfg.clone());
        d.run(&square_job(), &mut |_| true).unwrap();
        let sim = d.link.transport_mut();
        sim.run_queue();
        let spm = cfg.x.steps_per_mm();
        // Closed square: the run-on goes on over its start, along the first side.
        let run_on = CutParams::default().run_on;
        assert_eq!(sim.steps[0], ((10.0 + run_on) * spm).round() as i32);
        assert_eq!(sim.steps[1], (10.0 * spm).round() as i32);
        assert!(!sim.outputs[0], "torch must be off at the end");
        let cmds: Vec<u8> = sim
            .log
            .iter()
            .filter(|r| Command::Raw(**r).is_queued())
            .map(|r| r.cmd)
            .collect();
        let on = cmds.iter().position(|&c| c == 0x11).unwrap();
        assert_eq!(cmds[on + 1], 0x18, "wait for ARC OK right after torch on");
    }

    #[test]
    fn plasma_interface_fires_over_rs485_not_output1() {
        let mut cfg = MachineConfig::default();
        cfg.thc.interface_enabled = true;
        let d = StockDriver::new(SimController::new(), cfg);
        let cmds: Vec<Command> = d.compile([0.0; 3], &square_job(), 0).into_iter().map(|(c, _)| c).collect();
        let on = cmds.iter().position(|c| *c == Command::PlasmaStart { on: true }).expect("plasma start on");
        let off = cmds.iter().position(|c| *c == Command::PlasmaStart { on: false }).expect("plasma start off");
        assert!(on < off);
        assert!(!cmds.iter().any(|c| matches!(c, Command::Output { n: 1, .. } | Command::WaitInput { .. })));
        assert!(!Command::PlasmaStart { on: true }.is_queued());
    }

    #[test]
    fn controller_thc_cuts_are_xy_only_moves() {
        let mut cfg = MachineConfig::default();
        cfg.thc.interface_enabled = true;
        cfg.thc.mode = mp_core::config::ThcMode::Controller;
        let mut d = StockDriver::new(SimController::new(), cfg);
        let soft: Vec<Command> = d.compile([0.0; 3], &square_job(), 0).into_iter().map(|(c, _)| c).collect();
        assert!(!soft.iter().any(|c| matches!(c, Command::XyMove { .. })), "only when the job asks for it");
        d.fw_thc = true;
        let cmds: Vec<Command> = d.compile([0.0; 3], &square_job(), 0).into_iter().map(|(c, _)| c).collect();
        assert!(cmds.iter().any(|c| matches!(c, Command::XyMove { thc: true, .. })), "THC on along the sides");
        assert!(cmds.iter().any(|c| matches!(c, Command::XyMove { thc: false, .. })), "held in slow corners");
        let on = cmds.iter().position(|c| *c == Command::PlasmaStart { on: true }).unwrap();
        let off = cmds.iter().position(|c| *c == Command::PlasmaStart { on: false }).unwrap();
        let first = on + cmds[on..].iter().position(|c| matches!(c, Command::XyMove { .. })).unwrap();
        assert!(cmds[first..off].iter().all(|c| !matches!(c, Command::MoveTo { .. })), "no Z-carrying move once cutting");
        assert_eq!(Command::XyMove { x: 1, y: 2, thc: true, speed: 5 }.request().cmd, 0x01);
        // Two Y motors: XY-only moves would leave the second one behind.
        d.cfg.homing.dual_y = true;
        let cmds: Vec<Command> = d.compile([0.0; 3], &square_job(), 0).into_iter().map(|(c, _)| c).collect();
        assert!(!cmds.iter().any(|c| matches!(c, Command::XyMove { .. })));
    }

    #[test]
    fn renumber_z_keeps_the_position() {
        let mut cfg = MachineConfig::default();
        cfg.z.invert_dir = true;
        let mut d = StockDriver::new(SimController::new(), cfg.clone());
        d.origin = [0, 0, 1234, 0];
        d.link.transport_mut().steps = [500, 600, 1234 - 4000, 0];
        let before = d.position_mm().unwrap().0;
        d.renumber_z(cfg.z.soft_min).unwrap();
        let st = d.send(Command::Poll).unwrap();
        let after = d.kin().mm(st.steps);
        for i in 0..3 {
            assert!((before[i] - after[i]).abs() < 1e-6, "axis {i} kept");
        }
        // Z counter 0 is the lowest Z, and it counts up going up.
        assert_eq!(d.kin().steps([0.0, 0.0, cfg.z.soft_min])[2], 0);
        assert!(st.steps[2] > 0);
        assert_eq!((st.steps[0], st.steps[1]), (500, 600), "X and Y counters untouched");
    }
    #[test]
    fn load_params_sets_arc_scale_with_firmware_thc_off() {
        let mut cfg = MachineConfig::default();
        cfg.thc.interface_enabled = true;
        cfg.thc.voltage_divider = 20.0;
        let mut d = StockDriver::new(SimController::new(), cfg);
        d.load_params().unwrap();
        let ca = d.link.transport_mut().log.iter().find(|r| r.cmd == 0xCA).copied().expect("0xCA sent");
        // What MyPlasm sends for 20:1 (USB capture).
        assert_eq!(ca.p[1], 600);
        assert_eq!((ca.p[0], ca.p[2], ca.p[4]), (0, 0, 0), "firmware THC must stay off");
        assert!(!Command::ArcScale { factor: 1 }.is_queued());
        // The bench battery: 460 counts with 1:20 reads ~32 V.
        assert_eq!(460 * 569 / 8192, 31);
    }

    #[test]
    fn retries_survive_dropped_replies_without_double_execution() {
        let mut sim = SimController::new();
        sim.drop_every = Some(3);
        let mut d = StockDriver::new(sim, MachineConfig::default());
        d.run(&square_job(), &mut |_| true).unwrap();
        assert!(d.link_stats().retries > 0);
        let sim = d.link.transport_mut();
        sim.run_queue();
        let torch_ons = sim.log.iter().filter(|r| r.cmd == 0x11).count();
        assert_eq!(torch_ons, 1, "a retried frame must not be queued twice");
    }

    #[test]
    fn smooth_stop_discards_the_queue_until_resume() {
        let mut d = StockDriver::new(SimController::new(), MachineConfig::default());
        d.link.transport_mut().exec_per_frame = 0; // machine frozen
        d.jog_start([100.0, 0.0, 0.0], 2000.0).unwrap();
        assert_eq!(d.status().unwrap().queued, 1);
        d.smooth_stop().unwrap();
        assert_eq!(d.status().unwrap().queued, 0);
        d.send(Command::MoveTo { steps: [1, 0, 0, 0], speed: 10 }).unwrap();
        assert_eq!(d.status().unwrap().queued, 0, "ignored while stopped");
        d.send(Command::Resume).unwrap();
        d.send(Command::MoveTo { steps: [1, 0, 0, 0], speed: 10 }).unwrap();
        assert_eq!(d.status().unwrap().queued, 1);
    }
}
