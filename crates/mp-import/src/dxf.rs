//! Minimal ASCII DXF reader: LINE, ARC, CIRCLE, LWPOLYLINE (with bulges),
//! POLYLINE/VERTEX, SPLINE (control/fit points), ELLIPSE. Units come from
//! $INSUNITS, else $MEASUREMENT (0 = inches), else mm.

use crate::{ImportError, ARC_TOL};
use mp_core::geom::{flatten_arc, weld, Point, Polyline};
use std::f64::consts::{PI, TAU};

type Pairs<'a> = Vec<(i32, &'a str)>;

pub fn parse(text: &str) -> Result<Vec<Polyline>, ImportError> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut pairs: Pairs = Vec::with_capacity(lines.len() / 2);
    for ch in lines.chunks(2) {
        if ch.len() < 2 {
            break;
        }
        let code = ch[0]
            .parse::<i32>()
            .map_err(|_| ImportError::Parse(format!("bad group code {:?}", ch[0])))?;
        pairs.push((code, ch[1]));
    }

    // $INSUNITS wins when present (1 in, 4 mm, 5 cm, 6 m); otherwise
    // $MEASUREMENT = 0 marks an imperial drawing.
    let header = |name: &str| {
        pairs.iter().position(|&(c, v)| c == 9 && v == name).and_then(|i| pairs.get(i + 1)).map(|p| p.1)
    };
    let scale = match header("$INSUNITS") {
        Some("1") => 25.4,
        Some("5") => 10.0,
        Some("6") => 1000.0,
        Some(u) if u != "0" => 1.0,
        _ => match header("$MEASUREMENT") {
            Some("0") => 25.4,
            _ => 1.0,
        },
    };

    // Only read the ENTITIES section (BLOCKS are not expanded yet).
    let start = pairs
        .iter()
        .position(|&(c, v)| c == 2 && v == "ENTITIES")
        .ok_or_else(|| ImportError::Parse("no ENTITIES section".into()))?;
    // Layer table: name -> colour (ACI). Entities default to their layer's colour.
    let mut layer_colour = std::collections::HashMap::new();
    for (k, &(c, v)) in pairs.iter().enumerate() {
        if c == 0 && v == "LAYER" {
            let end = (k + 1..pairs.len()).find(|&j| pairs[j].0 == 0).unwrap_or(pairs.len());
            let rec = &pairs[k + 1..end];
            if let Some(name) = rec.iter().find(|p| p.0 == 2).map(|p| p.1) {
                layer_colour.insert(name.to_string(), get(rec, 62).map(|c| c.abs() as i32).unwrap_or(7));
            }
        }
    }
    let label = |ent: &[(i32, &str)]| -> String {
        let name = ent.iter().find(|p| p.0 == 8).map(|p| p.1).unwrap_or("0");
        let by_layer = layer_colour.get(name).copied().unwrap_or(7);
        let colour = match get(ent, 62).map(|c| c as i32) {
            Some(c) if c > 0 && c < 256 => c,
            _ => by_layer,
        };
        format!("{name} · colour {colour}")
    };

    let mut out: Vec<Polyline> = Vec::new();
    let mut i = start + 1;
    while i < pairs.len() {
        let (c, v) = pairs[i];
        if c == 0 && v == "ENDSEC" {
            break;
        }
        if c != 0 {
            i += 1;
            continue;
        }
        let end = (i + 1..pairs.len()).find(|&j| pairs[j].0 == 0).unwrap_or(pairs.len());
        let ent = &pairs[i + 1..end];
        let n0 = out.len();
        let lbl = label(ent);
        match v {
            "LINE" => {
                out.push(Polyline::new(vec![
                    Point::new(f(ent, 10), f(ent, 20)),
                    Point::new(f(ent, 11), f(ent, 21)),
                ]));
            }
            "ARC" => {
                let c = Point::new(f(ent, 10), f(ent, 20));
                let r = f(ent, 40);
                let a0 = f(ent, 50).to_radians();
                let mut a1 = f(ent, 51).to_radians();
                if a1 <= a0 {
                    a1 += TAU;
                }
                let mut pts = vec![Point::new(c.x + r * a0.cos(), c.y + r * a0.sin())];
                pts.extend(flatten_arc(c, r, a0, a1 - a0, ARC_TOL));
                out.push(Polyline::new(pts));
            }
            "CIRCLE" => {
                let c = Point::new(f(ent, 10), f(ent, 20));
                let r = f(ent, 40);
                let mut pts = vec![Point::new(c.x + r, c.y)];
                pts.extend(flatten_arc(c, r, 0.0, TAU, ARC_TOL));
                out.push(Polyline::new(pts));
            }
            "ELLIPSE" => {
                let c = Point::new(f(ent, 10), f(ent, 20));
                let maj = Point::new(f(ent, 11), f(ent, 21));
                let ratio = f(ent, 40);
                let (t0, t1) = (f(ent, 41), get(ent, 42).unwrap_or(TAU));
                let rot = maj.y.atan2(maj.x);
                let a = maj.x.hypot(maj.y);
                let b = a * ratio;
                let n = ((a.max(b) * (t1 - t0).abs()) / 0.5).ceil().clamp(16.0, 2000.0) as usize;
                let pts = (0..=n)
                    .map(|k| {
                        let t = t0 + (t1 - t0) * k as f64 / n as f64;
                        let (x, y) = (a * t.cos(), b * t.sin());
                        Point::new(c.x + x * rot.cos() - y * rot.sin(), c.y + x * rot.sin() + y * rot.cos())
                    })
                    .collect();
                out.push(Polyline::new(pts));
            }
            "LWPOLYLINE" => {
                let closed = get(ent, 70).map(|v| v as i32 & 1 == 1).unwrap_or(false);
                let mut verts: Vec<(Point, f64)> = Vec::new();
                for &(c, v) in ent {
                    let val = v.parse::<f64>().unwrap_or(0.0);
                    match c {
                        10 => verts.push((Point::new(val, 0.0), 0.0)),
                        20 => {
                            if let Some(l) = verts.last_mut() {
                                l.0.y = val
                            }
                        }
                        42 => {
                            if let Some(l) = verts.last_mut() {
                                l.1 = val
                            }
                        }
                        _ => {}
                    }
                }
                out.push(bulge_poly(&verts, closed));
            }
            "POLYLINE" => {
                let closed = get(ent, 70).map(|v| v as i32 & 1 == 1).unwrap_or(false);
                let mut verts = Vec::new();
                let mut j = end;
                while j < pairs.len() && pairs[j].1 != "SEQEND" {
                    let e2 = (j + 1..pairs.len()).find(|&k| pairs[k].0 == 0).unwrap_or(pairs.len());
                    if pairs[j].1 == "VERTEX" {
                        let ve = &pairs[j + 1..e2];
                        verts.push((Point::new(f(ve, 10), f(ve, 20)), f(ve, 42)));
                    }
                    j = e2;
                }
                out.push(bulge_poly(&verts, closed));
                out[n0..].iter_mut().for_each(|p| p.layer = lbl.clone());
                i = j;
                continue;
            }
            "SPLINE" => {
                let vals = |code: i32| -> Vec<f64> {
                    ent.iter().filter(|p| p.0 == code).map(|p| p.1.parse().unwrap_or(0.0)).collect()
                };
                let degree = get(ent, 71).unwrap_or(3.0) as usize;
                let knots = vals(40);
                let ctrl: Vec<Point> = vals(10).into_iter().zip(vals(20)).map(|(x, y)| Point::new(x, y)).collect();
                let mut weights = vals(41);
                if weights.len() != ctrl.len() {
                    weights = vec![1.0; ctrl.len()];
                }
                let pts = if !ctrl.is_empty() && knots.len() == ctrl.len() + degree + 1 {
                    // Tolerance in drawing units (scale is applied afterwards).
                    nurbs(degree, &knots, &ctrl, &weights, ARC_TOL / scale)
                } else {
                    // No usable knot vector: fit points, else the control polygon.
                    let fit: Vec<Point> = vals(11).into_iter().zip(vals(21)).map(|(x, y)| Point::new(x, y)).collect();
                    if fit.len() >= 2 { fit } else { ctrl }
                };
                if pts.len() >= 2 {
                    out.push(Polyline::new(pts));
                }
            }
            _ => {}
        }
        out[n0..].iter_mut().for_each(|p| p.layer = lbl.clone());
        i = end;
    }

    for p in &mut out {
        p.transform(|q| Point::new(q.x * scale, q.y * scale));
    }
    out.retain(|p| p.pts.len() >= 2);
    Ok(weld(out, 0.05))
}

