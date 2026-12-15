//! Host-driven switch sequences for the stock controller: homing and the
//! material probe. The firmware's own homing commands (0x0E–0x17) are not
//! decoded, so PlasmLogic drives the axes itself and watches the switch inputs (0xFE
//! flags) every worker tick.
//!
//! Homing, per axis:
//! 1. if the switch is already closed, back away from it first;
//! 2. fast toward the switch at the axis homing speed, stop when it closes
//!    (the few short pieces still queued run out, no 0xC8);
//! 3. back off `backoff` mm;
//! 4. slowly toward the switch again and note the step counter where it closes;
//! 5. back off `backoff` mm. That noted counter becomes the soft limit on the
//!    home side (e.g. X min for a left corner).
//!
//! Whenever a switch is still closed where it should be open (it only
//! releases a few mm past where it closed), the axis keeps backing away in
//! back-off steps until it opens, up to ~25 mm.
//!
//! With a second Y motor on the A output (`dual_y`) both Y motors run together
//! for the fast touch, then each side does its slow touch alone: that squares
//! the gantry. Esc / STOP aborts (the worker drops the sequence and brakes).
//!
//! The firmware ignores queued moves while it brakes and until it is told to
//! resume, so every step waits for braking to end, and moves that did not
//! happen are sent again instead of being counted as travel.

use mp_core::config::{Axis, MachineConfig};
use mp_device::command::{Command, Diag, Status};
use mp_device::speed_table::index_for;
use mp_device::transport::Transport;
use mp_device::driver::StockDriver;
use mp_device::plan::Kin;
use std::collections::VecDeque;

/// Length of one seek piece [s]: ~3 are kept queued, so the axis runs on at
/// most ~3 pieces after its switch closes.
const PIECE_S: f64 = 0.03;

/// Input numbers (see `INPUT_NAMES`).
const IN_X: usize = 0;
const IN_Y: usize = 1;
const IN_Z: usize = 2;
const IN_ESTOP: usize = 3;
pub const IN_MATERIAL: usize = 4;
/// Ohmic contact through the Plasma Interface: flags bit 11 (0x800), set
/// while the 0xCD config has 0x10000 (seen in a MyPlasm capture: it toggles
/// with each touch while Material detect stays open).
pub const IN_OHMIC: usize = 11;

/// A motor taking part in a move.
#[derive(Debug, Clone, Copy)]
struct M {
    /// Step counter index (0 X, 1 Y, 2 Z, 3 A = second Y motor).
    idx: usize,
    /// Switch input (see `INPUT_NAMES`).
    input: usize,
    /// Counter direction toward the switch (+1 / −1).
    dir: i32,
}

#[derive(Debug, Clone)]
enum Phase {
    /// Log a line.
    Say(String),
    /// Start of an axis: a failure from here on may back away extra
    /// steps from the switch and run the axis again.
    Axis { motors: Vec<M>, extra: i32, sps: f64 },
    /// If any of `motors`' switches is closed, back away by `steps` first.
    Clear { motors: Vec<M>, steps: i32, sps: f64, tries: u8 },
    /// Run `motors` toward their switches until one closes (then brake
    /// all), at most `max` steps. `quiet`: reaching `max` ends the phase
    /// instead of failing.
    /// each: a motor stops at its own switch while the others go on (both
    /// Y motors together, each squaring its own side).
    /// `ramp`: speeds up from rest and slows to a stop at `max` with this
    /// acceleration [steps/s²] (0 = full speed all the way, for short slow
    /// touches).
    /// square: with each, once one switch closes the others must close
    /// within this many more steps (0 = no limit).
    Seek { motors: Vec<M>, sps: f64, max: i64, name: String, quiet: bool, each: bool, ramp: f64, square: i64 },
    /// Note where the switch closed on counter `idx` (first touch).
    Keep { idx: usize },
    /// The switch on `idx` closed within `tol` steps of the kept touch.
    Agree { idx: usize, tol: i32, spm: f64 },
    /// Relative move of some counters.
    Move { delta: [i32; 4], sps: f64 },
    /// Wait for a sent move to arrive at `to` (re-send it if the controller
    /// dropped it).
    Arrive { to: [i32; 4], sps: f64, tries: u8 },
    /// Wait until braking is over, the queue is empty and the counters stop.
    Settle,
    /// Counter `idx` where its switch closed = `home_mm` on an axis with
    /// `spm` and counter direction `sign`.
    SetOrigin { idx: usize, home_mm: f64, spm: f64, sign: i32 },
}

pub enum Tick {
    Busy,
    Done { origin: [i32; 4] },
    Failed(String),
}

