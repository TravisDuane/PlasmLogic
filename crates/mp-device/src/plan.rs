//! Motion planner for the stock firmware.
//!
//! The firmware ramps its speed index toward the current move's target at a
//! fixed rate (~470 indices/s, both ways), but it never slows down by itself
//! at the end of the queue or at a corner. It just stops dead. So the host
//! plans the slow-downs: each move's exit speed is limited by the corner to the
//! next move and by how far the following moves allow braking (backward pass).
//! The tail of each move is then split into short segments with falling speed
//! indices that follow the firmware's own deceleration curve.
//!
//! Everything is planned in index space, because that is the firmware's state
//! and it carries across moves unchanged: the dominant axis of each move runs at
//! `speed_table::steps_per_s(index)`.
//!
//! Acceleration limit: each index is ~2 % faster than the one below, so the
//! firmware's fixed index rate is a gentle ramp at low speed but a very steep
//! one near full speed (the last doubling to 10 000 mm/min takes ~75 ms,
//! ~1.5 m/s²). Where that is steeper than the axis's `accel`, the host holds
//! the target index back: the move ramps up (and brakes) in short stairs
//! that follow `accel` instead.

use crate::command::Command;
use crate::speed_table::{index_for, steps_per_s, MAX_INDEX};

/// Ramp rate assumed for planning [indices/s]. Slightly below the measured
/// ~470 so planned stops always start a little early.
pub const PLAN_RAMP: f64 = 440.0;
/// Speed indices per deceleration segment (~16 % speed change per segment).
pub const DECEL_GROUP: u16 = 8;
/// Where the acceleration limit applies: travel per speed stair [mm]
/// (shorter stairs are smoother but take more commands).
pub const RAMP_STAIR_MM: f64 = 2.0;
/// Index the machine slows to before a stop (110 steps/s, ~1.3 mm/s on X).
pub const STOP_INDEX: u16 = 0;

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// Absolute linear move [mm] (X, Y, Z) at `feed` mm/min.
    Move { to: [f64; 3], feed: f64 },
    /// Any other queued command. Motion stops before it.
    Other(Command),
}

/// Machine kinematics needed for planning.
#[derive(Debug, Clone, Copy)]
pub struct Kin {
    /// Steps per mm for X, Y, Z.
    pub spm: [f64; 3],
    /// Corner slowdown strength (0 = none); see `corner_factor`.
    pub corner_exponent: f64,
    /// Cosine of the largest bend taken at full speed.
    pub straight_cos: f64,
    /// Step counter values at machine 0 (set by homing; 0 = power-up position).
    pub origin: [i32; 4],
    /// Second Y motor on the A output (index 3): it gets Y's steps.
    pub slave_y: bool,
    /// −1 for an axis whose motor runs the other way ("reverse"), else 1
    /// (X, Y, Z, A). Applied to the step counts sent and read back.
    pub sign: [i32; 4],
    /// Most acceleration per axis [mm/s²] (infinite = the firmware's own ramp).
    pub accel: [f64; 3],
}

impl Kin {
    pub fn new(spm: [f64; 3]) -> Self {
        Self {
            spm,
            corner_exponent: 2.0,
            straight_cos: 30f64.to_radians().cos(),
            origin: [0; 4],
            slave_y: false,
            sign: [1; 4],
            accel: [f64::INFINITY; 3],
        }
    }

    /// Acceleration limit per axis [mm/s²]; 0 or less = no limit.
    pub fn with_accel(mut self, accel: [f64; 3]) -> Self {
        self.accel = accel.map(|a| if a > 0.0 { a } else { f64::INFINITY });
        self
    }

    pub fn with_origin(mut self, origin: [i32; 4], slave_y: bool) -> Self {
        self.origin = origin;
        self.slave_y = slave_y;
        self
    }

    /// Motor direction per counter: `reverse[i]` true = that motor runs the other way.
    pub fn with_reverse(mut self, reverse: [bool; 4]) -> Self {
        self.sign = reverse.map(|r| if r { -1 } else { 1 });
        self
    }

    /// Machine position [mm] → step counter targets (A follows Y when slaved).
    pub fn steps(&self, p: [f64; 3]) -> [i32; 4] {
        let y = (p[1] * self.spm[1]).round() as i32;
        [
            self.sign[0] * (p[0] * self.spm[0]).round() as i32 + self.origin[0],
            self.sign[1] * y + self.origin[1],
            self.sign[2] * (p[2] * self.spm[2]).round() as i32 + self.origin[2],
            if self.slave_y { self.sign[3] * y + self.origin[3] } else { 0 },
        ]
    }

