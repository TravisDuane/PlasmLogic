//! Turns geometry + cut parameters into a machine-independent operation list.
//! Device drivers translate `Op`s into whatever their controller speaks, so new
//! process features are added here once and work on every driver.

use crate::config::{CutParams, InSrc, MachineConfig, MacroStep};
use crate::geom::{PathKind, Point, Polyline};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Op {
    /// Rapid XY move at floating height.
    Rapid(Point),
    /// Rapid to a table (machine) XY, not shifted by the work offset.
    RapidAbs(Point),
    /// Go to a park position (machine coordinates): Z first (`None` = top of
    /// travel), then X/Y at travel speed; `None` keeps that axis.
    Park { x: Option<f64>, y: Option<f64>, z: Option<f64> },
    /// Move Z to absolute height [mm] at feed [mm/min].
    Z { height: f64, feed: f64 },
    /// Travel height: Z up to at least this height; already higher = stay.
    ZAtLeast { height: f64, feed: f64 },
    /// Switch one of "My switches" (Settings → Logic) on or off.
    SetVar { n: usize, on: bool },
    /// Move Z to the top of its travel (machine coordinates, not shifted by
    /// the work offset).
    ZTop { feed: f64 },
    /// Probe down for material (ohmic / floating switch), then apply correction.
    ProbeMaterial,
    TorchOn { wait_arc_ok: bool },
    TorchOff,
    Dwell { ms: u32 },
    /// Cutting move; `thc` enables height control while moving.
    Cut { to: Point, feed: f64, thc: bool },
    Output { n: u8, on: bool },
    /// I/O expander output n (1-based). Run host-side: on the controller the
    /// machine first comes to a stop there.
    ExpOutput { n: u8, on: bool },
    /// Wait until expander input n is on / off, at most `timeout_ms`
    /// (then the job pauses).
    ExpWait { n: u8, on: bool, timeout_ms: u32 },
    /// Marks the start of path `index` (used for rewind / resume).
    PathStart { index: usize },
    /// Logic (run host-side, machine at rest): unless input `src` is `on`
    /// now, skip the next `skip` ops.
    SkipUnless { src: InSrc, on: bool, skip: usize },
    /// Skip the next n ops (the end of an IF's true branch, over its ELSE).
    Skip(usize),
    /// Pause here (Resume carries on after it), or stop.
    Halt { stop: bool },
    /// Show warning screen n (`MachineConfig::warnings`); carries on.
    Warn(usize),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Job {
    pub paths: Vec<Polyline>,
}

impl Job {
    /// Order: marking first, then inner contours before the outer ones that
    /// contain them, nearest-neighbour within each group.
    pub fn sequence(&mut self) {
        let mut rest: Vec<Polyline> = std::mem::take(&mut self.paths);
        rest.sort_by(|a, b| {
            let key = |p: &Polyline| (!p.kind.is_mark(), p.kind == PathKind::Pen, p.signed_area().abs());
            key(a).partial_cmp(&key(b)).unwrap()
        });
        // Keep the coarse "marks, then small-to-large" order, refine by distance.
        let mut pos = Point::default();
        while !rest.is_empty() {
            let group_kind = rest[0].kind;
            let limit = rest.iter().take_while(|p| p.kind == group_kind).count();
            let idx = (0..limit.min(8))
                .min_by(|&i, &j| {
                    rest[i].pts[0].dist(pos).partial_cmp(&rest[j].pts[0].dist(pos)).unwrap()
                })
                .unwrap_or(0);
            let p = rest.remove(idx);
            pos = *p.pts.last().unwrap();
            self.paths.push(p);
        }
    }

    pub fn to_ops(&self, m: &MachineConfig, c: &CutParams) -> Vec<Op> {
        self.to_ops_only(m, c, None)
    }

    /// Like [`Job::to_ops`], but only the paths with `keep[index]` set
    /// (None = all). The start / finish steps stay.
    pub fn to_ops_only(&self, m: &MachineConfig, c: &CutParams, keep: Option<&[bool]>) -> Vec<Op> {
        let mut ops = Vec::new();
        if m.functions.delay_before_start_ms > 0 {
            ops.push(Op::Dwell { ms: m.functions.delay_before_start_ms });
        }
        if m.park_at_start {
            let p = m.park[4];
            ops.push(Op::Park { x: p.x, y: p.y, z: p.z });
        }
        let during = m.io.during_work_outputs();
        for &n in &during {
            ops.push(Op::Output { n, on: true });
        }
        // Air solenoid on for the job (the plasma does its own pre- and post-flow).
        let air = m.io.air_outputs();
        for &n in &air {
            ops.push(Op::Output { n, on: true });
        }

        // Scriber and marker pen: each sits at torch + its offset, so the
        // torch goes to point - offset; each has its own heights, output and
        // macros. Marks travel at their own height (0 = the cut's).
        let heads = |k: PathKind| -> Option<MarkHead<'_>> {
            let f = &m.functions;
            let tr = |h: f64| if h > 0.0 { h } else { c.floating_height };
            match k {
                PathKind::Mark if f.scriber_enabled => Some(MarkHead {
                    off: f.scriber_offset,
                    z: f.scriber_height,
                    travel: tr(f.scriber_travel_height),
                    out: Some(m.io.marker_output()),
                    before: &m.scribe_before,
                    after: &m.scribe_after,
                    end: &m.scribe_end,
                }),
                PathKind::Pen if f.marker_enabled => Some(MarkHead {
                    off: f.marker_offset,
                    z: f.marker_height,
                    travel: tr(f.marker_travel_height),
                    out: m.io.pen_output(),
                    before: &m.marker_before,
                    after: &m.marker_after,
                    end: &m.marker_end,
                }),
                _ => None,
            }
        };
        // Probe before a pierce unless the last probe was within
        // `next_sense_distance` (then its plate height is reused).
        let sensing = m.sensing.ohmic || m.sensing.floating_switch;
        let mut last_probe: Option<Point> = None;
        // Fire: at the transfer height when the pierce height is above the
        // highest height the pilot arc still transfers from, then up to the
        // pierce height once the arc is there.
        let fire_z = transfer_height(m, c);
        let fire = |ops: &mut Vec<Op>, at: Point| {
            ops.push(Op::Z { height: fire_z, feed: m.z.max_speed });
            macro_ops(&m.before_fire, m, fire_z, at, ops);
            ops.push(Op::TorchOn { wait_arc_ok: m.thc.wait_arc_ok });
            if fire_z < c.pierce_height - 1e-9 {
                ops.push(Op::Z { height: c.pierce_height, feed: m.z.max_speed });
            }
        };
        let mut probe_at = |p: Point, ops: &mut Vec<Op>| {
            if !sensing {
                return;
            }
            let near = m.functions.next_sense_distance > 0.0 && last_probe.is_some_and(|q| q.dist(p) < m.functions.next_sense_distance);
            if !near {
                ops.push(Op::ProbeMaterial);
                last_probe = Some(p);
            }
        };
        for (index, path) in self.paths.iter().enumerate() {
            if keep.is_some_and(|k| !k.get(index).copied().unwrap_or(false)) {
                continue;
            }
            let Some(&start) = path.pts.first() else { continue };
            if path.kind.is_mark() {
                // Head switched off: its paths are left out.
                let Some(h) = heads(path.kind) else { continue };
                ops.push(Op::PathStart { index });
                ops.push(Op::ZAtLeast { height: h.travel, feed: m.z.max_speed });
                let at = |p: Point| Point::new(p.x - h.off[0], p.y - h.off[1]);
                ops.push(Op::Rapid(at(start)));
                ops.push(Op::Z { height: h.z, feed: m.z.max_speed });
                macro_ops(h.before, m, h.z, at(start), &mut ops);
                if let Some(n) = h.out {
                    ops.push(Op::Output { n, on: true });
                }
                for &p in &path.pts[1..] {
                    ops.push(Op::Cut { to: at(p), feed: c.mark_speed, thc: false });
                }
                if let Some(n) = h.out {
                    ops.push(Op::Output { n, on: false });
                }
                let end = at(*path.pts.last().unwrap());
                macro_ops(h.after, m, h.z, end, &mut ops);
                // Last mark of this head in the run: "when finished".
                if self.paths.get(index + 1).is_none_or(|p| p.kind != path.kind) {
                    macro_ops(h.end, m, h.z, end, &mut ops);
                }
                continue;
            }
            ops.push(Op::PathStart { index });
            ops.push(Op::ZAtLeast { height: c.floating_height, feed: m.z.max_speed });
            ops.push(Op::Rapid(start));
            let small = path
                .bounds()
                .map(|(lo, hi)| (hi.x - lo.x).max(hi.y - lo.y) < m.speed2_below_size)
                .unwrap_or(false);
            let feed = if small { c.cut_speed2 } else { c.cut_speed };
            match path.kind {
                PathKind::Mark | PathKind::Pen => unreachable!(),
                PathKind::Peck => {
                    // Pierce once at the centre and stay put: the arc blows a hole.
                    probe_at(start, &mut ops);
                    fire(&mut ops, start);
                    ops.push(Op::Dwell { ms: c.pierce_time_ms });
                    ops.push(Op::TorchOff);
                    macro_ops(&m.after_cut, m, c.pierce_height, start, &mut ops);
                }
                PathKind::Cut => {
                    probe_at(start, &mut ops);
                    fire(&mut ops, start);
                    ops.push(Op::Dwell { ms: c.pierce_time_ms });
                    ops.push(Op::Z { height: c.cut_height, feed: m.z.max_speed });
                    // Height control may be switched on mid-cut: every cut can
                    // have it; the machine uses it while THC is ticked.
                    for &p in &path.pts[1..] {
                        ops.push(Op::Cut { to: p, feed, thc: true });
                    }
                    // Run on past the end with the arc still on, so the
                    // torch never stands still while it is lit. No height
                    // control there: the arc leaves the plate on open ends.
                    let more = if path.ran_on { vec![] } else { run_on(path, c.run_on) };
                    for &p in &more {
                        ops.push(Op::Cut { to: p, feed, thc: false });
                    }
                    ops.push(Op::TorchOff);
                    let end = more.last().copied().unwrap_or(*path.pts.last().unwrap());
                    macro_ops(&m.after_cut, m, c.cut_height, end, &mut ops);
                }
            }
        }
        ops.push(Op::ZAtLeast { height: c.floating_height, feed: m.z.max_speed });
        for &n in &during {
            ops.push(Op::Output { n, on: false });
        }
        if m.park_at_finish {
            let p = m.park[5];
            ops.push(Op::Park { x: p.x, y: p.y, z: p.z });
        }
        // "When the job is finished" steps, from where the last path ended.
        if !m.job_end.is_empty() {
            let end = self.paths.iter().rev().find_map(|p| p.pts.last().copied()).unwrap_or_default();
            macro_ops(&m.job_end, m, c.floating_height, end, &mut ops);
        }
        ops
    }
}

