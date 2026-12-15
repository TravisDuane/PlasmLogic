//! The PlasmLogic logo, drawn in code (no image files needed): a dark steel
//! tile with a part being cut out – a bright kerf ring, nearly closed – and
//! the torch's hot spark where the cut is, throwing sparks.
//! Used for the window / taskbar icon, Settings → Software, and (written out
//! by a test) the .ico and .png-free .svg in the dist folder.

use std::f32::consts::{PI, TAU};

/// Where the cut has got to: the ring is cut from here round to here.
const GAP_START: f32 = -0.35 * PI; // just above "3 o'clock", anticlockwise
const SWEEP: f32 = 1.72 * PI;

/// RGBA pixels (straight alpha), `size` × `size`.
pub fn rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    let c = (s * 0.47, s * 0.53); // ring centre
    let r = s * 0.27; // ring radius
    let kerf = (s * 0.045).max(1.2);
    let a_end = GAP_START + SWEEP;
    let spark = (c.0 + r * a_end.cos(), c.1 - r * a_end.sin());
    let corner = s * 0.2;
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // Rounded tile, anti-aliased edge.
            let dx = (corner - px).max(px - (s - corner)).max(0.0);
            let dy = (corner - py).max(py - (s - corner)).max(0.0);
            let edge = corner - (dx * dx + dy * dy).sqrt();
            let alpha = edge.clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            // Steel: dark, lighter towards the top left, faint brushed lines.
            let t = (px + py) / (2.0 * s);
            let brush = ((py * 0.9).sin() * 0.5 + 0.5) * 0.025;
            let mut col = [0.16 - 0.07 * t + brush, 0.18 - 0.08 * t + brush, 0.21 - 0.09 * t + brush];
            // The kerf ring, cut so far (from GAP_START anticlockwise by SWEEP).
            let (vx, vy) = (px - c.0, c.1 - py);
            let d = (vx * vx + vy * vy).sqrt();
            let ang = vy.atan2(vx);
            // Distance to the cut so far (the arc, with round ends).
            let along = (ang - GAP_START).rem_euclid(TAU);
            let end = |a: f32| {
                let (ex, ey) = (c.0 + r * a.cos(), c.1 - r * a.sin());
                ((px - ex).powi(2) + (py - ey).powi(2)).sqrt()
            };
            let (dist, pos) = if along <= SWEEP {
                ((d - r).abs(), along)
            } else if end(GAP_START) < end(a_end) {
                (end(GAP_START), 0.0)
            } else {
                (end(a_end), SWEEP)
            };
            let k = (1.0 - (dist - kerf * 0.5).max(0.0) / 1.2).clamp(0.0, 1.0);
            // Hotter (orange) near the spark, cooling to steel blue-white.
            let heat = (1.0 - (SWEEP - pos) / 1.4).clamp(0.0, 1.0);
            let ring = mix([0.55, 0.85, 1.0], [1.0, 0.55, 0.12], heat);
            col = mix(col, ring, k);
            // A soft glow either side of the kerf.
            let g = (-(dist / (kerf * 2.2)).powi(2)).exp() * 0.25;
            col = add(col, scale(ring, g));
            // The spark: white core, orange glow.
            let (sx, sy) = (px - spark.0, py - spark.1);
            let ds = (sx * sx + sy * sy).sqrt();
            let glow = (-(ds / (s * 0.11)).powi(2)).exp();
            col = add(col, scale([1.0, 0.5, 0.08], glow * 0.9));
            let core = (-(ds / (s * 0.035)).powi(2)).exp();
            col = mix(col, [1.0, 0.97, 0.85], core);
            // Sparks thrown out and down from the cut.
            for (i, len) in [0.30f32, 0.22, 0.26, 0.17].iter().enumerate() {
                let a = a_end - 0.9 + i as f32 * 0.55;
                let dir = (a.cos(), -a.sin());
                let along = sx * dir.0 + sy * dir.1;
                let across = (sx * dir.1 - sy * dir.0).abs();
                let l = len * s;
                if along > s * 0.05 && along < l {
                    let w = (1.0 - across / (s * 0.012).max(0.7)).clamp(0.0, 1.0) * (1.0 - along / l);
                    col = add(col, scale([1.0, 0.75, 0.3], w));
                }
            }
            let o = ((y * size + x) * 4) as usize;
            for k in 0..3 {
                out[o + k] = (col[k].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            out[o + 3] = (alpha * 255.0) as u8;
        }
    }
    out
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// The window / taskbar icon.
pub fn icon() -> eframe::egui::IconData {
    eframe::egui::IconData { rgba: rgba(256), width: 256, height: 256 }
}