    /// Step counters → machine position [mm] (A is not reported).
    pub fn mm(&self, s: [i32; 4]) -> [f64; 3] {
        [
            (self.sign[0] * (s[0] - self.origin[0])) as f64 / self.spm[0],
            (self.sign[1] * (s[1] - self.origin[1])) as f64 / self.spm[1],
            (self.sign[2] * (s[2] - self.origin[2])) as f64 / self.spm[2],
        ]
    }

    /// Bends up to `full_speed_deg` keep full speed; sharper ones slow down
    /// with strength `exponent`.
    pub fn with_corners(mut self, full_speed_deg: f64, exponent: f64) -> Self {
        self.straight_cos = full_speed_deg.clamp(0.0, 179.0).to_radians().cos();
        self.corner_exponent = exponent.max(0.0);
        self
    }
}

/// Speed factor allowed through a bend of angle θ: 1 up to the full-speed
/// angle θ₀ (cos = `straight_cos`), then ((1 + cos θ) / (1 + cos θ₀))^e,
/// falling to 0 for a reversal. With θ₀ = 30°, e = 2: 45° → 0.84,
/// 90° → 0.29. Plasma wants constant speed, so gentle bends never brake.
pub fn corner_factor(cos_theta: f64, exponent: f64, straight_cos: f64) -> f64 {
    let c = cos_theta.clamp(-1.0, 1.0);
    if c >= straight_cos - 1e-9 || exponent <= 0.0 {
        return 1.0;
    }
    ((1.0 + c) / (1.0 + straight_cos)).powf(exponent).min(1.0)
}

/// Table index whose rate is closest (by ratio) to `rate` steps/s: the cut
/// speed is then within ~1 % of the feed instead of up to 2 % under it.
fn index_near(rate: f64) -> u16 {
    let i = index_for(rate);
    if i < MAX_INDEX && steps_per_s(i + 1) / rate < rate / steps_per_s(i) {
        i + 1
    } else {
        i
    }
}

/// Dominant-axis steps the firmware's own ramp takes between index i-1 and i.
fn fw_cost(i: u16) -> f64 {
    steps_per_s(i) / PLAN_RAMP
}

/// ... and what the acceleration limit `acc` [dominant steps/s²] needs:
/// (v_i² − v_{i−1}²) / 2a.
fn lin_cost(i: u16, acc: f64) -> f64 {
    if i == 0 || !acc.is_finite() {
        return 0.0;
    }
    let (a, b) = (steps_per_s(i), steps_per_s(i - 1));
    (a * a - b * b) / (2.0 * acc)
}

/// Steps needed to change speed between index i-1 and i: the slower of the
/// firmware's ramp and the acceleration limit.
fn step_cost(i: u16, acc: f64) -> f64 {
    fw_cost(i).max(lin_cost(i, acc))
}

/// Dominant-axis steps needed to slow down from index `from` to index `to`
/// (0 if `from <= to`), at acceleration limit `acc` [steps/s²].
pub fn decel_steps(from: u16, to: u16, acc: f64) -> f64 {
    if from <= to {
        return 0.0;
    }
    ((to + 1)..=from).map(|i| step_cost(i, acc)).sum()
}

/// Highest index that can still brake to `to` within `steps` (capped at `cap`).
fn max_entry(to: u16, steps: f64, cap: u16, acc: f64) -> u16 {
    let mut i = to.min(cap);
    let mut d = 0.0;
    while i < cap {
        d += step_cost(i + 1, acc);
        if d > steps {
            break;
        }
        i += 1;
    }
    i
}

/// Next stair above index `b` (at most `cap`): `DECEL_GROUP` indices where the
/// firmware's ramp is the limit, ~`RAMP_STAIR_MM` of travel where the
/// acceleration limit is (`k` = dominant steps per mm).
fn next_stair(b: u16, cap: u16, acc: f64, k: f64) -> u16 {
    let mut j = b;
    let mut lin = 0.0;
    while j < cap && j - b < DECEL_GROUP {
        j += 1;
        let l = lin_cost(j, acc);
        if l > fw_cost(j) {
            lin += l;
            if lin >= RAMP_STAIR_MM * k {
                break;
            }
        }
    }
    j
}

