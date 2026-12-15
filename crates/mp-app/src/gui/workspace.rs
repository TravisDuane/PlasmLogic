//! The workspace: the parts on the sheet (drawings, where they sit, scale,
//! turns, groups, picked pierce points, ignored paths) and the layer
//! choices. Saved by hand ("Save workspace…", a .mpw file) and by itself as
//! the last job, which comes back when PlasmLogic starts again.

use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct SavedPart {
    name: String,
    path: String,
    raw: Vec<Polyline>,
    layers: Vec<String>,
    edits: Vec<(usize, PathEdit)>,
    scale: f64,
    #[serde(default = "one")]
    stretch: f64,
    rotate: f64,
    mirror: bool,
    anchor: Anchor,
    place: Point,
    group: Option<u32>,
}

fn one() -> f64 {
    1.0
}

#[derive(Serialize, Deserialize)]
struct Workspace {
    version: u32,
    parts: Vec<SavedPart>,
    layer_use: Vec<(String, LayerUse)>,
    path_range: String,
    /// The cut settings when it was saved (used by "Open workspace…").
    params: Option<CutParams>,
    /// Material outline marked with M (machine mm).
    #[serde(default)]
    material: Vec<Point>,
}

impl App {
    fn last_job_path(&self) -> PathBuf {
        self.cfg_path.parent().map_or_else(|| PathBuf::from("last_job.mpw"), |d| d.join("last_job.mpw"))
    }

    fn workspace_text(&self) -> Result<String, String> {
        let ws = Workspace {
            version: 1,
            parts: self
                .parts
                .iter()
                .map(|p| {
                    let mut edits: Vec<(usize, PathEdit)> = p.edits.iter().map(|(k, e)| (*k, *e)).collect();
                    edits.sort_by_key(|e| e.0);
                    SavedPart {
                        name: p.name.clone(),
                        path: p.path.display().to_string(),
                        raw: p.raw.clone(),
                        layers: p.layers.clone(),
                        edits,
                        scale: p.scale,
                        stretch: p.stretch,
                        rotate: p.rotate,
                        mirror: p.mirror,
                        anchor: p.anchor,
                        place: p.place,
                        group: p.group,
                    }
                })
                .collect(),
            layer_use: {
                let mut v: Vec<(String, LayerUse)> = self.layer_use.iter().map(|(k, u)| (k.clone(), *u)).collect();
                v.sort_by(|a, b| a.0.cmp(&b.0));
                v
            },
            path_range: self.path_range.clone(),
            params: Some(self.params.clone()),
            material: self.material_pts.clone(),
        };
        toml::to_string(&ws).map_err(|e| e.to_string())
    }

    /// Put the parts of a workspace file on the sheet (replacing what is there).
    fn load_workspace(&mut self, path: &Path, with_params: bool) -> Result<usize, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let ws: Workspace = toml::from_str(&text).map_err(|e| e.to_string())?;
        self.parts = ws
            .parts
            .into_iter()
            .map(|s| Part {
                name: s.name,
                path: PathBuf::from(s.path),
                raw: s.raw,
                layers: s.layers,
                edits: s.edits.into_iter().collect(),
                scale: s.scale,
                stretch: if s.stretch > 0.0 { s.stretch } else { 1.0 },
                rotate: s.rotate,
                mirror: s.mirror,
                anchor: s.anchor,
                place: s.place,
                shift: Point::default(),
                bbox: Default::default(),
                group: s.group,
            })
            .collect();
        self.layer_use = ws.layer_use.into_iter().collect();
        self.path_range = ws.path_range;
        self.material_pts = ws.material;
        if with_params {
            if let Some(p) = ws.params {
                self.params = p;
            }
        }
        self.sel = 0;
        self.picked.clear();
        self.start_path = 0;
        self.undo.clear();
        self.redo.clear();
        self.rebuild_job();
        self.view.needs_fit = true;
        self.saved_ws = self.workspace_text().ok();
        Ok(self.parts.len())
    }

    /// At start-up: the job that was on the sheet when PlasmLogic closed.
    pub(super) fn restore_last_job(&mut self) {
        let p = self.last_job_path();
        if p.is_file() {
            match self.load_workspace(&p, false) {
                Ok(0) => {}
                Ok(n) => self.toast(format!("Last job back on the sheet ({n} part{})", if n == 1 { "" } else { "s" })),
                Err(e) => self.toast(format!("Could not bring back the last job: {e}")),
            }
        }
    }

    /// Keep the last job up to date (when something changed and the mouse
    /// is let go), so it comes back next time.
    pub(super) fn remember_last_job(&mut self, ctx: &egui::Context, now: bool) {
        if !now && (ctx.input(|i| i.pointer.any_down()) || self.ws_checked.elapsed() < Duration::from_secs(2)) {
            return;
        }
        self.ws_checked = Instant::now();
        let Ok(text) = self.workspace_text() else { return };
        if self.saved_ws.as_deref() == Some(text.as_str()) {
            return;
        }
        let path = self.last_job_path();
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::write(&path, &text).is_ok() {
            self.saved_ws = Some(text);
        }
    }

    pub(super) fn save_workspace_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("PlasmLogic workspace", &["mpw"]).set_file_name("workspace.mpw").save_file() else { return };
        match self.workspace_text().and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
            Ok(()) => self.toast(format!("Workspace saved: {}", path.display())),
            Err(e) => self.toast(format!("Could not save the workspace: {e}")),
        }
    }

    pub(super) fn open_workspace_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("PlasmLogic workspace", &["mpw"]).pick_file() else { return };
        if !self.parts.is_empty() {
            self.snapshot();
        }
        match self.load_workspace(&path, true) {
            Ok(n) => self.toast(format!("Workspace opened: {n} part{}", if n == 1 { "" } else { "s" })),
            Err(e) => self.toast(format!("Could not open the workspace: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_round_trip_keeps_parts() {
        let s = SavedPart {
            name: "a".into(),
            path: "C:\\x\\a.dxf".into(),
            raw: vec![Polyline::new(vec![Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 5.0), Point::new(0.0, 0.0)])],
            layers: vec![String::new()],
            edits: vec![(0, PathEdit { start: Some(Point::new(1.0, 0.0)), flip_side: false, skip: true })],
            scale: 2.0,
            stretch: 1.5,
            rotate: 90.0,
            mirror: true,
            anchor: Anchor::Grid(1, 2),
            place: Point::new(100.0, 200.0),
            group: Some(3),
        };
        let ws = Workspace { version: 1, parts: vec![s], layer_use: vec![("L1".into(), LayerUse::Mark)], path_range: "1-3".into(), params: None, material: vec![Point::new(1.0, 2.0)] };
        let text = toml::to_string(&ws).unwrap();
        let back: Workspace = toml::from_str(&text).unwrap();
        let p = &back.parts[0];
        assert_eq!((p.scale, p.stretch, p.rotate, p.mirror, p.anchor, p.place, p.group), (2.0, 1.5, 90.0, true, Anchor::Grid(1, 2), Point::new(100.0, 200.0), Some(3)));
        assert_eq!(p.edits, ws.parts[0].edits);
        assert_eq!(p.raw, ws.parts[0].raw);
        assert_eq!(back.layer_use, ws.layer_use);
        assert_eq!(back.path_range, "1-3");
    }
}
