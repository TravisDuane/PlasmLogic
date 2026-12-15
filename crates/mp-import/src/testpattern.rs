//! One test plate written as every file type PlasmLogic reads, so the importers can
//! be checked against each other (and the files tried by hand).
//!
//! The plate: 100 × 60 mm, top right corner rounded R10, a Ø16 hole at
//! (25, 30) and a 20 × 20 square hole at (60, 20).

use std::f64::consts::{FRAC_PI_2, TAU};

/// Outer shape corners, anticlockwise, the arc as (start, centre, end).
const W: f64 = 100.0;
const H: f64 = 60.0;
const R: f64 = 10.0;
const HOLE: (f64, f64, f64) = (25.0, 30.0, 8.0);
const SQ: (f64, f64, f64) = (60.0, 20.0, 20.0);

/// Points of an arc (for formats without arcs), every ~1°.
fn arc_pts(cx: f64, cy: f64, r: f64, a0: f64, sweep: f64) -> Vec<(f64, f64)> {
    let n = ((sweep.abs() / TAU) * 360.0).ceil().max(4.0) as usize;
    (1..=n).map(|i| {
        let a = a0 + sweep * i as f64 / n as f64;
        (cx + r * a.cos(), cy + r * a.sin())
    })
    .collect()
}

pub fn dxf() -> String {
    let mut s = String::from("0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n");
    // Outer: closed LWPOLYLINE, bulge tan(90°/4) on the rounded corner.
    let b = (FRAC_PI_2 / 4.0).tan();
    let v = [(0.0, 0.0, 0.0), (W, 0.0, 0.0), (W, H - R, b), (W - R, H, 0.0), (0.0, H, 0.0)];
    s += &format!("0\nLWPOLYLINE\n8\n0\n90\n{}\n70\n1\n", v.len());
    for (x, y, bu) in v {
        s += &format!("10\n{x}\n20\n{y}\n");
        if bu != 0.0 {
            s += &format!("42\n{bu}\n");
        }
    }
    // Round hole: CIRCLE.
    s += &format!("0\nCIRCLE\n8\n0\n10\n{}\n20\n{}\n40\n{}\n", HOLE.0, HOLE.1, HOLE.2);
    // Square hole: four LINEs.
    let (x, y, a) = SQ;
    let c = [(x, y), (x + a, y), (x + a, y + a), (x, y + a)];
    for k in 0..4 {
        let (p, q) = (c[k], c[(k + 1) % 4]);
        s += &format!("0\nLINE\n8\n0\n10\n{}\n20\n{}\n11\n{}\n21\n{}\n", p.0, p.1, q.0, q.1);
    }
    s + "0\nENDSEC\n0\nEOF\n"
}

/// HPGL: 40 units per mm, arcs as short lines (as plotter files have them).
pub fn plt() -> String {
    let u = |v: f64| (v * 40.0).round() as i64;
    let mut s = String::from("IN;SP1;");
    let mut outer = vec![(0.0, 0.0), (W, 0.0), (W, H - R)];
    outer.extend(arc_pts(W - R, H - R, R, 0.0, FRAC_PI_2));
    outer.extend([(0.0, H), (0.0, 0.0)]);
    let mut path = |pts: &[(f64, f64)]| {
        s += &format!("PU{},{};", u(pts[0].0), u(pts[0].1));
        for p in &pts[1..] {
            s += &format!("PD{},{};", u(p.0), u(p.1));
        }
    };
    path(&outer);
    let mut hole = vec![(HOLE.0 + HOLE.2, HOLE.1)];
    hole.extend(arc_pts(HOLE.0, HOLE.1, HOLE.2, 0.0, TAU));
    path(&hole);
    let (x, y, a) = SQ;
    path(&[(x, y), (x + a, y), (x + a, y + a), (x, y + a), (x, y)]);
    s + "PU;SP0;"
}

/// G-code with G2 / G3 arcs (I/J from the start point), torch M3 / M5.
pub fn tap() -> String {
    let mut s = String::from("G21 G90\n");
    s += "G0 X0 Y0\nM3\nG1 X100 Y0\nG1 X100 Y50\nG3 X90 Y60 I-10 J0\nG1 X0 Y60\nG1 X0 Y0\nM5\n";
    s += &format!("G0 X{} Y{}\nM3\nG2 X{} Y{} I{} J0\nM5\n", HOLE.0 + HOLE.2, HOLE.1, HOLE.0 + HOLE.2, HOLE.1, -HOLE.2);
    let (x, y, a) = SQ;
    s += &format!("G0 X{x} Y{y}\nM3\nG1 X{} Y{y}\nG1 X{} Y{}\nG1 X{x} Y{}\nG1 X{x} Y{y}\nM5\n", x + a, x + a, y + a, y + a);
    s + "M30\n"
}