struct Mv {
    tag: usize,
    from: [f64; 3],
    to: [f64; 3],
    /// Dominant-axis steps.
    n: f64,
    /// Dominant steps per mm of path.
    k: f64,
    /// Acceleration limit in dominant-axis steps/s².
    acc: f64,
    dir: [f64; 3],
    cruise: u16,
    exit: u16,
    /// Index to start ramping up to before the end (next move needs a higher
    /// index, e.g. after a bend off a diagonal); 0 = none.
    pre: u16,
    /// Next item is a directly following move.
    joined: bool,
}

/// Turn a list of items (each tagged with the caller's op index) into queued
/// firmware commands, starting from machine position `start` [mm].
pub fn plan(start: [f64; 3], items: &[(Item, usize)], kin: &Kin) -> Vec<(Command, usize)> {
    // 1. Moves with geometry and cruise index.
    enum Slot {
        Move(usize),
        Other(Command, usize),
    }
    let mut moves: Vec<Mv> = vec![];
    let mut slots: Vec<Slot> = vec![];
    let mut pos = start;
    for (it, tag) in items {
        match it {
            Item::Move { to, feed } => {
                let d = [to[0] - pos[0], to[1] - pos[1], to[2] - pos[2]];
                let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                let n = (0..3).map(|i| (d[i] * kin.spm[i]).abs()).fold(0.0, f64::max);
                if n < 0.5 {
                    continue; // less than a step on every axis
                }
                let k = n / len;
                let cruise = index_near(feed.max(1.0) / 60.0 * k);
                // Axis i runs at n_i / n of the dominant rate: its own limit
                // allows the dominant axis accel_i · spm_i · n / n_i.
                let acc = (0..3)
                    .map(|i| (d[i] * kin.spm[i]).abs())
                    .zip(kin.accel.iter().zip(kin.spm))
                    .filter(|(ni, _)| *ni > 0.0)
                    .map(|(ni, (a, spm))| a * spm * n / ni)
                    .fold(f64::INFINITY, f64::min);
                if let Some(Slot::Move(_)) = slots.last() {
                    moves.last_mut().unwrap().joined = true;
                }
                moves.push(Mv {
                    tag: *tag,
                    from: pos,
                    to: *to,
                    n,
                    k,
                    acc,
                    dir: [d[0] / len, d[1] / len, d[2] / len],
                    cruise,
                    exit: STOP_INDEX,
                    pre: 0,
                    joined: false,
                });
                slots.push(Slot::Move(moves.len() - 1));
                pos = *to;
            }
            Item::Other(c) => slots.push(Slot::Other(*c, *tag)),
        }
    }

    // 2. Backward pass: exit index of each move.
    let mut next_entry_max = STOP_INDEX;
    for m in (0..moves.len()).rev() {
        let exit = if moves[m].joined {
            let (a, b) = (&moves[m], &moves[m + 1]);
            let cos = a.dir[0] * b.dir[0] + a.dir[1] * b.dir[1] + a.dir[2] * b.dir[2];
            let f = corner_factor(cos, kin.corner_exponent, kin.straight_cos);
            // Path speed through the corner, kept in both moves' terms
            // (the index carries over, the path speed per index does not).
            let v_path = (steps_per_s(a.cruise) / a.k).min(steps_per_s(b.cruise) / b.k);
            // 3 % slack: one table step is ~2 %, so near-straight joins (and
            // the dominant axis shifting around an arc) don't cause braking.
            let by_corner = index_for(v_path * f * a.k.min(b.k) * 1.03);
            let mut exit = by_corner.min(a.cruise).min(b.cruise).min(next_entry_max).max(STOP_INDEX);
            // A bend taken at full speed where only the dominant axis's share
            // of the path changes (e.g. straight edge <-> diagonal) still needs
            // a different index. The firmware ramps slowly, so start that ramp
            // half way before the bend: the speed error is split across it
            // instead of all on one side.
            let up = index_for(v_path * f * b.k * 1.03).min(b.cruise).min(next_entry_max);
            let mid = (a.cruise + up) / 2; // index at the bend
            // Can the next move still make its own exit when entered at `mid`?
            let room = max_entry(b.exit, b.n, MAX_INDEX, b.acc);
            if f >= 0.999 && up != a.cruise && room >= mid && exit >= a.cruise.min(up) {
                exit = a.cruise;
                moves[m].pre = up;
            }
            exit
        } else {
            STOP_INDEX
        };
        moves[m].exit = exit;
        next_entry_max = max_entry(exit, moves[m].n, moves[m].cruise, moves[m].acc);
    }

    // 3. Emit: ramp-up stairs, cruise, deceleration segments along the curve.
    let mut out = vec![];
    let mut entry = STOP_INDEX;
    for s in &slots {
        match *s {
            Slot::Other(c, tag) => {
                out.push((c, tag));
                entry = STOP_INDEX;
            }
            Slot::Move(i) => entry = emit_move(&moves[i], entry, kin, &mut out),
        }
    }
    out
}

