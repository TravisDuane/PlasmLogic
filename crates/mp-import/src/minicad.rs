//! MyMiniCAD `.2d` XML: `<vertex name x y>` + `<edge type v1 v2>`.
//! Edge types seen in samples: `line`, and `arc` (with `center_point` and an
//! `arc_point` lying on the arc, which fixes the direction).

use crate::{ImportError, ARC_TOL};
use mp_core::geom::{flatten_arc, weld, Point, Polyline};
use std::collections::HashMap;
use std::f64::consts::TAU;

/// One MyMiniCAD unit in mm. The files count in 0.1 mm whatever units`n/// says (that is only the display): MyPlasm's Rotary_80x80.2d is 3200 wide,
/// the 320 mm round an 80 x 80 tube; its grid of 100 is 10 mm.
pub const UNIT: f64 = 0.1;

pub fn parse(text: &str) -> Result<Vec<Polyline>, ImportError> {
    let mut verts: HashMap<String, Point> = HashMap::new();
    let mut edges = Vec::new();
    for tag in text.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap_or("");
        let name = tag.split_whitespace().next().unwrap_or("");
        match name {
            "vertex" => {
                let (Some(n), Some(x), Some(y)) = (attr(tag, "name"), attr(tag, "x"), attr(tag, "y")) else {
                    continue;
                };
                let p = Point::new(num(&x)? * UNIT, num(&y)? * UNIT);
                verts.insert(n, p);
            }
            "edge" => {
                if let (Some(v1), Some(v2)) = (attr(tag, "v1"), attr(tag, "v2")) {
                    edges.push(Edge {
                        ty: attr(tag, "type").unwrap_or_default(),
                        v1,
                        v2,
                        center: attr(tag, "center_point").as_deref().and_then(tuple),
                        through: attr(tag, "arc_point").as_deref().and_then(tuple),
                    });
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for e in edges {
        let (Some(&pa), Some(&pb)) = (verts.get(&e.v1), verts.get(&e.v2)) else { continue };
        match (e.ty.as_str(), e.center, e.through) {
            ("line", _, _) => out.push(Polyline::new(vec![pa, pb])),
            ("arc", Some(c), Some(m)) => {
                // Arc from v1 to v2 around `center_point`, passing through `arc_point`.
                let ang = |p: Point| (p.y - c.y).atan2(p.x - c.x);
                let norm = |a: f64| a.rem_euclid(TAU);
                let a0 = ang(pa);
                let mut ccw = norm(ang(pb) - a0);
                if ccw < 1e-9 {
                    ccw = TAU; // v1 == v2: full circle
                }
                let sweep = if norm(ang(m) - a0) <= ccw { ccw } else { ccw - TAU };
                let mut pts = vec![pa];
                pts.extend(flatten_arc(c, c.dist(pa), a0, sweep, ARC_TOL));
                if let Some(l) = pts.last_mut() {
                    *l = pb;
                }
                out.push(Polyline::new(pts));
            }
            _ => {}
        }
    }
    Ok(weld(out, 0.01))
}

struct Edge {
    ty: String,
    v1: String,
    v2: String,
    center: Option<Point>,
    through: Option<Point>,
}

/// Parses `"(x, y)"`.
fn tuple(s: &str) -> Option<Point> {
    let (x, y) = s.trim().trim_start_matches('(').trim_end_matches(')').split_once(',')?;
    Some(Point::new(x.trim().parse::<f64>().ok()? * UNIT, y.trim().parse::<f64>().ok()? * UNIT))
}

fn num(s: &str) -> Result<f64, ImportError> {
    s.parse().map_err(|_| ImportError::Parse(format!("bad number {s:?}")))
}

fn attr(tag: &str, key: &str) -> Option<String> {
    let pat = format!("{key}=");
    let i = tag.find(&format!(" {pat}"))? + 1 + pat.len();
    let q = tag[i..].chars().next()?;
    let rest = &tag[i + 1..];
    Some(rest[..rest.find(q)?].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_example() {
        let x = r#"<document><elements>
    <vertex name="V2" layer="0" x="-841.9864559819414" y="600.0"/>
    <vertex name="V3" layer="0" x="500.0" y="-100.0"/>
    <edge name="E2" type="line" layer="0" v1="V2" v2="V3"/></elements></document>"#;
        let p = parse(x).unwrap();
        assert_eq!(p.len(), 1);
        assert!(p[0].pts[1].dist(Point::new(50.0, -10.0)) < 1e-9);
    }

    #[test]
    fn arc_direction_follows_arc_point() {
        // Half circle radius 10 around origin from (10,0) to (-10,0) via (0,-10): clockwise.
        let x = r#"<vertex name="A" x="10" y="0"/><vertex name="B" x="-10" y="0"/>
<edge name="E" type="arc" v1="A" v2="B" arc_point="(0.0, -10.0)" center_point="(0.0, 0.0)" linear="false"/>"#;
        let p = parse(x).unwrap();
        let min_y = p[0].pts.iter().map(|q| q.y).fold(f64::MAX, f64::min);
        assert!((min_y + 1.0).abs() < 0.05, "min_y = {min_y}");
        assert!(p[0].pts.iter().all(|q| q.y <= 1e-9));
    }
}