fn get(ent: &[(i32, &str)], code: i32) -> Option<f64> {
    ent.iter().find(|p| p.0 == code).and_then(|p| p.1.parse().ok())
}
fn f(ent: &[(i32, &str)], code: i32) -> f64 {
    get(ent, code).unwrap_or(0.0)
}

/// Evaluate a (rational) B-spline at `t` with de Boor's algorithm.
fn nurbs_point(p: usize, knots: &[f64], ctrl: &[Point], w: &[f64], t: f64) -> Point {
    let n = ctrl.len();
    // Knot span k with knots[k] <= t < knots[k+1], kept inside p..n-1.
    let mut k = p;
    while k + 1 < n && knots[k + 1] <= t {
        k += 1;
    }
    let mut d: Vec<[f64; 3]> = (0..=p)
        .map(|j| {
            let i = k + j - p;
            [ctrl[i].x * w[i], ctrl[i].y * w[i], w[i]]
        })
        .collect();
    for r in 1..=p {
        for j in (r..=p).rev() {
            let i = k + j - p;
            let den = knots[i + p + 1 - r] - knots[i];
            let a = if den.abs() < 1e-15 { 0.0 } else { (t - knots[i]) / den };
            for c in 0..3 {
                d[j][c] = (1.0 - a) * d[j - 1][c] + a * d[j][c];
            }
        }
    }
    let h = d[p];
    if h[2].abs() < 1e-15 {
        Point::new(h[0], h[1])
    } else {
        Point::new(h[0] / h[2], h[1] / h[2])
    }
}