/// Ramp-up stairs of a move entered at index `entry`: (steps from the start,
/// target index from there on). Empty where the firmware's own ramp is
/// gentle enough all the way to the cruise speed.
fn ramp_up(m: &Mv, entry: u16) -> Vec<(f64, u16)> {
    let mut j = entry.min(m.cruise);
    let mut s = 0.0;
    // The firmware's ramp is the gentler one at low speed: no stairs there.
    while j < m.cruise && lin_cost(j + 1, m.acc) <= fw_cost(j + 1) {
        s += fw_cost(j + 1);
        j += 1;
    }
    let mut ups = vec![];
    while j < m.cruise && s < m.n {
        let nb = next_stair(j, m.cruise, m.acc, m.k);
        ups.push((s, nb));
        s += ((j + 1)..=nb).map(|i| step_cost(i, m.acc)).sum::<f64>();
        j = nb;
    }
    ups
}

/// Queue one move entered at index `entry`; returns the index it ends at.
fn emit_move(m: &Mv, entry: u16, kin: &Kin, out: &mut Vec<(Command, usize)>) -> u16 {
    let at = |s: f64| -> [f64; 3] {
        let t = (s / m.n).clamp(0.0, 1.0);
        [
            m.from[0] + (m.to[0] - m.from[0]) * t,
            m.from[1] + (m.to[1] - m.from[1]) * t,
            m.from[2] + (m.to[2] - m.from[2]) * t,
        ]
    };
    // Early ramp-up into the next move: the last stretch targets `pre`. It
    // covers half the ramp time, so the bend sits mid-ramp.
    let ups = ramp_up(m, entry);
    if ups.is_empty() && m.pre != 0 && m.pre != m.cruise && m.exit == m.cruise {
        let half = m.pre.abs_diff(m.cruise) as f64 / 2.0 / PLAN_RAMP; // s
        let tail = (steps_per_s(m.cruise) * half).min(m.n * 0.5);
        let split = kin.steps(at(m.n - tail));
        if split != kin.steps(m.from) && split != kin.steps(m.to) {
            push_split(out, kin.steps(m.from), split, m.cruise.min(MAX_INDEX), m.tag);
            push_split(out, split, kin.steps(m.to), m.pre.min(MAX_INDEX), m.tag);
            return m.pre;
        }
    }
    // Braking boundaries (index, distance from the move's end), from the exit
    // upward. Segment w ends where `bounds[w].1` steps remain and targets
    // index `bounds[w].0`: braking from the previous segment's index, the
    // machine is down to it by there (at the firmware's rate or `accel`).
    let mut bounds: Vec<(u16, f64)> = vec![(m.exit, 0.0)];
    let mut b = m.exit;
    while b < m.cruise {
        let nb = next_stair(b, m.cruise, m.acc, m.k);
        let d = decel_steps(nb, m.exit, m.acc);
        if d > m.n {
            break;
        }
        bounds.push((nb, d));
        b = nb;
    }
    // Speed limit over the move: the lower of the ramp-up stairs (from the
    // start) and the braking boundaries (to the end).
    let up_at = |s: f64| ups.iter().rev().find(|u| u.0 <= s).or(ups.first()).map_or(m.cruise, |u| u.1);
    let down_at = |s: f64| bounds.iter().filter(|b| m.n - b.1 >= s).map(|b| b.0).max().unwrap_or(m.exit);
    let mut cuts: Vec<f64> = ups.iter().skip(1).map(|u| u.0).chain(bounds.iter().map(|b| m.n - b.1)).filter(|&s| s > 0.0 && s < m.n).collect();
    cuts.push(m.n);
    cuts.sort_by(f64::total_cmp);
    cuts.dedup();
    let mut last_steps = kin.steps(m.from);
    let (mut prev_s, mut pending): (f64, Option<(f64, u16)>) = (0.0, None);
    let mut end_idx = m.exit;
    let flush = |upto: f64, idx: u16, out: &mut Vec<(Command, usize)>, last: &mut [i32; 4]| {
        let steps = if upto >= m.n { kin.steps(m.to) } else { kin.steps(at(upto)) };
        if steps != *last || upto >= m.n {
            push_split(out, *last, steps, idx.min(MAX_INDEX), m.tag);
            *last = steps;
        }
    };
    for &s in &cuts {
        let mid = (prev_s + s) / 2.0;
        let idx = up_at(mid).min(down_at(mid));
        match pending {
            Some((_, p)) if p == idx => pending = Some((s, idx)),
            Some((upto, p)) => {
                flush(upto, p, out, &mut last_steps);
                pending = Some((s, idx));
            }
            None => pending = Some((s, idx)),
        }
        prev_s = s;
    }
    if let Some((upto, p)) = pending {
        flush(upto, p, out, &mut last_steps);
        end_idx = p;
    }
    end_idx
}

