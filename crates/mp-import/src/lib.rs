//! File importers. Each returns flattened polylines in millimetres.
//! Add a format by adding a module and a branch in [`import_file`].

pub mod dxf;
pub mod gcode;
pub mod hpgl;
pub mod minicad;
pub mod testpattern;

use mp_core::Polyline;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported file type: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Parse(String),
}

/// Chord tolerance used when flattening arcs [mm].
pub const ARC_TOL: f64 = 0.02;

pub fn import_file(path: &Path) -> Result<Vec<Polyline>, ImportError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Files from Windows tools are often Latin-1; decode lossily.
    let bytes = std::fs::read(path)?;
    let text: String = bytes.iter().map(|&b| b as char).collect();
    match ext.as_str() {
        "dxf" => dxf::parse(&text),
        "plt" | "hpgl" | "hpg" => hpgl::parse(&text),
        "tap" | "nc" | "ngc" | "gcode" | "cnc" => gcode::parse(&text),
        "2d" => minicad::parse(&text),
        other => Err(ImportError::Unsupported(other.to_string())),
    }
}