pub struct Homing {
    phases: VecDeque<Phase>,
    /// Active phase state.
    started: bool,
    /// Last counters queued by a seek.
    next: [i32; 4],
    /// Counters when the seek started.
    from: [i32; 4],
    still: u8,
    /// Ticks without counter movement while a seek or move should run.
    stalled: u16,
    /// Ticks at rest with the braking flag still set.
    braking_ticks: u16,
    last: [i32; 4],
    /// Counter value at which each switch closed (by counter index).
    trig: [Option<i32>; 4],
    /// First touch (`Phase::Keep`).
    kept: Option<i32>,
    /// Counters when the first switch of an `each` seek closed.
    sq_from: Option<[i32; 4]>,
    /// Every touch's counter (`probe_z` averages them).
    touched: Vec<i32>,
    pub origin: [i32; 4],
    pub log: Vec<String>,
    /// Axes this sequence homes (X, Y, Z).
    pub axes: [bool; 3],
    /// The current axis's phases from its start, to run again after a
    /// failure (with the motors, the extra back-off and its speed).
    restart: Option<(VecDeque<Phase>, Vec<M>, i32, f64)>,
    /// Automatic retries left.
    retries: u8,
}

impl Homing {
    fn with(phases: VecDeque<Phase>, kin: &Kin, axes: [bool; 3]) -> Self {
        Self {
            phases,
            started: false,
            next: [0; 4],
            from: [0; 4],
            still: 0,
            stalled: 0,
            braking_ticks: 0,
            last: [0; 4],
            trig: [None; 4],
            kept: None,
            sq_from: None,
            touched: vec![],
            origin: kin.origin,
            log: vec![],
            axes,
            restart: None,
            retries: 0,
        }
    }

    /// Home `axes` in the order given (empty = the order from the settings).
    /// Fails if homing can't work.
    pub fn new(cfg: &MachineConfig, kin: &Kin, axes: &[Axis]) -> Result<Self, String> {
        let h = &cfg.homing;
        let mut phases = VecDeque::new();
        let corner = h.corner.dirs();
        let order: Vec<Axis> = if axes.is_empty() { cfg.homing_sequence.clone() } else { axes.to_vec() };
        let mut homed = [false; 3];
        for axis in &order {
            // `dir`: toward the switch in machine coordinates.
            let (i, a, dir, inputs): (usize, _, i32, Vec<(usize, usize)>) = match axis {
                Axis::X => (0, &cfg.x, corner[0], vec![(0, IN_X)]),
                Axis::Y if h.dual_y => (1, &cfg.y, corner[1], vec![(1, IN_Y), (3, h.y2_input)]),
                Axis::Y => (1, &cfg.y, corner[1], vec![(1, IN_Y)]),
                Axis::Z => (2, &cfg.z, if h.z_up { 1 } else { -1 }, vec![(2, IN_Z)]),
                Axis::A => continue,
            };
            homed[i] = true;
            let inputs: Vec<M> = inputs.into_iter().map(|(idx, input)| M { idx, input, dir: dir * kin.sign[idx] }).collect();
            let name = ["X", "Y", "Z"][i];
            let spm = a.steps_per_mm();
            let fast = a.homing_speed.max(1.0) / 60.0 * spm;
            let slow = (fast * h.slow_pct / 100.0).max(20.0);
            let back = (h.backoff.max(0.5) * spm).round() as i32;
            let travel = if h.max_travel > 0.0 { h.max_travel } else { (a.soft_max - a.soft_min).abs() + 50.0 } * spm;
            let square = (h.square_max.max(1.0) * spm) as i64;
            // X / Y: the switch is the back-off outside the soft limit, so
            // after backing off the axis rests on the limit, not the switch.
            // Z counts from its switch (0 = the switch).
            let off = if i == 2 { 0.0 } else { h.backoff.max(0.5) };
            let home_mm = if dir < 0 { a.soft_min - off } else { a.soft_max + off };
            phases.push_back(Phase::Say(format!("Homing {name}…")));
            phases.push_back(Phase::Axis { motors: inputs.clone(), extra: (h.retry_back.max(0.0) * spm).round() as i32, sps: slow.max(fast * 0.3) });
            phases.push_back(Phase::Settle);
            phases.push_back(Phase::Clear { motors: inputs.clone(), steps: back * 2, sps: slow, tries: 0 });
            let together = inputs.len() > 1 && h.y_together;
            phases.push_back(Phase::Seek { motors: inputs.clone(), sps: fast, max: travel as i64, name: name.into(), quiet: false, each: together, ramp: 0.0, square });
            phases.push_back(Phase::Settle);
            phases.push_back(Phase::Move { delta: delta(&inputs, -back), sps: slow });
            phases.push_back(Phase::Settle);
            if together {
                // Slow touch, both Y motors at once, each stopping at its own
                // switch (squares the gantry).
                phases.push_back(Phase::Clear { motors: inputs.clone(), steps: back, sps: slow, tries: 0 });
                phases.push_back(Phase::Seek { motors: inputs.clone(), sps: slow, max: (back as f64 * 3.0 + 5.0 * spm) as i64, name: name.into(), quiet: false, each: true, ramp: 0.0, square });
                phases.push_back(Phase::Settle);
                for &m in &inputs {
                    phases.push_back(Phase::SetOrigin { idx: m.idx, home_mm, spm, sign: kin.sign[m.idx] });
                }
                phases.push_back(Phase::Move { delta: delta(&inputs, -back), sps: slow });
                phases.push_back(Phase::Settle);
                phases.push_back(Phase::Clear { motors: inputs.clone(), steps: back, sps: slow, tries: 0 });
                continue;
            }
            // Slow touch, one motor at a time (squares a dual-Y gantry).
            for &m in &inputs {
                // Overshoot past the back-off would leave the switch closed.
                phases.push_back(Phase::Clear { motors: vec![m], steps: back, sps: slow, tries: 0 });
                phases.push_back(Phase::Seek { motors: vec![m], sps: slow, max: (back as f64 * 3.0 + 5.0 * spm) as i64, name: name.into(), quiet: false, each: false, ramp: 0.0, square: 0 });
                phases.push_back(Phase::Settle);
                phases.push_back(Phase::SetOrigin { idx: m.idx, home_mm, spm, sign: kin.sign[m.idx] });
                phases.push_back(Phase::Move { delta: delta(&[m], -back), sps: slow });
                phases.push_back(Phase::Settle);
                // Leave it open: a switch may need more than the back-off.
                phases.push_back(Phase::Clear { motors: vec![m], steps: back, sps: slow, tries: 0 });
            }
        }
        if phases.is_empty() {
            return Err("No axes to home (Settings → Machine → Homing order)".into());
        }
        let mut s = Self::with(phases, kin, homed);
        s.retries = if h.retry_back > 0.0 { 2 } else { 0 };
        Ok(s)
    }

