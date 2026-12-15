//! "Find max bed size": a small window that follows the search (where the
//! machine is, the switches found so far) and at the end asks whether to
//! keep the size found as the bed size (the soft limits).

use super::*;
use egui::{RichText, Vec2};
use mp_core::config::LIMIT_ENDS;

impl App {
    /// Machine X / Y read (dx, dy) more from now on: soft limits, park
    /// positions, the work origin and the material corners move with them.
    pub(super) fn shift_bed(&mut self, dx: f64, dy: f64) {
        if dx != 0.0 || dy != 0.0 {
            self.cfg.shift_xy(dx, dy);
            self.work_offset[0] += dx;
            self.work_offset[1] += dy;
            for p in &mut self.material_pts {
                p.x += dx;
                p.y += dy;
            }
            if let Some(d) = &mut self.settings {
                d.shift_xy(dx, dy);
            }
            self.machine.send(Cmd::ShiftXY { dx, dy });
        }
        self.save_cfg();
    }
    /// Positions count up from the home corner: once X / Y is homed, a bed
    /// that doesn't start at 0 is moved so it does (nothing moves on the
    /// machine; the work origin, park positions and corners move with it).
    pub(super) fn zero_bed_after_homing(&mut self) {
        if self.st.run != RunState::Idle || self.st.measuring {
            return;
        }
        let dx = if self.st.homed_axes[0] && self.cfg.x.soft_min.abs() > 0.01 { -self.cfg.x.soft_min } else { 0.0 };
        let dy = if self.st.homed_axes[1] && self.cfg.y.soft_min.abs() > 0.01 { -self.cfg.y.soft_min } else { 0.0 };
        if dx != 0.0 || dy != 0.0 {
            // A work origin never set (0) stays at the bed's corner.
            let unset = [self.work_offset[0].abs() < 1e-6, self.work_offset[1].abs() < 1e-6];
            self.shift_bed(dx, dy);
            for i in 0..2 {
                if unset[i] {
                    self.work_offset[i] = 0.0;
                }
            }
            self.toast("Bed now starts at 0: positions count up from the corner");
        }
    }
    pub(super) fn bed_size_window(&mut self, ctx: &egui::Context) {
        let Some(seq0) = self.bed_win else { return };
        let st = self.st.clone();
        let done = st.travel_seq > seq0 && !st.measuring;
        let b = self.cfg.homing.backoff.max(0.5);
        let mut open = true;
        let mut save = false;
        let mut close = false;
        egui::Window::new("Find max bed size")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(340.0)
            .anchor(egui::Align2::RIGHT_TOP, [-20.0, 80.0])
            .show(ctx, |ui| {
                egui::Grid::new("bed_pos").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                    for (n, v) in [("X", st.pos[0]), ("Y", st.pos[1])] {
                        ui.label(RichText::new(n).strong());
                        ui.label(RichText::new(format!("{v:9.1} mm")).monospace().size(18.0));
                        ui.end_row();
                    }
                });
                ui.separator();
                if st.measuring {
                    let now = st.measure_end.map_or("starting…".to_string(), |k| format!("Driving to the {} switch…", LIMIT_ENDS[k]));
                    ui.label(RichText::new(now).color(theme::ACCENT()));
                }
                for (k, name) in LIMIT_ENDS.iter().enumerate().take(4) {
                    if let Some(v) = st.measure_found[k] {
                        ui.label(format!("{name} switch at {v:.1} mm"));
                    }
                }
                if st.measuring {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Keep a hand on E-STOP. STOP cancels.").small().color(theme::MUTED()));
                    if theme::big_button(ui, "STOP", theme::DANGER(), true, Vec2::new(120.0, 34.0)).clicked() {
                        self.machine.send(Cmd::Stop);
                    }
                    return;
                }
                if !done {
                    ui.label("Waiting for the machine…");
                    return;
                }
                if !st.measure_err.is_empty() {
                    ui.label(RichText::new(format!("Not finished: {}", st.measure_err)).color(theme::WARN()));
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                    return;
                }
                let [x, y] = st.travel;
                let w = x.map(|(a, z)| z - a - 2.0 * b);
                let h = y.map(|(a, z)| z - a - 2.0 * b);
                let fmt = |v: Option<f64>| v.map_or("–".to_string(), |v| format!("{v:.0}"));
                ui.label(RichText::new(format!("Max bed size: {} × {} mm", fmt(w), fmt(h))).strong().size(17.0).color(theme::ACCENT()));
                ui.label(
                    RichText::new(format!(
                        "Now: {:.0} × {:.0} mm. The new size keeps {b:.1} mm inside each switch.",
                        self.cfg.x.soft_max - self.cfg.x.soft_min,
                        self.cfg.y.soft_max - self.cfg.y.soft_min
                    ))
                    .small()
                    .color(theme::MUTED()),
                );
                ui.add_space(6.0);
                ui.label("Save this as the bed size?");
                ui.horizontal(|ui| {
                    if theme::big_button(ui, "Save", theme::OK(), true, Vec2::new(100.0, 30.0)).clicked() {
                        save = true;
                    }
                    if ui.add(egui::Button::new("No").min_size(Vec2::new(80.0, 30.0))).clicked() {
                        close = true;
                    }
                });
            });
        if save {
            // The bed starts at 0: the switch side the back-off inside it.
            let [x, y] = st.travel;
            let (mut dx, mut dy) = (0.0, 0.0);
            if let Some((a, z)) = x {
                self.cfg.x.soft_min = a + b;
                self.cfg.x.soft_max = z - b;
                dx = -self.cfg.x.soft_min;
            }
            if let Some((a, z)) = y {
                self.cfg.y.soft_min = a + b;
                self.cfg.y.soft_max = z - b;
                dy = -self.cfg.y.soft_min;
            }
            self.cfg.soft_limits = true;
            self.shift_bed(dx, dy);
            self.toast(format!(
                "Bed size saved: {:.0} × {:.0} mm",
                self.cfg.x.soft_max - self.cfg.x.soft_min,
                self.cfg.y.soft_max - self.cfg.y.soft_min
            ));
            close = true;
        }
        if !open {
            if st.measuring {
                self.machine.send(Cmd::Stop);
            }
            close = true;
        }
        if close {
            self.bed_win = None;
        }
    }
}
