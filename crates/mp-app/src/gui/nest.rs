//! Auto nesting inside the material outline (right-click the sheet → Nest
//! parts…).
//!
//! True shape, on a grid: every part is filled in from its own lines (not
//! its box) on a grid of small cells, grown by half the gap, and slid into
//! the chosen corner – the first free spot along the rows (or columns) from
//! that corner, trying each allowed turn. The grid is conservative: a cell
//! any line touches counts as taken, so parts never come closer than the
//! gap; finer cells pack tighter but take longer. Holes inside a part are
//! not used for other parts.

use super::*;
use egui::RichText;
use std::sync::mpsc;

/// Corner everything is packed into.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Corner {
    BottomLeft,
    BottomRight,
    TopLeft,
    TopRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::BottomLeft, Corner::BottomRight, Corner::TopLeft, Corner::TopRight];
    pub fn label(self) -> &'static str {
        match self {
            Corner::BottomLeft => "Bottom left",
            Corner::BottomRight => "Bottom right",
            Corner::TopLeft => "Top left",
            Corner::TopRight => "Top right",
        }
    }
    /// Flip of X and Y that makes this corner the bottom left.
    fn flip(self) -> (f64, f64) {
        match self {
            Corner::BottomLeft => (1.0, 1.0),
            Corner::BottomRight => (-1.0, 1.0),
            Corner::TopLeft => (1.0, -1.0),
            Corner::TopRight => (-1.0, -1.0),
        }
    }
}

/// Order the parts are placed in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    /// Biggest area first.
    Biggest,
    /// Longest side first.
    Longest,
    /// As they are listed.
    AsListed,
}

impl Order {
    pub const ALL: [Order; 3] = [Order::Biggest, Order::Longest, Order::AsListed];
    pub fn label(self) -> &'static str {
        match self {
            Order::Biggest => "Biggest first",
            Order::Longest => "Longest first",
            Order::AsListed => "As listed",
        }
    }
}

/// One thing to place: a part, or a group of parts that stays together.
#[derive(Clone)]
pub struct Unit {
    /// Its drawn lines in work coordinates, and whether each is closed.
    pub paths: Vec<(Vec<Point>, bool)>,
    /// Lines that are cut but not drawn (lead-ins, lead-outs, run-on):
    /// kept clear and inside like the rest.
    pub extra: Vec<Vec<Point>>,
    /// Turns [degrees] it may take (0 first).
    pub turns: Vec<f64>,
}

#[derive(Clone)]
pub struct NestInput {
    /// Material outline (work coordinates).
    pub area: Vec<Point>,
    /// Box every line must stay in (what the heads can reach), work coordinates.
    pub limit: Option<(Point, Point)>,
    /// Lines that stay where they are (parts not being nested).
    pub fixed: Vec<(Vec<Point>, bool)>,
    pub units: Vec<Unit>,
    pub gap: f64,
    pub margin: f64,
    pub corner: Corner,
    /// Fill along X first (rows), else along Y (columns).
    pub rows: bool,
    pub order: Order,
    /// Try rows and columns in every order, keep the best.
    pub best_of: bool,
    /// Cell size [mm].
    pub cell: f64,
}

#[derive(Clone, Debug, Default)]
pub struct NestOutput {
    /// Per unit: the turn and where the low corner of its drawn lines' box
    /// goes (work coordinates), or None when it didn't fit.
    pub placed: Vec<Option<(f64, Point)>>,
    /// Share of the material the placed parts cover (0..1, roughly).
    pub used: f64,
}

/// Cells of a bitmap grid.
#[derive(Clone)]
struct Grid {
    w: usize,
    h: usize,
    cells: Vec<bool>,
}

impl Grid {
    fn new(w: usize, h: usize) -> Self {
        Grid { w, h, cells: vec![false; w * h] }
    }
    fn set(&mut self, x: i64, y: i64) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            self.cells[y as usize * self.w + x as usize] = true;
        }
    }
    fn get(&self, x: usize, y: usize) -> bool {
        self.cells[y * self.w + x]
    }
    /// Mark cells x0..=x1 of row y (clipped to the grid).
    fn span(&mut self, y: i64, x0: i64, x1: i64) {
        if y < 0 || y >= self.h as i64 {
            return;
        }
        let (a, b) = (x0.max(0), x1.min(self.w as i64 - 1));
        for x in a..=b {
            self.cells[y as usize * self.w + x as usize] = true;
        }
    }
    fn spans(&self) -> Vec<(usize, usize, usize)> {
        let mut out = vec![];
        for y in 0..self.h {
            let mut x = 0;
            while x < self.w {
                if self.get(x, y) {
                    let x0 = x;
                    while x < self.w && self.get(x, y) {
                        x += 1;
                    }
                    out.push((y, x0, x - 1));
                } else {
                    x += 1;
                }
            }
        }
        out
    }
    /// Grow the taken cells so nothing can come closer than `d` cells to them.
    fn grow(&mut self, k: &[(i64, i64)]) {
        if k.is_empty() {
            return;
        }
        for (y, a, b) in self.spans() {
            for &(dy, rx) in k {
                self.span(y as i64 + dy, a as i64 - rx, b as i64 + rx);
            }
        }
    }
    fn count(&self) -> usize {
        self.cells.iter().filter(|&&c| c).count()
    }
}

/// Round "keep `d` cells away" pattern: per row offset, how far each way a
/// taken cell blocks others. Two cells (dx, dy) apart are at least
/// (|dx|−1, |dy|−1) cells apart, so a cell is blocked only when that can be
/// closer than `d`.
fn kernel(d: f64) -> Vec<(i64, i64)> {
    let mut k = vec![];
    if d <= 0.0 {
        return k;
    }
    let n = d.ceil() as i64 + 1;
    for dy in -n..=n {
        let ey = (dy.abs() - 1).max(0) as f64;
        if ey >= d {
            continue;
        }
        k.push((dy, (d * d - ey * ey).sqrt().ceil() as i64));
    }
    k
}