/// Longest single 0x1E move we send, in dominant-axis steps. Moves of ~42 000
/// steps are bench-verified; a 168 000-step jog only crawled a few dozen
/// steps, so long moves go out as several pieces at the same speed index
/// (the firmware runs straight through queued moves at equal speed).
pub const MAX_SEG_STEPS: i32 = 30_000;

/// Queue a move from `from` to `to` (steps), split so no piece exceeds
/// `MAX_SEG_STEPS`.
pub fn push_split(out: &mut Vec<(Command, usize)>, from: [i32; 4], to: [i32; 4], speed: u16, tag: usize) {
    let n = (0..4).map(|i| (to[i] as i64 - from[i] as i64).abs()).max().unwrap_or(0);
    let k = ((n + MAX_SEG_STEPS as i64 - 1) / MAX_SEG_STEPS as i64).max(1);
    for j in 1..=k {
        let steps = if j == k {
            to
        } else {
            let mut s = [0i32; 4];
            for i in 0..4 {
                let d = (to[i] as i64 - from[i] as i64) * j;
                s[i] = (from[i] as i64 + (d as f64 / k as f64).round() as i64) as i32;
            }
            s
        };
        out.push((Command::MoveTo { steps, speed }, tag));
    }
}

#[cfg(test)]
mod tests {
    /// Step jogs: zero length (held at a limit), tiny and 100 mm moves
    /// in every direction all plan, quickly.
    #[test]
    fn step_moves_always_plan() {
        let kin = Kin::new(SPM).with_accel([500.0, 500.0, 300.0]);
        let t0 = std::time::Instant::now();
        for to in [[0.0, 0.0, 0.0], [0.0001, 0.0, 0.0], [100.0, 0.0, 0.0], [-100.0, 0.0, 0.0], [0.0, 100.0, 0.0], [0.0, -100.0, 0.0], [100.0, 100.0, 0.0], [0.0, 0.0, -100.0], [1e-9, -1e-9, 0.0]] {
            for feed in [0.0, 1.0, 3000.0, 1e9] {
                let _ = plan([0.0; 3], &[(Item::Move { to, feed }, 0)], &kin);
            }
        }
        assert!(t0.elapsed().as_secs() < 5);
        for to in [[100.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, -100.0]] {
            let n = plan([0.0; 3], &[(Item::Move { to, feed: 3000.0 }, 0)], &kin).len();
            eprintln!("move {to:?}: {n} commands");
        }
    }

    use super::*;

    const SPM: [f64; 3] = [3200.0 / 38.1, 3200.0 / 38.1, 800.0 / 6.35];

    #[test]
    fn long_moves_are_split_on_the_line() {
        let mut out = vec![];
        push_split(&mut out, [0, 0, 0, 0], [100_000, -50_000, 7, 0], 200, 3);
        assert_eq!(out.len(), 4);
        let mut last = [0i32; 4];
        for (c, tag) in &out {
            let Command::MoveTo { steps, speed } = *c else { panic!() };
            assert_eq!((*tag, speed), (3, 200));
            assert!((steps[0] - last[0]).abs() <= MAX_SEG_STEPS);
            assert_eq!(steps[1] * 2, -steps[0]);
            last = steps;
        }
        assert_eq!(last, [100_000, -50_000, 7, 0]);
        let mut one = vec![];
        push_split(&mut one, [0; 4], [10, 0, 0, 0], 5, 0);
        assert_eq!(one.len(), 1);
    }

