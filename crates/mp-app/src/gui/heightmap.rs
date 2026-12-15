//! Height map: touch off the plate on a grid (like a 3D printer's bed mesh),
//! show it (live while probing), and let jobs follow it in place of torch
//! height control. Its own side card ("Height map") and a bigger window.

use super::{data_dir, theme, App};
use crate::machine::{Cmd, RunState};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke, Vec2};
use mp_core::geom::{bounds, Point};
use mp_core::heightmap::{grid_area, HeightMap, MapArea, Patch};
use mp_core::Op;

/// A grid being probed: the plan (no heights yet), and whether the run has
/// started yet.
#[derive(Clone)]
pub struct MapRun {
    plan: HeightMap,
    started: bool,
}

/// Colour for a height `d` [mm] from the average, `span` = the largest.
pub fn dev_color(d: f64, span: f64) -> Color32 {
    let t = (d / span.max(0.2)).clamp(-1.0, 1.0) as f32;
    let (lo, mid, hi) = (Color32::from_rgb(70, 130, 230), Color32::from_rgb(120, 190, 120), Color32::from_rgb(230, 90, 60));
    if t < 0.0 { mid.lerp_to_gamma(lo, -t) } else { mid.lerp_to_gamma(hi, t) }
}

/// Points to draw: XY and height (None = not probed yet), and the average.
pub struct MapDots {
    pub pts: Vec<(Point, Option<f64>)>,
    pub mean: f64,
    pub span: f64,
    /// Area of each grid.
    pub boxes: Vec<(Point, Point)>,
    pub live: bool,
}

impl App {
    fn hmap_path() -> std::path::PathBuf {
        data_dir().join("heightmap.toml")
    }

    /// The map saved last time (kept until cleared or probed again).
    pub(super) fn load_hmap() -> Option<HeightMap> {
        let text = std::fs::read_to_string(Self::hmap_path()).ok()?;
        toml::from_str::<HeightMap>(&text).ok().filter(|m| !m.patches.is_empty())
    }