    /// Material probe: Z down at the fast speed to `fast_mm` (machine Z,
    /// stopping early if the material switch closes), then slowly down until
    /// it closes, at most `slow_mm` further. `probe_z` then gives the counter
    /// where it closed.
    /// `input`: the probe's input (normally Material detect). `touches`:
    /// how many slow touches in all; every one after the first lifts a
    /// little, touches again and must agree with the first; `probe_z` is
    /// their average.
    pub fn probe(cfg: &MachineConfig, kin: &Kin, z_now: f64, fast_to: f64, slow_mm: f64, input: usize, touches: usize) -> Self {
        let z = &cfg.z;
        let spm = z.steps_per_mm();
        let m = M { idx: 2, input, dir: -kin.sign[2] };
        let fast = z.max_speed.min(z.jog_speed.max(cfg.sensing.detection_speed)) / 60.0 * spm;
        let slow = (cfg.sensing.detection_speed.max(30.0) / 60.0 * spm).max(20.0);
        let up = (cfg.sensing.backoff.clamp(0.5, 20.0) * spm).round() as i32;
        let mut phases = VecDeque::new();
        phases.push_back(Phase::Settle);
        phases.push_back(Phase::Clear { motors: vec![m], steps: up, sps: slow, tries: 0 });
        let fast_steps = ((z_now - fast_to) * spm).round() as i64;
        if fast_steps > 0 {
            // Ramped: a full-speed start and a dead stop where the slow
            // part takes over made Z jerk.
            let ramp = z.accel.max(10.0) * spm;
            phases.push_back(Phase::Seek { motors: vec![m], sps: fast, max: fast_steps, name: "material".into(), quiet: true, each: false, ramp, square: 0 });
            phases.push_back(Phase::Settle);
            // Touched during the fast part: lift off and touch again slowly.
            phases.push_back(Phase::Clear { motors: vec![m], steps: up, sps: slow, tries: 0 });
        }
        phases.push_back(Phase::Seek { motors: vec![m], sps: slow, max: (slow_mm * spm) as i64, name: "material".into(), quiet: false, each: false, ramp: 0.0, square: 0 });
        phases.push_back(Phase::Settle);
        // More touches: lift a little, touch again; each must agree.
        let lift = if cfg.sensing.retouch_lift > 0.0 { cfg.sensing.retouch_lift } else { 1.0 };
        phases.push_back(Phase::Keep { idx: 2 });
        for _ in 1..touches.max(1) {
            let l = (lift * spm).round() as i32;
            phases.push_back(Phase::Move { delta: delta(&[m], -l), sps: slow });
            phases.push_back(Phase::Settle);
            phases.push_back(Phase::Clear { motors: vec![m], steps: up, sps: slow, tries: 0 });
            phases.push_back(Phase::Seek { motors: vec![m], sps: slow, max: ((lift + 3.0 + cfg.sensing.retouch_tol) * spm) as i64, name: "material".into(), quiet: false, each: false, ramp: 0.0, square: 0 });
            phases.push_back(Phase::Settle);
            phases.push_back(Phase::Agree { idx: 2, tol: (cfg.sensing.retouch_tol.max(0.01) * spm).round() as i32, spm });
        }
        let mut h = Self::with(phases, kin, [false; 3]);
        h.trig = [None; 4];
        h
    }