/// Fill closed lines and mark every cell a line touches, on a grid whose
/// cell (0, 0) starts at `lo`.
fn raster(g: &mut Grid, paths: &[(Vec<Point>, bool)], lo: Point, r: f64) {
    for (pts, closed) in paths {
        if pts.len() < 2 {
            if let Some(p) = pts.first() {
                g.set(((p.x - lo.x) / r).floor() as i64, ((p.y - lo.y) / r).floor() as i64);
            }
            continue;
        }
        // Inside of a closed line, row by row (even-odd on its own).
        if *closed && pts.len() >= 3 {
            for j in 0..g.h {
                let yc = lo.y + (j as f64 + 0.5) * r;
                let mut xs = vec![];
                for k in 0..pts.len() {
                    let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
                    if (a.y > yc) != (b.y > yc) {
                        xs.push(a.x + (yc - a.y) * (b.x - a.x) / (b.y - a.y));
                    }
                }
                xs.sort_by(|a, b| a.total_cmp(b));
                for pair in xs.chunks(2) {
                    if let [x0, x1] = *pair {
                        let i0 = ((x0 - lo.x) / r - 0.5).ceil().max(0.0) as i64;
                        let i1 = ((x1 - lo.x) / r - 0.5).floor() as i64;
                        g.span(j as i64, i0, i1);
                    }
                }
            }
        }
        // The line itself: every cell it passes through.
        let n = if *closed { pts.len() } else { pts.len() - 1 };
        for k in 0..n {
            line_cells(g, pts[k], pts[(k + 1) % pts.len()], lo, r);
        }
    }
}

/// Every cell the segment a–b passes through (grid walk, none skipped).
fn line_cells(g: &mut Grid, a: Point, b: Point, lo: Point, r: f64) {
    let (ax, ay) = ((a.x - lo.x) / r, (a.y - lo.y) / r);
    let (bx, by) = ((b.x - lo.x) / r, (b.y - lo.y) / r);
    let (mut x, mut y) = (ax.floor() as i64, ay.floor() as i64);
    let (ex, ey) = (bx.floor() as i64, by.floor() as i64);
    let (dx, dy) = (bx - ax, by - ay);
    let (sx, sy) = (dx.signum() as i64, dy.signum() as i64);
    let tdx = if dx != 0.0 { (1.0 / dx).abs() } else { f64::INFINITY };
    let tdy = if dy != 0.0 { (1.0 / dy).abs() } else { f64::INFINITY };
    let mut tx = if dx > 0.0 { (ax.floor() + 1.0 - ax) * tdx } else if dx < 0.0 { (ax - ax.floor()) * tdx } else { f64::INFINITY };
    let mut ty = if dy > 0.0 { (ay.floor() + 1.0 - ay) * tdy } else if dy < 0.0 { (ay - ay.floor()) * tdy } else { f64::INFINITY };
    g.set(x, y);
    let mut guard = (ex - x).abs() + (ey - y).abs() + 4;
    while (x != ex || y != ey) && guard > 0 {
        guard -= 1;
        if (tx - ty).abs() < 1e-12 {
            // Through a corner: both neighbours count.
            g.set(x + sx, y);
            g.set(x, y + sy);
            x += sx;
            y += sy;
            tx += tdx;
            ty += tdy;
        } else if tx < ty {
            x += sx;
            tx += tdx;
        } else {
            y += sy;
            ty += tdy;
        }
        g.set(x, y);
    }
}

fn bounds_of(paths: &[(Vec<Point>, bool)]) -> Option<(Point, Point)> {
    mp_core::geom::bounds(paths.iter().flat_map(|(p, _)| p.iter().copied()))
}

/// Convex hull (counter-clockwise).
pub fn hull(mut pts: Vec<Point>) -> Vec<Point> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| a.dist(*b) < 1e-9);
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: Point, a: Point, b: Point| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut h: Vec<Point> = vec![];
    for pass in 0..2 {
        let start = h.len();
        let it: Box<dyn Iterator<Item = &Point>> = if pass == 0 { Box::new(pts.iter()) } else { Box::new(pts.iter().rev()) };
        for &p in it {
            while h.len() >= start + 2 && cross(h[h.len() - 2], h[h.len() - 1], p) <= 0.0 {
                h.pop();
            }
            h.push(p);
        }
        h.pop();
    }
    h
}

/// Inside the outline (or on it, within 0.05 mm).
fn inside_area(q: Point, area: &[Point]) -> bool {
    let mut c = false;
    let mut near = false;
    for k in 0..area.len() {
        let (a, b) = (area[k], area[(k + 1) % area.len()]);
        if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
            c = !c;
        }
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let l = dx * dx + dy * dy;
        let t = if l > 0.0 { (((q.x - a.x) * dx + (q.y - a.y) * dy) / l).clamp(0.0, 1.0) } else { 0.0 };
        near |= q.dist(Point::new(a.x + dx * t, a.y + dy * t)) < 0.05;
    }
    c || near
}

/// The outline doesn't cross itself.
pub fn is_simple(p: &[Point]) -> bool {
    let n = p.len();
    let cross = |o: Point, a: Point, b: Point| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    for i in 0..n {
        for j in i + 1..n {
            if j == i + 1 || (i == 0 && j == n - 1) {
                continue;
            }
            let (a, b, c, d) = (p[i], p[(i + 1) % n], p[j], p[(j + 1) % n]);
            let (d1, d2, d3, d4) = (cross(a, b, c), cross(a, b, d), cross(c, d, a), cross(c, d, b));
            if d1 * d2 < 0.0 && d3 * d4 < 0.0 {
                return false;
            }
        }
    }
    true
}

/// A part's grid picture, ready to slide about.
struct Mask {
    w: usize,
    h: usize,
    /// Taken cells per row: (row, first, last).
    spans: Vec<(usize, usize, usize)>,
    /// Cells of the part.
    area_cells: usize,
}

/// One turn of a unit: its picture, and where its lines are (flipped space,
/// cell (0, 0) of the mask at `lo`).
struct Pose {
    turn: f64,
    m: Mask,
    lo: Point,
    /// Box of the drawn lines.
    body: (Point, Point),
}

fn make_pose(turn: f64, all: &[(Vec<Point>, bool)], body: (Point, Point), r: f64) -> Option<Pose> {
    let (lo, hi) = bounds_of(all)?;
    let w = ((hi.x - lo.x) / r).floor() as usize + 1;
    let h = ((hi.y - lo.y) / r).floor() as usize + 1;
    let mut grid = Grid::new(w, h);
    raster(&mut grid, all, lo, r);
    let area_cells = grid.count();
    Some(Pose { turn, m: Mask { w, h, spans: grid.spans(), area_cells }, lo, body })
}