    fn save_hmap(&mut self) {
        let path = Self::hmap_path();
        let res = match &self.hmap {
            Some(m) => match toml::to_string(m) {
                Ok(t) => mp_core::config::write_safely(&path, &t),
                Err(e) => Err(std::io::Error::other(e)),
            },
            None => std::fs::remove_file(&path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        };
        if let Err(e) = res {
            self.toast(format!("Height map not saved: {e}"));
        }
    }

    /// Hand the map to the machine (None when not followed).
    fn send_hmap(&mut self) {
        let m = if self.cfg.height_map.follow && self.cfg.height_map.enabled { self.hmap.clone() } else { None };
        self.machine.send(Cmd::HeightMap(m));
        self.hmap_sent = true;
    }

    /// Box of the job's cuts (machine XY).
    fn job_box(&self) -> Option<(Point, Point)> {
        let ops = self.machine_ops();
        bounds(ops.iter().filter_map(|o| match *o {
            Op::Cut { to, .. } => Some(to),
            _ => None,
        }))
    }

    /// Each part's box (machine XY).
    fn part_boxes(&self) -> Vec<(Point, Point)> {
        let [ox, oy, _] = self.work_offset;
        self.parts.iter().map(|p| (Point::new(p.bbox.0.x + ox, p.bbox.0.y + oy), Point::new(p.bbox.1.x + ox, p.bbox.1.y + oy))).collect()
    }

    /// The grids to probe for the settings now (None: nothing to probe).
    fn hmap_plan(&self) -> Option<HeightMap> {
        let c = &self.cfg.height_map;
        let (nx, ny) = (c.nx.clamp(2, 15), c.ny.clamp(2, 15));
        let patches = match c.area {
            MapArea::Bed => {
                let (w, h) = self.cfg.bed();
                let lo = Point::new(self.cfg.x.soft_min, self.cfg.y.soft_min);
                let (lo, hi) = grid_area(lo, Point::new(lo.x + w, lo.y + h), c.edge);
                vec![Patch::new(lo, hi, nx, ny)]
            }
            MapArea::Job => {
                let (lo, hi) = self.job_box()?;
                let (lo, hi) = grid_area(lo, hi, c.edge);
                vec![Patch::new(lo, hi, nx, ny)]
            }
            MapArea::Parts => self
                .part_boxes()
                .into_iter()
                .map(|(lo, hi)| {
                    let (lo, hi) = grid_area(lo, hi, c.edge);
                    Patch::for_part(lo, hi, nx, ny)
                })
                .collect(),
        };
        if patches.is_empty() {
            return None;
        }
        Some(HeightMap::plan(patches, Point::new(self.st.pos[0], self.st.pos[1])))
    }

    /// Touch off on the grid(s). The torch goes to each point at travel
    /// height and probes down; the first one starts slowly from where the
    /// torch is.
    pub fn probe_grid(&mut self) {
        if self.cfg.thc.active() {
            self.toast("THC is on: turn it off to use the height map");
            return;
        }
        let s = &self.cfg.sensing;
        let own = self.cfg.height_map.sense != mp_core::heightmap::MapSense::Machine;
        if !own && !s.ohmic && !s.floating_switch && !self.offline() {
            self.toast("Turn on ohmic or floating-head sensing first (Settings → Functions)");
            return;
        }
        let Some(plan) = self.hmap_plan() else {
            self.toast("Open a job first, or pick Whole bed");
            return;
        };
        let work_z = if self.offline() { self.work_offset[2] } else { self.st.pos[2] - s.detection_height };
        let travel = work_z + self.params.floating_height;
        let feed = self.cfg.z.jog_speed;
        let hm = &self.cfg.height_map;
        // Between points: the retract above the plate just found (heights
        // follow the last touch).
        let lift = work_z + hm.retract.max(0.5);
        // First the middle of the area: that touch is the material height
        // (work Z 0). Then the grid. (Each point's touches are made by the
        // probe itself, Settings → Height map → Touches a point.)
        let (lo, hi) = plan.patches.iter().fold((Point::new(f64::INFINITY, f64::INFINITY), Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY)), |(a, b), p| {
            (Point::new(a.x.min(p.lo.x), a.y.min(p.lo.y)), Point::new(b.x.max(p.hi.x), b.y.max(p.hi.y)))
        });
        let centre = Point::new((lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0);
        let mut ops = vec![Op::ZAtLeast { height: travel, feed }, Op::Rapid(centre), Op::ProbeMaterial];
        for (_, _, p) in plan.order() {
            ops.push(Op::ZAtLeast { height: lift, feed });
            ops.push(Op::Rapid(p));
            ops.push(Op::ProbeMaterial);
        }
        ops.push(Op::ZAtLeast { height: travel, feed });
        self.hmap_run = Some(MapRun { plan, started: false });
        self.run_is_job = false;
        self.machine.send(Cmd::Run { ops, start_at: 0, work_z, label: "Height map".into() });
    }

    /// Throw the height map away.
    pub fn clear_hmap(&mut self) {
        self.hmap = None;
        self.save_hmap();
        self.send_hmap();
        self.toast("Height map removed");
    }

    /// Each frame: first hand-over of the map, and the probe run's result.
    pub(super) fn hmap_tick(&mut self) {
        if !self.hmap_sent {
            self.send_hmap();
        }
        let Some(r) = &mut self.hmap_run else { return };
        if self.st.run != RunState::Idle {
            r.started = true;
            return;
        }
        if !r.started {
            return;
        }
        let plan = r.plan.clone();
        self.hmap_run = None;
        let want = plan.count();
        let pts = &self.st.probe_pts;
        // The first touch (the middle) is the material height.
        let grid = if pts.len() > 1 { &pts[1..] } else { &pts[..0] };
        match plan.fill(grid) {
            Some(mut m) => {
                m.made = crate::crash::stamp();
                self.work_offset[2] = pts[0][2];
                let spread = m.max() - m.min();
                self.hmap = Some(m);
                self.save_hmap();
                self.send_hmap();
                self.toast(format!("Height map done: {} {} from lowest to highest. Material height (work Z 0) from the middle.", self.fmt_len(spread), self.unit()));
            }
            None => self.toast(format!("Height map not finished ({} of {want} points): the old map is kept", self.st.probe_pts.len().saturating_sub(1).min(want))),
        }
    }

    /// Why a job can't start with the height map (None: it can). Every cut
    /// (and mark, if marks follow) must lie on the map.
    pub(super) fn hmap_blocks(&self) -> Option<String> {
        let c = &self.cfg.height_map;
        // THC on: the map isn't used, so it can't block a job.
        if !c.enabled || !c.follow || self.cfg.thc.active() {
            return None;
        }
        let m = self.hmap.as_ref()?;
        let j = self.job.as_ref()?;
        let [ox, oy, _] = self.work_offset;
        let slack = c.reach.max(1.0);
        let missed = j
            .job
            .paths
            .iter()
            .filter(|p| match p.kind {
                mp_core::geom::PathKind::Mark => c.scribe_follow,
                mp_core::geom::PathKind::Pen => c.marker_follow,
                _ => true,
            })
            .filter(|p| p.pts.iter().any(|q| !m.covers(Point::new(q.x + ox, q.y + oy), slack)))
            .count();
        (missed > 0).then(|| format!("Height map doesn't cover {missed} path(s): probe it again (Height map card), or untick Follow"))
    }

    /// What to draw: the probe run live, else the map.
    pub fn hmap_dots(&self) -> Option<MapDots> {
        let (pts, boxes, live) = match &self.hmap_run {
            Some(r) => {
                let found = &self.st.probe_pts;
                let pts: Vec<(Point, Option<f64>)> =
                    r.plan.order().iter().enumerate().map(|(i, (_, _, p))| (*p, if r.started { found.get(i + 1).map(|f| f[2]) } else { None })).collect();
                (pts, r.plan.patches.iter().map(|p| (p.lo, p.hi)).collect(), true)
            }
            None => {
                let m = self.hmap.as_ref()?;
                (m.points(), m.patches.iter().map(|p| (p.lo, p.hi)).collect(), false)
            }
        };
        let zs: Vec<f64> = pts.iter().filter_map(|p| p.1).collect();
        let mean = if zs.is_empty() { 0.0 } else { zs.iter().sum::<f64>() / zs.len() as f64 };
        let span = zs.iter().map(|z| (z - mean).abs()).fold(0.0, f64::max);
        Some(MapDots { pts, mean, span, boxes, live })
    }

    /// Height from the average, signed, in the display unit.
    pub fn fmt_dev(&self, d: f64) -> String {
        if self.cfg.imperial_display { format!("{:+.3}", d / 25.4) } else { format!("{:+.1}", d) }
    }

    /// Side card "Height map".
    pub(super) fn hmap_card(&mut self, ui: &mut egui::Ui) {
        let (_, bg) = theme::card_bg(ui, "map", "Height map", |ui| self.hmap_controls(ui, false));
        bg.context_menu(|ui| {
            if ui.button("Bigger view…").clicked() {
                self.hmap_open = true;
                ui.close();
            }
        });
    }

    pub(super) fn hmap_window(&mut self, ctx: &egui::Context) {
        if !self.hmap_open || !self.cfg.height_map.enabled {
            return;
        }
        let mut open = true;
        egui::Window::new("Height map").open(&mut open).resizable(false).collapsible(false).default_width(380.0).show(ctx, |ui| self.hmap_controls(ui, true));
        if !open {
            self.hmap_open = false;
        }
    }

    /// Settings, Probe button, the map and its switches (card or window).
    fn hmap_controls(&mut self, ui: &mut egui::Ui, big: bool) {
        let busy = self.busy();
        let running = self.hmap_run.is_some();
        let mut c = self.cfg.height_map.clone();
        // Status line.
        let status = if let Some(r) = &self.hmap_run {
            let n = if r.started { self.st.probe_pts.len().saturating_sub(1) } else { 0 };
            RichText::new(format!("Probing: {n} of {} points", r.plan.count())).color(theme::ACCENT())
        } else if let Some(m) = &self.hmap {
            let t = format!(
                "{} points, spread {} {}{}",
                m.count(),
                self.fmt_len(m.max() - m.min()),
                self.unit(),
                if c.follow { "" } else { " (not followed)" }
            );
            RichText::new(t).color(if c.follow { theme::OK() } else { theme::MUTED() })
        } else {
            RichText::new("No map yet").color(theme::MUTED())
        };
        ui.label(status);
        if let Some(e) = (!running).then(|| self.hmap_blocks()).flatten() {
            ui.label(RichText::new(format!("⚠ {e}")).small().color(theme::WARN()));
        }
        ui.horizontal(|ui| {
            let plan = self.hmap_plan();
            let tip = format!(
                "Jog the torch over the plate, a little above it, first. The first point is found slowly from there; \
                 the rest start {} {} above the last one. Uses {}.",
                self.fmt_len(self.cfg.sensing.detection_height),
                self.unit(),
                if self.cfg.sensing.floating_switch { "the floating head" } else { "ohmic sensing" }
            );
            let label = match &plan {
                Some(p) => format!("Probe {} points", p.count()),
                None => "Probe".into(),
            };
            if running {
                if ui.button(super::i18n::t("Stop probing")).clicked() {
                    self.machine.send(Cmd::Stop);
                }
            } else if ui
                .add_enabled(!busy && plan.is_some() && !self.cfg.thc.active(), egui::Button::new(RichText::new(label).strong()).min_size(Vec2::new(0.0, 26.0)))
                .on_hover_text(tip)
                .on_disabled_hover_text(if self.cfg.thc.active() { "THC is on: turn it off to use the height map" } else { "Open a job, or pick Whole bed" })
                .clicked()
            {
                self.probe_grid();
            }
            if !big && ui.small_button("Options").on_hover_text("The map bigger, with all its options").clicked() {
                self.hmap_open = true;
            }
        });
        // The map (live while probing).
        if let Some(d) = self.hmap_dots() {
            self.hmap_view(ui, &d, if big { 300.0 } else { 120.0 });
            if big && !d.live {
                if let Some(m) = &self.hmap {
                    ui.label(format!(
                        "Lowest {}, highest {} from the average",
                        self.fmt_dev(m.min() - m.mean()),
                        self.fmt_dev(m.max() - m.mean())
                    ));
                    ui.label(RichText::new(format!("Made {} UTC", m.made)).small().color(theme::MUTED()));
                }
            }
        }
        ui.checkbox(&mut c.follow, super::i18n::t("Follow while cutting"))
            .on_hover_text("The torch rises and falls with the plate as it cuts. A job won't start unless the map covers it. Turn THC off while you use it.");
        if self.cfg.thc.active() {
            ui.label(RichText::new("THC is on: the height map isn't used. Turn THC off to probe or follow it.").small().color(theme::WARN()));
        }
        egui::CollapsingHeader::new("Grid").id_salt(("hmap.grid", big)).default_open(big).show(ui, |ui| {
            egui::Grid::new(("hmap.cfg", big)).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Area");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut c.area, MapArea::Job, "Job").on_hover_text("One grid over all the job's cuts");
                    ui.selectable_value(&mut c.area, MapArea::Parts, "Each part").on_hover_text("A grid on each part; small parts get fewer points, down to one");
                    ui.selectable_value(&mut c.area, MapArea::Bed, "Bed").on_hover_text("The whole bed");
                });
                ui.end_row();
                ui.label("Points");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut c.nx).range(2..=15));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut c.ny).range(2..=15));
                })
                .response
                .on_hover_text("Across × along (each part: at most this many)");
                ui.end_row();
                ui.label("Edge gap").on_hover_text("Points stay this far in from the edge");
                let k = if self.cfg.imperial_display { 25.4 } else { 1.0 };
                let mut e = c.edge / k;
                if ui.add(egui::DragValue::new(&mut e).range(0.0..=200.0 / k).speed(0.5 / k).suffix(format!(" {}", self.unit()))).changed() {
                    c.edge = e * k;
                }
                ui.end_row();
                ui.label("Show on sheet");
                ui.checkbox(&mut c.show, "");
                ui.end_row();
            });
            if self.hmap.is_some() && ui.add_enabled(!busy, egui::Button::new(super::i18n::t("Clear map"))).clicked() {
                self.clear_hmap();
            }
        });
        if c != self.cfg.height_map {
            let follow_changed = c.follow != self.cfg.height_map.follow;
            self.cfg.height_map = c;
            self.save_cfg();
            if follow_changed {
                self.send_hmap();
            }
        }
    }

    /// The map as coloured cells with each point's height (dots only while
    /// probing: grey until touched off).
    fn hmap_view(&self, ui: &mut egui::Ui, d: &MapDots, max_h: f32) {
        let Some((lo, hi)) = bounds(d.boxes.iter().flat_map(|b| [b.0, b.1])) else { return };
        let (w, h) = ((hi.x - lo.x).max(1.0), (hi.y - lo.y).max(1.0));
        let width = ui.available_width().clamp(150.0, 420.0);
        let height = (width * (h / w) as f32).clamp(60.0, max_h);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 4.0, theme::BED());
        let inner = rect.shrink(14.0);
        // Same mm scale both ways.
        let s = (inner.width() / w as f32).min(inner.height() / h as f32);
        let c = inner.center();
        let to = |x: f64, y: f64| egui::pos2(c.x + ((x - (lo.x + hi.x) / 2.0) as f32) * s, c.y - ((y - (lo.y + hi.y) / 2.0) as f32) * s);
        if !d.live {
            if let Some(m) = &self.hmap {
                for g in &m.patches {
                    let n = 16;
                    let (gw, gh) = (g.hi.x - g.lo.x, g.hi.y - g.lo.y);
                    for i in 0..n {
                        for j in 0..n {
                            let (x0, y0) = (g.lo.x + gw * i as f64 / n as f64, g.lo.y + gh * j as f64 / n as f64);
                            let (x1, y1) = (g.lo.x + gw * (i + 1) as f64 / n as f64, g.lo.y + gh * (j + 1) as f64 / n as f64);
                            let dz = g.at((x0 + x1) / 2.0, (y0 + y1) / 2.0) - d.mean;
                            let r = egui::Rect::from_two_pos(to(x0, y0), to(x1, y1)).expand(0.5);
                            p.rect_filled(r, 0.0, dev_color(dz, d.span).gamma_multiply(0.85));
                        }
                    }
                }
            }
        }
        for b in &d.boxes {
            p.rect_stroke(egui::Rect::from_two_pos(to(b.0.x, b.0.y), to(b.1.x, b.1.y)).expand(3.0), 2.0, Stroke::new(1.0, theme::BORDER()), egui::StrokeKind::Middle);
        }
        let label = d.pts.len() <= 60;
        for (q, z) in &d.pts {
            let sp = to(q.x, q.y);
            match z {
                Some(z) => {
                    p.circle_filled(sp, 3.5, if d.live { dev_color(z - d.mean, d.span) } else { Color32::BLACK });
                    if label {
                        let col = if d.live { theme::TEXT() } else { Color32::BLACK };
                        p.text(sp + Vec2::new(0.0, -5.0), Align2::CENTER_BOTTOM, self.fmt_dev(z - d.mean), FontId::proportional(11.0), col);
                    }
                }
                None => {
                    p.circle_stroke(sp, 3.0, Stroke::new(1.0, theme::MUTED()));
                }
            }
        }
        // The torch, while probing.
        if d.live {
            p.circle_stroke(to(self.st.pos[0], self.st.pos[1]), 5.0, Stroke::new(1.5, theme::TORCH()));
        }
        if let (Some(hp), Some(m), false) = (resp.hover_pos(), &self.hmap, d.live) {
            let x = (lo.x + hi.x) / 2.0 + ((hp.x - c.x) / s) as f64;
            let y = (lo.y + hi.y) / 2.0 - ((hp.y - c.y) / s) as f64;
            resp.on_hover_text(format!("X {}  Y {}: {}", self.fmt_len(x), self.fmt_len(y), self.fmt_dev(m.at(x, y) - d.mean)));
        }
    }
}