/// Flatten a NURBS curve: each knot span is split until the chord error is below `tol`.
fn nurbs(p: usize, knots: &[f64], ctrl: &[Point], w: &[f64], tol: f64) -> Vec<Point> {
    let n = ctrl.len();
    if n <= p {
        return ctrl.to_vec();
    }
    let ev = |t: f64| nurbs_point(p, knots, ctrl, w, t);
    let (t0, t1) = (knots[p], knots[n]);
    let mut pts = vec![ev(t0)];
    let mut spans: Vec<(f64, f64)> = vec![];
    for k in p..n {
        let (a, b) = (knots[k].max(t0), knots[k + 1].min(t1));
        if b > a + 1e-12 {
            spans.push((a, b));
        }
    }
    fn refine(ev: &dyn Fn(f64) -> Point, a: f64, pa: Point, b: f64, pb: Point, tol: f64, depth: u32, out: &mut Vec<Point>) {
        let m = (a + b) / 2.0;
        let pm = ev(m);
        // Distance of the curve midpoint (and quarter points) from the chord.
        let chord_err = |q: Point| {
            let (dx, dy) = (pb.x - pa.x, pb.y - pa.y);
            let l = dx.hypot(dy);
            if l < 1e-12 { q.dist(pa) } else { ((q.x - pa.x) * dy - (q.y - pa.y) * dx).abs() / l }
        };
        let err = chord_err(pm).max(chord_err(ev((a + m) / 2.0))).max(chord_err(ev((m + b) / 2.0)));
        if depth < 14 && err > tol {
            refine(ev, a, pa, m, pm, tol, depth + 1, out);
            refine(ev, m, pm, b, pb, tol, depth + 1, out);
        } else {
            out.push(pb);
        }
    }
    for (a, b) in spans {
        // At least 4 pieces per span so short wiggles aren't skipped.
        let mut prev = (a, ev(a));
        for s in 1..=4 {
            let t = a + (b - a) * s as f64 / 4.0;
            let pt = ev(t);
            refine(&ev, prev.0, prev.1, t, pt, tol, 0, &mut pts);
            prev = (t, pt);
        }
    }
    pts
}