    /// Z counter where the material switch closed (after `probe`): the
    /// average of the touches.
    pub fn probe_z(&self) -> Option<i32> {
        if !self.touched.is_empty() {
            let n = self.touched.len() as f64;
            return Some((self.touched.iter().map(|&v| v as f64).sum::<f64>() / n).round() as i32);
        }
        self.trig[2]
    }

    fn advance(&mut self) {
        self.phases.pop_front();
        self.started = false;
        self.still = 0;
        self.stalled = 0;
        self.braking_ticks = 0;
    }

    /// The controller sits still with nothing queued but still flags
    /// braking (it then drops every move). Nudge it with Resume now and then;
    /// fail with a message instead of hanging for ever.
    fn stuck_braking<T: Transport>(&mut self, st: &Status, moved: bool, diag: &Diag, d: &mut StockDriver<T>) -> Result<(), String> {
        if moved || st.queued != 0 || !diag.braking() {
            self.braking_ticks = 0;
            return Ok(());
        }
        self.braking_ticks += 1;
        if self.braking_ticks == 60 {
            self.log.push("Controller still braking at rest – sending Resume".into());
        }
        if self.braking_ticks % 60 == 0 {
            d.send(Command::Resume).map_err(|e| e.to_string())?;
        }
        if self.braking_ticks >= 600 {
            return Err("the controller stays in braking and ignores moves (Plasma Interface not answering? \
                        E-STOP?) – power-cycle the controller if it persists"
                .into());
        }
        Ok(())
    }

