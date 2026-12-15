//! Cut planning ("MyMiniCam"): which side of each contour is scrap, cut
//! direction, where to pierce, lead-in/lead-out geometry and cut order.
//!
//! * Closed cut paths are classified by nesting: a contour inside an even
//!   number of others is a part outline (scrap outside), inside an odd number
//!   a hole (scrap inside). Leads always sit on the scrap side.
//! * With `auto_direction`, outlines are cut clockwise and holes
//!   counter-clockwise, which keeps the good side on the right of travel.
//! * The pierce point is either picked by the user (`PathEdit::start`) or the
//!   point nearest to where the torch already is, kept off corners.
//! * Order: marking first, then innermost contours first, nearest-neighbour
//!   within each nesting level (holes are cut before the part falls free).

use crate::config::{LeadKind, LeadSpec, SmallHoleMode};
use crate::geom::{PathKind, Point, Polyline};
use crate::toolpath::Job;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Distance under which a path counts as closed [mm].
pub const CLOSE_TOL: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    /// Closed outline of a part: scrap is outside.
    Part,
    /// Closed contour inside a part: scrap is inside.
    Hole,
    /// Open cut path: no side, no leads.
    Open,
    /// Marking / scribing: no leads.
    Mark,
    /// Small hole pecked with one pierce at its centre.
    Peck,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Part => "outside",
            Role::Hole => "inside",
            Role::Open => "open",
            Role::Mark => "mark",
            Role::Peck => "peck",
        }
    }
}