/// The material as a grid of free / taken cells, with row sums for quick
/// "is this stretch free" checks.
#[derive(Clone)]
struct Sheet {
    grid: Grid,
    pre: Vec<u32>,
}

impl Sheet {
    fn new(grid: Grid) -> Self {
        let mut s = Sheet { pre: vec![0; (grid.w + 1) * grid.h], grid };
        for y in 0..s.grid.h {
            s.sum_row(y);
        }
        s
    }
    fn sum_row(&mut self, y: usize) {
        let w = self.grid.w;
        let base = y * (w + 1);
        self.pre[base] = 0;
        for x in 0..w {
            self.pre[base + x + 1] = self.pre[base + x] + self.grid.cells[y * w + x] as u32;
        }
    }
    fn free(&self, y: usize, x0: usize, x1: usize) -> bool {
        let base = y * (self.grid.w + 1);
        self.pre[base + x1 + 1] == self.pre[base + x0]
    }
    fn fits(&self, m: &Mask, px: usize, py: usize) -> bool {
        m.spans.iter().all(|&(y, a, b)| self.free(py + y, px + a, px + b))
    }
    /// Place `m` and keep the gap round it clear.
    fn take(&mut self, m: &Mask, px: usize, py: usize, k: &[(i64, i64)]) {
        let reach = k.iter().map(|&(dy, _)| dy.abs()).max().unwrap_or(0);
        for &(y, a, b) in &m.spans {
            let (y, a, b) = ((py + y) as i64, (px + a) as i64, (px + b) as i64);
            self.grid.span(y, a, b);
            for &(dy, rx) in k {
                self.grid.span(y + dy, a - rx, b + rx);
            }
        }
        let y0 = (py as i64 - reach).max(0) as usize;
        let y1 = ((py + m.h) as i64 + reach).min(self.grid.h as i64) as usize;
        for y in y0..y1 {
            self.sum_row(y);
        }
    }
    /// First spot from the corner (rows: lowest row first, then from the
    /// left; columns the other way round), before `limit` in that order.
    fn first_fit(&self, m: &Mask, rows: bool, limit: Option<(usize, usize)>) -> Option<(usize, usize)> {
        if m.w > self.grid.w || m.h > self.grid.h {
            return None;
        }
        let (nx, ny) = (self.grid.w - m.w, self.grid.h - m.h);
        let (outer, inner) = if rows { (ny, nx) } else { (nx, ny) };
        for o in 0..=outer {
            for i in 0..=inner {
                if limit.is_some_and(|l| (o, i) >= l) {
                    return None;
                }
                let (px, py) = if rows { (i, o) } else { (o, i) };
                if self.fits(m, px, py) {
                    return Some((o, i));
                }
            }
        }
        None
    }
}

/// One packing run: per unit (pose, x, y) or None; cells covered; free
/// strip left over (cells).
fn pass(poses: &[Vec<Pose>], base: &Sheet, rows: bool, order: &[usize], k: &[(i64, i64)]) -> (Vec<Option<(usize, usize, usize)>>, usize, usize) {
    let mut sheet = base.clone();
    let mut out = vec![None; poses.len()];
    let mut cells = 0;
    let mut far = 0;
    for &i in order {
        let mut best: Option<((usize, usize), usize)> = None;
        for (q, p) in poses[i].iter().enumerate() {
            if let Some(at) = sheet.first_fit(&p.m, rows, best.map(|b| b.0)) {
                best = Some((at, q));
            }
        }
        let Some(((o, ii), q)) = best else { continue };
        let (px, py) = if rows { (ii, o) } else { (o, ii) };
        let m = &poses[i][q].m;
        sheet.take(m, px, py, k);
        cells += m.area_cells;
        far = far.max(if rows { py + m.h } else { px + m.w });
        out[i] = Some((q, px, py));
    }
    let left = if rows { (sheet.grid.h - far.min(sheet.grid.h)) * sheet.grid.w } else { (sheet.grid.w - far.min(sheet.grid.w)) * sheet.grid.h };
    (out, cells, left)
}