/// Points to cut after the end of `path` for a run-on of `dist` mm: a closed
/// contour goes round again over its start (in its own kerf), an open path
/// (one with a lead-out) goes on straight in the direction of its last
/// segment.
pub fn run_on(path: &Polyline, dist: f64) -> Vec<Point> {
    let pts = &path.pts;
    if dist <= 1e-9 || pts.len() < 2 {
        return vec![];
    }
    let (first, last) = (pts[0], pts[pts.len() - 1]);
    if first.dist(last) < 1e-3 {
        let mut out = vec![];
        let mut left = dist;
        for w in pts.windows(2) {
            let d = w[0].dist(w[1]);
            if d < 1e-12 {
                continue;
            }
            if d >= left {
                let t = left / d;
                out.push(Point::new(w[0].x + (w[1].x - w[0].x) * t, w[0].y + (w[1].y - w[0].y) * t));
                return out;
            }
            out.push(w[1]);
            left -= d;
        }
        return out;
    }
    // Direction of the last non-zero segment.
    let Some(prev) = pts.iter().rev().skip(1).find(|p| p.dist(last) > 1e-9) else { return vec![] };
    let d = prev.dist(last);
    let (ux, uy) = ((last.x - prev.x) / d, (last.y - prev.y) / d);
    vec![Point::new(last.x + ux * dist, last.y + uy * dist)]
}