    /// Model of the firmware: per 0.1 ms tick, ramp the index toward the
    /// current command's target at `ramp` indices/s and step the dominant axis.
    /// Returns the step rate when each command finished.
    fn simulate(cmds: &[(Command, usize)], start: [i32; 4], ramp: f64) -> Vec<f64> {
        let mut idx = 0.0f64;
        let mut pos = start.map(|v| v as f64);
        let mut exits = vec![];
        let dt = 1e-4;
        for (c, _) in cmds {
            let Command::MoveTo { steps, speed } = *c else { continue };
            let tgt = steps.map(|v| v as f64);
            let n = (0..3).map(|i| (tgt[i] - pos[i]).abs()).fold(0.0, f64::max);
            let mut done = 0.0;
            while done < n {
                let t = speed as f64;
                idx = if idx < t { (idx + ramp * dt).min(t) } else { (idx - ramp * dt).max(t) };
                done += steps_per_s(idx as u16) * dt;
            }
            pos = tgt;
            exits.push(steps_per_s(idx as u16));
        }
        exits
    }

    #[test]
    fn single_fast_move_brakes_to_stop() {
        let kin = Kin::new(SPM);
        let cmds = plan([0.0; 3], &[(Item::Move { to: [300.0, 0.0, 0.0], feed: 10_000.0 }, 0)], &kin);
        assert!(cmds.len() > 5, "expected deceleration segments, got {}", cmds.len());
        let Command::MoveTo { steps, .. } = cmds.last().unwrap().0 else { panic!() };
        assert_eq!(steps[0], (300.0 * SPM[0]).round() as i32, "must end exactly on target");
        let exits = simulate(&cmds, [0; 4], 470.0);
        assert!(*exits.last().unwrap() < 200.0, "arrives at {} steps/s", exits.last().unwrap());
    }

    #[test]
    fn short_moves_never_exceed_what_can_be_stopped() {
        let kin = Kin::new(SPM);
        // A 2 mm hop at rapid speed cannot reach full speed and still stop.
        let cmds = plan([0.0; 3], &[(Item::Move { to: [2.0, 0.0, 0.0], feed: 10_000.0 }, 0)], &kin);
        let exits = simulate(&cmds, [0; 4], 470.0);
        assert!(*exits.last().unwrap() < 200.0);
    }

    #[test]
    fn straight_joins_keep_speed_corners_slow_down() {
        let kin = Kin::new(SPM);
        let items = vec![
            (Item::Move { to: [100.0, 0.0, 0.0], feed: 3000.0 }, 0),
            (Item::Move { to: [200.0, 1.0, 0.0], feed: 3000.0 }, 1), // ~0.6° bend
            (Item::Move { to: [200.0, 100.0, 0.0], feed: 3000.0 }, 2), // 90° corner
            (Item::Other(Command::Output { n: 1, on: false }), 3),
        ];
        let cmds = plan([0.0; 3], &items, &kin);
        let by_tag = |t: usize| cmds.iter().filter(|c| c.1 == t).count();
        assert_eq!(by_tag(0), 1, "no braking before an almost straight join");
        assert!(by_tag(1) > 1, "braking before the 90° corner");
        assert!(by_tag(2) > 1, "braking before the output command");
        assert!(matches!(cmds.last().unwrap().0, Command::Output { .. }));
    }

    /// Path speed [mm/min] per 0.1 ms tick when the firmware model runs `cmds`.
    fn path_speeds(cmds: &[(Command, usize)], start: [f64; 3], kin: &Kin) -> Vec<f64> {
        let mut idx = 0.0f64;
        let mut pos = kin.steps(start).map(|v| v as f64);
        let mut speeds = vec![];
        for (c, _) in cmds {
            let Command::MoveTo { steps, speed } = *c else { continue };
            let tgt = steps.map(|v| v as f64);
            let d: Vec<f64> = (0..3).map(|i| tgt[i] - pos[i]).collect();
            let n = d.iter().fold(0.0f64, |a, v| a.max(v.abs()));
            let mm = ((d[0] / SPM[0]).powi(2) + (d[1] / SPM[1]).powi(2)).sqrt();
            let mut done = 0.0;
            while done < n {
                let t = speed as f64;
                idx = if idx < t { (idx + 470.0e-4).min(t) } else { (idx - 470.0e-4).max(t) };
                let r = steps_per_s(idx as u16);
                done += r * 1e-4;
                speeds.push(r / n * mm * 60.0);
            }
            pos = tgt;
        }
        speeds
    }

