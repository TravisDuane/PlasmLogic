//! Height map of the sheet: the plate top touched off on a grid (one grid
//! for the job or bed, or one per part), used in place of torch height
//! control: the torch follows the map while cutting, like a 3D printer's bed
//! mesh.

use crate::geom::Point;
use serde::{Deserialize, Serialize};

/// What the grid covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MapArea {
    /// One grid over every part's cuts.
    #[default]
    // Old settings with the whole bed (removed) use the job.
    #[serde(alias = "Bed")]
    Job,
    /// A grid on each part (small parts get fewer points, down to one).
    Parts,
}

/// How the map touches the plate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MapSense {
    /// As set for cutting (Settings → height sensing).
    #[default]
    Machine,
    Ohmic,
    Floating,
    /// An external probe on its own input (Settings → height sensing).
    External,
}

/// Height map settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeightMapCfg {
    /// Beta: off hides the height map everywhere and jobs don't follow it.
    pub enabled: bool,
    /// Points across (X) and along (Y); with Parts, the most on one part.
    pub nx: usize,
    pub ny: usize,
    /// Keep the points this far in from the edge of the area [mm].
    pub edge: f64,
    pub area: MapArea,
    /// The torch follows the map while cutting.
    pub follow: bool,
    /// Scribe and marker follow it too.
    pub scribe_follow: bool,
    /// The marker pen follows it too.
    pub marker_follow: bool,
    /// Draw the points on the sheet.
    pub show: bool,
    pub sense: MapSense,
    /// A failed touch is tried again this many times before pausing.
    pub retries: usize,
    /// Touches at each point (averaged).
    pub touches: usize,
    /// Z up above the plate between points [mm].
    pub retract: f64,
    /// A path may be cut this far from the touched points [mm].
    pub reach: f64,
}

impl Default for HeightMapCfg {
    fn default() -> Self {
        HeightMapCfg {
            enabled: false,
            nx: 4,
            ny: 3,
            edge: 10.0,
            area: MapArea::Job,
            follow: true,
            scribe_follow: true,
            marker_follow: true,
            show: true,
            sense: MapSense::Machine,
            retries: 1,
            touches: 1,
            retract: 5.0,
            reach: 25.0,
        }
    }
}

/// Longest straight piece of a cut when following the map [mm].
pub const MAP_PIECE_MM: f64 = 5.0;
/// Closest the points of one part's grid get [mm].
pub const PART_MIN_SPACING: f64 = 40.0;

/// `n` evenly spaced values from `a` to `b` (one = the middle).
fn spread(a: f64, b: f64, n: usize) -> Vec<f64> {
    if n <= 1 {
        return vec![(a + b) / 2.0];
    }
    (0..n).map(|i| a + (b - a) * i as f64 / (n - 1) as f64).collect()
}

/// The area `lo`..`hi` kept `edge` mm in from its sides (less on a small area).
pub fn grid_area(lo: Point, hi: Point, edge: f64) -> (Point, Point) {
    let ex = edge.max(0.0).min((hi.x - lo.x).max(0.0) / 2.0);
    let ey = edge.max(0.0).min((hi.y - lo.y).max(0.0) / 2.0);
    (Point::new(lo.x + ex, lo.y + ey), Point::new(hi.x - ex, hi.y - ey))
}

/// One grid: plate top (machine Z) at `nx` × `ny` points from `lo` to `hi`
/// (machine XY, the torch over the point), row by row from `lo.y`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Patch {
    pub lo: Point,
    pub hi: Point,
    pub nx: usize,
    pub ny: usize,
    #[serde(default)]
    pub z: Vec<f64>,
}

impl Patch {
    /// A grid on `lo`..`hi` (already inside the edge gap), at most `nx` × `ny`.
    pub fn new(lo: Point, hi: Point, nx: usize, ny: usize) -> Self {
        Patch { lo, hi, nx: nx.clamp(1, 30), ny: ny.clamp(1, 30), z: vec![] }
    }

    /// A part's grid: as many points as fit `PART_MIN_SPACING` apart, at
    /// most `nx` × `ny` (one in the middle of a small part).
    pub fn for_part(lo: Point, hi: Point, nx: usize, ny: usize) -> Self {
        let fit = |len: f64, n: usize| ((len / PART_MIN_SPACING).floor() as usize + 1).clamp(1, n.max(1));
        Self::new(lo, hi, fit(hi.x - lo.x, nx), fit(hi.y - lo.y, ny))
    }

    /// Points in probing order: row by row, every other row backwards (no
    /// long moves back), each with its index in `z`.
    pub fn order(&self) -> Vec<(usize, Point)> {
        let (xs, ys) = (spread(self.lo.x, self.hi.x, self.nx), spread(self.lo.y, self.hi.y, self.ny));
        let mut out = vec![];
        for (j, &y) in ys.iter().enumerate() {
            let row: Vec<(usize, Point)> = xs.iter().enumerate().map(|(i, &x)| (j * xs.len() + i, Point::new(x, y))).collect();
            if j % 2 == 0 {
                out.extend(row);
            } else {
                out.extend(row.into_iter().rev());
            }
        }
        out
    }

