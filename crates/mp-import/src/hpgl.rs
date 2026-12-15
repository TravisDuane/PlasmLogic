//! HPGL (.plt): IN, SP, PU, PD, PA, PR, LT, CI. 40 plotter units = 1 mm.
//! Pens other than 1 are imported as marking paths (MyPlasm "Grav/Scriber").

use crate::{ImportError, ARC_TOL};
use mp_core::geom::{flatten_arc, PathKind, Point, Polyline};

const UNITS_PER_MM: f64 = 40.0;

pub fn parse(text: &str) -> Result<Vec<Polyline>, ImportError> {
    let mut out = Vec::new();
    let mut pos = Point::default();
    let mut down = false;
    let mut relative = false;
    let mut pen = 1u32;
    let mut cur: Vec<Point> = Vec::new();

    let flush = |cur: &mut Vec<Point>, out: &mut Vec<Polyline>, pen: u32| {
        if cur.len() >= 2 {
            let mut p = Polyline::new(std::mem::take(cur));
            p.layer = format!("Pen {pen}");
            if pen > 1 {
                p.kind = PathKind::Mark;
            }
            out.push(p);
        }
        cur.clear();
    };

    for cmd in text.split(|c| c == ';' || c == '\n' || c == '\r') {
        let cmd = cmd.trim();
        if cmd.len() < 2 {
            continue;
        }
        let (op, args) = cmd.split_at(2);
        let nums: Vec<f64> = args
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        match op.to_ascii_uppercase().as_str() {
            "PU" | "PD" | "PA" | "PR" => {
                match &op.to_ascii_uppercase()[..] {
                    "PU" => {
                        flush(&mut cur, &mut out, pen);
                        down = false;
                    }
                    "PD" => down = true,
                    "PA" => relative = false,
                    "PR" => relative = true,
                    _ => {}
                }
                for xy in nums.chunks(2).filter(|c| c.len() == 2) {
                    let p = Point::new(xy[0] / UNITS_PER_MM, xy[1] / UNITS_PER_MM);
                    pos = if relative { Point::new(pos.x + p.x, pos.y + p.y) } else { p };
                    if down {
                        if cur.is_empty() {
                            // the segment starts where the pen went down
                            cur.push(prev_or(&cur, pos));
                        }
                        cur.push(pos);
                    } else {
                        cur.clear();
                        cur.push(pos);
                    }
                }
                if !down {
                    cur.clear();
                    cur.push(pos);
                }
            }
            "SP" => {
                flush(&mut cur, &mut out, pen);
                pen = nums.first().copied().unwrap_or(1.0) as u32;
            }
            "CI" => {
                let r = nums.first().copied().unwrap_or(0.0) / UNITS_PER_MM;
                let mut pts = vec![Point::new(pos.x + r, pos.y)];
                pts.extend(flatten_arc(pos, r, 0.0, std::f64::consts::TAU, ARC_TOL));
                let mut p = Polyline::new(pts);
                p.layer = format!("Pen {pen}");
                out.push(p);
            }
            _ => {}
        }
    }
    flush(&mut cur, &mut out, pen);
    Ok(out)
}

fn prev_or(cur: &[Point], p: Point) -> Point {
    cur.last().copied().unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_from_pu_pd() {
        let p = parse("IN;SP1;PU0 0;PD400 0;PD400 400;PD0 400;PD0 0;PU;").unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].pts.len(), 5);
        assert!((p[0].length() - 40.0).abs() < 1e-9);
    }
}