    /// Min/max cut speed around an n-gon, ignoring the start and final stop.
    fn polygon_speed_range(sides: usize) -> (f64, f64) {
        let kin = Kin::new(SPM);
        let items: Vec<_> = (1..=sides)
            .map(|k| {
                let a = (k as f64 * 360.0 / sides as f64).to_radians();
                (Item::Move { to: [50.0 * a.cos(), 50.0 * a.sin(), 0.0], feed: 2540.0 }, k)
            })
            .collect();
        let cmds = plan([50.0, 0.0, 0.0], &items, &kin);
        let speeds = path_speeds(&cmds, [50.0, 0.0, 0.0], &kin);
        let mid = &speeds[speeds.len() / 4..speeds.len() * 3 / 4];
        mid.iter().fold((f64::MAX, 0.0f64), |a, &v| (a.0.min(v), a.1.max(v)))
    }

    #[test]
    fn flattened_arcs_keep_constant_cut_speed() {
        // 5° facets, like an imported arc: within ±5 % of the feed (table
        // steps are ~2 % apart and the firmware ramps between them).
        let (lo, hi) = polygon_speed_range(72);
        assert!(lo > 2540.0 * 0.95 && hi < 2540.0 * 1.05,"cut speed varies {lo:.0}..{hi:.0} mm/min");
    }

    #[test]
    fn coarse_bends_do_not_brake() {
        // 30° bends: no corner braking. The only swing left is the firmware's
        // slow index ramp when the dominant axis's share changes (worst case
        // here: edges flipping between near-straight and diagonal).
        let (lo, hi) = polygon_speed_range(12);
        assert!(lo > 2540.0 * 0.8 && hi < 2540.0 * 1.2, "cut speed varies {lo:.0}..{hi:.0} mm/min");
        // A 90° corner still slows down.
        let kin = Kin::new(SPM);
        let corner = corner_factor(0.0, kin.corner_exponent, kin.straight_cos);
        assert!(corner < 0.5 && corner > 0.1, "90° factor {corner}");
    }

    /// Firmware model run on `cmds`: (time [s], path speed [mm/min], position
    /// [steps]) per 0.1 ms tick, X/Y/Z all counted.
    fn run3(cmds: &[(Command, usize)], start: [f64; 3], kin: &Kin) -> (Vec<f64>, [i32; 4]) {
        let mut idx = 0.0f64;
        let mut pos = kin.steps(start).map(|v| v as f64);
        let mut speeds = vec![];
        let mut last = kin.steps(start);
        for (c, _) in cmds {
            let Command::MoveTo { steps, speed } = *c else { continue };
            let tgt = steps.map(|v| v as f64);
            let d: Vec<f64> = (0..3).map(|i| tgt[i] - pos[i]).collect();
            let n = d.iter().fold(0.0f64, |a, v| a.max(v.abs()));
            let mm = (0..3).map(|i| (d[i] / kin.spm[i]).powi(2)).sum::<f64>().sqrt();
            let mut done = 0.0;
            while done < n {
                let t = speed as f64;
                idx = if idx < t { (idx + 470.0e-4).min(t) } else { (idx - 470.0e-4).max(t) };
                let r = steps_per_s(idx as u16);
                done += r * 1e-4;
                speeds.push(r / n * mm * 60.0);
            }
            pos = tgt;
            last = steps;
        }
        (speeds, last)
    }

    /// Steepest speed change over any 50 ms [mm/s²].
    fn peak_accel(speeds: &[f64]) -> f64 {
        speeds.windows(501).map(|w| (w[500] - w[0]).abs() / 60.0 / 0.05).fold(0.0, f64::max)
    }