/// Expand vertices with DXF bulge factors into a flattened polyline.
fn bulge_poly(verts: &[(Point, f64)], closed: bool) -> Polyline {
    let mut pts = Vec::new();
    if let Some(v) = verts.first() {
        pts.push(v.0);
    }
    let n = verts.len();
    let segs = if closed { n } else { n.saturating_sub(1) };
    for k in 0..segs {
        let (a, bulge) = verts[k];
        let b = verts[(k + 1) % n].0;
        if bulge.abs() < 1e-9 {
            pts.push(b);
            continue;
        }
        let sweep = 4.0 * bulge.atan();
        let chord = a.dist(b);
        let r = chord / (2.0 * (sweep / 2.0).sin()).abs();
        let mid = Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
        let h = (r * r - chord * chord / 4.0).max(0.0).sqrt();
        let (dx, dy) = ((b.x - a.x) / chord, (b.y - a.y) / chord);
        // centre lies to the left of the chord for positive bulge with |sweep| < PI
        let s = if (bulge > 0.0) == (sweep.abs() < PI) { 1.0 } else { -1.0 };
        let c = Point::new(mid.x - dy * h * s, mid.y + dx * h * s);
        let a0 = (a.y - c.y).atan2(a.x - c.x);
        pts.extend(flatten_arc(c, r, a0, sweep, ARC_TOL));
    }
    Polyline::new(pts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rational_spline_quarter_circle_is_round() {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let pts = nurbs(
            2,
            &[0., 0., 0., 1., 1., 1.],
            &[Point::new(10., 0.), Point::new(10., 10.), Point::new(0., 10.)],
            &[1.0, h, 1.0],
            0.01,
        );
        assert!(pts.len() > 8);
        for p in &pts {
            assert!((p.x.hypot(p.y) - 10.0).abs() < 1e-9, "{p:?} off the circle");
        }
        assert!(pts.last().unwrap().dist(Point::new(0., 10.)) < 1e-9);
    }

    #[test]
    fn peace_example_circles_are_round() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../MyPlasmCNC/example/peace.dxf");
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let paths = parse(&text).unwrap();
        // The outer ring: biggest path; every point equally far from its centre.
        let outer = paths.iter().max_by(|a, b| a.signed_area().abs().total_cmp(&b.signed_area().abs())).unwrap();
        let (lo, hi) = outer.bounds().unwrap();
        let c = Point::new((lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0);
        let r: Vec<f64> = outer.pts.iter().map(|p| p.dist(c)).collect();
        let (mn, mx) = r.iter().fold((f64::MAX, 0.0f64), |a, &v| (a.0.min(v), a.1.max(v)));
        assert!(outer.pts.len() > 50, "only {} points", outer.pts.len());
        assert!(mx - mn < 0.02 * mx, "radius varies {mn}..{mx}");
        assert!(paths.iter().all(|p| p.layer.contains("colour")), "layers tagged");
    }

    #[test]
    fn lwpolyline_semicircle_bulge() {
        // Two vertices, bulge 1 = 180° CCW arc from (0,0) to (10,0): passes through (5,-5).
        let dxf = "0\nSECTION\n2\nENTITIES\n0\nLWPOLYLINE\n90\n2\n70\n0\n10\n0\n20\n0\n42\n1\n10\n10\n20\n0\n0\nENDSEC\n0\nEOF\n";
        let p = parse(dxf).unwrap();
        assert_eq!(p.len(), 1);
        let lowest = p[0].pts.iter().map(|q| q.y).fold(f64::MAX, f64::min);
        assert!((lowest + 5.0).abs() < 0.05, "lowest y = {lowest}");
        let last = p[0].pts.last().unwrap();
        assert!((last.x - 10.0).abs() < 1e-6 && last.y.abs() < 1e-6);
    }
}