/// Height the torch fires at: the pierce height, or "Transfer height max"
/// (Settings → Electronics) when the pierce height is above it (0 = off).
/// Paths to cut, like a printer's page range: "1-5, 7, 10" (1-based, `n`
/// paths). Empty = all. Returns which paths to keep, or what is wrong.
pub fn parse_path_range(text: &str, n: usize) -> Result<Vec<bool>, String> {
    let mut keep = vec![false; n];
    if text.trim().is_empty() {
        return Ok(vec![true; n]);
    }
    for part in text.split([',', ';', ' ']).map(str::trim).filter(|s| !s.is_empty()) {
        let num = |s: &str| -> Result<usize, String> {
            let v: usize = s.trim().parse().map_err(|_| format!("\"{s}\" is not a path number"))?;
            if v == 0 || v > n {
                return Err(format!("there is no path {v} (1–{n})"));
            }
            Ok(v)
        };
        let (a, b) = match part.split_once('-') {
            // "7-" = from 7 to the end, "-3" = up to 3.
            Some((a, b)) => (if a.trim().is_empty() { 1 } else { num(a)? }, if b.trim().is_empty() { n } else { num(b)? }),
            None => {
                let v = num(part)?;
                (v, v)
            }
        };
        let (a, b) = (a.min(b), a.max(b));
        for k in a..=b {
            keep[k - 1] = true;
        }
    }
    Ok(keep)
}