    #[test]
    fn rapids_ramp_at_the_set_acceleration() {
        let item = [(Item::Move { to: [500.0, 0.0, 0.0], feed: 10_160.0 }, 0)];
        // Firmware ramp alone: the last stretch to full speed is very steep.
        let raw = run3(&plan([0.0; 3], &item, &Kin::new(SPM)), [0.0; 3], &Kin::new(SPM)).0;
        assert!(peak_accel(&raw) > 1000.0, "firmware ramp peaks at {:.0} mm/s²", peak_accel(&raw));
        // Limited to 500 mm/s²: stairs keep it near that, it still reaches
        // full speed, stops before the end and lands on the exact step.
        let kin = Kin::new(SPM).with_accel([500.0; 3]);
        let cmds = plan([0.0; 3], &item, &kin);
        let (v, end) = run3(&cmds, [0.0; 3], &kin);
        let peak = peak_accel(&v);
        assert!(peak < 500.0 * 1.4, "peak {peak:.0} mm/s² ({} cmds)", cmds.len());
        let top = v.iter().cloned().fold(0.0, f64::max);
        assert!(top > 10_160.0 * 0.97 && top < 10_160.0 * 1.03, "top speed {top:.0}");
        assert!(*v.last().unwrap() < 100.0, "arrives at {:.0} mm/min", v.last().unwrap());
        assert_eq!(end, kin.steps([500.0, 0.0, 0.0]));
        assert!(cmds.len() < 80, "{} commands for one rapid", cmds.len());
    }

    #[test]
    fn short_rapid_with_accel_limit_still_stops() {
        let kin = Kin::new(SPM).with_accel([500.0; 3]);
        for len in [1.0, 5.0, 20.0, 60.0] {
            let cmds = plan([0.0; 3], &[(Item::Move { to: [len, 0.0, 0.0], feed: 10_160.0 }, 0)], &kin);
            let (v, end) = run3(&cmds, [0.0; 3], &kin);
            assert!(*v.last().unwrap() < 100.0, "{len} mm: arrives at {:.0} mm/min", v.last().unwrap());
            assert!(peak_accel(&v) < 700.0, "{len} mm: {:.0} mm/s²", peak_accel(&v));
            assert_eq!(end, kin.steps([len, 0.0, 0.0]));
        }
    }

    /// Distances and feeds: the step counts and the cruise speed the firmware
    /// runs match what was asked (X, a diagonal, Y, Z).
    #[test]
    fn distances_and_feeds_are_right() {
        let kin = Kin::new(SPM).with_accel([500.0, 500.0, 300.0]);
        for (to, feed) in [
            ([100.0, 0.0, 0.0], 2_000.0),
            ([70.7107, 70.7107, 0.0], 2_000.0),
            ([0.0, 250.0, 0.0], 6_000.0),
            ([0.0, 0.0, 20.0], 500.0),
            ([30.0, 40.0, 0.0], 1_000.0),
        ] {
            let cmds = plan([0.0; 3], &[(Item::Move { to, feed }, 0)], &kin);
            let (v, end) = run3(&cmds, [0.0; 3], &kin);
            // Exact distance: 100 mm on X is 100 × 3200 / 38.1 = 8399 steps.
            assert_eq!(end, kin.steps(to), "{to:?}");
            let mid = &v[v.len() * 2 / 5..v.len() * 3 / 5];
            for &s in mid {
                assert!((s - feed).abs() / feed < 0.02, "{to:?} at {feed}: runs at {s:.0} mm/min");
            }
        }
        assert_eq!(kin.steps([100.0, 0.0, 0.0])[0], 8399);
    }

    #[test]
    fn many_tiny_segments_of_a_circle_run_smoothly() {
        let kin = Kin::new(SPM);
        let items: Vec<_> = (1..=360)
            .map(|d| {
                let a = (d as f64).to_radians();
                (Item::Move { to: [50.0 * a.cos(), 50.0 * a.sin(), 0.0], feed: 2000.0 }, d)
            })
            .collect();
        let cmds = plan([50.0, 0.0, 0.0], &items, &kin);
        let exits = simulate(&cmds, kin.steps([50.0, 0.0, 0.0]), 470.0);
        assert!(*exits.last().unwrap() < 200.0);
        // Around the circle (after accelerating, before the final stop) the
        // speed stays near the feed: no stop-and-go at each 1° facet.
        let cruise = 2000.0 / 60.0 * SPM[0];
        let middle = &exits[exits.len() / 5..exits.len() * 3 / 4];
        let slowest = middle.iter().cloned().fold(f64::MAX, f64::min);
        assert!(slowest > 0.65 * cruise, "slowest {slowest:.0} of cruise {cruise:.0} steps/s ({} cmds)", cmds.len());
    }
}
