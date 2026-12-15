//! First-run setup: a few questions the first time PlasmLogic starts (and again from
//! the Debug window). Every answer can be changed later in Settings.

use super::*;
use egui::RichText;

pub struct Setup {
    step: usize,
    cfg: MachineConfig,
    bed: [f64; 2],
    /// MyPlasm materials copied on first run.
    pub imported: Option<String>,
}

const STEPS: usize = 4;

impl Setup {
    pub fn new(cfg: &MachineConfig) -> Self {
        Setup { step: 0, imported: None, cfg: cfg.clone(), bed: [cfg.x.soft_max - cfg.x.soft_min, cfg.y.soft_max - cfg.y.soft_min] }
    }
}

impl App {
    pub(super) fn setup_window(&mut self, ctx: &egui::Context) {
        let Some(s) = &mut self.setup else { return };
        let mut done = None;
        egui::Window::new(super::i18n::t("Set up PlasmLogic"))
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("Step {} of {STEPS}", s.step + 1)).small().color(theme::MUTED()));
                ui.add_space(4.0);
                let c = &mut s.cfg;
                match s.step {
                    0 => {
                        ui.label(RichText::new(super::i18n::t("A few questions to get going. All of it can be changed later in Settings.")).strong());
                        if let Some(m) = &s.imported {
                            ui.add_space(4.0);
                            ui.label(RichText::new(m).color(theme::OK()));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(super::i18n::t("Units"));
                            ui.selectable_value(&mut c.imperial_display, false, "mm");
                            ui.selectable_value(&mut c.imperial_display, true, "inch");
                        });
                    }
                    1 => {
                        ui.label(RichText::new(super::i18n::t("Machine")).strong());
                        egui::Grid::new("setup_m").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                            ui.label(super::i18n::t("Bed width (X)"));
                            ui.add(egui::DragValue::new(&mut s.bed[0]).range(100.0..=10000.0).speed(1.0).suffix(" mm"));
                            ui.end_row();
                            ui.label(super::i18n::t("Bed depth (Y)"));
                            ui.add(egui::DragValue::new(&mut s.bed[1]).range(100.0..=10000.0).speed(1.0).suffix(" mm"));
                            ui.end_row();
                            ui.label(super::i18n::t("Homing switches"));
                            ui.checkbox(&mut c.home_switches, super::i18n::t("fitted"));
                            ui.end_row();
                            ui.label(super::i18n::t("Home corner"));
                            egui::ComboBox::from_id_salt("setup_corner").selected_text(c.homing.corner.label()).show_ui(ui, |ui| {
                                for k in mp_core::config::HomeCorner::ALL {
                                    ui.selectable_value(&mut c.homing.corner, k, k.label());
                                }
                            });
                            ui.end_row();
                        });
                    }
                    2 => {
                        ui.label(RichText::new(super::i18n::t("Heads and height sensing")).strong());
                        ui.checkbox(&mut c.functions.scriber_enabled, super::i18n::t("Scriber fitted"));
                        ui.checkbox(&mut c.functions.marker_enabled, super::i18n::t("Marker pen fitted"));
                        ui.add_space(6.0);
                        ui.label(super::i18n::t("Finding the plate"));
                        let mut k = if c.sensing.floating_switch { 2 } else if c.sensing.ohmic { 1 } else { 0 };
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut k, 0, super::i18n::t("None"));
                            ui.selectable_value(&mut k, 1, super::i18n::t("Ohmic"));
                            ui.selectable_value(&mut k, 2, super::i18n::t("Floating head"));
                        });
                        c.sensing.ohmic = k == 1;
                        c.sensing.floating_switch = k == 2;
                    }
                    _ => {
                        ui.label(RichText::new(super::i18n::t("Plasma")).strong());
                        ui.checkbox(&mut c.thc.interface_enabled, super::i18n::t("Plasma interface fitted (arc voltage / THC)"));
                        if c.thc.interface_enabled {
                            ui.checkbox(&mut c.thc.plasma_start_rs485, super::i18n::t("Fire the torch through the interface"));
                            ui.horizontal(|ui| {
                                ui.label(super::i18n::t("Arc voltage wired to"));
                                for (v, name) in [(1.0, "1:1 (RAW)"), (20.0, "20:1"), (50.0, "50:1")] {
                                    if ui.selectable_label((c.thc.voltage_divider - v).abs() < 0.01, name).clicked() {
                                        c.thc.voltage_divider = v;
                                    }
                                }
                            });
                        }
                    }
                }
                ui.add_space(10.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(super::i18n::t("Skip")).on_hover_text("Keep the settings as they are").clicked() {
                        done = Some(false);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if s.step + 1 < STEPS {
                            if ui.button(RichText::new(super::i18n::t("Next")).strong()).clicked() {
                                s.step += 1;
                            }
                        } else if ui.button(RichText::new(super::i18n::t("Finish")).strong()).clicked() {
                            done = Some(true);
                        }
                        if s.step > 0 && ui.button(super::i18n::t("Back")).clicked() {
                            s.step -= 1;
                        }
                    });
                });
            });
        let Some(keep) = done else { return };
        let s = self.setup.take().unwrap();
        if keep {
            let mut c = s.cfg;
            c.x.soft_max = c.x.soft_min + s.bed[0];
            c.y.soft_max = c.y.soft_min + s.bed[1];
            // Values changed elsewhere meanwhile (cards) stay.
            c.ui = self.cfg.ui.clone();
            self.cfg = c;
        }
        self.cfg.ui.setup_done = true;
        self.save_cfg();
    }
}