/// A marking head (scriber or marker pen) as the job builder uses it.
struct MarkHead<'a> {
    off: [f64; 2],
    z: f64,
    travel: f64,
    out: Option<u8>,
    before: &'a [MacroStep],
    after: &'a [MacroStep],
    end: &'a [MacroStep],
}

/// Height the torch fires at: always the pierce height ("Transfer height
/// max" was taken out, 2026-12-10).
pub fn transfer_height(_m: &MachineConfig, c: &CutParams) -> f64 {
    c.pierce_height
}

/// Append the ops for macro steps, starting at work height z and XY t.
/// Returns the height and XY afterwards.
pub fn macro_ops(steps: &[MacroStep], m: &MachineConfig, mut z: f64, mut at: Point, ops: &mut Vec<Op>) -> (f64, Point) {
    let zf = m.z.max_speed;
    // After a "Go to", XY is a table position (not work coordinates).
    let mut table: Option<Point> = None;
    // Open IFs: index of their SkipUnless op, and of the Skip at their ELSE.
    let mut ifs: Vec<(usize, Option<usize>)> = vec![];
    let patch = |ops: &mut Vec<Op>, at: usize, to: usize| match &mut ops[at] {
        Op::SkipUnless { skip, .. } | Op::Skip(skip) => *skip = to - at - 1,
        _ => {}
    };
    for s in steps {
        match *s {
            MacroStep::If(src, on) => {
                ifs.push((ops.len(), None));
                ops.push(Op::SkipUnless { src, on, skip: 0 });
            }
            MacroStep::Else => {
                if let Some((cond, None)) = ifs.last().copied() {
                    let at = ops.len();
                    ops.push(Op::Skip(0));
                    patch(ops, cond, at + 1);
                    ifs.last_mut().unwrap().1 = Some(at);
                }
            }
            MacroStep::EndIf => {
                if let Some((cond, els)) = ifs.pop() {
                    let end = ops.len();
                    match els {
                        Some(e) => patch(ops, e, end),
                        None => patch(ops, cond, end),
                    }
                }
            }
            MacroStep::Pause => ops.push(Op::Halt { stop: false }),
            MacroStep::Stop => ops.push(Op::Halt { stop: true }),
            MacroStep::Warn(n) => ops.push(Op::Warn(n)),
            MacroStep::SetVar(n, on) => ops.push(Op::SetVar { n, on }),
            MacroStep::ZUp(d) => {
                z += d;
                ops.push(Op::Z { height: z, feed: zf });
            }
            MacroStep::ZTo(h) => {
                z = h;
                ops.push(Op::Z { height: z, feed: zf });
            }
            MacroStep::ZTop => {
                z = m.z.soft_max;
                ops.push(Op::ZTop { feed: zf });
            }
            MacroStep::Wait(ms) => ops.push(Op::Dwell { ms }),
            MacroStep::Output(n, on) => ops.push(Op::Output { n: n.clamp(1, 2), on }),
            MacroStep::ExpOutput(n, on) => ops.push(Op::ExpOutput { n: n.max(1), on }),
            MacroStep::ExpWait(n, on, timeout_ms) => ops.push(Op::ExpWait { n: n.max(1), on, timeout_ms }),
            MacroStep::MoveBy(dx, dy) => match &mut table {
                Some(t) => {
                    *t = Point::new(t.x + dx, t.y + dy);
                    ops.push(Op::RapidAbs(*t));
                }
                None => {
                    at = Point::new(at.x + dx, at.y + dy);
                    ops.push(Op::Rapid(at));
                }
            },
            MacroStep::GoTo(x, y) => {
                table = Some(Point::new(x, y));
                ops.push(Op::RapidAbs(Point::new(x, y)));
            }
            // Run by the screen between parts of the macro (run_steps), never
            // inside a job.
            MacroStep::Home(_) => {}
        }
    }
    // An IF without END IF runs to the end of the steps.
    while let Some((cond, els)) = ifs.pop() {
        let end = ops.len();
        match els {
            Some(e) => patch(ops, e, end),
            None => patch(ops, cond, end),
        }
    }
    (z, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fire_macros_wrap_the_torch() {
        let mut m = MachineConfig::default();
        m.before_fire = vec![MacroStep::Output(2, true), MacroStep::Wait(200)];
        m.after_cut = vec![MacroStep::ZUp(5.0)];
        m.io.out2 = crate::config::OutputMode::Air;
        let sq = Polyline::new(vec![Point::new(0., 0.), Point::new(10., 0.), Point::new(10., 10.), Point::new(0., 0.)]);
        let c = CutParams::default();
        let ops = Job { paths: vec![sq] }.to_ops(&m, &c);
        let on = ops.iter().position(|o| matches!(o, Op::TorchOn { .. })).unwrap();
        assert_eq!(ops[on - 2], Op::Output { n: 2, on: true });
        assert_eq!(ops[on - 1], Op::Dwell { ms: 200 });
        let off = ops.iter().position(|o| matches!(o, Op::TorchOff)).unwrap();
        assert_eq!(ops[off + 1], Op::Z { height: c.cut_height + 5.0, feed: m.z.max_speed });
        // Air goes on at the start and is not switched off by the job.
        assert_eq!(ops[0], Op::Output { n: 2, on: true });
        assert!(!ops.contains(&Op::Output { n: 2, on: false }));
    }

    #[test]
    fn path_ranges_like_a_printer() {
        let on = |t: &str| parse_path_range(t, 12).map(|k| k.iter().enumerate().filter(|(_, &b)| b).map(|(i, _)| i + 1).collect::<Vec<_>>());
        assert_eq!(on("1-5,7,10").unwrap(), vec![1, 2, 3, 4, 5, 7, 10]);
        assert_eq!(on(" 3 ; 9-  ").unwrap(), vec![3, 9, 10, 11, 12]);
        assert_eq!(on("-2, 5-4").unwrap(), vec![1, 2, 4, 5]);
        assert_eq!(on("").unwrap().len(), 12);
        assert!(on("13").is_err());
        assert!(on("0").is_err());
        assert!(on("a-3").is_err());

        // Only the kept paths are cut; start and finish steps stay.
        let m = MachineConfig::default();
        let sq = |x: f64| Polyline::new(vec![Point::new(x, 0.), Point::new(x + 10., 0.), Point::new(x + 10., 10.), Point::new(x, 0.)]);
        let job = Job { paths: vec![sq(0.0), sq(20.0), sq(40.0)] };
        let ops = job.to_ops_only(&m, &CutParams::default(), Some(&[false, true, false]));
        let starts: Vec<usize> = ops.iter().filter_map(|o| if let Op::PathStart { index } = o { Some(*index) } else { None }).collect();
        assert_eq!(starts, vec![1]);
        assert_eq!(ops.iter().filter(|o| matches!(o, Op::TorchOn { .. })).count(), 1);
    }

    #[test]
    fn macro_if_else_endif_become_skips() {
        let m = MachineConfig::default();
        let src = InSrc::Controller(6);
        let steps = [
            MacroStep::If(src, false),
            MacroStep::Warn(0),
            MacroStep::Pause,
            MacroStep::Else,
            MacroStep::Wait(100),
            MacroStep::EndIf,
            MacroStep::ZTop,
        ];
        let mut ops = vec![];
        macro_ops(&steps, &m, 0.0, Point::default(), &mut ops);
        assert_eq!(
            ops,
            vec![
                Op::SkipUnless { src, on: false, skip: 3 }, // over Warn, Halt and the Skip
                Op::Warn(0),
                Op::Halt { stop: false },
                Op::Skip(1), // over the ELSE branch
                Op::Dwell { ms: 100 },
                Op::ZTop { feed: m.z.max_speed },
            ]
        );
        // No ELSE, no END IF: skips to the end.
        let mut ops = vec![];
        macro_ops(&[MacroStep::If(src, true), MacroStep::Stop, MacroStep::Wait(5)], &m, 0.0, Point::default(), &mut ops);
        assert_eq!(ops[0], Op::SkipUnless { src, on: true, skip: 2 });
    }

    #[test]
    fn cuts_run_on_past_the_end_before_the_torch_goes_off() {
        let m = MachineConfig::default();
        let c = CutParams { run_on: 2.0, ..CutParams::default() };
        // Closed: overlaps its own start.
        let sq = Polyline::new(vec![Point::new(0., 0.), Point::new(10., 0.), Point::new(10., 10.), Point::new(0., 0.)]);
        let ops = Job { paths: vec![sq] }.to_ops(&m, &c);
        let off = ops.iter().position(|o| matches!(o, Op::TorchOff)).unwrap();
        assert!(matches!(ops[off - 1], Op::Cut { to, thc: false, .. } if to.dist(Point::new(2., 0.)) < 1e-9));
        // Open (lead-out): straight on.
        let open = Polyline::new(vec![Point::new(0., 0.), Point::new(10., 0.), Point::new(10., 5.)]);
        assert_eq!(run_on(&open, 2.0), vec![Point::new(10., 7.)]);
        // Off.
        assert!(run_on(&open, 0.0).is_empty());
        // Short closed contour: goes round as far as it can, past corners.
        let tri = Polyline::new(vec![Point::new(0., 0.), Point::new(1., 0.), Point::new(1., 1.), Point::new(0., 0.)]);
        let r = run_on(&tri, 1.5);
        assert_eq!(r[0], Point::new(1., 0.));
        assert!(r[1].dist(Point::new(1., 0.5)) < 1e-9);
    }

    #[test]
    fn job_end_macro_runs_last_and_go_to_is_absolute() {
        let mut m = MachineConfig::default();
        m.job_end = vec![MacroStep::ZTop, MacroStep::GoTo(5.0, 900.0), MacroStep::MoveBy(10.0, 0.0)];
        let sq = Polyline::new(vec![Point::new(0., 0.), Point::new(10., 0.), Point::new(10., 10.), Point::new(0., 0.)]);
        let ops = Job { paths: vec![sq] }.to_ops(&m, &CutParams::default());
        let n = ops.len();
        assert_eq!(ops[n - 3], Op::ZTop { feed: m.z.max_speed });
        assert_eq!(ops[n - 2], Op::RapidAbs(Point::new(5.0, 900.0)));
        assert_eq!(ops[n - 1], Op::RapidAbs(Point::new(15.0, 900.0)), "a move after Go to stays on the table");
    }

    #[test]
    fn start_and_finish_park() {
        let mut m = MachineConfig::default();
        m.park_at_start = true;
        m.park_at_finish = true;
        m.park[4] = crate::config::ParkPos { x: Some(0.0), y: None, z: None };
        m.park[5] = crate::config::ParkPos { x: Some(10.0), y: Some(1200.0), z: Some(50.0) };
        m.job_end = vec![MacroStep::Wait(100)];
        let sq = Polyline::new(vec![Point::new(0., 0.), Point::new(10., 0.), Point::new(10., 10.), Point::new(0., 0.)]);
        let ops = Job { paths: vec![sq] }.to_ops(&m, &CutParams::default());
        assert_eq!(ops[0], Op::Park { x: Some(0.0), y: None, z: None });
        let n = ops.len();
        assert_eq!(ops[n - 2], Op::Park { x: Some(10.0), y: Some(1200.0), z: Some(50.0) });
        assert_eq!(ops[n - 1], Op::Dwell { ms: 100 }, "the finish macro runs after parking");
    }

    #[test]
    fn marking_uses_marker_output_offset_and_speed() {
        let mut m = MachineConfig::default();
        m.io.out2 = crate::config::OutputMode::Marker;
        m.functions.scriber_offset = [10.0, -5.0];
        let mut line = Polyline::new(vec![Point::new(50., 50.), Point::new(60., 50.)]);
        line.kind = PathKind::Mark;
        let c = CutParams::default();
        let ops = Job { paths: vec![line] }.to_ops(&m, &c);
        assert!(ops.contains(&Op::Rapid(Point::new(40., 55.))), "torch goes to point - offset");
        assert!(ops.contains(&Op::Output { n: 2, on: true }));
        assert!(ops.contains(&Op::Cut { to: Point::new(50., 55.), feed: c.mark_speed, thc: false }));
        assert!(!ops.iter().any(|o| matches!(o, Op::TorchOn { .. })), "no plasma for marks");
        assert_eq!(ops.iter().filter(|o| **o == Op::Output { n: 2, on: false }).count(), 1);
    }

    #[test]
    fn scribe_macros_wrap_each_mark_and_the_marking() {
        let mut m = MachineConfig::default();
        m.io.out2 = crate::config::OutputMode::Marker;
        m.scribe_before = vec![MacroStep::Wait(111)];
        m.scribe_after = vec![MacroStep::Wait(222)];
        m.scribe_end = vec![MacroStep::Wait(333)];
        let mark = |x: f64| {
            let mut l = Polyline::new(vec![Point::new(x, 0.), Point::new(x + 5., 0.)]);
            l.kind = PathKind::Mark;
            l
        };
        let cut = Polyline::new(vec![Point::new(0., 0.), Point::new(10., 0.), Point::new(10., 10.), Point::new(0., 0.)]);
        let ops = Job { paths: vec![mark(0.), mark(20.), cut] }.to_ops(&m, &CutParams::default());
        let at = |o: Op| ops.iter().enumerate().filter(|(_, x)| **x == o).map(|(i, _)| i).collect::<Vec<_>>();
        let (on, off) = (at(Op::Output { n: 2, on: true }), at(Op::Output { n: 2, on: false }));
        assert_eq!(at(Op::Dwell { ms: 111 }), vec![on[0] - 1, on[1] - 1], "before each mark");
        assert_eq!(at(Op::Dwell { ms: 222 }), vec![off[0] + 1, off[1] + 1], "after each mark");
        let end = at(Op::Dwell { ms: 333 });
        assert_eq!(end, vec![off[1] + 2], "once, after the last mark");
        assert!(end[0] < ops.iter().position(|o| matches!(o, Op::TorchOn { .. })).unwrap(), "before the plasma");
    }

    #[test]
    fn marks_travel_at_the_scribe_travel_height() {
        let mut m = MachineConfig::default();
        m.io.out2 = crate::config::OutputMode::Marker;
        m.functions.scriber_travel_height = 30.0;
        let c = CutParams { floating_height: 8.0, ..CutParams::default() };
        let mut mark = Polyline::new(vec![Point::new(50., 50.), Point::new(60., 50.)]);
        mark.kind = PathKind::Mark;
        let cut = Polyline::new(vec![Point::new(0., 0.), Point::new(10., 0.), Point::new(10., 10.), Point::new(0., 0.)]);
        let ops = Job { paths: vec![mark, cut] }.to_ops(&m, &c);
        let rapids: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| matches!(o, Op::Rapid(_))).map(|(i, _)| i).collect();
        assert_eq!(ops[rapids[0] - 1], Op::ZAtLeast { height: 30.0, feed: m.z.max_speed }, "to the mark at (at least) the scribe travel height");
        assert_eq!(ops[rapids[1] - 1], Op::ZAtLeast { height: 8.0, feed: m.z.max_speed }, "to the cut at (at least) the normal travel height");
        // 0 = same as the travel height.
        m.functions.scriber_travel_height = 0.0;
        let mut mark = Polyline::new(vec![Point::new(50., 50.), Point::new(60., 50.)]);
        mark.kind = PathKind::Mark;
        let ops = Job { paths: vec![mark] }.to_ops(&m, &c);
        let r = ops.iter().position(|o| matches!(o, Op::Rapid(_))).unwrap();
        assert_eq!(ops[r - 1], Op::ZAtLeast { height: 8.0, feed: m.z.max_speed });
    }

    #[test]
    fn marker_head_has_its_own_offset_output_and_can_be_switched_off() {
        let mut m = MachineConfig::default();
        m.io.out1 = crate::config::OutputMode::Pen;
        m.io.out2 = crate::config::OutputMode::Marker;
        m.functions.scriber_offset = [10.0, 0.0];
        m.functions.marker_offset = [0.0, 20.0];
        m.functions.marker_height = 4.0;
        let c = CutParams::default();
        let mut scr = Polyline::new(vec![Point::new(0., 0.), Point::new(5., 0.)]);
        scr.kind = PathKind::Mark;
        let mut pen = Polyline::new(vec![Point::new(0., 0.), Point::new(0., 5.)]);
        pen.kind = PathKind::Pen;
        let ops = Job { paths: vec![scr.clone(), pen.clone()] }.to_ops(&m, &c);
        assert!(ops.contains(&Op::Rapid(Point::new(-10.0, 0.0))), "scriber offset");
        assert!(ops.contains(&Op::Rapid(Point::new(0.0, -20.0))), "marker offset");
        assert!(ops.contains(&Op::Output { n: 1, on: true }), "marker on OUT1");
        assert!(ops.contains(&Op::Output { n: 2, on: true }), "scriber on OUT2");
        assert!(ops.contains(&Op::Z { height: 4.0, feed: m.z.max_speed }), "marker height");
        m.functions.marker_enabled = false;
        let ops = Job { paths: vec![scr, pen] }.to_ops(&m, &c);
        assert!(!ops.contains(&Op::Output { n: 1, on: true }), "marker off: its paths are left out");
        assert_eq!(ops.iter().filter(|o| matches!(o, Op::PathStart { .. })).count(), 1);
    }
    #[test]
    fn always_fires_at_the_pierce_height() {
        let mut m = MachineConfig::default();
        m.sensing.transfer_height_max = 3.0;
        let c = CutParams { pierce_height: 5.0, ..CutParams::default() };
        let sq = Polyline::new(vec![Point::new(0., 0.), Point::new(10., 0.), Point::new(10., 10.), Point::new(0., 0.)]);
        let ops = Job { paths: vec![sq] }.to_ops(&m, &c);
        let on = ops.iter().position(|o| matches!(o, Op::TorchOn { .. })).unwrap();
        assert_eq!(ops[on - 1], Op::Z { height: 5.0, feed: m.z.max_speed }, "old transfer height setting ignored");
        assert!(matches!(ops[on + 1], Op::Dwell { .. }));
    }

    #[test]
    fn cut_sequence_has_pierce_then_cut_then_off() {
        let sq = Polyline::new(vec![
            Point::new(0., 0.),
            Point::new(100., 0.),
            Point::new(100., 100.),
            Point::new(0., 0.),
        ]);
        let job = Job { paths: vec![sq] };
        let ops = job.to_ops(&MachineConfig::default(), &CutParams::default());
        let on = ops.iter().position(|o| matches!(o, Op::TorchOn { .. })).unwrap();
        let off = ops.iter().position(|o| matches!(o, Op::TorchOff)).unwrap();
        assert!(matches!(ops[on + 1], Op::Dwell { .. }));
        assert!(ops[on..off].iter().any(|o| matches!(o, Op::Cut { .. })));
    }

    #[test]
    fn peck_pierces_once_without_moving() {
        let mut p = Polyline::new(vec![Point::new(20., 30.)]);
        p.kind = PathKind::Peck;
        let ops = Job { paths: vec![p] }.to_ops(&MachineConfig::default(), &CutParams::default());
        assert!(ops.contains(&Op::Rapid(Point::new(20., 30.))));
        let on = ops.iter().position(|o| matches!(o, Op::TorchOn { .. })).unwrap();
        assert!(matches!(ops[on + 1], Op::Dwell { .. }));
        assert_eq!(ops[on + 2], Op::TorchOff);
        assert!(!ops.iter().any(|o| matches!(o, Op::Cut { .. })));
    }
}
