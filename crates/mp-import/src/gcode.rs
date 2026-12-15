//! G-code (.tap): G0/G1/G2/G3 (I/J centre form), G20/G21, G90/G91.
//! Paths split on rapids and on M3/M5/M300-style torch on/off. Z is ignored –
//! height comes from the cut parameters, as in MyPlasm.

use crate::{ImportError, ARC_TOL};
use mp_core::geom::{flatten_arc, Point, Polyline};

pub fn parse(text: &str) -> Result<Vec<Polyline>, ImportError> {
    let mut out = Vec::new();
    let mut cur: Vec<Point> = Vec::new();
    let mut pos = Point::default();
    let mut scale = 1.0;
    let mut absolute = true;
    let mut motion = 0u32;

    for raw in text.lines() {
        let line = strip_comments(raw);
        let words = words(&line);
        if words.is_empty() {
            continue;
        }
        let (mut x, mut y, mut i, mut j) = (None, None, 0.0, 0.0);
        let mut new_motion = None;
        for &(l, v) in &words {
            match l {
                'G' => match v as u32 {
                    0..=3 => new_motion = Some(v as u32),
                    20 => scale = 25.4,
                    21 => scale = 1.0,
                    90 => absolute = true,
                    91 => absolute = false,
                    _ => {}
                },
                'M' => {
                    let m = v as u32;
                    if matches!(m, 3 | 4 | 5 | 300 | 301 | 7 | 8 | 9) {
                        flush(&mut cur, &mut out, pos);
                    }
                }
                'X' => x = Some(v * scale),
                'Y' => y = Some(v * scale),
                'I' => i = v * scale,
                'J' => j = v * scale,
                _ => {}
            }
        }
        if let Some(m) = new_motion {
            motion = m;
        }
        if x.is_none() && y.is_none() {
            continue;
        }
        let target = if absolute {
            Point::new(x.unwrap_or(pos.x), y.unwrap_or(pos.y))
        } else {
            Point::new(pos.x + x.unwrap_or(0.0), pos.y + y.unwrap_or(0.0))
        };
        match motion {
            0 => flush(&mut cur, &mut out, target),
            1 => {
                if cur.is_empty() {
                    cur.push(pos);
                }
                cur.push(target);
            }
            2 | 3 => {
                if cur.is_empty() {
                    cur.push(pos);
                }
                let c = Point::new(pos.x + i, pos.y + j);
                let r = c.dist(pos);
                let a0 = (pos.y - c.y).atan2(pos.x - c.x);
                let a1 = (target.y - c.y).atan2(target.x - c.x);
                let mut sweep = a1 - a0;
                let tau = std::f64::consts::TAU;
                if motion == 3 {
                    if sweep <= 1e-9 { sweep += tau; }
                } else if sweep >= -1e-9 {
                    sweep -= tau;
                }
                let mut pts = flatten_arc(c, r, a0, sweep, ARC_TOL);
                if let Some(l) = pts.last_mut() {
                    *l = target;
                }
                cur.extend(pts);
            }
            _ => {}
        }
        pos = target;
    }
    flush(&mut cur, &mut out, pos);
    Ok(out)
}

fn flush(cur: &mut Vec<Point>, out: &mut Vec<Polyline>, _next: Point) {
    if cur.len() >= 2 {
        out.push(Polyline::new(std::mem::take(cur)));
    }
    cur.clear();
}

fn strip_comments(l: &str) -> String {
    let mut s = String::new();
    let mut depth = 0;
    for c in l.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            ';' if depth == 0 => break,
            _ if depth == 0 => s.push(c),
            _ => {}
        }
    }
    s
}

fn words(l: &str) -> Vec<(char, f64)> {
    let mut out = Vec::new();
    let cs: Vec<char> = l.chars().filter(|c| !c.is_whitespace()).collect();
    let mut k = 0;
    while k < cs.len() {
        let letter = cs[k].to_ascii_uppercase();
        k += 1;
        let st = k;
        while k < cs.len() && (cs[k].is_ascii_digit() || cs[k] == '.' || cs[k] == '-' || cs[k] == '+') {
            k += 1;
        }
        if letter.is_ascii_alphabetic() {
            if let Ok(v) = cs[st..k].iter().collect::<String>().parse::<f64>() {
                out.push((letter, v));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_then_cut_with_arc() {
        let g = "G21 G90\nG00 X0 Y0\nM3\nG01 X10 Y0\nG03 X10 Y10 I0 J5\nM5\nG00 X50 Y50\n";
        let p = parse(g).unwrap();
        assert_eq!(p.len(), 1);
        let last = p[0].pts.last().unwrap();
        assert!((last.x - 10.0).abs() < 1e-9 && (last.y - 10.0).abs() < 1e-9);
        let max_x = p[0].pts.iter().map(|q| q.x).fold(f64::MIN, f64::max);
        assert!((max_x - 15.0).abs() < 0.05); // CCW arc bulges to x=15
    }
}