/// Replace holes no wider than `max_size` (on the drawing, before kerf) with
/// scribe marks (a + across the hole and its circle) or a single pierce at the
/// centre. `drawn` are the paths `planned[..].src` points into. Marks are
/// moved to the front with the other marking, keeping their order.
/// With `round_only`, only true circles are replaced (slots, squares and
/// other small shapes are still cut).
pub fn small_holes(planned: Vec<Planned>, drawn: &[Polyline], max_size: f64, mode: SmallHoleMode, round_only: bool) -> Vec<Planned> {
    if mode == SmallHoleMode::Cut || max_size <= 0.0 {
        return planned;
    }
    let mut out = Vec::with_capacity(planned.len());
    for p in planned {
        let hole = drawn.get(p.src).filter(|_| p.role == Role::Hole);
        let Some((lo, hi)) = hole.and_then(|d| d.bounds()) else {
            out.push(p);
            continue;
        };
        if (hi.x - lo.x).max(hi.y - lo.y) > max_size + 1e-9 || (round_only && !is_circle(&hole.unwrap().pts)) {
            out.push(p);
            continue;
        }
        let c = Point::new((lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0);
        let single = |role: Role, kind: PathKind, pts: Vec<Point>| {
            let mut contour = Polyline::new(pts);
            contour.kind = kind;
            contour.layer = p.contour.layer.clone();
            Planned {
                src: p.src,
                role,
                depth: p.depth,
                contour,
                lead_in: vec![],
                lead_out: vec![],
                scrap_normal: Point::default(),
                kerf_failed: false,
                tight: false,
            }
        };
        match mode {
            SmallHoleMode::Cut => unreachable!(),
            SmallHoleMode::Peck => out.push(single(Role::Peck, PathKind::Peck, vec![c])),
            SmallHoleMode::Scribe => {
                let (rx, ry) = ((hi.x - lo.x) / 2.0, (hi.y - lo.y) / 2.0);
                out.push(single(Role::Mark, PathKind::Mark, vec![Point::new(c.x - rx, c.y), Point::new(c.x + rx, c.y)]));
                out.push(single(Role::Mark, PathKind::Mark, vec![Point::new(c.x, c.y - ry), Point::new(c.x, c.y + ry)]));
                out.push(single(Role::Mark, PathKind::Mark, hole.unwrap().pts.clone()));
            }
        }
    }
    out.sort_by_key(|p| p.role != Role::Mark);
    out
}

/// A closed path that is a true circle: every vertex and every segment
/// midpoint is the same distance from the centre (within 4 % or 0.1 mm).
/// Polygons such as squares and octagons fail on their midpoints.
pub fn is_circle(pts: &[Point]) -> bool {
    if pts.len() < 9 || pts[0].dist(*pts.last().unwrap()) > 1e-6 {
        return false;
    }
    let Some((lo, hi)) = Polyline::new(pts.to_vec()).bounds() else { return false };
    let (w, h) = (hi.x - lo.x, hi.y - lo.y);
    let r = (w + h) / 4.0;
    if r <= 0.0 || (w - h).abs() > 0.04 * w.max(h) {
        return false;
    }
    let c = Point::new((lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0);
    let tol = (0.04 * r).max(0.1);
    pts.windows(2).all(|s| {
        let mid = Point::new((s[0].x + s[1].x) / 2.0, (s[0].y + s[1].y) / 2.0);
        (s[0].dist(c) - r).abs() <= tol && (mid.dist(c) - r).abs() <= tol
    })
}

/// Mark holes narrower than twice the kerf width (`tight`): the arc takes a
/// kerf off both sides, so there is hardly any room and they may not cut well.
pub fn flag_tight_holes(planned: &mut [Planned], drawn: &[Polyline], kerf: f64) {
    if kerf <= 0.0 {
        return;
    }
    for p in planned.iter_mut().filter(|p| p.role == Role::Hole) {
        if let Some((lo, hi)) = drawn.get(p.src).and_then(|d| d.bounds()) {
            p.tight = (hi.x - lo.x).min(hi.y - lo.y) < 2.0 * kerf - 1e-9;
        }
    }
}

/// Per-path user overrides, keyed by the index of the path in the drawing.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PathEdit {
    /// Pierce point picked by the user (same coordinates as the paths).
    pub start: Option<Point>,
    /// Put the leads on the other side (treat a hole as an outline or v.v.).
    pub flip_side: bool,
    /// Not cut (right-click → Ignore path); still shown, dashed.
    #[serde(default)]
    pub skip: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CamOpts {
    pub lead_in: LeadSpec,
    pub lead_out: LeadSpec,
    pub auto_direction: bool,
    /// Half the kerf width [mm]; 0 = cut on the drawn line.
    pub kerf_offset: f64,
}

/// One path, ready to cut.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    /// Index into the input paths.
    pub src: usize,
    pub role: Role,
    /// Nesting depth (0 = not inside any closed contour).
    pub depth: usize,
    /// The cut line itself, starting and (if closed) ending at the start point.
    pub contour: Polyline,
    /// From the pierce point to `contour.pts[0]` (empty = pierce on the line).
    pub lead_in: Vec<Point>,
    /// From the end of the contour outward (empty = none).
    pub lead_out: Vec<Point>,
    /// Unit normal pointing to the scrap side at the start point (zero if none).
    pub scrap_normal: Point,
    /// The kerf offset was impossible (feature narrower than the kerf): cut on the line.
    pub kerf_failed: bool,
    /// A hole narrower than twice the kerf: it may not cut well (`flag_tight_holes`).
    pub tight: bool,
}

impl Planned {
    pub fn pierce(&self) -> Point {
        self.lead_in.first().copied().unwrap_or(self.contour.pts[0])
    }

    pub fn start(&self) -> Point {
        self.contour.pts[0]
    }

    /// Lead-in + contour + lead-out as one torch path.
    pub fn full(&self) -> Polyline {
        let mut pts = self.lead_in.clone();
        if !pts.is_empty() {
            pts.pop(); // last lead-in point == contour start
        }
        pts.extend_from_slice(&self.contour.pts);
        if !self.lead_out.is_empty() {
            pts.extend_from_slice(&self.lead_out[1..]);
        }
        self.contour.with_pts(pts)
    }

    /// Like `full`, with the run-on built in for a closed contour without a
    /// lead-out: after the contour it follows the line round again over its
    /// start for `run_on` mm (a lead-in alone must not make it go straight
    /// off into the part). With a lead-out, the lead-out starts right at the
    /// end of the contour and the job runs on straight past it, into the
    /// scrap. Open paths are left to the job too.
    pub fn full_with_run_on(&self, run_on: f64) -> Polyline {
        let c = &self.contour.pts;
        if run_on <= 1e-9 || self.contour.kind != crate::geom::PathKind::Cut || !self.contour.is_closed(1e-3) || self.lead_out.len() > 1 {
            return self.full();
        }
        let more = crate::toolpath::run_on(&self.contour, run_on);
        if more.is_empty() {
            return self.full();
        }
        let mut pts = self.lead_in.clone();
        if !pts.is_empty() {
            pts.pop();
        }
        pts.extend_from_slice(c);
        pts.extend_from_slice(&more);
        let mut out = self.contour.with_pts(pts);
        out.ran_on = true;
        out
    }
}
/// Turn planned paths into a job in cut order; closed contours without a
/// lead-out get their run-on (`run_on` mm round over the start).
pub fn to_job(planned: &[Planned], run_on: f64) -> Job {
    Job { paths: planned.iter().map(|p| p.full_with_run_on(run_on)).collect() }
}

// --- small vector helpers -------------------------------------------------

fn sub(a: Point, b: Point) -> Point {
    Point::new(a.x - b.x, a.y - b.y)
}
fn add(a: Point, b: Point) -> Point {
    Point::new(a.x + b.x, a.y + b.y)
}
fn mul(a: Point, k: f64) -> Point {
    Point::new(a.x * k, a.y * k)
}
fn unit(a: Point) -> Point {
    let l = a.x.hypot(a.y);
    if l > 1e-12 {
        mul(a, 1.0 / l)
    } else {
        Point::default()
    }
}

/// Point-in-polygon (even-odd rule); `poly` may or may not repeat its first point.
pub fn contains(poly: &[Point], p: Point) -> bool {
    let n = poly.len();
    let mut inside = false;
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Nearest point on a polyline: (segment index, parameter 0..1, point, distance).
pub fn nearest_on(pts: &[Point], p: Point) -> Option<(usize, f64, Point, f64)> {
    let mut best: Option<(usize, f64, Point, f64)> = None;
    for (i, w) in pts.windows(2).enumerate() {
        let d = sub(w[1], w[0]);
        let l2 = d.x * d.x + d.y * d.y;
        let t = if l2 > 0.0 {
            (((p.x - w[0].x) * d.x + (p.y - w[0].y) * d.y) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = add(w[0], mul(d, t));
        let dist = q.dist(p);
        if best.is_none_or(|b| dist < b.3) {
            best = Some((i, t, q, dist));
        }
    }
    best
}

fn bbox_dist(b: (Point, Point), p: Point) -> f64 {
    let dx = (b.0.x - p.x).max(0.0).max(p.x - b.1.x);
    let dy = (b.0.y - p.y).max(0.0).max(p.y - b.1.y);
    dx.hypot(dy)
}

struct Info {
    role: Role,
    depth: usize,
    closed: bool,
    bounds: (Point, Point),
}

fn classify(paths: &[Polyline]) -> Vec<Info> {
    let closed: Vec<bool> = paths.iter().map(|p| p.is_closed(CLOSE_TOL)).collect();
    let area: Vec<f64> = paths.iter().map(|p| p.signed_area().abs()).collect();
    paths
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let bounds = p.bounds().unwrap_or_default();
            // Test with the middle of the first segment: vertices may touch.
            let probe = if p.pts.len() >= 2 {
                mul(add(p.pts[0], p.pts[1]), 0.5)
            } else {
                p.pts.first().copied().unwrap_or_default()
            };
            let depth = paths
                .iter()
                .enumerate()
                .filter(|&(j, q)| {
                    j != i
                        && closed[j]
                        && q.kind == PathKind::Cut
                        && area[j] > area[i]
                        && contains(&q.pts, probe)
                })
                .count();
            let role = match (p.kind, closed[i]) {
                (PathKind::Mark | PathKind::Pen, _) => Role::Mark,
                (PathKind::Peck, _) => Role::Peck,
                (PathKind::Cut, false) => Role::Open,
                (PathKind::Cut, true) if depth % 2 == 0 => Role::Part,
                _ => Role::Hole,
            };
            Info { role, depth, closed: closed[i], bounds }
        })
        .collect()
}

/// Plan every path. `edits` holds the user's overrides by path index.
pub fn plan(paths: &[Polyline], edits: &HashMap<usize, PathEdit>, opts: &CamOpts) -> Vec<Planned> {
    let info = classify(paths);
    // Groups: scribe marks, then marker pen, then deepest nesting first.
    let group_key = |i: usize| -> (u8, std::cmp::Reverse<usize>) {
        let g = match (info[i].role, paths[i].kind) {
            (Role::Mark, PathKind::Pen) => 1,
            (Role::Mark, _) => 0,
            _ => 2,
        };
        (g, std::cmp::Reverse(info[i].depth))
    };
    let mut rest: Vec<usize> = (0..paths.len()).filter(|&i| paths[i].pts.len() >= 2).collect();
    rest.sort_by_key(|&i| group_key(i));

    let mut out = Vec::with_capacity(rest.len());
    let mut pos = Point::default();
    while !rest.is_empty() {
        let g = group_key(rest[0]);
        let n = rest.iter().take_while(|&&i| group_key(i) == g).count();
        let k = (0..n)
            .min_by(|&a, &b| {
                let da = edits.get(&rest[a]).and_then(|e| e.start).map_or_else(
                    || bbox_dist(info[rest[a]].bounds, pos),
                    |s| s.dist(pos),
                );
                let db = edits.get(&rest[b]).and_then(|e| e.start).map_or_else(
                    || bbox_dist(info[rest[b]].bounds, pos),
                    |s| s.dist(pos),
                );
                da.total_cmp(&db)
            })
            .unwrap();
        let i = rest.remove(k);
        let p = plan_one(i, &paths[i], &info[i], edits.get(&i).copied().unwrap_or_default(), opts, pos);
        pos = p.lead_out.last().copied().unwrap_or_else(|| *p.contour.pts.last().unwrap());
        out.push(p);
    }
    out
}

fn plan_one(src: usize, path: &Polyline, info: &Info, edit: PathEdit, opts: &CamOpts, pos: Point) -> Planned {
    let mut pts = path.pts.clone();
    let none = |pts: Vec<Point>| Planned {
        src,
        role: info.role,
        depth: info.depth,
        contour: path.with_pts(pts),
        lead_in: vec![],
        lead_out: vec![],
        scrap_normal: Point::default(),
        kerf_failed: false,
        tight: false,
    };

    if !info.closed {
        // Open path: start from the end nearer the pick (or the torch).
        let near = edit.start.unwrap_or(pos);
        if pts.last().unwrap().dist(near) < pts[0].dist(near) {
            pts.reverse();
        }
        return none(pts);
    }

    // Closed: drop the repeated end point, fix the direction.
    pts.pop();
    pts.dedup_by(|a, b| a.dist(*b) < 1e-9);
    if pts.len() < 3 {
        pts.push(pts[0]);
        return none(pts);
    }
    let area = Polyline::new(pts.clone()).signed_area();
    if opts.auto_direction && info.role != Role::Mark {
        let want_ccw = info.role == Role::Hole;
        if (area > 0.0) != want_ccw {
            pts.reverse();
        }
    }
    let ccw = Polyline::new(pts.clone()).signed_area() > 0.0;
    let scrap_inside = (info.role == Role::Hole) != edit.flip_side;

    // Kerf compensation: move the line half a kerf into the scrap.
    let mut kerf_failed = false;
    if opts.kerf_offset > 1e-6 && info.role != Role::Mark {
        // Positive cavalier offsets go to the left of travel; the interior
        // is on the left of a counter-clockwise ring.
        let scrap_left = ccw == scrap_inside;
        let d = if scrap_left { opts.kerf_offset } else { -opts.kerf_offset };
        match offset_closed(&pts, d) {
            Some(o) => pts = o,
            None => kerf_failed = true, // feature narrower than the kerf
        }
    }

    // Start point on the closed ring.
    let mut ring = pts.clone();
    ring.push(pts[0]);
    let (seg, start) = match edit.start {
        Some(s) => {
            let (seg, _, q, _) = nearest_on(&ring, s).unwrap();
            (seg, q)
        }
        None => {
            let (seg, t, _, _) = nearest_on(&ring, pos).unwrap();
            // Keep automatic starts off corners, where the side is ambiguous.
            let t = t.clamp(0.1, 0.9);
            (seg, add(ring[seg], mul(sub(ring[seg + 1], ring[seg]), t)))
        }
    };
    let n = pts.len();
    let mut contour = vec![start];
    for k in 1..=n {
        contour.push(pts[(seg + k) % n]);
    }
    contour.push(start);
    contour.dedup_by(|a, b| a.dist(*b) < 1e-6);
    if contour.len() < 3 {
        return none(contour);
    }

    if info.role == Role::Mark {
        return none(contour);
    }

    // Direction of travel at the start, and the scrap side.
    let tan = unit(sub(contour[1], contour[0]));
    let left = Point::new(-tan.y, tan.x);
    let interior = if ccw { left } else { mul(left, -1.0) };
    let mut scrap = if info.role == Role::Hole { interior } else { mul(interior, -1.0) };
    if edit.flip_side {
        scrap = mul(scrap, -1.0);
    }

    // Leads inside a hole must fit in it.
    let room = if scrap_inside {
        let (lo, hi) = info.bounds;
        0.4 * (hi.x - lo.x).min(hi.y - lo.y)
    } else {
        f64::INFINITY
    };
    // Shrink a lead (then fall back to a straight one) until it stays in the
    // scrap, so it never crosses a nearby edge of the part.
    let fits = |v: &[Point]| {
        v.iter().filter(|p| p.dist(start) > 1e-6).all(|&p| contains(&ring, p) == scrap_inside)
    };
    let fitted = |spec: LeadSpec, is_in: bool| -> Vec<Point> {
        for kind in [spec.kind, LeadKind::Line] {
            let mut s = LeadSpec { kind, length: spec.length.min(room) };
            for _ in 0..6 {
                let v = lead(s, f64::INFINITY, start, tan, scrap, is_in);
                if v.is_empty() || fits(&v) {
                    return v;
                }
                s.length *= 0.6;
            }
            if spec.kind == LeadKind::None {
                break;
            }
        }
        vec![]
    };
    let lead_in = fitted(opts.lead_in, true);
    let lead_out = fitted(opts.lead_out, false);

    Planned {
        src,
        role: info.role,
        depth: info.depth,
        contour: path.with_pts(contour),
        lead_in,
        lead_out,
        scrap_normal: scrap,
        kerf_failed,
        tight: false,
    }
}

/// Parallel offset of a closed ring (no repeated end point) by `d` mm,
/// positive = left of travel. Outer corners get round joins (as the kerf
/// itself does); loops from features narrower than the offset are removed.
/// Returns the largest resulting ring, or `None` if nothing is left.
pub fn offset_closed(ring: &[Point], d: f64) -> Option<Vec<Point>> {
    use cavalier_contours::polyline::{PlineCreation, PlineSource, PlineSourceMut, Polyline as CPline};
    let mut pl: CPline<f64> = CPline::with_capacity(ring.len(), true);
    for p in ring {
        pl.add(p.x, p.y, 0.0);
    }
    // The offset library can trip its own checks on very small or odd
    // shapes (a part scaled to 1 % while the scale is being typed): treat
    // that as "can't offset" instead of taking the program down.
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pl.parallel_offset(d))).ok()?;
    let best = res.into_iter().max_by(|a, b| a.area().abs().total_cmp(&b.area().abs()))?;
    let n = best.vertex_count();
    if n < 3 || best.area().abs() < 1e-6 {
        return None;
    }
    let mut out = vec![];
    for k in 0..n {
        let v = best.at(k);
        let w = best.at((k + 1) % n);
        let a = Point::new(v.x, v.y);
        let b = Point::new(w.x, w.y);
        out.push(a);
        if v.bulge.abs() > 1e-9 {
            let sweep = 4.0 * v.bulge.atan();
            let chord = a.dist(b);
            if chord < 1e-9 {
                continue;
            }
            let r = chord / (2.0 * (sweep / 2.0).sin()).abs();
            let mid = mul(add(a, b), 0.5);
            let h = (r * r - chord * chord / 4.0).max(0.0).sqrt();
            let (dx, dy) = ((b.x - a.x) / chord, (b.y - a.y) / chord);
            let s = if (v.bulge > 0.0) == (sweep.abs() < std::f64::consts::PI) { 1.0 } else { -1.0 };
            let c = Point::new(mid.x - dy * h * s, mid.y + dx * h * s);
            let a0 = (a.y - c.y).atan2(a.x - c.x);
            let mut arc = crate::geom::flatten_arc(c, r, a0, sweep, 0.02);
            arc.pop(); // == b, pushed as the next vertex
            out.extend(arc);
        }
    }
    Some(out)
}