/// MyMiniCAD .2d: vertices and edges (lines, arcs with a point on them).
pub fn minicad() -> String {
    let mut s = String::from("<document><elements>\n");
    // MyMiniCAD counts in 0.1 mm.
    let k = 1.0 / crate::minicad::UNIT;
    let v = |s: &mut String, n: &str, x: f64, y: f64| *s += &format!("<vertex name=\"{n}\" layer=\"0\" x=\"{}\" y=\"{}\"/>\n", x * k, y * k);
    let line = |s: &mut String, n: &str, a: &str, b: &str| *s += &format!("<edge name=\"{n}\" type=\"line\" layer=\"0\" v1=\"{a}\" v2=\"{b}\"/>\n");
    let arc = |s: &mut String, n: &str, a: &str, b: &str, c: (f64, f64), m: (f64, f64)| {
        *s += &format!(
            "<edge name=\"{n}\" type=\"arc\" layer=\"0\" v1=\"{a}\" v2=\"{b}\" arc_point=\"({}, {})\" center_point=\"({}, {})\" linear=\"false\"/>\n",
            m.0 * k, m.1 * k, c.0 * k, c.1 * k
        )
    };
    v(&mut s, "A", 0.0, 0.0);
    v(&mut s, "B", W, 0.0);
    v(&mut s, "C", W, H - R);
    v(&mut s, "D", W - R, H);
    v(&mut s, "E", 0.0, H);
    line(&mut s, "e1", "A", "B");
    line(&mut s, "e2", "B", "C");
    let m = std::f64::consts::FRAC_1_SQRT_2 * R;
    arc(&mut s, "e3", "C", "D", (W - R, H - R), (W - R + m, H - R + m));
    line(&mut s, "e4", "D", "E");
    line(&mut s, "e5", "E", "A");
    v(&mut s, "H", HOLE.0 + HOLE.2, HOLE.1);
    arc(&mut s, "h1", "H", "H", (HOLE.0, HOLE.1), (HOLE.0, HOLE.1 + HOLE.2));
    let (x, y, a) = SQ;
    for (n, px, py) in [("S1", x, y), ("S2", x + a, y), ("S3", x + a, y + a), ("S4", x, y + a)] {
        v(&mut s, n, px, py);
    }
    line(&mut s, "s1", "S1", "S2");
    line(&mut s, "s2", "S2", "S3");
    line(&mut s, "s3", "S3", "S4");
    line(&mut s, "s4", "S4", "S1");
    s + "</elements></document>\n"
}

/// (file name, contents) of every format.
pub fn all() -> Vec<(&'static str, String)> {
    vec![("test-plate.dxf", dxf()), ("test-plate.plt", plt()), ("test-plate.tap", tap()), ("test-plate.2d", minicad())]
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_core::geom::{weld, Polyline};

    /// Signed area (shoelace) of a closed polyline.
    fn area(p: &Polyline) -> f64 {
        let n = p.pts.len();
        (0..n).map(|k| {
            let (a, b) = (p.pts[k], p.pts[(k + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f64>()
            / 2.0
    }

    /// Every format comes in the same: three closed shapes, same sizes,
    /// same places, in millimetres.
    #[test]
    fn every_file_type_imports_the_same_plate() {
        let dir = std::env::temp_dir().join(format!("ng-testplate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The plate as drawn: outer less the corner, the hole, the square.
        let outer = W * H - R * R + std::f64::consts::PI * R * R / 4.0;
        let hole = std::f64::consts::PI * HOLE.2 * HOLE.2;
        let square = SQ.2 * SQ.2;
        let mut want = [outer, hole, square];
        want.sort_by(|a, b| b.total_cmp(a));
        for (name, text) in all() {
            let path = dir.join(name);
            std::fs::write(&path, &text).unwrap();
            if let Some(out) = std::env::var_os("NG_TESTPLATE_OUT") {
                std::fs::create_dir_all(&out).unwrap();
                std::fs::write(std::path::Path::new(&out).join(name), &text).unwrap();
            }
            let paths = weld(crate::import_file(&path).unwrap(), 0.01);
            assert_eq!(paths.len(), 3, "{name}: {} shapes", paths.len());
            assert!(paths.iter().all(|p| p.is_closed(0.01)), "{name}: all closed");
            let (lo, hi) = mp_core::geom::bounds(paths.iter().flat_map(|p| p.pts.iter().copied())).unwrap();
            for (got, exp) in [(lo.x, 0.0), (lo.y, 0.0), (hi.x, W), (hi.y, H)] {
                assert!((got - exp).abs() < 0.03, "{name}: bounds {lo:?} {hi:?}");
            }
            let mut areas: Vec<f64> = paths.iter().map(|p| area(p).abs()).collect();
            areas.sort_by(|a, b| b.total_cmp(a));
            for (g, w) in areas.iter().zip(want) {
                // Arcs come in as short lines at most 0.02 mm inside the curve.
                assert!((g - w).abs() / w < 0.005, "{name}: area {g:.2}, drawn {w:.2}");
            }
            // The hole in the same place in every file.
            let ring = paths.iter().find(|p| (area(p).abs() - hole).abs() / hole < 0.01).unwrap();
            let (rl, rh) = mp_core::geom::bounds(ring.pts.iter().copied()).unwrap();
            let c = ((rl.x + rh.x) / 2.0, (rl.y + rh.y) / 2.0);
            assert!((c.0 - HOLE.0).abs() < 0.03 && (c.1 - HOLE.1).abs() < 0.03, "{name}: hole at {c:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