    /// One worker tick: `st` and `diag` are this tick's poll results.
    pub fn tick<T: Transport>(&mut self, d: &mut StockDriver<T>, st: &Status, diag: &Diag) -> Tick {
        if !diag.params_loaded() {
            return Tick::Failed("inputs are not sampled (no parameter set loaded)".into());
        }
        if diag.input(IN_ESTOP) && d.cfg.io.use_estop {
            return Tick::Failed("E-STOP input is active".into());
        }
        let Some(phase) = self.phases.front().cloned() else {
            return Tick::Done { origin: self.origin };
        };
        let moved = st.steps != self.last;
        let send = |d: &mut StockDriver<T>, c: Command| d.send(c).map_err(|e| e.to_string());
        let r: Result<(), String> = (|| {
            match phase {
                Phase::Say(s) => {
                    self.log.push(s);
                    self.advance();
                }
                Phase::Axis { motors, extra, sps } => {
                    self.restart = Some((self.phases.clone(), motors, extra, sps));
                    self.advance();
                }
                Phase::Clear { motors, steps, sps, tries } => {
                    let closed: Vec<M> = motors.iter().copied().filter(|m| diag.input(m.input)).collect();
                    if !closed.is_empty() {
                        // Back away in steps until the switch opens: many
                        // switches only release a few mm past where they
                        // closed. Give up after ~25 mm (wiring / NC setting,
                        // or the motor runs the wrong way).
                        let spm = d.kin().spm[if closed[0].idx == 3 { 1 } else { closed[0].idx }];
                        let gone = steps as f64 * tries as f64 / spm;
                        if gone >= 25.0 {
                            let names: Vec<&str> = closed.iter().map(|m| if m.input == IN_OHMIC { "Ohmic" } else { mp_core::config::INPUT_NAMES.get(m.input).copied().unwrap_or("?") }).collect();
                            return Err(format!(
                                "{} still closed after backing away {gone:.0} mm – check the wiring / NC setting, \
                                 or the motor direction (Settings → Electronics → reverse)",
                                names.join(", ")
                            ));
                        }
                        // Only the motors whose switch is closed move (keeps a
                        // squared gantry square).
                        let mut delta = [0; 4];
                        for m in &closed {
                            delta[m.idx] = -m.dir * steps;
                        }
                        if tries == 0 {
                            self.log.push("Switch closed: backing away until it opens".into());
                        }
                        self.phases[0] = Phase::Clear { motors, steps, sps, tries: tries + 1 };
                        self.phases.push_front(Phase::Settle);
                        self.phases.push_front(Phase::Move { delta, sps });
                        self.started = false;
                    } else {
                        self.advance();
                    }
                }
                Phase::Seek { mut motors, sps, max, name, quiet, each, ramp, square } => {
                    if !self.started {
                        send(d, Command::Resume)?;
                        self.started = true;
                        self.sq_from = None;
                        self.next = st.steps;
                        self.from = st.steps;
                    }
                    let hit: Vec<usize> = motors.iter().filter(|m| diag.input(m.input)).map(|m| m.idx).collect();
                    if !hit.is_empty() && each && hit.len() < motors.len() {
                        // This motor is at its switch: the others go on alone.
                        for &m in &hit {
                            self.trig[m] = Some(st.steps[m]);
                        }
                        motors.retain(|m| !hit.contains(&m.idx));
                        self.sq_from.get_or_insert(st.steps);
                        self.phases[0] = Phase::Seek { motors: motors.clone(), sps, max, name: name.clone(), quiet, each, ramp, square };
                    } else if !hit.is_empty() {
                        // No controlled stop (0xC8): only ~0.1 s of pieces are
                        // queued, so letting them run out stops as soon, and
                        // 0xC8 with a queue that runs dry before its ramp ends
                        // can leave the controller braking (dropping every
                        // move) – homing then hung at the switch.
                        for m in hit {
                            self.trig[m] = Some(st.steps[m]);
                        }
                        self.advance();
                        return Ok(());
                    }
                    // The other Y switch must follow soon after the first.
                    if let (Some(f), true) = (self.sq_from, square > 0) {
                        for m in &motors {
                            let more = ((st.steps[m.idx] - f[m.idx]) * m.dir).max(0) as i64;
                            if more >= square {
                                let spm = d.kin().spm[1];
                                let (late, first) = if m.idx == 3 { ("Y2", "Y") } else { ("Y", "Y2") };
                                return Err(format!(
                                    "{late} switch not found within {:.0} mm after the {first} switch – check the {late} switch and its wiring (Settings → Machine → Homing)",
                                    square as f64 / spm
                                ));
                            }
                        }
                    }
                    // Travel actually made (a dropped piece does not count).
                    let m0 = motors[0].idx;
                    let travelled = ((st.steps[m0] - self.from[m0]) * motors[0].dir).max(0) as i64;
                    if travelled >= max {
                        if quiet {
                            self.advance();
                            return Ok(());
                        }
                        let axis = if m0 == 3 { 1 } else { m0 }; // A = second Y motor
                        return Err(format!("{name} switch not found within {:.0} mm – check the switch and its wiring", max as f64 / d.kin().spm[axis]));
                    }
                    // Not moving with nothing queued: the controller is still
                    // braking or stopped and threw the pieces away. Start over
                    // from where it is.
                    let behind = (self.next[m0] - st.steps[m0]) * motors[0].dir;
                    if !moved && st.queued == 0 && behind > 0 {
                        self.stalled += 1;
                        if self.stalled > 300 {
                            return Err(format!("{name}: the controller does not move (is it braking / in E-STOP?)"));
                        }
                        if !diag.braking() && self.stalled % 6 == 0 {
                            send(d, Command::Resume)?;
                            self.next = st.steps;
                        }
                    } else {
                        self.stalled = 0;
                    }
                    // Keep short pieces queued ahead of the machine, sending
                    // at most 3 per tick so the switch is checked between
                    // pieces. The fast part keeps more ahead: with only ~0.09 s
                    // queued a late poll let the queue run dry, and Z stuttered.
                    let piece = (sps * PIECE_S).max(10.0) as i32;
                    let ahead = if quiet { 6 } else { 4 };
                    let mut queued = st.queued;
                    let mut sent = 0;
                    let left = |next: &[i32; 4]| max - ((next[m0] - self.from[m0]) * motors[0].dir) as i64;
                    while queued < ahead && sent < 3 && left(&self.next) > 0 && (self.next[m0] - st.steps[m0]) * motors[0].dir < piece * ahead as i32 {
                        sent += 1;
                        let step = (piece as i64).min(left(&self.next)) as i32;
                        // Ramp: the speed allowed at the middle of this piece
                        // from the start, and to stop at the end.
                        let v = if ramp > 0.0 {
                            let done = ((self.next[m0] - self.from[m0]) * motors[0].dir).max(0) as f64 + step as f64 / 2.0;
                            let rest = (left(&self.next) as f64 - step as f64 / 2.0).max(0.0);
                            sps.min((2.0 * ramp * done).sqrt()).min((2.0 * ramp * rest).sqrt()).max(20.0)
                        } else {
                            sps
                        };
                        for m in &motors {
                            self.next[m.idx] += m.dir * step;
                        }
                        queued = d.send(Command::MoveTo { steps: self.next, speed: index_for(v) }).map_err(|e| e.to_string())?.queued;
                    }
                }
                Phase::Move { delta, sps } => {
                    send(d, Command::Resume)?;
                    let mut to = st.steps;
                    for i in 0..4 {
                        to[i] += delta[i];
                    }
                    send(d, Command::MoveTo { steps: to, speed: index_for(sps) })?;
                    self.phases[0] = Phase::Arrive { to, sps, tries: 0 };
                    self.started = false;
                    self.stalled = 0;
                }
                Phase::Arrive { to, sps, tries } => {
                    let there = (0..4).all(|i| (st.steps[i] - to[i]).abs() <= 1);
                    if there {
                        self.advance();
                    } else if !moved && st.queued == 0 && diag.braking() {
                        self.stuck_braking(st, moved, diag, d)?;
                    } else if !moved && st.queued == 0 && !diag.braking() {
                        self.stalled += 1;
                        if self.stalled >= 4 {
                            if tries >= 3 {
                                return Err("a move was not carried out by the controller".into());
                            }
                            send(d, Command::Resume)?;
                            send(d, Command::MoveTo { steps: to, speed: index_for(sps) })?;
                            self.phases[0] = Phase::Arrive { to, sps, tries: tries + 1 };
                            self.stalled = 0;
                        }
                    } else {
                        self.stalled = 0;
                    }
                }
                Phase::Settle => {
                    self.still = if st.queued == 0 && !moved && !diag.braking() { self.still + 1 } else { 0 };
                    if self.still >= 3 {
                        self.advance();
                    } else {
                        self.stuck_braking(st, moved, diag, d)?;
                    }
                }
                Phase::Keep { idx } => {
                    self.kept = self.trig[idx];
                    self.touched.extend(self.trig[idx]);
                    self.advance();
                }
                Phase::Agree { idx, tol, spm } => {
                    if let (Some(a), Some(b)) = (self.kept, self.trig[idx]) {
                        let diff = (a - b).abs();
                        if diff > tol {
                            return Err(format!("Touches differ by {:.2} mm (allowed {:.2})", diff as f64 / spm, tol as f64 / spm));
                        }
                        self.log.push(format!("Touch {} agrees within {:.2} mm", self.touched.len() + 1, diff as f64 / spm));
                        self.touched.push(b);
                    }
                    self.advance();
                }
                Phase::SetOrigin { idx, home_mm, spm, sign } => {
                    let Some(t) = self.trig[idx] else {
                        return Err("internal: no switch position recorded".into());
                    };
                    self.origin[idx] = t - sign * (home_mm * spm).round() as i32;
                    self.advance();
                }
            }
            Ok(())
        })();
        self.last = st.steps;
        match r {
            Ok(()) if self.phases.is_empty() => Tick::Done { origin: self.origin },
            Ok(()) => Tick::Busy,
            Err(e) if self.retries > 0 && retryable(&e) && self.restart.as_ref().is_some_and(|r| r.2 > 0) => {
                // Close to the switch at power-up the controller sometimes
                // doesn't carry the moves out: back away further, go again.
                self.retries -= 1;
                let (again, motors, extra, sps) = self.restart.clone().unwrap();
                let spm = d.kin().spm[if motors[0].idx == 3 { 1 } else { motors[0].idx }];
                self.log.push(format!("Homing: {e}. Backing away {:.0} mm and trying again", extra as f64 / spm));
                let _ = d.send(Command::Resume);
                let mut p = VecDeque::from([Phase::Settle, Phase::Move { delta: delta(&motors, -extra), sps }, Phase::Settle]);
                p.extend(again);
                self.phases = p;
                self.started = false;
                self.still = 0;
                self.stalled = 0;
                self.braking_ticks = 0;
                Tick::Busy
            }
            Err(e) => Tick::Failed(e),
        }
    }
}