const ARC_SEGMENTS: usize = 8;

/// Lead geometry at start point `s`, travel direction `t`, scrap normal `n`.
/// Lead-in runs pierce -> s; lead-out runs s -> end.
fn lead(spec: LeadSpec, room: f64, s: Point, t: Point, n: Point, is_in: bool) -> Vec<Point> {
    let len = spec.length.min(room);
    if len < 0.2 || spec.kind == LeadKind::None {
        return vec![];
    }
    match spec.kind {
        LeadKind::None => vec![],
        LeadKind::Line => {
            let far = add(s, mul(n, len));
            if is_in {
                vec![far, s]
            } else {
                vec![s, far]
            }
        }
        LeadKind::Arc => {
            // Quarter circle of radius `len` tangent to the cut at `s`,
            // centred on the scrap side.
            let c = add(s, mul(n, len));
            let side = if is_in { -1.0 } else { 1.0 };
            let at = |phi: f64| add(c, add(mul(n, -len * phi.cos()), mul(t, side * len * phi.sin())));
            let half_pi = std::f64::consts::FRAC_PI_2;
            let mut v: Vec<Point> =
                (0..=ARC_SEGMENTS).map(|k| at(half_pi * k as f64 / ARC_SEGMENTS as f64)).collect();
            if is_in {
                v.reverse(); // pierce first
            }
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64, ccw: bool) -> Polyline {
        let mut v = vec![
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
            Point::new(x0, y0),
        ];
        if !ccw {
            v.reverse();
        }
        Polyline::new(v)
    }

    fn opts() -> CamOpts {
        CamOpts {
            lead_in: LeadSpec { kind: LeadKind::Arc, length: 3.0 },
            lead_out: LeadSpec { kind: LeadKind::Line, length: 1.0 },
            auto_direction: true,
            kerf_offset: 0.0,
        }
    }

    #[test]
    fn kerf_moves_outlines_out_and_holes_in() {
        let mut o = opts();
        o.kerf_offset = 0.75;
        let p = plan(&plate(), &HashMap::new(), &o);
        let hole = p.iter().find(|p| p.role == Role::Hole).unwrap();
        let part = p.iter().find(|p| p.role == Role::Part).unwrap();
        let (lo, hi) = hole.contour.bounds().unwrap();
        assert!((lo.x - 40.75).abs() < 1e-6 && (hi.x - 59.25).abs() < 1e-6, "hole {lo:?} {hi:?}");
        let (lo, hi) = part.contour.bounds().unwrap();
        assert!((lo.x + 0.75).abs() < 1e-3 && (hi.y - 50.75).abs() < 1e-3, "part {lo:?} {hi:?}");
        // Rounded outer corners: the corner itself is not on the path.
        assert!(part.contour.pts.iter().all(|q| q.dist(Point::new(-0.75, -0.75)) > 0.1));
        assert!(!hole.kerf_failed && !part.kerf_failed);
        // Leads still in the scrap.
        assert!(contains(&plate()[1].pts, hole.pierce()));
        assert!(!contains(&plate()[0].pts, part.pierce()));
    }

    #[test]
    fn kerf_wider_than_slot_is_reported() {
        let paths = vec![rect(0., 0., 100., 100., true), rect(10., 10., 60., 11., true)];
        let mut o = opts();
        o.kerf_offset = 0.75;
        let p = plan(&paths, &HashMap::new(), &o);
        assert!(p.iter().find(|p| p.role == Role::Hole).unwrap().kerf_failed);
    }

    fn plate() -> Vec<Polyline> {
        vec![rect(0., 0., 100., 50., true), rect(40., 20., 60., 30., false)]
    }

    #[test]
    fn classifies_and_orders_hole_first() {
        let p = plan(&plate(), &HashMap::new(), &opts());
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].src, p[0].role), (1, Role::Hole));
        assert_eq!((p[1].src, p[1].role), (0, Role::Part));
    }

    #[test]
    fn directions_part_cw_hole_ccw() {
        let p = plan(&plate(), &HashMap::new(), &opts());
        assert!(p[0].contour.signed_area() > 0.0, "hole counter-clockwise");
        assert!(p[1].contour.signed_area() < 0.0, "part clockwise");
    }

    #[test]
    fn leads_sit_in_the_scrap() {
        let paths = plate();
        let p = plan(&paths, &HashMap::new(), &opts());
        let hole = &p[0];
        let part = &p[1];
        assert!(contains(&paths[1].pts, hole.pierce()), "hole lead inside the hole");
        assert!(!contains(&paths[0].pts, part.pierce()), "outline lead outside the part");
        // Lead-in ends exactly on the contour start, lead-out starts there.
        assert!(hole.lead_in.last().unwrap().dist(hole.start()) < 1e-9);
        assert!(part.lead_out[0].dist(part.start()) < 1e-9);
        // Arc lead-in: pierce is length away from the line, tangent entry.
        let d = nearest_on(&part.contour.pts, part.pierce()).unwrap().3;
        assert!((d - 3.0).abs() < 1e-6, "pierce {d} mm from the cut");
        let full = part.full();
        assert_eq!(full.pts.len(), 9 + part.contour.pts.len() - 1 + 1);
    }

    #[test]
    fn small_hole_clamps_lead() {
        let paths = vec![rect(0., 0., 100., 100., true), rect(10., 10., 14., 14., true)];
        let p = plan(&paths, &HashMap::new(), &opts());
        let hole = p.iter().find(|p| p.role == Role::Hole).unwrap();
        let d = nearest_on(&hole.contour.pts, hole.pierce()).unwrap().3;
        assert!(d <= 0.4 * 4.0 + 1e-9);
        assert!(contains(&paths[1].pts, hole.pierce()));
    }

    #[test]
    fn small_holes_scribed_or_pecked() {
        // 100x100 plate with a 4 mm and a 20 mm hole.
        let paths = vec![rect(0., 0., 100., 100., true), rect(10., 10., 14., 14., true), rect(50., 50., 70., 70., true)];
        let p = plan(&paths, &HashMap::new(), &opts());
        let n = p.len();

        let s = small_holes(p.clone(), &paths, 5.0, SmallHoleMode::Scribe, false);
        assert_eq!(s.len(), n + 2, "small hole → +, | and circle");
        assert!(s[..3].iter().all(|q| q.role == Role::Mark && q.contour.kind == PathKind::Mark), "marks first");
        assert_eq!(s[0].contour.pts, vec![Point::new(10., 12.), Point::new(14., 12.)]);
        assert!(s.iter().any(|q| q.role == Role::Hole && q.src == 2), "big hole still cut");

        let k = small_holes(p.clone(), &paths, 5.0, SmallHoleMode::Peck, false);
        assert_eq!(k.len(), n);
        let peck = k.iter().find(|q| q.role == Role::Peck).unwrap();
        assert_eq!(peck.full().pts, vec![Point::new(12., 12.)]);
        assert_eq!(peck.contour.kind, PathKind::Peck);

        assert_eq!(small_holes(p.clone(), &paths, 5.0, SmallHoleMode::Cut, false), p);
        assert_eq!(small_holes(p.clone(), &paths, 3.0, SmallHoleMode::Peck, false), p, "4 mm hole is above 3 mm");
        assert_eq!(small_holes(p.clone(), &paths, 5.0, SmallHoleMode::Scribe, true), p, "a square is not round");
    }

    fn circle(cx: f64, cy: f64, r: f64, n: usize) -> Polyline {
        let mut pts: Vec<Point> = (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                Point::new(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        pts.push(pts[0]);
        Polyline::new(pts)
    }

    #[test]
    fn run_on_goes_round_the_circle_unless_there_is_a_lead_out() {
        // A 50 mm hole with an arc lead-in and no lead-out.
        let paths = vec![circle(0., 0., 100.0, 360), circle(0., 0., 25.0, 180)];
        let mut o = opts();
        o.lead_out = LeadSpec { kind: LeadKind::None, length: 3.0 };
        let p = plan(&paths, &HashMap::new(), &o);
        let hole = p.iter().find(|p| p.role == Role::Hole).unwrap();
        let full = hole.full_with_run_on(5.0);
        assert!(full.ran_on);
        let plain = hole.full();
        let n = hole.lead_in.len().saturating_sub(1) + hole.contour.pts.len();
        // Same as before up to the end of the contour, then on round the circle.
        assert_eq!(&full.pts[..n], &plain.pts[..n]);
        let after = &full.pts[n..];
        let on_circle = |q: &Point| (q.dist(Point::new(0., 0.)) - 25.0).abs() < 0.05;
        assert!(after.iter().all(on_circle), "follows the line again, never off it");
        let mut walked = hole.contour.pts[0].dist(after[0]);
        for w in after.windows(2) {
            walked += w[0].dist(w[1]);
        }
        assert!((walked - 5.0).abs() < 0.05, "run-on along the circle: {walked}");
        // The job adds nothing more.
        let cuts = Job { paths: vec![full.clone()] }
            .to_ops(&crate::config::MachineConfig::default(), &crate::config::CutParams { run_on: 5.0, ..Default::default() })
            .iter()
            .filter(|op| matches!(op, crate::toolpath::Op::Cut { .. }))
            .count();
        assert_eq!(cuts, full.pts.len() - 1, "no second run-on");
        assert_eq!(hole.full_with_run_on(0.0), plain);

        // With a lead-out: it starts right at the end of the contour (the job
        // runs on straight past it, into the scrap).
        o.lead_out = LeadSpec { kind: LeadKind::Arc, length: 3.0 };
        let p = plan(&paths, &HashMap::new(), &o);
        let hole = p.iter().find(|p| p.role == Role::Hole).unwrap();
        assert_eq!(hole.full_with_run_on(5.0), hole.full());
        assert!(!hole.full_with_run_on(5.0).ran_on);
    }
    #[test]
    fn only_true_circles_count_as_round() {
        assert!(is_circle(&circle(0., 0., 2.0, 36).pts));
        assert!(is_circle(&circle(5., 5., 40.0, 180).pts));
        assert!(!is_circle(&circle(0., 0., 10.0, 8).pts), "octagon");
        assert!(!is_circle(&rect(0., 0., 4., 4., true).pts), "square");
        let mut oval = circle(0., 0., 3.0, 48);
        oval.transform(|q| Point::new(q.x * 1.3, q.y));
        assert!(!is_circle(&oval.pts), "oval");

        // Round-only scribing: the 4 mm circle is scribed, the 4 mm square cut.
        let paths = vec![rect(0., 0., 100., 100., true), circle(20., 20., 2.0, 36), rect(50., 50., 54., 54., true)];
        let p = plan(&paths, &HashMap::new(), &opts());
        let s = small_holes(p, &paths, 5.0, SmallHoleMode::Scribe, true);
        assert_eq!(s.iter().filter(|q| q.role == Role::Mark).count(), 3);
        assert!(s.iter().any(|q| q.role == Role::Hole && q.src == 2));
    }

    #[test]
    fn holes_under_twice_the_kerf_are_flagged() {
        let paths = vec![rect(0., 0., 100., 100., true), circle(20., 20., 1.2, 36), circle(50., 50., 5.0, 36)];
        let mut p = plan(&paths, &HashMap::new(), &opts());
        flag_tight_holes(&mut p, &paths, 1.5);
        assert!(p.iter().find(|q| q.src == 1).unwrap().tight, "2.4 mm hole, 1.5 mm kerf");
        assert!(!p.iter().find(|q| q.src == 2).unwrap().tight);
        assert!(!p.iter().find(|q| q.src == 0).unwrap().tight, "outlines are never flagged");
    }

    #[test]
    fn manual_start_and_flip() {
        let mut edits = HashMap::new();
        edits.insert(0, PathEdit { start: Some(Point::new(100.5, 25.0)), flip_side: false, skip: false });
        let p = plan(&plate(), &edits, &opts());
        let part = p.iter().find(|p| p.src == 0).unwrap();
        assert!(part.start().dist(Point::new(100.0, 25.0)) < 1e-9);
        assert!(part.pierce().x > 100.0, "lead outside on the right edge");

        edits.get_mut(&0).unwrap().flip_side = true;
        let p = plan(&plate(), &edits, &opts());
        let part = p.iter().find(|p| p.src == 0).unwrap();
        assert!(part.pierce().x < 100.0, "flipped lead inside");
    }

    #[test]
    fn open_paths_and_marks_have_no_leads() {
        let mut mark = rect(200., 0., 210., 10., true);
        mark.kind = PathKind::Mark;
        let open = Polyline::new(vec![Point::new(300., 0.), Point::new(310., 0.)]);
        let p = plan(&[open, mark], &HashMap::new(), &opts());
        assert_eq!(p[0].role, Role::Mark, "marks go first");
        assert!(p.iter().all(|p| p.lead_in.is_empty() && p.lead_out.is_empty()));
    }

    #[test]
    fn auto_start_avoids_corners() {
        let p = plan(&plate(), &HashMap::new(), &opts());
        for pl in &p {
            let s = pl.start();
            let corner = pl.contour.pts[1..pl.contour.pts.len() - 1].iter().any(|c| c.dist(s) < 1e-6);
            assert!(!corner);
        }
    }
}
