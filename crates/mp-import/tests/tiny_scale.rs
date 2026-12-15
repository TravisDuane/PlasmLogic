//! Typing a scale (e.g. "10" for 10 %) goes through 1 % first: every shipped
//! example must plan and build at tiny and huge scales without a panic.

use mp_core::cam::{self, CamOpts};
use mp_core::config::{CutParams, MachineConfig, SmallHoleMode};
use std::collections::HashMap;
use std::path::PathBuf;

#[test]
fn examples_survive_any_scale() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../MyPlasmCNC/example");
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    let m = MachineConfig::default();
    for e in rd.flatten() {
        let p = e.path();
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "dxf" | "plt" | "tap" | "2d") {
            continue;
        }
        let Ok(paths) = mp_import::import_file(&p) else { continue };
        for scale in [0.0001, 0.01, 0.02, 0.1, 1.0, 100.0] {
            for kerf in [true, false] {
                for mode in [SmallHoleMode::Cut, SmallHoleMode::Scribe, SmallHoleMode::Peck] {
                    let c = CutParams { small_hole_mode: mode, ..CutParams::default() };
                    let mut ps = paths.clone();
                    for q in &mut ps {
                        q.transform(|v| mp_core::Point::new(v.x * scale, v.y * scale));
                    }
                    let opts = CamOpts {
                        lead_in: c.lead_in,
                        lead_out: c.lead_out,
                        auto_direction: c.auto_direction,
                        kerf_offset: if kerf { m.kerf / 2.0 } else { 0.0 },
                    };
                    let name = format!("{} at {scale} kerf {kerf} {mode:?}", p.display());
                    let r = std::panic::catch_unwind(|| {
                        let planned = cam::plan(&ps, &HashMap::new(), &opts);
                        let mut planned = cam::small_holes(planned, &ps, c.small_hole_size, c.small_hole_mode, c.small_hole_round_only);
                        cam::flag_tight_holes(&mut planned, &ps, m.kerf);
                        let job = cam::to_job(&planned, c.run_on);
                        job.to_ops(&m, &c)
                    });
                    assert!(r.is_ok(), "panicked: {name}");
                }
            }
        }
    }
}