/// Worth backing away and trying again (not a switch that is missing or
/// stuck, which a retry won't fix).
fn retryable(e: &str) -> bool {
    !(e.contains("switch not found") || e.contains("still closed after") || e.contains("Touches differ") || e.starts_with("internal"))
}

/// Counter deltas for moving `motors` by `s` steps toward (+) or away from
/// (−) their switches.
fn delta(motors: &[M], s: i32) -> [i32; 4] {
    let mut d = [0; 4];
    for m in motors {
        d[m.idx] = m.dir * s;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_core::config::HomeCorner;
    use mp_device::sim::SimController;

    const TOL: f64 = 0.5; // mm

    /// Run homing on the simulator. Switch `input` closes while
    /// `pos(counter) * side <= at` (side = −1: switch at the low end).
    fn home(cfg: &MachineConfig, start: [i32; 4], sw: &[(usize, usize, i32, i32)]) -> ([i32; 4], StockDriver<SimController>) {
        try_home(cfg, start, sw).unwrap_or_else(|e| panic!("homing failed: {e}"))
    }

    fn try_home(cfg: &MachineConfig, start: [i32; 4], sw: &[(usize, usize, i32, i32)]) -> Result<([i32; 4], StockDriver<SimController>), String> {
        let mut d = StockDriver::new(SimController::new(), cfg.clone());
        d.link.transport_mut().steps = start;
        let mut h = Homing::new(cfg, &d.kin(), &[]).unwrap();
        for _ in 0..20_000 {
            let st = d.send(Command::Poll).unwrap();
            let mut flags = 0x10_0000u32;
            for &(idx, input, side, at) in sw {
                if st.steps[idx] * side >= at * side {
                    flags |= 1 << input;
                }
            }
            let g = Diag { arc_raw: 0, aux_raw: 0, flags };
            if std::env::var_os("HOME_TRACE").is_some() {
                eprintln!("{:?} q{} f{:x} {:?}", st.steps, st.queued, flags & 0xff, h.phases.front().map(|p| format!("{p:?}").chars().take(60).collect::<String>()));
            }
            match h.tick(&mut d, &st, &g) {
                Tick::Busy => {}
                Tick::Done { origin } => return Ok((origin, d)),
                Tick::Failed(e) => return Err(e),
            }
        }
        panic!("homing did not finish");
    }

    /// Right at the switch after power-up the controller ignores the first
    /// moves: homing backs away further and goes again instead of failing.
    #[test]
    fn ignored_moves_back_away_and_retry() {
        let mut cfg = MachineConfig::default();
        cfg.home_switches = true;
        cfg.homing_sequence = vec![Axis::Z];
        let run = |cfg: &MachineConfig| -> Result<Vec<String>, String> {
            let mut d = StockDriver::new(SimController::new(), cfg.clone());
            let mut h = Homing::new(cfg, &d.kin(), &[]).unwrap();
            let mut log = vec![];
            for n in 0..20_000 {
                if n < 40 {
                    // Ignores everything: nothing moves, nothing queued.
                    d.link.transport_mut().queue.clear();
                    d.link.transport_mut().steps = [0; 4];
                }
                let st = d.send(Command::Poll).unwrap();
                let mut flags = 0x10_0000u32;
                // Z switch closed at counter >= 0 (Z starts on it).
                if st.steps[2] * d.kin().sign[2] >= 0 {
                    flags |= 1 << IN_Z;
                }
                let g = Diag { arc_raw: 0, aux_raw: 0, flags };
                let r = h.tick(&mut d, &st, &g);
                log.append(&mut h.log);
                match r {
                    Tick::Busy => {}
                    Tick::Done { .. } => return Ok(log),
                    Tick::Failed(e) => return Err(e),
                }
            }
            panic!("homing did not finish");
        };
        let log = run(&cfg).unwrap_or_else(|e| panic!("should retry, failed: {e}"));
        assert!(log.iter().any(|l| l.contains("Backing away 10 mm and trying again")), "{log:?}");
        cfg.homing.retry_back = 0.0;
        let e = run(&cfg).err().expect("no retry: fails");
        assert!(e.contains("not carried out"), "{e}");
    }

    /// A Y2 switch that never closes stops homing soon after the Y switch,
    /// and an axis with no switch at all stops after the set travel.
    #[test]
    fn dead_switch_fails_instead_of_running_on() {
        let mut cfg = MachineConfig::default();
        cfg.home_switches = true;
        cfg.homing.dual_y = true;
        cfg.homing.y_together = true;
        cfg.homing.y2_input = 6;
        cfg.homing_sequence = vec![Axis::Y];
        // Y switch at counter -2000; Y2 never closes.
        let e = try_home(&cfg, [0; 4], &[(1, 1, -1, -2000), (3, 6, -1, -9_000_000)]).err().expect("must fail");
        assert!(e.starts_with("Y2 switch not found within 20 mm after the Y switch"), "{e}");
        let mut d = StockDriver::new(SimController::new(), cfg.clone());
        let _ = &mut d;
        // No switch at all: fails after Fail after.
        cfg.homing.dual_y = false;
        cfg.homing.max_travel = 30.0;
        let e = try_home(&cfg, [0; 4], &[]).err().expect("must fail");
        assert!(e.starts_with("Y switch not found within 30 mm"), "{e}");
    }

    #[test]
    fn homes_corner_and_squares_dual_y() {
        for together in [true, false] {
            dual_y_case(together);
        }
    }

    fn dual_y_case(together: bool) {
        let mut cfg = MachineConfig::default();
        cfg.home_switches = true;
        cfg.homing.corner = HomeCorner::FrontLeft;
        cfg.homing.dual_y = true;
        cfg.homing.y_together = together;
        cfg.homing.y2_reverse = true; // second Y motor mirrored
        cfg.homing.y2_input = 6;
        cfg.x.invert_dir = true;
        // Switches (counter space): X reversed → X min switch at counter +1000
        // (side +1); Y at −2000, Y2 (mirrored, counts the other way) at +2100;
        // Z (up) at +500.
        let sw = [(0, 0, 1, 1000), (1, 1, -1, -2000), (3, 6, 1, 2100), (2, 2, 1, 500)];
        let (origin, mut d) = home(&cfg, [0, 0, 0, 0], &sw);
        d.origin = origin;
        let kin = d.kin();
        // The switch points are the soft limits on the home side. (The sim
        // jumps a whole queued piece per frame, so it overshoots the switch by
        // a few pieces; the real machine is polled every ~8 ms.)
        let at_switch = |idx: usize, c: i32| {
            let mut s = [origin[0], origin[1], origin[2], 0];
            s[idx] = c;
            kin.mm(s)[idx]
        };
        let b = cfg.homing.backoff;
        assert!((at_switch(0, 1000) - (cfg.x.soft_min - b)).abs() < TOL, "X");
        assert!((at_switch(1, -2000) - (cfg.y.soft_min - b)).abs() < TOL, "Y");
        assert!((at_switch(2, 500) - cfg.z.soft_max).abs() < TOL, "Z top");
        // Squared: Y1 and Y2 both reach their switch at the same machine Y.
        let y_mm = cfg.y.soft_min - b;
        let s = kin.steps([0.0, y_mm, 0.0]);
        assert!((s[1] - -2000).abs() <= 45 && (s[3] - 2100).abs() <= 45, "Y counters {s:?}");
        // No controlled stop: it can leave the controller braking at rest.
        assert!(!d.link.transport_mut().log.iter().any(|r| r.cmd == 0xC8), "homing sent 0xC8");
        // Ends backed off, with every switch open.
        let st = d.send(Command::Poll).unwrap();
        for &(idx, _, side, at) in &sw {
            assert!(st.steps[idx] * side < at * side, "switch {idx} still closed at {:?}", st.steps);
        }
    }

    #[test]
    fn probe_finds_the_plate() {
        let cfg = MachineConfig::default();
        let spm = cfg.z.steps_per_mm();
        let mut d = StockDriver::new(SimController::new(), cfg.clone());
        d.link.transport_mut().steps = [0, 0, (50.0 * spm) as i32, 0];
        let plate = (10.0 * spm) as i32; // the switch closes at Z <= 10 mm
        let mut h = Homing::probe(&cfg, &d.kin(), 50.0, 25.0, 30.0, IN_MATERIAL, 2);
        for _ in 0..20_000 {
            let st = d.send(Command::Poll).unwrap();
            let flags = 0x10_0000u32 | if st.steps[2] <= plate { 1 << IN_MATERIAL } else { 0 };
            match h.tick(&mut d, &st, &Diag { arc_raw: 0, aux_raw: 0, flags }) {
                Tick::Busy => {}
                Tick::Done { .. } => {
                    let z = h.probe_z().expect("no trigger recorded");
                    assert!(((z - plate) as f64 / spm).abs() < 1.5, "touched at {} mm", z as f64 / spm);
                    return;
                }
                Tick::Failed(e) => panic!("probe failed: {e}"),
            }
        }
        panic!("probe did not finish");
    }

    /// A switch that only opens again 8 mm past where it closed (back-off is
    /// 3 mm): homing keeps backing away until it opens, and finishes.
    #[test]
    fn sticky_switch_is_backed_off_until_it_opens() {
        let mut cfg = MachineConfig::default();
        cfg.homing_sequence = vec![Axis::X];
        cfg.homing.corner = HomeCorner::FrontLeft;
        let spm = cfg.x.steps_per_mm();
        let at = 0; // closes at counter <= 0
        let release = (8.0 * spm) as i32; // opens again only above +8 mm
        let mut d = StockDriver::new(SimController::new(), cfg.clone());
        d.link.transport_mut().steps = [(100.0 * spm) as i32, 0, 0, 0];
        let mut h = Homing::new(&cfg, &d.kin(), &[]).unwrap();
        let mut closed = false;
        for _ in 0..40_000 {
            let st = d.send(Command::Poll).unwrap();
            let x = st.steps[0];
            closed = if closed { x <= release } else { x <= at };
            let g = Diag { arc_raw: 0, aux_raw: 0, flags: 0x10_0000 | closed as u32 };
            match h.tick(&mut d, &st, &g) {
                Tick::Busy => {}
                Tick::Done { .. } => {
                    assert!(!closed, "ends with the switch open");
                    assert!(h.log.iter().any(|l| l.contains("backing away")), "{:?}", h.log);
                    return;
                }
                Tick::Failed(e) => panic!("homing failed: {e}"),
            }
        }
        panic!("homing did not finish");
    }

    #[test]
    fn backs_off_a_switch_that_starts_closed() {
        let mut cfg = MachineConfig::default();
        cfg.homing_sequence = vec![Axis::X];
        cfg.homing.corner = HomeCorner::FrontRight;
        let (origin, d) = home(&cfg, [5000, 0, 0, 0], &[(0, 0, 1, 4900)]);
        let kin = Kin { origin, ..d.kin() };
        let x = kin.mm([4900, 0, 0, 0])[0];
        assert!((x - (cfg.x.soft_max + cfg.homing.backoff)).abs() < TOL, "switch at X {x}");
    }
}