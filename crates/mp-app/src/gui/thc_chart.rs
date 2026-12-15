//! Height-control readout and chart in the Torch height card: arc voltage
//! against the target, and the torch tip riding over the plate.

use super::{theme, App};
use crate::machine::{Cmd, RunState};
use crate::thc::ThcState;
use eframe::egui::{self, Color32, FontId, RichText, Sense, Stroke, Vec2};

/// Seconds of history the chart shows.
const WINDOW_S: f64 = 12.0;

#[derive(Debug, Clone, Copy)]
pub struct ThcSample {
    /// Job time [s].
    t: f64,
    /// Plate surface and torch tip above work Z 0 [mm].
    plate: f64,
    tip: f64,
    volts: f64,
    target: f64,
    state: ThcState,
}

impl App {
    /// Keep the last seconds of the simulated cut for the chart.
    pub(super) fn record_thc(&mut self) {
        let Some(v) = self.st.thc else { return };
        // On the controller there is no plate model: only the tip and volts.
        if !matches!(self.st.run, RunState::Running) {
            return;
        }
        let t = self.st.elapsed.as_secs_f64();
        if self.thc_hist.back().is_some_and(|s| t < s.t) {
            self.thc_hist.clear();
        }
        if self.thc_hist.back().is_some_and(|s| t - s.t < 0.01) {
            return;
        }
        let z0 = self.work_offset[2];
        self.thc_hist.push_back(ThcSample {
            t,
            plate: v.plate_z - z0,
            tip: self.st.pos[2] - z0,
            volts: v.volts,
            target: v.target,
            state: v.state,
        });
        while self.thc_hist.front().is_some_and(|s| t - s.t > WINDOW_S) {
            self.thc_hist.pop_front();
        }
    }

