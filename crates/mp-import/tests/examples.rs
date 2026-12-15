//! Imports every file shipped in MyPlasmCNC\example and checks it yields paths.
//! Skips silently if the original install isn't next to the workspace.

use std::path::PathBuf;

#[test]
fn shipped_examples_import() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../MyPlasmCNC/example");
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    let mut failures = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "dxf" | "plt" | "tap" | "2d") {
            continue;
        }
        match mp_import::import_file(&p) {
            Ok(paths) if !paths.is_empty() => {
                let pts: usize = paths.iter().map(|q| q.pts.len()).sum();
                let (lo, hi) = mp_core::geom::bounds(paths.iter().flat_map(|q| q.pts.iter().copied())).unwrap();
                println!(
                    "{:40} {:5} paths {:7} pts  {:8.1} x {:8.1} mm",
                    p.file_name().unwrap().to_string_lossy(),
                    paths.len(),
                    pts,
                    hi.x - lo.x,
                    hi.y - lo.y
                );
            }
            Ok(_) => failures.push(format!("{}: no paths", p.display())),
            Err(e) => failures.push(format!("{}: {e}", p.display())),
        }
    }
    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
}