    pub fn count(&self) -> usize {
        self.nx * self.ny
    }

    /// Plate top at XY (bilinear; past the edge the edge value carries on).
    pub fn at(&self, x: f64, y: f64) -> f64 {
        let (nx, ny) = (self.nx.max(1), self.ny.max(1));
        if self.z.len() < nx * ny {
            return self.z.first().copied().unwrap_or(0.0);
        }
        let cell = |v: f64, a: f64, b: f64, n: usize| -> (usize, f64) {
            if n <= 1 || (b - a).abs() < 1e-9 {
                return (0, 0.0);
            }
            let t = ((v - a) / (b - a) * (n - 1) as f64).clamp(0.0, (n - 1) as f64);
            let i = (t.floor() as usize).min(n - 2);
            (i, t - i as f64)
        };
        let (i, fx) = cell(x, self.lo.x, self.hi.x, nx);
        let (j, fy) = cell(y, self.lo.y, self.hi.y, ny);
        let g = |i: usize, j: usize| self.z[j.min(ny - 1) * nx + i.min(nx - 1)];
        let a = g(i, j) * (1.0 - fx) + g(i + 1, j) * fx;
        let b = g(i, j + 1) * (1.0 - fx) + g(i + 1, j + 1) * fx;
        a * (1.0 - fy) + b * fy
    }

    /// Distance from XY to the grid's box (0 inside).
    fn dist(&self, x: f64, y: f64) -> f64 {
        let dx = (self.lo.x - x).max(0.0).max(x - self.hi.x);
        let dy = (self.lo.y - y).max(0.0).max(y - self.hi.y);
        dx.hypot(dy)
    }

    fn area(&self) -> f64 {
        (self.hi.x - self.lo.x) * (self.hi.y - self.lo.y)
    }
}

/// The plate's height map: one or more grids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HeightMap {
    pub patches: Vec<Patch>,
    /// When it was made (shown in the window).
    #[serde(default)]
    pub made: String,
}

impl HeightMap {
    /// The grids to probe (no heights yet), parts visited nearest first from
    /// `start`.
    pub fn plan(mut patches: Vec<Patch>, start: Point) -> HeightMap {
        let mut out = vec![];
        let mut at = start;
        while !patches.is_empty() {
            let k = (0..patches.len())
                .min_by(|&a, &b| patches[a].dist(at.x, at.y).total_cmp(&patches[b].dist(at.x, at.y)))
                .unwrap_or(0);
            let p = patches.remove(k);
            at = p.order().last().map_or(at, |q| q.1);
            out.push(p);
        }
        HeightMap { patches: out, made: String::new() }
    }

    /// Every point in probing order: (grid, index in its `z`, XY).
    pub fn order(&self) -> Vec<(usize, usize, Point)> {
        self.patches.iter().enumerate().flat_map(|(g, p)| p.order().into_iter().map(move |(k, q)| (g, k, q))).collect()
    }

    pub fn count(&self) -> usize {
        self.patches.iter().map(Patch::count).sum()
    }

    /// Fill the heights from probe results `found` (machine X, Y, plate Z)
    /// in probing order. None when a point is missing.
    pub fn fill(mut self, found: &[[f64; 3]]) -> Option<HeightMap> {
        let order = self.order();
        if found.len() < order.len() || order.is_empty() {
            return None;
        }
        for p in &mut self.patches {
            p.z = vec![0.0; p.count()];
        }
        // Each point: the average of the touches within 5 mm of it (a switch
        // stops a little off the point on a moving machine; several touches
        // a point are averaged).
        for (g, k, p) in order {
            let near: Vec<f64> = found.iter().filter(|f| (f[0] - p.x).hypot(f[1] - p.y) <= 5.0).map(|f| f[2]).collect();
            if near.is_empty() {
                return None;
            }
            self.patches[g].z[k] = near.iter().sum::<f64>() / near.len() as f64;
        }
        Some(self)
    }

    /// Every point with its height, if probed.
    pub fn points(&self) -> Vec<(Point, Option<f64>)> {
        self.patches.iter().flat_map(|p| p.order().into_iter().map(move |(k, q)| (q, p.z.get(k).copied()))).collect()
    }

    /// Plate top at machine XY: from the smallest grid it lies in, else the
    /// nearest grid's edge.
    pub fn at(&self, x: f64, y: f64) -> f64 {
        let inside = self.patches.iter().filter(|p| p.dist(x, y) < 1e-9).min_by(|a, b| a.area().total_cmp(&b.area()));
        let p = inside.or_else(|| self.patches.iter().min_by(|a, b| a.dist(x, y).total_cmp(&b.dist(x, y))));
        p.map_or(0.0, |p| p.at(x, y))
    }