    /// Uneven-plate switch, live THC numbers and the chart (Torch height card).
    pub(super) fn thc_section(&mut self, ui: &mut egui::Ui) {
        let sim = self.offline();
        // THC on/off and target: machine settings, the same for every material.
        let mut thc_changed = false;
        ui.horizontal(|ui| {
            thc_changed |= ui
                .checkbox(&mut self.cfg.thc.enabled, RichText::new("THC (beta)").color(theme::WARN()))
                .on_hover_text("Torch height control during cuts: needs the Plasma Interface (Settings → Electronics)")
                .changed();
            ui.add_enabled_ui(self.cfg.thc.enabled, |ui| {
                ui.label(RichText::new("target").small().color(theme::MUTED()));
                thc_changed |= ui
                    .add(egui::DragValue::new(&mut self.cfg.thc.target_volts).speed(0.5).range(0.0..=300.0).suffix(" V").max_decimals(1))
                    .on_hover_text("Arc voltage to hold. Set 0: the next cut reads the arc once it settles after the pierce and stores that value here.")
                    .changed();
                if self.cfg.thc.target_volts <= 0.0 {
                    ui.label(RichText::new("0 = store from the next cut").small().color(theme::ACCENT()));
                }
            });
            if !self.cfg.thc.interface_enabled {
                ui.label(RichText::new("(no Plasma Interface)").small().color(theme::MUTED()));
            }
        });

        if thc_changed {
            self.save_cfg();
            self.machine.send(Cmd::ThcTarget(self.cfg.thc.target_volts));
            self.rebuild_job();
        }
        if sim {
            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut self.sim_plate, "Uneven plate")
                    .on_hover_text(
                        "Simulation: the plate has hills and valleys of about ±3 mm. Run a job (THC ticked above, \
                         Plasma interface enabled in Settings) and watch the torch follow it. Untick THC to see it without.",
                    )
                    .changed()
                {
                    self.machine.send(Cmd::SimPlate(self.sim_plate));
                }
                if !self.thc_hist.is_empty() && ui.small_button("Clear chart").clicked() {
                    self.thc_hist.clear();
                }
            });
        }
        let Some(v) = self.st.thc else { return };
        if v.volts > 0.0 {
            let col = match v.state {
                ThcState::Raising | ThcState::Lowering => theme::ACCENT(),
                ThcState::AntiDive | ThcState::OutOfWindow => theme::WARN(),
                _ => theme::MUTED(),
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{:.1} V", v.volts)).font(FontId::monospace(15.0)).color(theme::TORCH()));
                if v.target > 0.0 {
                    ui.label(RichText::new(format!("target {:.0} V", v.target)).small().color(theme::MUTED()));
                }
                ui.label(RichText::new(format!("THC {}", v.state.label())).small().color(col));
            });
            ui.label(
                RichText::new(format!(
                    "{}speed {:.0} % · THC moved {:+.2} mm{}",
                    if v.height.is_finite() { format!("height {:.2} mm · ", v.height) } else { String::new() },
                    v.speed_ratio * 100.0,
                    v.offset,
                    if v.touching { " · TOUCHING THE PLATE" } else { "" }
                ))
                .small()
                .color(if v.touching { theme::DANGER() } else { theme::MUTED() }),
            );
        }
        // The chart only when THC is in use.
        if self.thc_hist.len() < 2 || !self.cfg.thc.enabled {
            return;
        }
        self.thc_chart(ui);
    }

    fn thc_chart(&self, ui: &mut egui::Ui) {
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 96.0), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, theme::BG());
        let h = &self.thc_hist;
        let t1 = h.back().unwrap().t;
        let t0 = t1 - WINDOW_S;
        let x_of = |t: f64| rect.left() + ((t - t0) / WINDOW_S) as f32 * rect.width();
        // Top 60 %: heights; bottom 40 %: volts.
        let split = rect.top() + rect.height() * 0.6;
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for s in h {
            lo = lo.min(if s.plate.is_finite() { s.plate } else { s.tip - 1.0 });
            hi = hi.max(s.tip);
        }
        let (lo, hi) = (lo - 0.5, (hi + 0.5).max(lo + 4.0));
        let yh = |mm: f64| split - 4.0 - ((mm - lo) / (hi - lo)) as f32 * (split - rect.top() - 8.0);
        // Plate: filled down to the split line.
        let line: Vec<egui::Pos2> = h.iter().filter(|s| s.plate.is_finite()).map(|s| egui::pos2(x_of(s.t), yh(s.plate))).collect();
        let line_empty = line.is_empty();
        // The outline is not convex: fill with thin vertical strips.
        for pair in line.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            painter.add(egui::Shape::convex_polygon(
                vec![a, b, egui::pos2(b.x, split), egui::pos2(a.x, split)],
                Color32::from_rgb(0x4a, 0x50, 0x58),
                Stroke::NONE,
            ));
        }
        painter.add(egui::Shape::line(line, Stroke::new(1.2, Color32::from_rgb(0x8a, 0x92, 0x9c))));
        painter.add(egui::Shape::line(h.iter().map(|s| egui::pos2(x_of(s.t), yh(s.tip))).collect(), Stroke::new(1.6, theme::AXIS_Z())));
        painter.text(egui::pos2(rect.left() + 6.0, rect.top() + 3.0), egui::Align2::LEFT_TOP, "torch tip", FontId::proportional(10.0), theme::AXIS_Z());
        if !line_empty {
        painter.text(egui::pos2(rect.left() + 64.0, rect.top() + 3.0), egui::Align2::LEFT_TOP, "plate", FontId::proportional(10.0), Color32::from_rgb(0x8a, 0x92, 0x9c));
        }
        painter.line_segment([egui::pos2(rect.left(), split), egui::pos2(rect.right(), split)], Stroke::new(1.0, theme::MUTED().gamma_multiply(0.4)));

        // Volts around the target.
        let target = h.back().unwrap().target;
        let vs: Vec<f64> = h.iter().filter(|s| s.volts > 0.0).map(|s| s.volts).collect();
        if !vs.is_empty() {
            let centre = if target > 0.0 { target } else { vs.iter().sum::<f64>() / vs.len() as f64 };
            let span = vs.iter().map(|v| (v - centre).abs()).fold(6.0, f64::max) + 1.0;
            let yv = |v: f64| rect.bottom() - 4.0 - (((v - centre + span) / (2.0 * span)) as f32).clamp(0.0, 1.0) * (rect.bottom() - split - 8.0);
            // Anti-dive / window holds shaded.
            for pair in h.iter().collect::<Vec<_>>().windows(2) {
                if matches!(pair[0].state, ThcState::AntiDive | ThcState::OutOfWindow) {
                    painter.rect_filled(
                        egui::Rect::from_min_max(egui::pos2(x_of(pair[0].t), split), egui::pos2(x_of(pair[1].t), rect.bottom())),
                        0.0,
                        theme::WARN().gamma_multiply(0.18),
                    );
                }
            }
            if target > 0.0 {
                let y = yv(target);
                let mut x = rect.left();
                while x < rect.right() {
                    painter.line_segment([egui::pos2(x, y), egui::pos2((x + 5.0).min(rect.right()), y)], Stroke::new(1.0, theme::OK()));
                    x += 9.0;
                }
            }
            let pts: Vec<egui::Pos2> = h.iter().filter(|s| s.volts > 0.0).map(|s| egui::pos2(x_of(s.t), yv(s.volts))).collect();
            if pts.len() > 1 {
                painter.add(egui::Shape::line(pts, Stroke::new(1.3, theme::TORCH())));
            }
            painter.text(egui::pos2(rect.left() + 6.0, split + 3.0), egui::Align2::LEFT_TOP, format!("arc V (±{span:.0})"), FontId::proportional(10.0), theme::TORCH());
        }
        resp.on_hover_text(
            "Last 12 s of the cut. Top: plate surface and torch tip (work Z). Bottom: arc voltage, dashed = THC \
             target, amber = THC holding (anti-dive / voltage window).",
        );
    }
}