/// Nest the units into the area. Pure: no app state.
pub fn nest(inp: &NestInput) -> NestOutput {
    let r = inp.cell.max(0.1);
    let (sx, sy) = inp.corner.flip();
    let flip = |p: Point| Point::new(p.x * sx, p.y * sy);
    let flip_paths = |paths: &[(Vec<Point>, bool)]| -> Vec<(Vec<Point>, bool)> {
        paths.iter().map(|(p, c)| (p.iter().map(|&q| flip(q)).collect(), *c)).collect()
    };
    let area: Vec<Point> = inp.area.iter().map(|&p| flip(p)).collect();
    let mut out = NestOutput { placed: vec![None; inp.units.len()], used: 0.0 };
    let Some((alo, ahi)) = mp_core::geom::bounds(area.iter().copied()) else { return out };
    let w = ((ahi.x - alo.x) / r).floor() as usize;
    let h = ((ahi.y - alo.y) / r).floor() as usize;
    if w == 0 || h == 0 {
        return out;
    }
    // Taken: every cell not wholly inside the outline (outside, or one the
    // outline passes through) …
    let mut outside = Grid::new(w, h);
    let inside = |q: Point| {
        if area.len() < 3 {
            return true;
        }
        let mut c = false;
        for k in 0..area.len() {
            let (a, b) = (area[k], area[(k + 1) % area.len()]);
            if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
                c = !c;
            }
        }
        c
    };
    for y in 0..h {
        for x in 0..w {
            if !inside(Point::new(alo.x + (x as f64 + 0.5) * r, alo.y + (y as f64 + 0.5) * r)) {
                outside.cells[y * w + x] = true;
            }
        }
    }
    if area.len() >= 3 {
        for k in 0..area.len() {
            line_cells(&mut outside, area[k], area[(k + 1) % area.len()], alo, r);
        }
    }
    // … grown by the edge margin …
    outside.grow(&kernel(inp.margin / r));
    let mut grid = outside;
    // … and anything the heads can't reach.
    if let Some((a, b)) = inp.limit {
        let (fa, fb) = (flip(a), flip(b));
        let (lo, hi) = (Point::new(fa.x.min(fb.x), fa.y.min(fb.y)), Point::new(fa.x.max(fb.x), fa.y.max(fb.y)));
        for y in 0..h {
            for x in 0..w {
                let (x0, y0) = (alo.x + x as f64 * r, alo.y + y as f64 * r);
                if x0 < lo.x || y0 < lo.y || x0 + r > hi.x || y0 + r > hi.y {
                    grid.cells[y * w + x] = true;
                }
            }
        }
    }
    let k = kernel(inp.gap / r);
    // Parts that stay: taken, with the gap round them.
    if !inp.fixed.is_empty() {
        let mut fixed = Grid::new(w, h);
        raster(&mut fixed, &flip_paths(&inp.fixed), alo, r);
        fixed.grow(&k);
        for (c, f) in grid.cells.iter_mut().zip(fixed.cells) {
            *c |= f;
        }
    }
    let sheet = Sheet::new(grid);
    // Every turn of every unit, in flipped space.
    let poses: Vec<Vec<Pose>> = inp
        .units
        .iter()
        .map(|u| {
            u.turns
                .iter()
                .filter_map(|&t| {
                    let (s, c) = t.to_radians().sin_cos();
                    let tf = |q: &Point| flip(Point::new(q.x * c - q.y * s, q.x * s + q.y * c));
                    let body: Vec<(Vec<Point>, bool)> = u.paths.iter().map(|(p, cl)| (p.iter().map(tf).collect(), *cl)).collect();
                    let bb = bounds_of(&body)?;
                    let mut all = body;
                    all.extend(u.extra.iter().map(|p| (p.iter().map(tf).collect(), false)));
                    make_pose(t, &all, bb, r)
                })
                .collect()
        })
        .collect();
    let sorted = |o: Order| -> Vec<usize> {
        let mut v: Vec<usize> = (0..inp.units.len()).collect();
        match o {
            Order::Biggest => v.sort_by_key(|&i| std::cmp::Reverse(poses[i].first().map_or(0, |p| p.m.area_cells))),
            Order::Longest => v.sort_by_key(|&i| std::cmp::Reverse(poses[i].first().map_or(0, |p| p.m.w.max(p.m.h)))),
            Order::AsListed => {}
        }
        v
    };
    let tries: Vec<(bool, Order)> =
        if inp.best_of { [true, false].into_iter().flat_map(|rw| Order::ALL.into_iter().map(move |o| (rw, o))).collect() } else { vec![(inp.rows, inp.order)] };
    let runs: Vec<(bool, (Vec<Option<(usize, usize, usize)>>, usize, usize))> = std::thread::scope(|s| {
        let hs: Vec<_> = tries
            .iter()
            .map(|&(rw, o)| {
                let (poses, sheet, k, order) = (&poses, &sheet, &k, sorted(o));
                s.spawn(move || (rw, pass(poses, sheet, rw, &order, k)))
            })
            .collect();
        hs.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    // Most material covered, then the biggest free strip left.
    let Some((_, (best, cells, _))) = runs.into_iter().max_by_key(|(_, (_, c, l))| (*c, *l)) else { return out };
    for (i, p) in best.iter().enumerate() {
        let Some((q, px, py)) = *p else { continue };
        let pose = &poses[i][q];
        let d = Point::new(alo.x + px as f64 * r - pose.lo.x, alo.y + py as f64 * r - pose.lo.y);
        let (blo, bhi) = (Point::new(pose.body.0.x + d.x, pose.body.0.y + d.y), Point::new(pose.body.1.x + d.x, pose.body.1.y + d.y));
        // Low corner of the drawn box, flipped space → work coordinates.
        let lo = Point::new(if sx > 0.0 { blo.x } else { -bhi.x }, if sy > 0.0 { blo.y } else { -bhi.y });
        out.placed[i] = Some((pose.turn, lo));
    }
    out.used = cells as f64 / (w * h).max(1) as f64;
    out
}
/// The Nest window's choices (kept while PlasmLogic runs).
pub struct NestUi {
    pub gap: f64,
    pub margin: f64,
    pub corner: Corner,
    pub rows: bool,
    pub order: Order,
    pub best_of: bool,
    /// Turn step [degrees]; 0 = no turning.
    pub step: f64,
    pub only_selected: bool,
    /// 0 fast, 1 fine, 2 very fine.
    pub accuracy: u8,
    pub open: bool,
    running: Option<(mpsc::Receiver<NestOutput>, NestJob)>,
    pub msg: String,
}

impl Default for NestUi {
    fn default() -> Self {
        NestUi {
            gap: 6.0,
            margin: 5.0,
            corner: Corner::BottomLeft,
            rows: true,
            order: Order::Biggest,
            best_of: true,
            step: 90.0,
            only_selected: false,
            accuracy: 1,
            open: false,
            running: None,
            msg: String::new(),
        }
    }
}

/// Turn steps offered (0 = parts keep their turn).
const STEPS: [(f64, &str); 7] = [(0.0, "No turning"), (180.0, "180°"), (90.0, "90°"), (45.0, "45°"), (15.0, "15°"), (5.0, "5°"), (1.0, "1° (slow)")];

/// What a running nest was started on.
struct NestJob {
    /// Parts of each unit.
    units: Vec<Vec<usize>>,
    area_hi_x: f64,
    area_lo_y: f64,
    gap: f64,
    started: std::time::Instant,
}

const NOT_NESTED: &str = "Not nested";

impl App {
    /// Material outline in work coordinates: the corners in the order they
    /// were marked (the hull if that crosses itself).
    pub fn material_area(&self) -> Option<Vec<Point>> {
        let [ox, oy, _] = self.work_offset;
        let pts: Vec<Point> = self.material_pts.iter().map(|p| Point::new(p.x - ox, p.y - oy)).collect();
        match pts.len() {
            0 | 1 => None,
            2 => {
                let (a, b) = (pts[0], pts[1]);
                Some(vec![Point::new(a.x.min(b.x), a.y.min(b.y)), Point::new(a.x.max(b.x), a.y.min(b.y)), Point::new(a.x.max(b.x), a.y.max(b.y)), Point::new(a.x.min(b.x), a.y.max(b.y))])
            }
            _ if is_simple(&pts) => Some(pts),
            _ => Some(hull(pts)),
        }
    }

    /// Drawn lines and cut-only lines (leads, run-on) of part `k`.
    fn nest_lines(&self, k: usize) -> (Vec<(Vec<Point>, bool)>, Vec<Vec<Point>>) {
        let Some(j) = &self.job else { return (vec![], vec![]) };
        let body = j.drawn.iter().zip(&j.drawn_owner).filter(|(_, &o)| o == k).map(|(p, _)| (p.pts.clone(), p.is_closed(1e-6))).collect();
        let extra = j.job.paths.iter().zip(&j.owner).filter(|(_, &o)| o == k).map(|(p, _)| p.pts.clone()).collect();
        (body, extra)
    }

    /// Box of the drawn lines of parts `u` (work coordinates).
    fn nest_box(&self, u: &[usize]) -> Option<(Point, Point)> {
        let j = self.job.as_ref()?;
        mp_core::geom::bounds(j.drawn.iter().zip(&j.drawn_owner).filter(|(_, o)| u.contains(o)).flat_map(|(p, _)| p.pts.iter().copied()))
    }

    fn start_nest(&mut self) {
        let Some(area) = self.material_area() else { return };
        if self.job.is_none() {
            return;
        }
        let n = &self.nest;
        let (gap, margin, corner, rows, order, best_of, step, only_selected, accuracy) =
            (n.gap, n.margin, n.corner, n.rows, n.order, n.best_of, n.step, n.only_selected, n.accuracy);
        let chosen: Vec<usize> = if only_selected { self.selection() } else { (0..self.parts.len()).collect() };
        if chosen.is_empty() {
            self.nest.msg = "No parts selected".into();
            return;
        }
        // Groups stay together (and keep their turn).
        let mut units: Vec<Vec<usize>> = vec![];
        for &k in &chosen {
            if units.iter().any(|u| u.contains(&k)) {
                continue;
            }
            let g: Vec<usize> = self.group_of(k).into_iter().filter(|o| chosen.contains(o)).collect();
            units.push(if g.is_empty() { vec![k] } else { g });
        }
        // Parts with nothing drawn (all layers off) are left alone.
        units.retain(|u| u.iter().any(|&k| !self.nest_lines(k).0.is_empty()));
        if units.is_empty() {
            self.nest.msg = "Nothing to nest (layers off?)".into();
            return;
        }
        let fixed: Vec<(Vec<Point>, bool)> = (0..self.parts.len())
            .filter(|k| !units.iter().any(|u| u.contains(k)))
            .flat_map(|k| {
                let (mut b, e) = self.nest_lines(k);
                b.extend(e.into_iter().map(|p| (p, false)));
                b
            })
            .collect();
        let turns: Vec<f64> = if step > 0.0 { (0..(360.0 / step).round() as usize).map(|i| i as f64 * step).collect() } else { vec![0.0] };
        let inp_units: Vec<Unit> = units
            .iter()
            .map(|u| {
                let (mut paths, mut extra) = (vec![], vec![]);
                for &k in u {
                    let (b, e) = self.nest_lines(k);
                    paths.extend(b);
                    extra.extend(e);
                }
                Unit { paths, extra, turns: if u.len() == 1 { turns.clone() } else { vec![0.0] } }
            })
            .collect();
        // Every head the job uses must reach it (soft limits less the safety margin).
        let [ox, oy, _] = self.work_offset;
        let reach = self.safe_area().unwrap_or_else(|| self.head_area(Tool::Torch));
        let limit = Some((Point::new(reach.0.x - ox, reach.0.y - oy), Point::new(reach.1.x - ox, reach.1.y - oy)));
        let (alo, ahi) = mp_core::geom::bounds(area.iter().copied()).unwrap_or_default();
        let size = (ahi.x - alo.x).max(ahi.y - alo.y);
        let cell = (size / [1200.0, 2400.0, 4000.0][accuracy.min(2) as usize]).clamp(0.25, 5.0);
        let inp = NestInput { area, limit, fixed, units: inp_units, gap, margin, corner, rows, order, best_of, cell };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(nest(&inp));
        });
        self.nest.running = Some((rx, NestJob { units, area_hi_x: ahi.x, area_lo_y: alo.y, gap, started: std::time::Instant::now() }));
        self.nest.msg = "Nesting…".into();
    }

    /// Put the parts where the nest says (one undo step).
    fn apply_nest(&mut self, out: NestOutput, job: NestJob) {
        self.snapshot();
        // Turns first, then move each unit's drawn box to its spot.
        for (u, p) in job.units.iter().zip(&out.placed) {
            if let Some((turn, _)) = p {
                if *turn != 0.0 && u.len() == 1 {
                    let part = &mut self.parts[u[0]];
                    part.rotate = (part.rotate + turn).rem_euclid(360.0);
                }
            }
        }
        self.rebuild_job();
        let mut missed = vec![];
        let mut shelf_x = job.area_hi_x + 20.0;
        for (u, p) in job.units.iter().zip(&out.placed) {
            let Some((lo, hi)) = self.nest_box(u) else { continue };
            let d = match p {
                Some((_, at)) => Point::new(at.x - lo.x, at.y - lo.y),
                None => {
                    // Didn't fit: lined up to the right of the material.
                    missed.extend(u.iter().copied());
                    let d = Point::new(shelf_x - lo.x, job.area_lo_y - lo.y);
                    shelf_x += hi.x - lo.x + job.gap.max(10.0);
                    d
                }
            };
            for &k in u {
                self.parts[k].place.x += d.x;
                self.parts[k].place.y += d.y;
            }
        }
        if !missed.is_empty() {
            for &k in &missed {
                for p in &mut self.parts[k].raw {
                    p.layer = NOT_NESTED.into();
                }
                self.parts[k].layers = vec![NOT_NESTED.into()];
            }
            self.layer_use.insert(NOT_NESTED.into(), mp_core::config::LayerUse::Skip);
        }
        self.start_path = 0;
        self.rebuild_job();
        let placed = out.placed.iter().filter(|p| p.is_some()).count();
        let total = out.placed.len();
        let secs = job.started.elapsed().as_secs_f64();
        // The cut lines as planned now (the pierce point may have moved
        // with the part): any outside the outline?
        let mut over = vec![];
        if let (Some(area), Some(j)) = (self.material_area(), &self.job) {
            for (p, &k) in j.job.paths.iter().zip(&j.owner) {
                if missed.contains(&k) || over.contains(&k) || !job.units.iter().any(|u| u.contains(&k)) {
                    continue;
                }
                if p.pts.iter().any(|q| !inside_area(*q, &area)) {
                    over.push(k);
                }
            }
        }
        let warn = if over.is_empty() {
            String::new()
        } else {
            let names: Vec<String> = over.iter().take(4).map(|&k| self.parts[k].name.clone()).collect();
            format!(" · check the lead-ins of {} (past the edge)", names.join(", "))
        };
        self.nest.msg = if missed.is_empty() {
            format!("Nested all {total} · about {:.0}% of the material used · {secs:.1} s", out.used * 100.0)
        } else {
            format!(
                "Nested {placed} of {total} · {} part{} didn't fit: on layer \"{NOT_NESTED}\" (off), right of the material",
                missed.len(),
                if missed.len() == 1 { "" } else { "s" }
            )
        };
        self.nest.msg.push_str(&warn);

    }

    pub(super) fn nest_window(&mut self, ctx: &egui::Context) {
        if let Some((rx, _)) = &self.nest.running {
            match rx.try_recv() {
                Ok(out) => {
                    let (_, job) = self.nest.running.take().unwrap();
                    self.apply_nest(out, job);
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.nest.running = None;
                    self.nest.msg = "Nesting failed".into();
                }
            }
        }
        if !self.nest.open {
            return;
        }
        let area = self.material_area();
        let busy = self.busy();
        let running = self.nest.running.is_some();
        let nsel = self.selection().len();
        let mut open = true;
        let mut go = false;
        egui::Window::new("Nest parts").open(&mut open).collapsible(false).resizable(false).default_width(380.0).show(ctx, |ui| {
            let n = &mut self.nest;
            if area.is_none() {
                ui.label(RichText::new("Mark the material corners first (M at each corner).").color(theme::WARN()));
            }
            egui::Grid::new("nest").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Pack into").on_hover_text("Parts are pushed into this corner of the material");
                egui::ComboBox::from_id_salt("nest_corner").selected_text(n.corner.label()).show_ui(ui, |ui| {
                    for c in Corner::ALL {
                        ui.selectable_value(&mut n.corner, c, c.label());
                    }
                });
                ui.end_row();
                ui.label("Try every way").on_hover_text("Rows and columns, each placing order: keeps the one that fits most (slower)");
                ui.checkbox(&mut n.best_of, "keep the best");
                ui.end_row();
                if !n.best_of {
                    ui.label("Fill");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut n.rows, true, "Rows (along X)");
                        ui.radio_value(&mut n.rows, false, "Columns (along Y)");
                    });
                    ui.end_row();
                    ui.label("Place");
                    egui::ComboBox::from_id_salt("nest_order").selected_text(n.order.label()).show_ui(ui, |ui| {
                        for o in Order::ALL {
                            ui.selectable_value(&mut n.order, o, o.label());
                        }
                    });
                    ui.end_row();
                }
                ui.label("Turn parts").on_hover_text("Each part may turn by this step (groups keep theirs). Smaller steps fit more but take longer.");
                let cur = STEPS.iter().find(|s| s.0 == n.step).map_or("?", |s| s.1);
                egui::ComboBox::from_id_salt("nest_step").selected_text(cur).show_ui(ui, |ui| {
                    for (v, l) in STEPS {
                        ui.selectable_value(&mut n.step, v, l);
                    }
                });
                ui.end_row();
                ui.label("Gap between parts").on_hover_text("Between cut lines, lead-ins included");
                ui.add(egui::DragValue::new(&mut n.gap).range(0.0..=200.0).speed(0.5).suffix(" mm"));
                ui.end_row();
                ui.label("Edge margin").on_hover_text("Kept clear inside the material outline");
                ui.add(egui::DragValue::new(&mut n.margin).range(0.0..=200.0).speed(0.5).suffix(" mm"));
                ui.end_row();
                ui.label("Parts");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut n.only_selected, false, "All");
                    ui.radio_value(&mut n.only_selected, true, format!("Selected ({nsel})"));
                });
                ui.end_row();
                ui.label("Accuracy").on_hover_text("Finer packs tighter, takes longer");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut n.accuracy, 0, "Fast");
                    ui.radio_value(&mut n.accuracy, 1, "Fine");
                    ui.radio_value(&mut n.accuracy, 2, "Very fine");
                });
                ui.end_row();
            });
            ui.label(
                RichText::new(
                    "Goes by the actual lines and lead-ins, inside the outline and within reach of every head in use (soft limits less the safety margin). \
                     Parts that don't fit go on the layer \"Not nested\" (off). Ctrl+Z undoes it.",
                )
                .small()
                .color(theme::MUTED()),
            );
            ui.horizontal(|ui| {
                go = ui.add_enabled(area.is_some() && !busy && !running, egui::Button::new(RichText::new("Nest").strong()).min_size(egui::vec2(90.0, 28.0))).clicked();
                if running {
                    ui.spinner();
                }
            });
            if !n.msg.is_empty() {
                ui.label(n.msg.as_str());
            }
        });
        if go {
            self.start_nest();
        }
        if !open {
            self.nest.open = false;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> (Vec<Point>, bool) {
        (vec![Point::new(x, y), Point::new(x + w, y), Point::new(x + w, y + h), Point::new(x, y + h)], true)
    }

    fn sheet(w: f64, h: f64) -> Vec<Point> {
        vec![Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(w, h), Point::new(0.0, h)]
    }

    #[test]
    fn packs_into_the_corner_with_the_gap_and_reports_what_did_not_fit() {
        let units: Vec<Unit> = (0..5).map(|i| Unit { paths: vec![rect(500.0 + i as f64 * 7.0, 300.0, 40.0, 40.0)], extra: vec![], turns: vec![0.0] }).collect();
        let inp = NestInput { limit: None, order: Order::Biggest, best_of: false, area: sheet(100.0, 100.0), fixed: vec![], units, gap: 5.0, margin: 0.0, corner: Corner::BottomLeft, rows: true, cell: 0.5 };
        let out = nest(&inp);
        let placed: Vec<Point> = out.placed.iter().flatten().map(|(_, p)| *p).collect();
        // 40 mm squares, ≥ 5 mm apart, in 100 × 100: two per row, two rows.
        assert_eq!(placed.len(), 4, "{:?}", out.placed);
        assert_eq!(out.placed.iter().filter(|p| p.is_none()).count(), 1);
        for (i, a) in placed.iter().enumerate() {
            assert!(a.x >= -1e-9 && a.y >= -1e-9 && a.x + 40.0 <= 100.0 + 1e-9 && a.y + 40.0 <= 100.0 + 1e-9, "inside: {a:?}");
            for b in &placed[i + 1..] {
                let apart = (b.x - a.x).abs() >= 45.0 - 1e-9 || (b.y - a.y).abs() >= 45.0 - 1e-9;
                assert!(apart, "gap kept: {a:?} {b:?}");
            }
        }
        // Packed into the bottom left: one at the corner (within a cell or so).
        assert!(placed.iter().any(|p| p.x < 3.0 && p.y < 3.0), "{placed:?}");
    }

    #[test]
    fn goes_by_the_shape_not_the_box() {
        // Two L shapes (60 × 60 boxes) fit in 100 × 70 only when one turns
        // 180° and tucks into the other's corner.
        let l = |x: f64, y: f64| {
            (vec![Point::new(x, y), Point::new(x + 60.0, y), Point::new(x + 60.0, y + 20.0), Point::new(x + 20.0, y + 20.0), Point::new(x + 20.0, y + 60.0), Point::new(x, y + 60.0)], true)
        };
        let units = vec![Unit { paths: vec![l(0.0, 0.0)], extra: vec![], turns: vec![0.0, 180.0] }, Unit { paths: vec![l(200.0, 0.0)], extra: vec![], turns: vec![0.0, 180.0] }];
        let inp = NestInput { limit: None, order: Order::Biggest, best_of: false, area: sheet(100.0, 70.0), fixed: vec![], units, gap: 2.0, margin: 0.0, corner: Corner::BottomLeft, rows: true, cell: 0.5 };
        let out = nest(&inp);
        assert!(out.placed.iter().all(|p| p.is_some()), "{:?}", out.placed);
    }

    #[test]
    fn top_right_corner_and_fixed_parts() {
        let units = vec![Unit { paths: vec![rect(0.0, 0.0, 30.0, 20.0)], extra: vec![], turns: vec![0.0] }];
        // A part that stays in the top right corner.
        let fixed = vec![rect(70.0, 80.0, 30.0, 20.0)];
        let inp = NestInput { limit: None, order: Order::Biggest, best_of: false, area: sheet(100.0, 100.0), fixed, units, gap: 4.0, margin: 0.0, corner: Corner::TopRight, rows: true, cell: 0.5 };
        let (_, p) = nest(&inp).placed[0].unwrap();
        // Top row, left of the fixed part with the gap.
        assert!(p.y + 20.0 > 97.0, "{p:?}");
        assert!(p.x + 30.0 <= 66.0 + 1e-9 && p.x + 30.0 > 60.0, "{p:?}");
    }

    /// Where a unit's lines end up (turned, then its drawn box moved to `at`).
    fn placed_lines(u: &Unit, turn: f64, at: Point) -> Vec<Vec<Point>> {
        let (s, c) = turn.to_radians().sin_cos();
        let rot = |q: &Point| Point::new(q.x * c - q.y * s, q.x * s + q.y * c);
        let body: Vec<Vec<Point>> = u.paths.iter().map(|(p, _)| p.iter().map(rot).collect()).collect();
        let lo = mp_core::geom::bounds(body.iter().flatten().copied()).unwrap().0;
        let mv = |q: Point| Point::new(q.x - lo.x + at.x, q.y - lo.y + at.y);
        body.into_iter().chain(u.extra.iter().map(|p| p.iter().map(rot).collect())).map(|p| p.into_iter().map(mv).collect()).collect()
    }

    fn seg_dist(p: Point, a: Point, b: Point) -> f64 {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let l = dx * dx + dy * dy;
        let t = if l > 0.0 { (((p.x - a.x) * dx + (p.y - a.y) * dy) / l).clamp(0.0, 1.0) } else { 0.0 };
        p.dist(Point::new(a.x + dx * t, a.y + dy * t))
    }

    fn inside_poly(q: Point, area: &[Point]) -> bool {
        let mut c = false;
        for k in 0..area.len() {
            let (a, b) = (area[k], area[(k + 1) % area.len()]);
            if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
                c = !c;
            }
        }
        c
    }

    /// Every placed line inside the outline (with the margin) and the
    /// limit, and every two parts at least the gap apart (sampled finely).
    fn check(inp: &NestInput, out: &NestOutput) {
        let mut all: Vec<Vec<Vec<Point>>> = vec![];
        for (u, p) in inp.units.iter().zip(&out.placed) {
            let Some((turn, at)) = p else { continue };
            let lines = placed_lines(u, *turn, *at);
            for q in lines.iter().flatten() {
                assert!(inside_poly(*q, &inp.area), "outside the outline: {q:?}");
                let edge = (0..inp.area.len()).map(|k| seg_dist(*q, inp.area[k], inp.area[(k + 1) % inp.area.len()])).fold(f64::MAX, f64::min);
                assert!(edge >= inp.margin - 1e-6, "{edge} from the edge: {q:?}");
                if let Some((lo, hi)) = inp.limit {
                    assert!(q.x >= lo.x - 1e-6 && q.y >= lo.y - 1e-6 && q.x <= hi.x + 1e-6 && q.y <= hi.y + 1e-6, "out of reach: {q:?}");
                }
            }
            all.push(lines);
        }
        let sample = |lines: &Vec<Vec<Point>>| -> Vec<Point> {
            let mut v = vec![];
            for p in lines {
                for w in p.windows(2) {
                    let n = (w[0].dist(w[1]) / 0.2).ceil().max(1.0) as usize;
                    for i in 0..=n {
                        let t = i as f64 / n as f64;
                        v.push(Point::new(w[0].x + (w[1].x - w[0].x) * t, w[0].y + (w[1].y - w[0].y) * t));
                    }
                }
            }
            v
        };
        let pts: Vec<Vec<Point>> = all.iter().map(sample).collect();
        for i in 0..pts.len() {
            for j in i + 1..pts.len() {
                let d = pts[i].iter().flat_map(|a| pts[j].iter().map(move |b| a.dist(*b))).fold(f64::MAX, f64::min);
                assert!(d >= inp.gap - 0.25, "parts {i} and {j} only {d:.2} apart");
            }
        }
    }

    #[test]
    fn stays_out_of_a_notch_in_the_outline() {
        // L-shaped offcut: 200 × 200 with the top right 120 × 120 gone. The
        // hull would take the notch; parts must not.
        let area = vec![Point::new(0.0, 0.0), Point::new(200.0, 0.0), Point::new(200.0, 80.0), Point::new(80.0, 80.0), Point::new(80.0, 200.0), Point::new(0.0, 200.0)];
        let units: Vec<Unit> = (0..12).map(|_| Unit { paths: vec![rect(0.0, 0.0, 30.0, 30.0)], extra: vec![], turns: vec![0.0] }).collect();
        for corner in Corner::ALL {
            let inp = NestInput { area: area.clone(), limit: None, fixed: vec![], units: units.clone(), gap: 4.0, margin: 3.0, corner, rows: true, order: Order::Biggest, best_of: true, cell: 0.5 };
            let out = nest(&inp);
            assert!(out.placed.iter().flatten().count() >= 8, "{corner:?}: {:?}", out.placed);
            check(&inp, &out);
        }
    }

    #[test]
    fn keeps_within_reach_and_lead_ins_inside() {
        // Reach ends at X 150 on a 300 wide sheet; each part has a 10 mm
        // lead-in sticking out to its left.
        let u = Unit { paths: vec![rect(0.0, 0.0, 40.0, 40.0)], extra: vec![vec![Point::new(-10.0, 20.0), Point::new(0.0, 20.0)]], turns: vec![0.0, 90.0, 180.0, 270.0] };
        let inp = NestInput {
            area: sheet(300.0, 100.0),
            limit: Some((Point::new(-50.0, -50.0), Point::new(150.0, 500.0))),
            fixed: vec![],
            units: vec![u; 8],
            gap: 5.0,
            margin: 2.0,
            corner: Corner::BottomLeft,
            rows: true,
            order: Order::Biggest,
            best_of: false,
            cell: 0.5,
        };
        let out = nest(&inp);
        assert!(out.placed.iter().flatten().count() >= 4, "{:?}", out.placed);
        check(&inp, &out);
    }

    #[test]
    fn any_angle_fits_a_bar_across_the_diagonal() {
        // 130 × 6 bar in a 100 × 100 sheet: only fits turned about 45°.
        let units = vec![Unit { paths: vec![rect(0.0, 0.0, 130.0, 6.0)], extra: vec![], turns: (0..24).map(|i| i as f64 * 15.0).collect() }];
        let inp = NestInput { area: sheet(100.0, 100.0), limit: None, fixed: vec![], units, gap: 2.0, margin: 1.0, corner: Corner::BottomLeft, rows: true, order: Order::Biggest, best_of: false, cell: 0.5 };
        let out = nest(&inp);
        let (turn, _) = out.placed[0].expect("fits at an angle");
        assert!((turn % 90.0) != 0.0, "turned {turn}");
        check(&inp, &out);
    }

    #[test]
    fn mixed_parts_every_corner_are_inside_and_apart() {
        let l = |s: f64| (vec![Point::new(0.0, 0.0), Point::new(s, 0.0), Point::new(s, s / 3.0), Point::new(s / 3.0, s / 3.0), Point::new(s / 3.0, s), Point::new(0.0, s)], true);
        let ring: Vec<Point> = (0..24).map(|i| { let a = i as f64 / 24.0 * std::f64::consts::TAU; Point::new(25.0 * a.cos(), 25.0 * a.sin()) }).collect();
        let units: Vec<Unit> = (0..14)
            .map(|i| match i % 3 {
                0 => Unit { paths: vec![l(60.0)], extra: vec![], turns: vec![0.0, 90.0, 180.0, 270.0] },
                1 => Unit { paths: vec![(ring.clone(), true)], extra: vec![vec![Point::new(0.0, 0.0), Point::new(25.0, 0.0)]], turns: vec![0.0] },
                _ => Unit { paths: vec![rect(0.0, 0.0, 70.0, 20.0)], extra: vec![], turns: (0..8).map(|k| k as f64 * 45.0).collect() },
            })
            .collect();
        let area = vec![Point::new(0.0, 0.0), Point::new(300.0, 10.0), Point::new(290.0, 220.0), Point::new(10.0, 200.0)];
        for corner in Corner::ALL {
            let inp = NestInput { area: area.clone(), limit: None, fixed: vec![], units: units.clone(), gap: 6.0, margin: 5.0, corner, rows: false, order: Order::Longest, best_of: true, cell: 0.6 };
            let out = nest(&inp);
            assert!(out.placed.iter().flatten().count() >= 8, "{corner:?}");
            check(&inp, &out);
        }
    }

    #[test]
    fn crossed_outline_uses_the_hull() {
        let bow = vec![Point::new(0.0, 0.0), Point::new(10.0, 10.0), Point::new(10.0, 0.0), Point::new(0.0, 10.0)];
        assert!(!is_simple(&bow));
        assert!(is_simple(&sheet(10.0, 10.0)));
    }

    #[test]
    #[ignore]
    fn timing_full_sheet() {
        for cell in [2.0, 1.0] {
            let units: Vec<Unit> = (0..250)
                .map(|i| {
                    let w = 80.0 + (i % 5) as f64 * 30.0;
                    let h = 60.0 + (i % 3) as f64 * 40.0;
                    Unit { paths: vec![rect(0.0, 0.0, w, h), rect(10.0, 10.0, 20.0, 20.0)], extra: vec![], turns: vec![0.0, 90.0, 180.0, 270.0] }
                })
                .collect();
            let inp = NestInput { limit: None, order: Order::Biggest, best_of: false, area: sheet(2400.0, 1200.0), fixed: vec![], units, gap: 6.0, margin: 5.0, corner: Corner::BottomLeft, rows: true, cell };
            let t0 = std::time::Instant::now();
            let out = nest(&inp);
            println!("cell {cell}: {} placed, {:.0}% in {:.2} s", out.placed.iter().flatten().count(), out.used * 100.0, t0.elapsed().as_secs_f64());
        }
    }
}