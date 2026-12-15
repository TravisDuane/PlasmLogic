use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn dist(self, o: Point) -> f64 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

/// What a path is for. Mirrors MyPlasm's layers (cut vs. grav/scriber/marker).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PathKind {
    #[default]
    Cut,
    Mark,
    /// A single plasma pierce at `pts[0]` (small hole "pecked", no contour).
    Peck,
    /// Drawn with the marker pen head (`Mark` is the scriber).
    Pen,
}

impl PathKind {
    /// Scribe or marker: no plasma.
    pub fn is_mark(self) -> bool {
        matches!(self, Self::Mark | Self::Pen)
    }
}

/// A sequence of points (arcs are flattened on import).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Polyline {
    pub pts: Vec<Point>,
    pub kind: PathKind,
    /// Source layer from the file ("Layer 1 · colour 241", "Pen 2", ...); empty if none.
    #[serde(default)]
    pub layer: String,
    /// The run-on is already in the points (a closed contour cut round over
    /// its start before its lead-out): the job adds none of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ran_on: bool,
}

impl Polyline {
    pub fn new(pts: Vec<Point>) -> Self {
        Self { pts, kind: PathKind::Cut, layer: String::new(), ran_on: false }
    }

    /// Same kind, layer and run-on as `self`, new points (moved / turned).
    pub fn with_pts(&self, pts: Vec<Point>) -> Self {
        Self { pts, kind: self.kind, layer: self.layer.clone(), ran_on: self.ran_on }
    }

    pub fn is_closed(&self, tol: f64) -> bool {
        self.pts.len() > 2 && self.pts[0].dist(*self.pts.last().unwrap()) <= tol
    }

    pub fn length(&self) -> f64 {
        self.pts.windows(2).map(|w| w[0].dist(w[1])).sum()
    }

    /// Signed area (positive = counter-clockwise). Only meaningful when closed.
    pub fn signed_area(&self) -> f64 {
        let n = self.pts.len();
        if n < 3 {
            return 0.0;
        }
        (0..n)
            .map(|i| {
                let (a, b) = (self.pts[i], self.pts[(i + 1) % n]);
                a.x * b.y - b.x * a.y
            })
            .sum::<f64>()
            / 2.0
    }

    pub fn bounds(&self) -> Option<(Point, Point)> {
        bounds(self.pts.iter().copied())
    }

    pub fn transform(&mut self, f: impl Fn(Point) -> Point) {
        for p in &mut self.pts {
            *p = f(*p);
        }
    }
}

pub fn bounds(pts: impl IntoIterator<Item = Point>) -> Option<(Point, Point)> {
    let mut it = pts.into_iter();
    let first = it.next()?;
    Some(it.fold((first, first), |(lo, hi), p| {
        (
            Point::new(lo.x.min(p.x), lo.y.min(p.y)),
            Point::new(hi.x.max(p.x), hi.y.max(p.y)),
        )
    }))
}

/// Flatten a circular arc into points (excluding the start point).
/// Angles in radians; positive sweep = counter-clockwise.
pub fn flatten_arc(c: Point, r: f64, start: f64, sweep: f64, tol: f64) -> Vec<Point> {
    let tol = tol.max(1e-4);
    let step = if r > tol { 2.0 * (1.0 - tol / r).acos() } else { sweep.abs() };
    let n = ((sweep.abs() / step.max(1e-3)).ceil() as usize).clamp(1, 10_000);
    (1..=n)
        .map(|i| {
            let a = start + sweep * i as f64 / n as f64;
            Point::new(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect()
}

/// Join open polylines whose ends meet within `tol` (MyPlasm's "AutoWelding").
pub fn weld(mut paths: Vec<Polyline>, tol: f64) -> Vec<Polyline> {
    let mut out: Vec<Polyline> = Vec::new();
    while let Some(mut cur) = paths.pop() {
        loop {
            let end = *cur.pts.last().unwrap();
            let start = cur.pts[0];
            if cur.is_closed(tol) {
                break;
            }
            let hit = paths.iter().position(|p| {
                p.kind == cur.kind
                    && p.layer == cur.layer
                    && (p.pts[0].dist(end) <= tol
                        || p.pts.last().unwrap().dist(end) <= tol
                        || p.pts.last().unwrap().dist(start) <= tol
                        || p.pts[0].dist(start) <= tol)
            });
            let Some(i) = hit else { break };
            let mut other = paths.swap_remove(i);
            if other.pts[0].dist(end) <= tol {
                cur.pts.extend(other.pts.drain(1..));
            } else if other.pts.last().unwrap().dist(end) <= tol {
                other.pts.reverse();
                cur.pts.extend(other.pts.drain(1..));
            } else if other.pts.last().unwrap().dist(start) <= tol {
                other.pts.pop();
                other.pts.append(&mut cur.pts);
                cur.pts = other.pts;
            } else {
                other.pts.reverse();
                other.pts.pop();
                other.pts.append(&mut cur.pts);
                cur.pts = other.pts;
            }
        }
        out.push(cur);
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weld_joins_segments_into_closed_square() {
        let seg = |a: (f64, f64), b: (f64, f64)| {
            Polyline::new(vec![Point::new(a.0, a.1), Point::new(b.0, b.1)])
        };
        let parts = vec![
            seg((0., 0.), (10., 0.)),
            seg((10., 10.), (10., 0.)), // reversed on purpose
            seg((10., 10.), (0., 10.)),
            seg((0., 10.), (0., 0.)),
        ];
        let out = weld(parts, 0.01);
        assert_eq!(out.len(), 1);
        assert!(out[0].is_closed(0.01));
        assert!((out[0].signed_area().abs() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn arc_flatten_ends_on_arc() {
        let pts = flatten_arc(Point::new(0., 0.), 10.0, 0.0, std::f64::consts::PI, 0.01);
        let last = pts.last().unwrap();
        assert!((last.x + 10.0).abs() < 1e-9 && last.y.abs() < 1e-9);
    }
}