/// A Windows .ico with 16, 32, 48 and 256 px images (32-bit BMP inside).
#[cfg_attr(not(test), allow(dead_code))]
pub fn ico() -> Vec<u8> {
    let sizes = [16u32, 32, 48, 256];
    let images: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&n| {
            let px = rgba(n);
            let mut b = Vec::new();
            // BITMAPINFOHEADER (height doubled: colour + mask).
            for v in [40u32, n, n * 2] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(&1u16.to_le_bytes());
            b.extend_from_slice(&32u16.to_le_bytes());
            b.extend_from_slice(&[0u8; 24]);
            // Bottom-up BGRA rows.
            for y in (0..n).rev() {
                for x in 0..n {
                    let o = ((y * n + x) * 4) as usize;
                    b.extend_from_slice(&[px[o + 2], px[o + 1], px[o], px[o + 3]]);
                }
            }
            // AND mask (all 0: alpha decides), rows padded to 4 bytes.
            let row = n.div_ceil(32) * 4;
            b.extend(std::iter::repeat_n(0u8, (row * n) as usize));
            b
        })
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (n, img) in sizes.iter().zip(&images) {
        let d = if *n >= 256 { 0 } else { *n as u8 };
        out.extend_from_slice(&[d, d, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        out.extend(img);
    }
    out
}

/// The logo as SVG (same design), for documents and the web.
#[cfg_attr(not(test), allow(dead_code))]
pub fn svg() -> String {
    let (cx, cy, r) = (47.0f32, 53.0f32, 27.0f32);
    let p = |a: f32| (cx + r * a.cos(), cy - r * a.sin());
    let (x0, y0) = p(GAP_START);
    let a_end = GAP_START + SWEEP;
    let (x1, y1) = p(a_end);
    let sparks: String = [0.30f32, 0.22, 0.26, 0.17]
        .iter()
        .enumerate()
        .map(|(i, len)| {
            let a = a_end - 0.9 + i as f32 * 0.55;
            let (ax, ay) = (x1 + 5.0 * a.cos(), y1 - 5.0 * a.sin());
            let (bx, by) = (x1 + len * 100.0 * a.cos(), y1 - len * 100.0 * a.sin());
            format!("<line x1=\"{ax:.1}\" y1=\"{ay:.1}\" x2=\"{bx:.1}\" y2=\"{by:.1}\" stroke=\"url(#spark)\" stroke-width=\"1.4\" stroke-linecap=\"round\"/>")
        })
        .collect();
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="512" height="512">
  <defs>
    <linearGradient id="steel" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#2a2f36"/><stop offset="1" stop-color="#14171b"/>
    </linearGradient>
    <linearGradient id="kerf" gradientUnits="userSpaceOnUse" x1="{x0:.1}" y1="{y0:.1}" x2="{x1:.1}" y2="{y1:.1}">
      <stop offset="0" stop-color="#8cd9ff"/><stop offset="0.75" stop-color="#bfe9ff"/><stop offset="1" stop-color="#ff8c1f"/>
    </linearGradient>
    <radialGradient id="glow"><stop offset="0" stop-color="#fff6d8"/><stop offset="0.25" stop-color="#ffb347"/><stop offset="1" stop-color="#ff7a00" stop-opacity="0"/></radialGradient>
    <linearGradient id="spark"><stop offset="0" stop-color="#ffd27a"/><stop offset="1" stop-color="#ffd27a" stop-opacity="0"/></linearGradient>
  </defs>
  <rect width="100" height="100" rx="20" fill="url(#steel)"/>
  <path d="M {x0:.1} {y0:.1} A {r} {r} 0 1 0 {x1:.1} {y1:.1}" fill="none" stroke="url(#kerf)" stroke-width="4.5" stroke-linecap="round"/>
  {sparks}
  <circle cx="{x1:.1}" cy="{y1:.1}" r="11" fill="url(#glow)"/>
</svg>
"##
    )
}

#[cfg(test)]
mod tests {
    /// `NG_LOGO_OUT=<folder> cargo test -p mp-app logo` writes the files.
    #[test]
    fn logo_files() {
        let ico = super::ico();
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        assert!(super::svg().contains("<svg"));
        let px = super::rgba(64);
        assert_eq!(px[3], 0, "rounded corner is see-through");
        assert_eq!(px[(32 * 64 + 32) * 4 + 3], 255, "middle is solid");
        if let Some(dir) = std::env::var_os("NG_LOGO_OUT") {
            let d = std::path::Path::new(&dir);
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("PlasmLogic.ico"), ico).unwrap();
            std::fs::write(d.join("PlasmLogic logo.svg"), super::svg()).unwrap();
            std::fs::write(d.join("logo512.rgba"), super::rgba(512)).unwrap();
        }
    }
}