    fn heights(&self) -> impl Iterator<Item = f64> + '_ {
        self.patches.iter().flat_map(|p| p.z.iter().copied())
    }

    pub fn min(&self) -> f64 {
        self.heights().fold(f64::INFINITY, f64::min)
    }

    pub fn max(&self) -> f64 {
        self.heights().fold(f64::NEG_INFINITY, f64::max)
    }

    pub fn mean(&self) -> f64 {
        let (s, n) = self.heights().fold((0.0, 0), |(s, n), z| (s + z, n + 1));
        if n == 0 { 0.0 } else { s / n as f64 }
    }

    /// XY lies on a grid (or within `slack` mm of one).
    /// `p` is within `reach` of the touched points (of the box they span:
    /// one point in a part's middle covers only round it).
    pub fn covers(&self, p: Point, reach: f64) -> bool {
        self.patches.iter().any(|g| {
            let (xs, ys) = (spread(g.lo.x, g.hi.x, g.nx), spread(g.lo.y, g.hi.y, g.ny));
            let (x0, x1) = (xs.iter().copied().fold(f64::INFINITY, f64::min), xs.iter().copied().fold(f64::NEG_INFINITY, f64::max));
            let (y0, y1) = (ys.iter().copied().fold(f64::INFINITY, f64::min), ys.iter().copied().fold(f64::NEG_INFINITY, f64::max));
            let dx = (x0 - p.x).max(p.x - x1).max(0.0);
            let dy = (y0 - p.y).max(p.y - y1).max(0.0);
            dx.hypot(dy) <= reach
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plate(x: f64, y: f64) -> f64 {
        -20.0 + 0.01 * x - 0.005 * y
    }

    fn probe(m: &HeightMap, f: impl Fn(f64, f64) -> f64) -> Vec<[f64; 3]> {
        m.order().iter().map(|(_, _, p)| [p.x + 0.3, p.y - 0.2, f(p.x, p.y)]).collect()
    }

    #[test]
    fn probes_in_a_snake_and_reads_back_a_tilted_plate() {
        let plan = HeightMap::plan(vec![Patch::new(Point::new(0.0, 0.0), Point::new(300.0, 200.0), 4, 3)], Point::new(0.0, 0.0));
        let order = plan.order();
        assert_eq!(order.len(), 12);
        // Second row runs backwards.
        assert!(order[4].2.x > order[7].2.x);
        let found = probe(&plan, plate);
        let m = plan.clone().fill(&found).unwrap();
        // A flat tilt is exact anywhere inside.
        for (x, y) in [(0.0, 0.0), (150.0, 100.0), (37.0, 181.0), (300.0, 200.0)] {
            assert!((m.at(x, y) - plate(x, y)).abs() < 1e-9, "{x},{y}");
        }
        // Outside: the edge value carries on.
        assert!((m.at(-50.0, 100.0) - plate(0.0, 100.0)).abs() < 1e-9);
        assert!((m.max() - m.min() - (3.0 + 1.0)).abs() < 1e-9);
        assert!(m.covers(Point::new(301.0, 0.0), 2.0) && !m.covers(Point::new(310.0, 0.0), 2.0));
        // A point missing: no map.
        assert!(plan.fill(&found[..11]).is_none());
    }

    #[test]
    fn one_row_and_edge_gap() {
        let (lo, hi) = grid_area(Point::new(0.0, 0.0), Point::new(100.0, 8.0), 10.0);
        assert_eq!((lo.x, hi.x), (10.0, 90.0));
        assert_eq!((lo.y, hi.y), (4.0, 4.0));
        let plan = HeightMap::plan(vec![Patch::new(lo, hi, 3, 1)], lo);
        let m = plan.clone().fill(&probe(&plan, |x, _| x / 10.0)).unwrap();
        assert!((m.at(30.0, 50.0) - 3.0).abs() < 1e-9);
    }

    /// Parts: a grid each, small parts one point, nearest part next; each
    /// part reads its own grid, a gap between parts the nearest one.
    #[test]
    fn a_grid_per_part() {
        let big = Patch::for_part(Point::new(500.0, 0.0), Point::new(700.0, 100.0), 4, 3);
        let small = Patch::for_part(Point::new(0.0, 0.0), Point::new(30.0, 30.0), 4, 3);
        assert_eq!((big.nx, big.ny), (4, 3));
        assert_eq!((small.nx, small.ny), (1, 1));
        let plan = HeightMap::plan(vec![big, small], Point::new(0.0, 0.0));
        assert_eq!(plan.patches[0].count(), 1, "nearest part first");
        assert_eq!(plan.count(), 13);
        let m = plan.clone().fill(&probe(&plan, |x, _| if x < 100.0 { 5.0 } else { x / 100.0 })).unwrap();
        assert!((m.at(15.0, 15.0) - 5.0).abs() < 1e-9);
        assert!((m.at(600.0, 50.0) - 6.0).abs() < 1e-9);
        assert!((m.at(60.0, 15.0) - 5.0).abs() < 1e-9, "nearer the small part");
        assert!(m.covers(Point::new(15.0, 15.0), 0.0) && !m.covers(Point::new(300.0, 50.0), 2.0));
    }
}
